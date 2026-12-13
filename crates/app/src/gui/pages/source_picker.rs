use super::source_model::{SourceGlyph, SourceView};
use crate::gui::geom::{Color, Rect};
use crate::gui::gfx::{Align, Icon, TextStyle};
use crate::gui::model::Thumb;
use crate::gui::tokens::{BORDER, RADIUS_CONTROL, SURFACE_HOVER, TEXT, TEXT_MUTED};
use crate::gui::ui::{Frame, Id};

const GLYPH: f32 = 16.0;
const TEXT_GAP: f32 = 8.0;
const MIN_DETAIL: f32 = 28.0;
const NAME_SHARE: f32 = 0.55;

pub fn button(f: &mut Frame, r: Rect, view: &SourceView, open: bool, rest: Color) {
    let id = Id::Source;
    let t = f.hover(id).max(if open { 1.0 } else { 0.0 });
    f.hit(id, r);
    let radius = f.px(RADIUS_CONTROL);
    f.c.outline(r, radius, rest.mix(SURFACE_HOVER, t), BORDER);
    let size = f.px(GLYPH);
    let x = r.x + f.px(10.0);
    glyph(f, &view.glyph, x, r.center_y(), size);
    let chevron_x = r.right() - f.px(8.0) - size;
    let text_x = x + size + f.px(TEXT_GAP);
    let room = chevron_x - f.px(6.0) - text_x;
    name_and_detail(f, &view.name, &view.detail, Rect::new(text_x, r.y, room, r.h), false);
    f.c.icon(Icon::ChevronDown, chevron_x, (r.center_y() - size / 2.0).round(), size, TEXT_MUTED);
    f.focus_ring(id, r, radius);
}

pub fn glyph(f: &mut Frame, glyph: &SourceGlyph, x: f32, cy: f32, size: f32) {
    match glyph {
        SourceGlyph::Screen => screen_glyph(f, x, cy, size),
        SourceGlyph::App { exe, icon } => app_glyph(f, exe, icon.as_ref(), x, cy, size),
    }
}

pub fn screen_glyph(f: &mut Frame, x: f32, cy: f32, size: f32) {
    f.c.icon(Icon::Screen, x, (cy - size / 2.0).round(), size, TEXT_MUTED);
}

pub fn app_glyph(f: &mut Frame, exe: &str, icon: Option<&Thumb>, x: f32, cy: f32, size: f32) {
    let r = Rect::new(x.round(), (cy - size / 2.0).round(), size, size);
    let drawn = icon.is_some_and(|thumb| f.c.app_icon(exe, thumb, r));
    if !drawn {
        f.c.icon(Icon::App, r.x, r.y, size, TEXT_MUTED);
    }
}

pub fn split_widths(name_w: f32, detail_w: f32, room: f32, gap: f32, min_detail: f32) -> (f32, f32) {
    if detail_w <= 0.0 {
        return (name_w.min(room), 0.0);
    }
    if name_w + gap + detail_w <= room {
        return (name_w, detail_w);
    }
    let name = (room - gap - detail_w).max(room * NAME_SHARE).min(name_w).max(0.0);
    let detail = room - name - gap;
    if detail < min_detail { (name_w.min(room), 0.0) } else { (name, detail) }
}

pub fn name_and_detail(f: &mut Frame, name: &str, detail: &str, r: Rect, detail_right: bool) {
    let gap = f.px(TEXT_GAP);
    let name_w = f.c.text_width(name, TextStyle::Body);
    let detail_w = if detail.is_empty() { 0.0 } else { f.c.text_width(detail, TextStyle::Small) };
    let (name_room, detail_room) = split_widths(name_w, detail_w, r.w, gap, f.px(MIN_DETAIL));
    f.c.text(name, TextStyle::Body, TEXT, Rect::new(r.x, r.y, name_room + 1.0, r.h), Align::Left);
    if detail_room <= 0.0 {
        return;
    }
    let (x, align) = if detail_right {
        (r.right() - detail_room, Align::Right)
    } else {
        (r.x + name_room + gap, Align::Left)
    };
    f.c.text(detail, TextStyle::Small, TEXT_MUTED, Rect::new(x, r.y, detail_room, r.h), align);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_texts_fit_untouched() {
        assert_eq!(split_widths(60.0, 80.0, 200.0, 8.0, 28.0), (60.0, 80.0));
    }

    #[test]
    fn long_names_keep_a_share_and_detail_gets_the_rest() {
        let (name, detail) = split_widths(300.0, 90.0, 200.0, 8.0, 28.0);
        assert_eq!(name, 110.0);
        assert_eq!(detail, 82.0);
    }

    #[test]
    fn short_name_leaves_room_for_trimmed_detail() {
        let (name, detail) = split_widths(50.0, 400.0, 200.0, 8.0, 28.0);
        assert_eq!(name, 50.0);
        assert_eq!(detail, 142.0);
    }

    #[test]
    fn tiny_detail_room_hides_detail() {
        assert_eq!(split_widths(190.0, 90.0, 60.0, 8.0, 28.0), (60.0, 0.0));
        assert_eq!(split_widths(90.0, 0.0, 60.0, 8.0, 28.0), (60.0, 0.0));
    }
}
