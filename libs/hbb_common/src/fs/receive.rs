//! Receiving one file.
//!
//! It is written to a part beside its destination, `<name>.<key>.rustdesk.part`, and renamed when it
//! is complete. The key stands for what the sender states about the file, so that an interrupted
//! transfer finds its part again.
//!
//! The receiver may be root, and another account may be able to change the destination directory at
//! any moment. That account must not lead the receiver to another place:
//!
//! * The directory is opened once, see `open_folder`. Everything else is relative to it.
//! * The part is created exclusively and only written through its descriptor. Who can exchange its
//!   name can, by the same permission, exchange the finished file, so this gives nothing new. The
//!   rename does not follow links either, and afterwards the name has to be the received file.
//! * A part is only continued if it has one name and the owner that new files have here, and the
//!   sender compares a hash of its content.
//!
//! The part has the permissions of any new file of this user, because the finished file has them. A file
//! that replaces one of this user gets the permissions of that one.
//!
//! A complete file gets its name only when its content is on the drive. So after a power failure, a file
//! that has its name has its content. To write the content of each file to the drive separately takes
//! longer than to transfer a small file. So some files wait for each other, see `Group`. A power failure
//! loses the names of the last group. The sender starts so much earlier when it sends again.

use super::{folder::NewName, FileDigest, Folder};
use crate::{log, sha2::{Digest, Sha256}};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
    sync::atomic::{AtomicBool, Ordering},
};

const PART_SUFFIX: &str = ".rustdesk.part";
/// Parts that nobody has continued for this long are removed.
const PART_LIFETIME: Duration = Duration::from_secs(14 * 24 * 60 * 60);
/// How long the search for them may take. A directory can have millions of names, on a slow network, and
/// another account can fill one that all may write to.
const CLEANING_TIME: Duration = Duration::from_secs(1);

/// Where a file goes: `name` as the sender calls it, below `base`, which the user has selected. For a
/// single file `name` is empty and `base` is the whole path.
#[derive(Clone, Debug)]
pub(super) struct Target {
    pub(super) base: PathBuf,
    pub(super) name: String,
    /// The drive that had `base` when the job began. If it is gone, a directory of another drive with this
    /// path is not where the user wants his files.
    pub(super) drive: Option<u64>,
    /// The connection of the job, see `Lease`.
    pub(super) connection: i32,
    /// When a job began that goes on without its user. What has changed here since then is not replaced.
    pub(super) since: Option<SystemTime>,
}

impl Target {
    /// Whether the user cannot have meant this file when he agreed to replace what is here.
    pub(super) fn protects(&self, existing: &Existing) -> bool {
        self.since.map_or(false, |since| existing.is_newer_than(since))
    }

    /// Links are only followed above and in `base`.
    fn open(&self, create: bool) -> io::Result<(Folder, OsString)> {
        let missing = || io::Error::new(io::ErrorKind::InvalidInput, "the destination has no file name");
        let none = Path::new("");
        let name = Path::new(&self.name);
        let (selected, below, file) = if self.name.is_empty() {
            (self.base.parent().unwrap_or(none), none, self.base.file_name())
        } else {
            (self.base.as_path(), name.parent().unwrap_or(none), name.file_name())
        };
        Ok((Folder::open(selected, below, create, self.drive)?, file.ok_or_else(missing)?.to_owned()))
    }
}

/// What a received file would replace.
pub(super) struct Existing {
    pub(super) size: u64,
    pub(super) modified: u64,
    /// When it was changed or came here.
    pub(super) touched: Option<SystemTime>,
    /// The permissions, if it is a file of this user on Unix.
    pub(super) mode: Option<u32>,
}

impl Existing {
    /// Whether it is what the sender describes. FAT stores times since 1980 in steps of two seconds.
    pub(super) fn is_like(&self, file: &FileDigest) -> bool {
        const FAT_BEGINS: u64 = 315_532_800;
        self.size == file.size && (self.modified == file.modified
            || self.modified >= FAT_BEGINS && self.modified % 2 == 0 && self.modified + 1 == file.modified)
    }

    fn is_newer_than(&self, time: SystemTime) -> bool { self.touched.map_or(true, |touched| touched > time) }
}

/// The name for a file that finds its own one taken.
fn other_name(name: &OsStr, number: usize) -> OsString {
    let name = name.to_string_lossy();
    let (stem, extension) = match name.rfind('.') {
        Some(dot) if dot > 0 => name.split_at(dot),
        _ => (&*name, ""),
    };
    let ending = format!(" ({number}){extension}");
    let mut stem = stem.to_owned();
    while stem.len() + ending.len() > 240 && !stem.is_empty() { stem.pop(); }
    format!("{stem}{ending}").into()
}

fn part_name(name: &OsStr, key: &str) -> OsString {
    // The key covers the whole name. The rest is for people, and for filesystems that refuse one of
    // its characters: so they do that now and not after the whole file has arrived.
    let mut shown = name.to_string_lossy().into_owned();
    while shown.len() > 180 { shown.pop(); }
    format!("{shown}.{key}{PART_SUFFIX}").into()
}

pub(super) fn random_part_name(name: &OsStr) -> OsString {
    part_name(name, &crate::uuid::Uuid::new_v4().simple().to_string()[..16])
}

fn part_key(name: &OsStr, digest: &FileDigest) -> String {
    let mut hash = Sha256::new();
    hash.update(name.to_string_lossy().as_bytes());
    hash.update(digest.size.to_le_bytes());
    hash.update(digest.modified.to_le_bytes());
    format!("{:x}", hash.finalize())[..16].to_owned()
}

fn is_part_name(name: &OsStr) -> bool {
    name.to_str().and_then(|name| name.strip_suffix(PART_SUFFIX)).and_then(|name| name.rsplit_once('.'))
        .is_some_and(|(_, key)| key.len() == 16 && key.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

#[cfg(target_os = "linux")]
fn is_old_container_name(name: &OsStr) -> bool {
    name.to_str().and_then(|name| name.strip_prefix(".rustdesk-receive-"))
        .is_some_and(|id| id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

/// The part of an earlier attempt.
enum Earlier {
    /// It can be continued: nobody writes it, and no other account can have put it there.
    Free(File),
    InUse,
    Nothing,
}

fn find_saved(folder: &Folder, part: &OsStr) -> Earlier {
    match folder.open_file(part) {
        Ok(file) if !folder.is_own(&file) => Earlier::Nothing,
        Ok(file) => if super::try_lock(&file) { Earlier::Free(file) } else { Earlier::InUse },
        Err(error) => {
            // Windows refuses to open what somebody writes. There can be many of them.
            const ERROR_SHARING_VIOLATION: i32 = 32;
            if cfg!(windows) && error.raw_os_error() == Some(ERROR_SHARING_VIOLATION) { return Earlier::InUse; }
            if error.kind() != io::ErrorKind::NotFound {
                log::warn!("cannot open an earlier part of a received file: {error}");
            }
            Earlier::Nothing
        }
    }
}

fn open_saved(folder: &Folder, part: &OsStr) -> Option<File> {
    match find_saved(folder, part) {
        Earlier::Free(file) => Some(file),
        Earlier::InUse | Earlier::Nothing => None,
    }
}

/// Whoever opens a part to look at it has it for that moment. Whoever wants to go on with it waits for this, instead of
/// believing that it is gone.
static LOOKING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// A part that a job of this process writes. The connection of that job can be lost without a notice, and the
/// sender connects again. Then the new job asks for the part, and the old one lets go at its next tick, see
/// `TransferJob::tick`. A job that writes meanwhile is alive and keeps it.
#[derive(Debug)]
struct Lease {
    folder: (u64, u64),
    part: OsString,
    /// Jobs of the same connection live and die together, so they never ask each other.
    connection: i32,
    /// What the user has selected.
    base: PathBuf,
    state: std::sync::Mutex<LeaseState>,
}

/// The names that the jobs of a connection give to files below a folder.
struct Named {
    connection: i32,
    base: PathBuf,
    begun: u64,
    given: u64,
}

static NAMED: std::sync::Mutex<Vec<Named>> = std::sync::Mutex::new(Vec::new());

fn note_names(lease: &Lease, note: impl FnOnce(&mut Named)) {
    let mut named = NAMED.lock().unwrap();
    let known = named.iter().position(|named| named.connection == lease.connection && named.base == lease.base);
    let index = known.unwrap_or_else(|| {
        named.push(Named { connection: lease.connection, base: lease.base.clone(), begun: 0, given: 0 });
        named.len() - 1
    });
    note(&mut named[index]);
}

/// How many names jobs of other connections have given below `base`. None while one of them gives another.
pub(super) fn named_by_others(connection: i32, base: &Path) -> Option<u64> {
    let named = NAMED.lock().unwrap();
    let others = named.iter().filter(|other| other.connection != connection
        && (other.base.starts_with(base) || base.starts_with(&other.base)));
    others.map(|other| (other.begun == other.given).then_some(other.given)).sum()
}

#[derive(Debug)]
struct LeaseState {
    used: Instant,
    claim: Claim,
    /// How many operations of the drive need the part, also after the end of its job. Nobody can have it meanwhile.
    works: usize,
    /// Since when none does.
    free_since: Instant,
}

/// An operation of the drive with the part of a file.
#[derive(Debug)]
struct Work(std::sync::Arc<Lease>);

impl Work {
    fn begin(lease: &std::sync::Arc<Lease>) -> Self {
        lease.state.lock().unwrap().works += 1;
        Self(lease.clone())
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap();
        state.works -= 1;
        state.free_since = Instant::now();
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Claim {
    None,
    /// Another job waits for the part.
    Asked,
    /// The job that had the part does not touch it any more.
    Given,
}

static LEASES: std::sync::Mutex<Vec<std::sync::Weak<Lease>>> = std::sync::Mutex::new(Vec::new());

/// A job that has written nothing for this long can be a dead one.
const IDLE: Duration = if cfg!(test) { Duration::from_millis(20) } else { Duration::from_secs(2) };
/// How long a new job waits for the part of another one. Then it starts from the beginning.
pub(super) const PATIENCE: Duration = Duration::from_millis(IDLE.as_millis() as u64 * 3);

impl Lease {
    fn new(folder: &Folder, part: &OsStr, target: &Target) -> std::sync::Arc<Self> {
        let lease = std::sync::Arc::new(Self {
            folder: folder.identity().unwrap_or_default(),
            part: part.to_owned(),
            connection: target.connection,
            base: target.base.clone(),
            state: std::sync::Mutex::new(LeaseState { used: Instant::now(), claim: Claim::None, works: 0,
                free_since: Instant::now() }),
        });
        let mut leases = LEASES.lock().unwrap();
        leases.retain(|lease| lease.strong_count() > 0);
        leases.push(std::sync::Arc::downgrade(&lease));
        lease
    }

    fn find(folder: &Folder, part: &OsStr) -> Option<std::sync::Arc<Self>> {
        let folder = folder.identity().ok()?;
        LEASES.lock().unwrap().iter().filter_map(std::sync::Weak::upgrade)
            .find(|lease| lease.folder == folder && lease.part == part)
    }

    /// Whether the part can become free for a job of `connection`, which has waited since then. If that job does not wait
    /// any longer, the one that has the part keeps it.
    fn ask(&self, connection: i32, waits_since: Option<Instant>) -> bool {
        if self.connection == connection { return false; }
        let mut state = self.state.lock().unwrap();
        // While the drive works, nobody could let go.
        let may_wait = waits_since.map_or(false, |since| {
            state.works > 0 || since.max(state.free_since).elapsed() < PATIENCE
        });
        match state.claim {
            Claim::Given => return true,
            _ if !may_wait => state.claim = Claim::None,
            _ if state.used.elapsed() >= IDLE => state.claim = Claim::Asked,
            _ => {}
        }
        may_wait
    }
}

/// How long a job waits for a part of this size that another process has. On Windows, files with administrator rights have a
/// process for each session, and the one before can still bring them to the drive. That takes five minutes at most
/// (`AdministratorProcess`). It can also be a virus scanner or a backup, so nobody waits longer than it takes to send the part
/// again.
fn patience_with_others(size: u64) -> Duration {
    (PATIENCE + Duration::from_secs(size >> 20)).min(Duration::from_secs(5 * 60))
}

/// Whether this part, which nobody can have now, becomes free for somebody who has waited since then.
fn becomes_free(folder: &Folder, part: &OsStr, is_in_use: bool, connection: i32, waits_since: Option<Instant>) -> bool {
    if let Some(lease) = Lease::find(folder, part) { return lease.ask(connection, waits_since); }
    let Some(since) = waits_since.filter(|_| is_in_use) else { return false };
    let size = folder.existing(part).ok().flatten().map_or(0, |part| part.size);
    since.elapsed() < patience_with_others(size)
}

/// Removes old parts, and those of another version of `name`.
fn remove_leftovers(folder: &Folder, name: &OsStr, now: SystemTime) -> io::Result<()> {
    let of_this_file = format!("{}.", name.to_string_lossy());
    let started = Instant::now();
    folder.each_name(&mut |part| {
        if started.elapsed() > CLEANING_TIME { return false; }
        #[cfg(target_os = "linux")]
        if is_old_container_name(&part) {
            match folder.remove_old_container(&part) {
                Ok(true) => {}
                Ok(false) => log::info!("{part:?} is in use or has other files in it"),
                Err(error) => log::warn!("cannot remove {part:?}: {error}"),
            }
        }
        if !is_part_name(&part) { return true; }
        let _looking = LOOKING.lock().unwrap();
        let Some(file) = open_saved(folder, &part) else { return true };
        // A whole part already has the time of the file of the sender.
        let last_used = file.metadata().ok().and_then(|found| found.modified().ok().max(found.created().ok()));
        let age = last_used.and_then(|time| now.duration_since(time).ok()).unwrap_or_default();
        let shown = part.to_string_lossy();
        if age > PART_LIFETIME || shown.len() == of_this_file.len() + 16 + PART_SUFFIX.len()
            && shown.starts_with(&of_this_file) {
            if let Err(error) = folder.remove(&part, &file) { log::warn!("cannot remove {part:?}: {error}"); }
        }
        true
    })
}

/// Which names a drive can keep.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum DriveNames {
    All,
    /// All, but two that differ only in their case are one. So it is with many network drives, and on a Mac.
    OneOfEachCase,
    /// Those that Windows can keep.
    OfWindows,
}

/// What the drive with `path` can keep. Some of its folders may not be here yet.
pub(super) fn names_of_drive(path: &Path) -> DriveNames {
    let folder = path.ancestors().find_map(|folder| Folder::open(folder, Path::new(""), false, None).ok());
    let Some(folder) = folder else { return DriveNames::All };
    // Whether it can be created, and is found under the same name in capitals.
    let create = |name: &str| {
        let name = random_part_name(OsStr::new(name));
        let file = folder.create_file(&name).ok()?;
        let in_capitals = name.to_string_lossy().to_uppercase();
        let is_found = matches!(folder.existing(OsStr::new(&in_capitals)), Ok(Some(_)));
        if let Err(error) = folder.remove(&name, &file) { log::warn!("cannot remove {name:?}: {error}"); }
        Some(is_found)
    };
    match create("a<>:\"|?*\\\u{1}") {
        Some(true) => DriveNames::OneOfEachCase,
        Some(false) => DriveNames::All,
        None if create("a").is_some() => DriveNames::OfWindows,
        // Where nothing can be created, no name helps.
        None => DriveNames::All,
    }
}

/// How many bytes of this file are here already, and what it would replace. For somebody who waits, it fails with
/// `WouldBlock` while a job of another connection or another process has the part: ask again soon.
pub(super) fn inspect(target: &Target, digest: &FileDigest, waits_since: Option<Instant>)
    -> io::Result<(u64, Option<Existing>)> {
    let (folder, name) = match target.open(false) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok((0, None)),
        opened => opened?,
    };
    let part = part_name(&name, &part_key(&name, digest));
    let existing = folder.existing(&name)?;
    let _looking = LOOKING.lock().unwrap();
    let saved = match find_saved(&folder, &part) {
        // The whole file is here, so nobody needs a part of it.
        Earlier::Free(file) if existing.as_ref().map_or(false, |existing| existing.is_like(digest)) => {
            if let Err(error) = folder.remove(&part, &file) { log::warn!("cannot remove {part:?}: {error}"); }
            0
        }
        Earlier::Free(part) => {
            // From now on it is not an old one, so nobody removes it before the job goes on with it.
            filetime::set_file_handle_times(&part, None, Some(filetime::FileTime::now())).ok();
            part.metadata()?.len()
        }
        other => {
            let is_in_use = matches!(other, Earlier::InUse);
            if becomes_free(&folder, &part, is_in_use, target.connection, waits_since) {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            0
        }
    };
    // The protocol cannot express a later position.
    let saved = if saved > digest.size { 0 } else { saved.min(u32::MAX.into()) };
    Ok((saved, existing))
}

/// So much of a file is given to the drive at once. Where the system has only one operation for the whole file, more
/// arrives while the drive works.
pub(super) const PIECE: u64 = if cfg!(target_os = "linux") { 4 << 20 } else { 16 << 20 };

/// Fails if content is lost. The system tells that only once, so a later `sync_file` would not know of it.
#[cfg(target_os = "linux")]
fn write_range(file: &File, start: u64, length: u64, flags: u32) -> io::Result<()> {
    use crate::libc::{sync_file_range, EINVAL, ENOSYS, EOPNOTSUPP, ESPIPE};
    use std::os::unix::io::AsRawFd;
    if unsafe { sync_file_range(file.as_raw_fd(), start as i64, length as i64, flags) } == 0 { return Ok(()); }
    let error = io::Error::last_os_error();
    match error.raw_os_error() {
        // The filesystem does not have this operation.
        Some(EINVAL | ENOSYS | EOPNOTSUPP | ESPIPE) => Ok(()),
        _ => Err(error),
    }
}

/// A file while it arrives.
#[derive(Debug)]
pub(super) struct Incoming {
    folder: Folder,
    name: OsString,
    part: OsString,
    file: File,
    // A later attempt can continue the part.
    resumable: bool,
    // There was a file with this name, and the user has agreed to lose it.
    replaces: bool,
    // What the sender has announced, and when this file began to arrive.
    digest: FileDigest,
    began: SystemTime,
    // This is the first file for this folder. When it is here, old parts are removed.
    cleans: bool,
    lease: std::sync::Arc<Lease>,
    // While it is being saved.
    work: Option<Work>,
    // Another job has given the name to the same file, and the drive may not have it yet.
    is_twice: bool,
    finished: bool,
}

/// When this file was made, by the clock of its drive if that tells it.
fn began(file: &File) -> io::Result<SystemTime> { Ok(file.metadata()?.created().unwrap_or_else(|_| SystemTime::now())) }

impl Incoming {
    /// Starts from the beginning. `digest` is empty if the sender did not state it. If the file `is_new` here, one that has
    /// appeared since then stays.
    pub(super) fn create(target: &Target, digest: &FileDigest, first_in_folder: bool, is_new: bool) -> io::Result<Self> {
        let (folder, name) = target.open(true)?;
        let existing = folder.existing(&name)?.filter(|_| !is_new);
        // So that the file is not sent in vain.
        if existing.is_some() { folder.can_replace(&name)?; }
        let known = part_name(&name, &part_key(&name, digest));
        {
            let _looking = LOOKING.lock().unwrap();
            if let Some(saved) = open_saved(&folder, &known) { folder.remove(&known, &saved)?; }
        }
        // The first name can be taken, by another transfer of the same file or by another account.
        let mut failure = None;
        for (is_known, part) in [(true, known), (false, random_part_name(&name)), (false, random_part_name(OsStr::new("")))] {
            match folder.create_file(&part) {
                Ok(file) => {
                    let lease = Lease::new(&folder, &part, target);
                    let replaces = existing.as_ref().map_or(false, |existing| !target.protects(existing));
                    // A later attempt looks only for the known name.
                    let incoming = Self { folder, name, part, began: began(&file)?, file, resumable: is_known && digest.size > 0,
                        replaces, digest: *digest, cleans: first_in_folder, lease, work: None, is_twice: false, finished: false };
                    super::try_lock(&incoming.file);
                    // Whoever may not read the old file may not read the new one while it arrives.
                    if let Some(mode) = existing.and_then(|existing| existing.mode) {
                        super::folder::set_mode(&incoming.file, mode | 0o600);
                    }
                    if let Err(error) = incoming.check_size(digest.size) {
                        incoming.discard()?;
                        return Err(error);
                    }
                    return Ok(incoming);
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists || super::is_name_too_long(&error) =>
                    failure = Some(error),
                Err(error) if error.kind() == io::ErrorKind::InvalidInput => return Err(io::Error::new(
                    error.kind(), super::words::NAME)),
                Err(error) => return Err(error),
            }
        }
        Err(failure.unwrap_or_else(|| io::ErrorKind::AlreadyExists.into()))
    }

    /// Continues after `offset` bytes. The caller still has to have the content confirmed.
    pub(super) fn resume(target: &Target, digest: &FileDigest, offset: u64) -> io::Result<Self> {
        let (folder, name) = target.open(false)?;
        let part = part_name(&name, &part_key(&name, digest));
        let file = {
            let _looking = LOOKING.lock().unwrap();
            open_saved(&folder, &part)
        };
        let file = file.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound,
            "the part of this file that arrived earlier is gone"))?;
        let available = file.metadata()?.len();
        if offset > available || available > digest.size {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!(
                "cannot continue after {offset} bytes: {available} of {} have arrived", digest.size)));
        }
        #[cfg(all(test, target_os = "linux"))]
        super::power_cut::content_is_new(&file);
        // The user has agreed to replace the file that was there when the part began. A newer one stays.
        let known = file.metadata()?.created().ok().or(target.since);
        let replaces = Self::may_replace(folder.existing(&name)?.as_ref(), known);
        let lease = Lease::new(&folder, &part, target);
        Ok(Self { folder, name, part, began: began(&file)?, file, resumable: true, replaces, digest: *digest, cleans: true, lease,
            work: None, is_twice: false, finished: false })
    }

    /// Whether there is a file that was there already when the part began. Not every filesystem knows when that
    /// was. If the job does not know it either, its user has been asked just now.
    fn may_replace(existing: Option<&Existing>, began: Option<SystemTime>) -> bool {
        existing.map_or(false, |existing| began.map_or(true, |began| !existing.is_newer_than(began)))
    }

    /// And whether a later attempt looks for this name.
    #[cfg(test)]
    pub(super) fn part_name(&self) -> (String, bool) { (self.part.to_string_lossy().into_owned(), self.resumable) }

    /// The drive with the folder that the user has selected.
    pub(super) fn drive(&self) -> u64 { self.folder.drive() }

    /// The part at `offset`. It shares its position with every other one.
    pub(super) fn stream(&self, offset: u64) -> io::Result<File> {
        let mut file = self.file.try_clone()?;
        file.seek(SeekFrom::Start(offset))?;
        Ok(file)
    }

    /// Fails for a file that this filesystem cannot hold, instead of after 4 GiB of it on FAT.
    fn check_size(&self, size: u64) -> io::Result<()> {
        // The system refuses a position beyond the largest possible file.
        let possible = self.stream(size).is_ok();
        self.stream(0)?;
        if possible { return Ok(()); }
        Err(io::Error::new(io::ErrorKind::InvalidData, format!(
            "the file is too large for this drive: {size} bytes")))
    }

    /// Lets the drive work on what has arrived up to `end`. Otherwise a slow drive would get a large file only at its end, and
    /// need minutes for it, in which nobody sees how far it is. The result does not return before the drive has the piece
    /// before the last one.
    pub(super) fn write_on(&self, end: u64) -> io::Result<impl FnOnce() -> io::Result<()> + Send + 'static> {
        let file = self.file.try_clone()?;
        // The file is locked until this is through, even if its job ends.
        let work = Work::begin(&self.lease);
        Ok(move || {
            let _work = work;
            #[cfg(target_os = "linux")]
            {
                use crate::libc::{SYNC_FILE_RANGE_WAIT_AFTER, SYNC_FILE_RANGE_WAIT_BEFORE, SYNC_FILE_RANGE_WRITE};
                let Some(start) = end.checked_sub(PIECE) else { return Ok(()) };
                write_range(&file, start, PIECE, SYNC_FILE_RANGE_WRITE)?;
                let Some(before) = start.checked_sub(PIECE) else { return Ok(()) };
                let waits = SYNC_FILE_RANGE_WAIT_BEFORE | SYNC_FILE_RANGE_WRITE | SYNC_FILE_RANGE_WAIT_AFTER;
                write_range(&file, before, PIECE, waits)
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = end;
                super::unless_unsupported(file.sync_data())
            }
        })
    }

    /// The job of this file is alive.
    pub(super) fn touch(&self) {
        let mut state = self.lease.state.lock().unwrap();
        state.used = Instant::now();
        if state.claim == Claim::Asked { state.claim = Claim::None; }
    }

    /// Whether another job waits for this file. Then it gets the part, and this job must drop it.
    pub(super) fn gives_way(&self) -> bool {
        let mut state = self.lease.state.lock().unwrap();
        if state.claim == Claim::Asked { state.claim = Claim::Given; }
        state.claim == Claim::Given
    }

    fn is_given_away(&self) -> bool { self.lease.state.lock().unwrap().claim == Claim::Given }

    /// Receives a whole small file.
    pub(super) fn receive(target: &Target, digest: &FileDigest, first_in_folder: bool, is_new: bool, content: &[u8])
        -> io::Result<Self> {
        let incoming = Self::create(target, digest, first_in_folder, is_new)?;
        let written = (&incoming.file).write_all(content)
            .and_then(|()| incoming.complete(digest.size, super::file_time(digest.modified)));
        match written {
            Ok(()) => Ok(incoming),
            Err(error) => {
                if let Err(error) = incoming.discard() { log::warn!("cannot remove the part of a received file: {error}"); }
                Err(error)
            }
        }
    }

    /// The whole file has arrived. It is not saved yet.
    pub(super) fn complete(&self, size: u64, modified: Option<filetime::FileTime>) -> io::Result<()> {
        let arrived = self.file.metadata()?.len();
        if arrived != size {
            return Err(io::Error::new(io::ErrorKind::InvalidInput,
                format!("received file has {arrived} bytes, expected {size}")));
        }
        if let Err(error) = filetime::set_file_handle_times(&self.file, None, modified) {
            // FAT allows it only to the owner of the mount, and others do not have it.
            log::warn!("cannot set the time of a received file: {error}");
        }
        Ok(())
    }

    /// Gives the file its name, when its content is on the drive. Returns the other name that it got because
    /// a file with its own name has appeared while it arrived. Without `keeps_both`, it gets none then.
    fn publish(&mut self, keeps_both: bool) -> io::Result<Option<OsString>> {
        let mut name = self.name.clone();
        if self.replaces && !keeps_both {
            // The job is gone, and another one may have brought a later file since then.
            let existing = self.folder.existing(&name)?;
            if existing.map_or(false, |existing| existing.is_newer_than(self.began)) {
                self.finished = true;
                self.folder.remove(&self.part, &self.file)?;
                return Ok(None);
            }
        }
        if self.replaces {
            if let Some(mode) = self.folder.existing(&name)?.and_then(|existing| existing.mode) {
                super::folder::set_mode(&self.file, mode);
            }
            self.folder.rename(&self.part, &self.file, &name)?;
        } else {
            let mut number = 0;
            while let Err(error) = self.folder.rename_new(&self.part, &self.file, &name) {
                if error.kind() != io::ErrorKind::AlreadyExists || number == 1000 { return Err(error); }
                if number == 0 && (!keeps_both || self.is_here(&name)) {
                    // A later attempt has brought the same file, or will do it.
                    self.finished = true;
                    self.is_twice = true;
                    self.folder.remove(&self.part, &self.file)?;
                    return Ok(None);
                }
                number += 1;
                name = other_name(&self.name, number);
            }
        }
        if !self.folder.holds(&name, &self.file)? {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied,
                "another process exchanged the received file while it was being saved; it was not \
                 saved, and the previous file may be gone"));
        }
        self.finished = true;
        Ok(Some(name).filter(|name| *name != self.name))
    }

    /// Whether the file that has this name is the one that has arrived.
    fn is_here(&self, name: &OsStr) -> bool {
        let Ok(arrived) = self.file.metadata() else { return false };
        let arrived = FileDigest { size: arrived.len(), modified: super::seconds_since_epoch(&arrived) };
        matches!(self.folder.existing(name), Ok(Some(existing)) if existing.is_like(&arrived))
    }

    #[cfg(test)]
    fn finish(&mut self, size: u64, modified: Option<filetime::FileTime>) -> io::Result<Option<OsString>> {
        self.complete(size, modified)?;
        super::sync_file(&self.file)?;
        let other = self.publish(true)?;
        // A directory that cannot be read cannot be searched.
        if self.cleans { remove_leftovers(&self.folder, &self.name, SystemTime::now()).ok(); }
        Ok(other)
    }

    /// Removes what has arrived.
    pub(super) fn discard(mut self) -> io::Result<()> {
        if self.finished || self.is_given_away() { return Ok(()); }
        self.finished = true;
        self.folder.remove(&self.part, &self.file)
    }
}

/// Complete files whose content is written to the drive together, before they get their names.
#[derive(Debug)]
pub(super) struct Group {
    files: Vec<(i32, String, Incoming)>,
    bytes: u64,
    since: Option<Instant>,
    /// With so many bytes, the files are saved.
    limit: u64,
    /// Files that an earlier attempt has brought. It may have ended before they were on the drive.
    earlier: Vec<(i32, String, Target)>,
}

impl Default for Group {
    fn default() -> Self { Self { files: Vec::new(), bytes: 0, since: None, limit: Self::BYTES, earlier: Vec::new() } }
}

/// A file of a group: its number and its name in the list, and the other name that it got or why it could
/// not be saved.
pub(super) type Saved = (i32, String, io::Result<Option<OsString>>);

impl Group {
    /// Each one has two open descriptors.
    pub(super) const FILES: usize = 32;
    const BYTES: u64 = 64 << 20;
    const TIME: Duration = Duration::from_secs(1);
    const LONG: Duration = Duration::from_secs(2);

    pub(super) fn add(&mut self, file_num: i32, listed: String, incoming: Incoming, size: u64) {
        self.files.push((file_num, listed, incoming));
        self.bytes = self.bytes.saturating_add(size);
        self.since.get_or_insert_with(Instant::now);
    }

    pub(super) fn is_empty(&self) -> bool { self.files.is_empty() && self.earlier.is_empty() }

    /// The names of the folder of this file, or of its whole drive if the system can do that, count as saved after the next
    /// time.
    pub(super) fn add_earlier(&mut self, file_num: i32, listed: String, target: Target) {
        self.earlier.push((file_num, listed, target));
    }

    /// The files so far, to be saved.
    pub(super) fn take(&mut self) -> Self {
        let mut next = Self::default();
        next.limit = self.limit;
        std::mem::replace(self, next)
    }

    /// While files are saved, their job can neither go on nor be cancelled. So a slow drive gets fewer at once.
    pub(super) fn adapt(&mut self, took: Duration) {
        if took > Self::LONG {
            self.limit = (self.limit / 2).max(PIECE);
        } else if took < Self::LONG / 4 {
            self.limit = (self.limit * 2).min(Self::BYTES);
        }
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize { self.files.len() }

    #[cfg(test)]
    pub(super) fn parts(&self) -> Vec<(String, bool)> { self.files.iter().map(|(_, _, incoming)| incoming.part_name()).collect() }

    /// The number and the name of the first one.
    pub(super) fn first(&self) -> Option<(i32, String)> {
        let earlier = self.earlier.iter().map(|(file_num, listed, _)| (*file_num, listed));
        let first = self.files.first().map(|(file_num, listed, _)| (*file_num, listed)).into_iter().chain(earlier);
        first.min_by_key(|(file_num, _)| *file_num).map(|(file_num, listed)| (file_num, listed.clone()))
    }

    /// Whether so many more files would be too many.
    pub(super) fn has_place_for(&self, files: usize) -> bool { self.files.len() + files <= Self::FILES }

    pub(super) fn is_due(&self) -> bool {
        self.files.len() >= Self::FILES || self.bytes >= self.limit || !self.earlier.is_empty()
            || self.since.map_or(false, |since| since.elapsed() >= Self::TIME)
    }

    /// Gives the files their names. When this returns, the files that it does not name are on the drive, with their names.
    /// `keeps_both`: see `Incoming::publish`.
    pub(super) fn save(self, keeps_both: &AtomicBool) -> Vec<Saved> {
        let mut group = self;
        group.begin_work();
        let (files, earlier) = (std::mem::take(&mut group.files), std::mem::take(&mut group.earlier));
        // All at once, because the drive or the journal of the filesystem then does it in few steps.
        #[cfg(target_os = "linux")]
        let begun: Vec<_> = files.iter()
            .map(|(_, _, incoming)| write_range(&incoming.file, 0, 0, crate::libc::SYNC_FILE_RANGE_WRITE)).collect();
        #[cfg(not(target_os = "linux"))]
        let begun: Vec<io::Result<()>> = files.iter().map(|_| Ok(())).collect();
        let is_fat = files.first().map_or(false, |(_, _, incoming)| incoming.folder.new_name() == NewName::NeedsFileAtOnce);
        let synced = if is_fat { sync_contents(&files) } else { at_once(&files, |(_, _, incoming)| super::sync_file(&incoming.file)) };
        let mut published = Vec::new();
        for (((file_num, listed, mut incoming), begun), synced) in files.into_iter().zip(begun).zip(synced) {
            let keeps_both = keeps_both.load(Ordering::Relaxed);
            let mut result = begun.and(synced).and_then(|()| {
                note_names(&incoming.lease, |names| names.begun += 1);
                let published = incoming.publish(keeps_both);
                note_names(&incoming.lease, |names| names.given += 1);
                published
            });
            if is_fat && result.is_ok() {
                // Before the next rename, because the entries of both can share a sector.
                if let Err(error) = super::sync_file(&incoming.file) { result = Err(error); }
            }
            if result.is_err() {
                // It does nothing for one that has got its name.
                if let Err(error) = incoming.discard() { log::warn!("cannot remove the part of {listed}: {error}"); }
                published.push((file_num, listed, None, result));
                continue;
            }
            if incoming.cleans {
                if let Err(error) = remove_leftovers(&incoming.folder, &incoming.name, SystemTime::now()) {
                    log::warn!("cannot look for earlier parts of received files: {error}");
                }
            }
            published.push((file_num, listed, Some(incoming), result));
        }
        sync_names(&mut published);
        let twice = |(_, _, incoming, result): &Published| result.is_ok() && incoming.as_ref().map_or(false, |incoming| incoming.is_twice);
        let synced = published.iter().find(|file| twice(file)).and_then(|(_, _, incoming, _)| incoming.as_ref())
            .map_or(Ok(()), |incoming| incoming.folder.sync_drive());
        if let Err(error) = synced {
            for file in published.iter_mut().filter(|file| twice(file)) {
                file.3 = Err(error.raw_os_error().map_or_else(|| error.kind().into(), io::Error::from_raw_os_error));
            }
        }
        let mut saved: Vec<_> = published.into_iter().map(|(file_num, listed, _, result)| (file_num, listed, result)).collect();
        for (file_num, listed, target) in earlier {
            let synced = target.open(false).and_then(|(folder, _)| folder.sync_drive());
            if let Err(error) = synced { saved.push((file_num, listed, Err(error))); }
        }
        saved
    }

    /// From now on, nobody else can have the parts until the files have their names.
    pub(super) fn begin_work(&mut self) {
        for (_, _, incoming) in &mut self.files {
            if incoming.work.is_none() { incoming.work = Some(Work::begin(&incoming.lease)); }
        }
    }
}

/// Synchronizes the contents only. Each file is synchronized again when it has its name, and more than once for each would
/// take twice as long. The last one takes the table with it that says where all of them are.
fn sync_contents(files: &[(i32, String, Incoming)]) -> Vec<io::Result<()>> {
    #[cfg(target_os = "linux")]
    {
        use crate::libc::{SYNC_FILE_RANGE_WAIT_AFTER, SYNC_FILE_RANGE_WAIT_BEFORE, SYNC_FILE_RANGE_WRITE};
        let waits = SYNC_FILE_RANGE_WAIT_BEFORE | SYNC_FILE_RANGE_WRITE | SYNC_FILE_RANGE_WAIT_AFTER;
        let mut synced: Vec<_> = files.iter().map(|(_, _, incoming)| write_range(&incoming.file, 0, 0, waits)).collect();
        let Some((_, _, last)) = files.last() else { return synced };
        if let Err(error) = super::sync_file(&last.file) {
            for result in synced.iter_mut().filter(|result| result.is_ok()) {
                *result = Err(error.raw_os_error().map_or_else(|| error.kind().into(), io::Error::from_raw_os_error));
            }
        }
        synced
    }
    #[cfg(not(target_os = "linux"))]
    at_once(files, |(_, _, incoming)| super::sync_file(&incoming.file))
}

/// With the file, if it has got its name.
type Published = (i32, String, Option<Incoming>, io::Result<Option<OsString>>);

/// A new name is not on the drive before its folder is, and nothing else tells that it is not.
#[cfg(not(windows))]
fn sync_names(published: &mut [Published]) {
    let is_remote = published.iter().find_map(|(_, _, incoming, _)| incoming.as_ref())
        .map_or(false, |incoming| incoming.folder.new_name() == NewName::NeedsFile);
    if is_remote { sync_files_again(published); }
    let mut folders: std::collections::HashMap<(u64, u64), Result<(), (io::ErrorKind, Option<i32>)>> = Default::default();
    for (_, _, incoming, result) in published {
        let Some(incoming) = incoming else { continue };
        let sync = || incoming.folder.sync().map_err(|error| (error.kind(), error.raw_os_error()));
        let synced = match incoming.folder.identity() {
            Ok(identity) => *folders.entry(identity).or_insert_with(sync),
            Err(_) => sync(),
        };
        if let Err((kind, code)) = synced {
            *result = Err(code.map_or_else(|| kind.into(), io::Error::from_raw_os_error));
        }
    }
}

/// There is no such operation for a folder. But what is flushed for a file includes the changes of its name before that.
#[cfg(windows)]
fn sync_names(published: &mut [Published]) { sync_files_again(published); }

fn sync_files_again(published: &mut [Published]) {
    let synced = at_once(published, |(_, _, incoming, _)| {
        incoming.as_ref().map_or(Ok(()), |incoming| super::sync_file(&incoming.file))
    });
    for ((_, _, _, result), synced) in published.iter_mut().zip(synced) {
        if let Err(error) = synced { *result = Err(error); }
    }
}

/// Does something slow for each of them, and for some at the same time.
fn at_once<T: Sync>(items: &[T], work: impl Fn(&T) -> io::Result<()> + Sync) -> Vec<io::Result<()>> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results: Vec<_> = items.iter().map(|_| std::sync::Mutex::new(Ok(()))).collect();
    std::thread::scope(|scope| {
        let work_on = || loop {
            let index = next.fetch_add(1, Ordering::Relaxed);
            let Some(item) = items.get(index) else { break };
            *results[index].lock().unwrap() = work(item);
        };
        for _ in 1..items.len().min(8) {
            // Without a thread, this one does it.
            if std::thread::Builder::new().spawn_scoped(scope, work_on).is_err() { break; }
        }
        work_on();
    });
    results.into_iter().map(|result| result.into_inner().unwrap()).collect()
}

#[cfg(test)]
impl Incoming {
    /// What is left if the program is killed.
    pub(super) fn crash(mut self) { self.finished = true; }
}

#[cfg(test)]
impl Group {
    pub(super) fn crash(mut self) { for (_, _, incoming) in std::mem::take(&mut self.files) { incoming.crash(); } }
}

impl Drop for Group {
    fn drop(&mut self) {
        // The connection was lost or the job was cancelled. These files had arrived. A later attempt brings
        // them again if their names are taken.
        if self.is_empty() { return; }
        for (_, name, result) in std::mem::take(self).save(&AtomicBool::new(false)) {
            if let Err(error) = result { log::warn!("cannot save {name}: {error}"); }
        }
    }
}

impl Drop for Incoming {
    fn drop(&mut self) {
        // The connection was lost. Another attempt continues what has arrived, unless it has brought the file already.
        let has_arrived = || self.file.metadata().map_or(false, |part| part.len() > 0);
        let is_whole = || matches!(self.folder.existing(&self.name), Ok(Some(existing)) if existing.is_like(&self.digest));
        if self.finished || self.is_given_away() || self.resumable && has_arrived() && !is_whole() { return; }
        if let Err(error) = self.folder.remove(&self.part, &self.file) {
            log::warn!("cannot remove the part of a received file: {error}");
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::libc;
    use std::{
        io::Write,
        os::unix::fs::{symlink, MetadataExt, PermissionsExt},
    };

    struct Dir(PathBuf);

    impl Dir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("receive-{}", crate::uuid::Uuid::new_v4()));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn names(&self) -> Vec<String> {
            let mut names: Vec<_> = std::fs::read_dir(&self.0).unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
            names.sort();
            names
        }

        /// A single file in this directory.
        fn file(&self, name: &str) -> Target {
            Target { base: self.0.join(name), name: String::new(), drive: None, connection: 1, since: None }
        }

        fn below(&self, name: &str) -> Target {
            Target { base: self.0.clone(), name: name.to_owned(), drive: None, connection: 1, since: None }
        }

        fn part(&self, name: &str) -> PathBuf {
            let name = OsStr::new(name);
            self.0.join(part_name(name, &part_key(name, &DIGEST)))
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) { std::fs::remove_dir_all(&self.0).ok(); }
    }

    const DIGEST: FileDigest = FileDigest { size: 6, modified: 1_700_000_000 };

    fn time() -> Option<filetime::FileTime> { super::super::file_time(DIGEST.modified) }

    fn receive(target: &Target, content: &[u8]) -> io::Result<Option<OsString>> {
        let mut incoming = Incoming::create(target, &DIGEST, true, false)?;
        incoming.stream(0)?.write_all(content)?;
        incoming.finish(content.len() as u64, time())
    }

    /// What is left when the connection is lost after three bytes.
    fn interrupt(target: &Target) {
        let incoming = Incoming::create(target, &DIGEST, true, false).unwrap();
        incoming.stream(0).unwrap().write_all(b"abc").unwrap();
    }

    #[test]
    fn a_file_is_complete_when_it_has_its_name() {
        let dir = Dir::new();
        for content in [b"abcdef", b"ABCDEF"] {
            let mut incoming = Incoming::create(&dir.below("a/b/file"), &DIGEST, true, false).unwrap();
            incoming.stream(0).unwrap().write_all(&content[..3]).unwrap();
            let before = std::fs::read(dir.0.join("a/b/file")).ok();
            assert!(before.as_deref().map_or(true, |before| before == b"abcdef"));
            assert!(incoming.finish(6, time()).is_err());
            incoming.stream(3).unwrap().write_all(&content[3..]).unwrap();
            incoming.finish(6, time()).unwrap();
            assert_eq!(std::fs::read(dir.0.join("a/b/file")).unwrap(), content);
        }
        let metadata = std::fs::metadata(dir.0.join("a/b/file")).unwrap();
        assert_eq!(metadata.mtime() as u64, DIGEST.modified);
        // It has the permissions of any other new file.
        std::fs::write(dir.0.join("other"), b"").unwrap();
        assert_eq!(metadata.mode(), std::fs::metadata(dir.0.join("other")).unwrap().mode());
        assert_eq!(std::fs::read_dir(dir.0.join("a/b")).unwrap().count(), 1);
    }

    #[test]
    fn a_link_is_replaced_and_a_directory_is_not() {
        let dir = Dir::new();
        std::fs::write(dir.0.join("other"), b"untouched").unwrap();
        symlink("other", dir.0.join("file")).unwrap();
        receive(&dir.file("file"), b"abcdef").unwrap();
        assert!(std::fs::symlink_metadata(dir.0.join("file")).unwrap().is_file());
        assert_eq!(std::fs::read(dir.0.join("other")).unwrap(), b"untouched");
        std::fs::create_dir(dir.0.join("folder")).unwrap();
        assert!(inspect(&dir.file("folder"), &DIGEST, None).is_err() && receive(&dir.file("folder"), b"abcdef").is_err());
        assert_eq!(dir.names(), ["file", "folder", "other"]);
    }

    #[test]
    fn links_are_followed_where_the_user_chose_the_path_and_nowhere_else() {
        let dir = Dir::new();
        std::fs::create_dir_all(dir.0.join("real/sub")).unwrap();
        symlink("real", dir.0.join("relative")).unwrap();
        symlink(dir.0.join("relative/sub"), dir.0.join("absolute")).unwrap();
        for (base, name) in [("relative", "one"), ("absolute", "two"), ("real/../absolute", "three")] {
            receive(&Target { base: dir.0.join(base), ..dir.below(name) }, b"abcdef").unwrap();
        }
        receive(&dir.file("absolute/four"), b"abcdef").unwrap();
        assert!(dir.0.join("real/one").is_file());
        for name in ["two", "three", "four"] { assert!(dir.0.join("real/sub").join(name).is_file()); }
        for name in ["relative/five", "absolute/five", "real/../five", "/five"] {
            assert!(receive(&dir.below(name), b"abcdef").is_err(), "{name}");
        }
        symlink("loop", dir.0.join("loop")).unwrap();
        assert!(receive(&dir.file("loop/six"), b"abcdef").is_err());
        assert_eq!(std::fs::read_dir(dir.0.join("real")).unwrap().count(), 2);
    }

    #[test]
    fn an_interrupted_file_continues_only_as_the_same_file() {
        let dir = Dir::new();
        let target = dir.file("file");
        assert!(matches!(inspect(&target, &DIGEST, None).unwrap(), (0, None)));
        interrupt(&target);
        assert_eq!(inspect(&target, &DIGEST, None).unwrap().0, 3);
        for other in [FileDigest { size: 7, ..DIGEST }, FileDigest { modified: 1, ..DIGEST }] {
            assert_eq!(inspect(&target, &other, None).unwrap().0, 0);
            assert!(Incoming::resume(&target, &other, 3).is_err());
        }
        assert!(Incoming::resume(&target, &DIGEST, 4).is_err());
        let mut incoming = Incoming::resume(&target, &DIGEST, 3).unwrap();
        // Nobody else can continue it meanwhile.
        assert_eq!(inspect(&target, &DIGEST, None).unwrap().0, 0);
        incoming.stream(3).unwrap().write_all(b"def").unwrap();
        incoming.finish(6, time()).unwrap();
        assert_eq!((dir.names(), std::fs::read(dir.0.join("file")).unwrap()), (vec!["file".to_owned()], b"abcdef".to_vec()));

        // It starts over, and it disappears on request or if nothing could recognize it.
        std::fs::remove_file(dir.0.join("file")).unwrap();
        interrupt(&target);
        Incoming::resume(&target, &DIGEST, 3).unwrap().discard().unwrap();
        assert!(dir.names().is_empty());
        interrupt(&target);
        receive(&target, b"ABCDEF").unwrap();
        // The whole file is here.
        interrupt(&target);
        drop(Incoming::create(&target, &FileDigest::default(), true, false).unwrap());
        assert_eq!((dir.names(), std::fs::read(dir.0.join("file")).unwrap()), (vec!["file".to_owned()], b"ABCDEF".to_vec()));
    }

    #[test]
    fn a_long_part_continues_where_the_protocol_can_say_it() {
        let dir = Dir::new();
        let digest = FileDigest { size: 6 << 30, modified: 1 };
        drop({
            let incoming = Incoming::create(&dir.file("file"), &digest, true, false).unwrap();
            incoming.stream(0).unwrap().set_len(5 << 30).unwrap();
            incoming
        });
        assert_eq!(inspect(&dir.file("file"), &digest, None).unwrap().0, u64::from(u32::MAX));
        assert!(Incoming::resume(&dir.file("file"), &digest, u32::MAX.into()).is_ok());
    }

    #[test]
    fn nothing_that_has_the_name_of_the_part_is_written_or_removed() {
        for kind in ["hard link", "link", "directory", "fifo", "in use"] {
            let dir = Dir::new();
            let (sentinel, part) = (dir.0.join("sentinel"), dir.part("file"));
            std::fs::write(&sentinel, b"abc").unwrap();
            let mut first = None;
            match kind {
                "hard link" => std::fs::hard_link(&sentinel, &part).unwrap(),
                "link" => symlink(&sentinel, &part).unwrap(),
                "directory" => std::fs::create_dir(&part).unwrap(),
                "fifo" => {
                    let name = std::ffi::CString::new(part.to_str().unwrap()).unwrap();
                    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
                }
                _ => first = Some(Incoming::create(&dir.file("file"), &DIGEST, true, false).unwrap()),
            }
            let identity = || std::fs::symlink_metadata(&part).map(|m| (m.ino(), m.mode(), m.nlink())).unwrap();
            let before = identity();
            assert_eq!(inspect(&dir.file("file"), &DIGEST, None).unwrap().0, 0, "{kind}");
            assert!(Incoming::resume(&dir.file("file"), &DIGEST, 3).is_err(), "{kind}");
            receive(&dir.file("file"), b"abcdef").unwrap();
            assert_eq!(identity(), before, "{kind}");
            assert_eq!(std::fs::read(&sentinel).unwrap(), b"abc", "{kind}");
            assert_eq!((dir.names().len(), std::fs::read(dir.0.join("file")).unwrap()), (3, b"abcdef".to_vec()), "{kind}");
            if let Some(mut first) = first {
                first.stream(0).unwrap().write_all(b"ABCDEF").unwrap();
                // The second transfer has got the name, with another file.
                assert_eq!(first.finish(6, super::super::file_time(5)).unwrap(), Some("file (1)".into()));
                assert_eq!(std::fs::read(dir.0.join("file")).unwrap(), b"abcdef");
                assert_eq!(std::fs::read(dir.0.join("file (1)")).unwrap(), b"ABCDEF");
            }
        }
    }

    #[test]
    fn a_slow_drive_gets_less_at_once() {
        let mut group = Group::default();
        for _ in 0..10 { group.adapt(Duration::from_secs(20)); }
        assert_eq!(group.take().limit, PIECE);
        group.adapt(Duration::from_secs(1));
        assert_eq!(group.limit, PIECE, "neither slow nor fast");
        for _ in 0..10 { group.adapt(Duration::from_millis(10)); }
        assert_eq!(group.limit, Group::BYTES);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_drive_that_cannot_write_on_is_no_error_and_a_lost_content_is() {
        let dir = Dir::new();
        let incoming = Incoming::create(&dir.file("file"), &FileDigest { size: 3 * PIECE, modified: 1 }, true, false).unwrap();
        incoming.stream(0).unwrap().set_len(3 * PIECE).unwrap();
        for end in [0, 1, PIECE, 2 * PIECE, 3 * PIECE] { incoming.write_on(end).unwrap()().unwrap(); }
        // Nothing to write to: a pipe has no pieces.
        let mut incoming = incoming;
        let mut ends = [0; 2];
        assert_eq!(unsafe { libc::pipe(ends.as_mut_ptr()) }, 0);
        let [_reader, writer] = ends.map(|end| unsafe { <File as std::os::unix::io::FromRawFd>::from_raw_fd(end) });
        incoming.file = writer;
        incoming.write_on(2 * PIECE).unwrap()().unwrap();
        // Every other error counts. Here it is a file that is open for its name only.
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::write(dir.0.join("other"), b"").unwrap();
        incoming.file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_PATH).open(dir.0.join("other")).unwrap();
        assert_eq!(incoming.write_on(2 * PIECE).unwrap()().unwrap_err().raw_os_error(), Some(libc::EBADF));
        incoming.finished = true;
    }

    #[test]
    fn a_part_beside_the_whole_file_goes() {
        let dir = Dir::new();
        drop({
            let incoming = Incoming::create(&dir.file("file"), &DIGEST, true, false).unwrap();
            incoming.stream(0).unwrap().write_all(b"abc").unwrap();
            incoming
        });
        // Another file with this name is no reason.
        std::fs::write(dir.0.join("file"), b"mine").unwrap();
        assert_eq!(inspect(&dir.file("file"), &DIGEST, None).unwrap().0, 3);
        std::fs::write(dir.0.join("file"), b"abcdef").unwrap();
        filetime::set_file_mtime(dir.0.join("file"), super::super::file_time(DIGEST.modified).unwrap()).unwrap();
        let (saved, existing) = inspect(&dir.file("file"), &DIGEST, None).unwrap();
        assert!(saved == 0 && existing.unwrap().is_like(&DIGEST));
        assert_eq!(dir.names(), ["file"]);
    }

    #[test]
    fn a_part_stays_only_where_a_later_attempt_looks_for_it() {
        let dir = Dir::new();
        let begin = || {
            let incoming = Incoming::create(&dir.file("file"), &DIGEST, true, false).unwrap();
            incoming.stream(0).unwrap().write_all(b"abc").unwrap();
            incoming
        };
        // The connection of the first one is lost without a notice, so the second one gets another name.
        let (first, second) = (begin(), begin());
        assert_eq!(dir.names().len(), 2);
        drop(second);
        assert_eq!(dir.names().len(), 1);
        drop(first);
        assert_eq!(inspect(&dir.file("file"), &DIGEST, None).unwrap().0, 3);
    }

    #[test]
    fn an_exchanged_part_is_reported_and_an_opened_directory_is_kept() {
        let dir = Dir::new();
        let mut incoming = Incoming::create(&dir.file("file"), &DIGEST, true, false).unwrap();
        incoming.stream(0).unwrap().write_all(b"abcdef").unwrap();
        std::fs::rename(dir.part("file"), dir.0.join("moved")).unwrap();
        std::fs::write(dir.part("file"), b"planted").unwrap();
        assert!(incoming.finish(6, time()).unwrap_err().to_string().contains("may be gone"));
        incoming.discard().unwrap();
        assert_eq!((dir.names(), std::fs::read(dir.0.join("moved")).unwrap()),
            (vec!["file".to_owned(), "moved".to_owned()], b"abcdef".to_vec()));

        let outside = dir.0.join("outside");
        for name in ["folder", "outside"] { std::fs::create_dir(dir.0.join(name)).unwrap(); }
        let mut incoming = Incoming::create(&dir.file("folder/file"), &DIGEST, true, false).unwrap();
        incoming.stream(0).unwrap().write_all(b"abcdef").unwrap();
        std::fs::rename(dir.0.join("folder"), dir.0.join("renamed")).unwrap();
        symlink(&outside, dir.0.join("folder")).unwrap();
        incoming.finish(6, time()).unwrap();
        assert_eq!(std::fs::read(dir.0.join("renamed/file")).unwrap(), b"abcdef");
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
    }

    #[test]
    fn old_parts_disappear_and_other_files_stay() {
        let dir = Dir::new();
        let old = filetime::FileTime::from_unix_time(1, 0);
        let later = SystemTime::now() + PART_LIFETIME + Duration::from_secs(60);
        for name in ["old", "new"] { interrupt(&dir.file(name)); }
        filetime::set_file_mtime(dir.part("old"), old).unwrap();
        filetime::set_file_mtime(dir.part("new"), later.into()).unwrap();
        for name in ["x.part", "x.0123456789abcdef.part", ".rustdesk.part", "x.0123.rustdesk.part"] {
            std::fs::write(dir.0.join(name), b"").unwrap();
            filetime::set_file_mtime(dir.0.join(name), old).unwrap();
        }
        // An older version of the same file.
        let version = dir.0.join(part_name(OsStr::new("file"), &part_key(OsStr::new("file"), &FileDigest { size: 9, modified: 9 })));
        std::fs::write(&version, b"").unwrap();
        receive(&dir.file("file"), b"abcdef").unwrap();
        // It was made just now, whatever time it has.
        assert!(dir.part("old").exists() && !version.exists() && dir.part("new").exists());
        let folder = Folder::open(&dir.0, Path::new(""), false, None).unwrap();
        remove_leftovers(&folder, OsStr::new("file"), later).unwrap();
        assert!(!dir.part("old").exists() && dir.part("new").exists());
        assert_eq!(dir.names().len(), 6);
    }

    #[test]
    fn a_search_for_old_parts_ends_soon() {
        let dir = Dir::new();
        // Another account can put any number of these into a directory such as /tmp.
        for index in 0..3000 { std::fs::write(dir.0.join(format!("x{index}.0123456789abcdef.rustdesk.part")), b"").unwrap(); }
        let started = Instant::now();
        receive(&dir.file("file"), b"abcdef").unwrap();
        assert!(started.elapsed() < CLEANING_TIME * 3);
        assert_eq!(dir.names().len(), 3001);
    }

    #[test]
    fn files_get_their_names_together_and_with_their_content() {
        let dir = Dir::new();
        let arrive = |name: &str| {
            let incoming = Incoming::create(&dir.below(name), &DIGEST, false, false).unwrap();
            incoming.stream(0).unwrap().write_all(b"abcdef").unwrap();
            incoming.complete(6, time()).unwrap();
            incoming
        };
        let mut group = Group::default();
        assert!(group.is_empty() && !group.is_due());
        for index in 0..Group::FILES {
            assert!(!group.is_due());
            let name = format!("{}/{index}", index % 3);
            group.add(index as i32, name.clone(), arrive(&name), 6);
            assert!(!dir.0.join(name).exists());
        }
        assert!(group.is_due());
        // One of the names has been taken by a file and one by a directory, and one part is gone.
        std::fs::write(dir.0.join("0/3"), b"mine").unwrap();
        std::fs::create_dir(dir.0.join("1/4")).unwrap();
        let gone = std::fs::read_dir(dir.0.join("2")).unwrap().map(|entry| entry.unwrap().path())
            .find(|path| path.file_name().unwrap().to_str().unwrap().starts_with("5.")).unwrap();
        std::fs::remove_file(gone).unwrap();
        for (file_num, name, result) in group.save(&AtomicBool::new(true)) {
            let index: usize = name.split('/').nth(1).unwrap().parse().unwrap();
            assert_eq!(file_num as usize, index);
            match index {
                3 | 4 => assert_eq!(result.unwrap(), Some(format!("{index} (1)").into())),
                5 => assert_eq!(result.unwrap_err().kind(), io::ErrorKind::NotFound),
                _ => assert_eq!((result.unwrap(), std::fs::read(dir.0.join(name)).unwrap()), (None, b"abcdef".to_vec())),
            }
        }
        assert_eq!(std::fs::read(dir.0.join("0/3")).unwrap(), b"mine");
        // What had arrived when the connection was lost is saved, too.
        let mut group = Group::default();
        group.add(0, "last".to_owned(), arrive("last"), Group::BYTES);
        assert!(group.is_due());
        drop(group);
        assert_eq!(std::fs::read(dir.0.join("last")).unwrap(), b"abcdef");
    }

    #[test]
    fn a_replaced_file_keeps_its_permissions() {
        let dir = Dir::new();
        for mode in [0o600, 0o755, 0o400, 0o4755] {
            std::fs::write(dir.0.join("file"), b"old").unwrap();
            std::fs::set_permissions(dir.0.join("file"), PermissionsExt::from_mode(mode)).unwrap();
            let mut incoming = Incoming::create(&dir.file("file"), &DIGEST, true, false).unwrap();
            incoming.stream(0).unwrap().write_all(b"abc").unwrap();
            // Nobody else can read what may be secret, not even while it arrives.
            let part = std::fs::metadata(dir.part("file")).unwrap().mode();
            assert_eq!(part & 0o7777, mode & 0o777 | 0o600);
            drop(incoming);
            incoming = Incoming::resume(&dir.file("file"), &DIGEST, 3).unwrap();
            incoming.stream(3).unwrap().write_all(b"def").unwrap();
            assert_eq!(incoming.finish(6, time()).unwrap(), None);
            // The content is another one, so no program becomes one with special rights.
            assert_eq!(std::fs::metadata(dir.0.join("file")).unwrap().mode() & 0o7777, mode & 0o777);
            std::fs::remove_file(dir.0.join("file")).unwrap();
        }
    }

    #[test]
    fn a_job_ends_when_its_drive_is_gone() {
        let dir = Dir::new();
        let mut target = dir.below("sub/file");
        let incoming = Incoming::create(&target, &DIGEST, true, false).unwrap();
        target.drive = Some(incoming.drive());
        drop(incoming);
        receive(&target, b"abcdef").unwrap();
        let is_gone = |result: io::Result<Incoming>| result.unwrap_err().get_ref()
            .map_or(false, |cause| cause.is::<super::super::folder::Gone>());
        // The stick was pulled out: another drive has the path, or nothing has it and it is not made again.
        assert!(is_gone(Incoming::create(&Target { drive: target.drive.map(|drive| drive + 1), ..target.clone() }, &DIGEST, true, false)));
        std::fs::remove_dir_all(&dir.0).unwrap();
        assert!(is_gone(Incoming::create(&target, &DIGEST, true, false)));
        assert!(!dir.0.exists());
    }

    #[test]
    fn fat_rounds_the_time_of_a_file_down() {
        for (modified, stated, is_like) in [(1_700_000_000, 1_700_000_000, true), (1_700_000_000, 1_700_000_001, true),
            (1_700_000_001, 1_700_000_002, false), (1_700_000_002, 1_700_000_001, false), (0, 1, false)] {
            let existing = Existing { size: 6, modified, touched: None, mode: None };
            assert_eq!(existing.is_like(&FileDigest { size: 6, modified: stated }), is_like, "{modified} {stated}");
            assert!(!existing.is_like(&FileDigest { size: 7, modified: stated }));
        }
    }

    #[test]
    fn a_file_that_came_during_an_interruption_stays() {
        let dir = Dir::new();
        for comes in [false, true] {
            std::fs::write(dir.0.join("file"), b"old").unwrap();
            let target = Target { since: Some(SystemTime::now()), ..dir.file("file") };
            // The user agrees to lose the old file, and the connection is lost.
            interrupt(&target);
            std::thread::sleep(Duration::from_millis(20));
            if comes {
                // Its time is that of an old file, but it is here only now.
                std::fs::write(dir.0.join("other"), b"mine").unwrap();
                filetime::set_file_mtime(dir.0.join("other"), filetime::FileTime::from_unix_time(1_600_000_000, 0)).unwrap();
                std::fs::rename(dir.0.join("other"), dir.0.join("file")).unwrap();
            }
            // The first attempt has written for some time after that.
            std::thread::sleep(Duration::from_millis(20));
            std::fs::OpenOptions::new().write(true).open(dir.part("file")).unwrap().write_all(b"abc").unwrap();
            let incoming = Incoming::resume(&target, &DIGEST, 3).unwrap();
            // Not every filesystem knows when the part began. Then the job does.
            let existing = incoming.folder.existing(OsStr::new("file")).unwrap();
            assert_eq!(Incoming::may_replace(existing.as_ref(), target.since), !comes);
            assert_eq!(target.protects(&existing.unwrap()), comes);
            incoming.stream(3).unwrap().write_all(b"def").unwrap();
            let mut incoming = incoming;
            assert_eq!(incoming.finish(6, time()).unwrap(), comes.then(|| "file (1)".into()));
            if comes {
                // What arrived earlier cannot be continued, and the file starts over.
                assert_eq!(receive(&target, b"ABCDEF").unwrap(), Some("file (2)".into()));
            }
        }
        assert_eq!(std::fs::read(dir.0.join("file")).unwrap(), b"mine");
        assert_eq!(std::fs::read(dir.0.join("file (1)")).unwrap(), b"abcdef");
    }

    /// A slow drive needs longer for a piece than anybody waits for a dead job.
    #[test]
    fn a_part_moves_when_the_drive_is_done_with_it() {
        let dir = Dir::new();
        let target = dir.file("file");
        let next = Target { connection: 2, ..target.clone() };
        let long_ago = Some(Instant::now() - PATIENCE * 10);
        let is_kept = |waits_since| matches!(inspect(&next, &DIGEST, waits_since), Err(error) if error.kind() == io::ErrorKind::WouldBlock);
        // The job ends, and the drive still works.
        let first = Incoming::create(&target, &DIGEST, true, false).unwrap();
        first.stream(0).unwrap().write_all(b"abc").unwrap();
        let piece = first.write_on(PIECE).unwrap();
        drop(first);
        std::thread::sleep(PATIENCE);
        assert!(is_kept(long_ago));
        // Somebody who does not wait begins anew.
        assert_eq!(inspect(&next, &DIGEST, None).unwrap().0, 0);
        piece().unwrap();
        assert_eq!(inspect(&next, &DIGEST, long_ago).unwrap().0, 3);

        // The job goes on, and its connection is dead. Its next tick comes some time after the drive is done.
        let second = Incoming::resume(&target, &DIGEST, 3).unwrap();
        let piece = second.write_on(PIECE).unwrap();
        std::thread::sleep(IDLE * 2);
        assert!(is_kept(long_ago));
        piece().unwrap();
        assert!(is_kept(long_ago) && second.gives_way());
        drop(second);
        assert_eq!(inspect(&next, &DIGEST, long_ago).unwrap().0, 3);

        // Whole files are saved, and nobody else begins with them.
        let mut group = Group::default();
        let third = Incoming::resume(&target, &DIGEST, 3).unwrap();
        third.stream(3).unwrap().write_all(b"def").unwrap();
        third.complete(6, time()).unwrap();
        group.add(0, String::new(), third, 6);
        group.begin_work();
        std::thread::sleep(PATIENCE);
        assert!(is_kept(long_ago));
        drop(group);
        let (saved, existing) = inspect(&next, &DIGEST, long_ago).unwrap();
        assert!(saved == 0 && existing.unwrap().is_like(&DIGEST));
        assert_eq!(dir.names(), ["file"]);
    }

    /// The process of an earlier session still saves the part. Or a program that has nothing to do with it reads it.
    #[test]
    fn a_part_that_another_process_has_is_worth_some_time() {
        let dir = Dir::new();
        let target = dir.file("file");
        interrupt(&target);
        // Nobody here knows of it.
        let other = File::open(dir.part("file")).unwrap();
        assert!(super::super::try_lock(&other));
        let begun = Instant::now();
        let look = |waits_since| inspect(&target, &DIGEST, waits_since).map(|found| found.0);
        assert_eq!(look(Some(begun)).unwrap_err().kind(), io::ErrorKind::WouldBlock);
        // Somebody who does not wait begins anew, and so does everybody in the end.
        assert_eq!(look(None).unwrap(), 0);
        std::thread::sleep(PATIENCE + IDLE);
        assert_eq!(look(Some(begun)).unwrap(), 0);
        assert_eq!(look(Some(Instant::now())).unwrap_err().kind(), io::ErrorKind::WouldBlock);
        drop(other);
        assert_eq!(look(Some(begun)).unwrap(), 3);
        assert_eq!(dir.names().len(), 1);

        let seconds = |size: u64| (patience_with_others(size) - PATIENCE.min(patience_with_others(size))).as_secs();
        assert_eq!([seconds(1 << 10), seconds(100 << 20)], [0, 100]);
        assert_eq!(patience_with_others(40 << 30), Duration::from_secs(300));
    }

    /// When a file has got its name, somebody looks for old parts beside it, while the next file goes on.
    #[test]
    fn looking_for_old_parts_does_not_take_one_away() {
        let dir = Dir::new();
        let target = dir.file("file");
        interrupt(&target);
        // The names of an open folder can be read only once.
        let look = || {
            let folder = Folder::open(&dir.0, Path::new(""), false, None).unwrap();
            remove_leftovers(&folder, OsStr::new("other"), SystemTime::now()).unwrap();
        };
        let looks = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|scope| {
            let looking = scope.spawn(|| while looks.fetch_add(1, Ordering::Relaxed) < 5000 { look(); });
            while !looking.is_finished() {
                let found = inspect(&target, &DIGEST, None).unwrap().0;
                let resumed = Incoming::resume(&target, &DIGEST, 3);
                assert!(found == 3 && resumed.is_ok(), "{} {:?}", found, resumed);
            }
        });
        assert_eq!(dir.names().len(), 1);
        // The program was killed when the whole file was here and had its old time, but not its name.
        let whole = Incoming::resume(&target, &DIGEST, 3).unwrap();
        whole.stream(3).unwrap().write_all(b"def").unwrap();
        whole.complete(6, time()).unwrap();
        whole.crash();
        look();
        let used = || std::fs::metadata(dir.part("file")).unwrap().modified().unwrap();
        assert!(used().elapsed().unwrap() > PART_LIFETIME);
        assert_eq!(inspect(&target, &DIGEST, None).unwrap().0, 6);
        // A job has just asked for it, so it is not an old one, whenever it was made.
        assert!(used().elapsed().unwrap() < PART_LIFETIME);
    }

    /// The job of a dead connection has just given its name to the same file. What this job tells has to be true, too.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_file_that_two_jobs_have_brought_is_on_the_drive() {
        for drive in ["power cut", "power cut/fat"] {
            let dir = Dir::new();
            let base = dir.0.join(drive);
            std::fs::create_dir_all(&base).unwrap();
            let start = |connection| {
                let target = Target { base: base.clone(), name: "file".to_owned(), drive: None, connection, since: None };
                Incoming::receive(&target, &DIGEST, true, false, b"abcdef").unwrap()
            };
            let (mut dead, incoming) = (start(1), start(2));
            super::super::sync_file(&dead.file).unwrap();
            assert_eq!(dead.publish(true).unwrap(), None);
            let mut group = Group::default();
            group.add(0, String::new(), incoming, 6);
            assert!(group.save(&AtomicBool::new(true)).pop().unwrap().2.unwrap().is_none());
            super::super::power_cut::cut(&base, u64::MAX);
            assert_eq!(std::fs::read(base.join("file")).unwrap(), b"abcdef", "{drive}");
            assert_eq!(std::fs::read_dir(&base).unwrap().filter(|entry| entry.as_ref().unwrap().path().is_file()).count(), 1);
        }
    }

    /// Two jobs had the same file, because the first one did not know that its connection was dead.
    #[test]
    fn what_a_dead_job_leaves_does_not_disturb_the_next_one() {
        let dir = Dir::new();
        let part = |content: &[u8]| {
            let incoming = Incoming::create(&dir.file("file"), &DIGEST, true, false).unwrap();
            incoming.stream(0).unwrap().write_all(content).unwrap();
            incoming
        };
        // The next job has the whole file, so nobody needs the part.
        let dead = part(b"abc");
        receive(&dir.file("file"), b"abcdef").unwrap();
        drop(dead);
        assert_eq!(dir.names(), ["file"]);

        // Both were to replace what was here. The later file stays.
        let save = |incoming: Incoming, keeps_both| {
            incoming.complete(6, time()).unwrap();
            let mut group = Group::default();
            group.add(0, String::new(), incoming, 6);
            group.save(&AtomicBool::new(keeps_both)).pop().unwrap().2.unwrap()
        };
        std::thread::sleep(Duration::from_millis(20));
        let dead = part(b"uvwxyz");
        assert!(dead.replaces);
        std::thread::sleep(Duration::from_millis(20));
        let later = part(b"ABCDEF");
        assert_eq!((save(later, true), save(dead, false)), (None, None));
        assert_eq!((dir.names(), std::fs::read(dir.0.join("file")).unwrap()), (vec!["file".to_owned()], b"ABCDEF".to_vec()));
        // Without a later one, it is replaced as the user has said.
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(save(part(b"uvwxyz"), false), None);
        assert_eq!((dir.names().len(), std::fs::read(dir.0.join("file")).unwrap()), (1, b"uvwxyz".to_vec()));
    }

    #[test]
    fn a_part_moves_from_a_dead_job_to_the_next_one() {
        let dir = Dir::new();
        let target = dir.file("file");
        let next = Target { connection: 2, ..target.clone() };
        // How much is here, if the answer does not have to wait.
        let ask = |target: &Target, may_wait| match inspect(target, &DIGEST, Some(if may_wait { Instant::now() } else { Instant::now() - PATIENCE })) {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => None,
            found => Some(found.unwrap().0),
        };
        let first = Incoming::create(&target, &DIGEST, true, false).unwrap();
        first.stream(0).unwrap().write_all(b"abc").unwrap();
        std::thread::sleep(IDLE * 2);
        // A job of the same connection does not ask for it. So this one is alive, too.
        assert_eq!((ask(&target, true), first.gives_way()), (Some(0), false));
        // It writes again.
        assert_eq!(ask(&next, true), None);
        first.touch();
        assert!(!first.gives_way());
        // The other job has waited long enough.
        std::thread::sleep(IDLE * 2);
        assert_eq!((ask(&next, true), ask(&next, false), first.gives_way()), (None, Some(0), false));
        // Nothing happens before its next tick.
        assert_eq!((ask(&next, true), first.gives_way(), ask(&next, false)), (None, true, None));
        first.discard().unwrap();
        assert_eq!(ask(&next, true), Some(3));
        let mut incoming = Incoming::resume(&next, &DIGEST, 3).unwrap();
        incoming.stream(3).unwrap().write_all(b"def").unwrap();
        incoming.finish(6, time()).unwrap();
        assert_eq!((dir.names(), std::fs::read(dir.0.join("file")).unwrap()), (vec!["file".to_owned()], b"abcdef".to_vec()));
    }

    #[test]
    fn another_name_keeps_the_ending() {
        for (name, other) in [("a.txt", "a (2).txt"), ("a", "a (2)"), (".bashrc", ".bashrc (2)"), ("a.tar.gz", "a.tar (2).gz")] {
            assert_eq!(other_name(OsStr::new(name), 2), OsStr::new(other));
        }
        assert!(other_name(OsStr::new(&"ä".repeat(127)), 2).len() <= 240);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn directories_of_earlier_versions_disappear_unless_they_hold_something_else() {
        let dir = Dir::new();
        let container = |id: char| dir.0.join(format!(".rustdesk-receive-{}", id.to_string().repeat(32)));
        let key = "c".repeat(64);
        for id in ['a', 'b', 'd', 'e'] {
            std::fs::create_dir_all(container(id).join(&key)).unwrap();
            std::fs::write(container(id).join("identity"), container(id).file_name().unwrap().as_encoded_bytes()).unwrap();
            for name in ["payload.download", "resume.digest", "claim.download.lock"] {
                std::fs::write(container(id).join(&key).join(name), b"x").unwrap();
            }
        }
        // This one says that it was somewhere else, as a directory of another program does.
        std::fs::create_dir_all(container('0').join(&key)).unwrap();
        std::fs::write(container('0').join("identity"), b"x").unwrap();
        // One is empty, one has a foreign file, one is a link, one is in use.
        std::fs::create_dir(container('f')).unwrap();
        std::fs::write(container('b').join(&key).join("letter"), b"x").unwrap();
        symlink(container('b'), container('9')).unwrap();
        let lock = File::open(container('d').join(&key).join("claim.download.lock")).unwrap();
        assert!(super::super::try_lock(&lock));
        receive(&dir.file("file"), b"abcdef").unwrap();
        assert!(!container('a').exists() && !container('e').exists() && !container('f').exists());
        assert!(container('b').join(&key).join("payload.download").exists());
        assert!(container('0').join("identity").exists() && container('0').join(&key).is_dir());
        assert!(std::fs::symlink_metadata(container('9')).is_ok());
        assert!(container('d').join(&key).join("payload.download").exists());
        drop(lock);
        receive(&dir.file("file"), b"abcdef").unwrap();
        assert!(!container('d').exists());
    }

    #[test]
    fn whatever_the_directory_allows_is_enough() {
        let dir = Dir::new();
        // Its names cannot be read, so nothing can be listed or synchronized.
        std::fs::set_permissions(&dir.0, PermissionsExt::from_mode(0o300)).unwrap();
        let received = receive(&dir.file("file"), b"abcdef");
        std::fs::set_permissions(&dir.0, PermissionsExt::from_mode(0o700)).unwrap();
        received.unwrap();
        for name in ["x".repeat(255), "ä".repeat(127), "a:b?c*|\"<>\\ \n".to_owned(), ".hidden ".to_owned()] {
            receive(&dir.file(&name), b"abcdef").unwrap();
            assert_eq!(std::fs::read(dir.0.join(&name)).unwrap(), b"abcdef");
        }
        assert!(receive(&dir.file(&"x".repeat(256)), b"abcdef").is_err());
        assert_eq!(dir.names().len(), 5);
    }
}
