use std::error::Error;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Select};
use hindsight_core::audio::{
    AacEncoder, AacFrame, AscInfo, AudioCapture, AudioSource, CaptureConfig, DEFAULT_BITRATE_KBPS,
    PcmBlock, SAMPLE_RATE, TICKS_PER_SECOND, frames_to_ticks,
};
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

type Fallible<T> = Result<T, Box<dyn Error>>;

const IMPULSE_PERIOD: usize = 24_000;
const IMPULSE_OFFSET: usize = 4_800;
const IMPULSE_LEVEL: i16 = 24_000;
const IMPULSE_BLOCK_FRAMES: usize = 480;

struct Args {
    mic: bool,
    impulse: bool,
    seconds: u64,
    bitrate: u32,
    out: PathBuf,
}

fn parse_args() -> Fallible<Args> {
    let mut args = Args {
        mic: false,
        impulse: false,
        seconds: 10,
        bitrate: DEFAULT_BITRATE_KBPS,
        out: "audio_probe".into(),
    };
    let mut iter = std::env::args().skip(1);
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--mic" => args.mic = true,
            "--impulse" => args.impulse = true,
            "--seconds" => args.seconds = iter.next().ok_or("--seconds needs a value")?.parse()?,
            "--bitrate" => args.bitrate = iter.next().ok_or("--bitrate needs a value")?.parse()?,
            "--out" => args.out = iter.next().ok_or("--out needs a value")?.into(),
            other => return Err(format!(
                "unknown argument {other}; use --mic --impulse --seconds N --bitrate K --out PATH"
            )
            .into()),
        }
    }
    Ok(args)
}

struct Track {
    name: &'static str,
    capture: Option<AudioCapture>,
    receiver: Option<Receiver<PcmBlock>>,
    encoder: AacEncoder,
    asc: AscInfo,
    file: BufWriter<File>,
    blocks: u64,
    frames_in: u64,
    aac_frames: u64,
    aac_bytes: u64,
    first_pts: Option<i64>,
    next_pts: Option<i64>,
    timeline_breaks: u64,
    peak: i32,
}

impl Track {
    fn new(name: &'static str, path: PathBuf, bitrate: u32) -> Fallible<Self> {
        let encoder = AacEncoder::new(bitrate)?;
        let asc = AscInfo::parse(encoder.audio_specific_config())?;
        println!("[{name}] writing {}", path.display());
        Ok(Self {
            name,
            capture: None,
            receiver: None,
            encoder,
            asc,
            file: BufWriter::new(File::create(path)?),
            blocks: 0,
            frames_in: 0,
            aac_frames: 0,
            aac_bytes: 0,
            first_pts: None,
            next_pts: None,
            timeline_breaks: 0,
            peak: 0,
        })
    }

    fn attach(&mut self, source: AudioSource) -> Fallible<()> {
        let (capture, receiver) = AudioCapture::start(CaptureConfig::new(source))?;
        let format = capture.device_format();
        println!(
            "[{}] device mix format: {:?} {} ch {} Hz mask {:#x}",
            self.name, format.kind, format.channels, format.rate, format.channel_mask
        );
        self.capture = Some(capture);
        self.receiver = Some(receiver);
        Ok(())
    }

    fn push(&mut self, block: &PcmBlock) -> Fallible<()> {
        if self
            .next_pts
            .is_some_and(|expected| (block.pts - expected).abs() > 1)
        {
            self.timeline_breaks += 1;
        }
        self.first_pts.get_or_insert(block.pts);
        self.next_pts = Some(block.pts + block.duration());
        self.blocks += 1;
        self.frames_in += block.frames() as u64;
        self.peak = block
            .samples
            .iter()
            .fold(self.peak, |m, s| m.max(i32::from(*s).abs()));
        let frames = self.encoder.encode(block)?;
        self.write(frames)
    }

    fn write(&mut self, frames: Vec<AacFrame>) -> Fallible<()> {
        for frame in frames {
            if self.aac_frames < 3 {
                println!(
                    "[{}] aac frame {}: pts {} duration {} bytes {}",
                    self.name,
                    self.aac_frames,
                    frame.pts,
                    frame.duration,
                    frame.data.len()
                );
            }
            self.file
                .write_all(&self.asc.adts_header(frame.data.len())?)?;
            self.file.write_all(&frame.data)?;
            self.aac_frames += 1;
            self.aac_bytes += frame.data.len() as u64;
        }
        Ok(())
    }

    fn finish(&mut self) -> Fallible<()> {
        if let Some(capture) = self.capture.take() {
            print_capture_stats(self.name, &capture);
            capture.stop()?;
        }
        let leftovers: Vec<PcmBlock> = self
            .receiver
            .as_ref()
            .map(|rx| rx.try_iter().collect())
            .unwrap_or_default();
        for block in &leftovers {
            self.push(block)?;
        }
        let tail = self.encoder.flush()?;
        self.write(tail)?;
        self.file.flush()?;
        self.print_summary();
        Ok(())
    }

    fn print_summary(&self) {
        let name = self.name;
        let seconds = self.frames_in as f64 / f64::from(SAMPLE_RATE);
        let peak_db = if self.peak == 0 {
            f64::NEG_INFINITY
        } else {
            20.0 * (f64::from(self.peak) / 32_768.0).log10()
        };
        println!(
            "[{name}] timeline: {} blocks, {:.3} s of PCM, breaks between blocks {}, peak {:.1} dBFS",
            self.blocks, seconds, self.timeline_breaks, peak_db
        );
        let asc: Vec<String> = self
            .encoder
            .audio_specific_config()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let kbps = self.aac_bytes as f64 * 8.0 / seconds.max(1e-9) / 1_000.0;
        let covered = self.aac_frames * 1_024;
        println!(
            "[{name}] aac: ASC [{}] {:?}, {} frames, {} bytes ({kbps:.1} kbps at {} kbps target)",
            asc.join(" "),
            self.asc,
            self.aac_frames,
            self.aac_bytes,
            self.encoder.bitrate_kbps()
        );
        println!(
            "[{name}] aac: input {} samples, output frames cover {covered} samples (difference {}), segments {}",
            self.encoder.input_frames(),
            covered as i64 - self.encoder.input_frames() as i64,
            self.encoder.segments()
        );
        if let Some(priming) = self.encoder.priming() {
            let offset = priming
                .mf_time_offset()
                .map_or("none".to_owned(), |t| format!("{t} ticks"));
            println!(
                "[{name}] priming: first input pts {}, first output MF sample time offset {offset}, input samples consumed before first output {}",
                priming.first_input_pts, priming.input_frames_before_first_output
            );
        }
    }
}

fn print_capture_stats(name: &str, capture: &AudioCapture) {
    let s = capture.stats();
    let ms = |frames: u64| frames as f64 * 1_000.0 / f64::from(SAMPLE_RATE);
    println!(
        "[{name}] capture: packets {} (silent {}, discontinuity {}, timestamp error {}), frames sent {} ({:.3} s)",
        s.packets,
        s.silent_packets,
        s.discontinuities,
        s.timestamp_errors,
        s.frames_sent,
        ms(s.frames_sent) / 1_000.0
    );
    println!(
        "[{name}] gaps: inserted silence {:.2} ms, trimmed {:.2} ms, re-anchors {}",
        ms(s.inserted_frames),
        ms(s.trimmed_frames),
        s.reanchors
    );
    println!(
        "[{name}] drift: corrections {} (duplicated {}, dropped {}), smoothed offset {:.1} us",
        s.drift_corrections(),
        s.duplicated_frames,
        s.dropped_frames,
        s.drift_ticks as f64 / 10.0
    );
    println!(
        "[{name}] health: reopens {}, errors {}, channel overflows {}, mmcss {}",
        s.reopens, s.errors, s.overflow_blocks, s.mmcss
    );
}

fn cpu_ticks() -> Fallible<i64> {
    let mut times = [FILETIME::default(); 4];
    let [creation, exit, kernel, user] = &mut times;
    unsafe { GetProcessTimes(GetCurrentProcess(), creation, exit, kernel, user) }?;
    let ticks = |t: &FILETIME| (i64::from(t.dwHighDateTime) << 32) | i64::from(t.dwLowDateTime);
    Ok(ticks(kernel) + ticks(user))
}

fn record(tracks: &mut [Track], seconds: u64) -> Fallible<()> {
    let receivers: Vec<(usize, Receiver<PcmBlock>)> = tracks
        .iter()
        .enumerate()
        .filter_map(|(i, t)| t.receiver.clone().map(|rx| (i, rx)))
        .collect();
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let mut select = Select::new();
    for (_, rx) in &receivers {
        select.recv(rx);
    }
    while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
        let Ok(op) = select.select_timeout(remaining) else {
            break;
        };
        let (track, rx) = &receivers[op.index()];
        match op.recv(rx) {
            Ok(block) => tracks[*track].push(&block)?,
            Err(_) => return Err(format!("{} capture stopped early", tracks[*track].name).into()),
        }
    }
    Ok(())
}

fn impulse_blocks(seconds: u64) -> impl Iterator<Item = PcmBlock> {
    let total = seconds as usize * SAMPLE_RATE as usize;
    (0..total / IMPULSE_BLOCK_FRAMES).map(|b| {
        let start = b * IMPULSE_BLOCK_FRAMES;
        let samples = (start..start + IMPULSE_BLOCK_FRAMES)
            .flat_map(|n| {
                let v = if n % IMPULSE_PERIOD == IMPULSE_OFFSET {
                    IMPULSE_LEVEL
                } else {
                    0
                };
                [v, v]
            })
            .collect();
        PcmBlock {
            pts: TICKS_PER_SECOND + frames_to_ticks(start as u64),
            samples,
        }
    })
}

fn path_with(out: &Path, suffix: &str) -> PathBuf {
    let mut name = out.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn run() -> Fallible<()> {
    let args = parse_args()?;
    let cpu_start = cpu_ticks()?;
    let wall_start = Instant::now();
    let mut tracks = Vec::new();
    if args.impulse {
        let mut track = Track::new(
            "impulse",
            path_with(&args.out, "-impulse.aac"),
            args.bitrate,
        )?;
        println!("[impulse] clicks at sample {IMPULSE_OFFSET} + k * {IMPULSE_PERIOD}");
        for block in impulse_blocks(args.seconds) {
            track.push(&block)?;
        }
        tracks.push(track);
    } else {
        let mut desktop = Track::new("loopback", path_with(&args.out, ".aac"), args.bitrate)?;
        desktop.attach(AudioSource::Loopback)?;
        tracks.push(desktop);
        if args.mic {
            let mut mic = Track::new("mic", path_with(&args.out, "-mic.aac"), args.bitrate)?;
            mic.attach(AudioSource::Microphone)?;
            tracks.push(mic);
        }
        println!("capturing for {} s", args.seconds);
        record(&mut tracks, args.seconds)?;
    }
    for track in &mut tracks {
        track.finish()?;
    }
    let cpu = (cpu_ticks()? - cpu_start) as f64 / TICKS_PER_SECOND as f64;
    let wall = wall_start.elapsed().as_secs_f64();
    println!(
        "cpu time {cpu:.3} s over {wall:.3} s wall ({:.2}% of one core)",
        cpu / wall * 100.0
    );
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("audio_probe failed: {error}");
            ExitCode::FAILURE
        }
    }
}
