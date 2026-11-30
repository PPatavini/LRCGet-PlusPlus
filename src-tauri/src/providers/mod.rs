//! LRCGet++ multi-provider lyrics fetching.
//!
//! Every provider exposes the same four operations (track search, album search,
//! album tracklist, lyrics fetch). Providers without a real album API are
//! handled by the generic "per-track with album hint" strategy in
//! `album_match`. The lyrics-related request flows are re-implemented from the
//! OrpheusDL modules (Musixmatch, Genius, Deezer, Spotify, Apple Music, TIDAL);
//! no audio download code is included.

pub mod apple;
pub mod deezer;
pub mod genius;
pub mod http;
pub mod lrclib_provider;
pub mod matching;
pub mod musixmatch;
pub mod netease;
pub mod spotify;
pub mod tidal;

use crate::settings_store::PlusSettings;
use anyhow::{anyhow, Result};
use matching::{LocalTrackRef, ScoredCandidate};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderId {
    Lrclib,
    Musixmatch,
    Netease,
    Genius,
    Deezer,
    Spotify,
    Apple,
    Tidal,
}

impl ProviderId {
    pub const ALL: [ProviderId; 8] = [
        ProviderId::Lrclib,
        ProviderId::Musixmatch,
        ProviderId::Netease,
        ProviderId::Spotify,
        ProviderId::Apple,
        ProviderId::Tidal,
        ProviderId::Deezer,
        ProviderId::Genius,
    ];

    pub fn name(self) -> &'static str {
        match self {
            ProviderId::Lrclib => "LRCLIB",
            ProviderId::Musixmatch => "Musixmatch",
            ProviderId::Netease => "NetEase Cloud Music",
            ProviderId::Genius => "Genius (plain only)",
            ProviderId::Deezer => "Deezer",
            ProviderId::Spotify => "Spotify",
            ProviderId::Apple => "Apple Music",
            ProviderId::Tidal => "TIDAL",
        }
    }

    /// Whether the provider has a real album search + tracklist API.
    pub fn supports_album_lookup(self) -> bool {
        !matches!(self, ProviderId::Musixmatch | ProviderId::Genius)
    }

    pub fn supports_synced(self) -> bool {
        self != ProviderId::Genius
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderInfo {
    pub id: ProviderId,
    pub name: &'static str,
    pub supports_album_lookup: bool,
    pub supports_synced: bool,
    /// Credentials needed for lyrics (searching may still work without them).
    pub credential_hint: &'static str,
    pub configured: bool,
}

pub fn provider_infos(settings: &PlusSettings) -> Vec<ProviderInfo> {
    ProviderId::ALL
        .iter()
        .map(|&id| {
            let (hint, configured) = match id {
                ProviderId::Lrclib | ProviderId::Netease | ProviderId::Genius => ("", true),
                ProviderId::Musixmatch => (
                    "personal user token",
                    !settings.musixmatch_token.trim().is_empty()
                        && !musixmatch::is_guest_token(&settings.musixmatch_token),
                ),
                ProviderId::Deezer => ("ARL cookie", !settings.deezer_arl.trim().is_empty()),
                ProviderId::Spotify => (
                    "web player token, valid about 1 hour",
                    !settings.spotify_auth_token.trim().is_empty(),
                ),
                ProviderId::Apple => (
                    "media-user-token cookie, active subscription",
                    !settings.apple_media_user_token.trim().is_empty(),
                ),
                ProviderId::Tidal => ("Device login", !settings.tidal_refresh_token.trim().is_empty()),
            };
            ProviderInfo {
                id,
                name: id.name(),
                supports_album_lookup: id.supports_album_lookup(),
                supports_synced: id.supports_synced(),
                credential_hint: hint,
                configured,
            }
        })
        .collect()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TrackCandidate {
    pub provider: ProviderId,
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub duration: Option<f64>,
    pub track_number: Option<u32>,
    pub disc_number: Option<u32>,
    pub has_synced: Option<bool>,
    pub has_plain: Option<bool>,
    #[serde(default)]
    pub instrumental: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlbumCandidate {
    pub provider: ProviderId,
    pub id: String,
    pub title: String,
    pub artist: String,
    pub track_count: Option<u32>,
    /// True when `track_count` only counts tracks seen in capped search results (LRCLIB).
    #[serde(default)]
    pub track_count_partial: bool,
    pub year: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct FetchedLyrics {
    pub synced: Option<String>,
    pub plain: Option<String>,
    /// Full LRCLIB lyricsfile (may contain word timings), when available.
    pub lyricsfile: Option<String>,
    pub instrumental: bool,
}

impl FetchedLyrics {
    pub fn has_synced(&self) -> bool {
        self.synced.as_deref().is_some_and(|s| !s.trim().is_empty())
    }
    pub fn has_plain(&self) -> bool {
        self.plain.as_deref().is_some_and(|s| !s.trim().is_empty())
    }
    pub fn is_empty(&self) -> bool {
        !self.instrumental && !self.has_synced() && !self.has_plain() && self.lyricsfile.is_none()
    }

    /// Clean up provider-specific LRC quirks and derive plain text from synced lines.
    pub fn normalized(mut self) -> Self {
        self.synced = self
            .synced
            .map(|s| normalize_lrc(&s))
            .filter(|s| !s.trim().is_empty());
        self.plain = self
            .plain
            .map(|p| p.replace("\r\n", "\n").trim().to_owned())
            .filter(|p| !p.is_empty());
        if self.plain.is_none() {
            if let Some(synced) = &self.synced {
                let derived = plain_from_lrc(synced);
                if !derived.is_empty() {
                    self.plain = Some(derived);
                }
            }
        }
        self
    }
}

/// Plain text from LRC: drops every leading timestamp and ID-tag lines ([ar:...]).
pub fn plain_from_lrc(lrc: &str) -> String {
    let timestamps = regex::Regex::new(r"^(?:\[\d{1,3}:\d{2}(?:[.:]\d{1,3})?\]\s*)+").unwrap();
    let id_tag = regex::Regex::new(r"^\[[a-zA-Z#]+:[^\]]*\]$").unwrap();
    lrc.lines()
        .map(str::trim)
        .filter(|line| !id_tag.is_match(line))
        .map(|line| timestamps.replace(line, "").trim().to_owned())
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned()
}

/// Normalize "[mm:ss.xx] text" spacing and drop empty trailing lines.
pub fn normalize_lrc(lrc: &str) -> String {
    let re = regex::Regex::new(r"^((?:\[\d{1,3}:\d{2}(?:[.:]\d{1,3})?\])+)\s+").unwrap();
    lrc.replace("\r\n", "\n")
        .lines()
        .map(|line| re.replace(line.trim_end(), "$1").into_owned())
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned()
}

pub fn format_lrc_timestamp(ms: i64) -> String {
    let ms = ms.max(0);
    let minutes = ms / 60_000;
    let seconds = (ms % 60_000) / 1000;
    let centis = (ms % 1000) / 10;
    format!("[{minutes:02}:{seconds:02}.{centis:02}]")
}

/// Shared state for one command invocation. Providers that refresh tokens
/// (TIDAL) mutate `settings` and mark it dirty so the caller persists it.
pub struct ProviderContext {
    settings: Mutex<PlusSettings>,
    dirty: AtomicBool,
    pub lrclib_instance: String,
}

impl ProviderContext {
    pub fn new(settings: PlusSettings, lrclib_instance: String) -> Self {
        Self {
            settings: Mutex::new(settings),
            dirty: AtomicBool::new(false),
            lrclib_instance,
        }
    }

    pub fn settings(&self) -> PlusSettings {
        self.settings.lock().unwrap().clone()
    }

    pub fn update_settings(&self, f: impl FnOnce(&mut PlusSettings)) {
        f(&mut self.settings.lock().unwrap());
        self.dirty.store(true, Ordering::SeqCst);
    }

    /// Settings to persist, if a provider changed them.
    pub fn take_dirty_settings(&self) -> Option<PlusSettings> {
        if self.dirty.swap(false, Ordering::SeqCst) {
            Some(self.settings())
        } else {
            None
        }
    }
}

pub async fn search_tracks(
    provider: ProviderId,
    ctx: &ProviderContext,
    title: &str,
    artist: &str,
    album: &str,
    duration: Option<f64>,
) -> Result<Vec<TrackCandidate>> {
    if title.trim().is_empty() {
        return Ok(Vec::new());
    }
    match provider {
        ProviderId::Lrclib => lrclib_provider::search_tracks(ctx, title, artist, album).await,
        ProviderId::Musixmatch => musixmatch::search_tracks(ctx, title, artist, album, duration).await,
        ProviderId::Netease => netease::search_tracks(title, artist).await,
        ProviderId::Genius => genius::search_tracks(title, artist).await,
        ProviderId::Deezer => deezer::search_tracks(title, artist).await,
        ProviderId::Spotify => spotify::search_tracks(ctx, title, artist).await,
        ProviderId::Apple => apple::search_tracks(ctx, title, artist).await,
        ProviderId::Tidal => tidal::search_tracks(ctx, title, artist).await,
    }
}

pub async fn search_albums(
    provider: ProviderId,
    ctx: &ProviderContext,
    album: &str,
    artist: &str,
) -> Result<Vec<AlbumCandidate>> {
    if album.trim().is_empty() {
        return Ok(Vec::new());
    }
    match provider {
        ProviderId::Lrclib => lrclib_provider::search_albums(ctx, album, artist).await,
        ProviderId::Netease => netease::search_albums(album, artist).await,
        ProviderId::Deezer => deezer::search_albums(album, artist).await,
        ProviderId::Spotify => spotify::search_albums(ctx, album, artist).await,
        ProviderId::Apple => apple::search_albums(ctx, album, artist).await,
        ProviderId::Tidal => tidal::search_albums(ctx, album, artist).await,
        ProviderId::Musixmatch | ProviderId::Genius => Err(anyhow!(
            "{} has no album lookup: use \"match track by track\" instead",
            provider.name()
        )),
    }
}

pub async fn album_tracks(
    provider: ProviderId,
    ctx: &ProviderContext,
    album_id: &str,
) -> Result<Vec<TrackCandidate>> {
    match provider {
        ProviderId::Lrclib => lrclib_provider::album_tracks(ctx, album_id).await,
        ProviderId::Netease => netease::album_tracks(album_id).await,
        ProviderId::Deezer => deezer::album_tracks(album_id).await,
        ProviderId::Spotify => spotify::album_tracks(ctx, album_id).await,
        ProviderId::Apple => apple::album_tracks(ctx, album_id).await,
        ProviderId::Tidal => tidal::album_tracks(ctx, album_id).await,
        ProviderId::Musixmatch | ProviderId::Genius => {
            Err(anyhow!("{} has no album lookup", provider.name()))
        }
    }
}

pub async fn fetch_lyrics(
    provider: ProviderId,
    ctx: &ProviderContext,
    id: &str,
) -> Result<FetchedLyrics> {
    let lyrics = match provider {
        ProviderId::Lrclib => lrclib_provider::fetch_lyrics(ctx, id).await,
        ProviderId::Musixmatch => musixmatch::fetch_lyrics(ctx, id).await,
        ProviderId::Netease => netease::fetch_lyrics(id).await,
        ProviderId::Genius => genius::fetch_lyrics(id).await,
        ProviderId::Deezer => deezer::fetch_lyrics(ctx, id).await,
        ProviderId::Spotify => spotify::fetch_lyrics(ctx, id).await,
        ProviderId::Apple => apple::fetch_lyrics(ctx, id).await,
        ProviderId::Tidal => tidal::fetch_lyrics(ctx, id).await,
    }?;
    Ok(lyrics.normalized())
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlbumMatchRow {
    pub local: LocalTrackRef,
    pub best: Option<ScoredCandidate>,
    pub alternatives: Vec<ScoredCandidate>,
}

const MAX_ALTERNATIVES: usize = 6;

/// Match every local track of an album against a provider.
///
/// With `remote_album_id` the provider's album tracklist is used and tracks
/// are assigned one-to-one; tracks left without a convincing match fall back
/// to a per-track search using `album_hint`. Without it, every track is
/// searched individually (this is also how Musixmatch/Genius albums work).
pub async fn album_match(
    provider: ProviderId,
    ctx: &ProviderContext,
    locals: &[LocalTrackRef],
    album_hint: &str,
    artist_hint: &str,
    remote_album_id: Option<&str>,
    mut on_progress: impl FnMut(usize, usize),
) -> Result<Vec<AlbumMatchRow>> {
    let hint = Some(album_hint).filter(|h| !h.trim().is_empty());
    let mut rows: Vec<AlbumMatchRow> = locals
        .iter()
        .map(|local| AlbumMatchRow {
            local: local.clone(),
            best: None,
            alternatives: Vec::new(),
        })
        .collect();

    if let Some(album_id) = remote_album_id {
        let remote = album_tracks(provider, ctx, album_id).await?;
        let assignment = matching::assign_unique(locals, &remote, hint);
        for (row, assigned) in rows.iter_mut().zip(assignment) {
            let ranked = matching::rank(&row.local, &remote, hint);
            row.best = assigned.map(|ci| matching::score(&row.local, &remote[ci], hint));
            row.alternatives = ranked.into_iter().take(MAX_ALTERNATIVES).collect();
        }
    }

    let total = rows.len();
    for (index, row) in rows.iter_mut().enumerate() {
        let needs_search = row
            .best
            .as_ref()
            .map_or(true, |best| best.overall < matching::AUTO_MATCH_THRESHOLD + 15.0);
        if needs_search {
            // Each track's own artist (compilations!), the typed artist only as fallback.
            let artist = if row.local.artist.trim().is_empty() { artist_hint } else { &row.local.artist };
            match search_tracks(provider, ctx, &row.local.title, artist, album_hint, Some(row.local.duration)).await {
                Ok(candidates) => {
                    let ranked = matching::rank(&row.local, &candidates, hint);
                    if let Some(top) = ranked.first() {
                        let better = row.best.as_ref().map_or(true, |b| top.overall > b.overall);
                        if better && top.overall >= matching::AUTO_MATCH_THRESHOLD {
                            row.best = Some(top.clone());
                        }
                    }
                    let mut merged = ranked;
                    merged.extend(row.alternatives.drain(..));
                    merged.sort_by(|a, b| b.overall.total_cmp(&a.overall));
                    let mut seen = std::collections::HashSet::new();
                    merged.retain(|c| seen.insert(c.candidate.id.clone()));
                    merged.truncate(MAX_ALTERNATIVES);
                    row.alternatives = merged;
                }
                Err(error) => {
                    if row.alternatives.is_empty() {
                        eprintln!("[album_match] {} search failed for {}: {error}", provider.name(), row.local.title);
                    }
                }
            }
        }
        on_progress(index + 1, total);
    }

    Ok(rows)
}

/// Pick the best automatic candidate for one track (used by bulk download fallbacks).
pub async fn best_match_lyrics(
    provider: ProviderId,
    ctx: &ProviderContext,
    local: &LocalTrackRef,
) -> Result<Option<(ScoredCandidate, FetchedLyrics)>> {
    let candidates = search_tracks(provider, ctx, &local.title, &local.artist, &local.album, Some(local.duration)).await?;
    let ranked = matching::rank(local, &candidates, Some(local.album.as_str()));
    for scored in ranked.into_iter().take(5) {
        // Automatic mode is strict: same artist, good title and, when known, duration
        // within ~4 s. Providers without durations (Genius) need a near-exact title.
        let duration_ok = scored.duration_match.map_or(true, |d| d >= 80.0);
        let artist_ok = matching::artist_similarity(&local.artist, &scored.candidate.artist) >= 70.0;
        let title_min = if scored.duration_match.is_some() { 80.0 } else { 90.0 };
        if scored.title_match < title_min || !duration_ok || !artist_ok {
            continue;
        }
        if scored.candidate.has_synced == Some(false) && scored.candidate.has_plain == Some(false) {
            continue;
        }
        match fetch_lyrics(provider, ctx, &scored.candidate.id).await {
            Ok(lyrics) if !lyrics.is_empty() => return Ok(Some((scored, lyrics))),
            Ok(_) => continue,
            Err(error) => return Err(error),
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_lrc_spacing_and_derives_plain() {
        let lyrics = FetchedLyrics {
            synced: Some("[00:01.00] Hello\r\n[00:02.50]  World \n".into()),
            ..Default::default()
        }
        .normalized();
        assert_eq!(lyrics.synced.as_deref(), Some("[00:01.00]Hello\n[00:02.50]World"));
        assert_eq!(lyrics.plain.as_deref(), Some("Hello\nWorld"));
    }

    #[test]
    fn plain_from_multi_timestamp_lrc() {
        let lrc = "[ar:Artist]\n[00:01.00][01:00.00]Chorus line\n[00:05.00] Next";
        assert_eq!(plain_from_lrc(lrc), "Chorus line\nNext");
    }

    #[test]
    fn formats_timestamps() {
        assert_eq!(format_lrc_timestamp(0), "[00:00.00]");
        assert_eq!(format_lrc_timestamp(61_234), "[01:01.23]");
        assert_eq!(format_lrc_timestamp(-5), "[00:00.00]");
    }

    #[test]
    fn provider_ids_serialize_lowercase() {
        assert_eq!(serde_json::to_string(&ProviderId::Apple).unwrap(), "\"apple\"");
        let parsed: ProviderId = serde_json::from_str("\"musixmatch\"").unwrap();
        assert_eq!(parsed, ProviderId::Musixmatch);
    }
}

/// Network smoke tests against the real services (no credentials needed).
/// Run with: `cargo test live_ -- --ignored --nocapture`
#[cfg(test)]
mod live_tests {
    use super::*;

    fn ctx() -> ProviderContext {
        let mut settings = PlusSettings::default();
        settings.musixmatch_token = std::env::var("MXM_USER_TOKEN").unwrap_or_default();
        settings.spotify_sp_dc = std::env::var("SPOTIFY_SP_DC").unwrap_or_default();
        settings.deezer_arl = std::env::var("DEEZER_ARL").unwrap_or_default();
        ProviderContext::new(settings, "https://lrclib.net".to_owned())
    }

    async fn track_roundtrip(provider: ProviderId) {
        let ctx = ctx();
        let found = search_tracks(provider, &ctx, "There There", "Radiohead", "Hail to the Thief", Some(323.0))
            .await
            .unwrap_or_else(|e| panic!("{provider:?} search failed: {e:#}"));
        println!("{provider:?}: {} candidates", found.len());
        for c in found.iter().take(3) {
            println!("   {} | {} | {:?} | {:?}s", c.title, c.artist, c.album, c.duration);
        }
        assert!(!found.is_empty(), "{provider:?} returned no candidates");
        let local = matching::LocalTrackRef {
            track_id: 1,
            title: "There There".into(),
            artist: "Radiohead".into(),
            album: "Hail to the Thief".into(),
            duration: 323.0,
            track_number: Some(9),
            disc_number: None,
            file_name: "09 There There.flac".into(),
        };
        let best = best_match_lyrics(provider, &ctx, &local)
            .await
            .unwrap_or_else(|e| panic!("{provider:?} fetch failed: {e:#}"));
        let (scored, lyrics) = best.unwrap_or_else(|| panic!("{provider:?}: no lyrics"));
        println!(
            "   best: {} (title {:.0}%, duration {:?}) synced={} plain={}",
            scored.candidate.title,
            scored.title_match,
            scored.duration_match,
            lyrics.has_synced(),
            lyrics.has_plain()
        );
        if let Some(s) = &lyrics.synced {
            println!("   {}", s.lines().take(2).collect::<Vec<_>>().join(" / "));
        }
        assert!(lyrics.has_plain() || lyrics.has_synced());
    }

    #[tokio::test]
    #[ignore]
    async fn live_lrclib() {
        track_roundtrip(ProviderId::Lrclib).await;
    }
    #[tokio::test]
    #[ignore]
    async fn live_musixmatch() {
        // Needs a personal token: MXM_USER_TOKEN=... cargo test live_musixmatch -- --ignored
        if std::env::var("MXM_USER_TOKEN").map_or(true, |t| t.trim().is_empty()) {
            println!("skipped: set MXM_USER_TOKEN");
            return;
        }
        track_roundtrip(ProviderId::Musixmatch).await;
    }
    #[tokio::test]
    #[ignore]
    async fn live_spotify() {
        if std::env::var("SPOTIFY_SP_DC").map_or(true, |t| t.trim().is_empty()) {
            println!("skipped: set SPOTIFY_SP_DC");
            return;
        }
        track_roundtrip(ProviderId::Spotify).await;
    }
    #[tokio::test]
    #[ignore]
    async fn live_deezer() {
        if std::env::var("DEEZER_ARL").map_or(true, |t| t.trim().is_empty()) {
            println!("skipped: set DEEZER_ARL");
            return;
        }
        track_roundtrip(ProviderId::Deezer).await;
    }
    /// Uses the settings saved by an installed LRCGet++ (LRCGETPP_DB=path to db.sqlite3).
    fn ctx_from_app_db() -> Option<ProviderContext> {
        let path = std::env::var("LRCGETPP_DB").ok()?;
        let db = rusqlite::Connection::open(path).ok()?;
        let settings = crate::settings_store::get_settings(&db).ok()?;
        Some(ProviderContext::new(settings, "https://lrclib.net".to_owned()))
    }

    #[tokio::test]
    #[ignore]
    async fn live_tidal_from_app_db() {
        let Some(ctx) = ctx_from_app_db() else {
            println!("skipped: set LRCGETPP_DB");
            return;
        };
        match search_tracks(ProviderId::Tidal, &ctx, "Blinding Lights", "The Weeknd", "", Some(200.0)).await {
            Ok(found) => {
                println!("search ok: {} candidates", found.len());
                for c in found.iter().take(3) {
                    println!("   {} | {} | {:?} | {:?}s | id {}", c.title, c.artist, c.album, c.duration, c.id);
                }
                if let Some(first) = found.first() {
                    match fetch_lyrics(ProviderId::Tidal, &ctx, &first.id).await {
                        Ok(l) => {
                            println!("lyrics ok: synced={} plain={}", l.has_synced(), l.has_plain());
                            if let Some(s) = &l.synced {
                                println!("   {}", s.lines().take(3).collect::<Vec<_>>().join(" / "));
                            }
                            assert!(l.has_synced());
                        }
                        Err(e) => println!("lyrics ERROR: {e:#}"),
                    }
                }
            }
            Err(e) => println!("search ERROR: {e:#}"),
        }
        match search_albums(ProviderId::Tidal, &ctx, "Hail to the Thief", "Radiohead").await {
            Ok(a) => println!("album search ok: {}", a.len()),
            Err(e) => println!("album search ERROR: {e:#}"),
        }
    }

    #[tokio::test]
    #[ignore]
    async fn live_netease() {
        track_roundtrip(ProviderId::Netease).await;
    }
    #[tokio::test]
    #[ignore]
    async fn live_genius() {
        track_roundtrip(ProviderId::Genius).await;
    }

    async fn album_roundtrip(provider: ProviderId, album: &str) {
        let ctx = ctx();
        let albums = search_albums(provider, &ctx, album, "Radiohead")
            .await
            .unwrap_or_else(|e| panic!("{provider:?} album search failed: {e:#}"));
        println!("{provider:?}: {} albums", albums.len());
        for a in albums.iter().take(5) {
            println!("   {} | {} | {:?} tracks", a.title, a.artist, a.track_count);
        }
        let first = albums.first().unwrap_or_else(|| panic!("{provider:?}: no albums"));
        let tracks = album_tracks(provider, &ctx, &first.id).await.unwrap();
        println!("   tracklist of '{}': {} tracks", first.title, tracks.len());
        for t in tracks.iter().take(3) {
            println!("     #{:?} {} {:?}s", t.track_number, t.title, t.duration);
        }
        assert!(!tracks.is_empty());
    }

    #[tokio::test]
    #[ignore]
    async fn live_album_lrclib() {
        album_roundtrip(ProviderId::Lrclib, "Hail to the Thief (Bonus Tracks)").await;
    }
    #[tokio::test]
    #[ignore]
    async fn live_album_lrclib_please_please_me() {
        let ctx = ctx();
        let albums = search_albums(ProviderId::Lrclib, &ctx, "Please Please Me (Remastered 2009)", "The Beatles").await.unwrap();
        for a in albums.iter().take(4) {
            println!("   {} | {} | {:?}{} tracks", a.title, a.artist, a.track_count, if a.track_count_partial { "+" } else { "" });
        }
        assert_eq!(albums[0].title, "Please Please Me (Remastered 2009)");
    }
    #[tokio::test]
    #[ignore]
    async fn live_album_spotify() {
        if std::env::var("SPOTIFY_SP_DC").map_or(true, |t| t.trim().is_empty()) {
            return;
        }
        album_roundtrip(ProviderId::Spotify, "Hail to the Thief").await;
    }
    #[tokio::test]
    #[ignore]
    async fn live_album_netease() {
        album_roundtrip(ProviderId::Netease, "Hail to the Thief").await;
    }
    #[tokio::test]
    #[ignore]
    async fn live_album_deezer() {
        album_roundtrip(ProviderId::Deezer, "Hail to the Thief").await;
    }
    #[tokio::test]
    #[ignore]
    async fn live_album_apple() {
        album_roundtrip(ProviderId::Apple, "Hail to the Thief").await;
    }

    #[tokio::test]
    #[ignore]
    async fn live_album_match_lrclib_bonus_tracks() {
        let ctx = ctx();
        let locals: Vec<matching::LocalTrackRef> = [("2 + 2 = 5", 199.0, 1), ("Sit Down. Stand Up.", 259.0, 2), ("There There", 323.0, 9)]
            .iter()
            .map(|(t, d, n)| matching::LocalTrackRef {
                track_id: *n,
                title: (*t).into(),
                artist: "Radiohead".into(),
                album: "Hail to the Thief".into(),
                duration: *d,
                track_number: Some(*n),
                disc_number: None,
                file_name: format!("{n:02} {t}.flac"),
            })
            .collect();
        let rows = album_match(ProviderId::Lrclib, &ctx, &locals, "Hail to the Thief (Bonus Tracks)", "Radiohead", None, |d, t| println!("progress {d}/{t}"))
            .await
            .unwrap();
        for row in &rows {
            let best = row.best.as_ref().expect("no match");
            println!(
                "{} -> {} [{}] dur {:?}% title {:.0}% overall {:.0}%",
                row.local.title,
                best.candidate.title,
                best.candidate.album.clone().unwrap_or_default(),
                best.duration_match.map(|d| d.round()),
                best.title_match,
                best.overall
            );
        }
        assert!(rows.iter().all(|r| r.best.is_some()));
    }
}
