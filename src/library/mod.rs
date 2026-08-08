//! Scans the local file library and extracts tag metadata into the SQLite
//! index. Only ever writes `file_source` rows with `track_id` left
//! untouched — matching those rows to a canonical `track` is `dedup`'s job.

use std::path::Path;
use std::time::UNIX_EPOCH;

use jwalk::WalkDir;
use lofty::prelude::*;
use rusqlite::Connection;

use crate::db::{self, FileSourceUpsert};

const SUPPORTED_EXTENSIONS: &[&str] =
    &["mp3", "flac", "m4a", "m4p", "aac", "ogg", "wav", "aiff", "ape", "wv"];

/// Recursively scans `root` for supported audio files and upserts each one
/// into `file_source`. Returns the number of files successfully scanned.
/// Files that fail to parse are logged and skipped rather than aborting the
/// whole scan.
pub fn scan(conn: &Connection, root: &Path) -> anyhow::Result<usize> {
    let mut scanned = 0;
    for entry in WalkDir::new(root) {
        let entry = entry?;
        if !entry.file_type().is_file() {
            continue;
        }

        let path = entry.path();
        if !has_supported_extension(&path) {
            continue;
        }

        match read_file_source(&path) {
            Ok(upsert) => {
                db::upsert_file_source(conn, &upsert)?;
                scanned += 1;
            }
            Err(err) => {
                tracing::warn!(?path, %err, "failed to read tags, skipping file");
            }
        }
    }
    Ok(scanned)
}

fn has_supported_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| SUPPORTED_EXTENSIONS.contains(&ext.to_lowercase().as_str()))
}

fn read_file_source(path: &Path) -> anyhow::Result<FileSourceUpsert> {
    let metadata = std::fs::metadata(path)?;
    let tagged_file = lofty::read_from_path(path)?;
    let properties = tagged_file.properties();
    let tag = tagged_file.primary_tag().or_else(|| tagged_file.first_tag());

    let format = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_lowercase();

    // No ISO8601 formatter available without pulling in a datetime crate for
    // this alone — store as Unix seconds, which is all rescan-diffing needs.
    let modified_at = metadata
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs().to_string());

    Ok(FileSourceUpsert {
        path: path.to_path_buf(),
        format,
        size_bytes: Some(metadata.len() as i64),
        modified_at,
        tag_title: tag.and_then(|t| t.title()).map(|s| s.into_owned()),
        tag_artist: tag.and_then(|t| t.artist()).map(|s| s.into_owned()),
        tag_album_artist: tag
            .and_then(|t| t.get_string(ItemKey::AlbumArtist))
            .map(String::from),
        tag_album: tag.and_then(|t| t.album()).map(|s| s.into_owned()),
        tag_track_number: tag.and_then(|t| t.track()).map(i64::from),
        tag_disc_number: tag.and_then(|t| t.disk()).map(i64::from),
        tag_year: tag.and_then(|t| t.date()).map(|d| i64::from(d.year)),
        tag_genre: tag.and_then(|t| t.genre()).map(|s| s.into_owned()),
        duration_ms: Some(properties.duration().as_millis() as i64),
        musicbrainz_recording_id: tag
            .and_then(|t| t.get_string(ItemKey::MusicBrainzRecordingId))
            .map(String::from),
        isrc: tag.and_then(|t| t.get_string(ItemKey::Isrc)).map(String::from),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extension_filter_is_case_insensitive_and_excludes_non_audio() {
        assert!(has_supported_extension(Path::new("song.mp3")));
        assert!(has_supported_extension(Path::new("song.FLAC")));
        assert!(has_supported_extension(Path::new("song.M4A")));
        assert!(!has_supported_extension(Path::new("cover.jpg")));
        assert!(!has_supported_extension(Path::new("song")));
    }
}
