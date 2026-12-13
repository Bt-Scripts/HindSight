use std::fs::OpenOptions;
use std::io;
use std::path::{Path, PathBuf};

use windows::Win32::System::SystemInformation::GetLocalTime;

use crate::APP_NAME;

const MAX_NAME_ATTEMPTS: u32 = 1_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalTime {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
}

pub fn local_now() -> LocalTime {
    let now = unsafe { GetLocalTime() };
    LocalTime {
        year: now.wYear,
        month: now.wMonth,
        day: now.wDay,
        hour: now.wHour,
        minute: now.wMinute,
        second: now.wSecond,
    }
}

pub fn duration_label(seconds: u32) -> String {
    if seconds >= 60 && seconds.is_multiple_of(60) {
        format!("{}m", seconds / 60)
    } else {
        format!("{seconds}s")
    }
}

pub fn clip_stem(time: LocalTime, seconds: u32) -> String {
    format!(
        "{APP_NAME} {:04}-{:02}-{:02} {:02}-{:02}-{:02} ({})",
        time.year,
        time.month,
        time.day,
        time.hour,
        time.minute,
        time.second,
        duration_label(seconds)
    )
}

pub fn candidate_name(stem: &str, attempt: u32) -> String {
    if attempt <= 1 {
        format!("{stem}.mp4")
    } else {
        format!("{stem} {attempt}.mp4")
    }
}

pub fn reserve_clip_path(dir: &Path, stem: &str) -> io::Result<PathBuf> {
    for attempt in 1..=MAX_NAME_ATTEMPTS {
        let path = dir.join(candidate_name(stem, attempt));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(_) => return Ok(path),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!("no free clip name for {stem}"),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::test_support::TempDir;

    const TIME: LocalTime = LocalTime {
        year: 2026,
        month: 1,
        day: 2,
        hour: 3,
        minute: 4,
        second: 5,
    };

    #[test]
    fn labels_use_minutes_only_for_whole_minutes() {
        assert_eq!(duration_label(30), "30s");
        assert_eq!(duration_label(90), "90s");
        assert_eq!(duration_label(120), "2m");
        assert_eq!(duration_label(900), "15m");
        assert_eq!(duration_label(0), "0s");
    }

    #[test]
    fn stem_is_zero_padded_local_time() {
        assert_eq!(clip_stem(TIME, 30), "Hindsight 2026-01-02 03-04-05 (30s)");
        assert_eq!(clip_stem(TIME, 300), "Hindsight 2026-01-02 03-04-05 (5m)");
    }

    #[test]
    fn collisions_append_a_counter() {
        assert_eq!(candidate_name("a", 1), "a.mp4");
        assert_eq!(candidate_name("a", 2), "a 2.mp4");
        assert_eq!(candidate_name("a", 10), "a 10.mp4");
    }

    #[test]
    fn reservation_skips_taken_names() {
        let dir = TempDir::new();
        let first = reserve_clip_path(dir.path(), "clip").unwrap();
        let second = reserve_clip_path(dir.path(), "clip").unwrap();
        let third = reserve_clip_path(dir.path(), "clip").unwrap();
        let names: Vec<String> = [first, second, third]
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["clip.mp4", "clip 2.mp4", "clip 3.mp4"]);
    }

    #[test]
    fn reservation_in_missing_dir_fails() {
        let dir = TempDir::new();
        assert!(reserve_clip_path(&dir.path().join("missing"), "clip").is_err());
    }

    #[test]
    fn local_now_is_plausible() {
        let now = local_now();
        assert!(now.year >= 2024 && (1..=12).contains(&now.month));
    }
}
