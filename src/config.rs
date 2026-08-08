//! Flat TOML preferences file, loaded once at startup. This is the single
//! source of truth for user-configurable settings (starting with the colour
//! theme) — a future GUI preferences window would write the same file.

use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub theme: String,
}

impl Default for Config {
    fn default() -> Self {
        Config { theme: "nord".to_string() }
    }
}

fn config_path() -> Option<PathBuf> {
    ProjectDirs::from("", "", "discoteka").map(|dirs| dirs.config_dir().join("config.toml"))
}

pub fn load() -> Config {
    let Some(path) = config_path() else {
        return Config::default();
    };
    let Ok(contents) = std::fs::read_to_string(&path) else {
        return Config::default();
    };
    toml::from_str(&contents).unwrap_or_default()
}
