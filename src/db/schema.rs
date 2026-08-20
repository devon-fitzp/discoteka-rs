//! DDL for the local library index. Executed once at startup via
//! `Connection::execute_batch`. Single schema version for now (greenfield,
//! nothing to migrate) — `schema_meta` exists as a hook for future migrations.

pub const SCHEMA_SQL: &str = r#"
PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS schema_meta (
    version INTEGER NOT NULL
);
INSERT INTO schema_meta (version)
    SELECT 1 WHERE NOT EXISTS (SELECT 1 FROM schema_meta);

CREATE TABLE IF NOT EXISTS track (
    id                          INTEGER PRIMARY KEY,
    title                       TEXT NOT NULL,
    artist                      TEXT NOT NULL,
    album_artist                TEXT,
    album                       TEXT,
    track_number                INTEGER,
    disc_number                 INTEGER,
    year                        INTEGER,
    genre                       TEXT,
    duration_ms                 INTEGER,
    musicbrainz_recording_id    TEXT,
    isrc                        TEXT,
    created_at                  TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at                  TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX IF NOT EXISTS idx_track_artist_title ON track (artist, title);
CREATE UNIQUE INDEX IF NOT EXISTS idx_track_mbid ON track (musicbrainz_recording_id)
    WHERE musicbrainz_recording_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS file_source (
    id                          INTEGER PRIMARY KEY,
    track_id                    INTEGER REFERENCES track(id) ON DELETE SET NULL,
    path                        TEXT NOT NULL UNIQUE,
    format                      TEXT NOT NULL,
    size_bytes                  INTEGER,
    modified_at                 TEXT,
    tag_title                   TEXT,
    tag_artist                  TEXT,
    tag_album_artist            TEXT,
    tag_album                   TEXT,
    tag_track_number            INTEGER,
    tag_disc_number             INTEGER,
    tag_year                    INTEGER,
    tag_genre                   TEXT,
    duration_ms                 INTEGER,
    musicbrainz_recording_id    TEXT,
    isrc                        TEXT,
    last_scanned_at             TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    created_at                  TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX IF NOT EXISTS idx_file_source_track ON file_source (track_id);
CREATE INDEX IF NOT EXISTS idx_file_source_mbid ON file_source (musicbrainz_recording_id)
    WHERE musicbrainz_recording_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_file_source_isrc ON file_source (isrc)
    WHERE isrc IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_file_source_unmatched ON file_source (id)
    WHERE track_id IS NULL;

CREATE TABLE IF NOT EXISTS import_batch (
    id              INTEGER PRIMARY KEY,
    source_format   TEXT NOT NULL,
    source_path     TEXT NOT NULL,
    imported_at     TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE IF NOT EXISTS apple_import_source (
    id                  INTEGER PRIMARY KEY,
    track_id            INTEGER REFERENCES track(id) ON DELETE SET NULL,
    import_batch_id     INTEGER NOT NULL REFERENCES import_batch(id) ON DELETE CASCADE,
    source_row_ref      TEXT,
    title               TEXT NOT NULL,
    artist              TEXT NOT NULL,
    album               TEXT,
    genre               TEXT,
    year                INTEGER,
    duration_ms         INTEGER,
    play_count          INTEGER,
    date_added          TEXT,
    isrc                TEXT,
    apple_music_id      TEXT,
    created_at          TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX IF NOT EXISTS idx_apple_import_source_track ON apple_import_source (track_id);
CREATE INDEX IF NOT EXISTS idx_apple_import_source_batch ON apple_import_source (import_batch_id);
CREATE INDEX IF NOT EXISTS idx_apple_import_source_isrc ON apple_import_source (isrc)
    WHERE isrc IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_apple_import_source_unmatched ON apple_import_source (id)
    WHERE track_id IS NULL;

CREATE TABLE IF NOT EXISTS match_candidate (
    id                      INTEGER PRIMARY KEY,
    source_kind             TEXT NOT NULL CHECK (source_kind IN ('file', 'apple_import')),
    source_id               INTEGER NOT NULL,
    candidate_track_id      INTEGER NOT NULL REFERENCES track(id) ON DELETE CASCADE,
    match_method            TEXT NOT NULL CHECK (match_method IN ('musicbrainz_id', 'isrc', 'fuzzy')),
    confidence              REAL NOT NULL,
    status                  TEXT NOT NULL DEFAULT 'pending'
                                CHECK (status IN ('pending', 'confirmed', 'rejected')),
    created_at              TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    resolved_at             TEXT
);

CREATE INDEX IF NOT EXISTS idx_match_candidate_source ON match_candidate (source_kind, source_id);
CREATE INDEX IF NOT EXISTS idx_match_candidate_pending ON match_candidate (status)
    WHERE status = 'pending';
CREATE UNIQUE INDEX IF NOT EXISTS idx_match_candidate_unique_pending
    ON match_candidate (source_kind, source_id, candidate_track_id)
    WHERE status = 'pending';

-- Albums/compilations are grouped by the track's *effective* album artist
-- (album_artist if tagged, else artist) so a variously-artist-tagged
-- compilation still groups into one album. This index backs both that
-- grouping and the "albums for artist X" browse query.
CREATE INDEX IF NOT EXISTS idx_track_album_artist_album
    ON track (COALESCE(album_artist, artist), album);

CREATE VIEW IF NOT EXISTS artist_summary AS
SELECT artist AS name, COUNT(*) AS track_count
FROM track
GROUP BY artist;

-- formats is a correlated subquery rather than a JOIN: a track can have
-- multiple file_source rows (e.g. a FLAC rip and an MP3 copy of the same
-- song), and joining file_source directly here would fan out one row per
-- file source, double-counting track_count/duration_ms.
CREATE VIEW IF NOT EXISTS album_summary AS
SELECT
    COALESCE(t.album_artist, t.artist) AS artist,
    t.album AS album,
    MIN(t.year) AS year,
    COUNT(*) AS track_count,
    SUM(t.duration_ms) AS duration_ms,
    (SELECT GROUP_CONCAT(DISTINCT UPPER(fs.format))
       FROM file_source fs JOIN track t2 ON t2.id = fs.track_id
      WHERE COALESCE(t2.album_artist, t2.artist) = COALESCE(t.album_artist, t.artist)
        AND t2.album = t.album) AS formats
FROM track t
WHERE t.album IS NOT NULL
GROUP BY COALESCE(t.album_artist, t.artist), t.album;

CREATE VIEW IF NOT EXISTS track_summary AS
SELECT
    t.id, t.title, t.artist,
    COALESCE(t.album_artist, t.artist) AS album_artist,
    t.album, t.track_number, t.disc_number, t.duration_ms,
    (SELECT GROUP_CONCAT(DISTINCT UPPER(fs.format))
       FROM file_source fs WHERE fs.track_id = t.id) AS formats
FROM track t;

CREATE TABLE IF NOT EXISTS playlist (
    id              INTEGER PRIMARY KEY,
    name            TEXT NOT NULL,
    source_path     TEXT,
    created_at      TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at      TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

-- track_id is nullable and SET NULL on delete, mirroring file_source: an
-- imported M3U entry that doesn't (yet) resolve to a matched track keeps its
-- raw_path so the playlist survives an out-of-order import/scan and doesn't
-- silently drop rows. position (not insertion order) is what makes a
-- playlist an ordered list rather than a set.
CREATE TABLE IF NOT EXISTS playlist_track (
    id              INTEGER PRIMARY KEY,
    playlist_id     INTEGER NOT NULL REFERENCES playlist(id) ON DELETE CASCADE,
    position        INTEGER NOT NULL,
    track_id        INTEGER REFERENCES track(id) ON DELETE SET NULL,
    raw_path        TEXT,
    UNIQUE(playlist_id, position)
);

CREATE INDEX IF NOT EXISTS idx_playlist_track_playlist ON playlist_track (playlist_id, position);

CREATE VIEW IF NOT EXISTS playlist_summary AS
SELECT p.id, p.name, COUNT(pt.id) AS track_count
FROM playlist p
LEFT JOIN playlist_track pt ON pt.playlist_id = p.id
GROUP BY p.id, p.name;
"#;
