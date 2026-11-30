//! Tauri commands added by LRCGet++ (multi-provider search, album matching,
//! Whisper AI sync) plus the bulk-download fallback chain.

use crate::persistent_entities::PersistentTrack;
use crate::providers::matching::{self, LocalTrackRef, ScoredCandidate};
use crate::providers::{
    self, AlbumCandidate, AlbumMatchRow, FetchedLyrics, ProviderContext, ProviderId, ProviderInfo,
};
use crate::settings_store::{self, PlusSettings};
use crate::state::ServiceAccess;
use crate::{db, export, lyricsfile, whisper_sync};
use serde::Serialize;
use std::path::Path;
use tauri::{AppHandle, Emitter};

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

fn load_settings(app: &AppHandle) -> Result<PlusSettings, String> {
    app.db(settings_store::get_settings).map_err(err)
}

fn load_ctx(app: &AppHandle) -> Result<ProviderContext, String> {
    let settings = load_settings(app)?;
    let config = app.db(db::get_config).map_err(err)?;
    Ok(ProviderContext::new(settings, config.lrclib_instance))
}

/// Persist token refreshes made by providers (TIDAL). Only the token fields are
/// merged into the *current* stored settings, so changes the user saved while a
/// long operation was running are not overwritten by the stale snapshot.
fn persist(app: &AppHandle, ctx: &ProviderContext) {
    let Some(refreshed) = ctx.take_dirty_settings() else { return };
    let result = app.db(|db| {
        let mut current = settings_store::get_settings(db)?;
        current.tidal_access_token = refreshed.tidal_access_token.clone();
        current.tidal_refresh_token = refreshed.tidal_refresh_token.clone();
        current.tidal_expires_at = refreshed.tidal_expires_at;
        if !refreshed.tidal_country_code.is_empty() {
            current.tidal_country_code = refreshed.tidal_country_code.clone();
        }
        current.spotify_access_token = refreshed.spotify_access_token.clone();
        current.spotify_refresh_token = refreshed.spotify_refresh_token.clone();
        current.spotify_expires_at = refreshed.spotify_expires_at;
        if refreshed.spotify_auth_token_expires_at == 0 && refreshed.spotify_auth_token == current.spotify_auth_token {
            current.spotify_auth_token_expires_at = 0;
        }
        settings_store::set_settings(&current, db)
    });
    if let Err(e) = result {
        eprintln!("Failed to persist LRCGet++ token refresh: {e}");
    }
}

fn local_ref(track: &PersistentTrack) -> LocalTrackRef {
    LocalTrackRef {
        track_id: track.id,
        title: track.title.clone(),
        artist: track.artist_name.clone(),
        album: track.album_name.clone(),
        duration: track.duration,
        track_number: track.track_number,
        file_name: track.file_name.clone(),
    }
}

// ---- Settings --------------------------------------------------------------

#[tauri::command]
pub async fn get_plus_settings(app_handle: AppHandle) -> Result<PlusSettings, String> {
    load_settings(&app_handle)
}

#[tauri::command]
pub async fn set_plus_settings(settings: PlusSettings, app_handle: AppHandle) -> Result<PlusSettings, String> {
    app_handle
        .db(|db| settings_store::set_settings(&settings, db))
        .map_err(err)?;
    load_settings(&app_handle)
}

#[tauri::command]
pub async fn list_lyrics_providers(app_handle: AppHandle) -> Result<Vec<ProviderInfo>, String> {
    Ok(providers::provider_infos(&load_settings(&app_handle)?))
}

// ---- Search / match --------------------------------------------------------

#[tauri::command]
pub async fn provider_search_tracks(
    provider: ProviderId,
    title: String,
    artist: String,
    album: String,
    duration: Option<f64>,
    app_handle: AppHandle,
) -> Result<Vec<ScoredCandidate>, String> {
    let ctx = load_ctx(&app_handle)?;
    let result = providers::search_tracks(provider, &ctx, &title, &artist, &album, duration).await;
    persist(&app_handle, &ctx);
    let candidates = result.map_err(err)?;
    let reference = LocalTrackRef {
        track_id: 0,
        title,
        artist,
        album: album.clone(),
        duration: duration.unwrap_or(0.0),
        track_number: None,
        file_name: String::new(),
    };
    Ok(matching::rank(&reference, &candidates, Some(album.as_str())))
}

#[tauri::command]
pub async fn provider_search_albums(
    provider: ProviderId,
    album: String,
    artist: String,
    app_handle: AppHandle,
) -> Result<Vec<AlbumCandidate>, String> {
    let ctx = load_ctx(&app_handle)?;
    let result = providers::search_albums(provider, &ctx, &album, &artist).await;
    persist(&app_handle, &ctx);
    result.map_err(err)
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct AlbumMatchProgress {
    done: usize,
    total: usize,
}

#[tauri::command]
pub async fn provider_match_album(
    provider: ProviderId,
    album_id: i64,
    album_name: String,
    artist_name: String,
    remote_album_id: Option<String>,
    app_handle: AppHandle,
) -> Result<Vec<AlbumMatchRow>, String> {
    let tracks = app_handle.db(|db| db::get_album_tracks(album_id, db)).map_err(err)?;
    let locals: Vec<LocalTrackRef> = tracks.iter().map(local_ref).collect();
    let ctx = load_ctx(&app_handle)?;
    let emitter = app_handle.clone();
    let result = providers::album_match(
        provider,
        &ctx,
        &locals,
        &album_name,
        &artist_name,
        remote_album_id.as_deref().filter(|id| !id.is_empty()),
        move |done, total| {
            let _ = emitter.emit("album-match-progress", AlbumMatchProgress { done, total });
        },
    )
    .await;
    persist(&app_handle, &ctx);
    result.map_err(err)
}

#[tauri::command]
pub async fn provider_fetch_lyrics(
    provider: ProviderId,
    candidate_id: String,
    app_handle: AppHandle,
) -> Result<FetchedLyrics, String> {
    let ctx = load_ctx(&app_handle)?;
    let result = providers::fetch_lyrics(provider, &ctx, &candidate_id).await;
    persist(&app_handle, &ctx);
    result.map_err(err)
}

// ---- Saving ----------------------------------------------------------------

/// Build the lyricsfile document for a track from fetched lyrics.
fn build_track_lyricsfile(track: &PersistentTrack, lyrics: &FetchedLyrics) -> Result<String, String> {
    if let Some(content) = lyrics.lyricsfile.as_ref().filter(|c| !c.trim().is_empty()) {
        if lyricsfile::parse_lyricsfile(content).is_ok() {
            return Ok(content.clone());
        }
    }
    let synced = if lyrics.has_synced() {
        lyrics.synced.clone()
    } else if lyrics.instrumental && !lyrics.has_plain() {
        Some(lyricsfile::INSTRUMENTAL_LRC.to_owned())
    } else {
        None
    };
    lyricsfile::build_lyricsfile(
        &lyricsfile::LyricsfileTrackMetadata::new(
            &track.title,
            &track.album_name,
            &track.artist_name,
            track.duration,
        ),
        lyrics.plain.as_deref(),
        synced.as_deref(),
    )
    .ok_or_else(|| "No lyrics to save".to_owned())
}

/// Save into the library and (optionally) write sidecar files named after the audio file:
/// `<track>.lrc` when synced lyrics exist, `<track>.txt` for plain-only lyrics.
fn save_and_export(
    app: &AppHandle,
    track: &PersistentTrack,
    content: &str,
    export_sidecar: bool,
) -> Result<Vec<String>, String> {
    app.db(|db| {
        db::upsert_lyricsfile_for_track(
            track.id,
            &track.title,
            &track.album_name,
            &track.artist_name,
            track.duration,
            content,
            db,
        )
    })
    .map_err(err)?;
    let _ = app.emit("reload-track-id", track.id);

    let mut notes = Vec::new();
    if export_sidecar {
        let parsed = lyricsfile::parse_lyricsfile(content).map_err(err)?;
        let config = app.db(db::get_config).map_err(err)?;
        let mut formats = vec![export::ExportFormat::Txt, export::ExportFormat::Lrc];
        if config.export_embedded {
            formats.push(export::ExportFormat::Embedded);
        }
        let embed_allowed = config.try_embed_lyrics;
        for result in export::export_track_with_embed_gate(track, &parsed, &formats, || embed_allowed) {
            match result.status {
                export::ExportStatus::Success => {
                    if let Some(path) = result.path {
                        notes.push(format!("saved {}", path.display()));
                    }
                }
                export::ExportStatus::Error(e) => notes.push(format!("{:?} export failed: {e}", result.format)),
                export::ExportStatus::Skipped(_) => {}
            }
        }
    }
    Ok(notes)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyResult {
    pub message: String,
    pub has_synced: bool,
    pub has_plain: bool,
    pub instrumental: bool,
    pub notes: Vec<String>,
}

#[tauri::command]
pub async fn provider_apply_lyrics(
    track_id: i64,
    provider: ProviderId,
    candidate_id: String,
    export_sidecar: bool,
    app_handle: AppHandle,
) -> Result<ApplyResult, String> {
    let track = app_handle.db(|db| db::get_track_by_id(track_id, db)).map_err(err)?;
    let ctx = load_ctx(&app_handle)?;
    let result = providers::fetch_lyrics(provider, &ctx, &candidate_id).await;
    persist(&app_handle, &ctx);
    let lyrics = result.map_err(err)?;
    if lyrics.is_empty() {
        return Err(format!("{} returned no lyrics for this track", provider.name()));
    }
    let content = build_track_lyricsfile(&track, &lyrics)?;
    let notes = save_and_export(&app_handle, &track, &content, export_sidecar)?;
    let kind = if lyrics.has_synced() {
        "Synced lyrics"
    } else if lyrics.has_plain() {
        "Plain lyrics"
    } else {
        "Instrumental marker"
    };
    Ok(ApplyResult {
        message: format!("{kind} saved from {}", provider.name()),
        has_synced: lyrics.has_synced(),
        has_plain: lyrics.has_plain(),
        instrumental: lyrics.instrumental,
        notes,
    })
}

/// Save lyrics produced on the frontend (AI sync preview) for a track.
#[tauri::command]
pub async fn save_generated_lyrics(
    track_id: i64,
    plain: Option<String>,
    synced: Option<String>,
    export_sidecar: bool,
    app_handle: AppHandle,
) -> Result<Vec<String>, String> {
    let track = app_handle.db(|db| db::get_track_by_id(track_id, db)).map_err(err)?;
    let lyrics = FetchedLyrics { synced, plain, ..Default::default() }.normalized();
    let content = build_track_lyricsfile(&track, &lyrics)?;
    save_and_export(&app_handle, &track, &content, export_sidecar)
}

// ---- TIDAL login -----------------------------------------------------------

#[tauri::command]
pub async fn tidal_login_start(app_handle: AppHandle) -> Result<providers::tidal::DeviceLogin, String> {
    let settings = load_settings(&app_handle)?;
    providers::tidal::start_device_login(&settings).await.map_err(err)
}

#[tauri::command]
pub async fn tidal_login_poll(device_code: String, app_handle: AppHandle) -> Result<bool, String> {
    let mut settings = load_settings(&app_handle)?;
    let done = providers::tidal::poll_device_login(&mut settings, &device_code)
        .await
        .map_err(err)?;
    if done {
        app_handle
            .db(|db| settings_store::set_settings(&settings, db))
            .map_err(err)?;
    }
    Ok(done)
}

#[tauri::command]
pub async fn tidal_logout(app_handle: AppHandle) -> Result<PlusSettings, String> {
    let mut settings = load_settings(&app_handle)?;
    settings.tidal_access_token.clear();
    settings.tidal_refresh_token.clear();
    settings.tidal_expires_at = 0;
    app_handle
        .db(|db| settings_store::set_settings(&settings, db))
        .map_err(err)?;
    Ok(settings)
}

// ---- Spotify developer app login ----------------------------------------------

/// Log in with the user's own Spotify developer app (Authorization Code + PKCE).
/// Opens the browser and waits (max 5 min) for the redirect on the local port.
#[tauri::command]
pub async fn spotify_login(client_id: String, redirect_uri: String, app_handle: AppHandle) -> Result<PlusSettings, String> {
    let client_id = client_id.trim().to_owned();
    let redirect_uri = redirect_uri.trim().to_owned();
    if client_id.is_empty() {
        return Err("Enter the Client ID of your Spotify developer app first".into());
    }
    let opener = app_handle.clone();
    let (code, verifier) = providers::spotify::pkce_login(&client_id, &redirect_uri, move |url| {
        use tauri_plugin_shell::ShellExt;
        #[allow(deprecated)]
        let _ = opener.shell().open(url, None);
    })
    .await
    .map_err(err)?;
    let (access, refresh, expires_at) = providers::spotify::pkce_exchange(&client_id, &redirect_uri, &code, &verifier)
        .await
        .map_err(err)?;
    let mut settings = load_settings(&app_handle)?;
    settings.spotify_client_id = client_id;
    settings.spotify_redirect_uri = redirect_uri;
    settings.spotify_access_token = access;
    settings.spotify_refresh_token = refresh;
    settings.spotify_expires_at = expires_at;
    app_handle.db(|db| settings_store::set_settings(&settings, db)).map_err(err)?;
    load_settings(&app_handle)
}

/// Store a Spotify web-player Bearer token (valid ~1 hour from now).
#[tauri::command]
pub async fn set_spotify_auth_token(token: String, app_handle: AppHandle) -> Result<PlusSettings, String> {
    let token = token.trim().trim_start_matches("Bearer ").trim().to_owned();
    if token.len() < 50 || token.contains(char::is_whitespace) {
        return Err("This doesn't look like a Spotify token: copy the value after \"Bearer \" (it starts with BQ...)".into());
    }
    let mut settings = load_settings(&app_handle)?;
    settings.spotify_auth_token = token;
    settings.spotify_auth_token_expires_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64 + 3600)
        .unwrap_or(0);
    app_handle.db(|db| settings_store::set_settings(&settings, db)).map_err(err)?;
    Ok(settings)
}

#[tauri::command]
pub async fn spotify_logout(app_handle: AppHandle) -> Result<PlusSettings, String> {
    let mut settings = load_settings(&app_handle)?;
    settings.spotify_access_token.clear();
    settings.spotify_refresh_token.clear();
    settings.spotify_expires_at = 0;
    app_handle.db(|db| settings_store::set_settings(&settings, db)).map_err(err)?;
    Ok(settings)
}

// ---- Whisper ---------------------------------------------------------------

#[tauri::command]
pub async fn whisper_list_models(app_handle: AppHandle) -> Result<Vec<whisper_sync::WhisperModelInfo>, String> {
    whisper_sync::list_models(&app_handle).map_err(err)
}

#[tauri::command]
pub async fn whisper_download_model(model_id: String, app_handle: AppHandle) -> Result<(), String> {
    whisper_sync::download_model(&app_handle, &model_id).await.map_err(err)?;
    Ok(())
}

#[tauri::command]
pub async fn whisper_delete_model(model_id: String, app_handle: AppHandle) -> Result<(), String> {
    whisper_sync::delete_model(&app_handle, &model_id).map_err(err)
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PlainLyricsSource {
    pub plain: String,
    pub source: String,
}

/// Find plain lyrics for a track: library first, then LRCLIB, the fallback providers and Genius.
async fn find_plain(app: &AppHandle, track: &PersistentTrack, ctx: &ProviderContext) -> Option<PlainLyricsSource> {
    if let Some(content) = &track.lyricsfile {
        if let Ok(parsed) = lyricsfile::parse_lyricsfile(content) {
            if let Some(plain) = parsed.plain_lyrics.filter(|p| !p.trim().is_empty()) {
                return Some(PlainLyricsSource { plain, source: "library".into() });
            }
        }
    }
    let settings = ctx.settings();
    let mut order = vec![ProviderId::Lrclib];
    order.extend(settings.fallback_providers.iter().copied());
    if settings.genius_plain_fallback && !order.contains(&ProviderId::Genius) {
        order.push(ProviderId::Genius);
    }
    let local = local_ref(track);
    for provider in order {
        match providers::best_match_lyrics(provider, ctx, &local).await {
            Ok(Some((_, lyrics))) => {
                if let Some(plain) = lyrics.plain.filter(|p| !p.trim().is_empty()) {
                    persist(app, ctx);
                    return Some(PlainLyricsSource { plain, source: provider.name().to_owned() });
                }
            }
            Ok(None) => {}
            Err(e) => eprintln!("[find_plain] {}: {e}", provider.name()),
        }
    }
    persist(app, ctx);
    None
}

#[tauri::command]
pub async fn find_plain_lyrics(track_id: i64, app_handle: AppHandle) -> Result<Option<PlainLyricsSource>, String> {
    let track = app_handle.db(|db| db::get_track_by_id(track_id, db)).map_err(err)?;
    let ctx = load_ctx(&app_handle)?;
    Ok(find_plain(&app_handle, &track, &ctx).await)
}

fn transcribe_options(app: &AppHandle, settings: &PlusSettings, prompt: &str) -> Result<whisper_sync::TranscribeOptions, String> {
    Ok(whisper_sync::TranscribeOptions {
        model_path: whisper_sync::model_path(app, &settings.whisper_model).map_err(err)?,
        language: Some(settings.whisper_language.trim().to_lowercase())
            .filter(|l| !l.is_empty() && l != "auto")
            .or_else(|| whisper_sync::detect_language(prompt)),
        threads: settings.whisper_threads,
        prompt: String::new(),
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiSyncResult {
    pub lrc: String,
    pub plain: String,
    pub plain_source: String,
    pub matched_percent: f64,
    pub interpolated_lines: usize,
    pub total_lines: usize,
}

#[tauri::command]
pub async fn ai_sync_track(
    track_id: i64,
    plain_lyrics: Option<String>,
    app_handle: AppHandle,
) -> Result<AiSyncResult, String> {
    let track = app_handle.db(|db| db::get_track_by_id(track_id, db)).map_err(err)?;
    let ctx = load_ctx(&app_handle)?;
    let source = match plain_lyrics.filter(|p| !p.trim().is_empty()) {
        Some(plain) => PlainLyricsSource { plain, source: "provided".into() },
        None => find_plain(&app_handle, &track, &ctx)
            .await
            .ok_or("No plain lyrics found for this track (library, LRCLIB, fallback providers, Genius)")?,
    };
    let settings = ctx.settings();
    let options = transcribe_options(&app_handle, &settings, &source.plain)?;
    let result = whisper_sync::sync_file(
        &app_handle,
        Some(track.id),
        Path::new(&track.file_path),
        &source.plain,
        track.duration,
        options,
    )
    .await
    .map_err(err)?;
    Ok(AiSyncResult {
        lrc: result.lrc,
        plain: source.plain,
        plain_source: source.source,
        matched_percent: result.matched_percent,
        interpolated_lines: result.interpolated_lines,
        total_lines: result.total_lines,
    })
}

// ---- Bulk download fallback --------------------------------------------------

/// Minimum share of matched words for an automatic (unreviewed) AI sync.
const AUTO_AI_SYNC_MIN_MATCH: f64 = 35.0;

/// Called by `download_lyrics` when LRCLIB has no synced lyrics.
/// Returns the lyricsfile to save and a log message, or `None` to keep LRCLIB's result.
pub async fn bulk_fallback(
    app: &AppHandle,
    track: &PersistentTrack,
    lrclib_plain: Option<String>,
) -> Option<(String, String)> {
    let ctx = load_ctx(app).ok()?;
    let settings = ctx.settings();
    let local = local_ref(track);

    let mut plain: Option<(String, String)> = lrclib_plain.map(|p| (p, "LRCLIB".to_owned()));
    for &provider in &settings.fallback_providers {
        match providers::best_match_lyrics(provider, &ctx, &local).await {
            Ok(Some((scored, lyrics))) => {
                if lyrics.has_synced() || (lyrics.instrumental && !lyrics.has_plain()) {
                    persist(app, &ctx);
                    let content = build_track_lyricsfile(track, &lyrics).ok()?;
                    let what = if lyrics.has_synced() { "Synced lyrics" } else { "Instrumental marker" };
                    return Some((
                        content,
                        format!(
                            "{what} downloaded from {} (title {:.0}%, duration {})",
                            provider.name(),
                            scored.title_match,
                            scored
                                .duration_match
                                .map(|d| format!("{d:.0}%"))
                                .unwrap_or_else(|| "n/a".into())
                        ),
                    ));
                }
                if plain.is_none() {
                    if let Some(p) = lyrics.plain.clone() {
                        plain = Some((p, provider.name().to_owned()));
                    }
                }
                if !settings.prefer_synced {
                    break;
                }
            }
            Ok(None) => {}
            Err(e) => {
                let text = e.to_string();
                if text.contains(providers::spotify::TOKEN_EXPIRED_MARKER) {
                    let _ = app.emit("spotify-token-expired", text.clone());
                }
                eprintln!("[fallback] {} failed for {}: {text}", provider.name(), track.title)
            }
        }
    }

    if plain.is_none() && settings.genius_plain_fallback {
        if let Ok(Some((_, lyrics))) = providers::best_match_lyrics(ProviderId::Genius, &ctx, &local).await {
            plain = lyrics.plain.map(|p| (p, ProviderId::Genius.name().to_owned()));
        }
    }
    persist(app, &ctx);
    let (plain_text, plain_source) = plain?;

    if settings.auto_ai_sync {
        if let Ok(options) = transcribe_options(app, &settings, &plain_text) {
            if options.model_path.is_file() {
                match whisper_sync::sync_file(
                    app,
                    Some(track.id),
                    Path::new(&track.file_path),
                    &plain_text,
                    track.duration,
                    options,
                )
                .await
                {
                    Ok(result) if result.matched_percent >= AUTO_AI_SYNC_MIN_MATCH => {
                        let lyrics = FetchedLyrics {
                            synced: Some(result.lrc),
                            plain: Some(plain_text.clone()),
                            ..Default::default()
                        }
                        .normalized();
                        if let Ok(content) = build_track_lyricsfile(track, &lyrics) {
                            return Some((
                                content,
                                format!(
                                    "AI-synced with Whisper ({:.0}% words matched, plain lyrics from {plain_source})",
                                    result.matched_percent
                                ),
                            ));
                        }
                    }
                    Ok(result) => eprintln!(
                        "[fallback] AI sync rejected for {} ({:.0}% matched)",
                        track.title, result.matched_percent
                    ),
                    Err(e) => eprintln!("[fallback] AI sync failed for {}: {e}", track.title),
                }
            }
        }
    }

    if plain_source == "LRCLIB" {
        return None; // caller saves LRCLIB's plain lyrics as before
    }
    let lyrics = FetchedLyrics { plain: Some(plain_text), ..Default::default() }.normalized();
    let content = build_track_lyricsfile(track, &lyrics).ok()?;
    Some((content, format!("Plain lyrics downloaded from {plain_source}")))
}
