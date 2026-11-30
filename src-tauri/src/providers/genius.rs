//! Genius: plain lyrics only (no timestamps). Used as the last-resort plain
//! source for Whisper AI sync. Same anonymous Android-app flow as OrpheusDL.

use super::http::{array_at, client, decode_entities, send_json, str_at};
use super::{FetchedLyrics, ProviderId, TrackCandidate};
use anyhow::{anyhow, Result};
use regex::Regex;

const API: &str = "https://api.genius.com/";
const ANON_TOKEN: &str = "ZTejoT_ojOEasIkT9WrMBhBQOz6eYKK5QULCMECmOhvwqjRZ6WbpamFe3geHnvp3";

fn get(path: &str) -> reqwest::RequestBuilder {
    client()
        .get(format!("{API}{path}"))
        .header("Authorization", format!("Bearer {ANON_TOKEN}"))
        .header("User-Agent", "okhttp/4.9.1")
        .header("x-genius-app-background-request", "0")
        .header("x-genius-logged-out", "true")
        .header("x-genius-android-version", "5.8.0")
}

pub async fn search_tracks(title: &str, artist: &str) -> Result<Vec<TrackCandidate>> {
    let v = send_json("Genius", get("search").query(&[("q", format!("{artist} {title}"))])).await?;
    Ok(array_at(&v, "/response/hits")
        .iter()
        .filter(|hit| hit.get("type").and_then(|t| t.as_str()) == Some("song"))
        .filter_map(|hit| hit.get("result"))
        .map(|song| TrackCandidate {
            provider: ProviderId::Genius,
            id: str_at(song, "/id").unwrap_or_default(),
            title: str_at(song, "/title").unwrap_or_default(),
            artist: str_at(song, "/artist_names")
                .or_else(|| str_at(song, "/primary_artist/name"))
                .unwrap_or_default(),
            album: None,
            duration: None,
            track_number: None,
            disc_number: None,
            has_synced: Some(false),
            has_plain: Some(true),
            instrumental: super::http::bool_at(song, "/instrumental").unwrap_or(false),
        })
        .collect())
}

/// Extract lyrics text from the public song page (fallback when the API omits it).
fn scrape_lyrics(html: &str) -> Option<String> {
    let container = Regex::new(r#"(?s)<div[^>]*data-lyrics-container="true"[^>]*>(.*?)</div>"#).ok()?;
    let br = Regex::new(r"(?i)<br\s*/?>").ok()?;
    let tags = Regex::new(r"(?s)<[^>]+>").ok()?;
    let mut parts = Vec::new();
    for caps in container.captures_iter(html) {
        let text = br.replace_all(&caps[1], "\n");
        let text = tags.replace_all(&text, "");
        parts.push(decode_entities(&text));
    }
    let joined = parts.join("\n").trim().to_owned();
    if joined.is_empty() {
        None
    } else {
        Some(joined)
    }
}

/// Remove "[Verse 1]" style section headers, which would break line alignment.
pub fn strip_section_headers(lyrics: &str) -> String {
    let header = Regex::new(r"^\s*\[[^\]]*\]\s*$").unwrap();
    let mut out: Vec<&str> = Vec::new();
    for line in lyrics.lines() {
        if header.is_match(line) {
            if out.last().is_some_and(|l: &&str| !l.trim().is_empty()) {
                out.push("");
            }
            continue;
        }
        out.push(line);
    }
    out.join("\n").trim().to_owned()
}

pub async fn fetch_lyrics(id: &str) -> Result<FetchedLyrics> {
    let v = send_json("Genius", get(&format!("songs/{id}")).query(&[("text_format", "plain")])).await?;
    let mut plain = str_at(&v, "/response/song/lyrics/plain");
    if plain.is_none() {
        let url = str_at(&v, "/response/song/url").ok_or_else(|| anyhow!("Genius: song has no URL"))?;
        let html = client().get(url).send().await?.text().await?;
        plain = scrape_lyrics(&html);
    }
    Ok(FetchedLyrics {
        plain: plain.map(|p| strip_section_headers(&p)),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_headers() {
        let input = "[Verse 1]\nLine one\nLine two\n[Chorus]\nHook";
        assert_eq!(strip_section_headers(input), "Line one\nLine two\n\nHook");
    }

    #[test]
    fn scrapes_containers() {
        let html = r##"<div data-lyrics-container="true" class="x">Hello<br/>World &amp; <a href="#">you</a></div>"##;
        assert_eq!(scrape_lyrics(html).as_deref(), Some("Hello\nWorld & you"));
    }
}
