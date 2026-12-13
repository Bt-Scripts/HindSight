use std::path::Path;
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use windows::Win32::Foundation::{WAIT_EVENT, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ACTION_ADDED, FILE_ACTION_MODIFIED, FILE_ACTION_REMOVED,
    FILE_ACTION_RENAMED_NEW_NAME, FILE_ACTION_RENAMED_OLD_NAME, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE, FILE_NOTIFY_CHANGE_FILE_NAME,
    FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, OPEN_EXISTING, ReadDirectoryChangesW,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Threading::{INFINITE, WaitForMultipleObjects};
use windows::core::PCWSTR;

use super::error::{LibraryError, LibraryResult, WinContext};
use super::scan::is_clip_name;
use super::win::{Event, OwnedHandle, wide_path};

pub const DEBOUNCE: Duration = Duration::from_millis(300);
const BUFFER_WORDS: usize = 16 * 1024;
const RECORD_HEADER: usize = 12;
const FILTER: FILE_NOTIFY_CHANGE = FILE_NOTIFY_CHANGE(
    FILE_NOTIFY_CHANGE_FILE_NAME.0 | FILE_NOTIFY_CHANGE_LAST_WRITE.0 | FILE_NOTIFY_CHANGE_SIZE.0,
);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LibraryEvent {
    Changed,
}

pub struct ClipWatcher {
    stop: Arc<Event>,
    thread: Option<JoinHandle<()>>,
    events: Receiver<LibraryEvent>,
}

impl ClipWatcher {
    pub fn new(dir: &Path) -> LibraryResult<ClipWatcher> {
        let directory = open_directory(dir)?;
        let io = Event::auto_reset()?;
        let stop = Arc::new(Event::manual_reset()?);
        let (sender, events) = unbounded();
        let worker = Watch {
            directory,
            io,
            stop: Arc::clone(&stop),
            sender,
        };
        let (ready_sender, ready) = bounded(1);
        let thread = thread::Builder::new()
            .name("hindsight-clip-watcher".into())
            .spawn(move || worker.run(ready_sender))
            .map_err(LibraryError::Spawn)?;
        if let Err(error) = ready.recv().unwrap_or(Err(LibraryError::Aborted)) {
            let _ = thread.join();
            return Err(error);
        }
        Ok(ClipWatcher {
            stop,
            thread: Some(thread),
            events,
        })
    }

    pub fn events(&self) -> Receiver<LibraryEvent> {
        self.events.clone()
    }
}

impl Drop for ClipWatcher {
    fn drop(&mut self) {
        let _ = self.stop.signal();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn open_directory(dir: &Path) -> LibraryResult<OwnedHandle> {
    let path = wide_path(dir);
    let handle = unsafe {
        CreateFileW(
            PCWSTR(path.as_ptr()),
            FILE_LIST_DIRECTORY.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
            None,
        )
    }
    .ctx("CreateFileW(clips folder)")?;
    Ok(OwnedHandle::new(handle))
}

enum Wake {
    Io,
    Stop,
    Timeout,
}

struct Watch {
    directory: OwnedHandle,
    io: Event,
    stop: Arc<Event>,
    sender: Sender<LibraryEvent>,
}

impl Watch {
    fn run(self, ready: Sender<LibraryResult<()>>) {
        let mut buffer = vec![0u32; BUFFER_WORDS];
        let mut overlapped = Box::new(OVERLAPPED {
            hEvent: self.io.raw(),
            ..Default::default()
        });
        let first = self.issue(&mut buffer, &mut overlapped);
        let started = first.is_ok();
        let _ = ready.send(first);
        if !started {
            return;
        }
        let mut deadline = None;
        loop {
            if !self.wait_for_io(&mut deadline) {
                self.cancel(&overlapped);
                return;
            }
            match self.completed_bytes(&overlapped) {
                Some(len) if len == 0 || batch_is_relevant(&as_bytes(&buffer, len)) => {
                    deadline = Some(Instant::now() + DEBOUNCE);
                }
                Some(_) => {}
                None => {
                    let _ = self.sender.send(LibraryEvent::Changed);
                    return;
                }
            }
            if self.issue(&mut buffer, &mut overlapped).is_err() {
                let _ = self.sender.send(LibraryEvent::Changed);
                return;
            }
        }
    }

    fn issue(&self, buffer: &mut [u32], overlapped: &mut OVERLAPPED) -> LibraryResult<()> {
        let len = u32::try_from(std::mem::size_of_val(buffer)).unwrap_or(u32::MAX);
        unsafe {
            ReadDirectoryChangesW(
                self.directory.raw(),
                buffer.as_mut_ptr().cast(),
                len,
                false,
                FILTER,
                None,
                Some(overlapped),
                None,
            )
        }
        .ctx("ReadDirectoryChangesW")
    }

    fn wait_for_io(&self, deadline: &mut Option<Instant>) -> bool {
        loop {
            match self.wait(*deadline) {
                Wake::Io => return true,
                Wake::Stop => return false,
                Wake::Timeout => {
                    *deadline = None;
                    if self.sender.send(LibraryEvent::Changed).is_err() {
                        return false;
                    }
                }
            }
        }
    }

    fn wait(&self, deadline: Option<Instant>) -> Wake {
        let timeout = deadline.map_or(INFINITE, |at| {
            let left = at.saturating_duration_since(Instant::now()).as_millis();
            u32::try_from(left).unwrap_or(INFINITE - 1)
        });
        let handles = [self.io.raw(), self.stop.raw()];
        let result = unsafe { WaitForMultipleObjects(&handles, false, timeout) };
        if result == WAIT_TIMEOUT {
            return Wake::Timeout;
        }
        let WAIT_EVENT(code) = result;
        match code.wrapping_sub(WAIT_OBJECT_0.0) {
            0 => Wake::Io,
            _ => Wake::Stop,
        }
    }

    fn completed_bytes(&self, overlapped: &OVERLAPPED) -> Option<usize> {
        let mut bytes = 0u32;
        unsafe { GetOverlappedResult(self.directory.raw(), overlapped, &mut bytes, false) }
            .ok()
            .map(|()| bytes as usize)
    }

    fn cancel(&self, overlapped: &OVERLAPPED) {
        let mut bytes = 0u32;
        unsafe {
            if CancelIoEx(self.directory.raw(), Some(overlapped)).is_ok() {
                let _ = GetOverlappedResult(self.directory.raw(), overlapped, &mut bytes, true);
            }
        }
    }
}

fn as_bytes(words: &[u32], len: usize) -> Vec<u8> {
    words
        .iter()
        .flat_map(|word| word.to_le_bytes())
        .take(len)
        .collect()
}

fn le32(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..at + 4)?;
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

pub(crate) fn notifications(buffer: &[u8]) -> Vec<(u32, String)> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while let (Some(next), Some(action), Some(len)) =
        (le32(buffer, at), le32(buffer, at + 4), le32(buffer, at + 8))
    {
        let start = at + RECORD_HEADER;
        let Some(name) = buffer.get(start..start + len as usize) else {
            break;
        };
        let units: Vec<u16> = name
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        out.push((action, String::from_utf16_lossy(&units)));
        if next == 0 {
            break;
        }
        at += next as usize;
    }
    out
}

pub(crate) fn is_relevant(action: u32, name: &str) -> bool {
    let known = [
        FILE_ACTION_ADDED,
        FILE_ACTION_REMOVED,
        FILE_ACTION_MODIFIED,
        FILE_ACTION_RENAMED_OLD_NAME,
        FILE_ACTION_RENAMED_NEW_NAME,
    ]
    .iter()
    .any(|a| a.0 == action);
    let file = name.rsplit('\\').next().unwrap_or(name);
    known && is_clip_name(file)
}

fn batch_is_relevant(buffer: &[u8]) -> bool {
    notifications(buffer)
        .iter()
        .any(|(action, name)| is_relevant(*action, name))
}

#[cfg(test)]
#[path = "watcher_tests.rs"]
mod tests;
