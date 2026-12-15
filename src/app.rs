//! Application lifecycle: single instance, actions, tray, notifications.

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::RefCell;
use std::rc::Rc;

use crate::config;
use crate::core::Core;
use crate::tray::{Tray, TrayCommand, TrayEntry};
use crate::ui::{preferences, window::MainWindow};
use crate::vpn::VpnEvent;

#[derive(Default)]
struct State {
    core: Option<Rc<Core>>,
    window: Option<Rc<MainWindow>>,
    tray: Option<Rc<Tray>>,
}

pub fn run() -> glib::ExitCode {
    let app = adw::Application::builder()
        .application_id(config::APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_OPEN)
        .build();
    let state = Rc::new(RefCell::new(State::default()));

    let s = state.clone();
    app.connect_startup(move |app| startup(app, &s));

    let s = state.clone();
    app.connect_activate(move |app| {
        window(app, &s).present();
    });

    let s = state.clone();
    app.connect_open(move |app, files, _| {
        let win = window(app, &s);
        win.present();
        if let Some(path) = files.iter().filter_map(|f| f.path()).next() {
            win.open_import_file(&path);
        }
    });

    let s = state.clone();
    app.connect_shutdown(move |_| {
        if let Some(core) = s.borrow().core.clone() {
            core.shutdown();
        }
    });

    app.run()
}

fn window(app: &adw::Application, state: &Rc<RefCell<State>>) -> Rc<MainWindow> {
    if let Some(w) = state.borrow().window.clone() {
        return w;
    }
    let core = state
        .borrow()
        .core
        .clone()
        .expect("core initialised in startup");
    let win = MainWindow::new(app, core);
    win.tray_available.set(state.borrow().tray.is_some());
    state.borrow_mut().window = Some(win.clone());
    win
}

fn startup(app: &adw::Application, state: &Rc<RefCell<State>>) {
    load_css();
    if let Some(display) = gdk::Display::default() {
        gtk::IconTheme::for_display(&display)
            .add_resource_path(&format!("{}/icons", config::RESOURCE_PREFIX));
    }
    gtk::Window::set_default_icon_name(config::ICON_NAME);

    let core = Core::new();
    core.settings.borrow().color_scheme.apply();
    state.borrow_mut().core = Some(core.clone());

    setup_actions(app, state);
    setup_notifications(app, &core, state);
    setup_tray(app, &core, state);
}

fn load_css() {
    let provider = gtk::CssProvider::new();
    provider.load_from_resource(&format!("{}/style.css", config::RESOURCE_PREFIX));
    if let Some(display) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

fn setup_actions(app: &adw::Application, state: &Rc<RefCell<State>>) {
    let s = state.clone();
    let import = gio::ActionEntry::builder("import")
        .activate(move |app: &adw::Application, _, _| window(app, &s).show_import())
        .build();

    let s = state.clone();
    let browse = gio::ActionEntry::builder("browse")
        .activate(move |app: &adw::Application, _, _| {
            let w = window(app, &s);
            w.present();
            w.browse_for_profile();
        })
        .build();

    let s = state.clone();
    let prefs = gio::ActionEntry::builder("preferences")
        .activate(move |app: &adw::Application, _, _| {
            let w = window(app, &s);
            w.present();
            preferences::show(&w.window, &w.core, w.tray_available.get());
        })
        .build();

    let s = state.clone();
    let about = gio::ActionEntry::builder("about")
        .activate(move |app: &adw::Application, _, _| {
            let w = window(app, &s);
            let about = adw::AboutDialog::builder()
                .application_name(config::APP_NAME)
                .application_icon(config::ICON_NAME)
                .developer_name("m1theusr")
                .version(config::VERSION)
                .developers(["m1theusr"])
                .copyright("© 2026 m1theusr")
                .license_type(gtk::License::Gpl30)
                .website("https://github.com/m1theusr/openvpn-gui")
                .issue_url("https://github.com/m1theusr/openvpn-gui/issues")
                .comments("A friendly OpenVPN client for Linux desktops.")
                .build();
            about.present(Some(&w.window));
        })
        .build();

    let quit = gio::ActionEntry::builder("quit")
        .activate(|app: &adw::Application, _, _| app.quit())
        .build();

    let s = state.clone();
    let close = gio::ActionEntry::builder("close-window")
        .activate(move |_: &adw::Application, _, _| {
            if let Some(w) = s.borrow().window.clone() {
                w.window.close();
            }
        })
        .build();

    app.add_action_entries([import, browse, prefs, about, quit, close]);
    app.set_accels_for_action("app.quit", &["<primary>q"]);
    app.set_accels_for_action("app.browse", &["<primary>o"]);
    app.set_accels_for_action("app.import", &["<primary>n"]);
    app.set_accels_for_action("app.preferences", &["<primary>comma"]);
    app.set_accels_for_action("app.close-window", &["<primary>w"]);
}

fn setup_notifications(app: &adw::Application, core: &Rc<Core>, state: &Rc<RefCell<State>>) {
    let app_weak = app.downgrade();
    let core_weak = Rc::downgrade(core);
    let s = state.clone();
    core.vpn.subscribe(move |ev| {
        let (Some(app), Some(core)) = (app_weak.upgrade(), core_weak.upgrade()) else {
            return glib::ControlFlow::Break;
        };
        if !core.settings.borrow().notifications {
            return glib::ControlFlow::Continue;
        }
        let focused = s
            .borrow()
            .window
            .as_ref()
            .is_some_and(|w| w.window.is_active());
        let name = |id: &str| core.profile(id).map(|p| p.name).unwrap_or_default();

        let notification = match ev {
            VpnEvent::Connected { id } if !focused => {
                let n = gio::Notification::new(&format!("Connected to {}", name(id)));
                let ip = core
                    .vpn
                    .connection(id)
                    .map(|c| c.local_ip.clone())
                    .unwrap_or_default();
                if !ip.is_empty() {
                    n.set_body(Some(&format!("VPN address {ip}")));
                }
                Some((id.clone(), n))
            }
            VpnEvent::Disconnected {
                id, error: Some(e), ..
            } if !focused => {
                let n = gio::Notification::new(&format!("{} disconnected", name(id)));
                n.set_body(Some(e.lines().next().unwrap_or(e)));
                n.set_priority(gio::NotificationPriority::High);
                Some((id.clone(), n))
            }
            VpnEvent::CredentialsRequired(req) if !focused => {
                let n = gio::Notification::new(&format!(
                    "{} needs your sign-in",
                    name(&req.profile_id)
                ));
                n.set_default_action("app.activate");
                Some((req.profile_id.clone(), n))
            }
            _ => None,
        };
        if let Some((id, n)) = notification {
            n.set_icon(&gio::ThemedIcon::new(config::ICON_NAME));
            app.send_notification(Some(&format!("vpn-{id}")), &n);
        }
        glib::ControlFlow::Continue
    });

    // Lets notification clicks bring the window back.
    let s = state.clone();
    let activate = gio::ActionEntry::builder("activate")
        .activate(move |app: &adw::Application, _, _| window(app, &s).present())
        .build();
    app.add_action_entries([activate]);
}

fn setup_tray(app: &adw::Application, core: &Rc<Core>, state: &Rc<RefCell<State>>) {
    let Some((tray, rx)) = Tray::spawn() else {
        return;
    };
    let tray = Rc::new(tray);
    state.borrow_mut().tray = Some(tray.clone());

    let sync = {
        let core = Rc::downgrade(core);
        let tray = Rc::downgrade(&tray);
        move || {
            let (Some(core), Some(tray)) = (core.upgrade(), tray.upgrade()) else {
                return glib::ControlFlow::Break;
            };
            let entries = core
                .profiles()
                .into_iter()
                .map(|p| {
                    let status = core.vpn.status(&p.id);
                    TrayEntry {
                        id: p.id,
                        name: p.name,
                        active: status.is_active(),
                        connected: status.is_connected(),
                        detail: status.title().to_string(),
                    }
                })
                .collect();
            tray.set_entries(entries);
            glib::ControlFlow::Continue
        }
    };
    sync();
    let s1 = sync.clone();
    core.vpn.subscribe(move |ev| match ev {
        VpnEvent::StatusChanged { .. } => s1(),
        _ => glib::ControlFlow::Continue,
    });
    core.subscribe(move |_| sync());

    let app_weak = app.downgrade();
    let core_weak = Rc::downgrade(core);
    let s = state.clone();
    glib::spawn_future_local(async move {
        while let Ok(cmd) = rx.recv().await {
            let (Some(app), Some(core)) = (app_weak.upgrade(), core_weak.upgrade()) else {
                break;
            };
            match cmd {
                TrayCommand::Show => window(&app, &s).present(),
                TrayCommand::Toggle(id) => core.toggle(&id),
                TrayCommand::Quit => app.quit(),
            }
        }
    });
}
