//! User preferences persisted to `~/.config/openvpn-gui/settings.json`.

use serde::{Deserialize, Serialize};
use std::fs;

use crate::config;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ColorScheme {
    #[default]
    System,
    Light,
    Dark,
}

impl ColorScheme {
    pub const ALL: [ColorScheme; 3] = [ColorScheme::System, ColorScheme::Light, ColorScheme::Dark];

    pub fn label(self) -> &'static str {
        match self {
            ColorScheme::System => "Follow System",
            ColorScheme::Light => "Light",
            ColorScheme::Dark => "Dark",
        }
    }

    pub fn apply(self) {
        let scheme = match self {
            ColorScheme::System => adw::ColorScheme::Default,
            ColorScheme::Light => adw::ColorScheme::ForceLight,
            ColorScheme::Dark => adw::ColorScheme::ForceDark,
        };
        adw::StyleManager::default().set_color_scheme(scheme);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Closing the window keeps the app running in the system tray.
    pub close_to_tray: bool,
    /// Tear down every tunnel when the application quits.
    pub disconnect_on_quit: bool,
    /// Desktop notifications for connection changes.
    pub notifications: bool,
    /// Offer `.ovpn` files found in the Downloads folder.
    pub scan_downloads: bool,
    pub color_scheme: ColorScheme,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            close_to_tray: true,
            disconnect_on_quit: true,
            notifications: true,
            scan_downloads: true,
            color_scheme: ColorScheme::System,
        }
    }
}

impl Settings {
    fn path() -> std::path::PathBuf {
        config::config_dir().join("settings.json")
    }

    pub fn load() -> Self {
        fs::read_to_string(Self::path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        match serde_json::to_string_pretty(self) {
            Ok(data) => {
                if let Err(e) = fs::write(Self::path(), data) {
                    log::error!("Failed to save settings: {e}");
                }
            }
            Err(e) => log::error!("Failed to serialize settings: {e}"),
        }
    }
}
