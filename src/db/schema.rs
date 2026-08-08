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
"#;
