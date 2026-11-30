//! Deezer: public API for search/albums (no account), `song.getLyrics` on the
//! gw-light endpoint for lyrics (requires the `arl` cookie of a logged-in user),
//! as in OrpheusDL's deezer module.

use super::http::{array_at, client, f64_at, send_json, str_at, u32_at};
use super::{AlbumCandidate, FetchedLyrics, ProviderContext, ProviderId, TrackCandidate};
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const PUBLIC_API: &str = "https://api.deezer.com";
const GW: &str = "https://www.deezer.com/ajax/gw-light.php";
const SESSION_TTL: Duration = Duration::from_secs(60 * 30);

struct Session {
    arl: String,
    client: reqwest::Client,
    api_token: String,
    created: Instant,
}

static SESSION: Mutex<Option<Arc<Session>>> = Mutex::new(None);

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

async fn gw_call(session: &Session, method: &str, api_token: &str, body: Value) -> Result<Value> {
    let v = send_json(
        "Deezer",
        session
            .client
            .post(GW)
            .query(&[("method", method), ("input", "3"), ("api_version", "1.0"), ("api_token", api_token)])
            .json(&body),
    )
    .await?;
    if let Some(error) = v.get("error").filter(|e| e.as_object().is_some_and(|o| !o.is_empty())) {
        bail!("Deezer: {error}");
    }
    Ok(v)
}

async fn session(ctx: &ProviderContext) -> Result<Arc<Session>> {
    let arl = ctx.settings().deezer_arl.trim().to_owned();
    if arl.is_empty() {
        bail!("Deezer lyrics need your ARL cookie: add it in LRCGet++ settings");
    }
    if let Some(existing) = SESSION.lock().unwrap().clone() {
        if existing.arl == arl && existing.created.elapsed() < SESSION_TTL {
            return Ok(existing);
        }
    }

    let jar = Arc::new(reqwest::cookie::Jar::default());
    let url: reqwest::Url = "https://www.deezer.com".parse().unwrap();
    jar.add_cookie_str(&format!("arl={arl}; Domain=.deezer.com; Path=/"), &url);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .user_agent(super::http::BROWSER_UA)
        .cookie_provider(jar)
        .build()?;
    let mut s = Session {
        arl: arl.clone(),
        client,
        api_token: String::new(),
        created: Instant::now(),
    };
    let user = gw_call(&s, "deezer.getUserData", "", json!({})).await?;
    let user_id = f64_at(&user, "/results/USER/USER_ID").unwrap_or(0.0);
    if user_id == 0.0 {
        bail!("Deezer: the ARL cookie is invalid or expired");
    }
    s.api_token = str_at(&user, "/results/checkForm").ok_or_else(|| anyhow!("Deezer: no api token"))?;
    let s = Arc::new(s);
    *SESSION.lock().unwrap() = Some(s.clone());
    Ok(s)
}

pub async fn fetch_lyrics(ctx: &ProviderContext, id: &str) -> Result<FetchedLyrics> {
    let s = session(ctx).await?;
    let v = match gw_call(&s, "song.getLyrics", &s.api_token, json!({ "sng_id": id })).await {
        Ok(v) => v,
        Err(e) if e.to_string().contains("DATA_ERROR") || e.to_string().contains("LYRICS") => {
            return Ok(FetchedLyrics::default())
        }
        Err(e) => return Err(e),
    };

    let mut synced_lines = Vec::new();
    for line in array_at(&v, "/results/LYRICS_SYNC_JSON") {
        let text = str_at(line, "/line").unwrap_or_default();
        if let Some(ts) = str_at(line, "/lrc_timestamp") {
            synced_lines.push(format!("{ts}{text}"));
        } else if let Some(ms) = f64_at(line, "/milliseconds") {
            synced_lines.push(format!("{}{text}", super::format_lrc_timestamp(ms as i64)));
        }
    }
    Ok(FetchedLyrics {
        synced: if synced_lines.is_empty() { None } else { Some(synced_lines.join("\n")) },
        plain: str_at(&v, "/results/LYRICS_TEXT"),
        ..Default::default()
    })
}
