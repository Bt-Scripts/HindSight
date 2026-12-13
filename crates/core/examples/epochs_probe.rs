#[path = "support/clip_check.rs"]
mod clip_check;
#[path = "support/probe_window.rs"]
mod probe_window;

use std::collections::BTreeMap;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread;
use std::time::{Duration, Instant};

use clip_check::{
    CpuMeter, TrackTiming, clip_info, ffmpeg_decode_errors, ffprobe_summary, track_timings,
};
use hindsight_core::buffer::index::VideoFormat;
use hindsight_core::buffer::layout::{read_index, scan_sealed};
use hindsight_core::capture::CaptureTarget;
use hindsight_core::encode::EncoderPreference;
use hindsight_core::recorder::{Recorder, RecorderConfig, RecorderStatus};
use probe_window::{TITLE, TestWindow, probe_rect};

type Res<T> = Result<T, Box<dyn Error>>;

const SEGMENT: Duration = Duration::from_secs(10);
const CLOSED_FOR: Duration = Duration::from_secs(5);
const SAVE_SECONDS: u32 = 60;
const EXPECTED_SECONDS: f64 = 20.0;
const LENGTH_TOLERANCE: f64 = 2.5;
const FPS: u32 = 30;
const AV_TOLERANCE: f64 = 0.15;

struct Args {
    checks: Vec<String>,
    encoder: EncoderPreference,
    out: PathBuf,
}

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .init();
    match run() {
        Ok(true) => {
            println!("RESULT: ok");
            ExitCode::SUCCESS
        }
        Ok(false) => {
            println!("RESULT: some checks failed");
            ExitCode::FAILURE
        }
        Err(err) => {
            eprintln!("epochs_probe failed: {err}");
            ExitCode::FAILURE
        }
    }
}

fn parse_args() -> Res<Args> {
    let mut args = Args {
        checks: Vec::new(),
        encoder: EncoderPreference::Auto,
        out: std::env::temp_dir().join("hindsight-epochs-probe"),
    };
    let mut iter = std::env::args().skip(1);
    while let Some(arg) = iter.next() {
        let mut value = || iter.next().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--check" => args.checks.push(value()?),
            "--encoder" => args.encoder = encoder(&value()?)?,
            "--out" => args.out = PathBuf::from(value()?),
            other => return Err(format!("unknown argument {other}").into()),
        }
    }
    if args.checks.is_empty() {
        args.checks = vec!["close".into(), "retarget".into()];
    }
    Ok(args)
}

fn encoder(name: &str) -> Res<EncoderPreference> {
    Ok(match name {
        "auto" => EncoderPreference::Auto,
        "hardware" => EncoderPreference::Hardware,
        "nvenc" => EncoderPreference::Nvenc,
        "software" => EncoderPreference::Software,
        other => return Err(format!("unknown encoder {other}").into()),
    })
}

fn run() -> Res<bool> {
    let args = parse_args()?;
    let _ = fs::remove_dir_all(&args.out);
    let mut ok = true;
    let cpu = CpuMeter::start()?;
    for check in &args.checks {
        let dir = args.out.join(check);
        ok &= match check.as_str() {
            "close" => close_and_reopen(&dir, args.encoder)?,
            "retarget" => retarget(&dir, args.encoder)?,
            other => return Err(format!("unknown check {other}").into()),
        };
    }
    println!("CPU {}", cpu.report()?);
    Ok(ok)
}

fn probe_config(dir: &Path, target: CaptureTarget, encoder: EncoderPreference) -> RecorderConfig {
    RecorderConfig {
        width: 1280,
        height: 720,
        fps: FPS,
        bitrate_kbps: 6_000,
        encoder,
        desktop_audio: true,
        microphone: false,
        buffer_minutes: 5,
        target,
        ..RecorderConfig::new(dir.join("buffer"))
    }
}

fn own_window_target() -> Res<CaptureTarget> {
    let exe = std::env::current_exe()?
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or("no exe name")?;
    Ok(CaptureTarget::Window {
        exe,
        title: TITLE.into(),
    })
}

fn close_and_reopen(dir: &Path, encoder: EncoderPreference) -> Res<bool> {
    println!("== CHECK close-and-reopen");
    let window = TestWindow::open(probe_rect())?;
    let recorder = Recorder::start(probe_config(dir, own_window_target()?, encoder))?;
    let mut ok = transition(&recorder, "recording", |s| s.is_recording());
    sample(&recorder, SEGMENT);
    let epoch = recorder.status().epoch;
    window.close();
    ok &= transition(&recorder, "closed -> waiting", |s| s.waiting);
    sample(&recorder, CLOSED_FOR);
    let window = TestWindow::open(probe_rect())?;
    ok &= transition(&recorder, "reopened -> recording", |s| {
        s.is_recording() && s.epoch > epoch
    });
    sample(&recorder, SEGMENT);
    ok &= verify_join(&recorder, &dir.join("clips"));
    report_formats(&recorder.status(), &dir.join("buffer"));
    recorder.stop();
    window.close();
    Ok(ok)
}

fn retarget(dir: &Path, encoder: EncoderPreference) -> Res<bool> {
    println!("== CHECK retarget");
    let config = probe_config(dir, CaptureTarget::PrimaryMonitor, encoder);
    let buffer = config.buffer_dir.clone();
    let recorder = Recorder::start(config)?;
    let mut ok = transition(&recorder, "recording monitor", |s| s.is_recording());
    sample(&recorder, SEGMENT);
    let before = recorder.status();
    let window = TestWindow::open(probe_rect())?;
    let started = Instant::now();
    recorder.retarget(own_window_target()?)?;
    println!("RETARGET returned after {:?}", started.elapsed());
    ok &= transition(&recorder, "retargeted -> recording window", |s| {
        s.is_recording() && s.epoch > before.epoch && s.target_label != before.target_label
    });
    let epoch_one = epoch_files(&buffer, 1);
    println!(
        "BUFFER kept epoch-1 files after retarget: {epoch_one} (label {:?} -> {:?})",
        before.target_label,
        recorder.status().target_label
    );
    ok &= epoch_one > 0;
    sample(&recorder, SEGMENT);
    ok &= verify_join(&recorder, &dir.join("clips"));
    report_formats(&recorder.status(), &buffer);
    recorder.stop();
    window.close();
    Ok(ok)
}

fn epoch_files(buffer: &Path, epoch: u32) -> usize {
    let prefix = format!("e{epoch:04}_");
    fs::read_dir(buffer).map_or(0, |entries| {
        entries
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().starts_with(&prefix))
            .count()
    })
}

fn verify_join(recorder: &Recorder, clips: &Path) -> bool {
    let status = recorder.status();
    println!(
        "STATUS before save: recorded_seconds={:.2} buffer_seconds_available={:.2}",
        status.recorded_seconds, status.buffer_seconds_available
    );
    let clip = match recorder.save_clip(SAVE_SECONDS, clips) {
        Ok(clip) => clip,
        Err(err) => {
            println!("SAVE FAILED: {:?} {}", err.kind, err.message);
            return false;
        }
    };
    let timings = match track_timings(&clip.path) {
        Ok(timings) => timings,
        Err(err) => {
            println!("SAVE unreadable: {err}");
            return false;
        }
    };
    timings
        .iter()
        .for_each(|t| println!("TRACK {}", t.summary()));
    let errors = ffmpeg_decode_errors(&clip.path);
    let (movie, video_tracks) = clip_info(&clip.path).unwrap_or((0.0, 0));
    println!(
        "SAVE {SAVE_SECONDS}s -> seconds={:.2} mvhd={movie:.2}s video_tracks={video_tracks} truncated={} bytes={} ffprobe={} ffmpeg_decode_errors={errors:?} path={}",
        clip.seconds,
        clip.truncated,
        clip.bytes,
        ffprobe_summary(&clip.path).unwrap_or_else(|| "n/a".into()),
        clip.path.display()
    );
    let length_ok = (movie - EXPECTED_SECONDS).abs() <= LENGTH_TOLERANCE && video_tracks == 1;
    let timing_ok = timing_ok(&timings);
    let decode_ok = errors.is_none_or(|n| n == 0);
    println!("JOIN length_ok={length_ok} timing_ok={timing_ok} decode_ok={decode_ok}");
    length_ok && timing_ok && decode_ok
}

fn timing_ok(timings: &[TrackTiming]) -> bool {
    let Some(video) = timings.iter().find(|t| &t.handler == b"vide") else {
        return false;
    };
    let nominal = video.timescale / FPS;
    let (min, max) = video.delta_range();
    let no_freeze = min > 0 && max <= nominal + nominal / 2;
    println!("VIDEO nominal delta={nominal} min={min} max={max} no_freeze={no_freeze}");
    let audio_ok = timings
        .iter()
        .filter(|t| &t.handler == b"soun")
        .all(|audio| {
            let gap = (audio.seconds() - video.seconds()).abs();
            println!("AUDIO vs video length difference={gap:.3}s");
            gap <= AV_TOLERANCE
        });
    no_freeze && audio_ok
}

fn report_formats(status: &RecorderStatus, buffer: &Path) {
    let mut by_epoch: BTreeMap<u32, VideoFormat> = BTreeMap::new();
    for key in scan_sealed(buffer).unwrap_or_default() {
        if let Ok(index) = read_index(buffer, key) {
            by_epoch.entry(key.epoch).or_insert(index.video);
        }
    }
    let first = by_epoch.values().next().cloned();
    for (epoch, video) in &by_epoch {
        println!(
            "FORMAT encoder={:?} epoch={epoch} {}x{} sps={} pps={} identical_to_first={}",
            status.encoder_name,
            video.width,
            video.height,
            hex(&video.sps),
            hex(&video.pps),
            Some(video) == first.as_ref()
        );
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn status_line(status: &RecorderStatus) -> String {
    format!(
        "state={:?} label={:?} waiting={} epoch={} enc={} recorded_s={:.1} bytes={}",
        status.state,
        status.target_label,
        status.waiting,
        status.epoch,
        status.encoder_name,
        status.recorded_seconds,
        status.buffer_bytes
    )
}

fn sample(recorder: &Recorder, total: Duration) {
    let end = Instant::now() + total;
    while Instant::now() < end {
        thread::sleep(Duration::from_secs(2).min(end.saturating_duration_since(Instant::now())));
        println!("  {}", status_line(&recorder.status()));
    }
}

fn transition(recorder: &Recorder, label: &str, done: impl Fn(&RecorderStatus) -> bool) -> bool {
    let start = Instant::now();
    let limit = Duration::from_secs(10);
    while start.elapsed() < limit {
        let status = recorder.status();
        if done(&status) {
            println!(
                "TRANSITION {label} after {:?}: {}",
                start.elapsed(),
                status_line(&status)
            );
            return true;
        }
        thread::sleep(Duration::from_millis(50));
    }
    println!(
        "TRANSITION {label} TIMED OUT: {}",
        status_line(&recorder.status())
    );
    false
}
