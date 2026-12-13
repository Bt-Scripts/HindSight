use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use super::error::Mp4Error;
use super::head::{Head, build_head};
use super::plan::ClipPlan;
use super::tables::{CopyRun, Layout, build_layout};

pub const COPY_BUFFER_BYTES: usize = 4 * 1024 * 1024;
const PARTIAL_SUFFIX: &str = ".partial";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipStats {
    pub file_bytes: u64,
    pub duration_100ns: i64,
    pub chunks: usize,
    pub tracks: usize,
    pub video_samples: u64,
    pub audio_samples: u64,
    pub wide_tracks: usize,
}

pub fn partial_path(dest: &Path) -> PathBuf {
    let mut name: OsString = dest.as_os_str().to_owned();
    name.push(PARTIAL_SUFFIX);
    PathBuf::from(name)
}

pub fn write_clip(plan: &ClipPlan, dest: &Path) -> Result<ClipStats, Mp4Error> {
    let layout = build_layout(plan)?;
    let head = build_head(plan, &layout)?;
    let partial = partial_path(dest);
    if let Err(error) = write_partial(&partial, &head, &layout) {
        let _ = fs::remove_file(&partial);
        return Err(error);
    }
    if let Err(source) = fs::rename(&partial, dest) {
        let _ = fs::remove_file(&partial);
        return Err(Mp4Error::Io {
            path: dest.to_path_buf(),
            source,
        });
    }
    Ok(stats(plan, &layout, &head))
}

fn stats(plan: &ClipPlan, layout: &Layout, head: &Head) -> ClipStats {
    let counts = |is_video: bool| -> u64 {
        layout
            .tracks
            .iter()
            .filter(|t| (t.kind == super::tables::TrackKind::Video) == is_video)
            .map(|t| t.sizes.len() as u64)
            .sum()
    };
    ClipStats {
        file_bytes: head.bytes.len() as u64 + layout.payload_len,
        duration_100ns: plan.duration_100ns(),
        chunks: plan.chunks.len(),
        tracks: layout.tracks.len(),
        video_samples: counts(true),
        audio_samples: counts(false),
        wide_tracks: head.wide_tracks,
    }
}

fn write_partial(partial: &Path, head: &Head, layout: &Layout) -> Result<(), Mp4Error> {
    let mut file = File::create(partial).map_err(Mp4Error::io(partial))?;
    write_container(&mut file, partial, head, layout)?;
    file.sync_all().map_err(Mp4Error::io(partial))
}

pub fn write_container<W: Write>(
    out: &mut W,
    out_path: &Path,
    head: &Head,
    layout: &Layout,
) -> Result<(), Mp4Error> {
    out.write_all(&head.bytes).map_err(Mp4Error::io(out_path))?;
    let mut buffer = vec![0u8; COPY_BUFFER_BYTES];
    for run in &layout.copies {
        copy_run(run, out, out_path, &mut buffer)?;
    }
    out.flush().map_err(Mp4Error::io(out_path))
}

fn copy_run<W: Write>(
    run: &CopyRun,
    out: &mut W,
    out_path: &Path,
    buffer: &mut [u8],
) -> Result<(), Mp4Error> {
    let mut source = File::open(&run.path).map_err(Mp4Error::io(&run.path))?;
    source
        .seek(SeekFrom::Start(run.offset))
        .map_err(Mp4Error::io(&run.path))?;
    let mut remaining = run.len;
    while remaining > 0 {
        let step = usize::try_from(remaining).map_or(buffer.len(), |r| r.min(buffer.len()));
        let slice = &mut buffer[..step];
        source
            .read_exact(slice)
            .map_err(|source| short_or_io(&run.path, source))?;
        out.write_all(slice).map_err(Mp4Error::io(out_path))?;
        remaining -= step as u64;
    }
    Ok(())
}

fn short_or_io(path: &Path, source: std::io::Error) -> Mp4Error {
    if source.kind() == std::io::ErrorKind::UnexpectedEof {
        Mp4Error::ShortSource {
            path: path.to_path_buf(),
        }
    } else {
        Mp4Error::Io {
            path: path.to_path_buf(),
            source,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::test_support::TempDir;

    #[test]
    fn partial_path_appends_the_suffix_to_the_whole_name() {
        assert_eq!(
            partial_path(Path::new("out/clip.mp4")),
            PathBuf::from("out/clip.mp4.partial")
        );
    }

    #[test]
    fn copy_run_streams_exactly_the_requested_range() {
        let dir = TempDir::new();
        let path = dir.path().join("src.bin");
        let data: Vec<u8> = (0..=255u8).cycle().take(10_000).collect();
        fs::write(&path, &data).unwrap();
        let run = CopyRun {
            path,
            offset: 123,
            len: 4_000,
        };
        let mut out = Vec::new();
        let mut buffer = vec![0u8; 777];
        copy_run(&run, &mut out, Path::new("mem"), &mut buffer).unwrap();
        assert_eq!(out, &data[123..4_123]);
    }

    #[test]
    fn copy_run_reports_short_sources() {
        let dir = TempDir::new();
        let path = dir.path().join("src.bin");
        fs::write(&path, [1u8; 10]).unwrap();
        let run = CopyRun {
            path,
            offset: 5,
            len: 20,
        };
        let mut out = Vec::new();
        let mut buffer = vec![0u8; 8];
        let error = copy_run(&run, &mut out, Path::new("mem"), &mut buffer).unwrap_err();
        assert!(matches!(error, Mp4Error::ShortSource { .. }));
    }

    #[test]
    fn copy_run_reports_missing_files() {
        let dir = TempDir::new();
        let run = CopyRun {
            path: dir.path().join("missing"),
            offset: 0,
            len: 1,
        };
        let mut buffer = vec![0u8; 8];
        let error = copy_run(&run, &mut Vec::new(), Path::new("mem"), &mut buffer).unwrap_err();
        assert!(matches!(error, Mp4Error::Io { .. }));
    }
}
