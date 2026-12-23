//! The settings of the viewer in a single file (see `memory`) once more in a folder beside that file, if the user asks
//! for it. Then he finds his computers again when he opens the file somewhere else.
//!
//! Whoever has the stick in his hands can read them, and so can every computer that it was in. So the folder never holds
//! a password, nor a ticket, which stands for one. What is in memory counts, and the folder follows it.

use super::{memory, Config, Config2, PEERS};
use crate::ResultType;
use anyhow::anyhow;
use std::{
    fs, io,
    io::Write,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
    time::SystemTime,
};

const FOLDER: &str = "RustDesk Viewer settings";
const LOCK: &str = "in use";
/// In the settings of a computer the password in two forms, and in the local ones the tickets.
const SECRETS: [&str; 3] = ["password_prs", "password", "tickets"];
const MAX_BYTES: u64 = 1 << 20;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SettingsBeside {
    /// Nobody knows where the file of the viewer lies.
    Impossible,
    No,
    Yes,
    /// Another copy of the viewer writes there. This one has read them, but changes nothing.
    OfAnotherCopy,
    /// The stick is full, gone, or protected against writing.
    Failed,
}

struct Place {
    folder: PathBuf,
    state: SettingsBeside,
    /// As long as it is open, no other copy writes.
    lock: Option<fs::File>,
}

static PLACE: Mutex<Option<Place>> = Mutex::new(None);

fn place() -> MutexGuard<'static, Option<Place>> {
    PLACE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Where the file of the viewer lies. Settings that are there already come into memory. This has to come after
/// `keep_nothing`, and before any setting is read.
pub fn look_beside(file: &Path) {
    if !super::keeps_nothing() {
        return;
    }
    let Some(folder) = file.parent().filter(|folder| folder.is_absolute()) else {
        return;
    };
    let mut place = place();
    let place = place.insert(Place { folder: folder.join(FOLDER), state: SettingsBeside::No, lock: None });
    if place.folder.is_dir() {
        place.read();
        place.take();
    }
}

pub fn settings_beside() -> SettingsBeside {
    place().as_ref().map_or(SettingsBeside::Impossible, |place| place.state)
}

/// Begins with what is in memory now, or removes all of it from the folder.
pub fn keep_settings_beside(keep: bool) -> ResultType<()> {
    let mut place = place();
    let place = place.as_mut().ok_or_else(|| anyhow!("nobody knows where the file of the viewer lies"))?;
    if keep {
        fs::create_dir_all(&place.folder)?;
        place.take();
        if place.state == SettingsBeside::Yes {
            place.write_all();
        }
    } else if place.lock.is_some() {
        place.remove_all()?;
    }
    Ok(())
}

/// Somebody has changed or removed this one in memory.
pub(super) fn follow(path: &Path) {
    let mut place = place();
    if let (Some(place), Some(name)) = (place.as_mut().filter(|place| place.lock.is_some()), name_of(path)) {
        if place.state == SettingsBeside::Failed {
            // The stick is perhaps back, and has missed more than this one.
            place.write_all();
            place.remove_missing();
        } else if let Err(err) = place.write(&name) {
            place.failed(&err);
        }
    }
}

/// The name in the folder for a file of the settings. Whatever is not known here does not leave the memory.
fn name_of(path: &Path) -> Option<PathBuf> {
    let name = path.strip_prefix(Config::path("")).ok()?;
    let is_known = [Config::file_("_local"), Config::file_("_default"), Config2::file()].iter().any(|file| file == path);
    let is_computer = name.parent() == Some(Path::new(PEERS)) && name.extension().map_or(false, |end| end == "toml");
    (is_known || is_computer).then(|| name.to_owned())
}

fn without_secrets(settings: &[u8]) -> Option<String> {
    let mut settings: toml::Table = toml::from_str(std::str::from_utf8(settings).ok()?).ok()?;
    for secret in SECRETS {
        settings.remove(secret);
    }
    toml::to_string_pretty(&settings).ok()
}

impl Place {
    fn failed(&mut self, err: &io::Error) {
        log::error!("The settings beside the viewer cannot be written: {err}");
        self.state = SettingsBeside::Failed;
    }

    /// Nobody else writes from here on, or somebody does already.
    fn take(&mut self) {
        if self.lock.is_some() {
            return;
        }
        match lock(&self.folder.join(LOCK)) {
            Ok(Some(lock)) => {
                self.lock = Some(lock);
                self.state = SettingsBeside::Yes;
            }
            Ok(None) => self.state = SettingsBeside::OfAnotherCopy,
            Err(err) => self.failed(&err),
        }
    }

    /// All files here that have a name of ours, with the time of their last change.
    fn names(&self) -> Vec<(PathBuf, SystemTime)> {
        let mut names = Vec::new();
        for (folder, before) in [(self.folder.clone(), PathBuf::new()), (self.folder.join(PEERS), PEERS.into())] {
            for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
                let name = before.join(entry.file_name());
                let Some(metadata) = entry.metadata().ok().filter(|metadata| metadata.is_file()) else {
                    continue;
                };
                if metadata.len() <= MAX_BYTES && name_of(&Config::path(&name)).is_some() {
                    names.push((name, metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH)));
                }
            }
        }
        names
    }

    fn read(&self) {
        for (name, changed) in self.names() {
            let text = fs::read(self.folder.join(&name)).ok().and_then(|bytes| without_secrets(&bytes));
            match (text, memory::instead_of_files()) {
                (Some(text), Some(mut files)) => files.write_at(&Config::path(&name), text.as_bytes(), changed),
                _ => log::error!("One of the settings beside the viewer cannot be read"),
            }
        }
    }

    fn write_all(&mut self) {
        let files = memory::instead_of_files().map(|files| files.all()).unwrap_or_default();
        self.state = SettingsBeside::Yes;
        for name in files.iter().filter_map(|path| name_of(path)) {
            if let Err(err) = self.write(&name) {
                return self.failed(&err);
            }
        }
    }

    fn remove_missing(&mut self) {
        for (name, _) in self.names() {
            if !memory::exists(&Config::path(&name)) {
                if let Err(err) = remove_file(&self.folder.join(name)) {
                    self.failed(&err);
                }
            }
        }
    }

    /// Brings one file in line with the memory. Whenever the stick is pulled out, there is the old one or the new one.
    fn write(&self, name: &Path) -> io::Result<()> {
        let target = self.folder.join(name);
        let settings = memory::instead_of_files().and_then(|files| files.bytes(&Config::path(name)));
        let Some(settings) = settings else {
            return remove_file(&target);
        };
        let text = without_secrets(&settings).ok_or(io::ErrorKind::InvalidData)?;
        fs::create_dir_all(target.parent().unwrap_or(&self.folder))?;
        let unfinished = target.with_extension("new");
        let mut file = fs::File::create(&unfinished)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(unfinished, target)
    }

    /// Only what is ours. Whatever else the user has put there stays, and the folder with it.
    fn remove_all(&mut self) -> ResultType<()> {
        for (name, _) in self.names() {
            remove_file(&self.folder.join(&name))?;
            remove_file(&self.folder.join(name.with_extension("new")))?;
        }
        self.lock = None;
        self.state = SettingsBeside::No;
        remove_file(&self.folder.join(LOCK))?;
        for folder in [self.folder.join(PEERS), self.folder.clone()] {
            fs::remove_dir(folder).ok();
        }
        Ok(())
    }
}

fn remove_file(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// `None` if another process has it.
#[cfg(windows)]
fn lock(path: &Path) -> io::Result<Option<fs::File>> {
    use std::os::windows::fs::OpenOptionsExt;

    const ERROR_SHARING_VIOLATION: i32 = 32;
    match fs::OpenOptions::new().write(true).create(true).share_mode(0).open(path) {
        Err(err) if err.raw_os_error() == Some(ERROR_SHARING_VIOLATION) => Ok(None),
        file => file.map(Some),
    }
}

#[cfg(unix)]
fn lock(path: &Path) -> io::Result<Option<fs::File>> {
    use std::os::unix::io::AsRawFd;

    let file = fs::OpenOptions::new().write(true).create(true).open(path)?;
    if unsafe { crate::libc::flock(file.as_raw_fd(), crate::libc::LOCK_EX | crate::libc::LOCK_NB) } == 0 {
        return Ok(Some(file));
    }
    let err = io::Error::last_os_error();
    (err.kind() == io::ErrorKind::WouldBlock).then_some(None).ok_or(err)
}

#[cfg(not(any(unix, windows)))]
fn lock(_: &Path) -> io::Result<Option<fs::File>> {
    Err(io::ErrorKind::Unsupported.into())
}
