use crate::gui::geom::{Color, Rect};
use crate::gui::gfx::{Align, Icon, TextStyle};
use crate::gui::model::{RecorderState, StatusModel};
use crate::gui::tokens::{
    ACCENT, BORDER, GLYPH, PLATE, RADIUS_CARD, RADIUS_CONTROL, SIDEBAR, SURFACE, SURFACE_ACTIVE, SURFACE_HOVER, TEXT,
    TEXT_FAINT, TEXT_MUTED, WARNING,
};
use crate::gui::ui::{Frame, Id, Page};
use crate::gui::widgets::{self, Button, Kind};
use crate::notice;

const BRAND_PAD: f32 = 20.0;
const MARK: f32 = 22.0;
const NAV_INSET: f32 = 8.0;
const NAV_H: f32 = 36.0;
const STATUS_PAD: f32 = 12.0;
const STATUS_H: f32 = 12.0 + 20.0 + 2.0 + 16.0 + 12.0 + 32.0 + 8.0 + 32.0 + 12.0;

const WAITING_SUMMARY: &str = "Recording starts when it opens";

pub fn state_label(status: &StatusModel) -> String {
    match status.state {
        RecorderState::Recording => "Recording".to_string(),
        RecorderState::Waiting => format!("Waiting for {}", status.target),
        RecorderState::Paused => "Paused".to_string(),
        RecorderState::Stopped | RecorderState::Error => "Recorder stopped".to_string(),
    }
}

pub fn summary_line(status: &StatusModel) -> String {
    match status.state {
        RecorderState::Waiting => WAITING_SUMMARY.to_string(),
        RecorderState::Recording if !status.target.is_empty() => format!("{} \u{00B7} {}", status.target, status.summary),
        _ => status.summary.clone(),
    }
}

pub fn autosaved_line(status: &StatusModel) -> Option<String> {
    match (status.state, status.autosaved) {
        (RecorderState::Waiting, Some(seconds)) => Some(notice::autosaved_summary(seconds)),
        _ => None,
    }
}

pub fn state_color(state: RecorderState) -> Color {
    match state {
        RecorderState::Recording => ACCENT,
        RecorderState::Paused => TEXT_FAINT,
        RecorderState::Waiting | RecorderState::Stopped | RecorderState::Error => WARNING,
    }
}

pub fn can_save(state: RecorderState) -> bool {
    matches!(state, RecorderState::Recording | RecorderState::Paused | RecorderState::Waiting)
}

pub fn is_running(state: RecorderState) -> bool {
    matches!(state, RecorderState::Recording | RecorderState::Paused)
}

pub fn draw(f: &mut Frame, r: Rect, page: Page, status: &StatusModel) {
    f.c.fill(r, SIDEBAR);
    let line = f.c.line_w();
    f.c.fill(Rect::new(r.right() - line, r.y, line, r.h), BORDER);
    let pad = f.px(BRAND_PAD);
    let mark = f.px(MARK);
    f.c.mark(r.x + pad, r.y + pad, mark, GLYPH, ACCENT, Some(PLATE));
    let name_x = r.x + pad + mark + f.px(10.0);
    let brand = Rect::new(name_x, r.y + pad, r.w - (name_x - r.x) - pad, mark);
    f.c.text("Hindsight", TextStyle::Heading, TEXT, brand, Align::Left);
    let mut y = r.y + pad * 2.0 + mark;
    for (target, icon, label) in [(Page::Clips, Icon::Clips, "Clips"), (Page::Settings, Icon::Settings, "Settings")] {
        let item = Rect::new(r.x + f.px(NAV_INSET), y, r.w - 2.0 * f.px(NAV_INSET) - line, f.px(NAV_H));
        nav_item(f, Id::Nav(target), item, icon, label, page == target);
        y += item.h + f.px(2.0);
    }
    let block_h = f.px(STATUS_H);
    let inset = f.px(NAV_INSET);
    let block = Rect::new(r.x + inset, r.bottom() - inset - block_h, r.w - 2.0 * inset - line, block_h);
    status_block(f, block, status);
}

fn nav_item(f: &mut Frame, id: Id, r: Rect, icon: Icon, label: &str, active: bool) {
    let t = f.hover(id);
    f.hit(id, r);
    let radius = f.px(RADIUS_CONTROL);
    let bg = if active { SURFACE_ACTIVE } else { SURFACE_HOVER.alpha(t) };
    f.c.fill_round(r, radius, bg);
    let fg = if active { TEXT } else { TEXT_MUTED.mix(TEXT, t * 0.5) };
    let size = f.px(16.0);
    let x = r.x + f.px(12.0);
    f.c.icon(icon, x, (r.center_y() - size / 2.0).round(), size, fg);
    let text_x = x + size + f.px(10.0);
    f.c.text(label, TextStyle::Body, fg, Rect::new(text_x, r.y, r.right() - text_x, r.h), Align::Left);
    f.focus_ring(id, r, radius);
}

fn status_block(f: &mut Frame, r: Rect, status: &StatusModel) {
    f.c.fill_round(r, f.px(RADIUS_CARD), SURFACE);
    let pad = f.px(STATUS_PAD);
    let x = r.x + pad;
    let w = r.w - 2.0 * pad;
    let line1 = Rect::new(x, r.y + pad, w, f.px(20.0));
    widgets::dot(f, x + f.px(4.0), line1.center_y(), state_color(status.state));
    let label_x = x + f.px(16.0);
    let label_r = Rect::new(label_x, line1.y, w - f.px(16.0), line1.h);
    f.c.text(&state_label(status), TextStyle::Strong, TEXT, label_r, Align::Left);
    let summary = Rect::new(x, line1.bottom() + f.px(2.0), w, f.px(16.0));
    let text = autosaved_line(status)
        .filter(|line| f.c.text_width(line, TextStyle::Small) <= w)
        .unwrap_or_else(|| summary_line(status));
    f.c.text(&text, TextStyle::Small, TEXT_MUTED, summary, Align::Left);
    let running = is_running(status.state);
    let save_y = summary.bottom() + f.px(12.0);
    let save = Button::new("Save clip", Kind::Primary).hint(&status.shortcut).enabled(can_save(status.state));
    widgets::button(f, Id::SaveClip, Rect::new(x, save_y, w, f.px(32.0)), &save);
    let pause_label = if status.state == RecorderState::Paused { "Resume" } else { "Pause" };
    let pause = Button::new(pause_label, Kind::Quiet).enabled(running);
    let pause_y = save_y + f.px(40.0);
    widgets::button(f, Id::PauseResume, Rect::new(x, pause_y, w, f.px(32.0)), &pause);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::model::LinkState;

    fn status(state: RecorderState, target: &str) -> StatusModel {
        StatusModel {
            state,
            target: target.to_string(),
            summary: "1080p60 \u{00B7} NVENC \u{00B7} last 15 min".to_string(),
            shortcut: "Ctrl+Shift+F9".to_string(),
            stream_deck: LinkState::Off,
            autosaved: None,
        }
    }

    #[test]
    fn autosaved_line_only_shows_while_waiting() {
        let waiting = StatusModel { autosaved: Some(300), ..status(RecorderState::Waiting, "Valorant") };
        assert_eq!(
            autosaved_line(&waiting).as_deref(),
            Some("Saved 5:00 when it closed \u{00B7} recording starts when it opens")
        );
        let recording = StatusModel { autosaved: Some(300), ..status(RecorderState::Recording, "Valorant") };
        assert_eq!(autosaved_line(&recording), None);
        assert_eq!(autosaved_line(&status(RecorderState::Waiting, "Valorant")), None);
    }

    #[test]
    fn waiting_names_the_app_in_warning_colour() {
        let waiting = status(RecorderState::Waiting, "Valorant");
        assert_eq!(state_label(&waiting), "Waiting for Valorant");
        assert_eq!(summary_line(&waiting), "Recording starts when it opens");
        assert_eq!(state_color(RecorderState::Waiting), WARNING);
        assert!(!is_running(RecorderState::Waiting));
        assert!(can_save(RecorderState::Waiting));
        assert!(!can_save(RecorderState::Stopped));
    }

    #[test]
    fn recording_summary_is_prefixed_with_the_target() {
        let recording = status(RecorderState::Recording, "Valorant");
        assert_eq!(summary_line(&recording), "Valorant \u{00B7} 1080p60 \u{00B7} NVENC \u{00B7} last 15 min");
        let untargeted = status(RecorderState::Recording, "");
        assert_eq!(summary_line(&untargeted), "1080p60 \u{00B7} NVENC \u{00B7} last 15 min");
        assert_eq!(summary_line(&status(RecorderState::Paused, "Valorant")), untargeted.summary);
    }

    #[test]
    fn labels_and_colors_follow_state() {
        assert_eq!(state_label(&status(RecorderState::Recording, "")), "Recording");
        assert_eq!(state_label(&status(RecorderState::Error, "")), "Recorder stopped");
        assert_eq!(state_color(RecorderState::Paused), TEXT_FAINT);
        assert_eq!(state_color(RecorderState::Stopped), WARNING);
        assert!(is_running(RecorderState::Paused));
        assert!(!is_running(RecorderState::Stopped));
    }
}
