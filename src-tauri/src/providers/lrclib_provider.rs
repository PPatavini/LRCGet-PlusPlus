//! LRCLIB adapter. LRCLIB stores lyrics per track, so "albums" are derived by
//! grouping search results by their exact album name — this is what makes
//! disambiguated releases like "Hail to the Thief (Bonus Tracks)" reachable.

use super::{AlbumCandidate, FetchedLyrics, ProviderContext, ProviderId, TrackCandidate};
use crate::lrclib::client::RetryPolicy;
use crate::lrclib::{get_by_id, search};
use crate::utils::prepare_input;
use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize)]
struct AlbumKey {
    album: String,
    artist: String,
}

fn to_candidate(summary: search::TrackSummary) -> TrackCandidate {
    TrackCandidate {
        provider: ProviderId::Lrclib,
        id: summary.id.to_string(),
        title: summary.track_name.unwrap_or_default(),
        artist: summary.artist_name.unwrap_or_default(),
        album: summary.album_name,
        duration: summary.duration,
        track_number: None,
        disc_number: None,
        has_synced: Some(summary.has_synced_lyrics || summary.has_lyricsfile),
        has_plain: Some(summary.has_plain_lyrics || summary.has_lyricsfile),
        instrumental: summary.instrumental,
    }
}

pub async fn search_tracks(
    ctx: &ProviderContext,
    title: &str,
    artist: &str,
    album: &str,
) -> Result<Vec<TrackCandidate>> {
    // Album filter first (exact edition), then broaden to title + artist.
    let mut results: Vec<TrackCandidate> = Vec::new();
    if !album.trim().is_empty() {
        let with_album = search::request(title, album, artist, "", &ctx.lrclib_instance)
            .await
            .map_err(|e| anyhow!("LRCLIB: {e}"))?;
        results.extend(with_album.into_iter().map(to_candidate));
    }
    let broad = search::request(title, "", artist, "", &ctx.lrclib_instance)
        .await
        .map_err(|e| anyhow!("LRCLIB: {e}"))?;
    for candidate in broad.into_iter().map(to_candidate) {
        if !results.iter().any(|c| c.id == candidate.id) {
            results.push(candidate);
        }
    }
    Ok(results)
}

/// "Hail to the Thief (Bonus Tracks)" -> "Hail to the Thief"
fn strip_brackets(value: &str) -> String {
    let re = regex::Regex::new(r"\s*[\(\[][^\)\]]*[\)\]]").unwrap();
    re.replace_all(value, "").trim().to_owned()
}

async fn query(ctx: &ProviderContext, q: &str) -> Result<Vec<search::TrackSummary>> {
    search::request("", "", "", q, &ctx.lrclib_instance)
        .await
        .map_err(|e| anyhow!("LRCLIB: {e}"))
}

pub async fn search_albums(ctx: &ProviderContext, album: &str, artist: &str) -> Result<Vec<AlbumCandidate>> {
    // LRCLIB returns at most 20 results per search and has no pagination: merge
    // several query variants to see more of each album. Counts stay partial
    // (`track_count_partial`); the matching step searches every track anyway.
    let base_album = strip_brackets(album);
    let mut queries = vec![format!("{artist} {album}"), album.to_owned()];
    if !base_album.is_empty() && base_album != album.trim() {
        queries.push(format!("{artist} {base_album}"));
        queries.push(base_album.clone());
    }
    let mut summaries: Vec<search::TrackSummary> = Vec::new();
    for q in queries {
        for summary in query(ctx, q.trim()).await? {
            if !summaries.iter().any(|s| s.id == summary.id) {
                summaries.push(summary);
            }
        }
    }

    let wanted = prepare_input(album);
    // group key -> (display album, display artist, distinct track ids)
    let mut groups: BTreeMap<(String, String), (String, String, Vec<i64>)> = BTreeMap::new();
    for summary in summaries {
        let (Some(album_name), Some(artist_name)) = (summary.album_name.clone(), summary.artist_name.clone()) else {
            continue;
        };
        let key = (prepare_input(&album_name), prepare_input(&artist_name));
        let entry = groups.entry(key).or_insert((album_name, artist_name, Vec::new()));
        if !entry.2.contains(&summary.id) {
            entry.2.push(summary.id);
        }
    }

    let mut albums: Vec<(f64, AlbumCandidate)> = groups
        .into_values()
        .map(|(album_name, artist_name, ids)| {
            let normalized = prepare_input(&album_name);
            // The exact edition the user typed always wins; the bracket-less base
            // name only helps as a weaker signal (capped below an exact match).
            let name_score = if normalized == wanted {
                200.0
            } else {
                super::matching::ratio(&wanted, &normalized)
                    .max(super::matching::ratio(&prepare_input(&base_album), &normalized) * 0.8)
            };
            // Prefer well-populated groups: real album uploads have many tracks.
            let relevance = name_score + (ids.len().min(15) as f64) * 3.0;
            let id = serde_json::to_string(&AlbumKey {
                album: album_name.clone(),
                artist: artist_name.clone(),
            })
            .unwrap_or_default();
            (
                relevance,
                AlbumCandidate {
                    provider: ProviderId::Lrclib,
                    id,
                    title: album_name,
                    artist: artist_name,
                    track_count: Some(ids.len() as u32),
                    track_count_partial: true,
                    year: None,
                },
            )
        })
        .collect();
    albums.sort_by(|a, b| b.0.total_cmp(&a.0));
    Ok(albums.into_iter().map(|(_, a)| a).collect())
}

/// Records whose album name matches exactly (after normalization).
/// LRCLIB search results are capped, so `album_match` complements missing
/// tracks with per-track searches using the same album name as a hint.
pub async fn album_tracks(ctx: &ProviderContext, album_id: &str) -> Result<Vec<TrackCandidate>> {
    let key: AlbumKey = serde_json::from_str(album_id).map_err(|_| anyhow!("LRCLIB: invalid album id"))?;
    let wanted = prepare_input(&key.album);
    let mut summaries = query(ctx, &format!("{} {}", key.artist, key.album)).await?;
    summaries.extend(query(ctx, &key.album).await?);

    let mut tracks: Vec<TrackCandidate> = Vec::new();
    for summary in summaries {
        let matches = summary
            .album_name
            .as_deref()
            .is_some_and(|name| prepare_input(name) == wanted);
        if matches && !tracks.iter().any(|t| t.id == summary.id.to_string()) {
            tracks.push(to_candidate(summary));
        }
    }
    Ok(tracks)
}

pub async fn fetch_lyrics(ctx: &ProviderContext, id: &str) -> Result<FetchedLyrics> {
    let id: i64 = id.parse().map_err(|_| anyhow!("LRCLIB: invalid id"))?;
    let raw = get_by_id::request_raw(id, &ctx.lrclib_instance, RetryPolicy::Interactive)
        .await
        .map_err(|e| anyhow!("LRCLIB: {e}"))?;

    let lyricsfile = raw.lyricsfile.filter(|l| !l.trim().is_empty());
    let mut lyrics = FetchedLyrics {
        synced: raw.synced_lyrics,
        plain: raw.plain_lyrics,
        lyricsfile: lyricsfile.clone(),
        instrumental: raw.instrumental,
    };
    if let Some(content) = lyricsfile {
        if let Ok(parsed) = crate::lyricsfile::parse_lyricsfile(&content) {
            lyrics.synced = lyrics.synced.or(parsed.synced_lyrics);
            lyrics.plain = lyrics.plain.or(parsed.plain_lyrics);
            lyrics.instrumental |= parsed.is_instrumental;
        }
    }
    Ok(lyrics)
}
