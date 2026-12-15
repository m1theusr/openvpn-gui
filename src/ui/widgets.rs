//! Small building blocks shared by the pages.

use gtk::prelude::*;

pub fn label(text: &str, classes: &[&str]) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .css_classes(classes.iter().map(|s| s.to_string()).collect::<Vec<_>>())
        .build()
}

pub fn section_title(text: &str) -> gtk::Label {
    let l = label(&text.to_uppercase(), &["section-title"]);
    l.set_margin_start(6);
    l
}

/// A compact metric tile: icon + caption on top, value below.
pub fn stat_tile(icon: &str, caption: &str, icon_class: Option<&str>) -> (gtk::Box, gtk::Label) {
    let tile = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .css_classes(["stat-tile"])
        .build();
    let head = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let img = gtk::Image::from_icon_name(icon);
    img.set_pixel_size(14);
    img.add_css_class("stat-icon");
    if let Some(c) = icon_class {
        img.add_css_class(c);
    } else {
        img.add_css_class("dim-label");
    }
    head.append(&img);
    head.append(&label(&caption.to_uppercase(), &["stat-label"]));
    let value = label("—", &["stat-value"]);
    value.set_ellipsize(gtk::pango::EllipsizeMode::End);
    value.set_selectable(false);
    tile.append(&head);
    tile.append(&value);
    (tile, value)
}

pub fn pill_button(text: &str, classes: &[&str]) -> gtk::Button {
    let mut all = vec!["pill".to_string()];
    all.extend(classes.iter().map(|s| s.to_string()));
    gtk::Button::builder().label(text).css_classes(all).build()
}

/// Scrollable, width-clamped page body.
pub fn page_body(child: &impl IsA<gtk::Widget>, max_width: i32) -> gtk::ScrolledWindow {
    let clamp = adw::Clamp::builder()
        .maximum_size(max_width)
        .tightening_threshold(max_width * 3 / 4)
        .child(child)
        .build();
    gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&clamp)
        .build()
}

pub fn vbox(spacing: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Vertical, spacing)
}

pub fn hbox(spacing: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Horizontal, spacing)
}

pub fn set_margins(w: &impl IsA<gtk::Widget>, v: i32, h: i32) {
    w.set_margin_top(v);
    w.set_margin_bottom(v);
    w.set_margin_start(h);
    w.set_margin_end(h);
}
