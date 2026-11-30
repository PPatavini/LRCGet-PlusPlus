-- LRCGet++: disc number support for multi-disc albums.
ALTER TABLE tracks ADD COLUMN disc_number INTEGER;
ALTER TABLE tracks ADD COLUMN disc_total INTEGER;
-- 0 = disc tag not read yet (existing libraries are backfilled on the next scan)
ALTER TABLE tracks ADD COLUMN disc_scanned BOOLEAN NOT NULL DEFAULT 0;
CREATE INDEX IF NOT EXISTS idx_tracks_album_disc_track ON tracks (album_id, disc_number, track_number);
