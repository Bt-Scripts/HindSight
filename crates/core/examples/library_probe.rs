use std::error::Error;
use std::f32::consts::TAU;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crossbeam_channel::Receiver;
use hindsight_core::audio::{MfRuntime, asc_from_user_data};
use hindsight_core::buffer::chunk_writer::ChunkWriter;
use hindsight_core::buffer::index::{AudioFormat, TrackId, VideoFormat};
use hindsight_core::buffer::select::select;
use hindsight_core::library::{
    ClipEntry, Player, PlayerEvent, Thumbnail, ThumbnailCache, ThumbnailReady,
    copy_file_to_clipboard, scan_clips,
};
use hindsight_core::mp4::h264::annexb_to_avcc;
use hindsight_core::mp4::{ClipPlan, write_clip};
use windows::Win32::Foundation::HWND;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{GUID, PCWSTR, w};

type Fallible<T> = Result<T, Box<dyn Error>>;

const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;
const FPS: u32 = 30;
const SECONDS: u32 = 6;
const SAMPLE_RATE: u32 = 48_000;
const FRAME_100NS: i64 = 10_000_000 / FPS as i64;
const H264_BASELINE: u32 = 66;
const VIDEO_STREAM: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const AUDIO_STREAM: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
const BAR_COLOURS: [u32; 8] = [
    0xFFFFFF, 0xFFFF00, 0x00FFFF, 0x00FF00, 0xFF00FF, 0xFF0000, 0x0000FF, 0x101010,
];

struct Args {
    dir: PathBuf,
    out: PathBuf,
    play: Option<PathBuf>,
}

fn parse_args() -> Fallible<Args> {
    let mut iter = std::env::args().skip(1);
    let dir = iter
        .next()
        .ok_or("usage: library_probe <clips dir> [--play FILE] [--out DIR]")?;
    let mut args = Args {
        dir: dir.into(),
        out: std::env::temp_dir().join("hindsight-library-probe"),
        play: None,
    };
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--play" => args.play = Some(iter.next().ok_or("--play needs a file")?.into()),
            "--out" => args.out = iter.next().ok_or("--out needs a folder")?.into(),
            other => return Err(format!("unknown argument {other}").into()),
        }
    }
    Ok(args)
}

fn main() -> Fallible<()> {
    let args = parse_args()?;
    fs::create_dir_all(&args.dir)?;
    fs::create_dir_all(&args.out)?;
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok()?;
    if scan_clips(&args.dir)?.is_empty() {
        let moov_end = args.dir.join("hindsight_test_moov_end.mp4");
        make_test_clip(&moov_end)?;
        remux_with_clip_writer(&moov_end, &args.dir.join("hindsight_test_bars.mp4"))?;
    }
    let started = Instant::now();
    let clips = scan_clips(&args.dir)?;
    println!("scanned {} clips in {:?}", clips.len(), started.elapsed());
    for clip in &clips {
        println!(
            "  {:<40} {:>8} ms  {}x{}  {} bytes",
            clip.title, clip.duration_ms, clip.width, clip.height, clip.bytes
        );
    }
    make_thumbnails(&clips, &args.out)?;
    if let Some(file) = &args.play {
        for round in 1..=2 {
            play_round(file, round)?;
        }
    }
    Ok(())
}

fn make_thumbnails(clips: &[ClipEntry], out: &Path) -> Fallible<()> {
    let started = Instant::now();
    let cache = ThumbnailCache::new(&out.join("thumbcache"))?;
    let events = cache.events();
    let queued = clips.iter().filter(|c| cache.get(&c.path).is_none());
    println!("  queued {} requests", queued.count());
    for _ in clips {
        match events.recv_timeout(Duration::from_secs(20)) {
            Ok(ThumbnailReady(path)) => {
                println!("  ready {} after {:?}", path.display(), started.elapsed())
            }
            Err(_) => break,
        }
    }
    cache.prune(clips);
    for clip in clips {
        if let Some(thumb) = cache.get(&clip.path) {
            let bmp = out.join(format!("{}.bmp", clip.title));
            write_bmp(&bmp, &thumb)?;
            println!("  wrote {}", bmp.display());
        }
    }
    Ok(())
}

fn write_bmp(path: &Path, thumb: &Thumbnail) -> Fallible<()> {
    let row = (thumb.width * 3).div_ceil(4) * 4;
    let image = row * thumb.height;
    let mut out = Vec::with_capacity(54 + image as usize);
    out.extend_from_slice(b"BM");
    for value in [54 + image, 0, 54, 40, thumb.width, thumb.height] {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&24u16.to_le_bytes());
    for value in [0u32, image, 2835, 2835, 0, 0] {
        out.extend_from_slice(&value.to_le_bytes());
    }
    for y in (0..thumb.height).rev() {
        let start = (y * thumb.stride()) as usize;
        let line = &thumb.bgra[start..start + thumb.stride() as usize];
        let mut bytes: Vec<u8> = line.chunks(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
        bytes.resize(row as usize, 0);
        out.extend_from_slice(&bytes);
    }
    fs::write(path, out)?;
    Ok(())
}

fn media_type(major: &GUID, subtype: &GUID, values: &[(&GUID, u32)]) -> Fallible<IMFMediaType> {
    let kind = unsafe { MFCreateMediaType() }?;
    unsafe {
        kind.SetGUID(&MF_MT_MAJOR_TYPE, major)?;
        kind.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        for (key, value) in values {
            kind.SetUINT32(*key, *value)?;
        }
    }
    Ok(kind)
}

fn video_type(subtype: &GUID) -> Fallible<IMFMediaType> {
    let values = [
        (&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32),
        (&MF_MT_DEFAULT_STRIDE, WIDTH * 4),
        (&MF_MT_AVG_BITRATE, 6_000_000),
        (&MF_MT_MPEG2_PROFILE, H264_BASELINE),
    ];
    let kind = media_type(&MFMediaType_Video, subtype, &values)?;
    let pack = |high: u32, low: u32| (u64::from(high) << 32) | u64::from(low);
    unsafe {
        kind.SetUINT64(&MF_MT_FRAME_SIZE, pack(WIDTH, HEIGHT))?;
        kind.SetUINT64(&MF_MT_FRAME_RATE, pack(FPS, 1))?;
        kind.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
    }
    Ok(kind)
}

fn audio_type(subtype: &GUID, input: bool) -> Fallible<IMFMediaType> {
    let rate = if input { SAMPLE_RATE * 4 } else { 24_000 };
    let values = [
        (&MF_MT_AUDIO_SAMPLES_PER_SECOND, SAMPLE_RATE),
        (&MF_MT_AUDIO_NUM_CHANNELS, 2),
        (&MF_MT_AUDIO_BITS_PER_SAMPLE, 16),
        (&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, rate),
        (&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4),
    ];
    let used = if input { 5 } else { 4 };
    media_type(&MFMediaType_Audio, subtype, &values[..used])
}

fn write_sample(writer: &IMFSinkWriter, stream: u32, bytes: &[u8], time: i64) -> Fallible<()> {
    let len = u32::try_from(bytes.len())?;
    unsafe {
        let buffer = MFCreateMemoryBuffer(len)?;
        let mut data = std::ptr::null_mut();
        buffer.Lock(&mut data, None, None)?;
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), data, bytes.len());
        buffer.Unlock()?;
        buffer.SetCurrentLength(len)?;
        let sample = MFCreateSample()?;
        sample.AddBuffer(&buffer)?;
        sample.SetSampleTime(time)?;
        sample.SetSampleDuration(FRAME_100NS)?;
        writer.WriteSample(stream, &sample)?;
    }
    Ok(())
}

fn bars_frame(frame: u32) -> Vec<u8> {
    let mut pixels = vec![0u8; (WIDTH * HEIGHT * 4) as usize];
    let shift = frame * 12;
    let box_x = (frame * 20) % (WIDTH - 160);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let bar = (((x + shift) % WIDTH) * 8 / WIDTH) as usize;
            let mut rgb = BAR_COLOURS[bar];
            if y < 48 {
                rgb = 0xFFFFFF;
            } else if y > 500 && y < 660 && x >= box_x && x < box_x + 160 {
                rgb = 0x202020;
            }
            let at = ((y * WIDTH + x) * 4) as usize;
            pixels[at..at + 4].copy_from_slice(&(rgb | 0xFF00_0000).to_le_bytes());
        }
    }
    pixels
}

fn tone_block(start: u32, frames: u32) -> Vec<u8> {
    (start..start + frames)
        .flat_map(|n| {
            let value = ((n as f32 * 440.0 * TAU / SAMPLE_RATE as f32).sin() * 6_000.0) as i16;
            let bytes = value.to_le_bytes();
            [bytes[0], bytes[1], bytes[0], bytes[1]]
        })
        .collect()
}

fn make_test_clip(path: &Path) -> Fallible<()> {
    let _runtime = MfRuntime::acquire()?;
    let url = wide(path);
    let writer = unsafe { MFCreateSinkWriterFromURL(PCWSTR(url.as_ptr()), None, None) }?;
    let video = unsafe { writer.AddStream(&video_type(&MFVideoFormat_H264)?) }?;
    unsafe { writer.SetInputMediaType(video, &video_type(&MFVideoFormat_RGB32)?, None) }?;
    let audio = unsafe { writer.AddStream(&audio_type(&MFAudioFormat_AAC, false)?) }?;
    unsafe { writer.SetInputMediaType(audio, &audio_type(&MFAudioFormat_PCM, true)?, None) }?;
    unsafe { writer.BeginWriting() }?;
    let per_frame = SAMPLE_RATE / FPS;
    for frame in 0..FPS * SECONDS {
        let time = i64::from(frame) * FRAME_100NS;
        write_sample(&writer, video, &bars_frame(frame), time)?;
        let tone = tone_block(frame * per_frame, per_frame);
        write_sample(&writer, audio, &tone, time)?;
    }
    unsafe { writer.Finalize() }?;
    println!("created {} with IMFSinkWriter", path.display());
    Ok(())
}

fn wide(path: &Path) -> Vec<u16> {
    path.to_string_lossy().encode_utf16().chain([0]).collect()
}

fn blob(reader: &IMFSourceReader, stream: u32, key: &GUID) -> Fallible<Vec<u8>> {
    let kind = unsafe { reader.GetNativeMediaType(stream, 0) }?;
    let len = unsafe { kind.GetBlobSize(key) }?;
    let mut out = vec![0u8; len as usize];
    unsafe { kind.GetBlob(key, &mut out, None) }?;
    Ok(out)
}

fn read_stream(reader: &IMFSourceReader, stream: u32) -> Fallible<Vec<(i64, u32, Vec<u8>)>> {
    let mut samples = Vec::new();
    loop {
        let (mut f, mut t, mut s) = (0u32, 0i64, None);
        unsafe { reader.ReadSample(stream, 0, None, Some(&mut f), Some(&mut t), Some(&mut s)) }?;
        let (flags, time) = (f, t);
        if let Some(sample) = s {
            let duration = u32::try_from(unsafe { sample.GetSampleDuration() }?)?;
            let buffer = unsafe { sample.ConvertToContiguousBuffer() }?;
            let (mut data, mut len) = (std::ptr::null_mut(), 0u32);
            unsafe { buffer.Lock(&mut data, None, Some(&mut len)) }?;
            let bytes = unsafe { std::slice::from_raw_parts(data, len as usize) }.to_vec();
            unsafe { buffer.Unlock() }?;
            samples.push((time, duration, bytes));
        }
        if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
            return Ok(samples);
        }
    }
}

fn remux_with_clip_writer(source: &Path, dest: &Path) -> Fallible<()> {
    let _runtime = MfRuntime::acquire()?;
    let reader = unsafe { MFCreateSourceReaderFromURL(PCWSTR(wide(source).as_ptr()), None) }?;
    let header = annexb_to_avcc(&blob(&reader, VIDEO_STREAM, &MF_MT_MPEG_SEQUENCE_HEADER)?);
    let asc = asc_from_user_data(&blob(&reader, AUDIO_STREAM, &MF_MT_USER_DATA)?)?;
    let video = VideoFormat {
        width: WIDTH,
        height: HEIGHT,
        sps: header.sps.ok_or("no SPS")?,
        pps: header.pps.ok_or("no PPS")?,
    };
    let audio = AudioFormat {
        sample_rate: SAMPLE_RATE,
        channels: 2,
        audio_specific_config: asc,
        priming_samples: 0,
    };
    let chunks = dest.with_extension("chunks");
    fs::create_dir_all(&chunks)?;
    let mut writer = ChunkWriter::create(&chunks, 1, 0, video, vec![audio])?;
    for (time, duration, bytes) in read_stream(&reader, VIDEO_STREAM)? {
        let unit = annexb_to_avcc(&bytes);
        writer.append(TrackId::Video, &unit.data_avcc, time, duration, unit.is_idr)?;
    }
    for (time, duration, bytes) in read_stream(&reader, AUDIO_STREAM)? {
        writer.append(TrackId::Audio(0), &bytes, time, duration, false)?;
    }
    let index = writer.seal()?;
    let selection = select(&[index.meta()], None, index.end_pts, 3_600)?;
    write_clip(&ClipPlan::build(&selection, &chunks)?, dest)?;
    fs::remove_dir_all(&chunks)?;
    println!("re-muxed {} through crate::mp4::write_clip", dest.display());
    Ok(())
}

fn test_window(round: u32) -> Fallible<HWND> {
    let instance = unsafe { GetModuleHandleW(None) }?;
    let title = wide(Path::new(&format!("library_probe round {round}")));
    let style = WS_OVERLAPPEDWINDOW | WS_VISIBLE | WS_CLIPCHILDREN;
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST,
            w!("STATIC"),
            PCWSTR(title.as_ptr()),
            style,
            80,
            80,
            976,
            589,
            None,
            None,
            Some(instance.into()),
            None,
        )
    }?;
    Ok(hwnd)
}

fn pump(duration: Duration, events: &Receiver<PlayerEvent>) {
    let until = Instant::now() + duration;
    let mut msg = MSG::default();
    while Instant::now() < until {
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        for event in events.try_iter() {
            println!("    event {event:?}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn report(label: &str, player: &Player) {
    let (position, duration, playing) = (player.position(), player.duration(), player.is_playing());
    let (volume, size, ended) = (player.volume(), player.native_size(), player.ended());
    println!("  {label}: {position:.2}/{duration:.2} s playing={playing} ended={ended}");
    println!("    volume={volume:.2} native={size:?}");
}

fn play_round(file: &Path, round: u32) -> Fallible<()> {
    println!("play round {round}: {}", file.display());
    let window = test_window(round)?;
    let player = Player::open(window, file)?;
    let events = player.events();
    let (width, height) = if round == 1 { (960, 540) } else { (960, 380) };
    player.set_bounds(0, 0, width, height)?;
    player.set_volume(0.4)?;
    player.play()?;
    pump(Duration::from_secs(5), &events);
    report("after 5 s", &player);
    if round == 1 {
        copy_file_to_clipboard(window, file)?;
        println!("  copied file to the clipboard");
    }
    player.seek(1.0)?;
    player.pause()?;
    pump(Duration::from_millis(600), &events);
    report("after seek+pause", &player);
    drop(player);
    unsafe { DestroyWindow(window) }?;
    pump(Duration::from_millis(200), &events);
    println!("  closed, MF refs {}", MfRuntime::active_refs());
    Ok(())
}
