//! Fuzzy matching between local tracks and provider candidates.
//!
//! Scores are percentages (0–100). The duration score is what the UI shows as
//! "duration match": 100% within ±1 s, decreasing linearly to 0% at ±15 s.

use super::TrackCandidate;
use crate::utils::prepare_input;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

/// Minimum overall score for an automatic assignment.
pub const AUTO_MATCH_THRESHOLD: f64 = 55.0;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalTrackRef {
    pub track_id: i64,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration: f64,
    pub track_number: Option<i64>,
    #[serde(default)]
    pub disc_number: Option<i64>,
    pub file_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScoredCandidate {
    pub candidate: TrackCandidate,
    pub title_match: f64,
    pub duration_match: Option<f64>,
    pub album_match: Option<f64>,
    pub overall: f64,
}

fn noise_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)\s*([\(\[](?:[^\)\]]*?(?:remaster|remastered|version|edit|mix|mono|stereo|live|demo|bonus|explicit|clean|deluxe|edition|feat\.?|ft\.?|with)[^\)\]]*)[\)\]]|\s-\s(?:\d{4}\s)?(?:remaster(?:ed)?|single version|radio edit|mono|stereo|live).*$|\s(?:feat\.?|ft\.?)\s.*$)",
        )
        .unwrap()
    })
}

/// Normalized title without remaster/version/featuring noise.
pub fn clean_title(title: &str) -> String {
    prepare_input(&noise_regex().replace_all(title, ""))
}

fn levenshtein(a: &[char], b: &[char]) -> usize {
    if a.is_empty() {
        return b.len();
    }
    if b.is_empty() {
        return a.len();
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        cur[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cost = if ca == cb { 0 } else { 1 };
            cur[j + 1] = (prev[j + 1] + 1).min(cur[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

/// Similarity ratio between two already-normalized strings (0–100).
pub fn ratio(a: &str, b: &str) -> f64 {
    if a.is_empty() && b.is_empty() {
        return 100.0;
    }
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let max = a.len().max(b.len()) as f64;
    (1.0 - levenshtein(&a, &b) as f64 / max) * 100.0
}

fn contains_words(hay: &str, needle: &str) -> bool {
    let hay: Vec<&str> = hay.split_whitespace().collect();
    let needle: Vec<&str> = needle.split_whitespace().collect();
    !needle.is_empty() && needle.len() <= hay.len() && hay.windows(needle.len()).any(|w| w == needle.as_slice())
}

/// Title similarity tolerant to remaster/feat. suffixes.
pub fn title_similarity(a: &str, b: &str) -> f64 {
    let full = ratio(&prepare_input(a), &prepare_input(b));
    let ca = clean_title(a);
    let cb = clean_title(b);
    let cleaned = ratio(&ca, &cb);
    // Containment ("There There" vs "There There (The Boney King of Nowhere)") is only
    // meaningful for titles long enough not to match random words ("Up" in "Upside Down"),
    // and only on whole words.
    let long_enough = ca.chars().count() >= 6 && cb.chars().count() >= 6;
    let containment = if long_enough && (contains_words(&ca, &cb) || contains_words(&cb, &ca)) {
        85.0
    } else {
        0.0
    };
    full.max(cleaned).max(containment)
}

/// Artist similarity tolerant to "A, B", "A feat. B", "A & B" credit styles (0–100).
pub fn artist_similarity(local: &str, remote: &str) -> f64 {
    static SPLIT: OnceLock<Regex> = OnceLock::new();
    let re = SPLIT.get_or_init(|| {
        Regex::new(r"(?i)\s*(?:,|&|/|;|\bfeat\.?|\bft\.?|\bfeaturing\b|\bwith\b|\band\b|\bx\b)\s*").unwrap()
    });
    let split = |s: &str| -> Vec<String> {
        re.split(s).map(prepare_input).filter(|p| !p.is_empty()).collect()
    };
    let mut best = ratio(&prepare_input(local), &prepare_input(remote));
    for a in split(local) {
        for b in split(remote) {
            best = best.max(ratio(&a, &b));
        }
    }
    best
}

pub fn duration_match(local: f64, remote: Option<f64>) -> Option<f64> {
    let remote = remote?;
    if !(local > 0.0) || !(remote > 0.0) {
        return None;
    }
    let diff = (local - remote).abs();
    Some(if diff <= 1.0 {
        100.0
    } else {
        ((1.0 - (diff - 1.0) / 14.0) * 100.0).clamp(0.0, 100.0)
    })
}

pub fn score(local: &LocalTrackRef, candidate: &TrackCandidate, album_hint: Option<&str>) -> ScoredCandidate {
    let title_match = title_similarity(&local.title, &candidate.title);
    let duration = duration_match(local.duration, candidate.duration);
    let album_match = match (album_hint, candidate.album.as_deref()) {
        (Some(hint), Some(album)) if !hint.trim().is_empty() => {
            Some(ratio(&prepare_input(hint), &prepare_input(album)))
        }
        _ => None,
    };
    // Same track number only counts on the same disc (multi-disc albums repeat 1, 2, 3...).
    let same_disc = match (local.disc_number, candidate.disc_number) {
        (Some(a), Some(b)) => a == b as i64,
        (None, Some(b)) => b <= 1,
        (Some(a), None) => a <= 1,
        (None, None) => true,
    };
    let track_number_bonus = match (local.track_number, candidate.track_number) {
        (Some(a), Some(b)) if a == b as i64 && same_disc => 5.0,
        _ => 0.0,
    };

    // Weighted average over the signals we actually have.
    let mut weighted = title_match * 0.6;
    let mut weights = 0.6;
    if let Some(d) = duration {
        weighted += d * 0.3;
        weights += 0.3;
    }
    if let Some(a) = album_match {
        weighted += a * 0.1;
        weights += 0.1;
    }
    // 95% from the similarity signals, 5% from a matching track number (same disc).
    let overall = ((weighted / weights) * 0.95 + track_number_bonus).min(100.0);

    ScoredCandidate {
        candidate: candidate.clone(),
        title_match,
        duration_match: duration,
        album_match,
        overall,
    }
}

/// Sort candidates for one local track, best first.
pub fn rank(local: &LocalTrackRef, candidates: &[TrackCandidate], album_hint: Option<&str>) -> Vec<ScoredCandidate> {
    let mut scored: Vec<ScoredCandidate> = candidates
        .iter()
        .map(|candidate| score(local, candidate, album_hint))
        .collect();
    scored.sort_by(|a, b| b.overall.total_cmp(&a.overall));
    scored
}

/// Assign remote album tracks to local tracks one-to-one (greedy by best score).
/// Returns, for each local track, the index of the assigned candidate.
pub fn assign_unique(
    locals: &[LocalTrackRef],
    candidates: &[TrackCandidate],
    album_hint: Option<&str>,
) -> Vec<Option<usize>> {
    let mut pairs: Vec<(usize, usize, f64)> = Vec::with_capacity(locals.len() * candidates.len());
    for (li, local) in locals.iter().enumerate() {
        for (ci, candidate) in candidates.iter().enumerate() {
            let s = score(local, candidate, album_hint).overall;
            if s >= AUTO_MATCH_THRESHOLD {
                pairs.push((li, ci, s));
            }
        }
    }
    pairs.sort_by(|a, b| b.2.total_cmp(&a.2));

    let mut assigned_local = vec![None; locals.len()];
    let mut used_candidate = vec![false; candidates.len()];
    for (li, ci, _) in pairs {
        if assigned_local[li].is_none() && !used_candidate[ci] {
            assigned_local[li] = Some(ci);
            used_candidate[ci] = true;
        }
    }
    assigned_local
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::ProviderId;

    fn local(title: &str, duration: f64, n: Option<i64>) -> LocalTrackRef {
        LocalTrackRef {
            track_id: 1,
            title: title.into(),
            artist: "Radiohead".into(),
            album: "Hail to the Thief".into(),
            duration,
            track_number: n,
            disc_number: None,
            file_name: format!("{title}.flac"),
        }
    }

    fn cand(id: &str, title: &str, duration: f64, n: Option<u32>) -> TrackCandidate {
        TrackCandidate {
            provider: ProviderId::Lrclib,
            id: id.into(),
            title: title.into(),
            artist: "Radiohead".into(),
            album: Some("Hail to the Thief (Bonus Tracks)".into()),
            duration: Some(duration),
            track_number: n,
            disc_number: None,
            has_synced: Some(true),
            has_plain: Some(true),
            instrumental: false,
        }
    }

    #[test]
    fn short_titles_do_not_match_by_containment() {
        assert!(title_similarity("Up", "Upside Down") < 60.0);
        assert!(title_similarity("Intro", "Introduction") < 80.0);
        assert!(title_similarity("There There", "There There (The Boney King of Nowhere)") >= 85.0);
    }

    #[test]
    fn artist_credit_styles() {
        assert!(artist_similarity("Radiohead", "Radiohead") > 99.0);
        assert!(artist_similarity("Daft Punk", "Daft Punk, Pharrell Williams") > 99.0);
        assert!(artist_similarity("Jay-Z", "JAY Z feat. Kanye West") > 80.0);
        assert!(artist_similarity("Radiohead", "Adele") < 50.0);
    }

    #[test]
    fn duration_curve() {
        assert_eq!(duration_match(200.0, Some(200.9)), Some(100.0));
        assert_eq!(duration_match(200.0, Some(208.0)), Some(50.0));
        assert_eq!(duration_match(200.0, Some(230.0)), Some(0.0));
        assert_eq!(duration_match(200.0, None), None);
        assert_eq!(duration_match(0.0, Some(10.0)), None);
    }

    #[test]
    fn title_ignores_remaster_noise() {
        assert!(title_similarity("2 + 2 = 5", "2 + 2 = 5 (Remastered 2009)") > 95.0);
        assert!(title_similarity("Sit Down. Stand Up.", "Sit Down. Stand Up. - Live") > 90.0);
        assert!(title_similarity("There There", "Myxomatosis") < 40.0);
    }

    #[test]
    fn assigns_one_to_one_using_duration() {
        let locals = vec![
            local("There There", 323.0, Some(9)),
            local("2 + 2 = 5", 199.0, Some(1)),
        ];
        let candidates = vec![
            cand("a", "2 + 2 = 5", 199.5, Some(1)),
            cand("b", "There There (The Boney King of Nowhere)", 323.4, Some(9)),
            cand("c", "There There", 290.0, None),
        ];
        let assignment = assign_unique(&locals, &candidates, Some("Hail to the Thief (Bonus Tracks)"));
        assert_eq!(assignment, vec![Some(1), Some(0)]);
    }

    #[test]
    fn track_number_bonus_requires_same_disc() {
        let mut l = local("Song", 200.0, Some(1));
        l.disc_number = Some(2);
        let mut on_disc_1 = cand("d1", "Song", 200.0, Some(1));
        on_disc_1.disc_number = Some(1);
        let mut on_disc_2 = cand("d2", "Song", 200.0, Some(1));
        on_disc_2.disc_number = Some(2);
        assert!(score(&l, &on_disc_2, None).overall > score(&l, &on_disc_1, None).overall);
    }

    #[test]
    fn rank_prefers_closer_duration() {
        let l = local("Myxomatosis", 232.0, None);
        let ranked = rank(
            &l,
            &[cand("far", "Myxomatosis", 260.0, None), cand("near", "Myxomatosis", 232.4, None)],
            None,
        );
        assert_eq!(ranked[0].candidate.id, "near");
        assert_eq!(ranked[0].duration_match, Some(100.0));
    }
}
