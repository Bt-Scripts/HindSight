use std::time::{Duration, SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};

use super::model::Upload;
use crate::notice;

const EPOCH_DIFF_SECS: u64 = 11_644_473_600;
const TICKS_PER_SEC: u64 = 10_000_000;
const WEEKDAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const GB: f64 = 1_000_000_000.0;
const MB: f64 = 1_000_000.0;
const AUDIO_MBPS_ALLOWANCE: f64 = 0.32;
const BUFFER_OVERHEAD: f64 = 1.1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub weekday: u16,
}

impl Stamp {
    fn same_day(&self, other: &Stamp) -> bool {
        self.year == other.year && self.month == other.month && self.day == other.day
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Today {
    pub days: [Stamp; 7],
}

impl Today {
    pub fn now() -> Option<Self> {
        let now = SystemTime::now();
        let mut days = [local_stamp(now)?; 7];
        for (k, slot) in days.iter_mut().enumerate().skip(1) {
            let earlier = now.checked_sub(Duration::from_secs(24 * 3600 * k as u64))?;
            *slot = local_stamp(earlier)?;
        }
        Some(Self { days })
    }
}

pub fn local_stamp(time: SystemTime) -> Option<Stamp> {
    let since = time.duration_since(UNIX_EPOCH).ok()?;
    let ticks = (since.as_secs() + EPOCH_DIFF_SECS) * TICKS_PER_SEC + u64::from(since.subsec_nanos() / 100);
    let file_time = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    unsafe {
        FileTimeToSystemTime(&file_time, &mut utc).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).ok()?;
    }
    Some(Stamp {
        year: local.wYear,
        month: local.wMonth,
        day: local.wDay,
        hour: local.wHour,
        minute: local.wMinute,
        weekday: local.wDayOfWeek,
    })
}

pub fn when(stamp: Stamp, today: Option<Today>) -> String {
    let time = format!("{:02}:{:02}", stamp.hour, stamp.minute);
    let month = MONTHS.get(usize::from(stamp.month.saturating_sub(1))).copied().unwrap_or("");
    let Some(t) = today else {
        return format!("{} {month} {}", stamp.day, stamp.year);
    };
    match t.days.iter().position(|d| stamp.same_day(d)) {
        Some(0) => format!("Today {time}"),
        Some(1) => format!("Yesterday {time}"),
        Some(_) => {
            let day = WEEKDAYS.get(usize::from(stamp.weekday)).copied().unwrap_or("");
            format!("{day} {time}")
        }
        None if stamp.year == t.days[0].year => format!("{} {month} {time}", stamp.day),
        None => format!("{} {month} {}", stamp.day, stamp.year),
    }
}

pub fn clock(seconds: u64) -> String {
    let (h, m, s) = (seconds / 3600, (seconds / 60) % 60, seconds % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

pub fn clock_f(seconds: f64) -> String {
    clock(if seconds.is_finite() { seconds.max(0.0) as u64 } else { 0 })
}

pub fn clock_tenths(seconds: f64) -> String {
    let tenths = if seconds.is_finite() { (seconds.max(0.0) * 10.0).round() as u64 } else { 0 };
    format!("{}.{}", clock(tenths / 10), tenths % 10)
}

pub fn card_meta(created: SystemTime, bytes: u64, today: Option<Today>) -> String {
    match local_stamp(created) {
        Some(stamp) => format!("{} \u{00B7} {}", when(stamp, today), notice::size(bytes)),
        None => notice::size(bytes),
    }
}

pub fn time_left(expires_at: u64, now: u64) -> String {
    const HOUR: u64 = 3600;
    const DAY: u64 = 24 * HOUR;
    let left = expires_at.saturating_sub(now);
    match (left / DAY, left / HOUR) {
        (0, 0) => "under an hour left".to_string(),
        (0, 1) => "1 hour left".to_string(),
        (0, hours) => format!("{hours} hours left"),
        (1, _) => "1 day left".to_string(),
        (days, _) => format!("{days} days left"),
    }
}

pub fn upload_tag(upload: Upload, now: u64) -> String {
    let place = if upload.local { "Uploaded" } else { "On server" };
    format!("{place} \u{00B7} {}", time_left(upload.expires_at, now))
}

pub fn total_size(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else {
        format!("{:.0} MB", (b / MB).max(if bytes == 0 { 0.0 } else { 1.0 }))
    }
}

pub fn clips_meta(count: usize, bytes: u64) -> String {
    match count {
        0 => "No clips".to_string(),
        1 => format!("1 clip \u{00B7} {}", total_size(bytes)),
        n => format!("{n} clips \u{00B7} {}", total_size(bytes)),
    }
}

pub fn recording_gb(video_kbps: u32, minutes: u32) -> f64 {
    (f64::from(video_kbps) / 1000.0 + AUDIO_MBPS_ALLOWANCE) * f64::from(minutes) * 60.0 / 8.0 / 1000.0
}

pub fn buffer_gb(video_kbps: u32, minutes: u32) -> f64 {
    recording_gb(video_kbps, minutes) * BUFFER_OVERHEAD
}

pub fn shortcut_keys(keys: &str) -> Vec<String> {
    keys.split('+').map(str::trim).filter(|k| !k.is_empty()).map(str::to_string).collect()
}

pub fn middle_ellipsis(text: &str, max_width: f32, mut measure: impl FnMut(&str) -> f32) -> String {
    if measure(text) <= max_width {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let candidate = |keep: usize| {
        let back = keep.div_ceil(2);
        let front = keep - back;
        let head: String = chars[..front].iter().collect();
        let tail: String = chars[chars.len() - back..].iter().collect();
        format!("{head}\u{2026}{tail}")
    };
    let (mut lo, mut hi) = (0usize, chars.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if measure(&candidate(mid)) <= max_width {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    candidate(lo)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upload_tags_say_where_the_clip_is_and_how_long_it_lasts() {
        let now = 1_000_000;
        let tag = |local, left| upload_tag(Upload { expires_at: now + left, local }, now);
        assert_eq!(tag(true, 30 * 86_400), "Uploaded \u{00B7} 30 days left");
        assert_eq!(tag(false, 86_400 + 5), "On server \u{00B7} 1 day left");
        assert_eq!(tag(false, 5 * 3600), "On server \u{00B7} 5 hours left");
        assert_eq!(tag(false, 3600), "On server \u{00B7} 1 hour left");
        assert_eq!(tag(false, 60), "On server \u{00B7} under an hour left");
    }

    fn stamp(year: u16, month: u16, day: u16) -> Stamp {
        Stamp { year, month, day, hour: 17, minute: 42, weekday: (day % 7) }
    }

    fn today() -> Option<Today> {
        let mut days = [stamp(2026, 12, 13); 7];
        for (k, d) in days.iter_mut().enumerate() {
            *d = stamp(2026, 12, 13 - k as u16);
        }
        Some(Today { days })
    }

    #[test]
    fn when_uses_relative_days_then_dates() {
        assert_eq!(when(stamp(2026, 12, 13), today()), "Today 17:42");
        assert_eq!(when(stamp(2026, 12, 12), today()), "Yesterday 17:42");
        assert_eq!(when(stamp(2026, 12, 10), today()), "Wednesday 17:42");
        assert_eq!(when(stamp(2026, 3, 1), today()), "1 Mar 17:42");
        assert_eq!(when(stamp(2025, 3, 1), today()), "1 Mar 2025");
        assert_eq!(when(stamp(2025, 3, 1), None), "1 Mar 2025");
    }

    #[test]
    fn clock_handles_hours() {
        assert_eq!(clock(83), "1:23");
        assert_eq!(clock(900), "15:00");
        assert_eq!(clock(3723), "1:02:03");
        assert_eq!(clock_f(f64::NAN), "0:00");
        assert_eq!(clock_f(-3.0), "0:00");
    }

    #[test]
    fn meta_counts_and_sizes() {
        assert_eq!(clips_meta(24, 18_400_000_000), "24 clips \u{00B7} 18.4 GB");
        assert_eq!(clips_meta(1, 240_000_000), "1 clip \u{00B7} 240 MB");
        assert_eq!(clips_meta(0, 0), "No clips");
    }

    #[test]
    fn estimates_match_spec_examples() {
        assert_eq!(format!("{:.1}", recording_gb(15_000, 15)), "1.7");
        assert_eq!(format!("{:.1}", buffer_gb(15_000, 15)), "1.9");
    }

    #[test]
    fn local_stamp_converts_epoch() {
        let s = local_stamp(UNIX_EPOCH + Duration::from_secs(1_800_000_000)).expect("stamp");
        assert!(s.year == 2027 || s.year == 2028);
    }

    #[test]
    fn shortcut_keys_split() {
        assert_eq!(shortcut_keys("Ctrl+Shift+F9"), vec!["Ctrl", "Shift", "F9"]);
    }

    #[test]
    fn middle_ellipsis_keeps_both_ends() {
        let measure = |s: &str| s.chars().count() as f32;
        assert_eq!(middle_ellipsis("short", 10.0, measure), "short");
        let out = middle_ellipsis("C:\\Users\\someone\\Videos\\Hindsight", 12.0, measure);
        assert_eq!(out.chars().count(), 12);
        assert!(out.starts_with("C:\\Us"));
        assert!(out.ends_with("dsight"));
        assert!(out.contains('\u{2026}'));
    }
}
