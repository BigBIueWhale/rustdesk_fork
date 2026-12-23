#[cfg(windows)]
use std::os::windows::prelude::*;
use std::{
    convert::{TryFrom, TryInto},
    path::{Path, PathBuf},
    sync::atomic::{AtomicI32, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde_derive::{Deserialize, Serialize};
use serde_json::json;
use tokio::{
    fs::File,
    io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt},
};

use crate::{anyhow::anyhow, bail, get_version_number, message_proto::*, ResultType, Stream};
// https://doc.rust-lang.org/std/os/windows/fs/trait.MetadataExt.html
use crate::{compress::compress, config::Config, path_style::{storable_paths, ChangedNames, PathStyle}};

mod ahead;
mod file_block;
#[cfg(test)]
pub(crate) use file_block::tests::{
    exact_allocation_failure_state, fail_next_exact_allocation, with_allocations_refused,
};
mod atomic_write;
pub use atomic_write::write_user_file_atomically;
mod confirmation;
pub use confirmation::{Completion as FileConfirmationCompletion, FileConfirmations};
mod folder;
mod links;
mod receive;
#[cfg(all(test, target_os = "linux"))]
mod power_cut;
mod report;
mod saving;
mod walk;
#[cfg(any(windows, test))]
mod windows_links;
mod words;
pub use words::{explain, explain_io, Task};
use ahead::{Agreed, Agreements, Announcements, Answer};
pub use ahead::MAX_FILES as MAX_FILES_AHEAD;
use folder::Folder;
pub use links::Links;
use receive::{Group, Incoming, Target};
use report::{Recent, Report};
use saving::{Done, Saving};
pub use report::SavedReport;
use walk::{Found, FoundFile, Limits, Walk};
use file_block::SIZE as FILE_TRANSFER_BLOCK_SIZE;
#[cfg(test)]
pub(crate) use file_block::tests::peak_memory;

static NEXT_JOB_ID: AtomicI32 = AtomicI32::new(1);

/// A list of files has to fit into one message, unless both computers take it in pieces. A session message
/// can have 32 MiB, and the JSON of the connection manager 128 MiB.
pub const MAX_FILE_ENUM_SERIALIZED_BYTES: usize = 31 * 1024 * 1024;
pub const MAX_ACTIVE_FILE_TRANSFER_READ_JOBS_PER_CONN: usize = 32;
pub const MAX_ACTIVE_FILE_TRANSFER_WRITE_JOBS_PER_CONN: usize = 32;
fn checked_file_total_size(files: &[FileEntry]) -> ResultType<u64> {
    files.iter().try_fold(0u64, |total, file| {
        total
            .checked_add(file.size)
            .ok_or_else(|| anyhow!("file-transfer total size overflow"))
    })
}

/// The size of the message that will carry a list.
struct ListSize {
    used: usize,
    limit: usize,
}

impl Default for ListSize {
    fn default() -> Self {
        Self { used: 0, limit: MAX_FILE_ENUM_SERIALIZED_BYTES }
    }
}

impl ListSize {
    fn add(&mut self, name: &str) -> ResultType<()> {
        struct Count(usize);
        impl std::io::Write for Count {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0 += bytes.len();
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut json = Count(0);
        serde_json::to_writer(&mut json, name)?;
        // Besides its name, an entry has less than 40 bytes in the session message and 128 in JSON,
        // which may be four times as long.
        self.used += (name.len() + 40).max((json.0 + 128) / 4);
        if self.is_exceeded() {
            bail!("the list of the files in this folder is larger than {} MiB; choose a smaller folder",
                self.limit / (1024 * 1024));
        }
        Ok(())
    }

    fn is_exceeded(&self) -> bool {
        self.used > self.limit
    }
}

pub fn get_next_job_id() -> ResultType<i32> {
    NEXT_JOB_ID
        .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |id| {
            if id == i32::MAX {
                Some(0)
            } else if id > 0 {
                Some(id + 1)
            } else {
                None
            }
        })
        .map_err(|_| anyhow!("file-transfer job ID space is exhausted"))
}

/// A job from an earlier start of the program goes on under its old number. New ones get later numbers.
pub fn keep_job_id(id: i32) {
    NEXT_JOB_ID.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |next| {
        (next > 0 && id >= next).then(|| id.checked_add(1).unwrap_or(0))
    }).ok();
}

/// The content of a directory for people. What cannot be examined is listed, too.
pub fn read_dir(path: &Path, include_hidden: bool) -> ResultType<FileDirectory> {
    let directory_path = path
        .to_str()
        .ok_or_else(|| anyhow!("directory path is not valid UTF-8"))?;
    #[cfg(windows)]
    if directory_path == "/" {
        let drives = unsafe { winapi::um::fileapi::GetLogicalDrives() };
        let entries = (0..26u8).filter(|drive| drives & (1 << drive) != 0).map(|drive| FileEntry {
            name: format!("{}:", (b'A' + drive) as char),
            entry_type: FileType::DirDrive.into(),
            ..Default::default()
        }).collect();
        return Ok(FileDirectory { path: directory_path.to_owned(), entries, ..Default::default() });
    }
    let (directory, mut size, mut entries) = (Directory::open(path)?, ListSize::default(), Vec::new());
    for (name, is_directory) in directory.names()? {
        let Some((entry, _)) = directory.examine(&name, is_directory, include_hidden) else { continue };
        size.add(&entry.name)?;
        entries.push(entry);
    }
    Ok(FileDirectory { path: directory_path.to_owned(), entries, ..Default::default() })
}

struct Directory {
    path: PathBuf,
    // Everything in it is found through this handle, even if somebody exchanges a name above.
    #[cfg(target_os = "linux")]
    handle: std::fs::File,
}

impl Directory {
    fn open(path: &Path) -> std::io::Result<Self> {
        Self::open_with(path, path.to_owned(), true)
    }

    /// Opens a directory in this one. A link that has just taken its place is only opened with `follow`.
    fn open_child(&self, name: &str, follow: bool) -> std::io::Result<Self> {
        Self::open_with(&self.reach(std::ffi::OsStr::new(name)), self.path.join(name), follow)
    }

    fn leads_to_folder(&self, name: &std::ffi::OsStr) -> bool {
        std::fs::metadata(self.reach(name)).map_or(false, |found| found.is_dir())
    }

    #[cfg(target_os = "linux")]
    fn open_with(reach: &Path, path: PathBuf, follow: bool) -> std::io::Result<Self> {
        use std::os::unix::fs::OpenOptionsExt;
        let handle = std::fs::OpenOptions::new().read(true)
            .custom_flags(crate::libc::O_DIRECTORY | crate::libc::O_NONBLOCK | crate::libc::O_NOCTTY
                | if follow { 0 } else { crate::libc::O_NOFOLLOW })
            .open(reach)?;
        Ok(Self { path, handle })
    }

    #[cfg(not(target_os = "linux"))]
    fn open_with(_reach: &Path, path: PathBuf, follow: bool) -> std::io::Result<Self> {
        if !follow && !std::fs::symlink_metadata(&path)?.is_dir() {
            return Err(std::io::ErrorKind::NotFound.into());
        }
        Ok(Self { path })
    }

    /// The path of something in this directory, or of the directory itself.
    fn reach(&self, name: &std::ffi::OsStr) -> PathBuf {
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::io::AsRawFd;
            Path::new(&format!("/proc/thread-self/fd/{}", self.handle.as_raw_fd())).join(name)
        }
        #[cfg(not(target_os = "linux"))]
        self.path.join(name)
    }

    /// The names in this directory in a fixed order, and which are directories.
    fn names(&self) -> std::io::Result<Vec<(std::ffi::OsString, bool)>> {
        let mut names = Vec::new();
        let entries = match self.reach(std::ffi::OsStr::new("")).read_dir() {
            // An empty stick with FAT has not even "." in it. Windows then finds no file, and Rust before 1.77 calls that an error
            // (rust-lang/rust#120040). Of a folder that does not exist, Windows says that there is no such path.
            #[cfg(windows)]
            Err(error) if error.raw_os_error() == Some(winapi::shared::winerror::ERROR_FILE_NOT_FOUND as i32) => return Ok(names),
            entries => entries?,
        };
        for entry in entries {
            let entry = entry?;
            names.push((entry.file_name(), entry.file_type().map_or(false, |kind| kind.is_dir())));
        }
        names.sort_unstable();
        Ok(names)
    }

    /// What has this name now, and why it could not be sent. Nothing if it is gone or hidden.
    fn examine(&self, file_name: &std::ffi::OsStr, is_directory: bool, include_hidden: bool)
        -> Option<(FileEntry, Option<String>)> {
        let path = self.reach(file_name);
        let name = file_name.to_string_lossy();
        let metadata = std::fs::symlink_metadata(&path);
        if metadata.as_ref().err().map_or(false, |error| error.kind() == std::io::ErrorKind::NotFound) {
            // It has just been removed.
            return None;
        }
        let is_hidden = is_hidden(file_name, metadata.as_ref().ok());
        if is_hidden && !include_hidden { return None; }
        let (entry_type, problem) = match &metadata {
            Ok(found) if found.file_type().is_symlink() => (link_type(&path), None),
            Ok(found) if found.is_dir() => (FileType::Dir, None),
            Ok(found) if found.is_file() => (FileType::File, None),
            Ok(_) => (FileType::File, Some(words::DEVICE.to_owned())),
            Err(error) => (if is_directory { FileType::Dir } else { FileType::File }, Some(explain_io(error, Task::Read))),
        };
        let problem = if file_name.to_str().is_none() {
            Some("its name is not valid Unicode".to_owned())
        } else {
            problem
        };
        Some((FileEntry {
            name: name.into_owned(),
            entry_type: entry_type.into(),
            is_hidden,
            size: metadata.as_ref().map_or(0, |found| if found.is_file() { found.len() } else { 0 }),
            modified_time: metadata.as_ref().map_or(0, seconds_since_epoch),
            ..Default::default()
        }, problem))
    }
}

#[allow(unused_variables)]
fn is_hidden(name: &std::ffi::OsStr, metadata: Option<&std::fs::Metadata>) -> bool {
    // docs.microsoft.com/en-us/windows/win32/fileio/file-attribute-constants
    #[cfg(windows)]
    return metadata.map_or(false, |found| found.file_attributes() & 0x2 != 0);
    #[cfg(not(windows))]
    return name.to_string_lossy().starts_with('.');
}

/// A link that leads nowhere, or where this user may not look, is shown as one to a file.
fn link_type(path: &Path) -> FileType {
    if std::fs::metadata(path).map_or(false, |target| target.is_dir()) {
        FileType::DirLink
    } else {
        FileType::FileLink
    }
}

#[inline]
pub fn get_file_name(p: &Path) -> String {
    p.file_name()
        .map(|p| p.to_str().unwrap_or(""))
        .unwrap_or("")
        .to_owned()
}

#[inline]
pub fn get_string(path: &Path) -> String {
    path.to_str().unwrap_or("").to_owned()
}

#[inline]
pub fn get_path(path: &str) -> PathBuf {
    Path::new(path).to_path_buf()
}

#[inline]
pub fn get_home_as_string() -> String {
    get_string(&Config::get_home())
}

/// The files below a path, or the file itself.
pub fn get_recursive_files(path: &str, include_hidden: bool) -> ResultType<Vec<FileEntry>> {
    files_to_remove(path, include_hidden, Limits::all()).map(|(files, _)| files)
}

/// The files below a path, for their removal. With `piece` these are the first ones only, if there are many.
/// When they are removed, the next call finds the next ones.
pub fn list_to_remove(id: i32, path: String, include_hidden: bool, piece: bool) -> ResultType<FileDirectory> {
    let limits = if piece { Limits::first_piece() } else { Limits::all() };
    let (entries, more) = files_to_remove(&path, include_hidden, limits)?;
    let piece = piece.then(|| FileListPiece { more, ..Default::default() }).into();
    Ok(FileDirectory { id, path, entries, piece, ..Default::default() })
}

fn files_to_remove(path: &str, include_hidden: bool, limits: Limits) -> ResultType<(Vec<FileEntry>, bool)> {
    let (files, more) = Walk::new(&get_path(path), include_hidden, false)?.files(limits, |other| {
        if let Found::NotSent(name, reason) = other { log::warn!("cannot list {name} in {path}: {reason}"); }
    })?;
    Ok((files.into_iter().map(|file| file.entry).collect(), more))
}

pub fn get_empty_dirs_recursive(path: &str, include_hidden: bool) -> ResultType<Vec<FileDirectory>> {
    let (path, mut size, mut directories) = (get_path(path), ListSize::default(), Vec::new());
    for found in Walk::new(&path, include_hidden, true)? {
        let Found::EmptyDirectory(name) = found else { continue };
        let path = get_string(&TransferJob::join(&path, &name));
        size.add(&path)?;
        directories.push(FileDirectory { path, ..Default::default() });
    }
    Ok(directories)
}

#[inline]
pub fn is_file_exists(file_path: &str) -> bool {
    return Path::new(file_path).exists();
}

#[inline]
pub fn can_enable_overwrite_detection(version: i64) -> bool {
    version >= get_version_number("1.1.10")
}

#[repr(i32)]
#[derive(Copy, Clone, Serialize, Debug, PartialEq)]
pub enum JobType {
    Generic = 0,
    // BR-13: the `Printer` job type is excised with the remote-printer capability (a native
    // print-DRIVER surface, the class the fork minimizes — cf. enable-virtual-display). File
    // transfer keeps its one generic job type.
}

impl Default for JobType {
    fn default() -> Self {
        JobType::Generic
    }
}

impl From<JobType> for file_transfer_send_request::FileType {
    fn from(t: JobType) -> Self {
        match t {
            JobType::Generic => file_transfer_send_request::FileType::Generic,
        }
    }
}

impl TryFrom<i32> for JobType {
    type Error = crate::anyhow::Error;

    fn try_from(value: i32) -> ResultType<Self> {
        match value {
            0 => Ok(JobType::Generic),
            _ => bail!("unsupported file-transfer type {value}"),
        }
    }
}

impl Into<i32> for JobType {
    fn into(self) -> i32 {
        self as i32
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TransferRole {
    Send,
    Receive,
}

impl Default for TransferRole {
    fn default() -> Self {
        Self::Send
    }
}

#[derive(Clone, Copy, Default, Eq, PartialEq, Serialize, Deserialize, Debug)]
pub struct FileDigest {
    pub size: u64,
    pub modified: u64,
}

/// What was found for one message with a list.
struct ListedPiece {
    files: Vec<FoundFile>,
    empty_dirs: Vec<String>,
    /// Names, and why they are left out.
    not_sent: Vec<(String, String)>,
    changed_names: Option<ChangedNames>,
    windows_names: Option<WindowsNames>,
    more: bool,
}

impl ListedPiece {
    fn read(walk: &mut Walk, limits: Limits) -> ResultType<Self> {
        let (mut empty_dirs, mut not_sent) = (Vec::new(), Vec::new());
        let (files, more) = walk.files(limits, |other| match other {
            Found::EmptyDirectory(name) => empty_dirs.push(name),
            Found::NotSent(name, reason) => not_sent.push((name, reason)),
            Found::File(_) => {}
        })?;
        let (changed_names, windows_names) = (walk.take_changed_names(), walk.take_windows_names());
        Ok(Self { files, empty_dirs, not_sent, changed_names, windows_names, more })
    }
}

/// Whether the next file would fail for the same reason: the disk is full, read-only or gone.
fn concerns_all_files(error: &crate::anyhow::Error) -> bool {
    #[cfg(unix)]
    let codes = [crate::libc::ENOSPC, crate::libc::EDQUOT, crate::libc::EROFS];
    #[cfg(windows)]
    let codes = [winapi::shared::winerror::ERROR_DISK_FULL as i32,
        winapi::shared::winerror::ERROR_HANDLE_DISK_FULL as i32,
        winapi::shared::winerror::ERROR_DISK_QUOTA_EXCEEDED as i32,
        winapi::shared::winerror::ERROR_WRITE_PROTECT as i32];
    let Some(error) = error.downcast_ref::<std::io::Error>() else { return false };
    error.get_ref().map_or(false, |cause| cause.is::<folder::Gone>())
        || error.raw_os_error().map_or(false, |code| codes.contains(&code))
}

#[derive(Default, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct TransferJob {
    pub id: i32,
    pub r#type: JobType,
    pub remote: String,
    #[serde(rename = "dataSource")]
    path: PathBuf,
    pub show_hidden: bool,
    pub is_remote: bool,
    /// When the first attempt began, in milliseconds since 1970 on this computer's clock.
    #[serde(skip_serializing)]
    began: u64,
    /// The job goes on by itself, see `Target::since`.
    #[serde(skip_serializing)]
    goes_on: bool,
    pub is_last_job: bool,
    pub is_resume: bool,
    pub file_num: i32,
    // Where the current file goes on if the user agrees to replace the one that is there.
    #[serde(skip_serializing)]
    pub resume_offset: u64,
    // The current piece of the list. The files before it are done with.
    #[serde(skip_serializing)]
    files: Vec<FileEntry>,
    #[serde(skip_serializing)]
    files_admitted: bool,
    // The number of the first file in `files`.
    #[serde(skip_serializing)]
    first_file: usize,
    #[serde(skip_serializing)]
    size_before: u64,
    #[serde(skip_serializing)]
    in_pieces: bool,
    // Whether the list goes on after `files`, so that the total is not known yet.
    list_goes_on: bool,
    // The last piece has not been counted for the user yet.
    #[serde(skip_serializing)]
    totals_changed: bool,
    // What finds the next piece, in a send job.
    #[serde(skip_serializing)]
    walk: Option<Walk>,
    // Directories without files, for the next message with a list.
    #[serde(skip_serializing)]
    empty_dirs: Vec<String>,
    /// The connection of a receive job. In the viewer, it is a number that no server has.
    pub conn_id: i32,

    #[serde(skip_serializing)]
    role: TransferRole,
    #[serde(skip_serializing)]
    data_stream: Option<File>,
    #[serde(skip_serializing)]
    incoming: Option<Incoming>,
    // Complete files that wait for their names.
    #[serde(skip_serializing)]
    unsaved: Group,
    // What the drive is doing.
    #[serde(skip_serializing)]
    saving: Option<Saving>,
    // The folders whose earlier files are on the drive, or are when `unsaved` is. If other jobs have given names since then,
    // there are more, see `named_by_others`.
    #[serde(skip_serializing)]
    known_folders: std::collections::HashMap<PathBuf, Option<u64>>,
    // Until this moment, the drive has done what this job has told.
    #[cfg(all(test, target_os = "linux"))]
    #[serde(skip_serializing)]
    told_at: u64,
    // An announced file whose part another job has, and since when.
    #[serde(skip_serializing)]
    waiting: Option<(std::time::Instant, FileTransferDigest)>,
    // The drive with the folder for the received files.
    #[serde(skip_serializing)]
    drive: Option<u64>,
    // The directory of the last received file. Its leftovers are gone.
    #[serde(skip_serializing)]
    received_folder: Option<PathBuf>,
    // The current file has failed here. The rest of it is ignored.
    #[serde(skip_serializing)]
    receive_failed: bool,
    // In a receive job what the user is told at the end.
    #[serde(skip_serializing)]
    not_transferred: Report,
    // In a send job what the receiver has to be told.
    #[serde(skip_serializing)]
    not_sent: std::collections::VecDeque<(String, String)>,
    // In a send job everything that has failed on either side.
    #[serde(skip_serializing)]
    known_failures: Report,
    // In a send job the drive with the folder of the files.
    #[serde(skip_serializing)]
    source_drive: Option<u64>,
    #[serde(skip_serializing)]
    recent: Recent,
    // Where this attempt has started, as the receiver calls it, and the number that this file has got.
    #[serde(skip_serializing)]
    start_at: String,
    #[serde(skip_serializing)]
    start_num: i32,
    // Paths here of the files in `files` that the receiver gets under another name.
    #[serde(skip_serializing)]
    paths_here: std::collections::HashMap<i32, PathBuf>,
    #[serde(skip_serializing)]
    changed_names: Option<ChangedNames>,
    // In a send job for the next message with a list.
    #[serde(skip_serializing)]
    windows_names: Option<WindowsNames>,
    // Whether the drive refuses names as Windows does, and what files of the current piece are called there.
    #[serde(skip_serializing)]
    names_of_drive: Option<receive::DriveNames>,
    #[serde(skip_serializing)]
    stored_names: std::collections::HashMap<i32, String>,
    #[serde(skip_serializing)]
    names_changed_here: Option<ChangedNames>,
    // In a send job what the receiver was asked before its turn, if it answers that.
    #[serde(skip_serializing)]
    announcements: Option<Announcements>,
    // In a receive job what it has answered.
    #[serde(skip_serializing)]
    agreements: Agreements,
    // Everything is sent, and the receiver has not answered yet.
    #[serde(skip_serializing)]
    awaits_answer: bool,
    #[serde(skip_serializing)]
    pub keeps_until_answer: bool,
    #[serde(skip_serializing)]
    receive_file_offset: u64,
    #[serde(skip_serializing)]
    resume_preparing: bool,
    /// This side has asked to go on with this file at this place. The other one may still say that it has to begin again.
    #[serde(skip_serializing)]
    asked_to_continue: Option<(i32, u32)>,
    /// Where a file begins that the other side has asked to continue.
    #[serde(skip_serializing)]
    untold_start: Option<FileTransferStart>,
    #[serde(skip_serializing)]
    resume_cancelled: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    #[serde(skip)]
    send_file_offset: u64,
    #[serde(skip)]
    send_resume_content: Option<SendResumeContent>,
    pub total_size: u64,
    finished_size: u64,
    transferred: u64,
    enable_overwrite_detection: bool,
    file_confirmed: bool,
    // indicating the last file is skipped
    file_skipped: bool,
    file_is_waiting: bool,
    default_overwrite_strategy: Option<bool>,
    #[serde(skip_serializing)]
    digest: FileDigest,
}

#[derive(Debug, Default, Serialize, Deserialize, Clone)]
pub struct TransferJobMeta {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub remote: String,
    #[serde(default)]
    pub to: String,
    #[serde(default)]
    pub show_hidden: bool,
    #[serde(default)]
    pub file_num: i32,
    #[serde(default)]
    pub is_remote: bool,
    /// The first file for the next attempt, as the receiver calls it. With an older computer, the number has
    /// to do.
    #[serde(default)]
    pub start_at: String,
    /// The same file as this computer calls it, for a receiver that takes only a number.
    #[serde(default)]
    pub start_here: String,
    #[serde(default)]
    pub failures: SavedReport,
    /// The answer that the user has given for all files.
    #[serde(default)]
    pub overwrite: Option<bool>,
    /// See `TransferJob`. It is 0 for a job that has not begun.
    #[serde(default)]
    pub began: u64,
}

/// How a job begins whose receiver takes the list in pieces.
pub struct Pieces {
    /// The systems of the sender and of the receiver.
    pub styles: (PathStyle, PathStyle),
    /// See `TransferJobMeta`.
    pub start_at: String,
}

#[derive(Debug, Default, Serialize, Deserialize, Clone)]
pub struct RemoveJobMeta {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub is_remote: bool,
    #[serde(default)]
    pub no_confirm: bool,
}

#[inline]
fn get_ext(name: &str) -> &str {
    if let Some(i) = name.rfind('.') {
        return &name[i + 1..];
    }
    ""
}

#[inline]
fn is_compressed_file(name: &str) -> bool {
    let compressed_exts = ["xz", "gz", "zip", "7z", "rar", "bz2", "tgz", "png", "jpg"];
    let ext = get_ext(name);
    compressed_exts.contains(&ext)
}

pub fn validate_file_name_no_traversal(name: &str) -> ResultType<()> {
    if name.bytes().any(|b| b == 0) {
        bail!("file name contains null bytes");
    }
    let has_traversal = name
        .split(|c: char| c == '/' || (cfg!(windows) && c == '\\'))
        .filter(|s| !s.is_empty())
        .any(|s| s == "..");
    if has_traversal {
        bail!("path traversal detected in file name");
    }
    #[cfg(windows)]
    {
        if name.len() >= 2 {
            let bytes = name.as_bytes();
            if bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
                bail!("absolute path detected in file name");
            }
        }
        if name.starts_with('/') || name.starts_with('\\') {
            bail!("absolute path detected in file name");
        }
    }
    #[cfg(not(windows))]
    if name.starts_with('/') {
        bail!("absolute path detected in file name");
    }
    Ok(())
}

fn validate_single_file_name(name: &str) -> ResultType<()> {
    if name.is_empty() {
        bail!("new file name cannot be empty");
    }
    validate_file_name_no_traversal(name)?;
    if name.contains('/') || (cfg!(windows) && name.contains('\\')) {
        bail!("new file name must be one path component");
    }
    let mut components = Path::new(name).components();
    if !matches!(components.next(), Some(std::path::Component::Normal(_)))
        || components.next().is_some()
    {
        bail!("new file name must be one normal path component");
    }
    Ok(())
}

/// `None` if this system cannot express the time.
fn file_time(seconds: u64) -> Option<filetime::FileTime> {
    // The pinned filetime Unix backend converts seconds to the native time_t.
    #[cfg(unix)]
    crate::libc::time_t::try_from(seconds).ok()?;
    UNIX_EPOCH.checked_add(Duration::from_secs(seconds)).map(filetime::FileTime::from_system_time)
}

/// Checks the names that another computer sent.
pub fn validate_transfer_file_list(files: &[FileEntry]) -> ResultType<()> {
    // Single-file transfer may use an empty relative name, because
    // the destination file path is carried by transfer metadata.
    if files.len() == 1 && files.first().map_or(false, |f| f.name.is_empty()) {
        return Ok(());
    }
    for file in files {
        if file.name.is_empty() {
            bail!("empty file name in multi-file transfer");
        }
        validate_listed_name(&file.name)?;
    }
    Ok(())
}

/// Refuses a name that no honest computer lists. A name that only this system does not allow fails later,
/// and only its own file.
fn validate_listed_name(name: &str) -> ResultType<()> {
    let is_separator = |c: char| c == '/' || cfg!(windows) && c == '\\';
    if name.contains('\0') || name.starts_with(is_separator) || name.split(is_separator).any(|part| part == "..") {
        bail!("the other computer listed a file outside of the folder");
    }
    Ok(())
}

#[inline]
fn validate_fs_path_argument(path: &str, arg_name: &str) -> ResultType<()> {
    if path.is_empty() {
        bail!("{arg_name} cannot be empty");
    }
    if path.bytes().any(|b| b == 0) {
        bail!("{arg_name} contains null bytes");
    }
    Ok(())
}

#[cfg(unix)]
fn io_invalid_input(message: impl Into<String>) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidInput, message.into())
}

#[cfg(unix)]
fn cstring_from_os_str(
    value: &std::ffi::OsStr,
    context: &str,
) -> std::io::Result<std::ffi::CString> {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::CString::new(value.as_bytes()).map_err(|err| {
        io_invalid_input(format!(
            "invalid {context} path component contains NUL: {err}"
        ))
    })
}

#[cfg(unix)]
fn cstring_file_name(path: &Path) -> std::io::Result<std::ffi::CString> {
    let name = path
        .file_name()
        .ok_or_else(|| io_invalid_input(format!("path has no file name: {}", path.display())))?;
    cstring_from_os_str(name, "filesystem")
}

#[cfg(unix)]
fn unix_mutation_entry_name(path: &Path) -> std::io::Result<(std::ffi::CString, bool)> {
    use std::os::unix::ffi::OsStrExt;

    let name = cstring_file_name(path)?;
    let bytes = path.as_os_str().as_bytes();
    let end = bytes.iter().rposition(|byte| *byte != b'/').map_or(0, |index| index + 1);
    // Path component iteration drops terminal dots and slashes. A mutation must name the
    // actual final entry, retaining a trailing slash's directory requirement separately.
    if bytes[..end].rsplit(|byte| *byte == b'/').next() != Some(name.as_bytes()) {
        return Err(io_invalid_input("filesystem mutation path must end in a normal entry name"));
    }
    Ok((name, bytes.last() == Some(&b'/')))
}

/// Opens a directory that can be passed but not read. macOS 11 and iOS 14 have it, the libc crate does not.
#[cfg(any(target_os = "macos", target_os = "ios"))]
const APPLE_O_SEARCH: i32 = 0x4000_0000;

/// Opens the directory `below` in `selected`, and creates what is missing.
///
/// `selected` is the path that the user chose. Links in it are followed if nobody else can have put them
/// there, that is, if they belong to root or to this user. The kernel's `protected_symlinks` does the
/// same in shared directories only. A link of another user is followed to a directory of that user in a
/// place that the user can reach: there he could do everything himself that this process does for him.
/// `below` comes from the other computer. No link is followed in it.
#[cfg(unix)]
fn open_folder(selected: &Path, below: &Path, create_missing: bool) -> std::io::Result<std::fs::File> {
    walk_folder(None, selected, below, create_missing, true)
}

/// Opens `below` in an open directory, without following links.
#[cfg(unix)]
fn open_folder_in(folder: std::fs::File, below: &Path, create_missing: bool, sync: bool) -> std::io::Result<std::fs::File> {
    if below.as_os_str().is_empty() { return Ok(folder); }
    walk_folder(Some(folder), Path::new(""), below, create_missing, sync)
}

#[cfg(unix)]
fn walk_folder(start: Option<std::fs::File>, selected: &Path, below: &Path, create_missing: bool, sync: bool)
    -> std::io::Result<std::fs::File> {
    use std::os::unix::{ffi::OsStrExt, fs::MetadataExt, io::{AsRawFd, FromRawFd}};
    use std::path::Component;

    #[cfg(any(target_os = "linux", target_os = "android"))]
    const SEARCH: i32 = crate::libc::O_PATH;
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    const SEARCH: i32 = crate::libc::O_RDONLY;
    let open_as = |parent: i32, name: &std::ffi::CStr, access: i32| {
        let fd = unsafe {
            crate::libc::openat(parent, name.as_ptr(), access | crate::libc::O_DIRECTORY
                | crate::libc::O_NOFOLLOW | crate::libc::O_CLOEXEC)
        };
        if fd < 0 { return Err(std::io::Error::last_os_error()); }
        Ok(unsafe { std::fs::File::from_raw_fd(fd) })
    };
    let open = |parent: i32, name: &std::ffi::CStr, access: i32| {
        let opened = open_as(parent, name, access);
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        if opened.as_ref().err().map_or(false, |error| error.kind() == std::io::ErrorKind::PermissionDenied) {
            return open_as(parent, name, APPLE_O_SEARCH);
        }
        opened
    };
    // The next step is the last one. The flag tells whether it may be a link.
    let steps = |path: &Path, selected: bool| -> std::io::Result<Vec<(std::ffi::CString, bool)>> {
        let mut steps = Vec::new();
        for component in path.components().rev() {
            let name = match component {
                Component::Normal(name) => name,
                Component::ParentDir if selected => std::ffi::OsStr::new(".."),
                Component::RootDir if selected => std::ffi::OsStr::new("/"),
                Component::CurDir => continue,
                _ => return Err(io_invalid_input("the path leads out of the selected directory")),
            };
            steps.push((cstring_from_os_str(name, "filesystem path")?, selected));
        }
        Ok(steps)
    };
    let (root, current) = (c_name("/")?, c_name(".")?);
    let mut pending = steps(below, false)?;
    pending.extend(steps(selected, true)?);
    let mut folder = match start {
        Some(folder) => folder,
        None => open(crate::libc::AT_FDCWD, &current, SEARCH)?,
    };
    let mut links = 0;
    // The other user whose link has been followed.
    let mut led_by: Option<u32> = None;
    let belongs_to = |folder: &std::fs::File, user: Option<u32>| -> std::io::Result<()> {
        let found = folder.metadata()?;
        if user.map_or(true, |user| found.uid() == user && found.mode() & 0o300 == 0o300) { return Ok(()); }
        Err(foreign_link())
    };
    while let Some((name, may_be_link)) = pending.pop() {
        if !may_be_link { belongs_to(&folder, led_by.take())?; }
        let parent = if name == root { crate::libc::AT_FDCWD } else { folder.as_raw_fd() };
        let error = match open(parent, &name, SEARCH) {
            Ok(next) => {
                if let Some(user) = led_by {
                    let found = next.metadata()?;
                    let search = if found.uid() == user { 0o100 } else { 0o001 };
                    if found.mode() & search == 0 { return Err(foreign_link()); }
                }
                folder = next;
                continue;
            }
            Err(error) => error,
        };
        if error.kind() == std::io::ErrorKind::NotFound && create_missing {
            belongs_to(&folder, led_by.take())?;
            if unsafe { crate::libc::mkdirat(folder.as_raw_fd(), name.as_ptr(), 0o777) } != 0 {
                let error = std::io::Error::last_os_error();
                if error.kind() != std::io::ErrorKind::AlreadyExists { return Err(error); }
            } else if sync {
                #[cfg(all(test, target_os = "linux"))]
                power_cut::name_is_new(&folder, &name);
                if let Ok(parent) = open(folder.as_raw_fd(), &current, crate::libc::O_RDONLY) { sync_folder(&parent)?; }
            }
            pending.push((name, false));
            continue;
        }
        let Some((owner, target)) = read_link_at(&folder, &name)? else { return Err(error) };
        if !may_be_link {
            return Err(io_invalid_input("a name from the other computer leads through a link"));
        }
        links += 1;
        if links > 40 { return Err(std::io::Error::from_raw_os_error(crate::libc::ELOOP)); }
        if ![0, unsafe { crate::libc::geteuid() }].contains(&owner) {
            if led_by.map_or(false, |user| user != owner) { return Err(foreign_link()); }
            led_by = Some(owner);
        }
        pending.extend(steps(Path::new(std::ffi::OsStr::from_bytes(target.to_bytes())), true)?);
    }
    belongs_to(&folder, led_by)?;
    // Files can be created, renamed and removed in a directory that cannot be read.
    match open(folder.as_raw_fd(), &current, crate::libc::O_RDONLY) {
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => Ok(folder),
        opened => opened,
    }
}

#[cfg(unix)]
fn c_name(name: &str) -> std::io::Result<std::ffi::CString> {
    cstring_from_os_str(std::ffi::OsStr::new(name), "filesystem path")
}

#[cfg(unix)]
fn foreign_link() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::PermissionDenied,
        "the path leads through a link of another user to a directory that is not his; use its real path")
}

#[cfg(windows)]
fn foreign_link() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::PermissionDenied,
        "the path leads through a link that other users can change to a directory that they cannot; use its real path")
}

/// The owner and the target of a link, or `None` for anything else.
#[cfg(unix)]
fn read_link_at(folder: &std::fs::File, name: &std::ffi::CStr) -> std::io::Result<Option<(u32, std::ffi::CString)>> {
    use std::os::unix::io::AsRawFd;

    let link = || -> std::io::Result<Option<crate::libc::stat>> {
        Ok(unix_optional_fstatat_no_follow(folder.as_raw_fd(), name)?
            .filter(|found| unix_file_type(found) == crate::libc::S_IFLNK as crate::libc::mode_t))
    };
    let Some(found) = link()? else { return Ok(None) };
    let mut target = vec![0u8; crate::libc::PATH_MAX as usize];
    let length = unsafe {
        crate::libc::readlinkat(folder.as_raw_fd(), name.as_ptr(), target.as_mut_ptr().cast(), target.len())
    };
    if length < 0 { return Err(std::io::Error::last_os_error()); }
    target.truncate(length as usize);
    // The content of a link never changes, so it was read from the one whose owner is known.
    if !link()?.map_or(false, |now| unix_same_object(&found, &now) && found.st_ctime == now.st_ctime
        && found.st_ctime_nsec == now.st_ctime_nsec) {
        return Err(std::io::Error::new(std::io::ErrorKind::WouldBlock, "a link in the path has just changed"));
    }
    let target = std::ffi::CString::new(target).map_err(|_| io_invalid_input("invalid link"))?;
    Ok(Some((found.st_uid, target)))
}

#[cfg(unix)]
struct UnixDirectoryStream(*mut crate::libc::DIR);

#[cfg(unix)]
impl UnixDirectoryStream {
    fn close(mut self) -> std::io::Result<()> {
        let stream = std::mem::replace(&mut self.0, std::ptr::null_mut());
        if unsafe { crate::libc::closedir(stream) } == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }
}

#[cfg(unix)]
impl Drop for UnixDirectoryStream {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                crate::libc::closedir(self.0);
            }
        }
    }
}

#[cfg(unix)]
fn unix_directory_entry_names(
    directory: &std::fs::File,
) -> std::io::Result<Vec<std::ffi::CString>> {
    let mut names = Vec::new();
    unix_each_entry(directory, &mut |name| { names.push(name.to_owned()); true })?;
    Ok(names)
}

/// Calls `each` for the names in a directory until it returns false.
#[cfg(unix)]
fn unix_each_entry(directory: &std::fs::File, each: &mut dyn FnMut(&std::ffi::CStr) -> bool) -> std::io::Result<()> {
    use std::os::unix::io::IntoRawFd;

    let duplicated_fd = directory.try_clone()?.into_raw_fd();
    let raw_stream = unsafe { crate::libc::fdopendir(duplicated_fd) };
    if raw_stream.is_null() {
        let open_error = std::io::Error::last_os_error();
        unsafe {
            crate::libc::close(duplicated_fd);
        }
        return Err(open_error);
    }
    let stream = UnixDirectoryStream(raw_stream);
    loop {
        errno::set_errno(errno::Errno(0));
        let entry = unsafe { crate::libc::readdir(stream.0) };
        if entry.is_null() {
            let read_errno = errno::errno().0;
            if read_errno == 0 {
                break;
            }
            return Err(std::io::Error::from_raw_os_error(read_errno));
        }
        let name = unsafe {
            std::ffi::CStr::from_ptr((*entry).d_name.as_ptr().cast::<crate::libc::c_char>())
        };
        if name.to_bytes() == b"." || name.to_bytes() == b".." {
            continue;
        }
        if !each(name) { break; }
    }
    stream.close()
}

#[cfg(unix)]
fn unix_fstat(file: &std::fs::File) -> std::io::Result<crate::libc::stat> {
    use std::os::unix::io::AsRawFd;

    let mut stat: crate::libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { crate::libc::fstat(file.as_raw_fd(), &mut stat) } == 0 {
        Ok(stat)
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(unix)]
fn unix_fstatat_no_follow(
    parent_fd: crate::libc::c_int,
    name: &std::ffi::CStr,
) -> std::io::Result<crate::libc::stat> {
    let mut stat: crate::libc::stat = unsafe { std::mem::zeroed() };
    if unsafe {
        crate::libc::fstatat(
            parent_fd,
            name.as_ptr(),
            &mut stat,
            crate::libc::AT_SYMLINK_NOFOLLOW,
        )
    } == 0
    {
        Ok(stat)
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(unix)]
fn unix_file_type(stat: &crate::libc::stat) -> crate::libc::mode_t {
    stat.st_mode & crate::libc::S_IFMT as crate::libc::mode_t
}

#[cfg(unix)]
fn unix_same_object(left: &crate::libc::stat, right: &crate::libc::stat) -> bool {
    left.st_dev == right.st_dev
        && left.st_ino == right.st_ino
        && unix_file_type(left) == unix_file_type(right)
}

#[cfg(unix)]
fn unix_require_same_object(
    expected: &crate::libc::stat,
    actual: &crate::libc::stat,
    context: &str,
) -> std::io::Result<()> {
    if unix_same_object(expected, actual) {
        Ok(())
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!("{context} changed while its retained filesystem authority was active"),
        ))
    }
}

#[cfg(unix)]
fn unix_open_directory_at_no_follow(
    parent_fd: crate::libc::c_int,
    name: &std::ffi::CStr,
    expected: Option<&crate::libc::stat>,
) -> std::io::Result<std::fs::File> {
    use std::os::unix::io::FromRawFd;

    let fd = unsafe {
        crate::libc::openat(
            parent_fd,
            name.as_ptr(),
            crate::libc::O_RDONLY
                | crate::libc::O_DIRECTORY
                | crate::libc::O_CLOEXEC
                | crate::libc::O_NOFOLLOW,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let directory = unsafe { std::fs::File::from_raw_fd(fd) };
    let opened = unix_fstat(&directory)?;
    if unix_file_type(&opened) != crate::libc::S_IFDIR as crate::libc::mode_t {
        return Err(io_invalid_input(
            "opened empty-directory target is not a directory",
        ));
    }
    if let Some(expected) = expected {
        unix_require_same_object(expected, &opened, "empty-directory child")?;
    }
    Ok(directory)
}

#[cfg(unix)]
fn unix_finish_removal(
    parent_fd: crate::libc::c_int,
    name: &std::ffi::CStr,
    context: &str,
) -> std::io::Result<()> {
    match unix_fstatat_no_follow(parent_fd, name) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
        Ok(_) => return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!("{context} was replaced while removal was completing"),
        )),
    }
    // The descriptor stays with its owner.
    let parent = std::mem::ManuallyDrop::new(unsafe {
        <std::fs::File as std::os::unix::io::FromRawFd>::from_raw_fd(parent_fd)
    });
    if let Err(error) = sync_folder(&parent) {
        return Err(std::io::Error::new(
            error.kind(),
            format!("{context} is absent, but parent-directory durability is uncertain: {error}"),
        ));
    }
    Ok(())
}

#[cfg(unix)]
fn unix_remove_symlink_at(
    parent_fd: crate::libc::c_int,
    name: &std::ffi::CStr,
    expected: &crate::libc::stat,
) -> std::io::Result<()> {
    let current = unix_fstatat_no_follow(parent_fd, name)?;
    unix_require_same_object(expected, &current, "empty-directory symlink leaf")?;
    if unix_file_type(&current) != crate::libc::S_IFLNK as crate::libc::mode_t {
        return Err(io_invalid_input(
            "empty-directory symlink leaf changed object type before removal",
        ));
    }
    if unsafe { crate::libc::unlinkat(parent_fd, name.as_ptr(), 0) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    unix_finish_removal(parent_fd, name, "empty-directory symlink leaf")
}

/// Removes an open directory, with `recursive` also the empty directories and the links in it.
#[cfg(unix)]
fn unix_remove_directory_tree(
    parent: &std::fs::File,
    name: std::ffi::CString,
    directory: std::fs::File,
    recursive: bool,
) -> std::io::Result<()> {
    use std::os::unix::io::AsRawFd;

    let children = |directory: &std::fs::File| {
        if recursive { unix_directory_entry_names(directory) } else { Ok(Vec::new()) }
    };
    let mut levels = vec![(name, children(&directory)?.into_iter(), directory)];
    while let Some((_, names, directory)) = levels.last_mut() {
        if let Some(child_name) = names.next() {
            let child = unix_fstatat_no_follow(directory.as_raw_fd(), &child_name)?;
            if unix_file_type(&child) == crate::libc::S_IFDIR as crate::libc::mode_t {
                let child = unix_open_directory_at_no_follow(directory.as_raw_fd(), &child_name, Some(&child))?;
                levels.push((child_name, children(&child)?.into_iter(), child));
            } else if unix_file_type(&child) == crate::libc::S_IFLNK as crate::libc::mode_t {
                unix_remove_symlink_at(directory.as_raw_fd(), &child_name, &child)?;
            }
            continue;
        }
        let Some((name, _, directory)) = levels.pop() else { break };
        let parent = levels.last().map_or(parent, |(_, _, directory)| directory);
        unix_remove_empty_directory(parent.as_raw_fd(), &name, &directory)?;
    }
    Ok(())
}

#[cfg(unix)]
fn unix_remove_empty_directory(
    parent_fd: crate::libc::c_int,
    name: &std::ffi::CStr,
    directory: &std::fs::File,
) -> std::io::Result<()> {
    let opened = unix_fstat(directory)?;
    let current = unix_fstatat_no_follow(parent_fd, name)?;
    unix_require_same_object(&opened, &current, "empty-directory target")?;
    if unix_file_type(&current) != crate::libc::S_IFDIR as crate::libc::mode_t {
        return Err(io_invalid_input(
            "empty-directory target changed object type before removal",
        ));
    }
    // POSIX exposes no portable unlink-by-open-file-description operation. Keep the final
    // name operation relative to the retained parent, re-prove the admitted identity immediately
    // before it, and verify absence immediately afterward. A concurrent writer that can already
    // mutate this exact parent can still exchange the name between the proof and unlinkat, but it
    // cannot redirect this operation through a replacement symlink or another parent pathname.
    if unsafe { crate::libc::unlinkat(parent_fd, name.as_ptr(), crate::libc::AT_REMOVEDIR) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    unix_finish_removal(parent_fd, name, "empty-directory target")
}

#[cfg(unix)]
fn unix_acquire_directory_no_follow(
    path: &Path,
) -> std::io::Result<(std::fs::File, std::ffi::CString, std::fs::File)> {
    use std::os::unix::io::AsRawFd;

    let (name, _) = unix_mutation_entry_name(path)?;
    let parent = open_folder(path.parent().unwrap_or_else(|| Path::new(".")), Path::new(""), false)?;
    let directory = unix_open_directory_at_no_follow(parent.as_raw_fd(), &name, None)?;
    Ok((parent, name, directory))
}

#[cfg(unix)]
fn unix_remove_directory(path: &Path, recursive: bool) -> std::io::Result<()> {
    let (parent, name, directory) = unix_acquire_directory_no_follow(path)?;
    unix_remove_directory_tree(&parent, name, directory, recursive)
}

#[cfg(unix)]
fn unix_remove_file_no_follow(path: &Path) -> std::io::Result<()> {
    use std::os::unix::io::AsRawFd;

    let (name, directory_only) = unix_mutation_entry_name(path)?;
    if directory_only {
        return Err(io_invalid_input("file-removal path has a trailing directory separator"));
    }
    let parent = open_folder(path.parent().unwrap_or_else(|| Path::new(".")), Path::new(""), false)?;
    let admitted = unix_fstatat_no_follow(parent.as_raw_fd(), &name)?;
    if unix_file_type(&admitted) == crate::libc::S_IFDIR as crate::libc::mode_t {
        return Err(io_invalid_input("file-removal target is a directory"));
    }
    let current = unix_fstatat_no_follow(parent.as_raw_fd(), &name)?;
    unix_require_same_object(&admitted, &current, "file-removal target")?;
    // As above, unlinkat remains name-relative on POSIX; the retained parent prevents path
    // redirection and the identity/absence checks detect every observable replacement boundary.
    if unsafe { crate::libc::unlinkat(parent.as_raw_fd(), name.as_ptr(), 0) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    unix_finish_removal(parent.as_raw_fd(), &name, "file-removal target")
}

#[cfg(unix)]
fn unix_create_directory(path: &Path) -> std::io::Result<()> {
    // Walk the complete destination, creating and synchronizing only missing components.
    // The returned no-follow directory handle proves the complete walk, including the final entry.
    let directory = open_folder(path, Path::new(""), true)?;
    drop(directory);
    Ok(())
}

#[cfg(unix)]
fn unix_optional_fstatat_no_follow(
    parent_fd: crate::libc::c_int,
    name: &std::ffi::CStr,
) -> std::io::Result<Option<crate::libc::stat>> {
    match unix_fstatat_no_follow(parent_fd, name) {
        Ok(stat) => Ok(Some(stat)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

#[cfg(unix)]
fn unix_rename(parent: &std::fs::File, from: &std::ffi::CStr, to: &std::ffi::CStr) -> std::io::Result<()> {
    use std::os::unix::io::AsRawFd;
    if unsafe {
        crate::libc::renameat(parent.as_raw_fd(), from.as_ptr(), parent.as_raw_fd(), to.as_ptr())
    } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Renames in two steps, because the new name still finds the file, and the kernel would do nothing.
#[cfg(unix)]
fn unix_change_case(parent: &std::fs::File, from: &std::ffi::CStr, to: &std::ffi::CStr) -> std::io::Result<()> {
    let between = c_name(&format!(".{}.rustdesk.rename", crate::uuid::Uuid::new_v4().simple()))?;
    unix_rename(parent, from, &between)?;
    let renamed = unix_rename(parent, &between, to);
    if renamed.is_err() { unix_rename(parent, &between, from)?; }
    renamed
}

/// Whether both names find one file, because this filesystem ignores the case of letters.
#[cfg(unix)]
fn unix_differ_in_case_only(parent: &std::fs::File, left: &std::ffi::CStr, right: &std::ffi::CStr)
    -> std::io::Result<bool> {
    use std::os::unix::io::AsRawFd;
    if left == right || left.to_string_lossy().to_lowercase() != right.to_string_lossy().to_lowercase() {
        return Ok(false);
    }
    let left = unix_optional_fstatat_no_follow(parent.as_raw_fd(), left)?;
    let right = unix_optional_fstatat_no_follow(parent.as_raw_fd(), right)?;
    Ok(matches!((left, right), (Some(left), Some(right)) if unix_same_object(&left, &right)))
}

#[cfg(unix)]
fn unix_rename_no_replace(
    parent: &std::fs::File,
    source_name: &std::ffi::CStr,
    target_name: &std::ffi::CStr,
) -> std::io::Result<()> {
    use std::os::unix::io::AsRawFd;

    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let result = unsafe {
            crate::libc::syscall(
                crate::libc::SYS_renameat2,
                parent.as_raw_fd(), source_name.as_ptr(),
                parent.as_raw_fd(), target_name.as_ptr(),
                crate::libc::RENAME_NOREPLACE,
            )
        };
        if result == 0 { return Ok(()); }
        let error = std::io::Error::last_os_error();
        if unix_differ_in_case_only(parent, source_name, target_name)? {
            return unix_change_case(parent, source_name, target_name);
        }
        // NFS and many FUSE filesystems cannot do this in one step.
        if !is_unsupported(&error) { return Err(error); }
        if unix_optional_fstatat_no_follow(parent.as_raw_fd(), target_name)?.is_some() {
            return Err(std::io::ErrorKind::AlreadyExists.into());
        }
        unix_rename(parent, source_name, target_name)
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        let result = unsafe {
            crate::libc::renameatx_np(
                parent.as_raw_fd(), source_name.as_ptr(),
                parent.as_raw_fd(), target_name.as_ptr(),
                crate::libc::RENAME_EXCL,
            )
        };
        if result == 0 { return Ok(()); }
        let error = std::io::Error::last_os_error();
        if unix_differ_in_case_only(parent, source_name, target_name)? {
            return unix_change_case(parent, source_name, target_name);
        }
        Err(error)
    }
    #[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos", target_os = "ios")))]
    {
        Err(std::io::Error::new(std::io::ErrorKind::Unsupported,
            "atomic non-replacing rename is unavailable on this platform"))
    }
}

#[cfg(unix)]
fn unix_rename_admitted_entry(
    parent: &std::fs::File,
    source_name: &std::ffi::CStr,
    target_name: &std::ffi::CStr,
    admitted: &crate::libc::stat,
) -> std::io::Result<()> {
    unix_rename_admitted_entry_with(parent, source_name, target_name, admitted, || {
        unix_rename_no_replace(parent, source_name, target_name)
    })
}

#[cfg(unix)]
fn unix_rename_admitted_entry_with(
    parent: &std::fs::File,
    source_name: &std::ffi::CStr,
    target_name: &std::ffi::CStr,
    admitted: &crate::libc::stat,
    rename: impl FnOnce() -> std::io::Result<()>,
) -> std::io::Result<()> {
    use std::os::unix::io::AsRawFd;

    if source_name == target_name {
        let current = unix_fstatat_no_follow(parent.as_raw_fd(), source_name)?;
        return unix_require_same_object(admitted, &current, "rename source");
    }
    let current = unix_fstatat_no_follow(parent.as_raw_fd(), source_name)?;
    unix_require_same_object(admitted, &current, "rename source")?;
    // Destination vacancy is enforced atomically. Source identity still has a final name-exchange
    // window on Unix; the identity checks make observable mismatches caller-visible.
    rename()?;

    let renamed = unix_fstatat_no_follow(parent.as_raw_fd(), target_name).map_err(|error| {
        std::io::Error::new(
            error.kind(),
            format!("rename completed, but target finality could not be proved: {error}"),
        )
    })?;
    unix_require_same_object(admitted, &renamed, "renamed target").map_err(|error| {
        std::io::Error::new(
            error.kind(),
            format!("rename completed, but target identity is uncertain: {error}"),
        )
    })?;
    match unix_optional_fstatat_no_follow(parent.as_raw_fd(), source_name) {
        Ok(None) => {}
        Ok(Some(_)) if unix_differ_in_case_only(parent, source_name, target_name)? => {}
        Ok(Some(_)) => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "rename completed, but the source name was replaced before finality",
            ));
        }
        Err(error) => {
            return Err(std::io::Error::new(
                error.kind(),
                format!("rename completed, but source-name absence is uncertain: {error}"),
            ));
        }
    }
    sync_folder(parent).map_err(|error| {
        std::io::Error::new(
            error.kind(),
            format!("rename is visible, but parent-directory durability is uncertain: {error}"),
        )
    })
}

#[cfg(unix)]
fn unix_rename_entry(path: &Path, new_name: &str) -> std::io::Result<()> {
    use std::os::unix::io::AsRawFd;

    let (source_name, directory_only) = unix_mutation_entry_name(path)?;
    let parent = open_folder(path.parent().unwrap_or_else(|| Path::new(".")), Path::new(""), false)?;
    let target_name = cstring_from_os_str(std::ffi::OsStr::new(new_name), "rename target")?;
    let admitted = unix_fstatat_no_follow(parent.as_raw_fd(), &source_name)?;
    if directory_only && unix_file_type(&admitted) != crate::libc::S_IFDIR as crate::libc::mode_t {
        return Err(io_invalid_input("rename source with a trailing separator is not a directory"));
    }
    unix_rename_admitted_entry(&parent, &source_name, &target_name, &admitted)
}

/// Whether an error only says that a filesystem does not have an operation.
fn is_unsupported(error: &std::io::Error) -> bool {
    #[cfg(unix)]
    let codes = [crate::libc::EINVAL, crate::libc::ENOSYS, crate::libc::ENOTSUP, crate::libc::EOPNOTSUPP,
        crate::libc::ENOTTY];
    #[cfg(windows)]
    let codes = [winapi::shared::winerror::ERROR_INVALID_FUNCTION as i32,
        winapi::shared::winerror::ERROR_NOT_SUPPORTED as i32];
    codes.iter().any(|code| error.raw_os_error() == Some(*code))
}

/// The modification time, or 0 if it is unknown or before 1970, which the protocol cannot express.
fn seconds_since_epoch(metadata: &std::fs::Metadata) -> u64 {
    metadata.modified().ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |time| time.as_secs())
}

fn milliseconds_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_millis() as u64)
}

fn is_name_too_long(error: &std::io::Error) -> bool {
    #[cfg(unix)]
    let code = crate::libc::ENAMETOOLONG;
    #[cfg(windows)]
    let code = winapi::shared::winerror::ERROR_FILENAME_EXCED_RANGE as i32;
    error.raw_os_error() == Some(code)
}

fn unless_unsupported(result: std::io::Result<()>) -> std::io::Result<()> {
    match result {
        Err(error) if is_unsupported(&error) => Ok(()),
        result => result,
    }
}

fn sync_file(file: &std::fs::File) -> std::io::Result<()> {
    unless_unsupported(file.sync_all())?;
    #[cfg(all(test, target_os = "linux"))]
    power_cut::content_is_synced(file);
    // Darwin's fsync only pushes host caches to the drive. F_FULLFSYNC additionally asks the device
    // to flush its own cache.
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        use std::os::unix::io::AsRawFd;
        if unsafe { crate::libc::fcntl(file.as_raw_fd(), crate::libc::F_FULLFSYNC, 0 as crate::libc::c_int) } != 0 {
            unless_unsupported(Err(std::io::Error::last_os_error()))?;
        }
    }
    Ok(())
}

/// Synchronizes a directory if that is possible: SMB does not have it, and it takes the permission to
/// read the directory.
#[cfg(unix)]
fn sync_folder(folder: &std::fs::File) -> std::io::Result<()> {
    use std::os::unix::io::AsRawFd;
    let flags = unsafe { crate::libc::fcntl(folder.as_raw_fd(), crate::libc::F_GETFL) };
    if flags < 0 { return Err(std::io::Error::last_os_error()); }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let search_only = flags & crate::libc::O_PATH != 0;
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    let search_only = flags & APPLE_O_SEARCH != 0;
    #[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos", target_os = "ios")))]
    let search_only = false;
    if search_only { return Ok(()); }
    unless_unsupported(folder.sync_all())?;
    #[cfg(all(test, target_os = "linux"))]
    power_cut::folder_is_synced(folder);
    Ok(())
}

/// Takes the file for this process. Returns false if another transfer has it. A filesystem without
/// locks cannot tell.
fn try_lock(file: &std::fs::File) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        if unsafe { crate::libc::flock(file.as_raw_fd(), crate::libc::LOCK_EX | crate::libc::LOCK_NB) } == 0 {
            return true;
        }
        std::io::Error::last_os_error().kind() != std::io::ErrorKind::WouldBlock
    }
    // There it is opened so that nobody else can write it.
    #[cfg(windows)]
    {
        let _ = file;
        true
    }
}

/// Opens a regular file to continue it, and nothing else: already opening a device or a FIFO can have an
/// effect.
#[cfg(unix)]
fn open_regular_child(parent: &std::fs::File, name: &std::ffi::CStr) -> std::io::Result<std::fs::File> {
    use std::os::unix::io::{AsRawFd, FromRawFd};

    let open = |parent: i32, name: &std::ffi::CStr, flags: i32| {
        let fd = unsafe { crate::libc::openat(parent, name.as_ptr(), flags | crate::libc::O_CLOEXEC) };
        if fd < 0 { return Err(std::io::Error::last_os_error()); }
        Ok(unsafe { std::fs::File::from_raw_fd(fd) })
    };
    let not_a_file = || io_invalid_input("the part of a received file is not a file");
    let access = crate::libc::O_RDWR | crate::libc::O_NONBLOCK | crate::libc::O_NOCTTY;
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let found = open(parent.as_raw_fd(), name, crate::libc::O_PATH | crate::libc::O_NOFOLLOW)?;
        if !found.metadata()?.is_file() { return Err(not_a_file()); }
        open(crate::libc::AT_FDCWD, &c_name(&format!("/proc/thread-self/fd/{}", found.as_raw_fd()))?, access)
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        let found = unix_fstatat_no_follow(parent.as_raw_fd(), name)?;
        if unix_file_type(&found) != crate::libc::S_IFREG as crate::libc::mode_t { return Err(not_a_file()); }
        let file = open(parent.as_raw_fd(), name, access | crate::libc::O_NOFOLLOW)?;
        if !file.metadata()?.is_file() { return Err(not_a_file()); }
        Ok(file)
    }
}

/// Directories and files relative to an open directory, for Windows.
///
/// Win32 resolves a whole path on every call, so another account could put a junction into a parent
/// directory between two of them. `NtCreateFile` opens a name relative to the handle of a directory,
/// like `openat`. This module opens the drive or share once and then one component after the other, and
/// it renames and deletes through the handle of the file itself.
#[cfg(windows)]
mod nt_nofollow {
    use std::ffi::OsStr;
    use std::io;
    use std::mem::{size_of, zeroed};
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::path::{Component, Path};
    use std::ptr::{copy_nonoverlapping, null_mut};

    use ntapi::ntioapi::{
        FileAttributeTagInformation, FileBasicInformation, FileDirectoryInformation, FileDispositionInformation,
        FileDispositionInformationEx, FileRenameInformation, NtCreateFile, NtFsControlFile, NtQueryDirectoryFile,
        NtQueryInformationFile, NtSetInformationFile, FILE_ATTRIBUTE_TAG_INFORMATION, FILE_BASIC_INFORMATION,
        FILE_DIRECTORY_FILE, FILE_DIRECTORY_INFORMATION, FILE_DISPOSITION_INFORMATION,
        FILE_CREATE, FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_FOR_BACKUP_INTENT, FILE_OPEN_IF,
        FILE_OPEN_REPARSE_POINT, FILE_RENAME_INFORMATION, FILE_SYNCHRONOUS_IO_NONALERT,
        FILE_INFORMATION_CLASS, IO_STATUS_BLOCK,
    };
    use winapi::shared::ntdef::{
        HANDLE, NTSTATUS, NT_SUCCESS, OBJECT_ATTRIBUTES, OBJ_CASE_INSENSITIVE, UNICODE_STRING,
    };
    use super::windows_links::{all_can_change, all_can_remove, is_trusted, target, who_can_change};
    use winapi::um::fileapi::{GetFileInformationByHandle, GetVolumeInformationByHandleW, BY_HANDLE_FILE_INFORMATION};
    use winapi::um::winbase::FILE_FLAG_BACKUP_SEMANTICS;
    use winapi::um::winnt::{
        DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_LIST_DIRECTORY, FILE_PERSISTENT_ACLS,
        FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE,
        READ_CONTROL, SYNCHRONIZE,
    };

    const SHARE_ALL: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
    // STATUS codes mapped to io::ErrorKind::NotFound so a missing artifact is a no-op (ENOENT twin).
    const STATUS_NO_SUCH_FILE: NTSTATUS = 0xC000_000Fu32 as NTSTATUS;
    const STATUS_OBJECT_NAME_NOT_FOUND: NTSTATUS = 0xC000_0034u32 as NTSTATUS;
    const STATUS_OBJECT_NAME_COLLISION: NTSTATUS = 0xC000_0035u32 as NTSTATUS;
    const STATUS_OBJECT_PATH_NOT_FOUND: NTSTATUS = 0xC000_003Au32 as NTSTATUS;
    const STATUS_OBJECT_NAME_INVALID: NTSTATUS = 0xC000_0033u32 as NTSTATUS;
    const STATUS_INVALID_PARAMETER: NTSTATUS = 0xC000_000Du32 as NTSTATUS;
    const STATUS_NOT_SUPPORTED: NTSTATUS = 0xC000_00BBu32 as NTSTATUS;
    const STATUS_INVALID_INFO_CLASS: NTSTATUS = 0xC000_0003u32 as NTSTATUS;
    const STATUS_INVALID_DEVICE_REQUEST: NTSTATUS = 0xC000_0010u32 as NTSTATUS;
    const STATUS_NOT_IMPLEMENTED: NTSTATUS = 0xC000_0002u32 as NTSTATUS;
    const STATUS_NO_MORE_FILES: NTSTATUS = 0x8000_0006u32 as NTSTATUS;
    const DIRECTORY_QUERY_BUFFER_BYTES: usize = 64 * 1024;

    #[derive(Clone, Copy, Eq, PartialEq)]
    enum ReparseRequirement {
        Absent,
        Present,
        Either,
    }

    #[repr(C)]
    struct FileDispositionInformationExBuffer {
        flags: u32,
    }

    const FILE_DISPOSITION_DELETE: u32 = 0x0000_0001;
    const FILE_DISPOSITION_POSIX_SEMANTICS: u32 = 0x0000_0002;

    fn invalid(msg: &'static str) -> io::Error {
        io::Error::new(io::ErrorKind::InvalidInput, msg)
    }

    fn nt_err(status: NTSTATUS) -> io::Error {
        if status == STATUS_NO_SUCH_FILE
            || status == STATUS_OBJECT_NAME_NOT_FOUND
            || status == STATUS_OBJECT_PATH_NOT_FOUND
        {
            io::Error::from(io::ErrorKind::NotFound)
        } else if status == STATUS_OBJECT_NAME_COLLISION {
            io::Error::from(io::ErrorKind::AlreadyExists)
        } else if status == STATUS_OBJECT_NAME_INVALID {
            io::Error::new(io::ErrorKind::InvalidInput, super::words::NAME)
        } else {
            io::Error::from_raw_os_error(unsafe { ntapi::ntrtl::RtlNtStatusToDosError(status) } as i32)
        }
    }

    /// Asks the drive about an open file.
    unsafe fn nt_query<T>(handle: HANDLE, class: FILE_INFORMATION_CLASS, found: &mut T) -> NTSTATUS {
        #[cfg(test)]
        if let Some(refused) = Windows10Stick::refuses(handle, class) { return refused; }
        let mut iosb: IO_STATUS_BLOCK = zeroed();
        NtQueryInformationFile(handle, &mut iosb, (found as *mut T).cast(), size_of::<T>() as u32, class)
    }

    /// Changes something about an open file.
    unsafe fn nt_set<T>(handle: HANDLE, class: FILE_INFORMATION_CLASS, information: *mut T, length: u32) -> NTSTATUS {
        #[cfg(test)]
        if let Some(refused) = Windows10Stick::refuses(handle, class) { return refused; }
        let mut iosb: IO_STATUS_BLOCK = zeroed();
        NtSetInformationFile(handle, &mut iosb, information.cast(), length, class)
    }

    /// While it exists, everything in its folder answers like a stick with FAT32 or exFAT in Windows 10 (build 19044.1288).
    /// The answers are those of the real one, which was asked for each of these.
    #[cfg(test)]
    pub(super) struct Windows10Stick(Vec<u16>);

    #[cfg(test)]
    static STICKS: std::sync::Mutex<Vec<Vec<u16>>> = std::sync::Mutex::new(Vec::new());

    #[cfg(test)]
    impl Windows10Stick {
        pub(super) fn new(folder: &Path) -> Self {
            let folder: Vec<u16> = std::fs::canonicalize(folder).unwrap().as_os_str().encode_wide().collect();
            STICKS.lock().unwrap().push(folder.clone());
            Self(folder)
        }

        fn refuses(handle: HANDLE, class: FILE_INFORMATION_CLASS) -> Option<NTSTATUS> {
            let sticks = STICKS.lock().unwrap().clone();
            if sticks.is_empty() { return None; }
            let mut path = vec![0u16; 4096];
            let length = unsafe {
                winapi::um::fileapi::GetFinalPathNameByHandleW(handle, path.as_mut_ptr(), path.len() as u32, 0)
            } as usize;
            assert!(length > 0 && length < path.len(), "an open file without a path");
            if !sticks.iter().any(|stick| path[..length].starts_with(stick)) { return None; }
            #[allow(non_upper_case_globals)]
            match class {
                FileBasicInformation | FileRenameInformation | FileDispositionInformation => None,
                FileAttributeTagInformation | FileDispositionInformationEx => Some(STATUS_INVALID_PARAMETER),
                _ => panic!("nobody has asked Windows 10 for {class}"),
            }
        }
    }

    #[cfg(test)]
    impl Drop for Windows10Stick {
        fn drop(&mut self) { STICKS.lock().unwrap().retain(|stick| *stick != self.0); }
    }

    pub(super) unsafe fn nt_attributes(handle: HANDLE) -> io::Result<u32> {
        nt_attribute_tag(handle).map(|tag| tag.FileAttributes)
    }

    unsafe fn nt_basic(handle: HANDLE) -> io::Result<FILE_BASIC_INFORMATION> {
        let mut found: FILE_BASIC_INFORMATION = zeroed();
        let status = nt_query(handle, FileBasicInformation, &mut found);
        if NT_SUCCESS(status) { Ok(found) } else { Err(nt_err(status)) }
    }

    /// When the file or its name was changed. FAT does not have it.
    unsafe fn nt_change_time(handle: HANDLE) -> io::Result<Option<std::time::SystemTime>> {
        const UNIX_BEGINS: i64 = 116_444_736_000_000_000;
        let found = nt_basic(handle)?;
        let ticks = (*found.ChangeTime.QuadPart()).saturating_sub(UNIX_BEGINS);
        if ticks <= 0 { return Ok(None); }
        Ok(std::time::UNIX_EPOCH.checked_add(std::time::Duration::from_micros(ticks as u64 / 10)))
    }

    /// The attributes, and what kind of reparse point it is. FAT and exFAT have none, and refuse the question for the kind
    /// with `STATUS_INVALID_PARAMETER`.
    unsafe fn nt_attribute_tag(handle: HANDLE) -> io::Result<FILE_ATTRIBUTE_TAG_INFORMATION> {
        let mut tag: FILE_ATTRIBUTE_TAG_INFORMATION = zeroed();
        tag.FileAttributes = nt_basic(handle)?.FileAttributes;
        if tag.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0 { return Ok(tag); }
        let status = nt_query(handle, FileAttributeTagInformation, &mut tag);
        if NT_SUCCESS(status) {
            Ok(tag)
        } else {
            Err(nt_err(status))
        }
    }

    pub(super) fn nt_file_identity(handle: HANDLE) -> io::Result<(u32, u32, u32)> {
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { zeroed() };
        if unsafe { GetFileInformationByHandle(handle, &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
        ))
    }

    fn validate_component_wide(wide: &[u16]) -> io::Result<()> {
        if wide.is_empty() {
            return Err(invalid("empty path component"));
        }
        if wide
            .iter()
            .any(|&c| c == 0 || c == b'\\' as u16 || c == b'/' as u16 || c == b':' as u16)
        {
            return Err(invalid("illegal character in path component"));
        }
        Ok(())
    }

    /// A `Normal` path component -> UTF-16, rejecting NUL / separators / drive-colon.
    fn component_wide(os: &OsStr) -> io::Result<Vec<u16>> {
        let w: Vec<u16> = os.encode_wide().collect();
        validate_component_wide(&w)?;
        Ok(w)
    }

    fn file_name_wide(path: &Path) -> io::Result<Vec<u16>> {
        component_wide(
            path.file_name()
                .ok_or_else(|| invalid("filesystem path has no file name"))?,
        )
    }

    fn parent_dir(path: &Path) -> io::Result<&Path> {
        path.parent()
            .ok_or_else(|| invalid("filesystem path has no parent directory"))
    }

    /// The core reparse-safe, handle-relative open — the `openat(O_NOFOLLOW)` analogue. `parent` is
    /// a directory HANDLE; `name` a bare component (UTF-16, not NUL-terminated). ALWAYS no-follow
    /// (`FILE_OPEN_REPARSE_POINT`) + synchronous. Creation authority is returned before metadata
    /// validation so a creator can retire its exact new object if validation fails.
    /// With `follow`, the target of a reparse point is opened instead of the point itself.
    pub(super) unsafe fn nt_open_at_raw(
        parent: HANDLE,
        name: &[u16],
        desired_access: u32,
        disposition: u32,
        create_options: u32,
        share_access: u32,
        follow: bool,
    ) -> io::Result<OwnedHandle> {
        validate_component_wide(name)?;
        nt_open_raw(parent, name, desired_access, disposition, create_options, share_access, follow)
    }

    /// Opens the same object again, with other rights.
    unsafe fn nt_reopen(object: HANDLE, desired_access: u32) -> io::Result<OwnedHandle> {
        nt_open_raw(object, &[], desired_access, FILE_OPEN, FILE_OPEN_FOR_BACKUP_INTENT, SHARE_ALL, false)
    }

    unsafe fn nt_open_raw(
        parent: HANDLE,
        name: &[u16],
        desired_access: u32,
        disposition: u32,
        create_options: u32,
        share_access: u32,
        follow: bool,
    ) -> io::Result<OwnedHandle> {
        let nbytes = name
            .len()
            .checked_mul(2)
            .filter(|n| *n <= u16::MAX as usize)
            .ok_or_else(|| invalid("path component too long"))?;
        // `ustr`, `oa` (and the `name` slice) must all outlive the NtCreateFile call.
        let mut ustr = UNICODE_STRING {
            Length: nbytes as u16,        // bytes, not chars; no NUL counted
            MaximumLength: nbytes as u16, // bytes
            Buffer: name.as_ptr() as *mut u16,
        };
        let mut oa: OBJECT_ATTRIBUTES = zeroed();
        oa.Length = size_of::<OBJECT_ATTRIBUTES>() as u32;
        oa.RootDirectory = parent; // the openat anchor: resolve relative to this handle
        oa.ObjectName = &mut ustr;
        oa.Attributes = OBJ_CASE_INSENSITIVE; // Windows-native case handling

        let mut handle: HANDLE = null_mut();
        let mut iosb: IO_STATUS_BLOCK = zeroed();
        let status = NtCreateFile(
            &mut handle,
            // SYNCHRONIZE is mandatory with FILE_SYNCHRONOUS_IO_NONALERT; FILE_READ_ATTRIBUTES is
            // needed for the reparse query below (matches the cap-std reference).
            desired_access | SYNCHRONIZE | FILE_READ_ATTRIBUTES,
            &mut oa,
            &mut iosb,
            null_mut(),
            FILE_ATTRIBUTE_NORMAL,
            share_access,
            disposition,
            create_options | FILE_SYNCHRONOUS_IO_NONALERT
                | if follow { 0 } else { FILE_OPEN_REPARSE_POINT },
            null_mut(),
            0,
        );
        if !NT_SUCCESS(status) {
            return Err(nt_err(status));
        }
        // Own the handle immediately so every error path closes it (no leak, no double-close).
        Ok(OwnedHandle::from_raw_handle(handle as _))
    }

    /// Open and validate the endpoint's required reparse role on the retained handle.
    unsafe fn nt_open_at(
        parent: HANDLE,
        name: &[u16],
        desired_access: u32,
        disposition: u32,
        create_options: u32,
        reparse_requirement: ReparseRequirement,
    ) -> io::Result<OwnedHandle> {
        let owned = nt_open_at_raw(parent, name, desired_access, disposition, create_options, SHARE_ALL, false)?;
        let handle = owned.as_raw_handle() as HANDLE;
        let attributes = match nt_attributes(handle) {
            Ok(attributes) => attributes,
            Err(error) => {
                return Err(io::Error::new(
                    error.kind(),
                    format!(
                        "could not verify reparse status of filesystem object; refusing: {error}"
                    ),
                ));
            }
        };
        let is_reparse = attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0;
        match reparse_requirement {
            ReparseRequirement::Absent if is_reparse => {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "reparse-point filesystem component is not allowed",
                ));
            }
            ReparseRequirement::Present if !is_reparse => {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "filesystem object changed from a reparse leaf before acquisition",
                ));
            }
            _ => {}
        }
        Ok(owned)
    }

    enum Entry {
        Directory(OwnedHandle),
        /// The junction, the mounted volume or the symbolic link itself.
        Link(OwnedHandle),
    }

    /// Opens one directory of a path. A reparse point that is no link, such as a directory of OneDrive,
    /// is opened like any other directory.
    fn open_dir_at(parent: HANDLE, name: &[u16], create: bool) -> io::Result<Entry> {
        const NAME_SURROGATE: u32 = 0x2000_0000;
        let open = |disposition: u32, follow: bool| unsafe {
            nt_open_at_raw(parent, name, FILE_LIST_DIRECTORY | FILE_TRAVERSE, disposition,
                FILE_DIRECTORY_FILE | FILE_OPEN_FOR_BACKUP_INTENT, SHARE_ALL, follow)
        };
        let entry = open(if create { FILE_OPEN_IF } else { FILE_OPEN }, false)?;
        let tag = unsafe { nt_attribute_tag(entry.as_raw_handle() as HANDLE)? };
        if tag.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0 { return Ok(Entry::Directory(entry)); }
        if tag.ReparseTag & NAME_SURROGATE == 0 {
            let folder = open(FILE_OPEN, true)?;
            if nt_file_identity(folder.as_raw_handle() as HANDLE)? == nt_file_identity(entry.as_raw_handle() as HANDLE)? {
                return Ok(Entry::Directory(folder));
            }
        }
        Ok(Entry::Link(entry))
    }

    /// Whether this volume keeps owners and permissions. FAT does not.
    fn keeps_permissions(object: HANDLE) -> io::Result<bool> {
        let mut flags = 0;
        if unsafe {
            GetVolumeInformationByHandleW(object, null_mut(), 0, null_mut(), null_mut(), &mut flags, null_mut(), 0)
        } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(flags & FILE_PERSISTENT_ACLS != 0)
    }

    /// The owner of a file if another account can have put it here. Without administrator rights, this
    /// process can do nothing with it that the other account could make use of.
    pub(super) fn foreign_owner(file: &std::fs::File) -> io::Result<Option<String>> {
        let file = file.as_raw_handle() as HANDLE;
        if !is_elevated()? || !keeps_permissions(file)? { return Ok(None); }
        let owner = crate::config::windows_object_security(file)?.owner;
        Ok(Some(owner).filter(|owner| !matches!(crate::config::windows_trusted_user(), Ok(user) if is_trusted(owner, user.as_deref()))))
    }

    fn link_target(link: HANDLE) -> io::Result<std::path::PathBuf> {
        use std::os::windows::ffi::OsStringExt;
        const FSCTL_GET_REPARSE_POINT: u32 = 0x0009_00a8;
        const MAXIMUM_REPARSE_DATA_BUFFER_SIZE: usize = 16 * 1024;
        let mut data = vec![0u8; MAXIMUM_REPARSE_DATA_BUFFER_SIZE];
        let mut iosb: IO_STATUS_BLOCK = unsafe { zeroed() };
        let status = unsafe {
            NtFsControlFile(link, null_mut(), None, null_mut(), &mut iosb, FSCTL_GET_REPARSE_POINT, null_mut(), 0,
                data.as_mut_ptr().cast(), data.len() as u32)
        };
        if !NT_SUCCESS(status) { return Err(nt_err(status)); }
        data.truncate(iosb.Information);
        target(&data).map(|path| std::ffi::OsString::from_wide(&path).into())
            .ok_or_else(|| invalid("the path leads through a link of an unknown kind; use its real path"))
    }

    /// An open directory, and the other accounts that can have led this process here through a link. It does
    /// nothing here that they could not do themselves, or they would make use of its rights.
    #[derive(Debug)]
    pub(super) struct Directory {
        handle: OwnedHandle,
        led_by: Vec<String>,
    }

    impl AsRawHandle for Directory {
        fn as_raw_handle(&self) -> std::os::windows::io::RawHandle { self.handle.as_raw_handle() }
    }

    impl Directory {
        fn security(object: HANDLE) -> io::Result<crate::config::WindowsObjectSecurity> {
            let readable = unsafe { nt_reopen(object, READ_CONTROL)? };
            crate::config::windows_object_security(readable.as_raw_handle() as HANDLE)
        }

        fn arrive(self) -> io::Result<Self> {
            let here = self.handle.as_raw_handle() as HANDLE;
            if !self.led_by.is_empty() && keeps_permissions(here)? && !all_can_change(&Self::security(here)?, &self.led_by) {
                return Err(super::foreign_link());
            }
            Ok(self)
        }

        /// Goes on into a directory that is in this one.
        fn enter(self, next: OwnedHandle) -> io::Result<Self> {
            Self { handle: next, led_by: self.led_by }.arrive()
        }

        /// Fails if this object, which is in this directory, must not be renamed, replaced or removed.
        fn may_remove(&self, object: HANDLE) -> io::Result<()> {
            if self.led_by.is_empty() || !keeps_permissions(object)? { return Ok(()); }
            let here = Self::security(self.handle.as_raw_handle() as HANDLE)?;
            if !all_can_remove(&here, &Self::security(object)?, &self.led_by) { return Err(super::foreign_link()); }
            Ok(())
        }
    }

    enum Step {
        Name(std::ffi::OsString),
        /// The end of the path of a link. These other accounts can have led this process here.
        Arrived(Vec<String>),
    }

    /// Opens the directory that the user has selected, for a process with administrator rights.
    /// `windows_links` says which links it follows. Each directory is opened in the one before it, so
    /// that nobody can exchange what has been checked.
    fn open_selected(selected: &Path, create_missing: bool) -> io::Result<Directory> {
        let user = crate::config::windows_trusted_user()?;
        let mut path = std::env::current_dir()?.join(selected);
        // The next step is the last one.
        let mut pending = Vec::new();
        let arrives = |pending: &[Step]| !pending.iter().any(|step| matches!(step, Step::Arrived(_)));
        let mut links = 0;
        let mut led_by = Vec::new();
        loop {
            let mut parts = Vec::new();
            for component in path.components() {
                match component {
                    Component::ParentDir => { if parts.len() > 2 { parts.pop(); } }
                    Component::CurDir => {}
                    component => parts.push(component),
                }
            }
            if parts.get(1) != Some(&Component::RootDir) {
                return Err(invalid("the path does not start at a drive or a share"));
            }
            pending.extend(parts.drain(2..).rev().map(|name| Step::Name(name.as_os_str().to_owned())));
            let mut here: std::path::PathBuf = parts.iter().collect();
            let mut folder = open_directory(&here)?;
            let link = loop {
                let name = match pending.pop() {
                    None => return Directory { handle: folder, led_by }.arrive(),
                    Some(Step::Name(name)) => name,
                    Some(Step::Arrived(others)) => {
                        led_by.extend(others);
                        let arrived = Directory { handle: folder, led_by }.arrive()?;
                        (folder, led_by) = (arrived.handle, arrived.led_by);
                        continue;
                    }
                };
                let has_arrived = arrives(&pending);
                match open_dir_at(folder.as_raw_handle() as HANDLE, &component_wide(&name)?, create_missing && has_arrived)? {
                    // They can exchange a folder for a link at any time, so everything below their link counts.
                    Entry::Directory(next) if has_arrived => {
                        let entered = Directory { handle: next, led_by }.arrive()?;
                        (folder, led_by) = (entered.handle, entered.led_by);
                    }
                    Entry::Directory(next) => folder = next,
                    Entry::Link(link) => break link,
                }
                here.push(name);
            };
            links += 1;
            if links > 40 { return Err(invalid("the path has too many links")); }
            let link = unsafe { nt_reopen(link.as_raw_handle() as HANDLE, READ_CONTROL)? };
            let security = crate::config::windows_object_security(link.as_raw_handle() as HANDLE)?;
            pending.push(Step::Arrived(who_can_change(&security, user.as_deref())));
            path = here.join(link_target(link.as_raw_handle() as HANDLE)?);
        }
    }

    /// The drive with a folder or a file, which nobody opens for anything else.
    pub(super) fn drive_at(path: &Path) -> io::Result<u64> {
        let found = std::fs::OpenOptions::new().access_mode(FILE_READ_ATTRIBUTES).share_mode(SHARE_ALL)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(path)?;
        nt_file_identity(found.as_raw_handle() as HANDLE).map(|(volume, _, _)| volume.into())
    }

    /// Opens a directory as the system does, with all links in its path.
    fn open_directory(path: &Path) -> io::Result<OwnedHandle> {
        let open = |access: u32| std::fs::OpenOptions::new().access_mode(access).share_mode(SHARE_ALL)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(path);
        // Files can be created, renamed and removed in a directory that cannot be listed.
        Ok(OwnedHandle::from(open(FILE_LIST_DIRECTORY | FILE_TRAVERSE | SYNCHRONIZE).or_else(|_| open(0))?))
    }

    fn is_elevated() -> io::Result<bool> {
        use winapi::um::{
            processthreadsapi::{GetCurrentProcess, OpenProcessToken},
            securitybaseapi::GetTokenInformation,
            winnt::{TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY},
        };
        let mut token: HANDLE = null_mut();
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let token = unsafe { OwnedHandle::from_raw_handle(token as _) };
        let mut elevation: TOKEN_ELEVATION = unsafe { zeroed() };
        let mut length = 0;
        if unsafe {
            GetTokenInformation(token.as_raw_handle() as HANDLE, TokenElevation,
                (&mut elevation as *mut TOKEN_ELEVATION).cast(), size_of::<TOKEN_ELEVATION>() as u32, &mut length)
        } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(elevation.TokenIsElevated != 0)
    }

    /// Opens the directory `below` in `selected`, and creates what is missing. The user chose `selected`.
    /// `below` comes from the other computer, and no link is followed in it.
    ///
    /// A process without administrator rights opens `selected` as the system does. Another account
    /// that leads it through a link gains only what this account may do by itself.
    pub(super) fn open_folder(selected: &Path, below: &Path, create_missing: bool) -> io::Result<Directory> {
        let folder = if is_elevated()? {
            open_selected(selected, create_missing)?
        } else {
            if create_missing { std::fs::create_dir_all(selected)?; }
            Directory { handle: open_directory(selected)?, led_by: Vec::new() }
        };
        open_folder_in(folder, below, create_missing)
    }

    /// Opens `below` in an open directory, without following links.
    pub(super) fn open_folder_in(mut folder: Directory, below: &Path, create_missing: bool) -> io::Result<Directory> {
        for component in below.components() {
            let name = match component {
                Component::Normal(name) => component_wide(name)?,
                Component::CurDir => continue,
                _ => return Err(invalid("the path leads out of the selected directory")),
            };
            folder = match open_dir_at(folder.as_raw_handle() as HANDLE, &name, create_missing)? {
                Entry::Directory(next) => folder.enter(next)?,
                Entry::Link(_) => return Err(invalid("a name from the other computer leads through a link")),
            };
        }
        Ok(folder)
    }

    pub(super) fn drive_of(folder: &Directory) -> io::Result<u64> {
        nt_file_identity(folder.as_raw_handle() as HANDLE).map(|(volume, _, _)| volume.into())
    }

    pub(super) fn identity(folder: &Directory) -> io::Result<(u64, u64)> {
        nt_file_identity(folder.as_raw_handle() as HANDLE)
            .map(|(volume, high, low)| (volume.into(), u64::from(high) << 32 | u64::from(low)))
    }

    fn walk_to_parent(parent_path: &Path, create_missing: bool) -> io::Result<Directory> {
        open_folder(parent_path, Path::new(""), create_missing)
    }

    unsafe fn nt_set_dispose_delete(handle: HANDLE) -> io::Result<()> {
        // ntapi 0.4 spells the field `DeleteFileA` (a naming artifact); it is the BOOLEAN DeleteFile.
        let mut info = FILE_DISPOSITION_INFORMATION { DeleteFileA: 1 };
        let st = nt_set(handle, FileDispositionInformation, &mut info, size_of::<FILE_DISPOSITION_INFORMATION>() as u32);
        if NT_SUCCESS(st) {
            Ok(())
        } else {
            Err(nt_err(st))
        }
    }

    unsafe fn nt_set_posix_dispose_delete(handle: HANDLE) -> io::Result<()> {
        // With POSIX semantics, the name of this exact object is gone when this handle closes, even
        // if another process has the object open. FAT, exFAT and many shares do not have that. There
        // the name disappears with the last handle.
        let mut info = FileDispositionInformationExBuffer {
            flags: FILE_DISPOSITION_DELETE | FILE_DISPOSITION_POSIX_SEMANTICS,
        };
        let st = nt_set(handle, FileDispositionInformationEx, &mut info,
            size_of::<FileDispositionInformationExBuffer>() as u32);
        if NT_SUCCESS(st) {
            Ok(())
        } else if [STATUS_INVALID_PARAMETER, STATUS_NOT_SUPPORTED, STATUS_INVALID_INFO_CLASS,
            STATUS_INVALID_DEVICE_REQUEST, STATUS_NOT_IMPLEMENTED].contains(&st) {
            nt_set_dispose_delete(handle)
        } else {
            Err(nt_err(st))
        }
    }

    struct DirectoryEntry {
        name: Vec<u16>,
        attributes: u32,
    }

    fn query_directory_entries(
        directory: HANDLE,
    ) -> io::Result<Vec<DirectoryEntry>> {
        let mut entries = Vec::new();
        each_directory_entry(directory, &mut |entry| { entries.push(entry); true })?;
        Ok(entries)
    }

    /// Calls `each` for the entries of a directory until it returns false.
    fn each_directory_entry(directory: HANDLE, each: &mut dyn FnMut(DirectoryEntry) -> bool) -> io::Result<()> {
        let mut restart_scan = true;
        loop {
            // Vec<u64> supplies the alignment required by FILE_DIRECTORY_INFORMATION.
            let mut buffer = vec![0u64; DIRECTORY_QUERY_BUFFER_BYTES / size_of::<u64>()];
            let mut iosb: IO_STATUS_BLOCK = unsafe { zeroed() };
            let status = unsafe {
                NtQueryDirectoryFile(
                    directory,
                    null_mut(),
                    None,
                    null_mut(),
                    &mut iosb,
                    buffer.as_mut_ptr().cast(),
                    DIRECTORY_QUERY_BUFFER_BYTES as u32,
                    FileDirectoryInformation,
                    1,
                    null_mut(),
                    u8::from(restart_scan),
                )
            };
            restart_scan = false;
            // The second is the answer for a stick with FAT on which there is nothing, not even ".".
            if status == STATUS_NO_MORE_FILES || status == STATUS_NO_SUCH_FILE {
                break;
            }
            if !NT_SUCCESS(status) {
                return Err(nt_err(status));
            }
            let written = iosb.Information as usize;
            if written == 0 || written > DIRECTORY_QUERY_BUFFER_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "directory query returned an invalid byte count",
                ));
            }

            let info = buffer.as_ptr() as *const FILE_DIRECTORY_INFORMATION;
            let name_offset = unsafe {
                (std::ptr::addr_of!((*info).FileName) as usize).saturating_sub(info as usize)
            };
            let name_bytes = unsafe { (*info).FileNameLength as usize };
            let name_end = name_offset.checked_add(name_bytes).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "directory entry length overflow",
                )
            })?;
            if unsafe { (*info).NextEntryOffset } != 0
                || name_bytes == 0
                || name_bytes % size_of::<u16>() != 0
                || name_end > written
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "directory query returned a malformed entry",
                ));
            }
            let name = unsafe {
                std::slice::from_raw_parts(
                    (info as *const u8).add(name_offset).cast::<u16>(),
                    name_bytes / size_of::<u16>(),
                )
                .to_vec()
            };
            validate_component_wide(&name)?;
            if name == [b'.' as u16] || name == [b'.' as u16, b'.' as u16] {
                continue;
            }
            if !each(DirectoryEntry { name, attributes: unsafe { (*info).FileAttributes } }) { break; }
        }
        Ok(())
    }

    fn open_deletable_directory_at(parent: HANDLE, name: &[u16]) -> io::Result<OwnedHandle> {
        unsafe {
            nt_open_at(
                parent,
                name,
                DELETE | FILE_LIST_DIRECTORY | FILE_TRAVERSE,
                FILE_OPEN,
                FILE_DIRECTORY_FILE | FILE_OPEN_FOR_BACKUP_INTENT,
                ReparseRequirement::Absent,
            )
        }
    }

    fn open_deletable_reparse_at(
        parent: HANDLE,
        name: &[u16],
        is_directory: bool,
    ) -> io::Result<OwnedHandle> {
        unsafe {
            nt_open_at(
                parent,
                name,
                DELETE,
                FILE_OPEN,
                if is_directory {
                    FILE_DIRECTORY_FILE | FILE_OPEN_FOR_BACKUP_INTENT
                } else {
                    FILE_NON_DIRECTORY_FILE
                },
                ReparseRequirement::Present,
            )
        }
    }

    /// Removes an open directory, with `recursive` also the empty directories and the links in it. Nobody else may
    /// have led this process here.
    fn remove_directory_tree(directory: OwnedHandle, recursive: bool, led_by: Vec<String>) -> io::Result<()> {
        let children = |directory: &Directory| {
            if recursive { query_directory_entries(directory.as_raw_handle() as HANDLE) } else { Ok(Vec::new()) }
        };
        let directory = Directory { handle: directory, led_by: led_by.clone() };
        let mut levels = vec![(children(&directory)?.into_iter(), directory)];
        while let Some((entries, directory)) = levels.last_mut() {
            let parent = directory.as_raw_handle() as HANDLE;
            if let Some(entry) = entries.next() {
                let is_directory = entry.attributes & FILE_ATTRIBUTE_DIRECTORY != 0;
                if entry.attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                    let leaf = open_deletable_reparse_at(parent, &entry.name, is_directory)?;
                    directory.may_remove(leaf.as_raw_handle() as HANDLE)?;
                    unsafe { nt_set_posix_dispose_delete(leaf.as_raw_handle() as HANDLE)?; }
                } else if is_directory {
                    let child = open_deletable_directory_at(parent, &entry.name)?;
                    directory.may_remove(child.as_raw_handle() as HANDLE)?;
                    let child = Directory { handle: child, led_by: led_by.clone() };
                    levels.push((children(&child)?.into_iter(), child));
                }
                continue;
            }
            let Some((_, directory)) = levels.pop() else { break };
            unsafe { nt_set_posix_dispose_delete(directory.as_raw_handle() as HANDLE)?; }
        }
        Ok(())
    }

    pub(super) fn remove_directory(path: &Path, recursive: bool) -> io::Result<()> {
        let parent = walk_to_parent(parent_dir(path)?, false)?;
        let name = file_name_wide(path)?;
        let directory = open_deletable_directory_at(parent.as_raw_handle() as HANDLE, &name)?;
        parent.may_remove(directory.as_raw_handle() as HANDLE)?;
        remove_directory_tree(directory, recursive, parent.led_by)
    }

    pub(super) fn remove_file(path: &Path) -> io::Result<()> {
        let parent = walk_to_parent(parent_dir(path)?, false)?;
        let name = file_name_wide(path)?;
        let file = unsafe {
            nt_open_at(
                parent.as_raw_handle() as HANDLE,
                &name,
                DELETE,
                FILE_OPEN,
                FILE_OPEN_FOR_BACKUP_INTENT,
                ReparseRequirement::Either,
            )?
        };
        let attributes = unsafe { nt_attributes(file.as_raw_handle() as HANDLE)? };
        if attributes & FILE_ATTRIBUTE_DIRECTORY != 0
            && attributes & FILE_ATTRIBUTE_REPARSE_POINT == 0
        {
            return Err(invalid("file-removal target is a regular directory"));
        }
        parent.may_remove(file.as_raw_handle() as HANDLE)?;
        unsafe {
            nt_set_posix_dispose_delete(file.as_raw_handle() as HANDLE)?;
        }
        drop(file);
        Ok(())
    }

    pub(super) fn create_directory(path: &Path) -> io::Result<()> {
        // Walking the complete destination makes FILE_OPEN_IF create and then no-follow-open every
        // component, including the final directory. The retained result proves the complete walk.
        let directory = walk_to_parent(path, true)?;
        drop(directory);
        Ok(())
    }

    fn open_rename_source_at(parent: HANDLE, name: &[u16]) -> io::Result<OwnedHandle> {
        unsafe {
            nt_open_at(
                parent,
                name,
                DELETE,
                FILE_OPEN,
                FILE_OPEN_FOR_BACKUP_INTENT,
                ReparseRequirement::Either,
            )
        }
    }

    fn rename_open_entry(
        parent: &Directory,
        source: &OwnedHandle,
        new_name: &[u16],
    ) -> io::Result<()> {
        unsafe {
            nt_rename_open(source.as_raw_handle() as HANDLE, new_name, false)?;
        }
        let named = unsafe {
            nt_open_at(
                parent.as_raw_handle() as HANDLE,
                new_name,
                FILE_READ_ATTRIBUTES,
                FILE_OPEN,
                FILE_OPEN_FOR_BACKUP_INTENT,
                ReparseRequirement::Either,
            )
        }
        .map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("rename completed, but target finality could not be proved: {error}"),
            )
        })?;
        let named_identity =
            nt_file_identity(named.as_raw_handle() as HANDLE).map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("rename completed, but target identity is uncertain: {error}"),
                )
            })?;
        let source_identity =
            nt_file_identity(source.as_raw_handle() as HANDLE).map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("rename completed, but source identity is uncertain: {error}"),
                )
            })?;
        if named_identity != source_identity {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "rename completed, but the target no longer names the admitted source handle",
            ));
        }
        Ok(())
    }

    pub(super) fn rename(path: &Path, new_name: &str) -> io::Result<()> {
        let parent = walk_to_parent(parent_dir(path)?, false)?;
        let source_name = file_name_wide(path)?;
        let new_name = component_wide(OsStr::new(new_name))?;
        let source = open_rename_source_at(parent.as_raw_handle() as HANDLE, &source_name)?;
        if source_name == new_name {
            return Ok(());
        }
        parent.may_remove(source.as_raw_handle() as HANDLE)?;
        rename_open_entry(&parent, &source, &new_name)
    }

    #[cfg(test)]
    pub(super) fn acquire_empty_directory_for_test(path: &Path) -> io::Result<OwnedHandle> {
        let parent = walk_to_parent(parent_dir(path)?, false)?;
        let name = file_name_wide(path)?;
        open_deletable_directory_at(parent.as_raw_handle() as HANDLE, &name)
    }

    #[cfg(test)]
    pub(super) fn remove_acquired_empty_directory_for_test(directory: OwnedHandle) -> io::Result<()> {
        remove_directory_tree(directory, true, Vec::new())
    }

    #[cfg(test)]
    pub(super) fn acquire_rename_source_for_test(
        path: &Path,
    ) -> io::Result<(Directory, OwnedHandle)> {
        let parent = walk_to_parent(parent_dir(path)?, false)?;
        let name = file_name_wide(path)?;
        let source = open_rename_source_at(parent.as_raw_handle() as HANDLE, &name)?;
        Ok((parent, source))
    }

    #[cfg(test)]
    pub(super) fn rename_acquired_source_for_test(
        parent: &Directory,
        source: &OwnedHandle,
        new_name: &str,
    ) -> io::Result<()> {
        rename_open_entry(parent, source, &component_wide(OsStr::new(new_name))?)
    }

    /// Gives an open file or directory another name in its directory. It needs `DELETE`. A link that has
    /// the new name is replaced, not followed. Without `RootDirectory` this also works on shares.
    pub(super) unsafe fn nt_rename_open(target: HANDLE, new_name: &[u16], replace: bool) -> io::Result<()> {
        let name_bytes = new_name
            .len()
            .checked_mul(size_of::<u16>())
            .filter(|length| *length <= u32::MAX as usize)
            .ok_or_else(|| invalid("rename target is too long"))?;
        let total = size_of::<FILE_RENAME_INFORMATION>()
            .checked_add(name_bytes)
            .ok_or_else(|| invalid("rename buffer length overflow"))?;
        // Vec<u64> guarantees the 8-byte alignment the embedded HANDLE requires.
        let mut buf = vec![0u64; (total + 7) / 8];
        let p = buf.as_mut_ptr() as *mut FILE_RENAME_INFORMATION;
        (*p).ReplaceIfExists = u8::from(replace);
        (*p).RootDirectory = null_mut();
        (*p).FileNameLength = name_bytes as u32;
        copy_nonoverlapping(
            new_name.as_ptr(),
            (*p).FileName.as_mut_ptr(),
            new_name.len(),
        );
        // Length = offset_of(FileName) + name bytes (the true header size; avoids trailing padding).
        let name_off = ((*p).FileName.as_ptr() as usize) - (p as usize);
        let length = name_off
            .checked_add(name_bytes)
            .filter(|length| *length <= u32::MAX as usize)
            .ok_or_else(|| invalid("rename information length overflow"))?
            as u32;
        let st = nt_set(target, FileRenameInformation, p, length);
        if NT_SUCCESS(st) {
            Ok(())
        } else {
            Err(nt_err(st))
        }
    }

    /// Opens the part of a received file, or creates it. While it is open, no other process can write it.
    pub(super) fn open_part(folder: &Directory, name: &OsStr, create: bool) -> io::Result<std::fs::File> {
        let file = unsafe {
            nt_open_at_raw(folder.as_raw_handle() as HANDLE, &component_wide(name)?,
                FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE, if create { FILE_CREATE } else { FILE_OPEN },
                FILE_NON_DIRECTORY_FILE, FILE_SHARE_READ | FILE_SHARE_DELETE, false)?
        };
        // A new file is no link, and it belongs to this process.
        if !create {
            if unsafe { nt_attributes(file.as_raw_handle() as HANDLE)? } & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Err(invalid("the part of a received file is a link"));
            }
            folder.may_remove(file.as_raw_handle() as HANDLE)?;
        }
        Ok(std::fs::File::from(file))
    }

    pub(super) fn number_of_links(file: &std::fs::File) -> io::Result<u32> {
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { zeroed() };
        if unsafe { GetFileInformationByHandle(file.as_raw_handle() as HANDLE, &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(info.nNumberOfLinks)
    }

    pub(super) fn existing(folder: &Directory, name: &OsStr) -> io::Result<Option<super::receive::Existing>> {
        let opened = unsafe {
            nt_open_at_raw(folder.as_raw_handle() as HANDLE, &component_wide(name)?, FILE_READ_ATTRIBUTES,
                FILE_OPEN, 0, SHARE_ALL, false)
        };
        let found = match opened {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            found => std::fs::File::from(found?),
        };
        let metadata = found.metadata()?;
        if metadata.is_dir() { return Err(super::folder::name_is_a_directory()); }
        // A file that somebody has moved here keeps its other times.
        let changed = unsafe { nt_change_time(found.as_raw_handle() as HANDLE) }.unwrap_or(None);
        let touched = metadata.modified().ok().into_iter().chain(metadata.created().ok()).chain(changed).max();
        Ok(Some(super::receive::Existing {
            size: metadata.len(), modified: super::seconds_since_epoch(&metadata), touched, mode: None }))
    }

    /// Fails for a file that cannot be replaced: a program uses it, or it is write-protected.
    pub(super) fn can_replace(folder: &Directory, name: &OsStr) -> io::Result<()> {
        const FILE_ATTRIBUTE_READONLY: u32 = 1;
        let file = unsafe {
            nt_open_at_raw(folder.as_raw_handle() as HANDLE, &component_wide(name)?, DELETE | FILE_READ_ATTRIBUTES,
                FILE_OPEN, 0, SHARE_ALL, false)?
        };
        if unsafe { nt_attributes(file.as_raw_handle() as HANDLE)? } & FILE_ATTRIBUTE_READONLY != 0 {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "the file that is there is write-protected"));
        }
        folder.may_remove(file.as_raw_handle() as HANDLE)
    }

    pub(super) fn rename_part(folder: &Directory, file: &std::fs::File, name: &OsStr, replace: bool) -> io::Result<()> {
        if replace && !folder.led_by.is_empty() {
            match can_replace(folder, name) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                checked => checked?,
            }
        }
        unsafe { nt_rename_open(file.as_raw_handle() as HANDLE, &component_wide(name)?, replace) }
    }

    pub(super) fn remove_part(file: &std::fs::File) -> io::Result<()> {
        unsafe { nt_set_dispose_delete(file.as_raw_handle() as HANDLE) }
    }

    pub(super) fn each_name(folder: &Directory, each: &mut dyn FnMut(std::ffi::OsString) -> bool) -> io::Result<()> {
        use std::os::windows::ffi::OsStringExt;
        each_directory_entry(folder.as_raw_handle() as HANDLE,
            &mut |entry| each(std::ffi::OsString::from_wide(&entry.name)))
    }
}

fn receive_confirmation_prefix(r: &FileTransferSendConfirmRequest) -> ResultType<Option<[u8; 32]>> {
    match r.union.as_ref() {
        Some(file_transfer_send_confirm_request::Union::Resume(resume)) => {
            if resume.offset == 0 {
                bail!("resume confirmation requires a nonzero offset");
            }
            let proof = resume.prefix_sha256.as_ref().try_into()
                .map_err(|_| anyhow!("resume confirmation requires a 32-byte prefix proof"))?;
            Ok(Some(proof))
        }
        Some(file_transfer_send_confirm_request::Union::OffsetBlk(0))
            | Some(file_transfer_send_confirm_request::Union::Skip(_)) => Ok(None),
        Some(_) => bail!("nonzero resume offsets require content proof"),
        None => bail!("confirmation has no action"),
    }
}

#[derive(Debug)]
struct SendResumeContent {
    expected: [u8; 32],
    hash: Option<crate::sha2::Sha256>,
}

impl SendResumeContent {
    fn ensure_active(&self) -> ResultType<()> {
        if self.hash.is_none() {
            bail!("resume source verification already failed");
        }
        Ok(())
    }

    fn advance(&mut self, bytes: &[u8], complete: bool) -> ResultType<()> {
        use crate::sha2::Digest;
        let mut hash = self.hash.take()
            .ok_or_else(|| anyhow!("resume source verification already failed"))?;
        hash.update(bytes);
        if complete && <[u8; 32]>::from(hash.clone().finalize()) != self.expected {
            bail!("resume source content changed after confirmation");
        }
        self.hash = Some(hash);
        Ok(())
    }
}

/// What has arrived of a file is not its beginning. After a power failure, a part can have its size without its content.
#[derive(Debug)]
struct PartDiffers;

impl std::fmt::Display for PartDiffers {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("resume prefix differs from the current source")
    }
}

impl std::error::Error for PartDiffers {}

async fn prepare_resume_content(
    file: &mut File,
    size: u64,
    offset: u64,
    role: TransferRole,
    expected_prefix: Option<[u8; 32]>,
    cancelled: Option<&std::sync::atomic::AtomicBool>,
) -> ResultType<([u8; 32], Option<SendResumeContent>)> {
    use crate::sha2::{Digest, Sha256};
    let mut buffer = Vec::new();
    buffer.try_reserve_exact(64 * 1024)
        .map_err(|_| std::io::Error::from(std::io::ErrorKind::OutOfMemory))?;
    buffer.resize(64 * 1024, 0);
    let mut hash = Sha256::new();
    hash.update(b"rustdesk.file-transfer.resume-prefix.v1\0");
    hash.update(size.to_le_bytes());
    hash.update(offset.to_le_bytes());
    file.seek(std::io::SeekFrom::Start(0)).await?;
    // The prefix proof and the sender's complete content commitment share one
    // read pass. Keep the prefix hash state to cover saved bytes plus every
    // subsequently emitted block, without retaining a source copy.
    let mut prefix = None;
    let mut sent_hash = None;
    for (length, is_prefix) in [(offset, true), (size - offset, false)] {
        if !is_prefix && role == TransferRole::Receive { break; }
        let mut remaining = length;
        while remaining > 0 {
            if cancelled.is_some_and(|flag| flag.load(Ordering::Acquire)) {
                bail!("resume verification cancelled");
            }
            let limit = remaining.min(buffer.len() as u64) as usize;
            let read = file.read(&mut buffer[..limit]).await?;
            if read == 0 {
                bail!("resume source ended before the declared content boundary");
            }
            hash.update(&buffer[..read]);
            remaining -= read as u64;
            tokio::task::yield_now().await;
        }
        if is_prefix {
            let proof: [u8; 32] = hash.clone().finalize().into();
            if expected_prefix.is_some_and(|expected| expected != proof) {
                return Err(PartDiffers.into());
            }
            prefix = Some(proof);
            if role == TransferRole::Send { sent_hash = Some(hash.clone()); }
        }
    }
    if cancelled.is_some_and(|flag| flag.load(Ordering::Acquire)) {
        bail!("resume verification cancelled");
    }
    let content = if role == TransferRole::Send {
        file.seek(std::io::SeekFrom::Start(offset)).await?;
        if cancelled.is_some_and(|flag| flag.load(Ordering::Acquire)) {
            bail!("resume verification cancelled");
        }
        Some(SendResumeContent { expected: hash.finalize().into(), hash: sent_hash })
    } else { None };
    Ok((prefix.ok_or_else(|| anyhow!("resume prefix was not prepared"))?, content))
}

impl TransferJob {
    #[allow(clippy::too_many_arguments)]
    pub fn new_write(
        id: i32,
        r#type: JobType,
        remote: String,
        path: PathBuf,
        file_num: i32,
        show_hidden: bool,
        is_remote: bool,
        enable_overwrite_detection: bool,
    ) -> Self {
        log::info!("new write File: {}", path.display());
        Self {
            id,
            r#type,
            remote,
            path,
            file_num,
            show_hidden,
            is_remote,
            files: Vec::new(),
            total_size: 0,
            enable_overwrite_detection,
            began: milliseconds_now(),
            role: TransferRole::Receive,
            ..Default::default()
        }
    }

    pub fn with_files(mut self, files: Vec<FileEntry>) -> ResultType<Self> {
        self.set_files(files)?;
        Ok(self)
    }

    pub fn new_read(
        id: i32,
        r#type: JobType,
        remote: String,
        path: PathBuf,
        file_num: i32,
        show_hidden: bool,
        is_remote: bool,
        enable_overwrite_detection: bool,
    ) -> ResultType<Self> {
        Self::new_read_with(id, r#type, remote, path, file_num, show_hidden, is_remote, enable_overwrite_detection,
            None)
    }

    /// Like `new_read`, for a receiver that takes the list in pieces. `file_num` is the number that the first
    /// file gets.
    #[allow(clippy::too_many_arguments)]
    pub fn new_read_in_pieces(
        id: i32,
        r#type: JobType,
        remote: String,
        path: PathBuf,
        file_num: i32,
        show_hidden: bool,
        is_remote: bool,
        enable_overwrite_detection: bool,
        pieces: Pieces,
    ) -> ResultType<Self> {
        Self::new_read_with(id, r#type, remote, path, file_num, show_hidden, is_remote, enable_overwrite_detection,
            Some(pieces))
    }

    #[allow(clippy::too_many_arguments)]
    fn new_read_with(
        id: i32,
        r#type: JobType,
        remote: String,
        path: PathBuf,
        file_num: i32,
        show_hidden: bool,
        is_remote: bool,
        enable_overwrite_detection: bool,
        pieces: Option<Pieces>,
    ) -> ResultType<Self> {
        log::info!("new read File: {}", path.display());
        let source = path.to_str().ok_or(anyhow!("Invalid path"))?;
        if file_num < 0 { bail!("initial file number {file_num} is negative"); }
        let in_pieces = pieces.is_some();
        let (styles, start_at) = pieces.map_or((None, String::new()), |pieces| (Some(pieces.styles), pieces.start_at));
        let mut job = Self {
            id,
            r#type,
            remote,
            file_num,
            show_hidden,
            is_remote,
            files_admitted: true,
            enable_overwrite_detection,
            began: milliseconds_now(),
            role: TransferRole::Send,
            in_pieces,
            list_goes_on: true,
            walk: Some(Walk::starting(Path::new(source), show_hidden, true, styles, &start_at)?),
            first_file: if in_pieces { file_num as usize } else { 0 },
            start_num: file_num,
            start_at,
            source_drive: folder::drive_at(&path).ok(),
            ..Default::default()
        };
        job.path = path;
        let mut walk = job.walk.take().ok_or_else(|| anyhow!("the folder is not being listed"))?;
        let limits = if in_pieces { Limits::first_piece() } else { Limits::all() };
        let piece = ListedPiece::read(&mut walk, limits)?;
        job.take_listed_piece(walk, piece)?;
        if job.file_num as usize > job.end_of_files() {
            bail!(
                "initial file number {} is outside the admitted file list ({} files)",
                file_num,
                job.end_of_files()
            );
        }
        Ok(job)
    }

    /// The files of the current piece of the list.
    #[inline]
    pub fn files(&self) -> &Vec<FileEntry> {
        &self.files
    }

    #[inline]
    pub fn path(&self) -> &PathBuf {
        &self.path
    }

    /// The entry of a file, if it is in the current piece of the list.
    pub fn file(&self, file_num: i32) -> Option<&FileEntry> {
        self.files.get(usize::try_from(file_num).ok()?.checked_sub(self.first_file)?)
    }

    /// How many files are known so far.
    pub fn end_of_files(&self) -> usize { self.first_file + self.files.len() }

    /// Whether the job knows of other files than at the last call.
    pub fn take_new_totals(&mut self) -> bool { std::mem::take(&mut self.totals_changed) }

    /// Whether more files can follow, so that their number and size are not known yet.
    pub fn list_goes_on(&self) -> bool { self.list_goes_on }

    fn has_one_file(&self) -> bool { self.end_of_files() == 1 && !self.list_goes_on }

    #[inline]
    pub fn set_files(&mut self, files: Vec<FileEntry>) -> ResultType<()> {
        if self.files_admitted {
            bail!("file list has already been admitted");
        }
        self.admit_files(files, &FileListPiece::default())
    }

    fn admit_files(&mut self, files: Vec<FileEntry>, piece: &FileListPiece) -> ResultType<()> {
        validate_transfer_file_list(&files)?;
        let first = usize::try_from(piece.first).map_err(|_| anyhow!("negative number of the first file"))?;
        let end = first.checked_add(files.len()).filter(|end| i32::try_from(*end).is_ok())
            .ok_or_else(|| anyhow!("too many files"))?;
        if matches!(files.as_slice(), [file] if file.name.is_empty()) && (first > 0 || piece.more) {
            bail!("a file of a folder has no name");
        }
        if self.file_num < 0 || (self.file_num as usize) < first || self.file_num as usize > end {
            bail!(
                "initial file number {} is outside the admitted file list ({} files)",
                self.file_num,
                end
            );
        }
        self.total_size = checked_file_total_size(&files)?.checked_add(piece.size_before)
            .ok_or_else(|| anyhow!("file-transfer total size overflow"))?;
        self.files = files;
        self.first_file = first;
        self.size_before = piece.size_before;
        self.list_goes_on = piece.more;
        self.files_admitted = true;
        Ok(())
    }

    fn take_listed_piece(&mut self, walk: Walk, piece: ListedPiece) -> ResultType<()> {
        self.first_file = self.end_of_files();
        self.size_before = self.total_size;
        if i32::try_from(self.first_file + piece.files.len()).is_err() { bail!("too many files"); }
        self.files.clear();
        self.paths_here.clear();
        for file in piece.files {
            if let Some(here) = file.here { self.paths_here.insert((self.first_file + self.files.len()) as i32, here); }
            self.files.push(file.entry);
        }
        self.empty_dirs = piece.empty_dirs;
        for (name, reason) in &piece.not_sent { self.known_failures.add(self.first_file as i32, name, reason); }
        self.not_sent.extend(piece.not_sent);
        self.note_changed_names(piece.changed_names);
        self.windows_names = piece.windows_names;
        self.list_goes_on = piece.more;
        self.totals_changed = true;
        self.walk = if self.list_goes_on { Some(walk) } else { None };
        self.total_size = checked_file_total_size(&self.files)?.checked_add(self.size_before)
            .ok_or_else(|| anyhow!("file-transfer total size overflow"))?;
        Ok(())
    }

    fn note_changed_names(&mut self, names: Option<ChangedNames>) {
        self.changed_names = match (self.changed_names.take(), names) {
            (Some(earlier), names) => Some(earlier.and(names)),
            (None, names) => names,
        };
    }

    /// The names that the receiver stores in another form, since the last call.
    pub fn take_changed_names(&mut self) -> Option<ChangedNames> { self.changed_names.take() }

    /// The next piece of the list, when all files of the current one are sent.
    pub async fn next_list(&mut self) -> ResultType<Option<FileDirectory>> {
        if self.role != TransferRole::Send || !self.list_goes_on || self.resume_preparing
            || usize::try_from(self.file_num).ok() != Some(self.end_of_files()) {
            return Ok(None);
        }
        let mut walk = self.walk.take().ok_or_else(|| anyhow!("the folder is not being listed"))?;
        let (walk, piece) = tokio::task::spawn_blocking(move || {
            let piece = ListedPiece::read(&mut walk, Limits::next_piece());
            (walk, piece)
        }).await?;
        self.take_listed_piece(walk, piece?)?;
        Ok(Some(self.list_for_receiver()))
    }

    /// The current piece of the list as the receiver has to get it.
    pub fn list_for_receiver(&mut self) -> FileDirectory {
        let empty_dirs = std::mem::take(&mut self.empty_dirs);
        FileDirectory {
            id: self.id,
            path: get_string(&self.path),
            entries: self.files.clone(),
            piece: self.in_pieces.then(|| FileListPiece {
                first: self.first_file as i32,
                size_before: self.size_before,
                more: self.list_goes_on,
                empty_dirs,
                changed_names: self.changed_names.as_ref().map(ChangedNames::to_message).into(),
                windows_names: self.windows_names.take().into(),
                ..Default::default()
            }).into(),
            ..Default::default()
        }
    }

    /// Takes the list of the files that will come, or its next piece. This completes the file before it.
    pub async fn take_list(&mut self, files: Vec<FileEntry>, piece: Option<FileListPiece>) -> ResultType<()> {
        if self.role != TransferRole::Receive { bail!("a send job takes no file list"); }
        require_a_drive(&self.path.to_string_lossy())?;
        self.saved().await?;
        self.in_pieces = piece.is_some();
        let piece = piece.unwrap_or_default();
        if self.files_admitted {
            if !self.list_goes_on { bail!("file list has already been admitted"); }
            if self.resume_preparing { bail!("previous resume preparation did not complete"); }
            if self.is_receiving() || !self.agreements.is_empty() {
                let end = i32::try_from(self.end_of_files())?;
                if !self.can_advance_to(end) { bail!("the file list goes on before its files have arrived"); }
                self.advance_to(end).await?;
            }
            if usize::try_from(self.file_num).ok() != Some(self.end_of_files())
                || usize::try_from(piece.first).ok() != Some(self.end_of_files()) || piece.size_before != self.total_size {
                bail!("the file list goes on before its files have arrived");
            }
        }
        let resumes = !self.files_admitted;
        self.admit_files(files, &piece)?;
        if resumes {
            let before = self.files.iter().take(self.file_num as usize - self.first_file);
            self.finished_size = self.size_before + before.map(|file| file.size).sum::<u64>();
        }
        if let Some(names) = piece.changed_names.as_ref() { self.note_changed_names(ChangedNames::from_message(names)); }
        let mut names = piece.windows_names.into_option().unwrap_or_default();
        if !self.in_pieces && PathStyle::LOCAL == PathStyle::Unix {
            // An earlier version does not know them, but it has sent the whole list.
            let found = storable_paths(self.files.iter().map(|file| file.name.as_str()).filter(|name| !name.is_empty()),
                PathStyle::Unix, PathStyle::Windows)?;
            if let Some((stored, changed)) = found {
                names.names = self.files.iter().map(|file| file.name.clone()).collect();
                names.stored = stored;
                names.changed_names = Some(changed.to_message()).into();
            }
        }
        let mut stored = self.names_for_drive(resumes, names).await?;
        let mut empty_dirs = piece.empty_dirs;
        for name in &mut empty_dirs {
            if let Some(stored) = stored.remove(name) { *name = stored; }
        }
        self.stored_names = self.files.iter().zip(self.first_file as i32..)
            .filter_map(|(file, file_num)| Some((file_num, stored.remove(&file.name)?))).collect();
        self.create_empty_directories(empty_dirs).await
    }

    /// A drive such as FAT refuses names that Windows refuses. It gets the names that Windows would get.
    async fn names_for_drive(&mut self, is_first: bool, names: WindowsNames)
        -> ResultType<std::collections::HashMap<String, String>> {
        let none = std::collections::HashMap::new();
        if PathStyle::LOCAL != PathStyle::Unix { return Ok(none); }
        if names.names.len() != names.stored.len() { bail!("the names for this drive are incomplete"); }
        // The folder or the single file itself.
        let base = self.path.file_name().and_then(|name| name.to_str()).filter(|_| is_first).and_then(|name| {
            let stored = PathStyle::Windows.storable_name(name).ok()?;
            (stored != name).then(|| (ChangedNames::new(name, &stored), stored))
        });
        if base.is_none() && names.names.is_empty() { return Ok(none); }
        let names_of = |path: PathBuf| tokio::task::spawn_blocking(move || receive::names_of_drive(&path));
        let mut changed = None;
        if let Some((change, stored)) = base {
            let around = self.path.parent().unwrap_or(&self.path).to_owned();
            if names_of(around).await? == receive::DriveNames::OfWindows {
                self.path.set_file_name(stored);
                changed = Some(change);
            }
        }
        self.note_names_changed_here(changed);
        if names.names.is_empty() { return Ok(none); }
        // The selected folder can be a drive of its own.
        let kept = match self.names_of_drive {
            Some(kept) => kept,
            None => names_of(self.path.clone()).await?,
        };
        self.names_of_drive = Some(kept);
        if kept == receive::DriveNames::All { return Ok(none); }
        if kept == receive::DriveNames::OneOfEachCase {
            let mut changed: Option<ChangedNames> = None;
            let stored = names.names.into_iter().zip(names.stored).filter_map(|(name, stored)| {
                let here = told_apart(&name, &stored)?;
                let (last, last_here) = (name.rsplit('/').next()?, here.rsplit('/').next()?);
                if last != last_here { changed = Some(ChangedNames::new(last, last_here).and(changed.take())); }
                Some((name, here))
            }).collect();
            self.note_names_changed_here(changed);
            return Ok(stored);
        }
        self.note_names_changed_here(names.changed_names.as_ref().and_then(ChangedNames::from_message));
        Ok(names.names.into_iter().zip(names.stored).collect())
    }

    fn note_names_changed_here(&mut self, changed: Option<ChangedNames>) {
        self.names_changed_here = match self.names_changed_here.take() {
            Some(earlier) => Some(earlier.and(changed)),
            None => changed,
        };
    }

    /// What this drive could not store under its own name, since the last call. The sender does not know it.
    pub fn take_names_changed_here(&mut self) -> Option<ChangedNames> { self.names_changed_here.take() }

    /// How the current file is called here.
    fn stored_name(&self) -> Option<&str> { self.stored_name_of(self.file_num) }

    fn stored_name_of(&self, file_num: i32) -> Option<&str> {
        let name = self.stored_names.get(&file_num);
        name.or_else(|| self.file(file_num).map(|file| &file.name)).map(String::as_str)
    }

    async fn create_empty_directories(&mut self, names: Vec<String>) -> ResultType<()> {
        if names.is_empty() { return Ok(()); }
        // The folder itself can be the empty one.
        for name in names.iter().filter(|name| !name.is_empty()) { validate_listed_name(name)?; }
        let (base, mut drive) = (self.path.clone(), self.drive);
        let (failed, drive) = tokio::task::spawn_blocking(move || {
            let mut failed = Vec::new();
            // Many of them can be in one folder, so each folder is synchronized once.
            let mut around = std::collections::BTreeMap::new();
            for name in names {
                match Folder::make(&base, Path::new(&name), drive) {
                    Ok(made_on) => {
                        drive = Some(made_on);
                        for folder in Path::new(&name).ancestors().skip(1) {
                            around.entry(folder.to_owned()).or_insert_with(|| name.clone());
                        }
                    }
                    Err(error) => failed.push((name, crate::anyhow::Error::from(error))),
                }
            }
            for (folder, name) in around {
                let synced = Folder::open(&base, &folder, false, drive).and_then(|folder| folder.sync());
                if let Err(error) = synced { failed.push((name, error.into())); }
            }
            (failed, drive)
        }).await?;
        self.drive = drive;
        for (name, error) in failed {
            if concerns_all_files(&error) { return Err(error); }
            self.not_transferred.add_here(self.first_file as i32, &name, &explain(&error, Task::Write));
        }
        Ok(())
    }

    /// Failures that the sender does not know. It needs them if the connection is lost before the end.
    pub fn take_untold_failures(&mut self) -> Vec<(i32, String)> { self.not_transferred.take_untold() }

    /// The receiver could not save something. It tells it again at the end, unless the connection is lost.
    pub fn note_failure(&mut self, file_num: i32, failure: &str) { self.known_failures.add_told(file_num, failure); }

    /// What the receiver does while nothing arrives: the connection may be dead without a notice.
    pub async fn tick(&mut self) -> ResultType<()> {
        let saved = crate::futures::FutureExt::now_or_never(self.saved());
        if let Some(saved) = saved { saved?; }
        // Another job may wait for the current file. Only a piece of the same file has to be written first.
        let is_free = self.saving.as_ref().map_or(true, Saving::is_of_files);
        if is_free && self.incoming.as_ref().map_or(false, Incoming::gives_way) {
            self.data_stream = None;
            self.incoming = None;
            self.give_up_received_file(anyhow!("another transfer of the same file goes on with it"))?;
        }
        if self.is_busy() { return Ok(()); }
        if self.unsaved.is_due() { self.give_to_drive(); }
        Ok(())
    }

    /// Goes on with what an earlier attempt has saved.
    pub fn restore(&mut self, meta: &TransferJobMeta) {
        self.known_failures.restore(&meta.failures);
        if self.role == TransferRole::Receive { self.not_transferred.restore(&meta.failures); }
        // The answer was about the files that were there then.
        if meta.began > 0 {
            self.began = meta.began;
            self.goes_on = true;
            self.default_overwrite_strategy = meta.overwrite;
        }
        self.start_at = meta.start_at.clone();
        if !self.in_pieces && self.enable_overwrite_detection && !meta.start_here.is_empty() {
            // The folder may have changed, and then the number belongs to another file.
            self.file_num = self.files.iter().position(|file| file.name == meta.start_here).unwrap_or(0) as i32;
        }
        self.start_num = self.file_num;
    }

    /// For the receiver of a job that goes on by itself: how long ago the job began, in milliseconds. The
    /// clocks of the two computers can differ.
    pub fn age(&self) -> u64 {
        if self.goes_on { milliseconds_now().saturating_sub(self.began).max(1) } else { 0 }
    }

    pub fn set_age(&mut self, age: u64) {
        self.goes_on = age > 0;
        self.began = milliseconds_now().saturating_sub(age);
    }

    /// The announced file has to be looked at again, because its part was in use.
    pub fn waiting_digest(&self) -> Option<FileTransferDigest> { self.waiting.as_ref().map(|(_, digest)| digest.clone()) }

    /// Whether an existing file is replaced or the new one skipped without a question: it goes on where an
    /// earlier attempt was, or it had arrived completely. A file that is here beside the part may be another
    /// one, unless the user has agreed to this job before. An older receiver does not tell that.
    pub fn continues(&mut self, digest: &FileTransferDigest, receiver_tells: bool) -> Option<bool> {
        // The receiver has found this out itself, unless it is an older one. Then the time of the file has to do.
        let is_sender = self.role == TransferRole::Send;
        if is_sender && self.goes_on && !digest.is_identical && digest.last_modified >= self.began / 1000 {
            let name = self.file(digest.file_num).map(|file| file.name.clone()).unwrap_or_default();
            self.known_failures.add(digest.file_num, &name, words::CHANGED);
            return Some(false);
        }
        let has_part = digest.transferred_size > 0;
        let is_known = self.is_resume || has_part && receiver_tells && !digest.exists;
        (digest.is_identical && is_known).then_some(has_part)
    }

    /// What has failed in earlier attempts and in this one, as far as the receiver does not tell it.
    pub fn earlier_failures(&self) -> SavedReport { self.known_failures.before(self.start_num) }


    /// Compares the next file, which the sender has just announced, with what is here. This completes the
    /// file before it.
    pub async fn inspect_receive_digest(
        &mut self,
        digest: &FileTransferDigest,
        is_resume: bool,
    ) -> ResultType<(DigestCheckResult, PathBuf)> {
        if digest.id != self.id {
            bail!("digest job {} does not match active job {}", digest.id, self.id);
        }
        self.saved().await?;
        if !self.can_advance_to(digest.file_num) {
            bail!(
                "digest file number {} does not match active file {}",
                digest.file_num, self.file_num
            );
        }
        let (size, modified) = (digest.file_size, digest.last_modified);
        if self.role != TransferRole::Receive {
            bail!("cannot admit an incoming digest into a send job");
        }
        if self.file(digest.file_num).is_none() { bail!("invalid digest file number {}", digest.file_num); }
        if digest.file_num == self.file_num && self.incoming.is_some() {
            bail!("file {} is already being received", digest.file_num);
        }
        if digest.file_num != self.file_num {
            // All incoming metadata is checked before publishing the previous
            // file. Its exact claim must complete before the next index exists.
            self.advance_to(digest.file_num).await?;
            self.waiting = None;
        }
        // The sender asks again, so what was said before does not count.
        self.agreements.remove(digest.file_num);
        let request = FileTransferDigest {
            id: digest.id,
            file_num: digest.file_num,
            file_size: digest.file_size,
            last_modified: digest.last_modified,
            ..Default::default()
        };
        let path = Self::join(&self.path, self.stored_name().unwrap_or_default());
        // The file may have changed since it was listed.
        self.update_file(size, modified)?;
        self.digest = FileDigest { size, modified };
        let waits_since = self.waiting.take().map_or_else(std::time::Instant::now, |(since, _)| since);
        let since = is_resume.then_some(waits_since);
        // To go on with a part takes a proof of its content, which earlier versions do not have.
        let is_resume = is_resume && self.in_pieces;
        let inspected = match self.target() {
            Ok(target) => tokio::task::spawn_blocking(move || {
                inspect_write_destination(is_resume, since, &target, &request)
            }).await?.map_err(Into::into),
            Err(error) => Err(error),
        };
        if matches!(inspected, Ok(DigestCheckResult::InUse)) { self.waiting = Some((waits_since, digest.clone())); }
        match inspected {
            Ok(inspected) => {
                // The answer of the user can take a while, and a file that is skipped does not wait for the others.
                if let DigestCheckResult::NeedConfirm(found) = &inspected {
                    if found.is_identical && found.transferred_size == 0 { self.note_earlier_file(digest.file_num); }
                    self.begin_saving().await?;
                }
                Ok((inspected, path))
            }
            Err(error) => {
                self.begin_saving().await?;
                self.give_up_received_file(error)?;
                self.leave_received_file();
                Ok((DigestCheckResult::Refused, path))
            }
        }
    }

    #[inline]
    pub fn id(&self) -> i32 {
        self.id
    }

    #[inline]
    pub fn total_size(&self) -> u64 {
        self.total_size
    }

    #[inline]
    pub fn finished_size(&self) -> u64 {
        self.finished_size
    }

    #[inline]
    pub fn transferred(&self) -> u64 {
        self.transferred
    }

    #[inline]
    pub fn file_num(&self) -> i32 {
        self.file_num
    }

    /// Where the current file goes.
    fn target(&self) -> ResultType<Target> { self.target_of(self.file_num) }

    fn target_of(&self, file_num: i32) -> ResultType<Target> {
        let name = self.stored_name_of(file_num).ok_or_else(|| anyhow!("invalid file number {file_num}"))?;
        validate_file_name_no_traversal(name)?;
        // The time is cut off to whole milliseconds.
        let began = Duration::from_millis(self.began.saturating_add(1));
        let since = if self.goes_on { UNIX_EPOCH.checked_add(began) } else { None };
        Ok(Target { base: self.path.clone(), name: name.to_owned(), drive: self.drive, connection: self.conn_id, since })
    }

    /// Whether the next file goes to another directory than the last one.
    fn enters_folder(&mut self, target: &Target) -> bool {
        let folder = Self::join(&target.base, &target.name).parent().map(Path::to_owned);
        let entered = self.received_folder != folder;
        self.received_folder = folder;
        entered
    }

    async fn start_receiving(&mut self, digest: FileDigest, is_new: bool) -> ResultType<()> {
        let target = self.target()?;
        let enters = self.enters_folder(&target);
        let (stream, incoming) = tokio::task::spawn_blocking(move || {
            let incoming = Incoming::create(&target, &digest, enters, is_new)?;
            Ok::<_, std::io::Error>((incoming.stream(0)?, incoming))
        }).await??;
        self.data_stream = Some(File::from_std(stream));
        self.drive = Some(incoming.drive());
        self.incoming = Some(incoming);
        Ok(())
    }

    /// Whether the drive is at work for this job. Then the next message for it would wait, and `saved` tells for how long.
    pub fn is_busy(&self) -> bool { self.saving.is_some() }

    /// Whether the job can take a message with so many files now, without a wait for the drive.
    pub fn has_room(&mut self, files: usize) -> bool {
        if !self.is_busy() && (self.unsaved.is_due() || !self.unsaved.has_place_for(files)) { self.give_to_drive(); }
        !self.is_busy()
    }

    /// Returns when the drive has done what it had to do. It can be cancelled at any time.
    pub async fn saved(&mut self) -> ResultType<()> { std::future::poll_fn(|context| self.poll_saved(context)).await }

    pub fn poll_saved(&mut self, context: &mut std::task::Context) -> std::task::Poll<ResultType<()>> {
        let Some(saving) = &mut self.saving else { return std::task::Poll::Ready(Ok(())) };
        let done = std::task::ready!(saving.poll(context));
        self.saving = None;
        #[cfg(all(test, target_os = "linux"))]
        { self.told_at = power_cut::now(); }
        std::task::Poll::Ready(match done {
            Err(error) => Err(error.into()),
            Ok(Done::Piece(Ok(()))) => Ok(()),
            Ok(Done::Piece(Err(error))) => self.give_up_received_file(error.into()),
            Ok(Done::Files(files, took)) => {
                self.unsaved.adapt(took);
                self.note_saved(files)
            }
        })
    }

    fn note_saved(&mut self, files: Vec<receive::Saved>) -> ResultType<()> {
        let mut failure = None;
        for (file_num, name, result) in files {
            match result {
                Ok(None) => {}
                Ok(Some(other)) => self.not_transferred.rename(file_num, &name, &other.to_string_lossy()),
                Err(error) => {
                    let error = crate::anyhow::Error::from(error);
                    if self.has_one_file() || concerns_all_files(&error) { failure.get_or_insert(error); }
                    else { self.not_transferred.add_here(file_num, &name, &explain(&error, Task::Write)); }
                }
            }
        }
        failure.map_or(Ok(()), Err)
    }

    fn give_to_drive(&mut self) {
        if !self.unsaved.is_empty() { self.saving = Some(Saving::files(self.unsaved.take())); }
    }

    /// Begins to give the files that are complete their names.
    async fn begin_saving(&mut self) -> ResultType<()> {
        self.saved().await?;
        self.give_to_drive();
        Ok(())
    }

    /// Gives the files that are complete their names.
    async fn save_files(&mut self) -> ResultType<()> {
        self.begin_saving().await?;
        self.saved().await
    }

    /// The number and the name of the first file that may not be saved yet, of those that have arrived.
    fn first_unsaved(&self) -> Option<(i32, String)> {
        self.saving.as_ref().and_then(|saving| saving.first().cloned()).or_else(|| self.unsaved.first())
    }

    /// Goes on without the current file, unless it is the only one or the others would fail, too.
    fn give_up_received_file(&mut self, error: crate::anyhow::Error) -> ResultType<()> {
        if self.has_one_file() || self.is_cancelled() || concerns_all_files(&error) { return Err(error); }
        let mut reason = explain(&error, Task::Write);
        if let Err(error) = self.retire_current_file_state() {
            reason.push_str(&format!("; the incomplete file could not be removed: {}", explain(&error, Task::Write)));
        }
        self.resume_preparing = false;
        self.receive_failed = true;
        let name = self.file(self.file_num).map(|file| file.name.clone()).unwrap_or_default();
        log::warn!("cannot receive {name}: {reason}");
        self.not_transferred.add_here(self.file_num, &name, &reason);
        Ok(())
    }

    fn is_cancelled(&self) -> bool {
        self.resume_cancelled.as_ref().map_or(false, |flag| flag.load(Ordering::Acquire))
    }

    /// The current file is done with, and nothing of it is open.
    fn leave_received_file(&mut self) {
        self.receive_failed = false;
        self.waiting = None;
        self.receive_file_offset = 0;
        self.set_file_confirmed(false);
        self.set_file_is_waiting(false);
        self.file_num += 1;
    }

    /// The sender could not send this file and goes on with the next one. A negative number stands for
    /// files that are not in the list.
    pub async fn skip_received_file(&mut self, file_num: i32, reason: &str) -> ResultType<()> {
        if self.role != TransferRole::Receive { bail!("a send job receives no files"); }
        if self.resume_preparing { bail!("previous resume preparation did not complete"); }
        self.saved().await?;
        if file_num < 0 {
            self.not_transferred.add(self.file_num, "", reason);
            return Ok(());
        }
        if self.file(file_num).is_none() { bail!("Wrong file number"); }
        self.advance_to(file_num).await?;
        self.agreements.remove(file_num);
        self.retire_current_file_state()?;
        // Without a reason, the file has disappeared since it was listed.
        if reason.is_empty() {
            self.not_transferred.disappeared += 1;
        } else if let Some(file) = self.file(file_num) {
            let name = file.name.clone();
            self.not_transferred.add(file_num, &name, reason);
        }
        self.leave_received_file();
        Ok(())
    }

    fn is_receiving(&self) -> bool { self.data_stream.is_some() || self.incoming.is_some() || self.receive_failed }

    /// Whether `file_num` is the current file or the next one, apart from those that this side did not want.
    fn can_advance_to(&self, file_num: i32) -> bool {
        let mut next = self.file_num;
        // Without an open file this fails later, with the reason.
        if next < file_num && (self.is_receiving() || !self.agreements.is_unwanted(next)) { next += 1; }
        while next < file_num && self.agreements.is_unwanted(next) { next += 1; }
        next == file_num
    }

    /// Finishes everything before `file_num`.
    async fn advance_to(&mut self, file_num: i32) -> ResultType<()> {
        if !self.can_advance_to(file_num) {
            bail!("unexpected file transition from {} to {file_num}", self.file_num);
        }
        if self.file_num < file_num && (self.is_receiving() || !self.agreements.is_unwanted(self.file_num)) {
            self.finish_current_write_file().await?;
            self.set_file_confirmed(false);
            self.set_file_is_waiting(false);
            self.file_num += 1;
        }
        while self.file_num < file_num {
            self.agreements.remove(self.file_num);
            self.file_num += 1;
        }
        Ok(())
    }

    /// Looks at files whose turn has not come, and answers for each of them. `overwrite` is what the user has decided for
    /// all files that exist, and `resumes` says that an earlier attempt has brought files that are the same.
    pub async fn look_ahead(&mut self, asked: &FileTransferAhead, overwrite: Option<bool>, resumes: bool)
        -> ResultType<FileAheadAnswers> {
        if self.role != TransferRole::Receive || !self.in_pieces || asked.id != self.id {
            bail!("nobody expects announced files here");
        }
        let next = if self.is_receiving() { self.file_num.saturating_add(1) } else { self.file_num };
        let end = self.end_of_files();
        self.agreements.admit(&asked.files, next, end)?;
        let files: Vec<_> = asked.files.iter().map(|file| {
            let digest = FileDigest { size: file.size, modified: file.last_modified };
            (file.file_num, digest, self.target_of(file.file_num).ok())
        }).collect();
        let answers = tokio::task::spawn_blocking(move || {
            files.into_iter().map(|(file_num, digest, target)| {
                let (answer, is_new) = target.map_or((Answer::AtItsTurn, false), |target| {
                    answer_ahead(&target, &digest, overwrite, resumes)
                });
                (file_num, digest, answer, is_new)
            }).collect::<Vec<_>>()
        }).await?;
        let mut message = FileAheadAnswers { id: self.id, ..Default::default() };
        for (file_num, digest, answer, is_new) in answers {
            message.files.push(file_num);
            message.answers.push(answer.into());
            if answer == Answer::AtItsTurn { continue; }
            if answer == Answer::Skip { self.note_earlier_file(file_num); }
            self.agreements.insert(file_num, Agreed { digest, is_wanted: answer == Answer::Send, is_new });
        }
        self.pass_left_out();
        message.saved = self.first_unsaved().map_or(self.file_num, |(file_num, _)| file_num);
        Ok(message)
    }

    /// An earlier attempt has brought this file. It may have ended before the drive had it, and then it would be counted as
    /// saved here. Linux synchronizes the whole drive at once.
    fn note_earlier_file(&mut self, file_num: i32) {
        let Ok(target) = self.target_of(file_num) else { return };
        let folder = if cfg!(target_os = "linux") { self.path.clone() }
            else { Self::join(&self.path, &target.name).parent().map(Path::to_owned).unwrap_or_default() };
        let others = receive::named_by_others(self.conn_id, &self.path);
        if others.is_some() && self.known_folders.get(&folder) == Some(&others) { return; }
        self.known_folders.insert(folder, others);
        let name = self.file(file_num).map(|file| file.name.clone()).unwrap_or_default();
        self.unsaved.add_earlier(file_num, name, target);
    }

    /// Files that this side does not want are done with as soon as it is their turn. The sender does not mention them again,
    /// and a later attempt must not look at all of them once more.
    fn pass_left_out(&mut self) {
        if self.is_receiving() || self.resume_preparing { return; }
        while self.agreements.is_unwanted(self.file_num) {
            self.agreements.remove(self.file_num);
            self.file_num += 1;
        }
    }

    /// Opens the current file if this side has wanted it ahead. A sender can go on without a question then.
    async fn open_agreed(&mut self) -> ResultType<()> {
        let Some(Agreed { digest, is_new, .. }) = self.agreements.wanted(self.file_num).copied() else { return Ok(()) };
        self.agreements.remove(self.file_num);
        self.update_file(digest.size, digest.modified)?;
        self.digest = digest;
        if let Err(error) = self.start_receiving(digest, is_new).await { return self.give_up_received_file(error); }
        self.set_file_confirmed(true);
        Ok(())
    }

    /// Takes several whole files that this side has wanted.
    pub async fn write_bundle(&mut self, bundle: FileTransferBundle) -> ResultType<()> {
        if self.role != TransferRole::Receive || bundle.id != self.id { bail!("nobody expects these files here"); }
        if self.resume_preparing { bail!("previous resume preparation did not complete"); }
        self.saved().await?;
        if bundle.files.is_empty() || bundle.files.len() != bundle.sizes.len()
            || bundle.files.len() > ahead::FILES_IN_A_MESSAGE {
            bail!("the other computer sent files without a form");
        }
        let content = file_block::decode(&bundle.data, bundle.compressed)?.into_owned();
        // Everything is checked before anything is done.
        let (mut files, mut start) = (Vec::new(), 0usize);
        for (index, (file_num, size)) in bundle.files.iter().zip(&bundle.sizes).enumerate() {
            let follows = match index.checked_sub(1).map(|before| bundle.files[before]) {
                None => self.can_advance_to(*file_num),
                Some(before) => before < *file_num && (before + 1..*file_num).all(|between| self.agreements.is_unwanted(between)),
            };
            let agreed = self.agreements.wanted(*file_num).copied().filter(|_| follows)
                .ok_or_else(|| anyhow!("the other computer sent file {file_num} without an answer"))?;
            let end = start.saturating_add(*size as usize);
            if agreed.digest.size != u64::from(*size) || end > content.len() {
                bail!("the other computer sent file {file_num} with another size than announced");
            }
            files.push((*file_num, agreed, start..end));
            start = end;
        }
        if start != content.len() { bail!("the other computer sent more than its files have"); }
        let transferred = self.transferred.checked_add(bundle.data.len() as u64)
            .ok_or_else(|| anyhow!("transferred byte counter overflow"))?;

        self.advance_to(bundle.files[0]).await?;
        if self.unsaved.is_due() || !self.unsaved.has_place_for(files.len()) { self.save_files().await?; }
        let mut targets = Vec::new();
        for (file_num, agreed, range) in &files {
            let target = self.target_of(*file_num);
            let enters = target.as_ref().map_or(false, |target| self.enters_folder(target));
            targets.push((target, *agreed, range.clone(), enters));
        }
        let received = tokio::task::spawn_blocking(move || {
            let mut received = Vec::new();
            for (target, Agreed { digest, is_new, .. }, range, enters) in targets {
                let result = target.and_then(|target| {
                    Ok(Incoming::receive(&target, &digest, enters, is_new, &content[range])?)
                });
                // The others would fail, too.
                let is_over = result.as_ref().err().map_or(false, concerns_all_files);
                received.push(result);
                if is_over { break; }
            }
            received
        }).await?;
        for ((file_num, Agreed { digest, .. }, _), result) in files.into_iter().zip(received) {
            self.advance_to(file_num).await?;
            self.agreements.remove(file_num);
            self.update_file(digest.size, digest.modified)?;
            match result {
                Ok(incoming) => {
                    self.drive = Some(incoming.drive());
                    let name = self.file(file_num).map(|file| file.name.clone()).unwrap_or_default();
                    self.recent.push(file_num, name.clone());
                    self.unsaved.add(file_num, name, incoming, digest.size);
                    self.finished_size = self.finished_size.checked_add(digest.size)
                        .ok_or_else(|| anyhow!("finished byte counter overflow"))?;
                }
                Err(error) => self.give_up_received_file(error)?,
            }
            self.leave_received_file();
        }
        self.transferred = transferred;
        self.pass_left_out();
        if self.unsaved.is_due() { self.begin_saving().await?; }
        Ok(())
    }

    async fn finish_current_write_file(&mut self) -> ResultType<()> {
        if self.receive_failed {
            self.receive_failed = false;
            return Ok(());
        }
        let entry = self.file(self.file_num)
            .ok_or_else(|| anyhow!("invalid active write file number {}", self.file_num))?;
        if self.receive_file_offset != entry.size {
            bail!(
                "received file {} has {} bytes, expected {}",
                self.file_num,
                self.receive_file_offset,
                entry.size
            );
        }
        let modified_time = file_time(entry.modified_time);
        let expected_size = entry.size;
        let listed = entry.name.clone();
        let mut file = self
            .data_stream
            .take()
            .ok_or_else(|| anyhow!("write file {} has no admitted data stream", self.file_num))?;
        let incoming = self
            .incoming
            .take()
            .ok_or_else(|| anyhow!("write file {} has not been opened", self.file_num))?;
        let flushed = file.flush().await;
        drop(file);
        let (incoming, result) = tokio::task::spawn_blocking(move || {
            let result = flushed.and_then(|()| incoming.complete(expected_size, modified_time));
            (incoming, result)
        })
        .await?;
        if let Err(error) = result {
            // What has arrived is removed here or by the owner of this job.
            self.incoming = Some(incoming);
            self.give_up_received_file(error.into())?;
            self.receive_failed = false;
            self.receive_file_offset = 0;
            return Ok(());
        }
        self.receive_file_offset = 0;
        self.recent.push(self.file_num, listed.clone());
        self.unsaved.add(self.file_num, listed, incoming, expected_size);
        if self.unsaved.is_due() { self.begin_saving().await?; }
        Ok(())
    }

    /// Commit the exact receive-write job after the sender's terminal `Done` index.
    ///
    /// The sender advances its file number after emitting the final (possibly empty) block, so an
    /// active stream must finish at `self.file_num + 1`, which must also end the admitted list.
    /// A job with no active stream is complete only when its current index is already the end
    /// of that list (an empty or skipped transfer). Even an empty list must have been admitted.
    /// Other terminal commands are incomplete or stale. A job that had to leave out files fails here with
    /// their names.
    pub async fn finalize_write(&mut self, done_file_num: i32) -> ResultType<()> {
        self.finish_files(done_file_num).await?;
        self.saved().await?;
        self.whole_job_received()
    }

    /// Everything of `finalize_write` that needs no wait for the drive. As long as the job is busy then, it is not complete.
    pub async fn finish_files(&mut self, done_file_num: i32) -> ResultType<()> {
        if self.role != TransferRole::Receive {
            bail!("cannot finalize a send job as a receive write");
        }
        if !self.files_admitted {
            bail!("cannot finalize a receive job before file-list admission");
        }
        self.saved().await?;
        // The last files may be some that this side did not want.
        if !self.agreements.is_empty() { self.advance_to(done_file_num).await?; }
        if self.data_stream.is_some() || self.receive_failed {
            let expected = self
                .file_num
                .checked_add(1)
                .ok_or_else(|| anyhow!("write file number overflow"))?;
            if done_file_num != expected {
                bail!(
                    "terminal file number {} does not follow active file {}",
                    done_file_num,
                    self.file_num
                );
            }
            if done_file_num as usize != self.end_of_files() || self.list_goes_on {
                bail!(
                    "terminal file number {} does not complete the admitted list of {} files",
                    done_file_num,
                    self.end_of_files()
                );
            }
            self.finish_current_write_file().await?;
            self.file_num = done_file_num;
            return self.begin_saving().await;
        }

        if self.file_num < 0
            || self.file_num as usize != self.end_of_files()
            || self.list_goes_on
            || done_file_num != self.file_num
        {
            bail!(
                "write job is incomplete at file {} of {} (terminal file {})",
                self.file_num,
                self.end_of_files(),
                done_file_num
            );
        }
        self.begin_saving().await
    }

    /// The files that arrived stay. The user has to learn about the others.
    fn whole_job_received(&self) -> ResultType<()> {
        match self.not_transferred.message() {
            Some(message) => bail!(message),
            None => Ok(()),
        }
    }

    /// Ends a job whose connection is gone. When this returns, the drive has done everything that it had to do for it, so the
    /// program can end. It blocks this thread.
    pub fn end(mut self) {
        if let Some(saving) = self.saving.take() { saving.join(); }
    }

    pub fn retire_current_file_state(&mut self) -> ResultType<()> {
        // Close the receive handle before unlinking. Unix permits unlinking an open file, but
        // Windows does not generally permit deletion while this job still owns the handle.
        drop(self.data_stream.take());
        self.send_file_offset = 0;
        self.send_resume_content = None;
        if self.role != TransferRole::Receive {
            return Ok(());
        }
        if let Some(incoming) = self.incoming.take() {
            incoming.discard()?;
        }
        self.receive_file_offset = 0;
        Ok(())
    }

    #[inline]
    pub fn resume(&mut self) -> bool {
        if !self.is_last_job {
            return false;
        }
        self.is_last_job = false;
        self.is_resume = true;
        if self.role == TransferRole::Send {
            self.set_finished_size_on_resume();
        }
        true
    }

    #[inline]
    pub fn set_finished_size_on_resume(&mut self) {
        if self.is_resume && self.file_num > 0 {
            let finished_size: u64 = self
                .files
                .iter()
                .take((self.file_num as usize).saturating_sub(self.first_file))
                .map(|file| file.size)
                .sum();
            self.finished_size = self.size_before + finished_size;
        }
    }

    pub async fn write(&mut self, block: FileTransferBlock) -> ResultType<()> {
        if self.resume_preparing {
            bail!("previous resume preparation did not complete");
        }
        if self.role != TransferRole::Receive {
            bail!("cannot write an incoming block into a send job");
        }
        if block.id != self.id {
            bail!("Wrong id");
        }
        self.saved().await?;
        let listed_size = self.file(block.file_num).ok_or_else(|| anyhow!("Wrong file number"))?.size;
        if self.agreements.is_unwanted(block.file_num) {
            bail!("the other computer sent file {}, which was to be left out", block.file_num);
        }
        let expected_size = self.agreements.wanted(block.file_num).map_or(listed_size, |agreed| agreed.digest.size);
        if !self.can_advance_to(block.file_num) {
            bail!(
                "unexpected write file transition from {} to {}",
                self.file_num,
                block.file_num
            );
        }
        // While a large file arrives, the small ones before it do not wait.
        if self.unsaved.is_due() { self.begin_saving().await?; }
        let bytes = file_block::decode(&block.data, block.compressed)?;
        let receive_file_offset = if block.file_num != self.file_num {
            0
        } else {
            self.receive_file_offset
        };
        let receive_file_offset = receive_file_offset
            .checked_add(bytes.len() as u64)
            .ok_or_else(|| anyhow!("received file byte counter overflow"))?;
        if receive_file_offset > expected_size {
            bail!(
                "received file {} exceeds declared size {}",
                block.file_num,
                expected_size
            );
        }
        let finished_size = self
            .finished_size
            .checked_add(bytes.len() as u64)
            .ok_or_else(|| anyhow!("finished byte counter overflow"))?;
        let transferred = self
            .transferred
            .checked_add(block.data.len() as u64)
            .ok_or_else(|| anyhow!("transferred byte counter overflow"))?;

        self.advance_to(block.file_num).await?;
        if !self.is_receiving() { self.open_agreed().await?; }
        if self.receive_failed { return Ok(()); }
        if let Err(error) = self.write_received(&bytes).await {
            return self.give_up_received_file(error);
        }
        self.receive_file_offset = receive_file_offset;
        self.finished_size = finished_size;
        self.transferred = transferred;
        Ok(())
    }

    async fn write_received(&mut self, bytes: &[u8]) -> ResultType<()> {
        if let Some(incoming) = &self.incoming { incoming.touch(); }
        if self.data_stream.is_none() {
            if self.incoming.is_some() {
                bail!("a received file is open without its data stream");
            }
            // A confirmation opens the file, so nobody has agreed to this one. Senders from before 1.1.10
            // do not announce their files, and every sender can claim to be one of them. Such a file may
            // be new here, but replaces nothing.
            let target = self.target()?;
            let (_, existing) = tokio::task::spawn_blocking(move || {
                receive::inspect(&target, &FileDigest::default(), None)
            }).await??;
            if existing.is_some() {
                bail!("a file with this name is here already, and the other computer sent its own without \
                       asking whether to replace it");
            }
            // Without the sender's digest, a later attempt could not recognize the part.
            self.start_receiving(FileDigest::default(), false).await?;
        }
        let file = self
            .data_stream
            .as_mut()
            .ok_or(anyhow!("data stream is None"))?;
        file.write_all(bytes).await?;
        // Native writes must finish within the owning receive operation.
        file.flush().await?;
        let (before, now) = (self.receive_file_offset, self.receive_file_offset.saturating_add(bytes.len() as u64));
        // An earlier version ends the session if it has to wait for long. It has always got all of it into the memory.
        if self.in_pieces && before / receive::PIECE != now / receive::PIECE {
            if let Some(incoming) = &self.incoming {
                let write_on = incoming.write_on(now / receive::PIECE * receive::PIECE)?;
                self.saved().await?;
                self.saving = Some(Saving::piece(write_on));
            }
        }
        // A slow drive is no dead connection.
        if let Some(incoming) = &self.incoming { incoming.touch(); }
        Ok(())
    }

    /// The path of a file on this computer. The receiver can know it under another name.
    fn path_here(&self, file_num: i32, name: &str) -> PathBuf {
        match self.paths_here.get(&file_num) {
            Some(here) => self.path.join(here),
            None => Self::join(&self.path, name),
        }
    }

    #[inline]
    pub fn join(p: &PathBuf, name: &str) -> PathBuf {
        if name.is_empty() {
            p.clone()
        } else {
            p.join(name)
        }
    }

    async fn open_send_file(path: PathBuf) -> ResultType<File> {
        let file = tokio::task::spawn_blocking(move || open_regular_file(path)).await??;
        Ok(File::from_std(file))
    }

    /// Open the regular send source for the current file.
    /// Returns Ok(true) if job is done, Ok(false) otherwise.
    async fn open_data_stream(&mut self) -> ResultType<bool> {
        if self.resume_preparing {
            bail!("previous resume preparation did not complete");
        }
        if self.role != TransferRole::Send {
            bail!("cannot initialize a send source for a receive job");
        }
        if let Some(content) = &self.send_resume_content { content.ensure_active()?; }
        let Some(entry) = self.file(self.file_num) else {
            self.data_stream.take();
            return Ok(true);
        };
        if self.data_stream.is_none() {
            let path = self.path_here(self.file_num, &entry.name);
            let file = Self::open_send_file(path).await?;
            let announced = self.announcements.as_ref().and_then(|announced| announced.wanted(self.file_num));
            let as_announced = match announced {
                Some(FileDigest { size, modified }) => {
                    let found = file.metadata().await?;
                    found.len() == size && seconds_since_epoch(&found) == modified
                }
                None => false,
            };
            self.data_stream = Some(file);
            self.send_file_offset = 0;
            self.file_confirmed = false;
            self.file_is_waiting = false;
            if let Some(FileDigest { size, modified }) = announced.filter(|_| as_announced) {
                self.update_file(size, modified)?;
                self.set_file_confirmed(true);
            }
        }
        Ok(false)
    }

    /// Get current file's digest (last_modified, file_size) for overwrite detection.
    /// The file has this size and time now.
    fn update_file(&mut self, size: u64, modified: u64) -> ResultType<()> {
        let index = usize::try_from(self.file_num).ok().and_then(|file_num| file_num.checked_sub(self.first_file));
        let files = &mut self.files;
        let Some(file) = index.and_then(|index| files.get_mut(index)) else { return Ok(()) };
        self.total_size = (self.total_size - file.size).checked_add(size)
            .ok_or_else(|| anyhow!("file-transfer total size overflow"))?;
        self.totals_changed |= file.size != size;
        (file.size, file.modified_time) = (size, modified);
        Ok(())
    }

    async fn get_current_digest(&mut self) -> ResultType<(u64, u64)> {
        let listed = self
            .file(self.file_num)
            .ok_or_else(|| anyhow!("invalid digest file number {}", self.file_num))?.size;
        let meta = self
            .data_stream
            .as_ref()
            .ok_or(anyhow!("file is None"))?
            .metadata()
            .await?;
        let modified = seconds_since_epoch(&meta);
        if self.in_pieces {
            // The file may have changed since it was listed. What is added from now on is not sent.
            self.update_file(meta.len(), modified)?;
            return Ok((modified, meta.len()));
        }
        // An older receiver insists on the listed size.
        if meta.len() < listed {
            bail!("it became shorter: {} bytes instead of {}", meta.len(), listed);
        }
        Ok((modified, listed))
    }

    async fn init_data_stream(
        &mut self,
        stream: &mut crate::Stream,
    ) -> ResultType<Option<crate::tcp::WriterReceipt>> {
        if self.open_data_stream().await? {
            return Ok(None);
        }
        if self.r#type == JobType::Generic
            && self.enable_overwrite_detection
            && !self.file_confirmed()
            && !self.file_is_waiting()
        {
            let receipt = self.send_current_digest(stream).await?;
            self.set_file_is_waiting(true);
            return Ok(Some(receipt));
        }
        Ok(None)
    }

    /// Initialize data stream for CM (Connection Manager) scenario.
    /// Returns digest info (last_modified, file_size) if overwrite detection is enabled,
    /// so caller can send it via IPC instead of network stream.
    /// Returns Ok(None) if job is done or already initialized.
    pub async fn init_data_stream_for_cm(&mut self) -> ResultType<Option<(u64, u64)>> {
        if self.open_data_stream().await? {
            return Ok(None);
        }
        // For overwrite detection, return digest info instead of sending via stream
        if self.r#type == JobType::Generic
            && self.enable_overwrite_detection
            && !self.file_confirmed()
            && !self.file_is_waiting()
        {
            let digest = self.get_current_digest().await?;
            self.set_file_is_waiting(true);
            return Ok(Some(digest));
        }
        Ok(None)
    }

    pub async fn read(&mut self) -> ResultType<Option<FileTransferBlock>> {
        if self.resume_preparing {
            bail!("previous resume preparation did not complete");
        }
        if self.role != TransferRole::Send {
            bail!("cannot read an outgoing block from a receive job");
        }
        if let Some(content) = &self.send_resume_content { content.ensure_active()?; }
        if self.r#type == JobType::Generic {
            if self.enable_overwrite_detection && !self.file_confirmed() {
                return Ok(None);
            }
        }

        let file_num = self.file_num;
        let Some(entry) = self.file(file_num) else {
            self.data_stream.take();
            return Ok(None);
        };
        let name = if entry.name.is_empty() {
            self.path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("")
        } else {
            &entry.name
        };
        let is_compressed = is_compressed_file(name);
        let expected_size = entry.size;
        let remaining = expected_size
            .checked_sub(self.send_file_offset)
            .ok_or_else(|| anyhow!("send position exceeds declared file size"))?;
        // An empty block ends the file.
        let read_limit = remaining.min(FILE_TRANSFER_BLOCK_SIZE as u64) as usize;
        let mut buf = Vec::new();
        buf.try_reserve_exact(read_limit)
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::OutOfMemory))?;
        buf.resize(read_limit, 0);
        let mut compressed = false;
        let mut offset: usize = 0;
        while offset < read_limit {
            match self
                .data_stream
                .as_mut()
                .ok_or(anyhow!("data stream is None"))?
                .read(&mut buf[offset..])
                .await
            {
                Err(err) => {
                    self.data_stream = None;
                    return Err(err.into());
                }
                Ok(n) => {
                    offset += n;
                    if n == 0 {
                        break;
                    }
                }
            }
        }
        let next_send_offset = self
            .send_file_offset
            .checked_add(offset as u64)
            .ok_or_else(|| anyhow!("send position overflow"))?;
        if offset < read_limit {
            self.data_stream = None;
            bail!("it became shorter: {next_send_offset} bytes instead of {expected_size}");
        }
        buf.truncate(offset);
        if let Some(content) = self.send_resume_content.as_mut() {
            if let Err(error) = content.advance(&buf, next_send_offset == expected_size) {
                self.data_stream = None;
                return Err(error);
            }
        }
        if offset == 0 {
            self.leave_file();
            self.data_stream = None;
            self.send_file_offset = 0;
            self.send_resume_content = None;
            self.file_confirmed = false;
            self.file_is_waiting = false;
        } else {
            let finished_size = self
                .finished_size
                .checked_add(offset as u64)
                .ok_or_else(|| anyhow!("finished byte counter overflow"))?;
            if !is_compressed {
                let tmp = compress(&buf)?;
                if tmp.len() < buf.len() {
                    buf = tmp;
                    compressed = true;
                }
            }
            let transferred = self
                .transferred
                .checked_add(buf.len() as u64)
                .ok_or_else(|| anyhow!("transferred byte counter overflow"))?;
            self.finished_size = finished_size;
            self.transferred = transferred;
            self.send_file_offset = next_send_offset;
        }
        Ok(Some(FileTransferBlock {
            id: self.id,
            file_num: file_num as _,
            data: buf.into(),
            compressed,
            ..Default::default()
        }))
    }

    /// After an error of the current file, goes on with the next one if there are several.
    pub fn skip_sent_file(&mut self) -> bool {
        if self.role != TransferRole::Send || self.resume_preparing || self.has_one_file()
            || self.file(self.file_num).is_none() {
            return false;
        }
        self.data_stream = None;
        self.send_file_offset = 0;
        self.send_resume_content = None;
        self.file_confirmed = false;
        self.file_is_waiting = false;
        self.go_on();
        true
    }

    /// The current file is sent or skipped.
    fn leave_file(&mut self) {
        self.note_recent();
        self.go_on();
    }

    fn note_recent(&mut self) {
        if let Some(name) = self.file(self.file_num).map(|file| file.name.clone()) { self.recent.push(self.file_num, name); }
    }

    /// Goes to the next file that the receiver has not refused ahead.
    fn go_on(&mut self) {
        self.file_num += 1;
        self.pass_unwanted();
    }

    fn pass_unwanted(&mut self) {
        while self.announcements.as_ref().map_or(false, |announced| announced.is_unwanted(self.file_num)) {
            self.file_num += 1;
        }
        let file_num = self.file_num;
        if let Some(announced) = self.announcements.as_mut() { announced.drop_before(file_num); }
    }

    /// The receiver answers for files that are announced before their turn. An only file gains nothing.
    pub fn announce_ahead(&mut self) {
        if self.role == TransferRole::Send && self.in_pieces && self.enable_overwrite_detection && !self.has_one_file() {
            self.announcements = Some(Announcements::new(self.file_num));
        }
    }

    fn can_announce(&self) -> bool {
        let Some(announced) = &self.announcements else { return false };
        !self.file_is_waiting && !self.resume_preparing
            && usize::try_from(announced.next()).map_or(false, |next| next < self.end_of_files())
            && announced.has_room(self.send_file_offset)
    }

    fn awaits_answer_ahead(&self) -> bool {
        self.announcements.as_ref().map_or(false, |announced| announced.awaits_answer(self.file_num))
    }

    /// Asks for files before their turn, or sends those that the receiver has wanted then.
    pub async fn next_ahead(&mut self) -> ResultType<Next> {
        if let Some(ahead) = self.next_announcement().await? {
            return Ok(Next::Message(file_response::Union::Ahead(ahead)));
        }
        if !self.is_read_step_ready() { return Ok(Next::Answer); }
        Ok(match self.next_bundle().await? {
            Some(bundle) => Next::Message(file_response::Union::Bundle(bundle)),
            None => Next::File,
        })
    }

    /// The question about the next files, when there is room for it.
    async fn next_announcement(&mut self) -> ResultType<Option<FileTransferAhead>> {
        while self.can_announce() {
            let next = self.announcements.as_ref().map_or(0, Announcements::next);
            let mut paths = Vec::new();
            for file_num in (next..).take(ahead::FILES_IN_A_MESSAGE) {
                let Some(file) = self.file(file_num) else { break };
                paths.push(self.path_here(file_num, &file.name));
            }
            let found = tokio::task::spawn_blocking(move || {
                paths.iter().map(|path| {
                    let found = std::fs::metadata(path).ok().filter(|found| found.is_file())?;
                    Some(FileDigest { size: found.len(), modified: seconds_since_epoch(&found) })
                }).collect::<Vec<_>>()
            }).await?;
            let current = self.file_num;
            let Some(announced) = self.announcements.as_mut() else { break };
            let files = announced.announce(found);
            if !files.is_empty() {
                return Ok(Some(FileTransferAhead {
                    id: self.id,
                    files,
                    overwrite: self.default_overwrite_strategy,
                    resumes: self.is_resume,
                    ..Default::default()
                }));
            }
        }
        Ok(None)
    }

    pub fn take_answers_ahead(&mut self, answers: &FileAheadAnswers) -> ResultType<()> {
        let is_own = answers.id == self.id;
        let announced = self.announcements.as_mut().filter(|_| is_own)
            .ok_or_else(|| anyhow!("the other computer answered for files that were not announced"))?;
        announced.answer(answers)?;
        self.pass_unwanted();
        let first_unsaved = self.file(answers.saved).map(|file| &file.name)
            .or_else(|| self.recent.get(answers.saved).map(|(_, name)| name))
            .filter(|_| answers.saved <= self.file_num).cloned();
        if let (Some(announced), Some(name)) = (&mut self.announcements, first_unsaved) { announced.has_saved(answers.saved, name); }
        Ok(())
    }

    /// Several small files that the receiver wants, if the current one is such a file.
    async fn next_bundle(&mut self) -> ResultType<Option<FileTransferBundle>> {
        if self.data_stream.is_some() || self.file_is_waiting || self.file_confirmed || self.resume_preparing { return Ok(None); }
        let Some(announced) = &self.announcements else { return Ok(None) };
        let (mut files, mut bytes, mut file_num) = (Vec::new(), 0, self.file_num);
        while files.len() < ahead::FILES_IN_A_MESSAGE {
            if announced.is_unwanted(file_num) { file_num += 1; continue; }
            let Some((digest, file)) = announced.wanted(file_num).zip(self.file(file_num)) else { break };
            bytes += digest.size;
            if digest.size > ahead::SMALL || bytes > FILE_TRANSFER_BLOCK_SIZE as u64 { break; }
            files.push((file_num, digest, self.path_here(file_num, &file.name)));
            file_num += 1;
        }
        if files.is_empty() { return Ok(None); }
        let current = self.file_num;
        let (files, data, compressed) = tokio::task::spawn_blocking(move || {
            let (mut read, mut data) = (Vec::new(), Vec::new());
            for (file_num, digest, path) in files {
                // Whatever is not as announced waits for its turn.
                match read_announced(path, &digest) {
                    Ok(Some(content)) => {
                        data.extend_from_slice(&content);
                        read.push((file_num, digest));
                    }
                    _ => break,
                }
            }
            let smaller = compress(&data).ok().filter(|smaller| smaller.len() < data.len());
            let compressed = smaller.is_some();
            (read, smaller.unwrap_or(data), compressed)
        }).await?;
        if files.is_empty() {
            if let Some(announced) = self.announcements.as_mut() { announced.ask_again(current); }
            return Ok(None);
        }
        let mut bundle = FileTransferBundle { id: self.id, compressed, ..Default::default() };
        self.transferred = self.transferred.checked_add(data.len() as u64)
            .ok_or_else(|| anyhow!("transferred byte counter overflow"))?;
        for (file_num, digest) in files {
            self.update_file(digest.size, digest.modified)?;
            self.finished_size = self.finished_size.checked_add(digest.size)
                .ok_or_else(|| anyhow!("finished byte counter overflow"))?;
            bundle.files.push(file_num);
            bundle.sizes.push(digest.size as u32);
            self.leave_file();
        }
        bundle.data = data.into();
        Ok(Some(bundle))
    }

    /// Goes on without the current file, and returns the reason for the receiver. The job ends with the text of the error if there
    /// is no other file, or if none of them can be there.
    pub async fn skip_failed_file(&mut self, error: &crate::anyhow::Error) -> Result<String, String> {
        if !self.has_one_file() && self.source_is_gone().await { return Err(words::SOURCE_GONE.to_owned()); }
        let (file_num, name) = (self.file_num, self.file(self.file_num).map(|file| file.name.clone()));
        let Some(name) = name.filter(|_| self.skip_sent_file()) else { return Err(explain(error, Task::Read)) };
        let reason = explain_skipped(error);
        if reason.is_empty() {
            self.known_failures.disappeared += 1;
        } else {
            self.known_failures.add(file_num, &name, &reason);
        }
        Ok(reason)
    }

    /// Whether somebody has pulled out the drive with the files, for example. Then each of them seems to have been removed. The
    /// folder of a mounted drive can stay, and is empty.
    async fn source_is_gone(&self) -> bool {
        let (Some(drive), path) = (self.source_drive, self.path.clone()) else { return false };
        let now = tokio::task::spawn_blocking(move || folder::drive_at(&path)).await;
        match now {
            Ok(Ok(now)) => now != drive,
            Ok(Err(error)) => words::is_away(&error),
            Err(_) => false,
        }
    }

    /// What the user should know about files that were listed, but were no longer there at their turn.
    pub fn disappeared(&self) -> Option<String> {
        let report = if self.role == TransferRole::Receive { &self.not_transferred } else { &self.known_failures };
        match report.disappeared {
            0 => None,
            1 => Some("1 of them disappeared before it was sent".to_owned()),
            files => Some(format!("{files} of them disappeared before they were sent")),
        }
    }

    /// The next one of the files of the source that are not in the list, for the receiver.
    pub fn take_not_sent(&mut self) -> Option<String> {
        self.not_sent.pop_front().map(|(name, reason)| report::line(&name, &reason))
    }

    // Only for generic job and file stream
    async fn send_current_digest(
        &mut self,
        stream: &mut Stream,
    ) -> ResultType<crate::tcp::WriterReceipt> {
        let (last_modified, file_size) = self.get_current_digest().await?;
        let mut msg = Message::new();
        let mut resp = FileResponse::new();
        resp.set_digest(FileTransferDigest {
            id: self.id,
            file_num: self.file_num,
            last_modified,
            file_size,
            // The receiver looks for a part of this file. An earlier job can have left it.
            is_resume: true,
            ..Default::default()
        });
        msg.set_file_response(resp);
        let receipt = stream.send_with_receipt(&msg).await?;
        log::info!(
            "id: {}, file_num: {}, digest message is admitted. waiting for confirm. msg: {:?}",
            self.id,
            self.file_num,
            msg
        );
        Ok(receipt)
    }

    pub fn set_overwrite_strategy(&mut self, overwrite_strategy: Option<bool>) {
        self.default_overwrite_strategy = overwrite_strategy;
    }

    pub fn default_overwrite_strategy(&self) -> Option<bool> {
        self.default_overwrite_strategy
    }

    pub fn set_file_confirmed(&mut self, file_confirmed: bool) {
        log::info!("id: {}, file_confirmed: {}", self.id, file_confirmed);
        self.file_confirmed = file_confirmed;
        self.file_skipped = false;
    }

    pub fn set_file_is_waiting(&mut self, file_is_waiting: bool) {
        self.file_is_waiting = file_is_waiting;
    }

    #[inline]
    pub fn file_is_waiting(&self) -> bool {
        self.file_is_waiting
    }

    #[inline]
    pub fn file_confirmed(&self) -> bool {
        self.file_confirmed
    }

    /// Whether this send job can take a reader step without waiting for peer confirmation.
    #[inline]
    pub fn is_read_step_ready(&self) -> bool {
        !self.is_last_job
            && !self.awaits_answer
            && self.asked_to_continue.map_or(true, |(file_num, _)| file_num != self.file_num)
            && !(self.r#type == JobType::Generic
                && self.enable_overwrite_detection
                && self.file_is_waiting
                && !self.file_confirmed)
            && (self.can_announce() || !self.awaits_answer_ahead())
    }

    /// Indicating whether the last file is skipped
    #[inline]
    pub fn file_skipped(&self) -> bool {
        self.file_skipped
    }

    /// Indicating whether the whole task is skipped
    #[inline]
    pub fn job_skipped(&self) -> bool {
        self.file_skipped() && self.has_one_file()
    }

    fn list_is_sent(&self) -> bool {
        !self.list_goes_on && usize::try_from(self.file_num).ok() == Some(self.end_of_files())
    }

    /// Whether everything is sent, and only the answer of the receiver is missing.
    pub fn awaits_answer(&self) -> bool { self.awaits_answer }

    /// Check whether the job is completed after `read` returns `None`
    /// This is a helper function which gives additional lifecycle when the job reads `None`.
    /// If returns `true`, it means we can delete the job automatically. `False` otherwise.
    ///
    /// [`Note`]
    /// Conditions:
    /// 1. Files are not waiting for confirmation by peers.
    #[inline]
    pub fn job_completed(&self) -> bool {
        // has no error, Condition 2
        !self.enable_overwrite_detection || (!self.file_confirmed && !self.file_is_waiting)
    }

    /// Get job error message, useful for getting status when job had finished
    pub fn job_error(&self) -> Option<String> {
        if self.job_skipped() {
            return Some("skipped".to_string());
        }
        None
    }

    pub fn set_file_skipped(&mut self) -> ResultType<bool> {
        log::debug!("skip file {} in job {}", self.file_num, self.id);
        self.retire_current_file_state()?;
        self.set_file_confirmed(false);
        self.set_file_is_waiting(false);
        self.leave_file();
        self.resume_offset = 0;
        self.receive_file_offset = 0;
        self.file_skipped = true;
        Ok(true)
    }

    async fn set_stream_offset(
        &mut self,
        file_num: usize,
        offset: u64,
        expected_prefix: Option<[u8; 32]>,
    ) -> ResultType<[u8; 32]> {
        let entry = i32::try_from(file_num).ok().and_then(|file_num| self.file(file_num))
            .ok_or_else(|| anyhow!("confirmation file number {} is out of range", file_num))?;
        if offset > entry.size {
            bail!(
                "confirmed offset {} exceeds declared file size {}",
                offset,
                entry.size
            );
        }
        let path = self.path_here(file_num as i32, &entry.name);
        let transferred = self
            .transferred
            .checked_add(offset)
            .ok_or_else(|| anyhow!("transferred byte counter overflow"))?;
        let finished_size = self
            .finished_size
            .checked_add(offset)
            .ok_or_else(|| anyhow!("finished byte counter overflow"))?;
        let expected_size = entry.size;
        let (mut file, incoming) = match self.role {
            TransferRole::Receive => {
                if self.incoming.is_some() {
                    bail!("the file is already being received");
                }
                let (target, digest) = (self.target()?, self.digest);
                let (stream, incoming) = tokio::task::spawn_blocking(move || {
                    let incoming = Incoming::resume(&target, &digest, offset)?;
                    Ok::<_, std::io::Error>((incoming.stream(offset)?, incoming))
                })
                .await??;
                (File::from_std(stream), Some(incoming))
            }
            TransferRole::Send => {
                // Own the cursor throughout hashing. A failed/cancelled job cannot
                // reuse a partially repositioned stream.
                let opened_file = if self.data_stream.is_none() {
                    Some(Self::open_send_file(path).await?)
                } else {
                    None
                };
                let retained = self.data_stream.as_ref().or(opened_file.as_ref())
                    .ok_or_else(|| anyhow!("resume source is absent"))?;
                let available = retained.metadata().await?.len();
                if offset > available {
                    bail!(
                        "confirmed offset {} exceeds file length {}",
                        offset,
                        available
                    );
                }
                let file = self.data_stream.take().or(opened_file)
                    .ok_or_else(|| anyhow!("resume source is absent"))?;
                (file, None)
            }
        };
        // The job owns the part across errors and dropped hash futures.
        if let Some(incoming) = &incoming { self.drive = Some(incoming.drive()); }
        self.incoming = incoming;
        self.resume_preparing = true;
        let (prefix, content) = prepare_resume_content(
            &mut file, expected_size, offset, self.role, expected_prefix,
            self.resume_cancelled.as_deref(),
        ).await?;
        self.data_stream = Some(file);
        if let Some(incoming) = &self.incoming { incoming.touch(); }
        self.send_resume_content = content;
        self.resume_preparing = false;
        self.transferred = transferred;
        self.finished_size = finished_size;
        match self.role {
            TransferRole::Receive => self.receive_file_offset = offset,
            TransferRole::Send => self.send_file_offset = offset,
        }
        Ok(prefix)
    }

    /// Opens the destination before the sender starts, so that it is not sent in vain.
    async fn confirm_fresh_receive(&mut self) -> ResultType<()> {
        if self.role != TransferRole::Receive { return Ok(()); }
        if self.data_stream.is_some() || self.incoming.is_some() || self.receive_file_offset != 0 {
            bail!("cannot restart an active receive file");
        }
        // Failed or interrupted preparation cannot reuse this job.
        self.resume_preparing = true;
        self.start_receiving(self.digest, false).await?;
        self.resume_preparing = false;
        Ok(())
    }

    /// Admit the exact byte offset before publishing a protocol confirmation.
    pub async fn confirm_with_offset(
        &mut self,
        file_num: i32,
        offset: u64,
    ) -> ResultType<FileTransferSendConfirmRequest> {
        let offset = u32::try_from(offset).map_err(|_| {
            anyhow!(
                "resume byte offset {offset} exceeds the protocol limit of {} bytes",
                u32::MAX
            )
        })?;
        self.validate_confirmation_target(self.id, file_num)?;
        self.asked_to_continue = None;
        let mut prepared = if offset > 0 {
            self.set_stream_offset(file_num as usize, offset as u64, None).await.map(Some)
        } else {
            self.confirm_fresh_receive().await.map(|()| None)
        };
        if offset > 0 && prepared.is_err() && self.role == TransferRole::Receive && !self.is_cancelled() {
            // What arrived earlier cannot be continued, so this file starts over.
            self.retire_current_file_state()?;
            self.resume_preparing = false;
            prepared = self.confirm_fresh_receive().await.map(|()| None);
        }
        let action = match prepared {
            Ok(Some(prefix)) => {
                self.asked_to_continue = Some((file_num, offset));
                file_transfer_send_confirm_request::Union::Resume(FileTransferResume {
                    offset,
                    prefix_sha256: prefix.to_vec().into(),
                    ..Default::default()
                })
            }
            Ok(None) => file_transfer_send_confirm_request::Union::OffsetBlk(0),
            Err(error) if self.role == TransferRole::Receive => {
                self.give_up_received_file(error)?;
                self.leave_received_file();
                return Ok(FileTransferSendConfirmRequest {
                    id: self.id,
                    file_num,
                    union: Some(file_transfer_send_confirm_request::Union::Skip(true)),
                    ..Default::default()
                });
            }
            Err(error) => return Err(error),
        };
        let request = FileTransferSendConfirmRequest {
            id: self.id,
            file_num,
            union: Some(action),
            ..Default::default()
        };
        self.set_file_confirmed(true);
        Ok(request)
    }

    fn validate_confirmation_target(&self, id: i32, file_num: i32) -> ResultType<()> {
        if self.resume_preparing {
            bail!("previous resume preparation did not complete");
        }
        if id != self.id {
            bail!(
                "confirmation job {} does not match active job {}",
                id,
                self.id
            );
        }
        if self.file_num() != file_num {
            bail!(
                "confirmation file {} does not match active file {}",
                file_num,
                self.file_num()
            );
        }
        if self.file(file_num).is_none() {
            bail!("confirmation file number {} is out of range", file_num);
        }
        if self.file_confirmed() {
            bail!("file {} is already confirmed", self.file_num());
        }
        if self.receive_failed {
            bail!("file {} has already failed", self.file_num());
        }
        Ok(())
    }

    pub async fn confirm(&mut self, r: &FileTransferSendConfirmRequest) -> ResultType<()> {
        self.validate_confirmation_target(r.id, r.file_num)?;
        // An earlier version goes on with a part without a proof of its content, and is not worse off than before.
        let is_unproven = self.role == TransferRole::Send && !self.in_pieces
            && matches!(r.union, Some(file_transfer_send_confirm_request::Union::OffsetBlk(_)));
        let prefix = if is_unproven { None } else { receive_confirmation_prefix(r)? };
        let mut applied = self.apply_confirmation(r, prefix).await;
        let asked = match &r.union {
            Some(file_transfer_send_confirm_request::Union::Resume(resume)) if !self.is_cancelled() => Some(resume.offset),
            _ => None,
        };
        if let Some(asked) = asked {
            let is_receiver = self.role == TransferRole::Receive;
            let mut offset = asked;
            // If the sender cannot read its file, it cannot begin again either.
            if applied.as_ref().err().map_or(false, |error| is_receiver || error.is::<PartDiffers>()) {
                applied = self.begin_again().await;
                if applied.is_ok() { offset = 0; }
            }
            if is_receiver || offset == 0 {
                self.untold_start = Some(FileTransferStart { id: self.id, file_num: r.file_num, offset, ..Default::default() });
            }
        }
        match applied {
            // The sender knows only that this file was confirmed, and sends it.
            Err(error) if self.role == TransferRole::Receive => {
                self.give_up_received_file(error)?;
                self.set_file_confirmed(true);
                Ok(())
            }
            applied => applied,
        }
    }

    /// Begins with the current file at its first byte, because it could not be continued.
    async fn begin_again(&mut self) -> ResultType<()> {
        drop(self.data_stream.take());
        // A slow drive can need long to remove a large part.
        if let Some(incoming) = self.incoming.take() { tokio::task::spawn_blocking(move || incoming.discard()).await??; }
        self.retire_current_file_state()?;
        self.resume_preparing = false;
        if self.role == TransferRole::Receive {
            self.confirm_fresh_receive().await?;
        } else {
            let path = self.file(self.file_num).map(|file| self.path_here(self.file_num, &file.name))
                .ok_or_else(|| anyhow!("file {} is not in the list", self.file_num))?;
            self.data_stream = Some(Self::open_send_file(path).await?);
        }
        self.set_file_confirmed(true);
        Ok(())
    }

    /// What the viewer has to hear before the next block.
    pub fn take_untold_start(&mut self) -> Option<FileTransferStart> { self.untold_start.take() }

    /// The host has compared what has arrived of the current file with its own.
    pub async fn begins_at(&mut self, start: &FileTransferStart) -> ResultType<()> {
        let asked = self.asked_to_continue.take().filter(|(file_num, _)| {
            (start.id, start.file_num) == (self.id, self.file_num) && *file_num == start.file_num
        });
        let Some((_, offset)) = asked else { bail!("the other computer begins a file that nobody has continued") };
        if start.offset == offset { return Ok(()); }
        if start.offset != 0 { bail!("the other computer begins a file in its middle"); }
        // They were counted when this side asked.
        self.transferred = self.transferred.saturating_sub(offset.into());
        self.finished_size = self.finished_size.saturating_sub(offset.into());
        match self.begin_again().await {
            Err(error) if self.role == TransferRole::Receive => {
                self.give_up_received_file(error)?;
                self.set_file_confirmed(true);
                Ok(())
            }
            begun => begun,
        }
    }

    async fn apply_confirmation(&mut self, r: &FileTransferSendConfirmRequest,
        prefix: Option<[u8; 32]>) -> ResultType<()> {
        match r.union.as_ref() {
            Some(file_transfer_send_confirm_request::Union::Skip(s)) => {
                if *s {
                    self.set_file_skipped()?;
                } else {
                    self.confirm_fresh_receive().await?;
                    self.set_file_confirmed(true);
                }
            }
            Some(file_transfer_send_confirm_request::Union::Resume(resume)) => {
                // Verify the exact retained prefix before publishing stream, counters or
                // confirmation. Size/mtime agreement alone cannot admit resumed bytes.
                self.set_stream_offset(r.file_num as usize, resume.offset as u64, prefix).await?;
                self.set_file_confirmed(true);
            }
            Some(file_transfer_send_confirm_request::Union::OffsetBlk(offset)) if *offset > 0 => {
                self.set_stream_offset(r.file_num as usize, u64::from(*offset), None).await?;
                self.set_file_confirmed(true);
            }
            Some(file_transfer_send_confirm_request::Union::OffsetBlk(_)) => {
                self.confirm_fresh_receive().await?;
                self.set_file_confirmed(true);
            }
            None => bail!("confirmation has no action"),
        }
        Ok(())
    }

    /// Where a later attempt has to start: the number and the name of the first file that may be missing.
    fn resume_point(&self) -> (i32, String) {
        if let Some(announced) = &self.announcements {
            return announced.resume_point().cloned()
                .unwrap_or_else(|| (self.start_num, self.start_at.clone()));
        }
        if self.in_pieces && self.role == TransferRole::Receive {
            // The receiver knows what it has saved. Files that it did not want are not among the recent ones.
            // At the end of the list, the last one has to do, because the name of the next one is not known.
            let named = |file_num: i32| self.file(file_num).map(|file| (file_num, file.name.clone()));
            let missing = self.first_unsaved().or_else(|| named(self.file_num)).or_else(|| named(self.file_num - 1));
            if let Some(missing) = missing { return missing; }
        }
        if self.in_pieces || !self.files_admitted {
            return self.recent.first().cloned().unwrap_or_else(|| (self.start_num, self.start_at.clone()));
        }
        // An older computer knows only the number, and a sender from before 1.1.10 does not ask, so it could
        // not find out what has arrived.
        let first = match self.role {
            _ if !self.enable_overwrite_detection => self.file_num,
            TransferRole::Receive => self.first_unsaved().map_or(self.file_num, |(file_num, _)| file_num),
            TransferRole::Send => self.file_num - Group::FILES as i32 - 1,
        };
        (first.max(0), String::new())
    }

    #[inline]
    pub fn gen_meta(&self) -> TransferJobMeta {
        let (file_num, start_at) = self.resume_point();
        let report = if self.role == TransferRole::Receive { &self.not_transferred } else { &self.known_failures };
        let here = self.file(file_num).filter(|_| self.role == TransferRole::Send && !self.in_pieces);
        TransferJobMeta {
            id: self.id,
            remote: self.remote.to_string(),
            to: self.path.to_string_lossy().into_owned(),
            file_num,
            show_hidden: self.show_hidden,
            is_remote: self.is_remote,
            start_at,
            start_here: here.map(|file| file.name.clone()).unwrap_or_default(),
            failures: report.saved(file_num),
            overwrite: self.default_overwrite_strategy,
            began: self.began,
        }
    }
}

#[inline]
pub fn new_error<T: std::string::ToString>(id: i32, err: T, file_num: i32) -> Message {
    let mut resp = FileResponse::new();
    resp.set_error(FileTransferError {
        id,
        error: err.to_string(),
        file_num,
        ..Default::default()
    });
    let mut msg_out = Message::new();
    msg_out.set_file_response(resp);
    msg_out
}

/// One file was not sent. The job goes on with the next one.
pub fn new_file_error<T: std::string::ToString>(id: i32, err: T, file_num: i32) -> Message {
    let mut message = new_error(id, err, file_num);
    message.mut_file_response().mut_error().transfer_continues = true;
    message
}

/// The folder of a `ReadDir` cannot be listed.
pub fn new_folder_error<T: std::string::ToString>(folder: String, err: T) -> Message {
    let mut message = new_error(0, err, 0);
    message.mut_file_response().mut_error().folder = Some(folder);
    message
}

#[inline]
pub fn new_dir(id: i32, path: String, files: Vec<FileEntry>) -> Message {
    let mut resp = FileResponse::new();
    resp.set_dir(FileDirectory {
        id,
        path,
        entries: files,
        ..Default::default()
    });
    let mut msg_out = Message::new();
    msg_out.set_file_response(resp);
    msg_out
}

#[inline]
pub fn new_block(block: FileTransferBlock) -> Message {
    let mut resp = FileResponse::new();
    resp.set_block(block);
    let mut msg_out = Message::new();
    msg_out.set_file_response(resp);
    msg_out
}

#[inline]
pub fn new_send_confirm(r: FileTransferSendConfirmRequest) -> Message {
    let mut msg_out = Message::new();
    let mut action = FileAction::new();
    action.set_send_confirm(r);
    msg_out.set_file_action(action);
    msg_out
}

#[inline]
pub fn new_receive(id: i32, path: String, file_num: i32, list: FileDirectory, total_size: u64, age: u64) -> Message {
    let mut action = FileAction::new();
    action.set_receive(FileTransferReceiveRequest {
        id,
        path,
        files: list.entries,
        file_num,
        total_size,
        piece: list.piece,
        age,
        ..Default::default()
    });
    let mut msg_out = Message::new();
    msg_out.set_file_action(action);
    msg_out
}

#[inline]
pub fn new_send(
    id: i32,
    r#type: JobType,
    path: String,
    file_num: i32,
    include_hidden: bool,
    start_at: String,
) -> Message {
    log::info!("new send: {}, id: {}", path, id);
    let mut action = FileAction::new();
    let t: file_transfer_send_request::FileType = r#type.into();
    action.set_send(FileTransferSendRequest {
        id,
        path,
        include_hidden,
        file_num,
        file_type: t.into(),
        pieces: true,
        ahead: true,
        for_windows: cfg!(windows),
        start_at,
        ..Default::default()
    });
    let mut msg_out = Message::new();
    msg_out.set_file_action(action);
    msg_out
}

#[inline]
pub fn new_done(id: i32, file_num: i32) -> Message {
    let mut resp = FileResponse::new();
    resp.set_done(FileTransferDone {
        id,
        file_num,
        ..Default::default()
    });
    let mut msg_out = Message::new();
    msg_out.set_file_response(resp);
    msg_out
}

pub fn new_start(start: FileTransferStart) -> Message {
    let mut resp = FileResponse::new();
    resp.set_start(start);
    let mut msg_out = Message::new();
    msg_out.set_file_response(resp);
    msg_out
}

#[inline]
pub fn remove_job(id: i32, jobs: &mut Vec<TransferJob>) -> Option<TransferJob> {
    jobs.iter()
        .position(|x| x.id() == id)
        .map(|index| jobs.remove(index))
}

#[inline]
pub fn get_job(id: i32, jobs: &mut [TransferJob]) -> Option<&mut TransferJob> {
    jobs.iter_mut().find(|x| x.id() == id)
}

#[inline]
pub fn get_job_immutable(id: i32, jobs: &[TransferJob]) -> Option<&TransferJob> {
    jobs.iter().find(|x| x.id() == id)
}

/// Why the sender leaves out a file of a folder. A file that has disappeared since it was listed has no reason: the copy is like
/// the folder without it, and nothing has failed. Both sides count these files.
pub fn explain_skipped(error: &crate::anyhow::Error) -> String {
    match error.downcast_ref::<std::io::Error>() {
        Some(gone) if gone.kind() == std::io::ErrorKind::NotFound => String::new(),
        _ => explain(error, Task::Read),
    }
}

pub fn new_list(list: FileDirectory) -> Message {
    let mut response = FileResponse::new();
    response.set_dir(list);
    let mut message = Message::new();
    message.set_file_response(response);
    message
}

/// What a send job does before it looks at its current file.
pub enum Next {
    Message(file_response::Union),
    /// Nothing, until the receiver has answered.
    Answer,
    File,
}

pub const NOT_READ_ON: &str = "the file cannot be read on";

/// Does one step of a job that can go on. It makes a message, unless no job can go on.
pub async fn handle_read_jobs(
    jobs: &mut Vec<TransferJob>,
    stream: &mut crate::Stream,
) -> ResultType<(String, Option<crate::tcp::WriterReceipt>)> {
    // One selected entry owns the step through initialization and terminal retirement.
    let Some(index) = jobs.iter().position(TransferJob::is_read_step_ready) else {
        return Ok((String::new(), None));
    };
    let job = &mut jobs[index];
    if let Some(not_sent) = job.take_not_sent() {
        let receipt = stream.send_with_receipt(&new_file_error(job.id(), not_sent, -1)).await?;
        return Ok((String::new(), Some(receipt)));
    }
    let next = match job.next_list().await {
        Ok(Some(list)) => Ok(Next::Message(file_response::Union::Dir(list))),
        Ok(None) => job.next_ahead().await,
        Err(error) => Err(error),
    };
    let started = match next {
        Ok(Next::Message(response)) => {
            let mut message = Message::new();
            message.set_file_response(FileResponse { union: Some(response), ..Default::default() });
            let receipt = stream.send_with_receipt(&message).await?;
            jobs[index..].rotate_left(1);
            return Ok((String::new(), Some(receipt)));
        }
        Ok(Next::Answer) => return Ok((String::new(), None)),
        Ok(Next::File) => job.init_data_stream(stream).await,
        Err(error) => Err(error),
    };
    match started {
        Ok(Some(receipt)) => {
            jobs[index..].rotate_left(1);
            return Ok((String::new(), Some(receipt)));
        }
        Ok(None) => {}
        Err(err) => {
            let id = job.id();
            let file_num = job.file_num();
            let err = match job.skip_failed_file(&err).await {
                Ok(reason) => {
                    let receipt = stream.send_with_receipt(&new_file_error(id, reason, file_num)).await?;
                    jobs[index..].rotate_left(1);
                    return Ok((String::new(), Some(receipt)));
                }
                Err(err) => err,
            };
            let job_log = serialize_transfer_job(job, false, false, &err);
            jobs.remove(index);
            let receipt = stream
                .send_with_receipt(&new_error(id, err, file_num))
                .await?;
            return Ok((job_log, Some(receipt)));
        }
    }

    let (job_log, message, finished) = match job.read().await {
        Err(err) => {
            let (id, file_num) = (job.id(), job.file_num());
            match job.skip_failed_file(&err).await {
                Ok(reason) => (String::new(), new_file_error(id, reason, file_num), false),
                Err(err) => (serialize_transfer_job(job, false, false, &err),
                    new_error(id, err, file_num), true),
            }
        }
        Ok(Some(block)) => (String::new(), new_block(block), false),
        Ok(None) if job.job_completed() => match job.job_error() {
            Some(err) => (
                serialize_transfer_job(job, false, false, &err),
                new_error(job.id(), err, job.file_num()),
                true,
            ),
            None => (
                serialize_transfer_job(job, true, false, ""),
                new_done(job.id(), job.file_num()),
                true,
            ),
        },
        // It said that it can go on. Without a message it would say so for ever.
        Ok(None) => (
            serialize_transfer_job(job, false, false, NOT_READ_ON),
            new_error(job.id(), NOT_READ_ON, job.file_num()),
            true,
        ),
    };
    if finished && job.keeps_until_answer && job.list_is_sent() {
        // If the connection is lost before the receiver answers, the last files may be missing.
        job.awaits_answer = true;
    } else if finished {
        jobs.remove(index);
    }
    let receipt = stream.send_with_receipt(&message).await?;
    if !finished {
        // One admitted frame is one turn; preserve every other job's relative order.
        jobs[index..].rotate_left(1);
    }
    Ok((job_log, Some(receipt)))
}

/// Remove a tree containing only directories and link leaves without following any link or
/// re-resolving an admitted parent pathname. Regular files make the final directory removal fail.
pub fn remove_empty_directory_tree(path: &Path) -> ResultType<()> {
    #[cfg(unix)]
    unix_remove_directory(path, true)?;
    #[cfg(windows)]
    nt_nofollow::remove_directory(path, true)?;
    #[cfg(not(any(unix, windows)))]
    bail!("secure empty-directory removal is unsupported on this platform");
    Ok(())
}

/// Remove one empty directory using the same retained, no-follow authority as recursive removal.
pub fn remove_directory(path: &Path) -> ResultType<()> {
    #[cfg(unix)]
    unix_remove_directory(path, false)?;
    #[cfg(windows)]
    nt_nofollow::remove_directory(path, false)?;
    #[cfg(not(any(unix, windows)))]
    bail!("secure directory removal is unsupported on this platform");
    Ok(())
}

#[inline]
pub fn remove_file(file: &str) -> ResultType<()> {
    validate_fs_path_argument(file, "file path")?;
    let path = get_path(file);
    #[cfg(unix)]
    unix_remove_file_no_follow(&path)?;
    #[cfg(windows)]
    nt_nofollow::remove_file(&path)?;
    #[cfg(not(any(unix, windows)))]
    bail!("secure file removal is unsupported on this platform");
    Ok(())
}

/// Windows has a list of its drives where other systems have a root folder, and the windows name it "/". What is made below it
/// would land on the drive of the program, mostly C:\, so nothing is. An older viewer still sends there.
pub fn is_below_drive_list(path: &str) -> bool {
    path.starts_with('/') && !path.starts_with("//")
}

fn require_a_drive(path: &str) -> ResultType<()> {
    if cfg!(windows) && is_below_drive_list(path) {
        bail!("open a drive first");
    }
    Ok(())
}

#[inline]
pub fn create_dir(dir: &str) -> ResultType<()> {
    validate_fs_path_argument(dir, "directory path")?;
    require_a_drive(dir)?;
    let path = get_path(dir);
    #[cfg(unix)]
    unix_create_directory(&path)?;
    #[cfg(windows)]
    nt_nofollow::create_directory(&path)?;
    #[cfg(not(any(unix, windows)))]
    bail!("secure directory creation is unsupported on this platform");
    Ok(())
}

#[inline]
pub fn rename_file(path: &str, new_name: &str) -> ResultType<()> {
    validate_fs_path_argument(path, "path")?;
    validate_single_file_name(new_name)?;
    let path = get_path(path);
    #[cfg(unix)]
    unix_rename_entry(&path, new_name)?;
    #[cfg(windows)]
    rename_entry_no_replace(&path, new_name)?;
    #[cfg(not(any(unix, windows)))]
    bail!("secure rename is unsupported on this platform");
    Ok(())
}

#[cfg(windows)]
pub(crate) fn rename_entry_no_replace(path: &Path, new_name: &str) -> ResultType<()> {
    validate_single_file_name(new_name)?;
    nt_nofollow::rename(path, new_name)?;
    Ok(())
}

#[inline]
pub fn transform_windows_path(entries: &mut Vec<FileEntry>) {
    for entry in entries {
        entry.name = entry.name.replace('\\', "/");
    }
}

pub enum DigestCheckResult {
    NeedConfirm(FileTransferDigest),
    NoSuchFile,
    /// This file cannot be saved here. The sender has to skip it.
    Refused,
    /// Another job has its part. Ask again after the next tick, see `TransferJob::waiting_digest`.
    InUse,
}

/// Opens a file to send it, and nothing else that can have its name.
fn open_regular_file(path: PathBuf) -> ResultType<std::fs::File> {
    #[cfg(target_os = "linux")]
    let (source, source_metadata) = {
        use std::os::unix::fs::OpenOptionsExt;

        // Pin and classify without opening a device or FIFO for I/O.
        let source = std::fs::OpenOptions::new().read(true)
            .custom_flags(crate::libc::O_PATH | crate::libc::O_CLOEXEC)
            .open(&path)?;
        let metadata = source.metadata()?;
        if !metadata.is_file() {
            bail!("send source is not a regular file");
        }
        (source, metadata)
    };
    #[cfg(target_os = "linux")]
    let path = {
        use std::os::unix::io::AsRawFd;

        PathBuf::from(format!("/proc/thread-self/fd/{}", source.as_raw_fd()))
    };
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(crate::libc::O_NONBLOCK | crate::libc::O_NOCTTY);
    }
    let file = options.open(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        // The owned file keeps this handle valid throughout the native type query.
        let kind = unsafe { winapi::um::fileapi::GetFileType(file.as_raw_handle() as _) };
        if kind != winapi::um::winbase::FILE_TYPE_DISK {
            bail!("send source is not a verified disk file (native type {kind})");
        }
    }
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        bail!("send source is not a regular file");
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;

        if (metadata.dev(), metadata.ino())
            != (source_metadata.dev(), source_metadata.ino())
        {
            bail!("send source changed during descriptor reopening");
        }
        drop(source);
    }
    Ok(file)
}

/// The content of a small file, or nothing if it is another one than `digest` says.
fn read_announced(path: PathBuf, digest: &FileDigest) -> ResultType<Option<Vec<u8>>> {
    use std::io::Read;
    let file = open_regular_file(path)?;
    let found = file.metadata()?;
    if found.len() != digest.size || seconds_since_epoch(&found) != digest.modified { return Ok(None); }
    let mut content = Vec::with_capacity(digest.size as usize);
    file.take(digest.size + 1).read_to_end(&mut content)?;
    Ok((content.len() as u64 == digest.size).then_some(content))
}

/// The name for a drive on which two names that differ only in their case are one. `stored` is what Windows would get. Of
/// that, this drive needs only what keeps two names apart.
fn told_apart(name: &str, stored: &str) -> Option<String> {
    if name.split('/').count() != stored.split('/').count() { return None; }
    let here: Vec<_> = name.split('/').zip(stored.split('/')).map(|(name, stored)| {
        let is_only_storable = PathStyle::Windows.storable_name(name).map_or(false, |storable| storable == stored);
        if is_only_storable { name } else { stored }
    }).collect();
    Some(here.join("/")).filter(|here| here != name)
}

/// What the receiver says about a file whose turn has not come, and whether there is no file with its name.
fn answer_ahead(target: &Target, digest: &FileDigest, overwrite: Option<bool>, resumes: bool) -> (Answer, bool) {
    // A part that another job has is a fault here: at the turn of the file, that job lets go or keeps it.
    match receive::inspect(target, digest, Some(std::time::Instant::now())) {
        Ok((0, None)) => (Answer::Send, true),
        Ok((0, Some(existing))) => {
            let is_same = existing.is_like(digest);
            let answer = match overwrite {
                _ if is_same && resumes => Answer::Skip,
                // The user hears of a file that has changed here.
                _ if !is_same && target.protects(&existing) => Answer::AtItsTurn,
                Some(true) => Answer::Send,
                Some(false) => Answer::Skip,
                None => Answer::AtItsTurn,
            };
            (answer, false)
        }
        _ => (Answer::AtItsTurn, false),
    }
}

/// Compares the file that the sender announces with what is here. The receiving user decides whether an
/// existing file is replaced.
fn inspect_write_destination(
    is_resume: bool,
    waits_since: Option<std::time::Instant>,
    target: &Target,
    digest: &FileTransferDigest,
) -> std::io::Result<DigestCheckResult> {
    let stated = FileDigest { size: digest.file_size, modified: digest.last_modified };
    let (saved, existing) = match receive::inspect(target, &stated, waits_since) {
        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => return Ok(DigestCheckResult::InUse),
        found => found?,
    };
    let answer = FileTransferDigest { id: digest.id, file_num: digest.file_num, ..Default::default() };
    Ok(match existing {
        _ if is_resume && saved > 0 => DigestCheckResult::NeedConfirm(FileTransferDigest {
            last_modified: digest.last_modified,
            file_size: digest.file_size,
            is_identical: true,
            transferred_size: saved,
            // One that is protected stays, and the new one gets another name.
            exists: existing.map_or(false, |existing| !target.protects(&existing)),
            ..answer
        }),
        Some(existing) if !existing.is_like(&stated) && target.protects(&existing) =>
            return Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, words::CHANGED)),
        Some(existing) => DigestCheckResult::NeedConfirm(FileTransferDigest {
            last_modified: existing.modified,
            file_size: existing.size,
            is_identical: existing.is_like(&stated),
            ..answer
        }),
        None => DigestCheckResult::NoSuchFile,
    })
}

pub fn serialize_transfer_jobs(jobs: &[TransferJob]) -> String {
    let mut v = vec![];
    for job in jobs {
        let value = serde_json::to_value(job).unwrap_or_default();
        v.push(value);
    }
    serde_json::to_string(&v).unwrap_or_default()
}

pub fn serialize_transfer_job(job: &TransferJob, done: bool, cancel: bool, error: &str) -> String {
    let mut value = serde_json::to_value(job).unwrap_or_default();
    value["done"] = json!(done);
    value["cancel"] = json!(cancel);
    value["error"] = json!(error);
    serde_json::to_string(&value).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How many files a piece of a list has.
    pub(super) static PIECE_FILES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(10_000);

    /// Files cannot get names that FAT refuses. A test cannot mount one.
    pub(super) static DRIVE_REFUSES_NAMES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// Under a folder `no case`, a name finds the file that has it with other capitals, as on many network drives.
    #[cfg(target_os = "linux")]
    pub(super) fn found_in_any_case(folder: &std::fs::File, name: &std::ffi::OsStr) -> Option<std::ffi::OsString> {
        use std::os::unix::io::AsRawFd;
        let folder = std::fs::read_link(format!("/proc/self/fd/{}", folder.as_raw_fd())).ok()?;
        if !folder.components().any(|part| part.as_os_str() == "no case") { return None; }
        let wanted = name.to_str()?.to_lowercase();
        std::fs::read_dir(folder).ok()?.map(|entry| entry.unwrap().file_name())
            .find(|found| found.to_string_lossy().to_lowercase() == wanted)
    }

    /// The part of a file that is still arriving.
    fn part_of(path: impl AsRef<Path>) -> Option<PathBuf> {
        let path = path.as_ref();
        let name = format!("{}.", path.file_name().unwrap().to_str().unwrap());
        std::fs::read_dir(path.parent().unwrap()).unwrap().map(|entry| entry.unwrap().path())
            .find(|path| {
                let part = path.file_name().unwrap().to_str().unwrap();
                part.starts_with(&name) && part.ends_with(".rustdesk.part")
            })
    }

    fn fixture_resume_prefix(size: u64, prefix: &[u8]) -> bytes::Bytes {
        use crate::sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        hash.update(b"rustdesk.file-transfer.resume-prefix.v1\0");
        hash.update(size.to_le_bytes());
        hash.update((prefix.len() as u64).to_le_bytes());
        hash.update(prefix);
        hash.finalize().to_vec().into()
    }

    fn fixture_resume_action(offset: u32, prefix_sha256: bytes::Bytes)
        -> file_transfer_send_confirm_request::Union {
        file_transfer_send_confirm_request::Union::Resume(FileTransferResume {
            offset, prefix_sha256, ..Default::default()
        })
    }

    #[test]
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    fn file_metadata_removal_reports_native_parent_sync_failure() {
        use std::os::unix::fs::{symlink, MetadataExt};
        const ENV: &str = "RUSTDESK_REMOVAL_SYNC_CHILD";
        const TEST: &str = "fs::tests::file_metadata_removal_reports_native_parent_sync_failure";
        let Some(mode) = std::env::var_os(ENV) else {
            let mut passed = true;
            for mode in ["healthy", "fault"] {
                let output = std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", TEST, "--nocapture", "--test-threads=1"])
                    .env(ENV, mode).output().unwrap();
                assert!(output.stdout.len() + output.stderr.len() < 32_768);
                let stdout = String::from_utf8_lossy(&output.stdout);
                let lines = stdout.lines().filter_map(|line| {
                    line.find("FILE_METADATA_REMOVE_SYNC=").map(|start| &line[start..])
                }).collect::<Vec<_>>();
                assert_eq!(lines.len(), 15, "each exact child must finish every scenario");
                for line in lines { println!("{line}"); }
                passed &= output.status.success();
            }
            assert!(passed, "removal must report native parent synchronization failure");
            return;
        };
        assert_ne!(unsafe { crate::libc::geteuid() }, 0);
        assert_ne!(unsafe { crate::libc::getegid() }, 0);
        assert!(mode == "healthy" || mode == "fault");
        let fault = mode == "fault";
        let root = TestTempDir::new("removal-sync-native-error");
        std::fs::create_dir_all(&root.path).unwrap();
        let sentinel = root.join("sentinel");
        std::fs::write(&sentinel, b"unchanged data").unwrap();
        let identity = |path: &Path| {
            let m = std::fs::symlink_metadata(path).unwrap();
            (m.dev(), m.ino(), m.mode(), m.nlink())
        };
        let sentinel_before = identity(&sentinel);
        let probe = std::fs::File::open(&root.path).unwrap();
        probe.sync_all().unwrap();
        if fault {
            let statement = |code, k| crate::libc::sock_filter { code: code as u16, jt: 0, jf: 0, k };
            let jump = |code, k, jt, jf| crate::libc::sock_filter { code: code as u16, jt, jf, k };
            let load = crate::libc::BPF_LD | crate::libc::BPF_W | crate::libc::BPF_ABS;
            let equal = crate::libc::BPF_JMP | crate::libc::BPF_JEQ | crate::libc::BPF_K;
            let bits = crate::libc::BPF_JMP | crate::libc::BPF_JSET | crate::libc::BPF_K;
            let ret = crate::libc::BPF_RET | crate::libc::BPF_K;
            let mut filter = [
                statement(load, 4),
                jump(equal, 0xc000003e, 1, 0),
                statement(ret, crate::libc::SECCOMP_RET_KILL_PROCESS),
                statement(load, 0),
                jump(bits, 0x40000000, 0, 1),
                statement(ret, crate::libc::SECCOMP_RET_KILL_PROCESS),
                jump(equal, crate::libc::SYS_fsync as u32, 0, 1),
                statement(ret, crate::libc::SECCOMP_RET_ERRNO | crate::libc::EIO as u32),
                statement(ret, crate::libc::SECCOMP_RET_ALLOW),
            ];
            let program = crate::libc::sock_fprog { len: filter.len() as u16, filter: filter.as_mut_ptr() };
            assert_eq!(unsafe { crate::libc::prctl(crate::libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) }, 0);
            assert_eq!(unsafe {
                crate::libc::syscall(crate::libc::SYS_seccomp, crate::libc::SECCOMP_SET_MODE_FILTER,
                    crate::libc::SECCOMP_FILTER_FLAG_TSYNC, &program)
            }, 0, "install child filter: {}", std::io::Error::last_os_error());
        }
        let probe_result = probe.sync_all();
        let probe_errno = probe_result.as_ref().err().and_then(std::io::Error::raw_os_error).unwrap_or(0);
        assert_eq!(probe_result.is_ok(), !fault);
        assert_eq!(probe_errno, if fault { crate::libc::EIO } else { 0 });
        println!("FILE_METADATA_REMOVE_SYNC=probe mode={} filter={fault} errno={probe_errno}", mode.to_str().unwrap());
        drop(probe);
        let fds = || std::fs::read_dir("/proc/self/fd").unwrap().count();
        let before_fds = fds();
        let mut passed = true;
        for round in 0..2 {
            for kind in ["file", "link", "directory", "tree_root", "tree_child", "tree_link"] {
                let base = root.join(&format!("{kind}-{round}"));
                std::fs::create_dir(&base).unwrap();
                let source = base.join("source");
                let nested = kind == "tree_child" || kind == "tree_link";
                let first = if nested { source.join("child") } else { source.clone() };
                match kind {
                    "file" => std::fs::write(&source, b"removed data").unwrap(),
                    "link" => symlink(&sentinel, &source).unwrap(),
                    "tree_child" => std::fs::create_dir_all(&first).unwrap(),
                    "tree_link" => {
                        std::fs::create_dir(&source).unwrap();
                        symlink(&sentinel, &first).unwrap();
                    }
                    _ => std::fs::create_dir(&source).unwrap(),
                }
                let result = match kind {
                    "file" | "link" => remove_file(source.to_str().unwrap()),
                    "directory" => remove_directory(&source),
                    _ => remove_empty_directory_tree(&source),
                };
                let uncertain = result.as_ref().err().map(|error| {
                    error.to_string().contains("parent-directory durability is uncertain")
                }).unwrap_or(false);
                let first_removed = std::fs::symlink_metadata(&first).err()
                    .map(|error| error.kind() == std::io::ErrorKind::NotFound).unwrap_or(false);
                let root_retained = source.is_dir();
                let preserved = identity(&sentinel) == sentinel_before
                    && std::fs::read(&sentinel).unwrap() == b"unchanged data";
                let correct = result.is_ok() == !fault && uncertain == fault && first_removed
                    && root_retained == (fault && nested) && preserved;
                println!("FILE_METADATA_REMOVE_SYNC=observed mode={} round={round} kind={kind} success={} uncertain={uncertain} first_removed={first_removed} root_retained={root_retained} sentinel_preserved={preserved} correct={correct}", mode.to_str().unwrap(), result.is_ok());
                passed &= correct;
            }
        }
        let missing = remove_file(root.join("missing").to_str().unwrap()).is_err();
        let linked_root = root.join("linked-root");
        symlink(&sentinel, &linked_root).unwrap();
        let link_refused = remove_empty_directory_tree(&linked_root).is_err()
            && std::fs::read_link(&linked_root).unwrap() == sentinel;
        let nonempty = root.join("nonempty");
        std::fs::create_dir(&nonempty).unwrap();
        std::fs::write(nonempty.join("file"), b"retained file").unwrap();
        let nonempty_refused = remove_empty_directory_tree(&nonempty).is_err()
            && std::fs::read(nonempty.join("file")).unwrap() == b"retained file";
        let controls = missing && link_refused && nonempty_refused;
        let after_fds = fds();
        println!("FILE_METADATA_REMOVE_SYNC=controls mode={} missing={missing} root_link={link_refused} nonempty={nonempty_refused}", mode.to_str().unwrap());
        println!("FILE_METADATA_REMOVE_SYNC=handles mode={} before={before_fds} after={after_fds}", mode.to_str().unwrap());
        assert_eq!(before_fds, after_fds);
        assert!(passed && controls);
    }

    #[test]
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    fn file_metadata_create_stops_after_native_parent_sync_failure() {
        use std::os::unix::fs::MetadataExt;
        const ENV: &str = "RUSTDESK_CREATE_SYNC_CHILD";
        const TEST: &str = "fs::tests::file_metadata_create_stops_after_native_parent_sync_failure";
        let Some(mode) = std::env::var_os(ENV) else {
            for mode in ["healthy", "fault"] {
                let output = std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", TEST, "--nocapture", "--test-threads=1"])
                    .env(ENV, mode).output().unwrap();
                assert!(output.stdout.len() + output.stderr.len() < 32_768);
                assert!(output.status.success(), "native sync child {mode}: {}\n{}",
                    String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
                let stdout = String::from_utf8_lossy(&output.stdout);
                let lines = stdout.lines().filter_map(|line| {
                    line.find("FILE_METADATA_CREATE_SYNC=").map(|start| &line[start..])
                }).collect::<Vec<_>>();
                assert_eq!(lines.len(), 19);
                for line in lines { println!("{line}"); }
            }
            return;
        };
        assert_ne!(unsafe { crate::libc::geteuid() }, 0);
        assert_ne!(unsafe { crate::libc::getegid() }, 0);
        assert!(mode == "healthy" || mode == "fault");
        let fault = mode == "fault";
        let root = TestTempDir::new("create-sync-native-error");
        std::fs::create_dir_all(root.join("known")).unwrap();
        let sentinel = root.join("sentinel");
        std::fs::write(&sentinel, b"unchanged data").unwrap();
        let identity = |path: &Path| {
            let m = std::fs::symlink_metadata(path).unwrap();
            (m.dev(), m.ino(), m.mode(), m.nlink())
        };
        let sentinel_before = identity(&sentinel);
        let known_before = identity(&root.join("known"));
        let probe = std::fs::File::open(&root.path).unwrap();
        probe.sync_all().unwrap();
        if fault {
            // This filter exists only in the exact disposable child. It injects EIO at the
            // native fsync syscall; neither the product helper nor its result is substituted.
            let statement = |code, k| crate::libc::sock_filter { code: code as u16, jt: 0, jf: 0, k };
            let jump = |code, k, jt, jf| crate::libc::sock_filter { code: code as u16, jt, jf, k };
            let load = crate::libc::BPF_LD | crate::libc::BPF_W | crate::libc::BPF_ABS;
            let equal = crate::libc::BPF_JMP | crate::libc::BPF_JEQ | crate::libc::BPF_K;
            let bits = crate::libc::BPF_JMP | crate::libc::BPF_JSET | crate::libc::BPF_K;
            let ret = crate::libc::BPF_RET | crate::libc::BPF_K;
            let mut filter = [
                statement(load, 4), // seccomp_data.arch
                jump(equal, 0xc000003e, 1, 0), // AUDIT_ARCH_X86_64
                statement(ret, crate::libc::SECCOMP_RET_KILL_PROCESS),
                statement(load, 0), // seccomp_data.nr
                jump(bits, 0x40000000, 0, 1), // reject x32
                statement(ret, crate::libc::SECCOMP_RET_KILL_PROCESS),
                jump(equal, crate::libc::SYS_fsync as u32, 0, 1),
                statement(ret, crate::libc::SECCOMP_RET_ERRNO | crate::libc::EIO as u32),
                statement(ret, crate::libc::SECCOMP_RET_ALLOW),
            ];
            let program = crate::libc::sock_fprog { len: filter.len() as u16, filter: filter.as_mut_ptr() };
            assert_eq!(unsafe { crate::libc::prctl(crate::libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) }, 0);
            assert_eq!(unsafe {
                crate::libc::syscall(crate::libc::SYS_seccomp, crate::libc::SECCOMP_SET_MODE_FILTER,
                    crate::libc::SECCOMP_FILTER_FLAG_TSYNC, &program)
            }, 0, "install child filter: {}", std::io::Error::last_os_error());
        }
        let probe_result = probe.sync_all();
        let probe_errno = probe_result.as_ref().err().and_then(std::io::Error::raw_os_error).unwrap_or(0);
        assert_eq!(probe_errno, if fault { crate::libc::EIO } else { 0 });
        assert_eq!(probe_result.is_ok(), !fault);
        println!("FILE_METADATA_CREATE_SYNC=probe mode={} filter={fault} errno={probe_errno}", mode.to_str().unwrap());
        drop(probe);
        let fds = || std::fs::read_dir("/proc/self/fd").unwrap().count();
        let before_fds = fds();
        create_dir(root.join("known").to_str().unwrap()).unwrap();
        assert_eq!(identity(&root.join("known")), known_before);
        println!("FILE_METADATA_CREATE_SYNC=existing mode={} unchanged=true", mode.to_str().unwrap());
        for round in 0..8 {
            for kind in ["leaf", "deep"] {
                let prefix = root.join(&format!("{kind}-{round}"));
                let target = if kind == "deep" { prefix.join("child/deeper") } else { prefix.clone() };
                let result = create_dir(target.to_str().unwrap());
                let errno = result.as_ref().err().and_then(|e| e.downcast_ref::<std::io::Error>())
                    .and_then(std::io::Error::raw_os_error).unwrap_or(0);
                assert_eq!(errno, if fault { crate::libc::EIO } else { 0 });
                assert_eq!(result.is_ok(), !fault);
                assert!(prefix.is_dir(), "successful mkdir remains visible after its sync failure");
                let descended = prefix.join("child").exists();
                assert_eq!(descended, kind == "deep" && !fault);
                if !fault { assert!(target.is_dir()); }
                assert_eq!(identity(&sentinel), sentinel_before);
                assert_eq!(std::fs::read(&sentinel).unwrap(), b"unchanged data");
                println!("FILE_METADATA_CREATE_SYNC=observed mode={} round={round} kind={kind} errno={errno} prefix_visible=true descended={descended} success={} sentinel_preserved=true", mode.to_str().unwrap(), result.is_ok());
            }
        }
        let after_fds = fds();
        println!("FILE_METADATA_CREATE_SYNC=handles mode={} before={before_fds} after={after_fds}", mode.to_str().unwrap());
        assert_eq!(before_fds, after_fds);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn file_metadata_create_traverses_search_only_ancestors() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        const ENV: &str = "RUSTDESK_CREATE_SEARCH_CHILD";
        const TEST: &str = "fs::tests::file_metadata_create_traverses_search_only_ancestors";
        let Some(mode) = std::env::var_os(ENV) else {
            let mut passed = true;
            for mode in ["absolute", "relative"] {
                let output = std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", TEST, "--nocapture", "--test-threads=1"])
                    .env(ENV, mode).output().unwrap();
                assert!(output.stdout.len() + output.stderr.len() < 32_768);
                let stdout = String::from_utf8_lossy(&output.stdout);
                let lines = stdout.lines().filter_map(|line| {
                    line.find("FILE_METADATA_CREATE=").map(|start| &line[start..])
                }).collect::<Vec<_>>();
                assert_eq!(lines.len(), 17, "each exact child must finish every native scenario");
                for line in lines { println!("{line}"); }
                passed &= output.status.success();
            }
            assert!(passed, "directory creation must traverse searchable existing ancestors");
            return;
        };
        assert_ne!(unsafe { crate::libc::geteuid() }, 0);
        assert!(mode == "absolute" || mode == "relative");
        let original_cwd = std::env::current_dir().unwrap();
        let root = TestTempDir::new("create-search-ancestor");
        let ancestor = root.join("ancestor");
        let parent = ancestor.join("parent");
        std::fs::create_dir_all(&parent).unwrap();
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o700)).unwrap();
        let parent_before = std::fs::metadata(&parent).unwrap();
        std::fs::set_permissions(&ancestor, std::fs::Permissions::from_mode(0o111)).unwrap();
        if mode == "relative" { std::env::set_current_dir(&ancestor).unwrap(); }
        let fds = || std::fs::read_dir("/proc/self/fd").unwrap().count();
        let before_fds = fds();
        let mut passed = true;
        for round in 0..8 {
            for kind in ["chain", "existing"] {
                let suffix = if kind == "chain" { format!("new-{round}/child/deeper") } else { String::new() };
                let target = parent.join(&suffix);
                let probe = if kind == "chain" { parent.join(format!("native-{round}/child/deeper")) } else { parent.clone() };
                std::fs::create_dir_all(&probe).unwrap();
                let probe_mode = std::fs::metadata(&probe).unwrap().mode();
                let selected = if mode == "relative" { PathBuf::from("parent").join(&suffix) } else { target.clone() };
                let first = create_dir(selected.to_str().unwrap());
                let first_identity = std::fs::metadata(&target).map(|m| (m.dev(), m.ino(), m.mode())).ok();
                let repeat = create_dir(selected.to_str().unwrap());
                let after = std::fs::metadata(&target).map(|m| (m.dev(), m.ino(), m.mode())).ok();
                let parent_after = std::fs::metadata(&parent).unwrap();
                let correct = first.is_ok() && repeat.is_ok() && target.is_dir()
                    && first_identity == after && after.map(|m| m.2) == Some(probe_mode)
                    && (parent_before.dev(), parent_before.ino(), parent_before.mode())
                        == (parent_after.dev(), parent_after.ino(), parent_after.mode())
                    && std::fs::metadata(&ancestor).unwrap().mode() & 0o777 == 0o111;
                println!("FILE_METADATA_CREATE=observed mode={} round={round} kind={kind} native_allowed=true first={} repeat={} correct={correct}", mode.to_str().unwrap(), first.is_ok(), repeat.is_ok());
                passed &= correct;
            }
        }
        let after_fds = fds();
        println!("FILE_METADATA_CREATE=handles mode={} before={before_fds} after={after_fds}", mode.to_str().unwrap());
        std::env::set_current_dir(original_cwd).unwrap();
        std::fs::set_permissions(&ancestor, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(before_fds, after_fds);
        assert!(passed);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn file_metadata_create_refuses_without_permission() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        assert_ne!(unsafe { crate::libc::geteuid() }, 0);
        let root = TestTempDir::new("create-parent-authority");
        let parent = root.join("parent");
        std::fs::create_dir_all(&parent).unwrap();
        let before = std::fs::metadata(&parent).unwrap();
        let fds = || std::fs::read_dir("/proc/self/fd").unwrap().count();
        let before_fds = fds();
        for (kind, mode) in [("no-write", 0o500), ("no-search", 0o600)] {
            std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(mode)).unwrap();
            let mut refused = true;
            for _ in 0..8 { refused &= create_dir(parent.join("new/child").to_str().unwrap()).is_err(); }
            let mode_preserved = std::fs::metadata(&parent).unwrap().mode() & 0o777 == mode;
            std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o700)).unwrap();
            let preserved = !parent.join("new").exists() && mode_preserved
                && std::fs::metadata(&parent).unwrap().ino() == before.ino();
            println!("FILE_METADATA_CREATE=control kind={kind} attempts=8 refused={refused} preserved={preserved}");
            assert!(refused && preserved);
        }
        let file = parent.join("file");
        std::fs::write(&file, b"retained bytes").unwrap();
        assert!(create_dir(file.join("child").to_str().unwrap()).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"retained bytes");
        println!("FILE_METADATA_CREATE=control kind=file refused=true preserved=true");
        create_dir(parent.join("new/child").to_str().unwrap()).unwrap();
        let directory = open_folder(&parent.join("new/child"), Path::new(""), true).unwrap();
        directory.sync_all().unwrap();
        drop(directory);
        let after_fds = fds();
        println!("FILE_METADATA_CREATE=control kind=retry-sync success=true before={before_fds} after={after_fds}");
        assert_eq!(before_fds, after_fds);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn file_metadata_mutations_traverse_search_only_ancestors() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        const CHILD_ENV: &str = "RUSTDESK_SEARCH_PARENT_CHILD";
        const TEST: &str = "fs::tests::file_metadata_mutations_traverse_search_only_ancestors";
        let Some(mode) = std::env::var_os(CHILD_ENV) else {
            let mut passed = true;
            for mode in ["absolute", "relative"] {
                let output = std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", TEST, "--nocapture", "--test-threads=1"])
                    .env(CHILD_ENV, mode)
                    .output().unwrap();
                assert!(output.stdout.len() + output.stderr.len() < 32_768);
                for line in String::from_utf8_lossy(&output.stdout).lines()
                    .filter(|line| line.starts_with("FILE_METADATA_SEARCH=")) {
                    println!("{line}");
                }
                passed &= output.status.success();
            }
            assert!(passed, "search-only ancestry must preserve permitted native operations");
            return;
        };
        assert_ne!(unsafe { crate::libc::geteuid() }, 0);
        assert!(mode == "absolute" || mode == "relative");
        let original_cwd = std::env::current_dir().unwrap();
        let root = TestTempDir::new("mutation-search-ancestor");
        let ancestor = root.join("ancestor");
        let parent = ancestor.join("parent");
        std::fs::create_dir_all(&parent).unwrap();
        std::fs::set_permissions(&ancestor, std::fs::Permissions::from_mode(0o111)).unwrap();
        if mode == "relative" { std::env::set_current_dir(&ancestor).unwrap(); }
        let fds = || std::fs::read_dir("/proc/self/fd").unwrap().count();
        let before_fds = fds();
        let mut passed = true;
        for round in 0..8 {
            for operation in ["remove", "rename", "directory", "tree"] {
                let base = parent.join(format!("{round}-{operation}"));
                std::fs::create_dir(&base).unwrap();
                let source = base.join("source");
                let probe = base.join("native");
                if operation == "remove" || operation == "rename" {
                    std::fs::write(&source, b"source bytes").unwrap();
                    std::fs::write(&probe, b"native bytes").unwrap();
                } else {
                    std::fs::create_dir(&source).unwrap();
                    std::fs::create_dir(&probe).unwrap();
                    if operation == "tree" { std::fs::create_dir_all(source.join("child/deeper")).unwrap(); }
                }
                match operation {
                    "remove" => std::fs::remove_file(&probe).unwrap(),
                    "rename" => std::fs::rename(&probe, base.join("native-target")).unwrap(),
                    _ => std::fs::remove_dir(&probe).unwrap(),
                }
                let identity = std::fs::metadata(&source).unwrap();
                let selected = if mode == "relative" {
                    PathBuf::from("parent").join(base.file_name().unwrap()).join("source")
                } else { source.clone() };
                let result = match operation {
                    "remove" => remove_file(selected.to_str().unwrap()),
                    "rename" => rename_file(selected.to_str().unwrap(), "target"),
                    "directory" => remove_directory(&selected),
                    _ => remove_empty_directory_tree(&selected),
                };
                let correct = result.is_ok() && !source.exists() && if operation == "rename" {
                    let target = base.join("target");
                    std::fs::metadata(&target).map(|m| (m.dev(), m.ino()))
                        .ok() == Some((identity.dev(), identity.ino()))
                        && std::fs::read(&target).unwrap() == b"source bytes"
                } else { !base.join("target").exists() };
                println!("FILE_METADATA_SEARCH=observed mode={} round={round} operation={operation} native_allowed=true success={} correct={correct}", mode.to_str().unwrap(), result.is_ok());
                passed &= correct;
            }
        }
        let after_fds = fds();
        println!("FILE_METADATA_SEARCH=handles mode={} before={before_fds} after={after_fds}", mode.to_str().unwrap());
        std::env::set_current_dir(original_cwd).unwrap();
        std::fs::set_permissions(&ancestor, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(before_fds, after_fds);
        assert!(passed);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn file_metadata_parent_walk_keeps_search_and_sync_authority() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        use std::os::unix::io::AsRawFd;
        assert_ne!(unsafe { crate::libc::geteuid() }, 0);
        let root = TestTempDir::new("mutation-parent-authority");
        let parent = root.join("ancestor/parent");
        std::fs::create_dir_all(&parent).unwrap();
        let ancestor = root.join("ancestor");
        let source = parent.join("source");
        std::fs::write(&source, b"retained data").unwrap();
        let identity = |path: &Path| std::fs::metadata(path).map(|m| (m.dev(), m.ino(), m.mode())).ok();
        let before = identity(&source);
        for (kind, changed, permissions) in [("no-search", &ancestor, 0o400), ("no-write", &parent, 0o500)] {
            std::fs::set_permissions(changed, std::fs::Permissions::from_mode(permissions)).unwrap();
            let refused = rename_file(source.to_str().unwrap(), "target").is_err();
            std::fs::set_permissions(changed, std::fs::Permissions::from_mode(0o700)).unwrap();
            let preserved = identity(&source) == before && !parent.join("target").exists()
                && std::fs::read(&source).unwrap() == b"retained data";
            println!("FILE_METADATA_SEARCH=control kind={kind} refused={refused} preserved={preserved}");
            assert!(refused && preserved);
        }
        let directory = open_folder(&parent, Path::new(""), false).unwrap();
        let flags = unsafe { crate::libc::fcntl(directory.as_raw_fd(), crate::libc::F_GETFL) };
        assert!(flags >= 0 && flags & crate::libc::O_PATH == 0);
        assert_ne!(unsafe { crate::libc::fcntl(directory.as_raw_fd(), crate::libc::F_GETFD) } & crate::libc::FD_CLOEXEC, 0);
        directory.sync_all().unwrap();
        drop(directory);
        // A directory that cannot be read cannot be synchronized, but it can be changed.
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o300)).unwrap();
        let renamed = rename_file(source.to_str().unwrap(), "target");
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o700)).unwrap();
        renamed.unwrap();
        assert_eq!(identity(&parent.join("target")), before);
        create_dir(parent.join("created/nested").to_str().unwrap()).unwrap();
        assert!(parent.join("created/nested").is_dir());
        println!("FILE_METADATA_SEARCH=control kind=final-sync-and-create path_only=false sync=true retry=true create=true");
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn file_metadata_mutations_refuse_file_directory_suffixes() {
        use std::os::unix::fs::{symlink, MetadataExt};
        let root = TestTempDir::new("mutation-file-suffixes");
        std::fs::create_dir_all(&root.path).unwrap();
        let mut all_refused = true;
        for operation in ["remove", "rename", "rename_same"] {
            for kind in ["file", "symlink"] {
                for (index, suffix) in ["/", "//", "/.", "/./"].iter().enumerate() {
                    let base = root.join(&format!("{operation}-{kind}-{index}"));
                    std::fs::create_dir(&base).unwrap();
                    let source = base.join("source");
                    let outside = base.join("outside");
                    std::fs::write(&outside, b"outside data").unwrap();
                    if kind == "file" { std::fs::write(&source, b"source data").unwrap(); }
                    else { symlink(&outside, &source).unwrap(); }
                    let selected = format!("{}{suffix}", source.to_str().unwrap());
                    let target_name = if operation == "rename_same" { "source" } else { "target" };
                    let identity = |path: &Path| std::fs::symlink_metadata(path).map(|m| (m.dev(), m.ino(), m.mode(), m.nlink())).ok();
                    let source_before = identity(&source);
                    let outside_before = identity(&outside);
                    let names = || {
                        let mut names = std::fs::read_dir(&base).unwrap().map(|e| e.unwrap().file_name()).collect::<Vec<_>>();
                        names.sort(); names
                    };
                    let before_names = names();
                    let native_refused = if operation == "remove" { std::fs::remove_file(&selected).is_err() }
                        else { std::fs::rename(&selected, base.join(target_name)).is_err() };
                    assert!(native_refused && identity(&source) == source_before && names() == before_names);
                    let refused = if operation == "remove" { remove_file(&selected).is_err() }
                        else { rename_file(&selected, target_name).is_err() };
                    let preserved = identity(&source) == source_before && identity(&outside) == outside_before
                        && names() == before_names && std::fs::read(&outside).unwrap() == b"outside data"
                        && if kind == "file" { std::fs::read(&source).map(|b| b == b"source data").unwrap_or(false) }
                            else { std::fs::read_link(&source).ok().as_ref() == Some(&outside) };
                    println!("FILE_METADATA_PATH=observed kind=file operation={operation} source={kind} suffix={index} native_refused={native_refused} refused={refused} preserved={preserved}");
                    all_refused &= refused && preserved;
                }
            }
        }
        assert!(all_refused);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn file_metadata_directory_mutations_refuse_terminal_dot() {
        use std::os::unix::fs::MetadataExt;
        let root = TestTempDir::new("mutation-directory-dot");
        std::fs::create_dir_all(&root.path).unwrap();
        let mut all_refused = true;
        for operation in ["remove", "tree", "rename"] {
            for (index, suffix) in ["/.", "/./"].iter().enumerate() {
                let base = root.join(&format!("{operation}-{index}"));
                let source = base.join("source");
                std::fs::create_dir_all(&source).unwrap();
                let selected = PathBuf::from(format!("{}{suffix}", source.to_str().unwrap()));
                let native_refused = if operation == "rename" { std::fs::rename(&selected, base.join("target")).is_err() }
                    else { std::fs::remove_dir(&selected).is_err() };
                assert!(native_refused && source.is_dir());
                if operation == "tree" { std::fs::create_dir_all(source.join("child/deeper")).unwrap(); }
                let identity = |path: &Path| std::fs::symlink_metadata(path).map(|m| (m.dev(), m.ino(), m.mode())).ok();
                let before = identity(&source);
                let child_before = identity(&source.join("child/deeper"));
                let result = match operation {
                    "remove" => remove_directory(&selected),
                    "tree" => remove_empty_directory_tree(&selected),
                    _ => rename_file(selected.to_str().unwrap(), "target"),
                };
                let preserved = identity(&source) == before && identity(&source.join("child/deeper")) == child_before
                    && std::fs::read_dir(&base).unwrap().map(|e| e.unwrap().file_name()).collect::<Vec<_>>() == vec![source.file_name().unwrap()];
                println!("FILE_METADATA_PATH=observed kind=directory operation={operation} suffix={index} native_refused={native_refused} refused={} preserved={preserved}", result.is_err());
                all_refused &= result.is_err() && preserved;
            }
        }
        assert!(all_refused);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn file_metadata_mutation_suffix_controls_and_handles() {
        use std::os::unix::fs::{symlink, MetadataExt};
        let root = TestTempDir::new("mutation-suffix-controls");
        std::fs::create_dir_all(&root.path).unwrap();
        let fds = || std::fs::read_dir("/proc/self/fd").unwrap().count();
        let before_fds = fds();
        for round in 0..16 {
            let base = root.join(&round.to_string());
            std::fs::create_dir(&base).unwrap();
            for (index, suffix) in ["/", "//"].iter().enumerate() {
                let source = base.join(format!("source-é-{index}"));
                std::fs::create_dir_all(source.join("child/deeper")).unwrap();
                let before = std::fs::metadata(&source).unwrap();
                let name = format!("target-é-{index}");
                let target = base.join(&name);
                rename_file(&format!("{}{suffix}", source.to_str().unwrap()), &name).unwrap();
                assert!(!source.exists() && target.join("child/deeper").is_dir());
                let after = std::fs::metadata(&target).unwrap();
                assert_eq!((before.dev(), before.ino(), before.mode()), (after.dev(), after.ino(), after.mode()));
                rename_file(&format!("{}{suffix}", target.to_str().unwrap()), &name).unwrap();
                remove_empty_directory_tree(&PathBuf::from(format!("{}{suffix}", target.to_str().unwrap()))).unwrap();
                assert!(!target.exists());
                let empty = base.join(format!("empty-{index}"));
                std::fs::create_dir(&empty).unwrap();
                remove_directory(&PathBuf::from(format!("{}{suffix}", empty.to_str().unwrap()))).unwrap();
                assert!(!empty.exists());
            }
            let source = base.join("file");
            let target = base.join("renamed");
            std::fs::write(&source, b"preserved data").unwrap();
            rename_file(source.to_str().unwrap(), "renamed").unwrap();
            assert_eq!(std::fs::read(&target).unwrap(), b"preserved data");
            remove_file(target.to_str().unwrap()).unwrap();
            let outside = base.join("outside");
            std::fs::write(&outside, b"outside data").unwrap();
            symlink(&outside, &source).unwrap();
            rename_file(source.to_str().unwrap(), "renamed").unwrap();
            remove_file(target.to_str().unwrap()).unwrap();
            assert_eq!(std::fs::read(&outside).unwrap(), b"outside data");
        }
        let after_fds = fds();
        println!("FILE_METADATA_PATH=observed kind=controls rounds=16 directory_suffixes=2 plain_file_and_link=true fds_before={before_fds} fds_after={after_fds}");
        assert_eq!(before_fds, after_fds);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn file_metadata_rename_existing_targets_are_preserved() {
        use std::os::unix::fs::{symlink, MetadataExt};
        let root = TestTempDir::new("rename-existing-targets");
        std::fs::create_dir_all(&root.path).unwrap();
        let mut all_preserved = true;
        for kind in ["file", "directory", "nonempty_directory", "symlink", "dangling", "hardlink", "source_symlink"] {
            let base = root.join(kind);
            std::fs::create_dir(&base).unwrap();
            let source = base.join("source");
            let target = base.join("target");
            let outside = base.join("outside");
            std::fs::write(&outside, b"outside").unwrap();
            if kind == "directory" || kind == "nonempty_directory" {
                std::fs::create_dir(&source).unwrap();
                std::fs::write(source.join("child"), b"source-child").unwrap();
                std::fs::create_dir(&target).unwrap();
                if kind == "nonempty_directory" { std::fs::write(target.join("child"), b"target-child").unwrap(); }
            } else {
                if kind == "source_symlink" { symlink(&outside, &source).unwrap(); }
                else { std::fs::write(&source, b"source").unwrap(); }
                match kind {
                    "symlink" => symlink(&outside, &target).unwrap(),
                    "dangling" => symlink(base.join("missing"), &target).unwrap(),
                    "hardlink" => std::fs::hard_link(&source, &target).unwrap(),
                    _ => std::fs::write(&target, b"target").unwrap(),
                }
            }
            let identity = |path: &Path| std::fs::symlink_metadata(path).map(|m| (m.dev(), m.ino(), m.mode(), m.nlink())).ok();
            let before_source = identity(&source);
            let before_target = identity(&target);
            let result = rename_file(&get_string(&source), "target");
            let refused = result.as_ref().err().and_then(|e| e.downcast_ref::<std::io::Error>())
                .map(|e| e.kind() == std::io::ErrorKind::AlreadyExists).unwrap_or(false);
            let preserved = identity(&source) == before_source && identity(&target) == before_target
                && std::fs::read(&outside).unwrap() == b"outside"
                && match kind {
                    "directory" => std::fs::read(source.join("child")).map(|v| v == b"source-child").unwrap_or(false)
                        && std::fs::read_dir(&target).map(|mut v| v.next().is_none()).unwrap_or(false),
                    "nonempty_directory" => std::fs::read(source.join("child")).map(|v| v == b"source-child").unwrap_or(false)
                        && std::fs::read(target.join("child")).map(|v| v == b"target-child").unwrap_or(false),
                    "symlink" => std::fs::read_link(&target).ok().as_ref() == Some(&outside),
                    "dangling" => std::fs::read_link(&target).ok().as_ref() == Some(&base.join("missing")),
                    "hardlink" => std::fs::read(&source).map(|v| v == b"source").unwrap_or(false)
                        && std::fs::read(&target).map(|v| v == b"source").unwrap_or(false),
                    "source_symlink" => std::fs::read_link(&source).ok().as_ref() == Some(&outside)
                        && std::fs::read(&target).map(|v| v == b"target").unwrap_or(false),
                    _ => std::fs::read(&source).map(|v| v == b"source").unwrap_or(false)
                        && std::fs::read(&target).map(|v| v == b"target").unwrap_or(false),
                };
            println!("FILE_METADATA_RENAME=observed kind={kind} refused={refused} preserved={preserved}");
            all_preserved &= refused && preserved;
        }
        assert!(all_preserved);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn file_metadata_rename_late_collision_is_atomic() {
        use std::{cell::Cell, os::unix::{fs::{symlink, MetadataExt}, io::AsRawFd}};
        let root = TestTempDir::new("rename-late-targets");
        std::fs::create_dir_all(&root.path).unwrap();
        let mut all_preserved = true;
        for kind in ["file", "directory", "symlink", "hardlink"] {
            let base = root.join(kind);
            std::fs::create_dir(&base).unwrap();
            let source = base.join("source");
            let target = base.join("target");
            if kind == "directory" { std::fs::create_dir(&source).unwrap(); }
            else { std::fs::write(&source, b"source").unwrap(); }
            let parent = open_folder(&base, Path::new(""), false).unwrap();
            let source_name = cstring_file_name(&source).unwrap();
            let target_name = cstring_file_name(&target).unwrap();
            let admitted = unix_fstatat_no_follow(parent.as_raw_fd(), &source_name).unwrap();
            let identity = |path: &Path| std::fs::symlink_metadata(path).map(|m| (m.dev(), m.ino(), m.mode())).ok();
            let original = identity(&source);
            assert!(std::fs::symlink_metadata(&target).is_err());
            let created = Cell::new(None);
            let entered = Cell::new(false);
            let result = unix_rename_admitted_entry_with(&parent, &source_name, &target_name, &admitted, || {
                entered.set(true);
                match kind {
                    "directory" => std::fs::create_dir(&target)?,
                    "symlink" => symlink(base.join("absent"), &target)?,
                    "hardlink" => std::fs::hard_link(&source, &target)?,
                    _ => std::fs::write(&target, b"late-target")?,
                }
                created.set(identity(&target));
                unix_rename_no_replace(&parent, &source_name, &target_name)
            });
            let refused = result.as_ref().err().and_then(|e| e.raw_os_error()) == Some(crate::libc::EEXIST);
            let preserved = entered.get() && created.get().is_some() && identity(&source) == original
                && identity(&target) == created.get();
            println!("FILE_METADATA_RENAME=observed kind=late_{kind} entered={} refused={refused} preserved={preserved}", entered.get());
            all_preserved &= refused && preserved;
        }
        assert!(all_preserved);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn file_metadata_rename_rechecks_source_after_retired_hardlink() {
        use std::os::unix::{fs::MetadataExt, io::AsRawFd};

        let root = TestTempDir::new("rename-source-finality");
        std::fs::create_dir_all(&root.path).unwrap();
        let identity = |path: &Path| std::fs::symlink_metadata(path)
            .map(|m| (m.dev(), m.ino(), m.mode())).ok();
        let fds = || std::fs::read_dir("/proc/self/fd").unwrap().count();
        let before_fds = fds();
        let mut passed = true;
        for round in 0..2 {
            for linked in [false, true] {
                for replaced in [false, true] {
                    let base = root.join(&format!("{round}-{linked}-{replaced}"));
                    std::fs::create_dir(&base).unwrap();
                    let source = base.join("source");
                    let target = base.join("target");
                    std::fs::write(&source, b"admitted source").unwrap();
                    if linked { std::fs::hard_link(&source, &target).unwrap(); }
                    let original = identity(&source);
                    let parent = open_folder(&base, Path::new(""), false).unwrap();
                    let source_name = cstring_file_name(&source).unwrap();
                    let target_name = cstring_file_name(&target).unwrap();
                    let admitted = unix_fstatat_no_follow(parent.as_raw_fd(), &source_name).unwrap();
                    let mut replacement = None;
                    let mut renamed = false;
                    let result = unix_rename_admitted_entry_with(
                        &parent, &source_name, &target_name, &admitted, || {
                            if linked { std::fs::remove_file(&target)?; }
                            unix_rename_no_replace(&parent, &source_name, &target_name)?;
                            renamed = true;
                            if replaced {
                                std::fs::write(&source, b"replacement entry")?;
                                replacement = identity(&source);
                            }
                            Ok(())
                        },
                    );
                    let outcome = if replaced {
                        result.as_ref().err().map(|error| {
                            error.kind() == std::io::ErrorKind::PermissionDenied
                                && error.to_string().contains("source name was replaced before finality")
                        }).unwrap_or(false)
                    } else { result.is_ok() };
                    let preserved = renamed && original.is_some() && identity(&target) == original
                        && std::fs::read(&target).unwrap() == b"admitted source"
                        && if replaced {
                            replacement.is_some() && identity(&source) == replacement
                                && std::fs::read(&source).unwrap() == b"replacement entry"
                        } else { identity(&source).is_none() };
                    println!("FILE_METADATA_RENAME_FINALITY=observed round={round} initial_hardlink={linked} source_replaced={replaced} renamed={renamed} reported_correctly={outcome} preserved={preserved}");
                    passed &= outcome && preserved;
                }
            }
        }
        let after_fds = fds();
        println!("FILE_METADATA_RENAME_FINALITY=handles before={before_fds} after={after_fds}");
        assert_eq!(before_fds, after_fds);
        assert!(passed, "a retired destination hard link cannot waive source-name finality");
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn file_metadata_rename_vacant_names_and_noops_preserve_entries() {
        use std::os::unix::fs::{symlink, MetadataExt};
        let root = TestTempDir::new("rename-vacant-controls");
        std::fs::create_dir_all(&root.path).unwrap();
        let fds = || std::fs::read_dir("/proc/self/fd").unwrap().count();
        let before_fds = fds();
        for kind in ["file", "directory", "symlink"] {
            let base = root.join(kind);
            std::fs::create_dir(&base).unwrap();
            let source = base.join("source");
            let target = base.join("RENAMED-É");
            let outside = base.join("outside");
            std::fs::write(&outside, b"outside").unwrap();
            match kind {
                "directory" => std::fs::create_dir(&source).unwrap(),
                "symlink" => symlink(&outside, &source).unwrap(),
                _ => std::fs::write(&source, b"source").unwrap(),
            }
            let before = std::fs::symlink_metadata(&source).unwrap();
            for _ in 0..16 {
                rename_file(&get_string(&source), "source").unwrap();
                rename_file(&get_string(&source), "RENAMED-É").unwrap();
                let after = std::fs::symlink_metadata(&target).unwrap();
                assert_eq!((before.dev(), before.ino(), before.mode()), (after.dev(), after.ino(), after.mode()));
                assert!(std::fs::symlink_metadata(&source).is_err());
                rename_file(&get_string(&target), "source").unwrap();
                assert_eq!(std::fs::read(&outside).unwrap(), b"outside");
            }
            assert_eq!(std::fs::read_dir(&base).unwrap().count(), 2);
            println!("FILE_METADATA_RENAME=observed kind=control_{kind} cycles=16 identity_preserved=true");
        }
        let after_fds = fds();
        println!("FILE_METADATA_RENAME=observed kind=handles before={before_fds} after={after_fds}");
        assert_eq!(before_fds, after_fds);
    }
    use crate::compress::try_decompress;
    use crate::protobuf::Message as _;

    #[tokio::test]
    async fn file_metadata_resume_content_covers_multiple_blocks_and_compression() {
        use std::io::{Seek, SeekFrom, Write};
        for compressed in [false, true] {
            for mutation in ["none", "already-saved", "remaining"] {
                let root = TestTempDir::new("rustdesk_resume_complete_content");
                std::fs::create_dir_all(&root.path).unwrap();
                let source = root.join(if compressed { "source.bin" } else { "source.zip" });
                let original = vec![0x5a; 2 * FILE_TRANSFER_BLOCK_SIZE + 11];
                std::fs::write(&source, &original).unwrap();
                let mut sender = TransferJob::new_read(492, JobType::Generic, String::new(),
                    source.clone(), 0, false, false, true).unwrap();
                let request = sender.confirm_with_offset(0, 3).await.unwrap();
                assert_eq!(request.resume().prefix_sha256.as_ref(),
                    fixture_resume_prefix(original.len() as u64, &original[..3]).as_ref());
                let mut delivered = original[..3].to_vec();
                let first = sender.read().await.unwrap().unwrap();
                assert_eq!(first.compressed, compressed);
                delivered.extend_from_slice(&file_block::decode(&first.data, first.compressed).unwrap());
                assert_eq!(delivered, original[..3 + FILE_TRANSFER_BLOCK_SIZE]);
                if mutation != "none" {
                    let mut writer = std::fs::OpenOptions::new().write(true).open(&source).unwrap();
                    writer.write_all(b"new").unwrap();
                    if mutation == "remaining" {
                        writer.seek(SeekFrom::End(-1)).unwrap();
                        writer.write_all(b"!").unwrap();
                    }
                    writer.sync_all().unwrap();
                }
                let mut rejected = false;
                for _ in 0..5 {
                    let before = (sender.file_num(), sender.finished_size(), sender.transferred());
                    match sender.read().await {
                        Ok(Some(block)) => delivered.extend_from_slice(
                            &file_block::decode(&block.data, block.compressed).unwrap()),
                        Ok(None) => break,
                        Err(error) => {
                            assert_eq!(mutation, "remaining");
                            assert!(error.to_string().contains("content changed after confirmation"));
                            assert_eq!((sender.file_num(), sender.finished_size(), sender.transferred()), before);
                            assert!(sender.data_stream.is_none());
                            assert!(sender.read().await.unwrap_err().to_string().contains("already failed"));
                            assert!(sender.init_data_stream_for_cm().await.unwrap_err()
                                .to_string().contains("already failed"));
                            rejected = true;
                            break;
                        }
                    }
                }
                assert_eq!(rejected, mutation == "remaining");
                if !rejected {
                    assert_eq!(delivered, original);
                    assert_eq!(sender.file_num(), 1);
                    assert!(sender.send_resume_content.is_none());
                    assert!(sender.job_completed());
                }
                sender.retire_current_file_state().unwrap();
                assert!(sender.send_resume_content.is_none());
                drop(sender);
                println!("FILE_METADATA_RESUME_COMMITMENT=pass compressed={compressed} mutation={mutation} rejected={rejected} handles=retired");
            }
        }
    }

    #[tokio::test]
    async fn file_metadata_next_digest_refusal_preserves_the_current_claim() {
        for prefix in [2, 4] {
            let tmp = TestTempDir::new("rustdesk_next_digest_refusal");
            std::fs::create_dir_all(&tmp.path).unwrap();
            let mut receiver = TransferJob::new_write(
                84, JobType::Generic, String::new(), tmp.path.clone(), 0, false, false, true,
            ).with_files(vec![
                FileEntry { name: "first.zip".into(), size: 4, ..Default::default() },
                FileEntry { name: "next.zip".into(), size: 3, ..Default::default() },
                FileEntry { name: "last.zip".into(), size: 1, ..Default::default() },
            ]).unwrap();
            receiver.inspect_receive_digest(&FileTransferDigest {
                id: 84, file_num: 0, file_size: 4, last_modified: 17,
                ..Default::default()
            }, false).await.unwrap();
            receiver.confirm_with_offset(0, 0).await.unwrap();
            receiver.write(FileTransferBlock {
                id: 84, file_num: 0, data: b"abcd"[..prefix].to_vec().into(),
                ..Default::default()
            }).await.unwrap();
            let mut cases = vec![("wrong-job", 85, 1, 3), ("negative", 84, -1, 3),
                ("past-list", 84, 3, 1), ("skipped-index", 84, 2, 1)];
            if prefix == 2 { cases.push(("short-predecessor", 84, 1, 3)); }
            for (case, id, file_num, file_size) in cases {
                let result = receiver.inspect_receive_digest(&FileTransferDigest {
                    id, file_num, file_size, last_modified: 23, ..Default::default()
                }, false).await;
                let preserved = receiver.file_num() == 0 && receiver.file_confirmed()
                    && receiver.digest == FileDigest { size: 4, modified: 17 }
                    && receiver.receive_file_offset == prefix as u64
                    && receiver.finished_size() == prefix as u64
                    && receiver.transferred() == prefix as u64
                    && receiver.data_stream.is_some() && receiver.incoming.is_some()
                    && std::fs::read(part_of(&tmp.join("first.zip")).unwrap()).unwrap() == b"abcd"[..prefix]
                    && !tmp.join("first.zip").exists() && !tmp.join("next.zip").exists()
                    && part_of(&tmp.join("next.zip")).is_none();
                println!("RECEIVE_NEXT_DIGEST_REFUSAL=observed prefix={prefix} case={case} refused={} preserved={preserved}", result.is_err());
                assert!(result.is_err() && preserved);
            }
            receiver.retire_current_file_state().unwrap();
            assert_eq!(std::fs::read_dir(&tmp.path).unwrap().count(), 0);
        }
    }

    #[test]
    fn file_job_id_allocator_never_reuses_or_wraps() {
        // Normalize the historical integer API and the fallible API so the same native
        // regression can observe a reissued positive ID on the earlier implementation.
        trait AllocationOutcome {
            fn positive_id(self) -> Option<i32>;
        }
        impl AllocationOutcome for i32 {
            fn positive_id(self) -> Option<i32> {
                (self > 0).then_some(self)
            }
        }
        impl<E> AllocationOutcome for std::result::Result<i32, E> {
            fn positive_id(self) -> Option<i32> {
                self.ok().filter(|id| *id > 0)
            }
        }

        fn concurrent_ids(start: i32) -> Vec<i32> {
            use std::sync::{Arc, Barrier};

            NEXT_JOB_ID.store(start, Ordering::SeqCst);
            let barrier = Arc::new(Barrier::new(9));
            let mut threads = Vec::new();
            for _ in 0..8 {
                let barrier = Arc::clone(&barrier);
                threads.push(std::thread::spawn(move || {
                    barrier.wait();
                    (0..32)
                        .filter_map(|_| get_next_job_id().positive_id())
                        .collect::<Vec<_>>()
                }));
            }
            barrier.wait();
            let mut ids = Vec::new();
            for thread in threads {
                ids.extend(thread.join().expect("join the exact allocator caller"));
            }
            ids.sort_unstable();
            ids
        }

        if let Some(scenario) = std::env::var_os("RUSTDESK_JOB_ID_TEST_SCENARIO") {
            match scenario.to_str().expect("allocator scenario is UTF-8") {
                "ordinary" => assert_eq!(concurrent_ids(1), (1..=256).collect::<Vec<_>>()),
                "last-id" => {
                    NEXT_JOB_ID.store(i32::MAX, Ordering::SeqCst);
                    assert_eq!(get_next_job_id().positive_id(), Some(i32::MAX));
                    for _ in 0..64 {
                        assert_eq!(get_next_job_id().positive_id(), None);
                    }
                }
                "late-exhaustion" => {
                    // The wrapping counter reaches this state after earlier refusals.
                    NEXT_JOB_ID.store(-2, Ordering::SeqCst);
                    for _ in 0..64 {
                        assert_eq!(
                            get_next_job_id().positive_id(),
                            None,
                            "an exhausted process must never grant another file-job identity"
                        );
                    }
                }
                "concurrent-exhaustion" => {
                    assert_eq!(
                        concurrent_ids(i32::MAX - 31),
                        (i32::MAX - 31..=i32::MAX).collect::<Vec<_>>()
                    );
                    for _ in 0..64 {
                        assert_eq!(get_next_job_id().positive_id(), None);
                    }
                }
                other => panic!("unknown allocator scenario: {}", other),
            }
            return;
        }

        // Each child owns its actual process-global counter. Exhausting it must not
        // poison the parent or make unrelated library tests depend on execution order.
        for scenario in ["ordinary", "last-id", "late-exhaustion", "concurrent-exhaustion"] {
            let output = std::process::Command::new(
                std::env::current_exe().expect("locate the source-bound library test artifact"),
            )
            .args([
                "--exact",
                "fs::tests::file_job_id_allocator_never_reuses_or_wraps",
                "--color",
                "never",
                "--test-threads=1",
            ])
            .env("RUSTDESK_JOB_ID_TEST_SCENARIO", scenario)
            .output()
            .expect("run and join the exact allocator fixture child");
            assert!(
                output.status.success(),
                "allocator scenario {} failed: {}\n{}",
                scenario,
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }

    #[test]
    fn file_transfer_type_refuses_reserved_and_unknown_wire_values() {
        for value in [0, 1, 2, 42, 255, -1, i32::MIN, i32::MAX] {
            let mut action = FileAction::new();
            action.set_send(FileTransferSendRequest {
                id: 7,
                path: "unopened/source".to_owned(),
                file_type: crate::protobuf::EnumOrUnknown::from_i32(value),
                ..Default::default()
            });
            let mut message = Message::new();
            message.set_file_action(action);
            let encoded = message.write_to_bytes().expect("encode the actual request");
            let decoded = Message::parse_from_bytes(&encoded).expect("decode the actual request");
            let Some(message::Union::FileAction(action)) = decoded.union else {
                panic!("the file action must survive serialization");
            };
            let Some(file_action::Union::Send(request)) = action.union else {
                panic!("the send request must survive serialization");
            };
            assert_eq!(request.file_type.value(), value);
            if value == 0 {
                assert_eq!(
                    JobType::try_from(request.file_type.value()).expect("admit ordinary transfer"),
                    JobType::Generic
                );
            } else {
                assert_eq!(request.file_type.enum_value(), Err(value));
                assert!(JobType::try_from(request.file_type.value()).is_err());
            }
        }

        let request = FileTransferSendRequest::parse_from_bytes(&[])
            .expect("decode an omitted proto3 default field");
        assert_eq!(
            JobType::try_from(request.file_type.value()).expect("admit default ordinary transfer"),
            JobType::Generic
        );
    }

    #[tokio::test]
    async fn r_s11fg_read_step_returns_the_exact_file_frame_receipt() {
        let tmp = TestTempDir::new("rustdesk_file_receipt");
        std::fs::create_dir_all(&tmp.path).expect("create source directory");
        let first = tmp.join("first.zip");
        let second = tmp.join("second.zip");
        std::fs::write(&first, vec![0x7a; 4_096]).expect("write first uncompressed source");
        std::fs::write(&second, vec![0x6b; 4_096]).expect("write second uncompressed source");
        let (sender_side, receiver_side) = tokio::io::duplex(64);
        let local_addr = std::net::SocketAddr::from(([127, 0, 0, 1], 0));
        let mut sender_tcp = crate::tcp::FramedStream::from(sender_side, local_addr);
        let mut receiver_tcp = crate::tcp::FramedStream::from(receiver_side, local_addr);
        sender_tcp.set_max_packet_length(8 * 1024);
        receiver_tcp.set_max_packet_length(8 * 1024);
        sender_tcp.set_session_keys(crate::cpace::DirectionalKeys {
            send: [0x51; 32],
            recv: [0x62; 32],
        });
        receiver_tcp.set_session_keys(crate::cpace::DirectionalKeys {
            send: [0x62; 32],
            recv: [0x51; 32],
        });
        let mut sender = crate::Stream::Tcp(sender_tcp);
        let mut receiver = crate::Stream::Tcp(receiver_tcp);
        let mut jobs = vec![
            TransferJob::new_read(
                41,
                JobType::Generic,
                "remote.bin".to_owned(),
                first,
                0,
                false,
                false,
                false,
            )
            .expect("the first filesystem transfer job must be valid"),
            TransferJob::new_read(
                42,
                JobType::Generic,
                "later.bin".to_owned(),
                second,
                0,
                false,
                false,
                false,
            )
            .expect("the second filesystem transfer job must be valid"),
        ];

        let (_log, receipt) = handle_read_jobs(&mut jobs, &mut sender)
            .await
            .expect("one read step must admit its file frame");
        let mut receipt = receipt.expect("the data-producing step must return exact ownership");
        assert!(
            tokio::time::timeout(Duration::from_millis(20), &mut receipt)
                .await
                .is_err(),
            "the receipt must not complete while its exact file frame is back-pressured"
        );

        let encoded = receiver
            .next()
            .await
            .expect("the exact file frame must arrive")
            .expect("the exact file frame must authenticate");
        let message =
            Message::parse_from_bytes(encoded.as_ref()).expect("the exact file frame must decode");
        assert!(matches!(
            message.union,
            Some(message::Union::FileResponse(response))
                if matches!(
                    &response.union,
                    Some(file_response::Union::Block(block)) if block.id == 41
                        && block.file_num == 0 && !block.compressed
                        && block.data.as_ref() == vec![0x7a; 4_096].as_slice()
                )
        ));
        let waiting = jobs.iter().find(|job| job.id() == 42).expect("retain the unselected job");
        assert_eq!(waiting.transferred, 0);
        assert!(waiting.data_stream.is_none());
        receipt
            .await
            .expect("the writer must retain exact completion ownership")
            .expect("the exact file frame write must succeed");
    }

    async fn keyed_read_job_tcp_pair(sender_limit: usize) -> (crate::Stream, crate::Stream) {
        let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("bind an isolated guest-loopback listener");
        let address = listener.local_addr().expect("read listener address");
        assert!(address.ip().is_loopback());
        let (sender_side, (receiver_side, _)) = tokio::time::timeout(
            Duration::from_secs(5),
            async {
                tokio::try_join!(tokio::net::TcpStream::connect(address), listener.accept())
            },
        )
        .await
        .expect("loopback connection deadline")
        .expect("connect both native socket endpoints");
        drop(listener);
        let mut sender = crate::tcp::FramedStream::from(sender_side, address);
        let mut receiver = crate::tcp::FramedStream::from(receiver_side, address);
        sender.set_max_packet_length(sender_limit);
        receiver.set_max_packet_length(8 * 1024);
        sender.set_session_keys(crate::cpace::DirectionalKeys {
            send: [0x51; 32],
            recv: [0x62; 32],
        });
        receiver.set_session_keys(crate::cpace::DirectionalKeys {
            send: [0x62; 32],
            recv: [0x51; 32],
        });
        (crate::Stream::Tcp(sender), crate::Stream::Tcp(receiver))
    }

    async fn optional_read_job_tcp_step(
        jobs: &mut Vec<TransferJob>,
        sender: &mut crate::Stream,
        receiver: &mut crate::Stream,
    ) -> (String, Option<FileResponse>) {
        let (log, receipt) = tokio::time::timeout(
            Duration::from_secs(5),
            handle_read_jobs(jobs, sender),
        )
        .await
        .expect("read-step deadline")
        .expect("admit the production read-step result");
        let Some(receipt) = receipt else {
            assert!(log.is_empty(), "idle step must not complete a job");
            return (log, None);
        };
        let encoded = tokio::time::timeout(Duration::from_secs(5), receiver.next())
            .await
            .expect("peer frame deadline")
            .expect("one peer frame")
            .expect("authenticate the peer frame");
        let message = Message::parse_from_bytes(encoded.as_ref()).expect("decode peer message");
        tokio::time::timeout(Duration::from_secs(5), receipt)
            .await
            .expect("writer receipt deadline")
            .expect("owned writer completion")
            .expect("flush the exact frame");
        let Some(message::Union::FileResponse(response)) = message.union else {
            panic!("read step did not produce a file response");
        };
        (log, Some(response))
    }

    async fn read_job_tcp_step(
        jobs: &mut Vec<TransferJob>,
        sender: &mut crate::Stream,
        receiver: &mut crate::Stream,
    ) -> (String, FileResponse) {
        let (log, response) = optional_read_job_tcp_step(jobs, sender, receiver).await;
        (log, response.expect("one exact file response"))
    }

    async fn join_read_job_tcp_pair(sender: &mut crate::Stream, receiver: &mut crate::Stream) {
        for stream in [sender, receiver] {
            let result = crate::tcp::join_test_writer(
                stream.as_framed_tcp_mut().expect("keyed TCP stream"), true,
            ).await.expect("owned TCP writer");
            assert!(result.is_ok() || result.as_ref().is_err_and(|error| error.is_cancelled()));
        }
    }

    /// The loops of both computers do one step after the other while a job can go on, so a step that does nothing would
    /// never end.
    #[tokio::test]
    async fn a_read_job_that_does_not_go_on_ends_with_an_error() {
        let tmp = TestTempDir::new("rustdesk_read_no_step");
        std::fs::create_dir_all(&tmp.path).unwrap();
        std::fs::write(tmp.join("source.zip"), b"content").unwrap();
        let mut job = TransferJob::new_read(41, JobType::Generic, String::new(), tmp.join("source.zip"), 0, false, false, true)
            .unwrap();
        // Nothing in the program leads to this: there is no file any more, and it is confirmed.
        job.file_num = 1;
        job.file_confirmed = true;
        assert!(job.is_read_step_ready());
        let mut jobs = vec![job];
        let (mut sender, mut receiver) = keyed_read_job_tcp_pair(8 * 1024).await;
        let (log, response) = read_job_tcp_step(&mut jobs, &mut sender, &mut receiver).await;
        assert!(matches!(response.union, Some(file_response::Union::Error(error))
            if (error.id, error.error.as_str(), error.transfer_continues) == (41, NOT_READ_ON, false)));
        assert!(log.contains(NOT_READ_ON) && jobs.is_empty());
        join_read_job_tcp_pair(&mut sender, &mut receiver).await;
    }

    #[tokio::test]
    async fn read_step_confirmation_resumes_and_disabled_flags_do_not_pause() {
        for overwrite in [true, false] {
            let tmp = TestTempDir::new("rustdesk_read_confirmation_controls");
            std::fs::create_dir_all(&tmp.path).expect("create source directory");
            let source = tmp.join("source.zip");
            let content = b"confirmed";
            std::fs::write(&source, content).expect("create source");
            let mut jobs = vec![TransferJob::new_read(
                701, JobType::Generic, "control".to_owned(), source.clone(),
                0, false, false, overwrite,
            ).expect("admit source")];
            let (mut sender, mut receiver) = keyed_read_job_tcp_pair(8 * 1024).await;
            if overwrite {
                let (_, digest) = read_job_tcp_step(&mut jobs, &mut sender, &mut receiver).await;
                assert!(matches!(digest.union, Some(file_response::Union::Digest(digest))
                    if digest.id == 701 && digest.file_num == 0
                        && digest.file_size == content.len() as u64));
                assert!(jobs[0].file_is_waiting && !jobs[0].file_confirmed);
                let (_, response) = optional_read_job_tcp_step(
                    &mut jobs, &mut sender, &mut receiver,
                ).await;
                assert!(response.is_none(), "unconfirmed job must wait");
                jobs[0].confirm_with_offset(0, 0).await.expect("confirm exact source");
                assert!(jobs[0].file_is_waiting && jobs[0].file_confirmed);
            } else {
                assert!(!jobs[0].open_data_stream().await.expect("open source"));
                jobs[0].set_file_is_waiting(true);
                assert!(jobs[0].file_is_waiting && !jobs[0].file_confirmed);
            }
            // A real pause takes precedence even over a confirmed or overwrite-disabled file.
            jobs[0].is_last_job = true;
            let (_, response) = optional_read_job_tcp_step(
                &mut jobs, &mut sender, &mut receiver,
            ).await;
            assert!(response.is_none(), "paused job must not publish");
            assert!(tokio::time::timeout(Duration::from_millis(20), receiver.next()).await.is_err());
            jobs[0].is_last_job = false;
            let (_, response) = read_job_tcp_step(&mut jobs, &mut sender, &mut receiver).await;
            assert!(matches!(response.union, Some(file_response::Union::Block(block))
                if block.id == 701 && block.file_num == 0 && !block.compressed
                    && block.data.as_ref() == content));
            let (_, eof) = read_job_tcp_step(&mut jobs, &mut sender, &mut receiver).await;
            assert!(matches!(eof.union, Some(file_response::Union::Block(block))
                if block.id == 701 && block.file_num == 0 && block.data.is_empty()));
            let (_, done) = read_job_tcp_step(&mut jobs, &mut sender, &mut receiver).await;
            assert!(matches!(done.union, Some(file_response::Union::Done(done))
                if done.id == 701 && done.file_num == 1));
            assert!(jobs.is_empty());
            assert_eq!(std::fs::read(&source).expect("read source"), content);
            join_read_job_tcp_pair(&mut sender, &mut receiver).await;
            println!("READ_CONFIRMATION_READY=control overwrite={} pause=preserved bytes=exact eof=exact done=exact writers_joined=true", overwrite);
        }
        println!("READ_CONFIRMATION_READY=pass confirmation_controls=2");
    }

    #[tokio::test]
    async fn read_step_waiting_confirmation_does_not_block_other_jobs() {
        let mut results = Vec::new();
        for waiting_count in [1, 2] {
            let tmp = TestTempDir::new("rustdesk_read_confirmation_queue");
            std::fs::create_dir_all(&tmp.path).expect("create source directory");
            let (mut sender, mut receiver) = keyed_read_job_tcp_pair(8 * 1024).await;
            let mut jobs = Vec::new();
            let mut waiting_sources = Vec::new();
            for index in 0..waiting_count {
                let source = tmp.join(&format!("waiting-{index}.zip"));
                std::fs::write(&source, b"waiting").expect("create waiting source");
                let id = 710 + index;
                let mut one_job = vec![TransferJob::new_read(
                    id, JobType::Generic, id.to_string(), source.clone(),
                    0, false, false, true,
                ).expect("admit waiting source")];
                let (_, digest) = read_job_tcp_step(&mut one_job, &mut sender, &mut receiver).await;
                assert!(matches!(digest.union, Some(file_response::Union::Digest(digest))
                    if digest.id == id && digest.file_num == 0 && digest.file_size == 7));
                jobs.push(one_job.remove(0));
                waiting_sources.push(source);
            }
            let source = tmp.join("runnable.zip");
            let content = b"runnable";
            std::fs::write(&source, content).expect("create runnable source");
            jobs.push(TransferJob::new_read(
                900, JobType::Generic, "runnable".to_owned(), source.clone(),
                0, false, false, false,
            ).expect("admit runnable source"));

            let (_, response) = optional_read_job_tcp_step(
                &mut jobs, &mut sender, &mut receiver,
            ).await;
            let selected_runnable = matches!(response.and_then(|response| response.union),
                Some(file_response::Union::Block(block))
                    if block.id == 900 && block.file_num == 0 && !block.compressed
                        && block.data.as_ref() == content);
            let mut completed = false;
            if selected_runnable {
                let (_, eof) = read_job_tcp_step(&mut jobs, &mut sender, &mut receiver).await;
                assert!(matches!(eof.union, Some(file_response::Union::Block(block))
                    if block.id == 900 && block.file_num == 0 && block.data.is_empty()));
                let (_, done) = read_job_tcp_step(&mut jobs, &mut sender, &mut receiver).await;
                completed = matches!(done.union, Some(file_response::Union::Done(done))
                    if done.id == 900 && done.file_num == 1)
                    && jobs.len() == waiting_count as usize;
                let (_, response) = optional_read_job_tcp_step(
                    &mut jobs, &mut sender, &mut receiver,
                ).await;
                assert!(response.is_none(), "all remaining jobs are waiting");
            }
            let waiters_unchanged = jobs.iter().take(waiting_count as usize)
                .enumerate().all(|(index, job)| {
                    job.id == 710 + index as i32 && job.file_num == 0
                        && job.file_is_waiting && !job.file_confirmed && !job.is_last_job
                        && job.data_stream.is_some() && job.send_file_offset == 0
                        && job.finished_size == 0 && job.transferred == 0
                });
            for waiting_source in waiting_sources {
                assert_eq!(std::fs::read(waiting_source).expect("read waiting source"), b"waiting");
            }
            assert_eq!(std::fs::read(&source).expect("read runnable source"), content);
            assert!(tokio::time::timeout(Duration::from_millis(20), receiver.next()).await.is_err());
            drop(jobs);
            join_read_job_tcp_pair(&mut sender, &mut receiver).await;
            println!("READ_CONFIRMATION_READY=observed waiters={} selected_runnable={} waiters_unchanged={} completed={} writers_joined=true",
                waiting_count, selected_runnable, waiters_unchanged, completed);
            results.push(selected_runnable && waiters_unchanged && completed);
        }
        assert!(results.iter().all(|passed| *passed),
            "waiting overwrite confirmation must not starve another owned job");
        println!("READ_CONFIRMATION_READY=pass waiting_cases=2");
    }

    fn observe_read_turn(
        response: FileResponse,
        received: &mut [Vec<u8>],
        phases: &mut [u8],
    ) -> (usize, &'static str) {
        match response.union.expect("one file response") {
            file_response::Union::Block(block) => {
                let index = usize::try_from(block.id - 1000).expect("known job id");
                assert_eq!(block.file_num, 0);
                assert_eq!(phases[index], 0, "no data after EOF or Done");
                let bytes = file_block::decode(&block.data, block.compressed)
                    .expect("decode the real sender block");
                if bytes.is_empty() {
                    phases[index] = 1;
                    (index, "eof")
                } else {
                    received[index].extend_from_slice(&bytes);
                    (index, "data")
                }
            }
            file_response::Union::Done(done) => {
                let index = usize::try_from(done.id - 1000).expect("known job id");
                assert_eq!(done.file_num, 1);
                assert_eq!(phases[index], 1, "one EOF precedes one Done");
                phases[index] = 2;
                (index, "done")
            }
            _ => panic!("unexpected file response"),
        }
    }

    #[tokio::test]
    async fn read_step_round_robin_preserves_transfer_lifetimes() {
        let mut results = Vec::new();
        for scenario in [2, 3, MAX_ACTIVE_FILE_TRANSFER_READ_JOBS_PER_CONN, 0] {
            let mixed = scenario == 0;
            let count = if mixed { 5 } else { scenario };
            let tmp = TestTempDir::new("rustdesk_read_turns");
            std::fs::create_dir_all(&tmp.path).expect("create source directory");
            let mut jobs = Vec::new();
            let mut contents = Vec::new();
            for index in 0..count {
                let size = if mixed && index != 2 { index + 6 }
                    else { 2 * FILE_TRANSFER_BLOCK_SIZE + 17 };
                // Different bytes for every job and block expose duplication or misrouting.
                let content: Vec<u8> = (0..size)
                    .map(|offset| (index * 3 + offset / FILE_TRANSFER_BLOCK_SIZE) as u8)
                    .collect();
                let source = tmp.join(&format!("source-{index}.txt"));
                std::fs::write(&source, &content).expect("create source");
                jobs.push(TransferJob::new_read(
                    1000 + index as i32, JobType::Generic, index.to_string(), source,
                    0, false, false, mixed && index == 1,
                ).expect("admit source"));
                contents.push(content);
            }
            let (mut sender, mut receiver) = keyed_read_job_tcp_pair(8 * 1024).await;
            let mut pending = None;
            if mixed {
                pending = jobs.pop();
                jobs[0].is_last_job = true;
                let (_, response) = read_job_tcp_step(
                    &mut jobs, &mut sender, &mut receiver,
                ).await;
                assert!(matches!(response.union,
                    Some(file_response::Union::Digest(digest))
                        if digest.id == 1001 && digest.file_size == 7));
            }
            let mut received = vec![Vec::new(); count];
            let mut phases = vec![0; count];
            let mut timeline = Vec::new();
            let mut bounded_progress = true;
            let turns = if mixed { 17 } else { 5 * count };
            for turn in 0..turns {
                if mixed && turn == 4 {
                    let paused = jobs.iter_mut().find(|job| job.id() == 1000)
                        .expect("retain paused job");
                    assert!(paused.is_last_job && paused.data_stream.is_none());
                    assert_eq!((paused.finished_size(), paused.transferred()), (0, 0));
                    paused.is_last_job = false;
                    let waiting = jobs.iter_mut().find(|job| job.id() == 1001)
                        .expect("retain waiting job");
                    assert!(waiting.file_is_waiting() && !waiting.file_confirmed());
                    assert!(waiting.data_stream.is_some());
                    assert_eq!((waiting.finished_size(), waiting.transferred()), (0, 0));
                    waiting.confirm_with_offset(0, 0).await.expect("confirm waiting job");
                    jobs.push(pending.take().expect("admit one new job"));
                }
                let (_, response) = read_job_tcp_step(
                    &mut jobs, &mut sender, &mut receiver,
                ).await;
                timeline.push(observe_read_turn(response, &mut received, &mut phases));
                if !mixed && turn + 1 == count {
                    bounded_progress = jobs.len() == count && jobs.iter().all(|job|
                        job.finished_size() == FILE_TRANSFER_BLOCK_SIZE as u64
                            && job.send_file_offset == FILE_TRANSFER_BLOCK_SIZE as u64);
                }
            }
            assert!(jobs.is_empty(), "every exact job retires");
            assert!(pending.is_none());
            assert_eq!(received, contents, "all peer bytes are exact and ordered");
            assert!(phases.iter().all(|phase| *phase == 2));
            for (index, content) in contents.iter().enumerate() {
                assert_eq!(std::fs::read(tmp.join(&format!("source-{index}.txt")))
                    .expect("read unchanged source"), *content);
            }
            assert!(tokio::time::timeout(Duration::from_millis(20), receiver.next())
                .await.is_err(), "no duplicate frame after completion");
            join_read_job_tcp_pair(&mut sender, &mut receiver).await;
            let fair = if mixed {
                timeline[..4] == [(2, "data"), (3, "data"), (2, "data"), (3, "eof")]
                    && timeline[4..9] ==
                        [(0, "data"), (1, "data"), (2, "data"), (3, "done"), (4, "data")]
            } else {
                bounded_progress && timeline[..count].iter().enumerate()
                    .all(|(index, event)| *event == (index, "data"))
            };
            println!("READ_ROUND_ROBIN_CASE=observed jobs={count} mixed={mixed} fair={fair} first_turns={:?} bytes=exact eof=once done=once writers=joined",
                &timeline[..count.min(9)]);
            results.push(fair);
        }
        assert!(results.iter().all(|fair| *fair),
            "every ready transfer must receive a bounded turn before an earlier transfer repeats");
        println!("READ_ROUND_ROBIN=pass cases=4 max_jobs=32 pause=preserved confirmation=preserved new_job=admitted bytes=exact eof=once done=once writers=joined");
    }

    #[tokio::test]
    async fn read_step_compressor_refusal_reports_error_and_preserves_other_job() {
        use std::future::Future;

        let tmp = TestTempDir::new("rustdesk_read_compression_refusal");
        std::fs::create_dir_all(&tmp.path).expect("create source directory");
        let failed_source = tmp.join("failed.bin");
        let survivor_source = tmp.join("survivor.bin");
        let content = vec![0x69; 4_096];
        std::fs::write(&failed_source, &content).expect("create refused source");
        std::fs::write(&survivor_source, &content).expect("create surviving source");
        let mut jobs = Vec::new();
        for (id, path) in [(211, failed_source.clone()), (212, survivor_source.clone())] {
            jobs.push(TransferJob::new_read(
                id, JobType::Generic, id.to_string(), path,
                0, false, false, false,
            ).expect("admit real-file read job"));
        }
        jobs[1].is_last_job = true;
        let (mut sender, mut receiver) = keyed_read_job_tcp_pair(8 * 1024).await;
        let (log, response) = {
            let mut step = Box::pin(read_job_tcp_step(&mut jobs, &mut sender, &mut receiver));
            std::future::poll_fn(|cx| {
                crate::compress::with_busy_compressor_for_test(|| step.as_mut().poll(cx))
            }).await
        };
        assert!(matches!(
            response.union,
            Some(file_response::Union::Error(error))
                if error.id == 211 && error.file_num == 0 && !error.error.is_empty()
        ), "compression failure must publish an error, not a successful empty block");
        let log: serde_json::Value = serde_json::from_str(&log).expect("decode error log");
        assert_eq!(log["done"], false);
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].id(), 212);
        assert!(jobs[0].is_last_job);
        assert!(jobs[0].data_stream.is_none());
        assert_eq!(jobs[0].finished_size(), 0);
        assert_eq!(jobs[0].transferred(), 0);
        assert_eq!(std::fs::read(&failed_source).expect("read refused source"), content);
        jobs[0].is_last_job = false;
        let (_, response) = read_job_tcp_step(&mut jobs, &mut sender, &mut receiver).await;
        let Some(file_response::Union::Block(block)) = response.union else {
            panic!("survivor did not publish its real file block");
        };
        assert_eq!(block.id, 212);
        assert!(block.compressed);
        assert_eq!(try_decompress(&block.data).expect("decode real survivor bytes"), content);
        let (_, eof) = read_job_tcp_step(&mut jobs, &mut sender, &mut receiver).await;
        assert!(matches!(eof.union, Some(file_response::Union::Block(block))
            if block.id == 212 && block.data.is_empty()));
        let (_, done) = read_job_tcp_step(&mut jobs, &mut sender, &mut receiver).await;
        assert!(matches!(done.union, Some(file_response::Union::Done(done))
            if done.id == 212 && done.file_num == 1));
        assert!(jobs.is_empty());
        assert_eq!(std::fs::read(&survivor_source).expect("read surviving source"), content);
    }

    #[derive(Debug)]
    enum ReadJobRetirementCase {
        ReadError,
        Complete,
        OpenError,
    }

    async fn assert_read_step_retires_selected_entry(case: ReadJobRetirementCase, reject_egress: bool) -> bool {
        let tmp = TestTempDir::new("rustdesk_read_step_selected_entry");
        std::fs::create_dir_all(&tmp.path).expect("create source directory");
        let paused_source = tmp.join("paused.zip");
        let active_source = tmp.join("active.zip");
        std::fs::write(&paused_source, b"paused").expect("create paused source");
        std::fs::write(&active_source, b"active").expect("create active source");
        let mut paused = TransferJob::new_read(
            184,
            JobType::Generic,
            "paused".to_owned(),
            paused_source.clone(),
            0,
            false,
            false,
            false,
        )
        .expect("admit paused entry");
        paused.init_data_stream_for_cm().await.expect("retain paused source handle");
        paused.is_last_job = true;
        let active = TransferJob::new_read(
            184,
            JobType::Generic,
            "active".to_owned(),
            active_source.clone(),
            0,
            false,
            false,
            false,
        )
        .expect("admit active entry with the same external ID");
        match case {
            ReadJobRetirementCase::ReadError => {
                std::fs::write(&active_source, b"act").expect("truncate admitted source");
            }
            ReadJobRetirementCase::OpenError => {
                std::fs::remove_file(&active_source).expect("remove admitted source before open");
            }
            ReadJobRetirementCase::Complete => {}
        }
        let mut jobs = vec![paused, active];
        let (mut sender, mut receiver) = keyed_read_job_tcp_pair(8 * 1024).await;
        if matches!(case, ReadJobRetirementCase::Complete) {
            let (_, data) = read_job_tcp_step(&mut jobs, &mut sender, &mut receiver).await;
            assert!(matches!(
                data.union,
                Some(file_response::Union::Block(block))
                    if block.id == 184 && block.file_num == 0
                        && !block.compressed && block.data.as_ref() == b"active"
            ));
            assert_eq!(jobs.len(), 2);
            let (_, eof) = read_job_tcp_step(&mut jobs, &mut sender, &mut receiver).await;
            assert!(matches!(
                eof.union,
                Some(file_response::Union::Block(block))
                    if block.id == 184 && block.file_num == 0 && block.data.is_empty()
            ));
            assert_eq!(jobs.len(), 2);
        }
        let mut terminal_log_matches = true;
        let retired = if reject_egress {
            join_read_job_tcp_pair(&mut sender, &mut receiver).await;
            let rejected_pair = keyed_read_job_tcp_pair(sodiumoxide::crypto::secretbox::MACBYTES).await;
            sender = rejected_pair.0;
            receiver = rejected_pair.1;
            let error = tokio::time::timeout(Duration::from_secs(5), handle_read_jobs(&mut jobs, &mut sender))
                .await.expect("terminal admission deadline").expect_err("terminal frame exceeds the engaged ceiling");
            assert!(error.to_string().starts_with("R-T18: outbound keyed frame exceeds the engaged packet ceiling"));
            let retired = jobs.len() == 1 && jobs[0].remote == "paused";
            let label = match case {
                ReadJobRetirementCase::ReadError => "read_error",
                ReadJobRetirementCase::Complete => "complete",
                ReadJobRetirementCase::OpenError => "open_error",
            };
            println!("READ_TERMINAL_RETIREMENT_CASE=observed case={label} egress=rejected retired={retired}");
            if !retired {
                // Reconcile only the wrongly retained fixture before checking its survivor.
                assert_eq!(jobs.len(), 2);
                assert_eq!(jobs[1].remote, "active");
                drop(jobs.remove(1));
            }
            assert!(crate::tcp::join_test_writer(
                sender.as_framed_tcp_mut().expect("failed sender"), true,
            ).await.is_none(), "fatal admission must already have joined the sender");
            let joined = crate::tcp::join_test_writer(
                receiver.as_framed_tcp_mut().expect("rejected-frame receiver"), true,
            ).await.expect("owned receiver writer");
            assert!(joined.is_ok() || joined.as_ref().is_err_and(|error| error.is_cancelled()));
            let healthy_pair = keyed_read_job_tcp_pair(8 * 1024).await;
            sender = healthy_pair.0;
            receiver = healthy_pair.1;
            retired
        } else {
            let (log, response) = read_job_tcp_step(&mut jobs, &mut sender, &mut receiver).await;
            let expected_done = matches!(case, ReadJobRetirementCase::Complete);
            let expected_error = if expected_done {
                assert!(matches!(
                    response.union,
                    Some(file_response::Union::Done(done)) if done.id == 184 && done.file_num == 1
                ));
                String::new()
            } else {
                let Some(file_response::Union::Error(error)) = response.union else {
                    panic!("failed read must send the native error");
                };
                assert_eq!((error.id, error.file_num), (184, 0));
                assert!(!error.error.is_empty());
                error.error
            };
            terminal_log_matches = serde_json::from_str::<serde_json::Value>(&log)
                .map(|log| log["id"] == 184 && log["remote"] == "active"
                    && log["dataSource"] == active_source.to_string_lossy().as_ref()
                    && log["done"] == expected_done && log["cancel"] == false
                    && log["error"] == expected_error)
                .unwrap_or(false);
            true
        };
        assert_eq!(jobs.len(), 1);
        assert!(jobs[0].is_last_job, "retirement must preserve the paused entry");
        assert_eq!(jobs[0].remote, "paused");
        assert_eq!(jobs[0].file_num(), 0);
        assert_eq!(jobs[0].finished_size(), 0);
        assert_eq!(jobs[0].transferred(), 0);
        assert!(jobs[0].data_stream.is_some());
        let (_, receipt) = handle_read_jobs(&mut jobs, &mut sender)
            .await
            .expect("leave the paused entry inert");
        assert!(receipt.is_none());
        jobs[0].is_last_job = false;
        let (_, resumed) = read_job_tcp_step(&mut jobs, &mut sender, &mut receiver).await;
        assert!(matches!(
            resumed.union,
            Some(file_response::Union::Block(block))
                if block.id == 184 && block.file_num == 0
                    && !block.compressed && block.data.as_ref() == b"paused"
        ));
        let (_, eof) = read_job_tcp_step(&mut jobs, &mut sender, &mut receiver).await;
        assert!(matches!(
            eof.union,
            Some(file_response::Union::Block(block)) if block.data.is_empty()
        ));
        let (_, done) = read_job_tcp_step(&mut jobs, &mut sender, &mut receiver).await;
        assert!(matches!(
            done.union,
            Some(file_response::Union::Done(done)) if done.id == 184 && done.file_num == 1
        ));
        assert!(jobs.is_empty());
        join_read_job_tcp_pair(&mut sender, &mut receiver).await;
        drop((sender, receiver));
        #[cfg(target_os = "linux")]
        for entry in std::fs::read_dir("/proc/self/fd").expect("inspect source descriptor retirement") {
            if let Ok(path) = std::fs::read_link(entry.expect("descriptor entry").path()) {
                assert!(path != paused_source && path != active_source, "source handle remains open");
            }
        }
        println!("READ_TERMINAL_LOG=observed case={case:?} egress_rejected={reject_egress} log_matches={terminal_log_matches} survivor=exact writers=joined sources=closed");
        retired && terminal_log_matches
    }

    #[tokio::test]
    async fn read_step_error_retires_selected_entry_with_a_repeated_id() {
        assert!(assert_read_step_retires_selected_entry(ReadJobRetirementCase::ReadError, false).await);
    }

    #[tokio::test]
    async fn read_step_completion_retires_selected_entry_with_a_repeated_id() {
        assert!(assert_read_step_retires_selected_entry(ReadJobRetirementCase::Complete, false).await);
    }

    #[tokio::test]
    async fn read_step_open_error_preserves_paused_entry_with_a_repeated_id() {
        assert!(assert_read_step_retires_selected_entry(ReadJobRetirementCase::OpenError, false).await);
    }

    #[tokio::test]
    async fn read_step_terminal_retirement_precedes_egress_admission() {
        let mut passed = 0;
        for case in [ReadJobRetirementCase::ReadError, ReadJobRetirementCase::Complete, ReadJobRetirementCase::OpenError] {
            passed += usize::from(assert_read_step_retires_selected_entry(case, true).await);
        }
        println!("READ_TERMINAL_RETIREMENT=complete cases=3 passed={passed}");
        assert_eq!(passed, 3);
    }

    #[tokio::test]
    async fn read_step_nonterminal_egress_refusal_retains_owned_job() {
        let tmp = TestTempDir::new("read_step_nonterminal_refusal");
        std::fs::create_dir_all(&tmp.path).unwrap();
        let source = tmp.join("source.zip");
        std::fs::write(&source, b"active").unwrap();
        let mut jobs = vec![TransferJob::new_read(
            185, JobType::Generic, String::new(), source.clone(), 0, false, false, false,
        ).unwrap()];
        let (mut sender, _receiver) = keyed_read_job_tcp_pair(sodiumoxide::crypto::secretbox::MACBYTES).await;
        let error = tokio::time::timeout(Duration::from_secs(5), handle_read_jobs(&mut jobs, &mut sender))
            .await.unwrap().expect_err("data frame exceeds the engaged ceiling");
        assert!(error.to_string().starts_with("R-T18: outbound keyed frame exceeds the engaged packet ceiling"));
        assert_eq!(jobs.len(), 1);
        assert_eq!((jobs[0].file_num(), jobs[0].finished_size(), jobs[0].transferred()), (0, 6, 6));
        assert!(jobs[0].data_stream.is_some());
        assert_eq!(std::fs::read(source).unwrap(), b"active");
        println!("READ_NONTERMINAL_RETIREMENT=pass egress=rejected active=retained bytes=6 source=preserved");
    }

    struct TestTempDir {
        path: PathBuf,
    }

    impl TestTempDir {
        fn new(prefix: &str) -> Self {
            Self {
                path: unique_temp_dir(prefix),
            }
        }

        fn join(&self, path: &str) -> PathBuf {
            self.path.join(path)
        }
    }

    impl Drop for TestTempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    fn unique_temp_dir(prefix: &str) -> PathBuf {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!("{}_{}_{}", prefix, std::process::id(), timestamp))
    }

    #[test]
    fn r_s11hm_remove_empty_directory_tree_removes_the_complete_empty_tree() {
        let tmp = TestTempDir::new("rustdesk_remove_empty_tree");
        let root = tmp.join("root");
        std::fs::create_dir_all(root.join("one/two")).expect("create empty directory tree");

        remove_empty_directory_tree(&root).expect("remove the complete empty directory tree");

        assert!(!root.exists(), "successful removal must remove the root");
    }

    #[test]
    fn r_s11hm_remove_empty_directory_tree_reports_a_nonempty_tree() {
        let tmp = TestTempDir::new("rustdesk_refuse_nonempty_tree");
        let root = tmp.join("root");
        std::fs::create_dir_all(&root).expect("create directory root");
        let retained = root.join("retained.txt");
        std::fs::write(&retained, b"retained").expect("create retained file");

        let error = remove_empty_directory_tree(&root)
            .expect_err("a nonempty directory must not report successful removal");

        assert!(root.exists(), "failed removal must leave the root visible");
        assert_eq!(
            std::fs::read(&retained).expect("read retained file"),
            b"retained"
        );
        assert!(
            !error.to_string().is_empty(),
            "failed removal must retain an actionable error"
        );
    }

    #[test]
    fn r_s11hm_nonrecursive_directory_removal_uses_empty_only_finality() {
        let tmp = TestTempDir::new("rustdesk_remove_one_empty_directory");
        let root = tmp.join("root");
        let child = root.join("child");
        std::fs::create_dir_all(&child).expect("create nested directory");

        remove_directory(&root).expect_err("nonrecursive removal must refuse a nonempty root");
        assert!(child.is_dir(), "refusal must retain the child directory");

        remove_directory(&child).expect("remove exact empty child");
        remove_directory(&root).expect("remove exact now-empty root");
        assert!(
            !root.exists(),
            "both exact empty directories must be absent"
        );
    }

    #[cfg(unix)]
    #[test]
    fn r_s11hm_remove_empty_directory_tree_refuses_a_directory_symlink_root() {
        use std::os::unix::fs::symlink;

        let tmp = TestTempDir::new("rustdesk_refuse_empty_tree_symlink");
        let target = tmp.join("target");
        let link = tmp.join("link");
        std::fs::create_dir_all(target.join("one/two"))
            .expect("create empty target directory tree");
        symlink(&target, &link).expect("create directory symlink");

        remove_empty_directory_tree(&link).expect_err("a directory symlink root must be refused");

        assert!(
            target.join("one/two").is_dir(),
            "refusal must not traverse or remove the symlink target"
        );
        assert!(
            std::fs::symlink_metadata(&link)
                .expect("inspect retained symlink")
                .file_type()
                .is_symlink(),
            "refusal must leave the symlink itself for the leaf-removal path"
        );
    }

    #[cfg(unix)]
    #[test]
    fn r_s11hm_remove_empty_directory_tree_unlinks_nested_symlink_without_traversal() {
        use std::os::unix::fs::symlink;

        let tmp = TestTempDir::new("rustdesk_remove_nested_empty_tree_symlink");
        let root = tmp.join("root");
        let outside = tmp.join("outside");
        let sentinel = outside.join("sentinel.txt");
        std::fs::create_dir_all(root.join("nested")).expect("create admitted empty tree");
        std::fs::create_dir_all(&outside).expect("create outside directory");
        std::fs::write(&sentinel, b"DO-NOT-TOUCH").expect("create outside sentinel");
        symlink(&outside, root.join("nested/link")).expect("create nested directory symlink");

        remove_empty_directory_tree(&root).expect("remove tree and nested link leaf");

        assert!(!root.exists(), "the admitted empty tree must be removed");
        assert_eq!(
            std::fs::read(&sentinel).expect("read outside sentinel"),
            b"DO-NOT-TOUCH",
            "recursive removal must never traverse a nested symlink"
        );
    }

    #[cfg(unix)]
    #[test]
    fn r_s11hm_retained_directory_refuses_a_replacement_root_edge() {
        use std::os::unix::fs::symlink;

        let tmp = TestTempDir::new("rustdesk_remove_swapped_empty_tree");
        let root = tmp.join("root");
        let displaced = tmp.join("displaced");
        let outside = tmp.join("outside");
        let sentinel = outside.join("sentinel.txt");
        std::fs::create_dir_all(root.join("nested/deeper")).expect("create admitted empty tree");
        std::fs::create_dir_all(&outside).expect("create outside directory");
        std::fs::write(&sentinel, b"DO-NOT-TOUCH").expect("create outside sentinel");

        let (parent, name, directory) =
            unix_acquire_directory_no_follow(&root).expect("acquire exact root authority");
        std::fs::rename(&root, &displaced).expect("displace admitted root");
        symlink(&outside, &root).expect("install replacement root symlink");

        let error = unix_remove_directory_tree(&parent, name, directory, true).expect_err("the changed root edge must fail exact final removal");

        assert!(
            error.to_string().contains("changed"),
            "the refusal must identify the changed retained authority: {error}"
        );
        assert_eq!(
            std::fs::read(&sentinel).expect("read outside sentinel"),
            b"DO-NOT-TOUCH",
            "a replacement root symlink must never redirect traversal"
        );
        assert!(
            displaced.is_dir(),
            "the acquired root object must remain present"
        );
        assert!(
            std::fs::symlink_metadata(&root)
                .expect("inspect replacement root")
                .file_type()
                .is_symlink(),
            "the replacement root edge must not be unlinked"
        );
    }

    #[cfg(unix)]
    #[test]
    fn mutations_follow_a_link_of_this_user_above_their_target() {
        let tmp = TestTempDir::new("rustdesk_mutation_link_parent");
        std::fs::create_dir_all(tmp.join("real")).unwrap();
        std::os::unix::fs::symlink("real", tmp.join("link")).unwrap();
        let through = |name: &str| get_string(&tmp.join("link").join(name));
        create_dir(&through("one/two")).unwrap();
        std::fs::write(tmp.join("real/file"), b"").unwrap();
        rename_file(&through("file"), "renamed").unwrap();
        assert!(tmp.join("real/one/two").is_dir() && tmp.join("real/renamed").is_file());
        remove_file(&through("renamed")).unwrap();
        remove_empty_directory_tree(&tmp.join("link/one")).unwrap();
        assert_eq!(std::fs::read_dir(tmp.join("real")).unwrap().count(), 0);
    }

    fn new_file_entry(name: &str) -> FileEntry {
        let mut entry = FileEntry::new();
        entry.name = name.to_string();
        entry
    }

    // Create an NTFS junction (mount point) link -> target via `mklink /J` (needs no privilege).
    #[cfg(windows)]
    fn make_junction(link: &Path, target: &Path) -> bool {
        std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }

    // The account of this test owns the temporary directory. So this holds with administrator rights, too.
    #[cfg(windows)]
    #[test]
    fn a_selected_path_leads_through_a_junction_and_a_sent_name_does_not() {
        let tmp = TestTempDir::new("rustdesk_follow_junction");
        let (target, link) = (tmp.join("target"), tmp.join("link"));
        std::fs::create_dir_all(&target).unwrap();
        assert!(make_junction(&link, &target));
        create_dir(&get_string(&link.join("new").join("deeper"))).unwrap();
        assert!(target.join("new").join("deeper").is_dir());
        nt_nofollow::open_folder(&tmp.path, Path::new("link"), false).unwrap_err();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn a_stick_in_windows_10_takes_files_and_lets_them_go() {
        let tmp = TestTempDir::new("rustdesk_windows_10_stick");
        let (from, stick) = (tmp.join("from"), tmp.join("stick"));
        std::fs::create_dir_all(from.join("sub")).unwrap();
        std::fs::create_dir_all(&stick).unwrap();
        let _windows_10 = nt_nofollow::Windows10Stick::new(&stick);
        let names = ["small.txt", "sub/empty", "sub/large"];
        let to = stick.join("to");
        // The second time, there is a file with each name.
        for content in [b'1', b'2'] {
            for (name, size) in names.into_iter().zip([10, 0, 300_000]) { std::fs::write(from.join(name), vec![content; size]).unwrap(); }
            let mut sender = TransferJob::new_read(9, JobType::Generic, String::new(), from.clone(), 0, false, false, true).unwrap();
            let mut receiver = TransferJob::new_write(9, JobType::Generic, String::new(), to.clone(), 0, false, false, true)
                .with_files(sender.files().clone()).unwrap();
            transfer(&mut sender, &mut receiver).await.unwrap();
            for name in names { assert_eq!(std::fs::read(to.join(name)).unwrap(), std::fs::read(from.join(name)).unwrap(), "{name}"); }
            // No part is left.
            assert_eq!((std::fs::read_dir(&to).unwrap().count(), std::fs::read_dir(to.join("sub")).unwrap().count()), (2, 2));
        }
        create_dir(&get_string(&to.join("new/deeper"))).unwrap();
        rename_file(&get_string(&to.join("small.txt")), "other.txt").unwrap();
        for name in ["other.txt", "sub/empty", "sub/large"] { remove_file(&get_string(&to.join(name))).unwrap(); }
        remove_empty_directory_tree(&to).unwrap();
        assert_eq!(std::fs::read_dir(&stick).unwrap().count(), 0);
    }

    /// FAT has no links. If a drive has one and does not tell its kind, nothing goes through it.
    #[cfg(windows)]
    #[test]
    fn a_link_of_a_kind_that_the_drive_does_not_tell_is_refused() {
        let tmp = TestTempDir::new("rustdesk_untold_link");
        let (target, link) = (tmp.join("target"), tmp.join("link"));
        std::fs::create_dir_all(&target).unwrap();
        assert!(make_junction(&link, &target));
        create_dir(&get_string(&link.join("before"))).unwrap();
        let _windows_10 = nt_nofollow::Windows10Stick::new(&tmp.path);
        create_dir(&get_string(&link.join("after"))).unwrap_err();
        remove_empty_directory_tree(&link).unwrap_err();
        assert!(target.join("before").is_dir() && !target.join("after").exists());
    }

    #[cfg(windows)]
    #[test]
    fn r_s11hm_remove_empty_directory_tree_refuses_a_junction_root() {
        let tmp = TestTempDir::new("rustdesk_refuse_empty_tree_junction");
        let target = tmp.join("target");
        let link = tmp.join("link");
        std::fs::create_dir_all(target.join("one/two")).expect("create empty junction target tree");
        assert!(
            make_junction(&link, &target),
            "mklink /J must create the root junction"
        );

        remove_empty_directory_tree(&link).expect_err("a junction root must be refused");

        assert!(
            target.join("one/two").is_dir(),
            "refusal must not traverse or remove the junction target"
        );
        assert!(link.exists(), "refusal must retain the root junction");

        let listing = read_dir(&tmp.path, true).expect("enumerate the junction parent");
        let listed_link = listing
            .entries
            .iter()
            .find(|entry| entry.name == "link")
            .expect("the junction must be listed");
        assert_eq!(
            listed_link
                .entry_type
                .enum_value()
                .expect("valid file type"),
            FileType::DirLink,
            "an NTFS junction must reach Flutter as a leaf instead of an ordinary directory"
        );

        remove_file(&get_string(&link)).expect("delete the exact junction leaf handle");
        assert!(
            std::fs::symlink_metadata(&link).is_err(),
            "leaf deletion must remove the junction namespace entry"
        );
        assert!(
            target.join("one/two").is_dir(),
            "junction leaf deletion must leave its target untouched"
        );
    }

    #[cfg(windows)]
    #[test]
    fn r_s11hm_remove_empty_directory_tree_unlinks_nested_junction_without_traversal() {
        let tmp = TestTempDir::new("rustdesk_remove_nested_empty_tree_junction");
        let root = tmp.join("root");
        let outside = tmp.join("outside");
        let sentinel = outside.join("sentinel.txt");
        std::fs::create_dir_all(root.join("nested")).expect("create admitted empty tree");
        std::fs::create_dir_all(&outside).expect("create outside directory");
        std::fs::write(&sentinel, b"DO-NOT-TOUCH").expect("create outside sentinel");
        assert!(
            make_junction(&root.join("nested").join("link"), &outside),
            "mklink /J must create the nested junction"
        );

        remove_empty_directory_tree(&root).expect("remove tree and nested junction leaf");

        assert!(!root.exists(), "the admitted empty tree must be removed");
        assert_eq!(
            std::fs::read(&sentinel).expect("read outside sentinel"),
            b"DO-NOT-TOUCH",
            "recursive removal must never traverse a nested junction"
        );
    }

    #[cfg(windows)]
    #[test]
    fn r_s11hm_open_directory_handle_removes_only_the_acquired_root() {
        let tmp = TestTempDir::new("rustdesk_remove_swapped_empty_tree_windows");
        let root = tmp.join("root");
        let displaced = tmp.join("displaced");
        let outside = tmp.join("outside");
        let sentinel = outside.join("sentinel.txt");
        std::fs::create_dir_all(root.join("nested/deeper")).expect("create admitted empty tree");
        std::fs::create_dir_all(&outside).expect("create outside directory");
        std::fs::write(&sentinel, b"DO-NOT-TOUCH").expect("create outside sentinel");

        let directory = nt_nofollow::acquire_empty_directory_for_test(&root)
            .expect("acquire exact root handle");
        std::fs::rename(&root, &displaced).expect("displace admitted root");
        assert!(
            make_junction(&root, &outside),
            "mklink /J must create the replacement root junction"
        );

        nt_nofollow::remove_acquired_empty_directory_for_test(directory)
            .expect("remove only the exact acquired root object");

        assert!(
            !displaced.exists(),
            "handle disposition must remove the acquired object at its renamed edge"
        );
        assert!(
            root.exists(),
            "the replacement root junction must remain present"
        );
        assert_eq!(
            std::fs::read(&sentinel).expect("read outside sentinel"),
            b"DO-NOT-TOUCH",
            "the replacement junction must never redirect handle-owned deletion"
        );
    }

    fn new_validation_job(id: i32) -> TransferJob {
        TransferJob::new_write(
            id,
            JobType::Generic,
            "/fake/remote".to_string(),
            std::env::temp_dir().join(format!("rustdesk_validation_{id}")),
            0,
            false,
            true,
            false,
        )
    }

    fn new_write_job(id: i32, download_dir: PathBuf, name: &str) -> ResultType<TransferJob> {
        let mut entry = new_file_entry(name);
        // Most receive fixtures intentionally stop while partial; completion cases set exact size.
        entry.size = 4096;
        new_write_job_with_files(id, download_dir, vec![entry])
    }

    fn new_write_job_with_files(
        id: i32,
        download_dir: PathBuf,
        files: Vec<FileEntry>,
    ) -> ResultType<TransferJob> {
        let job = TransferJob::new_write(
            id,
            JobType::Generic,
            "/fake/remote".to_string(),
            download_dir,
            0,
            false,
            true,
            false,
        )
        .with_files(files)?;
        Ok(job)
    }

    #[cfg(unix)]
    #[test]
    fn listing_shows_every_entry_and_a_transfer_names_what_it_leaves_out() {
        use std::os::unix::{ffi::OsStrExt, fs::{symlink, PermissionsExt}, net::UnixDatagram};

        let tmp = TestTempDir::new("rustdesk_listing");
        let root = tmp.join("item");
        for name in ["folder/deeper", "closed", "empty", ".hidden"] {
            std::fs::create_dir_all(root.join(name)).unwrap();
        }
        for name in ["a", "folder/b", "folder/deeper/c", "closed/d", ".hidden/e"] {
            std::fs::write(root.join(name), b"abc").unwrap();
        }
        filetime::set_file_mtime(root.join("a"), filetime::FileTime::from_unix_time(-5, 0)).unwrap();
        let _socket = UnixDatagram::bind(root.join("folder/socket")).unwrap();
        std::fs::write(root.join(std::ffi::OsStr::from_bytes(b"x\xff")), b"").unwrap();
        for (target, link) in [("folder", "to folder"), ("a", "to a"), ("missing", "broken"), ("cycle", "cycle")] {
            symlink(target, root.join(link)).unwrap();
        }
        std::fs::set_permissions(root.join("closed"), PermissionsExt::from_mode(0o000)).unwrap();
        // An alias of the selected directory is followed.
        symlink("item", tmp.join("alias")).unwrap();
        let shown = read_dir(&tmp.join("alias"), false);
        let files = get_recursive_files(&get_string(&tmp.join("alias")), false);
        let empty = get_empty_dirs_recursive(&get_string(&root), true);
        let mut job = TransferJob::new_read(5, JobType::Generic, String::new(), root.clone(), 0, false, false, false);
        std::fs::set_permissions(root.join("closed"), PermissionsExt::from_mode(0o700)).unwrap();

        let shown: std::collections::BTreeMap<_, _> = shown.unwrap().entries.into_iter()
            .map(|entry| (entry.name.clone(), entry)).collect();
        let kind = |name: &str| shown[name].entry_type.enum_value().unwrap();
        assert_eq!(shown.len(), 9);
        for name in ["folder", "closed", "empty"] { assert_eq!(kind(name), FileType::Dir); }
        assert_eq!((kind("a"), shown["a"].size, shown["a"].modified_time), (FileType::File, 3, 0));
        assert_eq!(kind("to folder"), FileType::DirLink);
        for name in ["to a", "broken", "cycle"] { assert_eq!(kind(name), FileType::FileLink); }
        assert_eq!(kind("x\u{fffd}"), FileType::File);

        let names = |files: &[FileEntry]| -> std::collections::BTreeSet<String> {
            files.iter().map(|file| file.name.clone()).collect()
        };
        // The list for a deletion has everything that can be removed.
        let set = |names: &[&str]| -> std::collections::BTreeSet<String> {
            names.iter().map(|name| (*name).to_owned()).collect()
        };
        assert_eq!(names(&files.unwrap()),
            set(&["a", "folder/b", "folder/deeper/c", "folder/socket", "x\u{fffd}"]));
        let empty: Vec<_> = empty.unwrap().into_iter().map(|directory| directory.path).collect();
        assert_eq!(empty, [get_string(&root.join("empty"))]);
        let job = job.as_mut().unwrap();
        assert_eq!(names(job.files()), set(&["a", "folder/b", "folder/deeper/c", "to a"]));
        let not_sent: Vec<_> = std::iter::from_fn(|| job.take_not_sent()).collect();
        assert_eq!(not_sent, ["broken: this link leads nowhere", "closed: no permission to read this",
            "cycle: this link leads nowhere", "folder/socket: it is a device, a pipe or a socket",
            "to folder: this link leads to \"item/folder\", which is copied itself", "x\u{fffd}: its name is not valid Unicode"]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn receive_what_links_lead_to() {
        use std::os::unix::fs::symlink;
        let tmp = TestTempDir::new("rustdesk_links");
        let from = tmp.join("home/item");
        for name in ["home/item/v3", "home/item/.data", "home/other", "big/sub"] { std::fs::create_dir_all(tmp.join(name)).unwrap(); }
        for name in ["home/item/v3/program", "home/item/.data/kept", "home/other/file", "big/1", "big/sub/2", "big/3"] {
            std::fs::write(tmp.join(name), name).unwrap();
        }
        for (target, link) in [("../../big", "a big"), ("v3/program", "b program"), ("../other/file", "c file"), ("v3", "latest"),
            (".data", "now shown"), ("..", "up"), ("/", "whole system"), ("../../big/sub", "x inside big"), ("/dev/null", "y device")] {
            symlink(target, from.join(link)).unwrap();
        }
        // A folder outside can lead to others, and back.
        symlink("../home/other", tmp.join("big/further")).unwrap();
        symlink("../../home/item", tmp.join("big/sub/back")).unwrap();
        // Each of these packages needs the others. If each link were followed, there would be more than 10^18 files.
        for index in 0..20 {
            std::fs::create_dir_all(tmp.join(&format!("packages/{index}"))).unwrap();
            std::fs::write(tmp.join(&format!("packages/{index}/code")), b"").unwrap();
            for other in 0..20 { symlink(format!("../{other}"), tmp.join(&format!("packages/{index}/needs {other}"))).unwrap(); }
        }
        symlink("../../packages/7", from.join("z package")).unwrap();

        let run = |to: PathBuf, start_at: &'static str| {
            let from = from.clone();
            async move {
                let meta = TransferJobMeta { start_at: start_at.to_owned(), ..Default::default() };
                PIECE_FILES.store(10, Ordering::SeqCst);
                let pieces = Pieces { styles: (PathStyle::Unix, PathStyle::Unix), start_at: meta.start_at.clone() };
                let mut sender = TransferJob::new_read_in_pieces(9, JobType::Generic, String::new(), from, 0, false, false,
                    true, pieces).unwrap();
                let mut receiver = TransferJob::new_write(9, JobType::Generic, String::new(), to, 0, false, false, true);
                let list = sender.list_for_receiver();
                receiver.take_list(list.entries, list.piece.into_option()).await.unwrap();
                transfer_in_pieces(&mut sender, &mut receiver, -1, || {}).await.unwrap();
                PIECE_FILES.store(10_000, Ordering::SeqCst);
                let num = sender.file_num();
                receiver.finalize_write(num).await.err().map(|error| error.to_string()).unwrap_or_default()
            }
        };
        let told = run(tmp.join("to"), "").await;
        for (name, content) in [("a big/1", "big/1"), ("a big/3", "big/3"), ("a big/sub/2", "big/sub/2"), ("a big/further/file", "home/other/file"),
            ("b program", "home/item/v3/program"), ("c file", "home/other/file"), ("v3/program", "home/item/v3/program"),
            ("now shown/kept", "home/item/.data/kept")] {
            assert_eq!(std::fs::read(tmp.join("to").join(name)).unwrap(), content.as_bytes(), "{name}");
        }
        for part in ["a big/sub/back: this link leads to \"item\", which is copied itself", "latest: this link leads to \"item/v3\"",
            "up: this link leads to a folder that it is in", "whole system: this link leads to a folder that it is in",
            "x inside big: this link leads to \"big/sub\"", "y device: it is a device"] {
            assert!(told.contains(part), "{part}: {told}");
        }
        // Each package has come once.
        let count = |path: &Path| get_recursive_files(&get_string(path), true).unwrap().iter()
            .filter(|file| file.name.ends_with("code")).count();
        assert_eq!(count(&tmp.join("to")), 20);
        assert!(!told.contains("not transferred: not transferred") && told.ends_with(" more"), "{told}");

        // A transfer that was interrupted in a folder behind a link goes on there.
        run(tmp.join("again"), "a big/3").await;
        assert!(!tmp.join("again/a big/1").exists() && tmp.join("again/a big/sub/2").exists());
        // To delete a folder never means what its links lead to.
        let files = list_to_remove(1, get_string(&from), true, true).unwrap().entries;
        assert_eq!(files.iter().map(|file| file.name.as_str()).collect::<Vec<_>>(), [".data/kept", "v3/program"]);
    }

    #[test]
    fn receive_names_each_failure_of_the_sender_once() {
        let mut report = Report::default();
        // An earlier version has put them into one text.
        for text in ["not transferred: a: it is gone; b: it is gone", "c: it is gone", "c: it is gone"] { report.add(0, "", text); }
        assert_eq!(report.message().unwrap(), "not transferred: a: it is gone; b: it is gone; c: it is gone");
        assert_eq!(report::line(&"n".repeat(500), &"r".repeat(500)).len(), 302);
    }

    #[cfg(unix)]
    #[test]
    fn listing_has_no_limit_but_the_message() {
        let tmp = TestTempDir::new("rustdesk_listing_limit");
        std::fs::create_dir_all(&tmp.path).unwrap();
        for index in 0..10_100 { std::fs::File::create(tmp.join(&index.to_string())).unwrap(); }
        let deep = tmp.join("d").join(vec!["d"; 200].join("/"));
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("file"), b"").unwrap();
        assert_eq!(read_dir(&tmp.path, false).unwrap().entries.len(), 10_101);
        let files = get_recursive_files(&get_string(&tmp.path), false).unwrap();
        assert_eq!(files.len(), 10_101);
        let mut walk = Walk::new(&tmp.path, false, true).unwrap();
        assert_err_contains(walk.files(Limits::of_size(10_000 * 44), |_| {}).unwrap_err(), "choose a smaller folder");
        let mut job = TransferJob::new_write(5, JobType::Generic, String::new(), tmp.join("other"), 0, false, false, true);
        job.set_files(files).unwrap();
        std::fs::remove_file(deep.join("file")).unwrap();
        remove_empty_directory_tree(&tmp.join("d")).unwrap();
        assert_eq!(std::fs::read_dir(&tmp.path).unwrap().count(), 10_100);

        // The estimate covers both forms of the message.
        for name in ["a".to_owned(), "\u{1}".repeat(100), "\"\u{fffd}".repeat(80), "x".repeat(4000)] {
            let entry = FileEntry { name: name.clone(), size: u64::MAX, modified_time: u64::MAX, is_hidden: true,
                entry_type: FileType::DirDrive.into(), ..Default::default() };
            let mut size = ListSize::default();
            size.add(&name).unwrap();
            let message = FileDirectory { entries: vec![entry], ..Default::default() };
            assert!(message.compute_size() as usize <= size.used);
            let json = json!({"entry_type": "DirectoryLink", "name": name, "is_hidden": false,
                "size": u64::MAX, "modified_time": u64::MAX}).to_string();
            assert!(json.len() + 1 <= size.used * 4);
        }
    }

    #[cfg(unix)]
    #[test]
    fn listing_does_not_follow_a_link_that_has_replaced_a_directory() {
        let tmp = TestTempDir::new("rustdesk_listing_swap");
        for name in ["item/inner", "outside"] { std::fs::create_dir_all(tmp.join(name)).unwrap(); }
        std::fs::write(tmp.join("outside/secret"), b"").unwrap();
        let opened = Directory::open(&tmp.join("item")).unwrap();
        assert_eq!(opened.names().unwrap().len(), 1);
        std::fs::rename(tmp.join("item"), tmp.join("moved")).unwrap();
        std::os::unix::fs::symlink("outside", tmp.join("item")).unwrap();
        #[cfg(target_os = "linux")]
        assert_eq!(opened.names().unwrap()[0].0, "inner");
        std::fs::remove_dir(tmp.join("moved/inner")).unwrap();
        std::os::unix::fs::symlink("../outside", tmp.join("moved/inner")).unwrap();
        assert!(Directory::open(&tmp.join("moved")).unwrap().open_child("inner", false).is_err());
    }

    /// Passes everything that the sender sends to the receiver, as the two computers do.
    async fn transfer(sender: &mut TransferJob, receiver: &mut TransferJob) -> ResultType<()> {
        while let Some(reason) = sender.take_not_sent() { receiver.skip_received_file(-1, &reason).await?; }
        loop {
            let file_num = sender.file_num();
            let step = match sender.init_data_stream_for_cm().await {
                Ok(Some((last_modified, file_size))) => {
                    let digest = FileTransferDigest { id: sender.id(), file_num, last_modified, file_size,
                        ..Default::default() };
                    let answer = match receiver.inspect_receive_digest(&digest, false).await?.0 {
                        DigestCheckResult::Refused => FileTransferSendConfirmRequest { id: sender.id(), file_num,
                            union: Some(file_transfer_send_confirm_request::Union::Skip(true)), ..Default::default() },
                        _ => receiver.confirm_with_offset(file_num, 0).await?,
                    };
                    sender.confirm(&answer).await?;
                    continue;
                }
                Ok(None) => sender.read().await,
                Err(error) => Err(error),
            };
            match step {
                Ok(Some(block)) => receiver.write(block).await?,
                Ok(None) => return receiver.finalize_write(sender.file_num()).await,
                Err(error) => {
                    if !sender.skip_sent_file() { return Err(error); }
                    receiver.skip_received_file(file_num, &explain_skipped(&error)).await?;
                }
            }
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn receive_goes_on_after_files_that_cannot_be_transferred() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = TestTempDir::new("rustdesk_partial_folder");
        std::fs::create_dir_all(tmp.join("from/sub")).unwrap();
        for name in ["1 good", "2 unreadable", "3 shorter", "4 longer", "5 gone", "6 directory", "sub/8 good", "9 last"] {
            std::fs::write(tmp.join("from").join(name), b"abcdef").unwrap();
        }
        let _socket = std::os::unix::net::UnixDatagram::bind(tmp.join("from/socket")).unwrap();
        std::fs::set_permissions(tmp.join("from/2 unreadable"), PermissionsExt::from_mode(0o000)).unwrap();
        std::fs::create_dir_all(tmp.join("to/6 directory")).unwrap();
        let mut sender = TransferJob::new_read(9, JobType::Generic, String::new(), tmp.join("from"), 0, false, false, true).unwrap();
        std::fs::write(tmp.join("from/3 shorter"), b"abc").unwrap();
        std::fs::write(tmp.join("from/4 longer"), b"abcdefghi").unwrap();
        std::fs::remove_file(tmp.join("from/5 gone")).unwrap();
        let mut receiver = TransferJob::new_write(9, JobType::Generic, String::new(), tmp.join("to"), 0, false, false, true)
            .with_files(sender.files().clone()).unwrap();
        let result = transfer(&mut sender, &mut receiver).await.unwrap_err().to_string();
        for part in ["socket: it is a device", "2 unreadable: no permission to read this", "3 shorter: it became shorter",
            "6 directory: a directory has the name"] {
            assert!(result.contains(part), "{result}");
        }
        // Without it, the folder is the same now.
        assert!(!result.contains("5 gone"), "{result}");
        for name in ["1 good", "4 longer", "sub/8 good", "9 last"] {
            assert_eq!(std::fs::read(tmp.join("to").join(name)).unwrap(), b"abcdef", "{name}");
        }
        assert_eq!(std::fs::read_dir(tmp.join("to")).unwrap().count(), 5);

        // A single file has nothing to go on with.
        let source = tmp.join("from/2 unreadable");
        let mut sender = TransferJob::new_read(9, JobType::Generic, String::new(), source, 0, false, false, true).unwrap();
        assert!(sender.init_data_stream_for_cm().await.is_err() && !sender.skip_sent_file());
        let mut receiver = receive_job(&tmp.path, &[("to", 6)]);
        assert!(receiver.inspect_receive_digest(&receive_digest(0, 6), false).await.is_err());
    }

    /// Somebody pulls out the stick with the files. All that did not get their turn yet seem to have been removed.
    #[tokio::test]
    async fn a_source_that_goes_away_is_no_success() {
        let tmp = TestTempDir::new("rustdesk_source_away");
        let from = tmp.join("from");
        std::fs::create_dir_all(&from).unwrap();
        for name in ["1", "2", "3", "4"] { std::fs::write(from.join(name), "content").unwrap(); }
        let mut sender = TransferJob::new_read(9, JobType::Generic, String::new(), from.clone(), 0, false, false, false).unwrap();
        let mut receiver = receive_job(&tmp.join("to"), &[("1", 7), ("2", 7), ("3", 7), ("4", 7)]);
        assert_eq!((sender.disappeared(), receiver.disappeared()), (None, None));

        // Two files that somebody has removed are no error, but the user hears of them.
        for (file_num, told) in [(0, "1 of them disappeared before it was sent"), (1, "2 of them disappeared before they were sent")] {
            std::fs::remove_file(from.join(&sender.files()[file_num].name)).unwrap();
            let error = sender.init_data_stream_for_cm().await.unwrap_err();
            let reason = sender.skip_failed_file(&error).await.unwrap();
            assert_eq!(reason, "");
            receiver.skip_received_file(file_num as i32, &reason).await.unwrap();
            assert_eq!((sender.disappeared().as_deref(), receiver.disappeared().as_deref()), (Some(told), Some(told)));
        }
        // An attempt after a lost connection has another list, in which they are not.
        for job in [&sender, &receiver] {
            let mut later = TransferJob { role: job.role, ..Default::default() };
            later.restore(&job.gen_meta());
            assert_eq!(later.disappeared(), job.disappeared());
        }

        // A drive in Linux can leave its empty folder behind.
        std::fs::remove_file(from.join(&sender.files()[2].name)).unwrap();
        let error = sender.init_data_stream_for_cm().await.unwrap_err();
        let drive = std::mem::replace(&mut sender.source_drive, Some(u64::MAX));
        assert_eq!(sender.skip_failed_file(&error).await.unwrap_err(), words::SOURCE_GONE);
        sender.source_drive = drive;
        std::fs::rename(&from, tmp.join("elsewhere")).unwrap();
        assert_eq!(sender.skip_failed_file(&error).await.unwrap_err(), words::SOURCE_GONE);
        assert_eq!(sender.file_num(), 2);
    }

    /// Both sides as they are after a list has been exchanged.
    #[cfg(unix)]
    async fn start_in_pieces(from: &Path, to: &Path, meta: &TransferJobMeta, files: usize) -> (TransferJob, TransferJob) {
        PIECE_FILES.store(files, Ordering::SeqCst);
        let pieces = Pieces { styles: (PathStyle::Unix, PathStyle::Unix), start_at: meta.start_at.clone() };
        let mut sender = TransferJob::new_read_in_pieces(9, JobType::Generic, String::new(), from.to_owned(),
            meta.file_num, true, false, true, pieces).unwrap();
        sender.restore(meta);
        let mut receiver = TransferJob::new_write(9, JobType::Generic, String::new(), to.to_owned(), meta.file_num, true,
            false, true);
        let list = sender.list_for_receiver();
        receiver.take_list(list.entries, list.piece.into_option()).await.unwrap();
        (sender, receiver)
    }

    /// Like `transfer`, with a new piece whenever one is due. Returns the largest piece.
    #[cfg(unix)]
    async fn transfer_in_pieces(sender: &mut TransferJob, receiver: &mut TransferJob, stop_at: i32,
        mut before_list: impl FnMut()) -> ResultType<usize> {
        let mut largest = sender.files.len();
        while sender.file_num() != stop_at {
            if let Some(reason) = sender.take_not_sent() {
                receiver.skip_received_file(-1, &reason).await?;
                continue;
            }
            if sender.list_goes_on && sender.file_num() as usize == sender.end_of_files() {
                before_list();
                let list = sender.next_list().await?.unwrap();
                largest = largest.max(list.entries.len());
                receiver.take_list(list.entries, list.piece.into_option()).await?;
                continue;
            }
            let file_num = sender.file_num();
            let step = match sender.init_data_stream_for_cm().await {
                Ok(Some((last_modified, file_size))) => {
                    let digest = FileTransferDigest { id: 9, file_num, last_modified, file_size, ..Default::default() };
                    receiver.inspect_receive_digest(&digest, false).await?;
                    sender.confirm(&receiver.confirm_with_offset(file_num, 0).await?).await?;
                    continue;
                }
                Ok(None) => sender.read().await,
                Err(error) => Err(error),
            };
            match step {
                Ok(Some(block)) => receiver.write(block).await?,
                Ok(None) => break,
                Err(error) => {
                    let reason = sender.skip_failed_file(&error).await.unwrap();
                    receiver.skip_received_file(file_num, &reason).await?;
                }
            }
        }
        Ok(largest)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn receive_a_folder_in_pieces() {
        let tmp = TestTempDir::new("rustdesk_pieces");
        let (from, to) = (tmp.join("from"), tmp.join("to"));
        for name in ["a/empty/deeper", "b", "y", "z"] { std::fs::create_dir_all(from.join(name)).unwrap(); }
        for index in 0..23 { std::fs::write(from.join(format!("b/{index:02}")), vec![b'x'; index]).unwrap(); }
        std::fs::write(from.join("c"), b"last").unwrap();
        let (mut sender, mut receiver) = start_in_pieces(&from, &to, &TransferJobMeta::default(), 5).await;
        // The empty folder counts, too.
        assert!(receiver.list_goes_on() && receiver.end_of_files() == 4);
        assert!(to.join("a/empty/deeper").is_dir() && !to.join("z").exists());
        // The list goes on only when its files are here, and at the right place.
        for first in [0, 4, 5] {
            let piece = FileListPiece { first, size_before: receiver.total_size(), ..Default::default() };
            assert!(receiver.take_list(Vec::new(), Some(piece)).await.is_err(), "{first}");
        }
        assert!(receiver.finalize_write(4).await.is_err());
        let mut lists = 0;
        let largest = transfer_in_pieces(&mut sender, &mut receiver, -1, || {
            lists += 1;
            if lists == 1 {
                // A file and a directory disappear and two files appear while the folder is copied. One of them is in a
                // place that has been listed already.
                std::fs::remove_file(from.join("b/11")).unwrap();
                std::fs::remove_dir(from.join("z")).unwrap();
                std::fs::write(from.join("a/late"), b"").unwrap();
                std::fs::write(from.join("y/new"), b"new").unwrap();
            }
        }).await.unwrap();
        assert_eq!((largest, sender.file_num(), receiver.end_of_files()), (5, 24, 24));
        receiver.finalize_write(24).await.unwrap();
        assert!(!receiver.list_goes_on() && receiver.finished_size() == receiver.total_size());
        for index in (0..23).filter(|index| *index != 11) {
            assert_eq!(std::fs::read(to.join(format!("b/{index:02}"))).unwrap().len(), index);
        }
        assert_eq!((std::fs::read(to.join("c")).unwrap(), std::fs::read(to.join("y/new")).unwrap()), (b"last".to_vec(), b"new".to_vec()));
        assert!(!to.join("z").exists() && !to.join("a/late").exists());
        assert_eq!(std::fs::read_dir(to.join("b")).unwrap().count(), 22);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn receive_onto_a_drive_that_refuses_names() {
        let tmp = TestTempDir::new("rustdesk_drive_names");
        let from = tmp.join("from");
        let names = [("12:30.log", "12_30 (2).log"), ("12_30.log", "12_30.log"), ("README", "README"), ("readme", "readme (2)"),
            ("what?/a|b", "what_/a_b"), ("what?/plain", "what_/plain"), ("what?/more/x*", "what_/more/x_")];
        for folder in ["what?/more", "empty?"] { std::fs::create_dir_all(from.join(folder)).unwrap(); }
        for (name, _) in names { std::fs::write(from.join(name), name).unwrap(); }
        let here = |to: &Path| -> std::collections::BTreeMap<String, String> {
            get_recursive_files(&get_string(to), true).unwrap().into_iter()
                .map(|file| (std::fs::read_to_string(to.join(&file.name)).unwrap(), file.name)).collect()
        };
        for refuses in [false, true] {
            DRIVE_REFUSES_NAMES.store(refuses, Ordering::SeqCst);
            let expected: std::collections::BTreeMap<_, _> = names.iter()
                .map(|(name, stored)| ((*name).to_owned(), if refuses { *stored } else { *name }.to_owned())).collect();
            // With an interruption after each number of files.
            for stop_at in 0..=names.len() as i32 {
                let to = tmp.join(&format!("{stop_at} at 12:30"));
                let (mut sender, mut receiver) = start_in_pieces(&from, &to, &TransferJobMeta::default(), 3).await;
                let changed = receiver.take_names_changed_here().map(|names| names.to_string());
                assert_eq!(changed.is_some(), refuses);
                assert!(changed.map_or(true, |changed| changed.contains("at 12:30 \u{2192} ")));
                transfer_in_pieces(&mut sender, &mut receiver, stop_at, || {}).await.unwrap();
                let meta = receiver.gen_meta();
                drop(receiver);
                let to = PathBuf::from(&meta.to);
                assert_eq!(to.file_name().unwrap().to_str().unwrap().contains(':'), !refuses);
                let (mut sender, mut receiver) = start_in_pieces(&from, &to, &meta, 3).await;
                transfer_in_pieces(&mut sender, &mut receiver, -1, || {}).await.unwrap();
                let num = sender.file_num();
                receiver.finalize_write(num).await.unwrap();
                assert_eq!(here(&to), expected, "{stop_at}");
                assert!(to.join(if refuses { "empty_" } else { "empty?" }).is_dir());
                assert_eq!(std::fs::read_dir(&to).unwrap().count(), 6);
            }
            // An earlier version sends its list at once and does not know these names.
            let to = tmp.join("earlier");
            let mut sender = TransferJob::new_read(9, JobType::Generic, String::new(), from.clone(), 0, true, false, true).unwrap();
            let mut receiver = TransferJob::new_write(9, JobType::Generic, String::new(), to.clone(), 0, true, false, true);
            receiver.take_list(sender.files().clone(), None).await.unwrap();
            transfer(&mut sender, &mut receiver).await.unwrap();
            assert_eq!(here(&to), expected);
            std::fs::remove_dir_all(&to).unwrap();
            // A single file.
            let mut sender = TransferJob::new_read(9, JobType::Generic, String::new(), from.join("what?/a|b"), 0, true, false,
                true).unwrap();
            let mut receiver = TransferJob::new_write(9, JobType::Generic, String::new(), tmp.join("a|b"), 0, true, false, true);
            receiver.take_list(sender.files().clone(), None).await.unwrap();
            transfer(&mut sender, &mut receiver).await.unwrap();
            assert_eq!(std::fs::read(tmp.join(if refuses { "a_b" } else { "a|b" })).unwrap(), b"what?/a|b");
        }
        DRIVE_REFUSES_NAMES.store(false, Ordering::SeqCst);
        PIECE_FILES.store(10_000, Ordering::SeqCst);
        // A hostile sender cannot leave the folder with these names either.
        let mut receiver = TransferJob::new_write(9, JobType::Generic, String::new(), tmp.join("to"), 0, true, false, true);
        receiver.names_of_drive = Some(receive::DriveNames::OfWindows);
        let names = WindowsNames { names: vec!["a".to_owned()], stored: vec!["../a".to_owned()], ..Default::default() };
        let piece = FileListPiece { windows_names: Some(names).into(), ..Default::default() };
        receiver.take_list(vec![new_file_entry("a"), new_file_entry("b")], Some(piece)).await.unwrap();
        assert!(receiver.target().is_err());
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn receive_both_files_whose_names_are_one_here() {
        let tmp = TestTempDir::new("rustdesk_one_of_each_case");
        let from = tmp.join("from");
        // The same size and the same time, so only the content tells them apart.
        let names = [("README", "README"), ("readme", "readme (2)"), ("sub/A.txt", "sub/A.txt"), ("sub/a.txt", "sub/a (2).txt"),
            ("sub/what?", "sub/what?"), ("sub/x", "sub/x")];
        std::fs::create_dir_all(from.join("sub")).unwrap();
        for (index, (name, _)) in names.iter().enumerate() {
            std::fs::write(from.join(name), format!("content {index}")).unwrap();
            filetime::set_file_mtime(from.join(name), filetime::FileTime::from_unix_time(1_700_000_000, 0)).unwrap();
        }
        let expected: std::collections::BTreeMap<_, _> = names.iter().enumerate()
            .map(|(index, (_, here))| ((*here).to_owned(), format!("content {index}"))).collect();
        let here = |to: &Path| -> std::collections::BTreeMap<String, String> {
            get_recursive_files(&get_string(to), true).unwrap().into_iter()
                .map(|file| (file.name.clone(), std::fs::read_to_string(to.join(&file.name)).unwrap())).collect()
        };
        for asks_ahead in [true, false] {
            let to = tmp.join(&format!("{asks_ahead}/no case/to"));
            std::fs::create_dir_all(&to).unwrap();
            // The second attempt finds everything here.
            for resumes in [false, true] {
                let pieces = Pieces { styles: (PathStyle::Unix, PathStyle::Unix), start_at: String::new() };
                let mut sender = TransferJob::new_read_in_pieces(9, JobType::Generic, String::new(), from.clone(), 0, true,
                    false, true, pieces).unwrap();
                let mut receiver = TransferJob::new_write(9, JobType::Generic, String::new(), to.clone(), 0, true, false, true);
                receiver.is_resume = resumes;
                let list = sender.list_for_receiver();
                receiver.take_list(list.entries, list.piece.into_option()).await.unwrap();
                assert_eq!(receiver.take_names_changed_here().unwrap().to_string(), "2 names changed, e.g. a.txt \u{2192} a (2).txt");
                if asks_ahead { sender.announce_ahead(); }
                let mut wire = Wire { sender, receiver, on_the_way: Default::default(), upload: false, waits: false, end: None,
                    dead: Vec::new(), unheard: Vec::new(), on_the_way_back: Default::default(), ways: 0 };
                wire.run().await;
                assert_eq!((wire.end, here(&to)), (Some(None), expected.clone()), "{asks_ahead} {resumes}");
            }
        }
        // An earlier version sends its list at once and does not know these names.
        let to = tmp.join("earlier/no case/to");
        std::fs::create_dir_all(&to).unwrap();
        let mut sender = TransferJob::new_read(9, JobType::Generic, String::new(), from, 0, true, false, true).unwrap();
        let mut receiver = TransferJob::new_write(9, JobType::Generic, String::new(), to.clone(), 0, true, false, true);
        receiver.take_list(sender.files().clone(), None).await.unwrap();
        transfer(&mut sender, &mut receiver).await.unwrap();
        assert_eq!(here(&to), expected);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn receive_goes_on_and_keeps_what_was_changed_meanwhile() {
        for upload in [true, false] {
            let tmp = TestTempDir::new("rustdesk_changed_meanwhile");
            let (from, to) = (tmp.join("from"), tmp.join("to"));
            for folder in [&from, &to] { std::fs::create_dir_all(folder).unwrap(); }
            for name in ["1 old", "2 edited", "3 moved", "4 new"] { std::fs::write(from.join(name), b"abcdef").unwrap(); }
            for name in ["1 old", "2 edited", "moved"] { std::fs::write(to.join(name), b"old").unwrap(); }
            filetime::set_file_mtime(to.join("moved"), filetime::FileTime::from_unix_time(1_600_000_000, 0)).unwrap();
            let start = || {
                let sender = TransferJob::new_read(9, JobType::Generic, String::new(), from.clone(), 0, false, false, true).unwrap();
                let receiver = TransferJob::new_write(9, JobType::Generic, String::new(), to.clone(), 0, false, false, true)
                    .with_files(sender.files().clone()).unwrap();
                (sender, receiver)
            };
            // The user has agreed to replace all files, and the connection is lost.
            let (mut sender, mut receiver) = start();
            let viewer = if upload { &mut sender } else { &mut receiver };
            viewer.set_overwrite_strategy(Some(true));
            let meta = viewer.gen_meta();
            assert_eq!(viewer.age(), 0);
            std::thread::sleep(std::time::Duration::from_millis(200));
            std::fs::write(to.join("2 edited"), b"mine").unwrap();
            std::fs::rename(to.join("moved"), to.join("3 moved")).unwrap();
            let (mut sender, mut receiver) = start();
            let viewer = if upload { &mut sender } else { &mut receiver };
            viewer.restore(&meta);
            assert!(viewer.default_overwrite_strategy() == Some(true) && viewer.age() >= 200);
            assert_eq!(viewer.gen_meta().began, meta.began);
            // The clock of the receiver does not matter.
            if upload { receiver.set_age(sender.age()); }
            let result = transfer(&mut sender, &mut receiver).await.unwrap_err().to_string();
            for (name, content) in [("1 old", &b"abcdef"[..]), ("2 edited", b"mine"), ("3 moved", b"old"), ("4 new", b"abcdef")] {
                assert_eq!(std::fs::read(to.join(name)).unwrap(), content, "{name}");
                assert_eq!(result.contains(&format!("{name}: there is a file with this name that was changed after")),
                    content.len() < 6, "{result}");
            }
        }
        // An older receiver tells only the time of its file.
        let tmp = TestTempDir::new("rustdesk_changed_meanwhile");
        std::fs::create_dir_all(&tmp.path).unwrap();
        for name in ["1", "2", "3"] { std::fs::write(tmp.join(name), b"abcdef").unwrap(); }
        let read = || TransferJob::new_read(9, JobType::Generic, String::new(), tmp.path.clone(), 0, false, false, true).unwrap();
        let mut sender = read();
        let digest = |last_modified| FileTransferDigest { id: 9, file_num: 1, last_modified, ..Default::default() };
        assert_eq!(sender.continues(&digest(2_000), false), None);
        sender.restore(&TransferJobMeta { began: 2_000_000, overwrite: Some(true), ..Default::default() });
        assert_eq!((sender.continues(&digest(1_999), false), sender.earlier_failures().with(None)), (None, None));
        assert_eq!(sender.continues(&digest(2_000), false), Some(false));
        sender.start_num = 3;
        assert!(sender.earlier_failures().with(None).unwrap().contains("2: there is a file with this name"));
        // It takes only a number, and another file has got the one of the third file.
        sender.file_num = 2;
        sender.enable_overwrite_detection = false;
        let mut meta = sender.gen_meta();
        assert_eq!((meta.file_num, meta.start_here.as_str()), (2, "3"));
        meta.start_here = "2".to_owned();
        let mut sender = read();
        sender.restore(&meta);
        assert_eq!(sender.file_num(), 1);
        // A saved answer without a time says nothing about the files that are here now.
        let mut sender = read();
        sender.restore(&TransferJobMeta { overwrite: Some(true), ..Default::default() });
        assert_eq!((sender.default_overwrite_strategy(), sender.age()), (None, 0));
    }

    #[tokio::test]
    async fn receive_the_same_file_twice_at_once() {
        let pause = || tokio::time::sleep(receive::PATIENCE);
        for same_connection in [true, false] {
            let tmp = TestTempDir::new("rustdesk_same_file");
            std::fs::create_dir_all(&tmp.path).unwrap();
            let mut first = receive_job(&tmp.path, &[("file", 6), ("other", 3)]);
            let mut second = receive_job(&tmp.path, &[("file", 6)]);
            (first.conn_id, second.conn_id) = (1, if same_connection { 1 } else { 2 });
            first.inspect_receive_digest(&receive_digest(0, 6), true).await.unwrap();
            first.confirm_with_offset(0, 0).await.unwrap();
            first.write(receive_block(0, b"abc")).await.unwrap();
            pause().await;
            let asked = std::time::Instant::now();
            let answer = second.inspect_receive_digest(&receive_digest(0, 6), true).await.unwrap().0;
            assert_eq!(second.waiting_digest(), (!same_connection).then(|| receive_digest(0, 6)));
            first.tick().await.unwrap();
            if same_connection {
                // It does not wait, and the first one goes on.
                assert!(matches!(answer, DigestCheckResult::NoSuchFile) && asked.elapsed() < std::time::Duration::from_secs(1));
                first.write(receive_block(0, b"def")).await.unwrap();
            } else {
                assert!(matches!(answer, DigestCheckResult::InUse));
                let answer = second.inspect_receive_digest(&receive_digest(0, 6), true).await.unwrap().0;
                assert!(matches!(answer, DigestCheckResult::NeedConfirm(saved) if saved.transferred_size == 3));
                assert!(second.waiting_digest().is_none());
                // The rest of the file comes nevertheless.
                first.write(receive_block(0, b"def")).await.unwrap();
            }
            first.inspect_receive_digest(&receive_digest(1, 3), true).await.unwrap();
            first.confirm_with_offset(1, 0).await.unwrap();
            first.write(receive_block(1, b"xyz")).await.unwrap();
            let result = first.finalize_write(2).await.err().map(|error| error.to_string());
            assert_eq!(result.is_none(), same_connection, "{result:?}");
            assert!(result.map_or(true, |result| result.contains("file: another transfer")));
            assert_eq!((tmp.join("file").exists(), std::fs::read(tmp.join("other")).unwrap()), (same_connection, b"xyz".to_vec()));
        }
        // A single file fails as a whole. If nobody lets go, the second one does not wait for ever.
        let tmp = TestTempDir::new("rustdesk_same_file");
        std::fs::create_dir_all(&tmp.path).unwrap();
        let mut jobs: Vec<_> = (1..=3).map(|connection| {
            let mut job = receive_job(&tmp.path, &[("file", 6)]);
            job.conn_id = connection;
            job
        }).collect();
        jobs[0].inspect_receive_digest(&receive_digest(0, 6), true).await.unwrap();
        jobs[0].confirm_with_offset(0, 0).await.unwrap();
        jobs[0].write(receive_block(0, b"abc")).await.unwrap();
        pause().await;
        for is_waiting in [true, false] {
            let answer = jobs[1].inspect_receive_digest(&receive_digest(0, 6), true).await.unwrap().0;
            assert_eq!(matches!(answer, DigestCheckResult::InUse), is_waiting);
            pause().await;
        }
        jobs[0].tick().await.unwrap();
        assert!(matches!(jobs[2].inspect_receive_digest(&receive_digest(0, 6), true).await.unwrap().0, DigestCheckResult::InUse));
        assert!(jobs[0].tick().await.unwrap_err().to_string().contains("another transfer"));
        assert!(matches!(jobs[2].inspect_receive_digest(&receive_digest(0, 6), true).await.unwrap().0,
            DigestCheckResult::NeedConfirm(saved) if saved.transferred_size == 3));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn receive_says_that_the_rest_of_a_folder_is_missing() {
        let tmp = TestTempDir::new("rustdesk_folder_gone");
        let (from, to) = (tmp.join("from"), tmp.join("to"));
        for folder in ["a/deep", "b"] { std::fs::create_dir_all(from.join(folder)).unwrap(); }
        for name in ["a/deep/1", "a/deep/3", "b/4"] { std::fs::write(from.join(name), name).unwrap(); }
        std::fs::write(from.join("a/file"), b"no folder any more").unwrap();
        for (start_at, first, missing) in [("a/deep/1", "a/deep/1", None), ("a/deep/2", "a/deep/3", None), ("a/gone/2", "b/4", Some("a/gone")),
            ("a/file/2", "a/file", Some("a/file")), ("aa/deep/1", "b/4", Some("aa"))] {
            let meta = TransferJobMeta { start_at: start_at.to_owned(), file_num: 7, ..Default::default() };
            let (mut sender, _) = start_in_pieces(&from, &to, &meta, 10).await;
            assert_eq!((sender.file_num(), sender.file(7).unwrap().name.as_str()), (7, first), "{start_at}");
            let not_sent = sender.take_not_sent().unwrap_or_default();
            assert_eq!(not_sent, missing.map_or(String::new(), |folder| format!("{folder}: this folder is gone")),
                "{start_at}");
        }
        PIECE_FILES.store(10_000, Ordering::SeqCst);
    }

    /// Two computers and the messages between them.
    #[cfg(unix)]
    struct Wire {
        sender: TransferJob,
        receiver: TransferJob,
        on_the_way: std::collections::VecDeque<Sent>,
        /// Whether the sender is the viewer. The viewer remembers the job and decides about existing files.
        upload: bool,
        waits: bool,
        end: Option<Option<String>>,
        /// Jobs of the receiver whose connection is lost without their knowledge.
        dead: Vec<TransferJob>,
        /// What these jobs have told, to nobody.
        unheard: Vec<String>,
        /// Answers for files that were announced ahead, on their way to the sender.
        on_the_way_back: std::collections::VecDeque<FileAheadAnswers>,
        /// How often one side could do nothing until the other one had answered.
        ways: usize,
    }

    #[cfg(unix)]
    enum Sent {
        List(FileDirectory),
        Ahead(FileTransferAhead),
        Bundle(FileTransferBundle),
        Digest(FileTransferDigest),
        Block(FileTransferBlock),
        Skipped(i32, String),
        Done(i32),
    }

    #[cfg(unix)]
    impl Wire {
        async fn send(&mut self) {
            let sender = &mut self.sender;
            if self.waits { return; }
            if let Some(reason) = sender.take_not_sent() { return self.on_the_way.push_back(Sent::Skipped(-1, reason)); }
            if let Some(list) = sender.next_list().await.unwrap() { return self.on_the_way.push_back(Sent::List(list)); }
            if let Some(ahead) = sender.next_announcement().await.unwrap() { return self.on_the_way.push_back(Sent::Ahead(ahead)); }
            if !sender.is_read_step_ready() { return; }
            if let Some(bundle) = sender.next_bundle().await.unwrap() { return self.on_the_way.push_back(Sent::Bundle(bundle)); }
            let file_num = sender.file_num();
            let step = match sender.init_data_stream_for_cm().await {
                Ok(Some((last_modified, file_size))) => {
                    self.waits = true;
                    self.ways += 1;
                    return self.on_the_way.push_back(Sent::Digest(FileTransferDigest { id: 9, file_num, last_modified,
                        file_size, is_resume: true, ..Default::default() }));
                }
                Ok(None) => sender.read().await,
                Err(error) => Err(error),
            };
            self.on_the_way.push_back(match step {
                Ok(Some(block)) => Sent::Block(block),
                Ok(None) => { self.waits = true; Sent::Done(file_num) }
                Err(error) => Sent::Skipped(file_num, sender.skip_failed_file(&error).await.unwrap()),
            });
        }

        /// If a dead job has the part, the file is looked at again at each tick.
        async fn inspect(&mut self, digest: &FileTransferDigest) -> DigestCheckResult {
            loop {
                match self.receiver.inspect_receive_digest(digest, true).await.unwrap().0 {
                    DigestCheckResult::InUse => assert_eq!(self.receiver.waiting_digest().as_ref(), Some(digest)),
                    found => return found,
                }
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
                for job in &mut self.dead {
                    job.tick().await.unwrap();
                    self.unheard.extend(job.take_untold_failures().into_iter().map(|(_, told)| told));
                }
            }
        }

        fn receive_back(&mut self) {
            if let Some(answers) = self.on_the_way_back.pop_front() { self.sender.take_answers_ahead(&answers).unwrap(); }
        }

        async fn receive(&mut self) {
            let Some(message) = self.on_the_way.pop_front() else { return };
            // The answer to a digest comes after those that were given before.
            if matches!(message, Sent::Digest(_)) { while !self.on_the_way_back.is_empty() { self.receive_back(); } }
            match message {
                Sent::Ahead(ahead) => {
                    let (overwrite, resumes) = if self.upload { (ahead.overwrite, ahead.resumes) }
                        else { (self.receiver.default_overwrite_strategy(), self.receiver.is_resume) };
                    self.on_the_way_back.push_back(self.receiver.look_ahead(&ahead, overwrite, resumes).await.unwrap());
                }
                Sent::Bundle(bundle) => self.receiver.write_bundle(bundle).await.unwrap(),
                Sent::List(list) => self.receiver.take_list(list.entries, list.piece.into_option()).await.unwrap(),
                Sent::Block(block) => self.receiver.write(block).await.unwrap(),
                Sent::Skipped(file_num, reason) => self.receiver.skip_received_file(file_num, &reason).await.unwrap(),
                Sent::Done(file_num) => {
                    let result = self.receiver.finalize_write(file_num).await.err().map(|error| error.to_string());
                    self.end = Some(if self.upload { self.sender.earlier_failures().with(result) } else { result });
                }
                Sent::Digest(digest) => {
                    let answer = match self.inspect(&digest).await {
                        DigestCheckResult::InUse => unreachable!(),
                        DigestCheckResult::Refused => Some(self.request(digest.file_num, true)),
                        DigestCheckResult::NoSuchFile =>
                            Some(self.receiver.confirm_with_offset(digest.file_num, 0).await.unwrap()),
                        DigestCheckResult::NeedConfirm(found) => {
                            let viewer = if self.upload { &mut self.sender } else { &mut self.receiver };
                            // Somebody who changes the source meanwhile wants the new file.
                            let overwrite = viewer.continues(&found, true).unwrap_or(true);
                            if !overwrite {
                                let answer = self.request(digest.file_num, true);
                                self.receiver.confirm(&answer).await.unwrap();
                                Some(answer)
                            } else {
                                let offset = if found.is_identical { found.transferred_size } else { 0 };
                                let (first, second) = if self.upload { (&mut self.sender, &mut self.receiver) }
                                    else { (&mut self.receiver, &mut self.sender) };
                                let answer = first.confirm_with_offset(digest.file_num, offset).await.unwrap();
                                second.confirm(&answer).await.unwrap();
                                if let Some(start) = second.take_untold_start() { first.begins_at(&start).await.unwrap(); }
                                None
                            }
                        }
                    };
                    if let Some(answer) = answer { self.sender.confirm(&answer).await.unwrap(); }
                    self.waits = false;
                }
            }
            for (file_num, failure) in self.receiver.take_untold_failures() { self.sender.note_failure(file_num, &failure); }
        }

        fn request(&self, file_num: i32, skip: bool) -> FileTransferSendConfirmRequest {
            FileTransferSendConfirmRequest { id: 9, file_num,
                union: Some(file_transfer_send_confirm_request::Union::Skip(skip)), ..Default::default() }
        }

        fn viewer(&self) -> &TransferJob { if self.upload { &self.sender } else { &self.receiver } }
    }

    /// Both sides of a job that asks ahead, with the whole list.
    #[cfg(unix)]
    async fn wire_that_asks_ahead(tmp: &TestTempDir) -> Wire {
        PIECE_FILES.store(10_000, Ordering::SeqCst);
        let pieces = Pieces { styles: (PathStyle::Unix, PathStyle::Unix), start_at: String::new() };
        let mut sender = TransferJob::new_read_in_pieces(9, JobType::Generic, String::new(), tmp.join("from"), 0, true, false,
            true, pieces).unwrap();
        let mut receiver = TransferJob::new_write(9, JobType::Generic, String::new(), tmp.join("to"), 0, true, false, true);
        let list = sender.list_for_receiver();
        receiver.take_list(list.entries, list.piece.into_option()).await.unwrap();
        sender.announce_ahead();
        Wire { sender, receiver, on_the_way: Default::default(), upload: false, waits: false, end: None, dead: Vec::new(), unheard: Vec::new(),
            on_the_way_back: Default::default(), ways: 0 }
    }

    #[cfg(unix)]
    impl Wire {
        /// Both computers do what they can, and then everything arrives. Returns how often that was necessary.
        async fn run(&mut self) -> usize {
            let mut ways = 0;
            while self.end.is_none() {
                assert!(ways < 100_000, "nothing goes on");
                ways += 1;
                while !self.waits && self.sender.is_read_step_ready() { self.send().await; }
                while !self.on_the_way.is_empty() { self.receive().await; }
                while !self.on_the_way_back.is_empty() { self.receive_back(); }
            }
            ways
        }
    }

    /// The reason for all of this: a line that is slow to answer costs a folder a few ways and not one for each file.
    #[cfg(unix)]
    #[tokio::test]
    async fn small_files_do_not_wait_for_each_other() {
        const FILES: usize = 1000;
        let tmp = TestTempDir::new("rustdesk_ways");
        std::fs::create_dir_all(tmp.join("from")).unwrap();
        for index in 0..FILES {
            // Some are larger than a message, and some are empty.
            let size = if index % 100 == 0 { 300_000 } else { index * 7 };
            std::fs::write(tmp.join("from").join(format!("{index:04}")), vec![index as u8; size]).unwrap();
        }
        let mut wire = wire_that_asks_ahead(&tmp).await;
        let ways = wire.run().await;
        assert_eq!(wire.end, Some(None));
        assert!(ways < 12, "{ways} ways for {FILES} files");
        assert_eq!((wire.sender.finished_size(), wire.receiver.finished_size()),
            (wire.sender.total_size(), wire.receiver.total_size()));
        for index in 0..FILES {
            let name = format!("{index:04}");
            assert_eq!(std::fs::read(tmp.join("to").join(&name)).unwrap(), std::fs::read(tmp.join("from").join(&name)).unwrap());
        }
        assert_eq!(std::fs::read_dir(tmp.join("to")).unwrap().count(), FILES);

        // The same folder again. What the user has decided for all files needs no question for each of them.
        for (overwrite, resumes) in [(Some(true), false), (Some(false), false), (None, true)] {
            let changed = tmp.join("to/0005");
            std::fs::write(&changed, "mine").unwrap();
            let mut wire = wire_that_asks_ahead(&tmp).await;
            wire.receiver.set_overwrite_strategy(overwrite);
            wire.receiver.is_resume = resumes;
            let ways = wire.run().await;
            assert!(ways < 20, "{overwrite:?} {resumes}: {ways} ways");
            // Without a decision, only the changed file was a question. This test says yes to every question.
            assert_eq!(std::fs::read(&changed).unwrap() == b"mine", overwrite == Some(false), "{overwrite:?} {resumes}");
        }
    }

    /// An answer is about the moment in which it was given.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_file_that_appears_after_the_answer_stays() {
        let tmp = TestTempDir::new("rustdesk_appears");
        for folder in ["from", "to"] { std::fs::create_dir_all(tmp.join(folder)).unwrap(); }
        for name in ["1 new", "2 the same", "3 large", "4 a folder", "5 changes there", "6 goes there", "7 last",
            "8 large one changes", "9 same length"] {
            std::fs::write(tmp.join("from").join(name), if name.contains("large") { vec![b'x'; 200_000] } else { b"sent".to_vec() }).unwrap();
        }
        let mut wire = wire_that_asks_ahead(&tmp).await;
        // The question and the answer.
        wire.send().await;
        wire.receive().await;
        assert_eq!(wire.on_the_way_back[0].answers.len(), 9);
        for name in ["1 new", "3 large"] { std::fs::write(tmp.join("to").join(name), "my own").unwrap(); }
        std::fs::create_dir(tmp.join("to/4 a folder")).unwrap();
        std::fs::copy(tmp.join("from/2 the same"), tmp.join("to/2 the same")).unwrap();
        let time = filetime::FileTime::from_last_modification_time(&std::fs::metadata(tmp.join("from/2 the same")).unwrap());
        filetime::set_file_mtime(tmp.join("to/2 the same"), time).unwrap();
        std::fs::write(tmp.join("from/5 changes there"), "sent later").unwrap();
        std::fs::remove_file(tmp.join("from/6 goes there")).unwrap();
        std::fs::write(tmp.join("from/8 large one changes"), vec![b'y'; 200_010]).unwrap();
        std::fs::write(tmp.join("from/9 same length"), "tnes").unwrap();
        let later = filetime::FileTime::from_unix_time(time.unix_seconds() + 100, 0);
        filetime::set_file_mtime(tmp.join("from/9 same length"), later).unwrap();
        wire.run().await;
        let told = wire.end.unwrap().unwrap();
        for text in ["1 new as \"1 new (1)\"", "3 large as \"3 large (1)\"", "4 a folder: a directory has the name"] {
            assert!(told.contains(text), "{}: {}", text, told);
        }
        let here = |name: &str| std::fs::read(tmp.join("to").join(name)).map(|content| String::from_utf8(content).unwrap()).ok();
        for (name, content) in [("1 new", "my own"), ("1 new (1)", "sent"), ("2 the same", "sent"), ("3 large", "my own"),
            ("5 changes there", "sent later"), ("7 last", "sent"), ("9 same length", "tnes")] {
            assert_eq!(here(name).as_deref(), Some(content), "{name}");
        }
        assert_eq!(here("3 large (1)").unwrap().len(), 200_000);
        assert!(here("8 large one changes").unwrap() == "y".repeat(200_010));
        let found = std::fs::metadata(tmp.join("to/9 same length")).unwrap();
        assert_eq!(filetime::FileTime::from_last_modification_time(&found), later);
        assert!(here("6 goes there").is_none() && here("2 the same (1)").is_none());
        // Nothing else, and no part is left.
        assert_eq!(std::fs::read_dir(tmp.join("to")).unwrap().count(), 10);
    }

    /// The connection can be lost after a file has got another name. Two files instead of one would be a riddle.
    #[cfg(unix)]
    #[tokio::test]
    async fn another_name_is_told_after_an_outage_too() {
        let tmp = TestTempDir::new("rustdesk_renamed_told");
        for folder in ["from", "to"] { std::fs::create_dir_all(tmp.join(folder)).unwrap(); }
        for index in 0..100 { std::fs::write(tmp.join("from").join(format!("{index:03}")), format!("sent {index}")).unwrap(); }
        let mut wire = wire_that_asks_ahead(&tmp).await;
        wire.upload = true;
        wire.send().await;
        wire.receive().await;
        std::fs::write(tmp.join("to/001"), "mine").unwrap();
        // Until the names of the first files are there.
        while !tmp.join("to/001 (1)").exists() {
            wire.receive_back();
            wire.send().await;
            wire.receive().await;
        }
        let saved = wire.sender.gen_meta();
        assert!(saved.file_num < 100);
        // In this attempt the receiver itself tells it at the end, so the sender does not repeat it.
        assert_eq!(wire.sender.earlier_failures().with(None), None);
        let told = "saved under another name, because another file has got the name meanwhile: 001 as \"001 (1)\"";
        let mut next = wire_that_asks_ahead(&tmp).await;
        next.sender.restore(&saved);
        next.sender.start_num = 50;
        assert_eq!(next.sender.earlier_failures().with(None).as_deref(), Some(told));
        // And once more, if the connection is lost again.
        assert_eq!(next.sender.gen_meta().failures.with(None).as_deref(), Some(told));
    }

    /// Most of a folder is here already. After an outage nobody looks at all of it once more.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_later_attempt_begins_at_the_first_missing_file() {
        let tmp = TestTempDir::new("rustdesk_first_missing");
        for folder in ["from", "to"] { std::fs::create_dir_all(tmp.join(folder)).unwrap(); }
        let is_missing = |index: usize| (100..110).contains(&index) || index == 700;
        for index in 0..1000 {
            let name = format!("{index:04}");
            std::fs::write(tmp.join("from").join(&name), "content").unwrap();
            if is_missing(index) { continue; }
            std::fs::copy(tmp.join("from").join(&name), tmp.join("to").join(&name)).unwrap();
            let time = filetime::FileTime::from_last_modification_time(&std::fs::metadata(tmp.join("from").join(&name)).unwrap());
            filetime::set_file_mtime(tmp.join("to").join(&name), time).unwrap();
        }
        let mut wire = wire_that_asks_ahead(&tmp).await;
        wire.receiver.is_resume = true;
        let (mut furthest, mut most_there, mut steps) = (0, 0, 0);
        while wire.end.is_none() {
            wire.send().await;
            wire.receive().await;
            wire.receive_back();
            // Otherwise a second has to pass.
            steps += 1;
            if steps % 25 == 0 { wire.receiver.save_files().await.unwrap(); }
            let meta = wire.receiver.gen_meta();
            // Nothing that is not saved yet lies before it.
            wire.receiver.saved().await.unwrap();
            let first_missing = (0..1000).find(|index| !tmp.join("to").join(format!("{index:04}")).exists()).unwrap_or(1000);
            assert!(meta.file_num as usize <= first_missing, "{} {first_missing}", meta.file_num);
            // The sender knows it less exactly, and must not take a file for saved that has only arrived.
            let meta_there = wire.sender.gen_meta();
            assert!(meta_there.file_num as usize <= first_missing, "sender: {} {first_missing}", meta_there.file_num);
            most_there = most_there.max(meta_there.file_num);
            // Before the content of this one is here.
            if first_missing == 700 && wire.receiver.unsaved.is_empty() { furthest = furthest.max(meta.file_num); }
        }
        assert_eq!((wire.end, furthest, most_there), (Some(None), 700, 700));
    }

    /// The drive has not said yet that it has them, and its power may go.
    #[cfg(unix)]
    #[tokio::test]
    async fn files_that_the_drive_still_works_on_are_not_saved() {
        let tmp = TestTempDir::new("rustdesk_still_saving");
        std::fs::create_dir_all(tmp.join("from")).unwrap();
        for index in 0..70 { std::fs::write(tmp.join("from").join(format!("{index:03}")), "content").unwrap(); }
        let mut wire = wire_that_asks_ahead(&tmp).await;
        let mut asked = Vec::new();
        while asked.len() < 3 { asked.push(wire.sender.next_announcement().await.unwrap().unwrap()); }
        let mut receiver = wire.receiver;
        for ahead in &asked[..2] { assert_eq!(receiver.look_ahead(ahead, None, false).await.unwrap().saved, 0); }
        let bundle = |files: std::ops::Range<i32>| FileTransferBundle { id: 9, sizes: vec![7; files.len()],
            data: b"content".repeat(files.len()).into(), files: files.collect(), ..Default::default() };
        receiver.write_bundle(bundle(0..32)).await.unwrap();
        assert!(receiver.is_busy() && !receiver.has_room(1));
        assert_eq!((receiver.file_num(), receiver.gen_meta().file_num), (32, 0));
        assert_eq!(receiver.look_ahead(&asked[2], None, false).await.unwrap().saved, 0);
        receiver.saved().await.unwrap();
        assert_eq!((receiver.is_busy(), receiver.has_room(32), receiver.gen_meta().file_num), (false, true, 32));
        // Fewer files than are saved at once, but more would be too many.
        receiver.write_bundle(bundle(32..40)).await.unwrap();
        assert_eq!((receiver.is_busy(), receiver.gen_meta().file_num), (false, 32));
        assert!(receiver.has_room(24) && !receiver.has_room(25) && receiver.is_busy());
        receiver.saved().await.unwrap();
        assert_eq!(receiver.gen_meta().file_num, 40);
    }

    /// An earlier attempt has brought these files. If it was killed, the drive may not have their names yet.
    #[cfg(unix)]
    #[tokio::test]
    async fn files_that_are_here_count_when_the_drive_has_them() {
        let tmp = TestTempDir::new("rustdesk_earlier_files");
        for folder in ["from", "to"] { std::fs::create_dir_all(tmp.join(folder)).unwrap(); }
        for index in 0..40 {
            let name = format!("{index:03}");
            std::fs::write(tmp.join("from").join(&name), "content").unwrap();
            std::fs::copy(tmp.join("from").join(&name), tmp.join("to").join(&name)).unwrap();
            let time = filetime::FileTime::from_last_modification_time(&std::fs::metadata(tmp.join("from").join(&name)).unwrap());
            filetime::set_file_mtime(tmp.join("to").join(&name), time).unwrap();
        }
        for has_other in [false, true] {
            let mut wire = wire_that_asks_ahead(&tmp).await;
            let mut receiver = wire.receiver;
            receiver.conn_id = 2;
            for (is_first, file_num) in [(true, 32), (false, 40)] {
                let ahead = wire.sender.next_announcement().await.unwrap().unwrap();
                let answers = receiver.look_ahead(&ahead, None, true).await.unwrap();
                assert!(answers.answers.iter().all(|answer| *answer == Answer::Skip.into()));
                // The second time, the drive has everything that was here the first time. Unless the job of a dead connection
                // has given names since then.
                let is_known = !is_first && !has_other;
                assert_eq!((answers.saved, receiver.file_num()), (if is_known { 40 } else { file_num / 40 * 32 }, file_num));
                assert_eq!(receiver.has_room(1), is_known);
                receiver.saved().await.unwrap();
                // After the last one, a later attempt begins with it.
                assert_eq!(receiver.gen_meta().file_num, file_num.min(39));
                if has_other && is_first {
                    let mut dead = receive_job(&tmp.join("to"), &[("other", 6)]);
                    dead.conn_id = 1;
                    dead.inspect_receive_digest(&receive_digest(0, 6), true).await.unwrap();
                    dead.confirm_with_offset(0, 0).await.unwrap();
                    dead.write(receive_block(0, b"abcdef")).await.unwrap();
                    dead.finish_current_write_file().await.unwrap();
                    dead.begin_saving().await.unwrap();
                    dead.saved().await.unwrap();
                }
            }
        }
    }

    /// The connection of a job is dead. While its drive is at work with other files, the next job already gets the part.
    #[tokio::test]
    async fn a_dead_job_gives_way_while_its_drive_is_at_work() {
        for is_piece in [false, true] {
            let tmp = TestTempDir::new("rustdesk_gives_way");
            let mut dead = receive_job(&tmp.path, &[("file", 6), ("other", 6)]);
            dead.conn_id = 1;
            dead.inspect_receive_digest(&receive_digest(0, 6), true).await.unwrap();
            dead.confirm_with_offset(0, 0).await.unwrap();
            dead.write(receive_block(0, b"abc")).await.unwrap();
            let (end, stalled) = std::sync::mpsc::channel();
            dead.saving = Some(Saving::stalled((!is_piece).then(|| (0, "file".to_owned())), stalled));
            tokio::time::sleep(receive::PATIENCE).await;
            let mut next = receive_job(&tmp.path, &[("file", 6)]);
            next.conn_id = 2;
            let found = next.inspect_receive_digest(&receive_digest(0, 6), true).await.unwrap().0;
            assert!(matches!(found, DigestCheckResult::InUse));
            dead.tick().await.unwrap();
            assert_eq!(dead.incoming.is_some(), is_piece);
            // A piece of this very file has to be written first.
            end.send(()).unwrap();
            while dead.is_busy() { dead.tick().await.unwrap(); tokio::time::sleep(std::time::Duration::from_millis(1)).await; }
            dead.tick().await.unwrap();
            assert!(dead.incoming.is_none());
            let found = next.inspect_receive_digest(&receive_digest(0, 6), true).await.unwrap().0;
            assert!(matches!(found, DigestCheckResult::NeedConfirm(saved) if saved.transferred_size == 3), "{is_piece}");
        }
    }

    /// The program can end when the job has.
    #[tokio::test]
    async fn the_end_of_a_job_waits_for_its_drive() {
        let tmp = TestTempDir::new("rustdesk_end_waits");
        let mut job = receive_job(&tmp.path, &[("file", 6), ("other", 6)]);
        job.inspect_receive_digest(&receive_digest(0, 6), true).await.unwrap();
        job.confirm_with_offset(0, 0).await.unwrap();
        job.write(receive_block(0, b"abcdef")).await.unwrap();
        job.finish_current_write_file().await.unwrap();
        job.begin_saving().await.unwrap();
        assert!(job.is_busy());
        tokio::task::spawn_blocking(move || job.end()).await.unwrap();
        assert_eq!(std::fs::read(tmp.join("file")).unwrap(), b"abcdef");
        assert_eq!(std::fs::read_dir(&tmp.path).unwrap().count(), 1);
        // However long it takes.
        let (end, stalled) = std::sync::mpsc::channel();
        let mut job = receive_job(&tmp.path, &[("other", 6)]);
        job.saving = Some(Saving::stalled(Some((0, "other".to_owned())), stalled));
        let ending = tokio::task::spawn_blocking(move || job.end());
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert!(!ending.is_finished());
        end.send(()).unwrap();
        ending.await.unwrap();
    }

    #[test]
    fn a_new_job_does_not_get_the_number_of_a_restored_one() {
        let first = get_next_job_id().unwrap();
        for restored in [first + 1000, first] {
            keep_job_id(restored);
            assert!(get_next_job_id().unwrap() > first + 1000);
        }
    }

    /// After a power failure, a part can have its size without its content. The user does not have to do anything about it.
    #[tokio::test]
    async fn a_part_with_other_content_begins_again() {
        for (is_upload, part) in [(true, b"abc"), (true, b"\0\0\0"), (false, b"abc"), (false, b"\0\0\0")] {
            let tmp = TestTempDir::new("rustdesk_begins_again");
            for folder in ["from", "to"] { std::fs::create_dir_all(tmp.join(folder)).unwrap(); }
            for name in ["file", "other"] { std::fs::write(tmp.join("from").join(name), b"abcdef").unwrap(); }
            let modified = seconds_since_epoch(&std::fs::metadata(tmp.join("from/file")).unwrap());
            let digest = || FileTransferDigest { last_modified: modified, ..receive_digest(0, 6) };
            {
                let mut before = receive_job(&tmp.join("to"), &[("file", 6), ("other", 6)]);
                before.inspect_receive_digest(&digest(), true).await.unwrap();
                before.confirm_with_offset(0, 0).await.unwrap();
                before.write(receive_block(0, part)).await.unwrap();
            }
            let mut receiver = receive_job(&tmp.join("to"), &[("file", 6), ("other", 6)]);
            let mut sender = TransferJob::new_read(9, JobType::Generic, String::new(), tmp.join("from"), 0, true, false, true).unwrap();
            assert_eq!(sender.init_data_stream_for_cm().await.unwrap(), Some((modified, 6)));
            let found = receiver.inspect_receive_digest(&digest(), true).await.unwrap().0;
            assert!(matches!(found, DigestCheckResult::NeedConfirm(found) if found.transferred_size == 3));
            // The viewer asks, and the host compares.
            let (viewer, host) = if is_upload { (&mut sender, &mut receiver) } else { (&mut receiver, &mut sender) };
            let middle = FileTransferStart { id: 9, offset: 2, ..Default::default() };
            assert!(viewer.begins_at(&middle).await.is_err(), "nobody has asked");
            let asked = viewer.confirm_with_offset(0, 3).await.unwrap();
            assert_eq!(viewer.is_read_step_ready(), false);
            host.confirm(&asked).await.unwrap();
            let start = host.take_untold_start();
            let is_same = part == b"abc";
            assert_eq!(start.as_ref().map(|start| start.offset), if !is_same { Some(0) } else { is_upload.then(|| 3) });
            if let Some(start) = start { viewer.begins_at(&start).await.unwrap(); }
            assert!(viewer.begins_at(&middle).await.is_err(), "only once");
            assert!(sender.is_read_step_ready());
            let expected = if is_same { (3, 6) } else { (0, 6) };
            assert_eq!((sender.finished_size(), receiver.finished_size()), (expected.0, expected.0));
            let mut sent = Vec::new();
            while sender.file_num() == 0 {
                let Some(block) = sender.read().await.unwrap() else { break };
                sent.extend_from_slice(&block.data);
                receiver.write(block).await.unwrap();
            }
            assert_eq!(sent, b"abcdef"[expected.0 as usize..].to_vec());
            receiver.finish_current_write_file().await.unwrap();
            receiver.begin_saving().await.unwrap();
            receiver.saved().await.unwrap();
            let names: Vec<_> = std::fs::read_dir(tmp.join("to")).unwrap().map(|entry| entry.unwrap().file_name()).collect();
            assert_eq!(names, ["file"], "{} {:?} {:?}", is_upload, part, receiver.not_transferred.message());
            assert_eq!(std::fs::read(tmp.join("to/file")).unwrap(), b"abcdef");
        }
        // The host cannot let a viewer begin in the middle.
        let tmp = TestTempDir::new("rustdesk_begins_in_the_middle");
        std::fs::create_dir_all(&tmp.path).unwrap();
        std::fs::write(tmp.join("file"), b"abcdef").unwrap();
        let mut sender = TransferJob::new_read(9, JobType::Generic, String::new(), tmp.join("file"), 0, true, false, true).unwrap();
        sender.init_data_stream_for_cm().await.unwrap();
        sender.confirm_with_offset(0, 3).await.unwrap();
        assert!(sender.begins_at(&FileTransferStart { id: 9, offset: 2, ..Default::default() }).await.is_err());
    }

    /// The user has decided to keep his file. A hostile host sends its own nevertheless.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_file_that_was_to_be_left_out_replaces_nothing() {
        let tmp = TestTempDir::new("rustdesk_left_out");
        std::fs::create_dir_all(tmp.join("from")).unwrap();
        for index in 0..4 { std::fs::write(tmp.join("from").join(index.to_string()), "content").unwrap(); }
        let block = |file_num| FileTransferBlock { id: 9, file_num, data: b"content"[..].into(), ..Default::default() };
        // While the file before it arrives, and after that one was complete.
        for is_open in [true, false] {
            std::fs::create_dir_all(tmp.join("to")).unwrap();
            std::fs::write(tmp.join("to/2"), "mine").unwrap();
            let mut wire = wire_that_asks_ahead(&tmp).await;
            let ahead = wire.sender.next_announcement().await.unwrap().unwrap();
            let answers = wire.receiver.look_ahead(&ahead, Some(false), false).await.unwrap();
            assert_eq!(answers.answers[2], Answer::Skip.into());
            let bundle = FileTransferBundle { id: 9, files: vec![0, 1], sizes: vec![7, 7], data: b"contentcontent"[..].into(),
                ..Default::default() };
            if is_open {
                for file_num in [0, 1] { wire.receiver.write(block(file_num)).await.unwrap(); }
            } else {
                wire.receiver.write_bundle(bundle).await.unwrap();
            }
            let error = wire.receiver.write(block(2)).await.unwrap_err().to_string();
            assert!(error.contains("which was to be left out") || error.contains("unexpected write file transition"), "{error}");
            drop(wire);
            assert_eq!(std::fs::read(tmp.join("to/2")).unwrap(), b"mine", "{is_open}");
            std::fs::remove_dir_all(tmp.join("to")).unwrap();
        }
    }

    /// A process may have 1024 open files, and several jobs run at once.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_job_has_few_open_files() {
        let tmp = TestTempDir::new("rustdesk_few_open");
        std::fs::create_dir_all(tmp.join("from")).unwrap();
        // So large that a message has fewer than it may have.
        for index in 0..500 { std::fs::write(tmp.join("from").join(format!("{index:03}")), vec![1; 9000 + index]).unwrap(); }
        let mut wire = wire_that_asks_ahead(&tmp).await;
        let mut most = 0;
        while wire.end.is_none() {
            wire.send().await;
            let files = match wire.on_the_way.front() { Some(Sent::Bundle(bundle)) => bundle.files.len(), _ => 0 };
            // What is open when the last file of this bundle is.
            let open_before = if wire.receiver.unsaved.has_place_for(files) { wire.receiver.unsaved.len() } else { 0 };
            most = most.max(open_before + files);
            wire.receive().await;
            wire.receive_back();
            let open = std::fs::read_dir("/proc/self/fd").unwrap().flatten()
                .filter(|entry| std::fs::read_link(entry.path()).map_or(false, |path| path.starts_with(tmp.join("to")))).count();
            assert!(open <= 2 * receive::Group::FILES, "{open}");
        }
        assert_eq!(wire.end, Some(None));
        assert!((20..=receive::Group::FILES).contains(&most), "{most}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_drive_that_is_gone_ends_a_bundle() {
        let tmp = TestTempDir::new("rustdesk_bundle_gone");
        std::fs::create_dir_all(tmp.join("from")).unwrap();
        for index in 0..100 { std::fs::write(tmp.join("from").join(format!("{index:03}")), "content").unwrap(); }
        let mut wire = wire_that_asks_ahead(&tmp).await;
        while !matches!(wire.on_the_way.front(), Some(Sent::Bundle(_))) {
            wire.send().await;
            if matches!(wire.on_the_way.front(), Some(Sent::Ahead(_))) { wire.receive().await; wire.receive_back(); }
        }
        let Some(Sent::Bundle(bundle)) = wire.on_the_way.pop_front() else { unreachable!() };
        // Another drive has this path now, as after a stick was pulled out. No other file can go there either.
        std::fs::create_dir_all(tmp.join("to")).unwrap();
        wire.receiver.drive = Some(1);
        let error = wire.receiver.write_bundle(bundle).await.unwrap_err();
        assert!(concerns_all_files(&error), "{error}");
        assert_eq!(std::fs::read_dir(tmp.join("to")).unwrap().count(), 0);
    }

    /// Whatever the other computer says, a job refuses it with an error or does what it would do anyway.
    #[cfg(unix)]
    #[tokio::test]
    async fn hostile_announcements_are_refused() {
        let tmp = TestTempDir::new("rustdesk_hostile_ahead");
        std::fs::create_dir_all(tmp.join("from")).unwrap();
        for index in 0..400 { std::fs::write(tmp.join("from").join(format!("{index:03}")), "content").unwrap(); }
        std::fs::create_dir_all(tmp.join("to")).unwrap();
        std::fs::write(tmp.join("to/005"), "mine").unwrap();
        let ask = |files: &[i32]| FileTransferAhead { id: 9, files: files.iter().map(|file_num| AheadFile { file_num: *file_num,
            size: 7, last_modified: 1, ..Default::default() }).collect(), ..Default::default() };
        let bundle = |files: &[i32], sizes: &[u32], length: usize| FileTransferBundle { id: 9, files: files.to_vec(),
            sizes: sizes.to_vec(), data: vec![7; length].into(), ..Default::default() };
        let many: Vec<_> = (0..33).collect();
        for asked in [&[][..], &many, &[-1], &[400], &[i32::MAX], &[1, 1], &[2, 1], &[0, 1, 1]] {
            let mut receiver = wire_that_asks_ahead(&tmp).await.receiver;
            assert!(receiver.look_ahead(&ask(asked), None, false).await.is_err(), "{asked:?}");
        }
        let mut receiver = wire_that_asks_ahead(&tmp).await.receiver;
        assert!(receiver.look_ahead(&FileTransferAhead { id: 8, ..ask(&[0]) }, None, false).await.is_err());
        for first in (0..256).step_by(32) {
            let files: Vec<_> = (first..first + 32).collect();
            assert_eq!(receiver.look_ahead(&ask(&files), None, false).await.unwrap().files, files);
        }
        // 005 is a question, so it takes no place.
        assert!(receiver.look_ahead(&ask(&[256]), None, false).await.is_ok());
        assert!(receiver.look_ahead(&ask(&[257]), None, false).await.is_err(), "more than 256");

        // Contents that were not agreed.
        for (files, sizes, length) in [(&[][..], &[][..], 0), (&[0], &[], 7), (&[0], &[8], 8), (&[0], &[7], 8), (&[0], &[7], 6),
            (&[1], &[7], 7), (&[0, 0], &[7, 7], 14), (&[1, 0], &[7, 7], 14), (&[0, 2], &[7, 7], 14), (&[399], &[7], 7), (&[-1], &[7], 7),
            (&[4, 5], &[7, 7], 14), (&[5], &[7], 7), (&[0], &[u32::MAX], 7)] {
            let mut receiver = wire_that_asks_ahead(&tmp).await.receiver;
            receiver.look_ahead(&ask(&[0, 1, 2, 3, 4, 5]), None, false).await.unwrap();
            assert!(receiver.write_bundle(bundle(files, sizes, length)).await.is_err(), "{files:?} {sizes:?} {length}");
        }
        let mut receiver = wire_that_asks_ahead(&tmp).await.receiver;
        for first in [6, 38] {
            let files: Vec<_> = (first..first + 32).collect();
            receiver.look_ahead(&ask(&files), None, false).await.unwrap();
        }
        receiver.file_num = 6;
        let files: Vec<_> = (6..39).collect();
        assert!(receiver.write_bundle(bundle(&files, &[7; 33], 33 * 7)).await.is_err(), "too many open files");
        receiver.write_bundle(bundle(&files[..32], &[7; 32], 32 * 7)).await.unwrap();
        // The host cannot decide for the user: only the arguments count, and they come from the viewer.
        let mut receiver = wire_that_asks_ahead(&tmp).await.receiver;
        let asked = FileTransferAhead { overwrite: Some(true), resumes: true, ..ask(&[5]) };
        let answers = receiver.look_ahead(&asked, None, false).await.unwrap();
        assert_eq!(answers.answers, [Answer::AtItsTurn.into()]);
        assert_eq!(std::fs::read(tmp.join("to/005")).unwrap(), b"mine");

        // Answers that do not fit.
        let answer = |files: &[i32], answers: &[Answer]| FileAheadAnswers { id: 9, files: files.to_vec(),
            answers: answers.iter().map(|answer| (*answer).into()).collect(), ..Default::default() };
        let all: Vec<_> = (0..32).collect();
        let shifted: Vec<_> = (1..33).collect();
        for wrong in [answer(&[], &[]), answer(&[0], &[Answer::Send]), answer(&all, &[Answer::Send]), answer(&shifted, &[Answer::Send; 32]),
            FileAheadAnswers { id: 8, ..answer(&all, &[Answer::Send; 32]) }] {
            let mut sender = wire_that_asks_ahead(&tmp).await.sender;
            assert!(sender.take_answers_ahead(&wrong).is_err(), "nothing was asked");
            assert_eq!(sender.next_announcement().await.unwrap().unwrap().files.len(), 32);
            assert!(sender.take_answers_ahead(&wrong).is_err(), "{:?}", wrong.files);
            // The right one counts, once.
            sender.take_answers_ahead(&answer(&all, &[Answer::Skip; 32])).unwrap();
            assert!(sender.take_answers_ahead(&answer(&all, &[Answer::Skip; 32])).is_err());
            assert_eq!(sender.file_num(), 32);
        }
    }

    #[cfg(unix)]
    impl TransferJob {
        /// What this job has given to the drive is done, and nobody hears of it any more.
        async fn drive_ends(&mut self, unheard: &mut Vec<String>) {
            let Some(mut saving) = self.saving.take() else { return };
            if let Done::Files(files, _) = std::future::poll_fn(|context| saving.poll(context)).await.unwrap() {
                for (_, name, result) in files {
                    if let Ok(Some(other)) = result { unheard.push(format!("another name: {name} as {other:?}")); }
                }
            }
        }
    }

    #[cfg(unix)]
    struct Random(u64);

    #[cfg(unix)]
    impl Random {
        fn below(&mut self, limit: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as usize % limit
        }
        fn once_in(&mut self, times: usize) -> bool { self.below(times) == 0 }
    }

    /// A transfer that is interrupted at any place, by any side, and goes on until it ends: each file that was
    /// there all the time has arrived, whole and once, or the user is told that it has not.
    #[cfg(unix)]
    #[tokio::test]
    async fn interrupted_transfers_are_complete_in_the_end() {
        use std::{collections::{BTreeMap, HashMap}, os::unix::fs::PermissionsExt};
        const FILES: usize = 200;
        let rounds = std::env::var("ROUNDS").ok().and_then(|rounds| rounds.parse().ok()).unwrap_or(200);
        let mut breaks = [0; 5];
        let mut ahead_rounds = 0;
        for round in 0..rounds {
            let mut random = Random(0x9e37_79b9_7f4a_7c15 ^ (round as u64 + 1).wrapping_mul(0xff51_afd7_ed55_8ccd));
            let tmp = TestTempDir::new("rustdesk_interrupted");
            let (from, to) = (tmp.join("from"), tmp.join(if random.once_in(4) { "power cut/fat" } else { "power cut" }));
            let folders = ["", "a", "a/b?", "a/b_", "a/empty", "c.d", "c", "c/x/y", "z."];
            for folder in folders { std::fs::create_dir_all(from.join(folder)).unwrap(); }
            // What each file has contained. No two contents are equal, and no two versions have the same size.
            let mut versions: BTreeMap<String, Vec<Vec<u8>>> = BTreeMap::new();
            let content = |path: &str, version: usize, size: usize| {
                let mut content = format!("{path}#{version}#").into_bytes();
                content.resize(content.len() + size * 40 + version, b'.');
                content
            };
            let write = |path: &str, bytes: &[u8]| {
                // Like most programs: the old file stays complete until the new one is.
                std::fs::write(tmp.join("new"), bytes).unwrap();
                std::fs::rename(tmp.join("new"), from.join(path)).unwrap();
            };
            for index in 0..FILES {
                let name = ["%", "f%.txt", "q?%", "q:%", "G%", "g%"][random.below(6)].replace('%', &(index / 2).to_string());
                let folder = folders[random.below(folders.len())];
                if folder == "a/empty" { continue; }
                let path = if folder.is_empty() { name } else { format!("{folder}/{name}") };
                let bytes = content(&path, 0, random.below(6) * random.below(3));
                write(&path, &bytes);
                versions.insert(path, vec![bytes]);
            }
            let paths: Vec<_> = versions.keys().cloned().collect();
            let unreadable = paths[random.below(paths.len())].clone();
            std::fs::set_permissions(from.join(&unreadable), PermissionsExt::from_mode(0)).unwrap();
            let mut stable: std::collections::BTreeSet<_> = paths.iter().cloned().collect();
            PIECE_FILES.store([5, 40, 70, 10_000][random.below(4)], Ordering::SeqCst);
            let receiving = [PathStyle::Unix, PathStyle::Windows][random.below(2)];
            let upload = random.once_in(2);
            // Much of the folder may have been copied before.
            if random.once_in(3) {
                for path in &paths {
                    let is_plain = !path.contains(['?', ':']) && !path.starts_with("a/b") && !path.starts_with("z.")
                        && !path.rsplit('/').next().unwrap().starts_with(['g', 'G']);
                    if !is_plain || *path == unreadable || random.once_in(3) { continue; }
                    let time = filetime::FileTime::from_last_modification_time(&std::fs::metadata(from.join(path)).unwrap());
                    std::fs::create_dir_all(to.join(path).parent().unwrap()).unwrap();
                    std::fs::copy(from.join(path), to.join(path)).unwrap();
                    filetime::set_file_mtime(to.join(path), time).unwrap();
                }
            }
            // An older computer does not know announcements.
            let (ahead, replaces) = (!random.once_in(4), random.once_in(3));
            ahead_rounds += usize::from(ahead);

            let (mut meta, mut dead, mut attempts) = (TransferJobMeta::default(), Vec::new(), 0);
            let mut unheard = Vec::new();
            let mut abandoned: Vec<String> = Vec::new();
            let end = loop {
                attempts += 1;
                assert!(attempts < 1000, "round {round} does not end");
                // The list of the jobs is saved as text.
                let saved: TransferJobMeta = serde_json::from_str(&serde_json::to_string(&meta).unwrap()).unwrap();
                let pieces = Pieces { styles: (PathStyle::Unix, receiving), start_at: saved.start_at.clone() };
                let mut sender = TransferJob::new_read_in_pieces(9, JobType::Generic, String::new(), from.clone(),
                    saved.file_num, true, false, true, pieces).unwrap();
                let mut receiver = TransferJob::new_write(9, JobType::Generic, String::new(), to.clone(), saved.file_num,
                    true, false, true);
                let viewer = if upload { &mut sender } else { &mut receiver };
                viewer.restore(&saved);
                viewer.is_resume = attempts > 1;
                if replaces { viewer.set_overwrite_strategy(Some(true)); }
                if ahead { sender.announce_ahead(); }
                if upload { receiver.set_age(sender.age()); }
                receiver.conn_id = attempts;
                let mut on_the_way = std::collections::VecDeque::new();
                on_the_way.push_back(Sent::List(sender.list_for_receiver()));
                let mut wire = Wire { sender, receiver, on_the_way, upload, waits: false, end: None,
                    dead: std::mem::take(&mut dead), unheard: std::mem::take(&mut unheard),
                    on_the_way_back: Default::default(), ways: 0 };
                let until = if random.once_in(3) { usize::MAX } else { random.below(700) };
                let mut steps = 0;
                while wire.end.is_none() && steps < until {
                    steps += 1;
                    match random.below(5) {
                        0 | 1 => wire.send().await,
                        2 | 3 => wire.receive().await,
                        _ => wire.receive_back(),
                    }
                    // The viewer saves its list from time to time.
                    if random.once_in(20) { meta = wire.viewer().gen_meta(); }
                    if random.once_in(200) {
                        if let Some(mut job) = wire.dead.pop() { job.drive_ends(&mut wire.unheard).await; }
                    }
                    if random.once_in(150) {
                        let path = paths[random.below(paths.len())].clone();
                        match random.below(3) {
                            0 if path != unreadable => { std::fs::remove_file(from.join(&path)).ok(); stable.remove(&path); }
                            1 => write(&format!("a/new {steps}"), b"new"),
                            _ if stable.contains(&path) && path != unreadable => {
                                let known = versions.get_mut(&path).unwrap();
                                known.push(content(&path, known.len(), random.below(9)));
                                write(&path, known.last().unwrap());
                            }
                            _ => {}
                        }
                    }
                }
                unheard = std::mem::take(&mut wire.unheard);
                if let Some(end) = wire.end.take() { dead = std::mem::take(&mut wire.dead); break end; }
                let kind = random.below(5);
                breaks[kind] += 1;
                dead = std::mem::take(&mut wire.dead);
                match kind {
                    // The network is gone, and both sides notice it.
                    0 => {
                        meta = wire.viewer().gen_meta();
                        wire.receiver.drive_ends(&mut unheard).await;
                    }
                    // The receiving computer is killed, with all jobs on it. Or it loses its power.
                    1 | 4 => {
                        if upload { meta = wire.viewer().gen_meta(); }
                        // Two jobs had the same files, because one of them was dead. After such a kill, the parts of only one
                        // of them are found again.
                        for (job, is_dead) in dead.iter().map(|job| (job, true)).chain([(&wire.receiver, false)]) {
                            let saving = job.saving.iter().flat_map(|saving| saving.parts.clone());
                            let parts = job.unsaved.parts().into_iter().chain(saving).chain(job.incoming.as_ref().map(Incoming::part_name));
                            abandoned.extend(parts.filter(|(_, is_found)| is_dead || !is_found).map(|(name, _)| name));
                        }
                        // The drive may have done nothing yet of what it was given last. But the sender knows what it has done.
                        #[cfg(target_os = "linux")]
                        let last = dead.iter().chain([&wire.receiver]).filter_map(|job| job.saving.as_ref())
                            .map(|saving| saving.began.max(wire.receiver.told_at)).min()
                            .filter(|_| random.once_in(2)).unwrap_or(u64::MAX);
                        for mut job in std::mem::take(&mut dead).into_iter().chain([wire.receiver]) {
                            job.drive_ends(&mut unheard).await;
                            std::mem::take(&mut job.unsaved).crash();
                            if let Some(incoming) = job.incoming.take() { incoming.crash(); }
                        }
                        #[cfg(target_os = "linux")]
                        if kind == 4 { power_cut::cut(&to, last); } else { power_cut::is_killed(&to, last); }
                    }
                    // The sending computer is killed.
                    2 => {
                        if !upload { meta = wire.viewer().gen_meta(); }
                        wire.receiver.drive_ends(&mut unheard).await;
                    }
                    // The network is gone, and the receiver does not notice it for some time.
                    _ => {
                        meta = wire.viewer().gen_meta();
                        if upload { dead.push(wire.receiver); } else { wire.receiver.drive_ends(&mut unheard).await; }
                    }
                }
            };
            for mut job in dead { job.drive_ends(&mut unheard).await; }
            let told = end.unwrap_or_default();
            // Nobody else has touched the parts, and one that does not fit begins again.
            assert!(!told.contains("arrived earlier is gone") && !told.contains("prefix differs"), "round {round}, {attempts} attempts, upload {upload}: {told}");
            let mut arrived: HashMap<Vec<u8>, usize> = HashMap::new();
            let mut parts = Vec::new();
            for entry in get_recursive_files(&get_string(&to), true).unwrap() {
                if entry.name.ends_with(".rustdesk.part") { parts.push(entry.name); continue; }
                *arrived.entry(std::fs::read(to.join(&entry.name)).unwrap()).or_default() += 1;
            }
            for path in &stable {
                let here: Vec<_> = versions[path].iter().filter_map(|version| arrived.get(version)).collect();
                // The receiver may store it in another form.
                let name = path.rsplit('/').next().unwrap().replace(['?', ':'], if receiving == PathStyle::Windows { "_" } else { "?" });
                let context = || format!("round {round}, {attempts} attempts, upload {upload}, {receiving:?}: {path} {here:?}; {told}");
                match here.as_slice() {
                    [] => assert!(told.replace(':', "?").contains(&name.replace(':', "?")) || told.ends_with(" more"), "{}", context()),
                    [1] => {}
                    // Its number went, because the file that had the same name in Windows is gone. It has come with and without.
                    [2] if paths.iter().any(|other| other != path && !stable.contains(other)
                        && other.replace(['?', ':'], "_").eq_ignore_ascii_case(&path.replace(['?', ':'], "_"))) => {}
                    // A job whose connection was dead has saved an earlier version, and could tell nobody.
                    _ => assert!(std::iter::once(&told).chain(&unheard).any(|told| told.contains("another name")), "{}", context()),
                }
            }
            // Nothing else is there, and nothing is cut off.
            let known: std::collections::HashSet<_> = versions.values().flatten().cloned().chain([b"new".to_vec()]).collect();
            for content in arrived.keys() { assert!(known.contains(content), "round {round}: {:?}", String::from_utf8_lossy(content)); }
            // Only now, so that a part that stays does not hide a file that is missing.
            for name in &parts {
                // Nothing continues the part of a file that is gone or another one now. It is removed later.
                // Its folder can have got a number, because another one has the same name in Windows.
                let plain = |name: &str| name.replace(['?', ':', '_'], "_").replace(" (2)", "").replace("z./", "z_/").to_lowercase();
                let owner = plain(name.strip_suffix(".rustdesk.part").unwrap().rsplit_once('.').unwrap().0);
                let is_changed = paths.iter().any(|path| (!stable.contains(path) || versions[path].len() > 1)
                    && owner.starts_with(&plain(path)));
                let is_abandoned = abandoned.iter().any(|known| name.ends_with(known.as_str()));
                assert!(is_changed || is_abandoned, "round {round}, {attempts} attempts, upload {upload}: {} is left", name);
            }
            assert!(to.join("a/empty").is_dir(), "round {round}");
            std::fs::set_permissions(from.join(&unreadable), PermissionsExt::from_mode(0o600)).ok();
        }
        PIECE_FILES.store(10_000, Ordering::SeqCst);
        println!("INTERRUPTED rounds={rounds} ahead={ahead_rounds} network={} receiver_killed={} sender_killed={} unnoticed={} power={}",
            breaks[0], breaks[1], breaks[2], breaks[3], breaks[4]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn receive_says_that_an_empty_folder_is_missing() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = TestTempDir::new("rustdesk_pieces_refused");
        std::fs::create_dir_all(&tmp.path).unwrap();
        std::fs::set_permissions(&tmp.path, PermissionsExt::from_mode(0o500)).unwrap();
        let mut job = TransferJob::new_write(9, JobType::Generic, String::new(), tmp.join("to"), 0, false, false, true);
        let piece = FileListPiece { empty_dirs: vec![String::new()], ..Default::default() };
        job.take_list(Vec::new(), Some(piece)).await.unwrap();
        let result = job.finalize_write(0).await;
        std::fs::set_permissions(&tmp.path, PermissionsExt::from_mode(0o700)).unwrap();
        assert_eq!(result.unwrap_err().to_string(), "not transferred: no permission to write here");
        assert!(!tmp.join("to").exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn receive_goes_on_in_the_piece_in_which_it_stopped() {
        let tmp = TestTempDir::new("rustdesk_pieces_resume");
        let (from, to) = (tmp.join("from"), tmp.join("to"));
        std::fs::create_dir_all(&from).unwrap();
        for index in 0..60 { std::fs::write(from.join(format!("{index:02}")), vec![b'x'; index]).unwrap(); }
        for stop_at in [0, 3, 34, 42, 43, 60] {
            let (mut sender, mut receiver) = start_in_pieces(&from, &to, &TransferJobMeta::default(), 7).await;
            transfer_in_pieces(&mut sender, &mut receiver, stop_at, || {}).await.unwrap();
            // The last files have been sent, but nobody knows whether they have arrived and are saved.
            let meta = sender.gen_meta();
            let start = (stop_at - 33).max(0);
            assert_eq!((meta.file_num, meta.start_at.as_str()), (start, if start > 0 { format!("{start:02}") } else { String::new() }.as_str()));
            drop((sender, receiver));
            // Files before that place disappear, and others come. Neither moves it.
            for index in 0..start { std::fs::remove_file(from.join(format!("{index:02}"))).unwrap(); }
            std::fs::write(from.join("00 new"), b"new").unwrap();
            let (mut sender, mut receiver) = start_in_pieces(&from, &to, &meta, 7).await;
            assert_eq!((receiver.file_num(), receiver.finished_size()), (start, 0));
            transfer_in_pieces(&mut sender, &mut receiver, -1, || {}).await.unwrap();
            receiver.finalize_write(sender.file_num()).await.unwrap();
            assert_eq!(receiver.finished_size(), receiver.total_size());
            for index in 0..60 {
                assert_eq!(std::fs::read(to.join(format!("{index:02}"))).unwrap().len(), index);
                std::fs::write(from.join(format!("{index:02}")), vec![b'x'; index]).unwrap();
            }
            std::fs::remove_file(from.join("00 new")).unwrap();
            std::fs::remove_dir_all(&to).unwrap();
        }
    }

    #[tokio::test]
    async fn receive_list_refuses_what_leaves_the_folder() {
        let tmp = TestTempDir::new("rustdesk_pieces_hostile");
        std::fs::create_dir_all(&tmp.path).unwrap();
        let entry = |name: &str| FileEntry { name: name.to_owned(), ..Default::default() };
        let job = || TransferJob::new_write(9, JobType::Generic, String::new(), tmp.join("to"), 0, false, false, true);
        let of_windows = if cfg!(windows) { &[r"..\a", r"\a", r"\\server\share\a", r"\\?\C:\a", r"a\..\..\b"][..] } else { &[] };
        for name in ["../a", "/a", "a/../../b", "", "a\0"].iter().chain(of_windows) {
            assert!(job().take_list(vec![entry(name), entry("b")], None).await.is_err(), "{name:?}");
            if name.is_empty() { continue; }
            let piece = FileListPiece { empty_dirs: vec![name.to_string()], ..Default::default() };
            assert!(job().take_list(vec![entry("b")], Some(piece)).await.is_err(), "{name:?}");
        }
        // Only a list with nothing else can have a file without a name, and numbers have to fit.
        for (first, more) in [(0, true), (1, false), (-1, false), (i32::MAX, false)] {
            let mut job = job();
            job.file_num = first.max(0);
            let piece = FileListPiece { first, more, ..Default::default() };
            assert!(job.take_list(vec![entry("")], Some(piece)).await.is_err(), "{first} {more}");
        }
        assert_eq!(std::fs::read_dir(&tmp.path).unwrap().count(), 0);

        // An empty folder arrives as one.
        let mut job = job();
        let piece = FileListPiece { empty_dirs: vec![String::new()], ..Default::default() };
        job.take_list(Vec::new(), Some(piece)).await.unwrap();
        job.finalize_write(0).await.unwrap();
        assert!(tmp.join("to").is_dir());
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn receive_writes_nothing_where_the_drive_in_a_name_leads() {
        let tmp = TestTempDir::new("rustdesk_drive_in_name");
        let (to, outside) = (tmp.join("to"), tmp.join("outside"));
        std::fs::create_dir_all(&to).unwrap();
        // On other systems these are ordinary names. The second one leads to the current directory.
        let (outside_name, here) = (get_string(&outside), "C:rustdesk-outside");
        let mut job = receive_job(&to, &[(&outside_name, 3), (here, 3), ("fine", 3)]);
        for file_num in 0..3 { job.write(receive_block(file_num, b"abc")).await.unwrap(); }
        let error = job.finalize_write(3).await.unwrap_err().to_string();
        assert!(error.contains(&outside_name) && error.contains(here), "{error}");
        assert_eq!(std::fs::read(to.join("fine")).unwrap(), b"abc");

        let mut job = TransferJob::new_write(9, JobType::Generic, String::new(), to.clone(), 0, false, false, true);
        let empty_dirs = vec![outside_name, here.to_owned(), "empty".to_owned()];
        job.take_list(Vec::new(), Some(FileListPiece { empty_dirs, ..Default::default() })).await.unwrap();
        assert!(job.finalize_write(0).await.is_err() && to.join("empty").is_dir());

        assert!(!outside.exists() && !Path::new(here).exists());
        assert_eq!(std::fs::read_dir(&to).unwrap().count(), 2);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn receive_ignores_the_rest_of_a_file_that_failed_here() {
        let tmp = TestTempDir::new("rustdesk_failed_file");
        let mut job = receive_job(&tmp.path, &[("first", 6), ("second", 6), ("third", 0)]);
        job.write(receive_block(0, b"abc")).await.unwrap();
        // The file loses its descriptor's permission to be written.
        job.data_stream = Some(File::from_std(std::fs::File::open("/dev/null").unwrap()));
        job.write(receive_block(0, b"def")).await.unwrap();
        assert!(part_of(tmp.join("first")).is_none());
        job.write(receive_block(1, b"abcdef")).await.unwrap();
        job.write(receive_block(2, b"")).await.unwrap();
        let error = job.finalize_write(3).await.unwrap_err();
        assert_err_contains(error, "not transferred: first: Bad file descriptor");
        assert!(!tmp.join("first").exists() && tmp.join("third").exists());
        assert_eq!(std::fs::read(tmp.join("second")).unwrap(), b"abcdef");
        // The others would not fit either.
        for code in [crate::libc::ENOSPC, crate::libc::EDQUOT, crate::libc::EROFS] {
            assert!(concerns_all_files(&std::io::Error::from_raw_os_error(code).into()));
        }
    }

    #[tokio::test]
    async fn receive_replaces_nothing_without_a_confirmation() {
        let tmp = TestTempDir::new("rustdesk_unconfirmed");
        std::fs::create_dir_all(&tmp.path).unwrap();
        for claims_old_version in [false, true] {
            let start = |files| {
                let mut job = receive_job(&tmp.path, files);
                job.enable_overwrite_detection = !claims_old_version;
                job
            };
            std::fs::write(tmp.join("mine"), b"mine").unwrap();
            // The question whether to replace the file is open.
            let mut job = start(&[("mine", 6)]);
            assert!(matches!(job.inspect_receive_digest(&receive_digest(0, 6), false).await.unwrap().0,
                DigestCheckResult::NeedConfirm(_)));
            assert_err_contains(job.write(receive_block(0, b"theirs")).await.unwrap_err(), "without asking");
            assert!(job.finalize_write(1).await.is_err());

            // The confirmation of one file is none for the next.
            let mut job = start(&[("first", 6), ("mine", 6), ("last", 6)]);
            job.inspect_receive_digest(&receive_digest(0, 6), false).await.unwrap();
            job.confirm_with_offset(0, 0).await.unwrap();
            for file_num in 0..2 { job.write(receive_block(file_num, b"theirs")).await.unwrap(); }
            // An answer that comes now is too late.
            assert!(job.confirm_with_offset(1, 0).await.is_err());
            job.write(receive_block(2, b"theirs")).await.unwrap();
            assert_err_contains(job.finalize_write(3).await.unwrap_err(), "not transferred: mine: a file with this name");
            assert_eq!(std::fs::read(tmp.join("mine")).unwrap(), b"mine");
            for name in ["first", "last"] {
                assert_eq!(std::fs::read(tmp.join(name)).unwrap(), b"theirs");
                std::fs::remove_file(tmp.join(name)).unwrap();
            }

            // With it, the file is replaced.
            let mut job = start(&[("mine", 6)]);
            job.inspect_receive_digest(&receive_digest(0, 6), false).await.unwrap();
            job.confirm_with_offset(0, 0).await.unwrap();
            job.write(receive_block(0, b"theirs")).await.unwrap();
            job.finalize_write(1).await.unwrap();
            assert_eq!(std::fs::read(tmp.join("mine")).unwrap(), b"theirs");
            assert_eq!(std::fs::read_dir(&tmp.path).unwrap().count(), 1);
        }
    }

    #[test]
    fn report_of_missing_files_has_a_limit() {
        let mut files = Report::default();
        assert_eq!(files.message(), None);
        for index in 0..1000 { files.add(index, &format!("{index}{}", "\u{10ffff}".repeat(4000)), &"y".repeat(4000)); }
        let message = files.message().unwrap();
        assert!(message.len() < 4096 && message.ends_with(" more"), "{}", message.len());
    }

    fn receive_job(directory: &Path, files: &[(&str, u64)]) -> TransferJob {
        let files = files.iter().map(|(name, size)| FileEntry {
            name: (*name).to_owned(), size: *size, modified_time: 31, ..Default::default()
        }).collect();
        let mut job = TransferJob::new_write(9, JobType::Generic, String::new(), directory.to_owned(), 0, false, false, true)
            .with_files(files).unwrap();
        job.in_pieces = true;
        job
    }

    fn receive_digest(file_num: i32, file_size: u64) -> FileTransferDigest {
        FileTransferDigest { id: 9, file_num, file_size, last_modified: 31, ..Default::default() }
    }

    fn receive_block(file_num: i32, data: &[u8]) -> FileTransferBlock {
        FileTransferBlock { id: 9, file_num, data: data.to_vec().into(), ..Default::default() }
    }

    #[tokio::test]
    async fn send_file_list_is_immutable_from_construction() {
        let tmp = TestTempDir::new("rustdesk_send_list_owner");
        std::fs::create_dir_all(&tmp.path).expect("create source directory");
        std::fs::write(tmp.join("source.zip"), b"source").expect("create source file");
        let mut job = TransferJob::new_read(
            219,
            JobType::Generic,
            String::new(),
            tmp.path.clone(),
            0,
            false,
            false,
            false,
        )
        .expect("admit the source list during construction");
        let original = job.files().clone();
        for replacement in [original.clone(), Vec::new(), vec![new_file_entry("other.bin")]] {
            job.set_files(replacement)
                .expect_err("a send constructor already owns its admitted list");
            assert_eq!(job.files(), &original);
            assert_eq!(job.total_size(), 6);
        }
        job.init_data_stream_for_cm().await.expect("open the source");
        let block = job.read().await.unwrap().expect("read original bytes");
        assert_eq!(block.data.as_ref(), b"source");
        assert_eq!(block.file_num, 0);
        assert!(!block.compressed);
        assert!(job.read().await.unwrap().expect("exact EOF").data.is_empty());
        assert_eq!(job.file_num(), 1);
        assert_eq!(job.finished_size(), 6);
        assert!(job.data_stream.is_none());
    }

    #[tokio::test]
    async fn receive_list_continues_after_a_lost_connection() {
        let tmp = TestTempDir::new("rustdesk_receive_resume_list");
        let list = [("first", 6), ("folder/second", 2)];
        let mut job = receive_job(&tmp.path, &list);
        let inspected = job.inspect_receive_digest(&receive_digest(0, 6), true).await.unwrap().0;
        assert!(matches!(inspected, DigestCheckResult::NoSuchFile));
        job.confirm_with_offset(0, 0).await.unwrap();
        job.write(receive_block(0, b"abc")).await.unwrap();
        assert!(job.inspect_receive_digest(&receive_digest(0, 6), true).await.is_err());
        drop(job);

        let mut job = receive_job(&tmp.path, &list);
        // It is another file now, so nothing of it is here.
        let inspected = job.inspect_receive_digest(&receive_digest(0, 7), true).await.unwrap().0;
        assert!(matches!(inspected, DigestCheckResult::NoSuchFile) && job.total_size() == 9);
        let inspected = job.inspect_receive_digest(&receive_digest(0, 6), true).await.unwrap().0;
        assert!(matches!(inspected, DigestCheckResult::NeedConfirm(saved)
            if saved.is_identical && saved.transferred_size == 3));
        assert!(job.confirm_with_offset(1, 3).await.is_err());
        assert!(matches!(job.confirm_with_offset(0, 3).await.unwrap().union,
            Some(file_transfer_send_confirm_request::Union::Resume(resume)) if resume.offset == 3));
        assert!(job.confirm_with_offset(0, 3).await.is_err());
        job.write(receive_block(0, b"def")).await.unwrap();
        assert!(!tmp.join("first").exists());
        // The digest of the next file completes this one. It may wait for others until it has its name.
        let inspected = job.inspect_receive_digest(&receive_digest(1, 2), true).await.unwrap().0;
        assert!(matches!(inspected, DigestCheckResult::NoSuchFile));
        // A later attempt has to look at it again as long as it has no name.
        assert_eq!((job.file_num(), job.gen_meta().file_num), (1, 0));
        job.save_files().await.unwrap();
        assert_eq!(job.gen_meta().file_num, 1);
        assert_eq!(std::fs::read(tmp.join("first")).unwrap(), b"abcdef");
        job.confirm_with_offset(1, 0).await.unwrap();
        job.write(receive_block(1, b"gh")).await.unwrap();
        assert_eq!((job.finished_size(), job.transferred()), (8, 8));
        assert!(job.finalize_write(1).await.is_err());
        job.finalize_write(2).await.unwrap();
        assert_eq!(std::fs::read(tmp.join("folder/second")).unwrap(), b"gh");
        assert_eq!(std::fs::read_dir(&tmp.path).unwrap().count(), 2);
    }

    /// Versions up to hardened.5 know neither a proof of the content nor a receiver that takes its time.
    #[tokio::test]
    async fn an_earlier_version_goes_on_as_before() {
        let tmp = TestTempDir::new("rustdesk_earlier_version");
        for in_pieces in [true, false] {
            let size = receive::PIECE + 6;
            let mut job = receive_job(&tmp.path, &[("file", size)]);
            job.in_pieces = in_pieces;
            job.inspect_receive_digest(&receive_digest(0, size), true).await.unwrap();
            job.confirm_with_offset(0, 0).await.unwrap();
            let piece = vec![7; FILE_TRANSFER_BLOCK_SIZE];
            for _ in 0..receive::PIECE / FILE_TRANSFER_BLOCK_SIZE as u64 { job.write(receive_block(0, &piece)).await.unwrap(); }
            // Only a sender that can wait has to.
            assert_eq!(job.is_busy(), in_pieces);
            job.saved().await.unwrap();
            drop(job);
            // Only a sender that can prove what it has sent goes on with the part.
            let mut job = receive_job(&tmp.path, &[("file", size)]);
            job.in_pieces = in_pieces;
            let found = job.inspect_receive_digest(&receive_digest(0, size), true).await.unwrap().0;
            assert_eq!(matches!(&found, DigestCheckResult::NeedConfirm(saved) if saved.transferred_size == receive::PIECE), in_pieces);
            assert_eq!(matches!(found, DigestCheckResult::NoSuchFile), !in_pieces);
            drop(job);
            std::fs::remove_dir_all(&tmp.path).unwrap();
        }
        // An earlier receiver just names a position.
        std::fs::create_dir_all(&tmp.path).unwrap();
        std::fs::write(tmp.join("file"), b"abcdef").unwrap();
        for in_pieces in [true, false] {
            let mut job = TransferJob::new_read(9, JobType::Generic, String::new(), tmp.join("file"), 0, true, false, true).unwrap();
            job.in_pieces = in_pieces;
            job.init_data_stream_for_cm().await.unwrap();
            let request = FileTransferSendConfirmRequest { id: 9, file_num: 0,
                union: Some(file_transfer_send_confirm_request::Union::OffsetBlk(3)), ..Default::default() };
            assert_eq!(job.confirm(&request).await.is_ok(), !in_pieces);
            if !in_pieces { assert_eq!(job.read().await.unwrap().unwrap().data.as_ref(), b"def"); }
        }
    }

    #[tokio::test]
    async fn receive_starts_over_if_the_earlier_part_is_gone() {
        let tmp = TestTempDir::new("rustdesk_receive_part_gone");
        let mut job = receive_job(&tmp.path, &[("file", 6)]);
        job.inspect_receive_digest(&receive_digest(0, 6), true).await.unwrap();
        job.confirm_with_offset(0, 0).await.unwrap();
        job.write(receive_block(0, b"abc")).await.unwrap();
        drop(job);
        let mut job = receive_job(&tmp.path, &[("file", 6)]);
        assert!(matches!(job.inspect_receive_digest(&receive_digest(0, 6), true).await.unwrap().0,
            DigestCheckResult::NeedConfirm(saved) if saved.transferred_size == 3));
        std::fs::remove_file(part_of(tmp.join("file")).unwrap()).unwrap();
        assert!(matches!(job.confirm_with_offset(0, 3).await.unwrap().union,
            Some(file_transfer_send_confirm_request::Union::OffsetBlk(0))));
        job.write(receive_block(0, b"abcdef")).await.unwrap();
        job.finalize_write(1).await.unwrap();
        assert_eq!(std::fs::read(tmp.join("file")).unwrap(), b"abcdef");
    }

    #[tokio::test]
    async fn receive_done_needs_the_whole_admitted_list() {
        let tmp = TestTempDir::new("rustdesk_receive_done_list");
        let mut unlisted = TransferJob::new_write(9, JobType::Generic, String::new(), tmp.path.clone(),
            0, false, false, true);
        assert!(unlisted.finalize_write(0).await.is_err());
        let mut job = receive_job(&tmp.path, &[("first", 1), ("second", 1)]);
        assert!(job.finalize_write(0).await.is_err());
        job.write(receive_block(0, b"a")).await.unwrap();
        for done in [0, 1, 2] { assert!(job.finalize_write(done).await.is_err()); }
        job.write(receive_block(1, b"b")).await.unwrap();
        job.finalize_write(2).await.unwrap();
        assert!(tmp.join("first").is_file() && tmp.join("second").is_file());
        assert!(job.finalize_write(1).await.is_err());
    }

    #[tokio::test]
    async fn receive_write_commits_only_the_exact_terminal_index() {
        let tmp = TestTempDir::new("rustdesk_receive_finality");
        std::fs::create_dir_all(&tmp.path).expect("create receive directory");
        let mut job =
            new_write_job(81, tmp.path.clone(), "incoming.bin").expect("create receive-write job");
        let payload = b"checked receive payload";
        job.files[0].size = payload.len() as u64;

        job.write(FileTransferBlock {
            id: 81,
            file_num: 0,
            data: payload.to_vec().into(),
            ..Default::default()
        })
        .await
        .expect("write exact receive block");
        assert!(part_of(&tmp.join("incoming.bin")).is_some());
        assert!(!tmp.join("incoming.bin").exists());

        let error = job
            .finalize_write(0)
            .await
            .expect_err("a terminal index that does not follow the active file must fail");
        assert!(error.to_string().contains("does not follow active file"));
        assert_eq!(job.file_num(), 0);
        assert!(part_of(&tmp.join("incoming.bin")).is_some());
        assert!(!tmp.join("incoming.bin").exists());

        job.finalize_write(1)
            .await
            .expect("the exact terminal index must commit");
        assert_eq!(job.file_num(), 1);
        assert_eq!(
            std::fs::read(tmp.join("incoming.bin")).expect("read committed receive file"),
            payload
        );
        assert!(part_of(&tmp.join("incoming.bin")).is_none());
    }

    #[tokio::test]
    async fn receive_write_completes_the_full_file_list_with_an_empty_last_file() {
        let tmp = TestTempDir::new("rustdesk_receive_complete_list");
        std::fs::create_dir_all(&tmp.path).expect("create receive directory");
        let payload = b"complete first file";
        let mut first = new_file_entry("first.bin");
        first.size = payload.len() as u64;
        let second = new_file_entry("empty.bin");
        let mut job = new_write_job_with_files(102, tmp.path.clone(), vec![first, second])
            .expect("admit both files");
        for (file_num, data) in [(0, payload.as_slice()), (1, b"".as_slice())] {
            job.write(FileTransferBlock {
                id: 102,
                file_num,
                data: data.to_vec().into(),
                ..Default::default()
            })
            .await
            .expect("write the admitted file");
        }
        job.finalize_write(2).await.expect("complete the full list");
        assert_eq!(job.file_num(), 2);
        assert_eq!(
            std::fs::read(tmp.join("first.bin")).expect("read first file"),
            payload
        );
        assert!(std::fs::read(tmp.join("empty.bin"))
            .expect("read empty file")
            .is_empty());
        assert!(job.data_stream.is_none());
        assert!(job.incoming.is_none());
        assert_eq!(
            std::fs::read_dir(&tmp.path)
                .expect("read receive directory")
                .count(),
            2
        );
    }

    #[tokio::test]
    async fn receive_write_completes_empty_and_explicitly_skipped_file_lists() {
        let tmp = TestTempDir::new("rustdesk_receive_skipped_list");
        std::fs::create_dir_all(&tmp.path).expect("create receive directory");
        for names in [vec![], vec!["first.bin", "second.bin"]] {
            let mut job = new_write_job_with_files(
                103,
                tmp.path.clone(),
                names.iter().map(|name| new_file_entry(name)).collect(),
            )
            .expect("admit the file list");
            for _ in &names {
                job.set_file_skipped()
                    .expect("explicitly skip the current file");
            }
            job.finalize_write(names.len() as i32)
                .await
                .expect("complete an empty or explicitly skipped list");
            assert!(job.data_stream.is_none());
            assert!(job.incoming.is_none());
        }
        assert_eq!(
            std::fs::read_dir(&tmp.path)
                .expect("read receive directory")
                .count(),
            0
        );
    }

    #[tokio::test]
    async fn receive_write_refuses_a_short_file_with_the_correct_terminal_index() {
        let tmp = TestTempDir::new("rustdesk_receive_short_terminal");
        std::fs::create_dir_all(&tmp.path).expect("create receive directory");
        let mut job =
            new_write_job(95, tmp.path.clone(), "incoming.bin").expect("create receive job");
        job.files[0].size = 8;
        job.write(FileTransferBlock {
            id: 95,
            file_num: 0,
            data: b"short".to_vec().into(),
            ..Default::default()
        })
        .await
        .expect("write incomplete receive data");

        let error = job
            .finalize_write(1)
            .await
            .expect_err("a correct terminal index cannot commit fewer than declared bytes");
        assert!(error.to_string().contains("has 5 bytes, expected 8"));
        assert!(!tmp.join("incoming.bin").exists());
        job.retire_current_file_state()
            .expect("retire the incomplete exact receive generation");
        assert!(part_of(&tmp.join("incoming.bin")).is_none());
    }

    #[tokio::test]
    async fn receive_write_refuses_data_beyond_the_declared_file_size() {
        let tmp = TestTempDir::new("rustdesk_receive_excess_block");
        std::fs::create_dir_all(&tmp.path).expect("create receive directory");
        let mut job =
            new_write_job(96, tmp.path.clone(), "incoming.bin").expect("create receive job");
        job.files[0].size = 4;

        let error = job
            .write(FileTransferBlock {
                id: 96,
                file_num: 0,
                data: b"extra".to_vec().into(),
                ..Default::default()
            })
            .await
            .expect_err("a block cannot grow past the announced file size");
        assert!(error.to_string().contains("exceeds declared size 4"));
        assert_eq!(job.finished_size(), 0);
        assert_eq!(job.transferred(), 0);
        assert!(!tmp.join("incoming.bin").exists());
        assert!(job.data_stream.is_none());
        assert!(job.incoming.is_none());
        assert!(part_of(&tmp.join("incoming.bin")).is_none());
        job.retire_current_file_state()
            .expect("retire the refused exact receive generation");
        assert!(part_of(&tmp.join("incoming.bin")).is_none());
    }

    #[tokio::test]
    async fn receive_write_rejects_non_monotonic_file_transition() {
        let tmp = TestTempDir::new("rustdesk_receive_transition");
        std::fs::create_dir_all(&tmp.path).expect("create receive directory");
        let mut job = TransferJob::new_write(
            82,
            JobType::Generic,
            "/fake/remote".to_owned(),
            tmp.path.clone(),
            0,
            false,
            true,
            false,
        )
        .with_files(vec![
            FileEntry {
                size: 4,
                ..new_file_entry("zero.bin")
            },
            new_file_entry("one.bin"),
            new_file_entry("two.bin"),
        ])
        .expect("create multi-file receive job");

        job.write(FileTransferBlock {
            id: 82,
            file_num: 0,
            data: b"zero".to_vec().into(),
            ..Default::default()
        })
        .await
        .expect("write first file");
        let error = job
            .write(FileTransferBlock {
                id: 82,
                file_num: 2,
                data: b"gap".to_vec().into(),
                ..Default::default()
            })
            .await
            .expect_err("a gap in peer file numbering must fail");
        assert!(error
            .to_string()
            .contains("unexpected write file transition"));
        assert_eq!(job.file_num(), 0);
        assert!(!tmp.join("zero.bin").exists());
        assert!(part_of(&tmp.join("zero.bin")).is_some());
        assert!(part_of(&tmp.join("two.bin")).is_none());
        job.retire_current_file_state()
            .expect("clean exact partial receive generation");
        assert!(part_of(&tmp.join("zero.bin")).is_none());
    }

    #[tokio::test]
    async fn receive_blocks_refuse_oversized_input_and_decoded_output() {
        const LIMIT: usize = 128 * 1024;
        let tmp = TestTempDir::new("rustdesk_receive_block_limit");
        std::fs::create_dir_all(&tmp.path).expect("create receive directory");
        let oversized = vec![0x5a; LIMIT + 1];
        let mut encoded = compress(&oversized[..LIMIT]).expect("encode the first frame");
        encoded.extend(compress(&oversized[LIMIT..]).expect("encode the excess-output frame"));
        assert!(encoded.len() < LIMIT, "fixture must cross only the decoded limit");
        let mut entry = new_file_entry("incoming.bin");
        entry.size = oversized.len() as u64;
        let mut job = new_write_job_with_files(214, tmp.path.clone(), vec![entry])
            .expect("admit a file large enough for the refused block");
        for (data, compressed, reason) in [
            (oversized.clone(), false, "file block exceeds"),
            (encoded, true, "decompressed output exceeds limit"),
            (oversized, true, "file block exceeds"),
        ] {
            let error = job.write(FileTransferBlock {
                id: 214, file_num: 0, data: data.into(), compressed,
                ..Default::default()
            }).await.expect_err("oversized block must refuse before opening a stream");
            assert!(error.to_string().contains(reason), "unexpected refusal: {error}");
            assert_eq!(job.file_num(), 0);
            assert_eq!(job.receive_file_offset, 0);
            assert_eq!(job.finished_size(), 0);
            assert_eq!(job.transferred(), 0);
            assert!(job.data_stream.is_none());
            assert!(job.incoming.is_none());
            assert_eq!(std::fs::read_dir(&tmp.path).expect("inspect receive directory").count(), 0);
        }
    }

    #[tokio::test]
    async fn file_block_limit_preserves_real_sender_receiver_roundtrips() {
        const LIMIT: usize = 128 * 1024;
        let tmp = TestTempDir::new("rustdesk_file_block_roundtrip");
        let destination = tmp.join("received");
        std::fs::create_dir_all(&destination).expect("create destination");
        for extension in ["zip", "txt"] {
            for size in [0, LIMIT, LIMIT + 3] {
                let name = format!("source-{size}.{extension}");
                let path = tmp.join(&name);
                let content = vec![0x5a; size];
                std::fs::write(&path, &content).expect("create actual source file");
                let mut sender = TransferJob::new_read(
                    215, JobType::Generic, String::new(), path,
                    0, false, false, false,
                ).expect("admit actual source");
                let mut receiver = new_write_job_with_files(
                    215, destination.join(&name), sender.files().clone(),
                ).expect("admit sender file list");
                let mut nonempty_blocks = 0;
                loop {
                    sender.init_data_stream_for_cm().await.expect("open the exact send stream");
                    let Some(block) = sender.read().await.expect("read next source block") else {
                        break;
                    };
                    assert!(block.data.len() <= LIMIT);
                    if !block.data.is_empty() {
                        nonempty_blocks += 1;
                        assert_eq!(block.compressed, extension == "txt" && nonempty_blocks == 1);
                    }
                    receiver.write(block).await.expect("receive the actual emitted block");
                }
                assert_eq!(nonempty_blocks, (size + LIMIT - 1) / LIMIT);
                receiver.finalize_write(sender.file_num()).await.expect("commit the exact received file");
                assert_eq!(receiver.finished_size(), size as u64);
                assert_eq!(receiver.transferred(), sender.transferred());
                assert!(receiver.data_stream.is_none());
                assert!(receiver.incoming.is_none());
                assert_eq!(std::fs::read(destination.join(&name)).expect("read published bytes"), content);
            }
        }
        assert_eq!(std::fs::read_dir(destination).expect("inspect committed files").count(), 6);
    }

    #[test]
    fn file_job_serialization_preserves_the_live_cm_path_field() {
        let path = PathBuf::from("folder/δ-data.txt");
        let job = TransferJob::new_write(
            216, JobType::Generic, String::new(), path,
            0, false, false, false,
        );
        let value = serde_json::to_value(&job).expect("serialize the actual transfer job");
        assert_eq!(value["dataSource"], "folder/δ-data.txt");
        assert!(value.get("path").is_none(), "CM consumes the dataSource field");
        assert_eq!(job.gen_meta().to, "folder/δ-data.txt");
    }

    #[tokio::test]
    async fn receive_write_rejects_malformed_compression_before_false_progress() {
        let tmp = TestTempDir::new("rustdesk_receive_bad_compression");
        std::fs::create_dir_all(&tmp.path).expect("create receive directory");
        let mut job =
            new_write_job(88, tmp.path.clone(), "incoming.bin").expect("create receive-write job");

        let error = job
            .write(FileTransferBlock {
                id: 88,
                file_num: 0,
                data: b"not a zstd frame".to_vec().into(),
                compressed: true,
                ..Default::default()
            })
            .await
            .expect_err("malformed compressed data must not become an empty successful block");
        assert!(!error.to_string().is_empty());
        assert_eq!(job.finished_size(), 0);
        assert_eq!(job.transferred(), 0);
        assert!(!tmp.join("incoming.bin").exists());
        assert!(job.data_stream.is_none());
        assert!(job.incoming.is_none());
        assert!(part_of(&tmp.join("incoming.bin")).is_none());
        job.retire_current_file_state()
            .expect("clean malformed-compression receive artifacts");
        assert!(part_of(&tmp.join("incoming.bin")).is_none());
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn send_read_buffer_refusal_preserves_job_and_retry() {
        use std::os::unix::io::AsRawFd;
        const CHILD: &str = "RUSTDESK_SEND_READ_ALLOCATION_CHILD";
        const TEST: &str = "fs::tests::send_read_buffer_refusal_preserves_job_and_retry";
        if std::env::var_os(CHILD).is_none() {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", TEST, "--nocapture", "--test-threads=1"])
                .env(CHILD, "1").output().unwrap();
            assert!(output.stdout.len() + output.stderr.len() < 32_768);
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(output.status.success(), "allocation child {:?}: {}{}",
                output.status, stdout, String::from_utf8_lossy(&output.stderr));
            assert!(stdout.contains("SEND_READ_ALLOCATION=pass cases=3 refusals=3 state=preserved retries=exact eof=exact"));
            for line in stdout.lines() {
                if let Some((_, message)) = line.split_once("SEND_READ_ALLOCATION") {
                    println!("SEND_READ_ALLOCATION{message}");
                }
            }
            return;
        }
        assert_eq!(std::env::var(CHILD).unwrap(), "1");
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            for (size, allocation) in [(2, 2), (5, 5), (FILE_TRANSFER_BLOCK_SIZE, FILE_TRANSFER_BLOCK_SIZE)] {
                let tmp = TestTempDir::new("send_read_allocation");
                std::fs::create_dir_all(&tmp.path).unwrap();
                let source = tmp.join("source.bin");
                let input = (0..size).map(|index| (index as u8).wrapping_mul(37)).collect::<Vec<_>>();
                std::fs::write(&source, &input).unwrap();
                let mut job = TransferJob::new_read(
                    281, JobType::Generic, String::new(), source.clone(),
                    0, false, false, false,
                ).unwrap();
                assert!(!job.open_data_stream().await.unwrap());
                let fd = job.data_stream.as_ref().unwrap().as_raw_fd();
                assert_eq!(unsafe { crate::libc::lseek(fd, 0, crate::libc::SEEK_CUR) }, 0);
                let before = (job.file_num(), job.finished_size(), job.transferred(),
                    job.send_file_offset, job.file_confirmed(), job.file_is_waiting());
                file_block::tests::fail_next_exact_allocation(allocation);
                let error = job.read().await.expect_err("refused send buffer is fallible");
                assert_eq!(error.downcast_ref::<std::io::Error>().unwrap().kind(),
                    std::io::ErrorKind::OutOfMemory);
                assert_eq!(file_block::tests::exact_allocation_failure_state(), (0, 1));
                assert_eq!(before, (job.file_num(), job.finished_size(), job.transferred(),
                    job.send_file_offset, job.file_confirmed(), job.file_is_waiting()));
                assert_eq!(job.data_stream.as_ref().unwrap().as_raw_fd(), fd);
                assert_eq!(unsafe { crate::libc::lseek(fd, 0, crate::libc::SEEK_CUR) }, 0);
                let block = job.read().await.unwrap().unwrap();
                assert_eq!(file_block::decode(&block.data, block.compressed).unwrap().as_ref(), input);
                assert_eq!((job.finished_size(), job.transferred()), (size as u64, block.data.len() as u64));
                if size > 0 {
                    assert!(job.read().await.unwrap().unwrap().data.is_empty());
                }
                assert!(job.read().await.unwrap().is_none());
                assert_eq!(job.file_num(), 1);
                assert!(job.data_stream.is_none());
                assert_eq!(std::fs::read(&source).unwrap(), input);
                println!("SEND_READ_ALLOCATION_CASE=pass bytes={size} allocation={allocation} state=preserved position=0 retry=exact eof=exact");
            }
        });
        println!("SEND_READ_ALLOCATION=pass cases=3 refusals=3 state=preserved retries=exact eof=exact");
    }

    async fn assert_send_digest_size_admission(wire: bool) {
        for (admitted_size, changed_size) in [(3, 0), (3, 2)] {
            let tmp = TestTempDir::new("rustdesk_send_digest_size");
            std::fs::create_dir_all(&tmp.path).expect("create source directory");
            let source = tmp.join("source.zip");
            let original = vec![0x41; admitted_size];
            std::fs::write(&source, &original).expect("create admitted source");
            let mut job = TransferJob::new_read(
                278, JobType::Generic, String::new(), source.clone(),
                0, false, false, true,
            ).expect("admit the original source length");
            std::fs::OpenOptions::new().write(true).open(&source)
                .expect("open source for an in-place length change")
                .set_len(changed_size).expect("change the admitted source length");
            assert!(!job.open_data_stream().await.expect("open the changed native file"));

            let mut wire_pair = if wire { Some(keyed_read_job_tcp_pair(8 * 1024).await) } else { None };
            let result = match wire_pair.as_mut() {
                Some((sender, _)) => job.init_data_stream(sender).await.map(|_| ()),
                None => job.init_data_stream_for_cm().await.map(|_| ()),
            };
            let error = result.expect_err("changed length must refuse before digest publication");
            assert_err_contains(error, "became shorter");
            assert!(!job.file_is_waiting());
            assert!(!job.file_confirmed());
            assert_eq!(job.file_num(), 0);
            assert_eq!(job.total_size(), admitted_size as u64);
            assert_eq!(job.files()[0].size, admitted_size as u64);
            assert_eq!(job.finished_size(), 0);
            assert_eq!(job.transferred(), 0);
            assert_eq!(job.send_file_offset, 0);
            assert!(job.data_stream.is_some(), "the source handle remains owned until retirement");
            assert_eq!(std::fs::metadata(&source).unwrap().len(), changed_size);
            if let Some((_, receiver)) = wire_pair.as_mut() {
                assert!(tokio::time::timeout(Duration::from_millis(20), receiver.next()).await.is_err(),
                    "a refused digest must not reach the native keyed peer");
            }

            std::fs::write(&source, &original).expect("restore the admitted length");
            match wire_pair.as_mut() {
                Some((sender, receiver)) => {
                    let receipt = job.init_data_stream(sender).await
                        .expect("admit a digest for the restored source").expect("digest writer receipt");
                    let encoded = tokio::time::timeout(Duration::from_secs(5), receiver.next()).await
                        .expect("positive peer deadline").expect("positive peer frame")
                        .expect("authenticate the positive digest");
                    let message = Message::parse_from_bytes(&encoded).expect("parse the native peer digest");
                    let Some(message::Union::FileResponse(response)) = message.union else {
                        panic!("positive peer frame is not a file response");
                    };
                    let Some(file_response::Union::Digest(digest)) = response.union else {
                        panic!("positive file response is not a digest");
                    };
                    assert_eq!((digest.id, digest.file_num, digest.file_size),
                        (278, 0, admitted_size as u64));
                    tokio::time::timeout(Duration::from_secs(5), receipt).await
                        .expect("positive writer deadline").expect("join the positive writer")
                        .expect("flush the admitted digest");
                }
                None => assert_eq!(job.init_data_stream_for_cm().await
                    .expect("admit restored CM digest").expect("one CM digest").1, admitted_size as u64),
            }
            assert!(job.file_is_waiting());
            job.confirm_with_offset(0, 0).await.expect("confirm the admitted source");
            let block = job.read().await.expect("read restored source").expect("source block");
            assert_eq!(block.data.as_ref(), original.as_slice());
            if !original.is_empty() {
                assert!(job.read().await.expect("read exact EOF").expect("EOF block").data.is_empty());
            }
            assert_eq!(job.file_num(), 1);
            assert!(job.data_stream.is_none());
            assert_eq!(job.finished_size(), admitted_size as u64);
            assert_eq!(std::fs::read(&source).unwrap(), original);
            println!("SEND_DIGEST_SIZE=pass wire={wire} admitted={admitted_size} changed={changed_size} refused_before_wait=true restored=delivered");
        }
    }

    #[tokio::test]
    async fn send_digest_refuses_a_shorter_source_before_cm_wait() {
        assert_send_digest_size_admission(false).await;
    }

    #[tokio::test]
    async fn send_digest_refuses_a_shorter_source_before_wire_publication() {
        assert_send_digest_size_admission(true).await;
    }

    #[tokio::test]
    async fn transfer_resume_send_is_once_and_preserves_live_progress() {
        let tmp = TestTempDir::new("rustdesk_resume_send_once");
        std::fs::create_dir_all(&tmp.path).unwrap();
        for name in ["first.zip", "second.zip"] {
            std::fs::write(tmp.join(name), b"data").unwrap();
        }
        let mut job = TransferJob::new_read(
            311, JobType::Generic, "remote".into(), tmp.path.clone(),
            1, false, false, false,
        ).unwrap();
        job.is_last_job = true;
        assert!(!job.is_read_step_ready());
        assert!(job.resume());
        assert!(job.is_resume && job.is_read_step_ready());
        assert_eq!(job.finished_size(), 4);
        job.init_data_stream_for_cm().await.unwrap();
        let block = job.read().await.unwrap().unwrap();
        assert_eq!(block.data.as_ref(), b"data");
        assert_eq!(job.finished_size(), 8);
        let state = (job.file_num, job.send_file_offset, job.transferred());
        for _ in 0..8 {
            let accepted = job.resume();
            assert_eq!((accepted, job.finished_size()), (false, 8));
            assert_eq!((job.file_num, job.send_file_offset, job.transferred()), state);
        }
        assert!(job.read().await.unwrap().unwrap().data.is_empty());
        assert!(job.read().await.unwrap().is_none());
        assert_eq!(job.finished_size(), 8);
        assert!(!job.resume());
        for name in ["first.zip", "second.zip"] {
            assert_eq!(std::fs::read(tmp.join(name)).unwrap(), b"data");
        }
        let mut fresh = TransferJob::new_read(
            312, JobType::Generic, "remote".into(), tmp.path.clone(),
            0, false, false, false,
        ).unwrap();
        assert!(!fresh.resume());
        assert!(!fresh.is_resume);
        assert_eq!(fresh.finished_size(), 0);
        println!("TRANSFER_RESUME_SEND=pass first=accepted duplicates=8 progress=preserved bytes=4 eof=exact fresh=refused sources=unchanged");
    }

    #[tokio::test]
    async fn transfer_resume_receive_is_once_and_preserves_owned_output() {
        let tmp = TestTempDir::new("rustdesk_resume_receive_once");
        std::fs::create_dir_all(&tmp.path).unwrap();
        let mut job = TransferJob::new_write(
            313, JobType::Generic, "remote".into(), tmp.path.clone(),
            0, false, true, false,
        );
        job.is_last_job = true;
        assert!(job.resume());
        assert!(job.is_resume && !job.is_last_job);
        let mut entry = new_file_entry("incoming.bin");
        entry.size = 4;
        job.set_files(vec![entry]).unwrap();
        job.write(FileTransferBlock {
            id: 313, file_num: 0, data: b"data".to_vec().into(),
            ..Default::default()
        }).await.unwrap();
        let state = (job.file_num, job.receive_file_offset, job.finished_size(), job.transferred());
        for _ in 0..8 {
            assert!(!job.resume());
            assert_eq!((job.file_num, job.receive_file_offset, job.finished_size(), job.transferred()), state);
            assert!(job.incoming.is_some() && job.data_stream.is_some());
        }
        job.finish_current_write_file().await.unwrap();
        job.save_files().await.unwrap();
        assert_eq!(std::fs::read(tmp.join("incoming.bin")).unwrap(), b"data");
        assert!(!job.resume());
        let mut fresh = TransferJob::new_write(
            314, JobType::Generic, "remote".into(), tmp.path.clone(),
            0, false, true, false,
        );
        assert!(!fresh.resume());
        assert!(!fresh.is_resume);
        assert!(fresh.incoming.is_none() && fresh.data_stream.is_none());
        println!("TRANSFER_RESUME_RECEIVE=pass first=accepted duplicates=8 owner=preserved bytes=4 final=exact fresh=refused");
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    fn deny_nonexclusive_io_opens_for_test_child() {
        let statement = |code, k| crate::libc::sock_filter {
            code: code as u16, jt: 0, jf: 0, k,
        };
        let jump = |code, k, jt, jf| crate::libc::sock_filter {
            code: code as u16, jt, jf, k,
        };
        let load = crate::libc::BPF_LD | crate::libc::BPF_W | crate::libc::BPF_ABS;
        let equal = crate::libc::BPF_JMP | crate::libc::BPF_JEQ | crate::libc::BPF_K;
        let bits = crate::libc::BPF_JMP | crate::libc::BPF_JSET | crate::libc::BPF_K;
        let ret = crate::libc::BPF_RET | crate::libc::BPF_K;
        let mut filter = [
            statement(load, 4), // seccomp_data.arch
            jump(equal, 0xc000003e, 1, 0), // AUDIT_ARCH_X86_64
            statement(ret, crate::libc::SECCOMP_RET_KILL_PROCESS),
            statement(load, 0), // seccomp_data.nr
            jump(bits, 0x40000000, 0, 1), // reject x32
            statement(ret, crate::libc::SECCOMP_RET_KILL_PROCESS),
            jump(equal, crate::libc::SYS_openat as u32, 3, 0),
            jump(equal, crate::libc::SYS_open as u32, 4, 0),
            jump(equal, crate::libc::SYS_openat2 as u32, 8, 0),
            statement(ret, crate::libc::SECCOMP_RET_ALLOW),
            statement(load, 32), // openat flags: args[2]
            statement(crate::libc::BPF_JMP | crate::libc::BPF_JA, 2),
            statement(load, 24), // open flags: args[1]
            statement(crate::libc::BPF_JMP | crate::libc::BPF_JA, 0),
            jump(bits, crate::libc::O_PATH as u32, 3, 0),
            statement(crate::libc::BPF_ALU | crate::libc::BPF_AND | crate::libc::BPF_K,
                (crate::libc::O_CREAT | crate::libc::O_EXCL) as u32),
            jump(equal, (crate::libc::O_CREAT | crate::libc::O_EXCL) as u32, 1, 0),
            statement(ret, crate::libc::SECCOMP_RET_ERRNO | crate::libc::EOWNERDEAD as u32),
            statement(ret, crate::libc::SECCOMP_RET_ALLOW),
        ];
        let program = crate::libc::sock_fprog {
            len: filter.len() as u16,
            filter: filter.as_mut_ptr(),
        };
        assert_eq!(unsafe {
            crate::libc::prctl(crate::libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0)
        }, 0, "no-new-privileges: {}", std::io::Error::last_os_error());
        assert_eq!(unsafe {
            crate::libc::syscall(crate::libc::SYS_seccomp,
                crate::libc::SECCOMP_SET_MODE_FILTER,
                crate::libc::SECCOMP_FILTER_FLAG_TSYNC, &program)
        }, 0, "child-only synchronized filter: {}", std::io::Error::last_os_error());
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    async fn assert_send_source_type_precedes_io_open(resume: bool) {
        use std::os::unix::{ffi::OsStrExt, fs::{FileTypeExt, OpenOptionsExt}};

        let mode = if resume { "resume" } else { "initial" };
        if std::env::var("RUSTDESK_SEND_PREOPEN_TEST_CHILD").as_deref() != Ok(mode) {
            let case = if resume {
                "fs::tests::send_resume_acquisition_refuses_special_file_before_io_open"
            } else {
                "fs::tests::send_initial_acquisition_refuses_special_file_before_io_open"
            };
            let output = tokio::task::spawn_blocking(move || {
                std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", case, "--nocapture", "--test-threads=1"])
                    .env("RUSTDESK_SEND_PREOPEN_TEST_CHILD", mode)
                    .output()
            }).await.unwrap().unwrap();
            assert!(output.status.success(),
                "isolated child status={:?}, stdout={:?}, stderr={:?}",
                output.status, String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr));
            let stdout = String::from_utf8(output.stdout).unwrap();
            let markers: Vec<_> = stdout.lines()
                .filter_map(|line| line.find("SEND_PREOPEN_ADMISSION=pass ")
                    .map(|offset| &line[offset..])).collect();
            assert_eq!(markers.len(), 1);
            println!("{}", markers[0]);
            return;
        }

        let tmp = TestTempDir::new("rustdesk_send_preopen");
        std::fs::create_dir_all(&tmp.path).unwrap();
        let source = tmp.join("source.zip");
        let original = tmp.join("original.zip");
        std::fs::write(&source, b"ordinary").unwrap();
        let mut positive = TransferJob::open_send_file(source.clone()).await
            .expect("the same artifact must still acquire regular sources");
        let mut bytes = Vec::new();
        positive.read_to_end(&mut bytes).await.unwrap();
        assert_eq!(bytes, b"ordinary");
        let mut sentinel = positive.into_std().await;
        let mut job = TransferJob::new_read(
            224, JobType::Generic, String::new(), source.clone(),
            0, false, false, true,
        ).unwrap();
        std::fs::rename(&source, &original).unwrap();
        let name = std::ffi::CString::new(source.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { crate::libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        drop(std::fs::OpenOptions::new().read(true)
            .custom_flags(crate::libc::O_NONBLOCK | crate::libc::O_NOCTTY)
            .open(&source).expect("the private FIFO permits a real nonblocking reader"));

        deny_nonexclusive_io_opens_for_test_child();
        assert!(unsafe { crate::libc::syscall(crate::libc::SYS_getpid) } > 0,
            "unrelated syscalls must remain available");
        let denied = std::fs::OpenOptions::new().read(true)
            .custom_flags(crate::libc::O_NONBLOCK | crate::libc::O_NOCTTY)
            .open(&source).expect_err("the kernel must refuse a real I/O open");
        assert_eq!(denied.raw_os_error(), Some(crate::libc::EOWNERDEAD));
        let path_only = std::fs::OpenOptions::new().read(true)
            .custom_flags(crate::libc::O_PATH | crate::libc::O_CLOEXEC)
            .open(&source).expect("metadata-only acquisition remains available");
        assert!(path_only.metadata().unwrap().file_type().is_fifo());
        drop(path_only);

        let result = if resume {
            job.confirm_with_offset(0, 2).await.map(|_| ())
        } else {
            job.init_data_stream_for_cm().await.map(|_| ())
        };
        let error = result.expect_err("the special source must be refused");
        assert!(job.data_stream.is_none());
        assert!(!job.file_confirmed());
        assert!(!job.file_is_waiting());
        assert_eq!((job.file_num(), job.send_file_offset, job.finished_size(), job.transferred()),
            (0, 0, 0, 0));
        std::io::Seek::seek(&mut sentinel, std::io::SeekFrom::Start(0)).unwrap();
        bytes.clear();
        std::io::Read::read_to_end(&mut sentinel, &mut bytes).unwrap();
        assert_eq!(bytes, b"ordinary");
        drop(sentinel);
        std::fs::remove_file(&source).unwrap();
        std::fs::remove_file(&original).unwrap();
        std::fs::remove_dir(&tmp.path).unwrap();
        assert_eq!(error.to_string(), "send source is not a regular file",
            "refusal must precede the kernel-denied I/O open: {:?}", error);
        println!("SEND_PREOPEN_ADMISSION=pass mode={} io_open=kernel-denied path_open=allowed regular=read", mode);
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[tokio::test]
    async fn send_initial_acquisition_refuses_special_file_before_io_open() {
        assert_send_source_type_precedes_io_open(false).await;
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[tokio::test]
    async fn send_resume_acquisition_refuses_special_file_before_io_open() {
        assert_send_source_type_precedes_io_open(true).await;
    }

    #[cfg(target_os = "linux")]
    async fn send_fifo_replacement_is_refused(resume: bool) {
        use std::os::unix::{ffi::OsStrExt, fs::OpenOptionsExt};

        let tmp = TestTempDir::new("rustdesk_send_fifo_swap");
        std::fs::create_dir_all(&tmp.path).unwrap();
        let source = tmp.join("source.zip");
        let original = tmp.join("original.zip");
        std::fs::write(&source, b"ordinary").unwrap();
        let mut job = TransferJob::new_read(
            220, JobType::Generic, String::new(), source.clone(),
            0, false, false, true,
        ).expect("admit a real regular source before replacement");
        std::fs::rename(&source, &original).unwrap();
        let name = std::ffi::CString::new(source.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { crate::libc::mkfifo(name.as_ptr(), 0o600) }, 0);

        let (prompt, result) = {
            let step = async {
                if resume {
                    job.confirm_with_offset(0, 2).await.map(|_| ())
                } else {
                    job.init_data_stream_for_cm().await.map(|_| ())
                }
            };
            tokio::pin!(step);
            match tokio::time::timeout(Duration::from_millis(200), &mut step).await {
                Ok(result) => (true, result),
                Err(_) => {
                    // Linux permits O_RDWR on a FIFO without a peer. Release the old blocking
                    // open and await its exact result before failing; do not abandon its worker.
                    let release = std::fs::OpenOptions::new().read(true).write(true)
                        .custom_flags(crate::libc::O_NONBLOCK).open(&source)
                        .expect("release a blocked old source open");
                    let result = tokio::time::timeout(Duration::from_secs(2), &mut step)
                        .await.expect("released source operation must finish");
                    drop(release);
                    (false, result)
                }
            }
        };
        assert!(prompt && result.is_err(), "prompt={}, result={:?}", prompt, result);
        assert!(job.data_stream.is_none());
        assert!(!job.file_confirmed());
        assert!(!job.file_is_waiting());
        assert_eq!(job.send_file_offset, 0);
        assert_eq!(job.file_num(), 0);
        assert_eq!(job.finished_size(), 0);
        assert_eq!(job.transferred(), 0);
        assert_eq!(std::fs::read(&original).unwrap(), b"ordinary");

        std::fs::remove_file(&source).unwrap();
        std::fs::rename(&original, &source).unwrap();
        assert_eq!(job.init_data_stream_for_cm().await.unwrap().unwrap().1, 8);
        let offset = if resume { 2 } else { 0 };
        job.confirm_with_offset(0, offset).await.expect("confirm restored regular source");
        let block = job.read().await.unwrap().unwrap();
        assert_eq!(block.data.as_ref(), &b"ordinary"[offset as usize..]);
        assert_eq!(job.finished_size(), 8);
        assert_eq!(job.transferred(), 8);
        assert!(job.read().await.unwrap().unwrap().data.is_empty());
        assert_eq!(job.file_num(), 1);
        assert!(job.data_stream.is_none());
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn send_open_refuses_a_fifo_replaced_after_enumeration() {
        send_fifo_replacement_is_refused(false).await;
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn send_resume_refuses_a_fifo_replaced_after_enumeration() {
        send_fifo_replacement_is_refused(true).await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn send_open_refuses_nonregular_replacements() {
        use std::os::unix::fs::symlink;

        for kind in ["directory", "device"] {
            let tmp = TestTempDir::new("rustdesk_send_nonregular_swap");
            std::fs::create_dir_all(&tmp.path).unwrap();
            let source = tmp.join("source.zip");
            std::fs::write(&source, b"ordinary").unwrap();
            let mut job = TransferJob::new_read(
                221, JobType::Generic, String::new(), source.clone(),
                0, false, false, false,
            ).unwrap();
            std::fs::remove_file(&source).unwrap();
            if kind == "directory" {
                std::fs::create_dir(&source).unwrap();
            } else {
                symlink("/dev/null", &source).unwrap();
            }
            job.init_data_stream_for_cm().await
                .expect_err("the opened source object must be a regular file");
            assert!(job.data_stream.is_none());
            assert_eq!(job.file_num(), 0);
            assert_eq!(job.finished_size(), 0);
            assert_eq!(job.transferred(), 0);
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn send_source_open_preserves_regular_files_and_source_links() {
        use std::os::unix::fs::symlink;

        let tmp = TestTempDir::new("rustdesk_send_source_links");
        let directory = tmp.join("files");
        std::fs::create_dir_all(&directory).unwrap();
        let source = directory.join("source.zip");
        std::fs::write(&source, b"ordinary").unwrap();
        let file_link = tmp.join("file.zip");
        let parent_link = tmp.join("directory");
        symlink(&source, &file_link).unwrap();
        symlink(&directory, &parent_link).unwrap();
        for path in [source, file_link, parent_link.join("source.zip")] {
            for offset in [0, 2] {
                let mut job = TransferJob::new_read(
                    222, JobType::Generic, String::new(), path.clone(),
                    0, false, false, true,
                ).unwrap();
                if offset == 0 {
                    assert_eq!(job.init_data_stream_for_cm().await.unwrap().unwrap().1, 8);
                }
                job.confirm_with_offset(0, offset).await.unwrap();
                let block = job.read().await.unwrap().unwrap();
                assert_eq!(block.data.as_ref(), &b"ordinary"[offset as usize..]);
                assert_eq!(job.finished_size(), 8);
                assert!(job.read().await.unwrap().unwrap().data.is_empty());
                assert_eq!(job.file_num(), 1);
                assert!(job.data_stream.is_none());
            }
        }
    }

    #[tokio::test]
    async fn receive_job_cannot_initialize_a_send_source() {
        let tmp = TestTempDir::new("rustdesk_receive_send_open");
        std::fs::create_dir_all(&tmp.path).unwrap();
        let destination = tmp.join("incoming.zip");
        std::fs::write(&destination, b"old").unwrap();
        let mut entry = new_file_entry("");
        entry.size = 3;
        let mut job = new_write_job_with_files(223, destination.clone(), vec![entry]).unwrap();
        job.init_data_stream_for_cm().await
            .expect_err("a receive job cannot open a send source");
        assert!(job.data_stream.is_none());
        assert!(job.incoming.is_none());
        assert_eq!(job.finished_size(), 0);
        assert_eq!(job.transferred(), 0);
        assert_eq!(std::fs::read(&destination).unwrap(), b"old");
        job.confirm_with_offset(0, 0).await.unwrap();
        job.write(FileTransferBlock {
            id: 223, file_num: 0, data: b"new".to_vec().into(),
            ..Default::default()
        }).await.expect("the refused read must preserve receive admission");
        job.finalize_write(1).await.unwrap();
        assert_eq!(std::fs::read(&destination).unwrap(), b"new");
        assert_eq!(std::fs::read_dir(&tmp.path).unwrap().count(), 1);
    }

    #[test]
    fn send_file_job_refuses_a_start_index_outside_its_native_list() {
        let tmp = TestTempDir::new("rustdesk_send_index_admission");
        let directory = tmp.join("files");
        let single = tmp.join("single.zip");
        let empty = tmp.join("empty");
        std::fs::create_dir_all(&directory).expect("create send directory");
        std::fs::create_dir(&empty).expect("create empty send directory");
        std::fs::write(directory.join("first.zip"), b"first").expect("create first source");
        std::fs::write(directory.join("second.zip"), b"second").expect("create second source");
        std::fs::write(&single, b"single").expect("create single source");
        let mut admitted = Vec::new();

        for (path, count) in [(&directory, 2), (&single, 1), (&empty, 0)] {
            for file_num in [count + 1, i32::MAX, -1, i32::MIN] {
                let result = TransferJob::new_read(
                    174,
                    JobType::Generic,
                    String::new(),
                    path.clone(),
                    file_num,
                    false,
                    false,
                    false,
                );
                if result.is_ok() {
                    admitted.push((path.clone(), file_num));
                }
            }
        }

        assert_eq!(
            std::fs::read(&single).expect("read unchanged source"),
            b"single"
        );
        assert_eq!(
            std::fs::read(directory.join("first.zip")).expect("read unchanged first source"),
            b"first"
        );
        assert_eq!(
            std::fs::read(directory.join("second.zip")).expect("read unchanged second source"),
            b"second"
        );
        assert!(empty.is_dir());
        assert!(
            admitted.is_empty(),
            "invalid send indexes were admitted: {:?}",
            admitted
        );
    }

    #[tokio::test]
    async fn send_file_job_preserves_valid_start_resume_and_exact_end() {
        let tmp = TestTempDir::new("rustdesk_send_index_valid");
        let directory = tmp.join("files");
        let single = tmp.join("single.zip");
        let empty = tmp.join("empty");
        std::fs::create_dir_all(&directory).expect("create send directory");
        std::fs::create_dir(&empty).expect("create empty send directory");
        std::fs::write(directory.join("first.zip"), b"first").expect("create first source");
        std::fs::write(directory.join("second.zip"), b"second").expect("create second source");
        std::fs::write(&single, b"single").expect("create single source");

        for (path, count) in [(&directory, 2), (&single, 1), (&empty, 0)] {
            for start in 0..=count {
                let mut job = TransferJob::new_read(
                    175,
                    JobType::Generic,
                    String::new(),
                    path.clone(),
                    start,
                    false,
                    false,
                    false,
                )
                .expect("admit a valid start or exact end index");
                assert_eq!(job.files().len(), count as usize);
                assert!(job.data_stream.is_none());
                let mut sent = 0;
                for file_num in start..count {
                    let entry = &job.files()[file_num as usize];
                    let expected = std::fs::read(TransferJob::join(path, &entry.name))
                        .expect("read the exact enumerated source");
                    assert!(!expected.is_empty());
                    job.init_data_stream_for_cm()
                        .await
                        .expect("open current source");
                    let block = job
                        .read()
                        .await
                        .expect("read source")
                        .expect("source block");
                    assert_eq!(block.id, 175);
                    assert_eq!(block.file_num, file_num);
                    assert!(!block.compressed);
                    assert_eq!(block.data.as_ref(), expected.as_slice());
                    sent += expected.len() as u64;
                    let eof = job
                        .read()
                        .await
                        .expect("read source EOF")
                        .expect("EOF block");
                    assert_eq!(eof.file_num, file_num);
                    assert!(eof.data.is_empty());
                    assert_eq!(job.file_num(), file_num + 1);
                }
                assert!(job
                    .init_data_stream_for_cm()
                    .await
                    .expect("exact list end")
                    .is_none());
                assert!(job.read().await.expect("complete exact list").is_none());
                assert_eq!(job.file_num(), count);
                assert!(job.data_stream.is_none());
                assert!(job.job_completed());
                assert_eq!(job.finished_size(), sent);
                assert_eq!(job.transferred(), sent);
            }
        }
    }

    #[tokio::test]
    async fn send_resume_seeks_the_source_not_receive_sidecars() {
        let tmp = TestTempDir::new("rustdesk_send_resume");
        std::fs::create_dir_all(&tmp.path).expect("create source directory");
        let source = tmp.join("source.bin");
        std::fs::write(&source, b"source-bytes").expect("stage source file");
        std::fs::write(tmp.join("source.bin.download"), b"wrong-sidecar")
            .expect("stage unrelated receive sidecar");
        std::fs::write(tmp.join("source.bin.digest"), b"{}")
            .expect("stage unrelated digest sidecar");
        let mut job = TransferJob::new_read(
            84,
            JobType::Generic,
            "remote.bin".to_owned(),
            source,
            0,
            false,
            false,
            false,
        )
        .expect("create send job");
        let request = FileTransferSendConfirmRequest {
            id: 84,
            file_num: 0,
            union: Some(fixture_resume_action(7, fixture_resume_prefix(12, b"source-"))),
            ..Default::default()
        };

        job.confirm(&request)
            .await
            .expect("seek the actual send source");
        let block = job
            .read()
            .await
            .expect("read resumed source")
            .expect("source has bytes after the offset");
        assert_eq!(block.data.as_ref(), b"bytes");
        assert_eq!(
            std::fs::read(tmp.join("source.bin.download")).expect("read unrelated receive sidecar"),
            b"wrong-sidecar"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn send_resume_keeps_the_announced_source_after_path_replacement() {
        let tmp = TestTempDir::new("rustdesk_send_resume_source_owner");
        std::fs::create_dir_all(&tmp.path).expect("create send directory");
        let source = tmp.join("source.bin");
        let displaced = tmp.join("announced.bin");
        std::fs::write(&source, b"original-bytes").expect("create original source");
        let mut job = TransferJob::new_read(
            172,
            JobType::Generic,
            String::new(),
            source.clone(),
            0,
            false,
            false,
            true,
        )
        .expect("admit send job");
        let (_, size) = job
            .init_data_stream_for_cm()
            .await
            .expect("open announced source")
            .expect("announce overwrite metadata");
        assert_eq!(size, 14);
        assert!(job.file_is_waiting());
        std::fs::rename(&source, &displaced).expect("move announced source");
        std::fs::write(&source, b"replacement").expect("install replacement source");
        let request = FileTransferSendConfirmRequest {
            id: 172,
            file_num: 0,
            union: Some(fixture_resume_action(9, fixture_resume_prefix(14, b"original-"))),
            ..Default::default()
        };

        job.confirm(&request)
            .await
            .expect("resume the announced source");
        assert!(job.file_confirmed());
        assert_eq!(job.finished_size(), 9);
        assert_eq!(job.transferred(), 9);
        let block = job
            .read()
            .await
            .expect("read the retained source")
            .expect("announced source has a suffix");
        assert!(!block.compressed);
        assert_eq!(block.data.as_ref(), b"bytes");
        assert_eq!(
            std::fs::read(&source).expect("read replacement"),
            b"replacement"
        );
        assert_eq!(
            std::fs::read(&displaced).expect("read displaced original"),
            b"original-bytes"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn send_resume_bounds_the_offset_by_the_announced_source() {
        let tmp = TestTempDir::new("rustdesk_send_resume_retained_length");
        std::fs::create_dir_all(&tmp.path).expect("create send directory");
        let source = tmp.join("source.bin");
        std::fs::write(&source, b"short-value").expect("create source");
        let mut job = TransferJob::new_read(
            173,
            JobType::Generic,
            String::new(),
            source.clone(),
            0,
            false,
            false,
            true,
        )
        .expect("admit send job");
        let (_, size) = job
            .init_data_stream_for_cm()
            .await
            .expect("open announced source")
            .expect("announce overwrite metadata");
        assert_eq!(size, 11);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&source)
            .expect("open retained source for truncation")
            .set_len(5)
            .expect("shrink the retained source below its admitted size");
        std::fs::rename(&source, tmp.join("announced.bin")).expect("move short source");
        std::fs::write(&source, b"replacement-contents").expect("install larger replacement");
        let mut request = FileTransferSendConfirmRequest {
            id: 173,
            file_num: 0,
            union: Some(fixture_resume_action(6, vec![0; 32].into())),
            ..Default::default()
        };

        let error = job
            .confirm(&request)
            .await
            .expect_err("replacement length cannot authorize an offset beyond the announced file");
        assert!(error.to_string().contains("exceeds file length 5"));
        assert!(!job.file_confirmed());
        assert!(job.file_is_waiting());
        assert_eq!(job.finished_size(), 0);
        assert_eq!(job.transferred(), 0);
        assert!(job.data_stream.is_some());

        std::fs::write(tmp.join("announced.bin"), b"short-value")
            .expect("restore the retained object's admitted contents before valid resume");
        request.union = Some(fixture_resume_action(2, fixture_resume_prefix(11, b"sh")));
        job.confirm(&request)
            .await
            .expect("a valid offset still seeks the retained source");
        let block = job
            .read()
            .await
            .expect("read the valid retained suffix")
            .expect("restored source has a suffix");
        assert!(!block.compressed);
        assert_eq!(block.data.as_ref(), b"ort-value");
        assert_eq!(
            std::fs::read(&source).expect("read larger replacement"),
            b"replacement-contents"
        );
    }

    async fn assert_send_read_refuses_length_change(
        admitted_size: usize,
        read_first_block: bool,
        changed_size: usize,
    ) {
        const BLOCK_SIZE: usize = 128 * 1024;
        let tmp = TestTempDir::new("rustdesk_send_read_length_change");
        std::fs::create_dir_all(&tmp.path).expect("create source directory");
        let source = tmp.join("source.zip");
        let original = vec![0x5a; admitted_size];
        std::fs::write(&source, &original).expect("create admitted source");
        let mut job = TransferJob::new_read(
            177,
            JobType::Generic,
            String::new(),
            source.clone(),
            0,
            false,
            false,
            false,
        )
        .expect("admit send job");
        job.init_data_stream_for_cm().await.expect("open source");
        let sent = if read_first_block {
            let block = job.read().await.expect("read prefix").expect("prefix block");
            assert!(!block.compressed);
            assert_eq!(block.file_num, 0);
            assert_eq!(block.data.as_ref(), &original[..BLOCK_SIZE]);
            BLOCK_SIZE as u64
        } else {
            0
        };
        std::fs::OpenOptions::new()
            .write(true)
            .open(&source)
            .expect("open source for an in-place size change")
            .set_len(changed_size as u64)
            .expect("change source length");

        job.read()
            .await
            .expect_err("a changed source must not emit out-of-contract bytes or successful EOF");
        assert_eq!(job.file_num(), 0);
        assert_eq!(job.finished_size(), sent);
        assert_eq!(job.transferred(), sent);
        assert_eq!(job.total_size(), admitted_size as u64);
        assert_eq!(job.files()[0].size, admitted_size as u64);
        assert!(job.data_stream.is_none());
        assert_eq!(
            std::fs::metadata(&source)
                .expect("read changed source metadata")
                .len(),
            changed_size as u64
        );
    }

    #[tokio::test]
    async fn send_read_refuses_short_source_before_declared_eof() {
        assert_send_read_refuses_length_change(6, false, 3).await;
    }

    #[tokio::test]
    async fn send_read_refuses_truncation_after_a_full_block() {
        assert_send_read_refuses_length_change(128 * 1024 + 3, true, 128 * 1024).await;
    }

    #[tokio::test]
    async fn send_read_preserves_exact_lengths_and_resumed_eof() {
        const BLOCK_SIZE: usize = 128 * 1024;
        let tmp = TestTempDir::new("rustdesk_send_read_exact_lengths");
        std::fs::create_dir_all(&tmp.path).expect("create source directory");
        let source = tmp.join("source.zip");
        for size in [
            0,
            1,
            BLOCK_SIZE - 1,
            BLOCK_SIZE,
            BLOCK_SIZE + 1,
            2 * BLOCK_SIZE + 3,
        ] {
            let expected: Vec<_> = (0..size).map(|i| (i % 251) as u8).collect();
            for start in [0, size / 2, size] {
                std::fs::write(&source, &expected).expect("create exact source");
                let mut job = TransferJob::new_read(
                    178,
                    JobType::Generic,
                    String::new(),
                    source.clone(),
                    0,
                    false,
                    false,
                    false,
                )
                .expect("admit exact source");
                job.init_data_stream_for_cm().await.expect("open exact source");
                job.confirm(&FileTransferSendConfirmRequest {
                    id: 178,
                    file_num: 0,
                    union: Some(if start == 0 { file_transfer_send_confirm_request::Union::OffsetBlk(0) }
                        else { fixture_resume_action(start as u32,
                            fixture_resume_prefix(size as u64, &expected[..start])) }),
                    ..Default::default()
                })
                .await
                .expect("confirm a valid initial or resumed position");
                let mut received = Vec::new();
                for _ in 0..5 {
                    if job.file_num() != 0 {
                        break;
                    }
                    let block = job
                        .read()
                        .await
                        .expect("read exact source")
                        .expect("file block");
                    assert!(!block.compressed);
                    assert_eq!(block.id, 178);
                    assert_eq!(block.file_num, 0);
                    assert!(block.data.len() <= BLOCK_SIZE);
                    if block.data.is_empty() {
                        assert_eq!(received.as_slice(), &expected[start..]);
                    } else {
                        received.extend_from_slice(&block.data);
                        assert!(received.len() <= size - start);
                    }
                }
                assert_eq!(job.file_num(), 1);
                assert_eq!(received.as_slice(), &expected[start..]);
                assert!(job.read().await.expect("finish exact list").is_none());
                assert!(job.job_completed());
                assert!(job.data_stream.is_none());
                assert_eq!(job.finished_size(), size as u64);
                assert_eq!(job.transferred(), size as u64);
            }
        }
    }

    #[tokio::test]
    async fn send_read_retires_skipped_progress_before_the_next_file() {
        const BLOCK_SIZE: usize = 128 * 1024;
        let tmp = TestTempDir::new("rustdesk_send_read_skip_position");
        std::fs::create_dir_all(&tmp.path).expect("create source directory");
        std::fs::write(tmp.join("a.zip"), vec![0x5a; BLOCK_SIZE + 3]).expect("create first source");
        std::fs::write(tmp.join("b.zip"), b"next").expect("create next source");
        std::fs::write(tmp.join("c.zip"), b"").expect("create empty source");
        let mut job = TransferJob::new_read(
            179,
            JobType::Generic,
            String::new(),
            tmp.path.clone(),
            0,
            false,
            false,
            false,
        )
        .expect("admit multi-file source");
        job.files.sort_by(|left, right| left.name.cmp(&right.name));
        assert_eq!(job.files().len(), 3);
        job.init_data_stream_for_cm().await.expect("open first source");
        let first = job.read().await.expect("read first prefix").expect("prefix");
        assert_eq!(first.data.len(), BLOCK_SIZE);
        assert!(!first.compressed);
        job.set_file_skipped()
            .expect("retire the partial first source");
        assert_eq!(job.file_num(), 1);
        job.init_data_stream_for_cm().await.expect("open next source");
        let next = job
            .read()
            .await
            .expect("read next source")
            .expect("next block");
        assert_eq!(next.file_num, 1);
        assert_eq!(next.data.as_ref(), b"next");
        let eof = job
            .read()
            .await
            .expect("complete next source")
            .expect("next EOF");
        assert!(eof.data.is_empty());
        assert_eq!(job.file_num(), 2);
        job.init_data_stream_for_cm().await.expect("open empty source");
        let empty = job
            .read()
            .await
            .expect("complete empty source")
            .expect("empty EOF");
        assert!(empty.data.is_empty());
        assert_eq!(empty.file_num, 2);
        assert_eq!(job.file_num(), 3);
        assert!(job.read().await.expect("complete file list").is_none());
        assert!(job.job_completed());
        assert_eq!(job.finished_size(), BLOCK_SIZE as u64 + 4);
        assert_eq!(job.transferred(), BLOCK_SIZE as u64 + 4);
    }

    #[tokio::test]
    async fn send_open_failure_keeps_the_failed_file_number() {
        let tmp = TestTempDir::new("rustdesk_send_open_failure");
        std::fs::create_dir_all(&tmp.path).expect("create send directory");
        let source = tmp.join("source.txt");
        std::fs::write(&source, b"listed-before-open").expect("create send source");
        let mut job = TransferJob::new_read(
            171,
            JobType::Generic,
            String::new(),
            source.clone(),
            0,
            false,
            false,
            false,
        )
        .expect("admit send job");
        assert_eq!(job.files().len(), 1);
        std::fs::remove_file(source).expect("retire source before open");

        job.init_data_stream_for_cm()
            .await
            .expect_err("the missing source must fail to open");
        assert_eq!(job.file_num(), 0);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn resume_confirmation_preserves_the_largest_wire_offset() {
        use std::io::{Seek, SeekFrom, Write};

        let tmp = TestTempDir::new("rustdesk_resume_max_wire_offset");
        std::fs::create_dir_all(&tmp.path).expect("create source directory");
        let path = tmp.join("source.zip");
        let offset = u64::from(u32::MAX);
        let mut file = std::fs::File::create(&path).expect("create sparse source");
        file.seek(SeekFrom::Start(offset))
            .expect("seek to exact wire boundary");
        file.write_all(b"tail").expect("write sparse tail marker");
        {
            use std::os::unix::fs::MetadataExt;
            assert!(file.metadata().expect("inspect sparse source").blocks() * 512 <= 128 * 1024);
        }
        drop(file);
        let mut job = TransferJob::new_read(
            220,
            JobType::Generic,
            "remote.zip".to_owned(),
            path,
            0,
            false,
            false,
            true,
        )
        .expect("admit sparse source");
        let started = std::time::Instant::now();
        let request = job
            .confirm_with_offset(0, offset)
            .await
            .expect("admit exact maximum");
        let wire = request.write_to_bytes().expect("encode exact maximum");
        let decoded = FileTransferSendConfirmRequest::parse_from_bytes(&wire)
            .expect("decode exact maximum");
        assert_eq!(u64::from(decoded.resume().offset), offset);
        assert_eq!(job.finished_size(), offset);
        assert_eq!(job.transferred(), offset);
        let block = job
            .read()
            .await
            .expect("read sparse tail")
            .expect("tail marker");
        assert_eq!(block.data.as_ref(), b"tail");
        assert_eq!(job.finished_size(), offset + 4);
        assert_eq!(job.transferred(), offset + 4);
        let eof = job.read().await.expect("read exact EOF").expect("EOF block");
        assert!(eof.data.is_empty());
        assert_eq!(job.file_num(), 1);
        println!("FILE_METADATA_MAX_OFFSET=pass bytes={offset} elapsed_ms={}", started.elapsed().as_millis());
    }

    #[tokio::test]
    async fn resume_confirmation_zero_starts_a_fresh_transfer() {
        let tmp = TestTempDir::new("rustdesk_resume_zero_offset");
        let destination = tmp.join("destination");
        std::fs::create_dir_all(&destination).expect("create receive directory");
        let source = tmp.join("source.zip");
        std::fs::write(&source, b"new").expect("create source");
        let mut sender = TransferJob::new_read(
            221,
            JobType::Generic,
            "remote.zip".to_owned(),
            source,
            0,
            false,
            false,
            true,
        )
        .expect("admit send source");
        sender.init_data_stream_for_cm().await.expect("open source");
        let mut entry = new_file_entry("incoming.bin");
        entry.size = 3;
        let mut receiver = new_write_job_with_files(221, destination.clone(), vec![entry])
            .expect("admit receive file");
        for job in [&mut sender, &mut receiver] {
            let request = job
                .confirm_with_offset(0, 0)
                .await
                .expect("confirm zero offset");
            let wire = request.write_to_bytes().expect("encode explicit zero offset");
            let decoded = FileTransferSendConfirmRequest::parse_from_bytes(&wire)
                .expect("decode explicit zero offset");
            assert_eq!(
                decoded.union,
                Some(file_transfer_send_confirm_request::Union::OffsetBlk(0))
            );
            assert!(job.file_confirmed());
            assert_eq!(job.finished_size(), 0);
            assert_eq!(job.transferred(), 0);
        }
        let block = sender
            .read()
            .await
            .expect("read source")
            .expect("source block");
        receiver.write(block).await.expect("receive fresh bytes");
        receiver.finalize_write(1).await.expect("publish fresh file");
        assert_eq!(
            std::fs::read(destination.join("incoming.bin")).expect("read publication"),
            b"new"
        );
        assert_eq!(
            std::fs::read_dir(&destination)
                .expect("inspect cleanup")
                .count(),
            1
        );
    }

    #[test]
    fn file_list_admission_is_single_use_and_transactional() {
        for files in [Vec::new(), vec![new_file_entry("original.bin")]] {
            let mut job = new_validation_job(216);
            job.set_files(vec![new_file_entry("../escape.bin")])
                .expect_err("refused first admission must leave the job unadmitted");
            job.set_files(files.clone()).expect("admit the original list");
            for replacement in [files.clone(), Vec::new(), vec![new_file_entry("other.bin")]] {
                job.set_files(replacement)
                    .expect_err("even an empty or identical admitted list is immutable");
                assert_eq!(job.files(), &files);
                assert_eq!(job.total_size(), 0);
                assert_eq!(job.file_num(), 0);
                assert!(job.data_stream.is_none());
                assert!(job.incoming.is_none());
            }
        }
    }

    #[tokio::test]
    async fn receive_file_list_replacement_cannot_authorize_early_done() {
        let tmp = TestTempDir::new("rustdesk_receive_list_owner");
        std::fs::create_dir_all(&tmp.path).expect("create receive directory");
        let mut first = new_file_entry("first.bin");
        first.size = 5;
        let mut second = new_file_entry("second.bin");
        second.size = 4;
        let original = vec![first.clone(), second];
        let mut job = new_write_job_with_files(217, tmp.path.clone(), original.clone())
            .expect("admit both files once");
        job.write(FileTransferBlock {
            id: 217,
            file_num: 0,
            data: b"first".to_vec().into(),
            ..Default::default()
        })
        .await
        .expect("stage the complete first file");

        job.data_stream.as_mut().expect("retain the staged stream")
            .flush().await.expect("flush the staged prefix");
        let replacement_refused = job.set_files(vec![first]).is_err();
        let early_done_refused = job.finalize_write(1).await.is_err();
        let published = tmp.join("first.bin").exists();
        assert!(
            replacement_refused && early_done_refused && !published,
            "replacement_refused={} early_done_refused={} published={}",
            replacement_refused,
            early_done_refused,
            published
        );
        assert_eq!(job.files(), &original);
        assert_eq!(job.total_size(), 9);
        assert_eq!(job.finished_size(), 5);
        assert_eq!(job.transferred(), 5);
        assert_eq!(job.file_num(), 0);
        assert!(job.data_stream.is_some());
        assert!(job.incoming.is_some());
        assert_eq!(std::fs::read(part_of(&tmp.join("first.bin")).unwrap()).unwrap(), b"first");

        job.write(FileTransferBlock {
            id: 217,
            file_num: 1,
            data: b"next".to_vec().into(),
            ..Default::default()
        })
        .await
        .expect("write the remaining admitted file");
        job.finalize_write(2).await.expect("complete the original list");
        job.set_files(original.clone())
            .expect_err("publication cannot reopen file-list admission");
        assert_eq!(job.files(), &original);
        assert_eq!(job.finished_size(), 9);
        assert_eq!(job.file_num(), 2);
        assert_eq!(std::fs::read(tmp.join("first.bin")).unwrap(), b"first");
        assert_eq!(std::fs::read(tmp.join("second.bin")).unwrap(), b"next");
        assert!(job.data_stream.is_none());
        assert!(job.incoming.is_none());
        assert_eq!(std::fs::read_dir(&tmp.path).unwrap().count(), 2);
    }

    #[tokio::test]
    async fn receive_file_list_replacement_cannot_expand_the_active_file() {
        let tmp = TestTempDir::new("rustdesk_receive_list_size");
        std::fs::create_dir_all(&tmp.path).expect("create receive directory");
        let mut entry = new_file_entry("incoming.bin");
        entry.size = 4;
        let original = vec![entry.clone()];
        let mut job = new_write_job_with_files(218, tmp.path.clone(), original.clone())
            .expect("admit the exact file size");
        job.write(FileTransferBlock {
            id: 218,
            file_num: 0,
            data: b"ab".to_vec().into(),
            ..Default::default()
        })
        .await
        .expect("stage a partial file");
        job.data_stream.as_mut().expect("retain the staged stream")
            .flush().await.expect("flush the staged prefix");

        entry.size = 6;
        let replacement_refused = job.set_files(vec![entry]).is_err();
        let excess_refused = job.write(FileTransferBlock {
            id: 218,
            file_num: 0,
            data: b"cdef".to_vec().into(),
            ..Default::default()
        })
        .await
        .is_err();
        assert!(
            replacement_refused && excess_refused,
            "replacement_refused={replacement_refused} excess_refused={excess_refused} finished={}",
            job.finished_size()
        );
        assert_eq!(job.files(), &original);
        assert_eq!(job.total_size(), 4);
        assert_eq!(job.finished_size(), 2);
        assert_eq!(job.transferred(), 2);
        assert_eq!(job.receive_file_offset, 2);
        assert_eq!(std::fs::read(part_of(&tmp.join("incoming.bin")).unwrap()).unwrap(), b"ab");
        assert!(!tmp.join("incoming.bin").exists());

        job.write(FileTransferBlock {
            id: 218,
            file_num: 0,
            data: b"cd".to_vec().into(),
            ..Default::default()
        })
        .await
        .expect("finish within the original authority");
        job.finalize_write(1).await.expect("publish the exact admitted bytes");
        assert_eq!(std::fs::read(tmp.join("incoming.bin")).unwrap(), b"abcd");
        assert!(job.data_stream.is_none());
        assert!(job.incoming.is_none());
        assert_eq!(std::fs::read_dir(&tmp.path).unwrap().count(), 1);
    }

    #[test]
    fn transfer_file_total_size_overflow_is_rejected_transactionally() {
        let mut job = new_validation_job(87);
        let mut first = new_file_entry("first.bin");
        first.size = u64::MAX;
        let mut second = new_file_entry("second.bin");
        second.size = 1;

        let error = job
            .set_files(vec![first, second])
            .expect_err("overflowing aggregate file sizes must fail");
        assert!(error.to_string().contains("total size overflow"));
        assert!(job.files().is_empty());
        assert_eq!(job.total_size(), 0);
    }

    fn file_confirmation_actions() -> [(&'static str, file_transfer_send_confirm_request::Union); 4] {
        use file_transfer_send_confirm_request::Union;
        [
            ("skip", Union::Skip(true)),
            ("overwrite", Union::Skip(false)),
            ("zero-offset", Union::OffsetBlk(0)),
            ("nonzero-offset", fixture_resume_action(1, vec![0; 32].into())),
        ]
    }

    async fn absent_file_confirmation_is_refused(
        job: &mut TransferJob,
        action: file_transfer_send_confirm_request::Union,
    ) -> bool {
        assert!(job.file_num() as usize >= job.files().len());
        assert!(job.data_stream.is_none());
        assert!(job.incoming.is_none());
        let before = (
            job.file_num(),
            job.file_confirmed(),
            job.file_is_waiting(),
            job.file_skipped(),
            job.finished_size(),
            job.transferred(),
            job.job_completed(),
        );
        let request = FileTransferSendConfirmRequest {
            id: job.id(),
            file_num: job.file_num(),
            union: Some(action),
            ..Default::default()
        };
        match job.confirm(&request).await {
            Ok(()) => false,
            Err(error) => {
                assert_err_contains(error, "out of range");
                assert_eq!(
                    (
                        job.file_num(),
                        job.file_confirmed(),
                        job.file_is_waiting(),
                        job.file_skipped(),
                        job.finished_size(),
                        job.transferred(),
                        job.job_completed(),
                    ),
                    before
                );
                assert!(job.data_stream.is_none());
                assert!(job.incoming.is_none());
                true
            }
        }
    }

    #[tokio::test]
    async fn confirmation_refuses_an_empty_file_list() {
        let tmp = TestTempDir::new("rustdesk_confirm_empty_list");
        std::fs::create_dir_all(&tmp.path).expect("create empty directory");
        let mut admitted = Vec::new();
        for role in ["send", "receive"] {
            for (name, action) in file_confirmation_actions() {
                let mut job = if role == "send" {
                    TransferJob::new_read(
                        185,
                        JobType::Generic,
                        String::new(),
                        tmp.path.clone(),
                        0,
                        false,
                        false,
                        true,
                    )
                    .expect("admit empty send list")
                } else {
                    new_write_job_with_files(185, tmp.path.clone(), Vec::new())
                        .expect("admit empty receive list")
                };
                assert!(job.files().is_empty());
                if !absent_file_confirmation_is_refused(&mut job, action).await {
                    admitted.push(format!("{}:{}", role, name));
                }
                assert_eq!(
                    std::fs::read_dir(&tmp.path)
                        .expect("inspect empty directory")
                        .count(),
                    0
                );
            }
        }
        assert!(
            admitted.is_empty(),
            "absent entries accepted confirmation: {:?}",
            admitted
        );
    }

    #[tokio::test]
    async fn confirmation_refuses_a_send_job_after_exact_eof() {
        let tmp = TestTempDir::new("rustdesk_confirm_send_eof");
        std::fs::create_dir_all(&tmp.path).expect("create source directory");
        let source = tmp.join("source.zip");
        std::fs::write(&source, b"sent").expect("create source");
        let mut admitted = Vec::new();
        for (name, action) in file_confirmation_actions() {
            let mut job = TransferJob::new_read(
                186,
                JobType::Generic,
                String::new(),
                source.clone(),
                0,
                false,
                false,
                true,
            )
            .expect("admit source");
            assert!(job
                .init_data_stream_for_cm()
                .await
                .expect("open exact source")
                .is_some());
            job.confirm(&FileTransferSendConfirmRequest {
                id: 186,
                file_num: 0,
                union: Some(file_transfer_send_confirm_request::Union::OffsetBlk(0)),
                ..Default::default()
            })
            .await
            .expect("confirm active source");
            let data = job.read().await.expect("read source").expect("source block");
            assert!(!data.compressed);
            assert_eq!(data.data.as_ref(), b"sent");
            assert!(job
                .read()
                .await
                .expect("read EOF")
                .expect("EOF block")
                .data
                .is_empty());
            assert_eq!(job.file_num(), 1);
            assert_eq!(job.finished_size(), 4);
            assert_eq!(job.transferred(), 4);
            assert!(job.read().await.expect("read completed list").is_none());
            assert!(job.job_completed());
            if absent_file_confirmation_is_refused(&mut job, action).await {
                assert!(job
                    .read()
                    .await
                    .expect("completed list remains complete")
                    .is_none());
                assert!(job.job_completed());
            } else {
                admitted.push(name);
            }
            assert_eq!(std::fs::read(&source).expect("read unchanged source"), b"sent");
        }
        assert!(
            admitted.is_empty(),
            "completed send accepted confirmation: {:?}",
            admitted
        );
    }

    #[tokio::test]
    async fn confirmation_refuses_a_receive_job_after_publication() {
        let tmp = TestTempDir::new("rustdesk_confirm_receive_done");
        std::fs::create_dir_all(&tmp.path).expect("create receive directory");
        let mut admitted = Vec::new();
        for (name, action) in file_confirmation_actions() {
            let directory = tmp.join(name);
            std::fs::create_dir(&directory).expect("create exact fixture directory");
            let mut job = new_write_job(187, directory.clone(), "received.zip")
                .expect("admit receive job");
            job.files[0].size = 9;
            job.write(FileTransferBlock {
                id: 187,
                file_num: 0,
                data: b"published".to_vec().into(),
                ..Default::default()
            })
            .await
            .expect("write real staged file");
            job.finalize_write(1).await.expect("publish complete file");
            assert_eq!(job.file_num(), 1);
            assert_eq!(job.finished_size(), 9);
            assert_eq!(job.transferred(), 9);
            if absent_file_confirmation_is_refused(&mut job, action).await {
                job.finalize_write(1)
                    .await
                    .expect("terminal state remains complete");
            } else {
                admitted.push(name);
            }
            assert_eq!(
                std::fs::read(directory.join("received.zip")).expect("read published file"),
                b"published"
            );
            assert_eq!(
                std::fs::read_dir(directory)
                    .expect("inspect retired sidecars")
                    .count(),
                1
            );
        }
        assert!(
            admitted.is_empty(),
            "published receive accepted confirmation: {:?}",
            admitted
        );
    }

    #[tokio::test]
    async fn confirmation_preserves_active_empty_files_and_skip_actions() {
        let tmp = TestTempDir::new("rustdesk_confirm_active_file");
        std::fs::create_dir_all(&tmp.path).expect("create source directory");
        for payload in [b"".as_slice(), b"data".as_slice()] {
            for (name, action) in file_confirmation_actions() {
                if name == "nonzero-offset" {
                    continue;
                }
                let source = tmp.join(&format!("{}-{}.zip", payload.len(), name));
                std::fs::write(&source, payload).expect("create exact source");
                let mut job = TransferJob::new_read(
                    188,
                    JobType::Generic,
                    String::new(),
                    source.clone(),
                    0,
                    false,
                    false,
                    true,
                )
                .expect("admit present file");
                assert_eq!(job.files().len(), 1);
                assert!(job
                    .init_data_stream_for_cm()
                    .await
                    .expect("open present source")
                    .is_some());
                job.confirm(&FileTransferSendConfirmRequest {
                    id: 188,
                    file_num: 0,
                    union: Some(action),
                    ..Default::default()
                })
                .await
                .expect("confirm present file");
                if name == "skip" {
                    assert_eq!(job.finished_size(), 0);
                    assert_eq!(job.transferred(), 0);
                    assert!(job.file_skipped());
                } else {
                    let mut bytes = Vec::new();
                    let mut eof = false;
                    for _ in 0..2 {
                        let block = job
                            .read()
                            .await
                            .expect("read confirmed source")
                            .expect("data or EOF");
                        assert!(!block.compressed);
                        if block.data.is_empty() {
                            eof = true;
                            break;
                        }
                        bytes.extend_from_slice(&block.data);
                    }
                    assert!(eof, "small source must reach EOF within two reads");
                    assert_eq!(bytes, payload);
                    assert_eq!(job.finished_size(), payload.len() as u64);
                    assert_eq!(job.transferred(), payload.len() as u64);
                }
                assert_eq!(job.file_num(), 1);
                assert!(job.read().await.expect("read completed job").is_none());
                assert!(job.job_completed());
                assert!(job.data_stream.is_none());
                assert_eq!(std::fs::read(source).expect("read unchanged source"), payload);
            }
        }
    }

    fn assert_err_contains(err: anyhow::Error, expected: &str) {
        assert!(
            err.to_string().contains(expected),
            "expected error containing '{}', got: {}",
            expected,
            err
        );
    }

    #[test]
    fn path_traversal_e2e_write_rejects_relative_escape() {
        let tmp_root = TestTempDir::new("rustdesk_e2e_relative");
        let downloads = tmp_root.join("downloads");
        std::fs::create_dir_all(&downloads).expect("create downloads dir");

        let err = new_write_job(1, downloads, "../traversal_proof.txt")
            .expect_err("relative path traversal must be rejected");
        assert_err_contains(err, "outside of the folder");
        assert!(!tmp_root.join("traversal_proof.txt").exists());
    }

    /// `receive_writes_nothing_where_the_drive_in_a_name_leads` has the names of Windows.
    #[cfg(not(windows))]
    #[test]
    fn path_traversal_e2e_write_rejects_absolute_path() {
        let tmp_root = TestTempDir::new("rustdesk_e2e_absolute");
        let downloads = tmp_root.join("downloads");
        let absolute_target = tmp_root.join("fake_ssh").join("authorized_keys");
        std::fs::create_dir_all(&downloads).expect("create downloads dir");

        let err = new_write_job(2, downloads, &absolute_target.to_string_lossy())
            .expect_err("absolute path must be rejected");
        assert_err_contains(err, "outside of the folder");
        assert!(!absolute_target.exists());
    }

    #[test]
    fn set_files_allows_single_empty_name_for_single_file_transfer() {
        let mut job = new_validation_job(101);
        assert!(job.set_files(vec![new_file_entry("")]).is_ok());
    }

    #[test]
    fn set_files_rejects_empty_name_in_multi_file_transfer() {
        let mut job = new_validation_job(102);
        let err = job
            .set_files(vec![new_file_entry(""), new_file_entry("ok.txt")])
            .expect_err("empty name in multi-file transfer must be rejected");
        assert_err_contains(err, "empty file name");
    }

    #[test]
    fn set_files_rejects_null_byte_name() {
        let mut job = new_validation_job(103);
        let err = job
            .set_files(vec![new_file_entry("bad\0name.txt")])
            .expect_err("null byte in file name must be rejected");
        assert_err_contains(err, "outside of the folder");
    }

    #[test]
    fn set_files_rejects_mixed_entries_when_one_is_traversal() {
        let mut job = new_validation_job(104);
        let err = job
            .set_files(vec![
                new_file_entry("safe/file.txt"),
                new_file_entry("../../escape.txt"),
            ])
            .expect_err("any traversal entry must reject the full file list");
        assert_err_contains(err, "outside of the folder");
    }

    #[cfg(not(windows))]
    #[test]
    fn set_files_allows_backslash_prefixed_name_on_unix() {
        let mut job = new_validation_job(105);
        assert!(job
            .set_files(vec![new_file_entry("\\\\server\\share\\payload.txt")])
            .is_ok());
    }

    #[test]
    fn remove_file_rejects_empty_path() {
        let err = remove_file("").expect_err("empty file path must be rejected");
        assert_err_contains(err, "cannot be empty");
    }

    #[test]
    fn remove_file_rejects_null_byte_path() {
        let err = remove_file("bad\0path").expect_err("null byte path must be rejected");
        assert_err_contains(err, "null bytes");
    }

    #[test]
    fn the_list_of_drives_is_no_folder() {
        for path in ["/", "/Set81", "/file.txt", "/C:/x"] {
            assert!(is_below_drive_list(path), "{path}");
        }
        for path in ["C:\\", "C:/Users", "\\\\server\\share", "//server/share", "\\Temp", "name", ""] {
            assert!(!is_below_drive_list(path), "{path}");
        }
    }

    /// A viewer that does not know it sends there, with the names that it joins to "/".
    #[cfg(windows)]
    #[tokio::test]
    async fn nothing_is_made_below_the_list_of_drives() {
        for path in ["/", "/Set81", "/file.txt"] {
            let mut job = TransferJob::new_write(1, JobType::Generic, String::new(), PathBuf::from(path), 0, false, false, true);
            let refused = job.take_list(vec![new_file_entry("a")], None).await.expect_err("a list was taken");
            assert_eq!(refused.to_string(), "open a drive first", "{path}");
            assert_eq!(create_dir(path).expect_err("a folder was made").to_string(), "open a drive first", "{path}");
        }
    }

    #[test]
    fn create_dir_rejects_empty_path() {
        let err = create_dir("").expect_err("empty directory path must be rejected");
        assert_err_contains(err, "cannot be empty");
    }

    #[test]
    fn create_dir_rejects_null_byte_path() {
        let err = create_dir("bad\0path").expect_err("null byte path must be rejected");
        assert_err_contains(err, "null bytes");
    }

    #[test]
    fn create_dir_creates_a_legitimate_nested_tree_idempotently() {
        let tmp_root = TestTempDir::new("rustdesk_create_dir_nested");
        let nested = tmp_root.join("one/two/three");
        let nested_string = get_string(&nested);

        create_dir(&nested_string).expect("create the complete legitimate directory tree");
        create_dir(&nested_string).expect("reopening an existing legitimate tree is idempotent");

        assert!(nested.is_dir(), "the exact nested directory must exist");
    }

    #[test]
    fn rename_file_rejects_invalid_new_name() {
        let tmp_root = TestTempDir::new("rustdesk_rename_invalid");
        let src = tmp_root.join("source.txt");
        std::fs::create_dir_all(&tmp_root.path).expect("create temp dir");
        std::fs::write(&src, b"content").expect("create source file");

        let src_str = src.to_string_lossy().to_string();

        let err_empty =
            rename_file(&src_str, "").expect_err("empty new file name must be rejected");
        assert_err_contains(err_empty, "cannot be empty");

        let err_traversal = rename_file(&src_str, "../escape.txt")
            .expect_err("traversal new file name must be rejected");
        assert_err_contains(err_traversal, "path traversal");

        let err_null = rename_file(&src_str, "bad\0name.txt")
            .expect_err("null byte in new file name must be rejected");
        assert_err_contains(err_null, "null bytes");

        let err_current =
            rename_file(&src_str, ".").expect_err("current-directory name must be rejected");
        assert_err_contains(err_current, "one normal path component");

        let err_nested = rename_file(&src_str, "nested/name.txt")
            .expect_err("a nested rename target must be rejected");
        assert_err_contains(err_nested, "one path component");

        #[cfg(windows)]
        {
            let err_nested = rename_file(&src_str, "nested\\name.txt")
                .expect_err("a Windows nested rename target must be rejected");
            assert_err_contains(err_nested, "one path component");
        }

        #[cfg(windows)]
        {
            let err_abs = rename_file(&src_str, "C:\\Windows\\Temp\\payload.txt")
                .expect_err("absolute new file name must be rejected");
            assert_err_contains(err_abs, "absolute path");
        }
        #[cfg(not(windows))]
        {
            let err_abs = rename_file(&src_str, "/tmp/payload.txt")
                .expect_err("absolute new file name must be rejected");
            assert_err_contains(err_abs, "absolute path");
        }
    }

    #[test]
    fn rename_file_accepts_valid_new_name() {
        let tmp_root = TestTempDir::new("rustdesk_rename_ok");
        let src = tmp_root.join("rename_src.txt");
        let dst = tmp_root.join("renamed.txt");
        std::fs::create_dir_all(&tmp_root.path).expect("create temp dir");
        std::fs::write(&src, b"content").expect("create source file");

        let src_str = src.to_string_lossy().to_string();
        rename_file(&src_str, "renamed.txt").expect("rename should succeed");
        rename_file(&get_string(&dst), "renamed.txt")
            .expect("an exact same-name rename is an admitted no-op");

        assert!(!src.exists());
        assert!(dst.exists());
        assert_eq!(std::fs::read(&dst).expect("read renamed file"), b"content");
    }

    #[cfg(unix)]
    #[test]
    fn rename_file_moves_a_source_symlink_without_touching_its_target() {
        use std::os::unix::fs::symlink;

        let tmp_root = TestTempDir::new("rustdesk_rename_symlink_leaf");
        let source = tmp_root.join("source.txt");
        let target = tmp_root.join("target.txt");
        let outside = tmp_root.join("outside.txt");
        std::fs::create_dir_all(&tmp_root.path).expect("create rename directory");
        std::fs::write(&outside, b"DO-NOT-TOUCH").expect("create outside target");
        symlink(&outside, &source).expect("create source symlink");

        rename_file(&get_string(&source), "target.txt")
            .expect("rename must move the source link leaf to a vacant name");

        assert!(std::fs::symlink_metadata(&source).is_err());
        assert!(std::fs::symlink_metadata(&target).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_link(&target).unwrap(), outside);
        assert_eq!(
            std::fs::read(&outside).expect("read outside target"),
            b"DO-NOT-TOUCH"
        );
    }

    #[cfg(unix)]
    #[test]
    fn rename_admitted_entry_refuses_a_replaced_source_name() {
        use std::os::unix::fs::symlink;
        use std::os::unix::io::AsRawFd;

        let tmp_root = TestTempDir::new("rustdesk_rename_replaced_source");
        let source = tmp_root.join("source.txt");
        let displaced = tmp_root.join("displaced.txt");
        let target = tmp_root.join("renamed.txt");
        let outside = tmp_root.join("outside.txt");
        std::fs::create_dir_all(&tmp_root.path).expect("create rename directory");
        std::fs::write(&source, b"admitted").expect("create admitted source");
        let parent = open_folder(&tmp_root.path, Path::new(""), false)
            .expect("acquire retained rename parent");
        let source_name = cstring_file_name(&source).expect("encode source name");
        let target_name = cstring_file_name(&target).expect("encode target name");
        let admitted = unix_fstatat_no_follow(parent.as_raw_fd(), &source_name)
            .expect("admit source identity");
        std::fs::rename(&source, &displaced).expect("displace admitted source");
        std::fs::write(&source, b"replacement").expect("install replacement source");

        let require_refusal = |expected_kind| {
            for destination in [&source_name, &target_name] {
                let error = unix_rename_admitted_entry(
                    &parent, &source_name, destination, &admitted,
                )
                .expect_err("an unowned source must be refused even for a same-name no-op");
                assert_eq!(error.kind(), expected_kind);
            }
        };
        require_refusal(std::io::ErrorKind::PermissionDenied);

        assert_eq!(
            std::fs::read(&source).expect("read replacement source"),
            b"replacement"
        );
        assert_eq!(
            std::fs::read(&displaced).expect("read displaced admitted source"),
            b"admitted"
        );
        assert!(!target.exists());

        std::fs::remove_file(&source).expect("remove replacement source");
        require_refusal(std::io::ErrorKind::NotFound);
        std::fs::write(&outside, b"DO-NOT-TOUCH").expect("create external sentinel");
        symlink(&outside, &source).expect("install replacement source symlink");
        require_refusal(std::io::ErrorKind::PermissionDenied);
        assert!(std::fs::symlink_metadata(&source)
            .expect("inspect retained replacement link")
            .file_type()
            .is_symlink());
        assert_eq!(std::fs::read(&outside).expect("read external sentinel"), b"DO-NOT-TOUCH");
        assert_eq!(std::fs::read(&displaced).expect("read admitted source"), b"admitted");
        assert!(!target.exists());
    }

    #[cfg(unix)]
    #[test]
    fn rename_admitted_entry_stays_with_its_retained_parent_after_path_swap() {
        use std::os::unix::fs::symlink;
        use std::os::unix::io::AsRawFd;

        let tmp_root = TestTempDir::new("rustdesk_rename_retained_parent");
        let work = tmp_root.join("work");
        let displaced = tmp_root.join("displaced");
        let outside = tmp_root.join("outside");
        let source = work.join("source.txt");
        std::fs::create_dir_all(&work).expect("create admitted parent");
        std::fs::create_dir_all(&outside).expect("create outside parent");
        std::fs::write(&source, b"admitted").expect("create admitted source");
        std::fs::write(outside.join("source.txt"), b"OUTSIDE-SOURCE")
            .expect("create outside source");
        std::fs::write(outside.join("renamed.txt"), b"OUTSIDE-TARGET")
            .expect("create outside target");
        let parent = open_folder(&work, Path::new(""), false).expect("acquire exact parent");
        let source_name = cstring_from_os_str(std::ffi::OsStr::new("source.txt"), "test source")
            .expect("encode source name");
        let target_name = cstring_from_os_str(std::ffi::OsStr::new("renamed.txt"), "test target")
            .expect("encode target name");
        let admitted = unix_fstatat_no_follow(parent.as_raw_fd(), &source_name)
            .expect("admit source identity");
        std::fs::rename(&work, &displaced).expect("displace admitted parent path");
        symlink(&outside, &work).expect("install replacement parent symlink");

        unix_rename_admitted_entry(&parent, &source_name, &target_name, &admitted)
            .expect("rename must stay inside the retained parent object");

        assert_eq!(
            std::fs::read(displaced.join("renamed.txt")).expect("read retained-parent result"),
            b"admitted"
        );
        assert_eq!(
            std::fs::read(outside.join("source.txt")).expect("read outside source"),
            b"OUTSIDE-SOURCE"
        );
        assert_eq!(
            std::fs::read(outside.join("renamed.txt")).expect("read outside target"),
            b"OUTSIDE-TARGET"
        );
    }

    #[cfg(windows)]
    #[test]
    fn rename_open_handle_moves_only_the_admitted_source_after_name_swap() {
        let tmp_root = TestTempDir::new("rustdesk_rename_exact_windows_handle");
        let source = tmp_root.join("source.txt");
        let displaced = tmp_root.join("displaced.txt");
        let renamed = tmp_root.join("renamed.txt");
        std::fs::create_dir_all(&tmp_root.path).expect("create rename directory");
        std::fs::write(&source, b"admitted").expect("create admitted source");
        let (parent, source_handle) = nt_nofollow::acquire_rename_source_for_test(&source)
            .expect("acquire exact source handle");
        std::fs::rename(&source, &displaced).expect("displace admitted source");
        std::fs::write(&source, b"replacement").expect("install replacement source");

        nt_nofollow::rename_acquired_source_for_test(&parent, &source_handle, "renamed.txt")
            .expect("rename only the exact admitted source handle");

        assert_eq!(
            std::fs::read(&source).expect("read replacement source"),
            b"replacement"
        );
        assert!(
            !displaced.exists(),
            "the admitted object must move by handle"
        );
        assert_eq!(
            std::fs::read(&renamed).expect("read renamed admitted source"),
            b"admitted"
        );
    }
}
