use super::anim::AnimKey;
use super::geom::{Color, Rect};
use super::gfx::{Align, Icon, TextStyle};
use super::tokens::{
    ACCENT, ACCENT_HOVER, BORDER, BORDER_STRONG, BUTTON_PAD, CONTROL_H, HINT_ON_ACCENT, RADIUS_CONTROL, SEGMENT_H,
    STATUS_BUTTON_HOVER, SURFACE, SURFACE_ACTIVE, SURFACE_HOVER, TEXT, TEXT_FAINT, TEXT_MUTED, WHITE,
};
use super::ui::{Field, Frame, Id};

const ICON: f32 = 16.0;
const ICON_GAP: f32 = 8.0;
const GHOST_PAD: f32 = 10.0;
const DISABLED_ALPHA: f32 = 0.45;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Primary,
    Secondary,
    Quiet,
    Ghost,
    Danger,
}

#[derive(Clone, Copy, Debug)]
pub struct Button<'a> {
    pub label: &'a str,
    pub icon: Option<Icon>,
    pub hint: Option<&'a str>,
    pub kind: Kind,
    pub enabled: bool,
}

impl<'a> Button<'a> {
    pub fn new(label: &'a str, kind: Kind) -> Self {
        Self { label, icon: None, hint: None, kind, enabled: true }
    }

    pub fn icon(self, icon: Icon) -> Self {
        Self { icon: Some(icon), ..self }
    }

    pub fn hint(self, hint: &'a str) -> Self {
        Self { hint: Some(hint), ..self }
    }

    pub fn enabled(self, enabled: bool) -> Self {
        Self { enabled, ..self }
    }
}

fn label_style(kind: Kind) -> TextStyle {
    if kind == Kind::Primary { TextStyle::Strong } else { TextStyle::Body }
}

fn pad(kind: Kind) -> f32 {
    if matches!(kind, Kind::Ghost | Kind::Danger) { GHOST_PAD } else { BUTTON_PAD }
}

pub fn button_width(f: &mut Frame, b: &Button) -> f32 {
    let text = f.c.text_width(b.label, label_style(b.kind));
    let icon = if b.icon.is_some() { f.px(ICON + ICON_GAP) } else { 0.0 };
    text + icon + 2.0 * f.px(pad(b.kind))
}

fn button_colors(kind: Kind, t: f32, enabled: bool) -> (Color, Color, Option<Color>) {
    if !enabled {
        return match kind {
            Kind::Primary | Kind::Quiet => (SURFACE_ACTIVE, TEXT_FAINT, None),
            Kind::Secondary => (SURFACE, TEXT_FAINT, Some(BORDER)),
            Kind::Ghost | Kind::Danger => (SURFACE_HOVER.alpha(0.0), TEXT_FAINT, None),
        };
    }
    match kind {
        Kind::Primary => (ACCENT.mix(ACCENT_HOVER, t), WHITE, None),
        Kind::Secondary => (SURFACE.mix(SURFACE_HOVER, t), TEXT, Some(BORDER)),
        Kind::Quiet => (SURFACE_ACTIVE.mix(STATUS_BUTTON_HOVER, t), TEXT, None),
        Kind::Ghost => (SURFACE_HOVER.alpha(0.0).mix(SURFACE_HOVER, t), TEXT_MUTED.mix(TEXT, t), None),
        Kind::Danger => (SURFACE_HOVER.alpha(0.0).mix(SURFACE_HOVER, t), TEXT_MUTED.mix(ACCENT, t), None),
    }
}

pub fn button(f: &mut Frame, id: Id, r: Rect, b: &Button) {
    let t = if b.enabled { f.hover(id) } else { 0.0 };
    if b.enabled {
        f.hit(id, r);
    }
    let (bg, fg, border) = button_colors(b.kind, t, b.enabled);
    let radius = f.px(RADIUS_CONTROL);
    match border {
        Some(edge) => f.c.outline(r, radius, bg, edge),
        None => f.c.fill_round(r, radius, bg),
    }
    let style = label_style(b.kind);
    let text_w = f.c.text_width(b.label, style);
    let icon_w = if b.icon.is_some() { f.px(ICON + ICON_GAP) } else { 0.0 };
    let pad = f.px(pad(b.kind));
    let x = if b.hint.is_some() { r.x + pad } else { (r.center_x() - (text_w + icon_w) / 2.0).round() };
    if let Some(icon) = b.icon {
        let size = f.px(ICON);
        f.c.icon(icon, x, (r.center_y() - size / 2.0).round(), size, fg);
    }
    f.c.text(b.label, style, fg, Rect::new(x + icon_w, r.y, text_w + 1.0, r.h), Align::Left);
    if let Some(hint) = b.hint {
        let color = if b.enabled { HINT_ON_ACCENT } else { TEXT_FAINT };
        let hint_r = Rect::new(x + icon_w + text_w, r.y, r.right() - pad - (x + icon_w + text_w), r.h);
        f.c.text(hint, TextStyle::Hint, color, hint_r, Align::Right);
    }
    f.focus_ring(id, r, radius);
}

pub fn icon_button(f: &mut Frame, id: Id, r: Rect, icon: Icon, rest: Color) {
    let t = f.hover(id);
    f.hit(id, r);
    let radius = f.px(RADIUS_CONTROL);
    f.c.fill_round(r, radius, SURFACE_HOVER.alpha(0.0).mix(SURFACE_HOVER, t));
    let size = f.px(ICON);
    let x = (r.center_x() - size / 2.0).round();
    let y = (r.center_y() - size / 2.0).round();
    f.c.icon(icon, x, y, size, rest.mix(TEXT, t));
    f.focus_ring(id, r, radius);
}

pub fn toggle(f: &mut Frame, id: Id, x: f32, cy: f32, on: bool) -> Rect {
    toggle_with(f, id, x, cy, on, true)
}

fn toggle_colors(t: f32, enabled: bool) -> (Color, Color) {
    let track = SURFACE_ACTIVE.mix(ACCENT, t);
    if enabled { (track, TEXT_MUTED.mix(WHITE, t)) } else { (track.alpha(DISABLED_ALPHA), TEXT_FAINT) }
}

pub fn toggle_with(f: &mut Frame, id: Id, x: f32, cy: f32, on: bool, enabled: bool) -> Rect {
    let r = Rect::new(x, (cy - f.px(10.0)).round(), f.px(36.0), f.px(20.0));
    let t = f.anim.toggle(AnimKey::Knob(id), on);
    if enabled {
        f.hit(id, r);
    }
    let (track, knob_color) = toggle_colors(t, enabled);
    f.c.fill_round(r, r.h / 2.0, track);
    let knob = f.px(14.0) / 2.0;
    let inset = f.px(3.0);
    let travel = r.w - 2.0 * inset - 2.0 * knob;
    let cx = r.x + inset + knob + travel * t;
    f.c.circle(cx, r.center_y(), knob, knob_color);
    f.focus_ring(id, r, r.h / 2.0);
    r
}

pub fn segmented_width(f: &mut Frame, labels: &[&str]) -> f32 {
    let items: f32 = labels.iter().map(|l| f.c.text_width(l, TextStyle::Body) + 2.0 * f.px(12.0) + 2.0 * f.c.line_w()).sum();
    let gaps = f.px(2.0) * (labels.len().saturating_sub(1)) as f32;
    items + gaps + 2.0 * (f.px(2.0) + f.c.line_w())
}

#[derive(Clone, Copy, Debug)]
pub struct SegLook {
    pub selected: usize,
    pub track: Color,
    pub enabled: bool,
}

pub fn segmented(f: &mut Frame, field: Field, x: f32, cy: f32, labels: &[&str], selected: usize, track: Color) -> Rect {
    segmented_with(f, field, x, cy, labels, SegLook { selected, track, enabled: true })
}

fn segment_colors(active: bool, t: f32, enabled: bool) -> (Color, Color) {
    match (enabled, active) {
        (true, true) => (TEXT, BORDER_STRONG),
        (true, false) => (TEXT_MUTED.mix(TEXT, t), BORDER_STRONG),
        (false, _) => (TEXT_FAINT, BORDER),
    }
}

pub fn segmented_with(f: &mut Frame, field: Field, x: f32, cy: f32, labels: &[&str], look: SegLook) -> Rect {
    let SegLook { selected, track, enabled } = look;
    let line = f.c.line_w();
    let width = segmented_width(f, labels);
    let r = Rect::new(x, (cy - f.px(SEGMENT_H) / 2.0).round(), width, f.px(SEGMENT_H));
    f.c.outline(r, f.px(RADIUS_CONTROL), track, BORDER);
    let inner = f.px(2.0) + line;
    let mut ix = r.x + inner;
    for (i, label) in labels.iter().enumerate() {
        let id = Id::Seg(field, i as u8);
        let w = f.c.text_width(label, TextStyle::Body) + 2.0 * f.px(12.0) + 2.0 * line;
        let item = Rect::new(ix, r.y + inner, w, r.h - 2.0 * inner);
        let t = if enabled { f.hover(id) } else { 0.0 };
        if enabled {
            f.hit(id, item);
        }
        let active = i == selected;
        let (color, edge) = segment_colors(active, t, enabled);
        if active {
            f.c.outline(item, f.px(4.0), SURFACE_ACTIVE, edge);
        }
        f.c.text(label, TextStyle::Body, color, item, Align::Center);
        f.focus_ring(id, item, f.px(4.0));
        ix += w + f.px(2.0);
    }
    r
}

pub fn dropdown(f: &mut Frame, id: Id, r: Rect, label: &str, open: bool, rest: Color) {
    let t = f.hover(id).max(if open { 1.0 } else { 0.0 });
    f.hit(id, r);
    let radius = f.px(RADIUS_CONTROL);
    f.c.outline(r, radius, rest.mix(SURFACE_HOVER, t), BORDER);
    let pad = f.px(12.0);
    let size = f.px(ICON);
    let chevron_x = r.right() - f.px(8.0) - size;
    f.c.text(label, TextStyle::Body, TEXT, Rect::new(r.x + pad, r.y, chevron_x - r.x - pad, r.h), Align::Left);
    f.c.icon(Icon::ChevronDown, chevron_x, (r.center_y() - size / 2.0).round(), size, TEXT_MUTED);
    f.focus_ring(id, r, radius);
}

pub fn slider(f: &mut Frame, id: Id, r: Rect, value: f32, fill: Color) {
    let t = f.hover(id);
    f.hit(id, r);
    let track = slider_track(f, r);
    let h = f.px(4.0);
    let bar = Rect::new(track.x, (r.center_y() - h / 2.0).round(), track.w, h);
    f.c.fill_round(bar, h / 2.0, SURFACE_ACTIVE);
    let filled = (track.w * value.clamp(0.0, 1.0)).round();
    if filled > 0.0 {
        f.c.fill_round(bar.with_w(filled), h / 2.0, fill);
    }
    if t > 0.0 {
        f.c.circle(track.x + filled, r.center_y(), f.px(6.0), WHITE.alpha(t));
    }
    f.focus_ring(id, r, f.px(RADIUS_CONTROL));
}

pub fn slider_track(f: &Frame, r: Rect) -> Rect {
    let pad = f.px(6.0);
    Rect::new(r.x + pad, r.y, (r.w - 2.0 * pad).max(1.0), r.h)
}

pub fn slider_value(track: Rect, x: f32) -> f32 {
    ((x - track.x) / track.w.max(1.0)).clamp(0.0, 1.0)
}

pub fn keycaps(f: &mut Frame, x: f32, cy: f32, keys: &[String]) -> f32 {
    let h = f.px(24.0);
    let mut kx = x;
    for key in keys {
        let w = (f.c.text_width(key, TextStyle::Keycap) + 2.0 * f.px(8.0)).max(h);
        let r = Rect::new(kx, (cy - h / 2.0).round(), w, h);
        f.c.fill_round(r, f.px(4.0), SURFACE_ACTIVE);
        f.c.text(key, TextStyle::Keycap, TEXT, r, Align::Center);
        kx += w + f.px(6.0);
    }
    (kx - f.px(6.0) - x).max(0.0)
}

pub fn dot(f: &mut Frame, cx: f32, cy: f32, color: Color) {
    f.c.circle(cx, cy, f.px(8.0) / 2.0, color);
}

pub fn control_rect(f: &Frame, x: f32, cy: f32, w: f32) -> Rect {
    let h = f.px(CONTROL_H);
    Rect::new(x, (cy - h / 2.0).round(), w, h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slider_value_clamps() {
        let track = Rect::new(10.0, 0.0, 100.0, 20.0);
        assert_eq!(slider_value(track, 0.0), 0.0);
        assert_eq!(slider_value(track, 60.0), 0.5);
        assert_eq!(slider_value(track, 500.0), 1.0);
    }

    #[test]
    fn disabled_primary_uses_surface_active() {
        let (bg, fg, border) = button_colors(Kind::Primary, 1.0, false);
        assert_eq!(bg, SURFACE_ACTIVE);
        assert_eq!(fg, TEXT_FAINT);
        assert!(border.is_none());
    }

    #[test]
    fn disabled_controls_use_faint_colours() {
        assert_eq!(toggle_colors(0.0, false).1, TEXT_FAINT);
        assert_eq!(toggle_colors(1.0, true), (ACCENT, WHITE));
        assert_eq!(segment_colors(true, 0.0, false), (TEXT_FAINT, BORDER));
        assert_eq!(segment_colors(true, 0.0, true), (TEXT, BORDER_STRONG));
    }

    #[test]
    fn danger_ghost_turns_accent_on_hover() {
        let (_, rest, _) = button_colors(Kind::Danger, 0.0, true);
        let (_, hot, _) = button_colors(Kind::Danger, 1.0, true);
        assert_eq!(rest, TEXT_MUTED);
        assert_eq!(hot, ACCENT);
    }
}
