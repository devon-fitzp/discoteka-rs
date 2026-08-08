mod config;
mod db;
mod dedup;
mod import;
mod library;
mod playback;
mod theme;

use std::path::PathBuf;

slint::include_modules!();

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt::init();

    let ui = AppWindow::new()?;
    let config = config::load();
    ui.global::<Palette>().set_scheme(theme::select_scheme(&config));

    let player = playback::PlayerHandle::new()?;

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
