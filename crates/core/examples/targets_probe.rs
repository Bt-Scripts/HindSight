#[path = "support/clip_check.rs"]
mod clip_check;
#[path = "support/probe_window.rs"]
mod probe_window;

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread;
use std::time::{Duration, Instant};

use clip_check::{CpuMeter, clip_info, ffmpeg_decode_errors, ffprobe_summary, track_timings};
use hindsight_core::capture::{CaptureTarget, IconBitmap, list_monitors, list_windows, resolve};
use hindsight_core::recorder::{Recorder, RecorderConfig, RecorderStatus};
use probe_window::{TITLE, TestWindow, probe_rect};

type Res<T> = Result<T, Box<dyn Error>>;

const RECORD: Duration = Duration::from_secs(10);
const LIST_RUNS: usize = 5;

struct Args {
    record_window: Option<String>,
    record_monitor: Option<String>,
    out: PathBuf,
}

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .init();
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => {
            println!("RESULT: some checks failed");
            ExitCode::FAILURE
        }
        Err(err) => {
            eprintln!("targets_probe failed: {err}");
            ExitCode::FAILURE
        }
    }
}

fn parse_args() -> Res<Args> {
    let mut args = Args {
        record_window: None,
        record_monitor: None,
        out: std::env::temp_dir().join("hindsight-targets-probe"),
    };
    let mut iter = std::env::args().skip(1);
    while let Some(arg) = iter.next() {
        let mut value = || iter.next().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--record-window" => args.record_window = Some(value()?),
            "--record-monitor" => args.record_monitor = Some(value()?),
            "--out" => args.out = PathBuf::from(value()?),
            other => return Err(format!("unknown argument {other}").into()),
        }
    }
    Ok(args)
}

fn run() -> Res<bool> {
    let args = parse_args()?;
    fs::create_dir_all(&args.out)?;
    list_targets(&args.out)?;
    let mut ok = true;
    if let Some(exe) = &args.record_window {
        ok &= record_window(exe, &args.out)?;
    }
    if let Some(device) = &args.record_monitor {
        ok &= record_monitor(device, &args.out)?;
    }
    println!("RESULT: {}", if ok { "ok" } else { "failed" });
    Ok(ok)
}

fn timed<T>(f: impl FnOnce() -> T) -> (T, f64) {
    let start = Instant::now();
    let value = f();
    (value, start.elapsed().as_secs_f64() * 1000.0)
}

fn list_targets(out: &Path) -> Res<()> {
    let (monitors, ms) = timed(list_monitors);
    println!("MONITORS {} in {ms:.2} ms", monitors.len());
    for m in &monitors {
        println!(
            "  #{} {} {:?} {}x{}@{}Hz primary={}",
            m.index, m.device, m.name, m.width, m.height, m.refresh_hz, m.primary
        );
    }
    let mut times = Vec::new();
    let mut windows = Vec::new();
    for _ in 0..LIST_RUNS {
        let (listed, ms) = timed(list_windows);
        times.push(ms);
        windows = listed;
    }
    let min = times.iter().copied().fold(f64::MAX, f64::min);
    let max = times.iter().copied().fold(0.0, f64::max);
    println!(
        "WINDOWS {} listed; list_windows first={:.2} ms min={min:.2} ms max={max:.2} ms",
        windows.len(),
        times[0]
    );
    for w in &windows {
        println!(
            "  {:<32} {:>5}x{:<5} pid={:<6} icon={} title={:?}",
            w.exe,
            w.width,
            w.height,
            w.pid,
            w.icon.is_some(),
            w.title
        );
    }
    let with_icons = windows
        .iter()
        .filter_map(|w| w.icon.as_ref().map(|i| (w, i)));
    for (n, (window, icon)) in with_icons.take(3).enumerate() {
        let path = out.join(format!(
            "icon{}_{}.bmp",
            n + 1,
            window.exe.replace('.', "_")
        ));
        write_bmp(&path, icon)?;
        println!("ICON {}", path.display());
    }
    Ok(())
}

fn write_bmp(path: &Path, icon: &IconBitmap) -> Res<()> {
    let data = icon.bgra.len() as u32;
    let mut bytes = Vec::with_capacity(54 + icon.bgra.len());
    bytes.extend_from_slice(b"BM");
    bytes.extend_from_slice(&(54 + data).to_le_bytes());
    bytes.extend_from_slice(&[0; 4]);
    bytes.extend_from_slice(&54u32.to_le_bytes());
    bytes.extend_from_slice(&40u32.to_le_bytes());
    bytes.extend_from_slice(&(icon.width as i32).to_le_bytes());
    bytes.extend_from_slice(&(-(icon.height as i32)).to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&32u16.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&data.to_le_bytes());
    bytes.extend_from_slice(&[0; 16]);
    bytes.extend_from_slice(&icon.bgra);
    fs::write(path, bytes)?;
    Ok(())
}

fn probe_config(out: &Path, name: &str, target: CaptureTarget) -> RecorderConfig {
    RecorderConfig {
        width: 1280,
        height: 720,
        fps: 30,
        bitrate_kbps: 6_000,
        desktop_audio: false,
        microphone: false,
        buffer_minutes: 1,
        target,
        ..RecorderConfig::new(out.join(name).join("buffer"))
    }
}

fn record_window(exe_arg: &str, out: &Path) -> Res<bool> {
    let exe = match exe_arg {
        "self" => std::env::current_exe()?
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .ok_or("no exe name")?,
        other => other.to_string(),
    };
    let clips = out.join("window").join("clips");
    let window = TestWindow::open(probe_rect())?;
    let target = CaptureTarget::Window {
        exe: exe.clone(),
        title: TITLE.into(),
    };
    println!(
        "WINDOW test hwnd={:#x}; resolve({exe}) -> {:?}",
        window.hwnd,
        resolve(&target)
    );
    let cpu = CpuMeter::start()?;
    let recorder = Recorder::start(probe_config(out, "window", target))?;
    sample(&recorder, RECORD);
    let mut ok = check_save(&recorder, 10, &clips, "epoch-1", false);
    let epoch = recorder.status().epoch;
    window.close();
    let waited = wait_until(&recorder, Duration::from_secs(6), |s| s.waiting);
    report_wait("closed window -> waiting", waited, &recorder.status());
    ok &= waited.is_some();
    ok &= check_save(&recorder, 5, &clips, "while-waiting", false);
    let window = TestWindow::open(probe_rect())?;
    let resumed = wait_until(&recorder, Duration::from_secs(8), |s| {
        s.is_recording() && s.epoch > epoch
    });
    report_wait("reopened window -> recording", resumed, &recorder.status());
    ok &= resumed.is_some();
    sample(&recorder, Duration::from_secs(6));
    ok &= check_save(&recorder, 10, &clips, "epoch-2", true);
    println!("CPU window run: {}", cpu.report()?);
    recorder.stop();
    window.close();
    Ok(ok)
}

fn record_monitor(device_arg: &str, out: &Path) -> Res<bool> {
    let device = match device_arg {
        "auto" => list_monitors()
            .into_iter()
            .find(|m| !m.primary)
            .map(|m| m.device)
            .ok_or("no secondary monitor")?,
        other => other.to_string(),
    };
    let cpu = CpuMeter::start()?;
    let target = CaptureTarget::Monitor { device };
    let recorder = Recorder::start(probe_config(out, "monitor", target))?;
    sample(&recorder, RECORD);
    let ok = check_save(
        &recorder,
        10,
        &out.join("monitor").join("clips"),
        "monitor",
        false,
    );
    println!("CPU monitor run: {}", cpu.report()?);
    recorder.stop();
    Ok(ok)
}

fn status_line(status: &RecorderStatus) -> String {
    format!(
        "state={:?} label={:?} waiting={} epoch={} enc={} delivered={} repeated={} dropped={} buffer_s={:.1}",
        status.state,
        status.target_label,
        status.waiting,
        status.epoch,
        status.encoder_name,
        status.delivered,
        status.repeated,
        status.dropped,
        status.buffer_seconds_available
    )
}

fn sample(recorder: &Recorder, total: Duration) {
    let end = Instant::now() + total;
    while Instant::now() < end {
        thread::sleep(Duration::from_secs(2).min(end.saturating_duration_since(Instant::now())));
        println!("  {}", status_line(&recorder.status()));
    }
}

fn wait_until(
    recorder: &Recorder,
    limit: Duration,
    done: impl Fn(&RecorderStatus) -> bool,
) -> Option<Duration> {
    let start = Instant::now();
    while start.elapsed() < limit {
        if done(&recorder.status()) {
            return Some(start.elapsed());
        }
        thread::sleep(Duration::from_millis(50));
    }
    None
}

fn report_wait(label: &str, waited: Option<Duration>, status: &RecorderStatus) {
    println!(
        "TRANSITION {label}: after {waited:?}; {}",
        status_line(status)
    );
}

fn check_save(
    recorder: &Recorder,
    seconds: u32,
    clips: &Path,
    label: &str,
    short_ok: bool,
) -> bool {
    let clip = match recorder.save_clip(seconds, clips) {
        Ok(clip) => clip,
        Err(err) => {
            println!("SAVE {label} FAILED: {:?} {}", err.kind, err.message);
            return false;
        }
    };
    let (duration, video) = clip_info(&clip.path).unwrap_or((0.0, 0));
    for timing in track_timings(&clip.path).unwrap_or_default() {
        println!("  TRACK {}", timing.summary());
    }
    println!(
        "  DECODE ffprobe={} ffmpeg_errors={:?}",
        ffprobe_summary(&clip.path).unwrap_or_else(|| "n/a".into()),
        ffmpeg_decode_errors(&clip.path)
    );
    let length_ok = (short_ok && duration >= 1.0) || (duration - f64::from(seconds)).abs() <= 2.25;
    let ok = video == 1 && length_ok;
    println!(
        "SAVE {label} {seconds}s -> duration={duration:.2}s truncated={} video_tracks={video} bytes={} elapsed={:?} ok={ok} path={}",
        clip.truncated,
        clip.bytes,
        clip.elapsed,
        clip.path.display()
    );
    ok
}
