//! Live download/upload chart with smooth curves that glide in as samples arrive.

use gtk::prelude::*;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::Instant;

use crate::vpn::service::HISTORY_LEN;

const DOWNLOAD: (f64, f64, f64) = (
    0x35 as f64 / 255.0,
    0x84 as f64 / 255.0,
    0xe4 as f64 / 255.0,
);
const UPLOAD: (f64, f64, f64) = (
    0xf3 as f64 / 255.0,
    0x73 as f64 / 255.0,
    0x21 as f64 / 255.0,
);
const MIN_SCALE: f64 = 4.0 * 1024.0;

#[derive(Default)]
struct Data {
    samples: Vec<(f64, f64)>,
    sampled_at: Option<Instant>,
    scale: f64,
    target_scale: f64,
}

pub struct TrafficGraph {
    pub area: gtk::DrawingArea,
    data: Rc<RefCell<Data>>,
    tick: RefCell<Option<gtk::TickCallbackId>>,
}

impl TrafficGraph {
    pub fn new(height: i32) -> Self {
        let area = gtk::DrawingArea::builder()
            .content_height(height)
            .hexpand(true)
            .build();
        let data = Rc::new(RefCell::new(Data {
            scale: MIN_SCALE,
            target_scale: MIN_SCALE,
            ..Default::default()
        }));
        let d = data.clone();
        area.set_draw_func(move |area, cr, w, h| {
            let mut d = d.borrow_mut();
            // Ease the vertical scale so peaks don't make the chart jump.
            d.scale += (d.target_scale - d.scale) * 0.12;
            draw(area, cr, w as f64, h as f64, &d);
        });
        Self {
            area,
            data,
            tick: RefCell::new(None),
        }
    }

    pub fn set_samples(&self, history: &VecDeque<(f64, f64)>, sampled_at: Option<Instant>) {
        let mut d = self.data.borrow_mut();
        d.samples = history.iter().copied().collect();
        d.sampled_at = sampled_at;
        let peak = d.samples.iter().map(|(a, b)| a.max(*b)).fold(0.0, f64::max);
        d.target_scale = (peak * 1.25).max(MIN_SCALE);
        drop(d);
        self.area.queue_draw();
    }

    pub fn clear(&self) {
        let mut d = self.data.borrow_mut();
        d.samples.clear();
        d.sampled_at = None;
        d.target_scale = MIN_SCALE;
        d.scale = MIN_SCALE;
        drop(d);
        self.area.queue_draw();
    }

    /// Animate only while visible data is flowing.
    pub fn set_running(&self, running: bool) {
        let mut tick = self.tick.borrow_mut();
        if running && tick.is_none() {
            *tick = Some(self.area.add_tick_callback(|w, _| {
                w.queue_draw();
                glib::ControlFlow::Continue
            }));
        } else if !running && let Some(id) = tick.take() {
            id.remove();
        }
    }
}

fn draw(area: &gtk::DrawingArea, cr: &gtk::cairo::Context, w: f64, h: f64, d: &Data) {
    let fg = area.color();
    let top = 6.0;
    let plot_h = h - top;

    // Baseline grid.
    cr.set_line_width(1.0);
    cr.set_source_rgba(fg.red() as f64, fg.green() as f64, fg.blue() as f64, 0.08);
    for i in 1..=3 {
        let y = (top + plot_h * i as f64 / 4.0).round() + 0.5;
        cr.move_to(0.0, y);
        cr.line_to(w, y);
    }
    let _ = cr.stroke();

    if d.samples.len() < 2 {
        return;
    }

    let step = w / (HISTORY_LEN as f64 - 2.0);
    let progress = d
        .sampled_at
        .map(|t| t.elapsed().as_secs_f64().clamp(0.0, 1.0))
        .unwrap_or(1.0);
    let slide = (1.0 - ease_out(progress)) * step;
    let n = d.samples.len();
    let xs: Vec<f64> = (0..n)
        .map(|i| w - (n - 1 - i) as f64 * step + slide)
        .collect();
    let y_of = |v: f64| top + plot_h - (v / d.scale).min(1.0) * plot_h;

    for (color, pick) in [(UPLOAD, 1usize), (DOWNLOAD, 0usize)] {
        let pts: Vec<(f64, f64)> = d
            .samples
            .iter()
            .zip(&xs)
            .map(|(s, &x)| (x, y_of(if pick == 0 { s.0 } else { s.1 })))
            .collect();

        // Area fill with vertical fade.
        smooth_path(cr, &pts);
        cr.line_to(pts[n - 1].0, h);
        cr.line_to(pts[0].0, h);
        cr.close_path();
        let grad = gtk::cairo::LinearGradient::new(0.0, top, 0.0, h);
        grad.add_color_stop_rgba(0.0, color.0, color.1, color.2, 0.32);
        grad.add_color_stop_rgba(1.0, color.0, color.1, color.2, 0.0);
        let _ = cr.set_source(&grad);
        let _ = cr.fill();

        // Stroke.
        smooth_path(cr, &pts);
        cr.set_source_rgba(color.0, color.1, color.2, 0.95);
        cr.set_line_width(2.0);
        cr.set_line_join(gtk::cairo::LineJoin::Round);
        let _ = cr.stroke();
    }
}

fn ease_out(t: f64) -> f64 {
    1.0 - (1.0 - t).powi(3)
}

/// Catmull-Rom spline through `pts`, emitted as cubic Béziers.
fn smooth_path(cr: &gtk::cairo::Context, pts: &[(f64, f64)]) {
    cr.new_path();
    cr.move_to(pts[0].0, pts[0].1);
    for i in 0..pts.len() - 1 {
        let p0 = if i == 0 { pts[0] } else { pts[i - 1] };
        let p1 = pts[i];
        let p2 = pts[i + 1];
        let p3 = if i + 2 < pts.len() { pts[i + 2] } else { p2 };
        let c1 = (p1.0 + (p2.0 - p0.0) / 6.0, p1.1 + (p2.1 - p0.1) / 6.0);
        let c2 = (p2.0 - (p3.0 - p1.0) / 6.0, p2.1 - (p3.1 - p1.1) / 6.0);
        cr.curve_to(c1.0, c1.1, c2.0, c2.1, p2.0, p2.1);
    }
}
