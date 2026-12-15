mod app;
mod config;
mod core;
mod format;
mod profile;
mod secrets;
mod settings;
mod tray;
mod ui;
mod vpn;

use gtk::{gio, glib};

/// Install the app icon for the current user so the tray and notifications
/// can find it when running from a build directory.
fn install_user_icon() {
    let Some(data_dir) = dirs::data_dir() else {
        return;
    };
    let dest = data_dir
        .join("icons/hicolor/scalable/apps")
        .join(format!("{}.svg", config::ICON_NAME));
    if dest.exists() {
        return;
    }
    let path = format!(
        "{}/icons/scalable/apps/{}.svg",
        config::RESOURCE_PREFIX,
        config::ICON_NAME
    );
    if let Ok(bytes) = gio::resources_lookup_data(&path, gio::ResourceLookupFlags::NONE) {
        if let Some(parent) = dest.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&dest, bytes.as_ref());
    }
}

fn main() -> glib::ExitCode {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    gio::resources_register_include!("openvpn-gui.gresource")
        .expect("Failed to register resources");
    install_user_icon();

    app::run()
}
