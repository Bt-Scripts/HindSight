use hindsight_core::library::{LevelMap, TrackLevels, db_of};

use super::meter::fill_fraction;
use super::player::Trim;
use crate::gui::geom::{Color, Rect};
use crate::gui::gfx::{Align, TextStyle};
use crate::gui::tokens::{BORDER_STRONG, RADIUS_CONTROL, SUCCESS, SURFACE, TEXT, TEXT_MUTED, WARNING, WHITE};
use crate::gui::ui::Frame;

pub const LANE_H: f32 = 44.0;
pub const LANE_GAP: f32 = 6.0;
const ENVELOPE_SECS: f64 = 0.5;
const LABEL_PAD: f32 = 6.0;
const LINE_H: f32 = 2.0;
const WAVE_PAD: f32 = 3.0;

pub fn lanes_height(tracks: usize) -> f32 {
    tracks as f32 * (LANE_H + LANE_GAP)
}

pub fn columns(track: &TrackLevels, slot_ms: u32, duration: f64, count: usize) -> Vec<f32> {
    (0..count)
        .map(|i| {
            let start = duration * i as f64 / count as f64;
            let end = duration * (i + 1) as f64 / count as f64;
            let peak = track.max_between(slot_ms, start, end);
            fill_fraction(db_of(peak[0].max(peak[1])))
        })
        .collect()
}

pub fn envelope(columns: &[f32], window: usize) -> Vec<f32> {
    let window = window.min(columns.len() * 2 + 1);
    if window <= 1 {
        return columns.to_vec();
    }
    let before = window / 2;
    (0..columns.len())
        .map(|i| {
            let start = i.saturating_sub(before);
            let end = (i + window - before).min(columns.len());
            let span = &columns[start..end];
            span.iter().sum::<f32>() / span.len() as f32
        })
        .collect()
}

fn line_color(name: &str) -> Color {
    match name {
        "Desktop Audio" => SUCCESS,
        "Microphone" => WARNING,
        _ => TEXT,
    }
}

pub fn draw(f: &mut Frame, span: Rect, map: &LevelMap, duration: f64, trim: Trim, position: f64, alpha: f32) {
    let duration = duration.max(f64::EPSILON);
    let count = span.w.floor().max(0.0) as usize;
    let x_of = |seconds: f64| span.x + (span.w * (seconds / duration).clamp(0.0, 1.0) as f32).round();
    let (trim_x0, trim_x1) = (x_of(trim.start), x_of(trim.end));
    let window = (ENVELOPE_SECS * count as f64 / duration).round() as usize;
    for (index, track) in map.tracks.iter().enumerate() {
        let lane = Rect::new(span.x, span.y + index as f32 * f.px(LANE_H + LANE_GAP), span.w, f.px(LANE_H));
        f.c.fill_round(lane, f.px(RADIUS_CONTROL), SURFACE);
        let cols = columns(track, map.slot_ms, duration, count);
        let env = envelope(&cols, window);
        let mid = lane.center_y();
        let half = (lane.h / 2.0 - f.px(WAVE_PAD)).max(0.0);
        let line = SURFACE.mix(line_color(&track.name), alpha);
        for (i, (&value, &smooth)) in cols.iter().zip(env.iter()).enumerate() {
            let x = span.x + i as f32;
            let inside = x >= trim_x0 && x <= trim_x1;
            let wave = SURFACE.mix(if inside { TEXT_MUTED } else { BORDER_STRONG }, alpha);
            let h = (value * half).max(0.5);
            f.c.fill(Rect::new(x, mid - h, 1.0, 2.0 * h), wave);
            let y = (mid - smooth * half).round();
            f.c.fill(Rect::new(x, y, 1.0, f.px(LINE_H)), line);
        }
        let label = Rect::new(lane.x + f.px(LABEL_PAD), lane.y + f.px(2.0), lane.w / 2.0, f.px(16.0));
        f.c.text(&track.name, TextStyle::Small, TEXT_MUTED, label, Align::Left);
        let head = x_of(position);
        f.c.fill(Rect::new(head - f.px(1.0), lane.y, f.px(2.0), lane.h), WHITE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lanes_height_counts_tracks() {
        assert_eq!(lanes_height(0), 0.0);
        assert_eq!(lanes_height(2), 2.0 * LANE_H + 2.0 * LANE_GAP);
    }

    #[test]
    fn columns_cover_the_whole_clip() {
        let t = TrackLevels { name: "Microphone".into(), peaks: vec![[0, 0], [255, 0], [0, 0], [0, 0]] };
        let c = columns(&t, 20, 0.08, 4);
        assert_eq!(c.len(), 4);
        assert_eq!(c[1], 1.0);
        assert_eq!(c[0], 0.0);
        assert_eq!(columns(&t, 20, 0.08, 2), vec![1.0, 0.0]);
        assert_eq!(columns(&t, 20, 0.08, 0), Vec::<f32>::new());
    }

    #[test]
    fn an_oversized_envelope_window_is_safe() {
        let e = envelope(&[0.2, 0.4], usize::MAX);
        assert_eq!(e.len(), 2);
        assert!((e[0] - 0.3).abs() < 1e-6);
        assert!((e[1] - 0.3).abs() < 1e-6);
        assert!(envelope(&[], 5).is_empty());
    }

    #[test]
    fn envelope_smooths_without_changing_length() {
        assert_eq!(envelope(&[0.0, 0.9, 0.0], 1), vec![0.0, 0.9, 0.0]);
        let e = envelope(&[0.0, 0.9, 0.0], 3);
        assert_eq!(e.len(), 3);
        assert!((e[1] - 0.3).abs() < 1e-6);
    }
}
