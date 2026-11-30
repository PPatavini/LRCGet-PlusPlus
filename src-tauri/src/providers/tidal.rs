//! TIDAL: OAuth device login (Android TV client, as in OrpheusDL's tidal
//! module), catalogue from the v1 API, lyrics from the official v2 API. Tokens are stored in
//! LRCGet++ settings and refreshed automatically.

use super::http::{array_at, client, f64_at, join_names, send_json, status_of, str_at, u32_at};
use super::{AlbumCandidate, FetchedLyrics, ProviderContext, ProviderId, TrackCandidate};
use crate::settings_store::PlusSettings;
use anyhow::{bail, Context, Result};
use serde::Serialize;
use serde_json::Value;
use std::time::{SystemTime, UNIX_EPOCH};

const AUTH: &str = "https://auth.tidal.com/v1/oauth2";
const API: &str = "https://api.tidal.com/v1";
const OPENAPI: &str = "https://openapi.tidal.com/v2";
const UA: &str = "TIDAL_ANDROID/1039 okhttp/3.14.9";

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceLogin {
    pub device_code: String,
    pub user_code: String,
    pub verification_url: String,
    pub expires_in: i64,
    pub interval: i64,
}

pub async fn start_device_login(settings: &PlusSettings) -> Result<DeviceLogin> {
    let v = send_json(
        "TIDAL",
        client()
            .post(format!("{AUTH}/device_authorization"))
            .header("User-Agent", UA)
            .form(&[("client_id", settings.tidal_client_id.as_str()), ("scope", "r_usr w_usr")]),
    )
    .await
    .context("TIDAL login could not start (client id may be outdated)")?;
    let user_code = str_at(&v, "/userCode").context("TIDAL: no user code")?;
    Ok(DeviceLogin {
        device_code: str_at(&v, "/deviceCode").context("TIDAL: no device code")?,
        verification_url: str_at(&v, "/verificationUriComplete")
            .map(|u| if u.starts_with("http") { u } else { format!("https://{u}") })
            .unwrap_or_else(|| format!("https://link.tidal.com/{user_code}")),
        user_code,
        expires_in: f64_at(&v, "/expiresIn").unwrap_or(300.0) as i64,
        interval: f64_at(&v, "/interval").unwrap_or(2.0) as i64,
    })
}

/// Poll once. Returns `Ok(true)` and updates settings when the user approved the login.
pub async fn poll_device_login(settings: &mut PlusSettings, device_code: &str) -> Result<bool> {
    let response = client()
        .post(format!("{AUTH}/token"))
        .header("User-Agent", UA)
        .form(&[
            ("client_id", settings.tidal_client_id.as_str()),
            ("client_secret", settings.tidal_client_secret.as_str()),
            ("device_code", device_code),
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ("scope", "r_usr w_usr"),
        ])
        .send()
        .await?;
    let status = response.status().as_u16();
    let v: Value = response.json().await.unwrap_or(Value::Null);
    if status == 400 {
        let error = str_at(&v, "/error").unwrap_or_default();
        if error == "authorization_pending" || error.is_empty() {
            return Ok(false);
        }
        bail!("TIDAL login failed: {error}");
    }
    if status != 200 {
        bail!("TIDAL login failed: HTTP {status}");
    }
    settings.tidal_access_token = str_at(&v, "/access_token").context("TIDAL: no access token")?;
    settings.tidal_refresh_token = str_at(&v, "/refresh_token").unwrap_or_default();
    settings.tidal_expires_at = now() + f64_at(&v, "/expires_in").unwrap_or(3600.0) as i64;
    settings.tidal_country_code = str_at(&v, "/user/countryCode").unwrap_or_default();
    if settings.tidal_country_code.is_empty() {
        let session = send_json(
            "TIDAL",
            client()
                .get(format!("{API}/sessions"))
                .header("User-Agent", UA)
                .bearer_auth(&settings.tidal_access_token),
        )
        .await?;
        settings.tidal_country_code = str_at(&session, "/countryCode").unwrap_or_else(|| "US".into());
    }
    Ok(true)
}

async fn refresh(ctx: &ProviderContext) -> Result<()> {
    let s = ctx.settings();
    if s.tidal_refresh_token.is_empty() {
        bail!("TIDAL: not logged in — use \"Log in to TIDAL\" in LRCGet++ settings");
    }
    let v = send_json(
        "TIDAL",
        client().post(format!("{AUTH}/token")).header("User-Agent", UA).form(&[
            ("client_id", s.tidal_client_id.as_str()),
            ("client_secret", s.tidal_client_secret.as_str()),
            ("refresh_token", s.tidal_refresh_token.as_str()),
            ("grant_type", "refresh_token"),
        ]),
    )
    .await
    .context("TIDAL session expired, please log in again")?;
    let access = str_at(&v, "/access_token").context("TIDAL: refresh returned no token")?;
    let expires = now() + f64_at(&v, "/expires_in").unwrap_or(3600.0) as i64;
    let new_refresh = str_at(&v, "/refresh_token");
    ctx.update_settings(|settings| {
        settings.tidal_access_token = access;
        settings.tidal_expires_at = expires;
        if let Some(r) = new_refresh {
            settings.tidal_refresh_token = r;
        }
    });
    Ok(())
}

async fn api(ctx: &ProviderContext, path: &str, query: &[(&str, &str)]) -> Result<Value> {
    let s = ctx.settings();
    if s.tidal_refresh_token.is_empty() && s.tidal_access_token.is_empty() {
        bail!("TIDAL: not logged in — use \"Log in to TIDAL\" in LRCGet++ settings");
    }
    if s.tidal_access_token.is_empty() || s.tidal_expires_at - 60 < now() {
        refresh(ctx).await?;
    }
    for attempt in 0..2 {
        let s = ctx.settings();
        let country = if s.tidal_country_code.is_empty() { "US".to_owned() } else { s.tidal_country_code.clone() };
        let result = send_json(
            "TIDAL",
            client()
                .get(format!("{API}{path}"))
                .header("User-Agent", UA)
                .header("X-Tidal-Token", &s.tidal_client_id)
                .bearer_auth(&s.tidal_access_token)
                .query(&[("countryCode", country.as_str())])
                .query(query),
        )
        .await;
        match result {
            Err(e) if attempt == 0 && matches!(status_of(&e), Some(401) | Some(403)) => refresh(ctx).await?,
            other => return other,
        }
    }
    unreachable!()
}

fn track_to_candidate(t: &Value) -> TrackCandidate {
    TrackCandidate {
        provider: ProviderId::Tidal,
        id: str_at(t, "/id").unwrap_or_default(),
        title: match (str_at(t, "/title"), str_at(t, "/version")) {
            (Some(title), Some(version)) => format!("{title} ({version})"),
            (title, _) => title.unwrap_or_default(),
        },
        artist: join_names(t, "/artists", "name")
            .or_else(|| str_at(t, "/artist/name"))
            .unwrap_or_default(),
        album: str_at(t, "/album/title"),
        duration: f64_at(t, "/duration").filter(|d| *d > 0.0),
        track_number: u32_at(t, "/trackNumber"),
        disc_number: u32_at(t, "/volumeNumber"),
        has_synced: None,
        has_plain: None,
        instrumental: false,
    }
}

pub async fn search_tracks(ctx: &ProviderContext, title: &str, artist: &str) -> Result<Vec<TrackCandidate>> {
    let q = format!("{title} {artist}");
    let v = api(ctx, "/search", &[("query", &q), ("types", "TRACKS"), ("limit", "15"), ("offset", "0")]).await?;
    Ok(array_at(&v, "/tracks/items").iter().map(track_to_candidate).collect())
}

pub async fn search_albums(ctx: &ProviderContext, album: &str, artist: &str) -> Result<Vec<AlbumCandidate>> {
    let q = format!("{album} {artist}");
    let v = api(ctx, "/search", &[("query", &q), ("types", "ALBUMS"), ("limit", "20")]).await?;
    Ok(array_at(&v, "/albums/items")
        .iter()
        .map(|a| AlbumCandidate {
            provider: ProviderId::Tidal,
            id: str_at(a, "/id").unwrap_or_default(),
            title: match (str_at(a, "/title"), str_at(a, "/version")) {
                (Some(title), Some(version)) => format!("{title} ({version})"),
                (title, _) => title.unwrap_or_default(),
            },
            artist: join_names(a, "/artists", "name")
                .or_else(|| str_at(a, "/artist/name"))
                .unwrap_or_default(),
            track_count: u32_at(a, "/numberOfTracks"),
            track_count_partial: false,
            year: str_at(a, "/releaseDate").map(|d| d.chars().take(4).collect()),
        })
        .collect())
}

pub async fn album_tracks(ctx: &ProviderContext, album_id: &str) -> Result<Vec<TrackCandidate>> {
    let v = api(ctx, &format!("/albums/{album_id}/tracks"), &[("limit", "300")]).await?;
    Ok(array_at(&v, "/items").iter().map(track_to_candidate).collect())
}

/// Lyrics from TIDAL's official v2 API. The v1 `/tracks/{id}/lyrics` endpoint
/// (used by OrpheusDL) is retired: it forwards to `/lyrics/public/{id}` and
/// answers 404 for every track.
pub async fn fetch_lyrics(ctx: &ProviderContext, id: &str) -> Result<FetchedLyrics> {
    let s = ctx.settings();
    if s.tidal_refresh_token.is_empty() && s.tidal_access_token.is_empty() {
        bail!("TIDAL: not logged in — use \"Log in to TIDAL\" in LRCGet++ settings");
    }
    if s.tidal_access_token.is_empty() || s.tidal_expires_at - 60 < now() {
        refresh(ctx).await?;
    }
    let mut v = Value::Null;
    for attempt in 0..2 {
        let s = ctx.settings();
        let country = if s.tidal_country_code.is_empty() { "US".to_owned() } else { s.tidal_country_code.clone() };
        let result = send_json(
            "TIDAL",
            client()
                .get(format!("{OPENAPI}/tracks/{id}/relationships/lyrics"))
                .header("accept", "application/vnd.api+json")
                .bearer_auth(&s.tidal_access_token)
                .query(&[("countryCode", country.as_str()), ("include", "lyrics")]),
        )
        .await;
        match result {
            Ok(value) => {
                v = value;
                break;
            }
            Err(e) if attempt == 0 && matches!(status_of(&e), Some(401) | Some(403)) => refresh(ctx).await?,
            Err(e) if status_of(&e) == Some(404) => return Ok(FetchedLyrics::default()),
            Err(e) => return Err(e),
        }
    }
    Ok(lyrics_from_v2(&v))
}

fn lyrics_from_v2(v: &Value) -> FetchedLyrics {
    let lyrics = array_at(v, "/included")
        .iter()
        .find(|item| str_at(item, "/type").as_deref() == Some("lyrics"));
    let Some(lyrics) = lyrics else {
        return FetchedLyrics::default();
    };
    FetchedLyrics {
        synced: str_at(lyrics, "/attributes/lrcText"),
        plain: str_at(lyrics, "/attributes/text"),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_v2_lyrics() {
        let v = serde_json::json!({
            "data": [{"id": "x", "type": "lyrics"}],
            "included": [{"id": "x", "type": "lyrics", "attributes": {
                "lrcText": "[00:13.14]Yeah\n[00:27.10]I've been tryna call",
                "text": "Yeah\n\nI've been tryna call",
                "technicalStatus": "OK"
            }}]
        });
        let l = lyrics_from_v2(&v);
        assert!(l.synced.unwrap().starts_with("[00:13.14]Yeah"));
        assert_eq!(l.plain.as_deref(), Some("Yeah\n\nI've been tryna call"));
        assert!(lyrics_from_v2(&serde_json::json!({"data": [], "included": []})).is_empty());
    }
}
