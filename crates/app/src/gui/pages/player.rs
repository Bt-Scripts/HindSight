use crate::gui::format::{self, Today};
use crate::gui::geom::Rect;
use crate::gui::gfx::{Align, Icon, TextStyle};
use crate::gui::model::{ClipItem, VideoSurface};
use crate::gui::tokens::{ACCENT, BLACK, PAGE_PAD_X, PAGE_PAD_Y, RADIUS_CARD, TEXT, TEXT_MUTED};
use crate::gui::ui::{Frame, Id};
use crate::gui::widgets::{self, Button, Kind};

const TOP_H: f32 = 40.0;
const STACK_GAP: f32 = 16.0;
const CONTROLS_H: f32 = 44.0;
const VOLUME_W: f32 = 100.0;
const TIME_MIN_W: f32 = 104.0;

pub struct Player {
    pub clip: ClipItem,
    pub video: Option<Box<dyn VideoSurface>>,
    pub error: Option<String>,
    pub bounds: Option<(i32, i32, i32, i32)>,
    pub scrub: Option<f64>,
    pub muted_volume: Option<f32>,
}

impl Player {
    pub fn new(clip: ClipItem, opened: anyhow::Result<Box<dyn VideoSurface>>) -> Self {
        let (video, error) = match opened {
            Ok(mut video) => {
                video.play();
                (Some(video), None)
            }
            Err(e) => {
                tracing::warn!("opening {}: {e:#}", clip.path.display());
                (None, Some(format!("This clip could not be played. {e}")))
            }
        };
        Self { clip, video, error, bounds: None, scrub: None, muted_volume: None }
    }

    pub fn duration(&self) -> f64 {
        let from_video = self.video.as_ref().map(|v| v.duration()).filter(|d| d.is_finite() && *d > 0.0);
        from_video.unwrap_or(self.clip.duration_ms as f64 / 1000.0)
    }

    pub fn position(&self) -> f64 {
        self.scrub.unwrap_or_else(|| self.video.as_ref().map_or(0.0, |v| v.position()))
    }

    pub fn is_playing(&self) -> bool {
        self.video.as_ref().is_some_and(|v| v.is_playing())
    }

    pub fn toggle_play(&mut self) {
        let duration = self.duration();
        if let Some(video) = self.video.as_mut() {
            if video.is_playing() {
                video.pause();
            } else {
                if video.position() >= duration - 0.05 {
                    video.seek(0.0);
                }
                video.play();
            }
        }
    }

    pub fn seek_by(&mut self, delta: f64) {
        let target = (self.position() + delta).clamp(0.0, self.duration());
        self.seek_to(target);
    }

    pub fn seek_to(&mut self, seconds: f64) {
        let target = seconds.clamp(0.0, self.duration());
        if let Some(video) = self.video.as_mut() {
            video.seek(target);
        }
    }

    pub fn volume(&self) -> f32 {
        self.video.as_ref().map_or(0.0, |v| v.volume())
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.muted_volume = None;
        if let Some(video) = self.video.as_mut() {
            video.set_volume(volume.clamp(0.0, 1.0));
        }
    }

    pub fn toggle_mute(&mut self) {
        let Some(video) = self.video.as_mut() else {
            return;
        };
        match self.muted_volume.take() {
            Some(previous) => video.set_volume(previous),
            None if video.volume() > 0.0 => {
                self.muted_volume = Some(video.volume());
                video.set_volume(0.0);
            }
            None => video.set_volume(1.0),
        }
    }

    pub fn place_video(&mut self, rect: Option<Rect>) {
        let bounds = rect.map_or((0, 0, 0, 0), |r| (r.x as i32, r.y as i32, r.w as i32, r.h as i32));
        if self.bounds == Some(bounds) {
            return;
        }
        self.bounds = Some(bounds);
        if let Some(video) = self.video.as_mut() {
            video.set_bounds(bounds.0, bounds.1, bounds.2, bounds.3);
        }
    }
}

pub struct PlayerLayout {
    pub top: Rect,
    pub video: Rect,
    pub controls: Rect,
}

pub fn layout(f: &Frame, r: Rect) -> PlayerLayout {
    let pad_x = f.px(PAGE_PAD_X);
    let top = Rect::new(r.x + pad_x, r.y + f.px(PAGE_PAD_Y), r.w - 2.0 * pad_x, f.px(TOP_H));
    let stage_y = top.bottom() + f.px(STACK_GAP);
    let stage_h = r.bottom() - f.px(24.0) - stage_y;
    let reserve = f.px(STACK_GAP + CONTROLS_H);
    let w = top.w.min((stage_h - reserve).max(0.0) * 16.0 / 9.0).floor();
    let h = (w * 9.0 / 16.0).round();
    let video = Rect::new((top.center_x() - w / 2.0).round(), stage_y, w, h);
    let controls = Rect::new(video.x, video.bottom() + f.px(STACK_GAP), w, f.px(CONTROLS_H));
    PlayerLayout { top, video, controls }
}

pub fn draw(f: &mut Frame, player: &mut Player, r: Rect, today: Option<Today>, hide_video: bool) {
    let parts = layout(f, r);
    draw_top(f, player, parts.top, today);
    let radius = f.px(RADIUS_CARD);
    f.c.fill_round(parts.video, radius, BLACK);
    f.hit_passive(Id::Video, parts.video);
    player.place_video(if hide_video { None } else { Some(parts.video) });
    if let Some(error) = &player.error {
        f.c.text(error, TextStyle::Body, TEXT_MUTED, parts.video.inset(f.px(24.0), 0.0), Align::Center);
    }
    draw_controls(f, player, parts.controls);
}

fn draw_top(f: &mut Frame, player: &Player, r: Rect, today: Option<Today>) {
    let back = Button::new("Clips", Kind::Ghost).icon(Icon::Back);
    let back_w = widgets::button_width(f, &back);
    let back_r = Rect::new(r.x - f.px(6.0), (r.center_y() - f.px(16.0)).round(), back_w, f.px(32.0));
    widgets::button(f, Id::Back, back_r, &back);
    let actions = [
        (Id::Reveal, Button::new("Show in folder", Kind::Ghost).icon(Icon::Folder)),
        (Id::CopyFile, Button::new("Copy file", Kind::Ghost).icon(Icon::Copy)),
        (Id::Delete, Button::new("Delete", Kind::Danger).icon(Icon::Trash)),
    ];
    let mut x = r.right();
    let mut placed = Vec::with_capacity(actions.len());
    for (id, button) in actions.iter().rev() {
        let w = widgets::button_width(f, button);
        x -= w;
        placed.push((*id, *button, Rect::new(x, back_r.y, w, back_r.h)));
        x -= f.px(4.0);
    }
    for (id, button, rect) in placed.iter().rev() {
        widgets::button(f, *id, *rect, button);
    }
    let title_x = back_r.right() + f.px(12.0);
    let title_w = (x - f.px(12.0) - title_x).max(0.0);
    let title_r = Rect::new(title_x, r.y, title_w, f.px(20.0));
    f.c.text(&player.clip.title, TextStyle::Heading, TEXT, title_r, Align::Left);
    let duration = format::clock(player.clip.duration_ms / 1000);
    let meta = format!("{} \u{00B7} {duration}", format::card_meta(player.clip.created, player.clip.bytes, today));
    let meta_r = Rect::new(title_x, r.y + f.px(22.0), title_w, f.px(16.0));
    f.c.text(&meta, TextStyle::Small, TEXT_MUTED, meta_r, Align::Left);
}

fn draw_controls(f: &mut Frame, player: &Player, r: Rect) {
    let gap = f.px(8.0);
    let button = f.px(32.0);
    let cy = r.center_y();
    let play_r = Rect::new(r.x, (cy - button / 2.0).round(), button, button);
    let play_icon = if player.is_playing() { Icon::Pause } else { Icon::Play };
    widgets::icon_button(f, Id::PlayPause, play_r, play_icon, TEXT);
    let position = player.position();
    let duration = player.duration();
    let now = format::clock_f(position);
    let rest = format!(" / {}", format::clock_f(duration));
    let time_x = play_r.right() + gap;
    let now_w = f.c.text_width(&now, TextStyle::Body);
    let rest_w = f.c.text_width(&rest, TextStyle::Body);
    let time_w = (now_w + rest_w).max(f.px(TIME_MIN_W));
    f.c.text(&now, TextStyle::Body, TEXT, Rect::new(time_x, r.y, now_w + 1.0, r.h), Align::Left);
    f.c.text(&rest, TextStyle::Body, TEXT_MUTED, Rect::new(time_x + now_w, r.y, rest_w + 1.0, r.h), Align::Left);
    let volume_r = Rect::new(r.right() - f.px(VOLUME_W), (cy - f.px(10.0)).round(), f.px(VOLUME_W), f.px(20.0));
    widgets::slider(f, Id::Volume, volume_r, player.volume(), TEXT_MUTED);
    let mute_r = Rect::new(volume_r.x - gap - button, play_r.y, button, button);
    let mute_icon = if player.volume() <= 0.0 { Icon::Muted } else { Icon::Volume };
    widgets::icon_button(f, Id::Mute, mute_r, mute_icon, TEXT_MUTED);
    let scrub_x = time_x + time_w + gap;
    let scrub_r = Rect::new(scrub_x, volume_r.y, (mute_r.x - gap - scrub_x).max(0.0), volume_r.h);
    let progress = if duration > 0.0 { (position / duration) as f32 } else { 0.0 };
    widgets::slider(f, Id::Scrubber, scrub_r, progress, ACCENT);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::UNIX_EPOCH;

    struct Stub {
        playing: bool,
        position: f64,
        volume: f32,
    }

    impl VideoSurface for Stub {
        fn set_bounds(&mut self, _: i32, _: i32, _: i32, _: i32) {}
        fn play(&mut self) {
            self.playing = true;
        }
        fn pause(&mut self) {
            self.playing = false;
        }
        fn is_playing(&self) -> bool {
            self.playing
        }
        fn seek(&mut self, seconds: f64) {
            self.position = seconds;
        }
        fn position(&self) -> f64 {
            self.position
        }
        fn duration(&self) -> f64 {
            60.0
        }
        fn set_volume(&mut self, volume: f32) {
            self.volume = volume;
        }
        fn volume(&self) -> f32 {
            self.volume
        }
    }

    fn player() -> Player {
        let clip = ClipItem {
            path: PathBuf::from("a.mp4"),
            title: "a".into(),
            created: UNIX_EPOCH,
            bytes: 1,
            duration_ms: 60_000,
        };
        Player::new(clip, Ok(Box::new(Stub { playing: false, position: 0.0, volume: 0.8 })))
    }

    #[test]
    fn opening_autoplays_and_toggle_pauses() {
        let mut p = player();
        assert!(p.is_playing());
        p.toggle_play();
        assert!(!p.is_playing());
    }

    #[test]
    fn seeking_clamps_to_duration() {
        let mut p = player();
        p.seek_by(-5.0);
        assert_eq!(p.position(), 0.0);
        p.seek_by(90.0);
        assert_eq!(p.position(), 60.0);
        p.toggle_play();
        p.toggle_play();
        assert_eq!(p.position(), 0.0);
    }

    #[test]
    fn mute_remembers_volume() {
        let mut p = player();
        p.toggle_mute();
        assert_eq!(p.volume(), 0.0);
        p.toggle_mute();
        assert!((p.volume() - 0.8).abs() < 1e-6);
    }

    #[test]
    fn failed_open_keeps_metadata_duration() {
        let clip = player().clip;
        let p = Player::new(clip, Err(anyhow::anyhow!("boom")));
        assert!(p.error.is_some());
        assert_eq!(p.duration(), 60.0);
        assert!(!p.is_playing());
    }
}
