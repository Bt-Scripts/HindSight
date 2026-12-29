use hindsight_core::library::{FLOOR_DB, LevelMap, Peak, db_of};
use std::sync::Arc;
use std::time::Instant;

use super::lanes::{self, LANE_GAP, lanes_height};
use super::meter::{self, METER_GAP, METER_W, MeterState};
use crate::gui::anim::AnimKey;
use crate::gui::format::{self, Today};
use crate::gui::geom::Rect;
use crate::gui::gfx::{Align, Icon, TextStyle};
use crate::gui::model::{ClipItem, VideoSurface};
use crate::gui::transfer;
use crate::gui::tokens::{
    ACCENT, BLACK, PAGE_PAD_X, PAGE_PAD_Y, RADIUS_CARD, RADIUS_CONTROL, SURFACE, SURFACE_ACTIVE, TEXT, TEXT_MUTED, WHITE,
};
use crate::gui::ui::{Frame, Id};
use crate::gui::widgets::{self, Button, Kind};
use crate::share::ShareStage;

const TOP_H: f32 = 40.0;
const STACK_GAP: f32 = 16.0;
const CONTROLS_H: f32 = 44.0;
const VOLUME_W: f32 = 100.0;
const TIME_MIN_W: f32 = 104.0;
const TRIM_BAR_H: f32 = 36.0;
const TRIM_ROW_H: f32 = 32.0;
const TRIM_GAP: f32 = 10.0;
const HANDLE_W: f32 = 8.0;
pub const MIN_TRIM_SECONDS: f64 = 0.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrimHandle {
    Start,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trim {
    pub start: f64,
    pub end: f64,
    pub grab: Option<TrimHandle>,
}

pub struct Player {
    pub clip: ClipItem,
    pub video: Option<Box<dyn VideoSurface>>,
    pub error: Option<String>,
    pub bounds: Option<(i32, i32, i32, i32)>,
    pub scrub: Option<f64>,
    pub muted_volume: Option<f32>,
    pub trim: Option<Trim>,
    pub upload: Option<ShareStage>,
    pub levels: Option<Arc<LevelMap>>,
    pub meter: MeterState,
    pub meter_from: Option<f64>,
    pub opened_at: Instant,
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
        Self { clip, video, error, bounds: None, scrub: None, muted_volume: None, trim: None, upload: None, levels: None,
            meter: MeterState::default(),
            meter_from: None,
            opened_at: Instant::now(),
        }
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

    pub fn toggle_trim(&mut self) {
        self.trim = match self.trim {
            Some(_) => None,
            None => Some(Trim { start: 0.0, end: self.duration(), grab: None }),
        };
    }

    pub fn grab_trim(&mut self, seconds: f64) {
        let Some(trim) = self.trim.as_mut() else {
            return;
        };
        let nearer_start = (seconds - trim.start).abs() <= (seconds - trim.end).abs();
        trim.grab = Some(if nearer_start { TrimHandle::Start } else { TrimHandle::End });
        if let Some(video) = self.video.as_mut() {
            video.pause();
        }
        self.drag_trim(seconds);
    }

    pub fn drag_trim(&mut self, seconds: f64) {
        let duration = self.duration();
        let Some(trim) = self.trim.as_mut() else {
            return;
        };
        let target = match trim.grab {
            Some(TrimHandle::Start) => {
                trim.start = seconds.clamp(0.0, (trim.end - MIN_TRIM_SECONDS).max(0.0));
                trim.start
            }
            Some(TrimHandle::End) => {
                trim.end = seconds.clamp((trim.start + MIN_TRIM_SECONDS).min(duration), duration);
                trim.end
            }
            None => return,
        };
        self.seek_to(target);
    }

    pub fn release_trim(&mut self) {
        if let Some(trim) = self.trim.as_mut() {
            trim.grab = None;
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
    pub meter: Rect,
    pub controls: Rect,
}

pub fn layout(f: &Frame, r: Rect, trimming: bool, lanes: usize) -> PlayerLayout {
    let pad_x = f.px(PAGE_PAD_X);
    let top = Rect::new(r.x + pad_x, r.y + f.px(PAGE_PAD_Y), r.w - 2.0 * pad_x, f.px(TOP_H));
    let stage_y = top.bottom() + f.px(STACK_GAP);
    let stage_h = r.bottom() - f.px(24.0) - stage_y;
    let trim_reserve = if trimming { STACK_GAP + TRIM_BAR_H + TRIM_GAP + lanes_height(lanes) + TRIM_ROW_H } else { 0.0 };
    let reserve = f.px(STACK_GAP + CONTROLS_H + trim_reserve);
    let (video, meter) = fit(top, stage_y, stage_h - reserve, f.px(METER_W), f.px(METER_GAP));
    let controls = Rect::new(video.x, video.bottom() + f.px(STACK_GAP), video.w, f.px(CONTROLS_H));
    PlayerLayout { top, video, meter, controls }
}

fn fit(top: Rect, stage_y: f32, avail_h: f32, meter_w: f32, gap: f32) -> (Rect, Rect) {
    let w = (top.w - meter_w - gap).min(avail_h.max(0.0) * 16.0 / 9.0).floor().max(0.0);
    let h = (w * 9.0 / 16.0).round();
    let x = (top.center_x() - (w + gap + meter_w) / 2.0).round();
    let video = Rect::new(x, stage_y, w, h);
    (video, Rect::new(video.right() + gap, stage_y, meter_w, h))
}

const METER_CATCH_UP_SECS: f64 = 0.25;

fn meter_level(map: &LevelMap, previous: Option<f64>, position: f64) -> Peak {
    match previous {
        Some(prev) if position > prev && position - prev <= METER_CATCH_UP_SECS => map.combined_between(prev, position),
        _ => map.combined_at(position),
    }
}

fn draw_meter(f: &mut Frame, player: &mut Player, r: Rect) {
    let position = player.position();
    let previous = player.meter_from.replace(position);
    let level = player.levels.as_ref().map_or([FLOOR_DB; 2], |map| {
        let peak = meter_level(map, previous, position);
        [db_of(peak[0]), db_of(peak[1])]
    });
    let hold = player.meter.update(level, player.opened_at.elapsed().as_secs_f64());
    let alpha = f.anim.toggle(AnimKey::Levels, player.levels.is_some());
    meter::draw(f, r, level, hold, alpha);
}

pub fn draw(f: &mut Frame, player: &mut Player, r: Rect, today: Option<Today>, hide_video: bool, busy: bool) {
    let lane_count = player.levels.as_ref().map_or(0, |map| map.tracks.len());
    let parts = layout(f, r, player.trim.is_some(), lane_count);
    draw_top(f, player, parts.top, today);
    let radius = f.px(RADIUS_CARD);
    f.c.fill_round(parts.video, radius, BLACK);
    f.hit_passive(Id::Video, parts.video);
    player.place_video(if hide_video { None } else { Some(parts.video) });
    if let Some(error) = &player.error {
        f.c.text(error, TextStyle::Body, TEXT_MUTED, parts.video.inset(f.px(24.0), 0.0), Align::Center);
    } else if busy && player.video.is_none() {
        f.c.text("Trimming\u{2026}", TextStyle::Body, TEXT_MUTED, parts.video, Align::Center);
    }
    draw_meter(f, player, parts.meter);
    draw_controls(f, player, parts.controls);
    if let Some(trim) = player.trim {
        let bar = Rect::new(parts.controls.x, parts.controls.bottom() + f.px(STACK_GAP), parts.controls.w, f.px(TRIM_BAR_H));
        draw_trim_bar(f, player, trim, bar);
        let lanes_top = bar.bottom() + f.px(TRIM_GAP);
        if let Some(map) = player.levels.clone().filter(|map| !map.tracks.is_empty()) {
            let track = trim_track(f, bar);
            let span = Rect::new(track.x, lanes_top, track.w, f.px(lanes_height(lane_count) - LANE_GAP));
            let alpha = f.anim.toggle(AnimKey::Levels, true);
            lanes::draw(f, span, &map, player.duration(), trim, player.position(), alpha);
        }
        let row_y = lanes_top + f.px(lanes_height(lane_count));
        let row = Rect::new(bar.x, row_y, bar.w, f.px(TRIM_ROW_H));
        draw_trim_row(f, trim, row, busy);
    }
}

fn trim_track(f: &Frame, bar: Rect) -> Rect {
    let pad = f.px(HANDLE_W / 2.0);
    Rect::new(bar.x + pad, bar.y, (bar.w - 2.0 * pad).max(1.0), bar.h)
}

fn draw_trim_bar(f: &mut Frame, player: &Player, trim: Trim, bar: Rect) {
    f.hit(Id::TrimBar, bar);
    let radius = f.px(RADIUS_CONTROL);
    f.c.fill_round(bar, radius, SURFACE);
    let track = trim_track(f, bar);
    let duration = player.duration().max(f64::EPSILON);
    let x_of = |seconds: f64| track.x + (track.w * (seconds / duration).clamp(0.0, 1.0) as f32).round();
    let (x0, x1) = (x_of(trim.start), x_of(trim.end));
    f.c.fill(Rect::new(x0, bar.y, (x1 - x0).max(0.0), bar.h), SURFACE_ACTIVE);
    let edge = f.px(2.0);
    f.c.fill(Rect::new(x0, bar.y, (x1 - x0).max(0.0), edge), ACCENT);
    f.c.fill(Rect::new(x0, bar.bottom() - edge, (x1 - x0).max(0.0), edge), ACCENT);
    let handle_w = f.px(HANDLE_W);
    for x in [x0, x1] {
        f.c.fill_round(Rect::new(x - handle_w / 2.0, bar.y, handle_w, bar.h), f.px(3.0), ACCENT);
    }
    let head = x_of(player.position());
    f.c.fill(Rect::new(head - edge / 2.0, bar.y, edge, bar.h), WHITE);
}

fn draw_trim_row(f: &mut Frame, trim: Trim, r: Rect, busy: bool) {
    let summary = format!(
        "{} \u{2013} {}  \u{00B7}  {:.1}s",
        format::clock_tenths(trim.start),
        format::clock_tenths(trim.end),
        (trim.end - trim.start).max(0.0)
    );
    let buttons = [
        (Id::TrimReplace, Button::new("Replace original", Kind::Primary).enabled(!busy)),
        (Id::TrimSaveNew, Button::new("Save as new clip", Kind::Secondary).enabled(!busy)),
        (Id::TrimCancel, Button::new("Cancel", Kind::Ghost).enabled(!busy)),
    ];
    let mut x = r.right();
    for (id, button) in &buttons {
        let w = widgets::button_width(f, button);
        x -= w;
        widgets::button(f, *id, Rect::new(x, r.y, w, r.h), button);
        x -= f.px(8.0);
    }
    let label = if busy { "Trimming\u{2026}".to_string() } else { summary };
    f.c.text(&label, TextStyle::Body, TEXT_MUTED, Rect::new(r.x, r.y, (x - r.x).max(0.0), r.h), Align::Left);
}

fn draw_top(f: &mut Frame, player: &Player, r: Rect, today: Option<Today>) {
    let back = Button::new("Clips", Kind::Ghost).icon(Icon::Back);
    let back_w = widgets::button_width(f, &back);
    let back_r = Rect::new(r.x - f.px(6.0), (r.center_y() - f.px(16.0)).round(), back_w, f.px(32.0));
    widgets::button(f, Id::Back, back_r, &back);
    let share_label = player.upload.map_or_else(|| "Copy link".to_string(), transfer::button_label);
    let actions = [
        (Id::Trim, Button::new(if player.trim.is_some() { "Stop trimming" } else { "Trim" }, Kind::Ghost)),
        (Id::ShareLink, Button::new(&share_label, Kind::Ghost).icon(Icon::External)),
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
            upload: None,
        };
        Player::new(clip, Ok(Box::new(Stub { playing: false, position: 0.0, volume: 0.8 })))
    }

    #[test]
    fn meter_sits_right_of_the_video_inside_the_page() {
        let top = Rect::new(0.0, 0.0, 1000.0, 40.0);
        let (video, meter) = fit(top, 60.0, 400.0, 30.0, 12.0);
        assert_eq!(meter.x, video.right() + 12.0);
        assert!(meter.right() <= top.right());
        assert_eq!(meter.h, video.h);
        assert_eq!(meter.y, video.y);
        assert!((video.x - top.x - (top.right() - meter.right())).abs() <= 1.0);
        let (narrow, narrow_meter) = fit(Rect::new(0.0, 0.0, 300.0, 40.0), 60.0, 900.0, 30.0, 12.0);
        assert!(narrow_meter.right() <= 300.0);
        assert_eq!(narrow.w, 258.0);
    }

    #[test]
    fn the_meter_catches_a_peak_between_two_frames() {
        let map = LevelMap {
            slot_ms: 20,
            tracks: vec![hindsight_core::library::TrackLevels { name: "Desktop Audio".into(), peaks: vec![[0, 0], [0, 0], [200, 200], [0, 0], [0, 0]] }],
        };
        assert_eq!(meter_level(&map, Some(0.033), 0.066), [200, 200]);
        assert_eq!(meter_level(&map, None, 0.066), [0, 0]);
        assert_eq!(meter_level(&map, Some(5.0), 0.066), [0, 0]);
        assert_eq!(meter_level(&map, Some(0.0), 3.0), [0, 0]);
    }

    #[test]
    fn a_new_player_has_no_levels_yet() {
        let p = player();
        assert!(p.levels.is_none());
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
    fn trim_handles_keep_a_minimum_gap_and_stay_in_range() {
        let mut p = player();
        p.toggle_trim();
        p.grab_trim(1.0);
        p.drag_trim(-3.0);
        assert_eq!(p.trim.unwrap().start, 0.0);
        p.drag_trim(70.0);
        assert_eq!(p.trim.unwrap().start, 60.0 - MIN_TRIM_SECONDS);
        p.release_trim();
        p.grab_trim(59.9);
        p.drag_trim(10.0);
        assert_eq!(p.trim.unwrap().end, 60.0);
        p.drag_trim(90.0);
        assert_eq!(p.trim.unwrap().end, 60.0);
        p.release_trim();
        p.drag_trim(5.0);
        assert_eq!(p.trim.unwrap().end, 60.0);
        p.toggle_trim();
        assert!(p.trim.is_none());
    }

    #[test]
    fn grabbing_picks_the_nearer_handle_and_pauses() {
        let mut p = player();
        p.toggle_trim();
        p.grab_trim(45.0);
        assert_eq!(p.trim.unwrap().grab, Some(TrimHandle::End));
        assert_eq!(p.trim.unwrap().end, 45.0);
        assert_eq!(p.position(), 45.0);
        assert!(!p.is_playing());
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
