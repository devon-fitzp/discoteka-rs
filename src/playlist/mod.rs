//! M3U / M3U8 playlist import and export. Parsing is plain-text, line-based
//! (no crate needed); resolving entries against the library is `dedup`-style
//! best-effort — an entry that doesn't match a scanned `file_source` keeps
//! its raw path rather than being dropped, since the file may just not be
//! scanned yet.

use std::path::{Path, PathBuf};

use rusqlite::Connection;

use crate::db::{self, PlaylistTrackInput};

#[derive(Debug, Clone, PartialEq)]
pub struct M3uEntry {
    /// Resolved against the M3U file's own directory (per the format's
    /// convention: relative entries are relative to the playlist file, not
    /// the working directory or the library root).
    pub path: PathBuf,
    pub duration_secs: Option<i64>,
    /// Raw `#EXTINF` label, typically "Artist - Title"; not split into
    /// fields since it's only ever a display fallback for unresolved
    /// entries, never a source of truth (`track_summary` is, once matched).
    pub display_title: Option<String>,
}

/// Parses an M3U/M3U8 file. Plain M3U (bare paths, one per line) and
/// Extended M3U (`#EXTM3U` + `#EXTINF:<secs>,<label>` before each path) are
/// both accepted; unrecognized `#`-prefixed directives are ignored rather
/// than rejected, since the format has several vendor extensions we don't
/// need to understand to extract a track list.
pub fn parse(m3u_path: &Path) -> anyhow::Result<Vec<M3uEntry>> {
    let contents = std::fs::read_to_string(m3u_path)?;
    let base_dir = m3u_path.parent().unwrap_or_else(|| Path::new("."));

    let mut entries = Vec::new();
    let mut pending_duration = None;
    let mut pending_title = None;

    for line in contents.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }

        if let Some(rest) = line.strip_prefix("#EXTINF:") {
            let (duration, label) = rest.split_once(',').unwrap_or((rest, ""));
            pending_duration = duration.trim().parse::<i64>().ok();
            pending_title = Some(label.trim()).filter(|s| !s.is_empty()).map(str::to_string);
            continue;
        }
        if line.starts_with('#') {
            continue;
        }

        let entry_path = Path::new(line);
        let resolved = if entry_path.is_absolute() {
            entry_path.to_path_buf()
        } else {
            base_dir.join(entry_path)
        };

        entries.push(M3uEntry {
            path: resolved,
            duration_secs: pending_duration.take(),
            display_title: pending_title.take(),
        });
    }

    Ok(entries)
}

/// Looks up `path` in `file_source`, trying its canonicalized form first
/// (matches however `library::scan` happened to store it) and falling back
/// to the literal resolved path so an as-yet-nonexistent or already-deleted
/// file still gets a lookup attempt rather than an early bail.
fn resolve_track_id(conn: &Connection, path: &Path) -> anyhow::Result<Option<i64>> {
    let mut candidates = Vec::with_capacity(2);
    if let Ok(canonical) = path.canonicalize() {
        candidates.push(canonical.to_string_lossy().to_string());
    }
    candidates.push(path.to_string_lossy().to_string());

    for candidate in candidates {
        if let Some(file_source) = db::find_file_source_by_path(conn, &candidate)? {
            if file_source.track_id.is_some() {
                return Ok(file_source.track_id);
            }
        }
    }
    Ok(None)
}

/// Imports `m3u_path` as a new playlist named after the file's stem. Each
/// entry is matched against `file_source` where possible; unmatched entries
/// are kept with their raw path rather than skipped (mirrors
/// `library::scan`'s "log and skip the failure, not the file" approach —
/// here it's "keep the row, not the match"). Returns the new playlist's id.
pub fn import(conn: &Connection, m3u_path: &Path) -> anyhow::Result<i64> {
    let entries = parse(m3u_path)?;

    let name = m3u_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Untitled Playlist")
        .to_string();

    let mut inputs = Vec::with_capacity(entries.len());
    for entry in &entries {
        inputs.push(PlaylistTrackInput {
            track_id: resolve_track_id(conn, &entry.path)?,
            raw_path: Some(entry.path.to_string_lossy().to_string()),
        });
    }

    let playlist_id = db::insert_playlist(conn, &name, Some(&m3u_path.to_string_lossy()))?;
    db::set_playlist_tracks(conn, playlist_id, &inputs)?;
    Ok(playlist_id)
}

/// Writes `playlist_id` out as an Extended M3U file at `out_path`. Entries
/// with neither a resolved track nor a raw path (shouldn't currently occur —
/// import always sets `raw_path` — but a manually-built playlist could hit
/// this someday) are skipped rather than writing a blank path line, which
/// would silently corrupt the file for every player that reads it.
pub fn export(conn: &Connection, playlist_id: i64, out_path: &Path) -> anyhow::Result<()> {
    let entries = db::list_playlist_tracks(conn, playlist_id)?;

    let mut out = String::from("#EXTM3U\n");
    for entry in &entries {
        let Some(path) = &entry.raw_path else { continue };

        let duration_secs = entry.duration_ms.map(|ms| ms / 1000).unwrap_or(-1);
        let label = match (&entry.artist, &entry.title) {
            (Some(artist), Some(title)) => format!("{artist} - {title}"),
            (None, Some(title)) => title.clone(),
            _ => path.clone(),
        };

        out.push_str(&format!("#EXTINF:{duration_secs},{label}\n"));
        out.push_str(path);
        out.push('\n');
    }

    std::fs::write(out_path, out)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{FileSourceUpsert, NewTrack};

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("discoteka-playlist-test-{}-{name}", std::process::id()))
    }

    #[test]
    fn parses_extended_m3u_with_relative_and_absolute_paths() {
        let dir = temp_path("relative-dir");
        std::fs::create_dir_all(&dir).unwrap();
        let m3u_path = dir.join("mix.m3u8");
        std::fs::write(
            &m3u_path,
            "#EXTM3U\n\
             #EXTINF:213,Radiohead - Idioteque\n\
             ../Radiohead/Kid A/04 Idioteque.mp3\n\
             #EXTINF:-1,Untitled\n\
             /absolute/path/song.flac\n",
        )
        .unwrap();

        let entries = parse(&m3u_path).unwrap();
        std::fs::remove_dir_all(&dir).ok();

        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].duration_secs, Some(213));
        assert_eq!(entries[0].display_title.as_deref(), Some("Radiohead - Idioteque"));
        assert_eq!(
            entries[0].path,
            dir.join("../Radiohead/Kid A/04 Idioteque.mp3"),
            "relative entry should resolve against the M3U file's own directory, not cwd"
        );
        assert_eq!(entries[1].path, PathBuf::from("/absolute/path/song.flac"));
    }

    #[test]
    fn parses_plain_m3u_without_extinf_metadata() {
        let m3u_path = temp_path("plain.m3u");
        std::fs::write(&m3u_path, "/music/a.mp3\n/music/b.mp3\n").unwrap();

        let entries = parse(&m3u_path).unwrap();
        std::fs::remove_file(&m3u_path).ok();

        assert_eq!(entries.len(), 2);
        assert!(entries.iter().all(|e| e.duration_secs.is_none() && e.display_title.is_none()));
    }

    #[test]
    fn import_resolves_scanned_files_and_keeps_unresolved_ones() {
        let conn = db::open_in_memory().unwrap();

        let dir = temp_path("import-dir");
        std::fs::create_dir_all(&dir).unwrap();
        let scanned_file = dir.join("idioteque.mp3");
        std::fs::write(&scanned_file, b"fake audio").unwrap();

        let track_id = db::insert_track(&conn, &NewTrack {
            title: "Idioteque".to_string(),
            artist: "Radiohead".to_string(),
            ..Default::default()
        })
        .unwrap();
        let source_id = db::upsert_file_source(
            &conn,
            &FileSourceUpsert {
                path: scanned_file.canonicalize().unwrap(),
                format: "mp3".to_string(),
                ..Default::default()
            },
        )
        .unwrap();
        db::set_file_source_track(&conn, source_id, Some(track_id)).unwrap();

        let m3u_path = dir.join("mix.m3u");
        std::fs::write(&m3u_path, "idioteque.mp3\n/never/scanned/other.mp3\n").unwrap();

        let playlist_id = import(&conn, &m3u_path).unwrap();
        std::fs::remove_dir_all(&dir).ok();

        let entries = db::list_playlist_tracks(&conn, playlist_id).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].track_id, Some(track_id), "scanned file should resolve to its track");
        assert_eq!(entries[1].track_id, None, "never-scanned file should stay unresolved, not be dropped");
        assert!(entries[1].raw_path.as_deref().unwrap().ends_with("other.mp3"));

        let playlist = db::get_playlist(&conn, playlist_id).unwrap().unwrap();
        assert_eq!(playlist.name, "mix", "playlist name defaults to the M3U file's stem");
    }

    #[test]
    fn export_then_parse_roundtrips_paths_and_metadata() {
        let conn = db::open_in_memory().unwrap();
        let track_id = db::insert_track(&conn, &NewTrack {
            title: "Idioteque".to_string(),
            artist: "Radiohead".to_string(),
            duration_ms: Some(213_000),
            ..Default::default()
        })
        .unwrap();

        let playlist_id = db::insert_playlist(&conn, "Roundtrip", None).unwrap();
        db::set_playlist_tracks(
            &conn,
            playlist_id,
            &[PlaylistTrackInput {
                track_id: Some(track_id),
                raw_path: Some("/music/idioteque.flac".to_string()),
            }],
        )
        .unwrap();

        let out_path = temp_path("export.m3u8");
        export(&conn, playlist_id, &out_path).unwrap();
        let reparsed = parse(&out_path).unwrap();
        std::fs::remove_file(&out_path).ok();

        assert_eq!(reparsed.len(), 1);
        assert_eq!(reparsed[0].path, PathBuf::from("/music/idioteque.flac"));
        assert_eq!(reparsed[0].duration_secs, Some(213));
        assert_eq!(reparsed[0].display_title.as_deref(), Some("Radiohead - Idioteque"));
    }
}
