//! LRCGet++ settings: provider credentials, provider fallback order and AI sync options.
//!
//! Stored as a single JSON document in the `plusplus_settings` key/value table
//! (migration 18) so new options can be added without further schema migrations.

use crate::providers::ProviderId;
use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

const SETTINGS_KEY: &str = "settings";

/// Public TIDAL Android TV client credentials (same defaults used by OrpheusDL).
pub const DEFAULT_SPOTIFY_REDIRECT_URI: &str = "http://127.0.0.1:4381/login";
pub const DEFAULT_TIDAL_CLIENT_ID: &str = "cgiF7TQuB97BUIu3";
pub const DEFAULT_TIDAL_CLIENT_SECRET: &str = "1nqpgx8uvBdZigrx4hUPDV2hOwgYAAAG5DYXOr6uNf8=";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct PlusSettings {
    /// Providers tried, in order, when LRCLIB has no synced lyrics during bulk downloads.
    pub fallback_providers: Vec<ProviderId>,
    /// Keep looking at the next fallback provider when one only returns plain lyrics.
    pub prefer_synced: bool,
    /// Use Genius as the last resort for plain lyrics (AI sync input).
    pub genius_plain_fallback: bool,

    pub musixmatch_token: String,
    pub spotify_sp_dc: String,
    /// Web-player Bearer token pasted by the user (lyrics); ~1 hour validity.
    pub spotify_auth_token: String,
    /// Unix seconds; set to paste time + 3600, cleared on 401.
    pub spotify_auth_token_expires_at: i64,
    /// The user's own Spotify developer app (official Web API for search/albums).
    pub spotify_client_id: String,
    pub spotify_redirect_uri: String,
    pub spotify_access_token: String,
    pub spotify_refresh_token: String,
    pub spotify_expires_at: i64,
    pub apple_media_user_token: String,
    pub apple_storefront: String,
    pub deezer_arl: String,

    pub tidal_client_id: String,
    pub tidal_client_secret: String,
    pub tidal_access_token: String,
    pub tidal_refresh_token: String,
    pub tidal_country_code: String,
    /// Unix timestamp (seconds) when the TIDAL access token expires.
    pub tidal_expires_at: i64,

    /// Whisper model id (see `whisper_sync::models`).
    pub whisper_model: String,
    /// ISO-639-1 language code, empty = auto-detect.
    pub whisper_language: String,
    /// 0 = automatic (physical cores, max 8).
    pub whisper_threads: u32,
    /// Run Whisper automatically during bulk downloads when only plain lyrics were found.
    pub auto_ai_sync: bool,
}

impl Default for PlusSettings {
    fn default() -> Self {
        Self {
            fallback_providers: vec![ProviderId::Netease],
            prefer_synced: true,
            genius_plain_fallback: true,
            musixmatch_token: String::new(),
            spotify_sp_dc: String::new(),
            spotify_auth_token: String::new(),
            spotify_auth_token_expires_at: 0,
            spotify_client_id: String::new(),
            spotify_redirect_uri: DEFAULT_SPOTIFY_REDIRECT_URI.to_owned(),
            spotify_access_token: String::new(),
            spotify_refresh_token: String::new(),
            spotify_expires_at: 0,
            apple_media_user_token: String::new(),
            apple_storefront: "us".to_owned(),
            deezer_arl: String::new(),
            tidal_client_id: DEFAULT_TIDAL_CLIENT_ID.to_owned(),
            tidal_client_secret: DEFAULT_TIDAL_CLIENT_SECRET.to_owned(),
            tidal_access_token: String::new(),
            tidal_refresh_token: String::new(),
            tidal_country_code: String::new(),
            tidal_expires_at: 0,
            whisper_model: "small-q5_1".to_owned(),
            whisper_language: String::new(),
            whisper_threads: 0,
            auto_ai_sync: false,
        }
    }
}

impl PlusSettings {
    /// Fill blank values that must never be empty.
    pub fn normalized(mut self) -> Self {
        if self.apple_storefront.trim().is_empty() {
            self.apple_storefront = "us".to_owned();
        }
        if self.tidal_client_id.trim().is_empty() {
            self.tidal_client_id = DEFAULT_TIDAL_CLIENT_ID.to_owned();
        }
        if self.tidal_client_secret.trim().is_empty() {
            self.tidal_client_secret = DEFAULT_TIDAL_CLIENT_SECRET.to_owned();
        }
        if self.spotify_redirect_uri.trim().is_empty() {
            self.spotify_redirect_uri = DEFAULT_SPOTIFY_REDIRECT_URI.to_owned();
        }
        if self.whisper_model.trim().is_empty() {
            self.whisper_model = PlusSettings::default().whisper_model;
        }
        self.fallback_providers.dedup();
        self.fallback_providers.retain(|p| *p != ProviderId::Lrclib);
        self
    }
}

pub fn get_settings(db: &Connection) -> Result<PlusSettings> {
    let raw: Option<String> = db
        .query_row(
            "SELECT value FROM plusplus_settings WHERE key = ?1",
            params![SETTINGS_KEY],
            |row| row.get(0),
        )
        .optional()?;

    Ok(match raw {
        Some(raw) => serde_json::from_str::<PlusSettings>(&raw)
            .unwrap_or_default()
            .normalized(),
        None => PlusSettings::default(),
    })
}

pub fn set_settings(settings: &PlusSettings, db: &Connection) -> Result<()> {
    let raw = serde_json::to_string(&settings.clone().normalized())?;
    db.execute(
        "INSERT INTO plusplus_settings (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![SETTINGS_KEY, raw],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!(
            "../migrations/18-add_plusplus_settings/up.sql"
        ))
        .unwrap();
        db
    }

    #[test]
    fn returns_defaults_when_empty() {
        assert_eq!(get_settings(&db()).unwrap(), PlusSettings::default());
    }

    #[test]
    fn roundtrips_and_normalizes() {
        let db = db();
        let mut settings = PlusSettings::default();
        settings.deezer_arl = "abc".into();
        settings.apple_storefront = " ".into();
        settings.fallback_providers = vec![ProviderId::Lrclib, ProviderId::Genius];
        set_settings(&settings, &db).unwrap();

        let loaded = get_settings(&db).unwrap();
        assert_eq!(loaded.deezer_arl, "abc");
        assert_eq!(loaded.apple_storefront, "us");
        assert_eq!(loaded.fallback_providers, vec![ProviderId::Genius]);
    }

    #[test]
    fn tolerates_unknown_and_missing_fields() {
        let db = db();
        db.execute(
            "INSERT INTO plusplus_settings (key, value) VALUES ('settings', '{\"deezerArl\":\"x\",\"futureField\":1}')",
            [],
        )
        .unwrap();
        let loaded = get_settings(&db).unwrap();
        assert_eq!(loaded.deezer_arl, "x");
        assert_eq!(loaded.whisper_model, "small-q5_1");
    }
}
