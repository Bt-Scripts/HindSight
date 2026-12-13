use std::fs;

use super::*;
use crate::buffer::test_support::TempDir;

fn record(action: u32, name: &str, last: bool) -> Vec<u8> {
    let units: Vec<u16> = name.encode_utf16().collect();
    let name_len = units.len() * 2;
    let padded = (RECORD_HEADER + name_len).div_ceil(4) * 4;
    let next = if last { 0 } else { padded as u32 };
    let mut out = Vec::with_capacity(padded);
    out.extend_from_slice(&next.to_le_bytes());
    out.extend_from_slice(&action.to_le_bytes());
    out.extend_from_slice(&(name_len as u32).to_le_bytes());
    out.extend(units.iter().flat_map(|u| u.to_le_bytes()));
    out.resize(padded, 0);
    out
}

#[test]
fn parses_chained_notification_records() {
    let mut buffer = record(FILE_ACTION_RENAMED_OLD_NAME.0, "a.mp4.partial", false);
    buffer.extend(record(FILE_ACTION_RENAMED_NEW_NAME.0, "a.mp4", true));
    let parsed = notifications(&buffer);
    assert_eq!(
        parsed,
        vec![
            (FILE_ACTION_RENAMED_OLD_NAME.0, "a.mp4.partial".to_string()),
            (FILE_ACTION_RENAMED_NEW_NAME.0, "a.mp4".to_string()),
        ]
    );
    assert!(batch_is_relevant(&buffer));
}

#[test]
fn truncated_records_stop_parsing() {
    let buffer = record(FILE_ACTION_ADDED.0, "clip.mp4", true);
    assert!(notifications(&buffer[..buffer.len() - 6]).is_empty());
    assert!(notifications(&buffer[..5]).is_empty());
}

#[test]
fn partial_and_other_files_are_ignored() {
    assert!(!is_relevant(FILE_ACTION_ADDED.0, "x.mp4.partial"));
    assert!(!is_relevant(FILE_ACTION_MODIFIED.0, "x.mp4.partial"));
    assert!(!is_relevant(FILE_ACTION_ADDED.0, "thumbs.db"));
    assert!(!is_relevant(99, "x.mp4"));
    assert!(is_relevant(FILE_ACTION_REMOVED.0, "x.mp4"));
    assert!(is_relevant(FILE_ACTION_RENAMED_NEW_NAME.0, "X.MP4"));
    let only_partial = record(FILE_ACTION_ADDED.0, "x.mp4.partial", true);
    assert!(!batch_is_relevant(&only_partial));
}

#[test]
fn rename_from_partial_raises_one_debounced_change() {
    let dir = TempDir::new();
    let watcher = ClipWatcher::new(dir.path()).unwrap();
    let events = watcher.events();
    let partial = dir.path().join("clip.mp4.partial");
    fs::write(&partial, vec![1u8; 4096]).unwrap();
    fs::write(&partial, vec![2u8; 8192]).unwrap();
    assert!(events.recv_timeout(DEBOUNCE * 2).is_err());
    fs::rename(&partial, dir.path().join("clip.mp4")).unwrap();
    let first = events.recv_timeout(Duration::from_secs(3));
    assert_eq!(first, Ok(LibraryEvent::Changed));
    assert!(events.recv_timeout(DEBOUNCE * 2).is_err());
}

#[test]
fn deleting_a_clip_raises_a_change_and_drop_stops_the_thread() {
    let dir = TempDir::new();
    let clip = dir.path().join("old.mp4");
    fs::write(&clip, b"x").unwrap();
    let watcher = ClipWatcher::new(dir.path()).unwrap();
    let events = watcher.events();
    fs::remove_file(&clip).unwrap();
    assert_eq!(
        events.recv_timeout(Duration::from_secs(3)),
        Ok(LibraryEvent::Changed)
    );
    drop(watcher);
    assert!(events.recv_timeout(Duration::from_millis(50)).is_err());
}

#[test]
fn missing_folder_cannot_be_watched() {
    let dir = TempDir::new();
    assert!(ClipWatcher::new(&dir.path().join("absent")).is_err());
}
