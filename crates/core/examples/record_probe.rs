use std::error::Error;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::{Duration, Instant};

use hindsight_core::recorder::{
    CHUNK_SECONDS, Recorder, RecorderConfig, RecorderHandle, RecorderStatus, SavedClip,
    retention_seconds,
};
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
    let totals = record(&recorder, &config, args.seconds)?;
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

fn record(recorder: &Recorder, config: &RecorderConfig, seconds: u64) -> Res<Totals> {
    let mut totals = Totals::default();
    let begin = Instant::now();
    let mut last_wall = begin;
    let mut last_cpu = process_cpu_100ns()?;
    let end = begin + Duration::from_secs(seconds);
    while Instant::now() < end {
        thread::sleep(SAMPLE_EVERY.min(end.saturating_duration_since(Instant::now())));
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
            "t={elapsed:>5.0}s cpu={cpu_pct:.2}% ws={working:.1}MB private={private:.1}MB state={:?} enc={} hw={} epoch={} fps={} delivered={} repeated={} dropped={} buffer_s={:.1} disk={disk:.1}MB expected~{expected:.1}MB audio_err={:?}",
            status.state,
            status.encoder_name,
            status.hardware,
            status.epoch,
            status.fps,
            status.delivered,
            status.repeated,
            status.dropped,
            status.buffer_seconds_available,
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
    println!(
        "SAVE {seconds}s elapsed={:?} bytes={:.1}MB moov_duration={:.2}s truncated={} video={} audio={} names={:?} faststart={} ok={} ffprobe={} path={}",
        clip.elapsed,
        clip.bytes as f64 / MB,
        probe.duration,
        clip.truncated,
        probe.video,
        probe.audio,
        probe.names,
        probe.faststart,
        duration_ok && tracks_ok,
        ffprobe_duration(&clip.path).unwrap_or_else(|| "n/a".into()),
        clip.path.display()
    );
    duration_ok && tracks_ok
}

struct Mp4Probe {
    duration: f64,
    video: usize,
    audio: usize,
    names: Vec<String>,
    faststart: bool,
}

fn probe_mp4(path: &Path) -> Res<Mp4Probe> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let mut offset = 0;
    let mut moov = None;
    let mut faststart = false;
    while offset + 8 <= len {
        file.seek(SeekFrom::Start(offset))?;
        let mut header = [0u8; 16];
        file.read_exact(&mut header[..8])?;
        let mut size = u64::from(be32(&header[0..4]));
        let kind = [header[4], header[5], header[6], header[7]];
        let mut body = 8;
        if size == 1 {
            file.read_exact(&mut header[8..16])?;
            size = u64::from_be_bytes(header[8..16].try_into()?);
            body = 16;
        } else if size == 0 {
            size = len - offset;
        }
        if &kind == b"moov" {
            let mut bytes = vec![0u8; (size - body) as usize];
            file.read_exact(&mut bytes)?;
            moov = Some(bytes);
        } else if &kind == b"mdat" {
            faststart = moov.is_some();
        }
        offset += size.max(8);
    }
    let moov = moov.ok_or("no moov box")?;
    let mut probe = Mp4Probe {
        duration: movie_duration(&moov).ok_or("no mvhd")?,
        video: 0,
        audio: 0,
        names: Vec::new(),
        faststart,
    };
    for trak in children(&moov).filter(|(k, _)| k == b"trak") {
        let hdlr = children(trak.1)
            .find(|(k, _)| k == b"mdia")
            .and_then(|(_, mdia)| children(mdia).find(|(k, _)| k == b"hdlr"))
            .ok_or("trak without hdlr")?
            .1;
        match &hdlr[8..12] {
            b"vide" => probe.video += 1,
            b"soun" => probe.audio += 1,
            _ => {}
        }
        let name = hdlr.get(24..).unwrap_or_default();
        probe.names.push(
            String::from_utf8_lossy(name)
                .trim_end_matches('\0')
                .to_string(),
        );
    }
    Ok(probe)
}

fn movie_duration(moov: &[u8]) -> Option<f64> {
    let (_, mvhd) = children(moov).find(|(k, _)| k == b"mvhd")?;
    let (scale, duration) = if mvhd.first()? == &1 {
        (
            be32(mvhd.get(20..24)?),
            u64::from_be_bytes(mvhd.get(24..32)?.try_into().ok()?),
        )
    } else {
        (be32(mvhd.get(12..16)?), u64::from(be32(mvhd.get(16..20)?)))
    };
    Some(duration as f64 / f64::from(scale.max(1)))
}

fn children(data: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    let mut rest = data;
    std::iter::from_fn(move || {
        let size = be32(rest.get(0..4)?) as usize;
        let kind: [u8; 4] = rest.get(4..8)?.try_into().ok()?;
        let body = rest.get(8..size)?;
        rest = &rest[size.max(8)..];
        Some((kind, body))
    })
}

fn be32(bytes: &[u8]) -> u32 {
    bytes
        .get(0..4)
        .and_then(|b| b.try_into().ok())
        .map_or(0, u32::from_be_bytes)
}

fn ffprobe_duration(path: &Path) -> Option<String> {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration:stream=codec_name",
            "-of",
            "csv=p=0",
        ])
        .arg(path)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout).replace(['\r', '\n'], " ");
    let errors = String::from_utf8_lossy(&output.stderr).lines().count();
    Some(format!("[{} errors={errors}]", text.trim()))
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
