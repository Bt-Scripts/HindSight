#[allow(dead_code)]
#[path = "support/clip_check.rs"]
mod clip_check;
#[path = "support/mp4_probe.rs"]
mod mp4_probe;

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::{Duration, Instant};

use clip_check::{ffmpeg_decode_errors, ffprobe_summary, track_timings};
use hindsight_core::recorder::{
    CHUNK_SECONDS, Recorder, RecorderConfig, RecorderHandle, RecorderStatus, SavedClip,
    retention_seconds,
};
use mp4_probe::probe_mp4;
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

type Res<T> = Result<T, Box<dyn Error>>;

const SAMPLE_EVERY: Duration = Duration::from_secs(10);
const MB: f64 = 1024.0 * 1024.0;
const OVERLAP_SECONDS: u32 = 60;

struct Args {
    seconds: u64,
    saves: Vec<u32>,
    overlap: bool,
    buffer_minutes: u32,
    pause_at: Option<u64>,
    pause_for: u64,
    root: PathBuf,
}

#[derive(Default)]
struct Totals {
    cpu: Vec<f64>,
    peak_working_set: f64,
    peak_private: f64,
    first_dropped: Option<u64>,
    last: Option<RecorderStatus>,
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
            eprintln!("record_probe failed: {err}");
            ExitCode::FAILURE
        }
    }
}

fn parse_args() -> Res<Args> {
    let mut args = Args {
        seconds: 120,
        saves: Vec::new(),
        overlap: false,
        buffer_minutes: 15,
        pause_at: None,
        pause_for: 10,
        root: std::env::temp_dir().join("hindsight-record-probe"),
    };
    let mut iter = std::env::args().skip(1);
    while let Some(arg) = iter.next() {
        let mut value = || iter.next().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--seconds" => args.seconds = value()?.parse()?,
            "--save" => args.saves.push(value()?.parse()?),
            "--overlap" => args.overlap = true,
            "--buffer-minutes" => args.buffer_minutes = value()?.parse()?,
            "--pause-at" => args.pause_at = Some(value()?.parse()?),
            "--pause-for" => args.pause_for = value()?.parse()?,
            "--dir" => args.root = PathBuf::from(value()?),
            other => return Err(format!("unknown argument {other}").into()),
        }
    }
    Ok(args)
}

fn run() -> Res<bool> {
    let args = parse_args()?;
    let clips = args.root.join("clips");
    let _ = fs::remove_dir_all(&clips);
    let config = RecorderConfig {
        buffer_minutes: args.buffer_minutes,
        ..RecorderConfig::new(args.root.join("buffer"))
    };
    println!(
        "recording {}x{}@{} {} kbps, desktop audio, buffer {} min (retention {} s) for {} s",
        config.width,
        config.height,
        config.fps,
        config.bitrate_kbps,
        config.buffer_minutes,
        retention_seconds(config.buffer_minutes),
        args.seconds
    );
    let started = Instant::now();
    let recorder = Recorder::start(config.clone())?;
    println!("started in {:?}", started.elapsed());
    let totals = record(&recorder, &config, &args)?;
    let mut ok = summarize(&totals);
    let handle = recorder.handle();
    for &seconds in &args.saves {
        let result = handle.save_clip(seconds, &clips);
        ok &= report_save(seconds, result, config.desktop_audio);
    }
    if args.overlap {
        ok &= overlapping_saves(&handle, &clips, config.desktop_audio);
    }
    let stopped = Instant::now();
    recorder.stop();
    println!("stopped in {:?}", stopped.elapsed());
    Ok(ok)
}

fn pause_events(args: &Args, begin: Instant) -> Vec<(Instant, bool)> {
    args.pause_at.map_or_else(Vec::new, |at| {
        let pause = begin + Duration::from_secs(at);
        vec![
            (pause, true),
            (pause + Duration::from_secs(args.pause_for), false),
        ]
    })
}

fn run_due_events(recorder: &Recorder, events: &mut Vec<(Instant, bool)>) -> Res<()> {
    while let Some(&(at, pause)) = events.first().filter(|(at, _)| *at <= Instant::now()) {
        events.remove(0);
        if pause {
            recorder.pause();
        } else {
            recorder.resume()?;
        }
        println!(
            "EVENT {} at {at:?}: {:?}",
            if pause { "pause" } else { "resume" },
            recorder.status().state
        );
    }
    Ok(())
}

fn record(recorder: &Recorder, config: &RecorderConfig, args: &Args) -> Res<Totals> {
    let mut totals = Totals::default();
    let begin = Instant::now();
    let mut last_wall = begin;
    let mut last_cpu = process_cpu_100ns()?;
    let end = begin + Duration::from_secs(args.seconds);
    let mut events = pause_events(args, begin);
    let mut next_sample = begin + SAMPLE_EVERY;
    while Instant::now() < end {
        let wake = events
            .first()
            .map_or(next_sample, |e| e.0.min(next_sample))
            .min(end);
        thread::sleep(wake.saturating_duration_since(Instant::now()));
        run_due_events(recorder, &mut events)?;
        if Instant::now() < next_sample && Instant::now() < end {
            continue;
        }
        next_sample += SAMPLE_EVERY;
        let (wall, cpu) = (Instant::now(), process_cpu_100ns()?);
        let cores = thread::available_parallelism().map_or(1, |n| n.get()) as f64;
        let wall_100ns = wall.duration_since(last_wall).as_nanos() as f64 / 100.0;
        let cpu_pct = (cpu - last_cpu) as f64 / wall_100ns / cores * 100.0;
        (last_wall, last_cpu) = (wall, cpu);
        let (working, private) = memory_mb()?;
        let status = recorder.status();
        let disk = dir_bytes(&config.buffer_dir) as f64 / MB;
        let elapsed = wall.duration_since(begin).as_secs_f64();
        let kept = elapsed.min(f64::from(retention_seconds(config.buffer_minutes)));
        let expected =
            f64::from(config.bitrate_kbps + config.audio_kbps) * 1000.0 / 8.0 * kept / MB;
        println!(
            "t={elapsed:>5.0}s cpu={cpu_pct:.2}% ws={working:.1}MB private={private:.1}MB state={:?} enc={} hw={} epoch={} fps={} delivered={} repeated={} dropped={} recorded_s={:.1} disk={disk:.1}MB expected~{expected:.1}MB audio_err={:?}",
            status.state,
            status.encoder_name,
            status.hardware,
            status.epoch,
            status.fps,
            status.delivered,
            status.repeated,
            status.dropped,
            status.recorded_seconds,
            status.audio_error
        );
        totals.cpu.push(cpu_pct);
        totals.peak_working_set = totals.peak_working_set.max(working);
        totals.peak_private = totals.peak_private.max(private);
        totals.first_dropped.get_or_insert(status.dropped);
        totals.last = Some(status);
    }
    Ok(totals)
}

fn summarize(totals: &Totals) -> bool {
    let avg = totals.cpu.iter().sum::<f64>() / totals.cpu.len().max(1) as f64;
    let max = totals.cpu.iter().copied().fold(0.0, f64::max);
    let steady_drops = totals
        .last
        .as_ref()
        .map_or(0, |s| s.dropped - totals.first_dropped.unwrap_or(0));
    println!("SUMMARY cpu avg={avg:.2}% max={max:.2}% (target < 3%)");
    println!(
        "SUMMARY peak working set={:.1}MB private={:.1}MB (target < 150 MB)",
        totals.peak_working_set, totals.peak_private
    );
    println!("SUMMARY dropped after first sample={steady_drops} (target 0)");
    avg < 3.0 && totals.peak_working_set < 150.0 && steady_drops == 0
}

fn overlapping_saves(handle: &RecorderHandle, clips: &Path, audio: bool) -> bool {
    let barrier = Arc::new(Barrier::new(2));
    let workers: Vec<_> = (0..2)
        .map(|_| {
            let (handle, clips, barrier) =
                (handle.clone(), clips.to_path_buf(), Arc::clone(&barrier));
            thread::spawn(move || {
                barrier.wait();
                handle.save_clip(OVERLAP_SECONDS, &clips)
            })
        })
        .collect();
    let mut ok = true;
    let mut paths = Vec::new();
    for worker in workers {
        match worker.join() {
            Ok(result) => {
                if let Ok(clip) = &result {
                    paths.push(clip.path.clone());
                }
                ok &= report_save(OVERLAP_SECONDS, result, audio);
            }
            Err(_) => ok = false,
        }
    }
    let distinct = paths.len() == 2 && paths[0] != paths[1];
    println!("OVERLAP both succeeded with distinct files: {distinct}");
    ok && distinct
}

fn report_save(
    seconds: u32,
    result: Result<SavedClip, hindsight_core::recorder::SaveError>,
    audio: bool,
) -> bool {
    let clip = match result {
        Ok(clip) => clip,
        Err(err) => {
            println!("SAVE {seconds}s FAILED: {:?} {}", err.kind, err.message);
            return false;
        }
    };
    let probe = match probe_mp4(&clip.path) {
        Ok(probe) => probe,
        Err(err) => {
            println!("SAVE {seconds}s unreadable {}: {err}", clip.path.display());
            return false;
        }
    };
    let tolerance = f64::from(CHUNK_SECONDS) + 0.25;
    let duration_ok = clip.truncated || (probe.duration - f64::from(seconds)).abs() <= tolerance;
    let tracks_ok = probe.video == 1 && probe.audio == usize::from(audio) && probe.faststart;
    for timing in track_timings(&clip.path).unwrap_or_default() {
        println!("  TRACK {}", timing.summary());
    }
    let errors = ffmpeg_decode_errors(&clip.path);
    println!(
        "SAVE {seconds}s elapsed={:?} bytes={:.1}MB moov_duration={:.2}s truncated={} video={} audio={} names={:?} faststart={} ok={} ffmpeg_errors={errors:?} ffprobe={} path={}",
        clip.elapsed,
        clip.bytes as f64 / MB,
        probe.duration,
        clip.truncated,
        probe.video,
        probe.audio,
        probe.names,
        probe.faststart,
        duration_ok && tracks_ok,
        ffprobe_summary(&clip.path).unwrap_or_else(|| "n/a".into()),
        clip.path.display()
    );
    duration_ok && tracks_ok
}

fn dir_bytes(dir: &Path) -> u64 {
    fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .filter_map(|e| e.metadata().ok())
                .map(|m| m.len())
                .sum()
        })
        .unwrap_or(0)
}

fn filetime(ft: FILETIME) -> i64 {
    ((u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)) as i64
}

fn process_cpu_100ns() -> Res<i64> {
    let (mut created, mut exited, mut kernel, mut user) = Default::default();
    unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    }?;
    Ok(filetime(kernel) + filetime(user))
}

fn memory_mb() -> Res<(f64, f64)> {
    let mut counters = PROCESS_MEMORY_COUNTERS_EX {
        cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        ..Default::default()
    };
    unsafe {
        GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&mut counters as *mut PROCESS_MEMORY_COUNTERS_EX).cast::<PROCESS_MEMORY_COUNTERS>(),
            counters.cb,
        )
    }?;
    Ok((
        counters.WorkingSetSize as f64 / MB,
        counters.PrivateUsage as f64 / MB,
    ))
}
