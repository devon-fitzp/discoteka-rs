//! Parses exported streaming-service library data (starting with Apple Music
//! CSV exports) into a common `ImportedTrack` record, then upserts
//! `apple_import_source` rows. Only ever writes rows with `track_id` left
//! untouched — matching those rows to a canonical `track` is `dedup`'s job.

use std::collections::HashMap;
use std::io::Read;
use std::path::Path;

use rusqlite::Connection;

use crate::db::{self, NewAppleImportSource};

pub struct ImportedTrack {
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

// Column name candidates per field, tried in order. Apple's export schema
// has shifted across export vintages, so we match loosely by lowercased
// header name rather than pin to one exact column set.
const TITLE_COLUMNS: &[&str] = &["title", "track name", "name"];
const ARTIST_COLUMNS: &[&str] = &["artist", "track artist"];
const ALBUM_COLUMNS: &[&str] = &["album"];
const GENRE_COLUMNS: &[&str] = &["genre"];
const YEAR_COLUMNS: &[&str] = &["year", "release year"];
const DURATION_MS_COLUMNS: &[&str] = &["duration in millis", "duration (milliseconds)", "duration ms"];
const PLAY_COUNT_COLUMNS: &[&str] = &["track play count", "play count", "plays"];
const DATE_ADDED_COLUMNS: &[&str] =
    &["date added to library", "date added", "date added to icloud music library"];
const ISRC_COLUMNS: &[&str] = &["isrc"];
const APPLE_MUSIC_ID_COLUMNS: &[&str] = &["apple music track identifier", "track identifier", "apple id"];

struct ColumnIndex {
    by_name: HashMap<String, usize>,
}

impl ColumnIndex {
    fn from_headers(headers: &csv::StringRecord) -> Self {
        let by_name = headers
            .iter()
            .enumerate()
            .map(|(i, h)| (h.trim().to_lowercase(), i))
            .collect();
        ColumnIndex { by_name }
    }

    fn get<'r>(&self, record: &'r csv::StringRecord, candidates: &[&str]) -> Option<&'r str> {
        candidates
            .iter()
            .find_map(|c| self.by_name.get(*c))
            .and_then(|&i| record.get(i))
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }
}

pub fn parse_apple_music_csv(path: &Path) -> anyhow::Result<Vec<ImportedTrack>> {
    let file = std::fs::File::open(path)?;
    parse_apple_music_csv_from_reader(file)
}

fn parse_apple_music_csv_from_reader<R: Read>(reader: R) -> anyhow::Result<Vec<ImportedTrack>> {
    let mut csv_reader = csv::ReaderBuilder::new().flexible(true).from_reader(reader);
    let columns = ColumnIndex::from_headers(csv_reader.headers()?);

    let mut tracks = Vec::new();
    for result in csv_reader.records() {
        let record = result?;
        let (Some(title), Some(artist)) =
            (columns.get(&record, TITLE_COLUMNS), columns.get(&record, ARTIST_COLUMNS))
        else {
            continue;
        };

        tracks.push(ImportedTrack {
            title: title.to_string(),
            artist: artist.to_string(),
            album: columns.get(&record, ALBUM_COLUMNS).map(str::to_string),
            genre: columns.get(&record, GENRE_COLUMNS).map(str::to_string),
            year: columns.get(&record, YEAR_COLUMNS).and_then(|s| s.parse().ok()),
            duration_ms: columns.get(&record, DURATION_MS_COLUMNS).and_then(|s| s.parse().ok()),
            play_count: columns.get(&record, PLAY_COUNT_COLUMNS).and_then(|s| s.parse().ok()),
            date_added: columns.get(&record, DATE_ADDED_COLUMNS).map(str::to_string),
            isrc: columns.get(&record, ISRC_COLUMNS).map(str::to_string),
            apple_music_id: columns.get(&record, APPLE_MUSIC_ID_COLUMNS).map(str::to_string),
        });
    }
    Ok(tracks)
}

/// Parses `path` as an Apple Music CSV export and upserts every row as an
/// `apple_import_source`, recording a new `import_batch` for traceability.
/// Returns the number of rows imported.
pub fn import_apple_music_csv(conn: &Connection, path: &Path) -> anyhow::Result<usize> {
    let tracks = parse_apple_music_csv(path)?;
    let batch_id = db::insert_import_batch(conn, "apple_music_csv", &path.to_string_lossy())?;

    for (i, track) in tracks.iter().enumerate() {
        db::insert_apple_import_source(
            conn,
            &NewAppleImportSource {
                import_batch_id: batch_id,
                // +2: 1-indexed rows, plus the header row.
                source_row_ref: Some((i + 2).to_string()),
                title: track.title.clone(),
                artist: track.artist.clone(),
                album: track.album.clone(),
                genre: track.genre.clone(),
                year: track.year,
                duration_ms: track.duration_ms,
                play_count: track.play_count,
                date_added: track.date_added.clone(),
                isrc: track.isrc.clone(),
                apple_music_id: track.apple_music_id.clone(),
            },
        )?;
    }
    Ok(tracks.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_known_apple_export_columns_case_insensitively() {
        let csv = "\
Title,Artist,Album,Genre,ISRC,Apple Music Track Identifier,Track Play Count,Date Added To Library
Idioteque,Radiohead,Kid A,Electronic,GBAYE0000123,123456789,42,2020-01-15
,Missing Title Artist,Some Album,,,,,
";
        let tracks = parse_apple_music_csv_from_reader(csv.as_bytes()).unwrap();

        assert_eq!(tracks.len(), 1, "rows missing title/artist should be skipped");
        let t = &tracks[0];
        assert_eq!(t.title, "Idioteque");
        assert_eq!(t.artist, "Radiohead");
        assert_eq!(t.album.as_deref(), Some("Kid A"));
        assert_eq!(t.isrc.as_deref(), Some("GBAYE0000123"));
        assert_eq!(t.apple_music_id.as_deref(), Some("123456789"));
        assert_eq!(t.play_count, Some(42));
        assert_eq!(t.date_added.as_deref(), Some("2020-01-15"));
    }

    #[test]
    fn matches_alternate_header_spellings() {
        let csv = "Track Name,Track Artist,Duration (Milliseconds)\nKid A,Radiohead,247000\n";
        let tracks = parse_apple_music_csv_from_reader(csv.as_bytes()).unwrap();

        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].duration_ms, Some(247_000));
    }

    #[test]
    fn import_writes_batch_and_unmatched_rows() {
        let conn = db::open_in_memory().unwrap();
        let dir = std::env::temp_dir();
        let path = dir.join(format!("discoteka-import-test-{}.csv", std::process::id()));
        std::fs::write(&path, "Title,Artist\nIdioteque,Radiohead\nKarma Police,Radiohead\n").unwrap();

        let count = import_apple_music_csv(&conn, &path).unwrap();
        std::fs::remove_file(&path).ok();

        assert_eq!(count, 2);
        let unmatched = db::list_unmatched_apple_import_sources(&conn).unwrap();
        assert_eq!(unmatched.len(), 2);
        assert!(unmatched.iter().all(|r| r.track_id.is_none()));
    }
}
