use adw::prelude::*;
use std::rc::Rc;

use crate::core::Core;
use crate::settings::ColorScheme;

pub fn show(parent: &impl IsA<gtk::Widget>, core: &Rc<Core>, tray_available: bool) {
    let s = core.settings.borrow().clone();

    let behaviour = adw::PreferencesGroup::builder().title("Behavior").build();
    let tray = adw::SwitchRow::builder()
        .title("Run in Background")
        .subtitle(if tray_available {
            "Closing the window keeps VPNs running from the system tray"
        } else {
            "Unavailable: no system tray was found (on GNOME, install the AppIndicator extension)"
        })
        .active(s.close_to_tray)
        .sensitive(tray_available)
        .build();
    let disconnect = adw::SwitchRow::builder()
        .title("Disconnect on Quit")
        .subtitle("When off, tunnels keep running and are picked up again on the next start")
        .active(s.disconnect_on_quit)
        .build();
    let notify = adw::SwitchRow::builder()
        .title("Notifications")
        .subtitle("Tell me when a VPN connects, drops or fails")
        .active(s.notifications)
        .build();
    let downloads = adw::SwitchRow::builder()
        .title("Suggest Downloaded Profiles")
        .subtitle("Show new .ovpn files from the Downloads folder on the main screen")
        .active(s.scan_downloads)
        .build();
    for r in [&tray, &disconnect, &notify, &downloads] {
        behaviour.add(r);
    }

    let appearance = adw::PreferencesGroup::builder().title("Appearance").build();
    let labels: Vec<&str> = ColorScheme::ALL.iter().map(|c| c.label()).collect();
    let scheme = adw::ComboRow::builder()
        .title("Style")
        .model(&gtk::StringList::new(&labels))
        .selected(
            ColorScheme::ALL
                .iter()
                .position(|c| *c == s.color_scheme)
                .unwrap_or(0) as u32,
        )
        .build();
    appearance.add(&scheme);

    let page = adw::PreferencesPage::new();
    page.add(&behaviour);
    page.add(&appearance);

    let bind = |row: &adw::SwitchRow, f: fn(&mut crate::settings::Settings, bool)| {
        let core = Rc::downgrade(core);
        row.connect_active_notify(move |r| {
            if let Some(core) = core.upgrade() {
                let v = r.is_active();
                core.update_settings(|s| f(s, v));
            }
        });
    };
    bind(&tray, |s, v| s.close_to_tray = v);
    bind(&disconnect, |s, v| s.disconnect_on_quit = v);
    bind(&notify, |s, v| s.notifications = v);
    bind(&downloads, |s, v| s.scan_downloads = v);

    let c = Rc::downgrade(core);
    scheme.connect_selected_notify(move |row| {
        let Some(core) = c.upgrade() else { return };
        let scheme = ColorScheme::ALL
            .get(row.selected() as usize)
            .copied()
            .unwrap_or_default();
        scheme.apply();
        core.update_settings(|s| s.color_scheme = scheme);
    });

    let dialog = adw::PreferencesDialog::new();
    dialog.add(&page);
    dialog.present(Some(parent));
}
