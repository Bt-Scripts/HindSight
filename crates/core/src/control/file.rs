use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::PROTOCOL_VERSION;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionInfo {
    pub port: u16,
    pub token: String,
    pub protocol: u32,
    pub pid: u32,
}

pub fn write_connection_file(path: &Path, port: u16, token: &str) -> io::Result<()> {
    let info = ConnectionInfo {
        port,
        token: token.to_owned(),
        protocol: PROTOCOL_VERSION,
        pid: std::process::id(),
    };
    let json = serde_json::to_vec(&info).map_err(io::Error::other)?;
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    let temp = temp_path(path);
    fs::write(&temp, json)?;
    fs::rename(&temp, path).inspect_err(|_| {
        let _ = fs::remove_file(&temp);
    })
}

pub fn read_connection_file(path: &Path) -> io::Result<ConnectionInfo> {
    let bytes = fs::read(path)?;
    serde_json::from_slice(&bytes).map_err(io::Error::other)
}

pub fn remove_connection_file(path: &Path) {
    let _ = fs::remove_file(path);
    let _ = fs::remove_file(temp_path(path));
}

fn temp_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".tmp");
    path.with_file_name(name)
}
