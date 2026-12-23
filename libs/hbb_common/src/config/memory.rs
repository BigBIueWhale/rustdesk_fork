//! The settings of a program that keeps nothing: the viewer that comes as a single file and is opened on the computer
//! of somebody else. What the program would write into files lies here instead, and goes with the process.
//!
//! Only the starter of that file switches this on, before anything else. No setting, argument or variable of the
//! installed program does. A service without files would have no password after the next start, so a process has either
//! the settings of a service or none that stay.

use super::ConfigFileRead;
use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex, MutexGuard, OnceLock,
    },
    time::SystemTime,
};

struct File {
    bytes: Vec<u8>,
    changed: SystemTime,
}

#[derive(Default)]
pub(super) struct Files(BTreeMap<PathBuf, File>);

static FILES: OnceLock<Mutex<Files>> = OnceLock::new();
/// This process has looked for real files already.
static USES_REAL_FILES: AtomicBool = AtomicBool::new(false);

/// From now on, this process reads no settings from files, and writes neither settings nor logs. It has to come
/// before any setting is read, because those of the installed program would be in use otherwise. After an error, the
/// program must end.
pub fn keep_nothing() -> crate::ResultType<()> {
    if super::is_service_owned() {
        crate::bail!("a service has to keep its settings");
    }
    let require_unused = || {
        if USES_REAL_FILES.load(Ordering::SeqCst) {
            crate::bail!("the settings of this account are in use already");
        }
        Ok(())
    };
    require_unused()?;
    FILES.get_or_init(Default::default);
    // Another thread may have looked for a file in between.
    require_unused()
}

/// For everything that needs settings that stay.
pub(super) fn require_files() -> crate::ResultType<()> {
    if keeps_nothing() {
        crate::bail!("this program keeps nothing, so nobody can control this computer with it");
    }
    Ok(())
}

pub fn keeps_nothing() -> bool {
    FILES.get().is_some()
}

/// What takes the place of the files, or nothing if this process uses real ones.
pub(super) fn instead_of_files() -> Option<MutexGuard<'static, Files>> {
    if FILES.get().is_none() {
        USES_REAL_FILES.store(true, Ordering::SeqCst);
    }
    Some(FILES.get()?.lock().unwrap_or_else(|poisoned| poisoned.into_inner()))
}

pub(super) fn exists(path: &Path) -> bool {
    match instead_of_files() {
        Some(files) => files.0.contains_key(path),
        None => path.exists(),
    }
}

impl Files {
    pub(super) fn read<'a>(&self, path: &'a Path) -> io::Result<ConfigFileRead<'a>> {
        let file = self.0.get(path).ok_or(io::ErrorKind::NotFound)?;
        Ok(ConfigFileRead {
            path,
            bytes: file.bytes.clone(),
            #[cfg(target_os = "linux")]
            source: None,
        })
    }

    pub(super) fn write(&mut self, path: &Path, bytes: &[u8]) {
        self.write_at(path, bytes, SystemTime::now());
    }

    pub(super) fn write_at(&mut self, path: &Path, bytes: &[u8], changed: SystemTime) {
        self.0.insert(path.to_owned(), File { bytes: bytes.to_vec(), changed });
    }

    pub(super) fn bytes(&self, path: &Path) -> Option<Vec<u8>> {
        Some(self.0.get(path)?.bytes.clone())
    }

    pub(super) fn all(&self) -> Vec<PathBuf> {
        self.0.keys().cloned().collect()
    }

    pub(super) fn remove(&mut self, path: &Path) {
        self.0.remove(path);
    }

    pub(super) fn changed(&self, path: &Path) -> SystemTime {
        self.0.get(path).map_or(SystemTime::UNIX_EPOCH, |file| file.changed)
    }

    pub(super) fn in_folder(&self, folder: &Path) -> Vec<PathBuf> {
        self.0.keys().filter(|path| path.parent() == Some(folder)).cloned().collect()
    }
}
