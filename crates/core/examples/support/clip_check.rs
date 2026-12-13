use std::error::Error;
use std::fs;
use std::path::Path;
use std::thread;
use std::time::Instant;

use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

type Res<T> = Result<T, Box<dyn Error>>;

pub fn clip_info(path: &Path) -> Res<(f64, usize)> {
    let bytes = fs::read(path)?;
    let moov = boxes(&bytes)
        .find(|(kind, _)| kind == b"moov")
        .ok_or("no moov")?
        .1;
    let duration = mvhd_duration(moov).ok_or("no mvhd")?;
    let video = boxes(moov)
        .filter(|(kind, trak)| kind == b"trak" && handler(trak) == Some(*b"vide"))
        .count();
    Ok((duration, video))
}

fn boxes(data: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    let mut rest = data;
    std::iter::from_fn(move || {
        let size = u32::from_be_bytes(rest.get(0..4)?.try_into().ok()?) as usize;
        let kind: [u8; 4] = rest.get(4..8)?.try_into().ok()?;
        let body = rest.get(8..size)?;
        rest = &rest[size.max(8)..];
        Some((kind, body))
    })
}

fn handler(trak: &[u8]) -> Option<[u8; 4]> {
    let mdia = boxes(trak).find(|(k, _)| k == b"mdia")?.1;
    let hdlr = boxes(mdia).find(|(k, _)| k == b"hdlr")?.1;
    hdlr.get(8..12)?.try_into().ok()
}

fn mvhd_duration(moov: &[u8]) -> Option<f64> {
    let mvhd = boxes(moov).find(|(k, _)| k == b"mvhd")?.1;
    let be32 = |r: std::ops::Range<usize>| -> Option<u64> {
        Some(u64::from(u32::from_be_bytes(mvhd.get(r)?.try_into().ok()?)))
    };
    let (scale, duration) = if *mvhd.first()? == 1 {
        let wide = u64::from_be_bytes(mvhd.get(24..32)?.try_into().ok()?);
        (be32(20..24)?, wide)
    } else {
        (be32(12..16)?, be32(16..20)?)
    };
    Some(duration as f64 / scale.max(1) as f64)
}

pub struct CpuMeter {
    wall: Instant,
    cpu: i64,
}

impl CpuMeter {
    pub fn start() -> Res<Self> {
        Ok(Self {
            wall: Instant::now(),
            cpu: process_cpu_100ns()?,
        })
    }

    pub fn report(&self) -> Res<String> {
        let wall_100ns = self.wall.elapsed().as_nanos() as f64 / 100.0;
        let used = (process_cpu_100ns()? - self.cpu) as f64;
        let cores = thread::available_parallelism().map_or(1, |n| n.get()) as f64;
        Ok(format!(
            "{:.2}% of the machine ({:.1}% of one core) over {:.1}s",
            used / wall_100ns / cores * 100.0,
            used / wall_100ns * 100.0,
            self.wall.elapsed().as_secs_f64()
        ))
    }
}

fn process_cpu_100ns() -> Res<i64> {
    let filetime =
        |ft: FILETIME| ((u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)) as i64;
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
