//! A profile in the dashboard list: toggle, name, server and live status.

use gtk::prelude::*;
use std::cell::Cell;
use std::rc::Rc;

use super::widgets::{hbox, label, vbox};
use crate::core::Core;
use crate::profile::Profile;
use crate::vpn::Status;
use crate::vpn::service::Connection;

pub struct ProfileRow {
    pub id: String,
    pub row: gtk::ListBoxRow,
    switch: gtk::Switch,
    name: gtk::Label,
    server: gtk::Label,
    badge: gtk::Label,
    spinner: gtk::Spinner,
    dot: gtk::Box,
    guard: Rc<Cell<bool>>,
}

impl ProfileRow {
    pub fn new(profile: &Profile, core: &Rc<Core>) -> Rc<Self> {
        let switch = gtk::Switch::builder()
            .valign(gtk::Align::Center)
            .css_classes(["vpn-switch"])
            .tooltip_text("Connect or disconnect")
            .build();
        switch.update_property(&[gtk::accessible::Property::Label(&format!(
            "Connect {}",
            profile.name
        ))]);

        let dot = gtk::Box::builder()
            .css_classes(["status-dot"])
            .valign(gtk::Align::Center)
            .build();
        let name = label(&profile.name, &["profile-name"]);
        name.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let name_line = hbox(8);
        name_line.append(&dot);
        name_line.append(&name);

        let server = label("", &["caption", "dim-label"]);
        server.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let badge = label("", &["status-badge"]);
        badge.set_ellipsize(gtk::pango::EllipsizeMode::End);
        badge.set_visible(false);

        let text = vbox(2);
        text.set_hexpand(true);
        text.set_valign(gtk::Align::Center);
        text.append(&name_line);
        text.append(&server);
        text.append(&badge);

        let spinner = gtk::Spinner::builder()
            .valign(gtk::Align::Center)
            .visible(false)
            .build();
        let chevron = gtk::Image::from_icon_name("go-next-symbolic");
        chevron.add_css_class("dim-label");

        let content = hbox(14);
        content.add_css_class("profile-row-box");
        content.append(&switch);
        content.append(&text);
        content.append(&spinner);
        content.append(&chevron);

        let row = gtk::ListBoxRow::builder()
            .child(&content)
            .activatable(true)
            .build();
        row.set_tooltip_text(Some("Show profile details"));

        let guard = Rc::new(Cell::new(false));
        let this = Rc::new(Self {
            id: profile.id.clone(),
            row,
            switch,
            name,
            server,
            badge,
            spinner,
            dot,
            guard: guard.clone(),
        });

        let core = Rc::downgrade(core);
        let id = profile.id.clone();
        this.switch.connect_state_set(move |_, _| {
            if guard.get() {
                return glib::Propagation::Proceed;
            }
            if let Some(core) = core.upgrade() {
                core.toggle(&id);
            }
            // The real state follows the connection, not the click.
            glib::Propagation::Stop
        });

        this.update(profile, &Status::Disconnected, None, None);
        this
    }

    pub fn update(
        &self,
        profile: &Profile,
        status: &Status,
        conn: Option<&Connection>,
        error: Option<&str>,
    ) {
        self.name.set_label(&profile.name);
        self.server.set_label(&profile.info.server_label());

        self.guard.set(true);
        self.switch
            .set_active(status.is_active() && *status != Status::Disconnecting);
        self.switch.set_state(status.is_connected());
        self.guard.set(false);

        self.spinner.set_visible(status.is_busy());
        self.spinner.set_spinning(status.is_busy());

        for w in [
            self.badge.upcast_ref::<gtk::Widget>(),
            self.dot.upcast_ref(),
            self.row.upcast_ref(),
        ] {
            w.remove_css_class("connected");
            w.remove_css_class("connecting");
            w.remove_css_class("error");
        }

        let (text, class) = match status {
            Status::Connected => {
                let ip = conn.map(|c| c.local_ip.as_str()).filter(|s| !s.is_empty());
                (
                    match ip {
                        Some(ip) => format!("Connected · {ip}"),
                        None => "Connected".into(),
                    },
                    Some("connected"),
                )
            }
            Status::Disconnected => match error {
                Some(e) => (first_line(e), Some("error")),
                None => (String::new(), None),
            },
            other => (other.detail(), Some("connecting")),
        };
        self.badge.set_label(&text);
        self.badge.set_visible(!text.is_empty());
        if let Some(c) = class {
            self.badge.add_css_class(c);
            if c != "error" {
                self.dot.add_css_class(c);
            }
            if c == "connected" {
                self.row.add_css_class(c);
            }
        }
        self.row
            .update_property(&[gtk::accessible::Property::Description(&format!(
                "{}. {}",
                status.title(),
                text
            ))]);
    }
}

fn first_line(s: &str) -> String {
    s.lines().next().unwrap_or(s).to_string()
}
