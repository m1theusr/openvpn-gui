//! "Import Profile" and "Review Profile" pages.

use adw::prelude::*;
use gtk::gdk;
use std::rc::Rc;

use super::widgets::{hbox, label, page_body, pill_button, vbox};
use super::window::MainWindow;
use crate::config;
use crate::format;
use crate::profile::discovery::{self, FoundFile};
use crate::profile::{ImportOptions, ImportPreview};

/// File-drop target accepting `.ovpn` files; calls `on_file` with the first one.
pub fn file_drop_target(on_file: impl Fn(std::path::PathBuf) + 'static) -> gtk::DropTarget {
    let target = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
    target.connect_drop(move |_, value, _, _| {
        let Ok(list) = value.get::<gdk::FileList>() else {
            return false;
        };
        match list
            .files()
            .iter()
            .filter_map(|f| f.path())
            .find(|p| discovery::is_profile_file(p))
        {
            Some(path) => {
                on_file(path);
                true
            }
            None => false,
        }
    });
    target
}

pub fn downloads_row(
    win: &Rc<MainWindow>,
    file: &FoundFile,
    imported: bool,
    compact: bool,
) -> adw::ActionRow {
    let subtitle = if imported {
        "Already imported".to_string()
    } else {
        format!("Downloaded {}", format::timestamp(file.modified))
    };
    let row = adw::ActionRow::builder()
        .title(&file.name)
        .subtitle(&subtitle)
        .activatable(true)
        .build();
    row.set_title_lines(1);
    let icon = gtk::Image::from_icon_name(if imported {
        "object-select-symbolic"
    } else {
        "document-open-symbolic"
    });
    if imported {
        icon.add_css_class("success");
    } else {
        icon.add_css_class("dim-label");
    }
    row.add_prefix(&icon);

    let button = gtk::Button::builder()
        .label(if imported { "Import Again" } else { "Import" })
        .valign(gtk::Align::Center)
        .css_classes(if imported || compact {
            vec!["flat"]
        } else {
            vec!["brand"]
        })
        .build();
    if !(compact && imported) {
        row.add_suffix(&button);
    }

    let path = file.path.clone();
    let w = Rc::downgrade(win);
    let open = move || {
        if let Some(win) = w.upgrade() {
            win.open_import_file(&path);
        }
    };
    let o = open.clone();
    button.connect_clicked(move |_| o());
    row.connect_activated(move |_| open());
    row
}

pub fn import_page(win: &Rc<MainWindow>) -> adw::NavigationPage {
    let body = vbox(28);
    super::widgets::set_margins(&body, 24, 16);

    // Drop zone.
    let zone = vbox(12);
    zone.add_css_class("dropzone");
    let icon = gtk::Image::from_icon_name("folder-download-symbolic");
    icon.set_pixel_size(56);
    icon.add_css_class("dropzone-icon");
    let title = gtk::Label::builder()
        .label("Drag and drop a .ovpn file here")
        .wrap(true)
        .justify(gtk::Justification::Center)
        .css_classes(["title-3"])
        .build();
    let hint = gtk::Label::builder()
        .label("Profiles you download from your VPN portal work as-is: certificates and keys inside the file are kept private.")
        .wrap(true)
        .justify(gtk::Justification::Center)
        .css_classes(["dim-label"])
        .build();
    let browse = pill_button("Browse Files…", &["brand"]);
    browse.set_halign(gtk::Align::Center);
    browse.set_margin_top(8);
    zone.append(&icon);
    zone.append(&title);
    zone.append(&hint);
    zone.append(&browse);

    let w = Rc::downgrade(win);
    browse.connect_clicked(move |_| {
        if let Some(win) = w.upgrade() {
            win.browse_for_profile();
        }
    });

    let w = Rc::downgrade(win);
    let target = file_drop_target(move |path| {
        if let Some(win) = w.upgrade() {
            win.open_import_file(&path);
        }
    });
    let z = zone.clone();
    target.connect_enter(move |_, _, _| {
        z.add_css_class("drag-hover");
        gdk::DragAction::COPY
    });
    let z = zone.clone();
    target.connect_leave(move |_| z.remove_css_class("drag-hover"));
    zone.add_controller(target);
    body.append(&zone);

    // Downloads folder.
    let group = adw::PreferencesGroup::builder()
        .title("From Your Downloads Folder")
        .build();
    match config::downloads_dir() {
        Some(dir) => {
            group.set_description(Some(&dir.to_string_lossy()));
            let files = discovery::scan(&dir);
            if files.is_empty() {
                let row = adw::ActionRow::builder()
                    .title("No .ovpn files found")
                    .subtitle("Files you download will show up here automatically")
                    .build();
                row.add_css_class("dim-label");
                group.add(&row);
            }
            let store = win.core.store.borrow();
            let rows: Vec<_> = files
                .iter()
                .map(|f| (f.clone(), store.is_imported(&f.path)))
                .collect();
            drop(store);
            for (f, imported) in rows {
                group.add(&downloads_row(win, &f, imported, false));
            }
        }
        None => {
            group.set_description(Some("No Downloads folder was found"));
        }
    }
    body.append(&group);

    let tip = label(
        "Tip: you can also open a .ovpn file with OpenVPN GUI straight from your file manager.",
        &["caption", "dim-label"],
    );
    tip.set_wrap(true);
    tip.set_justify(gtk::Justification::Center);
    tip.set_xalign(0.5);
    body.append(&tip);

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(&page_body(&body, 640)));
    adw::NavigationPage::builder()
        .title("Import Profile")
        .tag("import")
        .child(&toolbar)
        .build()
}

pub fn review_page(win: &Rc<MainWindow>, preview: ImportPreview) -> adw::NavigationPage {
    let body = vbox(24);
    super::widgets::set_margins(&body, 24, 16);

    // Header.
    let avatar = gtk::Image::builder()
        .icon_name("network-vpn-symbolic")
        .pixel_size(30)
        .css_classes(["profile-avatar"])
        .halign(gtk::Align::Center)
        .build();
    let file_name = preview
        .source
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_default();
    let header = vbox(6);
    header.append(&avatar);
    let t = label(&file_name, &["title-2"]);
    t.set_xalign(0.5);
    t.set_wrap(true);
    t.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    let s = label(&preview.info.server_label(), &["dim-label", "numeric"]);
    s.set_xalign(0.5);
    header.append(&t);
    header.append(&s);
    body.append(&header);

    // Warnings.
    let mut warnings = Vec::new();
    if !preview.info.scripts.is_empty() {
        warnings.push(format!(
            "This profile runs commands as administrator when connecting:\n{}\nOnly import it if you trust its source.",
            preview.info.scripts.join("\n")
        ));
    }
    if !preview.missing_files.is_empty() {
        warnings.push(format!(
            "Files referenced by this profile were not found next to it: {}",
            preview.missing_files.join(", ")
        ));
    }
    if !preview.unsupported_files.is_empty() {
        warnings.push(format!(
            "These files are outside the profile's folder and won't be copied: {}",
            preview.unsupported_files.join(", ")
        ));
    }
    for text in warnings {
        let card = hbox(12);
        card.add_css_class("warning-card");
        let img = gtk::Image::from_icon_name("dialog-warning-symbolic");
        img.set_valign(gtk::Align::Start);
        card.append(&img);
        let l = label(&text, &[]);
        l.set_wrap(true);
        l.set_hexpand(true);
        l.set_selectable(true);
        card.append(&l);
        body.append(&card);
    }

    // Profile.
    let profile_group = adw::PreferencesGroup::builder().title("Profile").build();
    let name_row = adw::EntryRow::builder()
        .title("Name")
        .text(&preview.suggested_name)
        .build();
    profile_group.add(&name_row);
    let server_row = adw::ActionRow::builder()
        .title("Server")
        .subtitle(preview.info.server_label())
        .subtitle_selectable(true)
        .build();
    server_row.add_css_class("property");
    profile_group.add(&server_row);
    body.append(&profile_group);

    // Authentication.
    let required = preview.info.config_requires_auth && !preview.info.auth_from_file;
    let auth_group = adw::PreferencesGroup::builder()
        .title("Authentication")
        .description(if required {
            "This server asks for a username and password."
        } else if preview.info.auth_from_file {
            "Credentials are read from a file referenced by the profile."
        } else {
            "This profile signs in with its certificate. Some servers also ask for a username and password."
        })
        .build();
    let username_row = adw::EntryRow::builder().title("Username").build();
    let password_row = adw::PasswordEntryRow::builder().title("Password").build();
    let remember_row = adw::SwitchRow::builder()
        .title("Remember password")
        .subtitle("Stored securely in the system keyring")
        .active(true)
        .build();

    let expander = if required {
        auth_group.add(&username_row);
        auth_group.add(&password_row);
        auth_group.add(&remember_row);
        None
    } else if !preview.info.auth_from_file {
        let exp = adw::ExpanderRow::builder()
            .title("Use username and password")
            .subtitle("Turn on only if your server requires it")
            .show_enable_switch(true)
            .enable_expansion(false)
            .build();
        exp.add_row(&username_row);
        exp.add_row(&password_row);
        exp.add_row(&remember_row);
        auth_group.add(&exp);
        Some(exp)
    } else {
        None
    };
    body.append(&auth_group);

    // Actions.
    let actions = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(12)
        .homogeneous(true)
        .halign(gtk::Align::Center)
        .margin_top(8)
        .build();
    let add = pill_button("Add", &[]);
    let add_connect = pill_button("Add and Connect", &["brand"]);
    actions.append(&add);
    actions.append(&add_connect);
    body.append(&actions);

    let preview = Rc::new(preview);
    let submit = {
        let win = Rc::downgrade(win);
        move |connect: bool| {
            let Some(win) = win.upgrade() else { return };
            let use_creds = required || expander.as_ref().is_some_and(|e| e.enables_expansion());
            let username = username_row.text().trim().to_string();
            let password = password_row.text().to_string();
            let opts = ImportOptions {
                name: name_row.text().to_string(),
                use_auth: expander.as_ref().map(|_| use_creds),
                username: use_creds.then_some(username),
            };
            let password = (use_creds && !password.is_empty()).then_some(password);
            match win
                .core
                .import(&preview, opts, password, remember_row.is_active(), connect)
            {
                Ok(p) => {
                    win.nav.pop_to_tag("dashboard");
                    win.toast(&format!("“{}” added", p.name));
                }
                Err(e) => win.toast(&format!("Import failed: {e:#}")),
            }
        }
    };
    let s = submit.clone();
    add.connect_clicked(move |_| s(false));
    add_connect.connect_clicked(move |_| submit(true));

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(&page_body(&body, 600)));
    adw::NavigationPage::builder()
        .title("Review Profile")
        .tag("review")
        .child(&toolbar)
        .build()
}
