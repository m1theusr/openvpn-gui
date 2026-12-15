//! Per-profile details/settings page and its connection log page.

use adw::prelude::*;
use gtk::{gio, glib};
use std::rc::Rc;

use super::dialogs;
use super::widgets::{hbox, label, page_body, pill_button, vbox};
use super::window::MainWindow;
use crate::core::CoreEvent;
use crate::format;
use crate::vpn::mgmt::LogLine;
use crate::vpn::{Status, VpnEvent};

pub fn profile_page(win: &Rc<MainWindow>, id: &str) -> Option<adw::NavigationPage> {
    let core = win.core.clone();
    let profile = core.profile(id)?;

    let body = vbox(24);
    super::widgets::set_margins(&body, 24, 16);

    // Live status card.
    let status_card = hbox(14);
    status_card.add_css_class("surface");
    let dot = gtk::Box::builder()
        .css_classes(["status-dot"])
        .valign(gtk::Align::Center)
        .build();
    let status_text = vbox(2);
    status_text.set_hexpand(true);
    let status_title = label("", &["heading"]);
    let status_detail = label("", &["caption", "dim-label"]);
    status_detail.set_wrap(true);
    status_text.append(&status_title);
    status_text.append(&status_detail);
    let action = pill_button("Connect", &[]);
    action.set_valign(gtk::Align::Center);
    status_card.append(&dot);
    status_card.append(&status_text);
    status_card.append(&action);
    body.append(&status_card);

    // Profile group.
    let group = adw::PreferencesGroup::builder().title("Profile").build();
    let name_row = adw::EntryRow::builder()
        .title("Name")
        .text(&profile.name)
        .show_apply_button(true)
        .build();
    group.add(&name_row);
    let server_row = adw::ActionRow::builder()
        .title("Server")
        .subtitle(profile.info.server_label())
        .subtitle_selectable(true)
        .css_classes(["property"])
        .build();
    group.add(&server_row);
    let file_row = adw::ActionRow::builder()
        .title("Configuration File")
        .subtitle(&profile.config_path)
        .subtitle_selectable(true)
        .css_classes(["property"])
        .build();
    let folder_btn = gtk::Button::builder()
        .icon_name("folder-open-symbolic")
        .tooltip_text("Open Containing Folder")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    file_row.add_suffix(&folder_btn);
    group.add(&file_row);
    if let Some(src) = &profile.source_path {
        group.add(
            &adw::ActionRow::builder()
                .title("Imported From")
                .subtitle(src)
                .subtitle_selectable(true)
                .css_classes(["property"])
                .build(),
        );
    }
    let dates = adw::ActionRow::builder()
        .title("Imported")
        .subtitle(format::timestamp(profile.imported))
        .css_classes(["property"])
        .build();
    group.add(&dates);
    let last_row = adw::ActionRow::builder()
        .title("Last Connected")
        .subtitle(
            profile
                .last_connected
                .map(format::timestamp)
                .unwrap_or_else(|| "Never".into()),
        )
        .css_classes(["property"])
        .build();
    group.add(&last_row);
    body.append(&group);

    // Authentication group.
    let auth = adw::PreferencesGroup::builder()
        .title("Authentication")
        .build();
    let config_requires = profile.info.config_requires_auth;
    if profile.info.auth_from_file {
        auth.set_description(Some(
            "Credentials are read from a file referenced by the profile.",
        ));
    }
    let expander = adw::ExpanderRow::builder()
        .title("Username and Password")
        .subtitle(if config_requires {
            "Required by this profile"
        } else {
            "Sent when connecting"
        })
        .show_enable_switch(!config_requires)
        .enable_expansion(profile.requires_credentials())
        .expanded(profile.requires_credentials())
        .sensitive(!profile.info.auth_from_file)
        .build();
    let user_row = adw::EntryRow::builder()
        .title("Username")
        .text(profile.username.as_deref().unwrap_or(""))
        .show_apply_button(true)
        .build();
    let remember_row = adw::SwitchRow::builder()
        .title("Remember Password")
        .subtitle("Stored securely in the system keyring")
        .active(profile.save_password || profile.password.is_some())
        .build();
    expander.add_row(&user_row);
    expander.add_row(&remember_row);
    auth.add(&expander);
    body.append(&auth);

    // Diagnostics.
    let diag = adw::PreferencesGroup::builder()
        .title("Diagnostics")
        .build();
    let log_row = adw::ActionRow::builder()
        .title("Connection Log")
        .subtitle("Messages from the last connection attempt")
        .activatable(true)
        .build();
    log_row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    diag.add(&log_row);
    body.append(&diag);

    let remove = pill_button("Remove Profile", &["destructive-action"]);
    remove.set_halign(gtk::Align::Center);
    body.append(&remove);

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(&page_body(&body, 640)));
    let page = adw::NavigationPage::builder()
        .title(&profile.name)
        .tag(format!("profile:{id}"))
        .child(&toolbar)
        .build();

    // ---- Behaviour ---------------------------------------------------------
    let id = id.to_string();

    let refresh = {
        let core = Rc::downgrade(&core);
        let id = id.clone();
        let (dot, status_title, status_detail, action, last_row) = (
            dot.clone(),
            status_title.clone(),
            status_detail.clone(),
            action.clone(),
            last_row.clone(),
        );
        move || {
            let Some(core) = core.upgrade() else { return };
            let status = core.vpn.status(&id);
            let conn = core.vpn.connection(&id);
            for c in ["connected", "connecting"] {
                dot.remove_css_class(c);
            }
            match &status {
                Status::Connected => dot.add_css_class("connected"),
                s if s.is_busy() => dot.add_css_class("connecting"),
                _ => {}
            }
            status_title.set_label(status.title());
            let detail = match (&status, conn.as_deref()) {
                (Status::Connected, Some(c)) => {
                    let since = c
                        .connected_since
                        .map(|t| (format::now_unix() - t).max(0) as u64)
                        .unwrap_or(0);
                    format!("{} · {}", c.local_ip, format::duration(since))
                }
                (Status::Disconnected, Some(c)) if c.last_error.is_some() => {
                    c.last_error.clone().unwrap_or_default()
                }
                (s, _) => s.detail(),
            };
            drop(conn);
            status_detail.set_label(&detail);
            action.remove_css_class("brand");
            action.remove_css_class("destructive-action");
            if status.is_connected() {
                action.set_label("Disconnect");
                action.add_css_class("destructive-action");
            } else if status.is_active() {
                action.set_label("Cancel");
            } else {
                action.set_label("Connect");
                action.add_css_class("brand");
            }
            action.set_sensitive(status != Status::Disconnecting);
            if let Some(p) = core.profile(&id) {
                last_row.set_subtitle(
                    &p.last_connected
                        .map(format::timestamp)
                        .unwrap_or_else(|| "Never".into()),
                );
            }
        }
    };
    refresh();

    // Live updates while the page exists.
    let page_weak = page.downgrade();
    let r = refresh.clone();
    core.vpn.subscribe(move |ev| {
        if page_weak.upgrade().is_none() {
            return glib::ControlFlow::Break;
        }
        if let VpnEvent::StatusChanged { .. } | VpnEvent::Traffic { .. } = ev {
            r();
        }
        glib::ControlFlow::Continue
    });
    let page_weak = page.downgrade();
    let r = refresh.clone();
    glib::timeout_add_seconds_local(1, move || {
        if page_weak.upgrade().is_none() {
            return glib::ControlFlow::Break;
        }
        r();
        glib::ControlFlow::Continue
    });
    let page_weak = page.downgrade();
    let c = Rc::downgrade(&core);
    let pid = id.clone();
    core.subscribe(move |ev| {
        let (Some(page), Some(core)) = (page_weak.upgrade(), c.upgrade()) else {
            return glib::ControlFlow::Break;
        };
        if let CoreEvent::ProfilesChanged = ev
            && let Some(p) = core.profile(&pid)
        {
            page.set_title(&p.name);
        }
        glib::ControlFlow::Continue
    });

    let c = Rc::downgrade(&core);
    let aid = id.clone();
    action.connect_clicked(move |_| {
        if let Some(core) = c.upgrade() {
            core.toggle(&aid);
        }
    });

    let c = Rc::downgrade(&core);
    let rid = id.clone();
    name_row.connect_apply(move |row| {
        if let Some(core) = c.upgrade() {
            core.rename(&rid, &row.text());
            if let Some(p) = core.profile(&rid) {
                row.set_text(&p.name);
            }
        }
    });

    let c = Rc::downgrade(&core);
    let uid = id.clone();
    user_row.connect_apply(move |row| {
        if let Some(core) = c.upgrade() {
            core.set_username(&uid, &row.text());
        }
    });

    let c = Rc::downgrade(&core);
    let sid = id.clone();
    remember_row.connect_active_notify(move |row| {
        if let Some(core) = c.upgrade() {
            core.set_remember_password(&sid, row.is_active());
        }
    });

    if !config_requires {
        let c = Rc::downgrade(&core);
        let eid = id.clone();
        expander.connect_enable_expansion_notify(move |exp| {
            if let Some(core) = c.upgrade() {
                core.set_use_auth(&eid, exp.enables_expansion());
            }
        });
    }

    let w = Rc::downgrade(win);
    let path = profile.config_path.clone();
    folder_btn.connect_clicked(move |_| {
        let Some(win) = w.upgrade() else { return };
        let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(&path)));
        let w2 = Rc::downgrade(&win);
        launcher.open_containing_folder(Some(&win.window), gio::Cancellable::NONE, move |res| {
            if let (Err(e), Some(win)) = (res, w2.upgrade()) {
                win.toast(&format!("Could not open folder: {e}"));
            }
        });
    });

    let w = Rc::downgrade(win);
    let lid = id.clone();
    log_row.connect_activated(move |_| {
        if let Some(win) = w.upgrade() {
            win.nav.push(&log_page(&win, &lid));
        }
    });

    let w = Rc::downgrade(win);
    let name = profile.name.clone();
    remove.connect_clicked(move |_| {
        let Some(win) = w.upgrade() else { return };
        let w2 = Rc::downgrade(&win);
        let id = id.clone();
        dialogs::confirm_remove(&win.window, &name, move || {
            if let Some(win) = w2.upgrade() {
                win.core.remove(&id);
                win.nav.pop_to_tag("dashboard");
                win.toast("Profile removed");
            }
        });
    });

    Some(page)
}

fn log_page(win: &Rc<MainWindow>, id: &str) -> adw::NavigationPage {
    let core = win.core.clone();
    let buffer = gtk::TextBuffer::new(None);
    let warn = buffer.create_tag(Some("warn"), &[("foreground", &"#e5a50a")]);
    let err = buffer.create_tag(Some("error"), &[("foreground", &"#e01b24")]);
    let dim = buffer.create_tag(
        Some("time"),
        &[("foreground-rgba", &gtk::gdk::RGBA::new(0.5, 0.5, 0.5, 1.0))],
    );
    let _ = (warn, err, dim);

    let append = {
        let buffer = buffer.clone();
        move |line: &LogLine| {
            let time = glib::DateTime::from_unix_local(line.time)
                .and_then(|d| d.format("%H:%M:%S"))
                .map(|s| s.to_string())
                .unwrap_or_default();
            let mut end = buffer.end_iter();
            buffer.insert_with_tags_by_name(&mut end, &format!("{time}  "), &["time"]);
            let tag = if line.flags.contains('F') || line.flags.contains('N') {
                Some("error")
            } else if line.flags.contains('W') {
                Some("warn")
            } else {
                None
            };
            let text = format!("{}\n", line.message);
            match tag {
                Some(t) => buffer.insert_with_tags_by_name(&mut end, &text, &[t]),
                None => buffer.insert(&mut end, &text),
            }
        }
    };

    if let Some(conn) = core.vpn.connection(id) {
        for l in conn.log.iter().filter(|l| !l.flags.contains('D')) {
            append(l);
        }
    }
    if buffer.char_count() == 0 {
        buffer.set_text("No log yet. Connect this profile to see OpenVPN's output here.\n");
    }

    let view = gtk::TextView::builder()
        .buffer(&buffer)
        .editable(false)
        .cursor_visible(false)
        .monospace(true)
        .wrap_mode(gtk::WrapMode::WordChar)
        .css_classes(["log-view"])
        .build();
    let scroller = gtk::ScrolledWindow::builder()
        .child(&view)
        .vexpand(true)
        .build();

    let scroll_to_end = {
        let view = view.clone();
        let buffer = buffer.clone();
        move || {
            let mark = buffer.create_mark(None, &buffer.end_iter(), false);
            view.scroll_mark_onscreen(&mark);
            buffer.delete_mark(&mark);
        }
    };
    let s = scroll_to_end.clone();
    glib::idle_add_local_once(s);

    let page_weak_view = view.downgrade();
    let target = id.to_string();
    core.vpn.subscribe(move |ev| {
        if page_weak_view.upgrade().is_none() {
            return glib::ControlFlow::Break;
        }
        if let VpnEvent::Log { id, line } = ev
            && *id == target
            && !line.flags.contains('D')
        {
            append(line);
            scroll_to_end();
        }
        glib::ControlFlow::Continue
    });

    let copy = gtk::Button::builder()
        .icon_name("edit-copy-symbolic")
        .tooltip_text("Copy Log")
        .build();
    let w = Rc::downgrade(win);
    let b = buffer.clone();
    copy.connect_clicked(move |btn| {
        let text = b.text(&b.start_iter(), &b.end_iter(), false);
        btn.clipboard().set_text(&text);
        if let Some(win) = w.upgrade() {
            win.toast("Log copied");
        }
    });

    let header = adw::HeaderBar::new();
    header.pack_end(&copy);
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&scroller));
    adw::NavigationPage::builder()
        .title("Connection Log")
        .child(&toolbar)
        .build()
}
