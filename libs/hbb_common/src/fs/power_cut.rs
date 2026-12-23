//! A drive that has forgotten, when its power comes back, what nobody had synchronized. Below a folder `power cut`, the
//! operations of this crate leave a note of what is not on the drive yet. In a folder `fat` there, a rename also takes the
//! size and the content of the file from the drive, see `NewName`.

use std::{
    ffi::{CStr, OsStr, OsString},
    fs::File,
    os::unix::{ffi::OsStrExt, fs::MetadataExt, io::AsRawFd},
    path::{Path, PathBuf},
    sync::{atomic::{AtomicU64, Ordering}, Mutex},
};

enum Unsynced {
    /// A new file or folder.
    Name { folder: PathBuf, name: OsString },
    Rename { folder: PathBuf, from: OsString, to: OsString, replaced: Option<(Vec<u8>, filetime::FileTime)> },
}

/// Each with the moment in which it was synchronized.
static NAMES: Mutex<Vec<(Unsynced, Option<u64>)>> = Mutex::new(Vec::new());
static CONTENTS: Mutex<Vec<((u64, u64), Option<u64>)>> = Mutex::new(Vec::new());
static CLOCK: AtomicU64 = AtomicU64::new(0);

/// Moments are counted. Nobody asks for one from long ago.
pub(super) fn now() -> u64 { CLOCK.fetch_add(1, Ordering::SeqCst) }

fn forget_old<T>(steps: &mut Vec<(T, Option<u64>)>, now: u64) {
    if steps.len() > 4000 { steps.retain(|(_, synced)| synced.map_or(true, |synced| synced + 4000 > now)); }
}

fn watched(file: &File) -> Option<PathBuf> {
    let path = std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd())).ok()?;
    path.components().any(|part| part.as_os_str() == "power cut").then_some(path)
}

fn identity(file: &File) -> (u64, u64) { file.metadata().map(|found| (found.dev(), found.ino())).unwrap_or_default() }

pub(super) fn name_is_new(folder: &File, name: &CStr) {
    let Some(folder) = watched(folder) else { return };
    NAMES.lock().unwrap().push((Unsynced::Name { folder, name: OsStr::from_bytes(name.to_bytes()).to_owned() }, None));
}

pub(super) fn is_fat(folder: &File) -> bool {
    watched(folder).map_or(false, |path| path.components().any(|part| part.as_os_str() == "fat"))
}

/// Before the rename.
pub(super) fn is_renamed(folder: &File, file: &File, from: &CStr, to: &CStr) {
    if is_fat(folder) { content_is_new(file); }
    let Some(folder) = watched(folder) else { return };
    let name = |name: &CStr| OsStr::from_bytes(name.to_bytes()).to_owned();
    let (from, to) = (name(from), name(to));
    let old = folder.join(&to);
    let replaced = std::fs::read(&old).ok().map(|content| {
        (content, filetime::FileTime::from_last_modification_time(&std::fs::metadata(&old).unwrap()))
    });
    NAMES.lock().unwrap().push((Unsynced::Rename { folder, from, to, replaced }, None));
}

/// The rename that was just noted has failed.
pub(super) fn is_not_renamed(folder: &File, to: &CStr) {
    let Some(at) = watched(folder) else { return };
    let mut names = NAMES.lock().unwrap();
    let failed = names.iter().rposition(|(step, _)| matches!(step, Unsynced::Rename { folder, to: name, .. }
        if *folder == at && name.as_bytes() == to.to_bytes()));
    if let Some(failed) = failed { names.remove(failed); }
}

pub(super) fn folder_is_synced(folder: &File) {
    let Some(synced) = watched(folder) else { return };
    let (now, mut names) = (now(), NAMES.lock().unwrap());
    for (step, synced_at) in names.iter_mut().filter(|(_, synced_at)| synced_at.is_none()) {
        let (Unsynced::Name { folder, .. } | Unsynced::Rename { folder, .. }) = step;
        if *folder == synced { *synced_at = Some(now); }
    }
    forget_old(&mut names, now);
}

pub(super) fn content_is_new(file: &File) {
    if watched(file).is_some() { CONTENTS.lock().unwrap().push((identity(file), None)); }
}

pub(super) fn content_is_synced(file: &File) {
    if watched(file).is_none() { return; }
    let (synced, now, mut contents) = (identity(file), now(), CONTENTS.lock().unwrap());
    for (_, synced_at) in contents.iter_mut().filter(|(known, synced_at)| *known == synced && synced_at.is_none()) {
        *synced_at = Some(now);
    }
    forget_old(&mut contents, now);
}

pub(super) fn drive_is_synced(folder: &File) {
    let Some(synced) = watched(folder) else { return };
    let root: PathBuf = synced.components().take_while(|part| part.as_os_str() != "power cut").collect();
    let now = now();
    for (step, synced_at) in NAMES.lock().unwrap().iter_mut().filter(|(_, synced_at)| synced_at.is_none()) {
        let (Unsynced::Name { folder, .. } | Unsynced::Rename { folder, .. }) = step;
        if folder.starts_with(&root) { *synced_at = Some(now); }
    }
    // Contents are known by their numbers only.
    let mut folders = vec![root];
    let mut contents = CONTENTS.lock().unwrap();
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let Ok(found) = entry.metadata() else { continue };
            if found.is_dir() { folders.push(entry.path()); continue; }
            for (content, synced_at) in contents.iter_mut().filter(|(_, synced_at)| synced_at.is_none()) {
                if *content == (found.dev(), found.ino()) { *synced_at = Some(now); }
            }
        }
    }
}

/// The program was killed after the moment `last`, before the drive had what was done since then. The system still has it.
pub(super) fn is_killed(root: &Path, last: u64) {
    for (step, synced_at) in NAMES.lock().unwrap().iter_mut() {
        let (Unsynced::Name { folder, .. } | Unsynced::Rename { folder, .. }) = step;
        if folder.starts_with(root) && synced_at.map_or(false, |synced_at| synced_at > last) { *synced_at = None; }
    }
}

/// Leaves of `root` what a drive would have that had done nothing after the moment `last`.
pub(super) fn cut(root: &Path, last: u64) {
    let is_lost = |synced_at: &Option<u64>| synced_at.map_or(true, |synced_at| synced_at > last);
    let mut names = NAMES.lock().unwrap();
    let (mut here, others): (Vec<_>, Vec<_>) = std::mem::take(&mut *names).into_iter().partition(|(step, _)| {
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
            let mut lost = false;
            contents.retain(|(content, synced_at)| {
                let is_this = *content == (found.dev(), found.ino());
                lost |= is_this && is_lost(synced_at);
                !is_this
            });
            if !lost { continue; }
            // Some of it is there, and the time is what it was. The size can already be right, and the rest is empty then.
            let time = filetime::FileTime::from_last_modification_time(&found);
            let file = std::fs::OpenOptions::new().write(true).open(entry.path()).unwrap();
            file.set_len(found.len() / 2).unwrap();
            if found.ino() % 2 == 0 { file.set_len(found.len()).unwrap(); }
            filetime::set_file_handle_times(&file, None, Some(time)).unwrap();
        }
    }
    while let Some((step, synced_at)) = here.pop() {
        if !is_lost(&synced_at) { continue; }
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
