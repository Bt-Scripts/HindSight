use crate::gui::geom::{Color, Rect};
use crate::gui::gfx::{Align, Icon, TextStyle};
use crate::gui::model::{RecorderState, StatusModel};
use crate::gui::tokens::{
    ACCENT, BORDER, GLYPH, PLATE, RADIUS_CARD, RADIUS_CONTROL, SIDEBAR, SURFACE, SURFACE_ACTIVE, SURFACE_HOVER, TEXT,
    TEXT_FAINT, TEXT_MUTED, WARNING,
};
use crate::gui::ui::{Frame, Id, Page};
use crate::gui::widgets::{self, Button, Kind};

const BRAND_PAD: f32 = 20.0;
const MARK: f32 = 22.0;
const NAV_INSET: f32 = 8.0;
const NAV_H: f32 = 36.0;
const STATUS_PAD: f32 = 12.0;
const STATUS_H: f32 = 12.0 + 20.0 + 2.0 + 16.0 + 12.0 + 32.0 + 8.0 + 32.0 + 12.0;

pub fn state_label(state: RecorderState) -> &'static str {
    match state {
        RecorderState::Recording => "Recording",
        RecorderState::Paused => "Paused",
        RecorderState::Stopped | RecorderState::Error => "Recorder stopped",
    }
}

pub fn state_color(state: RecorderState) -> Color {
    match state {
        RecorderState::Recording => ACCENT,
        RecorderState::Paused => TEXT_FAINT,
        RecorderState::Stopped | RecorderState::Error => WARNING,
    }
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
    f.c.text(state_label(status.state), TextStyle::Strong, TEXT, label_r, Align::Left);
    let summary = Rect::new(x, line1.bottom() + f.px(2.0), w, f.px(16.0));
    f.c.text(&status.summary, TextStyle::Small, TEXT_MUTED, summary, Align::Left);
    let running = is_running(status.state);
    let save_y = summary.bottom() + f.px(12.0);
    let save = Button::new("Save clip", Kind::Primary).hint(&status.shortcut).enabled(running);
    widgets::button(f, Id::SaveClip, Rect::new(x, save_y, w, f.px(32.0)), &save);
    let pause_label = if status.state == RecorderState::Recording { "Pause" } else { "Resume" };
    let pause = Button::new(pause_label, Kind::Quiet).enabled(running);
    let pause_y = save_y + f.px(40.0);
    widgets::button(f, Id::PauseResume, Rect::new(x, pause_y, w, f.px(32.0)), &pause);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_and_colors_follow_state() {
        assert_eq!(state_label(RecorderState::Recording), "Recording");
        assert_eq!(state_label(RecorderState::Error), "Recorder stopped");
        assert_eq!(state_color(RecorderState::Paused), TEXT_FAINT);
        assert_eq!(state_color(RecorderState::Stopped), WARNING);
        assert!(is_running(RecorderState::Paused));
        assert!(!is_running(RecorderState::Stopped));
    }
}
