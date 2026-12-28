use super::anim::{AnimKey, Animator};
use super::geom::Rect;
use super::gfx::Canvas;
use super::tokens::ACCENT;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Page {
    Clips,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum ScrollId {
    Grid,
    Settings,
    Sources,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Field {
    Resolution,
    FrameRate,
    Quality,
    Cursor,
    Buffer,
    Desktop,
    Microphone,
    PushToTalk,
    AudioQuality,
    ClipLength,
    StartWithWindows,
    Encoder,
    Source,
    Autosave,
    AutosaveLength,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Id {
    Nav(Page),
    SaveClip,
    PauseResume,
    Sort,
    OpenFolder,
    Card(usize),
    Scrollbar(ScrollId),
    Back,
    Video,
    PlayPause,
    Scrubber,
    Mute,
    Volume,
    Reveal,
    CopyFile,
    ShareLink,
    Delete,
    Trim,
    TrimBar,
    TrimCancel,
    TrimSaveNew,
    TrimReplace,
    Seg(Field, u8),
    Switch(Field),
    Encoder,
    Source,
    SourceScreen(u8),
    SourceApp(u8),
    SourcesRefresh,
    Popover,
    ShortcutChange,
    ShortcutCancel,
    PttChange,
    PttCancel,
    PickFolder,
    OpenClips,
    InstallPlugin,
    CopyToken,
    OpenLogs,
    OpenConfig,
    MenuItem(u8),
    Backdrop,
    DialogConfirm,
    DialogCancel,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub id: Id,
    pub rect: Rect,
    pub focusable: bool,
}

#[derive(Default)]
pub struct Input {
    pub hits: Vec<Hit>,
    pub clip: Option<Rect>,
    pub hover: Option<Id>,
    pub pressed: Option<Id>,
    pub focus: Option<Id>,
    pub focus_visible: bool,
    pub mouse: Option<(f32, f32)>,
    pub modal_from: usize,
    pub scroll_area: Option<Rect>,
    pub in_scroll: bool,
}

impl Input {
    pub fn begin_frame(&mut self) {
        self.hits.clear();
        self.clip = None;
        self.modal_from = 0;
        self.scroll_area = None;
    }

    pub fn update_in_scroll(&mut self) -> bool {
        let inside = match (self.mouse, self.scroll_area) {
            (Some((x, y)), Some(area)) => area.contains(x, y),
            _ => false,
        };
        let changed = inside != self.in_scroll;
        self.in_scroll = inside;
        changed
    }

    pub fn push(&mut self, id: Id, rect: Rect, focusable: bool) {
        let visible = match self.clip {
            Some(clip) => rect.intersect(&clip),
            None => Some(rect),
        };
        if let Some(rect) = visible {
            self.hits.push(Hit { id, rect, focusable });
        }
    }

    pub fn begin_modal(&mut self, client: Rect) {
        self.modal_from = self.hits.len();
        self.hits.push(Hit { id: Id::Backdrop, rect: client, focusable: false });
    }

    pub fn is_modal(&self) -> bool {
        self.hits.get(self.modal_from).is_some_and(|h| h.id == Id::Backdrop)
    }

    pub fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        self.hits.iter().rev().find(|h| h.rect.contains(x, y)).copied()
    }

    pub fn rect_of(&self, id: Id) -> Option<Rect> {
        self.hits.iter().rev().find(|h| h.id == id).map(|h| h.rect)
    }

    pub fn refresh_hover(&mut self) -> bool {
        let next = self.mouse.and_then(|(x, y)| self.hit_at(x, y)).map(|h| h.id);
        let changed = next != self.hover;
        self.hover = next;
        changed
    }

    pub fn focus_step(&self, forward: bool) -> Option<Id> {
        let start = if self.is_modal() { self.modal_from } else { 0 };
        let ring: Vec<Id> = self.hits.iter().skip(start).filter(|h| h.focusable).map(|h| h.id).collect();
        if ring.is_empty() {
            return None;
        }
        let current = self.focus.and_then(|f| ring.iter().position(|&id| id == f));
        let next = match (current, forward) {
            (None, true) => 0,
            (None, false) => ring.len() - 1,
            (Some(i), true) => (i + 1) % ring.len(),
            (Some(i), false) => (i + ring.len() - 1) % ring.len(),
        };
        ring.get(next).copied()
    }
}

pub struct Frame<'a, 'b> {
    pub c: &'a mut Canvas<'b>,
    pub input: &'a mut Input,
    pub anim: &'a mut Animator,
}

impl Frame<'_, '_> {
    pub fn px(&self, logical: f32) -> f32 {
        self.c.px(logical)
    }

    pub fn hit(&mut self, id: Id, rect: Rect) {
        self.input.push(id, rect, true);
    }

    pub fn hit_passive(&mut self, id: Id, rect: Rect) {
        self.input.push(id, rect, false);
    }

    pub fn is_hot(&self, id: Id) -> bool {
        self.input.hover == Some(id) && self.input.pressed.is_none_or(|p| p == id)
    }

    pub fn is_pressed(&self, id: Id) -> bool {
        self.input.pressed == Some(id)
    }

    pub fn hover(&mut self, id: Id) -> f32 {
        let hot = self.is_hot(id) || self.is_pressed(id);
        self.anim.toggle(AnimKey::Hover(id), hot)
    }

    pub fn focus_ring(&mut self, id: Id, rect: Rect, radius: f32) {
        if !(self.input.focus_visible && self.input.focus == Some(id)) {
            return;
        }
        let gap = self.px(2.0);
        let width = self.px(2.0).max(1.0);
        let outer = rect.inset(-(gap + width), -(gap + width));
        self.c.stroke_round(outer, radius + gap + width, width, ACCENT);
    }

    pub fn with_clip(&mut self, clip: Rect, draw: impl FnOnce(&mut Self)) {
        let previous = self.input.clip;
        self.input.clip = Some(clip);
        self.c.push_clip(clip);
        draw(self);
        self.c.pop_clip();
        self.input.clip = previous;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input_with(ids: &[(Id, Rect)]) -> Input {
        let mut input = Input::default();
        for &(id, rect) in ids {
            input.push(id, rect, true);
        }
        input
    }

    #[test]
    fn topmost_hit_wins() {
        let input = input_with(&[
            (Id::Card(0), Rect::new(0.0, 0.0, 100.0, 100.0)),
            (Id::Sort, Rect::new(10.0, 10.0, 10.0, 10.0)),
        ]);
        assert_eq!(input.hit_at(15.0, 15.0).map(|h| h.id), Some(Id::Sort));
        assert_eq!(input.hit_at(50.0, 50.0).map(|h| h.id), Some(Id::Card(0)));
        assert_eq!(input.hit_at(150.0, 50.0), None);
    }

    #[test]
    fn clip_drops_hidden_hits() {
        let mut input = Input { clip: Some(Rect::new(0.0, 0.0, 50.0, 50.0)), ..Default::default() };
        input.push(Id::Card(1), Rect::new(60.0, 60.0, 10.0, 10.0), true);
        input.push(Id::Card(2), Rect::new(40.0, 40.0, 20.0, 20.0), true);
        assert_eq!(input.hits.len(), 1);
        assert_eq!(input.hits[0].rect, Rect::new(40.0, 40.0, 10.0, 10.0));
    }

    #[test]
    fn focus_cycles_and_respects_modal() {
        let mut input = input_with(&[(Id::Sort, Rect::default()), (Id::OpenFolder, Rect::default())]);
        assert_eq!(input.focus_step(true), Some(Id::Sort));
        input.focus = Some(Id::OpenFolder);
        assert_eq!(input.focus_step(true), Some(Id::Sort));
        assert_eq!(input.focus_step(false), Some(Id::Sort));
        input.begin_modal(Rect::new(0.0, 0.0, 10.0, 10.0));
        input.push(Id::DialogCancel, Rect::default(), true);
        assert_eq!(input.focus_step(true), Some(Id::DialogCancel));
        assert_eq!(input.hit_at(5.0, 5.0).map(|h| h.id), Some(Id::Backdrop));
    }

    #[test]
    fn hover_follows_mouse() {
        let mut input = input_with(&[(Id::Sort, Rect::new(0.0, 0.0, 10.0, 10.0))]);
        input.mouse = Some((5.0, 5.0));
        assert!(input.refresh_hover());
        assert_eq!(input.hover, Some(Id::Sort));
        assert!(!input.refresh_hover());
    }
}
