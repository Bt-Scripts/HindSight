use std::collections::HashMap;
use std::error::Error;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use hindsight_core::encode::{
    EncodedFrame, EncoderPreference, EncoderSettings, HNS_PER_SECOND, VideoEncoder, create_encoder,
    list_encoders, nal,
};
use windows::Win32::Foundation::{FILETIME, HMODULE, LUID};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_CPU_ACCESS_WRITE, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_MAP_WRITE, D3D11_MAPPED_SUBRESOURCE,
    D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
use windows::core::Interface;

const WIDTH: u32 = 1920;
const HEIGHT: u32 = 1080;
const FPS: u32 = 60;
const FRAMES: u32 = 600;
const GOP: u32 = 120;
const BITRATE_KBPS: u32 = 15_000;
const VARIANTS: u32 = 60;
const BAR_WIDTH: usize = 160;

type Res<T> = Result<T, Box<dyn Error>>;

struct Args {
    preference: EncoderPreference,
    out: PathBuf,
}

fn parse_args() -> Args {
    let mut preference = EncoderPreference::Hardware;
    let mut out = None;
    let mut iter = std::env::args().skip(1);
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--software" => preference = EncoderPreference::Software,
            "--auto" => preference = EncoderPreference::Auto,
            "--nvenc" => preference = EncoderPreference::Nvenc,
            "--out" => out = iter.next().map(PathBuf::from),
            other => eprintln!("ignoring unknown argument {other}"),
        }
    }
    let default_name = match preference {
        EncoderPreference::Software => "encode_probe_sw.h264",
        EncoderPreference::Nvenc => "encode_probe_nvenc.h264",
        _ => "encode_probe_hw.h264",
    };
    Args {
        preference,
        out: out.unwrap_or_else(|| PathBuf::from(default_name)),
    }
}

fn create_device() -> Res<(ID3D11Device, LUID, String)> {
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }?;
    let adapter = unsafe { factory.EnumAdapters1(0) }?;
    let desc = unsafe { adapter.GetDesc1() }?;
    let name_len = desc
        .Description
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(desc.Description.len());
    let name = String::from_utf16_lossy(&desc.Description[..name_len]);
    let mut device = None;
    let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
    unsafe {
        D3D11CreateDevice(
            &adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            flags,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )
    }?;
    let device = device.ok_or("D3D11CreateDevice returned no device")?;
    let multithread: ID3D11Multithread = device.cast()?;
    let _was_protected = unsafe { multithread.SetMultithreadProtected(true) };
    Ok((device, desc.AdapterLuid, name))
}

fn print_encoders(luid: LUID) {
    let encoders = list_encoders(luid);
    println!("list_encoders found {}:", encoders.len());
    for info in &encoders {
        println!(
            "  - {} | hardware={} vendor={} luid={:?} on_adapter={}",
            info.name,
            info.hardware,
            info.vendor.as_deref().unwrap_or("-"),
            info.adapter_luid.map(|l| (l.HighPart, l.LowPart)),
            info.on_adapter
        );
    }
}

fn texture_desc(usage: D3D11_USAGE, bind: u32, cpu: u32) -> D3D11_TEXTURE2D_DESC {
    D3D11_TEXTURE2D_DESC {
        Width: WIDTH,
        Height: HEIGHT,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_NV12,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: usage,
        BindFlags: bind,
        CPUAccessFlags: cpu,
        MiscFlags: 0,
    }
}

fn create_texture(device: &ID3D11Device, desc: &D3D11_TEXTURE2D_DESC) -> Res<ID3D11Texture2D> {
    let mut texture = None;
    unsafe { device.CreateTexture2D(desc, None, Some(&mut texture)) }?;
    Ok(texture.ok_or("CreateTexture2D returned nothing")?)
}

fn paint(frame: &mut [u8], pitch: usize, index: u32) {
    let (w, h) = (WIDTH as usize, HEIGHT as usize);
    let shift = index as usize * 8;
    let bar = index as usize * (w - BAR_WIDTH) / VARIANTS as usize;
    let (luma, chroma) = frame.split_at_mut(pitch * h);
    for (y, row) in luma.chunks_mut(pitch).take(h).enumerate() {
        for (x, px) in row[..w].iter_mut().enumerate() {
            let in_bar = x >= bar && x < bar + BAR_WIDTH;
            *px = if in_bar {
                235
            } else {
                16 + ((x + y / 2 + shift) % 200) as u8
            };
        }
    }
    for (y, row) in chroma.chunks_mut(pitch).take(h / 2).enumerate() {
        for (x, px) in row[..w].iter_mut().enumerate() {
            *px = if x % 2 == 0 {
                64 + ((y + shift) % 128) as u8
            } else {
                96 + ((x / 2) % 64) as u8
            };
        }
    }
}

fn build_frames(device: &ID3D11Device) -> Res<Vec<ID3D11Texture2D>> {
    let context: ID3D11DeviceContext = unsafe { device.GetImmediateContext() }?;
    let staging = create_texture(
        device,
        &texture_desc(D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_WRITE.0 as u32),
    )?;
    let target = texture_desc(D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET.0 as u32, 0);
    let rows = HEIGHT as usize * 3 / 2;
    let mut textures = Vec::with_capacity(VARIANTS as usize);
    for index in 0..VARIANTS {
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe { context.Map(&staging, 0, D3D11_MAP_WRITE, 0, Some(&mut mapped)) }?;
        let pitch = mapped.RowPitch as usize;
        let frame =
            unsafe { std::slice::from_raw_parts_mut(mapped.pData.cast::<u8>(), pitch * rows) };
        paint(frame, pitch, index);
        unsafe { context.Unmap(&staging, 0) };
        let texture = create_texture(device, &target)?;
        unsafe { context.CopyResource(&texture, &staging) };
        textures.push(texture);
    }
    unsafe { context.Flush() };
    Ok(textures)
}

fn qpc_hns() -> Res<i64> {
    let (mut counter, mut frequency) = (0i64, 0i64);
    unsafe { QueryPerformanceCounter(&mut counter) }?;
    unsafe { QueryPerformanceFrequency(&mut frequency) }?;
    Ok((i128::from(counter) * i128::from(HNS_PER_SECOND) / i128::from(frequency.max(1))) as i64)
}

fn process_cpu() -> Res<Duration> {
    let (mut created, mut exited, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    }?;
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    Ok(Duration::from_nanos((ticks(kernel) + ticks(user)) * 100))
}

#[derive(Default)]
struct Stats {
    frames_out: u64,
    bytes: u64,
    keyframes: Vec<u64>,
    idr_without_parameter_sets: u64,
    latencies: Vec<Duration>,
    unknown_pts: u64,
    out_of_order_pts: u64,
    last_pts: Option<i64>,
}

impl Stats {
    fn absorb(
        &mut self,
        frames: Vec<EncodedFrame>,
        sent: &mut HashMap<i64, Instant>,
        out: &mut impl Write,
    ) -> Res<()> {
        let now = Instant::now();
        for frame in frames {
            if frame.keyframe {
                self.keyframes.push(self.frames_out);
                let info = nal::inspect(&frame.annexb);
                if !(info.has_sps && info.has_pps) {
                    self.idr_without_parameter_sets += 1;
                }
            }
            match sent.remove(&frame.pts) {
                Some(at) => self.latencies.push(now - at),
                None => self.unknown_pts += 1,
            }
            if self.last_pts.is_some_and(|last| frame.pts <= last) {
                self.out_of_order_pts += 1;
            }
            self.last_pts = Some(frame.pts);
            self.frames_out += 1;
            self.bytes += frame.annexb.len() as u64;
            out.write_all(&frame.annexb)?;
        }
        Ok(())
    }

    fn print(&mut self, frames_in: u32, cpu: Duration, wall: Duration) {
        println!("frames in: {frames_in}, frames out: {}", self.frames_out);
        println!("keyframe positions: {:?}", self.keyframes);
        let intervals: Vec<u64> = self.keyframes.windows(2).map(|w| w[1] - w[0]).collect();
        let honoured = !intervals.is_empty() && intervals.iter().all(|&d| d == u64::from(GOP));
        println!("keyframe intervals: {intervals:?} -> GOP {GOP} honoured: {honoured}");
        println!(
            "IDR frames missing inline SPS/PPS: {}",
            self.idr_without_parameter_sets
        );
        println!(
            "pts: {} unknown, {} out of order",
            self.unknown_pts, self.out_of_order_pts
        );
        let seconds = self.frames_out as f64 / f64::from(FPS);
        let kbps = if seconds > 0.0 {
            self.bytes as f64 * 8.0 / seconds / 1000.0
        } else {
            0.0
        };
        println!(
            "bitrate: {kbps:.0} kbps (target {BITRATE_KBPS} kbps, {} bytes)",
            self.bytes
        );
        self.latencies.sort();
        let count = self.latencies.len().max(1);
        let avg = self.latencies.iter().sum::<Duration>() / count as u32;
        let p99 = self
            .latencies
            .get((count * 99 / 100).min(count - 1))
            .copied()
            .unwrap_or_default();
        let max = self.latencies.last().copied().unwrap_or_default();
        println!("encode latency: avg {avg:.2?}, p99 {p99:.2?}, max {max:.2?}");
        let cores = thread::available_parallelism().map_or(1, |n| n.get());
        let one_core = cpu.as_secs_f64() / wall.as_secs_f64() * 100.0;
        println!(
            "process CPU: {:.2?} over {:.2?} = {one_core:.1}% of one core, {:.2}% of {cores} logical CPUs",
            cpu,
            wall,
            one_core / cores as f64
        );
    }
}

fn run(
    encoder: &mut dyn VideoEncoder,
    textures: &[ID3D11Texture2D],
    settings: &EncoderSettings,
    args: &Args,
) -> Res<()> {
    let mut out = BufWriter::new(File::create(&args.out)?);
    let mut sent = HashMap::new();
    let mut stats = Stats::default();
    let interval = Duration::from_secs(1) / FPS;
    let start_pts = qpc_hns()?;
    let cpu_start = process_cpu()?;
    let wall_start = Instant::now();
    for index in 0..FRAMES {
        let due = wall_start + interval * index;
        if let Some(wait) = due.checked_duration_since(Instant::now()) {
            thread::sleep(wait);
        }
        let pts = start_pts + i64::from(index) * settings.frame_duration();
        sent.insert(pts, Instant::now());
        let texture = &textures[(index % VARIANTS) as usize];
        let frames = encoder.encode(texture, pts, false)?;
        stats.absorb(frames, &mut sent, &mut out)?;
    }
    stats.absorb(encoder.flush()?, &mut sent, &mut out)?;
    let wall = wall_start.elapsed();
    let cpu = process_cpu()?.saturating_sub(cpu_start);
    out.flush()?;
    stats.print(FRAMES, cpu, wall);
    println!("wrote {}", args.out.display());
    Ok(())
}

fn main() -> Res<()> {
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .init();
    let args = parse_args();
    let (device, luid, adapter) = create_device()?;
    println!(
        "adapter: {adapter} luid=({}, {})",
        luid.HighPart, luid.LowPart
    );
    print_encoders(luid);
    let settings = EncoderSettings {
        width: WIDTH,
        height: HEIGHT,
        fps: FPS,
        bitrate_kbps: BITRATE_KBPS,
        gop_frames: GOP,
    };
    let created = Instant::now();
    let mut encoder = match create_encoder(&device, luid, &settings, args.preference) {
        Ok(encoder) => encoder,
        Err(err) => {
            println!("no {:?} encoder: {err}", args.preference);
            return Err(err.into());
        }
    };
    println!(
        "encoder: {} (hardware={}) created in {:.0?}",
        encoder.name(),
        encoder.is_hardware(),
        created.elapsed()
    );
    let textures = build_frames(&device)?;
    run(encoder.as_mut(), &textures, &settings, &args)
}
