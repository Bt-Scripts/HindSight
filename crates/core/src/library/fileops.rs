use std::path::{Path, PathBuf};

use windows::Win32::Foundation::WIN32_ERROR;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::UI::Shell::{
    FO_DELETE, FOF_ALLOWUNDO, FOF_NO_UI, FileOperation, IFileOperation, ILFree, IShellItem,
    SHCreateItemFromParsingName, SHFILEOPSTRUCTW, SHFileOperationW, SHOpenFolderAndSelectItems,
    SHParseDisplayName,
};
use windows::core::PCWSTR;

use super::error::{LibraryError, LibraryResult, WinContext};
use super::win::{ComScope, wide_path};

pub fn delete_to_recycle_bin(path: &Path) -> LibraryResult<()> {
    let target = existing_absolute(path)?;
    match recycle_with_file_operation(&target) {
        Ok(()) => Ok(()),
        Err(LibraryError::Aborted) => Err(LibraryError::Aborted),
        Err(_) => recycle_with_shell_function(&target),
    }
}

pub fn reveal_in_explorer(path: &Path) -> LibraryResult<()> {
    let target = existing_absolute(path)?;
    let _com = ComScope::single_threaded()?;
    let name = wide_path(&target);
    let mut pidl = std::ptr::null_mut();
    unsafe { SHParseDisplayName(PCWSTR(name.as_ptr()), None, &mut pidl, 0, None) }
        .ctx("SHParseDisplayName")?;
    let opened = unsafe { SHOpenFolderAndSelectItems(pidl, None, 0) };
    unsafe { ILFree(Some(pidl)) };
    opened.ctx("SHOpenFolderAndSelectItems")
}

pub(crate) fn existing_absolute(path: &Path) -> LibraryResult<PathBuf> {
    let absolute = std::path::absolute(path).map_err(LibraryError::io(path))?;
    match absolute.try_exists() {
        Ok(true) => Ok(absolute),
        Ok(false) => Err(LibraryError::Io {
            path: absolute,
            source: std::io::ErrorKind::NotFound.into(),
        }),
        Err(source) => Err(LibraryError::Io {
            path: absolute,
            source,
        }),
    }
}

fn recycle_with_file_operation(path: &Path) -> LibraryResult<()> {
    let _com = ComScope::single_threaded()?;
    let name = wide_path(path);
    unsafe {
        let operation: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)
            .ctx("CoCreateInstance(FileOperation)")?;
        operation
            .SetOperationFlags(FOF_ALLOWUNDO | FOF_NO_UI)
            .ctx("SetOperationFlags")?;
        let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None)
            .ctx("SHCreateItemFromParsingName")?;
        operation.DeleteItem(&item, None).ctx("DeleteItem")?;
        operation.PerformOperations().ctx("PerformOperations")?;
        if operation
            .GetAnyOperationsAborted()
            .ctx("GetAnyOperationsAborted")?
            .as_bool()
        {
            return Err(LibraryError::Aborted);
        }
    }
    Ok(())
}

fn recycle_with_shell_function(path: &Path) -> LibraryResult<()> {
    let mut from = wide_path(path);
    from.push(0);
    let mut operation = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NO_UI).0 as u16,
        ..Default::default()
    };
    let code = unsafe { SHFileOperationW(&mut operation) };
    if code != 0 {
        return Err(LibraryError::Windows {
            context: "SHFileOperationW",
            source: WIN32_ERROR(code as u32).to_hresult().into(),
        });
    }
    if operation.fAnyOperationsAborted.as_bool() {
        return Err(LibraryError::Aborted);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::test_support::TempDir;

    #[test]
    fn missing_files_are_reported_before_touching_the_shell() {
        let dir = TempDir::new();
        let missing = dir.path().join("gone.mp4");
        assert!(matches!(
            delete_to_recycle_bin(&missing),
            Err(LibraryError::Io { .. })
        ));
        assert!(matches!(
            reveal_in_explorer(&missing),
            Err(LibraryError::Io { .. })
        ));
    }

    #[test]
    #[ignore = "opens an Explorer window"]
    fn reveal_opens_explorer_on_the_test_binary() {
        reveal_in_explorer(&std::env::current_exe().unwrap()).unwrap();
    }

    #[test]
    #[ignore = "moves a scratch file to the Recycle Bin"]
    fn shell_function_fallback_recycles_a_file() {
        let dir = TempDir::new();
        let file = dir.path().join("hindsight-recycle-fallback.mp4");
        std::fs::write(&file, b"x").unwrap();
        recycle_with_shell_function(&file).unwrap();
        assert!(!file.exists());
    }

    #[test]
    fn relative_paths_become_absolute() {
        let resolved = existing_absolute(Path::new(".")).unwrap();
        assert!(resolved.is_absolute());
    }
}
