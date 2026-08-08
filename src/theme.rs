//! Named colour scheme presets applied to the Slint `Palette` global
//! (`ui/palette.slint`) at startup.

use crate::ColorScheme;
use crate::config::Config;
use slint::Color;

fn rgb(hex: u32) -> Color {
    Color::from_rgb_u8(((hex >> 16) & 0xff) as u8, ((hex >> 8) & 0xff) as u8, (hex & 0xff) as u8)
}

pub fn nord() -> ColorScheme {
    ColorScheme {
        background: rgb(0x2E3440),
        surface: rgb(0x242933),
        surface_alt: rgb(0x2A2F39),
        panel: rgb(0x2C313B),
        panel_alt: rgb(0x3B4252),
        border: rgb(0x4C566A),
        text_primary: rgb(0xECEFF4),
        text_secondary: rgb(0xD8DEE9),
        text_muted: rgb(0x81899C),
        accent: rgb(0x88C0D0),
        accent_text: rgb(0x2E3440),
    }
}

pub fn gruvbox() -> ColorScheme {
    ColorScheme {
        background: rgb(0x282828),
        surface: rgb(0x1D2021),
        surface_alt: rgb(0x242424),
        panel: rgb(0x282828),
        panel_alt: rgb(0x3C3836),
        border: rgb(0x504945),
        text_primary: rgb(0xEBDBB2),
        text_secondary: rgb(0xD5C4A1),
        text_muted: rgb(0x928374),
        accent: rgb(0xD79921),
        accent_text: rgb(0x1D2021),
    }
}

pub fn catppuccin_mocha() -> ColorScheme {
    ColorScheme {
        background: rgb(0x1E1E2E),
        surface: rgb(0x181825),
        surface_alt: rgb(0x171823),
        panel: rgb(0x1A1A28),
        panel_alt: rgb(0x313244),
        border: rgb(0x313244),
        text_primary: rgb(0xCDD6F4),
        text_secondary: rgb(0xA6ADC8),
        text_muted: rgb(0x7F849C),
        accent: rgb(0xCBA6F7),
        accent_text: rgb(0x1E1E2E),
    }
}

/// Picks a colour scheme preset for this run.
///
/// Matches `config.theme` (`"nord"` | `"gruvbox"` | `"catppuccin"`) to the
/// corresponding preset function above, falling back to `nord()` if the
/// value is unrecognized (this also covers a freshly-created default Config,
/// whose `theme` field is already `"nord"`).
// TODO(human): implement select_scheme()
pub fn select_scheme(config: &Config) -> ColorScheme {
    match config.theme.as_str() {
        "nord" => nord(),
        "catppuccin" => catppuccin_mocha(),
        "gruvbox" => gruvbox(),
        _ => nord(),
    }
}
