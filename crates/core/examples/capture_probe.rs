use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError};
use hindsight_core::capture::{PacedFrame, Pacer, PacerConfig, PacerStats, TICKS_PER_SECOND};
use hindsight_core::gpu::{Device, Nv12Texture, create_texture, texture_desc};
use windows::Win32::Foundation::FILETIME;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_STAGING,
};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

type BoxError = Box<dyn std::error::Error>;

const DEFAULT_SECONDS: u64 = 10;
const DUMP_AFTER: Duration = Duration::from_secs(1);
const RECV_TIMEOUT: Duration = Duration::from_millis(200);

struct Args {
    dump: Option<PathBuf>,
    seconds: u64,
    size: (u32, u32),
}

#[derive(Default)]
struct Consumed {
    frames: u64,
    repeated: u64,
    min_delta: Option<i64>,
    max_delta: Option<i64>,
    first_pts: Option<i64>,
    last_pts: Option<i64>,
    first_frame_after: Option<Duration>,
    dumped: Option<PathBuf>,
}

struct Nv12Image {
    width: usize,
    height: usize,
    pitch: usize,
    bytes: Vec<u8>,
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("capture_probe failed: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), BoxError> {
    let args = parse_args()?;
    let device = Arc::new(Device::for_primary_monitor()?);
    println!("adapter luid: {:#018x}", device.adapter_luid_u64());
    let cpu_start = process_cpu_100ns()?;
    let started = Instant::now();
    let mut config = PacerConfig::new(Arc::clone(&device));
    (config.output_width, config.output_height) = args.size;
    let (handle, frames) = Pacer::start(config)?;
    println!(
        "capturing primary monitor for {} s at 60 fps into {}x{} NV12",
        args.seconds, args.size.0, args.size.1
    );
    if let Some(features) = handle.session_features() {
        println!("session features: {features:?}");
    }
    let consumed = consume(&frames, &device, &args, started)?;
    let elapsed = started.elapsed();
    let stats = handle.stats();
    if let Some(err) = handle.last_capture_error() {
        println!("last capture error: {err}");
    }
    handle.stop()?;
    let cpu = process_cpu_100ns()? - cpu_start;
    report(&stats, &consumed, elapsed, cpu);
    Ok(())
}

fn parse_args() -> Result<Args, BoxError> {
    let mut args = Args {
        dump: None,
        seconds: DEFAULT_SECONDS,
        size: (1920, 1080),
    };
    let mut iter = std::env::args().skip(1);
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--dump" => args.dump = Some(iter.next().ok_or("--dump needs a path")?.into()),
            "--seconds" => args.seconds = iter.next().ok_or("--seconds needs a value")?.parse()?,
            "--size" => args.size = parse_size(&iter.next().ok_or("--size needs WxH")?)?,
            other => return Err(format!("unknown argument {other}").into()),
        }
    }
    Ok(args)
}

fn parse_size(text: &str) -> Result<(u32, u32), BoxError> {
    let (w, h) = text
        .split_once('x')
        .ok_or("size must look like 1920x1080")?;
    Ok((w.parse()?, h.parse()?))
}

fn consume(
    frames: &Receiver<PacedFrame>,
    device: &Device,
    args: &Args,
    started: Instant,
) -> Result<Consumed, BoxError> {
    let mut consumed = Consumed::default();
    let run_for = Duration::from_secs(args.seconds);
    while started.elapsed() < run_for {
        let frame = match frames.recv_timeout(RECV_TIMEOUT) {
            Ok(frame) => frame,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return Err("pacer stopped early".into()),
        };
        consumed.observe(&frame);
        consumed
            .first_frame_after
            .get_or_insert_with(|| started.elapsed());
        let want_dump = consumed.dumped.is_none() && started.elapsed() >= DUMP_AFTER;
        if let (true, Some(path)) = (want_dump, &args.dump) {
            dump_frame(device, &frame.texture, path)?;
            consumed.dumped = Some(path.clone());
        }
    }
    Ok(consumed)
}

impl Consumed {
    fn observe(&mut self, frame: &PacedFrame) {
        self.frames += 1;
        if frame.repeated {
            self.repeated += 1;
        }
        if let Some(last) = self.last_pts {
            let delta = frame.pts - last;
            self.min_delta = Some(self.min_delta.map_or(delta, |m| m.min(delta)));
            self.max_delta = Some(self.max_delta.map_or(delta, |m| m.max(delta)));
        }
        self.first_pts.get_or_insert(frame.pts);
        self.last_pts = Some(frame.pts);
    }

    fn grid_fps(&self) -> f64 {
        match (self.first_pts, self.last_pts) {
            (Some(first), Some(last)) if last > first => {
                (self.frames - 1) as f64 * TICKS_PER_SECOND as f64 / (last - first) as f64
            }
            _ => 0.0,
        }
    }
}

fn report(stats: &PacerStats, consumed: &Consumed, elapsed: Duration, cpu_100ns: i64) {
    let secs = elapsed.as_secs_f64();
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let cpu_secs = cpu_100ns as f64 / TICKS_PER_SECOND as f64;
    let one_core = cpu_secs / secs * 100.0;
    println!("wgc frames captured: {}", stats.captured);
    println!(
        "pacer: delivered {} (repeated {}, fresh {}), dropped {}, late ticks {}, skipped slots {}, pool exhausted {}",
        stats.delivered,
        stats.repeated,
        stats.delivered.saturating_sub(stats.repeated),
        stats.dropped,
        stats.late_ticks,
        stats.skipped_slots,
        stats.pool_exhausted
    );
    println!(
        "consumer: received {} (repeated {}), first frame after {:.0} ms",
        consumed.frames,
        consumed.repeated,
        consumed.first_frame_after.unwrap_or_default().as_secs_f64() * 1000.0
    );
    println!(
        "effective fps: {:.2} over the whole run, {:.2} between first and last frame",
        consumed.frames as f64 / secs,
        consumed.grid_fps()
    );
    println!(
        "pts step: min {:.3} ms, max {:.3} ms",
        to_ms(consumed.min_delta),
        to_ms(consumed.max_delta)
    );
    println!(
        "process cpu: {:.3} s over {:.2} s = {:.2}% of one core, {:.3}% of all {} cores",
        cpu_secs,
        secs,
        one_core,
        one_core / cores as f64,
        cores
    );
    println!(
        "capture errors: {}, final status: {:?}",
        stats.capture_errors, stats.status
    );
    if let Some(path) = &consumed.dumped {
        println!("dumped one frame to {}", path.display());
    }
}

fn to_ms(ticks: Option<i64>) -> f64 {
    ticks.map_or(0.0, |t| t as f64 / 10_000.0)
}

fn process_cpu_100ns() -> Result<i64, BoxError> {
    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut creation,
            &mut exit,
            &mut kernel,
            &mut user,
        )
    }?;
    Ok(filetime_100ns(kernel) + filetime_100ns(user))
}

fn filetime_100ns(ft: FILETIME) -> i64 {
    ((u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)) as i64
}

fn dump_frame(device: &Device, texture: &Nv12Texture, path: &PathBuf) -> Result<(), BoxError> {
    let image = read_nv12(device, texture)?;
    let bmp = encode_bmp(&image);
    std::fs::write(path, bmp)?;
    Ok(())
}

fn read_nv12(device: &Device, texture: &Nv12Texture) -> Result<Nv12Image, BoxError> {
    let desc = texture_desc(texture);
    let staging_desc = D3D11_TEXTURE2D_DESC {
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        MiscFlags: 0,
        ..desc
    };
    let staging = create_texture(device.d3d_device(), &staging_desc)?;
    let context = device.context();
    let _lock = device.lock();
    unsafe { context.CopyResource(&staging, &**texture) };
    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    unsafe { context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)) }?;
    let (width, height) = (desc.Width as usize, desc.Height as usize);
    let pitch = mapped.RowPitch as usize;
    let len = pitch * (height + height / 2);
    let bytes = unsafe { std::slice::from_raw_parts(mapped.pData as *const u8, len) }.to_vec();
    unsafe { context.Unmap(&staging, 0) };
    Ok(Nv12Image {
        width,
        height,
        pitch,
        bytes,
    })
}

fn yuv_to_rgb(y: u8, u: u8, v: u8) -> [u8; 3] {
    let y = (f32::from(y) - 16.0) / 219.0;
    let cb = (f32::from(u) - 128.0) / 224.0;
    let cr = (f32::from(v) - 128.0) / 224.0;
    let r = y + 1.5748 * cr;
    let g = y - 0.1873 * cb - 0.4681 * cr;
    let b = y + 1.8556 * cb;
    [r, g, b].map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8)
}

fn encode_bmp(image: &Nv12Image) -> Vec<u8> {
    let row_bytes = (image.width * 3).div_ceil(4) * 4;
    let data_len = row_bytes * image.height;
    let mut out = bmp_header(image.width, image.height, data_len);
    let uv_base = image.pitch * image.height;
    for row in (0..image.height).rev() {
        let start = out.len();
        for col in 0..image.width {
            let y = image.bytes[row * image.pitch + col];
            let uv = uv_base + (row / 2) * image.pitch + (col & !1);
            let [r, g, b] = yuv_to_rgb(y, image.bytes[uv], image.bytes[uv + 1]);
            out.extend_from_slice(&[b, g, r]);
        }
        out.resize(start + row_bytes, 0);
    }
    out
}

fn bmp_header(width: usize, height: usize, data_len: usize) -> Vec<u8> {
    let mut h = Vec::with_capacity(54 + data_len);
    h.extend_from_slice(b"BM");
    h.extend_from_slice(&((54 + data_len) as u32).to_le_bytes());
    h.extend_from_slice(&0u32.to_le_bytes());
    h.extend_from_slice(&54u32.to_le_bytes());
    h.extend_from_slice(&40u32.to_le_bytes());
    h.extend_from_slice(&(width as i32).to_le_bytes());
    h.extend_from_slice(&(height as i32).to_le_bytes());
    h.extend_from_slice(&1u16.to_le_bytes());
    h.extend_from_slice(&24u16.to_le_bytes());
    h.extend_from_slice(&0u32.to_le_bytes());
    h.extend_from_slice(&(data_len as u32).to_le_bytes());
    h.extend_from_slice(&2835i32.to_le_bytes());
    h.extend_from_slice(&2835i32.to_le_bytes());
    h.extend_from_slice(&0u32.to_le_bytes());
    h.extend_from_slice(&0u32.to_le_bytes());
    h
}
