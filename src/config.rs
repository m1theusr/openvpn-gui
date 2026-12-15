//! Application-wide constants and well-known filesystem locations.

use std::fs;
use std::path::{Path, PathBuf};

pub const APP_ID: &str = "com.github.m1theusr.OpenVPNGUI";
pub const APP_NAME: &str = "OpenVPN GUI";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const RESOURCE_PREFIX: &str = "/com/github/m1theusr/OpenVPNGUI";
pub const ICON_NAME: &str = "openvpn-gui";

/// `~/.config/openvpn-gui` — profiles, settings and imported configs.
pub fn config_dir() -> PathBuf {
    let dir = dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("openvpn-gui");
    ensure_private_dir(&dir);
    dir
}

/// Directory holding one sub-directory per imported profile.
pub fn profiles_dir() -> PathBuf {
    let dir = config_dir().join("profiles");
    ensure_private_dir(&dir);
    dir
}

/// Per-user runtime directory for management sockets.
///
/// Lives under `$XDG_RUNTIME_DIR` (tmpfs, owned by the user, mode 0700) so that
/// other local users cannot reach the OpenVPN management sockets.
pub fn runtime_dir() -> PathBuf {
    let base = dirs::runtime_dir().unwrap_or_else(|| {
        std::env::temp_dir().join(format!(
            "openvpn-gui-{}",
            glib::user_name().to_string_lossy()
        ))
    });
    let dir = base.join("openvpn-gui");
    ensure_private_dir(&dir);
    dir
}

/// The user's Downloads folder (XDG `DOWNLOAD` dir).
pub fn downloads_dir() -> Option<PathBuf> {
    glib::user_special_dir(glib::UserDirectory::Downloads)
        .or_else(dirs::download_dir)
        .filter(|p| p.is_dir())
}

pub fn ensure_private_dir(dir: &Path) {
    if fs::create_dir_all(dir).is_ok() {
        set_mode(dir, 0o700);
    }
}

pub fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    if let Err(e) = fs::set_permissions(path, fs::Permissions::from_mode(mode)) {
        log::debug!("chmod {:o} {}: {e}", mode, path.display());
    }
}

/// Absolute path of the `openvpn` binary, if installed.
pub fn openvpn_binary() -> Option<PathBuf> {
    const CANDIDATES: &[&str] = &[
        "/usr/sbin/openvpn",
        "/usr/bin/openvpn",
        "/sbin/openvpn",
        "/usr/local/sbin/openvpn",
        "/usr/local/bin/openvpn",
    ];
    CANDIDATES.iter().map(PathBuf::from).find(|p| p.is_file())
}
