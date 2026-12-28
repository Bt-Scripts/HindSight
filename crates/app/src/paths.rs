use anyhow::{Context, Result};
use hindsight_core::APP_NAME;
use std::path::PathBuf;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    FOLDERID_LocalAppData, FOLDERID_RoamingAppData, FOLDERID_Videos, KF_FLAG_CREATE,
    SHGetKnownFolderPath,
};
use windows::core::GUID;

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub config_dir: PathBuf,
    pub config_file: PathBuf,
    pub connection_file: PathBuf,
    pub links_file: PathBuf,
    pub logs_dir: PathBuf,
    pub buffer_dir: PathBuf,
    pub thumbs_dir: PathBuf,
    pub levels_dir: PathBuf,
    pub share_dir: PathBuf,
    pub default_clips_dir: PathBuf,
}

impl AppPaths {
    pub fn resolve() -> Result<Self> {
        let config_dir = known_folder(&FOLDERID_RoamingAppData)?.join(APP_NAME);
        let local_dir = known_folder(&FOLDERID_LocalAppData)?.join(APP_NAME);
        let videos = known_folder(&FOLDERID_Videos)?;
        Ok(Self {
            config_file: config_dir.join("config.toml"),
            connection_file: config_dir.join("connection.json"),
            links_file: config_dir.join("links.json"),
            config_dir,
            logs_dir: local_dir.join("logs"),
            buffer_dir: local_dir.join("buffer"),
            thumbs_dir: local_dir.join("thumbs"),
            levels_dir: local_dir.join("levels"),
            share_dir: local_dir.join("share"),
            default_clips_dir: videos.join(APP_NAME),
        })
    }

    pub fn ensure(&self) -> Result<()> {
        for dir in [&self.config_dir, &self.logs_dir, &self.buffer_dir] {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        Ok(())
    }

    pub fn clips_dir(&self, configured: &str) -> PathBuf {
        let trimmed = configured.trim();
        if trimmed.is_empty() {
            self.default_clips_dir.clone()
        } else {
            PathBuf::from(trimmed)
        }
    }
}

fn known_folder(id: &GUID) -> Result<PathBuf> {
    unsafe {
        let raw = SHGetKnownFolderPath(id, KF_FLAG_CREATE, None).context("locating a known folder")?;
        let text = raw.to_string();
        CoTaskMemFree(Some(raw.0 as *const _));
        Ok(PathBuf::from(text.context("known folder path is not valid UTF-16")?))
    }
}
