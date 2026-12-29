use hindsight_core::library::LevelMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;
use windows::Win32::Foundation::HWND;

use crate::config::Config;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Upload {
    pub expires_at: u64,
    pub local: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipItem {
    pub path: PathBuf,
    pub title: String,
    pub created: SystemTime,
    pub bytes: u64,
    pub duration_ms: u64,
    pub upload: Option<Upload>,
}

impl ClipItem {
    pub fn is_remote(&self) -> bool {
        self.upload.is_some_and(|upload| !upload.local)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thumb {
    pub width: u32,
    pub height: u32,
    pub bgra: Arc<[u8]>,
}

pub trait ClipsBackend {
    fn list(&self) -> Vec<ClipItem>;
    fn thumbnail(&self, path: &Path) -> Option<Thumb>;
    fn delete(&self, path: &Path) -> anyhow::Result<()>;
    fn forget_upload(&self, _path: &Path) {}
    fn reveal(&self, path: &Path);
    fn levels(&self, path: &Path) -> Option<Arc<LevelMap>>;
    fn release(&self, _path: &Path) {}
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenChoice {
    pub device: String,
    pub name: String,
    pub detail: String,
    pub primary: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppChoice {
    pub exe: String,
    pub title: String,
    pub detail: String,
    pub icon: Option<Thumb>,
}

pub trait SourcesBackend {
    fn screens(&self) -> Vec<ScreenChoice>;
    fn apps(&self) -> Vec<AppChoice>;
}

pub trait VideoSurface {
    fn set_bounds(&mut self, x: i32, y: i32, width: i32, height: i32);
    fn play(&mut self);
    fn pause(&mut self);
    fn is_playing(&self) -> bool;
    fn seek(&mut self, seconds: f64);
    fn position(&self) -> f64;
    fn duration(&self) -> f64;
    fn set_volume(&mut self, volume: f32);
    fn volume(&self) -> f32;
}

pub trait VideoFactory {
    fn open(&self, parent: HWND, path: &Path) -> anyhow::Result<Box<dyn VideoSurface>>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecorderState {
    Recording,
    Waiting,
    Paused,
    Stopped,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkState {
    Connected,
    Waiting,
    Off,
}

impl LinkState {
    pub fn from_flags(server_running: bool, client_connected: bool) -> Self {
        match (server_running, client_connected) {
            (false, _) => LinkState::Off,
            (true, false) => LinkState::Waiting,
            (true, true) => LinkState::Connected,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusModel {
    pub state: RecorderState,
    pub target: String,
    pub summary: String,
    pub shortcut: String,
    pub stream_deck: LinkState,
    pub autosaved: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiCommand {
    SaveClip,
    TogglePause,
    InstallPlugin,
    CopyToken,
    OpenLogs,
    OpenClipsFolder,
    OpenSettingsFile,
    SettingsChanged(Box<Config>),
    ShareClip(PathBuf),
    CopyClip(PathBuf),
    FetchClip(PathBuf),
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShareOutcome {
    Done(String),
    Failed(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_state_from_flags() {
        assert_eq!(LinkState::from_flags(false, true), LinkState::Off);
        assert_eq!(LinkState::from_flags(true, false), LinkState::Waiting);
        assert_eq!(LinkState::from_flags(true, true), LinkState::Connected);
    }
}
