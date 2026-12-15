//! Main window: navigation shell + the connection dashboard.

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

use super::dialogs;
use super::graph::TrafficGraph;
use super::import;
use super::profile_page;
use super::profile_row::ProfileRow;
use super::status_ring::{RingMode, StatusRing};
use super::widgets::{hbox, label, page_body, pill_button, section_title, stat_tile, vbox};
use crate::config;
use crate::core::{Core, CoreEvent};
use crate::format;
use crate::profile::discovery;
use crate::vpn::{Status, VpnEvent};

const MAX_SUGGESTIONS: usize = 3;

#[derive(Clone)]
enum HeroAction {
    Connect(String),
    Stop(String),
}

struct Tiles {
    down: gtk::Label,
    up: gtk::Label,
    received: gtk::Label,
    sent: gtk::Label,
    vpn_ip: gtk::Label,
    server: gtk::Label,
}

pub struct MainWindow {
    pub window: adw::ApplicationWindow,
    pub core: Rc<Core>,
    pub nav: adw::NavigationView,
    pub tray_available: Cell<bool>,
    toasts: adw::ToastOverlay,
    hero: gtk::Box,
    ring: StatusRing,
    status_title: gtk::Label,
    status_profile: gtk::Label,
    status_detail: gtk::Label,
    hero_action: gtk::Button,
    hero_web: gtk::Button,
    hero_target: RefCell<Option<HeroAction>>,
    stats_revealer: gtk::Revealer,
    graph: TrafficGraph,
    tiles: Tiles,
    profiles_section: gtk::Box,
    profile_list: gtk::ListBox,
    rows: RefCell<Vec<Rc<ProfileRow>>>,
    downloads_section: gtk::Box,
    downloads_list: gtk::ListBox,
    empty_state: adw::StatusPage,
    drop_overlay: gtk::Revealer,
    errors: RefCell<HashMap<String, String>>,
    last_failed: RefCell<Option<String>>,
    downloads_monitor: RefCell<Option<gio::FileMonitor>>,
    background_hint_shown: Cell<bool>,
}

impl MainWindow {
    pub fn new(app: &adw::Application, core: Rc<Core>) -> Rc<Self> {
        // ---- Hero ----------------------------------------------------------
        let ring = StatusRing::new(84);
        let status_title = label("Disconnected", &["status-title"]);
        let status_profile = label("", &["status-subtitle"]);
        status_profile.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let status_detail = label("", &["dim-label", "numeric"]);
        status_detail.set_wrap(true);
        status_detail.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        status_detail.set_lines(3);
        status_detail.set_ellipsize(gtk::pango::EllipsizeMode::End);

        let hero_action = pill_button("Connect", &["brand"]);
        let hero_web = pill_button("Open Sign-in Page", &["suggested-action"]);
        hero_web.set_visible(false);
        let hero_buttons = hbox(8);
        hero_buttons.set_margin_top(10);
        hero_buttons.append(&hero_action);
        hero_buttons.append(&hero_web);

        let hero_text = vbox(3);
        hero_text.set_hexpand(true);
        hero_text.set_valign(gtk::Align::Center);
        hero_text.append(&status_title);
        hero_text.append(&status_profile);
        hero_text.append(&status_detail);
        hero_text.append(&hero_buttons);

        let hero = hbox(20);
        hero.add_css_class("hero");
        hero.append(&ring.root);
        hero.append(&hero_text);

        // ---- Live stats ----------------------------------------------------
        let graph = TrafficGraph::new(110);
        let legend = hbox(12);
        for (cls, text) in [("download", "Download"), ("upload", "Upload")] {
            let item = hbox(6);
            let dot = gtk::Box::builder()
                .css_classes(["legend-dot", cls])
                .valign(gtk::Align::Center)
                .build();
            item.append(&dot);
            item.append(&label(text, &["caption", "dim-label"]));
            legend.append(&item);
        }
        let stats_head = hbox(8);
        let traffic_title = section_title("Traffic");
        traffic_title.set_hexpand(true);
        traffic_title.set_margin_start(0);
        stats_head.append(&traffic_title);
        stats_head.append(&legend);

        let flow = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .homogeneous(true)
            .min_children_per_line(2)
            .max_children_per_line(3)
            .column_spacing(8)
            .row_spacing(8)
            .build();
        let tile = |icon: &str, caption: &str, class: Option<&str>| {
            let (w, v) = stat_tile(icon, caption, class);
            let child = gtk::FlowBoxChild::builder()
                .child(&w)
                .focusable(false)
                .build();
            flow.append(&child);
            v
        };
        let tiles = Tiles {
            down: tile("go-down-symbolic", "Download", Some("download")),
            up: tile("go-up-symbolic", "Upload", Some("upload")),
            received: tile("folder-download-symbolic", "Received", None),
            sent: tile("send-to-symbolic", "Sent", None),
            vpn_ip: tile("network-vpn-symbolic", "VPN IP", None),
            server: tile("network-server-symbolic", "Server", None),
        };
        for l in [
            &tiles.down,
            &tiles.up,
            &tiles.received,
            &tiles.sent,
            &tiles.vpn_ip,
            &tiles.server,
        ] {
            l.add_css_class("numeric");
            l.set_selectable(true);
        }

        let stats = vbox(14);
        stats.add_css_class("surface");
        stats.append(&stats_head);
        stats.append(&graph.area);
        stats.append(&flow);
        let stats_revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideDown)
            .transition_duration(350)
            .child(&stats)
            .visible(false)
            .build();
        stats_revealer.connect_child_revealed_notify(|r| {
            if !r.is_child_revealed() {
                r.set_visible(false);
            }
        });

        let top = gtk::Box::new(gtk::Orientation::Vertical, 16);
        top.append(&hero);
        top.append(&stats_revealer);

        // ---- Profiles ------------------------------------------------------
        let profile_list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list", "profile-list"])
            .build();
        let profiles_section = vbox(10);
        profiles_section.append(&section_title("Profiles"));
        profiles_section.append(&profile_list);

        // ---- Downloads suggestions ----------------------------------------
        let downloads_list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();
        let dl_head = hbox(8);
        let dl_title = section_title("Found in Downloads");
        dl_title.set_hexpand(true);
        let dl_all = gtk::Button::builder()
            .label("See All")
            .css_classes(["flat", "caption"])
            .build();
        dl_head.append(&dl_title);
        dl_head.append(&dl_all);
        let downloads_section = vbox(10);
        downloads_section.append(&dl_head);
        downloads_section.append(&downloads_list);
        downloads_section.set_visible(false);

        // ---- Empty state ---------------------------------------------------
        let empty_import = pill_button("Import Profile…", &["brand"]);
        empty_import.set_halign(gtk::Align::Center);
        let empty_state = adw::StatusPage::builder()
            .icon_name("network-vpn-symbolic")
            .title("No VPN Profiles Yet")
            .description("Import the .ovpn file from your VPN provider — or drop it on this window — to connect with one click.")
            .child(&empty_import)
            .visible(false)
            .build();
        empty_state.add_css_class("compact");

        let content = vbox(28);
        content.set_margin_top(20);
        content.set_margin_start(16);
        content.set_margin_end(16);
        content.set_margin_bottom(104); // room for the FAB
        content.append(&top);
        content.append(&empty_state);
        content.append(&profiles_section);
        content.append(&downloads_section);

        // ---- Dashboard page ------------------------------------------------
        let fab = gtk::Button::builder()
            .icon_name("list-add-symbolic")
            .tooltip_text("Import Profile")
            .halign(gtk::Align::End)
            .valign(gtk::Align::End)
            .margin_end(24)
            .margin_bottom(24)
            .css_classes(["fab"])
            .build();
        fab.update_property(&[gtk::accessible::Property::Label("Import Profile")]);
        let dash_overlay = gtk::Overlay::builder()
            .child(&page_body(&content, 1000))
            .build();
        dash_overlay.add_overlay(&fab);

        let menu = gio::Menu::new();
        let section = gio::Menu::new();
        section.append(Some("_Import Profile…"), Some("app.import"));
        section.append(Some("_Preferences"), Some("app.preferences"));
        menu.append_section(None, &section);
        let section = gio::Menu::new();
        section.append(Some("_About OpenVPN GUI"), Some("app.about"));
        section.append(Some("_Quit"), Some("app.quit"));
        menu.append_section(None, &section);
        let menu_button = gtk::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .menu_model(&menu)
            .primary(true)
            .tooltip_text("Main Menu")
            .build();

        let header = adw::HeaderBar::builder()
            .title_widget(&adw::WindowTitle::new(config::APP_NAME, ""))
            .build();
        header.pack_end(&menu_button);
        let dash_toolbar = adw::ToolbarView::new();
        dash_toolbar.add_top_bar(&header);
        dash_toolbar.set_content(Some(&dash_overlay));
        let dashboard = adw::NavigationPage::builder()
            .title("Profiles")
            .tag("dashboard")
            .child(&dash_toolbar)
            .build();

        let nav = adw::NavigationView::new();
        nav.add(&dashboard);

        // ---- Drop overlay --------------------------------------------------
        let drop_box = vbox(12);
        drop_box.add_css_class("drop-overlay");
        drop_box.set_valign(gtk::Align::Fill);
        let drop_icon = gtk::Image::from_icon_name("folder-download-symbolic");
        drop_icon.set_pixel_size(64);
        drop_icon.add_css_class("dropzone-icon");
        drop_icon.set_vexpand(true);
        drop_icon.set_valign(gtk::Align::End);
        let drop_label = label("Drop to import the profile", &["title-2"]);
        drop_label.set_xalign(0.5);
        drop_label.set_vexpand(true);
        drop_label.set_valign(gtk::Align::Start);
        drop_box.append(&drop_icon);
        drop_box.append(&drop_label);
        let drop_overlay = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::Crossfade)
            .transition_duration(150)
            .child(&drop_box)
            .can_target(false)
            .build();
        let root_overlay = gtk::Overlay::builder().child(&nav).build();
        root_overlay.add_overlay(&drop_overlay);

        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&root_overlay));

        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title(config::APP_NAME)
            .icon_name(config::ICON_NAME)
            .default_width(460)
            .default_height(800)
            .content(&toasts)
            .build();
        window.set_size_request(360, 560);

        // Fluid layout: side-by-side status + stats on wide windows.
        let wide = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MinWidth,
            760.0,
            adw::LengthUnit::Sp,
        ));
        wide.add_setter(
            &top,
            "orientation",
            Some(&gtk::Orientation::Horizontal.to_value()),
        );
        wide.add_setter(&top, "homogeneous", Some(&true.to_value()));
        wide.add_setter(&flow, "max-children-per-line", Some(&2u32.to_value()));
        window.add_breakpoint(wide);

        let this = Rc::new(Self {
            window,
            core,
            nav,
            tray_available: Cell::new(false),
            toasts,
            hero,
            ring,
            status_title,
            status_profile,
            status_detail,
            hero_action,
            hero_web,
            hero_target: RefCell::default(),
            stats_revealer,
            graph,
            tiles,
            profiles_section,
            profile_list,
            rows: RefCell::default(),
            downloads_section,
            downloads_list,
            empty_state,
            drop_overlay,
            errors: RefCell::default(),
            last_failed: RefCell::default(),
            downloads_monitor: RefCell::default(),
            background_hint_shown: Cell::new(false),
        });

        // ---- Wiring --------------------------------------------------------
        let w = Rc::downgrade(&this);
        fab.connect_clicked(move |_| {
            if let Some(win) = w.upgrade() {
                win.show_import();
            }
        });
        let w = Rc::downgrade(&this);
        empty_import.connect_clicked(move |_| {
            if let Some(win) = w.upgrade() {
                win.show_import();
            }
        });
        let w = Rc::downgrade(&this);
        dl_all.connect_clicked(move |_| {
            if let Some(win) = w.upgrade() {
                win.show_import();
            }
        });
        let w = Rc::downgrade(&this);
        this.hero_action.connect_clicked(move |_| {
            let Some(win) = w.upgrade() else { return };
            let target = win.hero_target.borrow().clone();
            match target {
                Some(HeroAction::Connect(id)) => win.core.connect(&id, None),
                Some(HeroAction::Stop(id)) => win.core.disconnect(&id),
                None => win.show_import(),
            }
        });
        let w = Rc::downgrade(&this);
        this.hero_web.connect_clicked(move |_| {
            let Some(win) = w.upgrade() else { return };
            let url = win.core.vpn.primary().and_then(|id| {
                win.core
                    .vpn
                    .connection(&id)
                    .and_then(|c| c.web_auth_url.clone())
            });
            if let Some(url) = url {
                win.open_url(&url);
            }
        });
        let w = Rc::downgrade(&this);
        this.profile_list.connect_row_activated(move |_, row| {
            let Some(win) = w.upgrade() else { return };
            let id = win
                .rows
                .borrow()
                .iter()
                .find(|r| r.row == *row)
                .map(|r| r.id.clone());
            if let Some(id) = id {
                win.show_profile(&id);
            }
        });

        // Window-wide drag & drop.
        let w = Rc::downgrade(&this);
        let target = import::file_drop_target(move |path| {
            if let Some(win) = w.upgrade() {
                win.drop_overlay.set_reveal_child(false);
                win.open_import_file(&path);
            }
        });
        let w = Rc::downgrade(&this);
        target.connect_enter(move |_, _, _| {
            if let Some(win) = w.upgrade() {
                let on_import =
                    win.nav.visible_page().and_then(|p| p.tag()).as_deref() == Some("import");
                win.drop_overlay.set_reveal_child(!on_import);
            }
            gdk::DragAction::COPY
        });
        let w = Rc::downgrade(&this);
        target.connect_leave(move |_| {
            if let Some(win) = w.upgrade() {
                win.drop_overlay.set_reveal_child(false);
            }
        });
        this.window.add_controller(target);

        // Close → background (tray) or quit.
        let w = Rc::downgrade(&this);
        this.window.connect_close_request(move |window| {
            let Some(win) = w.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let to_tray = win.core.settings.borrow().close_to_tray && win.tray_available.get();
            if to_tray {
                window.set_visible(false);
                if !win.background_hint_shown.replace(true)
                    && win.core.vpn.any_active()
                    && let Some(app) = window.application()
                {
                    let n = gio::Notification::new("Still connected");
                    n.set_body(Some("OpenVPN GUI keeps running in the system tray."));
                    app.send_notification(Some("background"), &n);
                }
                return glib::Propagation::Stop;
            }
            if win.core.vpn.any_active() {
                win.confirm_close();
                return glib::Propagation::Stop;
            }
            if let Some(app) = window.application() {
                app.quit();
            }
            glib::Propagation::Proceed
        });

        // Model subscriptions.
        let w = Rc::downgrade(&this);
        this.core.vpn.subscribe(move |ev| {
            let Some(win) = w.upgrade() else {
                return glib::ControlFlow::Break;
            };
            win.on_vpn_event(ev);
            glib::ControlFlow::Continue
        });
        let w = Rc::downgrade(&this);
        this.core.subscribe(move |ev| {
            let Some(win) = w.upgrade() else {
                return glib::ControlFlow::Break;
            };
            win.on_core_event(ev);
            glib::ControlFlow::Continue
        });
        let w = Rc::downgrade(&this);
        glib::timeout_add_seconds_local(1, move || {
            let Some(win) = w.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if win.window.is_visible() {
                win.refresh_hero();
            }
            glib::ControlFlow::Continue
        });

        this.refresh_profiles();
        this.watch_downloads();
        this
    }

    pub fn present(&self) {
        self.window.set_visible(true);
        self.window.present();
    }

    pub fn toast(&self, message: &str) {
        let toast = adw::Toast::builder()
            .title(glib::markup_escape_text(message))
            .timeout(4)
            .build();
        self.toasts.add_toast(toast);
    }

    pub fn show_import(self: &Rc<Self>) {
        let on_import = self.nav.visible_page().and_then(|p| p.tag()).as_deref() == Some("import");
        if !on_import {
            self.nav.pop_to_tag("dashboard");
            self.nav.push(&import::import_page(self));
        }
        self.present();
    }

    pub fn browse_for_profile(self: &Rc<Self>) {
        let filter = gtk::FileFilter::new();
        filter.set_name(Some("OpenVPN Profiles"));
        filter.add_pattern("*.ovpn");
        filter.add_pattern("*.OVPN");
        filter.add_pattern("*.conf");
        filter.add_mime_type("application/x-openvpn-profile");
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);

        let dialog = gtk::FileDialog::builder()
            .title("Import OpenVPN Profile")
            .modal(true)
            .filters(&filters)
            .default_filter(&filter)
            .build();
        if let Some(dir) = config::downloads_dir() {
            dialog.set_initial_folder(Some(&gio::File::for_path(dir)));
        }
        let w = Rc::downgrade(self);
        dialog.open(Some(&self.window), gio::Cancellable::NONE, move |res| {
            let (Some(win), Ok(file)) = (w.upgrade(), res) else {
                return;
            };
            if let Some(path) = file.path() {
                win.open_import_file(&path);
            }
        });
    }

    /// Validate a file and show the review page for it.
    pub fn open_import_file(self: &Rc<Self>, path: &Path) {
        self.present();
        match self.core.preview_import(path) {
            Ok(preview) => {
                if self.nav.visible_page().and_then(|p| p.tag()).as_deref() == Some("review") {
                    self.nav.pop();
                }
                self.nav.push(&import::review_page(self, preview));
            }
            Err(e) => self.toast(&format!("Can't import {}: {e:#}", file_name(path))),
        }
    }

    pub fn show_profile(self: &Rc<Self>, id: &str) {
        if let Some(page) = profile_page::profile_page(self, id) {
            self.nav.pop_to_tag("dashboard");
            self.nav.push(&page);
        }
    }

    /// No tray to fall back to while a VPN is up: let the user choose.
    fn confirm_close(&self) {
        let disconnects = self.core.settings.borrow().disconnect_on_quit;
        let dialog = adw::AlertDialog::new(
            Some("Keep the VPN Connected?"),
            Some(if disconnects {
                "Quitting closes every VPN connection. You can keep it running in the background instead — open OpenVPN GUI again to bring this window back."
            } else {
                "Connections stay up after quitting and are picked up again the next time you open OpenVPN GUI."
            }),
        );
        dialog.add_responses(&[
            ("cancel", "_Cancel"),
            ("background", "Run in _Background"),
            (
                "quit",
                if disconnects {
                    "_Disconnect and Quit"
                } else {
                    "_Quit"
                },
            ),
        ]);
        dialog.set_response_appearance("background", adw::ResponseAppearance::Suggested);
        if disconnects {
            dialog.set_response_appearance("quit", adw::ResponseAppearance::Destructive);
        }
        dialog.set_default_response(Some("background"));
        dialog.set_close_response("cancel");
        let window = self.window.clone();
        dialog.connect_response(None, move |_, response| match response {
            "background" => window.set_visible(false),
            "quit" => {
                if let Some(app) = window.application() {
                    app.quit();
                }
            }
            _ => {}
        });
        dialog.present(Some(&self.window));
    }

    fn open_url(&self, url: &str) {
        gtk::UriLauncher::new(url).launch(Some(&self.window), gio::Cancellable::NONE, |res| {
            if let Err(e) = res {
                log::warn!("Could not open browser: {e}");
            }
        });
    }

    fn on_vpn_event(self: &Rc<Self>, ev: &VpnEvent) {
        match ev {
            VpnEvent::StatusChanged { id } => {
                if self.core.vpn.status(id).is_active() {
                    self.errors.borrow_mut().remove(id);
                }
                self.refresh_status();
            }
            VpnEvent::Traffic { id } => {
                if self.core.vpn.primary().as_deref() == Some(id.as_str()) {
                    self.refresh_traffic();
                }
            }
            VpnEvent::CredentialsRequired(req) => {
                self.present();
                dialogs::credentials(&self.window, &self.core, req.clone());
            }
            VpnEvent::WebAuth { id, url } => {
                self.open_url(url);
                let name = self.core.profile(id).map(|p| p.name).unwrap_or_default();
                self.toast(&format!("{name}: finish signing in with your browser"));
            }
            VpnEvent::Disconnected { id, error, .. } => {
                if let Some(e) = error {
                    self.errors.borrow_mut().insert(id.clone(), e.clone());
                    *self.last_failed.borrow_mut() = Some(id.clone());
                    let name = self.core.profile(id).map(|p| p.name).unwrap_or_default();
                    self.toast(&format!("{name}: {}", e.lines().next().unwrap_or(e)));
                }
                self.refresh_status();
            }
            VpnEvent::Connected { .. } | VpnEvent::Log { .. } => {}
        }
    }

    fn on_core_event(self: &Rc<Self>, ev: &CoreEvent) {
        match ev {
            CoreEvent::ProfilesChanged => self.refresh_profiles(),
            CoreEvent::SettingsChanged => self.watch_downloads(),
            CoreEvent::Error(msg) | CoreEvent::Info(msg) => {
                self.present();
                self.toast(msg);
            }
        }
    }

    fn refresh_profiles(self: &Rc<Self>) {
        let profiles = self.core.profiles();
        self.profile_list.remove_all();
        let rows: Vec<Rc<ProfileRow>> = profiles
            .iter()
            .map(|p| {
                let row = ProfileRow::new(p, &self.core);
                self.profile_list.append(&row.row);
                row
            })
            .collect();
        *self.rows.borrow_mut() = rows;

        let empty = profiles.is_empty();
        self.empty_state.set_visible(empty);
        self.profiles_section.set_visible(!empty);
        self.refresh_status();
        self.refresh_downloads();
    }

    fn refresh_status(&self) {
        let profiles = self.core.profiles();
        let errors = self.errors.borrow();
        for row in self.rows.borrow().iter() {
            if let Some(p) = profiles.iter().find(|p| p.id == row.id) {
                let status = self.core.vpn.status(&row.id);
                let conn = self.core.vpn.connection(&row.id);
                row.update(
                    p,
                    &status,
                    conn.as_deref(),
                    errors.get(&row.id).map(String::as_str),
                );
            }
        }
        drop(errors);
        self.refresh_hero();
        self.refresh_traffic();
    }

    fn refresh_hero(&self) {
        let core = &self.core;
        for c in ["connected", "connecting", "error"] {
            self.hero.remove_css_class(c);
        }
        self.hero.set_visible(true);
        self.hero_web.set_visible(false);
        self.hero_action.remove_css_class("brand");
        self.hero_action.remove_css_class("destructive-action");

        let name_of = |id: &str| core.profile(id).map(|p| p.name).unwrap_or_default();

        if let Some(id) = core.vpn.primary() {
            let status = core.vpn.status(&id);
            let others = core.vpn.active_ids().len().saturating_sub(1);
            let mut name = name_of(&id);
            if others > 0 {
                name = format!("{name}  ·  +{others} more");
            }
            self.status_profile.set_label(&name);
            self.status_title.set_label(status.title());

            if status.is_connected() {
                self.ring.set_mode(RingMode::Connected);
                self.hero.add_css_class("connected");
                let since = core.vpn.connection(&id).and_then(|c| c.connected_since);
                let secs = since
                    .map(|t| (format::now_unix() - t).max(0) as u64)
                    .unwrap_or(0);
                self.status_detail
                    .set_label(&format!("Connected for {}", format::duration(secs)));
                self.hero_action.set_label("Disconnect");
                self.hero_action.add_css_class("destructive-action");
            } else {
                self.ring.set_mode(RingMode::Busy);
                self.hero.add_css_class("connecting");
                self.status_detail.set_label(&status.detail());
                self.hero_action
                    .set_label(if status == Status::Disconnecting {
                        "Disconnecting…"
                    } else {
                        "Cancel"
                    });
                self.hero_web
                    .set_visible(matches!(status, Status::WebAuth(_)));
            }
            self.hero_action
                .set_sensitive(status != Status::Disconnecting);
            *self.hero_target.borrow_mut() = Some(HeroAction::Stop(id));
            return;
        }

        self.hero_action.set_sensitive(true);
        self.hero_action.add_css_class("brand");
        let failed = self.last_failed.borrow().clone();
        let failed_error = failed
            .as_ref()
            .and_then(|id| self.errors.borrow().get(id).cloned());

        if let (Some(id), Some(err)) = (failed, failed_error) {
            self.ring.set_mode(RingMode::Error);
            self.hero.add_css_class("error");
            self.status_title.set_label("Connection Failed");
            self.status_profile.set_label(&name_of(&id));
            self.status_detail.set_label(&err);
            self.hero_action.set_label("Try Again");
            *self.hero_target.borrow_mut() = Some(HeroAction::Connect(id));
        } else if let Some(p) = core.last_used() {
            self.ring.set_mode(RingMode::Idle);
            self.status_title.set_label("Disconnected");
            self.status_profile.set_label(&p.name);
            self.status_detail.set_label(&p.info.server_label());
            self.hero_action.set_label("Connect");
            *self.hero_target.borrow_mut() = Some(HeroAction::Connect(p.id));
        } else {
            self.ring.set_mode(RingMode::Idle);
            self.hero.set_visible(false);
            *self.hero_target.borrow_mut() = None;
        }
    }

    fn refresh_traffic(&self) {
        let primary = self.core.vpn.primary();
        let conn = primary
            .as_deref()
            .and_then(|id| self.core.vpn.connection(id));
        match conn.as_deref() {
            Some(c) if c.status.is_connected() => {
                if !self.stats_revealer.reveals_child() {
                    self.stats_revealer.set_visible(true);
                    self.stats_revealer.set_reveal_child(true);
                }
                self.tiles.down.set_label(&format::rate(c.rate_in));
                self.tiles.up.set_label(&format::rate(c.rate_out));
                self.tiles.received.set_label(&format::bytes(c.bytes_in));
                self.tiles.sent.set_label(&format::bytes(c.bytes_out));
                self.tiles.vpn_ip.set_label(if c.local_ip.is_empty() {
                    "—"
                } else {
                    &c.local_ip
                });
                let server = if c.remote_ip.is_empty() {
                    "—".to_string()
                } else if c.remote_port.is_empty() {
                    c.remote_ip.clone()
                } else {
                    format!("{}:{}", c.remote_ip, c.remote_port)
                };
                self.tiles.server.set_label(&server);
                self.graph.set_samples(&c.history, c.last_sample_at);
                self.graph.set_running(self.window.is_visible());
            }
            _ => {
                self.stats_revealer.set_reveal_child(false);
                self.graph.set_running(false);
                self.graph.clear();
            }
        }
    }

    fn refresh_downloads(self: &Rc<Self>) {
        self.downloads_list.remove_all();
        let enabled = self.core.settings.borrow().scan_downloads;
        let files = match (enabled, config::downloads_dir()) {
            (true, Some(dir)) => discovery::scan(&dir),
            _ => Vec::new(),
        };
        let store = self.core.store.borrow();
        let fresh: Vec<_> = files
            .into_iter()
            .filter(|f| !store.is_imported(&f.path))
            .take(MAX_SUGGESTIONS)
            .collect();
        drop(store);
        for f in &fresh {
            self.downloads_list
                .append(&import::downloads_row(self, f, false, true));
        }
        self.downloads_section.set_visible(!fresh.is_empty());
    }

    /// Re-scan Downloads whenever its content changes.
    fn watch_downloads(self: &Rc<Self>) {
        let enabled = self.core.settings.borrow().scan_downloads;
        let mut monitor = self.downloads_monitor.borrow_mut();
        if !enabled {
            *monitor = None;
        } else if monitor.is_none()
            && let Some(dir) = config::downloads_dir()
        {
            match gio::File::for_path(dir)
                .monitor_directory(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE)
            {
                Ok(m) => {
                    m.set_rate_limit(800);
                    let w = Rc::downgrade(self);
                    let pending = Rc::new(Cell::new(false));
                    m.connect_changed(move |_, file, _, _| {
                        if !discovery::is_profile_file(&file.path().unwrap_or_default())
                            || pending.replace(true)
                        {
                            return;
                        }
                        let w = w.clone();
                        let pending = pending.clone();
                        glib::timeout_add_local_once(
                            std::time::Duration::from_millis(700),
                            move || {
                                pending.set(false);
                                if let Some(win) = w.upgrade() {
                                    win.refresh_downloads();
                                }
                            },
                        );
                    });
                    *monitor = Some(m);
                }
                Err(e) => log::debug!("Cannot watch Downloads: {e}"),
            }
        }
        drop(monitor);
        self.refresh_downloads();
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}
