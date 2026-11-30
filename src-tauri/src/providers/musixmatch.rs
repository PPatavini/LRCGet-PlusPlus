//! Musixmatch via the desktop-app API (same endpoints as OrpheusDL's musixmatch module).
//!
//! Requires the user's own Musixmatch `usertoken` (set in LRCGet++ settings).
//! Musixmatch now hands out an all-zero guest token whose lyrics are
//! deliberately scrambled, so guest tokens are rejected instead of silently
//! saving garbage.

use super::http::{array_at, bool_at, client, f64_at, send_json, str_at, u32_at};
use super::{FetchedLyrics, ProviderContext, ProviderId, TrackCandidate};
use anyhow::{bail, Result};
use serde_json::Value;

const API: &str = "https://apic-desktop.musixmatch.com/ws/1.1/";
const APP_ID: &str = "web-desktop-app-v1.0";
const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Musixmatch/3.14.4564-master.20200505002 Chrome/78.0.3904.130 Electron/7.1.5 Safari/537.36";

fn request(method: &str) -> reqwest::RequestBuilder {
    client()
        .get(format!("{API}{method}"))
        .header("User-Agent", UA)
        .header("Cookie", "AWSELB=0; AWSELBCORS=0")
        .query(&[("app_id", APP_ID), ("format", "json")])
}

/// Musixmatch's guest token is all zeros and returns scrambled lyrics.
pub fn is_guest_token(token: &str) -> bool {
    let t = token.trim();
    !t.is_empty() && t.chars().all(|c| c == '0')
}

fn token(ctx: &ProviderContext) -> Result<String> {
    let token = ctx.settings().musixmatch_token.trim().to_owned();
    if token.is_empty() {
        bail!("Musixmatch needs your personal user token: add it in LRCGet++ settings");
    }
    if is_guest_token(&token) {
        bail!("This is a Musixmatch guest token (all zeros): its lyrics are scrambled. Use the token of a logged-in account");
    }
    Ok(token)
}

/// Check the Musixmatch envelope status and return `message.body`.
fn body(v: &Value) -> Result<Option<Value>> {
    let status = v.pointer("/message/header/status_code").and_then(Value::as_i64).unwrap_or(0);
    let hint = str_at(v, "/message/header/hint").unwrap_or_default();
    match status {
        200 => Ok(v.pointer("/message/body").cloned().filter(|b| !b.is_array() || !b.as_array().unwrap().is_empty())),
        401 if hint == "captcha" => bail!("Musixmatch asked for a captcha (too many requests). Wait a few minutes and retry."),
        401 | 403 => bail!("Musixmatch rejected the user token ({hint}): update it in LRCGet++ settings"),
        404 => Ok(None),
        _ => bail!("Musixmatch: status {status} {hint}"),
    }
}

async fn call(ctx: &ProviderContext, method: &str, params: &[(&str, String)]) -> Result<Option<Value>> {
    let token = token(ctx)?;
    let v = send_json("Musixmatch", request(method).query(&[("usertoken", token)]).query(params)).await?;
    body(&v)
}

fn to_candidate(track: &Value) -> TrackCandidate {
    let track_id = str_at(track, "/track_id").unwrap_or_default();
    let commontrack_id = str_at(track, "/commontrack_id").unwrap_or_default();
    TrackCandidate {
        provider: ProviderId::Musixmatch,
        id: format!("{track_id}:{commontrack_id}"),
        title: str_at(track, "/track_name").unwrap_or_default(),
        artist: str_at(track, "/artist_name").unwrap_or_default(),
        album: str_at(track, "/album_name"),
        duration: f64_at(track, "/track_length").filter(|d| *d > 0.0),
        track_number: u32_at(track, "/track_index").filter(|n| *n > 0),
        disc_number: None,
        has_synced: bool_at(track, "/has_subtitles").map(|s| s || bool_at(track, "/has_richsync") == Some(true)),
        has_plain: bool_at(track, "/has_lyrics"),
        instrumental: bool_at(track, "/instrumental").unwrap_or(false),
    }
}

pub async fn search_tracks(
    ctx: &ProviderContext,
    title: &str,
    artist: &str,
    album: &str,
    duration: Option<f64>,
) -> Result<Vec<TrackCandidate>> {
    let mut candidates = Vec::new();

    // 1) The matcher (what the desktop app uses), honours album + duration.
    //    `matcher.track.get` is only reachable through `macro.subtitles.get`.
    let mut params = vec![
        ("q_track", title.to_owned()),
        ("q_artist", artist.to_owned()),
        ("namespace", "lyrics_richsynched".to_owned()),
    ];
    if !album.trim().is_empty() {
        params.push(("q_album", album.to_owned()));
    }
    if let Some(d) = duration.filter(|d| *d > 0.0) {
        params.push(("q_duration", format!("{}", d.round() as i64)));
    }
    if let Some(body) = call(ctx, "macro.subtitles.get", &params).await? {
        if let Some(track) = body.pointer("/macro_calls/matcher.track.get/message/body/track") {
            candidates.push(to_candidate(track));
        }
    }

    // 2) Free search for alternatives.
    let search = call(
        ctx,
        "track.search",
        &[
            ("q_track", title.to_owned()),
            ("q_artist", artist.to_owned()),
            ("page_size", "10".to_owned()),
            ("page", "1".to_owned()),
            ("s_track_rating", "desc".to_owned()),
        ],
    )
    .await?;
    if let Some(body) = search {
        for item in array_at(&body, "/track_list") {
            if let Some(track) = item.get("track") {
                let candidate = to_candidate(track);
                if !candidates.iter().any(|c| c.id == candidate.id) {
                    candidates.push(candidate);
                }
            }
        }
    }
    Ok(candidates)
}

pub async fn fetch_lyrics(ctx: &ProviderContext, id: &str) -> Result<FetchedLyrics> {
    let (track_id, commontrack_id) = id.split_once(':').unwrap_or((id, ""));
    let mut lyrics = FetchedLyrics::default();

    for (key, value) in [("track_id", track_id), ("commontrack_id", commontrack_id)] {
        if value.is_empty() || lyrics.synced.is_some() {
            continue;
        }
        let params = [(key, value.to_owned()), ("subtitle_format", "lrc".to_owned())];
        if let Some(body) = call(ctx, "track.subtitle.get", &params).await? {
            lyrics.synced = str_at(&body, "/subtitle/subtitle_body");
        }
    }

    let lyrics_param = if track_id.is_empty() {
        ("commontrack_id", commontrack_id.to_owned())
    } else {
        ("track_id", track_id.to_owned())
    };
    if let Some(body) = call(ctx, "track.lyrics.get", &[lyrics_param]).await? {
        lyrics.plain = str_at(&body, "/lyrics/lyrics_body");
        lyrics.instrumental = bool_at(&body, "/lyrics/instrumental").unwrap_or(false);
        if let Some(plain) = &lyrics.plain {
            // Restricted (preview) lyrics end with a commercial-use disclaimer.
            if let Some((text, _)) = plain.split_once("*******") {
                lyrics.plain = Some(text.trim().to_owned());
            }
        }
    }
    Ok(lyrics)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_guest_token() {
        assert!(is_guest_token("000000000000000000000000"));
        assert!(!is_guest_token("2103a1b2c3"));
        assert!(!is_guest_token(""));
    }
}
