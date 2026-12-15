//! Animated ring showing the connection state (spins while connecting,
//! breathes while connected). Colours come from CSS (`.status-ring`).

use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::f64::consts::{FRAC_PI_2, PI, TAU};
use std::rc::Rc;
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RingMode {
    Idle,
    Busy,
    Connected,
    Error,
}

impl RingMode {
    fn css(self) -> Option<&'static str> {
        match self {
            RingMode::Idle => None,
            RingMode::Busy => Some("connecting"),
            RingMode::Connected => Some("connected"),
            RingMode::Error => Some("error"),
        }
    }

    fn icon(self) -> &'static str {
        match self {
            RingMode::Idle => "network-vpn-disconnected-symbolic",
            RingMode::Busy => "network-vpn-acquiring-symbolic",
            RingMode::Connected => "network-vpn-symbolic",
            RingMode::Error => "network-vpn-no-route-symbolic",
        }
    }
}

const CLASSES: [&str; 3] = ["connecting", "connected", "error"];

pub struct StatusRing {
    pub root: gtk::Overlay,
    area: gtk::DrawingArea,
    icon: gtk::Image,
    mode: Rc<Cell<RingMode>>,
    tick: RefCell<Option<gtk::TickCallbackId>>,
}

impl StatusRing {
    pub fn new(size: i32) -> Self {
        let area = gtk::DrawingArea::builder()
            .content_width(size)
            .content_height(size)
            .css_classes(["status-ring"])
            .build();
        let icon = gtk::Image::builder()
            .icon_name(RingMode::Idle.icon())
            .pixel_size(size * 2 / 5)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .css_classes(["status-ring-icon"])
            .build();
        let root = gtk::Overlay::builder()
            .child(&area)
            .valign(gtk::Align::Center)
            .build();
        root.add_overlay(&icon);

        let mode = Rc::new(Cell::new(RingMode::Idle));
        let started = Instant::now();
        let m = mode.clone();
        area.set_draw_func(move |area, cr, w, h| {
            draw(
                area,
                cr,
                w as f64,
                h as f64,
                m.get(),
                started.elapsed().as_secs_f64(),
            );
        });

        Self {
            root,
            area,
            icon,
            mode,
            tick: RefCell::new(None),
        }
    }

    pub fn set_mode(&self, mode: RingMode) {
        if self.mode.get() == mode {
            return;
        }
        self.mode.set(mode);
        for w in [
            self.area.upcast_ref::<gtk::Widget>(),
            self.icon.upcast_ref(),
        ] {
            for c in CLASSES {
                w.remove_css_class(c);
            }
            if let Some(c) = mode.css() {
                w.add_css_class(c);
            }
        }
        self.icon.set_icon_name(Some(mode.icon()));

        let animated = matches!(mode, RingMode::Busy | RingMode::Connected);
        let mut tick = self.tick.borrow_mut();
        match (animated, tick.is_some()) {
            (true, false) => {
                *tick = Some(self.area.add_tick_callback(|w, _| {
                    w.queue_draw();
                    glib::ControlFlow::Continue
                }));
            }
            (false, true) => {
                if let Some(id) = tick.take() {
                    id.remove();
                }
            }
            _ => {}
        }
        self.area.queue_draw();
    }
}

fn draw(area: &gtk::DrawingArea, cr: &gtk::cairo::Context, w: f64, h: f64, mode: RingMode, t: f64) {
    let c = area.color();
    let (r, g, b) = (c.red() as f64, c.green() as f64, c.blue() as f64);
    let (cx, cy) = (w / 2.0, h / 2.0);
    let line = (w.min(h) * 0.07).max(3.0);
    let radius = w.min(h) / 2.0 - line - 3.0;

    cr.set_line_cap(gtk::cairo::LineCap::Round);
    cr.set_line_width(line);

    // Track
    cr.set_source_rgba(r, g, b, 0.18);
    cr.arc(cx, cy, radius, 0.0, TAU);
    let _ = cr.stroke();

    match mode {
        RingMode::Idle => {}
        RingMode::Busy => {
            let start = t * TAU * 0.9 - FRAC_PI_2;
            let len = PI * (0.45 + 0.35 * (t * 2.2).sin().abs());
            cr.set_source_rgba(r, g, b, 1.0);
            cr.arc(cx, cy, radius, start, start + len);
            let _ = cr.stroke();
        }
        RingMode::Connected | RingMode::Error => {
            if mode == RingMode::Connected {
                // Soft "breathing" halo.
                let pulse = 0.5 + 0.5 * (t * 1.6).sin();
                cr.set_source_rgba(r, g, b, 0.10 + 0.12 * pulse);
                cr.set_line_width(line + 4.0 + 3.0 * pulse);
                cr.arc(cx, cy, radius, 0.0, TAU);
                let _ = cr.stroke();
                cr.set_line_width(line);
            }
            cr.set_source_rgba(r, g, b, 1.0);
            cr.arc(cx, cy, radius, 0.0, TAU);
            let _ = cr.stroke();
        }
    }
}
