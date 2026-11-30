//! Deezer: public API for search/albums (no account); lyrics from the GraphQL
//! API used by the web player (pipe.deezer.com), authenticated with a JWT
//! obtained from the logged-in user's `arl` cookie.

use super::http::{array_at, client, f64_at, send_json, str_at, u32_at};
use super::{AlbumCandidate, FetchedLyrics, ProviderContext, ProviderId, TrackCandidate};
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const PUBLIC_API: &str = "https://api.deezer.com";
const JWT_TTL: Duration = Duration::from_secs(60 * 20);

static JWT: Mutex<Option<(String, String, Instant)>> = Mutex::new(None); // (arl, jwt, created)

fn track_to_candidate(t: &Value) -> TrackCandidate {
    TrackCandidate {
        provider: ProviderId::Deezer,
        id: str_at(t, "/id").unwrap_or_default(),
        title: str_at(t, "/title").unwrap_or_default(),
        artist: str_at(t, "/artist/name").unwrap_or_default(),
        album: str_at(t, "/album/title"),
        duration: f64_at(t, "/duration").filter(|d| *d > 0.0),
        track_number: u32_at(t, "/track_position"),
        disc_number: u32_at(t, "/disk_number"),
        has_synced: None,
        has_plain: None,
        instrumental: false,
    }
}

pub async fn search_tracks(title: &str, artist: &str) -> Result<Vec<TrackCandidate>> {
    let q = format!("artist:\"{artist}\" track:\"{title}\"");
    let mut v = send_json("Deezer", client().get(format!("{PUBLIC_API}/search")).query(&[("q", q.as_str()), ("limit", "15")])).await?;
    if array_at(&v, "/data").is_empty() {
        let loose = format!("{artist} {title}");
        v = send_json("Deezer", client().get(format!("{PUBLIC_API}/search")).query(&[("q", loose.as_str()), ("limit", "15")])).await?;
    }
    Ok(array_at(&v, "/data").iter().map(track_to_candidate).collect())
}

pub async fn search_albums(album: &str, artist: &str) -> Result<Vec<AlbumCandidate>> {
    let q = format!("{artist} {album}");
    let v = send_json("Deezer", client().get(format!("{PUBLIC_API}/search/album")).query(&[("q", q.as_str()), ("limit", "20")])).await?;
    Ok(array_at(&v, "/data")
        .iter()
        .map(|a| AlbumCandidate {
            provider: ProviderId::Deezer,
            id: str_at(a, "/id").unwrap_or_default(),
            title: str_at(a, "/title").unwrap_or_default(),
            artist: str_at(a, "/artist/name").unwrap_or_default(),
            track_count: u32_at(a, "/nb_tracks"),
            track_count_partial: false,
            year: None,
        })
        .collect())
}

pub async fn album_tracks(album_id: &str) -> Result<Vec<TrackCandidate>> {
    let album = send_json("Deezer", client().get(format!("{PUBLIC_API}/album/{album_id}"))).await?;
    let album_title = str_at(&album, "/title");
    let v = send_json(
        "Deezer",
        client().get(format!("{PUBLIC_API}/album/{album_id}/tracks")).query(&[("limit", "300")]),
    )
    .await?;
    Ok(array_at(&v, "/data")
        .iter()
        .map(|t| {
            let mut c = track_to_candidate(t);
            c.album = c.album.or_else(|| album_title.clone());
            c
        })
        .collect())
}

/// JWT for Deezer's GraphQL API ("pipe"), obtained with the ARL cookie.
/// The legacy gw-light `song.getLyrics` method no longer returns lyrics
/// ("No lyrics id for ... and country ...").
async fn jwt(ctx: &ProviderContext) -> Result<String> {
    let arl = ctx.settings().deezer_arl.trim().to_owned();
    if arl.is_empty() {
        bail!("Deezer lyrics need your ARL cookie: add it in LRCGet++ settings");
    }
    if let Some((cached_arl, token, at)) = JWT.lock().unwrap().clone() {
        if cached_arl == arl && at.elapsed() < JWT_TTL {
            return Ok(token);
        }
    }
    let response = client()
        .post("https://auth.deezer.com/login/arl?jo=p&rto=c&i=c")
        .header("Cookie", format!("arl={arl}"))
        .header("Origin", "https://www.deezer.com")
        .header("Referer", "https://www.deezer.com/")
        // Akamai rejects a POST without Content-Length.
        .header("Content-Length", "0")
        .send()
        .await
        .map_err(|e| anyhow!("Deezer: network error: {}", e.without_url()))?;
    let status = response.status();
    let v: Value = response.json().await.unwrap_or(Value::Null);
    let token = str_at(&v, "/jwt").filter(|t| !t.is_empty());
    let Some(token) = token else {
        bail!("Deezer: the ARL cookie is invalid or expired (auth HTTP {status})");
    };
    *JWT.lock().unwrap() = Some((arl, token.clone(), Instant::now()));
    Ok(token)
}

const LYRICS_QUERY: &str = "query SynchronizedTrackLyrics($trackId: String!) { track(trackId: $trackId) { id lyrics { id text synchronizedLines { lrcTimestamp line milliseconds duration } } } }";

pub async fn fetch_lyrics(ctx: &ProviderContext, id: &str) -> Result<FetchedLyrics> {
    let token = jwt(ctx).await?;
    let v = send_json(
        "Deezer",
        client()
            .post("https://pipe.deezer.com/api")
            .bearer_auth(&token)
            .json(&json!({
                "operationName": "SynchronizedTrackLyrics",
                "variables": { "trackId": id },
                "query": LYRICS_QUERY,
            })),
    )
    .await?;
    if let Some(errors) = v.get("errors").and_then(Value::as_array).filter(|e| !e.is_empty()) {
        let message = errors.iter().filter_map(|e| str_at(e, "/message")).collect::<Vec<_>>().join("; ");
        if message.to_lowercase().contains("jwt") {
            *JWT.lock().unwrap() = None;
            bail!("Deezer: session rejected ({message}), retry");
        }
        if v.pointer("/data/track/lyrics").map_or(true, Value::is_null) {
            // e.g. "Lyrics not found": treat as no lyrics, not as an error
            return Ok(FetchedLyrics::default());
        }
    }

    let mut synced_lines = Vec::new();
    for line in array_at(&v, "/data/track/lyrics/synchronizedLines") {
        let text = str_at(line, "/line").unwrap_or_default();
        if let Some(ts) = str_at(line, "/lrcTimestamp") {
            synced_lines.push(format!("{ts}{text}"));
        } else if let Some(ms) = f64_at(line, "/milliseconds") {
            synced_lines.push(format!("{}{text}", super::format_lrc_timestamp(ms as i64)));
        }
    }
    Ok(FetchedLyrics {
        synced: if synced_lines.is_empty() { None } else { Some(synced_lines.join("\n")) },
        plain: str_at(&v, "/data/track/lyrics/text"),
        ..Default::default()
    })
}
