//! Spotify: lyrics from the `color-lyrics` endpoint, authenticated with a
//! desktop-client token obtained through the OAuth device flow using the
//! user's `sp_dc` cookie (same approach as OrpheusDL's spotify module).
//! Search/album metadata uses the public Web API with the same token.

use super::http::{array_at, f64_at, join_names, send_json, str_at, u32_at, BROWSER_UA};
use super::{AlbumCandidate, FetchedLyrics, ProviderContext, ProviderId, TrackCandidate};
use anyhow::{anyhow, bail, Context, Result};
use regex::Regex;
use serde_json::Value;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const CLIENT_ID: &str = "65b708073fc0480ea92a077233ca87bd";
const SP_VERSION: &str = "128800483";
const DESKTOP_UA: &str = "Spotify/128800483 Win32_x86_64/Windows 10 (10.0.19044; x64)";
const DEVICE_CLIENT_TOKEN: &str = "AAAyQwhc1wWtqYH7spRtLROv2auz6t7xi6xV0OIlc62hyvNrbjR3Lky8Lh2s7fi8jbjX1k31NBQ6d+mpEcAyXCvrNDmZSgTjuJ1QBVzqHOpP5t4E4kDvB36AfvXmcgZltN5dYgbiHal/R2LNupoZvT1fKocen24bUAHsInYgCtKy+kft4OWN1kaFo8LfNZymZzmXBXfxKfCiO1dKBQPz7Rv5hVPpcoyxkfAl4R5aNdap3iuRdAcaB4Udx28Eu98yrA==";
const SCOPE: &str = "playlist-read,playlist-read-private,streaming,user-library-read,user-read-private,user-read-email,user-read-playback-state";

static TOKEN: Mutex<Option<(String, String, Instant)>> = Mutex::new(None); // (sp_dc, token, expiry)

fn desktop_headers(builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    builder
        .header("user-agent", DESKTOP_UA)
        .header("spotify-app-version", SP_VERSION)
        .header("app-platform", "Win32")
}

async fn device_flow_token(sp_dc: &str) -> Result<(String, u64)> {
    let jar = Arc::new(reqwest::cookie::Jar::default());
    let accounts: reqwest::Url = "https://accounts.spotify.com".parse().unwrap();
    jar.add_cookie_str(&format!("sp_dc={sp_dc}; Domain=.spotify.com; Path=/"), &accounts);
    let session = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .cookie_provider(jar)
        .build()?;

    // 1. Start device authorization.
    let auth = send_json(
        "Spotify",
        desktop_headers(session.post("https://accounts.spotify.com/oauth2/device/authorize"))
            .form(&[("client_id", CLIENT_ID), ("scope", SCOPE)]),
    )
    .await?;
    let device_code = str_at(&auth, "/device_code").context("Spotify: no device_code")?;
    let user_code = str_at(&auth, "/user_code").context("Spotify: no user_code")?;
    let verification = str_at(&auth, "/verification_uri_complete").context("Spotify: no verification url")?;

    // 2. Open the verification page as the logged-in user (sp_dc) to get flow_ctx + CSRF token.
    let page = desktop_headers(session.get(&verification)).send().await?;
    let final_url = page.url().clone();
    let html = page.text().await?;
    let flow_ctx = final_url
        .query_pairs()
        .find(|(k, _)| k == "flow_ctx")
        .map(|(_, v)| v.split(':').next().unwrap_or_default().to_owned())
        .ok_or_else(|| anyhow!("Spotify: login page did not return flow_ctx — is the sp_dc cookie valid?"))?;
    let next_data = Regex::new(r#"(?s)<script id="__NEXT_DATA__" type="application/json"[^>]*>(.*?)</script>"#)
        .unwrap()
        .captures(&html)
        .and_then(|c| serde_json::from_str::<Value>(&c[1]).ok())
        .ok_or_else(|| anyhow!("Spotify: could not read the login page"))?;
    let csrf = str_at(&next_data, "/props/initialToken").context("Spotify: no CSRF token")?;

    // 3. Approve the device code.
    let ts = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let resolve = send_json(
        "Spotify",
        desktop_headers(session.post("https://accounts.spotify.com/pair/api/resolve"))
            .query(&[("flow_ctx", format!("{flow_ctx}:{ts}"))])
            .header("x-csrf-token", csrf)
            .header("referer", verification.as_str())
            .header("origin", "https://accounts.spotify.com")
            .json(&serde_json::json!({ "code": user_code })),
    )
    .await?;
    if str_at(&resolve, "/result").as_deref() != Some("ok") {
        bail!("Spotify: device approval failed — the sp_dc cookie may be expired");
    }

    // 4. Exchange the device code.
    let token = send_json(
        "Spotify",
        desktop_headers(session.post("https://accounts.spotify.com/api/token")).form(&[
            ("client_id", CLIENT_ID),
            ("device_code", device_code.as_str()),
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
        ]),
    )
    .await?;
    let access = str_at(&token, "/access_token").context("Spotify: no access token")?;
    let expires = f64_at(&token, "/expires_in").unwrap_or(3600.0) as u64;
    Ok((access, expires))
}

async fn token(ctx: &ProviderContext) -> Result<String> {
    let sp_dc = ctx.settings().spotify_sp_dc.trim().to_owned();
    if sp_dc.is_empty() {
        bail!("Spotify needs your sp_dc cookie: add it in LRCGet++ settings");
    }
    if let Some((cached_dc, token, expiry)) = TOKEN.lock().unwrap().clone() {
        if cached_dc == sp_dc && Instant::now() < expiry {
            return Ok(token);
        }
    }
    let (token, expires_in) = device_flow_token(&sp_dc).await?;
    let expiry = Instant::now() + Duration::from_secs(expires_in.saturating_sub(300).max(60));
    *TOKEN.lock().unwrap() = Some((sp_dc, token.clone(), expiry));
    Ok(token)
}

async fn web_api(ctx: &ProviderContext, path: &str, query: &[(&str, &str)]) -> Result<Value> {
    let token = token(ctx).await?;
    send_json(
        "Spotify",
        super::http::client()
            .get(format!("https://api.spotify.com/v1{path}"))
            .bearer_auth(token)
            .query(query),
    )
    .await
}

fn track_to_candidate(t: &Value, album_name: Option<String>) -> TrackCandidate {
    TrackCandidate {
        provider: ProviderId::Spotify,
        id: str_at(t, "/id").unwrap_or_default(),
        title: str_at(t, "/name").unwrap_or_default(),
        artist: join_names(t, "/artists", "name").unwrap_or_default(),
        album: str_at(t, "/album/name").or(album_name),
        duration: f64_at(t, "/duration_ms").map(|ms| ms / 1000.0),
        track_number: u32_at(t, "/track_number"),
        disc_number: u32_at(t, "/disc_number"),
        has_synced: None,
        has_plain: None,
        instrumental: false,
    }
}

pub async fn search_tracks(ctx: &ProviderContext, title: &str, artist: &str) -> Result<Vec<TrackCandidate>> {
    let q = format!("track:{title} artist:{artist}");
    let v = web_api(ctx, "/search", &[("q", &q), ("type", "track"), ("limit", "15")]).await?;
    Ok(array_at(&v, "/tracks/items").iter().map(|t| track_to_candidate(t, None)).collect())
}

pub async fn search_albums(ctx: &ProviderContext, album: &str, artist: &str) -> Result<Vec<AlbumCandidate>> {
    let q = format!("album:{album} artist:{artist}");
    let v = web_api(ctx, "/search", &[("q", &q), ("type", "album"), ("limit", "20")]).await?;
    Ok(array_at(&v, "/albums/items")
        .iter()
        .map(|a| AlbumCandidate {
            provider: ProviderId::Spotify,
            id: str_at(a, "/id").unwrap_or_default(),
            title: str_at(a, "/name").unwrap_or_default(),
            artist: join_names(a, "/artists", "name").unwrap_or_default(),
            track_count: u32_at(a, "/total_tracks"),
            year: str_at(a, "/release_date").map(|d| d.chars().take(4).collect()),
        })
        .collect())
}

pub async fn album_tracks(ctx: &ProviderContext, album_id: &str) -> Result<Vec<TrackCandidate>> {
    let album = web_api(ctx, &format!("/albums/{album_id}"), &[]).await?;
    let name = str_at(&album, "/name");
    let mut tracks: Vec<TrackCandidate> = array_at(&album, "/tracks/items")
        .iter()
        .map(|t| track_to_candidate(t, name.clone()))
        .collect();
    // Albums with > 50 tracks are paginated.
    let mut next = str_at(&album, "/tracks/next");
    while let Some(url) = next {
        let page = send_json("Spotify", super::http::client().get(url).bearer_auth(token(ctx).await?)).await?;
        tracks.extend(array_at(&page, "/items").iter().map(|t| track_to_candidate(t, name.clone())));
        next = str_at(&page, "/next");
    }
    Ok(tracks)
}

pub async fn fetch_lyrics(ctx: &ProviderContext, id: &str) -> Result<FetchedLyrics> {
    let token = token(ctx).await?;
    let id = id.rsplit(':').next().unwrap_or(id);
    let url = format!("https://spclient.wg.spotify.com/color-lyrics/v2/track/{id}?format=json&vocalRemoval=false");

    let mut response = desktop_headers(super::http::client().get(&url))
        .header("accept", "application/json")
        .bearer_auth(&token)
        .send()
        .await?;
    if response.status().as_u16() == 401 {
        // Legacy WebPlayer identity, works for some cookie/token combinations.
        response = super::http::client()
            .get(&url)
            .header("user-agent", BROWSER_UA)
            .header("accept", "application/json")
            .header("app-platform", "WebPlayer")
            .header("client-token", DEVICE_CLIENT_TOKEN)
            .bearer_auth(&token)
            .send()
            .await?;
    }
    match response.status().as_u16() {
        404 => return Ok(FetchedLyrics::default()),
        s if s >= 400 => bail!("Spotify lyrics: HTTP {s}"),
        _ => {}
    }
    let v: Value = response.json().await?;
    let synced = str_at(&v, "/lyrics/syncType").as_deref() == Some("LINE_SYNCED");
    let mut plain = Vec::new();
    let mut lrc = Vec::new();
    for line in array_at(&v, "/lyrics/lines") {
        let words = str_at(line, "/words").unwrap_or_default();
        let words = if words == "♪" { String::new() } else { words };
        let start = f64_at(line, "/startTimeMs").unwrap_or(0.0) as i64;
        lrc.push(format!("{}{}", super::format_lrc_timestamp(start), words));
        plain.push(words);
    }
    Ok(FetchedLyrics {
        synced: if synced && !lrc.is_empty() { Some(lrc.join("\n")) } else { None },
        plain: if plain.is_empty() { None } else { Some(plain.join("\n")) },
        ..Default::default()
    })
}
