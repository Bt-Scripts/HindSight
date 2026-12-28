use hindsight_core::library::FLOOR_DB;

use crate::gui::geom::{Color, Rect};
use crate::gui::gfx::{Align, TextStyle};
use crate::gui::tokens::{ACCENT, RADIUS_CONTROL, SUCCESS, SURFACE, SURFACE_ACTIVE, TEXT_MUTED, WARNING};
use crate::gui::ui::Frame;

pub const METER_W: f32 = 30.0;
pub const METER_GAP: f32 = 12.0;
pub const GREEN_TO_DB: f32 = -12.0;
pub const YELLOW_TO_DB: f32 = -3.0;
pub const HOLD_SECS: f64 = 1.5;
pub const FALL_DB_PER_SEC: f32 = 20.0;
pub const SEGMENTS: usize = 30;
const PAD: f32 = 4.0;
const BAR_GAP: f32 = 2.0;
const SEGMENT_GAP: f32 = 1.0;
const LABEL_H: f32 = 14.0;
const HOLD_H: f32 = 2.0;

pub fn fill_fraction(db: f32) -> f32 {
    ((db - FLOOR_DB) / -FLOOR_DB).clamp(0.0, 1.0)
}

pub fn zone_color(db: f32) -> Color {
    if db <= GREEN_TO_DB {
        SUCCESS
    } else if db <= YELLOW_TO_DB {
        WARNING
    } else {
        ACCENT
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeterState {
    hold: [f32; 2],
    held_at: [f64; 2],
}

impl Default for MeterState {
    fn default() -> Self {
        Self { hold: [f32::NEG_INFINITY; 2], held_at: [0.0; 2] }
    }
}

impl MeterState {
    pub fn update(&mut self, level_db: [f32; 2], now: f64) -> [f32; 2] {
        let mut shown = [FLOOR_DB; 2];
        for channel in 0..2 {
            let level = level_db[channel];
            let elapsed = now - self.held_at[channel];
            let fallen = if elapsed > HOLD_SECS {
                self.hold[channel] - FALL_DB_PER_SEC * (elapsed - HOLD_SECS) as f32
            } else {
                self.hold[channel]
            };
            if level >= fallen {
                self.hold[channel] = level;
                self.held_at[channel] = now;
                shown[channel] = level;
            } else {
                shown[channel] = fallen;
            }
        }
        shown
    }
}

pub fn draw(f: &mut Frame, r: Rect, level_db: [f32; 2], hold_db: [f32; 2], alpha: f32) {
    f.c.fill_round(r, f.px(RADIUS_CONTROL), SURFACE);
    let inner = r.inset(f.px(PAD), f.px(PAD));
    let label_h = f.px(LABEL_H);
    let bar_h = (inner.h - label_h).max(0.0);
    let bar_gap = f.px(BAR_GAP);
    let bar_w = ((inner.w - bar_gap) / 2.0).floor();
    for (channel, name) in ["L", "R"].into_iter().enumerate() {
        let x = inner.x + channel as f32 * (bar_w + bar_gap);
        let bar = Rect::new(x, inner.y, bar_w, bar_h);
        draw_bar(f, bar, level_db[channel], hold_db[channel], alpha);
        let label = Rect::new(x, bar.bottom(), bar_w, label_h);
        f.c.text(name, TextStyle::Small, TEXT_MUTED, label, Align::Center);
    }
}

fn draw_bar(f: &mut Frame, bar: Rect, level: f32, hold: f32, alpha: f32) {
    let gap = f.px(SEGMENT_GAP);
    let segment_h = ((bar.h - gap * (SEGMENTS - 1) as f32) / SEGMENTS as f32).max(1.0);
    for segment in 0..SEGMENTS {
        let bottom_db = FLOOR_DB + segment as f32 / SEGMENTS as f32 * -FLOOR_DB;
        let top_db = FLOOR_DB + (segment + 1) as f32 / SEGMENTS as f32 * -FLOOR_DB;
        let lit = level > FLOOR_DB && level >= bottom_db;
        let color = if lit { SURFACE_ACTIVE.mix(zone_color(top_db), alpha) } else { SURFACE_ACTIVE };
        let y = bar.bottom() - (segment + 1) as f32 * segment_h - segment as f32 * gap;
        f.c.fill(Rect::new(bar.x, y.round(), bar.w, segment_h.round().max(1.0)), color);
    }
    if hold > FLOOR_DB {
        let y = (bar.bottom() - fill_fraction(hold) * bar.h).round().max(bar.y);
        let color = SURFACE_ACTIVE.mix(zone_color(hold), alpha);
        f.c.fill(Rect::new(bar.x, y, bar.w, f.px(HOLD_H)), color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::tokens::{ACCENT, SUCCESS, WARNING};

    #[test]
    fn fill_fraction_spans_floor_to_zero() {
        assert_eq!(fill_fraction(FLOOR_DB), 0.0);
        assert_eq!(fill_fraction(-90.0), 0.0);
        assert_eq!(fill_fraction(0.0), 1.0);
        assert!((fill_fraction(-30.0) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn zones_switch_at_minus_12_and_minus_3() {
        assert_eq!(zone_color(-12.0), SUCCESS);
        assert_eq!(zone_color(-11.9), WARNING);
        assert_eq!(zone_color(-3.0), WARNING);
        assert_eq!(zone_color(-2.9), ACCENT);
    }

    #[test]
    fn hold_keeps_the_peak_then_falls_but_not_below_the_level() {
        let mut m = MeterState::default();
        assert_eq!(m.update([-6.0, -20.0], 0.0), [-6.0, -20.0]);
        assert_eq!(m.update([-30.0, -30.0], 1.0), [-6.0, -20.0]);
        let [l, _] = m.update([-30.0, -30.0], 2.5);
        assert!((l - (-26.0)).abs() < 1e-4);
        assert_eq!(m.update([-30.0, -30.0], 10.0), [-30.0, -30.0]);
        assert_eq!(m.update([-1.0, -1.0], 10.1), [-1.0, -1.0]);
    }
}
