use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use super::ovpn::OvpnConfig;

/// Facts derived from the `.ovpn` file each time it is loaded (never persisted).
#[derive(Debug, Clone, Default)]
pub struct ProfileInfo {
    pub host: Option<String>,
    pub port: Option<u16>,
    pub proto: Option<String>,
    /// The config itself contains `auth-user-pass`.
    pub config_requires_auth: bool,
    /// Credentials are read from a file referenced by the config.
    pub auth_from_file: bool,
    pub scripts: Vec<String>,
    pub config_missing: bool,
}

impl ProfileInfo {
    pub fn from_config(cfg: &OvpnConfig) -> Self {
        let remote = cfg.primary_remote();
        Self {
            host: remote.as_ref().map(|r| r.host.clone()),
            port: remote.as_ref().and_then(|r| r.port),
            proto: remote.and_then(|r| r.proto),
            config_requires_auth: cfg.auth_user_pass,
            auth_from_file: cfg.auth_user_pass_file.is_some(),
            scripts: cfg.scripts.clone(),
            config_missing: false,
        }
    }

    /// e.g. `vpn.example.com:1194 · UDP`
    pub fn server_label(&self) -> String {
        match (&self.host, self.port, &self.proto) {
            (Some(h), Some(p), Some(proto)) => format!("{h}:{p} · {}", proto.to_uppercase()),
            (Some(h), Some(p), None) => format!("{h}:{p}"),
            (Some(h), None, _) => h.clone(),
            _ => "Unknown server".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Profile {
    #[serde(default)]
    pub id: String,
    pub name: String,
    /// Absolute path of the private copy of the `.ovpn` file.
    pub config_path: String,
    /// Where the profile was imported from (e.g. `~/Downloads/x.ovpn`).
    #[serde(default)]
    pub source_path: Option<String>,
    /// Unix timestamp of the import.
    #[serde(default)]
    pub imported: i64,
    #[serde(default)]
    pub last_connected: Option<i64>,
    /// `None` follows the config; `Some(_)` is an explicit user choice.
    #[serde(default)]
    pub use_auth: Option<bool>,
    #[serde(default)]
    pub username: Option<String>,
    /// Password is kept in the desktop keyring.
    #[serde(default)]
    pub save_password: bool,

    /// Legacy plaintext password (≤ 0.4). Migrated to the keyring on startup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    /// Legacy import date string (≤ 0.4).
    #[serde(default, rename = "imported_at", skip_serializing)]
    pub legacy_imported_at: Option<String>,

    #[serde(skip)]
    pub info: ProfileInfo,
}

impl Profile {
    pub fn config_file(&self) -> &Path {
        Path::new(&self.config_path)
    }

    /// Directory OpenVPN should `--cd` into so relative paths resolve.
    pub fn working_dir(&self) -> PathBuf {
        self.config_file()
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("/"))
    }

    /// Whether we must supply username/password through the management interface.
    pub fn requires_credentials(&self) -> bool {
        if self.info.auth_from_file {
            return false;
        }
        self.use_auth.unwrap_or(self.info.config_requires_auth)
    }

    /// `--auth-user-pass` must be added on the command line because the
    /// config does not request credentials on its own.
    pub fn needs_auth_flag(&self) -> bool {
        self.requires_credentials() && !self.info.config_requires_auth
    }

    pub fn refresh_info(&mut self) {
        match std::fs::read_to_string(&self.config_path) {
            Ok(text) => self.info = ProfileInfo::from_config(&OvpnConfig::parse(&text)),
            Err(_) => {
                self.info = ProfileInfo {
                    config_missing: true,
                    ..Default::default()
                }
            }
        }
    }
}
