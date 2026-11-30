//! Spotify.
//!
//! * Lyrics: the `color-lyrics` endpoint, authenticated with a desktop-client
//!   token obtained through the OAuth device flow using the user's `sp_dc`
//!   cookie (same approach as OrpheusDL's spotify module).
//! * Search / albums: the official Web API with the user's **own** developer app
//!   (client id + PKCE login, see `pkce_login`) when configured. The desktop
//!   client id shares one Web API quota with everybody and is permanently
//!   rate limited (HTTP 429), so without a developer app the web player's
//!   GraphQL ("pathfinder") is used with the desktop token instead.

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

/// Marker the frontend looks for to open the "paste a new Spotify token" prompt.
pub const TOKEN_EXPIRED_MARKER: &str = "[spotify-token-expired]";

fn now_secs_i64() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64
}

/// The web-player Bearer token pasted by the user (DevTools -> Network ->
/// `color-lyrics` -> `authorization`). Valid for about one hour. This is the
/// method used by multiplatform-lyric-downloader: Spotify blocks automated
/// sp_dc token exchange, so lyrics need this manually copied token.
fn pasted_token(ctx: &ProviderContext) -> Result<Option<String>> {
    let s = ctx.settings();
    let token = s.spotify_auth_token.trim().trim_start_matches("Bearer ").trim().to_owned();
    if token.is_empty() {
        return Ok(None);
    }
    if s.spotify_auth_token_expires_at <= now_secs_i64() {
        bail!("{TOKEN_EXPIRED_MARKER} Your Spotify token has expired (it lasts about an hour): paste a new one");
    }
    Ok(Some(token))
}

async fn token(ctx: &ProviderContext) -> Result<String> {
    if let Some(token) = pasted_token(ctx)? {
        return Ok(token);
    }
    let sp_dc = ctx.settings().spotify_sp_dc.trim().to_owned();
    if sp_dc.is_empty() {
        bail!("{TOKEN_EXPIRED_MARKER} Spotify needs a token from the web player: paste it in LRCGet++ settings");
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

// ---- Official Web API with the user's developer app (PKCE) -----------------

fn now_secs() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64
}

/// Access token of the user's developer app, refreshed when needed.
async fn dev_app_token(ctx: &ProviderContext) -> Result<Option<String>> {
    let s = ctx.settings();
    if s.spotify_client_id.trim().is_empty() || s.spotify_refresh_token.trim().is_empty() {
        return Ok(None);
    }
    if !s.spotify_access_token.is_empty() && s.spotify_expires_at - 60 > now_secs() {
        return Ok(Some(s.spotify_access_token));
    }
    let v = send_json(
        "Spotify",
        super::http::client().post("https://accounts.spotify.com/api/token").form(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", s.spotify_refresh_token.trim()),
            ("client_id", s.spotify_client_id.trim()),
        ]),
    )
    .await
    .context("Spotify developer app: session expired, log in again in LRCGet++ settings")?;
    let access = str_at(&v, "/access_token").context("Spotify: refresh returned no token")?;
    let expires = now_secs() + f64_at(&v, "/expires_in").unwrap_or(3600.0) as i64;
    let refresh = str_at(&v, "/refresh_token");
    let token = access.clone();
    ctx.update_settings(|settings| {
        settings.spotify_access_token = access;
        settings.spotify_expires_at = expires;
        if let Some(r) = refresh {
            settings.spotify_refresh_token = r;
        }
    });
    Ok(Some(token))
}

async fn web_api(token: &str, path: &str, query: &[(&str, &str)]) -> Result<Value> {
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

// ---- Web player GraphQL (pathfinder) with the desktop token ----------------

/// Known persisted-query hashes (fallback); fresh ones are scraped from the web player.
const KNOWN_HASHES: &[(&str, &str)] = &[
    ("assistedCurationSearch", "f78953bf9207d73493c27284103f5aeb6e728876d5793851bf79bc706127ff70"),
    ("getTrack", "e7b1bf4e95cb3d733d48b442f93006e9712fd504e8b88d7a82e6e3bac9306a6b"),
    ("getAlbum", "0b6ce3511e1b02e4a40fa95440f992acbe85080eb308af9194322d708fc1914f"),
];

static HASHES: Mutex<Option<(Vec<(String, String)>, Instant)>> = Mutex::new(None);

async fn query_hash(op: &str) -> String {
    if let Some((hashes, at)) = HASHES.lock().unwrap().clone() {
        if at.elapsed() < Duration::from_secs(6 * 3600) {
            if let Some((_, h)) = hashes.iter().find(|(o, _)| o == op) {
                return h.clone();
            }
        }
    }
    let mut found: Vec<(String, String)> = Vec::new();
    if let Ok(html) = super::http::client().get("https://open.spotify.com/search").send().await {
        if let Ok(html) = html.text().await {
            let script = Regex::new(r#"https://open\.spotifycdn\.com/cdn/build/web-player/web-player\.[0-9a-f]+\.js"#)
                .unwrap()
                .find(&html)
                .map(|m| m.as_str().to_owned());
            if let Some(url) = script {
                if let Ok(js) = super::http::client().get(url).send().await {
                    if let Ok(js) = js.text().await {
                        let re = Regex::new(r#""([A-Za-z]+)","query","([0-9a-f]{64})""#).unwrap();
                        for c in re.captures_iter(&js) {
                            found.push((c[1].to_owned(), c[2].to_owned()));
                        }
                    }
                }
            }
        }
    }
    for (o, h) in KNOWN_HASHES {
        if !found.iter().any(|(fo, _)| fo == o) {
            found.push(((*o).to_owned(), (*h).to_owned()));
        }
    }
    let hash = found.iter().find(|(o, _)| o == op).map(|(_, h)| h.clone()).unwrap_or_default();
    *HASHES.lock().unwrap() = Some((found, Instant::now()));
    hash
}

async fn gql(token: &str, op: &str, variables: Value) -> Result<Value> {
    let hash = query_hash(op).await;
    let body = serde_json::json!({
        "variables": variables,
        "operationName": op,
        "extensions": {"persistedQuery": {"version": 1, "sha256Hash": hash}},
    });
    let v = send_json(
        "Spotify",
        super::http::client()
            .post("https://api-partner.spotify.com/pathfinder/v1/query")
            .header("App-Platform", "WebPlayer")
            .header("Origin", "https://open.spotify.com")
            .header("Referer", "https://open.spotify.com/")
            .bearer_auth(token)
            .json(&body),
    )
    .await?;
    if v.get("data").is_none() {
        if let Some(errors) = v.get("errors") {
            bail!("Spotify GraphQL {op}: {errors}");
        }
    }
    Ok(v)
}

fn gql_track(t: &Value, album_name: Option<String>) -> TrackCandidate {
    let artists = array_at(t, "/artists/items")
        .iter()
        .chain(array_at(t, "/firstArtist/items"))
        .chain(array_at(t, "/otherArtists/items"))
        .filter_map(|a| str_at(a, "/profile/name"))
        .collect::<Vec<_>>();
    let mut unique: Vec<String> = Vec::new();
    for a in artists {
        if !unique.contains(&a) {
            unique.push(a);
        }
    }
    TrackCandidate {
        provider: ProviderId::Spotify,
        id: str_at(t, "/uri").map(|u| u.rsplit(':').next().unwrap_or_default().to_owned()).unwrap_or_default(),
        title: str_at(t, "/name").unwrap_or_default(),
        artist: unique.join(", "),
        album: str_at(t, "/albumOfTrack/name").or(album_name),
        duration: f64_at(t, "/duration/totalMilliseconds").map(|ms| ms / 1000.0),
        track_number: u32_at(t, "/trackNumber"),
        disc_number: u32_at(t, "/discNumber"),
        has_synced: None,
        has_plain: None,
        instrumental: false,
    }
}

async fn gql_search_uris(token: &str, term: &str, section: &str) -> Result<Vec<String>> {
    let v = gql(token, "assistedCurationSearch", serde_json::json!({"term": term, "offset": 0, "limit": 10})).await?;
    let items = array_at(&v, &format!("/data/searchV2/{section}/items"));
    Ok(items
        .iter()
        .filter_map(|i| str_at(i, "/item/data/uri").or_else(|| str_at(i, "/data/uri")))
        .collect())
}

/// Run several GraphQL lookups concurrently.
async fn gql_many(token: &str, op: &'static str, vars: Vec<Value>) -> Vec<Value> {
    let mut set = tokio::task::JoinSet::new();
    for (i, v) in vars.into_iter().enumerate() {
        let token = token.to_owned();
        set.spawn(async move { (i, gql(&token, op, v).await) });
    }
    let mut out: Vec<(usize, Value)> = Vec::new();
    while let Some(Ok((i, r))) = set.join_next().await {
        if let Ok(v) = r {
            out.push((i, v));
        }
    }
    out.sort_by_key(|(i, _)| *i);
    out.into_iter().map(|(_, v)| v).collect()
}

// ---- Public operations ----------------------------------------------------------

pub async fn search_tracks(ctx: &ProviderContext, title: &str, artist: &str) -> Result<Vec<TrackCandidate>> {
    if let Some(token) = dev_app_token(ctx).await? {
        let q = format!("track:{title} artist:{artist}");
        let v = web_api(&token, "/search", &[("q", &q), ("type", "track"), ("limit", "15")]).await?;
        return Ok(array_at(&v, "/tracks/items").iter().map(|t| track_to_candidate(t, None)).collect());
    }
    let token = token(ctx).await?;
    let uris = gql_search_uris(&token, &format!("{title} {artist}"), "tracksV2").await?;
    let vars = uris.into_iter().take(8).map(|uri| serde_json::json!({"uri": uri})).collect();
    Ok(gql_many(&token, "getTrack", vars)
        .await
        .iter()
        .filter_map(|v| v.pointer("/data/trackUnion"))
        .map(|t| gql_track(t, None))
        .filter(|c| !c.id.is_empty())
        .collect())
}

pub async fn search_albums(ctx: &ProviderContext, album: &str, artist: &str) -> Result<Vec<AlbumCandidate>> {
    if let Some(token) = dev_app_token(ctx).await? {
        let q = format!("album:{album} artist:{artist}");
        let v = web_api(&token, "/search", &[("q", &q), ("type", "album"), ("limit", "20")]).await?;
        return Ok(array_at(&v, "/albums/items")
            .iter()
            .map(|a| AlbumCandidate {
                provider: ProviderId::Spotify,
                id: str_at(a, "/id").unwrap_or_default(),
                title: str_at(a, "/name").unwrap_or_default(),
                artist: join_names(a, "/artists", "name").unwrap_or_default(),
                track_count: u32_at(a, "/total_tracks"),
                track_count_partial: false,
                year: str_at(a, "/release_date").map(|d| d.chars().take(4).collect()),
            })
            .collect());
    }
    let token = token(ctx).await?;
    let uris = gql_search_uris(&token, &format!("{album} {artist}"), "albumsV2").await?;
    let vars = uris
        .into_iter()
        .take(8)
        .map(|uri| serde_json::json!({"uri": uri, "locale": "", "offset": 0, "limit": 1}))
        .collect();
    Ok(gql_many(&token, "getAlbum", vars)
        .await
        .iter()
        .filter_map(|v| v.pointer("/data/albumUnion"))
        .map(|a| AlbumCandidate {
            provider: ProviderId::Spotify,
            id: str_at(a, "/uri").map(|u| u.rsplit(':').next().unwrap_or_default().to_owned()).unwrap_or_default(),
            title: str_at(a, "/name").unwrap_or_default(),
            artist: array_at(a, "/artists/items")
                .iter()
                .filter_map(|x| str_at(x, "/profile/name"))
                .collect::<Vec<_>>()
                .join(", "),
            track_count: u32_at(a, "/tracksV2/totalCount"),
            track_count_partial: false,
            year: str_at(a, "/date/year"),
        })
        .filter(|a| !a.id.is_empty())
        .collect())
}

pub async fn album_tracks(ctx: &ProviderContext, album_id: &str) -> Result<Vec<TrackCandidate>> {
    if let Some(token) = dev_app_token(ctx).await? {
        let album = web_api(&token, &format!("/albums/{album_id}"), &[]).await?;
        let name = str_at(&album, "/name");
        let mut tracks: Vec<TrackCandidate> = array_at(&album, "/tracks/items")
            .iter()
            .map(|t| track_to_candidate(t, name.clone()))
            .collect();
        let mut next = str_at(&album, "/tracks/next");
        while let Some(url) = next {
            let page = send_json("Spotify", super::http::client().get(url).bearer_auth(&token)).await?;
            tracks.extend(array_at(&page, "/items").iter().map(|t| track_to_candidate(t, name.clone())));
            next = str_at(&page, "/next");
        }
        return Ok(tracks);
    }
    let token = token(ctx).await?;
    let uri = format!("spotify:album:{album_id}");
    let mut tracks = Vec::new();
    let mut offset = 0u32;
    loop {
        let v = gql(&token, "getAlbum", serde_json::json!({"uri": uri, "locale": "", "offset": offset, "limit": 50})).await?;
        let name = str_at(&v, "/data/albumUnion/name");
        let items = array_at(&v, "/data/albumUnion/tracksV2/items");
        tracks.extend(items.iter().filter_map(|i| i.get("track")).map(|t| gql_track(t, name.clone())));
        let total = u32_at(&v, "/data/albumUnion/tracksV2/totalCount").unwrap_or(0);
        offset += 50;
        if items.is_empty() || offset >= total {
            break;
        }
    }
    Ok(tracks)
}

// ---- Developer app login (Authorization Code + PKCE, no client secret) -------

fn random_verifier() -> String {
    let mut bytes = [0u8; 48];
    for b in bytes.iter_mut() {
        *b = fastrand::u8(..);
    }
    data_encoding::BASE64URL_NOPAD.encode(&bytes)
}

fn challenge(verifier: &str) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, verifier.as_bytes());
    data_encoding::BASE64URL_NOPAD.encode(digest.as_ref())
}

/// Authorization URL + local listener for the redirect. Returns the URL to open
/// and a future resolving to the authorization code.
pub async fn pkce_login(
    client_id: &str,
    redirect_uri: &str,
    open_url: impl FnOnce(&str),
) -> Result<(String, String)> {
    let redirect: reqwest::Url = redirect_uri.parse().context("Invalid Spotify redirect URI")?;
    let host = redirect.host_str().unwrap_or("127.0.0.1").to_owned();
    if host != "127.0.0.1" && host != "localhost" && host != "[::1]" {
        bail!("The Spotify redirect URI must point to this computer (http://127.0.0.1:PORT/...)");
    }
    let port = redirect.port().unwrap_or(80);
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .with_context(|| format!("Cannot listen on port {port} for the Spotify login"))?;

    let verifier = random_verifier();
    let state = random_verifier();
    let mut auth = reqwest::Url::parse("https://accounts.spotify.com/authorize").unwrap();
    auth.query_pairs_mut()
        .append_pair("client_id", client_id)
        .append_pair("response_type", "code")
        .append_pair("redirect_uri", redirect_uri)
        .append_pair("code_challenge_method", "S256")
        .append_pair("code_challenge", &challenge(&verifier))
        .append_pair("state", &state);
    open_url(auth.as_str());

    let code = tokio::time::timeout(Duration::from_secs(300), async {
        loop {
            let (mut stream, _) = listener.accept().await?;
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let mut buf = vec![0u8; 8192];
            let n = stream.read(&mut buf).await.unwrap_or(0);
            let request = String::from_utf8_lossy(&buf[..n]).to_string();
            let path = request.split_whitespace().nth(1).unwrap_or("/").to_owned();
            let url = reqwest::Url::parse(&format!("http://localhost{path}")).ok();
            let param = |k: &str| {
                url.as_ref()
                    .and_then(|u| u.query_pairs().find(|(key, _)| key == k).map(|(_, v)| v.into_owned()))
            };
            let (code, error) = (param("code"), param("error"));
            if code.is_none() && error.is_none() {
                let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n").await;
                continue;
            }
            let ok = code.is_some() && param("state").as_deref() == Some(state.as_str());
            let body = if ok {
                "<html><body style='font-family:sans-serif'><h2>LRCGet++: Spotify connected.</h2>You can close this tab.</body></html>"
            } else {
                "<html><body style='font-family:sans-serif'><h2>LRCGet++: Spotify login failed.</h2>You can close this tab and retry.</body></html>"
            };
            let _ = stream
                .write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes())
                .await;
            if ok {
                return Ok::<String, anyhow::Error>(code.unwrap());
            }
            bail!("Spotify login refused: {}", error.unwrap_or_else(|| "state mismatch".into()));
        }
    })
    .await
    .map_err(|_| anyhow!("Spotify login timed out (5 minutes)"))??;

    Ok((code, verifier))
}

/// Exchange the authorization code: returns (access, refresh, expires_at).
pub async fn pkce_exchange(client_id: &str, redirect_uri: &str, code: &str, verifier: &str) -> Result<(String, String, i64)> {
    let v = send_json(
        "Spotify",
        super::http::client().post("https://accounts.spotify.com/api/token").form(&[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", redirect_uri),
            ("client_id", client_id),
            ("code_verifier", verifier),
        ]),
    )
    .await?;
    Ok((
        str_at(&v, "/access_token").context("Spotify: no access token")?,
        str_at(&v, "/refresh_token").context("Spotify: no refresh token")?,
        now_secs() + f64_at(&v, "/expires_in").unwrap_or(3600.0) as i64,
    ))
}

/// Headers of the Spotify web player (same set as multiplatform-lyric-downloader).
fn web_player_headers(builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    builder
        .header("User-Agent", BROWSER_UA)
        .header("Accept", "application/json")
        .header("Accept-Language", "en-US,en;q=0.9")
        .header("Referer", "https://open.spotify.com/")
        .header("Origin", "https://open.spotify.com")
        .header("Sec-Fetch-Dest", "empty")
        .header("Sec-Fetch-Mode", "cors")
        .header("Sec-Fetch-Site", "same-origin")
        .header("App-Platform", "WebPlayer")
        .header("Spotify-App-Version", "1.2.46.25.g21775a4b")
}

pub async fn fetch_lyrics(ctx: &ProviderContext, id: &str) -> Result<FetchedLyrics> {
    let id = id.rsplit(':').next().unwrap_or(id);
    let url = format!("https://spclient.wg.spotify.com/color-lyrics/v2/track/{id}?format=json&vocalRemoval=false&market=from_token");

    let Some(token) = pasted_token(ctx)? else {
        bail!(
            "{TOKEN_EXPIRED_MARKER} Spotify lyrics need a token from the web player (about one hour validity): paste it in LRCGet++ settings"
        );
    };
    let response = web_player_headers(super::http::client().get(&url))
        .bearer_auth(&token)
        .send()
        .await
        .map_err(|e| anyhow!("Spotify: network error: {}", e.without_url()))?;
    match response.status().as_u16() {
        401 => {
            ctx.update_settings(|s| s.spotify_auth_token_expires_at = 0);
            bail!("{TOKEN_EXPIRED_MARKER} Spotify rejected the token (expired): paste a new one");
        }
        403 => bail!("{TOKEN_EXPIRED_MARKER} Spotify refused the token (403): copy a fresh one from the web player"),
        404 => return Ok(FetchedLyrics::default()), // no lyrics for this track
        429 => bail!("Spotify: rate limited, retry in a minute"),
        s if s >= 400 => bail!("Spotify lyrics: HTTP {s}"),
        _ => {}
    }
    let v: Value = response.json().await?;
    Ok(parse_color_lyrics(&v))
}

fn parse_color_lyrics(v: &Value) -> FetchedLyrics {
    let synced = str_at(v, "/lyrics/syncType").as_deref() == Some("LINE_SYNCED");
    let mut plain = Vec::new();
    let mut lrc = Vec::new();
    for line in array_at(v, "/lyrics/lines") {
        let words = str_at(line, "/words").unwrap_or_default();
        let words = if words == "♪" { String::new() } else { words };
        let start = f64_at(line, "/startTimeMs").unwrap_or(0.0) as i64;
        lrc.push(format!("{}{}", super::format_lrc_timestamp(start), words));
        plain.push(words);
    }
    FetchedLyrics {
        synced: if synced && !lrc.is_empty() { Some(lrc.join("\n")) } else { None },
        plain: if plain.iter().all(|l| l.is_empty()) { None } else { Some(plain.join("\n")) },
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_color_lyrics() {
        let v = serde_json::json!({"lyrics": {"syncType": "LINE_SYNCED", "lines": [
            {"startTimeMs": "45330", "words": "In pitch dark"},
            {"startTimeMs": "49300", "words": "♪"},
            {"startTimeMs": "51000", "words": "I go walking"}
        ]}});
        let l = parse_color_lyrics(&v);
        assert_eq!(l.synced.as_deref(), Some("[00:45.33]In pitch dark\n[00:49.30]\n[00:51.00]I go walking"));
        let unsynced = parse_color_lyrics(&serde_json::json!({"lyrics": {"syncType": "UNSYNCED", "lines": [{"startTimeMs": "0", "words": "a"}]}}));
        assert!(unsynced.synced.is_none());
        assert_eq!(unsynced.plain.as_deref(), Some("a"));
    }

    #[test]
    fn pkce_challenge_matches_rfc7636_example() {
        // RFC 7636 appendix B
        assert_eq!(
            challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }
}
