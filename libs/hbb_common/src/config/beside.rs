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
    collections::HashSet,
    fs, io,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
    time::SystemTime,
};

const FOLDER: &str = "RustDesk Viewer settings";
const LOCK: &str = "in use";
const UNFINISHED: &str = "new";
/// In the settings of a computer the password in two forms and the one for its login screen, and in the local ones the tickets.
const SECRETS: [&str; 4] = ["password_prs", "password", "system_password", "tickets"];
/// Which proxy the viewer uses. Its file has a password as well.
const PROXY: &str = "_proxy";
/// In place of the password of the proxy. Nothing can open this, so the viewer says that the password has to be entered again.
/// Without it, the user name would go to the proxy with an empty one, and a few of these lock an account.
const NOT_KEPT: &str = "not kept";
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
    /// The user wants nothing of this there any more, but not all of it could be removed yet.
    StillThere,
}

/// What the user has decided. It is remembered before any file is touched, so that no error turns it into its opposite.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Wish {
    Keep,
    /// The folder is to be what it was before this process.
    Leave,
    Delete,
}

struct File {
    name: PathBuf,
    /// Nothing if it could not be read. Such a file is never touched, unless the user deletes all of them.
    bytes: Option<Vec<u8>>,
    changed: SystemTime,
}

struct Place {
    folder: PathBuf,
    state: SettingsBeside,
    wish: Wish,
    /// As long as it is open, no other copy writes.
    lock: Option<fs::File>,
    /// Lies in the file of the lock. So a stick that comes back is not taken for another one with the same letter.
    token: String,
    /// What was there before this process: the folder itself, that for the computers, and the files.
    had_folders: [bool; 2],
    before: Vec<File>,
    /// Computers that the user has removed in this process.
    removed: HashSet<PathBuf>,
}

static PLACE: Mutex<Option<Place>> = Mutex::new(None);

fn place() -> MutexGuard<'static, Option<Place>> {
    PLACE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Where the file of the viewer lies. Settings that are there already come into memory. This has to come after
/// `keep_nothing`, and before any setting is read. Without a start page nobody would see that they are kept, so then
/// `is_seen` is false, and nothing is written unless the user asks for it.
pub fn look_beside(file: &Path, is_seen: bool) {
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
        wish: Wish::Keep,
        lock: None,
        token: crate::uuid::Uuid::new_v4().to_string(),
        had_folders: [false; 2],
        before: Vec::new(),
        removed: HashSet::new(),
    });
    if place.folder.is_dir() {
        place.look();
        place.read();
        if is_seen {
            place.take();
        }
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
    let result = action(place);
    place.note(&result);
    Ok(result?)
}

/// Begins with what is in memory now. After an error, this tries it again, also with another stick.
pub fn keep_settings_beside() -> ResultType<()> {
    in_place(|place| {
        place.wish = Wish::Keep;
        if place.lock.is_some() && place.require_here().is_ok() {
            return place.catch_up();
        }
        // Whatever this one holds already, for example on another stick, stays beside it.
        place.lock = None;
        place.removed.clear();
        place.look();
        fs::create_dir_all(&place.folder)?;
        place.take();
        if place.lock.is_some() {
            place.write_all()?;
        }
        Ok(())
    })
}

/// Removes all of it from the folder.
pub fn delete_settings_beside() -> ResultType<()> {
    in_place(|place| place.follow_wish(Wish::Delete))
}

/// From here on, nothing comes into the folder, and what this process has written there goes.
pub fn leave_settings_beside() -> ResultType<()> {
    in_place(|place| place.follow_wish(Wish::Leave))
}

/// Tries once more what could not be done completely.
pub fn finish_settings_beside() -> ResultType<()> {
    in_place(|place| place.follow_wish(place.wish))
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
        if memory::exists(path) {
            place.removed.remove(&name);
        } else {
            place.removed.insert(name.clone());
        }
        let result = match (place.wish, place.state) {
            (Wish::Keep, SettingsBeside::Yes) => place.require_here().and_then(|()| place.write(&name)),
            // The stick is perhaps back, and has missed more than this one. Or it has something that is to go.
            (wish, _) => place.follow_wish(wish),
        };
        place.note(&result);
    }
}

/// The name in the folder for a file of the settings. Whatever is not known here does not leave the memory.
fn name_of(path: &Path) -> Option<PathBuf> {
    let name = path.strip_prefix(Config::path("")).ok()?;
    let known = [Config::file_("_local"), Config::file_("_default"), Config::file_(PROXY), Config2::file()];
    let is_known = known.iter().any(|file| file == path);
    let is_computer = name.parent() == Some(Path::new(PEERS)) && name.extension().map_or(false, |end| end == "toml");
    (is_known || is_computer).then(|| name.to_owned())
}

/// What may go there, and come from there.
fn allowed(name: &Path, settings: &[u8]) -> Option<String> {
    let mut settings: toml::Table = toml::from_str(std::str::from_utf8(settings).ok()?).ok()?;
    let had_password = settings.get("password").map_or(false, |password| password.as_str() != Some(""));
    for secret in SECRETS {
        settings.remove(secret);
    }
    if had_password && Config::path(name) == Config::file_(PROXY) {
        settings.insert("password".to_owned(), NOT_KEPT.into());
    }
    if let Some(options) = settings.get_mut("options").and_then(|options| options.as_table_mut()) {
        for option in NOT_FROM_HERE {
            options.remove(option);
        }
    }
    toml::to_string_pretty(&settings).ok()
}

impl Place {
    fn note(&mut self, result: &io::Result<()>) {
        if let Err(err) = result {
            log::error!("The settings beside the viewer cannot be brought in line: {err}");
            self.state = if self.wish == Wish::Keep { SettingsBeside::Failed } else { SettingsBeside::StillThere };
        }
    }

    fn follow_wish(&mut self, wish: Wish) -> io::Result<()> {
        self.wish = wish;
        // Without the lock, nothing of this process is there. Only the last step may have lost it.
        if self.lock.is_none() && self.state != SettingsBeside::StillThere {
            return Ok(());
        }
        self.require_here()?;
        match wish {
            Wish::Keep => self.catch_up(),
            Wish::Leave => self.restore(),
            Wish::Delete => self.remove_all(),
        }
    }

    /// Notes what is there before this process changes anything.
    fn look(&mut self) {
        self.had_folders = [self.folder.is_dir(), self.folder.join(PEERS).is_dir()];
        self.before = self.files();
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
            Err(err) => self.note(&Err(err)),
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

    /// All files here that have a name of ours, with their size and the time of their last change, and the unfinished ones.
    fn names(&self) -> Vec<(PathBuf, u64, SystemTime)> {
        let mut names = Vec::new();
        for (folder, before) in [(self.folder.clone(), PathBuf::new()), (self.folder.join(PEERS), PEERS.into())] {
            for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
                let name = before.join(entry.file_name());
                let is_ours = name_of(&Config::path(finished(&name))).is_some();
                if let Some(metadata) = entry.metadata().ok().filter(|metadata| is_ours && metadata.is_file()) {
                    names.push((name, metadata.len(), metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH)));
                }
            }
        }
        names
    }

    fn files(&self) -> Vec<File> {
        let file = |(name, size, changed): (PathBuf, u64, SystemTime)| {
            let is_readable = size <= MAX_BYTES && finished(&name) == name;
            let bytes = is_readable.then(|| fs::read(self.folder.join(&name)).ok()).flatten();
            File { name, bytes, changed }
        };
        self.names().into_iter().map(file).collect()
    }

    fn read(&self) {
        for file in &self.before {
            let text = file.bytes.as_ref().and_then(|bytes| allowed(&file.name, bytes));
            match (text, memory::instead_of_files()) {
                (Some(text), Some(mut files)) => files.write_at(&Config::path(&file.name), text.as_bytes(), file.changed),
                // Without this one, everything would connect directly. So the viewer has one that it cannot read either.
                (None, Some(mut files)) if Config::path(&file.name) == Config::file_(PROXY) => {
                    log::error!("The choice of the proxy beside the viewer cannot be read");
                    files.write_at(&Config::path(&file.name), b"cannot be read", file.changed);
                }
                _ => log::error!("One of the settings beside the viewer cannot be read"),
            }
        }
    }

    /// Everything that is in memory, as far as possible.
    fn write_all(&mut self) -> io::Result<()> {
        let files = memory::instead_of_files().map(|files| files.all()).unwrap_or_default();
        let mut result = Ok(());
        for name in files.iter().filter_map(|path| name_of(path)) {
            result = result.and(self.write(&name));
        }
        result?;
        self.state = SettingsBeside::Yes;
        Ok(())
    }

    /// The same folder, after something could not be written: also what the user has removed meanwhile goes.
    fn catch_up(&mut self) -> io::Result<()> {
        let removed = self.removed.iter().fold(Ok(()), |result, name| result.and(self.write(name)));
        self.write_all().and(removed)
    }

    /// Brings one file in line with the memory.
    fn write(&self, name: &Path) -> io::Result<()> {
        if self.before.iter().any(|file| file.name == name && file.bytes.is_none()) {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "there is one that cannot be read"));
        }
        let settings = memory::instead_of_files().and_then(|files| files.bytes(&Config::path(name)));
        let Some(settings) = settings else {
            return remove_file(&self.folder.join(name));
        };
        self.replace(name, allowed(name, &settings).ok_or(io::ErrorKind::InvalidData)?.as_bytes(), None)
    }

    /// Whenever the stick is pulled out, there is the old one or the new one. The folder itself has to be there.
    fn replace(&self, name: &Path, bytes: &[u8], changed: Option<SystemTime>) -> io::Result<()> {
        if name.parent() == Some(Path::new(PEERS)) {
            match fs::create_dir(self.folder.join(PEERS)) {
                Err(err) if err.kind() != io::ErrorKind::AlreadyExists => return Err(err),
                _ => {}
            }
        }
        let target = self.folder.join(name);
        let unfinished = target.with_extension(UNFINISHED);
        let write = || {
            let mut file = fs::File::create(&unfinished)?;
            file.write_all(bytes)?;
            if let Some(changed) = changed {
                file.set_modified(changed).ok();
            }
            file.sync_all()?;
            drop(file);
            fs::rename(&unfinished, &target)
        };
        write().map_err(|err| {
            fs::remove_file(&unfinished).ok();
            err
        })
    }

    /// Only what is ours. Whatever else the user has put there stays, and the folder with it.
    fn remove_all(&mut self) -> io::Result<()> {
        for (name, ..) in self.names() {
            remove_file(&self.folder.join(name))?;
        }
        self.had_folders = [false; 2];
        self.release()
    }

    /// Makes it what it was before this process.
    fn restore(&mut self) -> io::Result<()> {
        for (name, ..) in self.names() {
            if !self.before.iter().any(|file| file.name == name) {
                remove_file(&self.folder.join(name))?;
            }
        }
        for file in &self.before {
            let Some(bytes) = &file.bytes else {
                continue;
            };
            if fs::read(self.folder.join(&file.name)).ok().as_ref() != Some(bytes) {
                self.replace(&file.name, bytes, Some(file.changed))?;
            }
        }
        self.release()
    }

    /// The last step, when nothing of this process is there any more. After an error, the lock is held again, and this can
    /// be repeated.
    fn release(&mut self) -> io::Result<()> {
        let file = self.folder.join(LOCK);
        self.lock = None;
        if let Err(err) = remove_file(&file) {
            self.lock = open_lock(&file, false).ok().flatten();
            return Err(err);
        }
        self.state = SettingsBeside::No;
        // Not if there is something else in them. An empty one would be taken for a wish at the next start.
        for (folder, was_there) in [self.folder.join(PEERS), self.folder.clone()].iter().zip([self.had_folders[1], self.had_folders[0]]) {
            if !was_there {
                fs::remove_dir(folder).ok();
            }
        }
        Ok(())
    }
}

/// The name that an unfinished file is about to get, or the name itself.
fn finished(name: &Path) -> PathBuf {
    let is_unfinished = name.extension().map_or(false, |end| end == UNFINISHED);
    if is_unfinished { name.with_extension("toml") } else { name.to_owned() }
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
