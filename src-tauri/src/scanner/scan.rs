use crate::db;
use crate::db::ScanTrackInfo;
use crate::lyricsfile::{build_lyricsfile, LyricsfileTrackMetadata};
use crate::scanner::hasher::compute_quick_hash;
use crate::scanner::metadata::extract_track_info;
use crate::scanner::models::{ScanProgress, ScanResult};
use anyhow::Result;
use globwalk::glob;
use lofty::config::apply_global_options;
use lofty::config::GlobalOptions;
use rusqlite::Connection;
use std::time::{Instant, SystemTime};

const BATCH_SIZE: usize = 100;

/// Method to detect file changes during scan
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DetectionMethod {
    /// Use content hash (default) - slower but handles all edge cases including:
    /// - File moves with modified metadata
    /// - Cross-platform timestamp differences
    /// - Filesystems with different timestamp precision
    Hash,
    /// Use file metadata (mtime + size) - faster but with limitations:
    /// - May create duplicates if files are moved with different metadata
    /// - Best for: Large libraries on single filesystem that rarely move
    Metadata,
}

impl Default for DetectionMethod {
    fn default() -> Self {
        DetectionMethod::Hash
    }
}

/// Single-pass streaming scan - discovers and processes files simultaneously
///
/// This approach eliminates the double-traversal problem by processing files
/// in a single pass and emitting progress updates showing processed count.
pub fn scan_library(
    directories: &[String],
    conn: &mut Connection,
    progress_callback: &dyn Fn(ScanProgress),
    detection_method: DetectionMethod,
) -> Result<ScanResult> {
    let start_time = Instant::now();
    let is_initial_scan = !db::get_init(conn)?;

    // Increase size limit for tag items to 64 MB. Allows files with large cover art to be loaded.
    let global_options = GlobalOptions::new().allocation_limit(64 * 1024 * 1024);
    apply_global_options(global_options);

    // Phase 1: Mark all tracks as pending
    db::mark_all_tracks_pending(conn)?;

    let mut total_files = 0;
    let mut processed_files = 0;
    let mut added = 0;
    let mut moved = 0;
    let mut unchanged = 0;
    let mut batch = Vec::with_capacity(BATCH_SIZE);

    // Phase 2: Stream through files with globwalk - discover AND process in single pass
    for directory in directories {
        let pattern = format!(
            "{}/**/*.{{mp3,m4a,flac,ogg,opus,wav,MP3,M4A,FLAC,OGG,OPUS,WAV}}",
            directory
        );

        for item in glob(&pattern)? {
            match item {
                Ok(entry) => {
                    batch.push(entry);
                    total_files += 1;

                    if batch.len() >= BATCH_SIZE {
                        let batch_result = process_batch(&batch, conn, detection_method)?;
                        added += batch_result.added;
                        moved += batch_result.moved;
                        unchanged += batch_result.unchanged;
                        processed_files += batch.len();

                        // Emit progress after processing each batch
                        progress_callback(ScanProgress::processing(processed_files, total_files));

                        batch.clear();
                    }
                }
                Err(e) => {
                    eprintln!("Error reading entry: {}", e);
                }
            }
        }
    }

    // Process remaining files in batch
    if !batch.is_empty() {
        let batch_result = process_batch(&batch, conn, detection_method)?;
        added += batch_result.added;
        moved += batch_result.moved;
        unchanged += batch_result.unchanged;
        processed_files += batch.len();

        // Emit final progress
        progress_callback(ScanProgress::processing(processed_files, total_files));
    }

    // Phase 3: Delete tracks that weren't processed (deleted files)
    progress_callback(ScanProgress::updating());
    let deleted = db::delete_unprocessed_tracks(conn)?;

    // Phase 4 (LRCGet++): read disc numbers of tracks scanned before disc support.
    backfill_disc_numbers(conn, progress_callback)?;

    // Mark as initialized after first successful scan
    if is_initial_scan {
        db::set_init(true, conn)?;
    }

    let duration_ms = start_time.elapsed().as_millis() as u64;

    Ok(ScanResult {
        total_files,
        added,
        modified: 0,
        deleted,
        moved,
        unchanged,
        is_initial_scan,
        duration_ms,
    })
}

#[derive(Default)]
struct BatchResult {
    added: usize,
    moved: usize,
    unchanged: usize,
}

fn process_batch(
    batch: &[globwalk::DirEntry],
    conn: &mut Connection,
    detection_method: DetectionMethod,
) -> Result<BatchResult> {
    let mut result = BatchResult::default();
    let tx = conn.transaction()?;

    for entry in batch {
        let path = entry.path();
        let metadata = match entry.metadata() {
            Ok(m) => m,
            Err(e) => {
                eprintln!("Error getting metadata for {:?}: {}", path, e);
                continue;
            }
        };

        let file_size = metadata.len() as i64;
        let modified_time = metadata
            .modified()?
            .duration_since(SystemTime::UNIX_EPOCH)?
            .as_secs() as i64;

        let path_str = path.to_string_lossy().to_string();

        match detection_method {
            DetectionMethod::Hash => {
                // Hash-based detection (default)
                let hash = match compute_quick_hash(path) {
                    Ok(h) => h,
                    Err(e) => {
                        eprintln!("Error hashing {:?}: {}", path, e);
                        continue;
                    }
                };

                match db::find_track_by_hash_tx(&hash, &tx)? {
                    Some(ScanTrackInfo { id, file_path }) => {
                        if file_path == path_str {
                            // Same path, same hash - unchanged
                            db::mark_track_processed_tx(id, &tx)?;
                            result.unchanged += 1;
                        } else {
                            // Different path, same hash - moved!
                            db::update_track_path_and_fingerprint_tx(
                                id,
                                &path_str,
                                file_size,
                                modified_time,
                                &hash,
                                &tx,
                            )?;
                            result.moved += 1;
                        }
                    }
                    None => {
                        // No match found - new file
                        match insert_new_track(path, file_size, modified_time, &hash, &tx) {
                            Ok(_) => result.added += 1,
                            Err(e) => {
                                eprintln!("Error inserting track {:?}: {}", path, e)
                            }
                        }
                    }
                }
            }
            DetectionMethod::Metadata => {
                // Metadata-based detection (mtime + size) - FAST but less accurate
                match db::find_track_by_fingerprint_tx(modified_time, file_size, &tx)? {
                    Some(ScanTrackInfo { id, file_path }) => {
                        if file_path == path_str {
                            // Same path, same fingerprint - unchanged
                            db::mark_track_processed_tx(id, &tx)?;
                            result.unchanged += 1;
                        } else {
                            // Different path, same fingerprint - moved!
                            db::update_track_path_tx(id, &path_str, &tx)?;
                            result.moved += 1;
                        }
                    }
                    None => {
                        // No fingerprint match - treat as new file
                        let hash = match compute_quick_hash(path) {
                            Ok(h) => h,
                            Err(e) => {
                                eprintln!("Error hashing {:?}: {}", path, e);
                                continue;
                            }
                        };
                        match insert_new_track(path, file_size, modified_time, &hash, &tx) {
                            Ok(_) => result.added += 1,
                            Err(e) => {
                                eprintln!("Error inserting track {:?}: {}", path, e)
                            }
                        }
                    }
                }
            }
        }
    }

    tx.commit()?;
    Ok(result)
}

/// Helper to insert a new track with metadata extraction
fn insert_new_track(
    path: &std::path::Path,
    file_size: i64,
    modified_time: i64,
    content_hash: &str,
    tx: &rusqlite::Transaction,
) -> Result<()> {
    // Extract metadata and lyrics
    let (metadata, lyrics) = extract_track_info(path)?;

    // Get or create artist
    let artist_id = match db::find_artist_tx(&metadata.artist, tx) {
        Ok(id) => id,
        Err(_) => db::add_artist_tx(&metadata.artist, tx)?,
    };

    // Get or create album
    let album_id = match db::find_album_tx(&metadata.album, &metadata.album_artist, tx) {
        Ok(id) => id,
        Err(_) => db::add_album_tx(&metadata.album, &metadata.album_artist, tx)?,
    };

    // Insert track
    let track_id = db::insert_track_from_metadata_tx(
        &metadata,
        &lyrics,
        file_size,
        modified_time,
        content_hash,
        artist_id,
        album_id,
        tx,
    )?;

    // Sync FTS index
    db::insert_track_fts_tx(
        track_id,
        &crate::utils::prepare_input(&metadata.title),
        &crate::utils::prepare_input(&metadata.artist),
        &crate::utils::prepare_input(&metadata.album),
        tx,
    )?;

    // Check for orphaned lyricsfile before importing embedded lyrics
    let orphaned_lyricsfile = db::find_orphaned_lyricsfile_tx(
        &metadata.title,
        &metadata.artist,
        &metadata.album,
        metadata.duration,
        tx,
    )?;

    if let Some(lyricsfile_id) = orphaned_lyricsfile {
        // Reattach orphaned lyricsfile to this track
        db::reattach_lyricsfile_to_track_tx(lyricsfile_id, track_id, tx)?;
    } else {
        // No orphaned lyricsfile found, import embedded lyrics as usual
        let lyricsfile_track_metadata = LyricsfileTrackMetadata::new(
            &metadata.title,
            &metadata.album,
            &metadata.artist,
            metadata.duration,
        );

        if let Some(lyricsfile) = build_lyricsfile(
            &lyricsfile_track_metadata,
            lyrics.txt_lyrics.as_deref(),
            lyrics.lrc_lyrics.as_deref(),
        ) {
            db::upsert_lyricsfile_for_track_tx(
                track_id,
                &metadata.title,
                &metadata.album,
                &metadata.artist,
                metadata.duration,
                &lyricsfile,
                tx,
            )?;
        }
    }

    Ok(())
}

/// Read the disc tag of tracks that unchanged-file detection skipped. Runs once
/// per track (`disc_scanned`), so later scans are not slowed down.
pub fn backfill_disc_numbers(conn: &mut Connection, progress_callback: &dyn Fn(ScanProgress)) -> Result<usize> {
    let missing = db::get_tracks_missing_disc_info(conn)?;
    if missing.is_empty() {
        return Ok(0);
    }
    let total = missing.len();
    let mut done = 0;
    for chunk in missing.chunks(200) {
        let infos: Vec<(i64, Option<u32>, Option<u32>)> = chunk
            .iter()
            .map(|(id, path)| {
                let (disc, disc_total) =
                    crate::scanner::metadata::read_disc_info(std::path::Path::new(path)).unwrap_or((None, None));
                (*id, disc, disc_total)
            })
            .collect();
        let tx = conn.transaction()?;
        for (id, disc, disc_total) in infos {
            db::set_track_disc_info_tx(id, disc, disc_total, &tx)?;
        }
        tx.commit()?;
        done += chunk.len();
        progress_callback(ScanProgress::processing(done, total));
    }
    Ok(total)
}

#[cfg(test)]
mod disc_e2e_tests {
    use super::*;
    use lofty::config::WriteOptions;
    use lofty::file::TaggedFileExt;
    use lofty::tag::{Accessor, TagExt};

    /// DISC_E2E_SAMPLE=<any tagged mp3/flac> cargo test live_multi_disc_scan -- --ignored --nocapture
    #[test]
    #[ignore]
    fn live_multi_disc_scan() {
        let Ok(sample) = std::env::var("DISC_E2E_SAMPLE") else { return };
        let dir = std::env::temp_dir().join(format!("lrcgetpp-disc-e2e-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ext = std::path::Path::new(&sample).extension().unwrap().to_str().unwrap().to_owned();
        // (file name, title, disc, track) — names sort so that track-only ordering would interleave discs
        for (name, title, disc, track) in [
            ("a", "Disc2 Track1", 2u32, 1u32),
            ("b", "Disc1 Track2", 1, 2),
            ("c", "Disc2 Track2", 2, 2),
            ("d", "Disc1 Track1", 1, 1),
        ] {
            let path = dir.join(format!("{name}.{ext}"));
            std::fs::copy(&sample, &path).unwrap();
            let mut tagged = lofty::read_from_path(&path).unwrap();
            let tag = match tagged.primary_tag_mut() {
                Some(tag) => tag,
                None => tagged.first_tag_mut().unwrap(),
            };
            tag.set_title(title.to_owned());
            tag.set_album("Double Album".to_owned());
            tag.set_artist("Tester".to_owned());
            tag.set_disk(disc);
            tag.set_disk_total(2);
            tag.set_track(track);
            tag.save_to_path(&path, WriteOptions::default()).unwrap();
        }

        let mut conn = Connection::open_in_memory().unwrap();
        rusqlite_migration::Migrations::from_directory(&crate::db::MIGRATIONS_DIR_FOR_TESTS)
            .unwrap()
            .to_latest(&mut conn)
            .unwrap();
        let result = scan_library(&[dir.to_string_lossy().into_owned()], &mut conn, &|_| {}, DetectionMethod::Hash).unwrap();
        println!("scanned: {} added", result.added);
        let album_id: i64 = conn.query_row("SELECT id FROM albums WHERE name = 'Double Album'", [], |r| r.get(0)).unwrap();
        let tracks = db::get_album_tracks(album_id, &conn).unwrap();
        for t in &tracks {
            println!("   {}-{:02} {}  (disc_total {:?})", t.disc_number.unwrap_or(0), t.track_number.unwrap_or(0), t.title, t.disc_total);
        }
        let titles: Vec<&str> = tracks.iter().map(|t| t.title.as_str()).collect();
        assert_eq!(titles, vec!["Disc1 Track1", "Disc1 Track2", "Disc2 Track1", "Disc2 Track2"]);
        assert_eq!(db::get_album_by_id(album_id, &conn).unwrap().disc_count, 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
