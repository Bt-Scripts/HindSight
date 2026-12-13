use std::fs;
use std::io::{Cursor, Read, Seek, SeekFrom};

use super::error::LibraryError;
use super::fixtures::{HEIGHT, WIDTH, expected_duration_ms, write_synthetic_clip};
use super::probe::{probe_file, probe_reader, top_level_boxes};
use crate::buffer::test_support::TempDir;

fn faststart_bytes(audio_tracks: usize, chunks: usize) -> Vec<u8> {
    let dir = TempDir::new();
    let path = write_synthetic_clip(dir.path(), "clip.mp4", audio_tracks, chunks);
    fs::read(path).unwrap()
}

fn reorder(data: &[u8], order: &[&[u8; 4]]) -> Vec<u8> {
    let boxes = top_level_boxes(data);
    let mut out = Vec::with_capacity(data.len());
    for kind in order {
        let (_, range) = boxes.iter().find(|(k, _)| k == *kind).unwrap();
        out.extend_from_slice(&data[range.clone()]);
    }
    out
}

struct CountingReader<R> {
    inner: R,
    read: u64,
}

impl<R: Read> Read for CountingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.read += n as u64;
        Ok(n)
    }
}

impl<R: Seek> Seek for CountingReader<R> {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(pos)
    }
}

#[test]
fn faststart_clip_reports_duration_size_and_tracks() {
    let dir = TempDir::new();
    let path = write_synthetic_clip(dir.path(), "clip.mp4", 1, 3);
    let info = probe_file(&path).unwrap();
    assert_eq!(info.duration_ms, expected_duration_ms(3));
    assert_eq!((info.width, info.height), (WIDTH, HEIGHT));
    assert_eq!(info.tracks.len(), 2);
    assert!(info.tracks[0].is_video());
    assert!(info.tracks[1].is_audio());
    assert_eq!(info.tracks[0].timescale, 90_000);
    assert_eq!(info.tracks[1].timescale, 48_000);
}

#[test]
fn clip_with_two_audio_tracks_lists_three_tracks() {
    let data = faststart_bytes(2, 2);
    let info = probe_reader(&mut Cursor::new(&data)).unwrap();
    let handlers: Vec<[u8; 4]> = info.tracks.iter().map(|t| t.handler).collect();
    assert_eq!(handlers, vec![*b"vide", *b"soun", *b"soun"]);
    assert_eq!(info.duration_ms, expected_duration_ms(2));
}

#[test]
fn video_only_clip_is_supported() {
    let data = faststart_bytes(0, 4);
    let info = probe_reader(&mut Cursor::new(&data)).unwrap();
    assert_eq!(info.tracks.len(), 1);
    assert_eq!(info.duration_ms, expected_duration_ms(4));
}

#[test]
fn moov_at_end_is_found_by_seeking_box_headers() {
    let data = faststart_bytes(2, 3);
    let moved = reorder(&data, &[b"ftyp", b"mdat", b"moov"]);
    let kinds: Vec<[u8; 4]> = top_level_boxes(&moved).iter().map(|(k, _)| *k).collect();
    assert_eq!(kinds, vec![*b"ftyp", *b"mdat", *b"moov"]);
    let info = probe_reader(&mut Cursor::new(&moved)).unwrap();
    assert_eq!(info.duration_ms, expected_duration_ms(3));
    assert_eq!((info.width, info.height), (WIDTH, HEIGHT));
    assert_eq!(info.tracks.len(), 3);
}

#[test]
fn probe_skips_large_mdat_without_reading_it() {
    let data = faststart_bytes(1, 2);
    let boxes = top_level_boxes(&data);
    let moov = boxes.iter().find(|(k, _)| k == b"moov").unwrap().1.clone();
    let ftyp = boxes.iter().find(|(k, _)| k == b"ftyp").unwrap().1.clone();
    let payload = vec![0u8; 3 * 1024 * 1024];
    let mut file = data[ftyp].to_vec();
    file.extend_from_slice(&1u32.to_be_bytes());
    file.extend_from_slice(b"mdat");
    file.extend_from_slice(&(16 + payload.len() as u64).to_be_bytes());
    file.extend_from_slice(&payload);
    file.extend_from_slice(&data[moov.clone()]);
    let mut reader = CountingReader {
        inner: Cursor::new(&file),
        read: 0,
    };
    let info = probe_reader(&mut reader).unwrap();
    assert_eq!(info.tracks.len(), 2);
    assert!(reader.read < (moov.len() as u64) + 1024);
}

#[test]
fn missing_moov_is_an_error() {
    let data = faststart_bytes(0, 1);
    let without = reorder(&data, &[b"ftyp", b"mdat"]);
    let error = probe_reader(&mut Cursor::new(&without)).unwrap_err();
    assert!(matches!(error, LibraryError::Probe("no moov box")));
}

#[test]
fn truncated_moov_is_an_error_not_a_panic() {
    let data = faststart_bytes(1, 1);
    let moov_end = top_level_boxes(&data)
        .iter()
        .find(|(k, _)| k == b"moov")
        .unwrap()
        .1
        .end;
    for cut in [10usize, 40, 200, moov_end - 3] {
        let result = probe_reader(&mut Cursor::new(&data[..cut]));
        assert!(result.is_err(), "cut at {cut} should fail");
    }
}

#[test]
fn corrupt_child_sizes_are_rejected() {
    let mut data = faststart_bytes(0, 1);
    let moov = top_level_boxes(&data)
        .iter()
        .find(|(k, _)| k == b"moov")
        .unwrap()
        .1
        .clone();
    let first_child = moov.start + 8;
    data[first_child..first_child + 4].copy_from_slice(&0xFFFF_FFF0u32.to_be_bytes());
    let error = probe_reader(&mut Cursor::new(&data)).unwrap_err();
    assert!(matches!(error, LibraryError::Probe(_)));
}

#[test]
fn garbage_and_empty_inputs_fail_cleanly() {
    assert!(probe_reader(&mut Cursor::new(Vec::<u8>::new())).is_err());
    assert!(probe_reader(&mut Cursor::new(vec![0xAB; 100])).is_err());
    let missing = probe_file(std::path::Path::new("Z:\\definitely\\missing.mp4"));
    assert!(matches!(missing, Err(LibraryError::Io { .. })));
}
