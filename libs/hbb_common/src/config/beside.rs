//! The settings of the viewer in a single file (see `memory`) once more in a folder beside that file, if the user asks
//! for it. Then he finds his computers again when he opens the file somewhere else.
//!
//! Whoever has the stick in his hands can read them, and so can every computer that it was in. So the folder never holds
//! a password, nor a ticket, which stands for one. What is in memory counts, and the folder follows it.
//!
//! Somebody else may have prepared a folder that is already there. It cannot switch on that sessions are recorded, the
//! start page says that it is in use, and the user can leave it as it was.

use super::{keys, memory, Config, Config2, PEERS};
use crate::ResultType;
use anyhow::anyhow;
use std::{
    fs, io,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
    time::SystemTime,
};

const FOLDER: &str = "RustDesk Viewer settings";
const LOCK: &str = "in use";
/// In the settings of a computer the password in two forms, and in the local ones the tickets.
const SECRETS: [&str; 3] = ["password_prs", "password", "tickets"];
const NOT_FROM_HERE: [&str; 3] =
    [keys::OPTION_ALLOW_AUTO_RECORD_OUTGOING, keys::OPTION_ALLOW_AUTO_RECORD_INCOMING, keys::OPTION_VIDEO_SAVE_DIRECTORY];
const MAX_BYTES: u64 = 1 << 20;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SettingsBeside {
    /// Nobody knows where the file of the viewer lies.
    Impossible,
    No,
    Yes,
    /// Another copy of the viewer writes there. This one has read them, but changes nothing.
    OfAnotherCopy,
    /// This process has the rights of an administrator, and other programs of the user could lead it to another file.
    OnlyRead,
    /// The stick is full, gone, or protected against writing.
    Failed,
}

struct File {
    name: PathBuf,
    bytes: Vec<u8>,
    changed: SystemTime,
}

struct Place {
    folder: PathBuf,
    state: SettingsBeside,
    /// As long as it is open, no other copy writes.
    lock: Option<fs::File>,
    /// Lies in the file of the lock. So a stick that comes back is not taken for another one with the same letter.
    token: String,
    /// What was there when this process began.
    before: Vec<File>,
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
    let place = place.insert(Place {
        folder: folder.join(FOLDER),
        state: SettingsBeside::No,
        lock: None,
        token: crate::uuid::Uuid::new_v4().to_string(),
        before: Vec::new(),
    });
    if place.folder.is_dir() {
        place.read();
        place.take();
    }
}

pub fn settings_beside() -> SettingsBeside {
    place().as_ref().map_or(SettingsBeside::Impossible, |place| place.state)
}

fn in_place(action: impl FnOnce(&mut Place) -> io::Result<()>) -> ResultType<()> {
    let mut place = place();
    let place = place.as_mut().ok_or_else(|| anyhow!("nobody knows where the file of the viewer lies"))?;
    if is_led_by_others() {
        return Ok(());
    }
    if let Err(err) = action(place) {
        place.failed(&err);
        return Err(err.into());
    }
    Ok(())
}

/// Begins with what is in memory now. After an error, this tries it again, also with another stick.
pub fn keep_settings_beside() -> ResultType<()> {
    in_place(|place| {
        if place.lock.is_some() && place.require_here().is_ok() {
            return place.catch_up();
        }
        place.lock = None;
        fs::create_dir_all(&place.folder)?;
        // Whatever this one holds already, for example on another stick, stays beside it.
        place.before = place.files();
        place.take();
        if place.lock.is_some() {
            place.write_all()?;
        }
        Ok(())
    })
}

/// Removes all of it from the folder.
pub fn delete_settings_beside() -> ResultType<()> {
    in_place(|place| {
        if place.lock.is_some() {
            place.require_here()?;
            place.remove_all()?;
        }
        Ok(())
    })
}

/// From here on, nothing comes into the folder, and what this process has written there goes.
pub fn leave_settings_beside() -> ResultType<()> {
    in_place(|place| {
        if place.lock.is_some() {
            place.require_here()?;
            place.restore()?;
        }
        Ok(())
    })
}

/// See `SettingsBeside::OnlyRead`.
fn is_led_by_others() -> bool {
    #[cfg(windows)]
    return super::windows_config_acl::is_split_elevated();
    #[cfg(not(windows))]
    return false;
}

/// Somebody has changed or removed this one in memory.
pub(super) fn follow(path: &Path) {
    let mut place = place();
    if let (Some(place), Some(name)) = (place.as_mut().filter(|place| place.lock.is_some()), name_of(path)) {
        let result = place.require_here().and_then(|()| match place.state {
            // The stick is back, and has missed more than this one.
            SettingsBeside::Failed => place.catch_up(),
            _ => place.write(&name),
        });
        if let Err(err) = result {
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

/// What may go there, and come from there.
fn allowed(settings: &[u8]) -> Option<String> {
    let mut settings: toml::Table = toml::from_str(std::str::from_utf8(settings).ok()?).ok()?;
    for secret in SECRETS {
        settings.remove(secret);
    }
    if let Some(options) = settings.get_mut("options").and_then(|options| options.as_table_mut()) {
        for option in NOT_FROM_HERE {
            options.remove(option);
        }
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
        if is_led_by_others() {
            self.state = SettingsBeside::OnlyRead;
            return;
        }
        let taken = open_lock(&self.folder.join(LOCK), true).and_then(|lock| {
            let Some(mut lock) = lock else {
                return Ok(None);
            };
            lock.set_len(0)?;
            lock.write_all(self.token.as_bytes())?;
            lock.sync_all()?;
            Ok(Some(lock))
        });
        match taken {
            Ok(Some(lock)) => {
                self.lock = Some(lock);
                self.state = SettingsBeside::Yes;
            }
            Ok(None) => self.state = SettingsBeside::OfAnotherCopy,
            Err(err) => self.failed(&err),
        }
    }

    /// Whether the folder is the one that this process has taken, and no other copy has taken it since.
    fn require_here(&mut self) -> io::Result<()> {
        let file = self.folder.join(LOCK);
        let mut token = String::new();
        fs::File::open(&file)?.take(64).read_to_string(&mut token)?;
        if token != self.token {
            return Err(io::Error::new(io::ErrorKind::NotFound, "this is not the folder from before"));
        }
        // A stick that was pulled out and is back has lost the lock.
        if let Some(lock) = open_lock(&file, false)? {
            self.lock = Some(lock);
        }
        Ok(())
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

    fn files(&self) -> Vec<File> {
        let file = |(name, changed): (PathBuf, _)| Some(File { bytes: fs::read(self.folder.join(&name)).ok()?, name, changed });
        self.names().into_iter().filter_map(file).collect()
    }

    fn read(&mut self) {
        self.before = self.files();
        for file in &self.before {
            match (allowed(&file.bytes), memory::instead_of_files()) {
                (Some(text), Some(mut files)) => files.write_at(&Config::path(&file.name), text.as_bytes(), file.changed),
                _ => log::error!("One of the settings beside the viewer cannot be read"),
            }
        }
    }

    fn write_all(&mut self) -> io::Result<()> {
        let files = memory::instead_of_files().map(|files| files.all()).unwrap_or_default();
        for name in files.iter().filter_map(|path| name_of(path)) {
            self.write(&name)?;
        }
        self.state = SettingsBeside::Yes;
        Ok(())
    }

    /// The same folder, after something could not be written: also what was removed meanwhile goes.
    fn catch_up(&mut self) -> io::Result<()> {
        for file in self.files() {
            // A damaged one never was in memory.
            if !memory::exists(&Config::path(&file.name)) && allowed(&file.bytes).is_some() {
                remove_file(&self.folder.join(file.name))?;
            }
        }
        self.write_all()
    }

    /// Brings one file in line with the memory.
    fn write(&self, name: &Path) -> io::Result<()> {
        let settings = memory::instead_of_files().and_then(|files| files.bytes(&Config::path(name)));
        let Some(settings) = settings else {
            return remove_file(&self.folder.join(name));
        };
        self.replace(name, allowed(&settings).ok_or(io::ErrorKind::InvalidData)?.as_bytes()).map(|_| ())
    }

    /// Whenever the stick is pulled out, there is the old one or the new one. The folder itself has to be there.
    fn replace(&self, name: &Path, bytes: &[u8]) -> io::Result<fs::File> {
        let target = self.folder.join(name);
        if name.parent() == Some(Path::new(PEERS)) {
            match fs::create_dir(self.folder.join(PEERS)) {
                Err(err) if err.kind() != io::ErrorKind::AlreadyExists => return Err(err),
                _ => {}
            }
        }
        let unfinished = target.with_extension("new");
        let mut file = fs::File::create(&unfinished)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(unfinished, &target)?;
        fs::OpenOptions::new().write(true).open(target)
    }

    /// Only what is ours. Whatever else the user has put there stays, and the folder with it.
    fn remove_all(&mut self) -> io::Result<()> {
        for (name, _) in self.names() {
            remove_file(&self.folder.join(&name))?;
            remove_file(&self.folder.join(name.with_extension("new")))?;
        }
        self.release()?;
        for folder in [self.folder.join(PEERS), self.folder.clone()] {
            fs::remove_dir(folder).ok();
        }
        Ok(())
    }

    fn release(&mut self) -> io::Result<()> {
        self.lock = None;
        self.state = SettingsBeside::No;
        remove_file(&self.folder.join(LOCK))
    }

    /// Makes it what it was when this process began.
    fn restore(&mut self) -> io::Result<()> {
        for (name, _) in self.names() {
            if !self.before.iter().any(|file| file.name == name) {
                remove_file(&self.folder.join(name))?;
            }
        }
        for file in &self.before {
            if fs::read(self.folder.join(&file.name)).ok().as_ref() != Some(&file.bytes) {
                self.replace(&file.name, &file.bytes)?.set_modified(file.changed).ok();
            }
        }
        self.release()
    }
}

fn remove_file(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// `None` if somebody has it already, be it this process.
#[cfg(windows)]
fn open_lock(path: &Path, create: bool) -> io::Result<Option<fs::File>> {
    use std::os::windows::fs::OpenOptionsExt;

    const ERROR_SHARING_VIOLATION: i32 = 32;
    const FILE_SHARE_READ: u32 = 1;
    match fs::OpenOptions::new().read(true).write(true).create(create).share_mode(FILE_SHARE_READ).open(path) {
        Err(err) if err.raw_os_error() == Some(ERROR_SHARING_VIOLATION) => Ok(None),
        file => file.map(Some),
    }
}

#[cfg(unix)]
fn open_lock(path: &Path, create: bool) -> io::Result<Option<fs::File>> {
    use std::os::unix::io::AsRawFd;

    let file = fs::OpenOptions::new().read(true).write(true).create(create).open(path)?;
    if unsafe { crate::libc::flock(file.as_raw_fd(), crate::libc::LOCK_EX | crate::libc::LOCK_NB) } == 0 {
        return Ok(Some(file));
    }
    let err = io::Error::last_os_error();
    (err.kind() == io::ErrorKind::WouldBlock).then_some(None).ok_or(err)
}

#[cfg(not(any(unix, windows)))]
fn open_lock(_: &Path, _: bool) -> io::Result<Option<fs::File>> {
    Err(io::ErrorKind::Unsupported.into())
}
