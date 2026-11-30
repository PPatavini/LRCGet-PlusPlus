//! Align known (plain) lyrics to Whisper word timestamps.
//!
//! Whisper's transcription of sung vocals is imperfect, so we never use its
//! text: we only use it as a timing reference. Lyric tokens and recognized
//! tokens are aligned with a Needleman–Wunsch global alignment using fuzzy
//! token similarity; each lyric line takes the time of its first anchored
//! word, and unanchored lines are interpolated between their neighbours.

use crate::providers::format_lrc_timestamp;
use crate::providers::matching::ratio;
use serde::Serialize;

#[derive(Debug, Clone, PartialEq)]
pub struct RecognizedWord {
    pub text: String,
    pub start_ms: i64,
    pub end_ms: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlignmentResult {
    pub lrc: String,
    /// Share of lyric words anchored to a recognized word (0–100).
    pub matched_percent: f64,
    /// Lines whose time had to be interpolated (no anchored word).
    pub interpolated_lines: usize,
    pub total_lines: usize,
}

fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0x3040..=0x30FF | // kana
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | // ideographs
        0xAC00..=0xD7AF) // hangul
}

/// Lowercased alphanumeric tokens; CJK characters become single tokens.
pub fn tokenize(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    for c in text.chars() {
        if is_cjk(c) {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
            tokens.push(c.to_string());
        } else if c.is_alphanumeric() {
            current.extend(c.to_lowercase());
        } else if c == '\'' || c == '’' {
            // keep contractions together: "don't" -> "dont"
        } else if !current.is_empty() {
            tokens.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn similarity(a: &str, b: &str) -> f64 {
    if a == b {
        return 1.0;
    }
    ratio(a, b) / 100.0
}

/// Returns, for each lyric token, the index of the recognized token it aligns to.
fn align_tokens(lyrics: &[String], recognized: &[String]) -> Vec<Option<usize>> {
    const GAP: f64 = -0.4;
    const MISMATCH: f64 = -0.6;
    let n = lyrics.len();
    let m = recognized.len();
    if n == 0 || m == 0 {
        return vec![None; n];
    }

    // score[i][j] flattened, plus traceback (0 diag, 1 up = skip lyric, 2 left = skip recognized)
    let width = m + 1;
    let mut score = vec![0.0f64; (n + 1) * width];
    let mut trace = vec![0u8; (n + 1) * width];
    for i in 1..=n {
        score[i * width] = GAP * i as f64;
        trace[i * width] = 1;
    }
    for j in 1..=m {
        score[j] = GAP * j as f64;
        trace[j] = 2;
    }
    for i in 1..=n {
        for j in 1..=m {
            let sim = similarity(&lyrics[i - 1], &recognized[j - 1]);
            let pair = if sim >= 0.7 { 1.0 + sim } else { MISMATCH };
            let diag = score[(i - 1) * width + j - 1] + pair;
            let up = score[(i - 1) * width + j] + GAP;
            let left = score[i * width + j - 1] + GAP;
            let (best, dir) = if diag >= up && diag >= left {
                (diag, 0)
            } else if up >= left {
                (up, 1)
            } else {
                (left, 2)
            };
            score[i * width + j] = best;
            trace[i * width + j] = dir;
        }
    }

    let mut mapping = vec![None; n];
    let (mut i, mut j) = (n, m);
    while i > 0 && j > 0 {
        match trace[i * width + j] {
            0 => {
                if similarity(&lyrics[i - 1], &recognized[j - 1]) >= 0.7 {
                    mapping[i - 1] = Some(j - 1);
                }
                i -= 1;
                j -= 1;
            }
            1 => i -= 1,
            _ => j -= 1,
        }
    }
    mapping
}

/// Typical sung word duration, used to back-extrapolate a line start when its
/// first words were not anchored.
const WORD_MS: i64 = 350;

pub fn align_lyrics(plain_lyrics: &str, words: &[RecognizedWord], duration_ms: i64) -> AlignmentResult {
    let lines: Vec<&str> = plain_lyrics.lines().map(str::trim).collect();

    // Flatten lyric tokens, remembering their line.
    let mut lyric_tokens = Vec::new();
    let mut token_line = Vec::new();
    for (li, line) in lines.iter().enumerate() {
        for token in tokenize(line) {
            lyric_tokens.push(token);
            token_line.push(li);
        }
    }

    // Recognized tokens (a Whisper "word" may contain several tokens).
    let mut rec_tokens = Vec::new();
    let mut rec_times: Vec<(i64, i64)> = Vec::new();
    for word in words {
        let tokens = tokenize(&word.text);
        let count = tokens.len().max(1) as i64;
        let span = (word.end_ms - word.start_ms).max(0);
        for (k, token) in tokens.into_iter().enumerate() {
            let start = word.start_ms + span * k as i64 / count;
            let end = word.start_ms + span * (k as i64 + 1) / count;
            rec_tokens.push(token);
            rec_times.push((start, end));
        }
    }

    let mapping = align_tokens(&lyric_tokens, &rec_tokens);
    let matched = mapping.iter().filter(|m| m.is_some()).count();

    // Line anchors: start from first anchored token (minus preceding unanchored words), end from last.
    let mut line_start: Vec<Option<i64>> = vec![None; lines.len()];
    let mut line_end: Vec<Option<i64>> = vec![None; lines.len()];
    let mut line_token_count = vec![0usize; lines.len()];
    let mut position_in_line = vec![0usize; lyric_tokens.len()];
    for (ti, &li) in token_line.iter().enumerate() {
        position_in_line[ti] = line_token_count[li];
        line_token_count[li] += 1;
    }
    // Recognized-token index of the last anchor seen so far (end of previous lines).
    let mut last_anchor_ri: Option<usize> = None;
    for (ti, mapped) in mapping.iter().enumerate() {
        let Some(ri) = mapped else { continue };
        let ri = *ri;
        let li = token_line[ti];
        let (start, end) = rec_times[ri];
        if line_start[li].is_none() {
            let pos = position_in_line[ti];
            let mut estimate = start - pos as i64 * WORD_MS;
            if pos > 0 {
                // The line's first words were misheard ("Twing-Kal" for "Twinkle"):
                // their recognized tokens sit right before the anchor. Use the
                // earliest of them inside a plausible window, never crossing the
                // previous anchor.
                let window_start = start - pos as i64 * WORD_MS * 4;
                let floor = last_anchor_ri.map_or(0, |a| a + 1);
                let mut k = ri;
                while k > floor && rec_times[k - 1].0 >= window_start && ri - (k - 1) <= pos * 2 + 1 {
                    k -= 1;
                }
                if k < ri {
                    estimate = rec_times[k].0;
                }
            }
            line_start[li] = Some(estimate.max(0));
        }
        line_end[li] = Some(end);
        last_anchor_ri = Some(ri);
    }

    // Keep anchors monotonic: drop anchors that go backwards (misalignments).
    let mut last = -1i64;
    for li in 0..lines.len() {
        if let Some(s) = line_start[li] {
            if s <= last {
                line_start[li] = None;
            } else {
                last = s;
            }
        }
    }

    // Interpolate lyric lines (with tokens) lacking an anchor, weighted by token counts.
    let text_lines: Vec<usize> = (0..lines.len()).filter(|&li| line_token_count[li] > 0).collect();
    let mut interpolated = 0usize;
    let mut times: Vec<Option<i64>> = line_start.clone();
    let mut k = 0;
    while k < text_lines.len() {
        if times[text_lines[k]].is_some() {
            k += 1;
            continue;
        }
        let gap_start = k;
        while k < text_lines.len() && times[text_lines[k]].is_none() {
            k += 1;
        }
        let gap_end = k; // exclusive
        let prev = gap_start.checked_sub(1).map(|p| text_lines[p]);
        let next = text_lines.get(gap_end).copied();
        let t0 = prev
            .and_then(|p| line_end[p].or(times[p]))
            .unwrap_or_else(|| rec_times.first().map(|t| t.0).unwrap_or(0));
        let t1 = next
            .and_then(|n| times[n])
            .unwrap_or(duration_ms.max(t0 + 1000));
        let weights: Vec<usize> = (gap_start..gap_end).map(|g| line_token_count[text_lines[g]]).collect();
        // Next anchor earlier than the previous line's end: spread the gap lines over a
        // minimal span instead of stacking them all on `t0`.
        let t1 = t1.max(t0 + 400 * (gap_end - gap_start) as i64);
        let total: usize = weights.iter().sum::<usize>() + 1;
        let mut acc = 0usize;
        for (offset, g) in (gap_start..gap_end).enumerate() {
            let t = t0 + (t1 - t0) * acc as i64 / total as i64;
            times[text_lines[g]] = Some(t.max(t0));
            acc += weights[offset];
            interpolated += 1;
        }
    }

    // Build LRC. Blank lines become a timestamped empty line only for real gaps (> 3 s).
    let mut out = Vec::new();
    let mut prev_end: Option<i64> = None;
    let mut prev_time = -1i64;
    for (li, line) in lines.iter().enumerate() {
        if line_token_count[li] == 0 {
            if line.is_empty() {
                let next_time = (li + 1..lines.len()).find_map(|n| times[n]);
                if let (Some(end), Some(next)) = (prev_end, next_time) {
                    if next - end > 3000 {
                        let t = (end + 500).max(prev_time + 10);
                        out.push(format_lrc_timestamp(t));
                        prev_time = t;
                    }
                }
            } else {
                // Punctuation-only line: keep it with the previous time.
                out.push(format!("{}{}", format_lrc_timestamp(prev_time.max(0)), line));
            }
            continue;
        }
        let t = times[li].unwrap_or(prev_time + 10).max(prev_time + 10);
        out.push(format!("{}{}", format_lrc_timestamp(t), line));
        prev_time = t;
        prev_end = line_end[li].or(Some(t + WORD_MS * line_token_count[li] as i64));
    }

    let text_line_count = text_lines.len();
    AlignmentResult {
        lrc: out.join("\n"),
        matched_percent: if lyric_tokens.is_empty() {
            0.0
        } else {
            matched as f64 * 100.0 / lyric_tokens.len() as f64
        },
        interpolated_lines: interpolated,
        total_lines: text_line_count,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(text: &str, start: i64, end: i64) -> RecognizedWord {
        RecognizedWord { text: text.into(), start_ms: start, end_ms: end }
    }

    #[test]
    fn tokenizes() {
        assert_eq!(tokenize("Don't stop, me-now!"), vec!["dont", "stop", "me", "now"]);
        assert_eq!(tokenize("夜に駆ける"), vec!["夜", "に", "駆", "け", "る"]);
    }

    #[test]
    fn aligns_lines_with_noisy_transcription() {
        let lyrics = "Hello darkness my old friend\nI've come to talk with you again\n\nBecause a vision softly creeping";
        let words = vec![
            w("hello", 10_000, 10_500),
            w("darkness", 10_500, 11_200),
            w("my", 11_300, 11_500),
            w("old", 11_500, 11_900),
            w("friend", 11_900, 12_600),
            w("I", 14_000, 14_200),
            w("come", 14_300, 14_700), // "I've" misheard
            w("to", 14_700, 14_900),
            w("talk", 14_900, 15_300),
            w("with", 15_300, 15_500),
            w("you", 15_500, 15_800),
            w("again", 15_800, 16_800),
            w("because", 22_000, 22_500),
            w("a", 22_500, 22_600),
            w("vishun", 22_600, 23_100), // fuzzy
            w("softly", 23_100, 23_700),
            w("creeping", 23_700, 24_500),
        ];
        let result = align_lyrics(lyrics, &words, 200_000);
        let lines: Vec<&str> = result.lrc.lines().collect();
        assert_eq!(lines[0], "[00:10.00]Hello darkness my old friend");
        assert!(lines[1].starts_with("[00:13.") || lines[1].starts_with("[00:14."), "{}", lines[1]);
        assert!(lines[2].starts_with("[00:17.")); // instrumental gap marker
        assert_eq!(lines[2].len(), 10);
        assert_eq!(lines[3], "[00:22.00]Because a vision softly creeping");
        assert!(result.matched_percent > 85.0);
        assert_eq!(result.interpolated_lines, 0);
    }

    #[test]
    fn interpolates_unrecognized_lines() {
        let lyrics = "one two three\nmumble mumble\nfour five six";
        let words = vec![
            w("one", 1000, 1300),
            w("two", 1300, 1600),
            w("three", 1600, 2000),
            w("four", 6000, 6300),
            w("five", 6300, 6600),
            w("six", 6600, 7000),
        ];
        let result = align_lyrics(lyrics, &words, 60_000);
        let lines: Vec<&str> = result.lrc.lines().collect();
        assert_eq!(lines[0], "[00:01.00]one two three");
        assert!(lines[1].starts_with("[00:0"));
        assert_eq!(lines[2], "[00:06.00]four five six");
        assert_eq!(result.interpolated_lines, 1);
        // The interpolated line lies between its neighbours.
        let t: i64 = lines[1][4..6].parse().unwrap();
        assert!((2..6).contains(&t), "{}", lines[1]);
    }

    #[test]
    fn handles_empty_recognition() {
        let result = align_lyrics("a\nb", &[], 10_000);
        assert_eq!(result.matched_percent, 0.0);
        assert_eq!(result.lrc.lines().count(), 2);
    }
}
