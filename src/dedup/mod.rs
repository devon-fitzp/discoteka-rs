//! Matches unattached `file_source`/`apple_import_source` rows against the
//! canonical `track` table. This is the only module that writes `track` and
//! `match_candidate`, and the only one that sets `track_id` on a source row.
//!
//! Matching priority: exact embedded MusicBrainz Recording ID or ISRC first
//! (confident enough to link immediately), then fuzzy artist/title/album
//! similarity as a fallback (never confident enough to auto-link — always
//! surfaces as a `pending` `match_candidate` for manual confirmation).

use rusqlite::Connection;

use crate::db::{
    self, AppleImportSource, FileSource, MatchMethod, MatchStatus, NewMatchCandidate, NewTrack,
    SourceKind, Track,
};

/// Minimum similarity score (0.0–1.0) for a fuzzy match to surface as a
/// pending candidate at all. Below this, a source just falls through to
/// "create a new track" rather than proposing an unlikely pairing.
const FUZZY_MATCH_THRESHOLD: f64 = 0.80;

/// A unified view over `FileSource`/`AppleImportSource` fields relevant to
/// matching, so the matching logic doesn't need to care which table a row
/// came from.
struct MatchableSource {
    id: i64,
    kind: SourceKind,
    title: String,
    artist: String,
    album: Option<String>,
    duration_ms: Option<i64>,
    musicbrainz_recording_id: Option<String>,
    isrc: Option<String>,
}

impl From<&FileSource> for MatchableSource {
    fn from(f: &FileSource) -> Self {
        MatchableSource {
            id: f.id,
            kind: SourceKind::File,
            title: f.tag_title.clone().unwrap_or_default(),
            artist: f.tag_artist.clone().unwrap_or_default(),
            album: f.tag_album.clone(),
            duration_ms: f.duration_ms,
            musicbrainz_recording_id: f.musicbrainz_recording_id.clone(),
            isrc: f.isrc.clone(),
        }
    }
}

impl From<&AppleImportSource> for MatchableSource {
    fn from(a: &AppleImportSource) -> Self {
        MatchableSource {
            id: a.id,
            kind: SourceKind::AppleImport,
            title: a.title.clone(),
            artist: a.artist.clone(),
            album: a.album.clone(),
            duration_ms: a.duration_ms,
            musicbrainz_recording_id: None,
            isrc: a.isrc.clone(),
        }
    }
}

/// Runs one matching pass over every source with `track_id IS NULL`.
pub fn run_matching(conn: &Connection) -> anyhow::Result<()> {
    for file in db::list_unmatched_file_sources(conn)? {
        process_source(conn, MatchableSource::from(&file))?;
    }
    for row in db::list_unmatched_apple_import_sources(conn)? {
        process_source(conn, MatchableSource::from(&row))?;
    }
    Ok(())
}

fn process_source(conn: &Connection, source: MatchableSource) -> anyhow::Result<()> {
    if let Some((track, method)) = find_exact_match(conn, &source)? {
        set_source_track(conn, &source, Some(track.id))?;
        db::insert_match_candidate(
            conn,
            &NewMatchCandidate {
                source_kind: source.kind,
                source_id: source.id,
                candidate_track_id: track.id,
                match_method: method,
                confidence: 1.0,
                status: MatchStatus::Confirmed,
            },
        )?;
        return Ok(());
    }

    let candidates = fuzzy_candidates(conn, &source)?;
    if candidates.is_empty() {
        let track_id = create_track_from_source(conn, &source)?;
        set_source_track(conn, &source, Some(track_id))?;
    } else {
        for (track_id, confidence) in candidates {
            db::insert_match_candidate(
                conn,
                &NewMatchCandidate {
                    source_kind: source.kind,
                    source_id: source.id,
                    candidate_track_id: track_id,
                    match_method: MatchMethod::Fuzzy,
                    confidence,
                    status: MatchStatus::Pending,
                },
            )?;
        }
    }
    Ok(())
}

fn find_exact_match(
    conn: &Connection,
    source: &MatchableSource,
) -> rusqlite::Result<Option<(Track, MatchMethod)>> {
    if let Some(mbid) = source.musicbrainz_recording_id.as_deref().filter(|s| !s.is_empty()) {
        if let Some(track) = db::find_track_by_musicbrainz_id(conn, mbid)? {
            return Ok(Some((track, MatchMethod::MusicbrainzId)));
        }
    }
    if let Some(isrc) = source.isrc.as_deref().filter(|s| !s.is_empty()) {
        if let Some(track) = db::find_track_by_isrc(conn, isrc)? {
            return Ok(Some((track, MatchMethod::Isrc)));
        }
    }
    Ok(None)
}

fn create_track_from_source(conn: &Connection, source: &MatchableSource) -> rusqlite::Result<i64> {
    db::insert_track(
        conn,
        &NewTrack {
            title: source.title.clone(),
            artist: source.artist.clone(),
            album: source.album.clone(),
            duration_ms: source.duration_ms,
            musicbrainz_recording_id: source.musicbrainz_recording_id.clone(),
            isrc: source.isrc.clone(),
            ..Default::default()
        },
    )
}

fn set_source_track(
    conn: &Connection,
    source: &MatchableSource,
    track_id: Option<i64>,
) -> rusqlite::Result<()> {
    match source.kind {
        SourceKind::File => db::set_file_source_track(conn, source.id, track_id),
        SourceKind::AppleImport => db::set_apple_import_source_track(conn, source.id, track_id),
    }
}

fn fuzzy_candidates(conn: &Connection, source: &MatchableSource) -> rusqlite::Result<Vec<(i64, f64)>> {
    let tracks = db::list_tracks(conn)?;
    let mut candidates: Vec<(i64, f64)> = tracks
        .iter()
        .filter_map(|track| {
            let score = score_similarity(source, track);
            (score >= FUZZY_MATCH_THRESHOLD).then_some((track.id, score))
        })
        .collect();
    candidates.sort_by(|a, b| b.1.total_cmp(&a.1));
    Ok(candidates)
}

/// Scores how likely `source` and `track` are the same song, as a value in
/// `0.0..=1.0`. Only called when there's no exact MusicBrainz ID/ISRC match,
/// so this is working from artist/title/album text alone (`strsim` is
/// already a dependency for this).
fn score_similarity(source: &MatchableSource, track: &Track) -> f64 {
    // TODO(human): implement the similarity scoring.
    let _ = (source, track);
    0.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::FileSourceUpsert;

    fn radiohead_file(path: &str, mbid: Option<&str>, isrc: Option<&str>) -> FileSourceUpsert {
        FileSourceUpsert {
            path: path.into(),
            format: "flac".to_string(),
            tag_title: Some("Idioteque".to_string()),
            tag_artist: Some("Radiohead".to_string()),
            tag_album: Some("Kid A".to_string()),
            musicbrainz_recording_id: mbid.map(str::to_string),
            isrc: isrc.map(str::to_string),
            ..Default::default()
        }
    }

    #[test]
    fn exact_musicbrainz_id_match_links_immediately() {
        let conn = db::open_in_memory().unwrap();
        let track_id = db::insert_track(
            &conn,
            &NewTrack {
                title: "Idioteque".to_string(),
                artist: "Radiohead".to_string(),
                musicbrainz_recording_id: Some("mbid-abc".to_string()),
                ..Default::default()
            },
        )
        .unwrap();

        let source_id =
            db::upsert_file_source(&conn, &radiohead_file("/music/a.flac", Some("mbid-abc"), None)).unwrap();

        run_matching(&conn).unwrap();

        let file = db::list_unmatched_file_sources(&conn).unwrap();
        assert!(file.is_empty(), "exact mbid match should link the file");

        let candidates = db::list_pending_match_candidates(&conn).unwrap();
        assert!(candidates.is_empty(), "exact matches should not stay pending");

        let _ = (track_id, source_id);
    }

    #[test]
    fn exact_isrc_match_links_immediately() {
        let conn = db::open_in_memory().unwrap();
        db::insert_track(
            &conn,
            &NewTrack {
                title: "Idioteque".to_string(),
                artist: "Radiohead".to_string(),
                isrc: Some("GBAYE0000123".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        db::upsert_file_source(&conn, &radiohead_file("/music/b.flac", None, Some("GBAYE0000123"))).unwrap();

        run_matching(&conn).unwrap();

        assert!(db::list_unmatched_file_sources(&conn).unwrap().is_empty());
    }

    #[test]
    fn unmatched_source_with_no_similar_tracks_creates_a_new_track() {
        let conn = db::open_in_memory().unwrap();
        // An existing, completely unrelated track should never be treated
        // as a match for a wildly dissimilar source.
        db::insert_track(
            &conn,
            &NewTrack {
                title: "Bohemian Rhapsody".to_string(),
                artist: "Queen".to_string(),
                ..Default::default()
            },
        )
        .unwrap();
        db::upsert_file_source(&conn, &radiohead_file("/music/c.flac", None, None)).unwrap();

        run_matching(&conn).unwrap();

        let unmatched = db::list_unmatched_file_sources(&conn).unwrap();
        assert!(unmatched.is_empty(), "source should end up linked to a (new) track");

        let tracks = db::list_tracks(&conn).unwrap();
        assert_eq!(tracks.len(), 2, "a new track should have been created for the unmatched source");
    }
}
