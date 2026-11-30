//! Apple Music: catalogue via amp-api with the public web-player developer
//! token (scraped from music.apple.com, as gamdl/OrpheusDL do). Lyrics need
//! the user's `media-user-token` cookie and an active subscription. Lyrics
//! arrive as TTML and are converted to LRC.

use super::http::{array_at, client, decode_entities, f64_at, send_json, str_at, u32_at, BROWSER_UA};
use super::{AlbumCandidate, FetchedLyrics, ProviderContext, ProviderId, TrackCandidate};
use anyhow::{anyhow, bail, Result};
use regex::Regex;
use serde_json::Value;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const AMP: &str = "https://amp-api.music.apple.com/v1";
const TOKEN_TTL: Duration = Duration::from_secs(60 * 60 * 6);

static DEV_TOKEN: Mutex<Option<(String, Instant)>> = Mutex::new(None);

async fn developer_token() -> Result<String> {
    if let Some((token, at)) = DEV_TOKEN.lock().unwrap().clone() {
        if at.elapsed() < TOKEN_TTL {
            return Ok(token);
        }
    }
    let html = client().get("https://music.apple.com/us/browse").send().await?.text().await?;
    let script = Regex::new(r#"(/assets/index[~\-][A-Za-z0-9_\-~]+\.js)"#)
        .unwrap()
        .captures(&html)
        .map(|c| c[1].to_owned())
        .ok_or_else(|| anyhow!("Apple Music: could not find the web player script"))?;
    let js = client()
        .get(format!("https://music.apple.com{script}"))
        .send()
        .await?
        .text()
        .await?;
    let token = Regex::new(r"eyJ[A-Za-z0-9_\-]{10,}\.eyJ[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{20,}")
        .unwrap()
        .find(&js)
        .map(|m| m.as_str().to_owned())
        .ok_or_else(|| anyhow!("Apple Music: developer token not found"))?;
    *DEV_TOKEN.lock().unwrap() = Some((token.clone(), Instant::now()));
    Ok(token)
}

async fn amp(ctx: &ProviderContext, path: &str, query: &[(&str, &str)], with_user: bool) -> Result<Value> {
    let settings = ctx.settings();
    let mut req = client()
        .get(format!("{AMP}{path}"))
        .bearer_auth(developer_token().await?)
        .header("Origin", "https://music.apple.com")
        .header("Referer", "https://music.apple.com/")
        .header("User-Agent", BROWSER_UA)
        .query(query);
    if with_user {
        let mut token = settings.apple_media_user_token.trim().to_owned();
        if token.is_empty() {
            bail!("Apple Music lyrics need your media-user-token cookie: add it in LRCGet++ settings");
        }
        if let Some(stripped) = token.strip_prefix("media-user-token=") {
            token = stripped.to_owned();
        }
        req = req.header("Media-User-Token", token);
    }
    match send_json("Apple Music", req).await {
        Err(e) if super::http::status_of(&e) == Some(401) && !with_user => {
            // Developer token rotated: refresh once.
            *DEV_TOKEN.lock().unwrap() = None;
            Err(e)
        }
        other => other,
    }
}

fn storefront(ctx: &ProviderContext) -> String {
    ctx.settings().apple_storefront.trim().to_lowercase()
}

fn song_to_candidate(song: &Value) -> TrackCandidate {
    TrackCandidate {
        provider: ProviderId::Apple,
        id: str_at(song, "/id").unwrap_or_default(),
        title: str_at(song, "/attributes/name").unwrap_or_default(),
        artist: str_at(song, "/attributes/artistName").unwrap_or_default(),
        album: str_at(song, "/attributes/albumName"),
        duration: f64_at(song, "/attributes/durationInMillis").map(|ms| ms / 1000.0),
        track_number: u32_at(song, "/attributes/trackNumber"),
        disc_number: u32_at(song, "/attributes/discNumber"),
        has_synced: super::http::bool_at(song, "/attributes/hasTimeSyncedLyrics"),
        has_plain: super::http::bool_at(song, "/attributes/hasLyrics"),
        instrumental: false,
    }
}

pub async fn search_tracks(ctx: &ProviderContext, title: &str, artist: &str) -> Result<Vec<TrackCandidate>> {
    let term = format!("{title} {artist}");
    let v = amp(
        ctx,
        &format!("/catalog/{}/search", storefront(ctx)),
        &[("term", &term), ("types", "songs"), ("limit", "15")],
        false,
    )
    .await?;
    Ok(array_at(&v, "/results/songs/data").iter().map(song_to_candidate).collect())
}

pub async fn search_albums(ctx: &ProviderContext, album: &str, artist: &str) -> Result<Vec<AlbumCandidate>> {
    let term = format!("{album} {artist}");
    let v = amp(
        ctx,
        &format!("/catalog/{}/search", storefront(ctx)),
        &[("term", &term), ("types", "albums"), ("limit", "20")],
        false,
    )
    .await?;
    Ok(array_at(&v, "/results/albums/data")
        .iter()
        .map(|a| AlbumCandidate {
            provider: ProviderId::Apple,
            id: str_at(a, "/id").unwrap_or_default(),
            title: str_at(a, "/attributes/name").unwrap_or_default(),
            artist: str_at(a, "/attributes/artistName").unwrap_or_default(),
            track_count: u32_at(a, "/attributes/trackCount"),
            track_count_partial: false,
            year: str_at(a, "/attributes/releaseDate").map(|d| d.chars().take(4).collect()),
        })
        .collect())
}

pub async fn album_tracks(ctx: &ProviderContext, album_id: &str) -> Result<Vec<TrackCandidate>> {
    let v = amp(
        ctx,
        &format!("/catalog/{}/albums/{album_id}/tracks", storefront(ctx)),
        &[("limit", "300")],
        false,
    )
    .await?;
    Ok(array_at(&v, "/data")
        .iter()
        .filter(|t| str_at(t, "/type").as_deref() != Some("music-videos"))
        .map(song_to_candidate)
        .collect())
}

/// Parse a TTML clock value ("1:02.345", "62.345", "00:01:02.345", "62.3s") into ms.
fn parse_clock(value: &str) -> Option<i64> {
    let value = value.trim().trim_end_matches('s');
    let parts: Vec<&str> = value.split(':').collect();
    let mut seconds = 0.0;
    for part in &parts {
        seconds = seconds * 60.0 + part.parse::<f64>().ok()?;
    }
    Some((seconds * 1000.0).round() as i64)
}

/// Convert Apple TTML lyrics into (synced LRC, plain text).
pub fn ttml_to_lyrics(ttml: &str) -> FetchedLyrics {
    let paragraph = Regex::new(r#"(?s)<p\b([^>]*)>(.*?)</p>"#).unwrap();
    let begin = Regex::new(r#"\bbegin="([^"]+)""#).unwrap();
    let background = Regex::new(r#"(?s)<span[^>]*ttm:role="x-bg"[^>]*>.*?</span>\s*</span>|(?s)<span[^>]*ttm:role="x-bg"[^>]*>.*?</span>"#).unwrap();
    let tags = Regex::new(r"(?s)<[^>]+>").unwrap();
    let div = Regex::new(r"(?s)<div\b[^>]*>(.*?)</div>").unwrap();

    let mut synced = Vec::new();
    let mut plain = Vec::new();
    let mut all_timed = true;
    let blocks: Vec<String> = {
        let found: Vec<String> = div.captures_iter(ttml).map(|c| c[1].to_owned()).collect();
        if found.is_empty() { vec![ttml.to_owned()] } else { found }
    };
    for (bi, block) in blocks.iter().enumerate() {
        if bi > 0 {
            plain.push(String::new());
        }
        for caps in paragraph.captures_iter(block) {
            let inner = background.replace_all(&caps[2], "");
            let text = decode_entities(tags.replace_all(&inner, "").trim());
            let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            match begin.captures(&caps[1]).and_then(|b| parse_clock(&b[1])) {
                Some(ms) => synced.push(format!("{}{}", super::format_lrc_timestamp(ms), text)),
                None => all_timed = false,
            }
            plain.push(text);
        }
    }
    FetchedLyrics {
        synced: if all_timed && !synced.is_empty() { Some(synced.join("\n")) } else { None },
        plain: if plain.iter().all(|l| l.is_empty()) { None } else { Some(plain.join("\n")) },
        ..Default::default()
    }
}

pub async fn fetch_lyrics(ctx: &ProviderContext, id: &str) -> Result<FetchedLyrics> {
    let path = format!("/catalog/{}/songs/{id}/lyrics", storefront(ctx));
    let v = match amp(ctx, &path, &[], true).await {
        Ok(v) => v,
        Err(e) if super::http::status_of(&e) == Some(404) => return Ok(FetchedLyrics::default()),
        Err(e) => return Err(e),
    };
    let ttml = str_at(&v, "/data/0/attributes/ttml").unwrap_or_default();
    if ttml.is_empty() {
        return Ok(FetchedLyrics::default());
    }
    Ok(ttml_to_lyrics(&ttml))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_formats() {
        assert_eq!(parse_clock("1:02.345"), Some(62_345));
        assert_eq!(parse_clock("62.3s"), Some(62_300));
        assert_eq!(parse_clock("00:01:02.000"), Some(62_000));
        assert_eq!(parse_clock("x"), None);
    }

    #[test]
    fn converts_ttml() {
        let ttml = r#"<tt><body><div begin="1.0"><p begin="1.000" end="2.0">Hello <span>there</span></p><p begin="2:03.5" end="2:05">It&apos;s me</p></div><div><p begin="130.0">Again</p></div></body></tt>"#;
        let lyrics = ttml_to_lyrics(ttml);
        assert_eq!(lyrics.synced.as_deref(), Some("[00:01.00]Hello there\n[02:03.50]It's me\n[02:10.00]Again"));
        assert_eq!(lyrics.plain.as_deref(), Some("Hello there\nIt's me\n\nAgain"));
    }

    #[test]
    fn untimed_ttml_is_plain_only() {
        let lyrics = ttml_to_lyrics(r#"<tt><body><div><p>One</p><p>Two</p></div></body></tt>"#);
        assert!(lyrics.synced.is_none());
        assert_eq!(lyrics.plain.as_deref(), Some("One\nTwo"));
    }
}
