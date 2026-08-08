//! SQLite-backed local library index: schema, connection setup, and a thin
//! data-access layer used by `library`, `import`, and `dedup`.
//!
//! This module owns no matching/business logic — just CRUD and the handful
//! of composite queries other modules need.

mod schema;

use std::path::{Path, PathBuf};

use directories::ProjectDirs;
use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ToSql, ToSqlOutput, ValueRef};
use rusqlite::{Connection, OptionalExtension, Result, Row, params};

pub fn db_path() -> Option<PathBuf> {
    ProjectDirs::from("", "", "discoteka").map(|dirs| dirs.data_dir().join("library.sqlite3"))
}

pub fn open(path: &Path) -> Result<Connection> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let conn = Connection::open(path)?;
    init_schema(&conn)?;
    Ok(conn)
}

pub fn open_in_memory() -> Result<Connection> {
    let conn = Connection::open_in_memory()?;
    init_schema(&conn)?;
    Ok(conn)
}

fn init_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(schema::SCHEMA_SQL)
}

// ---------------------------------------------------------------------------
// Enums
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    File,
    AppleImport,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchMethod {
    MusicbrainzId,
    Isrc,
    Fuzzy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchStatus {
    Pending,
    Confirmed,
    Rejected,
}

macro_rules! text_enum {
    ($ty:ty, $(($variant:ident, $text:literal)),+ $(,)?) => {
        impl $ty {
            fn as_str(self) -> &'static str {
                match self {
                    $(<$ty>::$variant => $text,)+
                }
            }
        }

        impl FromSql for $ty {
            fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
                match value.as_str()? {
                    $($text => Ok(<$ty>::$variant),)+
                    other => Err(FromSqlError::Other(
                        format!("unknown {}: {other}", stringify!($ty)).into(),
                    )),
                }
            }
        }

        impl ToSql for $ty {
            fn to_sql(&self) -> Result<ToSqlOutput<'_>> {
                Ok(ToSqlOutput::from(self.as_str()))
            }
        }
    };
}

text_enum!(SourceKind, (File, "file"), (AppleImport, "apple_import"));
text_enum!(
    MatchMethod,
    (MusicbrainzId, "musicbrainz_id"),
    (Isrc, "isrc"),
    (Fuzzy, "fuzzy"),
);
text_enum!(
    MatchStatus,
    (Pending, "pending"),
    (Confirmed, "confirmed"),
    (Rejected, "rejected"),
);

// ---------------------------------------------------------------------------
// Track
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    pub id: i64,
    pub title: String,
    pub artist: String,
    pub album_artist: Option<String>,
    pub album: Option<String>,
    pub track_number: Option<i64>,
    pub disc_number: Option<i64>,
    pub year: Option<i64>,
    pub genre: Option<String>,
    pub duration_ms: Option<i64>,
    pub musicbrainz_recording_id: Option<String>,
    pub isrc: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct NewTrack {
    pub title: String,
    pub artist: String,
    pub album_artist: Option<String>,
    pub album: Option<String>,
    pub track_number: Option<i64>,
    pub disc_number: Option<i64>,
    pub year: Option<i64>,
    pub genre: Option<String>,
    pub duration_ms: Option<i64>,
    pub musicbrainz_recording_id: Option<String>,
    pub isrc: Option<String>,
}

fn track_from_row(row: &Row<'_>) -> Result<Track> {
    Ok(Track {
        id: row.get("id")?,
        title: row.get("title")?,
        artist: row.get("artist")?,
        album_artist: row.get("album_artist")?,
        album: row.get("album")?,
        track_number: row.get("track_number")?,
        disc_number: row.get("disc_number")?,
        year: row.get("year")?,
        genre: row.get("genre")?,
        duration_ms: row.get("duration_ms")?,
        musicbrainz_recording_id: row.get("musicbrainz_recording_id")?,
        isrc: row.get("isrc")?,
    })
}

pub fn insert_track(conn: &Connection, track: &NewTrack) -> Result<i64> {
    conn.execute(
        "INSERT INTO track (
            title, artist, album_artist, album, track_number, disc_number,
            year, genre, duration_ms, musicbrainz_recording_id, isrc
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            track.title,
            track.artist,
            track.album_artist,
            track.album,
            track.track_number,
            track.disc_number,
            track.year,
            track.genre,
            track.duration_ms,
            track.musicbrainz_recording_id,
            track.isrc,
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn get_track(conn: &Connection, id: i64) -> Result<Option<Track>> {
    conn.query_row("SELECT * FROM track WHERE id = ?1", params![id], track_from_row)
        .optional()
}

pub fn list_tracks(conn: &Connection) -> Result<Vec<Track>> {
    let mut stmt = conn.prepare("SELECT * FROM track")?;
    let rows = stmt.query_map([], track_from_row)?;
    rows.collect()
}

pub fn find_track_by_musicbrainz_id(conn: &Connection, mbid: &str) -> Result<Option<Track>> {
    conn.query_row(
        "SELECT * FROM track WHERE musicbrainz_recording_id = ?1",
        params![mbid],
        track_from_row,
    )
    .optional()
}

pub fn find_track_by_isrc(conn: &Connection, isrc: &str) -> Result<Option<Track>> {
    conn.query_row("SELECT * FROM track WHERE isrc = ?1", params![isrc], track_from_row)
        .optional()
}

// ---------------------------------------------------------------------------
// FileSource
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct FileSource {
    pub id: i64,
    pub track_id: Option<i64>,
    pub path: PathBuf,
    pub format: String,
    pub size_bytes: Option<i64>,
    pub modified_at: Option<String>,
    pub tag_title: Option<String>,
    pub tag_artist: Option<String>,
    pub tag_album_artist: Option<String>,
    pub tag_album: Option<String>,
    pub tag_track_number: Option<i64>,
    pub tag_disc_number: Option<i64>,
    pub tag_year: Option<i64>,
    pub tag_genre: Option<String>,
    pub duration_ms: Option<i64>,
    pub musicbrainz_recording_id: Option<String>,
    pub isrc: Option<String>,
}

/// Fields scanned fresh off a file on disk. Upserting by `path` never touches
/// `track_id` — a rescan must not silently unlink an already-matched file.
#[derive(Debug, Clone, Default)]
pub struct FileSourceUpsert {
    pub path: PathBuf,
    pub format: String,
    pub size_bytes: Option<i64>,
    pub modified_at: Option<String>,
    pub tag_title: Option<String>,
    pub tag_artist: Option<String>,
    pub tag_album_artist: Option<String>,
    pub tag_album: Option<String>,
    pub tag_track_number: Option<i64>,
    pub tag_disc_number: Option<i64>,
    pub tag_year: Option<i64>,
    pub tag_genre: Option<String>,
    pub duration_ms: Option<i64>,
    pub musicbrainz_recording_id: Option<String>,
    pub isrc: Option<String>,
}

fn file_source_from_row(row: &Row<'_>) -> Result<FileSource> {
    let path: String = row.get("path")?;
    Ok(FileSource {
        id: row.get("id")?,
        track_id: row.get("track_id")?,
        path: PathBuf::from(path),
        format: row.get("format")?,
        size_bytes: row.get("size_bytes")?,
        modified_at: row.get("modified_at")?,
        tag_title: row.get("tag_title")?,
        tag_artist: row.get("tag_artist")?,
        tag_album_artist: row.get("tag_album_artist")?,
        tag_album: row.get("tag_album")?,
        tag_track_number: row.get("tag_track_number")?,
        tag_disc_number: row.get("tag_disc_number")?,
        tag_year: row.get("tag_year")?,
        tag_genre: row.get("tag_genre")?,
        duration_ms: row.get("duration_ms")?,
        musicbrainz_recording_id: row.get("musicbrainz_recording_id")?,
        isrc: row.get("isrc")?,
    })
}

pub fn upsert_file_source(conn: &Connection, file: &FileSourceUpsert) -> Result<i64> {
    let path = file.path.to_string_lossy();
    conn.execute(
        "INSERT INTO file_source (
            path, format, size_bytes, modified_at, tag_title, tag_artist,
            tag_album_artist, tag_album, tag_track_number, tag_disc_number,
            tag_year, tag_genre, duration_ms, musicbrainz_recording_id, isrc,
            last_scanned_at
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                   strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
        ON CONFLICT(path) DO UPDATE SET
            format = excluded.format,
            size_bytes = excluded.size_bytes,
            modified_at = excluded.modified_at,
            tag_title = excluded.tag_title,
            tag_artist = excluded.tag_artist,
            tag_album_artist = excluded.tag_album_artist,
            tag_album = excluded.tag_album,
            tag_track_number = excluded.tag_track_number,
            tag_disc_number = excluded.tag_disc_number,
            tag_year = excluded.tag_year,
            tag_genre = excluded.tag_genre,
            duration_ms = excluded.duration_ms,
            musicbrainz_recording_id = excluded.musicbrainz_recording_id,
            isrc = excluded.isrc,
            last_scanned_at = excluded.last_scanned_at",
        params![
            path,
            file.format,
            file.size_bytes,
            file.modified_at,
            file.tag_title,
            file.tag_artist,
            file.tag_album_artist,
            file.tag_album,
            file.tag_track_number,
            file.tag_disc_number,
            file.tag_year,
            file.tag_genre,
            file.duration_ms,
            file.musicbrainz_recording_id,
            file.isrc,
        ],
    )?;
    conn.query_row(
        "SELECT id FROM file_source WHERE path = ?1",
        params![path],
        |row| row.get(0),
    )
}

pub fn list_unmatched_file_sources(conn: &Connection) -> Result<Vec<FileSource>> {
    let mut stmt = conn.prepare("SELECT * FROM file_source WHERE track_id IS NULL")?;
    let rows = stmt.query_map([], file_source_from_row)?;
    rows.collect()
}

pub fn set_file_source_track(conn: &Connection, id: i64, track_id: Option<i64>) -> Result<()> {
    conn.execute(
        "UPDATE file_source SET track_id = ?2 WHERE id = ?1",
        params![id, track_id],
    )?;
    Ok(())
}

// ---------------------------------------------------------------------------
// ImportBatch / AppleImportSource
// ---------------------------------------------------------------------------

pub fn insert_import_batch(conn: &Connection, source_format: &str, source_path: &str) -> Result<i64> {
    conn.execute(
        "INSERT INTO import_batch (source_format, source_path) VALUES (?1, ?2)",
        params![source_format, source_path],
    )?;
    Ok(conn.last_insert_rowid())
}

#[derive(Debug, Clone, PartialEq)]
pub struct AppleImportSource {
    pub id: i64,
    pub track_id: Option<i64>,
    pub import_batch_id: i64,
    pub source_row_ref: Option<String>,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub genre: Option<String>,
    pub year: Option<i64>,
    pub duration_ms: Option<i64>,
    pub play_count: Option<i64>,
    pub date_added: Option<String>,
    pub isrc: Option<String>,
    pub apple_music_id: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct NewAppleImportSource {
    pub import_batch_id: i64,
    pub source_row_ref: Option<String>,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub genre: Option<String>,
    pub year: Option<i64>,
    pub duration_ms: Option<i64>,
    pub play_count: Option<i64>,
    pub date_added: Option<String>,
    pub isrc: Option<String>,
    pub apple_music_id: Option<String>,
}

fn apple_import_source_from_row(row: &Row<'_>) -> Result<AppleImportSource> {
    Ok(AppleImportSource {
        id: row.get("id")?,
        track_id: row.get("track_id")?,
        import_batch_id: row.get("import_batch_id")?,
        source_row_ref: row.get("source_row_ref")?,
        title: row.get("title")?,
        artist: row.get("artist")?,
        album: row.get("album")?,
        genre: row.get("genre")?,
        year: row.get("year")?,
        duration_ms: row.get("duration_ms")?,
        play_count: row.get("play_count")?,
        date_added: row.get("date_added")?,
        isrc: row.get("isrc")?,
        apple_music_id: row.get("apple_music_id")?,
    })
}

pub fn insert_apple_import_source(conn: &Connection, row: &NewAppleImportSource) -> Result<i64> {
    conn.execute(
        "INSERT INTO apple_import_source (
            import_batch_id, source_row_ref, title, artist, album, genre,
            year, duration_ms, play_count, date_added, isrc, apple_music_id
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        params![
            row.import_batch_id,
            row.source_row_ref,
            row.title,
            row.artist,
            row.album,
            row.genre,
            row.year,
            row.duration_ms,
            row.play_count,
            row.date_added,
            row.isrc,
            row.apple_music_id,
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn list_unmatched_apple_import_sources(conn: &Connection) -> Result<Vec<AppleImportSource>> {
    let mut stmt = conn.prepare("SELECT * FROM apple_import_source WHERE track_id IS NULL")?;
    let rows = stmt.query_map([], apple_import_source_from_row)?;
    rows.collect()
}

pub fn set_apple_import_source_track(conn: &Connection, id: i64, track_id: Option<i64>) -> Result<()> {
    conn.execute(
        "UPDATE apple_import_source SET track_id = ?2 WHERE id = ?1",
        params![id, track_id],
    )?;
    Ok(())
}

// ---------------------------------------------------------------------------
// MatchCandidate
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct MatchCandidate {
    pub id: i64,
    pub source_kind: SourceKind,
    pub source_id: i64,
    pub candidate_track_id: i64,
    pub match_method: MatchMethod,
    pub confidence: f64,
    pub status: MatchStatus,
}

#[derive(Debug, Clone)]
pub struct NewMatchCandidate {
    pub source_kind: SourceKind,
    pub source_id: i64,
    pub candidate_track_id: i64,
    pub match_method: MatchMethod,
    pub confidence: f64,
    pub status: MatchStatus,
}

fn match_candidate_from_row(row: &Row<'_>) -> Result<MatchCandidate> {
    Ok(MatchCandidate {
        id: row.get("id")?,
        source_kind: row.get("source_kind")?,
        source_id: row.get("source_id")?,
        candidate_track_id: row.get("candidate_track_id")?,
        match_method: row.get("match_method")?,
        confidence: row.get("confidence")?,
        status: row.get("status")?,
    })
}

pub fn insert_match_candidate(conn: &Connection, candidate: &NewMatchCandidate) -> Result<i64> {
    conn.execute(
        "INSERT INTO match_candidate (
            source_kind, source_id, candidate_track_id, match_method, confidence, status
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            candidate.source_kind,
            candidate.source_id,
            candidate.candidate_track_id,
            candidate.match_method,
            candidate.confidence,
            candidate.status,
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn get_match_candidate(conn: &Connection, id: i64) -> Result<Option<MatchCandidate>> {
    conn.query_row(
        "SELECT * FROM match_candidate WHERE id = ?1",
        params![id],
        match_candidate_from_row,
    )
    .optional()
}

pub fn list_pending_match_candidates(conn: &Connection) -> Result<Vec<MatchCandidate>> {
    let mut stmt = conn.prepare("SELECT * FROM match_candidate WHERE status = 'pending'")?;
    let rows = stmt.query_map([], match_candidate_from_row)?;
    rows.collect()
}

pub fn set_match_candidate_status(conn: &Connection, id: i64, status: MatchStatus) -> Result<()> {
    conn.execute(
        "UPDATE match_candidate SET status = ?2, resolved_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
         WHERE id = ?1",
        params![id, status],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_track(title: &str, artist: &str) -> NewTrack {
        NewTrack {
            title: title.to_string(),
            artist: artist.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn schema_creates_cleanly() {
        open_in_memory().expect("in-memory db should initialize schema");
    }

    #[test]
    fn insert_and_get_track_roundtrips() {
        let conn = open_in_memory().unwrap();
        let id = insert_track(&conn, &new_track("Kid A", "Radiohead")).unwrap();

        let track = get_track(&conn, id).unwrap().expect("track should exist");
        assert_eq!(track.title, "Kid A");
        assert_eq!(track.artist, "Radiohead");
        assert_eq!(list_tracks(&conn).unwrap().len(), 1);
    }

    #[test]
    fn upsert_file_source_is_idempotent_by_path_and_preserves_track_id() {
        let conn = open_in_memory().unwrap();
        let track_id = insert_track(&conn, &new_track("Kid A", "Radiohead")).unwrap();

        let file = FileSourceUpsert {
            path: "/music/kid_a.flac".into(),
            format: "flac".to_string(),
            tag_title: Some("Kid A".to_string()),
            ..Default::default()
        };
        let source_id = upsert_file_source(&conn, &file).unwrap();
        set_file_source_track(&conn, source_id, Some(track_id)).unwrap();

        // Rescan of the same path must not clear the confirmed track_id.
        let rescanned = FileSourceUpsert {
            size_bytes: Some(1234),
            ..file
        };
        let same_id = upsert_file_source(&conn, &rescanned).unwrap();
        assert_eq!(same_id, source_id);

        let sources = list_unmatched_file_sources(&conn).unwrap();
        assert!(sources.is_empty(), "rescan should not unlink an already-matched file");
    }

    #[test]
    fn unmatched_file_sources_are_listed_until_linked() {
        let conn = open_in_memory().unwrap();
        let id = upsert_file_source(
            &conn,
            &FileSourceUpsert {
                path: "/music/unmatched.mp3".into(),
                format: "mp3".to_string(),
                ..Default::default()
            },
        )
        .unwrap();

        assert_eq!(list_unmatched_file_sources(&conn).unwrap().len(), 1);

        let track_id = insert_track(&conn, &new_track("Unmatched Song", "Some Artist")).unwrap();
        set_file_source_track(&conn, id, Some(track_id)).unwrap();
        assert!(list_unmatched_file_sources(&conn).unwrap().is_empty());
    }

    #[test]
    fn find_track_by_musicbrainz_id_and_isrc() {
        let conn = open_in_memory().unwrap();
        let track = NewTrack {
            musicbrainz_recording_id: Some("mbid-123".to_string()),
            isrc: Some("US-ABC-12-34567".to_string()),
            ..new_track("Idioteque", "Radiohead")
        };
        insert_track(&conn, &track).unwrap();

        assert!(find_track_by_musicbrainz_id(&conn, "mbid-123").unwrap().is_some());
        assert!(find_track_by_isrc(&conn, "US-ABC-12-34567").unwrap().is_some());
        assert!(find_track_by_musicbrainz_id(&conn, "nope").unwrap().is_none());
    }

    #[test]
    fn match_candidate_lifecycle() {
        let conn = open_in_memory().unwrap();
        let track_id = insert_track(&conn, &new_track("Idioteque", "Radiohead")).unwrap();
        let source_id = upsert_file_source(
            &conn,
            &FileSourceUpsert {
                path: "/music/idioteque.mp3".into(),
                format: "mp3".to_string(),
                ..Default::default()
            },
        )
        .unwrap();

        let candidate_id = insert_match_candidate(
            &conn,
            &NewMatchCandidate {
                source_kind: SourceKind::File,
                source_id,
                candidate_track_id: track_id,
                match_method: MatchMethod::Fuzzy,
                confidence: 0.92,
                status: MatchStatus::Pending,
            },
        )
        .unwrap();

        assert_eq!(list_pending_match_candidates(&conn).unwrap().len(), 1);

        set_match_candidate_status(&conn, candidate_id, MatchStatus::Confirmed).unwrap();
        set_file_source_track(&conn, source_id, Some(track_id)).unwrap();

        assert!(list_pending_match_candidates(&conn).unwrap().is_empty());
        let candidate = get_match_candidate(&conn, candidate_id).unwrap().unwrap();
        assert_eq!(candidate.status, MatchStatus::Confirmed);
    }

    #[test]
    fn apple_import_source_roundtrip() {
        let conn = open_in_memory().unwrap();
        let batch_id = insert_import_batch(&conn, "apple_music_csv", "/tmp/export.csv").unwrap();

        let id = insert_apple_import_source(
            &conn,
            &NewAppleImportSource {
                import_batch_id: batch_id,
                title: "Idioteque".to_string(),
                artist: "Radiohead".to_string(),
                ..Default::default()
            },
        )
        .unwrap();

        let unmatched = list_unmatched_apple_import_sources(&conn).unwrap();
        assert_eq!(unmatched.len(), 1);
        assert_eq!(unmatched[0].id, id);

        let track_id = insert_track(&conn, &new_track("Idioteque", "Radiohead")).unwrap();
        set_apple_import_source_track(&conn, id, Some(track_id)).unwrap();
        assert!(list_unmatched_apple_import_sources(&conn).unwrap().is_empty());
    }
}
