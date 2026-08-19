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

/// Field weights for combining per-field string similarity into one score.
/// Title carries the most signal, then artist; album is weakest since the
/// same recording can legitimately appear on many different albums (singles,
/// compilations, deluxe editions), so it's excluded entirely rather than
/// penalized when either side is missing one.
const TITLE_WEIGHT: f64 = 0.50;
const ARTIST_WEIGHT: f64 = 0.35;
const ALBUM_WEIGHT: f64 = 0.15;

/// A duration mismatch beyond this many milliseconds caps the score below
/// `FUZZY_MATCH_THRESHOLD` regardless of how similar the text is — a
/// title/artist match with a wildly different runtime is more likely a live
/// version, radio edit, or different song than the same recording with noisy
/// tags.
const DURATION_GATE_MS: i64 = 5_000;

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

/// Lowercases, strips punctuation, and collapses whitespace so that two
/// strings differing only in formatting noise ("Don't Stop" vs "Dont  stop")
/// compare as identical rather than being penalized for it.
fn normalize(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Normalizes both strings and runs `algo` over them, treating "either side
/// is empty after normalization" as no similarity at all rather than
/// deferring to whatever `algo` does with empty input (some `strsim`
/// functions treat two empty strings as identical, which would let an
/// untagged file match anything).
fn text_similarity(a: &str, b: &str, algo: impl Fn(&str, &str) -> f64) -> f64 {
    let a = normalize(a);
    let b = normalize(b);
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    algo(&a, &b)
}

/// Scores how likely `source` and `track` are the same song, as a value in
/// `0.0..=1.0`. Only called when there's no exact MusicBrainz ID/ISRC match,
/// so this is working from artist/title/album text (plus duration as a
/// sanity check) rather than a stable identifier.
///
/// Title and artist use different `strsim` algorithms because they have
/// different failure modes: `jaro_winkler` rewards matching prefixes, which
/// suits short artist names ("The Beatles" vs "Beatles"); `normalized_levenshtein`
/// is a plain edit-distance ratio, which suits catching typos/minor
/// variation in longer title/album strings.
fn score_similarity(source: &MatchableSource, track: &Track) -> f64 {
    let title_sim = text_similarity(&source.title, &track.title, strsim::normalized_levenshtein);
    let artist_sim = text_similarity(&source.artist, &track.artist, strsim::jaro_winkler);

    let (album_sim, album_weight) = match (source.album.as_deref(), track.album.as_deref()) {
        (Some(a), Some(b)) => {
            let sim = text_similarity(a, b, strsim::normalized_levenshtein);
            (sim, ALBUM_WEIGHT)
        }
        _ => (0.0, 0.0),
    };

    let total_weight = TITLE_WEIGHT + ARTIST_WEIGHT + album_weight;
    let score =
        (title_sim * TITLE_WEIGHT + artist_sim * ARTIST_WEIGHT + album_sim * album_weight) / total_weight;

    match (source.duration_ms, track.duration_ms) {
        (Some(a), Some(b)) if (a - b).abs() > DURATION_GATE_MS => score.min(0.5),
        _ => score,
    }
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

    fn matchable(title: &str, artist: &str, album: Option<&str>, duration_ms: Option<i64>) -> MatchableSource {
        MatchableSource {
            id: 0,
            kind: SourceKind::File,
            title: title.to_string(),
            artist: artist.to_string(),
            album: album.map(str::to_string),
            duration_ms,
            musicbrainz_recording_id: None,
            isrc: None,
        }
    }

    fn track_with(title: &str, artist: &str, album: Option<&str>, duration_ms: Option<i64>) -> Track {
        Track {
            id: 0,
            title: title.to_string(),
            artist: artist.to_string(),
            album_artist: None,
            album: album.map(str::to_string),
            track_number: None,
            disc_number: None,
            year: None,
            genre: None,
            duration_ms,
            musicbrainz_recording_id: None,
            isrc: None,
        }
    }

    #[test]
    fn score_similarity_is_high_for_formatting_noise_only() {
        let source = matchable("Idioteque", "Radiohead", Some("Kid A"), Some(247_000));
        let track = track_with("idioteque", "radiohead", Some("Kid A (Remastered)"), Some(247_500));
        assert!(score_similarity(&source, &track) >= FUZZY_MATCH_THRESHOLD);
    }

    #[test]
    fn score_similarity_is_low_for_different_songs_by_the_same_artist() {
        let source = matchable("Idioteque", "Radiohead", Some("Kid A"), Some(247_000));
        let track = track_with("Karma Police", "Radiohead", Some("OK Computer"), Some(261_000));
        assert!(score_similarity(&source, &track) < FUZZY_MATCH_THRESHOLD);
    }

    #[test]
    fn score_similarity_is_capped_when_duration_mismatches() {
        let source = matchable("Idioteque", "Radiohead", Some("Kid A"), Some(247_000));
        // Same title/artist/album text, but a wildly different runtime (e.g.
        // a live version) should not be treated as the same recording.
        let track = track_with("Idioteque", "Radiohead", Some("Kid A"), Some(400_000));
        assert!(score_similarity(&source, &track) < FUZZY_MATCH_THRESHOLD);
    }

    #[test]
    fn score_similarity_ignores_album_when_either_side_is_missing_one() {
        let source = matchable("Idioteque", "Radiohead", None, None);
        let track = track_with("Idioteque", "Radiohead", Some("Kid A"), None);
        assert!(score_similarity(&source, &track) >= FUZZY_MATCH_THRESHOLD);
    }
}
