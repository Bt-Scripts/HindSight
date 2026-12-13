use std::collections::HashMap;
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::core::PWSTR;

const PATH_CAPACITY: usize = 1024;

struct ProcessHandle(HANDLE);

impl Drop for ProcessHandle {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

pub fn exe_path(pid: u32) -> Option<PathBuf> {
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let handle = ProcessHandle(handle);
    let mut buffer = vec![0u16; PATH_CAPACITY];
    let mut len = buffer.len() as u32;
    unsafe {
        QueryFullProcessImageNameW(
            handle.0,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut len,
        )
    }
    .ok()?;
    buffer.truncate(len as usize);
    Some(PathBuf::from(OsString::from_wide(&buffer)))
}

#[derive(Default)]
pub struct ExeCache {
    paths: HashMap<u32, Option<PathBuf>>,
}

impl ExeCache {
    pub fn path(&mut self, pid: u32) -> Option<PathBuf> {
        self.paths
            .entry(pid)
            .or_insert_with(|| exe_path(pid))
            .clone()
    }
}

pub fn file_name(path: &std::path::Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_process_path_is_found() {
        let path = exe_path(std::process::id()).unwrap_or_default();
        let expected = std::env::current_exe().unwrap_or_default();
        assert_eq!(file_name(&path), file_name(&expected));
        assert!(!file_name(&path).is_empty());
    }
}
