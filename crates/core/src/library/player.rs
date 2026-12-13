use std::path::Path;

use crossbeam_channel::{Receiver, Sender, unbounded};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Media::MediaFoundation::{
    CLSID_MFMediaEngineClassFactory, IMFMediaEngineClassFactory, IMFMediaEngineEx,
    IMFMediaEngineNotify, IMFMediaEngineNotify_Impl, MF_MEDIA_ENGINE_CALLBACK,
    MF_MEDIA_ENGINE_EVENT, MF_MEDIA_ENGINE_EVENT_ENDED, MF_MEDIA_ENGINE_EVENT_ERROR,
    MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA, MF_MEDIA_ENGINE_EVENT_PAUSE,
    MF_MEDIA_ENGINE_EVENT_PLAYING, MF_MEDIA_ENGINE_PLAYBACK_HWND, MFARGB, MFCreateAttributes,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::core::{BSTR, Interface, implement};

use super::error::{LibraryError, LibraryResult, WinContext};
use super::player_window::{Bounds, VideoWindow};
use super::win::ComScope;
use crate::audio::MfRuntime;

const BLACK: MFARGB = MFARGB {
    rgbBlue: 0,
    rgbGreen: 0,
    rgbRed: 0,
    rgbAlpha: 255,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayerEvent {
    Loaded,
    Playing,
    Paused,
    Ended,
    Error(i32),
}

pub fn map_engine_event(event: u32, param1: usize, param2: u32) -> Option<PlayerEvent> {
    let event = MF_MEDIA_ENGINE_EVENT(event as i32);
    match event {
        MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA => Some(PlayerEvent::Loaded),
        MF_MEDIA_ENGINE_EVENT_PLAYING => Some(PlayerEvent::Playing),
        MF_MEDIA_ENGINE_EVENT_PAUSE => Some(PlayerEvent::Paused),
        MF_MEDIA_ENGINE_EVENT_ENDED => Some(PlayerEvent::Ended),
        MF_MEDIA_ENGINE_EVENT_ERROR => {
            let code = if param2 != 0 {
                param2 as i32
            } else {
                param1 as i32
            };
            Some(PlayerEvent::Error(code))
        }
        _ => None,
    }
}

#[implement(IMFMediaEngineNotify)]
struct EngineNotify {
    sender: Sender<PlayerEvent>,
}

impl IMFMediaEngineNotify_Impl for EngineNotify_Impl {
    fn EventNotify(&self, event: u32, param1: usize, param2: u32) -> windows::core::Result<()> {
        if let Some(mapped) = map_engine_event(event, param1, param2) {
            let _ = self.sender.send(mapped);
        }
        Ok(())
    }
}

pub struct Player {
    engine: IMFMediaEngineEx,
    window: VideoWindow,
    events: Receiver<PlayerEvent>,
    _runtime: MfRuntime,
    _com: ComScope,
}

impl Player {
    pub fn open(parent: HWND, path: &Path) -> LibraryResult<Player> {
        if !path.is_file() {
            return Err(LibraryError::BadPath(path.to_path_buf()));
        }
        let com = ComScope::single_threaded()?;
        let runtime = MfRuntime::acquire()?;
        let window = VideoWindow::create(parent)?;
        let (sender, events) = unbounded();
        let engine = create_engine(window.hwnd(), sender)?;
        let player = Player {
            engine,
            window,
            events,
            _runtime: runtime,
            _com: com,
        };
        let url = BSTR::from(path.to_string_lossy().as_ref());
        unsafe { player.engine.SetSource(&url) }.ctx("IMFMediaEngine::SetSource")?;
        player.fit_video();
        Ok(player)
    }

    pub fn hwnd(&self) -> HWND {
        self.window.hwnd()
    }

    pub fn events(&self) -> Receiver<PlayerEvent> {
        self.events.clone()
    }

    pub fn set_bounds(&self, x: i32, y: i32, width: i32, height: i32) -> LibraryResult<()> {
        self.window.move_to(Bounds {
            x,
            y,
            width,
            height,
        })?;
        self.fit_video();
        Ok(())
    }

    pub fn play(&self) -> LibraryResult<()> {
        unsafe { self.engine.Play() }.ctx("IMFMediaEngine::Play")
    }

    pub fn pause(&self) -> LibraryResult<()> {
        unsafe { self.engine.Pause() }.ctx("IMFMediaEngine::Pause")
    }

    pub fn is_playing(&self) -> bool {
        unsafe { !self.engine.IsPaused().as_bool() && !self.engine.IsEnded().as_bool() }
    }

    pub fn ended(&self) -> bool {
        unsafe { self.engine.IsEnded() }.as_bool()
    }

    pub fn seek(&self, seconds: f64) -> LibraryResult<()> {
        let duration = self.duration();
        let mut target = if seconds.is_finite() {
            seconds.max(0.0)
        } else {
            0.0
        };
        if duration > 0.0 {
            target = target.min(duration);
        }
        unsafe { self.engine.SetCurrentTime(target) }.ctx("IMFMediaEngine::SetCurrentTime")
    }

    pub fn position(&self) -> f64 {
        finite_or_zero(unsafe { self.engine.GetCurrentTime() })
    }

    pub fn duration(&self) -> f64 {
        finite_or_zero(unsafe { self.engine.GetDuration() })
    }

    pub fn set_volume(&self, volume: f64) -> LibraryResult<()> {
        let level = if volume.is_finite() {
            volume.clamp(0.0, 1.0)
        } else {
            1.0
        };
        unsafe { self.engine.SetVolume(level) }.ctx("IMFMediaEngine::SetVolume")
    }

    pub fn volume(&self) -> f64 {
        finite_or_zero(unsafe { self.engine.GetVolume() })
    }

    pub fn native_size(&self) -> Option<(u32, u32)> {
        let (mut width, mut height) = (0u32, 0u32);
        unsafe {
            self.engine
                .GetNativeVideoSize(Some(&mut width), Some(&mut height))
        }
        .ok()?;
        (width > 0 && height > 0).then_some((width, height))
    }

    pub fn fit_video(&self) {
        let (width, height) = self.window.size();
        if width <= 0 || height <= 0 {
            return;
        }
        let dest = RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        };
        let _ = unsafe {
            self.engine
                .UpdateVideoStream(None, Some(&dest), Some(&BLACK))
        };
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = unsafe { self.engine.Shutdown() };
    }
}

fn finite_or_zero(value: f64) -> f64 {
    if value.is_finite() { value } else { 0.0 }
}

fn create_engine(hwnd: HWND, sender: Sender<PlayerEvent>) -> LibraryResult<IMFMediaEngineEx> {
    let factory: IMFMediaEngineClassFactory =
        unsafe { CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER) }
            .ctx("CoCreateInstance(MFMediaEngineClassFactory)")?;
    let notify: IMFMediaEngineNotify = EngineNotify { sender }.into();
    let mut attributes = None;
    unsafe { MFCreateAttributes(&mut attributes, 2) }.ctx("MFCreateAttributes")?;
    let attributes = attributes.ok_or(LibraryError::Aborted)?;
    unsafe {
        attributes
            .SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &notify)
            .ctx("set engine callback")?;
        attributes
            .SetUINT64(&MF_MEDIA_ENGINE_PLAYBACK_HWND, hwnd.0 as usize as u64)
            .ctx("set playback window")?;
        let engine = factory
            .CreateInstance(0, &attributes)
            .ctx("IMFMediaEngineClassFactory::CreateInstance")?;
        engine.cast().ctx("query IMFMediaEngineEx")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_events_map_to_player_events() {
        let code = |e: MF_MEDIA_ENGINE_EVENT| e.0 as u32;
        assert_eq!(
            map_engine_event(code(MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA), 0, 0),
            Some(PlayerEvent::Loaded)
        );
        assert_eq!(
            map_engine_event(code(MF_MEDIA_ENGINE_EVENT_PLAYING), 0, 0),
            Some(PlayerEvent::Playing)
        );
        assert_eq!(
            map_engine_event(code(MF_MEDIA_ENGINE_EVENT_PAUSE), 0, 0),
            Some(PlayerEvent::Paused)
        );
        assert_eq!(
            map_engine_event(code(MF_MEDIA_ENGINE_EVENT_ENDED), 0, 0),
            Some(PlayerEvent::Ended)
        );
        assert_eq!(map_engine_event(18, 0, 0), None);
    }

    #[test]
    fn error_events_prefer_the_hresult() {
        let error = MF_MEDIA_ENGINE_EVENT_ERROR.0 as u32;
        assert_eq!(
            map_engine_event(error, 4, 0xC00D_36C4),
            Some(PlayerEvent::Error(0xC00D_36C4u32 as i32))
        );
        assert_eq!(map_engine_event(error, 4, 0), Some(PlayerEvent::Error(4)));
    }

    #[test]
    fn open_rejects_missing_files_and_bad_parents() {
        let missing = Player::open(HWND::default(), Path::new("Z:\\missing.mp4"));
        assert!(matches!(missing, Err(LibraryError::BadPath(_))));
        let exe = std::env::current_exe().unwrap();
        let bad_parent = Player::open(HWND::default(), &exe);
        assert!(matches!(bad_parent, Err(LibraryError::InvalidWindow)));
    }
}
