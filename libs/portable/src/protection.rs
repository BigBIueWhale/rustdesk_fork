//! What each program here needs that comes from a folder where others can write, such as Downloads: DLLs only from
//! Windows, and no way through a redirected folder.

use std::{fs, path::Path};
use windows::Win32::{
    Foundation::{CloseHandle, HANDLE},
    System::LibraryLoader::{SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_SYSTEM32},
};

pub(super) fn search_system32_only() -> Result<(), String> {
    unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) }
        .map_err(|err| format!("SetDefaultDllDirectories failed: {err}"))
}

/// Windows can take a DLL of a side-by-side assembly, such as comctl32.dll, from "<setup>.local".
pub(super) fn refuse_dll_redirection() -> Result<(), String> {
    let mut redirection = std::env::current_exe()
        .map_err(|err| format!("failed to resolve current installer executable: {err}"))?
        .into_os_string();
    redirection.push(".local");
    match fs::symlink_metadata(&redirection) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        _ => Err(format!(
            "Setup cannot run beside \"{}\", because Windows could load changed system files from it. \
             Delete it or move the setup file, then run setup again.",
            redirection.to_string_lossy()
        )),
    }
}

pub(crate) struct HandleGuard(pub(crate) HANDLE);

impl Drop for HandleGuard {
    fn drop(&mut self) {
        unsafe {
            if !self.0.is_invalid() {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

pub(crate) fn has_reparse_point(metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

pub(crate) fn ensure_non_reparse_dir(path: &Path) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|err| format!("failed to inspect {}: {err}", path.display()))?;
    if !metadata.is_dir()
        || metadata.file_type().is_symlink()
        || crate::has_reparse_point(&metadata)
    {
        return Err(format!(
            "refusing to traverse non-directory or reparse path {}",
            path.display()
        ));
    }
    Ok(())
}

pub(crate) fn ensure_clean_parent_chain(root: &Path, path: &Path) -> Result<(), String> {
    let relative = path
        .strip_prefix(root)
        .map_err(|_| format!("payload path escapes staging dir: {}", path.display()))?;
    let mut current = root.to_path_buf();
    ensure_non_reparse_dir(&current)?;
    for component in relative.components() {
        current.push(component);
        if current == path {
            break;
        }
        ensure_non_reparse_dir(&current)?;
    }
    Ok(())
}
