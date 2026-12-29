use anyhow::Result;
use std::path::PathBuf;
use std::rc::Rc;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, KillTimer, SM_CXSCREEN, SM_CYSCREEN, SetTimer};

use super::anim::{AnimKey, Animator};
use super::format::Today;
use super::geom::Rect;
use super::gfx::{Gfx, Rendered};
use super::model::{ClipsBackend, SourcesBackend, StatusModel, UiCommand, VideoFactory};
use super::overlay::{self, Overlay};
use super::pages::clips::{self, ClipsContext, ClipsPage};
use super::pages::player::{self, Player};
use super::pages::settings::{self, SettingsContext, SettingsPage};
use super::pages::sidebar;
use super::pages::source_model::{self, SourceLists};
use super::tokens::{BG, SIDEBAR_W};
use super::transfer::Transfers;
use super::trim_job::TrimJob;
use super::ui::{Frame, Id, Input, Page};
use crate::config::Config;
use crate::share::now_secs;

pub const ANIM_TIMER: usize = 1;
pub const PLAYBACK_TIMER: usize = 2;
pub const SNACK_TIMER: usize = 3;
pub const NOTE_TIMER: usize = 4;
pub const TRIM_TIMER: usize = 5;
pub const TRIM_POLL_MS: u32 = 100;
const ANIM_INTERVAL_MS: u32 = 15;
const PLAYBACK_INTERVAL_MS: u32 = 33;
pub const SNACK_MS: u32 = 2200;
pub const NOTE_MS: u32 = 4000;

pub struct WindowParams {
    pub clips: Rc<dyn ClipsBackend>,
    pub sources: Rc<dyn SourcesBackend>,
    pub video: Box<dyn VideoFactory>,
    pub config: Config,
    pub default_clips_dir: PathBuf,
    pub status: StatusModel,
    pub on_command: Box<dyn FnMut(UiCommand)>,
}

pub enum Deferred {
    PickFolder(PathBuf),
}

#[derive(Default)]
struct Timers {
    anim: bool,
    playback: bool,
}

pub struct WindowState {
    pub hwnd: HWND,
    pub attached: bool,
    pub closed: bool,
    pub gfx: Gfx,
    pub anim: Animator,
    pub input: Input,
    pub page: Page,
    pub clips: ClipsPage,
    pub player: Option<Player>,
    pub settings: SettingsPage,
    pub overlay: Option<Overlay>,
    pub snack: Option<(String, bool)>,
    pub status: StatusModel,
    pub config: Config,
    pub backend: Rc<dyn ClipsBackend>,
    pub sources: Rc<dyn SourcesBackend>,
    pub source_lists: SourceLists,
    pub quiet: bool,
    pub video: Box<dyn VideoFactory>,
    pub default_clips_dir: PathBuf,
    pub on_command: Box<dyn FnMut(UiCommand)>,
    pub size: (u32, u32),
    pub deferred: Option<Deferred>,
    pub swallow_char: bool,
    pub trim_job: Option<TrimJob>,
    pub transfers: Transfers,
    pub play_when_fetched: Option<PathBuf>,
    timers: Timers,
}

impl WindowState {
    pub fn new(params: WindowParams, scale: f32, quiet: bool) -> Result<Self> {
        let mut clips = ClipsPage::new();
        clips.set_items(params.clips.list());
        let source_lists = SourceLists { screens: params.sources.screens(), apps: params.sources.apps() };
        Ok(Self {
            hwnd: HWND::default(),
            attached: false,
            closed: false,
            gfx: Gfx::new(scale)?,
            anim: Animator::new(),
            input: Input::default(),
            page: Page::Clips,
            clips,
            player: None,
            settings: SettingsPage::default(),
            overlay: None,
            snack: None,
            status: params.status,
            config: params.config,
            backend: params.clips,
            sources: params.sources,
            source_lists,
            quiet,
            video: params.video,
            default_clips_dir: params.default_clips_dir,
            on_command: params.on_command,
            size: (0, 0),
            deferred: None,
            swallow_char: false,
            trim_job: None,
            transfers: Transfers::default(),
            play_when_fetched: None,
            timers: Timers::default(),
        })
    }

    pub fn invalidate(&self) {
        if !self.closed {
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    pub fn emit(&mut self, command: UiCommand) {
        (self.on_command)(command);
    }

    pub fn scale(&self) -> f32 {
        self.gfx.scale()
    }

    pub fn px(&self, logical: f32) -> f32 {
        (logical * self.scale()).round()
    }

    pub fn client(&self) -> Rect {
        Rect::new(0.0, 0.0, self.size.0 as f32, self.size.1 as f32)
    }

    pub fn content(&self) -> Rect {
        let client = self.client();
        let sidebar = self.px(SIDEBAR_W);
        Rect::new(sidebar, 0.0, (client.w - sidebar).max(0.0), client.h)
    }

    pub fn clips_dir(&self) -> PathBuf {
        let configured = self.config.general.clips_dir.trim();
        if configured.is_empty() { self.default_clips_dir.clone() } else { PathBuf::from(configured) }
    }

    pub fn native_size() -> (u32, u32) {
        let w = unsafe { GetSystemMetrics(SM_CXSCREEN) };
        let h = unsafe { GetSystemMetrics(SM_CYSCREEN) };
        (w.max(640) as u32, h.max(480) as u32)
    }

    pub fn paint(&mut self) {
        if self.closed || self.size.0 == 0 || self.size.1 == 0 {
            return;
        }
        self.anim.begin();
        self.input.begin_frame();
        let today = Today::now();
        let client = self.client();
        let content = self.content();
        let sidebar_rect = Rect::new(0.0, 0.0, content.x, client.h);
        let clips_dir = self.clips_dir().display().to_string();
        let version = env!("CARGO_PKG_VERSION");
        let owner = self.overlay.as_ref().and_then(Overlay::owner);
        let hide_video = self.overlay.is_some();
        let busy = self.trim_job.is_some();
        let (width, height) = self.size;
        let source = source_model::current(&self.config.capture, &self.source_lists);
        let transfer = self.transfers.label();
        let Self { hwnd, gfx, anim, input, page, clips, player, settings, overlay, snack, status, config, backend, transfers, .. } = self;
        let rendered = gfx.render(*hwnd, width, height, BG, |c| {
            let mut f = Frame { c, input, anim };
            sidebar::draw(&mut f, sidebar_rect, *page, status);
            match (*page, player.as_mut()) {
                (Page::Clips, Some(p)) => player::draw(&mut f, p, content, today, hide_video, busy),
                (Page::Clips, None) => {
                    let ctx = ClipsContext {
                        backend: backend.as_ref(),
                        transfers,
                        now: now_secs(),
                        today,
                        shortcut: &config.hotkey.keys,
                        clip_seconds: config.hotkey.seconds,
                        sort_open: owner == Some(Id::Sort),
                    };
                    clips::draw(&mut f, clips, content, &ctx);
                }
                (Page::Settings, _) => {
                    let ctx = SettingsContext {
                        config,
                        status,
                        clips_dir: &clips_dir,
                        encoder_open: owner == Some(Id::Encoder),
                        source: &source,
                        source_open: owner == Some(Id::Source),
                        version,
                    };
                    settings::draw(&mut f, settings, content, &ctx);
                }
            }
            draw_snack(&mut f, snack, transfer.as_deref(), content);
            if let Some(active) = overlay.as_mut() {
                overlay::draw(&mut f, active, client);
            }
        });
        match rendered {
            Ok(Rendered::Done) => {}
            Ok(Rendered::Lost) => self.invalidate(),
            Err(e) => tracing::warn!("painting window: {e:#}"),
        }
        if self.input.refresh_hover() {
            self.invalidate();
        }
        self.sync_timers();
    }

    fn sync_timers(&mut self) {
        let animating = self.anim.is_active();
        let playing = self.player.as_ref().is_some_and(Player::is_playing);
        self.timers.anim = self.set_timer(ANIM_TIMER, ANIM_INTERVAL_MS, self.timers.anim, animating);
        self.timers.playback = self.set_timer(PLAYBACK_TIMER, PLAYBACK_INTERVAL_MS, self.timers.playback, playing);
    }

    fn set_timer(&self, id: usize, interval: u32, running: bool, wanted: bool) -> bool {
        match (running, wanted) {
            (false, true) => unsafe { SetTimer(Some(self.hwnd), id, interval, None) != 0 },
            (true, false) => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), id);
                }
                false
            }
            _ => running,
        }
    }

    pub fn one_shot(&self, id: usize, ms: u32) {
        unsafe {
            SetTimer(Some(self.hwnd), id, ms, None);
        }
    }

    pub fn timer(&mut self, id: usize) {
        match id {
            SNACK_TIMER => {
                self.stop_timer(id);
                if let Some((_, visible)) = self.snack.as_mut() {
                    *visible = false;
                }
            }
            NOTE_TIMER => {
                self.stop_timer(id);
                self.settings.note = None;
            }
            TRIM_TIMER => self.poll_trim(),
            _ => {}
        }
        self.invalidate();
    }

    pub fn stop_timer(&self, id: usize) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), id);
        }
    }

    pub fn resized(&mut self, width: u32, height: u32) {
        self.size = (width, height);
        self.gfx.resize(width, height);
        self.invalidate();
    }

    pub fn dpi_changed(&mut self, dpi: u32) {
        let scale = dpi.max(96) as f32 / 96.0;
        if let Err(e) = self.gfx.set_scale(scale) {
            tracing::warn!("rescaling text: {e:#}");
        }
        if let Some(p) = self.player.as_mut() {
            p.bounds = None;
        }
        self.invalidate();
    }

    pub fn destroy(&mut self) {
        if self.closed {
            return;
        }
        self.player = None;
        self.overlay = None;
        self.gfx.release_target();
        self.closed = true;
        self.emit(UiCommand::Closed);
    }
}

fn draw_snack(f: &mut Frame, snack: &mut Option<(String, bool)>, transfer: Option<&str>, area: Rect) {
    let has_message = snack.as_ref().is_some_and(|(_, visible)| *visible);
    if let Some(label) = transfer.filter(|_| !has_message) {
        let alpha = f.anim.toggle(AnimKey::Snack, true);
        overlay::draw_snack(f, label, area, alpha);
        *snack = Some((label.to_string(), false));
        return;
    }
    let Some((text, visible)) = snack.as_ref() else {
        return;
    };
    let alpha = f.anim.toggle(AnimKey::Snack, *visible);
    if alpha <= 0.0 && !visible {
        *snack = None;
        return;
    }
    overlay::draw_snack(f, text, area, alpha);
}
