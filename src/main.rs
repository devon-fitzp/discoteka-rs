mod db;
mod dedup;
mod import;
mod library;
mod playback;
mod playlist;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use directories::UserDirs;
use rfd::FileDialog;
use rusqlite::Connection;
use slint::{ModelRc, VecModel};

slint::include_modules!();

/// Shared state read/written by the artist/album/playlist click callbacks.
/// `conn` only ever needs shared read access — rusqlite's query methods take
/// `&self` — so `Rc` alone (no `RefCell`) is enough for it.
struct AppState {
    conn: Rc<Connection>,
    selected_artist: RefCell<Option<String>>,
    selected_playlist: RefCell<Option<String>>,
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt::init();

    let ui = AppWindow::new()?;

    let player = playback::PlayerHandle::new()?;

    let conn = match db::db_path() {
        Some(path) => db::open(&path)?,
        None => db::open_in_memory()?,
    };

    match library_scan_dir() {
        Some(dir) => match library::scan(&conn, &dir) {
            Ok(scanned) => {
                dedup::run_matching(&conn)?;
                let pending = db::list_unmatched_file_sources(&conn)?.len();
                tracing::info!(dir = %dir.display(), scanned, pending, "library scan complete");
            }
            Err(err) => tracing::error!(?err, dir = %dir.display(), "library scan failed"),
        },
        None => tracing::warn!("no library directory configured or found; skipping scan"),
    }

    let state = Rc::new(AppState {
        conn: Rc::new(conn),
        selected_artist: RefCell::new(None),
        selected_playlist: RefCell::new(None),
    });

    if let Err(err) = load_library_view(&ui, &state) {
        tracing::error!(?err, "failed to load library view");
    }
    if let Err(err) = load_playlists(&ui, &state) {
        tracing::error!(?err, "failed to load playlists");
    }

    {
        let state = state.clone();
        let ui_weak = ui.as_weak();
        ui.on_artist_clicked(move |name| {
            let ui = ui_weak.unwrap();
            if let Err(err) = select_artist(&ui, &state, &name) {
                tracing::error!(?err, %name, "failed to select artist");
            }
        });
    }
    {
        let state = state.clone();
        let ui_weak = ui.as_weak();
        ui.on_album_clicked(move |album| {
            let ui = ui_weak.unwrap();
            let artist = state.selected_artist.borrow().clone();
            if let Some(artist) = artist {
                if let Err(err) = select_album(&ui, &state, &artist, &album) {
                    tracing::error!(?err, %artist, %album, "failed to select album");
                }
            }
        });
    }
    {
        let state = state.clone();
        let ui_weak = ui.as_weak();
        ui.on_playlist_clicked(move |name| {
            let ui = ui_weak.unwrap();
            if let Err(err) = select_playlist(&ui, &state, &name) {
                tracing::error!(?err, %name, "failed to select playlist");
            }
        });
    }
    {
        let state = state.clone();
        let ui_weak = ui.as_weak();
        ui.on_import_playlist_clicked(move || {
            let Some(path) = FileDialog::new().add_filter("M3U Playlist", &["m3u", "m3u8"]).pick_file()
            else {
                return;
            };
            let ui = ui_weak.unwrap();
            match playlist::import(&state.conn, &path) {
                Ok(playlist_id) => match db::get_playlist(&state.conn, playlist_id) {
                    Ok(Some(playlist)) => {
                        if let Err(err) = select_playlist(&ui, &state, &playlist.name) {
                            tracing::error!(?err, "failed to load imported playlist");
                        }
                    }
                    Ok(None) => {}
                    Err(err) => tracing::error!(?err, "failed to read back imported playlist"),
                },
                Err(err) => tracing::error!(?err, path = %path.display(), "failed to import M3U playlist"),
            }
        });
    }
    {
        let state = state.clone();
        ui.on_export_playlist_clicked(move || {
            let Some(name) = state.selected_playlist.borrow().clone() else { return };
            let Ok(playlists) = db::list_playlist_summaries(&state.conn) else { return };
            let Some(playlist) = playlists.iter().find(|p| p.name == name) else { return };

            let Some(path) = FileDialog::new()
                .set_file_name(format!("{}.m3u8", playlist.name))
                .add_filter("M3U Playlist", &["m3u8"])
                .save_file()
            else {
                return;
            };
            if let Err(err) = playlist::export(&state.conn, playlist.id, &path) {
                tracing::error!(?err, path = %path.display(), "failed to export playlist");
            }
        });
    }

    // Hardcoded for this scaffold — real file selection comes with the
    // library-scanning milestone. Point this at any local audio file to test.
    let test_file: PathBuf = std::env::var("DISCOTEKA_TEST_FILE")
        .unwrap_or_else(|_| "test.mp3".to_string())
        .into();
    println!("{}", test_file.display());

    ui.set_now_playing(test_file.display().to_string().into());

    ui.on_play_clicked(move || {
        if let Err(err) = player.play_file(&test_file) {
            tracing::error!(?err, "failed to play file");
        }
    });

    ui.run()?;
    Ok(())
}

/// Directory to scan for audio files: `DISCOTEKA_MUSIC_DIR` if set, else the
/// OS-reported audio directory (e.g. `~/Music`), if the platform has one.
fn library_scan_dir() -> Option<PathBuf> {
    std::env::var("DISCOTEKA_MUSIC_DIR")
        .ok()
        .map(PathBuf::from)
        .or_else(|| UserDirs::new().and_then(|dirs| dirs.audio_dir().map(|p| p.to_path_buf())))
}

/// Loads the initial Library tab state: full artist list, with the first
/// artist (and its first album) auto-selected so the window doesn't open
/// empty.
fn load_library_view(ui: &AppWindow, state: &Rc<AppState>) -> anyhow::Result<()> {
    let artists = db::list_artist_summaries(&state.conn)?;
    match artists.first() {
        Some(first) => select_artist(ui, state, &first.name.clone())?,
        None => {
            ui.set_artists(rows_model(Vec::new()));
            ui.set_albums(rows_model(Vec::new()));
            ui.set_tracks(rows_model(Vec::new()));
            ui.set_selected_artist_name("".into());
            ui.set_selected_artist_subtitle("".into());
            ui.set_selected_album_title("".into());
        }
    }
    Ok(())
}

/// Selects `artist`: refreshes the artist list (to move the highlight),
/// loads their albums, and auto-selects the first album.
fn select_artist(ui: &AppWindow, state: &Rc<AppState>, artist: &str) -> anyhow::Result<()> {
    *state.selected_artist.borrow_mut() = Some(artist.to_string());

    let artists = db::list_artist_summaries(&state.conn)?;
    let track_count = artists.iter().find(|a| a.name == artist).map_or(0, |a| a.track_count);
    ui.set_artists(rows_model(artist_rows(&artists, artist)));

    let albums = db::list_album_summaries_for_artist(&state.conn, artist)?;
    ui.set_selected_artist_name(artist.into());
    ui.set_selected_artist_subtitle(format!("{} albums · {} tracks", albums.len(), track_count).into());

    match albums.first().map(|a| a.album.clone()) {
        Some(album) => {
            ui.set_albums(rows_model(album_rows(&albums, &album)));
            select_album(ui, state, artist, &album)?;
        }
        None => {
            ui.set_albums(rows_model(Vec::new()));
            ui.set_tracks(rows_model(Vec::new()));
            ui.set_selected_album_title("".into());
        }
    }
    Ok(())
}

/// Selects `album` within `artist`'s (already-loaded) album list: moves the
/// album highlight and loads its tracks.
fn select_album(ui: &AppWindow, state: &Rc<AppState>, artist: &str, album: &str) -> anyhow::Result<()> {
    let albums = db::list_album_summaries_for_artist(&state.conn, artist)?;
    ui.set_albums(rows_model(album_rows(&albums, album)));
    ui.set_selected_album_title(album.into());

    let tracks = db::list_tracks_for_album(&state.conn, artist, album)?;
    ui.set_tracks(rows_model(track_rows(&tracks)));
    Ok(())
}

/// Loads the sidebar's playlist list. Called at startup and after every
/// mutation (import) so the count next to each name stays current.
fn load_playlists(ui: &AppWindow, state: &Rc<AppState>) -> anyhow::Result<()> {
    let selected = state.selected_playlist.borrow().clone();
    let playlists = db::list_playlist_summaries(&state.conn)?;
    ui.set_playlists(rows_model(playlist_rows(&playlists, selected.as_deref())));
    Ok(())
}

/// Selects `name`: refreshes the sidebar (to move the highlight) and loads
/// its tracks into the Playlists tab. A name that no longer exists (e.g. the
/// playlist was deleted elsewhere) is a no-op rather than an error — the
/// sidebar refresh alone is enough to reflect that.
fn select_playlist(ui: &AppWindow, state: &Rc<AppState>, name: &str) -> anyhow::Result<()> {
    *state.selected_playlist.borrow_mut() = Some(name.to_string());

    let playlists = db::list_playlist_summaries(&state.conn)?;
    ui.set_playlists(rows_model(playlist_rows(&playlists, Some(name))));

    let Some(playlist) = playlists.iter().find(|p| p.name == name) else {
        return Ok(());
    };
    ui.set_selected_playlist_name(playlist.name.as_str().into());
    ui.set_selected_playlist_subtitle(format!("{} tracks", playlist.track_count).into());

    let entries = db::list_playlist_tracks(&state.conn, playlist.id)?;
    ui.set_playlist_tracks(rows_model(playlist_track_rows(&entries)));
    Ok(())
}

fn rows_model<T: Clone + 'static>(rows: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(rows))
}

fn format_duration(ms: Option<i64>) -> String {
    let total_secs = ms.unwrap_or(0) / 1000;
    format!("{}:{:02}", total_secs / 60, total_secs % 60)
}

fn format_list(items: &[String]) -> ModelRc<slint::SharedString> {
    rows_model(items.iter().map(|s| s.as_str().into()).collect())
}

fn artist_rows(artists: &[db::ArtistSummary], selected: &str) -> Vec<ArtistRow> {
    artists
        .iter()
        .map(|a| ArtistRow {
            name: a.name.as_str().into(),
            count: a.track_count as i32,
            selected: a.name == selected,
        })
        .collect()
}

fn album_rows(albums: &[db::AlbumSummary], selected: &str) -> Vec<AlbumRow> {
    albums
        .iter()
        .map(|a| AlbumRow {
            title: a.album.as_str().into(),
            year: a.year.unwrap_or(0) as i32,
            tracks: a.track_count as i32,
            dur: format_duration(a.duration_ms).into(),
            formats: format_list(&a.formats),
            selected: a.album == selected,
        })
        .collect()
}

fn track_rows(tracks: &[db::TrackSummary]) -> Vec<TrackRow> {
    tracks
        .iter()
        .map(|t| TrackRow {
            idx: t.track_number.unwrap_or(0) as i32,
            title: t.title.as_str().into(),
            dur: format_duration(t.duration_ms).into(),
            formats: format_list(&t.formats),
        })
        .collect()
}

fn playlist_rows(playlists: &[db::PlaylistSummary], selected: Option<&str>) -> Vec<PlaylistRow> {
    playlists
        .iter()
        .map(|p| PlaylistRow {
            name: p.name.as_str().into(),
            count: p.track_count as i32,
            selected: Some(p.name.as_str()) == selected,
        })
        .collect()
}

/// `title` falls back to the raw path's file name for an entry that hasn't
/// matched a scanned file — `select_playlist` still needs something to show
/// per row, and a bare id or blank line would be worse than a filename.
fn playlist_track_rows(entries: &[db::PlaylistTrackEntry]) -> Vec<PlaylistTrackRow> {
    entries
        .iter()
        .map(|e| {
            let resolved = e.title.is_some();
            let title = e.title.clone().unwrap_or_else(|| {
                e.raw_path
                    .as_deref()
                    .and_then(|p| Path::new(p).file_name())
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "Unknown".to_string())
            });
            PlaylistTrackRow {
                idx: (e.position + 1) as i32,
                title: title.into(),
                dur: format_duration(e.duration_ms).into(),
                resolved,
            }
        })
        .collect()
}
