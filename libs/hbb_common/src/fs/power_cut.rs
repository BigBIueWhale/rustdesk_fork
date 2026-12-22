//! A drive that has forgotten, when its power comes back, what nobody had synchronized. Below a folder `power cut`, the
//! operations of this crate leave a note of what is not on the drive yet.

use std::{
    ffi::{CStr, OsStr, OsString},
    fs::File,
    os::unix::{ffi::OsStrExt, fs::MetadataExt, io::AsRawFd},
    path::{Path, PathBuf},
    sync::Mutex,
};

enum Unsynced {
    /// A new file or folder.
    Name { folder: PathBuf, name: OsString },
    Rename { folder: PathBuf, from: OsString, to: OsString, replaced: Option<(Vec<u8>, filetime::FileTime)> },
}

static NAMES: Mutex<Vec<Unsynced>> = Mutex::new(Vec::new());
static CONTENTS: Mutex<Vec<(u64, u64)>> = Mutex::new(Vec::new());

fn watched(file: &File) -> Option<PathBuf> {
    let path = std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd())).ok()?;
    path.components().any(|part| part.as_os_str() == "power cut").then_some(path)
}

fn identity(file: &File) -> (u64, u64) { file.metadata().map(|found| (found.dev(), found.ino())).unwrap_or_default() }

pub(super) fn name_is_new(folder: &File, name: &CStr) {
    let Some(folder) = watched(folder) else { return };
    NAMES.lock().unwrap().push(Unsynced::Name { folder, name: OsStr::from_bytes(name.to_bytes()).to_owned() });
}

/// Before the rename.
pub(super) fn is_renamed(folder: &File, from: &CStr, to: &CStr) {
    let Some(folder) = watched(folder) else { return };
    let name = |name: &CStr| OsStr::from_bytes(name.to_bytes()).to_owned();
    let (from, to) = (name(from), name(to));
    let old = folder.join(&to);
    let replaced = std::fs::read(&old).ok().map(|content| {
        (content, filetime::FileTime::from_last_modification_time(&std::fs::metadata(&old).unwrap()))
    });
    NAMES.lock().unwrap().push(Unsynced::Rename { folder, from, to, replaced });
}

/// The rename that was just noted has failed.
pub(super) fn is_not_renamed(folder: &File, to: &CStr) {
    let Some(at) = watched(folder) else { return };
    let mut names = NAMES.lock().unwrap();
    let failed = names.iter().rposition(|step| matches!(step, Unsynced::Rename { folder, to: name, .. }
        if *folder == at && name.as_bytes() == to.to_bytes()));
    if let Some(failed) = failed { names.remove(failed); }
}

pub(super) fn folder_is_synced(folder: &File) {
    let Some(synced) = watched(folder) else { return };
    NAMES.lock().unwrap().retain(|step| {
        let (Unsynced::Name { folder, .. } | Unsynced::Rename { folder, .. }) = step;
        *folder != synced
    });
}

pub(super) fn content_is_new(file: &File) {
    if watched(file).is_some() { CONTENTS.lock().unwrap().push(identity(file)); }
}

pub(super) fn content_is_synced(file: &File) {
    if watched(file).is_none() { return; }
    let synced = identity(file);
    CONTENTS.lock().unwrap().retain(|known| *known != synced);
}

/// Leaves of `root` what a drive would have.
pub(super) fn cut(root: &Path) {
    let mut names = NAMES.lock().unwrap();
    let (mut here, others): (Vec<_>, Vec<_>) = std::mem::take(&mut *names).into_iter().partition(|step| {
        let (Unsynced::Name { folder, .. } | Unsynced::Rename { folder, .. }) = step;
        folder.starts_with(root)
    });
    *names = others;
    let mut contents = CONTENTS.lock().unwrap();
    let mut folders = vec![root.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let found = entry.metadata().unwrap();
            if found.is_dir() { folders.push(entry.path()); continue; }
            let known = contents.len();
            contents.retain(|content| *content != (found.dev(), found.ino()));
            if contents.len() == known { continue; }
            // Some of it is there, and the time is what it was.
            let time = filetime::FileTime::from_last_modification_time(&found);
            let file = std::fs::OpenOptions::new().write(true).open(entry.path()).unwrap();
            file.set_len(found.len() / 2).unwrap();
            filetime::set_file_handle_times(&file, None, Some(time)).unwrap();
        }
    }
    while let Some(step) = here.pop() {
        match step {
            Unsynced::Name { folder, name } => {
                let path = folder.join(name);
                if std::fs::remove_file(&path).is_err() { std::fs::remove_dir_all(&path).ok(); }
            }
            Unsynced::Rename { folder, from, to, replaced } => {
                std::fs::rename(folder.join(&to), folder.join(from)).ok();
                if let Some((content, time)) = replaced {
                    std::fs::write(folder.join(&to), content).unwrap();
                    filetime::set_file_mtime(folder.join(to), time).unwrap();
                }
            }
        }
    }
}
