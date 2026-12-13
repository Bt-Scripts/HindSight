use super::keys::{self, Capture, Mods};
use super::overlay::Overlay;
use super::pages::settings_model::{apply_ptt_key, apply_shortcut};
use super::scroll::{self, Scroll};
use super::state::WindowState;
use super::tokens::{SEEK_STEP, WHEEL_STEP};
use super::ui::{Id, Page, ScrollId};
use super::widgets;
use crate::gui::geom::Rect;

const VK_TAB: u32 = 0x09;
const VK_RETURN: u32 = 0x0D;
const VK_ESCAPE: u32 = 0x1B;
const VK_SPACE: u32 = 0x20;
const VK_LEFT: u32 = 0x25;
const VK_UP: u32 = 0x26;
const VK_RIGHT: u32 = 0x27;
const VK_DOWN: u32 = 0x28;
const VOLUME_STEP: f32 = 0.05;

impl WindowState {
    fn scroll_mut(&mut self, id: ScrollId) -> Option<&mut Scroll> {
        match id {
            ScrollId::Grid => Some(&mut self.clips.scroll),
            ScrollId::Settings => Some(&mut self.settings.scroll),
            ScrollId::Sources => match self.overlay.as_mut() {
                Some(Overlay::Sources(popover)) => Some(&mut popover.scroll),
                _ => None,
            },
        }
    }

    pub fn mouse_move(&mut self, x: f32, y: f32) {
        let entered = self.input.mouse.is_none();
        self.input.mouse = Some((x, y));
        if let Some(pressed) = self.input.pressed {
            self.drag(pressed, x, y);
            self.invalidate();
            return;
        }
        let hover_changed = self.input.refresh_hover();
        if hover_changed && let Some(Overlay::Menu(menu)) = self.overlay.as_mut() {
            menu.highlight = None;
        }
        let area_changed = self.input.update_in_scroll();
        if entered || hover_changed || area_changed {
            self.invalidate();
        }
    }

    pub fn mouse_leave(&mut self) {
        self.input.mouse = None;
        self.input.refresh_hover();
        self.input.update_in_scroll();
        self.invalidate();
    }

    pub fn mouse_down(&mut self, x: f32, y: f32) {
        self.input.focus_visible = false;
        self.input.mouse = Some((x, y));
        let Some(hit) = self.input.hit_at(x, y) else {
            self.invalidate();
            return;
        };
        self.input.pressed = Some(hit.id);
        if hit.focusable {
            self.input.focus = Some(hit.id);
        }
        match hit.id {
            Id::Scrubber | Id::Volume => self.drag(hit.id, x, y),
            Id::TrimBar => {
                if let Some(seconds) = self.trim_seconds_at(x) && let Some(player) = self.player.as_mut() {
                    player.grab_trim(seconds);
                }
            }
            Id::Scrollbar(id) => {
                if let Some(scroll) = self.scroll_mut(id) {
                    scroll.begin_drag(y);
                }
            }
            _ => {}
        }
        self.invalidate();
    }

    pub fn mouse_up(&mut self, x: f32, y: f32) {
        let Some(pressed) = self.input.pressed.take() else {
            return;
        };
        match pressed {
            Id::Scrubber => {
                if let Some(player) = self.player.as_mut()
                    && let Some(target) = player.scrub.take()
                {
                    player.seek_to(target);
                }
            }
            Id::Scrollbar(id) => {
                if let Some(scroll) = self.scroll_mut(id) {
                    scroll.grab = None;
                }
            }
            Id::Volume => {}
            Id::TrimBar => {
                if let Some(player) = self.player.as_mut() {
                    player.release_trim();
                }
            }
            _ => {
                if self.input.hit_at(x, y).map(|h| h.id) == Some(pressed) {
                    self.activate(pressed);
                }
            }
        }
        self.input.refresh_hover();
        self.invalidate();
    }

    fn slider_track(&self, rect: Rect) -> Rect {
        let pad = self.px(6.0);
        Rect::new(rect.x + pad, rect.y, (rect.w - 2.0 * pad).max(1.0), rect.h)
    }

    fn drag(&mut self, id: Id, x: f32, y: f32) {
        match id {
            Id::Scrubber | Id::Volume => {
                let Some(rect) = self.input.rect_of(id) else {
                    return;
                };
                let value = widgets::slider_value(self.slider_track(rect), x);
                if let Some(player) = self.player.as_mut() {
                    if id == Id::Scrubber {
                        player.scrub = Some(f64::from(value) * player.duration());
                    } else {
                        player.set_volume(value);
                    }
                }
            }
            Id::TrimBar => {
                if let Some(seconds) = self.trim_seconds_at(x) && let Some(player) = self.player.as_mut() {
                    player.drag_trim(seconds);
                }
            }
            Id::Scrollbar(sid) => {
                let Some(area) = self.input.scroll_area else {
                    return;
                };
                let track = scroll::track_rect(area, self.scale());
                if let Some(scroll) = self.scroll_mut(sid) {
                    scroll.drag_to(y, track);
                }
            }
            _ => {}
        }
    }

    fn trim_seconds_at(&self, x: f32) -> Option<f64> {
        let bar = self.input.rect_of(Id::TrimBar)?;
        let pad = self.px(4.0);
        let track = Rect::new(bar.x + pad, bar.y, (bar.w - 2.0 * pad).max(1.0), bar.h);
        let duration = self.player.as_ref()?.duration();
        Some(f64::from(widgets::slider_value(track, x)) * duration)
    }

    pub fn right_click(&mut self, x: f32, y: f32) {
        if self.overlay.is_some() {
            self.close_overlay();
            return;
        }
        if let Some(hit) = self.input.hit_at(x, y)
            && let Id::Card(index) = hit.id
        {
            self.open_card_menu(index, x, y);
        }
    }

    pub fn wheel(&mut self, delta: i16) {
        let amount = f32::from(delta) / 120.0 * self.px(WHEEL_STEP);
        if let Some(Overlay::Sources(popover)) = self.overlay.as_mut() {
            popover.scroll.wheel(amount);
            self.invalidate();
            return;
        }
        if self.overlay.is_some() {
            return;
        }
        match (self.page, self.player.is_some()) {
            (Page::Clips, false) => self.clips.scroll.wheel(amount),
            (Page::Settings, _) => self.settings.scroll.wheel(amount),
            _ => return,
        }
        self.invalidate();
    }

    pub fn video_clicked(&mut self) {
        if self.overlay.is_some() {
            return;
        }
        if let Some(player) = self.player.as_mut() {
            player.toggle_play();
            self.invalidate();
        }
    }

    pub fn key_down(&mut self, vk: u32, mods: Mods) -> bool {
        if self.settings.capturing_ptt {
            self.capture_ptt(vk);
            return true;
        }
        if self.settings.capturing {
            self.capture_key(vk, mods);
            return true;
        }
        if mods.alt || mods.win {
            return false;
        }
        if self.overlay.is_some() {
            self.overlay_key(vk, mods);
            return true;
        }
        let handled = match vk {
            VK_TAB => {
                self.move_focus(!mods.shift);
                true
            }
            VK_RETURN | VK_SPACE if self.input.focus_visible && self.input.focus.is_some() => {
                if let Some(focus) = self.input.focus {
                    self.activate(focus);
                }
                true
            }
            _ => self.player_key(vk),
        };
        if handled {
            self.invalidate();
        }
        handled
    }

    fn player_key(&mut self, vk: u32) -> bool {
        let volume_focused = self.input.focus_visible && self.input.focus == Some(Id::Volume);
        let Some(player) = self.player.as_mut() else {
            return false;
        };
        match vk {
            VK_SPACE => player.toggle_play(),
            VK_LEFT if volume_focused => player.set_volume(player.volume() - VOLUME_STEP),
            VK_RIGHT if volume_focused => player.set_volume(player.volume() + VOLUME_STEP),
            VK_LEFT => player.seek_by(-SEEK_STEP),
            VK_RIGHT => player.seek_by(SEEK_STEP),
            VK_ESCAPE if player.trim.is_some() => player.trim = None,
            VK_ESCAPE => self.close_player(),
            _ => return false,
        }
        true
    }

    fn move_focus(&mut self, forward: bool) {
        self.input.focus_visible = true;
        self.input.focus = self.input.focus_step(forward);
    }

    fn capture_key(&mut self, vk: u32, mods: Mods) {
        self.swallow_char = true;
        match keys::capture(vk, mods) {
            Capture::Ignore => return,
            Capture::Cancel => self.end_capture(),
            Capture::Hint(hint) => self.settings.capture_hint = Some(hint),
            Capture::Done(text) => {
                self.end_capture();
                let next = apply_shortcut(&self.config, &text);
                self.change_config(next, None);
            }
        }
        self.invalidate();
    }

    pub fn capture_ptt(&mut self, vk: u32) {
        self.swallow_char = true;
        if vk == VK_ESCAPE {
            self.end_capture();
        } else if let Some(name) = crate::ptt_key::name(vk) {
            self.end_capture();
            let next = apply_ptt_key(&self.config, &name);
            self.change_config(next, None);
        }
        self.invalidate();
    }

    pub fn end_capture(&mut self) {
        self.settings.capturing_ptt = false;
        self.settings.capturing = false;
        self.settings.capture_hint = None;
    }

    fn overlay_key(&mut self, vk: u32, mods: Mods) {
        match vk {
            VK_ESCAPE => self.close_overlay(),
            VK_TAB => self.move_focus(!mods.shift),
            VK_UP | VK_DOWN => self.move_highlight(vk == VK_DOWN),
            VK_RETURN | VK_SPACE => self.overlay_enter(),
            _ => {}
        }
        self.invalidate();
    }

    fn move_highlight(&mut self, down: bool) {
        if let Some(Overlay::Menu(menu)) = self.overlay.as_mut() {
            let count = menu.items.len();
            if count == 0 {
                return;
            }
            menu.highlight = Some(match (menu.highlight, down) {
                (None, true) => 0,
                (None, false) => count - 1,
                (Some(i), true) => (i + 1) % count,
                (Some(i), false) => (i + count - 1) % count,
            });
        }
    }

    fn overlay_enter(&mut self) {
        let focused = self.input.focus.filter(|_| self.input.focus_visible);
        match (&self.overlay, focused) {
            (Some(Overlay::Menu(menu)), _) => {
                if let Some(index) = menu.highlight {
                    self.run_menu(index);
                }
            }
            (Some(Overlay::Dialog(_)), Some(Id::DialogCancel)) => self.close_overlay(),
            (Some(Overlay::Dialog(_)), _) => self.activate(Id::DialogConfirm),
            (Some(Overlay::Sources(_)), Some(id)) => self.activate(id),
            (Some(Overlay::Sources(_)), None) => {}
            (None, _) => {}
        }
    }
}
