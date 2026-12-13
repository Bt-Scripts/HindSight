use std::time::Duration;

use super::anim::AnimKey;
use super::geom::Rect;
use super::tokens::{BORDER_STRONG, SCROLL_MS, TEXT_FAINT};
use super::ui::{Frame, Id, ScrollId};

const BAR_W: f32 = 6.0;
const BAR_MARGIN: f32 = 3.0;
const MIN_THUMB: f32 = 32.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Scroll {
    pub target: f32,
    pub offset: f32,
    pub content: f32,
    pub viewport: f32,
    pub grab: Option<(f32, f32)>,
}

impl Scroll {
    pub fn max(&self) -> f32 {
        (self.content - self.viewport).max(0.0)
    }

    pub fn wheel(&mut self, delta_px: f32) {
        self.target = (self.target - delta_px).clamp(0.0, self.max());
    }

    pub fn set_extent(&mut self, content: f32, viewport: f32) {
        self.content = content;
        self.viewport = viewport;
        self.target = self.target.clamp(0.0, self.max());
        self.offset = self.offset.clamp(0.0, self.max());
    }

    pub fn thumb(&self, track: Rect) -> Option<Rect> {
        if self.max() <= 0.0 || track.h <= 0.0 {
            return None;
        }
        let h = (track.h * self.viewport / self.content).max(MIN_THUMB.min(track.h));
        let y = track.y + (track.h - h) * (self.offset / self.max());
        Some(Rect::new(track.x, y, track.w, h))
    }

    pub fn begin_drag(&mut self, mouse_y: f32) {
        self.grab = Some((mouse_y, self.offset));
    }

    pub fn drag_to(&mut self, mouse_y: f32, track: Rect) {
        let Some((start_y, start_offset)) = self.grab else {
            return;
        };
        let Some(thumb) = self.thumb(track) else {
            return;
        };
        let room = (track.h - thumb.h).max(1.0);
        let next = start_offset + (mouse_y - start_y) * self.max() / room;
        self.target = next.clamp(0.0, self.max());
        self.offset = self.target;
    }
}

pub fn track_rect(viewport: Rect, scale: f32) -> Rect {
    let w = (BAR_W * scale).round();
    let margin = (BAR_MARGIN * scale).round();
    Rect::new(viewport.right() - w - margin, viewport.y + margin, w, viewport.h - 2.0 * margin)
}

pub fn animate(f: &mut Frame, id: ScrollId, scroll: &mut Scroll) {
    if scroll.grab.is_some() {
        f.anim.snap(AnimKey::Scroll(id), scroll.offset);
        return;
    }
    scroll.offset = f.anim.value(AnimKey::Scroll(id), scroll.target, Duration::from_millis(SCROLL_MS));
}

pub fn draw_scrollbar(f: &mut Frame, id: ScrollId, viewport: Rect, scroll: &Scroll) {
    let track = track_rect(viewport, f.c.scale);
    let Some(thumb) = scroll.thumb(track) else {
        return;
    };
    f.input.scroll_area = Some(viewport);
    let bar = Id::Scrollbar(id);
    let inside = f.input.mouse.is_some_and(|(x, y)| viewport.contains(x, y));
    let shown = f.anim.toggle(AnimKey::Bar(id), inside || scroll.grab.is_some());
    let hot = f.hover(bar);
    f.hit_passive(bar, thumb.inset(-f.px(3.0), 0.0));
    if shown > 0.0 {
        let color = BORDER_STRONG.mix(TEXT_FAINT, hot);
        f.c.fill_round(thumb, thumb.w / 2.0, color.alpha(shown));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scroll() -> Scroll {
        let mut s = Scroll::default();
        s.set_extent(1000.0, 400.0);
        s
    }

    #[test]
    fn wheel_clamps_to_range() {
        let mut s = scroll();
        s.wheel(-5000.0);
        assert_eq!(s.target, 600.0);
        s.wheel(120.0);
        assert_eq!(s.target, 480.0);
        s.wheel(9000.0);
        assert_eq!(s.target, 0.0);
    }

    #[test]
    fn shrinking_content_reclamps() {
        let mut s = scroll();
        s.wheel(-600.0);
        s.set_extent(500.0, 400.0);
        assert_eq!(s.target, 100.0);
    }

    #[test]
    fn thumb_tracks_offset_and_drag_maps_back() {
        let mut s = scroll();
        let track = Rect::new(0.0, 0.0, 6.0, 400.0);
        let top = s.thumb(track).expect("thumb");
        assert_eq!(top.h, 160.0);
        assert_eq!(top.y, 0.0);
        s.begin_drag(10.0);
        s.drag_to(250.0, track);
        assert_eq!(s.offset, 600.0);
        assert_eq!(s.thumb(track).expect("thumb").y, 240.0);
    }

    #[test]
    fn no_thumb_without_overflow() {
        let mut s = Scroll::default();
        s.set_extent(300.0, 400.0);
        assert!(s.thumb(Rect::new(0.0, 0.0, 6.0, 400.0)).is_none());
    }
}
