use hindsight_core::control::{ErrorCode, SaveFailure, SaveOutcome};
use hindsight_core::recorder::{RecorderState, RecorderStatus};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub title: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveReason {
    Manual,
    AppClosed { target: String },
}

pub fn clock(seconds: u32) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

pub fn duration_words(seconds: u32) -> String {
    match (seconds / 60, seconds % 60) {
        (0, s) => format!("{s} seconds"),
        (1, 0) => "minute".to_string(),
        (m, 0) => format!("{m} minutes"),
        _ => clock(seconds),
    }
}

pub fn size(bytes: u64) -> String {
    const MB: f64 = 1_000_000.0;
    const GB: f64 = 1_000_000_000.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else {
        format!("{:.0} MB", (b / MB).max(1.0))
    }
}

pub fn save_succeeded(outcome: &SaveOutcome, requested: u32, bytes: Option<u64>, reason: &SaveReason) -> Notice {
    let name = outcome
        .path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut body = match bytes {
        Some(b) => format!("{name} \u{00B7} {}", size(b)),
        None => name,
    };
    if outcome.truncated && outcome.seconds < requested {
        body.push_str(&format!("\nOnly {} was recorded so far.", clock(outcome.seconds)));
    }
    let title = match reason {
        SaveReason::Manual => format!("Clip saved \u{00B7} {}", clock(outcome.seconds)),
        SaveReason::AppClosed { target } => format!("Auto-saved \u{00B7} {target} closed"),
    };
    Notice { title, body }
}

pub fn autosaved_summary(seconds: u32) -> String {
    format!("Saved {} when it closed \u{00B7} recording starts when it opens", clock(seconds))
}

pub fn recorder_line(status: &RecorderStatus, height: u32) -> String {
    let buffered = clock(status.buffer_seconds_available.max(0.0) as u32);
    if let Some(name) = status.waiting_for() {
        return format!("Waiting for {name}");
    }
    match &status.state {
        RecorderState::Starting => "Starting recorder".to_string(),
        RecorderState::Restarting => "Restarting recorder".to_string(),
        RecorderState::Paused => format!("Paused \u{00B7} {buffered} kept"),
        RecorderState::Error(message) => format!("Recorder problem: {message}"),
        RecorderState::Recording => format!(
            "Recording \u{00B7} {height}p{} \u{00B7} {} \u{00B7} {buffered} buffered",
            status.fps,
            short_encoder(&status.encoder_name, status.hardware)
        ),
    }
}

pub fn sidebar_summary(status: &RecorderStatus, height: u32, buffer_minutes: u32) -> String {
    if status.waiting {
        return "Recording starts when it opens".to_string();
    }
    match &status.state {
        RecorderState::Starting => "Starting recorder".to_string(),
        RecorderState::Restarting => "Restarting recorder".to_string(),
        RecorderState::Error(message) => message.clone(),
        RecorderState::Paused => format!("{} kept, not recording", clock(status.buffer_seconds_available.max(0.0) as u32)),
        RecorderState::Recording => format!(
            "{height}p{} \u{00B7} {} \u{00B7} last {buffer_minutes} min",
            status.fps,
            short_encoder(&status.encoder_name, status.hardware)
        ),
    }
}

fn short_encoder(name: &str, hardware: bool) -> &'static str {
    let lower = name.to_ascii_lowercase();
    if lower.contains("nvidia") || lower.contains("nvenc") {
        "NVENC"
    } else if lower.contains("amd") || lower.contains("amf") {
        "AMF"
    } else if lower.contains("intel") || lower.contains("quick") {
        "Quick Sync"
    } else if hardware {
        "Hardware"
    } else {
        "Software"
    }
}

pub fn save_failed(failure: &SaveFailure) -> Notice {
    let title = match failure.code {
        ErrorCode::NotRecording => "Nothing to save yet",
        ErrorCode::DiskFull => "Save failed: disk full",
        ErrorCode::Busy => "Already saving",
        _ => "Save failed",
    };
    Notice {
        title: title.to_string(),
        body: failure.message.clone(),
    }
}

pub fn expires_in(expires_at: u64, now: u64) -> String {
    const HOUR: u64 = 3600;
    const DAY: u64 = 24 * HOUR;
    let left = expires_at.saturating_sub(now);
    match (left / DAY, left / HOUR) {
        (0, 0) => "within the hour".to_string(),
        (0, 1) => "in 1 hour".to_string(),
        (0, hours) => format!("in {hours} hours"),
        (1, _) => "in 1 day".to_string(),
        (days, _) => format!("in {days} days"),
    }
}

pub struct SharedClip<'a> {
    pub name: &'a str,
    pub reused: bool,
    pub expires_at: u64,
    pub dm_error: Option<&'a str>,
    pub copied: bool,
}

pub fn clip_shared(clip: &SharedClip, now: u64) -> Notice {
    let title = if clip.copied { "Clip link copied" } else { "Clip uploaded" };
    let deleted = format!("Deleted {}", expires_in(clip.expires_at, now));
    let detail = match (clip.dm_error, clip.reused) {
        (Some(error), _) => format!("Discord DM not sent: {error}"),
        (None, true) => format!("Already uploaded \u{00B7} {deleted}"),
        (None, false) => format!("Sent to Discord \u{00B7} {deleted}"),
    };
    Notice { title: title.to_string(), body: format!("{}\n{detail}", clip.name) }
}

pub fn share_failed(message: &str) -> Notice {
    Notice { title: "Upload failed".to_string(), body: message.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const NOW: u64 = 1_765_713_600;

    #[test]
    fn expiry_reads_in_days_then_hours() {
        assert_eq!(expires_in(NOW + 14 * 86_400, NOW), "in 14 days");
        assert_eq!(expires_in(NOW + 86_400 + 5, NOW), "in 1 day");
        assert_eq!(expires_in(NOW + 5 * 3600, NOW), "in 5 hours");
        assert_eq!(expires_in(NOW + 3600, NOW), "in 1 hour");
        assert_eq!(expires_in(NOW + 10, NOW), "within the hour");
        assert_eq!(expires_in(NOW - 10, NOW), "within the hour");
    }

    #[test]
    fn shared_notice_says_copied_sent_and_when_it_goes() {
        let clip = SharedClip { name: "a.mp4", reused: false, expires_at: NOW + 14 * 86_400, dm_error: None, copied: true };
        let n = clip_shared(&clip, NOW);
        assert_eq!(n.title, "Clip link copied");
        assert_eq!(n.body, "a.mp4\nSent to Discord \u{00B7} Deleted in 14 days");
        let again = clip_shared(&SharedClip { reused: true, ..clip }, NOW);
        assert_eq!(again.body, "a.mp4\nAlready uploaded \u{00B7} Deleted in 14 days");
        let no_dm = clip_shared(&SharedClip { dm_error: Some("DMs are closed."), copied: false, ..clip }, NOW);
        assert_eq!(no_dm.title, "Clip uploaded");
        assert_eq!(no_dm.body, "a.mp4\nDiscord DM not sent: DMs are closed.");
    }

    #[test]
    fn share_failure_notice_carries_the_reason() {
        assert_eq!(share_failed("offline"), Notice { title: "Upload failed".into(), body: "offline".into() });
    }

    fn outcome(seconds: u32, truncated: bool) -> SaveOutcome {
        SaveOutcome {
            path: PathBuf::from(r"C:\Clips\Hindsight 2026-12-13 17-42-10 (15m).mp4"),
            seconds,
            truncated,
        }
    }

    #[test]
    fn clock_formats_minutes_and_seconds() {
        assert_eq!(clock(900), "15:00");
        assert_eq!(clock(65), "1:05");
        assert_eq!(clock(0), "0:00");
    }

    #[test]
    fn duration_words_reads_naturally() {
        assert_eq!(duration_words(120), "2 minutes");
        assert_eq!(duration_words(60), "minute");
        assert_eq!(duration_words(30), "30 seconds");
        assert_eq!(duration_words(90), "1:30");
    }

    #[test]
    fn size_uses_mb_then_gb() {
        assert_eq!(size(1_720_000_000), "1.72 GB");
        assert_eq!(size(240_000_000), "240 MB");
        assert_eq!(size(10), "1 MB");
    }

    #[test]
    fn success_notice_names_file_and_size() {
        let n = save_succeeded(&outcome(900, false), 900, Some(1_720_000_000), &SaveReason::Manual);
        assert_eq!(n.title, "Clip saved \u{00B7} 15:00");
        assert_eq!(n.body, "Hindsight 2026-12-13 17-42-10 (15m).mp4 \u{00B7} 1.72 GB");
    }

    #[test]
    fn truncated_notice_explains_shorter_clip() {
        let n = save_succeeded(&outcome(192, true), 900, None, &SaveReason::Manual);
        assert!(n.body.ends_with("Only 3:12 was recorded so far."));
    }

    #[test]
    fn auto_save_notice_names_the_closed_app() {
        let reason = SaveReason::AppClosed { target: "Valorant".into() };
        let n = save_succeeded(&outcome(300, false), 300, Some(240_000_000), &reason);
        assert_eq!(n.title, "Auto-saved \u{00B7} Valorant closed");
        assert_eq!(n.body, "Hindsight 2026-12-13 17-42-10 (15m).mp4 \u{00B7} 240 MB");
    }

    #[test]
    fn auto_save_notice_keeps_the_truncated_line() {
        let reason = SaveReason::AppClosed { target: "Valorant".into() };
        let n = save_succeeded(&outcome(95, true), 300, Some(240_000_000), &reason);
        assert_eq!(n.title, "Auto-saved \u{00B7} Valorant closed");
        assert_eq!(n.body, "Hindsight 2026-12-13 17-42-10 (15m).mp4 \u{00B7} 240 MB\nOnly 1:35 was recorded so far.");
    }

    #[test]
    fn autosaved_summary_reads_naturally() {
        assert_eq!(autosaved_summary(300), "Saved 5:00 when it closed \u{00B7} recording starts when it opens");
    }

    #[test]
    fn encoder_names_are_shortened() {
        assert_eq!(short_encoder("NVIDIA H.264 Encoder MFT", true), "NVENC");
        assert_eq!(short_encoder("Microsoft H264 Video Encoder MFT", false), "Software");
        assert_eq!(short_encoder("Something", true), "Hardware");
    }

    #[test]
    fn failure_titles_follow_code() {
        let f = SaveFailure {
            code: ErrorCode::NotRecording,
            message: "x".into(),
        };
        assert_eq!(save_failed(&f).title, "Nothing to save yet");
    }
}
