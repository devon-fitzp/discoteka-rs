//! Wraps rodio's output stream and sink behind a small play/pause/stop API
//! that the UI layer can call without knowing anything about rodio itself.

use std::path::Path;
use std::fs::File;
use std::io::BufReader;
use rodio::{DeviceSinkBuilder, MixerDeviceSink};

pub struct PlayerHandle {
    handle: MixerDeviceSink
}

impl PlayerHandle {
    pub fn new() -> anyhow::Result<Self> {
        let handle = DeviceSinkBuilder::open_default_sink()?;
        Ok(PlayerHandle { handle })

    }

    pub fn play_file(&self, path: &Path) -> anyhow::Result<()> {
        let file = File::open(path)?;
        let source = rodio::Decoder::try_from(file)?;
        self.handle.mixer().add(source);

        Ok(())

    }
}
