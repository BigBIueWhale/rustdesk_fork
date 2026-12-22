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
use crate::{compress::compress, config::Config};

mod file_block;
#[cfg(test)]
pub(crate) use file_block::tests::{
    exact_allocation_failure_state, fail_next_exact_allocation, with_allocations_refused,
};
mod atomic_write;
pub use atomic_write::write_user_file_atomically;
mod confirmation;
pub use confirmation::{Completion as FileConfirmationCompletion, FileConfirmations};
#[cfg(target_os = "linux")]
mod receive_namespace;
use file_block::SIZE as FILE_TRANSFER_BLOCK_SIZE;

/// Receive staging stands beside the files it is for, under names that begin like this. No path that
/// a peer or a user selects may use such a name, and no listing shows one: whoever could name a
/// file in there could exchange the unfinished file of another transfer.
const RESERVED_NAME_PREFIX: &str = ".rustdesk-receive-";

static NEXT_JOB_ID: AtomicI32 = AtomicI32::new(1);

pub const DEFAULT_FILE_TRANSFER_MAX_FILES: usize = 10_000;
pub const MAX_FILE_ENUM_DIRS: usize = DEFAULT_FILE_TRANSFER_MAX_FILES;
pub const MAX_FILE_ENUM_DEPTH: usize = 64;
pub const MAX_FILE_ENUM_SERIALIZED_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_ACTIVE_FILE_TRANSFER_READ_JOBS_PER_CONN: usize = 32;
pub const MAX_ACTIVE_FILE_TRANSFER_WRITE_JOBS_PER_CONN: usize = 32;
const FILE_ENUMERATION_BUDGET_EXCEEDED: &str = "file enumeration budget exceeded";
const EMPTY_DIRECTORY_REMOVAL_BUDGET_EXCEEDED: &str = "empty-directory removal budget exceeded";

#[derive(Default)]
struct EmptyDirectoryRemovalState {
    entries: usize,
    directories: usize,
}

impl EmptyDirectoryRemovalState {
    fn enter_directory(&mut self, depth: usize) -> std::io::Result<()> {
        if depth > MAX_FILE_ENUM_DEPTH {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "{EMPTY_DIRECTORY_REMOVAL_BUDGET_EXCEEDED}: depth {depth} exceeds limit {MAX_FILE_ENUM_DEPTH}"
                ),
            ));
        }
        if self.directories >= MAX_FILE_ENUM_DIRS {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "{EMPTY_DIRECTORY_REMOVAL_BUDGET_EXCEEDED}: directory count exceeds limit {MAX_FILE_ENUM_DIRS}"
                ),
            ));
        }
        self.directories += 1;
        Ok(())
    }

    fn record_entry(&mut self) -> std::io::Result<()> {
        if self.entries >= DEFAULT_FILE_TRANSFER_MAX_FILES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "{EMPTY_DIRECTORY_REMOVAL_BUDGET_EXCEEDED}: entry count exceeds limit {DEFAULT_FILE_TRANSFER_MAX_FILES}"
                ),
            ));
        }
        self.entries += 1;
        Ok(())
    }
}

fn checked_file_total_size(files: &[FileEntry]) -> ResultType<u64> {
    files.iter().try_fold(0u64, |total, file| {
        total
            .checked_add(file.size)
            .ok_or_else(|| anyhow!("file-transfer total size overflow"))
    })
}

#[derive(Clone, Copy, Debug)]
pub struct FileEnumerationBudget {
    pub max_entries: usize,
    pub max_dirs: usize,
    pub max_depth: usize,
    pub max_serialized_bytes: usize,
}

impl FileEnumerationBudget {
    pub fn for_max_entries(max_entries: usize) -> Self {
        let max_entries = max_entries.max(1);
        Self {
            max_entries,
            max_dirs: MAX_FILE_ENUM_DIRS.min(max_entries).max(1),
            max_depth: MAX_FILE_ENUM_DEPTH,
            max_serialized_bytes: MAX_FILE_ENUM_SERIALIZED_BYTES,
        }
    }
}

#[derive(Default)]
struct FileEnumerationUsage {
    entries: usize,
    dirs: usize,
    approx_serialized_bytes: usize,
}

struct JsonStringByteCount(usize);

impl std::io::Write for JsonStringByteCount {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 = self.0.checked_add(bytes.len()).ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "file enumeration JSON byte counter overflow",
            )
        })?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl FileEnumerationUsage {
    fn enter_dir(&mut self, depth: usize, budget: FileEnumerationBudget) -> ResultType<()> {
        if depth > budget.max_depth {
            bail!(
                "{}: depth {} exceeds limit {}",
                FILE_ENUMERATION_BUDGET_EXCEEDED,
                depth,
                budget.max_depth
            );
        }
        if self.dirs >= budget.max_dirs {
            bail!(
                "{}: directories exceed limit {}",
                FILE_ENUMERATION_BUDGET_EXCEEDED,
                budget.max_dirs
            );
        }
        self.dirs += 1;
        Ok(())
    }

    fn push_entry(&mut self, name: &str, budget: FileEnumerationBudget) -> ResultType<()> {
        if self.entries >= budget.max_entries {
            bail!(
                "{}: entries exceed limit {}",
                FILE_ENUMERATION_BUDGET_EXCEEDED,
                budget.max_entries
            );
        }
        self.add_serialized_string(name, budget)?;
        self.entries += 1;
        Ok(())
    }

    fn add_serialized_string(&mut self, value: &str, budget: FileEnumerationBudget) -> ResultType<()> {
        // The existing metadata allowance includes the two JSON string quotes.
        let mut value_bytes = JsonStringByteCount(128 - 2);
        serde_json::to_writer(&mut value_bytes, value)?;
        let next_bytes = self
            .approx_serialized_bytes
            .checked_add(value_bytes.0)
            .ok_or_else(|| anyhow!("file enumeration budget byte counter overflow"))?;
        if next_bytes > budget.max_serialized_bytes {
            bail!(
                "{}: approx serialized bytes {} exceed limit {}",
                FILE_ENUMERATION_BUDGET_EXCEEDED,
                next_bytes,
                budget.max_serialized_bytes
            );
        }
        self.approx_serialized_bytes = next_bytes;
        Ok(())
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

pub fn read_dir(path: &Path, include_hidden: bool) -> ResultType<FileDirectory> {
    read_dir_with_budget(
        path,
        include_hidden,
        FileEnumerationBudget::for_max_entries(DEFAULT_FILE_TRANSFER_MAX_FILES),
    )
}

pub fn read_dir_with_budget(
    path: &Path,
    include_hidden: bool,
    budget: FileEnumerationBudget,
) -> ResultType<FileDirectory> {
    refuse_reserved_names(path)?;
    let mut usage = FileEnumerationUsage::default();
    let directory_path = path
        .to_str()
        .ok_or_else(|| anyhow!("directory path is not valid UTF-8"))?;
    usage.add_serialized_string(directory_path, budget)?;
    let entries =
        read_dir_entries_with_usage(path, Path::new(""), include_hidden, budget, &mut usage, 0)?;
    Ok(FileDirectory {
        path: directory_path.to_owned(),
        entries,
        ..Default::default()
    })
}

fn read_dir_entries_with_usage(
    path: &Path,
    prefix: &Path,
    include_hidden: bool,
    budget: FileEnumerationBudget,
    usage: &mut FileEnumerationUsage,
    depth: usize,
) -> ResultType<Vec<FileEntry>> {
    usage.enter_dir(depth, budget)?;
    path.to_str()
        .ok_or_else(|| anyhow!("directory path is not valid UTF-8"))?;
    #[cfg(windows)]
    if "/" == &get_string(path) {
        let mut entries = Vec::new();
        let drives = unsafe { winapi::um::fileapi::GetLogicalDrives() };
        for i in 0..32 {
            if drives & (1 << i) != 0 {
                let name = format!(
                    "{}:",
                    std::char::from_u32('A' as u32 + i as u32).unwrap_or('A')
                );
                usage.push_entry(&name, budget)?;
                entries.push(FileEntry {
                    name,
                    entry_type: FileType::DirDrive.into(),
                    ..Default::default()
                });
            }
        }
        return Ok(entries);
    }
    read_directory_listing(DirectoryEntries::open(path)?, prefix, include_hidden, budget, usage)
        .map(|listing| listing.entries)
}

struct DirectoryContext {
    original_path: PathBuf,
    #[cfg(target_os = "linux")]
    parent: std::fs::File,
}

impl DirectoryContext {
    fn open(path: &Path) -> std::io::Result<Self> {
        #[cfg(target_os = "linux")]
        let parent = {
            use std::os::unix::fs::OpenOptionsExt;

            std::fs::OpenOptions::new().read(true)
                .custom_flags(crate::libc::O_DIRECTORY | crate::libc::O_CLOEXEC
                    | crate::libc::O_NONBLOCK | crate::libc::O_NOCTTY)
                .open(path)?
        };
        Ok(Self {
            original_path: path.to_owned(),
            #[cfg(target_os = "linux")]
            parent,
        })
    }

    #[cfg(target_os = "linux")]
    fn descriptor_path(&self) -> PathBuf {
        use std::os::unix::io::AsRawFd;

        // The owned parent keeps this descriptor prefix valid through every entry lookup.
        PathBuf::from(format!("/proc/thread-self/fd/{}", self.parent.as_raw_fd()))
    }

    fn read_dir(&self) -> std::io::Result<std::fs::ReadDir> {
        #[cfg(target_os = "linux")]
        { self.descriptor_path().read_dir() }
        #[cfg(not(target_os = "linux"))]
        { self.original_path.read_dir() }
    }

    fn entry_path(&self, name: &std::ffi::OsStr) -> PathBuf {
        #[cfg(target_os = "linux")]
        { self.descriptor_path().join(name) }
        #[cfg(not(target_os = "linux"))]
        { self.original_path.join(name) }
    }

    #[cfg(target_os = "linux")]
    fn open_child_directory(&self, name: &str) -> ResultType<Self> {
        use std::os::unix::fs::OpenOptionsExt;

        validate_single_file_name(name)?;
        let parent = std::fs::OpenOptions::new().read(true)
            .custom_flags(crate::libc::O_DIRECTORY | crate::libc::O_NOFOLLOW
                | crate::libc::O_CLOEXEC | crate::libc::O_NONBLOCK | crate::libc::O_NOCTTY)
            .open(self.entry_path(std::ffi::OsStr::new(name)))?;
        Ok(Self { original_path: self.original_path.join(name), parent })
    }

    #[cfg(target_os = "linux")]
    fn list(self, prefix: &Path, include_hidden: bool, budget: FileEnumerationBudget,
        usage: &mut FileEnumerationUsage, depth: usize) -> ResultType<DirectoryListing> {
        usage.enter_dir(depth, budget)?;
        self.original_path.to_str()
            .ok_or_else(|| anyhow!("directory path is not valid UTF-8"))?;
        let entries = self.read_dir()?;
        read_directory_listing(DirectoryEntries { entries, context: self },
            prefix, include_hidden, budget, usage)
    }
}

struct DirectoryListing {
    entries: Vec<FileEntry>,
    context: DirectoryContext,
}

struct DirectoryEntries<I> {
    entries: I,
    context: DirectoryContext,
}

impl DirectoryEntries<std::fs::ReadDir> {
    fn open(path: &Path) -> std::io::Result<Self> {
        let context = DirectoryContext::open(path)?;
        let entries = context.read_dir()?;
        Ok(Self { entries, context })
    }
}

#[cfg(test)]
impl<I> DirectoryEntries<I> {
    fn map_entries<J>(self, map: impl FnOnce(I) -> J) -> DirectoryEntries<J> {
        DirectoryEntries { entries: map(self.entries), context: self.context }
    }
}

fn read_link_target_type(path: &Path) -> std::io::Result<FileType> {
    match std::fs::metadata(path) {
        Ok(metadata) => Ok(if metadata.is_dir() {
            FileType::DirLink
        } else {
            FileType::FileLink
        }),
        Err(error) => {
            let unresolved = error.kind() == std::io::ErrorKind::NotFound;
            #[cfg(unix)]
            let unresolved = unresolved
                || matches!(
                    error.raw_os_error(),
                    Some(crate::libc::ENOTDIR) | Some(crate::libc::ELOOP)
                );
            #[cfg(windows)]
            let unresolved = unresolved
                || error.raw_os_error()
                    == Some(winapi::shared::winerror::ERROR_CANT_RESOLVE_FILENAME as i32);
            if unresolved {
                Ok(FileType::FileLink)
            } else {
                Err(error)
            }
        }
    }
}

fn read_directory_listing(
    directory: DirectoryEntries<impl IntoIterator<Item = std::io::Result<std::fs::DirEntry>>>,
    prefix: &Path,
    include_hidden: bool,
    budget: FileEnumerationBudget,
    usage: &mut FileEnumerationUsage,
) -> ResultType<DirectoryListing> {
    let DirectoryEntries { entries: directory, context } = directory;
    let mut entries = Vec::new();
    for entry in directory {
        let entry = entry?;
        let file_name = entry.file_name();
        let p = context.entry_path(&file_name);
        let name = file_name
            .to_str()
            .ok_or_else(|| anyhow!("file name is not valid UTF-8"))?;
        let relative_name = prefix.join(name);
        // The budget bounds scan work even when this entry is excluded from the result. Recursive
        // callers charge the complete relative name before it can enter the returned file list.
        usage.push_entry(
            relative_name
                .to_str()
                .ok_or_else(|| anyhow!("relative file path is not valid UTF-8"))?,
            budget,
        )?;
        if is_reserved_name(&file_name) {
            continue;
        }
        let mut is_hidden = false;
        // Linux/Android DirEntry retains its parent for this no-follow lookup.
        #[cfg(unix)]
        let metadata = entry.metadata();
        // Windows DirEntry metadata is cached; retain its fresh pathname lookup.
        #[cfg(not(unix))]
        let metadata = std::fs::symlink_metadata(&p);
        let meta = match metadata {
            Ok(meta) => meta,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        // docs.microsoft.com/en-us/windows/win32/fileio/file-attribute-constants
        #[cfg(windows)]
        if meta.file_attributes() & 0x2 != 0 {
            is_hidden = true;
        }
        #[cfg(not(windows))]
        if name.find('.').unwrap_or(usize::MAX) == 0 {
            is_hidden = true;
        }
        if is_hidden && !include_hidden {
            continue;
        }
        let (entry_type, size) = {
            let is_link = is_symlink_or_reparse_point(&meta);
            if is_link {
                (read_link_target_type(&p)?.into(), 0)
            } else if meta.is_dir() {
                (FileType::Dir.into(), 0)
            } else if meta.is_file() {
                (FileType::File.into(), meta.len())
            } else {
                bail!("unsupported file type: {}", context.original_path.join(&file_name).display());
            }
        };
        let modified_time = meta.modified()?.duration_since(UNIX_EPOCH)?.as_secs();
        entries.push(FileEntry {
            name: name.to_owned(),
            entry_type,
            is_hidden,
            size,
            modified_time,
            ..Default::default()
        });
    }
    Ok(DirectoryListing { entries, context })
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

fn read_dir_recursive_with_budget(
    path: &Path,
    prefix: &Path,
    include_hidden: bool,
    budget: FileEnumerationBudget,
    usage: &mut FileEnumerationUsage,
    depth: usize,
) -> ResultType<Vec<FileEntry>> {
    let mut files = Vec::new();
    let meta = std::fs::metadata(path)?;
    if meta.is_dir() {
        #[cfg(target_os = "linux")]
        {
            let listing = DirectoryContext::open(path)?.list(
                prefix, include_hidden, budget, usage, depth)?;
            return recursive_files_from_listing(listing, prefix, include_hidden, budget, usage, depth);
        }
        #[cfg(not(target_os = "linux"))]
        {
        let entries =
            read_dir_entries_with_usage(path, prefix, include_hidden, budget, usage, depth)?;
        for mut entry in entries {
            match entry.entry_type.enum_value() {
                Ok(FileType::File) => {
                    entry.name = get_string(&prefix.join(&entry.name));
                    files.push(entry);
                }
                Ok(FileType::Dir) => {
                    let child_depth = depth
                        .checked_add(1)
                        .ok_or_else(|| anyhow!("file enumeration depth counter overflow"))?;
                    files.extend(read_dir_recursive_with_budget(
                        &path.join(&entry.name),
                        &prefix.join(&entry.name),
                        include_hidden,
                        budget,
                        usage,
                        child_depth,
                    )?);
                }
                _ => {}
            }
        }
        Ok(files)
        }
    } else if meta.is_file() {
        usage.push_entry(&get_file_name(path), budget)?;
        let modified_time = meta.modified()?.duration_since(UNIX_EPOCH)?.as_secs();
        files.push(FileEntry {
            entry_type: FileType::File.into(),
            size: meta.len(),
            modified_time,
            ..Default::default()
        });
        Ok(files)
    } else {
        bail!("unsupported file type");
    }
}

#[cfg(target_os = "linux")]
fn recursive_files_from_listing(
    listing: DirectoryListing, prefix: &Path, include_hidden: bool,
    budget: FileEnumerationBudget, usage: &mut FileEnumerationUsage, depth: usize,
) -> ResultType<Vec<FileEntry>> {
    let DirectoryListing { entries, context } = listing;
    let mut files = Vec::new();
    for mut entry in entries {
        match entry.entry_type.enum_value() {
            Ok(FileType::File) => {
                entry.name = get_string(&prefix.join(&entry.name));
                files.push(entry);
            }
            Ok(FileType::Dir) => {
                let child_depth = depth.checked_add(1)
                    .ok_or_else(|| anyhow!("file enumeration depth counter overflow"))?;
                let child = match context.open_child_directory(&entry.name) {
                    Ok(child) => child,
                    Err(error) if error.downcast_ref::<std::io::Error>()
                        .map_or(false, |error| error.kind() == std::io::ErrorKind::NotFound) => continue,
                    Err(error) => return Err(error),
                };
                let child_prefix = prefix.join(&entry.name);
                let listing = child.list(&child_prefix, include_hidden, budget, usage, child_depth)?;
                files.extend(recursive_files_from_listing(
                    listing, &child_prefix,
                    include_hidden, budget, usage, child_depth)?);
            }
            _ => {}
        }
    }
    Ok(files)
}

pub fn get_recursive_files(path: &str, include_hidden: bool) -> ResultType<Vec<FileEntry>> {
    get_recursive_files_with_budget(
        path,
        include_hidden,
        FileEnumerationBudget::for_max_entries(DEFAULT_FILE_TRANSFER_MAX_FILES),
    )
}

pub fn get_recursive_files_with_budget(
    path: &str,
    include_hidden: bool,
    budget: FileEnumerationBudget,
) -> ResultType<Vec<FileEntry>> {
    refuse_reserved_names(&get_path(path))?;
    let mut usage = FileEnumerationUsage::default();
    read_dir_recursive_with_budget(
        &get_path(path),
        &get_path(""),
        include_hidden,
        budget,
        &mut usage,
        0,
    )
}

fn read_empty_dirs_recursive_with_budget(
    path: &Path,
    prefix: &Path,
    include_hidden: bool,
    budget: FileEnumerationBudget,
    usage: &mut FileEnumerationUsage,
    depth: usize,
) -> ResultType<Vec<FileDirectory>> {
    let meta = std::fs::metadata(path)?;
    if meta.is_dir() {
        #[cfg(target_os = "linux")]
        {
            let listing = DirectoryContext::open(path)?.list(
                prefix, include_hidden, budget, usage, depth)?;
            return empty_dirs_from_listing(listing, prefix, include_hidden, budget, usage, depth);
        }
        #[cfg(not(target_os = "linux"))]
        {
        let mut dirs = Vec::new();
        let entries =
            read_dir_entries_with_usage(path, prefix, include_hidden, budget, usage, depth)?;
        if entries.is_empty() {
            let directory_path = path
                .to_str()
                .ok_or_else(|| anyhow!("directory path is not valid UTF-8"))?;
            usage.add_serialized_string(directory_path, budget)?;
            dirs.push(FileDirectory {
                path: directory_path.to_owned(),
                entries,
                ..Default::default()
            });
        } else {
            for entry in entries {
                match entry.entry_type.enum_value() {
                    Ok(FileType::Dir) => {
                        let child_depth = depth
                            .checked_add(1)
                            .ok_or_else(|| anyhow!("file enumeration depth counter overflow"))?;
                        dirs.extend(read_empty_dirs_recursive_with_budget(
                            &path.join(&entry.name),
                            &prefix.join(&entry.name),
                            include_hidden,
                            budget,
                            usage,
                            child_depth,
                        )?);
                    }
                    _ => {}
                }
            }
        }
        Ok(dirs)
        }
    } else if meta.is_file() {
        Ok(Vec::new())
    } else {
        bail!("unsupported file type");
    }
}

#[cfg(target_os = "linux")]
fn empty_dirs_from_listing(
    listing: DirectoryListing, prefix: &Path, include_hidden: bool,
    budget: FileEnumerationBudget, usage: &mut FileEnumerationUsage, depth: usize,
) -> ResultType<Vec<FileDirectory>> {
    let DirectoryListing { entries, context } = listing;
    let path = &context.original_path;
    let mut dirs = Vec::new();
    if entries.is_empty() {
        let directory_path = path.to_str()
            .ok_or_else(|| anyhow!("directory path is not valid UTF-8"))?;
        usage.add_serialized_string(directory_path, budget)?;
        dirs.push(FileDirectory {
            path: directory_path.to_owned(), entries, ..Default::default()
        });
    } else {
        for entry in entries {
            if entry.entry_type.enum_value() == Ok(FileType::Dir) {
                let child_depth = depth.checked_add(1)
                    .ok_or_else(|| anyhow!("file enumeration depth counter overflow"))?;
                let child = match context.open_child_directory(&entry.name) {
                    Ok(child) => child,
                    Err(error) if error.downcast_ref::<std::io::Error>()
                        .map_or(false, |error| error.kind() == std::io::ErrorKind::NotFound) => continue,
                    Err(error) => return Err(error),
                };
                let child_prefix = prefix.join(&entry.name);
                let listing = child.list(&child_prefix, include_hidden, budget, usage, child_depth)?;
                dirs.extend(empty_dirs_from_listing(
                    listing, &child_prefix,
                    include_hidden, budget, usage, child_depth)?);
            }
        }
    }
    Ok(dirs)
}

pub fn get_empty_dirs_recursive(
    path: &str,
    include_hidden: bool,
) -> ResultType<Vec<FileDirectory>> {
    get_empty_dirs_recursive_with_budget(
        path,
        include_hidden,
        FileEnumerationBudget::for_max_entries(DEFAULT_FILE_TRANSFER_MAX_FILES),
    )
}

pub fn get_empty_dirs_recursive_with_budget(
    path: &str,
    include_hidden: bool,
    budget: FileEnumerationBudget,
) -> ResultType<Vec<FileDirectory>> {
    refuse_reserved_names(&get_path(path))?;
    let mut usage = FileEnumerationUsage::default();
    read_empty_dirs_recursive_with_budget(
        &get_path(path),
        &get_path(""),
        include_hidden,
        budget,
        &mut usage,
        0,
    )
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
    pub is_last_job: bool,
    pub is_resume: bool,
    pub file_num: i32,
    #[serde(skip_serializing)]
    files: Vec<FileEntry>,
    #[serde(skip_serializing)]
    files_admitted: bool,
    pub conn_id: i32, // server only

    #[serde(skip_serializing)]
    role: TransferRole,
    #[serde(skip_serializing)]
    data_stream: Option<File>,
    #[serde(skip_serializing)]
    receive_write_claim: Option<ReceiveWriteClaim>,
    #[serde(skip_serializing)]
    receive_file_offset: u64,
    #[serde(skip_serializing)]
    resume_preparing: bool,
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

fn is_reserved_name(name: &std::ffi::OsStr) -> bool {
    let name = name.to_string_lossy();
    let mut letters = name.chars().filter_map(|letter| match letter {
        // A filesystem that ignores case can compare these as equal ...
        '\u{130}' | '\u{131}' => Some(('i', None)),
        '\u{17f}' => Some(('s', None)),
        '\u{212a}' => Some(('k', None)),
        '\u{fb05}' | '\u{fb06}' => Some(('s', Some('t'))),
        // ... and leave out what Unicode calls default ignorable.
        '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}'..='\u{1160}' | '\u{17b4}'..='\u{17b5}'
        | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}'
        | '\u{ffa0}' | '\u{fff0}'..='\u{fff8}' | '\u{1bca0}'..='\u{1bca3}'
        | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e0fff}' => None,
        letter => Some((letter.to_ascii_lowercase(), None)),
    }).flat_map(|(first, second)| std::iter::once(first).chain(second));
    RESERVED_NAME_PREFIX.chars().all(|expected| letters.next() == Some(expected))
}

fn reserved_name_error() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::PermissionDenied,
        format!("names that begin with \"{RESERVED_NAME_PREFIX}\" are reserved for unfinished files"),
    )
}

fn refuse_reserved_names(path: &Path) -> std::io::Result<()> {
    let reserved = path.components().any(|component| match component {
        std::path::Component::Normal(name) => is_reserved_name(name),
        _ => false,
    });
    if reserved { Err(reserved_name_error()) } else { Ok(()) }
}

pub fn validate_file_name_no_traversal(name: &str) -> ResultType<()> {
    if name.bytes().any(|b| b == 0) {
        bail!("file name contains null bytes");
    }
    // Both separators, on every system: the name may have been made for the other computer.
    if name.split(['/', '\\']).any(|part| is_reserved_name(std::ffi::OsStr::new(part))) {
        return Err(reserved_name_error().into());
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

fn validate_transfer_file_names(files: &[FileEntry]) -> ResultType<()> {
    // Single-file transfer may use an empty relative name, because
    // the destination file path is carried by transfer metadata.
    if files.len() == 1 && files.first().map_or(false, |f| f.name.is_empty()) {
        return Ok(());
    }
    for file in files {
        if file.name.is_empty() {
            bail!("empty file name in multi-file transfer");
        }
        validate_file_name_no_traversal(&file.name)?;
    }
    Ok(())
}

fn checked_file_mtime(seconds: u64) -> std::io::Result<filetime::FileTime> {
    let invalid_time = || {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "file modification time is out of range",
        )
    };
    let time = UNIX_EPOCH
        .checked_add(Duration::from_secs(seconds))
        .ok_or_else(invalid_time)?;
    // The pinned filetime Unix backend converts seconds to the native time_t.
    #[cfg(unix)]
    crate::libc::time_t::try_from(seconds).map_err(|_| invalid_time())?;
    Ok(filetime::FileTime::from_system_time(time))
}

pub fn validate_transfer_file_list(
    base: Option<&PathBuf>,
    files: &[FileEntry],
    max_files: usize,
) -> ResultType<()> {
    if files.len() > max_files {
        bail!(
            "file transfer rejected: too many files ({} files exceeds limit of {})",
            files.len(),
            max_files
        );
    }
    for file in files {
        checked_file_mtime(file.modified_time)?;
    }
    validate_transfer_file_names(files)?;
    if let Some(base) = base {
        refuse_reserved_names(base)?;
        for file in files {
            validate_no_symlink_components(base, &file.name)?;
        }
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

/// True if `meta` is a symlink (all platforms) or — on Windows — any reparse point. `is_symlink()`
/// on Windows is true only for `IO_REPARSE_TAG_SYMLINK` and MISSES NTFS **junctions**
/// (`IO_REPARSE_TAG_MOUNT_POINT`), so this also tests `file_attributes() &
/// FILE_ATTRIBUTE_REPARSE_POINT` — the same junction-inclusive primitive used by
/// `src/platform/windows/acl.rs::is_reparse_point`. This is defense-in-depth atop the handle-
/// relative no-follow walk (that walk is the real R-S8 fix; a stat like this is a separate syscall
/// from the open and so TOCTOU-prone on its own — hence not the sole guard).
fn is_symlink_or_reparse_point(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

fn validate_no_symlink_components(base: &PathBuf, name: &str) -> ResultType<()> {
    if name.is_empty() {
        return Ok(());
    }
    let mut current = base.clone();
    for component in Path::new(name).components() {
        match component {
            std::path::Component::Normal(seg) => {
                current.push(seg);
                match std::fs::symlink_metadata(&current) {
                    Ok(meta) => {
                        if is_symlink_or_reparse_point(&meta) {
                            bail!(
                                "symlink or reparse-point (junction) path component is not allowed"
                            );
                        }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                        // Component does not exist yet, continue best-effort validation.
                    }
                    Err(err) => {
                        bail!(
                            "failed to validate path component '{}': {}",
                            current.display(),
                            err
                        );
                    }
                }
            }
            std::path::Component::CurDir => {}
            _ => {
                bail!("invalid file name component");
            }
        }
    }
    Ok(())
}

fn join_validated_path(base: &PathBuf, name: &str) -> ResultType<PathBuf> {
    validate_file_name_no_traversal(name)?;
    validate_no_symlink_components(base, name)?;
    Ok(TransferJob::join(base, name))
}

fn recv_sidecar_path(path: &Path, suffix: &str) -> PathBuf {
    let mut sidecar = path.to_path_buf();
    sidecar.as_mut_os_string().push(suffix);
    sidecar
}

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

    refuse_reserved_names(path)?;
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

#[cfg(unix)]
fn open_parent_dir_no_follow(
    parent: &Path,
    create_missing: bool,
) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::{AsRawFd, FromRawFd};

    // Validate the complete walk before a create-missing caller can publish an early component.
    // The second pass below performs the actual descriptor-relative walk.
    let mut remaining = 0usize;
    for component in parent.components() {
        match component {
            std::path::Component::RootDir | std::path::Component::CurDir => {}
            std::path::Component::Normal(name) => {
                if is_reserved_name(name) {
                    return Err(reserved_name_error());
                }
                cstring_from_os_str(name, "filesystem parent")?;
                remaining += 1;
            }
            std::path::Component::ParentDir => {
                return Err(io_invalid_input(format!(
                    "parent traversal is not allowed in filesystem path: {}",
                    parent.display()
                )));
            }
            std::path::Component::Prefix(_) => {
                return Err(io_invalid_input(format!(
                    "unsupported path prefix in filesystem path: {}",
                    parent.display()
                )));
            }
        }
    }

    let access_mode = |_remaining: usize| {
        // Existing ancestors need search authority only. The final parent remains syncable;
        // a missing child separately requires a syncable publication parent before mkdirat.
        #[cfg(any(target_os = "linux", target_os = "android"))]
        if _remaining != 0 {
            return crate::libc::O_PATH;
        }
        crate::libc::O_RDONLY
    };
    let open_directory = |parent_fd, name: &std::ffi::CStr, access| {
        let fd = unsafe {
            crate::libc::openat(
                parent_fd,
                name.as_ptr(),
                access | crate::libc::O_DIRECTORY | crate::libc::O_CLOEXEC | crate::libc::O_NOFOLLOW,
            )
        };
        if fd < 0 {
            Err(std::io::Error::last_os_error())
        } else {
            Ok(unsafe { std::fs::File::from_raw_fd(fd) })
        }
    };
    let mut dir = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(
            access_mode(remaining)
                | crate::libc::O_DIRECTORY
                | crate::libc::O_CLOEXEC
                | crate::libc::O_NOFOLLOW,
        )
        .open(if parent.is_absolute() {
            Path::new("/")
        } else {
            Path::new(".")
        })?;

    for component in parent.components() {
        match component {
            std::path::Component::RootDir | std::path::Component::CurDir => {}
            std::path::Component::Normal(name) => {
                let name_c = cstring_from_os_str(name, "filesystem parent")?;
                remaining -= 1;
                dir = match open_directory(dir.as_raw_fd(), &name_c, access_mode(remaining)) {
                    Ok(child) => child,
                    Err(error) if create_missing && error.kind() == std::io::ErrorKind::NotFound => {
                        // Resolve only `.` from the retained descriptor, never the parent pathname.
                        // Acquire read/fsync authority before publishing any missing child.
                        let dot = cstring_from_os_str(std::ffi::OsStr::new("."), "filesystem parent")?;
                        let publication_parent =
                            open_directory(dir.as_raw_fd(), &dot, crate::libc::O_RDONLY)?;
                        let rc = unsafe {
                            crate::libc::mkdirat(
                                publication_parent.as_raw_fd(),
                                name_c.as_ptr(),
                                0o777 as crate::libc::mode_t,
                            )
                        };
                        if rc == 0 {
                            // Persist this new entry before descending into it. A later file fsync
                            // cannot establish the durability of a newly created ancestor.
                            sync_recv_directory(&publication_parent)?;
                        } else {
                            let error = std::io::Error::last_os_error();
                            if error.raw_os_error() != Some(crate::libc::EEXIST) {
                                return Err(error);
                            }
                        }
                        // EEXIST may be a concurrent file or link. The same no-follow directory
                        // admission is mandatory whether this call created the entry or lost a race.
                        open_directory(
                            publication_parent.as_raw_fd(), &name_c, access_mode(remaining),
                        )?
                    }
                    Err(error) => return Err(error),
                };
            }
            std::path::Component::ParentDir => {
                return Err(io_invalid_input(format!(
                    "parent traversal is not allowed in filesystem path: {}",
                    parent.display()
                )));
            }
            std::path::Component::Prefix(_) => {
                return Err(io_invalid_input(format!(
                    "unsupported path prefix in filesystem path: {}",
                    parent.display()
                )));
            }
        }
    }

    Ok(dir)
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
    state: &mut EmptyDirectoryRemovalState,
) -> std::io::Result<Vec<std::ffi::CString>> {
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
    let mut names = Vec::new();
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
        state.record_entry()?;
        names.push(name.to_owned());
    }
    stream.close()?;
    Ok(names)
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
    if unsafe { crate::libc::fsync(parent_fd) } != 0 {
        let error = std::io::Error::last_os_error();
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

#[cfg(unix)]
fn unix_remove_directory_handle(
    parent_fd: crate::libc::c_int,
    name: &std::ffi::CStr,
    directory: &std::fs::File,
    recursive: bool,
    state: &mut EmptyDirectoryRemovalState,
    depth: usize,
) -> std::io::Result<()> {
    use std::os::unix::io::AsRawFd;

    state.enter_directory(depth)?;
    if recursive {
        for child_name in unix_directory_entry_names(directory, state)? {
            #[cfg(target_os = "linux")]
            {
                use std::os::unix::ffi::OsStrExt;
                // Receive staging is not an ordinary tree. It is discarded below.
                if is_reserved_name(std::ffi::OsStr::from_bytes(child_name.to_bytes())) {
                    continue;
                }
            }
            let child = unix_fstatat_no_follow(directory.as_raw_fd(), &child_name)?;
            match unix_file_type(&child) {
                kind if kind == crate::libc::S_IFDIR as crate::libc::mode_t => {
                    let child_directory = unix_open_directory_at_no_follow(
                        directory.as_raw_fd(),
                        &child_name,
                        Some(&child),
                    )?;
                    let child_depth = depth.checked_add(1).ok_or_else(|| {
                        io_invalid_input("empty-directory removal depth counter overflow")
                    })?;
                    unix_remove_directory_handle(
                        directory.as_raw_fd(),
                        &child_name,
                        &child_directory,
                        true,
                        state,
                        child_depth,
                    )?;
                }
                kind if kind == crate::libc::S_IFLNK as crate::libc::mode_t => {
                    unix_remove_symlink_at(directory.as_raw_fd(), &child_name, &child)?;
                }
                _ => {}
            }
        }
    }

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
    let remove = || {
        if unsafe { crate::libc::unlinkat(parent_fd, name.as_ptr(), crate::libc::AT_REMOVEDIR) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    };
    let removed = remove();
    // The listing that was shown for this directory leaves staging out. If that is all that is
    // left, removing the directory includes what a dead receiver saved for a later resume.
    #[cfg(target_os = "linux")]
    let removed = match removed {
        Err(error)
            if error.raw_os_error() == Some(crate::libc::ENOTEMPTY)
                && holds_only_reserved_names(directory)? =>
        {
            receive_namespace::discard(directory).and_then(|()| remove()).map_err(|error| {
                std::io::Error::new(
                    error.kind(),
                    format!(
                        "this directory may look empty, but names that listings leave out, \
                         because they are reserved for unfinished files, block its removal: {error}"
                    ),
                )
            })
        }
        result => result,
    };
    removed?;
    unix_finish_removal(parent_fd, name, "empty-directory target")
}

#[cfg(target_os = "linux")]
fn holds_only_reserved_names(directory: &std::fs::File) -> std::io::Result<bool> {
    use std::os::unix::{ffi::OsStrExt, io::AsRawFd};

    // Reopened, because an earlier enumeration may have used up the shared offset.
    let current = cstring_from_os_str(std::ffi::OsStr::new("."), "directory")?;
    let scan = unix_open_directory_at_no_follow(directory.as_raw_fd(), &current, None)?;
    let names = unix_directory_entry_names(&scan, &mut EmptyDirectoryRemovalState::default())?;
    Ok(names.iter().all(|name| is_reserved_name(std::ffi::OsStr::from_bytes(name.to_bytes()))))
}

#[cfg(unix)]
fn unix_acquire_directory_no_follow(
    path: &Path,
) -> std::io::Result<(std::fs::File, std::ffi::CString, std::fs::File)> {
    use std::os::unix::io::AsRawFd;

    let (name, _) = unix_mutation_entry_name(path)?;
    let parent = open_parent_dir_no_follow(path.parent().unwrap_or_else(|| Path::new(".")), false)?;
    let directory = unix_open_directory_at_no_follow(parent.as_raw_fd(), &name, None)?;
    Ok((parent, name, directory))
}

#[cfg(unix)]
fn unix_remove_directory(path: &Path, recursive: bool) -> std::io::Result<()> {
    use std::os::unix::io::AsRawFd;

    let (parent, name, directory) = unix_acquire_directory_no_follow(path)?;
    unix_remove_directory_handle(
        parent.as_raw_fd(),
        &name,
        &directory,
        recursive,
        &mut EmptyDirectoryRemovalState::default(),
        0,
    )
}

#[cfg(unix)]
fn unix_remove_file_no_follow(path: &Path) -> std::io::Result<()> {
    use std::os::unix::io::AsRawFd;

    let (name, directory_only) = unix_mutation_entry_name(path)?;
    if directory_only {
        return Err(io_invalid_input("file-removal path has a trailing directory separator"));
    }
    let parent = open_parent_dir_no_follow(path.parent().unwrap_or_else(|| Path::new(".")), false)?;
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
    let directory = open_parent_dir_no_follow(path, true)?;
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
        if result != 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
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
        if result != 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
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
    sync_recv_directory(parent).map_err(|error| {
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
    let parent = open_parent_dir_no_follow(path.parent().unwrap_or_else(|| Path::new(".")), false)?;
    let target_name = cstring_from_os_str(std::ffi::OsStr::new(new_name), "rename target")?;
    let admitted = unix_fstatat_no_follow(parent.as_raw_fd(), &source_name)?;
    if directory_only && unix_file_type(&admitted) != crate::libc::S_IFDIR as crate::libc::mode_t {
        return Err(io_invalid_input("rename source with a trailing separator is not a directory"));
    }
    unix_rename_admitted_entry(&parent, &source_name, &target_name, &admitted)
}

fn sync_recv_regular_file(file: &std::fs::File) -> std::io::Result<()> {
    file.sync_all()?;

    // Darwin's fsync only pushes host caches to the drive. F_FULLFSYNC additionally asks the
    // device to flush its own volatile cache. Keep this as one mandatory path rather than a
    // best-effort fallback: a filesystem that cannot provide the requested barrier must fail the
    // transaction instead of reporting durable completion.
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        use std::os::unix::io::AsRawFd;

        if unsafe {
            crate::libc::fcntl(
                file.as_raw_fd(),
                crate::libc::F_FULLFSYNC,
                0 as crate::libc::c_int,
            )
        } != 0
        {
            return Err(std::io::Error::last_os_error());
        }
    }

    Ok(())
}

#[cfg(unix)]
fn sync_recv_directory(directory: &std::fs::File) -> std::io::Result<()> {
    directory.sync_all()
}

#[cfg(unix)]
fn stat_is_regular(stat: &crate::libc::stat) -> bool {
    (stat.st_mode & (crate::libc::S_IFMT as crate::libc::mode_t))
        == (crate::libc::S_IFREG as crate::libc::mode_t)
}

#[cfg(unix)]
fn fstatat_regular_no_follow(
    parent_fd: i32,
    name: &std::ffi::CStr,
) -> std::io::Result<Option<crate::libc::stat>> {
    let mut stat: crate::libc::stat = unsafe { std::mem::zeroed() };
    let rc = unsafe {
        crate::libc::fstatat(
            parent_fd,
            name.as_ptr(),
            &mut stat,
            crate::libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if rc != 0 {
        let err = std::io::Error::last_os_error();
        if err.kind() == std::io::ErrorKind::NotFound {
            return Ok(None);
        }
        return Err(err);
    }
    if !stat_is_regular(&stat) {
        return Err(io_invalid_input("receive target is not a regular file"));
    }
    Ok(Some(stat))
}

#[cfg(unix)]
#[derive(Clone, Copy)]
enum RegularFileAccess {
    Read,
    Write,
    ReadWrite,
}

#[cfg(unix)]
impl RegularFileAccess {
    fn flags(self) -> i32 {
        (match self {
            Self::Read => crate::libc::O_RDONLY,
            Self::Write => crate::libc::O_WRONLY,
            Self::ReadWrite => crate::libc::O_RDWR,
        }) | crate::libc::O_CLOEXEC
            | crate::libc::O_NOFOLLOW
            | crate::libc::O_NONBLOCK
            | crate::libc::O_NOCTTY
    }
}

#[cfg(unix)]
fn open_regular_child_io(
    parent_fd: i32,
    name: &std::ffi::CStr,
    flags: i32,
) -> std::io::Result<std::fs::File> {
    use std::os::unix::io::FromRawFd;

    let fd = unsafe {
        crate::libc::openat(parent_fd, name.as_ptr(), flags, 0o600 as crate::libc::c_uint)
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let file = unsafe { std::fs::File::from_raw_fd(fd) };
    let mut stat: crate::libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { crate::libc::fstat(fd, &mut stat) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    if !stat_is_regular(&stat) {
        return Err(io_invalid_input(
            "opened receive target is not a regular file",
        ));
    }
    Ok(file)
}

#[cfg(target_os = "linux")]
struct LinuxRegularChild<'a> {
    parent: &'a std::fs::File,
    name: &'a std::ffi::CStr,
    object: Option<std::fs::File>,
}

#[cfg(target_os = "linux")]
impl<'a> LinuxRegularChild<'a> {
    fn acquire(parent: &'a std::fs::File, name: &'a std::ffi::CStr) -> std::io::Result<Self> {
        use std::os::unix::io::{AsRawFd, FromRawFd};

        // Pin and classify the child before any open that could reach device or FIFO I/O.
        let fd = unsafe {
            crate::libc::openat(parent.as_raw_fd(), name.as_ptr(),
                crate::libc::O_PATH | crate::libc::O_NOFOLLOW | crate::libc::O_CLOEXEC)
        };
        let object = if fd < 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() != std::io::ErrorKind::NotFound {
                return Err(error);
            }
            None
        } else {
            let file = unsafe { std::fs::File::from_raw_fd(fd) };
            if !stat_is_regular(&unix_fstat(&file)?) {
                return Err(io_invalid_input("receive target is not a regular file"));
            }
            Some(file)
        };
        Ok(Self { parent, name, object })
    }

    fn open(
        self,
        access: RegularFileAccess,
        creation: ReceiveFileCreation,
    ) -> std::io::Result<std::fs::File> {
        use std::os::unix::{fs::OpenOptionsExt, io::AsRawFd};

        let parent_fd = self.parent.as_raw_fd();
        match (self.object.as_ref(), creation) {
            (_, ReceiveFileCreation::CreateNew) => open_regular_child_io(
                parent_fd, self.name, regular_child_flags(access, ReceiveFileCreation::CreateNew),
            ),
            (Some(object), _) => {
                let expected = unix_fstat(object)?;
                unix_require_same_object(&expected,
                    &unix_fstatat_no_follow(parent_fd, self.name)?, "receive child")?;
                // This proc reference resolves the retained object, never the mutable child name.
                let file = std::fs::OpenOptions::new()
                    .read(matches!(access, RegularFileAccess::Read | RegularFileAccess::ReadWrite))
                    .write(matches!(access, RegularFileAccess::Write | RegularFileAccess::ReadWrite))
                    .custom_flags(crate::libc::O_CLOEXEC | crate::libc::O_NONBLOCK | crate::libc::O_NOCTTY)
                    .open(format!("/proc/thread-self/fd/{}", object.as_raw_fd()))?;
                unix_require_same_object(&expected, &unix_fstat(&file)?, "reopened receive child")?;
                unix_require_same_object(&expected,
                    &unix_fstatat_no_follow(parent_fd, self.name)?, "receive child")?;
                Ok(file)
            }
            (None, ReceiveFileCreation::Existing) =>
                Err(std::io::Error::from_raw_os_error(crate::libc::ENOENT)),
            (None, ReceiveFileCreation::OpenOrCreate) => {
                match open_regular_child_io(parent_fd, self.name,
                    regular_child_flags(access, ReceiveFileCreation::CreateNew)) {
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                        // Admit a competing creator's object through the same metadata-only path.
                        Self::acquire(self.parent, self.name)?.open(access, ReceiveFileCreation::Existing)
                    }
                    result => result,
                }
            }
        }
    }
}

#[cfg(unix)]
fn regular_child_flags(access: RegularFileAccess, creation: ReceiveFileCreation) -> i32 {
    let flags = access.flags();
    match creation {
        ReceiveFileCreation::Existing => flags,
        ReceiveFileCreation::OpenOrCreate => flags | crate::libc::O_CREAT,
        ReceiveFileCreation::CreateNew => flags | crate::libc::O_CREAT | crate::libc::O_EXCL,
    }
}

#[cfg(unix)]
fn open_regular_child_no_follow(
    parent: &std::fs::File,
    name: &std::ffi::CStr,
    access: RegularFileAccess,
    creation: ReceiveFileCreation,
) -> std::io::Result<std::fs::File> {
    #[cfg(target_os = "linux")]
    {
        LinuxRegularChild::acquire(parent, name)?.open(access, creation)
    }
    #[cfg(not(target_os = "linux"))]
    {
        use std::os::unix::io::AsRawFd;

        let _ = fstatat_regular_no_follow(parent.as_raw_fd(), name)?;
        open_regular_child_io(parent.as_raw_fd(), name, regular_child_flags(access, creation))
    }
}

#[cfg(unix)]
fn open_existing_regular_no_follow(path: &Path) -> std::io::Result<std::fs::File> {
    let parent = open_parent_dir_no_follow(path.parent().unwrap_or_else(|| Path::new(".")), false)?;
    let name = cstring_file_name(path)?;
    open_regular_child_no_follow(
        &parent,
        &name,
        RegularFileAccess::Read,
        ReceiveFileCreation::Existing,
    )
}

/// R-S8 / R-A5 — the WINDOWS equivalent of the Unix `openat(O_NOFOLLOW)` receive-write walk.
///
/// Win32 `CreateFileW` re-resolves the whole path from its string on every call, so a per-component
/// `CreateFileW(FILE_FLAG_OPEN_REPARSE_POINT)` still *follows* a junction / mount-point / symlink
/// planted on a **parent** directory between validation and write — the intermediate-directory
/// TOCTOU. The only user-mode primitive that opens a child *relative to a parent directory handle*
/// (the real `openat` analogue) is the NT layer: `NtCreateFile` with
/// `OBJECT_ATTRIBUTES{ RootDirectory = parent_handle, ObjectName = <bare component> }`. This module
/// opens the volume root once (Win32, backup-semantics + open-reparse-point — the analogue of the
/// Unix walk's `/` anchor), then walks each `Normal` component with `NtCreateFile` no-follow
/// (`FILE_OPEN_REPARSE_POINT | FILE_DIRECTORY_FILE`), fail-closed **rejecting** any component whose
/// handle reports `FILE_ATTRIBUTE_REPARSE_POINT` (catches NTFS **junctions**, `IO_REPARSE_TAG_
/// MOUNT_POINT`, *and* symlinks — the junctions that a plain `is_symlink()` misses). The final
/// target is opened relative to the walked parent handle and finalized handle-relative
/// (`NtSetInformationFile(FileRenameInformation, RootDirectory = parent)`), so no step ever
/// re-resolves a parent by path. This mirrors the Unix `open_parent_dir_no_follow` walk exactly and
/// closes the same intermediate-directory race on Windows; it is behavior-tested against a planted
/// NTFS junction in the `#[cfg(windows)]` tests below (validated in the §12.2 Windows build VM).
#[cfg(windows)]
mod nt_nofollow {
    use std::ffi::OsStr;
    use std::io;
    use std::mem::{size_of, zeroed};
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::path::{Component, Path, Prefix};
    use std::ptr::{copy_nonoverlapping, null_mut};

    use ntapi::ntioapi::{
        FileAttributeTagInformation, FileDirectoryInformation, FileDispositionInformation,
        FileDispositionInformationEx, FileRenameInformation, NtCreateFile, NtQueryDirectoryFile,
        NtQueryInformationFile, NtSetInformationFile, FILE_ATTRIBUTE_TAG_INFORMATION,
        FILE_DIRECTORY_FILE, FILE_DIRECTORY_INFORMATION, FILE_DISPOSITION_INFORMATION,
        FILE_CREATE, FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_FOR_BACKUP_INTENT, FILE_OPEN_IF,
        FILE_OPEN_REPARSE_POINT, FILE_RENAME_INFORMATION, FILE_SYNCHRONOUS_IO_NONALERT,
        IO_STATUS_BLOCK,
    };
    use winapi::shared::ntdef::{
        HANDLE, NTSTATUS, NT_SUCCESS, OBJECT_ATTRIBUTES, OBJ_CASE_INSENSITIVE, UNICODE_STRING,
    };
    use winapi::um::fileapi::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION};
    use winapi::um::winbase::{FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT};
    use winapi::um::winnt::{
        DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE, FILE_WRITE_ATTRIBUTES,
        SYNCHRONIZE,
    };

    const SHARE_ALL: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
    // STATUS codes mapped to io::ErrorKind::NotFound so a missing artifact is a no-op (ENOENT twin).
    const STATUS_NO_SUCH_FILE: NTSTATUS = 0xC000_000Fu32 as NTSTATUS;
    const STATUS_OBJECT_NAME_NOT_FOUND: NTSTATUS = 0xC000_0034u32 as NTSTATUS;
    const STATUS_OBJECT_NAME_COLLISION: NTSTATUS = 0xC000_0035u32 as NTSTATUS;
    const STATUS_OBJECT_PATH_NOT_FOUND: NTSTATUS = 0xC000_003Au32 as NTSTATUS;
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
        } else {
            io::Error::new(
                io::ErrorKind::Other,
                format!("NTSTATUS 0x{:08x}", status as u32),
            )
        }
    }

    pub(super) unsafe fn nt_attributes(handle: HANDLE) -> io::Result<u32> {
        let mut tag: FILE_ATTRIBUTE_TAG_INFORMATION = zeroed();
        let mut iosb: IO_STATUS_BLOCK = zeroed();
        let status = NtQueryInformationFile(
            handle,
            &mut iosb,
            (&mut tag as *mut FILE_ATTRIBUTE_TAG_INFORMATION).cast(),
            size_of::<FILE_ATTRIBUTE_TAG_INFORMATION>() as u32,
            FileAttributeTagInformation,
        );
        if NT_SUCCESS(status) {
            Ok(tag.FileAttributes)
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
        if super::is_reserved_name(os) {
            return Err(super::reserved_name_error());
        }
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
    pub(super) unsafe fn nt_open_at_raw(
        parent: HANDLE,
        name: &[u16],
        desired_access: u32,
        disposition: u32,
        create_options: u32,
        share_access: u32,
    ) -> io::Result<OwnedHandle> {
        validate_component_wide(name)?;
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
            create_options | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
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
        let owned = nt_open_at_raw(parent, name, desired_access, disposition, create_options, SHARE_ALL)?;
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

    /// Open one intermediate directory component no-follow. Directories forbid generic rights — use
    /// list/traverse (+ read-attributes/SYNCHRONIZE added by `nt_open_at`). `create` mirrors the
    /// Unix walk's `mkdirat` (FILE_OPEN_IF creates the dir if absent).
    fn open_dir_at(parent: HANDLE, name: &[u16], create: bool) -> io::Result<OwnedHandle> {
        unsafe {
            nt_open_at(
                parent,
                name,
                FILE_LIST_DIRECTORY | FILE_TRAVERSE,
                if create { FILE_OPEN_IF } else { FILE_OPEN },
                FILE_DIRECTORY_FILE | FILE_OPEN_FOR_BACKUP_INTENT,
                ReparseRequirement::Absent,
            )
        }
    }

    /// Open the volume root (`\\?\C:\`) as the walk anchor — the Windows analogue of the Unix walk's
    /// `/` root. Backup-semantics opens the directory; open-reparse-point keeps it no-follow.
    fn open_root_anchor(drive: u8) -> io::Result<OwnedHandle> {
        let root = format!(r"\\?\{}:\", drive as char);
        let f = std::fs::OpenOptions::new()
            .access_mode(FILE_LIST_DIRECTORY | FILE_TRAVERSE | FILE_READ_ATTRIBUTES | SYNCHRONIZE)
            .share_mode(SHARE_ALL)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&root)?;
        Ok(OwnedHandle::from(f))
    }

    /// Split an absolute local path into (drive-letter, [Normal components]); reject `..`, non-disk
    /// prefixes (UNC / device namespace), and relative paths.
    fn decompose(path: &Path) -> io::Result<(u8, Vec<Vec<u16>>)> {
        let mut it = path.components();
        let drive = match it.next() {
            Some(Component::Prefix(p)) => match p.kind() {
                Prefix::Disk(d) | Prefix::VerbatimDisk(d) => d,
                _ => return Err(invalid("unsupported path prefix in filesystem path")),
            },
            _ => return Err(invalid("filesystem path is not an absolute drive path")),
        };
        match it.next() {
            Some(Component::RootDir) => {}
            _ => return Err(invalid("filesystem path is not rooted")),
        }
        let mut comps = Vec::new();
        for c in it {
            match c {
                Component::Normal(os) => comps.push(component_wide(os)?),
                Component::CurDir => {}
                Component::ParentDir => {
                    return Err(invalid(
                        "parent traversal is not allowed in filesystem path",
                    ))
                }
                Component::RootDir => {}
                Component::Prefix(_) => {
                    return Err(invalid("unexpected path prefix in filesystem path"))
                }
            }
        }
        Ok((drive, comps))
    }

    /// Walk to the parent directory handle reparse-safely (mirrors `open_parent_dir_no_follow`).
    /// Each reassignment keeps the previous handle alive across the `NtCreateFile` that consumes it.
    fn walk_to_parent(parent_path: &Path, create_missing: bool) -> io::Result<OwnedHandle> {
        let (drive, comps) = decompose(parent_path)?;
        let mut cur = open_root_anchor(drive)?;
        for name in &comps {
            cur = open_dir_at(cur.as_raw_handle() as HANDLE, name, create_missing)?;
        }
        Ok(cur)
    }

    unsafe fn nt_set_dispose_delete(handle: HANDLE) -> io::Result<()> {
        // ntapi 0.4 spells the field `DeleteFileA` (a naming artifact); it is the BOOLEAN DeleteFile.
        let mut info = FILE_DISPOSITION_INFORMATION { DeleteFileA: 1 };
        let mut iosb: IO_STATUS_BLOCK = zeroed();
        let st = NtSetInformationFile(
            handle,
            &mut iosb,
            (&mut info as *mut FILE_DISPOSITION_INFORMATION).cast(),
            size_of::<FILE_DISPOSITION_INFORMATION>() as u32,
            FileDispositionInformation,
        );
        if NT_SUCCESS(st) {
            Ok(())
        } else {
            Err(nt_err(st))
        }
    }

    unsafe fn nt_set_posix_dispose_delete(handle: HANDLE) -> io::Result<()> {
        // FileDispositionInformationEx with POSIX semantics removes this exact open object's
        // namespace link when this handle closes, even if another process retains a shared handle.
        // This is the user-request deletion contract; there is deliberately no weaker legacy
        // fallback that could report completion while the link remains visible.
        let mut info = FileDispositionInformationExBuffer {
            flags: FILE_DISPOSITION_DELETE | FILE_DISPOSITION_POSIX_SEMANTICS,
        };
        let mut iosb: IO_STATUS_BLOCK = zeroed();
        let st = NtSetInformationFile(
            handle,
            &mut iosb,
            (&mut info as *mut FileDispositionInformationExBuffer).cast(),
            size_of::<FileDispositionInformationExBuffer>() as u32,
            FileDispositionInformationEx,
        );
        if NT_SUCCESS(st) {
            Ok(())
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
        state: &mut super::EmptyDirectoryRemovalState,
    ) -> io::Result<Vec<DirectoryEntry>> {
        let mut entries = Vec::new();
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
            if status == STATUS_NO_MORE_FILES {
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
            state.record_entry()?;
            entries.push(DirectoryEntry {
                name,
                attributes: unsafe { (*info).FileAttributes },
            });
        }
        Ok(entries)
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

    fn remove_open_empty_directory(
        directory: OwnedHandle,
        recursive: bool,
        state: &mut super::EmptyDirectoryRemovalState,
        depth: usize,
    ) -> io::Result<()> {
        state.enter_directory(depth)?;
        if recursive {
            let entries = query_directory_entries(directory.as_raw_handle() as HANDLE, state)?;
            for entry in entries {
                let is_directory = entry.attributes & FILE_ATTRIBUTE_DIRECTORY != 0;
                if entry.attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                    let leaf = open_deletable_reparse_at(
                        directory.as_raw_handle() as HANDLE,
                        &entry.name,
                        is_directory,
                    )?;
                    unsafe {
                        nt_set_posix_dispose_delete(leaf.as_raw_handle() as HANDLE)?;
                    }
                    drop(leaf);
                } else if is_directory {
                    let child = open_deletable_directory_at(
                        directory.as_raw_handle() as HANDLE,
                        &entry.name,
                    )?;
                    let child_depth = depth
                        .checked_add(1)
                        .ok_or_else(|| invalid("empty-directory removal depth counter overflow"))?;
                    remove_open_empty_directory(child, true, state, child_depth)?;
                }
            }
        }
        unsafe {
            nt_set_posix_dispose_delete(directory.as_raw_handle() as HANDLE)?;
        }
        drop(directory);
        Ok(())
    }

    pub(super) fn remove_directory(path: &Path, recursive: bool) -> io::Result<()> {
        let parent = walk_to_parent(parent_dir(path)?, false)?;
        let name = file_name_wide(path)?;
        let directory = open_deletable_directory_at(parent.as_raw_handle() as HANDLE, &name)?;
        remove_open_empty_directory(
            directory,
            recursive,
            &mut super::EmptyDirectoryRemovalState::default(),
            0,
        )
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
        parent: &OwnedHandle,
        source: &OwnedHandle,
        new_name: &[u16],
    ) -> io::Result<()> {
        unsafe {
            nt_rename_at(
                source.as_raw_handle() as HANDLE,
                parent.as_raw_handle() as HANDLE,
                new_name,
                false,
            )?;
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
        rename_open_entry(&parent, &source, &new_name)
    }

    #[cfg(test)]
    pub(super) fn acquire_empty_directory_for_test(path: &Path) -> io::Result<OwnedHandle> {
        let parent = walk_to_parent(parent_dir(path)?, false)?;
        let name = file_name_wide(path)?;
        open_deletable_directory_at(parent.as_raw_handle() as HANDLE, &name)
    }

    #[cfg(test)]
    pub(super) fn remove_acquired_empty_directory_for_test(
        directory: OwnedHandle,
    ) -> io::Result<()> {
        remove_open_empty_directory(
            directory,
            true,
            &mut super::EmptyDirectoryRemovalState::default(),
            0,
        )
    }

    #[cfg(test)]
    pub(super) fn acquire_rename_source_for_test(
        path: &Path,
    ) -> io::Result<(OwnedHandle, OwnedHandle)> {
        let parent = walk_to_parent(parent_dir(path)?, false)?;
        let name = file_name_wide(path)?;
        let source = open_rename_source_at(parent.as_raw_handle() as HANDLE, &name)?;
        Ok((parent, source))
    }

    #[cfg(test)]
    pub(super) fn rename_acquired_source_for_test(
        parent: &OwnedHandle,
        source: &OwnedHandle,
        new_name: &str,
    ) -> io::Result<()> {
        rename_open_entry(parent, source, &component_wide(OsStr::new(new_name))?)
    }

    /// Handle-relative rename via `NtSetInformationFile(FileRenameInformation)` — the `renameat`
    /// analogue. `target` is the source file handle (needs DELETE); `new_parent` the directory the
    /// new name is relative to; `new_name` a bare component. Replaces the destination *name* (never
    /// follows a symlink at the destination), matching Unix `renameat`.
    pub(super) unsafe fn nt_rename_at(
        target: HANDLE,
        new_parent: HANDLE,
        new_name: &[u16],
        replace: bool,
    ) -> io::Result<()> {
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
        (*p).RootDirectory = new_parent;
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
        let mut iosb: IO_STATUS_BLOCK = zeroed();
        let st = NtSetInformationFile(target, &mut iosb, p.cast(), length, FileRenameInformation);
        if NT_SUCCESS(st) {
            Ok(())
        } else {
            Err(nt_err(st))
        }
    }

    // ---- crate-facing entry points (called by the `#[cfg(windows)]` branches of the receive path) ----

    /// R-S8/R-A5: open a receive-WRITE target reparse-safely (parent walk + no-follow child open).
    /// New generations use FILE_CREATE so an existing sidecar cannot be claimed or truncated;
    /// leases may use FILE_OPEN_IF, and resume uses FILE_OPEN. All reject reparse-point leaves.
    pub(super) fn open_recv_write(
        path: &Path,
        creation: super::ReceiveFileCreation,
        create_parent: bool,
        readable: bool,
    ) -> io::Result<std::fs::File> {
        let parent = walk_to_parent(parent_dir(path)?, create_parent)?;
        let name = file_name_wide(path)?;
        let mut access = FILE_GENERIC_WRITE | DELETE | FILE_WRITE_ATTRIBUTES;
        if readable {
            access |= FILE_GENERIC_READ;
        }
        let owned = unsafe {
            nt_open_at(
                parent.as_raw_handle() as HANDLE,
                &name,
                access,
                match creation {
                    super::ReceiveFileCreation::Existing => FILE_OPEN,
                    super::ReceiveFileCreation::OpenOrCreate => FILE_OPEN_IF,
                    super::ReceiveFileCreation::CreateNew => FILE_CREATE,
                },
                FILE_NON_DIRECTORY_FILE,
                ReparseRequirement::Absent,
            )?
        };
        Ok(std::fs::File::from(owned))
    }

    /// Open an existing destination only for handle-based metadata inspection. Unlike a receive
    /// sidecar, the pre-existing destination need not have been created by this process.
    pub(super) fn open_recv_inspection(path: &Path) -> io::Result<std::fs::File> {
        let parent = walk_to_parent(parent_dir(path)?, false)?;
        let name = file_name_wide(path)?;
        let owned = unsafe {
            nt_open_at(
                parent.as_raw_handle() as HANDLE,
                &name,
                FILE_READ_ATTRIBUTES,
                FILE_OPEN,
                FILE_NON_DIRECTORY_FILE,
                ReparseRequirement::Absent,
            )?
        };
        Ok(std::fs::File::from(owned))
    }

    pub(super) fn delete_open_recv_file(file: &std::fs::File) -> io::Result<()> {
        unsafe { nt_set_dispose_delete(file.as_raw_handle() as HANDLE) }
    }

    pub(super) fn ensure_recv_path_matches_open_file(
        path: &Path,
        file: &std::fs::File,
    ) -> io::Result<()> {
        let parent = walk_to_parent(parent_dir(path)?, false)?;
        let name = file_name_wide(path)?;
        let named = unsafe {
            nt_open_at(
                parent.as_raw_handle() as HANDLE,
                &name,
                FILE_READ_ATTRIBUTES,
                FILE_OPEN,
                FILE_NON_DIRECTORY_FILE,
                ReparseRequirement::Absent,
            )?
        };
        if nt_file_identity(named.as_raw_handle() as HANDLE)?
            != nt_file_identity(file.as_raw_handle() as HANDLE)?
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "receive artifact generation changed while its lease was held",
            ));
        }
        Ok(())
    }

    pub(super) fn validate_recv_file_authority(file: &std::fs::File) -> io::Result<()> {
        use winapi::um::fileapi::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION};

        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { zeroed() };
        if unsafe { GetFileInformationByHandle(file.as_raw_handle() as HANDLE, &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if info.nNumberOfLinks != 1 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "receive artifact must have exactly one filesystem link",
            ));
        }
        Ok(())
    }

    /// R-S8/R-A5: finalize the receive write handle-relative — set the mtime on the admitted
    /// `.download` handle, discard the exact digest handle, and rename that SAME download handle
    /// onto the final name via `NtSetInformationFile(FileRenameInformation,
    /// RootDirectory=parent)`. A second flush through that exact renamed handle follows; failure
    /// there is explicitly reported as visible-but-durability-uncertain. Mirrors the Unix
    /// `renameat` finalize.
    pub(super) fn finish_recv_write(
        final_path: &Path,
        download_file: &std::fs::File,
        digest_file: &std::fs::File,
        mtime: filetime::FileTime,
        published: &mut bool,
    ) -> io::Result<()> {
        let parent = walk_to_parent(parent_dir(final_path)?, false)?;
        let ph = parent.as_raw_handle() as HANDLE;
        let final_name = file_name_wide(final_path)?;
        // Both handles were opened only after the caller acquired the destination lease. Delete the
        // exact digest object before publication, then make the exact admitted download handle the
        // final name. Any later flush failure is a distinct visible-but-uncertain outcome.
        filetime::set_file_handle_times(download_file, None, Some(mtime))?;
        super::sync_recv_regular_file(download_file)?;
        delete_open_recv_file(digest_file)?;
        unsafe {
            nt_rename_at(
                download_file.as_raw_handle() as HANDLE,
                ph,
                &final_name,
                true,
            )?
        };
        *published = true;
        // Flush again through the exact now-renamed handle. A failure is post-publication and must
        // be surfaced as outcome-uncertain, never as a claim that the destination stayed absent.
        super::sync_recv_regular_file(download_file)
            .map_err(super::visible_receive_commit_durability_error)?;
        Ok(())
    }

    /// R-S8/R-A5: read a receive sidecar (resume digest) handle-relative + no-follow, size-bounded.
    pub(super) fn read_recv_sidecar(path: &Path, max_bytes: u64) -> io::Result<String> {
        use std::io::Read;
        let parent = walk_to_parent(parent_dir(path)?, false)?;
        let name = file_name_wide(path)?;
        let owned = unsafe {
            nt_open_at(
                parent.as_raw_handle() as HANDLE,
                &name,
                FILE_GENERIC_READ,
                FILE_OPEN,
                FILE_NON_DIRECTORY_FILE,
                ReparseRequirement::Absent,
            )?
        };
        let file = std::fs::File::from(owned);
        validate_recv_file_authority(&file)?;
        let mut reader = file.take(max_bytes.saturating_add(1));
        let mut content = String::new();
        reader.read_to_string(&mut content)?;
        if content.len() as u64 > max_bytes {
            return Err(invalid("receive sidecar is too large"));
        }
        Ok(content)
    }
}

/// R-S8 / R-A5: open a file-transfer RECEIVE-write target with NO-FOLLOW semantics across the
/// whole parent path, not just the final component. When parent creation is authorized, the Unix
/// path creates/opens every parent directory via `mkdirat`/`openat(O_DIRECTORY|O_NOFOLLOW)`; resume
/// and confirmation use the same walk without creation. New sidecars use exclusive creation, so an
/// existing receive generation cannot be silently reused or truncated. The target opens no-follow,
/// rejecting symlinks, FIFOs, devices, and other non-regular targets. Windows performs the same
/// parent-relative walk with `NtCreateFile` + `OBJECT_ATTRIBUTES.RootDirectory` (see the
/// `nt_nofollow` module above), rejecting NTFS junctions and symlinks on every component. Both close
/// the intermediate-directory race documented in HARDENING_STATUS: a local user cannot swap a
/// parent directory for a reparse point between validation and the peer's write.
#[derive(Clone, Copy)]
enum ReceiveFileCreation {
    Existing,
    OpenOrCreate,
    CreateNew,
}

#[cfg(any(test, not(unix)))]
fn open_recv_file_no_follow_std(
    path: &Path,
    truncate: bool,
    creation: ReceiveFileCreation,
    create_parent: bool,
    readable: bool,
) -> std::io::Result<std::fs::File> {
    let file = {
        #[cfg(unix)]
        {
            let parent = open_parent_dir_no_follow(
                path.parent().unwrap_or_else(|| Path::new(".")),
                create_parent,
            )?;
            let name = cstring_file_name(path)?;
            let access = if readable {
                RegularFileAccess::ReadWrite
            } else {
                RegularFileAccess::Write
            };
            open_regular_child_no_follow(&parent, &name, access, creation)
        }

        #[cfg(windows)]
        {
            nt_nofollow::open_recv_write(path, creation, create_parent, readable)
        }

        #[cfg(all(not(unix), not(windows)))]
        {
            let mut opts = std::fs::OpenOptions::new();
            opts.write(true).read(readable).truncate(false);
            match creation {
                ReceiveFileCreation::Existing => {}
                ReceiveFileCreation::OpenOrCreate => {
                    opts.create(true);
                }
                ReceiveFileCreation::CreateNew => {
                    opts.create_new(true);
                }
            }
            opts.open(path)
        }
    }?;
    if let Err(error) = validate_recv_file_authority(&file) {
        if matches!(creation, ReceiveFileCreation::CreateNew) {
            if let Err(cleanup_error) = remove_open_recv_file_no_follow(path, &file) {
                return Err(std::io::Error::new(
                    error.kind(),
                    format!("{error}; newly created receive artifact cleanup failed: {cleanup_error}"),
                ));
            }
        }
        return Err(error);
    }
    if truncate {
        file.set_len(0)?;
    }
    Ok(file)
}

fn validate_recv_file_authority(file: &std::fs::File) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;

        let metadata = file.metadata()?;
        if metadata.uid() != unsafe { crate::libc::geteuid() as u32 } {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "receive artifact is not owned by the receiving process identity",
            ));
        }
        if metadata.nlink() != 1 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "receive artifact must have exactly one filesystem link",
            ));
        }
        if metadata.mode() & 0o7022 != 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "receive artifact has unsafe write permissions or special mode bits",
            ));
        }
        return Ok(());
    }

    #[cfg(windows)]
    {
        nt_nofollow::validate_recv_file_authority(file)
    }

    #[cfg(all(not(unix), not(windows)))]
    {
        let _ = file;
        Ok(())
    }
}

#[cfg(test)]
fn open_recv_write_no_follow_std(path: &Path, truncate: bool) -> std::io::Result<std::fs::File> {
    open_recv_file_no_follow_std(
        path,
        truncate,
        ReceiveFileCreation::OpenOrCreate,
        true,
        false,
    )
}

#[cfg(unix)]
fn unlink_recv_child_no_follow(parent_fd: i32, name: &std::ffi::CStr) -> std::io::Result<()> {
    let rc = unsafe { crate::libc::unlinkat(parent_fd, name.as_ptr(), 0) };
    if rc == 0 {
        return Ok(());
    }
    let err = std::io::Error::last_os_error();
    if err.kind() == std::io::ErrorKind::NotFound {
        Ok(())
    } else {
        Err(err)
    }
}

#[cfg(unix)]
fn ensure_recv_child_matches_open_file(
    parent: &std::fs::File,
    name: &std::ffi::CStr,
    file: &std::fs::File,
) -> std::io::Result<()> {
    use std::os::unix::{fs::MetadataExt, io::AsRawFd};
    let named = fstatat_regular_no_follow(parent.as_raw_fd(), name)?
        .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))?;
    let opened = file.metadata()?;
    if named.st_dev as u64 != opened.dev() || named.st_ino as u64 != opened.ino() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "receive artifact generation changed while its lease was held",
        ));
    }
    Ok(())
}

#[cfg(unix)]
fn remove_recv_child_at(
    parent: &std::fs::File,
    name: &std::ffi::CStr,
    file: &std::fs::File,
) -> std::io::Result<()> {
    use std::os::unix::{fs::MetadataExt, io::AsRawFd};
    match ensure_recv_child_matches_open_file(parent, name, file) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound
            && file.metadata()?.nlink() == 0 => return Ok(()),
        Err(error) => return Err(error),
    }
    unlink_recv_child_no_follow(parent.as_raw_fd(), name)?;
    let still_linked = file.metadata()?.nlink() != 0;
    // NFS keeps an open file under another name until it is closed. That is no other link.
    #[cfg(target_os = "linux")]
    let still_linked = still_linked && receive_namespace::unlinks_open_files(parent)?;
    if still_linked || fstatat_regular_no_follow(parent.as_raw_fd(), name)?.is_some() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "receive artifact removal is uncertain because its name or retained object is still linked",
        ));
    }
    Ok(())
}

#[cfg(windows)]
fn ensure_recv_path_matches_open_file(path: &Path, file: &std::fs::File) -> std::io::Result<()> {
    nt_nofollow::ensure_recv_path_matches_open_file(path, file)
}

#[cfg(any(test, not(unix)))]
fn remove_open_recv_file_no_follow(path: &Path, file: &std::fs::File) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        let parent =
            open_parent_dir_no_follow(path.parent().unwrap_or_else(|| Path::new(".")), false)?;
        return remove_recv_child_at(&parent, &cstring_file_name(path)?, file);
    }

    #[cfg(windows)]
    {
        let _ = path;
        return nt_nofollow::delete_open_recv_file(file);
    }

    #[cfg(all(not(unix), not(windows)))]
    {
        let _ = file;
        std::fs::remove_file(path)
    }
}

fn remove_receive_artifacts_and_sync_parent(
    lease: &ReceivePathLease,
    artifacts: &[(&Path, &std::fs::File)],
) -> std::io::Result<()> {
    let mut first_error = None;
    for (path, file) in artifacts {
        #[cfg(unix)]
        let result = lease.artifact_at(path).and_then(|(parent, name)| {
            remove_recv_child_at(parent, &name, file)?;
            // The payload may be named in the destination instead.
            if std::ptr::eq(parent, &lease.parent) { Ok(()) } else { sync_recv_directory(parent) }
        });
        #[cfg(not(unix))]
        let result = remove_open_recv_file_no_follow(path, file);
        if let Err(error) = result {
            if first_error.is_none() {
                first_error = Some(error);
            } else {
                log::warn!(
                    "additional receive cleanup failure for {}: {}",
                    path.display(),
                    error
                );
            }
        }
    }

    // Persist every namespace removal that did succeed, even when another exact artifact could
    // not be removed. Only a fully successful barrier permits retirement of the stable lock name.
    #[cfg(unix)]
    if let Err(error) = sync_recv_directory(&lease.parent) {
        if first_error.is_none() {
            first_error = Some(error);
        } else {
            log::warn!(
                "additional receive cleanup directory synchronization failure for {}: {}",
                lease.path.display(),
                error
            );
        }
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    if let Some((_, file)) = artifacts.first() {
        if let Err(error) = sync_recv_regular_file(file) {
            if first_error.is_none() {
                first_error = Some(error);
            } else {
                log::warn!(
                    "additional receive cleanup full-storage synchronization failure for {}: {}",
                    lease.path.display(),
                    error
                );
            }
        }
    }

    match first_error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

fn visible_receive_commit_durability_error(error: std::io::Error) -> std::io::Error {
    std::io::Error::new(
        error.kind(),
        format!(
            "received file is visible, but commit durability is uncertain because the final namespace synchronization failed: {error}"
        ),
    )
}

#[cfg(unix)]
fn finish_recv_write_at(
    lease: &ReceivePathLease,
    path: &Path,
    download_file: &std::fs::File,
    digest_file: &std::fs::File,
    modified_time: u64,
    published: &mut bool,
) -> std::io::Result<()> {
    use std::os::unix::io::AsRawFd;
    if *published {
        return Err(io_invalid_input("receive generation is already published"));
    }
    let mtime = checked_file_mtime(modified_time)?;
    let destination = lease.destination_parent();
    let final_name = cstring_file_name(path)?;
    let (payload_parent, download_name) = lease.artifact_at(&recv_sidecar_path(path, ".download"))?;
    let (digest_parent, digest_name) = lease.artifact_at(&recv_sidecar_path(path, ".digest"))?;
    ensure_recv_child_matches_open_file(payload_parent, &download_name, download_file)?;
    filetime::set_file_handle_times(download_file, None, Some(mtime))?;
    sync_recv_regular_file(download_file)?;
    remove_recv_child_at(digest_parent, &digest_name, digest_file)?;
    if unsafe {
        crate::libc::renameat(
            payload_parent.as_raw_fd(), download_name.as_ptr(),
            destination.as_raw_fd(), final_name.as_ptr(),
        )
    } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // The rename moved whatever had the staged name at that moment. Only the received object counts.
    ensure_recv_child_matches_open_file(destination, &final_name, download_file).map_err(|error| {
        std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!(
                "another process exchanged the received file while it was being saved; it was not \
                 saved, and the previous file may be gone: {error}"
            ),
        )
    })?;
    *published = true;
    lease.sync_publication_directories().map_err(visible_receive_commit_durability_error)?;
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    sync_recv_regular_file(download_file).map_err(visible_receive_commit_durability_error)?;
    Ok(())
}

#[cfg(not(unix))]
fn finish_recv_write_no_follow(
    path: &Path,
    download_file: &std::fs::File,
    digest_file: &std::fs::File,
    modified_time: u64,
    published: &mut bool,
) -> std::io::Result<()> {
    if *published {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "receive generation is already published",
        ));
    }
    let mtime = checked_file_mtime(modified_time)?;
    #[cfg(windows)]
    {
        nt_nofollow::finish_recv_write(path, download_file, digest_file, mtime, published)
    }

    #[cfg(all(not(unix), not(windows)))]
    {
        let download_path = recv_sidecar_path(path, ".download");
        let digest_path = recv_sidecar_path(path, ".digest");
        filetime::set_file_handle_times(download_file, None, Some(mtime))?;
        sync_recv_regular_file(download_file)?;
        remove_open_recv_file_no_follow(&digest_path, digest_file)?;
        std::fs::rename(download_path, path)?;
        *published = true;
        sync_recv_regular_file(download_file).map_err(visible_receive_commit_durability_error)?;
        Ok(())
    }
}

/// Read-only destination inspection does not require ownership of an existing user file.
#[cfg(not(unix))]
fn open_recv_inspection_file_no_follow(path: &Path) -> std::io::Result<std::fs::File> {
    #[cfg(windows)]
    {
        nt_nofollow::open_recv_inspection(path)
    }
    #[cfg(not(windows))]
    {
        std::fs::File::open(path)
    }
}

fn acquire_receive_path_lock(file: &std::fs::File) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;

        if unsafe {
            crate::libc::flock(
                file.as_raw_fd(),
                crate::libc::LOCK_EX | crate::libc::LOCK_NB,
            )
        } == 0
        {
            return Ok(());
        }
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(crate::libc::EWOULDBLOCK)
            || err.raw_os_error() == Some(crate::libc::EAGAIN)
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "another receive job owns this destination",
            ));
        }
        return Err(err);
    }

    #[cfg(windows)]
    {
        use std::{mem::zeroed, os::windows::io::AsRawHandle};
        use winapi::um::{
            fileapi::LockFileEx,
            minwinbase::{LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY, OVERLAPPED},
            winnt::HANDLE,
        };

        let mut overlapped: OVERLAPPED = unsafe { zeroed() };
        if unsafe {
            LockFileEx(
                file.as_raw_handle() as HANDLE,
                LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
                0,
                u32::MAX,
                u32::MAX,
                &mut overlapped,
            )
        } != 0
        {
            return Ok(());
        }
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(winapi::shared::winerror::ERROR_LOCK_VIOLATION as i32) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "another receive job owns this destination",
            ));
        }
        return Err(err);
    }

    #[cfg(all(not(unix), not(windows)))]
    {
        let _ = file;
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "receive destination leases are unsupported on this platform",
        ))
    }
}

fn release_receive_path_lock(file: &std::fs::File) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;

        if unsafe { crate::libc::flock(file.as_raw_fd(), crate::libc::LOCK_UN) } == 0 {
            return Ok(());
        }
        return Err(std::io::Error::last_os_error());
    }

    #[cfg(windows)]
    {
        use std::{mem::zeroed, os::windows::io::AsRawHandle};
        use winapi::um::{fileapi::UnlockFileEx, minwinbase::OVERLAPPED, winnt::HANDLE};

        let mut overlapped: OVERLAPPED = unsafe { zeroed() };
        if unsafe {
            UnlockFileEx(
                file.as_raw_handle() as HANDLE,
                0,
                u32::MAX,
                u32::MAX,
                &mut overlapped,
            )
        } != 0
        {
            return Ok(());
        }
        return Err(std::io::Error::last_os_error());
    }

    #[cfg(all(not(unix), not(windows)))]
    {
        let _ = file;
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum ReceiveOwnedArtifact {
    Payload,
    Digest,
}

impl ReceiveOwnedArtifact {
    fn validate(self, file: &std::fs::File) -> std::io::Result<()> {
        validate_recv_file_authority(file)?;
        #[cfg(unix)]
        if matches!(self, Self::Payload) {
            use std::os::unix::fs::MetadataExt;
            if file.metadata()?.mode() & 0o077 != 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "receive payload must have private permissions",
                ));
            }
        }
        Ok(())
    }
}

#[derive(Debug)]
struct ReceivePathLease {
    path: PathBuf,
    file: std::fs::File,
    #[cfg(unix)]
    parent: std::fs::File,
    #[cfg(target_os = "linux")]
    namespace: receive_namespace::ReceiveNamespace,
    retired: bool,
}

impl ReceivePathLease {
    fn acquire(final_path: &Path, create_parent: bool) -> std::io::Result<Self> {
        refuse_reserved_names(final_path)?;
        #[cfg(unix)]
        let path = recv_sidecar_path(final_path, ".download.lock");
        #[cfg(unix)]
        let parent = open_parent_dir_no_follow(
            path.parent().unwrap_or_else(|| Path::new(".")), create_parent,
        )?;
        #[cfg(target_os = "linux")]
        let namespace = receive_namespace::ReceiveNamespace::acquire(parent, &cstring_file_name(final_path)?)
            .map_err(|error| {
                // Only the destination-parent walk above may mean an absent destination.
                // A missing coordination/staging object is an admission failure.
                if error.kind() == std::io::ErrorKind::NotFound {
                    std::io::Error::new(std::io::ErrorKind::PermissionDenied,
                        format!("receive staging namespace disappeared during admission: {error}"))
                } else { error }
            })?;
        Self::from_admission(final_path,
            #[cfg(target_os = "linux")] namespace,
            #[cfg(all(unix, not(target_os = "linux")))] parent,
            #[cfg(not(unix))] create_parent,
        )
    }

    fn from_admission(
        final_path: &Path,
        #[cfg(target_os = "linux")] namespace: receive_namespace::ReceiveNamespace,
        #[cfg(all(unix, not(target_os = "linux")))] parent: std::fs::File,
        #[cfg(not(unix))] create_parent: bool,
    ) -> std::io::Result<Self> {
        let path = recv_sidecar_path(final_path, ".download.lock");
        #[cfg(target_os = "linux")]
        let (parent, file) = {
            let admitted = (|| -> std::io::Result<_> {
                let parent = namespace.artifacts.try_clone()?;
                let name = receive_namespace::ReceiveNamespace::artifact_name(".download.lock")?;
                let file = open_regular_child_no_follow(
                    &parent, &name, RegularFileAccess::Write, ReceiveFileCreation::OpenOrCreate,
                )?;
                validate_recv_file_authority(&file)?;
                acquire_receive_path_lock(&file)?;
                Ok((parent, file))
            })();
            match admitted {
                Ok(admitted) => admitted,
                Err(error) => {
                    // No exclusive lease was acquired. Retire only empty namespace
                    // state, preserving any existing lease and resumable artifacts.
                    return match namespace.retire(|| Ok(())) {
                        Ok(()) => Err(error),
                        Err(cleanup) => Err(std::io::Error::new(error.kind(),
                            format!("{error}; receive lease admission cleanup failed: {cleanup}"))),
                    };
                }
            }
        };
        #[cfg(all(unix, not(target_os = "linux")))]
        let file = {
            let name = cstring_file_name(&path)?;
            let file = open_regular_child_no_follow(
                &parent, &name, RegularFileAccess::Write, ReceiveFileCreation::OpenOrCreate,
            )?;
            validate_recv_file_authority(&file)?;
            file
        };
        #[cfg(not(unix))]
        let file = open_recv_file_no_follow_std(
            &path, false, ReceiveFileCreation::OpenOrCreate, create_parent, false,
        )?;
        #[cfg(not(target_os = "linux"))]
        acquire_receive_path_lock(&file)?;
        let mut lease = Self {
            path, file, retired: false,
            #[cfg(unix)]
            parent,
            #[cfg(target_os = "linux")]
            namespace,
        };
        let prepared = (|| -> std::io::Result<()> {
            #[cfg(unix)]
            ensure_recv_child_matches_open_file(&lease.parent,
                &lease.artifact_at(&lease.path)?.1, &lease.file)?;
            #[cfg(windows)]
            ensure_recv_path_matches_open_file(&lease.path, &lease.file)?;
            sync_recv_regular_file(&lease.file)?;
            #[cfg(unix)]
            sync_recv_directory(&lease.parent)?;
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            sync_recv_regular_file(&lease.file)?;
            #[cfg(target_os = "linux")]
            {
                // Only the exclusive per-file lease may retire interrupted preparation.
                lease.namespace.retire_digest_preparation()?;
                lease.namespace.complete_enrollment()?;
            }
            Ok(())
        })();
        if let Err(error) = prepared {
            #[cfg(target_os = "linux")]
            if let Err(cleanup) = lease.retire() {
                return Err(std::io::Error::new(error.kind(),
                    format!("{error}; receive lease preparation cleanup failed: {cleanup}")));
            }
            return Err(error);
        }
        Ok(lease)
    }

    /// The directory and the name of a lease, payload or digest.
    #[cfg(unix)]
    fn artifact_at(&self, path: &Path) -> std::io::Result<(&std::fs::File, std::ffi::CString)> {
        if path.parent() != self.path.parent() {
            return Err(io_invalid_input("receive artifact belongs to a different parent"));
        }
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::ffi::OsStrExt;
            let lease = cstring_file_name(&self.path)?;
            let base = lease.to_bytes().strip_suffix(b".download.lock")
                .ok_or_else(|| io_invalid_input("receive lease has no destination name"))?;
            let child = path.file_name().ok_or_else(|| io_invalid_input("receive artifact has no name"))?;
            let suffix = child.as_bytes().strip_prefix(base)
                .and_then(|bytes| std::str::from_utf8(bytes).ok())
                .ok_or_else(|| io_invalid_input("receive artifact belongs to a different destination"))?;
            if suffix == ".download" {
                return self.namespace.payload_at();
            }
            Ok((&self.parent, receive_namespace::ReceiveNamespace::artifact_name(suffix)?))
        }
        #[cfg(not(target_os = "linux"))]
        Ok((&self.parent, cstring_file_name(path)?))
    }

    /// Remembers which file a dead receiver would leave without a digest.
    #[cfg(target_os = "linux")]
    fn record_payload(&self, payload: &std::fs::File) -> std::io::Result<()> {
        use std::os::unix::fs::{FileExt, MetadataExt};
        self.file.set_len(0)?;
        self.file.write_all_at(payload.metadata()?.ino().to_string().as_bytes(), 0)
    }

    #[cfg(unix)]
    fn destination_parent(&self) -> &std::fs::File {
        #[cfg(target_os = "linux")]
        { &self.namespace.destination }
        #[cfg(not(target_os = "linux"))]
        { &self.parent }
    }

    #[cfg(unix)]
    fn sync_publication_directories(&self) -> std::io::Result<()> {
        let destination = sync_recv_directory(self.destination_parent());
        #[cfg(target_os = "linux")]
        {
            let staging = sync_recv_directory(&self.parent);
            match (destination, staging) {
                (Ok(()), result) | (result, Ok(())) => result,
                (Err(error), Err(staging)) => Err(std::io::Error::new(error.kind(),
                    format!("{error}; receive staging directory sync failed: {staging}"))),
            }
        }
        #[cfg(not(target_os = "linux"))]
        destination
    }

    fn open_receive_file(
        &self,
        path: &Path,
        creation: ReceiveFileCreation,
        artifact: ReceiveOwnedArtifact,
    ) -> std::io::Result<std::fs::File> {
        // Resume content verification reads the exact owned payload before admitting writes.
        #[cfg(unix)]
        {
            #[cfg(target_os = "linux")]
            if matches!((artifact, creation), (ReceiveOwnedArtifact::Payload, ReceiveFileCreation::Existing)) {
                if let Some(payload) = self.namespace.open_payload_in_destination()? {
                    return Ok(payload);
                }
            }
            let (parent, name) = self.artifact_at(path)?;
            let access = RegularFileAccess::ReadWrite;
            let file = open_regular_child_no_follow(parent, &name, access, creation)?;
            if let Err(error) = artifact.validate(&file) {
                if matches!(creation, ReceiveFileCreation::CreateNew) {
                    let cleanup = remove_recv_child_at(parent, &name, &file)
                        .and_then(|()| sync_recv_directory(parent));
                    if let Err(cleanup_error) = cleanup {
                        return Err(std::io::Error::new(error.kind(), format!(
                            "{error}; newly created receive artifact cleanup failed: {cleanup_error}"
                        )));
                    }
                }
                return Err(error);
            }
            Ok(file)
        }
        #[cfg(not(unix))]
        {
            open_recv_file_no_follow_std(path, false, creation, false, true)
        }
    }

    fn create_payload(&self, final_path: &Path) -> std::io::Result<std::fs::File> {
        #[cfg(target_os = "linux")]
        let created = self.namespace.create_payload()?;
        #[cfg(not(target_os = "linux"))]
        let created = None;
        match created {
            Some(payload) => Ok(payload),
            None => self.open_receive_file(
                &recv_sidecar_path(final_path, ".download"),
                ReceiveFileCreation::CreateNew,
                ReceiveOwnedArtifact::Payload,
            ),
        }
    }

    fn open_inspection_file(
        &self,
        path: &Path,
        artifact: Option<ReceiveOwnedArtifact>,
    ) -> std::io::Result<std::fs::File> {
        #[cfg(target_os = "linux")]
        if matches!(artifact, Some(ReceiveOwnedArtifact::Payload)) {
            if let Some(payload) = self.namespace.open_payload_in_destination()? {
                return Ok(payload);
            }
        }
        #[cfg(unix)]
        let file = {
            if path.parent() != self.path.parent() {
                return Err(io_invalid_input("receive inspection belongs to a different parent"));
            }
            let (parent, name) = if artifact.is_some() {
                self.artifact_at(path)?
            } else {
                (self.destination_parent(), cstring_file_name(path)?)
            };
            open_regular_child_no_follow(parent, &name, RegularFileAccess::Read,
                ReceiveFileCreation::Existing)?
        };
        #[cfg(not(unix))]
        let file = open_recv_inspection_file_no_follow(path)?;
        if let Some(artifact) = artifact {
            artifact.validate(&file)?;
        }
        Ok(file)
    }

    fn read_sidecar(&self, path: &Path, max_bytes: u64) -> std::io::Result<String> {
        #[cfg(windows)]
        {
            nt_nofollow::read_recv_sidecar(path, max_bytes)
        }
        #[cfg(not(windows))]
        {
            use std::io::Read;
            let file = self.open_inspection_file(path, Some(ReceiveOwnedArtifact::Digest))?;
            let mut content = String::new();
            file.take(max_bytes.saturating_add(1)).read_to_string(&mut content)?;
            if content.len() as u64 > max_bytes {
                return Err(io_invalid_input("receive sidecar is too large"));
            }
            Ok(content)
        }
    }

    fn retire(&mut self) -> std::io::Result<()> {
        if self.retired { return Ok(()); }
        #[cfg(target_os = "linux")]
        let result = self.namespace.retire(|| {
            use std::os::unix::fs::MetadataExt;
            // A retry must never remove a later lease after this lease was already unlinked.
            if self.file.metadata()?.nlink() == 0 { return sync_recv_directory(&self.parent); }
            remove_receive_artifacts_and_sync_parent(self, &[(&self.path, &self.file)])
        });
        #[cfg(not(target_os = "linux"))]
        let result = remove_receive_artifacts_and_sync_parent(self, &[(&self.path, &self.file)]);
        if result.is_ok() { self.retired = true; }
        result
    }
}

impl Drop for ReceivePathLease {
    fn drop(&mut self) {
        if let Err(err) = release_receive_path_lock(&self.file) {
            log::warn!(
                "cannot release receive destination lease {}: {}",
                self.path.display(),
                err
            );
        }
    }
}

fn validate_resume_file_length(available: u64, expected_size: u64) -> ResultType<()> {
    if available > expected_size {
        bail!(
            "resume file length {} exceeds declared file size {}",
            available,
            expected_size
        );
    }
    Ok(())
}

#[derive(Debug)]
struct ReceiveWriteClaim {
    final_path: PathBuf,
    download_file: std::fs::File,
    digest_file: std::fs::File,
    published: bool,
    cleanup_on_drop: ReceiveClaimCleanup,
    _lease: ReceivePathLease,
}

#[derive(Clone, Copy, Debug)]
enum ReceiveClaimCleanup {
    Artifacts,
    Lease,
    None,
}

impl ReceiveWriteClaim {
    fn start_new(final_path: PathBuf, digest: FileDigest) -> ResultType<(std::fs::File, Self)> {
        let lease = ReceivePathLease::acquire(&final_path, true)?;
        Self::create_in_lease(final_path, digest, lease)
    }

    #[cfg(target_os = "linux")]
    fn restart(final_path: PathBuf, digest: FileDigest) -> ResultType<(std::fs::File, Self)> {
        use std::io::Read;

        let mut lease = ReceivePathLease::acquire(&final_path, true)?;
        let download_path = recv_sidecar_path(&final_path, ".download");
        let digest_path = recv_sidecar_path(&final_path, ".digest");
        let admitted = (|| -> ResultType<_> {
            let open = |path: &Path, artifact| {
                match lease.open_inspection_file(path, Some(artifact)) {
                    Ok(file) => Ok(Some(file)),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
                    Err(error) => Err(error),
                }
            };
            let payload = open(&download_path, ReceiveOwnedArtifact::Payload)?;
            let mut resume = open(&digest_path, ReceiveOwnedArtifact::Digest)?;
            if let Some(file) = resume.as_mut() {
                let mut content = String::new();
                file.take(4097).read_to_string(&mut content)?;
                if content.len() > 4096 { bail!("resume digest is too large"); }
                let _: FileDigest = serde_json::from_str(&content)?;
            }
            Ok((payload, resume))
        })();
        let (payload, resume) = match admitted {
            Ok(artifacts) => artifacts,
            Err(error) => return match lease.retire() {
                Ok(()) => Err(error),
                Err(cleanup) => Err(anyhow!("{error}; receive restart lease cleanup failed: {cleanup}")),
            },
        };
        // Explicit restart owns the destination lease throughout old-generation
        // retirement and new exclusive creation. Linux's private namespace keeps
        // these names out of the destination owner's mutation authority.
        match (payload.as_ref(), resume.as_ref()) {
            (Some(payload), Some(resume)) => remove_receive_artifacts_and_sync_parent(
                &lease, &[(&digest_path, resume), (&download_path, payload)]),
            (Some(payload), None) => remove_receive_artifacts_and_sync_parent(
                &lease, &[(&download_path, payload)]),
            (None, Some(resume)) => remove_receive_artifacts_and_sync_parent(
                &lease, &[(&digest_path, resume)]),
            (None, None) => Ok(()),
        }?;
        drop((payload, resume));
        lease.namespace.forget_payload()?;
        Self::create_in_lease(final_path, digest, lease)
    }

    fn create_in_lease(
        final_path: PathBuf,
        digest: FileDigest,
        mut lease: ReceivePathLease,
    ) -> ResultType<(std::fs::File, Self)> {
        use std::io::Write;

        let download_path = recv_sidecar_path(&final_path, ".download");
        #[cfg(target_os = "linux")]
        let mut digest_path = recv_sidecar_path(&final_path, ".digest.tmp");
        #[cfg(not(target_os = "linux"))]
        let digest_path = recv_sidecar_path(&final_path, ".digest");
        #[cfg(target_os = "linux")]
        let digest_artifact = ReceiveOwnedArtifact::Payload;
        #[cfg(not(target_os = "linux"))]
        let digest_artifact = ReceiveOwnedArtifact::Digest;
        let download_file =
            match lease.create_payload(&final_path) {
                Ok(file) => file,
                Err(err) => {
                    if let Err(cleanup_err) = lease.retire() {
                        return Err(anyhow!(
                            "{err}; receive destination lease cleanup failed: {cleanup_err}"
                        ));
                    }
                    return Err(err.into());
                }
            };
        let mut digest_file =
            match lease.open_receive_file(&digest_path, ReceiveFileCreation::CreateNew, digest_artifact) {
                Ok(file) => file,
                Err(err) => {
                    let cleanup_result = remove_receive_artifacts_and_sync_parent(
                        &lease,
                        &[(&download_path, &download_file)],
                    );
                    match cleanup_result.and_then(|()| lease.retire()) {
                        Ok(()) => {}
                        Err(cleanup_err) => {
                            return Err(anyhow!(
                                "{err}; partial receive setup cleanup failed: {cleanup_err}"
                            ));
                        }
                    }
                    return Err(err.into());
                }
            };
        let prepared = (|| -> ResultType<_> {
            #[cfg(target_os = "linux")]
            lease.record_payload(&download_file)?;
            sync_recv_regular_file(&download_file)?;
            digest_file.write_all(json!(digest).to_string().as_bytes())?;
            sync_recv_regular_file(&digest_file)?;
            #[cfg(target_os = "linux")]
            {
                // A published digest always contains complete, synchronized metadata.
                // Track its actual name immediately after rename for exact error cleanup.
                let (_, temporary) = lease.artifact_at(&digest_path)?;
                let published_path = recv_sidecar_path(&final_path, ".digest");
                let (_, published) = lease.artifact_at(&published_path)?;
                ensure_recv_child_matches_open_file(&lease.parent, &temporary, &digest_file)?;
                unix_rename_no_replace(&lease.parent, &temporary, &published)?;
                digest_path = published_path;
                ensure_recv_child_matches_open_file(&lease.parent, &published, &digest_file)?;
            }
            #[cfg(unix)]
            sync_recv_directory(&lease.parent)?;
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            sync_recv_regular_file(&digest_file)?;
            Ok(download_file.try_clone()?)
        })();
        let stream_file = match prepared {
            Ok(file) => file,
            Err(err) => {
                let cleanup_result = remove_receive_artifacts_and_sync_parent(
                    &lease,
                    &[
                        (&digest_path, &digest_file),
                        (&download_path, &download_file),
                    ],
                );
                match cleanup_result.and_then(|()| lease.retire()) {
                    Ok(()) => {}
                    Err(cleanup_err) => {
                        return Err(anyhow!(
                            "{err}; partial receive setup cleanup failed: {cleanup_err}"
                        ));
                    }
                }
                return Err(err);
            }
        };
        // If the awaiting task disappears, Tokio drops this result. Close the stream before
        // the claim's drop cleanup, which is required to unlink open sidecars on Windows.
        Ok((
            stream_file,
            Self {
                final_path,
                download_file,
                digest_file,
                published: false,
                cleanup_on_drop: ReceiveClaimCleanup::Artifacts,
                _lease: lease,
            },
        ))
    }

    fn prepare_resume(
        final_path: PathBuf,
        expected_digest: FileDigest,
        expected_size: u64,
        offset: u64,
    ) -> ResultType<(std::fs::File, Self)> {
        use std::io::{Read, Seek};

        let mut lease = ReceivePathLease::acquire(&final_path, false)?;
        let admitted = (|| -> ResultType<_> {
            let download_path = recv_sidecar_path(&final_path, ".download");
            let digest_path = recv_sidecar_path(&final_path, ".digest");
            let mut digest_file =
                lease.open_receive_file(&digest_path, ReceiveFileCreation::Existing, ReceiveOwnedArtifact::Digest)?;
            let mut content = String::new();
            (&mut digest_file).take(4097).read_to_string(&mut content)?;
            if content.len() > 4096 {
                bail!("resume digest is too large");
            }
            let stored_digest: FileDigest = serde_json::from_str(&content)?;
            if stored_digest != expected_digest {
                bail!("resume digest does not match the active transfer");
            }
            let download_file =
                lease.open_receive_file(&download_path, ReceiveFileCreation::Existing, ReceiveOwnedArtifact::Payload)?;
            let available = download_file.metadata()?.len();
            validate_resume_file_length(available, expected_size)?;
            if offset > available {
                bail!(
                    "confirmed offset {} exceeds file length {}",
                    offset,
                    available
                );
            }
            #[cfg(target_os = "linux")]
            lease.record_payload(&download_file)?;
            let mut stream_file = download_file.try_clone()?;
            stream_file.seek(std::io::SeekFrom::Start(offset))?;
            Ok((download_file, digest_file, stream_file))
        })();
        match admitted {
            Ok((download_file, digest_file, stream_file)) => Ok((
                stream_file,
                Self {
                    final_path,
                    download_file,
                    digest_file,
                    published: false,
                    cleanup_on_drop: ReceiveClaimCleanup::Lease,
                    _lease: lease,
                },
            )),
            Err(error) => match lease.retire() {
                Ok(()) => Err(error),
                Err(cleanup_error) => Err(anyhow!(
                    "{error}; receive resume lease cleanup failed: {cleanup_error}"
                )),
            },
        }
    }

    fn finish(&mut self, expected_size: u64, modified_time: u64) -> std::io::Result<()> {
        ReceiveOwnedArtifact::Payload.validate(&self.download_file)?;
        ReceiveOwnedArtifact::Digest.validate(&self.digest_file)?;
        let actual_size = self.download_file.metadata()?.len();
        if actual_size != expected_size {
            return Err(io_invalid_input(format!(
                "received file has {actual_size} bytes, expected {expected_size}"
            )));
        }
        #[cfg(unix)]
        let result = finish_recv_write_at(
            &self._lease,
            &self.final_path,
            &self.download_file,
            &self.digest_file,
            modified_time,
            &mut self.published,
        );
        #[cfg(not(unix))]
        let result = finish_recv_write_no_follow(
            &self.final_path,
            &self.download_file,
            &self.digest_file,
            modified_time,
            &mut self.published,
        );
        if result.is_ok() {
            self._lease.retire()?;
            self.cleanup_on_drop = ReceiveClaimCleanup::None;
        }
        result
    }

    fn cleanup(mut self) -> std::io::Result<()> {
        // The caller reports this attempt's exact result. Drop is only the fallback for a
        // claim whose owning async task disappeared before it could request cleanup.
        let pending = matches!(self.cleanup_on_drop, ReceiveClaimCleanup::Lease);
        self.cleanup_on_drop = ReceiveClaimCleanup::None;
        if pending {
            self._lease.retire()
        } else {
            self.retire()
        }
    }

    fn retire(&mut self) -> std::io::Result<()> {
        if self.published {
            #[cfg(unix)]
            self._lease.sync_publication_directories()?;
            sync_recv_regular_file(&self.download_file)?;
            self._lease.retire()?;
            return Ok(());
        }

        let digest_path = recv_sidecar_path(&self.final_path, ".digest");
        let download_path = recv_sidecar_path(&self.final_path, ".download");
        remove_receive_artifacts_and_sync_parent(
            &self._lease,
            &[
                (&digest_path, &self.digest_file),
                (&download_path, &self.download_file),
            ],
        )?;
        self._lease.retire()?;
        Ok(())
    }
}

impl Drop for ReceiveWriteClaim {
    fn drop(&mut self) {
        let result = match self.cleanup_on_drop {
            ReceiveClaimCleanup::Artifacts => self.retire(),
            ReceiveClaimCleanup::Lease => self._lease.retire(),
            ReceiveClaimCleanup::None => Ok(()),
        };
        if let Err(error) = result {
            log::error!(
                "failed to retire abandoned receive claim {}: {}",
                self.final_path.display(), error
            );
        }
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
                bail!("resume prefix differs from the current source");
            }
            prefix = Some(proof);
            if role == TransferRole::Send { sent_hash = Some(hash.clone()); }
        }
    }
    if cancelled.is_some_and(|flag| flag.load(Ordering::Acquire)) {
        bail!("resume verification cancelled");
    }
    let content = if role == TransferRole::Send {
        if file.read(&mut buffer[..1]).await? != 0 {
            bail!("resume source exceeds the declared file size");
        }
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
        Self::new_read_with_budget(
            id,
            r#type,
            remote,
            path,
            file_num,
            show_hidden,
            is_remote,
            enable_overwrite_detection,
            FileEnumerationBudget::for_max_entries(DEFAULT_FILE_TRANSFER_MAX_FILES),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new_read_with_budget(
        id: i32,
        r#type: JobType,
        remote: String,
        path: PathBuf,
        file_num: i32,
        show_hidden: bool,
        is_remote: bool,
        enable_overwrite_detection: bool,
        budget: FileEnumerationBudget,
    ) -> ResultType<Self> {
        log::info!("new read File: {}", path.display());
        let source = path.to_str().ok_or(anyhow!("Invalid path"))?;
        let files = get_recursive_files_with_budget(source, show_hidden, budget)?;
        if file_num < 0 || file_num as usize > files.len() {
            bail!(
                "initial file number {} is outside the admitted file list ({} files)",
                file_num,
                files.len()
            );
        }
        let total_size = checked_file_total_size(&files)?;
        Ok(Self {
            id,
            r#type,
            remote,
            path,
            file_num,
            show_hidden,
            is_remote,
            files,
            files_admitted: true,
            total_size,
            enable_overwrite_detection,
            role: TransferRole::Send,
            ..Default::default()
        })
    }

    #[inline]
    pub fn files(&self) -> &Vec<FileEntry> {
        &self.files
    }

    #[inline]
    pub fn path(&self) -> &PathBuf {
        &self.path
    }

    #[inline]
    pub fn set_files(&mut self, files: Vec<FileEntry>) -> ResultType<()> {
        self.set_files_with_limit(files, DEFAULT_FILE_TRANSFER_MAX_FILES)
    }

    #[inline]
    pub fn set_files_with_limit(
        &mut self,
        files: Vec<FileEntry>,
        max_files: usize,
    ) -> ResultType<()> {
        if self.files_admitted {
            bail!("file list has already been admitted");
        }
        validate_transfer_file_list(Some(&self.path), &files, max_files)?;
        if self.file_num < 0 || self.file_num as usize > files.len() {
            bail!(
                "initial file number {} is outside the admitted file list ({} files)",
                self.file_num,
                files.len()
            );
        }
        self.total_size = checked_file_total_size(&files)?;
        self.files = files;
        self.files_admitted = true;
        Ok(())
    }

    /// Inspect the current or immediately succeeding receive file before publishing
    /// its digest cache. A completed predecessor remains committed if inspection fails.
    pub async fn inspect_receive_digest(
        &mut self,
        digest: &FileTransferDigest,
        is_resume: bool,
    ) -> ResultType<(DigestCheckResult, PathBuf)> {
        if digest.id != self.id {
            bail!("digest job {} does not match active job {}", digest.id, self.id);
        }
        if digest.file_num != self.file_num
            && self.file_num.checked_add(1) != Some(digest.file_num)
        {
            bail!(
                "digest file number {} does not match active file {}",
                digest.file_num, self.file_num
            );
        }
        let (size, modified) = (digest.file_size, digest.last_modified);
        if self.role != TransferRole::Receive {
            bail!("cannot admit an incoming digest into a send job");
        }
        let file = usize::try_from(digest.file_num)
            .ok()
            .and_then(|index| self.files.get(index))
            .ok_or_else(|| anyhow!("invalid digest file number {}", digest.file_num))?;
        if size != file.size {
            bail!(
                "receive digest size {} does not match listed file size {}",
                size,
                file.size
            );
        }
        let path = Self::join(&self.path, &file.name);
        if digest.file_num != self.file_num {
            // All incoming metadata is checked before publishing the previous
            // file. Its exact claim must complete before the next index exists.
            self.finish_current_write_file().await?;
            self.file_num = digest.file_num;
            self.set_file_confirmed(false);
            self.set_file_is_waiting(false);
        }
        let request = FileTransferDigest {
            id: digest.id,
            file_num: digest.file_num,
            file_size: digest.file_size,
            last_modified: digest.last_modified,
            ..Default::default()
        };
        let inspected = tokio::task::spawn_blocking(move || {
            inspect_write_destination(is_resume, &path, &request)
                .map(|result| (result, path))
        }).await??;
        self.digest = FileDigest { size, modified };
        Ok(inspected)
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

    fn resolve_entry_path(&self, base: &PathBuf, name: &str) -> Option<PathBuf> {
        if self.r#type == JobType::Generic {
            match join_validated_path(base, name) {
                Ok(path) => Some(path),
                Err(err) => {
                    log::error!("Invalid file name in transfer job {}: {}", self.id, err);
                    None
                }
            }
        } else {
            Some(Self::join(base, name))
        }
    }

    async fn finish_current_write_file(&mut self) -> ResultType<()> {
        let base = &self.path;
        if self.file_num < 0 || self.file_num as usize >= self.files.len() {
            bail!("invalid active write file number {}", self.file_num);
        }
        let entry = &self.files[self.file_num as usize];
        if self.receive_file_offset != entry.size {
            bail!(
                "received file {} has {} bytes, expected {}",
                self.file_num,
                self.receive_file_offset,
                entry.size
            );
        }
        let modified_time = entry.modified_time;
        let expected_size = entry.size;
        let path = self
            .resolve_entry_path(base, &entry.name)
            .ok_or_else(|| anyhow!("invalid receive-write path for file {}", self.file_num))?;
        if self
            .receive_write_claim
            .as_ref()
            .map(|claim| &claim.final_path)
            != Some(&path)
        {
            bail!(
                "write file {} does not own its receive artifact",
                self.file_num
            );
        }
        let mut file = self
            .data_stream
            .take()
            .ok_or_else(|| anyhow!("write file {} has no admitted data stream", self.file_num))?;
        file.flush().await?;
        file.sync_all().await?;
        drop(file);
        let claim = self
            .receive_write_claim
            .take()
            .ok_or_else(|| anyhow!("write file {} lost its receive claim", self.file_num))?;
        let (claim, result) = tokio::task::spawn_blocking(move || {
            let mut claim = claim;
            let result = claim.finish(expected_size, modified_time);
            (claim, result)
        })
        .await?;
        if let Err(err) = result {
            self.receive_write_claim = Some(claim);
            return Err(err.into());
        }
        drop(claim);
        self.receive_file_offset = 0;
        Ok(())
    }

    /// Commit the exact receive-write job after the sender's terminal `Done` index.
    ///
    /// The sender advances its file number after emitting the final (possibly empty) block, so an
    /// active stream must finish at `self.file_num + 1`, which must also end the admitted list.
    /// A job with no active stream is complete only when its current index is already the end
    /// of that list (an empty or skipped transfer). Even an empty list must have been admitted.
    /// Other terminal commands are incomplete or stale.
    pub async fn finalize_write(&mut self, done_file_num: i32) -> ResultType<()> {
        if self.role != TransferRole::Receive {
            bail!("cannot finalize a send job as a receive write");
        }
        if !self.files_admitted {
            bail!("cannot finalize a receive job before file-list admission");
        }
        if self.data_stream.is_some() {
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
            if done_file_num as usize != self.files.len() {
                bail!(
                    "terminal file number {} does not complete the admitted list of {} files",
                    done_file_num,
                    self.files.len()
                );
            }
            self.finish_current_write_file().await?;
            self.file_num = done_file_num;
            return Ok(());
        }

        if self.file_num < 0
            || self.file_num as usize != self.files.len()
            || done_file_num != self.file_num
        {
            bail!(
                "write job is incomplete at file {} of {} (terminal file {})",
                self.file_num,
                self.files.len(),
                done_file_num
            );
        }
        Ok(())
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
        if let Some(claim) = self.receive_write_claim.take() {
            claim.cleanup()?;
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
                .take(self.file_num as usize)
                .map(|file| file.size)
                .sum();
            self.finished_size = finished_size;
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
        if block.file_num < 0 || block.file_num as usize >= self.files.len() {
            bail!("Wrong file number");
        }
        if block.file_num != self.file_num {
            let expected = self
                .file_num
                .checked_add(1)
                .ok_or_else(|| anyhow!("write file number overflow"))?;
            if block.file_num != expected {
                bail!(
                    "unexpected write file transition from {} to {}",
                    self.file_num,
                    block.file_num
                );
            }
        }
        let bytes = file_block::decode(&block.data, block.compressed)?;
        let receive_file_offset = if block.file_num != self.file_num {
            0
        } else {
            self.receive_file_offset
        };
        let receive_file_offset = receive_file_offset
            .checked_add(bytes.len() as u64)
            .ok_or_else(|| anyhow!("received file byte counter overflow"))?;
        let expected_size = self.files[block.file_num as usize].size;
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

        if block.file_num != self.file_num {
            self.finish_current_write_file().await?;
            self.file_num = block.file_num;
        }
        if self.data_stream.is_none() {
            if self.receive_write_claim.is_some() {
                bail!("receive write claim exists without its data stream");
            }
            let entry = &self.files[block.file_num as usize];
            let final_path = join_validated_path(&self.path, &entry.name)?;
            let digest = self.digest;
            let (stream_file, claim) = tokio::task::spawn_blocking(move || {
                ReceiveWriteClaim::start_new(final_path, digest)
            })
            .await??;
            self.data_stream = Some(File::from_std(stream_file));
            self.receive_write_claim = Some(claim);
        }
        let file = self
            .data_stream
            .as_mut()
            .ok_or(anyhow!("data stream is None"))?;
        // A resumed block means the peer accepted our prefix proof. Until this
        // point a local confirmation producer preserves its saved partial on refusal.
        if let Some(claim) = self.receive_write_claim.as_mut() {
            claim.cleanup_on_drop = ReceiveClaimCleanup::Artifacts;
        }
        file.write_all(&bytes).await?;
        // Native writes must finish within the owning receive operation.
        file.flush().await?;
        self.receive_file_offset = receive_file_offset;
        self.finished_size = finished_size;
        self.transferred = transferred;
        Ok(())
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
        let file = tokio::task::spawn_blocking(move || -> ResultType<std::fs::File> {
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
        })
        .await??;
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
        let file_num = self.file_num as usize;
        if file_num >= self.files.len() {
            self.data_stream.take();
            return Ok(true);
        }
        if self.data_stream.is_none() {
            let path = Self::join(&self.path, &self.files[file_num].name);
            let file = Self::open_send_file(path).await?;
            self.data_stream = Some(file);
            self.send_file_offset = 0;
            self.file_confirmed = false;
            self.file_is_waiting = false;
        }
        Ok(false)
    }

    /// Get current file's digest (last_modified, file_size) for overwrite detection.
    async fn get_current_digest(&self) -> ResultType<(u64, u64)> {
        let entry = self
            .files
            .get(self.file_num as usize)
            .ok_or_else(|| anyhow!("invalid digest file number {}", self.file_num))?;
        let meta = self
            .data_stream
            .as_ref()
            .ok_or(anyhow!("file is None"))?
            .metadata()
            .await?;
        if meta.len() != entry.size {
            bail!(
                "source length changed at file {}: length {}, declared size {}",
                self.file_num,
                meta.len(),
                entry.size
            );
        }
        let last_modified = meta
            .modified()?
            .duration_since(SystemTime::UNIX_EPOCH)?
            .as_secs();
        Ok((last_modified, entry.size))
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

        let file_num = self.file_num as usize;
        if file_num >= self.files.len() {
            self.data_stream.take();
            return Ok(None);
        }
        let name = if self.files.len() == 1 && self.files[file_num].name.is_empty() {
            self.path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("")
        } else {
            &self.files[file_num].name
        };
        let expected_size = self.files[file_num].size;
        let remaining = expected_size
            .checked_sub(self.send_file_offset)
            .ok_or_else(|| anyhow!("send position exceeds declared file size"))?;
        let read_limit = if remaining < FILE_TRANSFER_BLOCK_SIZE as u64 {
            // A nonempty probe distinguishes exact EOF from an oversized source.
            remaining as usize + 1
        } else {
            FILE_TRANSFER_BLOCK_SIZE
        };
        let mut buf = Vec::new();
        buf.try_reserve_exact(read_limit)
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::OutOfMemory))?;
        buf.resize(read_limit, 0);
        let mut compressed = false;
        let mut offset: usize = 0;
        loop {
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
                    if n == 0 || offset == read_limit {
                        break;
                    }
                }
            }
        }
        let next_send_offset = self
            .send_file_offset
            .checked_add(offset as u64)
            .ok_or_else(|| anyhow!("send position overflow"))?;
        if next_send_offset > expected_size
            || (offset < read_limit && next_send_offset < expected_size)
        {
            self.data_stream = None;
            bail!(
                "source length changed at file {}: read position {}, declared size {}",
                file_num,
                next_send_offset,
                expected_size
            );
        }
        buf.truncate(offset);
        if let Some(content) = self.send_resume_content.as_mut() {
            if let Err(error) = content.advance(&buf, next_send_offset == expected_size) {
                self.data_stream = None;
                return Err(error);
            }
        }
        if offset == 0 {
            self.file_num += 1;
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
            if !is_compressed_file(name) {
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
            is_resume: self.is_resume,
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
            && !(self.r#type == JobType::Generic
                && self.enable_overwrite_detection
                && self.file_is_waiting
                && !self.file_confirmed)
    }

    /// Indicating whether the last file is skipped
    #[inline]
    pub fn file_skipped(&self) -> bool {
        self.file_skipped
    }

    /// Indicating whether the whole task is skipped
    #[inline]
    pub fn job_skipped(&self) -> bool {
        self.file_skipped() && self.files.len() == 1
    }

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
        self.file_num += 1;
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
        if file_num >= self.files.len() {
            bail!("confirmation file number {} is out of range", file_num);
        }
        let entry = &self.files[file_num];
        if offset > entry.size {
            bail!(
                "confirmed offset {} exceeds declared file size {}",
                offset,
                entry.size
            );
        }
        let path = self
            .resolve_entry_path(&self.path, &entry.name)
            .ok_or_else(|| anyhow!("invalid confirmation path for file {}", file_num))?;
        let transferred = self
            .transferred
            .checked_add(offset)
            .ok_or_else(|| anyhow!("transferred byte counter overflow"))?;
        let finished_size = self
            .finished_size
            .checked_add(offset)
            .ok_or_else(|| anyhow!("finished byte counter overflow"))?;
        let expected_size = entry.size;
        let (mut file, claim) = match self.role {
            TransferRole::Receive => {
                if self.receive_write_claim.is_some() {
                    bail!("receive write job already owns a destination claim");
                }
                let digest = self.digest;
                let (stream_file, claim) = tokio::task::spawn_blocking(move || {
                    ReceiveWriteClaim::prepare_resume(path, digest, expected_size, offset)
                })
                .await??;
                (File::from_std(stream_file), Some(claim))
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
        // The job retains the pending claim across errors and dropped hash futures.
        // The confirmation owner can then join native IO and retire it off-loop.
        // Lease-only cleanup preserves the partial until proof acceptance.
        self.receive_write_claim = claim;
        self.resume_preparing = true;
        let (prefix, content) = prepare_resume_content(
            &mut file, expected_size, offset, self.role, expected_prefix,
            self.resume_cancelled.as_deref(),
        ).await?;
        if expected_prefix.is_some() {
            if let Some(claim) = self.receive_write_claim.as_mut() {
                claim.cleanup_on_drop = ReceiveClaimCleanup::Artifacts;
            }
        }
        self.data_stream = Some(file);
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

    #[cfg(target_os = "linux")]
    async fn confirm_fresh_receive(&mut self) -> ResultType<()> {
        if self.role != TransferRole::Receive { return Ok(()); }
        if self.data_stream.is_some() || self.receive_write_claim.is_some()
            || self.receive_file_offset != 0 {
            bail!("cannot restart an active receive file");
        }
        let entry = self.files.get(self.file_num as usize)
            .ok_or_else(|| anyhow!("fresh confirmation has no admitted file"))?;
        let path = join_validated_path(&self.path, &entry.name)?;
        let digest = self.digest;
        // Failed or interrupted preparation cannot reuse this job. The native
        // result owns cleanup if the awaiting confirmation disappears.
        self.resume_preparing = true;
        let (stream, claim) = tokio::task::spawn_blocking(move || {
            ReceiveWriteClaim::restart(path, digest)
        }).await??;
        self.data_stream = Some(File::from_std(stream));
        self.receive_write_claim = Some(claim);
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
        let action = if offset > 0 {
            let prefix = self.set_stream_offset(file_num as usize, offset as u64, None).await?;
            file_transfer_send_confirm_request::Union::Resume(FileTransferResume {
                offset,
                prefix_sha256: prefix.to_vec().into(),
                ..Default::default()
            })
        } else {
            #[cfg(target_os = "linux")]
            self.confirm_fresh_receive().await?;
            file_transfer_send_confirm_request::Union::OffsetBlk(0)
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
        if file_num < 0 || self.files.get(file_num as usize).is_none() {
            bail!("confirmation file number {} is out of range", file_num);
        }
        if self.file_confirmed() {
            bail!("file {} is already confirmed", self.file_num());
        }
        Ok(())
    }

    pub async fn confirm(&mut self, r: &FileTransferSendConfirmRequest) -> ResultType<()> {
        self.validate_confirmation_target(r.id, r.file_num)?;
        let prefix = receive_confirmation_prefix(r)?;
        match r.union.as_ref() {
            Some(file_transfer_send_confirm_request::Union::Skip(s)) => {
                if *s {
                    self.set_file_skipped()?;
                } else {
                    #[cfg(target_os = "linux")]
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
            Some(file_transfer_send_confirm_request::Union::OffsetBlk(_)) => {
                #[cfg(target_os = "linux")]
                self.confirm_fresh_receive().await?;
                self.set_file_confirmed(true);
            }
            None => bail!("confirmation has no action"),
        }
        Ok(())
    }

    #[inline]
    pub fn gen_meta(&self) -> TransferJobMeta {
        TransferJobMeta {
            id: self.id,
            remote: self.remote.to_string(),
            to: self.path.to_string_lossy().into_owned(),
            file_num: self.file_num,
            show_hidden: self.show_hidden,
            is_remote: self.is_remote,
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
pub fn new_receive(
    id: i32,
    path: String,
    file_num: i32,
    files: Vec<FileEntry>,
    total_size: u64,
) -> Message {
    let mut action = FileAction::new();
    action.set_receive(FileTransferReceiveRequest {
        id,
        path,
        files,
        file_num,
        total_size,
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

pub async fn handle_read_jobs(
    jobs: &mut Vec<TransferJob>,
    stream: &mut crate::Stream,
) -> ResultType<(String, Option<crate::tcp::WriterReceipt>)> {
    // One selected entry owns the step through initialization and terminal retirement.
    let Some(index) = jobs.iter().position(TransferJob::is_read_step_ready) else {
        return Ok((String::new(), None));
    };
    let job = &mut jobs[index];
    match job.init_data_stream(stream).await {
        Ok(Some(receipt)) => {
            jobs[index..].rotate_left(1);
            return Ok((String::new(), Some(receipt)));
        }
        Ok(None) => {}
        Err(err) => {
            let job_log = serialize_transfer_job(job, false, false, &err.to_string());
            let id = job.id();
            let file_num = job.file_num();
            jobs.remove(index);
            let receipt = stream
                .send_with_receipt(&new_error(id, err, file_num))
                .await?;
            return Ok((job_log, Some(receipt)));
        }
    }

    let (job_log, message, finished) = match job.read().await {
        Err(err) => (
            serialize_transfer_job(job, false, false, &err.to_string()),
            Some(new_error(job.id(), err, job.file_num())),
            true,
        ),
        Ok(Some(block)) => (String::new(), Some(new_block(block)), false),
        Ok(None) if job.job_completed() => match job.job_error() {
            Some(err) => (
                serialize_transfer_job(job, false, false, &err),
                Some(new_error(job.id(), err, job.file_num())),
                true,
            ),
            None => (
                serialize_transfer_job(job, true, false, ""),
                Some(new_done(job.id(), job.file_num())),
                true,
            ),
        },
        Ok(None) => (String::new(), None, false),
    };
    if finished {
        jobs.remove(index);
    }
    let receipt = match message {
        Some(message) => Some(stream.send_with_receipt(&message).await?),
        None => None,
    };
    if !finished && receipt.is_some() {
        // One admitted frame is one turn; preserve every other job's relative order.
        jobs[index..].rotate_left(1);
    }
    Ok((job_log, receipt))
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

#[inline]
pub fn create_dir(dir: &str) -> ResultType<()> {
    validate_fs_path_argument(dir, "directory path")?;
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
}

fn inspect_final_destination(
    destination: Option<std::fs::File>,
    digest: &FileTransferDigest,
) -> ResultType<DigestCheckResult> {
    let Some(destination) = destination else {
        return Ok(DigestCheckResult::NoSuchFile);
    };
    let metadata = destination.metadata()?;
    let modified_time = metadata.modified()?;
    let local_mt = modified_time.duration_since(UNIX_EPOCH)?.as_secs();
    // The receiving user decides whether an existing destination may be replaced.
    let is_identical = digest.last_modified == local_mt && digest.file_size == metadata.len();
    Ok(DigestCheckResult::NeedConfirm(FileTransferDigest {
        id: digest.id,
        file_num: digest.file_num,
        last_modified: local_mt,
        file_size: metadata.len(),
        is_identical,
        ..Default::default()
    }))
}

#[inline]
pub fn inspect_write_destination<P: AsRef<Path>>(
    is_resume: bool,
    file_path: P,
    digest: &FileTransferDigest,
) -> ResultType<DigestCheckResult> {
    let path = file_path.as_ref();
    refuse_reserved_names(path)?;
    #[cfg(target_os = "linux")]
    let mut lease = {
        let parent = match open_parent_dir_no_follow(path.parent().unwrap_or_else(|| Path::new(".")), false) {
            Ok(parent) => parent,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(DigestCheckResult::NoSuchFile)
            }
            Err(error) => return Err(error.into()),
        };
        // An unstaged destination needs only a read under the enrollment gate.
        // Existing state transfers that gate directly into per-file admission.
        match receive_namespace::ReceiveNamespace::inspect(parent, &cstring_file_name(path)?)? {
            receive_namespace::ReceiveInspection::Destination(file) => {
                return inspect_final_destination(file, digest)
            }
            receive_namespace::ReceiveInspection::Namespace(namespace) => {
                ReceivePathLease::from_admission(path, namespace)?
            }
        }
    };
    #[cfg(not(target_os = "linux"))]
    let mut lease = match ReceivePathLease::acquire(path, false) {
        Ok(lease) => lease,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(DigestCheckResult::NoSuchFile)
        }
        Err(err) => return Err(err.into()),
    };
    // The lease makes the saved digest and partial length one coherent snapshot.
    // Resume/open reacquires it and validates again before publishing stream ownership.
    let result = (|| -> ResultType<_> {
        if is_resume {
            let digest_path = recv_sidecar_path(path, ".digest");
            let stored_digest = match lease.read_sidecar(&digest_path, 4096) {
                Ok(content) => Some(serde_json::from_str::<FileDigest>(&content)?),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => return Err(error.into()),
            };
            let download_path = recv_sidecar_path(path, ".download");
            let download_file = match lease.open_inspection_file(&download_path, Some(ReceiveOwnedArtifact::Payload)) {
                Ok(file) => Some(file),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => return Err(error.into()),
            };
            if let (Some(stored), Some(download_file)) = (stored_digest, download_file) {
                if stored.modified == digest.last_modified && stored.size == digest.file_size {
                    let transferred_size = download_file.metadata()?.len();
                    validate_resume_file_length(transferred_size, digest.file_size)?;
                    if transferred_size > 0 {
                        return Ok(DigestCheckResult::NeedConfirm(FileTransferDigest {
                            id: digest.id,
                            file_num: digest.file_num,
                            last_modified: digest.last_modified,
                            file_size: digest.file_size,
                            is_identical: true,
                            transferred_size,
                            ..Default::default()
                        }));
                    }
                }
            }
        }

        let destination = match lease.open_inspection_file(path, None) {
            Ok(file) => Some(file),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        inspect_final_destination(destination, digest)
    })();
    match (result, lease.retire()) {
        (Ok(result), Ok(())) => Ok(result),
        (Err(error), Ok(())) => Err(error),
        (Ok(_), Err(cleanup_error)) => Err(cleanup_error.into()),
        (Err(error), Err(cleanup_error)) => Err(anyhow!(
            "{error}; receive destination lease cleanup failed: {cleanup_error}"
        )),
    }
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

    #[cfg(target_os = "linux")]
    #[test]
    fn file_metadata_receive_parent_ownership_survives_path_replacement() {
        use std::{io::Write, os::unix::fs::{symlink, MetadataExt}};
        let descriptors = || std::fs::read_dir("/proc/self/fd").unwrap().count();
        let before = descriptors();
        let mut all_correct = true;
        for action in ["finish", "cleanup", "resume-finish"] {
            for replacement in ["directory", "symlink", "missing", "unchanged"] {
                let tmp = TestTempDir::new("receive-owned-parent");
                std::fs::create_dir_all(&tmp.path).unwrap();
                let parent = tmp.join("parent");
                let retained = tmp.join("retained");
                let foreign = tmp.join("foreign");
                std::fs::create_dir(&parent).unwrap();
                std::fs::create_dir(&foreign).unwrap();
                let destination = parent.join("incoming");
                let digest = FileDigest { size: 7, modified: 1_600_000_000 };
                let (mut stream, mut claim) =
                    ReceiveWriteClaim::start_new(destination.clone(), digest).unwrap();
                stream.write_all(b"pay").unwrap();
                if action == "resume-finish" {
                    drop(stream);
                    claim.cleanup_on_drop = ReceiveClaimCleanup::None;
                    drop(claim);
                    (stream, claim) = ReceiveWriteClaim::prepare_resume(
                        destination.clone(), digest, 7, 3).unwrap();
                }
                stream.write_all(b"load").unwrap();
                drop(stream);
                let original = if replacement == "unchanged" {
                    parent.clone()
                } else {
                    std::fs::rename(&parent, &retained).unwrap();
                    retained.clone()
                };
                if replacement == "directory" {
                    std::fs::create_dir(&parent).unwrap();
                } else if replacement == "symlink" {
                    symlink(&foreign, &parent).unwrap();
                }
                let protected = if replacement == "directory" { &parent } else { &foreign };
                let mut sentinels = Vec::new();
                for suffix in ["", ".download", ".digest", ".download.lock"] {
                    let path = protected.join(format!("incoming{suffix}"));
                    std::fs::write(&path, format!("foreign{suffix}")).unwrap();
                    let m = std::fs::symlink_metadata(&path).unwrap();
                    sentinels.push((path, m.dev(), m.ino(), m.mode()));
                }
                let result = if action == "cleanup" {
                    claim.cleanup()
                } else {
                    let result = claim.finish(7, digest.modified);
                    drop(claim);
                    result
                };
                let published = std::fs::read(original.join("incoming")).ok();
                let outcome = if action == "cleanup" {
                    published.is_none()
                } else { published.as_deref() == Some(b"payload".as_slice()) };
                let retired = [".download", ".digest", ".download.lock"].iter()
                    .all(|suffix| std::fs::symlink_metadata(
                        original.join(format!("incoming{suffix}"))).is_err());
                let preserved = sentinels.iter().all(|(path, dev, ino, mode)| {
                    let m = std::fs::symlink_metadata(path).unwrap();
                    (m.dev(), m.ino(), m.mode()) == (*dev, *ino, *mode)
                        && std::fs::read(path).unwrap() ==
                            format!("foreign{}", path.file_name().unwrap().to_str().unwrap()
                                .strip_prefix("incoming").unwrap()).as_bytes()
                });
                let correct = result.is_ok() && outcome && retired && preserved;
                println!("FILE_METADATA_RECEIVE_PARENT=observed action={action} replacement={replacement} success={} outcome={outcome} retired={retired} preserved={preserved} correct={correct}", result.is_ok());
                all_correct &= correct;
            }
        }
        let after = descriptors();
        println!("FILE_METADATA_RECEIVE_PARENT=handles before={before} after={after}");
        assert_eq!(before, after);
        assert!(all_correct, "receive finalization or cleanup lost its admitted parent");
        println!("FILE_METADATA_RECEIVE_PARENT=pass cases=12 parent=retained replacement=preserved finish=durable cleanup=exact resume=owned");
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
    fn file_metadata_create_refuses_before_unsyncable_publication() {
        use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
        assert_ne!(unsafe { crate::libc::geteuid() }, 0);
        let root = TestTempDir::new("create-parent-authority");
        let parent = root.join("parent");
        std::fs::create_dir_all(&parent).unwrap();
        let before = std::fs::metadata(&parent).unwrap();
        let fds = || std::fs::read_dir("/proc/self/fd").unwrap().count();
        let before_fds = fds();
        for (kind, mode) in [("no-read", 0o300), ("no-write", 0o500), ("no-search", 0o600)] {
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
        let link = root.join("alias");
        symlink(&parent, &link).unwrap();
        assert!(create_dir(link.join("new/child").to_str().unwrap()).is_err());
        assert!(!parent.join("new").exists());
        let file = parent.join("file");
        std::fs::write(&file, b"retained bytes").unwrap();
        assert!(create_dir(file.join("child").to_str().unwrap()).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"retained bytes");
        assert!(create_dir(root.join("early/../late").to_str().unwrap()).is_err());
        assert!(!root.join("early").exists() && !root.join("late").exists());
        println!("FILE_METADATA_CREATE=control kind=link-file-traversal refused=true preserved=true");
        create_dir(parent.join("new/child").to_str().unwrap()).unwrap();
        let directory = open_parent_dir_no_follow(&parent.join("new/child"), true).unwrap();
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
        use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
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
        for (kind, changed, permissions) in [("no-search", &ancestor, 0o400), ("final-unreadable", &parent, 0o300)] {
            std::fs::set_permissions(changed, std::fs::Permissions::from_mode(permissions)).unwrap();
            let refused = rename_file(source.to_str().unwrap(), "target").is_err();
            std::fs::set_permissions(changed, std::fs::Permissions::from_mode(0o700)).unwrap();
            let preserved = identity(&source) == before && !parent.join("target").exists()
                && std::fs::read(&source).unwrap() == b"retained data";
            println!("FILE_METADATA_SEARCH=control kind={kind} refused={refused} preserved={preserved}");
            assert!(refused && preserved);
        }
        let alias = root.join("alias");
        symlink(&ancestor, &alias).unwrap();
        let refused = rename_file(alias.join("parent/source").to_str().unwrap(), "target").is_err();
        assert!(refused && identity(&source) == before && !parent.join("target").exists());
        println!("FILE_METADATA_SEARCH=control kind=ancestor-link refused=true preserved=true");
        let directory = open_parent_dir_no_follow(&parent, false).unwrap();
        let flags = unsafe { crate::libc::fcntl(directory.as_raw_fd(), crate::libc::F_GETFL) };
        assert!(flags >= 0 && flags & crate::libc::O_PATH == 0);
        assert_ne!(unsafe { crate::libc::fcntl(directory.as_raw_fd(), crate::libc::F_GETFD) } & crate::libc::FD_CLOEXEC, 0);
        directory.sync_all().unwrap();
        drop(directory);
        rename_file(source.to_str().unwrap(), "target").unwrap();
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
            let parent = open_parent_dir_no_follow(&base, false).unwrap();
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
                    let parent = open_parent_dir_no_follow(&base, false).unwrap();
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

    fn receive_fixture_path(final_path: &Path, suffix: &str) -> PathBuf {
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::{ffi::OsStrExt, io::AsRawFd};
            // Prepare only the private container. Fixtures still create their own explicit
            // bytes, metadata and malformed objects; no file lease or payload is fabricated.
            let destination = open_parent_dir_no_follow(
                final_path.parent().unwrap_or_else(|| Path::new(".")), true,
            ).unwrap();
            let namespace = receive_namespace::ReceiveNamespace::acquire(
                destination, &cstring_file_name(final_path).unwrap(),
            ).unwrap();
            let parent = std::fs::read_link(format!("/proc/self/task/{}/fd/{}",
                unsafe { crate::libc::syscall(crate::libc::SYS_gettid) }, namespace.artifacts.as_raw_fd())).unwrap();
            let name = receive_namespace::ReceiveNamespace::artifact_name(suffix).unwrap();
            namespace.complete_enrollment().unwrap();
            parent.join(std::ffi::OsStr::from_bytes(name.to_bytes()))
        }
        #[cfg(not(target_os = "linux"))]
        recv_sidecar_path(final_path, suffix)
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn file_metadata_receive_namespace_keeps_independent_file_claims() {
        use std::{io::Write, os::unix::fs::MetadataExt};
        let root = TestTempDir::new("rustdesk_receive_parallel_namespace");
        let first = root.join("first.bin");
        let second = root.join("second.bin");
        let (mut one, mut first_claim) = ReceiveWriteClaim::start_new(first.clone(), FileDigest::default()).unwrap();
        let (mut two, mut second_claim) = ReceiveWriteClaim::start_new(second.clone(), FileDigest::default()).unwrap();
        let error = ReceiveWriteClaim::start_new(first.clone(), FileDigest::default()).unwrap_err();
        assert_eq!(error.downcast_ref::<std::io::Error>().unwrap().kind(), std::io::ErrorKind::WouldBlock);
        one.write_all(b"one").unwrap();
        two.write_all(b"two").unwrap();
        first_claim.finish(3, 31).unwrap();
        second_claim.finish(3, 32).unwrap();
        assert_eq!(std::fs::read(first).unwrap(), b"one");
        assert_eq!(std::fs::read(second).unwrap(), b"two");
        assert_eq!(first_claim._lease.namespace.artifacts.metadata().unwrap().nlink(), 0);
        assert_eq!(second_claim._lease.namespace.artifacts.metadata().unwrap().nlink(), 0);
        println!("RECEIVE_NAMESPACE_PARALLEL=pass independent=2 same_destination=refused final_bytes=exact");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn file_metadata_receive_namespace_accepts_maximum_native_filename() {
        use std::{io::Write, os::unix::{ffi::OsStringExt, io::AsRawFd}};
        let root = TestTempDir::new("rustdesk_receive_native_filename");
        std::fs::create_dir_all(&root.path).unwrap();
        let directory = open_parent_dir_no_follow(&root.path, false).unwrap();
        let limit = unsafe { crate::libc::fpathconf(directory.as_raw_fd(), crate::libc::_PC_NAME_MAX) };
        assert!(limit > 0 && limit <= 4096);
        let filename = std::ffi::OsString::from_vec(vec![0xff; limit as usize]);
        let path = root.path.join(filename);
        let (mut stream, mut claim) = ReceiveWriteClaim::start_new(path.clone(), FileDigest::default()).unwrap();
        stream.write_all(b"exact").unwrap();
        claim.finish(5, 31).unwrap();
        assert_eq!(std::fs::read(path).unwrap(), b"exact");
        println!("RECEIVE_NAMESPACE_NAME=pass length={limit} native_bytes=exact publication=exact");
    }

    /// Production code refuses every path into the staging.
    #[cfg(unix)]
    fn open_staged_fixture(path: &Path) -> std::fs::File {
        std::fs::OpenOptions::new().read(true).write(true).open(path).unwrap()
    }

    fn write_receive_partial_fixture<P: AsRef<Path>, C: AsRef<[u8]>>(
        path: P, content: C,
    ) -> std::io::Result<()> {
        use std::io::Write;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.open(path)?.write_all(content.as_ref())
    }

    #[tokio::test]
    async fn file_metadata_resume_requires_matching_source_prefix() {
        let mut observations = Vec::new();
        let mut all_safe = true;
        for sender_initiates in [false, true] {
            for (matches, mutate_after_confirmation) in [(true, false), (false, false), (true, true)] {
                let root = TestTempDir::new("rustdesk_resume_content");
                let source = root.join("source");
                let destination = root.join("destination");
                std::fs::create_dir_all(&source).unwrap();
                std::fs::create_dir(&destination).unwrap();
                let source_path = source.join("incoming.zip");
                let final_path = destination.join("incoming.zip");
                let current = if matches { b"abcdef" } else { b"XYZdef" };
                std::fs::write(&source_path, current).unwrap();
                filetime::set_file_mtime(&source_path,
                    filetime::FileTime::from_unix_time(31, 0)).unwrap();
                std::fs::write(&final_path, b"prior destination").unwrap();
                let partial_path = receive_fixture_path(&final_path, ".download");
                let digest_path = receive_fixture_path(&final_path, ".digest");
                write_receive_partial_fixture(&partial_path, b"abc").unwrap();
                write_receive_partial_fixture(&digest_path, br#"{"size":6,"modified":31}"#).unwrap();
                let mut sender = TransferJob::new_read(491, JobType::Generic, String::new(),
                    source, 0, false, false, true).unwrap();
                let mut receiver = TransferJob::new_write(491, JobType::Generic, String::new(),
                    destination, 0, false, false, true).with_files(sender.files().clone()).unwrap();
                let (last_modified, file_size) = sender.init_data_stream_for_cm().await.unwrap().unwrap();
                assert_eq!((last_modified, file_size), (31, 6));
                let digest = FileTransferDigest { id:491, file_num:0, file_size, last_modified,
                    is_upload:sender_initiates, is_resume:true, ..Default::default() };
                let digest = FileTransferDigest::parse_from_bytes(&digest.write_to_bytes().unwrap()).unwrap();
                let (inspected, _) = receiver.inspect_receive_digest(&digest, true).await.unwrap();
                let DigestCheckResult::NeedConfirm(inspected) = inspected else {
                    panic!("the real staged prefix must be inspected");
                };
                assert_eq!(inspected.transferred_size, 3);
                let mut mutation_observed = false;
                let result: ResultType<()> = async {
                    let request = if sender_initiates {
                        sender.confirm_with_offset(0, inspected.transferred_size).await?
                    } else {
                        receiver.confirm_with_offset(0, inspected.transferred_size).await?
                    };
                    let request = FileTransferSendConfirmRequest::parse_from_bytes(&request.write_to_bytes()?)?;
                    if sender_initiates { receiver.confirm(&request).await?; }
                    else { sender.confirm(&request).await?; }
                    if mutate_after_confirmation {
                        use std::io::{Seek, SeekFrom, Write};
                        let mut writer = std::fs::OpenOptions::new().write(true).open(&source_path)?;
                        let before = writer.metadata()?;
                        // Both prefix proofs have completed. An independent writer first
                        // changes the prefix, then the suffix, without replacing the inode.
                        // The source is never abc123, even between the two writes.
                        writer.write_all(b"XYZ")?;
                        writer.sync_all()?;
                        crate::anyhow::ensure!(std::fs::read(&source_path)? == b"XYZdef");
                        writer.seek(SeekFrom::Start(3))?;
                        writer.write_all(b"123")?;
                        filetime::set_file_handle_times(&writer, None,
                            Some(filetime::FileTime::from_unix_time(31, 0)))?;
                        writer.sync_all()?;
                        let after = writer.metadata()?;
                        crate::anyhow::ensure!(before.len() == after.len()
                            && before.modified()? == after.modified()?);
                        #[cfg(unix)]
                        {
                            use std::os::unix::fs::MetadataExt;
                            crate::anyhow::ensure!((before.dev(), before.ino())
                                == (after.dev(), after.ino()));
                            let retained = sender.data_stream.as_ref().unwrap().metadata().await?;
                            crate::anyhow::ensure!((retained.dev(), retained.ino())
                                == (after.dev(), after.ino()));
                        }
                        crate::anyhow::ensure!(std::fs::read(&source_path)? == b"XYZ123");
                        mutation_observed = true;
                    }
                    let mut eof = false;
                    for _ in 0..4 {
                        match sender.read().await? {
                            Some(block) => receiver.write(block).await?,
                            None => { eof = true; break; }
                        }
                    }
                    crate::anyhow::ensure!(eof, "resumed source did not reach EOF");
                    receiver.finalize_write(1).await?;
                    Ok(())
                }.await;
                let actual = std::fs::read(&final_path).unwrap();
                let source_preserved = std::fs::read(&source_path).unwrap()
                    == if mutate_after_confirmation { b"XYZ123" } else { current };
                let verifier = if sender_initiates { &receiver } else { &sender };
                let refusal_before_confirmation = !verifier.file_confirmed()
                    && verifier.finished_size() == 0 && verifier.transferred() == 0;
                let safe = if mutate_after_confirmation {
                    mutation_observed && if result.is_ok() {
                        actual == b"abcdef" || actual == b"XYZ123"
                    } else { actual == b"prior destination" }
                } else if matches { result.is_ok() && actual == current }
                    else { result.as_ref().err().is_some_and(|e|
                        e.to_string().contains("resume prefix differs"))
                        && actual == b"prior destination" && refusal_before_confirmation };
                receiver.retire_current_file_state().unwrap();
                sender.retire_current_file_state().unwrap();
                // A receive-side proof producer preserves the saved pair until
                // its first block arrives. A sender refusal can precede that edge.
                let preserve_partial = !matches
                    || (mutate_after_confirmation && result.is_err() && !sender_initiates);
                let partial_correct = if preserve_partial {
                    std::fs::read(&partial_path).unwrap() == b"abc"
                        && std::fs::read(&digest_path).unwrap() == br#"{"size":6,"modified":31}"#
                } else { !partial_path.exists() && !digest_path.exists() };
                drop((receiver, sender));
                let fixture = root.path.clone();
                drop(root);
                assert!(!fixture.exists());
                observations.push(json!({"sender_initiates":sender_initiates,
                    "prefix_matches":matches, "same_size_and_mtime":true,
                    "mutate_after_confirmation":mutate_after_confirmation,
                    "mutation_observed":mutation_observed,
                    "transfer_ok":result.is_ok(), "error":result.err().map(|e|e.to_string()),
                    "final_bytes":actual, "source_preserved":source_preserved,
                    "partial_correct":partial_correct, "refusal_before_confirmation":refusal_before_confirmation,
                    "fixture_retired":true, "safe":safe}));
                all_safe &= safe && source_preserved && partial_correct;
            }
        }
        for observation in observations {
            println!("FILE_METADATA_RESUME_CONTENT={observation}");
        }
        assert!(all_safe, "resume must not publish mismatched prefix or mixed-version content as success");
    }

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
    async fn file_metadata_resume_proof_shape_and_content_precede_confirmation() {
        const PROOF: [u8; 32] = [47, 71, 79, 75, 169, 73, 186, 196, 65, 235, 147, 232,
            129, 160, 195, 115, 4, 119, 19, 59, 146, 28, 113, 117, 180, 119, 6, 164,
            116, 234, 144, 245];
        assert_eq!(fixture_resume_prefix(6, b"abc").as_ref(), PROOF);
        for receive in [false, true] {
            for case in ["missing", "short", "long", "wrong", "wrong-size", "wrong-offset", "valid"] {
                let root = TestTempDir::new("rustdesk_resume_proof");
                std::fs::create_dir_all(&root.path).unwrap();
                let source = root.join("source.zip");
                std::fs::write(&source, b"abcdef").unwrap();
                let target = root.join("incoming.bin");
                std::fs::write(&target, b"prior destination").unwrap();
                let partial = receive_fixture_path(&target, ".download");
                let digest_path = receive_fixture_path(&target, ".digest");
                write_receive_partial_fixture(&partial, b"abc").unwrap();
                write_receive_partial_fixture(&digest_path, br#"{"size":6,"modified":31}"#).unwrap();
                let mut job = if receive {
                    TransferJob::new_write(492, JobType::Generic, String::new(), root.path.clone(),
                        0, false, false, true).with_files(vec![FileEntry {
                            name:"incoming.bin".into(), size:6, modified_time:31, ..Default::default()
                        }]).unwrap()
                } else {
                    TransferJob::new_read(492, JobType::Generic, String::new(), source.clone(),
                        0, false, false, true).unwrap()
                };
                if receive {
                    job.inspect_receive_digest(&FileTransferDigest { id:492, file_num:0,
                        file_size:6, last_modified:31, ..Default::default() }, true).await.unwrap();
                }
                let proof = match case {
                    "missing" => Vec::new().into(),
                    "short" => PROOF[..31].to_vec().into(),
                    "long" => [PROOF.as_slice(), &[0]].concat().into(),
                    "wrong" => vec![0; 32].into(),
                    "wrong-size" => fixture_resume_prefix(7, b"abc"),
                    "wrong-offset" => fixture_resume_prefix(6, b"ab"),
                    _ => PROOF.to_vec().into(),
                };
                let request = FileTransferSendConfirmRequest { id:492, file_num:0,
                    union:Some(fixture_resume_action(3, proof)), ..Default::default() };
                let request = FileTransferSendConfirmRequest::parse_from_bytes(&request.write_to_bytes().unwrap()).unwrap();
                let result = job.confirm(&request).await;
                if case == "valid" {
                    result.unwrap();
                    assert!(job.file_confirmed());
                    assert_eq!((job.finished_size(), job.transferred()), (3, 3));
                } else {
                    assert!(result.is_err());
                    assert!(!job.file_confirmed());
                    assert_eq!((job.finished_size(), job.transferred()), (0, 0));
                    let pending = receive && matches!(case, "wrong" | "wrong-size" | "wrong-offset");
                    assert_eq!(job.receive_write_claim.is_some(), pending);
                    if pending {
                        let error = ReceivePathLease::acquire(&target, false).unwrap_err();
                        assert_eq!(error.kind(), std::io::ErrorKind::WouldBlock);
                    }
                }
                job.retire_current_file_state().unwrap();
                if case != "valid" || !receive {
                    assert_eq!(std::fs::read(&partial).unwrap(), b"abc");
                    assert_eq!(std::fs::read(&digest_path).unwrap(), br#"{"size":6,"modified":31}"#);
                }
                assert_eq!(std::fs::read(&target).unwrap(), b"prior destination");
                assert_eq!(std::fs::read(&source).unwrap(), b"abcdef");
                drop(job);
                let path = root.path.clone();
                drop(root);
                assert!(!path.exists());
                println!("FILE_METADATA_RESUME_PROOF=pass receive={receive} case={case} fixture=retired");
            }
        }
        for action in [Some(file_transfer_send_confirm_request::Union::OffsetBlk(3)),
            Some(fixture_resume_action(0, PROOF.to_vec().into())), None] {
            assert!(receive_confirmation_prefix(&FileTransferSendConfirmRequest {
                union:action, ..Default::default()
            }).is_err());
        }
    }

    #[tokio::test]
    async fn file_metadata_pending_resume_retirement_preserves_saved_bytes() {
        for explicit in [false, true] {
            let root = TestTempDir::new("rustdesk_pending_resume");
            let target = root.join("incoming.bin");
            let partial = receive_fixture_path(&target, ".download");
            let digest = receive_fixture_path(&target, ".digest");
            write_receive_partial_fixture(&partial, b"abc").unwrap();
            write_receive_partial_fixture(&digest, br#"{"size":6,"modified":31}"#).unwrap();
            let (stream, claim) = ReceiveWriteClaim::prepare_resume(target.clone(),
                FileDigest { size:6, modified:31 }, 6, 3).unwrap();
            drop(stream);
            if explicit { claim.cleanup().unwrap(); } else { drop(claim); }
            assert_eq!(std::fs::read(&partial).unwrap(), b"abc");
            assert_eq!(std::fs::read(&digest).unwrap(), br#"{"size":6,"modified":31}"#);
            let (stream, claim) = ReceiveWriteClaim::prepare_resume(target,
                FileDigest { size:6, modified:31 }, 6, 3).unwrap();
            drop(stream);
            claim.cleanup().unwrap();
            let path = root.path.clone();
            drop(root);
            assert!(!path.exists());
            println!("FILE_METADATA_PENDING_RESUME=pass explicit={explicit} partial=preserved lease=reacquired fixture=retired");
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn file_metadata_resume_cancellation_preserves_partial_and_refuses_reuse() {
        use std::{future::Future, io::Read, os::fd::FromRawFd, os::unix::ffi::OsStrExt, task::Poll};

        for receive in [false, true] {
            let root = TestTempDir::new("rustdesk_resume_cancel");
            std::fs::create_dir_all(&root.path).unwrap();
            let prefix = vec![b'a'; 128 * 1024];
            let size = prefix.len() as u64 + 4;
            let source = root.join("source.zip");
            std::fs::write(&source, [&prefix[..], b"tail"].concat()).unwrap();
            let target = root.join("incoming.bin");
            std::fs::write(&target, b"prior destination").unwrap();
            let partial = receive_fixture_path(&target, ".download");
            let digest_path = receive_fixture_path(&target, ".digest");
            let digest = FileDigest { size, modified: 31 };
            let digest_bytes = serde_json::to_vec(&digest).unwrap();
            write_receive_partial_fixture(&partial, &prefix).unwrap();
            write_receive_partial_fixture(&digest_path, &digest_bytes).unwrap();
            let make_job = || {
                if receive {
                    let mut job = TransferJob::new_write(493, JobType::Generic, String::new(),
                        root.path.clone(), 0, false, false, true).with_files(vec![FileEntry {
                            name: "incoming.bin".into(), size, modified_time: 31,
                            ..Default::default()
                        }]).unwrap();
                    job.digest = digest;
                    job
                } else {
                    TransferJob::new_read(493, JobType::Generic, String::new(), source.clone(),
                        0, false, false, true).unwrap()
                }
            };
            let mut job = make_job();
            let watched = if receive { &partial } else { &source };
            let path = std::ffi::CString::new(watched.as_os_str().as_bytes()).unwrap();
            let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
            assert!(fd >= 0, "{}", std::io::Error::last_os_error());
            let mut watch = unsafe { std::fs::File::from_raw_fd(fd) };
            assert!(unsafe { libc::inotify_add_watch(fd, path.as_ptr(), libc::IN_ACCESS) } >= 0);
            let mut operation = Box::pin(job.confirm_with_offset(0, prefix.len() as u64));
            let cancelled_after_read = tokio::time::timeout(Duration::from_secs(2),
                std::future::poll_fn(|cx| {
                    let outcome = operation.as_mut().poll(cx);
                    let mut events = [0u8; 4096];
                    match watch.read(&mut events) {
                        Ok(count) => {
                            assert!(count >= std::mem::size_of::<libc::inotify_event>());
                            Poll::Ready(outcome.is_pending())
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            if outcome.is_ready() { Poll::Ready(false) } else { Poll::Pending }
                        }
                        Err(error) => panic!("cannot observe prefix read: {error}"),
                    }
                })).await.unwrap();
            drop(operation);
            drop(watch);
            assert!(cancelled_after_read, "confirmation must still be pending after its first read");
            assert!(job.resume_preparing);
            assert!(!job.file_confirmed());
            assert!(job.data_stream.is_none());
            assert_eq!(job.receive_write_claim.is_some(), receive);
            if receive {
                let error = ReceivePathLease::acquire(&target, false).unwrap_err();
                assert_eq!(error.kind(), std::io::ErrorKind::WouldBlock);
            }
            assert_eq!((job.finished_size(), job.transferred()), (0, 0));
            assert_err_contains(job.confirm_with_offset(0, prefix.len() as u64).await.unwrap_err(),
                "previous resume preparation did not complete");
            let error = if receive {
                job.write(FileTransferBlock { id: 493, file_num: 0,
                    data: b"tail".to_vec().into(), ..Default::default() }).await.unwrap_err()
            } else { job.read().await.unwrap_err() };
            assert_err_contains(error, "previous resume preparation did not complete");
            job.retire_current_file_state().unwrap();
            let mut fresh = make_job();
            let request = fresh.confirm_with_offset(0, prefix.len() as u64).await.unwrap();
            assert_eq!(request.resume().prefix_sha256, fixture_resume_prefix(size, &prefix));
            fresh.retire_current_file_state().unwrap();
            assert_eq!(std::fs::read(&partial).unwrap(), prefix);
            assert_eq!(std::fs::read(&digest_path).unwrap(), digest_bytes);
            assert_eq!(std::fs::read(&target).unwrap(), b"prior destination");
            assert_eq!(std::fs::read(&source).unwrap(), [&prefix[..], b"tail"].concat());
            drop((fresh, job));
            let path = root.path.clone();
            drop(root);
            assert!(!path.exists());
            println!("FILE_METADATA_RESUME_CANCEL=pass receive={receive} native_read=observed reuse=refused fresh=accepted partial=preserved fixture=retired");
        }
    }

    #[cfg(target_os = "linux")]
    fn file_metadata_finalization_authority_case(
        artifact: &str, change: &str, mode: u32, should_refuse: bool,
    ) -> serde_json::Value {
        use std::{io::Write, os::unix::fs::{MetadataExt, PermissionsExt}};
        let root = TestTempDir::new("rustdesk_receive_finalization_authority");
        std::fs::create_dir_all(&root.path).unwrap();
        let final_path = root.join("incoming.bin");
        let download = receive_fixture_path(&root.join("incoming.bin"), ".download");
        let digest_path = receive_fixture_path(&root.join("incoming.bin"), ".digest");
        let lock = receive_fixture_path(&root.join("incoming.bin"), ".download.lock");
        let alias = root.join("alias");
        std::fs::write(&final_path, b"original").unwrap();
        let (mut stream, mut claim) = ReceiveWriteClaim::start_new(
            final_path.clone(), FileDigest { size: 6, modified: 31 },
        ).unwrap();
        stream.write_all(b"abcdef").unwrap();
        stream.sync_all().unwrap();
        drop(stream);
        filetime::set_file_handle_times(&claim.download_file, None,
            Some(filetime::FileTime::from_unix_time(17, 0))).unwrap();
        let selected = match artifact {
            "payload" => &download, "digest" => &digest_path,
            _ => panic!("unknown fixture artifact"),
        };
        match change {
            "mode" => {
                std::fs::set_permissions(selected, std::fs::Permissions::from_mode(mode)).unwrap();
                assert_eq!(std::fs::metadata(selected).unwrap().mode() & 0o7777, mode);
            }
            "alias" | "retired-alias" => {
                std::fs::hard_link(selected, &alias).unwrap();
                assert_eq!(std::fs::metadata(selected).unwrap().nlink(), 2);
                if change == "retired-alias" { std::fs::remove_file(&alias).unwrap(); }
            }
            "target-alias" => {
                std::fs::remove_file(&final_path).unwrap();
                std::fs::hard_link(selected, &final_path).unwrap();
                assert_eq!(std::fs::metadata(selected).unwrap().nlink(), 2);
            }
            "none" => {}
            _ => panic!("unknown fixture change"),
        }
        let snapshot = |path: &Path| std::fs::symlink_metadata(path).ok().map(|m| (
            m.dev(), m.ino(), m.mode(), m.len(), m.mtime(), m.mtime_nsec(),
            std::fs::read(path).unwrap(),
        ));
        let before = [snapshot(&final_path), snapshot(&download),
            snapshot(&digest_path), snapshot(&lock), snapshot(&alias)];
        let result = claim.finish(6, 31);
        let refused = result.is_err();
        let permission_refusal = result.as_ref().err()
            .map(|e| e.kind() == std::io::ErrorKind::PermissionDenied).unwrap_or(false);
        let published = claim.published;
        let after = [snapshot(&final_path), snapshot(&download),
            snapshot(&digest_path), snapshot(&lock), snapshot(&alias)];
        let state_correct = if should_refuse {
            before == after && !published
        } else {
            let data = after[0].as_ref().unwrap();
            let original = before[1].as_ref().unwrap();
            data.0 == original.0 && data.1 == original.1 && data.2 & 0o7777 == 0o600
                && data.4 == 31 && data.6 == b"abcdef" && published
                && after[1..].iter().all(Option::is_none)
        };
        // Observe finalization first, then exercise ordinary consuming claim cancellation.
        let cleanup_ok = claim.cleanup().is_ok();
        let target_preserved = if should_refuse {
            snapshot(&final_path) == before[0]
        } else { snapshot(&final_path) == after[0] };
        let cleanup_correct = cleanup_ok == !matches!(change, "alias" | "target-alias");
        serde_json::json!({
            "artifact": artifact, "change": change, "mode": mode,
            "should_refuse": should_refuse, "refused": refused,
            "permission_refusal": permission_refusal, "published": published,
            "state_correct": state_correct, "cleanup_ok": cleanup_ok,
            "cleanup_correct": cleanup_correct, "target_preserved": target_preserved,
        })
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn file_metadata_receive_finalization_modes() {
        let mut passed = true;
        let mut cases = 0;
        for artifact in ["payload", "digest"] {
            for mode in [0o600, 0o640, 0o644, 0o601, 0o610, 0o602, 0o620, 0o666,
                0o1600, 0o2600, 0o4600, 0o7600] {
                let should_refuse = mode & 0o7022 != 0
                    || artifact == "payload" && mode & 0o077 != 0;
                let observation = file_metadata_finalization_authority_case(
                    artifact, "mode", mode, should_refuse,
                );
                passed &= observation["refused"] == should_refuse
                    && observation["permission_refusal"] == should_refuse
                    && observation["state_correct"] == true
                    && observation["cleanup_correct"] == true
                    && observation["target_preserved"] == true;
                println!("FILE_METADATA_FINALIZATION_AUTHORITY={observation}");
                cases += 1;
            }
        }
        assert_eq!(cases, 24);
        assert!(passed, "finalization must revalidate the retained artifact permissions");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn file_metadata_receive_finalization_links() {
        let mut passed = true;
        let mut cases = 0;
        for artifact in ["payload", "digest"] {
            for change in ["none", "alias", "target-alias", "retired-alias"] {
                let should_refuse = matches!(change, "alias" | "target-alias");
                let observation = file_metadata_finalization_authority_case(
                    artifact, change, 0o600, should_refuse,
                );
                passed &= observation["refused"] == should_refuse
                    && observation["permission_refusal"] == should_refuse
                    && observation["state_correct"] == true
                    && observation["cleanup_correct"] == true
                    && observation["target_preserved"] == true;
                println!("FILE_METADATA_FINALIZATION_AUTHORITY={observation}");
                cases += 1;
            }
        }
        assert_eq!(cases, 8);
        assert!(passed, "finalization must revalidate retained single-link authority");
    }

    #[cfg(target_os = "linux")]
    fn file_metadata_receive_mode_case(
        action: &str, artifact: &str, mode: u32, should_refuse: bool,
    ) -> serde_json::Value {
        use std::{io::{Read, Write}, os::unix::fs::{MetadataExt, PermissionsExt}};
        let root = TestTempDir::new("rustdesk_receive_file_modes");
        std::fs::create_dir_all(&root.path).unwrap();
        let final_path = root.join("incoming.bin");
        let download = receive_fixture_path(&root.join("incoming.bin"), ".download");
        let digest_path = receive_fixture_path(&root.join("incoming.bin"), ".digest");
        let lock = receive_fixture_path(&root.join("incoming.bin"), ".download.lock");
        let digest = FileDigest { size: 6, modified: 31 };
        std::fs::write(&final_path, b"original").unwrap();
        std::fs::write(&download, b"abc").unwrap();
        std::fs::write(&digest_path, serde_json::to_vec(&digest).unwrap()).unwrap();
        std::fs::write(&lock, b"").unwrap();
        for path in [&download, &digest_path, &lock] {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let selected = match artifact {
            "download" => &download, "digest" => &digest_path,
            "lease" => &lock, _ => panic!("unknown fixture artifact"),
        };
        std::fs::set_permissions(selected, std::fs::Permissions::from_mode(mode)).unwrap();
        assert_eq!(std::fs::metadata(selected).unwrap().mode() & 0o7777, mode);
        let snapshot = |path: &Path| std::fs::symlink_metadata(path).ok().map(|m| (
            m.dev(), m.ino(), m.mode(), m.len(), m.mtime(), m.mtime_nsec(),
            std::fs::read(path).unwrap(),
        ));
        let before = [snapshot(&final_path), snapshot(&download),
            snapshot(&digest_path), snapshot(&lock)];
        let mut reader = if artifact == "download" {
            Some(std::fs::File::open(&download).unwrap())
        } else { None };
        let result = if action == "inspect" {
            inspect_write_destination(true, &final_path, &FileTransferDigest {
                id: 492, file_num: 0, file_size: 6, last_modified: 31,
                ..Default::default()
            }).and_then(|result| match result {
                DigestCheckResult::NeedConfirm(digest) if digest.transferred_size == 3 => Ok(()),
                _ => Err(anyhow!("resume inspection did not return the selected partial")),
            })
        } else {
            assert_eq!(action, "resume");
            match ReceiveWriteClaim::prepare_resume(final_path.clone(), digest, 6, 3) {
                Ok((mut stream, mut claim)) => {
                    if should_refuse {
                        if artifact == "download" && mode & 0o077 != 0 {
                            stream.write_all(b"def").unwrap();
                            stream.sync_all().unwrap();
                        }
                        // Observe admission, then let the ordinary abandoned-claim cleanup run.
                        drop(stream);
                        drop(claim);
                        Ok(())
                    } else {
                        let result = stream.write_all(b"def").and_then(|()| stream.sync_all());
                        drop(stream);
                        result.and_then(|()| claim.finish(6, 31)).map_err(Into::into)
                    }
                }
                Err(error) => Err(error),
            }
        };
        let refused = result.is_err();
        let permission_refusal = result.as_ref().err()
            .and_then(|e| e.downcast_ref::<std::io::Error>())
            .map(|e| e.kind() == std::io::ErrorKind::PermissionDenied).unwrap_or(false);
        let after = [snapshot(&final_path), snapshot(&download),
            snapshot(&digest_path), snapshot(&lock)];
        let reader_bytes = reader.as_mut().map(|file| {
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).unwrap();
            bytes
        });
        let reader_preserved = !should_refuse || reader_bytes.as_deref()
            .map(|bytes| bytes == b"abc").unwrap_or(true);
        let state_correct = if should_refuse || action == "inspect" {
            before[..3] == after[..3]
                && if should_refuse && artifact == "lease" {
                    before[3] == after[3]
                } else { after[3].is_none() }
        } else {
            let published = std::fs::metadata(&final_path).unwrap();
            let original = before[1].as_ref().unwrap();
            std::fs::read(&final_path).unwrap() == b"abcdef"
                && (published.dev(), published.ino()) == (original.0, original.1)
                && published.mode() & 0o7777 == if artifact == "download" { mode } else { 0o600 }
                && published.mtime() == 31
                && after[1..].iter().all(Option::is_none)
                && std::fs::read_dir(&root.path).unwrap().count() == 1
        };
        serde_json::json!({
            "action": action, "artifact": artifact, "mode": mode,
            "should_refuse": should_refuse, "refused": refused,
            "permission_refusal": permission_refusal, "state_correct": state_correct,
            "reader_preserved": reader_preserved, "reader_bytes": reader_bytes,
        })
    }

    #[cfg(target_os = "linux")]
    fn assert_file_metadata_receive_modes(action: &str) {
        let mut passed = true;
        let mut cases = 0;
        for artifact in ["lease", "download", "digest"] {
            for (mode, should_refuse) in [
                (0o600, false), (0o640, false), (0o644, false),
                (0o601, false), (0o610, false),
                (0o602, true), (0o620, true), (0o666, true),
                (0o1600, true), (0o2600, true), (0o4600, true), (0o7600, true),
            ] {
                let should_refuse = should_refuse
                    || artifact == "download" && mode & 0o077 != 0;
                let observation = file_metadata_receive_mode_case(
                    action, artifact, mode, should_refuse,
                );
                passed &= observation["refused"] == should_refuse
                    && observation["permission_refusal"] == should_refuse
                    && observation["state_correct"] == true
                    && observation["reader_preserved"] == true;
                println!("FILE_METADATA_RECEIVE_MODE={observation}");
                cases += 1;
            }
        }
        assert_eq!(cases, 36);
        assert!(passed, "receive artifacts must enforce integrity and private payload admission");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn file_metadata_receive_modes_gate_inspection() {
        assert_file_metadata_receive_modes("inspect");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn file_metadata_receive_modes_gate_resume() {
        assert_file_metadata_receive_modes("resume");
    }

    #[cfg(target_os = "linux")]
    async fn file_metadata_native_path_case(
        kind: &str, spelling: &str, invalid: bool,
    ) -> serde_json::Value {
        use std::os::unix::ffi::OsStringExt;
        let cwd = std::env::current_dir().unwrap();
        let directory = std::ffi::OsString::from_vec(if invalid {
            b"destination-\xff".to_vec()
        } else {
            "destination-É".as_bytes().to_vec()
        });
        let parent = if spelling == "absolute" {
            cwd.join(&directory)
        } else {
            PathBuf::from(&directory)
        };
        std::fs::create_dir(&parent).unwrap();
        let final_path = parent.join("incoming.bin");
        let selected_download = receive_fixture_path(&final_path, ".download");
        let selected_digest = receive_fixture_path(&final_path, ".digest");
        let selected_lock = receive_fixture_path(&final_path, ".download.lock");
        let cwd_file = cwd.join("incoming.bin");
        std::fs::write(&cwd_file, b"working-directory sentinel").unwrap();
        let digest = FileDigest { size: 6, modified: 31 };
        let digest_bytes = serde_json::to_vec(&digest).unwrap();
        if matches!(kind, "inspect" | "inspect-resume") {
            use std::os::unix::fs::MetadataExt;
            let resume = kind == "inspect-resume";
            std::fs::write(&final_path, b"abcdef").unwrap();
            filetime::set_file_mtime(&final_path,
                filetime::FileTime::from_unix_time(31, 0)).unwrap();
            if resume {
                write_receive_partial_fixture(&selected_download, b"abc").unwrap();
                std::fs::write(&selected_digest, &digest_bytes).unwrap();
                std::fs::write(cwd.join(".download"), b"x").unwrap();
                std::fs::write(cwd.join(".digest"), &digest_bytes).unwrap();
            }
            let identity = |path: &Path| std::fs::symlink_metadata(path)
                .map(|m| (m.dev(), m.ino(), m.mode(), m.len(), m.mtime(), m.mtime_nsec())).ok();
            let destination_identity = identity(&final_path);
            let partial_identity = identity(&selected_download);
            let digest_identity = identity(&selected_digest);
            let mut job = TransferJob::new_write(
                491, JobType::Generic, String::new(), parent.clone(),
                0, false, false, true,
            ).with_files(vec![FileEntry {
                name: "incoming.bin".into(), size: 6, modified_time: 31,
                ..Default::default()
            }]).unwrap();
            let inspected = job.inspect_receive_digest(&FileTransferDigest {
                id: 491, file_num: 0, file_size: 6, last_modified: 31,
                ..Default::default()
            }, resume).await;
            let mut path_exact = false;
            let mut metadata_exact = false;
            if let Ok((result, path)) = &inspected {
                path_exact = Path::new(path) == final_path;
                metadata_exact = matches!(result, DigestCheckResult::NeedConfirm(digest)
                    if digest.id == 491 && digest.file_num == 0
                        && digest.file_size == 6 && digest.last_modified == 31
                        && digest.transferred_size == if resume { 3 } else { 0 });
            }
            let absent = |path: &Path| matches!(std::fs::symlink_metadata(path),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound);
            return serde_json::json!({
                "kind": kind, "spelling": spelling, "invalid": invalid,
                "inspection_ok": inspected.is_ok(), "path_exact": path_exact,
                "metadata_exact": metadata_exact, "cache_committed": job.digest == digest,
                "destination_preserved": identity(&final_path) == destination_identity
                    && std::fs::read(&final_path).unwrap() == b"abcdef",
                "cwd_preserved": std::fs::read(&cwd_file).unwrap() == b"working-directory sentinel"
                    && if resume {
                        std::fs::read(cwd.join(".download")).ok().as_deref() == Some(&b"x"[..])
                            && std::fs::read(cwd.join(".digest")).ok().as_deref() == Some(digest_bytes.as_slice())
                    } else {
                        absent(&cwd.join(".download")) && absent(&cwd.join(".digest"))
                    },
                "sidecars_preserved": identity(&selected_download) == partial_identity
                    && identity(&selected_digest) == digest_identity
                    && if resume {
                        std::fs::read(&selected_download).unwrap() == b"abc"
                            && std::fs::read(&selected_digest).unwrap() == digest_bytes
                    } else { absent(&selected_download) && absent(&selected_digest) },
                "lease_retired": absent(&selected_lock) && absent(&cwd.join(".download.lock")),
            });
        }
        let result = if kind == "write" {
            let mut job = TransferJob::new_write(
                491, JobType::Generic, String::new(), parent.clone(),
                0, false, false, false,
            ).with_files(vec![FileEntry {
                name: "incoming.bin".into(), size: 6, modified_time: 31,
                ..Default::default()
            }]).unwrap();
            let result = match job.write(FileTransferBlock {
                id: 491, file_num: 0, data: b"abcdef".to_vec().into(),
                ..Default::default()
            }).await {
                Ok(()) => job.finalize_write(1).await,
                Err(error) => Err(error),
            };
            drop(job);
            result
        } else {
            assert_eq!(kind, "resume");
            // Independent native names are the oracle; do not use recv_sidecar_path here.
            write_receive_partial_fixture(&selected_download, b"abc").unwrap();
            std::fs::write(&selected_digest, &digest_bytes).unwrap();
            std::fs::write(cwd.join(".download"), b"bad").unwrap();
            std::fs::write(cwd.join(".digest"), &digest_bytes).unwrap();
            tokio::task::spawn_blocking(move || -> ResultType<()> {
                use std::io::Write;
                let (mut stream, mut claim) =
                    ReceiveWriteClaim::prepare_resume(final_path, digest, 6, 3)?;
                stream.write_all(b"def")?;
                stream.sync_all()?;
                drop(stream);
                claim.finish(6, 31)?;
                Ok(())
            }).await.unwrap()
        };
        let absent = |path: &Path| matches!(std::fs::symlink_metadata(path),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound);
        let destination_exact = std::fs::read(parent.join("incoming.bin"))
            .map(|bytes| bytes == b"abcdef").unwrap_or(false);
        let cwd_preserved = std::fs::read(&cwd_file).unwrap() == b"working-directory sentinel"
            && if kind == "resume" {
                std::fs::read(cwd.join(".download")).ok().as_deref() == Some(&b"bad"[..])
                    && std::fs::read(cwd.join(".digest")).ok().as_deref() == Some(digest_bytes.as_slice())
            } else {
                absent(&cwd.join(".download")) && absent(&cwd.join(".digest"))
            }
            && absent(&cwd.join(".download.lock"));
        serde_json::json!({
            "kind": kind, "spelling": spelling, "invalid": invalid,
            "operation_ok": result.is_ok(), "destination_exact": destination_exact,
            "cwd_preserved": cwd_preserved,
            "sidecars_retired": absent(&selected_download)
                && absent(&selected_digest) && absent(&selected_lock),
        })
    }

    #[cfg(target_os = "linux")]
    async fn assert_file_metadata_native_paths(kind: &str, test_name: &str) {
        const CASE: &str = "RUSTDESK_RECEIVE_NATIVE_PATH_CASE";
        let prefix = if kind.starts_with("inspect") {
            "FILE_METADATA_NATIVE_INSPECT="
        } else { "FILE_METADATA_NATIVE_PATH=" };
        if let Ok(case) = std::env::var(CASE) {
            let fields: Vec<_> = case.split('/').collect();
            assert_eq!(fields.len(), 3);
            assert_eq!(fields[0], kind);
            assert!(matches!(fields[1], "absolute" | "relative"));
            assert!(matches!(fields[2], "false" | "true"));
            let observation = file_metadata_native_path_case(
                kind, fields[1], fields[2] == "true",
            ).await;
            println!("{prefix}{observation}");
            return;
        }
        let mut passed = true;
        let mut cases = 0;
        for invalid in [false, true] {
            for spelling in ["absolute", "relative"] {
                let root = TestTempDir::new("rustdesk_receive_native_path");
                std::fs::create_dir_all(&root.path).unwrap();
                let output = tokio::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", test_name, "--show-output", "--test-threads=1"])
                    .env(CASE, format!("{kind}/{spelling}/{invalid}"))
                    .current_dir(&root.path)
                    .output().await.unwrap();
                assert!(output.status.success(),
                    "native path worker failed: {}", String::from_utf8_lossy(&output.stderr));
                assert!(output.stdout.len() < 16 * 1024);
                let stdout = std::str::from_utf8(&output.stdout).unwrap();
                let observations: Vec<_> = stdout.lines()
                    .filter_map(|line| line.strip_prefix(prefix))
                    .collect();
                assert_eq!(observations.len(), 1);
                let observation: serde_json::Value =
                    serde_json::from_str(observations[0]).unwrap();
                assert_eq!(observation["kind"], kind);
                assert_eq!(observation["spelling"], spelling);
                assert_eq!(observation["invalid"], invalid);
                let checks: &[&str] = if kind.starts_with("inspect") {
                    &["inspection_ok", "path_exact", "metadata_exact", "cache_committed",
                        "destination_preserved", "cwd_preserved", "sidecars_preserved", "lease_retired"]
                } else {
                    &["operation_ok", "destination_exact", "cwd_preserved", "sidecars_retired"]
                };
                passed &= checks.iter().all(|key| observation[*key] == true);
                println!("{prefix}{}", observations[0]);
                cases += 1;
            }
        }
        assert_eq!(cases, 4);
        assert!(passed, "receive artifacts and final writes must retain the native destination");
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn file_metadata_receive_native_path_writes_stay_with_destination() {
        assert_file_metadata_native_paths("write",
            "fs::tests::file_metadata_receive_native_path_writes_stay_with_destination").await;
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn file_metadata_receive_native_path_resumes_stay_with_destination() {
        assert_file_metadata_native_paths("resume",
            "fs::tests::file_metadata_receive_native_path_resumes_stay_with_destination").await;
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn file_metadata_receive_native_path_inspection_keeps_destination_identity() {
        assert_file_metadata_native_paths("inspect",
            "fs::tests::file_metadata_receive_native_path_inspection_keeps_destination_identity").await;
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn file_metadata_receive_native_path_resume_inspection_keeps_partial_identity() {
        assert_file_metadata_native_paths("inspect-resume",
            "fs::tests::file_metadata_receive_native_path_resume_inspection_keeps_partial_identity").await;
    }

    #[cfg(target_os = "linux")]
    async fn file_metadata_digest_fixture(
        source_seconds: i64,
        source_nanos: u32,
        destination_seconds: i64,
        destination_nanos: u32,
        destination_bytes: &[u8],
    ) -> bool {
        let tmp = TestTempDir::new("rustdesk_file_metadata_digest_precision");
        std::fs::create_dir_all(&tmp.path).unwrap();
        let source = tmp.join("source.bin");
        let destination = tmp.join("destination.bin");
        std::fs::write(&source, b"same").unwrap();
        std::fs::write(&destination, destination_bytes).unwrap();
        let source_time = filetime::FileTime::from_unix_time(source_seconds, source_nanos);
        let destination_time =
            filetime::FileTime::from_unix_time(destination_seconds, destination_nanos);
        filetime::set_file_mtime(&source, source_time).unwrap();
        filetime::set_file_mtime(&destination, destination_time).unwrap();
        for (path, expected) in [(&source, source_time), (&destination, destination_time)] {
            assert_eq!(filetime::FileTime::from_last_modification_time(
                &std::fs::metadata(path).unwrap()), expected);
        }

        let mut job = TransferJob::new_read(
            94, JobType::Generic, String::new(), source.clone(), 0, false, false, true,
        ).unwrap();
        assert!(!job.open_data_stream().await.unwrap());
        let (last_modified, file_size) = job.get_current_digest().await.unwrap();
        assert_eq!(last_modified, source_seconds as u64);
        assert_eq!(file_size, 4);
        let wire = FileTransferDigest {
            id: 94, file_num: 0, last_modified, file_size, ..Default::default()
        }.write_to_bytes().unwrap();
        let digest = FileTransferDigest::parse_from_bytes(&wire).unwrap();
        let result = inspect_write_destination(false, destination.to_str().unwrap(), &digest)
            .expect("inspect the real existing destination");
        let DigestCheckResult::NeedConfirm(inspected) = result else {
            panic!("an existing destination must still require an explicit overwrite decision");
        };
        assert_eq!((inspected.id, inspected.file_num), (94, 0));
        assert_eq!(inspected.last_modified, destination_seconds as u64);
        assert_eq!(inspected.file_size, destination_bytes.len() as u64);
        assert_eq!(inspected.transferred_size, 0);
        assert_eq!(std::fs::read(&source).unwrap(), b"same");
        assert_eq!(std::fs::read(&destination).unwrap(), destination_bytes);
        for (path, expected) in [(&source, source_time), (&destination, destination_time)] {
            assert_eq!(filetime::FileTime::from_last_modification_time(
                &std::fs::metadata(path).unwrap()), expected);
        }
        for suffix in [".download", ".digest", ".download.lock"] {
            assert!(!receive_fixture_path(&destination, suffix).exists());
        }
        println!("FILE_METADATA_DIGEST=observed source_seconds={source_seconds} source_nanos={source_nanos} destination_seconds={destination_seconds} destination_nanos={destination_nanos} destination_size={} identical={} confirmation=required unchanged=true", destination_bytes.len(), inspected.is_identical);
        inspected.is_identical
    }

    #[tokio::test]
    #[cfg(target_os = "linux")]
    async fn file_metadata_digest_matching_subseconds_keep_overwrite_hint() {
        let mut outcomes = Vec::new();
        for nanos in [0, 1, 500_123_456, 999_999_999] {
            outcomes.push(file_metadata_digest_fixture(
                1_600_000_000, nanos, 1_600_000_000, nanos, b"same").await);
        }
        assert!(outcomes.into_iter().all(|identical| identical));
    }

    #[tokio::test]
    #[cfg(target_os = "linux")]
    async fn file_metadata_digest_different_subseconds_use_wire_precision() {
        let mut outcomes = Vec::new();
        for (source, destination) in [(0, 1), (1, 0), (1, 999_999_999), (999_999_999, 1)] {
            outcomes.push(file_metadata_digest_fixture(
                1_600_000_000, source, 1_600_000_000, destination, b"same").await);
        }
        assert!(outcomes.into_iter().all(|identical| identical));
    }

    #[tokio::test]
    #[cfg(target_os = "linux")]
    async fn file_metadata_digest_epoch_fraction_keeps_zero_seconds() {
        let mut outcomes = Vec::new();
        for (source, destination) in [(0, 0), (0, 123_456_789), (123_456_789, 0),
            (999_999_999, 999_999_999)] {
            outcomes.push(file_metadata_digest_fixture(
                0, source, 0, destination, b"same").await);
        }
        assert!(outcomes.into_iter().all(|identical| identical));
    }

    #[tokio::test]
    #[cfg(target_os = "linux")]
    async fn file_metadata_digest_mismatched_seconds_and_sizes_stay_distinct() {
        let mut outcomes = Vec::new();
        for (seconds, bytes) in [(1_599_999_999, &b"same"[..]), (1_600_000_001, &b"same"[..]),
            (1_600_000_000, &b"sm"[..]), (1_600_000_000, &b"larger"[..])] {
            outcomes.push(file_metadata_digest_fixture(
                1_600_000_000, 500_123_456, seconds, 500_123_456, bytes).await);
        }
        assert!(outcomes.into_iter().all(|identical| !identical));
    }

    #[tokio::test]
    async fn file_metadata_next_digest_completes_the_previous_file() {
        let mut outcomes = Vec::new();
        for (case, sizes) in [[3usize, 5, 0], [0, 4, 2], [3, 3, 3]].iter().enumerate() {
            let tmp = TestTempDir::new("rustdesk_next_digest");
            let source = tmp.join("source");
            let target = tmp.join("target");
            std::fs::create_dir_all(&source).unwrap();
            std::fs::create_dir_all(&target).unwrap();
            for (index, size) in sizes.iter().enumerate() {
                let name = format!("{index}.zip");
                std::fs::write(source.join(&name), vec![b'a' + index as u8; *size]).unwrap();
                std::fs::write(target.join(&name), b"original").unwrap();
            }
            let mut sender = TransferJob::new_read(
                83, JobType::Generic, String::new(), source.clone(), 0, false, false, true,
            ).unwrap();
            let files = sender.files().clone();
            assert_eq!(files.len(), 3);
            let mut receiver = TransferJob::new_write(
                83, JobType::Generic, String::new(), target.clone(), 0, false, false, true,
            ).with_files(files.clone()).unwrap();
            let mut admitted = true;
            for (index, _) in files.iter().enumerate() {
                let (modified, size) = sender.init_data_stream_for_cm().await.unwrap().unwrap();
                let digest = FileTransferDigest {
                    id: 83, file_num: index as i32, file_size: size, last_modified: modified,
                    ..Default::default()
                };
                let inspected = match receiver.inspect_receive_digest(&digest, false).await {
                    Ok((result, _)) => result,
                    Err(error) => {
                        println!("RECEIVE_NEXT_DIGEST=refused case={case} file={index} error={error}");
                        admitted = false;
                        break;
                    }
                };
                assert_eq!(receiver.file_num(), index as i32);
                for previous in &files[..index] {
                    assert_eq!(std::fs::read(target.join(&previous.name)).unwrap(),
                               std::fs::read(source.join(&previous.name)).unwrap());
                }
                assert!(matches!(inspected, DigestCheckResult::NeedConfirm(_)));
                let confirmation = receiver.confirm_with_offset(index as i32, 0).await.unwrap();
                sender.confirm(&confirmation).await.unwrap();
                while sender.file_num() == index as i32 {
                    let block = sender.read().await.unwrap().unwrap();
                    assert_eq!(block.file_num, index as i32);
                    receiver.write(block).await.unwrap();
                }
            }
            let committed = admitted && receiver.finalize_write(sender.file_num()).await.is_ok();
            if !committed {
                receiver.retire_current_file_state().unwrap();
            }
            let exact = files.iter().all(|entry| {
                std::fs::read(target.join(&entry.name)).unwrap()
                    == std::fs::read(source.join(&entry.name)).unwrap()
            });
            let clean = files.iter().all(|entry| [".download", ".digest", ".download.lock"]
                .iter().all(|suffix| !receive_fixture_path(&target.join(&entry.name), suffix).exists()));
            let counted = receiver.finished_size() == sender.total_size()
                && sender.finished_size() == sender.total_size();
            println!("RECEIVE_NEXT_DIGEST=observed case={case} admitted={admitted} committed={committed} exact_bytes={exact} sidecars_absent={clean} counted={counted}");
            outcomes.push(committed && exact && clean && counted);
        }
        assert!(outcomes.into_iter().all(|passed| passed));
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
                ("past-list", 84, 3, 1), ("skipped-index", 84, 2, 1),
                ("wrong-size", 84, 1, 9)];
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
                    && receiver.data_stream.is_some() && receiver.receive_write_claim.is_some()
                    && std::fs::read(receive_fixture_path(&tmp.join("first.zip"), ".download")).unwrap() == b"abcd"[..prefix]
                    && !tmp.join("first.zip").exists() && !tmp.join("next.zip").exists()
                    && !receive_fixture_path(&tmp.join("next.zip"), ".download").exists();
                println!("RECEIVE_NEXT_DIGEST_REFUSAL=observed prefix={prefix} case={case} refused={} preserved={preserved}", result.is_err());
                assert!(result.is_err() && preserved);
            }
            receiver.retire_current_file_state().unwrap();
            assert_eq!(std::fs::read_dir(&tmp.path).unwrap().count(), 0);
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn file_metadata_inspection_failure_preserves_digest_cache() {
        let mut outcomes = Vec::new();
        for case in ["malformed-resume", "linked-destination", "pre-epoch"] {
            let tmp = TestTempDir::new("rustdesk_inspection_cache_failure");
            std::fs::create_dir_all(&tmp.path).unwrap();
            let path = tmp.join("incoming.bin");
            std::fs::write(&path, b"original").unwrap();
            let mut job = TransferJob::new_write(
                85, JobType::Generic, String::new(), tmp.path.clone(), 0, false, false, true,
            ).with_files(vec![FileEntry {
                name: "incoming.bin".into(), size: 3, ..Default::default()
            }]).unwrap();
            job.inspect_receive_digest(&FileTransferDigest {
                id: 85, file_num: 0, file_size: 3, last_modified: 17,
                ..Default::default()
            }, false).await.unwrap();
            if case == "malformed-resume" {
                write_receive_partial_fixture(receive_fixture_path(&path, ".download"), b"ne").unwrap();
                std::fs::write(receive_fixture_path(&path, ".digest"), b"not json").unwrap();
            } else if case == "linked-destination" {
                let target = tmp.join("target.bin");
                std::fs::rename(&path, &target).unwrap();
                std::os::unix::fs::symlink(&target, &path).unwrap();
            } else {
                filetime::set_file_mtime(&path, filetime::FileTime::from_unix_time(-1, 0)).unwrap();
                assert!(std::fs::metadata(&path).unwrap().modified().unwrap()
                    .duration_since(UNIX_EPOCH).is_err());
            }
            let before_time = std::fs::metadata(&path).unwrap().modified().unwrap();
            let before_link = std::fs::read_link(&path).ok();
            let before_download = std::fs::read(receive_fixture_path(&path, ".download")).ok();
            let before_digest = std::fs::read(receive_fixture_path(&path, ".digest")).ok();
            let result = job.inspect_receive_digest(&FileTransferDigest {
                id: 85, file_num: 0, file_size: 3, last_modified: 23,
                ..Default::default()
            }, case == "malformed-resume").await;
            let cache_preserved = job.digest == FileDigest { size: 3, modified: 17 };
            let objects_preserved = std::fs::read(&path).unwrap() == b"original"
                && std::fs::metadata(&path).unwrap().modified().unwrap() == before_time
                && std::fs::read_link(&path).ok() == before_link
                && std::fs::read(receive_fixture_path(&path, ".download")).ok() == before_download
                && std::fs::read(receive_fixture_path(&path, ".digest")).ok() == before_digest
                && !receive_fixture_path(&path, ".download.lock").exists();
            let unconfirmed = job.file_num() == 0 && !job.file_confirmed()
                && job.data_stream.is_none() && job.receive_write_claim.is_none()
                && job.finished_size() == 0 && job.transferred() == 0;
            println!("FILE_METADATA_INSPECTION_CACHE=observed case={case} refused={} cache_preserved={cache_preserved} objects_preserved={objects_preserved} unconfirmed={unconfirmed}", result.is_err());
            outcomes.push(result.is_err() && cache_preserved && objects_preserved && unconfirmed);
        }
        assert!(outcomes.into_iter().all(|passed| passed));
    }

    #[tokio::test]
    async fn file_metadata_inspection_cache_success_and_next_failure() {
        for case in ["missing", "existing", "resume"] {
            let tmp = TestTempDir::new("rustdesk_inspection_cache_success");
            std::fs::create_dir_all(&tmp.path).unwrap();
            let path = tmp.join("incoming.bin");
            if case != "missing" { std::fs::write(&path, b"original").unwrap(); }
            if case == "resume" {
                write_receive_partial_fixture(receive_fixture_path(&path, ".download"), b"ne").unwrap();
                std::fs::write(receive_fixture_path(&path, ".digest"),
                    json!(FileDigest { size: 3, modified: 23 }).to_string()).unwrap();
            }
            let mut job = TransferJob::new_write(
                86, JobType::Generic, String::new(), tmp.path.clone(), 0, false, false, true,
            ).with_files(vec![FileEntry {
                name: "incoming.bin".into(), size: 3, ..Default::default()
            }]).unwrap();
            let (result, inspected_path) = job.inspect_receive_digest(&FileTransferDigest {
                id: 86, file_num: 0, file_size: 3, last_modified: 23,
                ..Default::default()
            }, case == "resume").await.unwrap();
            let offset = match result {
                DigestCheckResult::NoSuchFile => { assert_eq!(case, "missing"); 0 }
                DigestCheckResult::NeedConfirm(digest) => {
                    assert_ne!(case, "missing");
                    assert_eq!(digest.transferred_size, if case == "resume" { 2 } else { 0 });
                    digest.transferred_size
                }
            };
            assert_eq!(Path::new(&inspected_path), path);
            assert_eq!(job.digest, FileDigest { size: 3, modified: 23 });
            job.confirm_with_offset(0, offset).await.unwrap();
            job.write(FileTransferBlock {
                id: 86, file_num: 0, data: b"new"[offset as usize..].to_vec().into(),
                ..Default::default()
            }).await.unwrap();
            job.finalize_write(1).await.unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), b"new");
            assert_eq!(std::fs::read_dir(&tmp.path).unwrap().count(), 1);
            println!("FILE_METADATA_INSPECTION_CACHE=control case={case} cached=true committed=true exact_bytes=true sidecars_absent=true");
        }
        let tmp = TestTempDir::new("rustdesk_next_inspection_failure");
        std::fs::create_dir_all(&tmp.path).unwrap();
        let mut job = TransferJob::new_write(
            87, JobType::Generic, String::new(), tmp.path.clone(), 0, false, false, true,
        ).with_files(vec![
            FileEntry { name: "first.bin".into(), size: 3, ..Default::default() },
            FileEntry { name: "next.bin".into(), size: 4, ..Default::default() },
        ]).unwrap();
        job.inspect_receive_digest(&FileTransferDigest {
            id: 87, file_num: 0, file_size: 3, last_modified: 17, ..Default::default()
        }, false).await.unwrap();
        job.write(FileTransferBlock {
            id: 87, file_num: 0, data: b"one".to_vec().into(), ..Default::default()
        }).await.unwrap();
        let next = tmp.join("next.bin");
        write_receive_partial_fixture(receive_fixture_path(&next, ".download"), b"ol").unwrap();
        std::fs::write(receive_fixture_path(&next, ".digest"), b"not json").unwrap();
        let result = job.inspect_receive_digest(&FileTransferDigest {
            id: 87, file_num: 1, file_size: 4, last_modified: 23, ..Default::default()
        }, true).await;
        let cache_preserved = job.digest == FileDigest { size: 3, modified: 17 };
        let previous_committed = std::fs::read(tmp.join("first.bin")).unwrap() == b"one";
        let next_preserved = !next.exists()
            && std::fs::read(receive_fixture_path(&next, ".download")).unwrap() == b"ol"
            && std::fs::read(receive_fixture_path(&next, ".digest")).unwrap() == b"not json"
            && !receive_fixture_path(&next, ".download.lock").exists();
        println!("FILE_METADATA_INSPECTION_CACHE=observed case=next-inspection refused={} cache_preserved={cache_preserved} previous_committed={previous_committed} next_preserved={next_preserved}", result.is_err());
        assert!(result.is_err() && cache_preserved && previous_committed && next_preserved);
    }

    #[tokio::test]
    async fn file_metadata_receive_digest_stays_bound_to_admitted_size() {
        let mut outcomes = Vec::new();
        for (case, incoming_size) in [
            ("zero", 0), ("short", 2), ("long", 4), ("maximum", u64::MAX),
            ("matching", 3),
        ] {
            let tmp = TestTempDir::new("rustdesk_receive_digest_binding");
            std::fs::create_dir_all(&tmp.path).unwrap();
            let path = tmp.join("incoming.bin");
            std::fs::write(&path, b"old!").unwrap();
            let mut job = TransferJob::new_write(
                81, JobType::Generic, String::new(), tmp.path.clone(), 0, false, false, true,
            ).with_files(vec![FileEntry {
                name: "incoming.bin".into(), size: 3, modified_time: 17,
                ..Default::default()
            }]).unwrap();
            // Observe cached state independently of the admission result, including refusal
            // that must preserve both fields from the previously admitted digest.
            let _ = job.inspect_receive_digest(&FileTransferDigest { id: job.id(), file_num: job.file_num(), file_size: 3, last_modified: 17, ..Default::default() }, false).await;
            let _ = job.inspect_receive_digest(&FileTransferDigest { id: job.id(), file_num: job.file_num(), file_size: incoming_size, last_modified: 23, ..Default::default() }, false).await;
            let admitted = job.digest.size == 3
                && job.digest.modified == if incoming_size == 3 { 23 } else { 17 };
            let unchanged = std::fs::read(&path).unwrap() == b"old!"
                && [".download", ".digest", ".download.lock"].iter()
                    .all(|suffix| !receive_fixture_path(&path, suffix).exists());
            println!("RECEIVE_DIGEST_ADMISSION=observed case={case} admitted={admitted} unchanged={unchanged}");
            outcomes.push(admitted && unchanged);
            if incoming_size == 3 {
                job.write(FileTransferBlock {
                    id: 81, file_num: 0, data: b"new".to_vec().into(),
                    ..Default::default()
                }).await.unwrap();
                job.finalize_write(1).await.unwrap();
                assert_eq!(std::fs::read(&path).unwrap(), b"new");
                assert_eq!(job.finished_size(), 3);
                assert!([".download", ".digest", ".download.lock"].iter()
                    .all(|suffix| !receive_fixture_path(&path, suffix).exists()));
                println!("RECEIVE_DIGEST_ADMISSION=observed case=roundtrip committed=true exact_bytes=true sidecars_absent=true");
            }
        }
        assert!(outcomes.into_iter().all(|passed| passed));
    }

    fn file_metadata_resume_fixture(
        tmp: &TestTempDir,
        stored_size: u64,
        partial: &[u8],
    ) -> (PathBuf, Vec<u8>) {
        std::fs::create_dir_all(&tmp.path).unwrap();
        let path = tmp.join("incoming.bin");
        std::fs::write(&path, b"original").unwrap();
        write_receive_partial_fixture(receive_fixture_path(&path, ".download"), partial).unwrap();
        let digest = json!(FileDigest { size: stored_size, modified: 1_600_000_000 })
            .to_string().into_bytes();
        std::fs::write(receive_fixture_path(&path, ".digest"), &digest).unwrap();
        (path, digest)
    }

    #[test]
    fn file_metadata_resume_inspection_refuses_overlong_partial() {
        let tmp = TestTempDir::new("rustdesk_resume_inspection_size");
        let (path, digest_before) = file_metadata_resume_fixture(&tmp, 3, b"long");
        let result = inspect_write_destination(true, path.to_str().unwrap(), &FileTransferDigest {
            id: 78, file_num: 0, file_size: 3, last_modified: 1_600_000_000,
            ..Default::default()
        });
        let advertised_offset = match &result {
            Ok(DigestCheckResult::NeedConfirm(digest)) => digest.transferred_size,
            _ => 0,
        };
        let unchanged = std::fs::read(&path).unwrap() == b"original"
            && std::fs::read(receive_fixture_path(&path, ".download")).unwrap() == b"long"
            && std::fs::read(receive_fixture_path(&path, ".digest")).unwrap() == digest_before
            && !receive_fixture_path(&path, ".download.lock").exists();
        println!("FILE_METADATA_RESUME=observed scope=inspection declared=3 available=4 refused={} advertised_offset={advertised_offset} unchanged={unchanged}", result.is_err());
        assert!(result.is_err() && unchanged);
        assert!(result.err().unwrap().to_string().contains("exceeds declared file size"));
    }

    #[tokio::test]
    async fn file_metadata_resume_admission_refuses_overlong_partial() {
        let mut outcomes = Vec::new();
        for stored_size in [3, 4] {
            let tmp = TestTempDir::new("rustdesk_resume_admission_size");
            let (path, digest_before) = file_metadata_resume_fixture(&tmp, stored_size, b"long");
            let mut job = TransferJob::new_write(
                79, JobType::Generic, String::new(), tmp.path.clone(), 0, false, false, true,
            ).with_files(vec![FileEntry {
                name: "incoming.bin".into(), size: 3, modified_time: 1_600_000_000,
                ..Default::default()
            }]).unwrap();
            // Exercise the resume sink's independent manifest bound even with a corrupt cache.
            job.digest = FileDigest { size: stored_size, modified: 1_600_000_000 };
            let result = job.confirm_with_offset(0, 1).await;
            let unadmitted = !job.file_confirmed() && job.data_stream.is_none()
                && job.receive_write_claim.is_none() && job.receive_file_offset == 0
                && job.finished_size() == 0 && job.transferred() == 0;
            let unchanged = std::fs::read(&path).unwrap() == b"original"
                && std::fs::read(receive_fixture_path(&path, ".download")).unwrap() == b"long"
                && std::fs::read(receive_fixture_path(&path, ".digest")).unwrap() == digest_before
                && !receive_fixture_path(&path, ".download.lock").exists();
            println!("FILE_METADATA_RESUME=observed scope=admission declared=3 digest_size={stored_size} available=4 refused={} unadmitted={unadmitted} unchanged={unchanged}", result.is_err());
            outcomes.push(result.is_err() && unadmitted && unchanged);
            job.retire_current_file_state().unwrap();
        }
        assert!(outcomes.into_iter().all(|passed| passed));
    }

    #[tokio::test]
    async fn file_metadata_resume_valid_prefixes_publish_exact_bytes() {
        for available in [1, 3] {
            let tmp = TestTempDir::new("rustdesk_resume_valid_size");
            let (path, _) = file_metadata_resume_fixture(&tmp, 3, &b"new"[..available]);
            let probe = inspect_write_destination(true, path.to_str().unwrap(), &FileTransferDigest {
                id: 80, file_num: 0, file_size: 3, last_modified: 1_600_000_000,
                ..Default::default()
            }).unwrap();
            match probe {
                DigestCheckResult::NeedConfirm(digest) => {
                    assert!(digest.is_identical);
                    assert_eq!(digest.transferred_size, available as u64);
                }
                _ => panic!("a matching valid prefix must be offered for resume"),
            }
            let mut job = TransferJob::new_write(
                80, JobType::Generic, String::new(), tmp.path.clone(), 0, false, false, true,
            ).with_files(vec![FileEntry {
                name: "incoming.bin".into(), size: 3, modified_time: 1_600_000_000,
                ..Default::default()
            }]).unwrap();
            job.inspect_receive_digest(&FileTransferDigest { id: job.id(), file_num: job.file_num(), file_size: 3, last_modified: 1_600_000_000, ..Default::default() }, false).await.unwrap();
            job.confirm_with_offset(0, available as u64).await.unwrap();
            if available < 3 {
                job.write(FileTransferBlock {
                    id: 80, file_num: 0, data: b"new"[available..].to_vec().into(),
                    ..Default::default()
                }).await.unwrap();
            }
            job.finalize_write(1).await.unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), b"new");
            assert_eq!(job.finished_size(), 3);
            for suffix in [".download", ".digest", ".download.lock"] {
                assert!(!receive_fixture_path(&path, suffix).exists());
            }
            println!("FILE_METADATA_RESUME=observed scope=valid declared=3 available={available} published=true exact_bytes=true sidecars=absent");
        }
    }

    #[test]
    fn file_metadata_manifest_refuses_unrepresentable_times() {
        for modified_time in [0, 1_600_000_000, u64::MAX, i64::MAX as u64 + 1] {
            let entry = FileEntry {
                name: "incoming.bin".into(),
                modified_time,
                size: 3,
                ..Default::default()
            };
            let decoded = FileEntry::parse_from_bytes(&entry.write_to_bytes().unwrap()).unwrap();
            let result = validate_transfer_file_list(None, &[decoded], 1);
            let expected = modified_time <= 1_600_000_000;
            println!("FILE_METADATA_MANIFEST=observed seconds={modified_time} accepted={}", result.is_ok());
            assert_eq!(result.is_ok(), expected);
            if let Err(error) = result {
                assert!(error.to_string().contains("modification time"));
            }
        }
    }

    #[test]
    fn file_metadata_job_refuses_bad_time_before_admission() {
        let tmp = TestTempDir::new("rustdesk_file_metadata_admission");
        std::fs::create_dir_all(&tmp.path).unwrap();
        let final_path = tmp.join("incoming.bin");
        std::fs::write(&final_path, b"original").unwrap();
        for modified_time in [u64::MAX, i64::MAX as u64 + 1] {
            let mut job = TransferJob::new_write(
                77, JobType::Generic, String::new(), tmp.path.clone(), 0, false, false, false,
            );
            let entry = FileEntry {
                name: "incoming.bin".into(), modified_time, size: 3, ..Default::default()
            };
            let result = job.set_files(vec![entry]);
            let unchanged = job.files.is_empty() && !job.files_admitted && job.total_size == 0
                && job.file_num == 0;
            let files_unchanged = std::fs::read(&final_path).unwrap() == b"original"
                && !receive_fixture_path(&final_path, ".download").exists()
                && !receive_fixture_path(&final_path, ".digest").exists()
                && !receive_fixture_path(&final_path, ".download.lock").exists();
            println!("FILE_METADATA_ADMISSION=observed seconds={modified_time} refused={} job_unchanged={unchanged} files_unchanged={files_unchanged}", result.is_err());
            assert!(result.is_err());
            assert!(unchanged && files_unchanged);
            job.set_files(vec![FileEntry {
                name: "incoming.bin".into(), modified_time: 1_600_000_000,
                size: 3, ..Default::default()
            }]).expect("a valid manifest remains admissible after refusal");
            assert_eq!(job.total_size, 3);
        }
    }

    #[cfg(unix)]
    #[test]
    fn file_metadata_sink_refuses_wrap_before_publication() {
        use std::io::Write;
        let tmp = TestTempDir::new("rustdesk_file_metadata_sink");
        std::fs::create_dir_all(&tmp.path).unwrap();
        let final_path = tmp.join("incoming.bin");
        std::fs::write(&final_path, b"original").unwrap();
        let (mut stream, mut claim) = ReceiveWriteClaim::start_new(
            final_path.clone(), FileDigest { size: 3, modified: 1_600_000_000 },
        ).unwrap();
        stream.write_all(b"new").unwrap();
        drop(stream);
        filetime::set_file_handle_times(&claim.download_file, None,
            Some(filetime::FileTime::from_unix_time(1_600_000_000, 0))).unwrap();
        let digest_path = receive_fixture_path(&final_path, ".digest");
        let digest_before = std::fs::read(&digest_path).unwrap();
        let result = claim.finish(3, u64::MAX);
        let published = claim.published;
        let observed_seconds = filetime::FileTime::from_last_modification_time(
            &claim.download_file.metadata().unwrap()).unix_seconds();
        let unchanged = observed_seconds == 1_600_000_000
            && std::fs::read(&final_path).unwrap() == b"original"
            && std::fs::read(&digest_path).ok().as_ref() == Some(&digest_before);
        let refused = result.is_err();
        claim.cleanup().expect("retire the exact claim after observing its outcome");
        println!("FILE_METADATA_SINK=observed seconds={} refused={refused} published={published} unchanged={unchanged} observed_seconds={observed_seconds}", u64::MAX);
        assert!(refused && !published && unchanged);
        assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::InvalidData);
    }

    #[cfg(unix)]
    #[test]
    fn file_metadata_valid_times_preserve_native_publication() {
        use std::io::Write;
        for modified in [0, 1_600_000_000] {
            let tmp = TestTempDir::new("rustdesk_file_metadata_valid");
            let final_path = tmp.join("incoming.bin");
            let (mut stream, mut claim) = ReceiveWriteClaim::start_new(
                final_path.clone(), FileDigest { size: 3, modified },
            ).unwrap();
            stream.write_all(b"new").unwrap();
            drop(stream);
            claim.finish(3, modified).unwrap();
            assert!(claim.published);
            assert_eq!(std::fs::read(&final_path).unwrap(), b"new");
            let observed = filetime::FileTime::from_last_modification_time(
                &std::fs::metadata(&final_path).unwrap());
            assert_eq!(observed.unix_seconds(), i64::try_from(modified).unwrap());
            assert_eq!(observed.nanoseconds(), 0);
            claim.cleanup().unwrap();
            for suffix in [".download", ".digest", ".download.lock"] {
                assert!(!receive_fixture_path(&final_path, suffix).exists());
            }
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
        use std::os::unix::io::AsRawFd;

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

        let error = unix_remove_directory_handle(
            parent.as_raw_fd(),
            &name,
            &directory,
            true,
            &mut EmptyDirectoryRemovalState::default(),
            0,
        )
        .expect_err("the changed root edge must fail exact final removal");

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

    #[test]
    fn r_s11hm_remove_empty_directory_tree_enforces_depth_bound() {
        let tmp = TestTempDir::new("rustdesk_remove_empty_tree_depth");
        let root = tmp.join("root");
        let mut current = root.clone();
        std::fs::create_dir_all(&current).expect("create depth-bound root");
        for _ in 0..=MAX_FILE_ENUM_DEPTH {
            current.push("d");
            std::fs::create_dir(&current).expect("create bounded-depth child");
        }

        let error = remove_empty_directory_tree(&root)
            .expect_err("a tree beyond the recursive depth bound must be refused");

        assert!(
            error
                .to_string()
                .contains(EMPTY_DIRECTORY_REMOVAL_BUDGET_EXCEEDED),
            "the refusal must identify the removal budget: {error}"
        );
        assert!(
            root.is_dir(),
            "a budget refusal must not report root removal"
        );
    }

    #[cfg(unix)]
    #[test]
    fn r_s11hm_remove_file_refuses_a_symlinked_parent() {
        use std::os::unix::fs::symlink;

        let tmp = TestTempDir::new("rustdesk_remove_file_symlink_parent");
        let base = tmp.join("base");
        let outside = tmp.join("outside");
        let sentinel = outside.join("sentinel.txt");
        std::fs::create_dir_all(&base).expect("create base directory");
        std::fs::create_dir_all(&outside).expect("create outside directory");
        std::fs::write(&sentinel, b"DO-NOT-TOUCH").expect("create outside sentinel");
        symlink(&outside, base.join("link")).expect("create parent symlink");

        remove_file(&get_string(&base.join("link/sentinel.txt")))
            .expect_err("file removal through a symlink parent must be refused");

        assert_eq!(
            std::fs::read(&sentinel).expect("read outside sentinel"),
            b"DO-NOT-TOUCH"
        );
    }

    fn new_file_entry(name: &str) -> FileEntry {
        let mut entry = FileEntry::new();
        entry.name = name.to_string();
        entry
    }

    // R-S8/R-A5: the receive-write open MUST refuse a symlink final component (the symlink TOCTOU),
    // so a local user racing a symlink swap cannot redirect the (root, on the §17 box) write to an
    // arbitrary file. This tests the no-follow open DIRECTLY — robust to the race timing.
    #[test]
    #[cfg(unix)]
    fn recv_write_no_follow_refuses_symlink_target() {
        let tmp = TestTempDir::new("rustdesk_nofollow_sym");
        let dl = tmp.join("downloads");
        std::fs::create_dir_all(&dl).expect("create downloads");
        let secret = tmp.join("secret.txt");
        std::fs::write(&secret, b"DO-NOT-OVERWRITE").expect("write secret");
        // a local attacker swaps the receive target for a symlink to the secret (after path validation)
        let target = dl.join("incoming.download");
        std::os::unix::fs::symlink(&secret, &target).expect("create symlink");
        // the no-follow open MUST fail (ELOOP) — never follow into `secret`
        let res = open_recv_write_no_follow_std(&target, true);
        assert!(
            res.is_err(),
            "O_NOFOLLOW must refuse a symlink final component"
        );
        // and the secret is untouched (the open failed before any truncate-through-the-symlink)
        assert_eq!(
            std::fs::read(&secret).expect("read secret"),
            b"DO-NOT-OVERWRITE",
            "the no-follow open must not have truncated the symlink target"
        );
    }

    // R-S8: the low-level no-follow open still supports a legitimate regular target. Product
    // receive admission separately requires exclusive creation for a new sidecar generation.
    #[test]
    fn recv_write_no_follow_allows_regular_target() {
        let tmp = TestTempDir::new("rustdesk_nofollow_ok");
        let dl = tmp.join("downloads");
        std::fs::create_dir_all(&dl).expect("create downloads");
        let target = dl.join("incoming.download");
        let target_s = target.to_str().expect("utf8 path");
        // a fresh target opens
        assert!(
            open_recv_write_no_follow_std(&target, true).is_ok(),
            "no-follow open must allow a fresh regular target"
        );
        assert!(target.exists());
        // the create-or-open primitive can re-open a regular target; a new receive does not use it
        assert!(
            open_recv_write_no_follow_std(Path::new(target_s), true).is_ok(),
            "no-follow open must allow an existing regular target"
        );
    }

    #[test]
    #[cfg(unix)]
    fn recv_write_no_follow_refuses_symlink_parent_component() {
        let tmp = TestTempDir::new("rustdesk_nofollow_parent");
        let downloads = tmp.join("downloads");
        let outside = tmp.join("outside");
        std::fs::create_dir_all(&downloads).expect("create downloads");
        std::fs::create_dir_all(&outside).expect("create outside");

        let link = downloads.join("link");
        std::os::unix::fs::symlink(&outside, &link).expect("create symlink parent");
        let target = link.join("incoming.download");

        let res = open_recv_write_no_follow_std(&target, true);
        assert!(
            res.is_err(),
            "openat parent walk must refuse symlink intermediate components"
        );
        assert!(
            !outside.join("incoming.download").exists(),
            "symlink parent must not redirect the receive write outside the destination tree"
        );
    }

    #[test]
    #[cfg(unix)]
    fn recv_finish_renameat_replaces_symlink_final_without_touching_target() {
        let tmp = TestTempDir::new("rustdesk_finish_renameat");
        let downloads = tmp.join("downloads");
        std::fs::create_dir_all(&downloads).expect("create downloads");
        let secret = tmp.join("secret.txt");
        std::fs::write(&secret, b"DO-NOT-OVERWRITE").expect("write secret");

        let final_path = downloads.join("incoming.txt");
        let download_path = receive_fixture_path(&final_path, ".download");
        let digest_path = receive_fixture_path(&final_path, ".digest");
        std::fs::write(&download_path, b"payload").expect("write download");
        std::fs::write(&digest_path, b"{}").expect("write digest");
        std::os::unix::fs::symlink(&secret, &final_path).expect("create symlink final");
        let download_file = open_staged_fixture(&download_path);
        let digest_file = open_staged_fixture(&digest_path);

        let mut published = false;
        let mut lease = ReceivePathLease::acquire(&final_path, false).expect("retain receive claim");
        finish_recv_write_at(&lease, &final_path, &download_file, &digest_file, 1, &mut published)
            .expect("finish receive write");
        lease.retire().expect("retire receive claim");
        assert!(published);

        assert_eq!(
            std::fs::read(&secret).expect("read secret"),
            b"DO-NOT-OVERWRITE",
            "renameat finalization must replace the symlink itself, not truncate its target"
        );
        assert_eq!(
            std::fs::read(&final_path).expect("read final"),
            b"payload",
            "final path should contain the received payload"
        );
    }

    #[test]
    #[cfg(unix)]
    fn recv_finish_reports_visible_but_uncertain_after_parent_sync_failure() {
        const EXPECT_FAULT: &str = "RUSTDESK_TEST_EXPECT_RECEIVE_PARENT_SYNC_FAILURE";

        let tmp = TestTempDir::new("rustdesk_finish_parent_sync");
        std::fs::create_dir_all(&tmp.path).expect("create receive directory");
        let final_path = tmp.join("incoming.txt");
        let download_path = receive_fixture_path(&final_path, ".download");
        let digest_path = receive_fixture_path(&final_path, ".digest");
        std::fs::write(&download_path, b"durable-payload").expect("write download");
        std::fs::write(&digest_path, b"{}").expect("write digest");
        let download_file = open_staged_fixture(&download_path);
        let digest_file = open_staged_fixture(&digest_path);

        let mut published = false;
        let mut lease = ReceivePathLease::acquire(&final_path, false).expect("retain receive claim");
        let result = finish_recv_write_at(
            &lease,
            &final_path,
            &download_file,
            &digest_file,
            1_600_000_000,
            &mut published,
        );
        if std::env::var_os(EXPECT_FAULT).is_some() {
            let error = result.expect_err("injected parent-directory fsync must be reported");
            assert!(
                error
                    .to_string()
                    .contains("visible, but commit durability is uncertain"),
                "post-publication failure must name the uncertain visible outcome: {}",
                error
            );
        } else {
            result.expect("ordinary parent-directory synchronization must succeed");
        }
        assert!(
            published,
            "rename success must irreversibly mark publication"
        );

        assert_eq!(
            std::fs::read(&final_path).expect("read visible final file"),
            b"durable-payload"
        );
        assert!(!download_path.exists(), ".download must be renamed away");
        assert!(!digest_path.exists(), ".digest must be removed");
        lease.retire().expect("retire receive claim");
    }

    #[test]
    #[cfg(unix)]
    fn recv_digest_read_no_follow_refuses_symlink_sidecar() {
        let tmp = TestTempDir::new("rustdesk_digest_nofollow");
        let downloads = tmp.join("downloads");
        std::fs::create_dir_all(&downloads).expect("create downloads");
        let secret = tmp.join("secret.json");
        std::fs::write(&secret, b"{\"size\":1,\"modified\":1}").expect("write secret");

        let digest = receive_fixture_path(&downloads.join("incoming.txt"), ".digest");
        std::os::unix::fs::symlink(&secret, &digest).expect("create digest symlink");

        let mut lease = ReceivePathLease::acquire(&downloads.join("incoming.txt"), false)
            .expect("acquire the exact inspection parent");
        let res = lease.read_sidecar(&recv_sidecar_path(&downloads.join("incoming.txt"), ".digest"), 4096);
        lease.retire().expect("retire the inspection lease");
        assert!(
            res.is_err(),
            "resume digest reads must not follow a symlink sidecar"
        );
    }

    // ---- R-S8/R-A5 Windows junction (IO_REPARSE_TAG_MOUNT_POINT) tests ----
    // These mirror the Unix `recv_write_no_follow_refuses_symlink_{parent_component,target}` tests
    // but plant an NTFS **junction** (which `is_symlink()` misses and which — unlike a symlink —
    // needs NO privilege to create, so it is the realistic local-attacker primitive on Windows).
    // They prove the NT `openat`-equivalent handle-relative walk closes the same parent/target
    // TOCTOU on Windows. Run in the §12.2 Windows build VM.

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
            make_junction(&root.join("nested/link"), &outside),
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

    #[cfg(windows)]
    #[test]
    fn r_s11hm_remove_file_refuses_a_junction_parent() {
        let tmp = TestTempDir::new("rustdesk_remove_file_junction_parent");
        let base = tmp.join("base");
        let outside = tmp.join("outside");
        let sentinel = outside.join("sentinel.txt");
        std::fs::create_dir_all(&base).expect("create base directory");
        std::fs::create_dir_all(&outside).expect("create outside directory");
        std::fs::write(&sentinel, b"DO-NOT-TOUCH").expect("create outside sentinel");
        assert!(
            make_junction(&base.join("link"), &outside),
            "mklink /J must create the parent junction"
        );

        remove_file(&get_string(&base.join("link/sentinel.txt")))
            .expect_err("file removal through a junction parent must be refused");

        assert_eq!(
            std::fs::read(&sentinel).expect("read outside sentinel"),
            b"DO-NOT-TOUCH"
        );
    }

    // (mandate #1) A junction planted as an INTERMEDIATE component must be REFUSED, and must not
    // redirect the write outside the destination tree.
    #[cfg(windows)]
    #[test]
    fn recv_write_no_follow_refuses_junction_parent_component() {
        let tmp = TestTempDir::new("rustdesk_nofollow_junction_parent");
        let downloads = tmp.join("downloads");
        let outside = tmp.join("outside");
        std::fs::create_dir_all(&downloads).expect("create downloads");
        std::fs::create_dir_all(&outside).expect("create outside");

        let link = downloads.join("link");
        assert!(
            make_junction(&link, &outside),
            "mklink /J must succeed (unprivileged junction creation)"
        );
        let target = link.join("incoming.download");

        let res = open_recv_write_no_follow_std(&target, true);
        assert!(
            res.is_err(),
            "the NT no-follow parent walk must refuse a junction intermediate component"
        );
        assert!(
            !outside.join("incoming.download").exists(),
            "a junction parent must not redirect the receive write outside the destination tree"
        );
    }

    // (mandate #3) A junction planted as the FINAL component (the received-file name) must be
    // REFUSED, and the junction's target directory must be left untouched.
    #[cfg(windows)]
    #[test]
    fn recv_write_no_follow_refuses_junction_final_component() {
        let tmp = TestTempDir::new("rustdesk_nofollow_junction_final");
        let downloads = tmp.join("downloads");
        let secret_dir = tmp.join("secret_dir");
        std::fs::create_dir_all(&downloads).expect("create downloads");
        std::fs::create_dir_all(&secret_dir).expect("create secret_dir");
        let sentinel = secret_dir.join("sentinel.txt");
        std::fs::write(&sentinel, b"DO-NOT-TOUCH").expect("write sentinel");

        let target = downloads.join("incoming.download");
        assert!(
            make_junction(&target, &secret_dir),
            "mklink /J must succeed (unprivileged junction creation)"
        );

        let res = open_recv_write_no_follow_std(&target, true);
        assert!(
            res.is_err(),
            "the NT no-follow open must refuse a junction final component"
        );
        assert_eq!(
            std::fs::read(&sentinel).expect("read sentinel"),
            b"DO-NOT-TOUCH",
            "a junction final component must not let the write reach the junction target"
        );
        assert!(
            !secret_dir.join("incoming.download").exists(),
            "no file must be created inside the junction's target directory"
        );
    }

    // (mandate #2) A legitimate non-junction nested path must SUCCEED — the walk must create the
    // real intermediate directories and open the target (the hardening never breaks a real
    // transfer), and re-opening an existing regular target must also succeed.
    #[cfg(windows)]
    #[test]
    fn recv_write_no_follow_allows_regular_nested_target_windows() {
        let tmp = TestTempDir::new("rustdesk_nofollow_ok_win");
        let downloads = tmp.join("downloads");
        std::fs::create_dir_all(&downloads).expect("create downloads");
        let target = downloads
            .join("sub")
            .join("deeper")
            .join("incoming.download");

        let opened = open_recv_write_no_follow_std(&target, true);
        assert!(
            opened.is_ok(),
            "the NT no-follow walk must allow a legit nested non-junction target: {:?}",
            opened.err()
        );
        assert!(target.exists());
        assert!(
            open_recv_write_no_follow_std(&target, true).is_ok(),
            "re-opening an existing regular target (re-download) must not be blocked"
        );
    }

    // Defense-in-depth: the cross-platform stat-based `validate_no_symlink_components` must reject a
    // junction component on Windows (`is_symlink()` alone would miss `IO_REPARSE_TAG_MOUNT_POINT`).
    #[cfg(windows)]
    #[test]
    fn validate_no_symlink_components_rejects_junction_windows() {
        let tmp = TestTempDir::new("rustdesk_validate_junction");
        let base = tmp.join("base");
        let outside = tmp.join("outside");
        std::fs::create_dir_all(&base).expect("create base");
        std::fs::create_dir_all(&outside).expect("create outside");

        let link = base.join("j");
        assert!(
            make_junction(&link, &outside),
            "mklink /J must succeed (unprivileged junction creation)"
        );

        let err = validate_no_symlink_components(&base, "j/payload.txt")
            .expect_err("a junction path component must be rejected on Windows");
        let msg = err.to_string();
        assert!(
            msg.contains("reparse-point") || msg.contains("junction") || msg.contains("symlink"),
            "the rejection must name the reparse-point/junction cause: {}",
            msg
        );
    }

    // The NT handle-relative finalize (rename `.download` -> final via
    // `NtSetInformationFile(FileRenameInformation, RootDirectory=parent)` + handle-set mtime) must
    // work end-to-end on a legitimate path.
    #[cfg(windows)]
    #[test]
    fn recv_finish_rename_windows_happy_path() {
        let tmp = TestTempDir::new("rustdesk_finish_win");
        let downloads = tmp.join("downloads");
        std::fs::create_dir_all(&downloads).expect("create downloads");
        let final_path = downloads.join("incoming.txt");
        let download_path = recv_sidecar_path(&final_path, ".download");
        let digest_path = recv_sidecar_path(&final_path, ".digest");
        std::fs::write(&download_path, b"payload").expect("write download");
        std::fs::write(&digest_path, b"{}").expect("write digest");
        let download_file =
            open_recv_file_no_follow_std(
                &download_path,
                false,
                ReceiveFileCreation::Existing,
                false,
                false,
            )
            .expect("open exact download");
        let digest_file = open_recv_file_no_follow_std(
            &digest_path,
            false,
            ReceiveFileCreation::Existing,
            false,
            false,
        )
        .expect("open exact digest");

        let mut published = false;
        finish_recv_write_no_follow(
            &final_path,
            &download_file,
            &digest_file,
            1_600_000_000,
            &mut published,
        )
        .expect("finish receive write");
        assert!(published);

        assert_eq!(
            std::fs::read(&final_path).expect("read final"),
            b"payload",
            "the NT handle-relative rename must move .download onto the final name"
        );
        assert!(!download_path.exists(), ".download must be renamed away");
        assert!(!digest_path.exists(), ".digest must be removed");
    }

    // The finalize path shares the parent walk, so a junction PARENT must be refused there too —
    // even when the `.download` is reachable through the junction, finalization must not proceed.
    #[cfg(windows)]
    #[test]
    fn recv_finish_refuses_junction_parent_windows() {
        let tmp = TestTempDir::new("rustdesk_finish_junction_parent");
        let downloads = tmp.join("downloads");
        let outside = tmp.join("outside");
        std::fs::create_dir_all(&downloads).expect("create downloads");
        std::fs::create_dir_all(&outside).expect("create outside");
        // stage the .download inside `outside` so it is reachable through the junction
        let download_path = outside.join("incoming.txt.download");
        let digest_path = outside.join("incoming.txt.digest");
        std::fs::write(&download_path, b"payload").expect("write download");
        std::fs::write(&digest_path, b"{}").expect("write digest");
        let download_file =
            open_recv_file_no_follow_std(
                &download_path,
                false,
                ReceiveFileCreation::Existing,
                false,
                false,
            )
            .expect("open exact download");
        let digest_file = open_recv_file_no_follow_std(
            &digest_path,
            false,
            ReceiveFileCreation::Existing,
            false,
            false,
        )
        .expect("open exact digest");

        let link = downloads.join("link");
        assert!(
            make_junction(&link, &outside),
            "mklink /J must succeed (unprivileged junction creation)"
        );
        let final_path = link.join("incoming.txt");

        let mut published = false;
        let res = finish_recv_write_no_follow(
            &final_path,
            &download_file,
            &digest_file,
            1,
            &mut published,
        );
        assert!(
            res.is_err(),
            "finalize must refuse a junction parent component (no rename through the junction)"
        );
        assert!(
            !outside.join("incoming.txt").exists(),
            "the rename must not have completed through the junction parent"
        );
        assert!(!published);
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
        assert!(receive_fixture_path(&tmp.join("incoming.bin"), ".download").exists());
        assert!(receive_fixture_path(&tmp.join("incoming.bin"), ".digest").exists());
        assert!(!tmp.join("incoming.bin").exists());

        let error = job
            .finalize_write(0)
            .await
            .expect_err("a terminal index that does not follow the active file must fail");
        assert!(error.to_string().contains("does not follow active file"));
        assert_eq!(job.file_num(), 0);
        assert!(receive_fixture_path(&tmp.join("incoming.bin"), ".download").exists());
        assert!(!tmp.join("incoming.bin").exists());

        job.finalize_write(1)
            .await
            .expect("the exact terminal index must commit");
        assert_eq!(job.file_num(), 1);
        assert_eq!(
            std::fs::read(tmp.join("incoming.bin")).expect("read committed receive file"),
            payload
        );
        assert!(!receive_fixture_path(&tmp.join("incoming.bin"), ".download").exists());
        assert!(!receive_fixture_path(&tmp.join("incoming.bin"), ".digest").exists());
    }

    #[tokio::test]
    async fn receive_write_refuses_done_before_the_admitted_file_list_ends() {
        let tmp = TestTempDir::new("rustdesk_receive_early_done");
        std::fs::create_dir_all(&tmp.path).expect("create receive directory");
        let payload = b"first file";
        let mut first = new_file_entry("first.bin");
        first.size = payload.len() as u64;
        let mut second = new_file_entry("second.bin");
        second.size = 1;
        let mut job = new_write_job_with_files(101, tmp.path.clone(), vec![first, second])
            .expect("admit both files");
        job.write(FileTransferBlock {
            id: 101,
            file_num: 0,
            data: payload.to_vec().into(),
            ..Default::default()
        })
        .await
        .expect("write the complete first file");

        for done_file_num in [2, 1] {
            job.finalize_write(done_file_num)
                .await
                .expect_err("Done cannot complete an unreceived admitted file");
            assert_eq!(job.file_num(), 0);
            assert_eq!(job.receive_file_offset, payload.len() as u64);
            assert!(job.data_stream.is_some());
            assert!(job.receive_write_claim.is_some());
            assert!(!tmp.join("first.bin").exists());
            assert!(!tmp.join("second.bin").exists());
            for suffix in [".download", ".digest", ".download.lock"] {
                assert!(receive_fixture_path(&tmp.join("first.bin"), suffix).exists());
                assert!(!receive_fixture_path(&tmp.join("second.bin"), suffix).exists());
            }
        }
        job.retire_current_file_state()
            .expect("retire the refused job's exact current claim");
        assert!(job.data_stream.is_none());
        assert!(job.receive_write_claim.is_none());
        assert_eq!(
            std::fs::read_dir(&tmp.path)
                .expect("read receive directory")
                .count(),
            0
        );
    }

    #[tokio::test]
    async fn receive_next_file_setup_failure_preserves_committed_file_and_foreign_digest() {
        let tmp = TestTempDir::new("rustdesk_receive_next_setup_failure");
        std::fs::create_dir_all(&tmp.path).expect("create receive directory");
        let foreign_path = receive_fixture_path(&tmp.join("second.bin"), ".digest");
        let foreign_bytes = b"foreign resume metadata";
        std::fs::write(&foreign_path, foreign_bytes).expect("stage foreign digest");
        #[cfg(unix)]
        let foreign_identity = {
            use std::os::unix::fs::MetadataExt;
            let metadata = std::fs::metadata(&foreign_path).expect("inspect foreign digest");
            (metadata.dev(), metadata.ino())
        };

        let mut first = new_file_entry("first.bin");
        first.size = 1;
        let mut second = new_file_entry("second.bin");
        second.size = 1;
        let mut job = new_write_job_with_files(214, tmp.path.clone(), vec![first, second])
            .expect("admit both files");
        job.write(FileTransferBlock {
            id: 214,
            file_num: 0,
            data: b"A".to_vec().into(),
            ..Default::default()
        })
        .await
        .expect("write complete first file");
        assert!(!tmp.join("first.bin").exists());

        let error = job
            .write(FileTransferBlock {
                id: 214,
                file_num: 1,
                data: b"B".to_vec().into(),
                ..Default::default()
            })
            .await
            .expect_err("next-file admission must preserve a foreign digest");
        assert_eq!(
            error
                .downcast_ref::<std::io::Error>()
                .map(|error| error.kind()),
            Some(std::io::ErrorKind::AlreadyExists)
        );
        assert_eq!(job.file_num(), 1);
        assert_eq!(job.receive_file_offset, 0);
        assert_eq!(job.finished_size(), 1);
        assert_eq!(job.transferred(), 1);
        assert!(job.data_stream.is_none());
        assert!(job.receive_write_claim.is_none());
        assert!(!tmp.join("second.bin").exists());
        for name in ["first.bin", "second.bin"] {
            assert!(!tmp.join(&format!("{name}.download")).exists());
            assert!(!receive_fixture_path(&tmp.join(name), ".download.lock").exists());
        }
        assert!(!receive_fixture_path(&tmp.join("first.bin"), ".digest").exists());

        job.finalize_write(2)
            .await
            .expect_err("a refused next file cannot complete the admitted list");
        job.retire_current_file_state()
            .expect("retire the failed job without adopting the foreign digest");
        assert_eq!(
            std::fs::read(tmp.join("first.bin")).expect("read committed file"),
            b"A"
        );
        assert_eq!(
            std::fs::read(&foreign_path).expect("read preserved digest"),
            foreign_bytes
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let metadata = std::fs::metadata(&foreign_path).expect("inspect preserved digest");
            assert_eq!((metadata.dev(), metadata.ino()), foreign_identity);
        }
        assert_eq!(
            std::fs::read_dir(&tmp.path)
                .expect("read final directory")
                .count(),
            2
        );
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
        assert!(job.receive_write_claim.is_none());
        assert_eq!(
            std::fs::read_dir(&tmp.path)
                .expect("read receive directory")
                .count(),
            2
        );
    }

    #[tokio::test]
    async fn receive_done_requires_successful_file_list_admission() {
        let tmp = TestTempDir::new("rustdesk_receive_unadmitted_done");
        std::fs::create_dir_all(&tmp.path).expect("create receive directory");
        let partial = receive_fixture_path(&tmp.join("older.bin"), ".download");
        let digest = receive_fixture_path(&tmp.join("older.bin"), ".digest");
        std::fs::write(&partial, b"older partial").expect("stage unowned partial file");
        std::fs::write(&digest, b"older digest").expect("stage unowned digest");
        let mut job = TransferJob::new_write(
            222,
            JobType::Generic,
            "remote".to_owned(),
            tmp.path.clone(),
            0,
            false,
            true,
            false,
        );

        for reject_list in [false, true] {
            if reject_list {
                job.set_files(vec![new_file_entry("../outside.bin")])
                    .expect_err("invalid file list cannot admit a transfer");
            }
            job.finalize_write(0)
                .await
                .expect_err("Done cannot turn a missing file list into an empty transfer");
            assert!(!job.files_admitted);
            assert!(job.files().is_empty());
            assert_eq!(job.file_num(), 0);
            assert_eq!(job.total_size(), 0);
            assert_eq!(job.finished_size(), 0);
            assert_eq!(job.transferred(), 0);
            assert!(job.data_stream.is_none());
            assert!(job.receive_write_claim.is_none());
        }

        job.set_files(Vec::new())
            .expect("explicitly admit an empty transfer");
        job.finalize_write(0)
            .await
            .expect("complete the admitted empty list");
        assert_eq!(
            std::fs::read(&partial).expect("read unowned partial"),
            b"older partial"
        );
        assert_eq!(
            std::fs::read(&digest).expect("read unowned digest"),
            b"older digest"
        );
        assert_eq!(
            std::fs::read_dir(&tmp.path)
                .expect("inspect receive directory")
                .count(),
            if cfg!(target_os = "linux") { 1 } else { 2 }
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
            assert!(job.receive_write_claim.is_none());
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
        for suffix in [".download", ".digest", ".download.lock"] {
            assert!(!receive_fixture_path(&tmp.join("incoming.bin"), suffix).exists());
        }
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
        assert!(job.receive_write_claim.is_none());
        for suffix in [".download", ".digest", ".download.lock"] {
            assert!(!receive_fixture_path(&tmp.join("incoming.bin"), suffix).exists());
        }
        job.retire_current_file_state()
            .expect("retire the refused exact receive generation");
        for suffix in [".download", ".digest", ".download.lock"] {
            assert!(!receive_fixture_path(&tmp.join("incoming.bin"), suffix).exists());
        }
    }

    #[tokio::test]
    async fn receive_write_refuses_a_changed_staging_length_before_publication() {
        use std::io::Write;

        let tmp = TestTempDir::new("rustdesk_receive_changed_length");
        std::fs::create_dir_all(&tmp.path).expect("create receive directory");
        let mut job =
            new_write_job(97, tmp.path.clone(), "incoming.bin").expect("create receive job");
        job.files[0].size = 4;
        job.write(FileTransferBlock {
            id: 97,
            file_num: 0,
            data: b"four".to_vec().into(),
            ..Default::default()
        })
        .await
        .expect("write the declared bytes");
        let Some(stream) = job.data_stream.as_mut() else {
            panic!("receive job must retain its admitted file stream");
        };
        stream
            .flush()
            .await
            .expect("settle the admitted write before changing staged length");
        let staged_path = receive_fixture_path(&tmp.join("incoming.bin"), ".download");
        assert_eq!(
            std::fs::read(&staged_path).expect("read settled bytes"),
            b"four"
        );
        std::fs::OpenOptions::new()
            .append(true)
            .open(&staged_path)
            .expect("open staged file through its existing name")
            .write_all(b"X")
            .expect("change staged inode length");
        assert_eq!(
            std::fs::read(&staged_path).expect("read changed bytes"),
            b"fourX"
        );

        let error = job
            .finalize_write(1)
            .await
            .expect_err("an externally changed staged length cannot be published");
        assert!(error.to_string().contains("has 5 bytes, expected 4"));
        assert!(!tmp.join("incoming.bin").exists());
        job.retire_current_file_state()
            .expect("retire the exact changed staging generation");
        for suffix in [".download", ".digest", ".download.lock"] {
            assert!(!receive_fixture_path(&tmp.join("incoming.bin"), suffix).exists());
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn receive_write_owns_native_io_until_retirement_can_close_the_stream() {
        use std::{future::Future, os::unix::fs::MetadataExt, task::Poll};

        // This synchronous test entry owns its runtime and exactly one blocking worker.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .max_blocking_threads(1)
            .enable_all()
            .build()
            .expect("create the native-write test runtime");
        runtime.block_on(async {
            let tmp = TestTempDir::new("rustdesk_receive_native_write_owner");
            std::fs::create_dir_all(&tmp.path).expect("create private receive directory");
            let staged_path = receive_fixture_path(&tmp.join("incoming.bin"), ".download");
            let mut job = new_write_job(99, tmp.path.clone(), "incoming.bin")
                .expect("create a real receive job");
            job.files[0].size = 2;
            job.write(FileTransferBlock {
                id: 99,
                file_num: 0,
                data: b"A".to_vec().into(),
                ..Default::default()
            })
            .await
            .expect("admit the first byte and exact receive claim");
            match job.data_stream.as_mut() {
                Some(file) => file.flush().await.expect("drain setup IO"),
                _ => panic!("receive job must own a native stream"),
            }
            let staged = std::fs::metadata(&staged_path).expect("identify the staged inode");
            let open_handles = || {
                std::fs::read_dir("/proc/self/fd")
                    .expect("observe this test process's native descriptors")
                    .filter(|entry| {
                        let path = entry.as_ref().expect("enumerate native descriptor").path();
                        match std::fs::metadata(path) {
                            Ok(metadata) => {
                                (metadata.dev(), metadata.ino()) == (staged.dev(), staged.ino())
                            }
                            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
                            Err(error) => panic!("cannot identify native descriptor: {}", error),
                        }
                    })
                    .count()
            };
            assert!(open_handles() > 0);

            let (started, ready) = tokio::sync::oneshot::channel();
            let (release, wait) = std::sync::mpsc::channel();
            let blocker = tokio::task::spawn_blocking(move || {
                started.send(()).expect("announce the occupied blocking worker");
                wait.recv_timeout(Duration::from_secs(10))
                    .expect("release the exact blocking worker");
            });
            ready.await.expect("wait for the occupied blocking worker");
            let mut write = Box::pin(job.write(FileTransferBlock {
                id: 99,
                file_num: 0,
                data: b"B".to_vec().into(),
                ..Default::default()
            }));
            let first_poll = std::future::poll_fn(|cx| Poll::Ready(write.as_mut().poll(cx))).await;
            match first_poll {
                Poll::Ready(result) => {
                    result.expect("a queued native write was reported as successful");
                    drop(write);
                    job.retire_current_file_state().expect("reported cleanup success");
                    let retained_handles = open_handles();
                    for suffix in [".download", ".digest", ".download.lock"] {
                        assert!(!receive_fixture_path(&tmp.join("incoming.bin"), suffix).exists());
                    }
                    eprintln!(
                        "RECEIVE_NATIVE_WRITE_OWNERSHIP_OBSERVED early_completion=true retired=true retained_handles={retained_handles}"
                    );
                    release.send(()).expect("release the worker after observing retirement");
                    blocker.await.expect("join the exact blocking worker");
                    panic!(
                        "receive operation returned before native IO; cleanup retained {} exact file handles",
                        retained_handles
                    );
                }
                Poll::Pending => {
                    assert_eq!(std::fs::read(&staged_path).expect("observe staged bytes"), b"A");
                    release.send(()).expect("release the worker for the owned native write");
                    write.await.expect("finish the actual native write");
                    blocker.await.expect("join the exact blocking worker");
                }
            }
            assert_eq!(std::fs::read(&staged_path).expect("observe completed bytes"), b"AB");
            assert_eq!(job.receive_file_offset, 2);
            assert_eq!(job.finished_size, 2);
            assert_eq!(job.transferred, 2);
            job.retire_current_file_state().expect("retire the completed exact stream");
            assert_eq!(open_handles(), 0, "retirement must close every exact native handle");
            for suffix in [".download", ".digest", ".download.lock"] {
                assert!(!receive_fixture_path(&tmp.join("incoming.bin"), suffix).exists());
            }
            assert!(!tmp.join("incoming.bin").exists());
        });
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn receive_write_refuses_a_real_partial_write_with_matching_staged_length() {
        const TEST_NAME: &str =
            "fs::tests::receive_write_refuses_a_real_partial_write_with_matching_staged_length";
        const CHILD_ENV: &str = "RUSTDESK_TEST_RECEIVE_FSIZE_CHILD";
        const RECEIPT: &str =
            "RECEIVE_WRITE_FAILURE_NATIVE=pass phase=write error=EFBIG partial=oNE! length=4 counters=unchanged final=absent sidecars=retired";

        if std::env::var_os(CHILD_ENV).is_none() {
            let output = tokio::process::Command::new(
                std::env::current_exe().expect("resolve the exact native test executable"),
            )
            .args(["--exact", TEST_NAME, "--nocapture", "--test-threads=1"])
            .env(CHILD_ENV, "1")
            .env_remove("RUST_BACKTRACE")
            .kill_on_drop(true)
            .output()
            .await
            .expect("run and join the private file-limit child");
            assert!(output.stdout.len() + output.stderr.len() <= 32_768);
            assert!(
                output.status.success(),
                "native partial-write child failed\nstdout:\n{}\nstderr:\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(
                String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .filter(|line| *line == RECEIPT)
                    .count(),
                1
            );
            return;
        }
        assert_eq!(std::env::var_os(CHILD_ENV), Some("1".into()));
        let arguments: Vec<_> = std::env::args().skip(1).collect();
        assert!(arguments.iter().map(String::as_str).eq(
            ["--exact", TEST_NAME, "--nocapture", "--test-threads=1"]
                .iter()
                .copied()
        ));
        assert_ne!(unsafe { crate::libc::geteuid() }, 0);
        assert_ne!(unsafe { crate::libc::getegid() }, 0);

        let tmp = TestTempDir::new("rustdesk_receive_real_partial_write");
        std::fs::create_dir_all(&tmp.path).expect("create private receive directory");
        let final_path = tmp.join("incoming.bin");
        let staged_path = receive_fixture_path(&tmp.join("incoming.bin"), ".download");
        write_receive_partial_fixture(&staged_path, b"old!").expect("seed an already full-length resume file");
        std::fs::write(
            receive_fixture_path(&tmp.join("incoming.bin"), ".digest"),
            serde_json::to_vec(&FileDigest {
                size: 4,
                modified: 17,
            })
            .expect("encode the exact resume digest"),
        )
        .expect("seed the resume digest");
        let mut job = new_write_job(98, tmp.path.clone(), "incoming.bin")
            .expect("create resumed receive job");
        job.files[0].size = 4;
        job.is_resume = true;
        job.inspect_receive_digest(&FileTransferDigest { id: job.id(), file_num: job.file_num(), file_size: 4, last_modified: 17, ..Default::default() }, false).await.expect("admit the matching resume digest");
        job.confirm(&FileTransferSendConfirmRequest {
            id: 98,
            file_num: 0,
            union: Some(fixture_resume_action(1, fixture_resume_prefix(4, b"o"))),
            ..Default::default()
        })
        .await
        .expect("admit the retained resume stream at offset one");

        // Process-scoped limits and signal disposition belong only to this exact child.
        let mut limit: crate::libc::rlimit = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe { crate::libc::getrlimit(crate::libc::RLIMIT_FSIZE, &mut limit) },
            0
        );
        assert!(limit.rlim_cur >= 4);
        assert_ne!(
            unsafe { crate::libc::signal(crate::libc::SIGXFSZ, crate::libc::SIG_IGN) },
            crate::libc::SIG_ERR
        );
        limit.rlim_cur = 3;
        assert_eq!(
            unsafe { crate::libc::setrlimit(crate::libc::RLIMIT_FSIZE, &limit) },
            0
        );
        let counters = (job.receive_file_offset, job.finished_size, job.transferred);
        let result = job
            .write(FileTransferBlock {
                id: 98,
                file_num: 0,
                data: b"NEW".to_vec().into(),
                ..Default::default()
            })
            .await;
        let published = final_path.exists();
        assert_eq!(
            std::fs::read(if published { &final_path } else { &staged_path })
                .expect("observe the actual kernel partial write"),
            b"oNE!"
        );
        eprintln!(
            "RECEIVE_WRITE_FAILURE_NATIVE_OBSERVED partial=oNE! length=4 published={} result_ok={}",
            published,
            result.is_ok()
        );
        let error = result.expect_err("the block write must return its native partial-write error");
        assert_eq!(
            error
                .downcast_ref::<std::io::Error>()
                .and_then(|error| error.raw_os_error()),
            Some(crate::libc::EFBIG)
        );
        assert!(!published);
        assert_eq!(job.file_num(), 0);
        assert_eq!(
            (job.receive_file_offset, job.finished_size, job.transferred),
            counters
        );
        assert!(job.data_stream.is_some());
        assert!(job.receive_write_claim.is_some());
        let completion_error = job
            .finalize_write(1)
            .await
            .expect_err("failed block progress cannot complete the file");
        assert!(completion_error.to_string().contains("has 1 bytes, expected 4"));
        job.retire_current_file_state()
            .expect("retire the failed exact receive generation");
        assert_eq!(std::fs::read_dir(&tmp.path).expect("inspect retired receive namespace").count(), 0);
        assert!(!final_path.exists());
        println!("\n{}", RECEIPT);
    }

    #[cfg(unix)]
    #[test]
    fn receive_post_publish_sync_failure_never_deletes_visible_file() {
        const EXPECT_FAULT: &str = "RUSTDESK_TEST_EXPECT_RECEIVE_JOB_SYNC_FAILURE";
        use std::io::Write;

        let tmp = TestTempDir::new("rustdesk_receive_job_sync_failure");
        std::fs::create_dir_all(&tmp.path).expect("create receive directory");
        let final_path = tmp.join("incoming.bin");
        let (mut stream, mut claim) =
            ReceiveWriteClaim::start_new(final_path, FileDigest::default())
                .expect("admit exact receive claim");
        stream
            .write_all(b"published-payload")
            .expect("write receive payload");

        let result = claim.finish(b"published-payload".len() as u64, 1_600_000_000);
        if std::env::var_os(EXPECT_FAULT).is_some() {
            let error = result.expect_err("injected final parent fsync must be reported");
            assert!(
                error
                    .to_string()
                    .contains("visible, but commit durability is uncertain"),
                "post-publication failure must remain distinguishable: {}",
                error
            );
            claim
                .cleanup()
                .expect("recover exact published receive durability");
        } else {
            result.expect("ordinary receive commit must be durable");
            drop(claim);
        }

        assert_eq!(
            std::fs::read(tmp.join("incoming.bin")).expect("read published file"),
            b"published-payload",
            "error cleanup must never delete or replace an irreversibly published generation"
        );
        assert!(!receive_fixture_path(&tmp.join("incoming.bin"), ".download").exists());
        assert!(!receive_fixture_path(&tmp.join("incoming.bin"), ".digest").exists());
        assert!(!receive_fixture_path(&tmp.join("incoming.bin"), ".download.lock").exists());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn abandoned_blocking_receive_result_retires_its_exact_sidecars() {
        let tmp = TestTempDir::new("rustdesk_receive_abandoned_open");
        let final_path = tmp.join("incoming.bin");
        let (staged_tx, staged_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let worker = tokio::task::spawn_blocking(move || {
            let opened = ReceiveWriteClaim::start_new(final_path, FileDigest::default())
                .expect("stage receive claim in blocking worker");
            staged_tx.send(()).expect("report staged receive claim");
            release_rx.recv().expect("await abandoned result release");
            opened
        });
        staged_rx.await.expect("blocking worker must stage a claim");
        assert!(receive_fixture_path(&tmp.join("incoming.bin"), ".download").exists());
        assert!(receive_fixture_path(&tmp.join("incoming.bin"), ".digest").exists());
        assert!(receive_fixture_path(&tmp.join("incoming.bin"), ".download.lock").exists());

        // Model cancellation at TransferJob::write's spawn_blocking await: the receiver
        // disappears while the blocking worker still owns its successful open result.
        drop(worker);
        release_tx.send(()).expect("release abandoned blocking worker");
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                if [".download", ".digest", ".download.lock"]
                    .iter()
                    .all(|suffix| !receive_fixture_path(&tmp.join("incoming.bin"), suffix).exists())
                {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("abandoned blocking result must retire its sidecars");
        assert!(!tmp.join("incoming.bin").exists());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn abandoned_blocking_finalize_error_retires_only_its_claim() {
        use std::io::Write;

        let tmp = TestTempDir::new("rustdesk_receive_abandoned_finish");
        let final_path = tmp.join("incoming.bin");
        let (mut stream, mut claim) =
            ReceiveWriteClaim::start_new(final_path.clone(), FileDigest::default())
                .expect("stage receive claim before finalization");
        stream
            .write_all(b"partial-before-finalization")
            .expect("write staged receive bytes");
        drop(stream);
        std::fs::create_dir(&final_path).expect("block publication with a directory");

        let (attempted_tx, attempted_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let worker = tokio::task::spawn_blocking(move || {
            let result = claim.finish(b"partial-before-finalization".len() as u64, 1_600_000_000);
            assert!(result.is_err(), "publication over a directory must fail");
            attempted_tx.send(()).expect("report finalization attempt");
            release_rx.recv().expect("await abandoned result release");
            (claim, result)
        });
        attempted_rx.await.expect("blocking worker must attempt finalization");
        assert!(receive_fixture_path(&tmp.join("incoming.bin"), ".download").exists());
        assert!(receive_fixture_path(&tmp.join("incoming.bin"), ".download.lock").exists());

        drop(worker);
        release_tx.send(()).expect("release abandoned finalization result");
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                if [".download", ".digest", ".download.lock"]
                    .iter()
                    .all(|suffix| !receive_fixture_path(&tmp.join("incoming.bin"), suffix).exists())
                {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("abandoned finalization result must retire its claim");
        assert!(final_path.is_dir(), "cleanup must not remove the unrelated destination");
    }

    #[tokio::test]
    async fn new_receive_refuses_existing_sidecars_without_changing_their_bytes() {
        for (suffix, original) in [
            (".download", &b"older-partial-payload"[..]),
            (".digest", &b"older-resume-digest"[..]),
        ] {
            let tmp = TestTempDir::new("rustdesk_receive_sidecar_collision");
            std::fs::create_dir_all(&tmp.path).expect("create receive directory");
            let sidecar = receive_fixture_path(&tmp.join("incoming.bin"), suffix);
            std::fs::write(&sidecar, original).expect("stage an older receive artifact");
            let mut job = new_write_job(94, tmp.path.clone(), "incoming.bin")
                .expect("create new receive job");

            job.write(FileTransferBlock {
                id: 94,
                file_num: 0,
                data: b"new-payload".to_vec().into(),
                ..Default::default()
            })
            .await
            .expect_err("a new receive must not adopt an existing sidecar");

            assert_eq!(
                std::fs::read(&sidecar).expect("read older artifact"),
                original,
                "the refused receive must preserve the older artifact"
            );
            assert!(!tmp.join("incoming.bin").exists());
            assert!(!receive_fixture_path(&tmp.join("incoming.bin"), ".download.lock").exists());
            let other_suffix = if suffix == ".download" {
                ".digest"
            } else {
                ".download"
            };
            assert!(!receive_fixture_path(&tmp.join("incoming.bin"), other_suffix).exists());
        }
    }

    #[tokio::test]
    async fn receive_destination_lease_is_cross_process_and_crash_resumable() {
        const TEST_NAME: &str =
            "fs::tests::receive_destination_lease_is_cross_process_and_crash_resumable";
        const ROLE_ENV: &str = "RUSTDESK_TEST_RECEIVE_LEASE_ROLE";
        const PATH_ENV: &str = "RUSTDESK_TEST_RECEIVE_LEASE_PATH";
        const FIRST: &[u8] = b"first-";
        const SECOND: &[u8] = b"second";
        const TOTAL_SIZE: u64 = (FIRST.len() + SECOND.len()) as u64;
        const MODIFIED: u64 = 17;

        if let Some(role) = std::env::var_os(ROLE_ENV) {
            let path = PathBuf::from(
                std::env::var_os(PATH_ENV).expect("receive lease worker path must be provided"),
            );
            if role == std::ffi::OsStr::new("owner") {
                let mut job =
                    new_write_job(90, path, "incoming.bin").expect("create owning receive job");
                job.files[0].size = TOTAL_SIZE;
                job.inspect_receive_digest(&FileTransferDigest { id: job.id(), file_num: job.file_num(), file_size: TOTAL_SIZE, last_modified: MODIFIED, ..Default::default() }, false).await.unwrap();
                job.write(FileTransferBlock {
                    id: 90,
                    file_num: 0,
                    data: FIRST.to_vec().into(),
                    ..Default::default()
                })
                .await
                .expect("admit the first process-owned partial download");
                let ready_path = job.path.join("receive-owner-ready");
                std::fs::write(ready_path, b"ready")
                    .expect("publish receive-owner readiness marker");
                std::thread::sleep(std::time::Duration::from_secs(60));
                panic!("receive-owner worker was not terminated by its parent");
            }
            if role == std::ffi::OsStr::new("contender") {
                let mut job =
                    new_write_job(91, path, "incoming.bin").expect("create competing receive job");
                job.files[0].size = TOTAL_SIZE;
                let inspected = job.inspect_receive_digest(&FileTransferDigest {
                    id: job.id(), file_num: job.file_num(), file_size: TOTAL_SIZE,
                    last_modified: MODIFIED, ..Default::default()
                }, false).await;
                let error = match inspected {
                    Err(error) => error,
                    Ok(_) => job.write(FileTransferBlock {
                        id: 91,
                        file_num: 0,
                        data: b"must-not-win".to_vec().into(),
                        ..Default::default()
                    })
                    .await
                    .expect_err("a second process must not acquire the live destination"),
                };
                assert!(
                    error
                        .to_string()
                        .contains("another receive job owns this destination"),
                    "unexpected competing-owner error: {}",
                    error
                );
                return;
            }
            if role == std::ffi::OsStr::new("resume") {
                let mut job =
                    new_write_job(92, path, "incoming.bin").expect("create resumed receive job");
                job.files[0].size = TOTAL_SIZE;
                job.is_resume = true;
                job.inspect_receive_digest(&FileTransferDigest { id: job.id(), file_num: job.file_num(), file_size: TOTAL_SIZE, last_modified: MODIFIED, ..Default::default() }, false).await.unwrap();
                job.confirm(&FileTransferSendConfirmRequest {
                    id: 92,
                    file_num: 0,
                    union: Some(fixture_resume_action(FIRST.len() as u32,
                        fixture_resume_prefix(TOTAL_SIZE, FIRST))),
                    ..Default::default()
                })
                .await
                .expect("reclaim the process-death-released destination lease");
                job.write(FileTransferBlock {
                    id: 92,
                    file_num: 0,
                    data: SECOND.to_vec().into(),
                    ..Default::default()
                })
                .await
                .expect("continue the exact partial download");
                job.finalize_write(1)
                    .await
                    .expect("commit the resumed destination generation");
                return;
            }
            panic!("unknown receive lease worker role: {:?}", role);
        }

        let tmp = TestTempDir::new("rustdesk_receive_process_lease");
        std::fs::create_dir_all(&tmp.path).expect("create receive directory");
        let run_worker = |role: &str| {
            std::process::Command::new(
                std::env::current_exe().expect("test executable path must be available"),
            )
            .args(["--exact", TEST_NAME, "--nocapture"])
            .env(ROLE_ENV, role)
            .env(PATH_ENV, &tmp.path)
            .output()
            .expect("launch receive lease worker")
        };

        let mut owner = std::process::Command::new(
            std::env::current_exe().expect("test executable path must be available"),
        )
        .args(["--exact", TEST_NAME, "--nocapture"])
        .env(ROLE_ENV, "owner")
        .env(PATH_ENV, &tmp.path)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("launch owning receive process");
        let ready_path = tmp.join("receive-owner-ready");
        for _ in 0..500 {
            if ready_path.exists() {
                break;
            }
            if owner
                .try_wait()
                .expect("inspect owning receive process")
                .is_some()
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        if !ready_path.exists() {
            if owner
                .try_wait()
                .expect("inspect failed owning receive process")
                .is_none()
            {
                owner
                    .kill()
                    .expect("terminate unresponsive owning receive process");
                owner
                    .wait()
                    .expect("reap unresponsive owning receive process");
            }
            panic!("owning receive process did not publish readiness");
        }

        let contender = run_worker("contender");
        assert!(
            contender.status.success(),
            "competing process failed\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&contender.stdout),
            String::from_utf8_lossy(&contender.stderr)
        );
        assert_eq!(
            std::fs::read(receive_fixture_path(&tmp.join("incoming.bin"), ".download")).expect("read owner partial"),
            FIRST,
            "the rejected process must not truncate or replace the owner's generation"
        );
        assert!(receive_fixture_path(&tmp.join("incoming.bin"), ".digest").exists());
        assert!(receive_fixture_path(&tmp.join("incoming.bin"), ".download.lock").exists());

        // Termination bypasses every Rust destructor. The kernel must release the advisory lock,
        // while the stable lock inode and exact partial generation remain available for resume.
        owner.kill().expect("terminate the owning receive process");
        let owner_status = owner.wait().expect("reap the owning receive process");
        assert!(!owner_status.success());
        assert!(receive_fixture_path(&tmp.join("incoming.bin"), ".download").exists());
        assert!(receive_fixture_path(&tmp.join("incoming.bin"), ".digest").exists());
        assert!(receive_fixture_path(&tmp.join("incoming.bin"), ".download.lock").exists());

        let resumed = run_worker("resume");
        assert!(
            resumed.status.success(),
            "resume process failed\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&resumed.stdout),
            String::from_utf8_lossy(&resumed.stderr)
        );
        assert_eq!(
            std::fs::read(tmp.join("incoming.bin")).expect("read resumed final file"),
            [FIRST, SECOND].concat()
        );
        assert!(!receive_fixture_path(&tmp.join("incoming.bin"), ".download").exists());
        assert!(!receive_fixture_path(&tmp.join("incoming.bin"), ".digest").exists());
        assert!(!receive_fixture_path(&tmp.join("incoming.bin"), ".download.lock").exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn receive_sidecar_hard_links_are_refused_without_mutation() {
        async fn exercise(sidecar_suffix: &str, job_id: i32) {
            let tmp = TestTempDir::new(&format!("rustdesk_receive_hardlink_{job_id}"));
            std::fs::create_dir_all(&tmp.path).expect("create receive directory");
            let secret = tmp.join("must-not-truncate");
            let secret_contents = format!("secret-{job_id}").into_bytes();
            std::fs::write(&secret, &secret_contents).expect("write hard-link target");
            let sidecar = receive_fixture_path(&tmp.join("incoming.bin"), sidecar_suffix);
            std::fs::hard_link(&secret, &sidecar)
                .expect("precreate receive sidecar as a hard link");

            let mut job = new_write_job(job_id, tmp.path.clone(), "incoming.bin")
                .expect("create receive-write job");
            job
                .write(FileTransferBlock {
                    id: job_id,
                    file_num: 0,
                    data: b"attacker-controlled-write".to_vec().into(),
                    ..Default::default()
                })
                .await
                .expect_err("a hard-linked receive sidecar must not be admitted");
            assert_eq!(
                std::fs::read(&secret).expect("read protected hard-link target"),
                secret_contents,
                "a refused receive must not alter a hard-linked target"
            );
            assert_eq!(std::fs::read(&sidecar).expect("preserve the refused sidecar"), secret_contents);
            assert!(!tmp.join("incoming.bin").exists());
            assert!(!receive_fixture_path(&tmp.join("incoming.bin"), ".download.lock").exists());
            if sidecar_suffix == ".download" {
                assert!(!receive_fixture_path(&tmp.join("incoming.bin"), ".digest").exists());
            } else {
                assert!(
                    !receive_fixture_path(&tmp.join("incoming.bin"), ".download").exists(),
                    "a separately admitted download must be cleaned by exact handle"
                );
            }
        }

        exercise(".download", 94).await;
        exercise(".digest", 95).await;
    }

    #[test]
    fn r_s11fj_confirmation_probe_retires_its_snapshot_lease() {
        let tmp = TestTempDir::new("rustdesk_receive_confirmation_lease");
        std::fs::create_dir_all(&tmp.path).expect("create receive directory");
        write_receive_partial_fixture(receive_fixture_path(&tmp.join("incoming.bin"), ".download"), b"partial")
            .expect("stage resumable download");
        let stored = FileDigest {
            size: 7,
            modified: 19,
        };
        std::fs::write(receive_fixture_path(&tmp.join("incoming.bin"), ".digest"), json!(stored).to_string())
            .expect("stage matching resume digest");
        let final_path = tmp.join("incoming.bin");
        let final_path = final_path
            .to_str()
            .expect("temporary receive path must be UTF-8");
        let result = inspect_write_destination(
            true,
            final_path,
            &FileTransferDigest {
                id: 96,
                file_num: 0,
                last_modified: stored.modified,
                file_size: stored.size,
                ..Default::default()
            },
        )
        .expect("take a coherent receive confirmation snapshot");
        match result {
            DigestCheckResult::NeedConfirm(digest) => assert_eq!(digest.transferred_size, 7),
            _ => panic!("matching resumable state must require confirmation"),
        }
        assert!(receive_fixture_path(&tmp.join("incoming.bin"), ".download").exists());
        assert!(receive_fixture_path(&tmp.join("incoming.bin"), ".digest").exists());
        assert!(
            !receive_fixture_path(&tmp.join("incoming.bin"), ".download.lock").exists(),
            "a read-only confirmation snapshot must not leave a lease inode behind"
        );

        let absent_parent = tmp.join("must-not-be-created");
        let absent_final = absent_parent.join("incoming.bin");
        let absent_final = absent_final
            .to_str()
            .expect("temporary absent receive path must be UTF-8");
        assert!(matches!(
            inspect_write_destination(false, absent_final, &FileTransferDigest::default())
                .expect("an absent confirmation path is not an error"),
            DigestCheckResult::NoSuchFile
        ));
        assert!(
            !absent_parent.exists(),
            "a read-only confirmation probe must not create destination directories"
        );
    }

    #[test]
    fn r_s11fj_invalid_resume_digest_is_explicit_and_preserved() {
        let tmp = TestTempDir::new("rustdesk_receive_confirmation_invalid_digest");
        std::fs::create_dir_all(&tmp.path).expect("create receive directory");
        write_receive_partial_fixture(receive_fixture_path(&tmp.join("incoming.bin"), ".download"), b"partial")
            .expect("stage resumable download");
        std::fs::write(receive_fixture_path(&tmp.join("incoming.bin"), ".digest"), b"not-json")
            .expect("stage invalid resume digest");
        let final_path = tmp.join("incoming.bin");
        let final_path = final_path
            .to_str()
            .expect("temporary receive path must be UTF-8");

        let error = match inspect_write_destination(
            true,
            final_path,
            &FileTransferDigest {
                id: 97,
                file_num: 0,
                last_modified: 19,
                file_size: 7,
                ..Default::default()
            },
        ) {
            Ok(_) => panic!("an invalid resume digest must not become an absent destination"),
            Err(error) => error,
        };
        assert!(!error.to_string().is_empty());

        assert_eq!(
            std::fs::read(receive_fixture_path(&tmp.join("incoming.bin"), ".download")).expect("read staged download"),
            b"partial"
        );
        assert_eq!(
            std::fs::read(receive_fixture_path(&tmp.join("incoming.bin"), ".digest")).expect("read staged digest"),
            b"not-json"
        );
        assert!(
            !receive_fixture_path(&tmp.join("incoming.bin"), ".download.lock").exists(),
            "failed read-only inspection must retire only its lease"
        );
    }

    #[test]
    fn r_s11fj_nonmatching_resume_digest_is_not_an_inspection_failure() {
        let tmp = TestTempDir::new("rustdesk_receive_confirmation_stale_digest");
        std::fs::create_dir_all(&tmp.path).expect("create receive directory");
        write_receive_partial_fixture(receive_fixture_path(&tmp.join("incoming.bin"), ".download"), b"partial")
            .expect("stage resumable download");
        let stored = FileDigest {
            size: 7,
            modified: 18,
        };
        std::fs::write(receive_fixture_path(&tmp.join("incoming.bin"), ".digest"), json!(stored).to_string())
            .expect("stage nonmatching resume digest");
        let final_path = tmp.join("incoming.bin");
        let final_path = final_path
            .to_str()
            .expect("temporary receive path must be UTF-8");

        assert!(matches!(
            inspect_write_destination(
                true,
                final_path,
                &FileTransferDigest {
                    id: 98,
                    file_num: 0,
                    last_modified: 19,
                    file_size: 7,
                    ..Default::default()
                },
            )
            .expect("valid stale resume metadata means no resumable offset"),
            DigestCheckResult::NoSuchFile
        ));

        assert!(receive_fixture_path(&tmp.join("incoming.bin"), ".digest").exists());
        assert!(receive_fixture_path(&tmp.join("incoming.bin"), ".download").exists());
        assert!(
            !receive_fixture_path(&tmp.join("incoming.bin"), ".download.lock").exists(),
            "read-only inspection must retire only its lease"
        );
    }

    #[test]
    fn r_s11fj_hard_linked_resume_sidecars_are_explicit_and_preserved() {
        for (linked_suffix, id) in [(".digest", 99), (".download", 100)] {
            let prefix = format!("rustdesk_receive_confirmation_linked_{id}");
            let tmp = TestTempDir::new(&prefix);
            std::fs::create_dir_all(&tmp.path).expect("create receive directory");
            let source = tmp.join("sidecar-source");
            let digest = br#"{"size":7,"modified":19}"#;
            if linked_suffix == ".digest" {
                std::fs::write(&source, digest).expect("stage digest source");
                std::fs::hard_link(&source, receive_fixture_path(&tmp.join("incoming.bin"), ".digest"))
                    .expect("stage hard-linked resume digest");
                write_receive_partial_fixture(receive_fixture_path(&tmp.join("incoming.bin"), ".download"), b"partial")
                    .expect("stage resumable download");
            } else {
                std::fs::write(receive_fixture_path(&tmp.join("incoming.bin"), ".digest"), digest)
                    .expect("stage resume digest");
                std::fs::write(&source, b"partial").expect("stage download source");
                std::fs::hard_link(&source, receive_fixture_path(&tmp.join("incoming.bin"), ".download"))
                    .expect("stage hard-linked resumable download");
            }
            let expected_source = std::fs::read(&source).expect("read staged source");
            let final_path = tmp.join("incoming.bin");
            let final_path = final_path
                .to_str()
                .expect("temporary receive path must be UTF-8");

            let error = match inspect_write_destination(
                true,
                final_path,
                &FileTransferDigest {
                    id,
                    file_num: 0,
                    last_modified: 19,
                    file_size: 7,
                    ..Default::default()
                },
            ) {
                Ok(_) => panic!("a linked resume sidecar must not authorize a resume decision"),
                Err(error) => error,
            };
            assert!(!error.to_string().is_empty());

            assert_eq!(
                std::fs::read(&source).expect("read preserved source"),
                expected_source
            );
            assert!(receive_fixture_path(&tmp.join("incoming.bin"), ".digest").exists());
            assert!(receive_fixture_path(&tmp.join("incoming.bin"), ".download").exists());
            assert!(
                !receive_fixture_path(&tmp.join("incoming.bin"), ".download.lock").exists(),
                "failed read-only inspection must retire only its lease"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn r_s11fj_destination_symlink_is_an_inspection_error() {
        let tmp = TestTempDir::new("rustdesk_receive_confirmation_symlink");
        std::fs::create_dir_all(&tmp.path).expect("create receive directory");
        let target = tmp.join("target.bin");
        std::fs::write(&target, b"do-not-follow").expect("stage symlink target");
        let final_path = tmp.join("incoming.bin");
        std::os::unix::fs::symlink(&target, &final_path).expect("stage destination symlink");
        let final_path_str = final_path
            .to_str()
            .expect("temporary receive path must be UTF-8");

        let error = match inspect_write_destination(
            false,
            final_path_str,
            &FileTransferDigest {
                id: 101,
                file_num: 0,
                last_modified: 19,
                file_size: 13,
                ..Default::default()
            },
        ) {
            Ok(_) => panic!("destination inspection must not follow a symlink"),
            Err(error) => error,
        };
        assert!(!error.to_string().is_empty());

        assert!(
            std::fs::symlink_metadata(&final_path)
                .expect("inspect destination link")
                .file_type()
                .is_symlink(),
            "read-only inspection must preserve the destination link"
        );
        assert_eq!(
            std::fs::read(&target).expect("read symlink target"),
            b"do-not-follow"
        );
        assert!(
            !receive_fixture_path(&tmp.join("incoming.bin"), ".download.lock").exists(),
            "failed read-only inspection must retire only its lease"
        );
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
        assert!(receive_fixture_path(&tmp.join("zero.bin"), ".download").exists());
        assert!(!receive_fixture_path(&tmp.join("two.bin"), ".download").exists());
        job.retire_current_file_state()
            .expect("clean exact partial receive generation");
        assert!(!receive_fixture_path(&tmp.join("zero.bin"), ".download").exists());
        assert!(!receive_fixture_path(&tmp.join("zero.bin"), ".digest").exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn r_s11fi_receive_finalize_refuses_a_replaced_staging_inode() {
        let tmp = TestTempDir::new("rustdesk_receive_replaced_inode");
        std::fs::create_dir_all(&tmp.path).expect("create receive directory");
        let mut job =
            new_write_job(93, tmp.path.clone(), "incoming.bin").expect("create receive-write job");
        job.files[0].size = b"owned-payload".len() as u64;
        job.write(FileTransferBlock {
            id: 93,
            file_num: 0,
            data: b"owned-payload".to_vec().into(),
            ..Default::default()
        })
        .await
        .expect("write the admitted staging inode");

        let download = receive_fixture_path(&tmp.join("incoming.bin"), ".download");
        let displaced = receive_fixture_path(&tmp.join("displaced"), ".download");
        std::fs::rename(&download, &displaced).expect("displace the admitted staging inode");
        std::fs::write(&download, b"replacement-must-survive")
            .expect("install a different regular staging inode");

        let error = job
            .finalize_write(1)
            .await
            .expect_err("finalize must not publish a re-resolved staging name");
        assert!(error.to_string().contains("generation changed"));
        assert!(!tmp.join("incoming.bin").exists());

        let cleanup_error = job
            .retire_current_file_state()
            .expect_err("cleanup must refuse a replaced receive generation");
        assert!(cleanup_error.to_string().contains("generation changed"));
        assert_eq!(
            std::fs::read(&download).expect("read replacement staging inode"),
            b"replacement-must-survive",
            "cleanup must not unlink an inode outside the job's generation"
        );
        assert_eq!(
            std::fs::read(&displaced).expect("read displaced admitted inode"),
            b"owned-payload"
        );
        assert!(!receive_fixture_path(&tmp.join("incoming.bin"), ".digest").exists());
        assert!(
            receive_fixture_path(&tmp.join("incoming.bin"), ".download.lock").exists(),
            "uncertain exact-artifact cleanup must preserve the stable lease marker"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn r_s11fi_receive_cleanup_accepts_an_already_unlinked_exact_digest() {
        let tmp = TestTempDir::new("rustdesk_receive_partial_finalize_cleanup");
        std::fs::create_dir_all(&tmp.path).expect("create receive directory");
        let mut job = new_write_job(94, tmp.path.clone(), "incoming.bin")
            .expect("create receive-write job");
        job.files[0].size = b"owned-payload".len() as u64;
        job.write(FileTransferBlock {
            id: 94,
            file_num: 0,
            data: b"owned-payload".to_vec().into(),
            ..Default::default()
        })
        .await
        .expect("write the admitted staging generation");

        let final_path = tmp.join("incoming.bin");
        let download = receive_fixture_path(&tmp.join("incoming.bin"), ".download");
        let digest = receive_fixture_path(&tmp.join("incoming.bin"), ".digest");
        let lock = receive_fixture_path(&tmp.join("incoming.bin"), ".download.lock");
        std::fs::create_dir(&final_path).expect("make publication destination incompatible");

        job.finalize_write(1)
            .await
            .expect_err("file publication over a directory must fail after digest removal");
        assert!(final_path.is_dir());
        assert!(download.exists());
        assert!(!digest.exists(), "finalization already removed the exact digest");

        job.retire_current_file_state()
            .expect("cleanup must accept the already-unlinked exact digest handle");
        assert!(final_path.is_dir());
        assert!(!download.exists());
        assert!(!digest.exists());
        assert!(!lock.exists(), "complete cleanup must retire the lease marker");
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
            assert!(job.receive_write_claim.is_none());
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
                assert!(receiver.receive_write_claim.is_none());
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
        assert!(job.receive_write_claim.is_none());
        for suffix in [".download", ".digest", ".download.lock"] {
            assert!(!receive_fixture_path(&tmp.join("incoming.bin"), suffix).exists());
        }
        job.retire_current_file_state()
            .expect("clean malformed-compression receive artifacts");
        assert!(!receive_fixture_path(&tmp.join("incoming.bin"), ".download").exists());
        assert!(!receive_fixture_path(&tmp.join("incoming.bin"), ".digest").exists());
    }

    #[tokio::test]
    async fn receive_refused_next_block_preserves_the_unpublished_current_file() {
        let tmp = TestTempDir::new("rustdesk_receive_refused_transition");
        std::fs::create_dir_all(&tmp.path).expect("create receive directory");
        let payload = b"complete first file";
        let mut first = new_file_entry("first.bin");
        first.size = payload.len() as u64;
        let mut second = new_file_entry("second.bin");
        second.size = 1;
        let mut job = new_write_job_with_files(213, tmp.path.clone(), vec![first, second])
            .expect("admit both files");
        job.write(FileTransferBlock {
            id: 213,
            file_num: 0,
            data: payload.to_vec().into(),
            ..Default::default()
        })
        .await
        .expect("stage the complete first file");
        let Some(stream) = job.data_stream.as_mut() else {
            panic!("receive fixture must retain its file stream");
        };
        stream.flush().await.expect("finish the fixture's pending write");
        let mut truncated = compress(b"Z").expect("encode the truncated fixture");
        assert!(truncated.pop().is_some());
        let oversized = compress(b"ZZ").expect("encode the oversized fixture");
        let finished_size = job.finished_size();
        let transferred = job.transferred();
        let digest = std::fs::read(receive_fixture_path(&tmp.join("first.bin"), ".digest")).expect("read admitted digest");

        for (data, compressed) in [
            (b"not a zstd frame".to_vec(), true),
            (truncated, true),
            (b"ZZ".to_vec(), false),
            (oversized, true),
        ] {
            job.write(FileTransferBlock {
                id: 213,
                file_num: 1,
                data: data.into(),
                compressed,
                ..Default::default()
            })
            .await
            .expect_err("invalid next-file payload must be refused before transition");
            assert!(
                !tmp.join("first.bin").exists(),
                "a refused block must not publish the preceding file"
            );
            assert!(!tmp.join("second.bin").exists());
            assert_eq!(job.file_num(), 0);
            assert_eq!(job.receive_file_offset, payload.len() as u64);
            assert_eq!(job.finished_size(), finished_size);
            assert_eq!(job.transferred(), transferred);
            assert!(job.data_stream.is_some());
            assert!(job.receive_write_claim.is_some());
            assert_eq!(
                std::fs::read(receive_fixture_path(&tmp.join("first.bin"), ".download")).expect("read current staging"),
                payload
            );
            assert_eq!(
                std::fs::read(receive_fixture_path(&tmp.join("first.bin"), ".digest")).expect("read unchanged digest"),
                digest
            );
            for suffix in [".download", ".digest", ".download.lock"] {
                assert!(receive_fixture_path(&tmp.join("first.bin"), suffix).exists());
                assert!(!receive_fixture_path(&tmp.join("second.bin"), suffix).exists());
            }
        }

        let valid = compress(b"Z").expect("encode valid next-file payload");
        job.write(FileTransferBlock {
            id: 213,
            file_num: 1,
            data: valid.into(),
            compressed: true,
            ..Default::default()
        })
        .await
        .expect("a valid compressed block may advance the file");
        job.finalize_write(2).await.expect("complete both admitted files");
        assert_eq!(std::fs::read(tmp.join("first.bin")).expect("read first file"), payload);
        assert_eq!(std::fs::read(tmp.join("second.bin")).expect("read second file"), b"Z");
        assert_eq!(job.finished_size(), payload.len() as u64 + 1);
        assert_eq!(std::fs::read_dir(&tmp.path).expect("read receive directory").count(), 2);
        assert!(job.data_stream.is_none());
        assert!(job.receive_write_claim.is_none());
    }

    #[tokio::test]
    async fn r_s11fi_receive_write_refuses_false_resume_and_retires_lease() {
        let tmp = TestTempDir::new("rustdesk_receive_resume");
        std::fs::create_dir_all(&tmp.path).expect("create receive directory");
        let download = receive_fixture_path(&tmp.join("incoming.bin"), ".download");
        let digest = receive_fixture_path(&tmp.join("incoming.bin"), ".digest");
        std::fs::create_dir(&download).expect("stage a non-file resume target");
        std::fs::write(&digest, b"{}").expect("stage resume digest");
        let mut job =
            new_write_job(83, tmp.path.clone(), "incoming.bin").expect("create resume job");
        job.is_resume = true;
        let request = FileTransferSendConfirmRequest {
            id: 83,
            file_num: 0,
            union: Some(fixture_resume_action(1, vec![0; 32].into())),
            ..Default::default()
        };

        let error = job
            .confirm(&request)
            .await
            .expect_err("an unopenable resume target must not be confirmed");
        assert!(!error.to_string().is_empty());
        assert!(!job.file_confirmed());
        assert!(job.data_stream.is_none());
        assert!(
            !receive_fixture_path(&tmp.join("incoming.bin"), ".download.lock").exists(),
            "a rejected resume must retire its idle lease marker"
        );
        job.retire_current_file_state()
            .expect("a job without a receive claim has nothing to clean");
        assert!(
            download.is_dir(),
            "cleanup must not delete a sidecar this job never opened"
        );
        assert!(digest.exists());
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
            for (size, allocation) in [(0, 1), (1, 2), (FILE_TRANSFER_BLOCK_SIZE, FILE_TRANSFER_BLOCK_SIZE)] {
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
        for (admitted_size, changed_size) in [(3, 0), (3, 2), (3, 6), (0, 3)] {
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
            assert_err_contains(error, "source length changed");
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
    async fn send_digest_refuses_changed_lengths_before_cm_wait() {
        assert_send_digest_size_admission(false).await;
    }

    #[tokio::test]
    async fn send_digest_refuses_changed_lengths_before_wire_publication() {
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
            assert!(job.receive_write_claim.is_some() && job.data_stream.is_some());
        }
        job.finish_current_write_file().await.unwrap();
        assert_eq!(std::fs::read(tmp.join("incoming.bin")).unwrap(), b"data");
        assert!(!job.resume());
        let mut fresh = TransferJob::new_write(
            314, JobType::Generic, "remote".into(), tmp.path.clone(),
            0, false, true, false,
        );
        assert!(!fresh.resume());
        assert!(!fresh.is_resume);
        assert!(fresh.receive_write_claim.is_none() && fresh.data_stream.is_none());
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

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    fn assert_receive_type_precedes_io_open(mode: &str, case: &str) {
        use std::os::unix::{ffi::OsStrExt, fs::{FileTypeExt, OpenOptionsExt}};

        if std::env::var("RUSTDESK_RECEIVE_PREOPEN_TEST_CHILD").as_deref() != Ok(mode) {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", case, "--nocapture", "--test-threads=1"])
                .env("RUSTDESK_RECEIVE_PREOPEN_TEST_CHILD", mode)
                .output().unwrap();
            assert!(output.status.success(),
                "isolated child status={:?}, stdout={:?}, stderr={:?}",
                output.status, String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr));
            let stdout = String::from_utf8(output.stdout).unwrap();
            let markers: Vec<_> = stdout.lines()
                .filter_map(|line| line.find("RECEIVE_PREOPEN_ADMISSION=pass ")
                    .map(|offset| &line[offset..])).collect();
            assert_eq!(markers.len(), 1);
            println!("{}", markers[0]);
            return;
        }

        let tmp = TestTempDir::new("rustdesk_receive_preopen");
        std::fs::create_dir_all(&tmp.path).unwrap();
        let target = tmp.join("target");
        let displaced = tmp.join("displaced");
        let calibration = tmp.join("calibration");
        let missing = mode == "create";
        let mut sentinel = if missing {
            None
        } else {
            std::fs::write(&target, b"ordinary").unwrap();
            Some(std::fs::File::open(&target).unwrap())
        };
        let parent = open_parent_dir_no_follow(&tmp.path, false).unwrap();
        let name = cstring_file_name(&target).unwrap();
        let acquired = LinuxRegularChild::acquire(&parent, &name).unwrap();
        if !missing {
            std::fs::rename(&target, &displaced).unwrap();
        }
        let target_c = std::ffi::CString::new(target.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { crate::libc::mkfifo(target_c.as_ptr(), 0o600) }, 0);
        let reader = std::fs::OpenOptions::new().read(true)
            .custom_flags(crate::libc::O_NONBLOCK | crate::libc::O_NOCTTY)
            .open(&target).expect("the private FIFO has a real reader");
        drop(std::fs::OpenOptions::new().write(true)
            .custom_flags(crate::libc::O_NONBLOCK | crate::libc::O_NOCTTY)
            .open(&target).expect("the private FIFO permits a real writer"));

        deny_nonexclusive_io_opens_for_test_child();
        assert!(unsafe { crate::libc::syscall(crate::libc::SYS_getpid) } > 0);
        for write in [false, true] {
            let error = std::fs::OpenOptions::new().read(!write).write(write)
                .custom_flags(crate::libc::O_NONBLOCK).open(&target).unwrap_err();
            assert_eq!(error.raw_os_error(), Some(crate::libc::EOWNERDEAD));
        }
        let path_only = std::fs::OpenOptions::new().read(true)
            .custom_flags(crate::libc::O_PATH | crate::libc::O_NOFOLLOW)
            .open(&target).expect("metadata-only admission remains available");
        assert!(path_only.metadata().unwrap().file_type().is_fifo());
        drop(path_only);
        let created = std::fs::OpenOptions::new().write(true).create_new(true)
            .open(&calibration).expect("exclusive creation remains available");
        assert!(created.metadata().unwrap().is_file());
        drop(created);
        assert_eq!(std::fs::OpenOptions::new().write(true).create_new(true)
            .open(&target).unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);

        let access = if mode == "read" { RegularFileAccess::Read } else { RegularFileAccess::Write };
        let creation = if missing { ReceiveFileCreation::OpenOrCreate } else { ReceiveFileCreation::Existing };
        let error = acquired.open(access, creation).unwrap_err();
        if let Some(file) = sentinel.as_mut() {
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(file, &mut bytes).unwrap();
            assert_eq!(bytes, b"ordinary");
        }
        drop(sentinel);
        drop(reader);
        drop(parent);
        std::fs::remove_file(&target).unwrap();
        std::fs::remove_file(&calibration).unwrap();
        if !missing { std::fs::remove_file(&displaced).unwrap(); }
        std::fs::remove_dir(&tmp.path).unwrap();
        let expected = if missing { std::io::ErrorKind::InvalidInput } else { std::io::ErrorKind::PermissionDenied };
        assert_eq!(error.kind(), expected,
            "replacement must be refused before any kernel-denied I/O open: {:?}", error);
        println!("RECEIVE_PREOPEN_ADMISSION=pass mode={} io_open=kernel-denied path_open=allowed exclusive_create=allowed original=unchanged cleanup=joined", mode);
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn receive_existing_read_refuses_fifo_swap_before_io_open() {
        assert_receive_type_precedes_io_open("read",
            "fs::tests::receive_existing_read_refuses_fifo_swap_before_io_open");
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn receive_existing_write_refuses_fifo_swap_before_io_open() {
        assert_receive_type_precedes_io_open("write",
            "fs::tests::receive_existing_write_refuses_fifo_swap_before_io_open");
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn receive_missing_create_refuses_fifo_swap_before_io_open() {
        assert_receive_type_precedes_io_open("create",
            "fs::tests::receive_missing_create_refuses_fifo_swap_before_io_open");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn receive_regular_acquisition_refuses_a_replaced_regular_file() {
        let tmp = TestTempDir::new("rustdesk_receive_regular_swap");
        std::fs::create_dir_all(&tmp.path).unwrap();
        let target = tmp.join("target");
        let displaced = tmp.join("displaced");
        let parent = open_parent_dir_no_follow(&tmp.path, false).unwrap();
        let name = cstring_file_name(&target).unwrap();
        for access in [RegularFileAccess::Read, RegularFileAccess::Write, RegularFileAccess::ReadWrite] {
            for creation in [ReceiveFileCreation::Existing, ReceiveFileCreation::OpenOrCreate] {
                std::fs::write(&target, b"original").unwrap();
                let acquired = LinuxRegularChild::acquire(&parent, &name).unwrap();
                std::fs::rename(&target, &displaced).unwrap();
                std::fs::write(&target, b"replacement").unwrap();
                assert_eq!(acquired.open(access, creation).unwrap_err().kind(),
                    std::io::ErrorKind::PermissionDenied);
                assert_eq!(std::fs::read(&target).unwrap(), b"replacement");
                assert_eq!(std::fs::read(&displaced).unwrap(), b"original");
                std::fs::remove_file(&target).unwrap();
                std::fs::remove_file(&displaced).unwrap();
            }
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn receive_regular_acquisition_preserves_creation_and_collision_semantics() {
        use std::io::{Read, Write};
        use std::os::unix::fs::{symlink, PermissionsExt};

        let tmp = TestTempDir::new("rustdesk_receive_acquisition");
        std::fs::create_dir_all(&tmp.path).unwrap();
        let target = tmp.join("target");
        let parent = open_parent_dir_no_follow(&tmp.path, false).unwrap();
        let name = cstring_file_name(&target).unwrap();
        assert_eq!(open_regular_child_no_follow(&parent, &name, RegularFileAccess::Read,
            ReceiveFileCreation::Existing).unwrap_err().kind(), std::io::ErrorKind::NotFound);
        let mut file = open_recv_file_no_follow_std(&target, false,
            ReceiveFileCreation::OpenOrCreate, false, true).unwrap();
        file.write_all(b"ordinary").unwrap();
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        drop(file);
        let mut read = open_existing_regular_no_follow(&target).unwrap();
        let mut bytes = Vec::new();
        read.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"ordinary");
        drop(read);
        assert_eq!(open_recv_file_no_follow_std(&target, true,
            ReceiveFileCreation::CreateNew, false, false).unwrap_err().kind(),
            std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&target).unwrap(), b"ordinary");
        drop(open_recv_file_no_follow_std(&target, false,
            ReceiveFileCreation::OpenOrCreate, false, false).unwrap());
        assert_eq!(std::fs::read(&target).unwrap(), b"ordinary");
        std::fs::remove_file(&target).unwrap();
        let missing = LinuxRegularChild::acquire(&parent, &name).unwrap();
        std::fs::write(&target, b"winner").unwrap();
        drop(missing.open(RegularFileAccess::ReadWrite, ReceiveFileCreation::OpenOrCreate).unwrap());
        assert_eq!(std::fs::read(&target).unwrap(), b"winner");
        let linked = tmp.join("linked");
        std::fs::hard_link(&target, &linked).unwrap();
        assert!(open_recv_file_no_follow_std(&target, true,
            ReceiveFileCreation::Existing, false, false).is_err());
        assert_eq!(std::fs::read(&linked).unwrap(), b"winner");
        std::fs::remove_file(&linked).unwrap();
        drop(open_recv_file_no_follow_std(&target, true,
            ReceiveFileCreation::Existing, false, false).unwrap());
        assert!(std::fs::read(&target).unwrap().is_empty());
        std::fs::remove_file(&target).unwrap();
        let mut created = open_recv_file_no_follow_std(&target, false,
            ReceiveFileCreation::CreateNew, false, false).unwrap();
        created.write_all(b"new").unwrap();
        drop(created);
        symlink(&target, &linked).unwrap();
        assert!(open_existing_regular_no_follow(&linked).is_err());
        assert!(open_recv_file_no_follow_std(&linked, true,
            ReceiveFileCreation::OpenOrCreate, false, false).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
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
        assert!(job.receive_write_claim.is_none());
        assert_eq!(job.finished_size(), 0);
        assert_eq!(job.transferred(), 0);
        assert_eq!(std::fs::read(&destination).unwrap(), b"old");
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
                let result = TransferJob::new_read_with_budget(
                    174,
                    JobType::Generic,
                    String::new(),
                    path.clone(),
                    file_num,
                    false,
                    false,
                    false,
                    FileEnumerationBudget::for_max_entries(8),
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
    async fn send_read_refuses_growth_beyond_admitted_size() {
        assert_send_read_refuses_length_change(3, false, 6).await;
    }

    #[tokio::test]
    async fn send_read_refuses_growth_after_admitted_eof() {
        assert_send_read_refuses_length_change(128 * 1024, true, 128 * 1024 + 1).await;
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

    async fn assert_send_resume_refuses_in_place_growth(open_before_growth: bool) {
        use std::io::Write;

        let tmp = TestTempDir::new("rustdesk_send_resume_admitted_size");
        std::fs::create_dir_all(&tmp.path).expect("create send directory");
        let source = tmp.join("source.bin");
        std::fs::write(&source, b"short").expect("create source");
        let mut job = TransferJob::new_read(
            176,
            JobType::Generic,
            String::new(),
            source.clone(),
            0,
            false,
            false,
            true,
        )
        .expect("admit five source bytes");
        assert_eq!(job.files()[0].size, 5);
        assert_eq!(job.total_size(), 5);
        if open_before_growth {
            let (_, size) = job
                .init_data_stream_for_cm()
                .await
                .expect("open source")
                .expect("announce source digest");
            assert_eq!(size, 5);
        }
        let mut writer = std::fs::OpenOptions::new()
            .append(true)
            .open(&source)
            .expect("open the same source for growth");
        writer
            .write_all(b"-growth")
            .expect("grow the source in place");
        assert_eq!(writer.metadata().expect("read grown length").len(), 12);
        let mut request = FileTransferSendConfirmRequest {
            id: 176,
            file_num: 0,
            union: Some(fixture_resume_action(6, vec![0; 32].into())),
            ..Default::default()
        };

        let error = job
            .confirm(&request)
            .await
            .expect_err("source growth must not admit an offset beyond the file-list size");
        assert!(error.to_string().contains("exceeds declared file size 5"));
        assert_eq!(job.data_stream.is_some(), open_before_growth);
        assert!(!job.file_confirmed());
        assert_eq!(job.file_is_waiting(), open_before_growth);
        assert_eq!(job.file_num(), 0);
        assert_eq!(job.finished_size(), 0);
        assert_eq!(job.transferred(), 0);
        assert_eq!(job.total_size(), 5);
        assert_eq!(job.files()[0].size, 5);
        assert!(job.receive_write_claim.is_none());
        if let Some(file) = job.data_stream.as_mut() {
            assert_eq!(
                file.stream_position().await.expect("read retained position"),
                0
            );
        }

        writer
            .set_len(5)
            .expect("restore the same source's admitted length");
        request.union = Some(fixture_resume_action(2, fixture_resume_prefix(5, b"sh")));
        job.confirm(&request).await.expect("admit a valid resume");
        assert!(job.file_confirmed());
        assert_eq!(job.finished_size(), 2);
        assert_eq!(job.transferred(), 2);
        let block = job
            .read()
            .await
            .expect("read resumed source")
            .expect("source suffix");
        assert!(!block.compressed);
        assert_eq!(block.file_num, 0);
        assert_eq!(block.data.as_ref(), b"ort");
        let eof = job.read().await.expect("read exact EOF").expect("EOF block");
        assert!(eof.data.is_empty());
        assert_eq!(eof.file_num, 0);
        assert_eq!(job.file_num(), 1);
        assert!(job.data_stream.is_none());
        assert!(job.job_completed());
        assert_eq!(job.finished_size(), 5);
        assert_eq!(job.transferred(), 5);
    }

    #[tokio::test]
    async fn send_resume_refuses_grown_retained_source_beyond_admitted_size() {
        assert_send_resume_refuses_in_place_growth(true).await;
    }

    #[tokio::test]
    async fn send_resume_refuses_grown_first_open_beyond_admitted_size() {
        assert_send_resume_refuses_in_place_growth(false).await;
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

    #[tokio::test]
    async fn confirmation_rejects_wrong_job_and_duplicate_progress() {
        let tmp = TestTempDir::new("rustdesk_receive_confirm_identity");
        std::fs::create_dir_all(&tmp.path).expect("create receive directory");
        write_receive_partial_fixture(receive_fixture_path(&tmp.join("incoming.bin"), ".download"), b"partial")
            .expect("stage partial download");
        std::fs::write(
            receive_fixture_path(&tmp.join("incoming.bin"), ".digest"),
            json!(FileDigest::default()).to_string(),
        )
        .expect("stage resume digest");
        let mut job =
            new_write_job(85, tmp.path.clone(), "incoming.bin").expect("create receive-write job");
        let mut request = FileTransferSendConfirmRequest {
            id: 999,
            file_num: 0,
            union: Some(fixture_resume_action(2, fixture_resume_prefix(job.files()[0].size, b"pa"))),
            ..Default::default()
        };

        let error = job
            .confirm(&request)
            .await
            .expect_err("a confirmation for another job must fail");
        assert!(error.to_string().contains("does not match active job"));
        assert!(!job.file_confirmed());
        assert_eq!(job.transferred(), 0);

        request.id = 85;
        job.confirm(&request)
            .await
            .expect("the exact first confirmation must succeed");
        assert!(job.file_confirmed());
        assert_eq!(job.transferred(), 2);
        assert_eq!(job.finished_size(), 2);

        let error = job
            .confirm(&request)
            .await
            .expect_err("a duplicate confirmation must not count progress twice");
        assert!(error.to_string().contains("already confirmed"));
        assert_eq!(job.transferred(), 2);
        assert_eq!(job.finished_size(), 2);
        job.retire_current_file_state()
            .expect("clean exact confirmed receive generation");
    }

    #[tokio::test]
    async fn resume_counter_overflow_does_not_publish_stream_ownership() {
        let tmp = TestTempDir::new("rustdesk_receive_resume_overflow");
        std::fs::create_dir_all(&tmp.path).expect("create receive directory");
        write_receive_partial_fixture(receive_fixture_path(&tmp.join("incoming.bin"), ".download"), b"partial")
            .expect("stage partial download");
        std::fs::write(receive_fixture_path(&tmp.join("incoming.bin"), ".digest"), b"{}").expect("stage resume digest");
        let mut job =
            new_write_job(86, tmp.path.clone(), "incoming.bin").expect("create receive-write job");
        job.transferred = u64::MAX;
        let request = FileTransferSendConfirmRequest {
            id: 86,
            file_num: 0,
            union: Some(fixture_resume_action(1, vec![0; 32].into())),
            ..Default::default()
        };

        let error = job
            .confirm(&request)
            .await
            .expect_err("overflowing resume accounting must fail");
        assert!(error.to_string().contains("counter overflow"));
        assert!(!job.file_confirmed());
        assert!(job.data_stream.is_none());
        assert!(job.receive_write_claim.is_none());
        assert_eq!(job.transferred(), u64::MAX);
        assert_eq!(job.finished_size(), 0);
    }

    #[tokio::test]
    async fn resume_confirmation_refuses_wrapped_offsets_and_preserves_files() {
        for receive in [false, true] {
            let tmp = TestTempDir::new("rustdesk_resume_wire_limit");
            std::fs::create_dir_all(&tmp.path).expect("create transfer directory");
            let source = tmp.join("source.zip");
            let download = receive_fixture_path(&tmp.join("incoming.bin"), ".download");
            let digest_path = receive_fixture_path(&tmp.join("incoming.bin"), ".digest");
            let digest = json!(FileDigest::default()).to_string();
            std::fs::write(&source, b"partial").expect("create send source");
            write_receive_partial_fixture(&download, b"pa").expect("stage receive prefix");
            std::fs::write(&digest_path, &digest).expect("stage receive digest");
            let mut job = if receive {
                let mut entry = new_file_entry("incoming.bin");
                entry.size = 7;
                new_write_job_with_files(219, tmp.path.clone(), vec![entry])
                    .expect("admit receive file")
            } else {
                let mut job = TransferJob::new_read(
                    219,
                    JobType::Generic,
                    "remote.zip".to_owned(),
                    source.clone(),
                    0,
                    false,
                    false,
                    true,
                )
                .expect("admit send source");
                job.init_data_stream_for_cm()
                    .await
                    .expect("retain send source");
                job
            };
            job.is_resume = true;
            job.set_file_is_waiting(true);

            for offset in [1u64 << 32, (1u64 << 32) + 2, 1u64 << 33, u64::MAX] {
                let error = job
                    .confirm_with_offset(0, offset)
                    .await
                    .expect_err("unrepresentable offset must not wrap into a confirmation");
                assert!(error.to_string().contains("exceeds the protocol limit"));
                assert_eq!(job.file_num(), 0);
                assert!(!job.file_confirmed());
                assert!(job.file_is_waiting());
                assert_eq!(job.finished_size(), 0);
                assert_eq!(job.transferred(), 0);
                assert_eq!(job.send_file_offset, 0);
                assert_eq!(job.receive_file_offset, 0);
                assert_eq!(job.data_stream.is_some(), !receive);
                assert!(job.receive_write_claim.is_none());
                assert_eq!(std::fs::read(&source).expect("read source"), b"partial");
                assert_eq!(std::fs::read(&download).expect("read prefix"), b"pa");
                assert_eq!(
                    std::fs::read_to_string(&digest_path).expect("read digest"),
                    digest
                );
                assert!(!receive_fixture_path(&tmp.join("incoming.bin"), ".download.lock").exists());
            }

            let request = job
                .confirm_with_offset(0, 2)
                .await
                .expect("valid resume after refusal");
            let wire = request.write_to_bytes().expect("encode admitted confirmation");
            let decoded = FileTransferSendConfirmRequest::parse_from_bytes(&wire)
                .expect("decode admitted confirmation");
            assert_eq!(decoded.id, 219);
            assert_eq!(decoded.file_num, 0);
            assert_eq!(decoded.resume().offset, 2);
            assert_eq!(job.finished_size(), 2);
            assert_eq!(job.transferred(), 2);
            if receive {
                job.write(FileTransferBlock {
                    id: 219,
                    file_num: 0,
                    data: b"rtial".to_vec().into(),
                    ..Default::default()
                })
                .await
                .expect("continue exact receive prefix");
                job.finalize_write(1)
                    .await
                    .expect("publish complete resumed file");
                assert_eq!(
                    std::fs::read(tmp.join("incoming.bin")).expect("read publication"),
                    b"partial"
                );
                for suffix in [".download", ".digest", ".download.lock"] {
                    assert!(!receive_fixture_path(&tmp.join("incoming.bin"), suffix).exists());
                }
            } else {
                let block = job
                    .read()
                    .await
                    .expect("read resumed source")
                    .expect("remaining bytes");
                assert_eq!(block.data.as_ref(), b"rtial");
            }
        }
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
                assert!(job.receive_write_claim.is_none());
            }
        }
    }

    fn receive_file_entries(count: usize) -> Vec<FileEntry> {
        (0..count)
            .map(|index| FileEntry {
                name: format!("entry-{index}.bin"),
                size: 4,
                entry_type: FileType::File.into(),
                ..Default::default()
            })
            .collect()
    }

    #[tokio::test]
    async fn default_receive_list_refuses_excess_before_admission_and_recovers() {
        let tmp = TestTempDir::new("rustdesk_receive_default_limit");
        std::fs::create_dir_all(&tmp.path).expect("create receive directory");
        std::fs::write(receive_fixture_path(&tmp.join("entry-0.bin"), ".download"), b"unowned partial")
            .expect("create unowned partial");
        std::fs::write(receive_fixture_path(&tmp.join("entry-0.bin"), ".digest"), b"unowned digest")
            .expect("create unowned digest");
        let mut job = TransferJob::new_write(
            224, JobType::Generic, String::new(), tmp.path.clone(), 0, false, true, false,
        );

        let error = job
            .set_files(receive_file_entries(DEFAULT_FILE_TRANSFER_MAX_FILES + 1))
            .expect_err("default receive admission must refuse one entry beyond its limit");
        assert_err_contains(error, "too many files");
        assert!(!job.files_admitted);
        assert!(job.files().is_empty());
        assert_eq!((job.total_size(), job.finished_size(), job.transferred()), (0, 0, 0));
        assert_eq!(job.file_num(), 0);
        assert!(job.data_stream.is_none());
        assert!(job.receive_write_claim.is_none());
        assert!(!tmp.join("entry-0.bin").exists());
        assert!(!receive_fixture_path(&tmp.join("entry-0.bin"), ".download.lock").exists());

        let mut entry = new_file_entry("recovered.bin");
        entry.size = 4;
        job.set_files(vec![entry]).expect("admit a valid list after refusal");
        job.write(FileTransferBlock {
            id: 224,
            file_num: 0,
            data: b"tail".to_vec().into(),
            ..Default::default()
        }).await.expect("write the valid receive block");
        job.finalize_write(1).await.expect("publish the complete valid file");
        assert_eq!(std::fs::read(tmp.join("recovered.bin")).unwrap(), b"tail");
        assert_eq!((job.finished_size(), job.transferred()), (4, 4));
        for suffix in [".download", ".digest", ".download.lock"] {
            assert!(!receive_fixture_path(&tmp.join("recovered.bin"), suffix).exists());
        }
        assert_eq!(std::fs::read(receive_fixture_path(&tmp.join("entry-0.bin"), ".download")).unwrap(), b"unowned partial");
        assert_eq!(std::fs::read(receive_fixture_path(&tmp.join("entry-0.bin"), ".digest")).unwrap(), b"unowned digest");
    }

    #[test]
    fn default_receive_builder_refuses_excess_entries() {
        let tmp = TestTempDir::new("rustdesk_receive_builder_limit");
        let error = new_write_job_with_files(
            225, tmp.path.clone(), receive_file_entries(DEFAULT_FILE_TRANSFER_MAX_FILES + 1),
        )
        .err()
        .expect("default receive builder must refuse one entry beyond its limit");
        assert_err_contains(error, "too many files");
        assert!(!tmp.path.exists());
    }

    #[test]
    fn default_receive_list_accepts_boundary_and_explicit_limits() {
        let tmp = TestTempDir::new("rustdesk_receive_list_boundary");
        let job = new_write_job_with_files(
            226, tmp.path.clone(), receive_file_entries(DEFAULT_FILE_TRANSFER_MAX_FILES),
        ).expect("the exact default boundary remains admissible");
        assert_eq!(job.files().len(), DEFAULT_FILE_TRANSFER_MAX_FILES);
        assert_eq!(job.total_size(), DEFAULT_FILE_TRANSFER_MAX_FILES as u64 * 4);
        assert!(job.files_admitted);

        let mut explicit = TransferJob::new_write(
            227, JobType::Generic, String::new(), tmp.path.clone(), 0, false, true, false,
        );
        let count = DEFAULT_FILE_TRANSFER_MAX_FILES + 1;
        explicit.set_files_with_limit(receive_file_entries(count), count)
            .expect("an explicit caller-supplied limit keeps its authority");
        assert_eq!(explicit.files().len(), count);
        assert_eq!(explicit.total_size(), count as u64 * 4);
        assert!(explicit.files_admitted);

        let mut limited = TransferJob::new_write(
            228, JobType::Generic, String::new(), tmp.path.clone(), 0, false, true, false,
        );
        limited.set_files_with_limit(receive_file_entries(3), 2)
            .expect_err("an explicit smaller limit must still refuse excess entries");
        assert!(!limited.files_admitted);
        limited.set_files_with_limit(receive_file_entries(2), 2)
            .expect("an explicit smaller limit remains inclusive and retryable");
        assert_eq!(limited.files().len(), 2);
        assert!(!tmp.path.exists());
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
        assert!(job.receive_write_claim.is_some());
        assert_eq!(std::fs::read(receive_fixture_path(&tmp.join("first.bin"), ".download")).unwrap(), b"first");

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
        assert!(job.receive_write_claim.is_none());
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
        assert_eq!(std::fs::read(receive_fixture_path(&tmp.join("incoming.bin"), ".download")).unwrap(), b"ab");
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
        assert!(job.receive_write_claim.is_none());
        assert_eq!(std::fs::read_dir(&tmp.path).unwrap().count(), 1);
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
        assert!(job.receive_write_claim.is_none());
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
                assert!(job.receive_write_claim.is_none());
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

    #[cfg(target_os = "linux")]
    fn assert_directory_entry_link_context(scenario: &str) {
        use std::os::unix::fs::symlink;

        let tmp = TestTempDir::new("rustdesk_directory_link_context");
        let source = tmp.join("source");
        let retained = tmp.join("retained");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::create_dir(tmp.join("target-dir")).unwrap();
        std::fs::write(tmp.join("target-file"), b"kept").unwrap();
        let (target, expected) = match scenario {
            "renamed" | "directory" => ("../target-dir", FileType::DirLink),
            "file" => ("../target-file", FileType::FileLink),
            "broken" => ("../missing", FileType::FileLink),
            _ => panic!("unknown link context fixture"),
        };
        symlink(target, source.join("link")).unwrap();
        let entries = DirectoryEntries::open(&source).unwrap()
            .map_entries(|entries| entries.collect::<Vec<_>>());
        std::fs::rename(&source, &retained).unwrap();
        if scenario != "renamed" {
            std::fs::create_dir(&source).unwrap();
            if scenario == "directory" {
                std::fs::write(source.join("link"), b"foreign").unwrap();
            } else {
                std::fs::create_dir(source.join("link")).unwrap();
            }
        }
        let mut usage = FileEnumerationUsage::default();
        let listed = read_directory_listing(entries, Path::new(""), true,
            FileEnumerationBudget::for_max_entries(8), &mut usage)
            .map(|listing| listing.entries).unwrap();
        assert_eq!(listed.len(), 1);
        println!("DIRECTORY_ENTRY_LINK=observed scenario={scenario} type={:?} charged={}",
            listed[0].entry_type.enum_value(), usage.entries);
        assert_eq!(listed[0].name, "link");
        assert_eq!(listed[0].entry_type.enum_value(), Ok(expected));
        assert_eq!(listed[0].size, 0);
        assert_eq!(usage.entries, 1);
        assert_eq!(std::fs::read_link(retained.join("link")).unwrap(), Path::new(target));
        assert_eq!(std::fs::read(tmp.join("target-file")).unwrap(), b"kept");
        assert!(tmp.join("target-dir").is_dir());
        assert!(!tmp.join("missing").exists());
        if scenario == "directory" {
            assert_eq!(std::fs::read(source.join("link")).unwrap(), b"foreign");
        } else if scenario != "renamed" { assert!(source.join("link").is_dir()); }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn directory_entry_link_directory_survives_parent_rename() {
        assert_directory_entry_link_context("renamed");
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn directory_entry_link_file_ignores_replacement_directory() {
        assert_directory_entry_link_context("file");
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn directory_entry_link_directory_ignores_replacement_file() {
        assert_directory_entry_link_context("directory");
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn directory_entry_link_broken_ignores_replacement_directory() {
        assert_directory_entry_link_context("broken");
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn directory_entry_link_root_alias_preserves_presentation_path() {
        use std::os::unix::fs::symlink;

        let tmp = TestTempDir::new("rustdesk_directory_link_alias");
        let source = tmp.join("source");
        let alias = tmp.join("alias");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::create_dir(tmp.join("target-dir")).unwrap();
        std::fs::write(tmp.join("target-file"), b"kept").unwrap();
        std::fs::write(source.join(".hidden"), b"hidden").unwrap();
        symlink(tmp.join("target-dir"), source.join("directory")).unwrap();
        symlink(tmp.join("target-file"), source.join("file")).unwrap();
        symlink(tmp.join("missing"), source.join("broken")).unwrap();
        symlink("source", &alias).unwrap();
        let listed = read_dir(&alias, false).unwrap();
        assert_eq!(listed.path, get_string(&alias));
        assert_eq!(listed.entries.len(), 3);
        for (name, kind) in [("directory", FileType::DirLink),
            ("file", FileType::FileLink), ("broken", FileType::FileLink)] {
            let entry = listed.entries.iter().find(|entry| entry.name == name).unwrap();
            assert_eq!(entry.entry_type.enum_value(), Ok(kind));
            assert_eq!(entry.size, 0);
        }
        assert_eq!(std::fs::read(tmp.join("target-file")).unwrap(), b"kept");
        assert_eq!(std::fs::read(source.join(".hidden")).unwrap(), b"hidden");
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn directory_entry_link_non_directory_roots_refuse_without_io() {
        let tmp = TestTempDir::new("rustdesk_directory_link_root_type");
        std::fs::create_dir_all(&tmp.path).unwrap();
        let file = tmp.join("file");
        let fifo = tmp.join("fifo");
        std::fs::write(&file, b"kept").unwrap();
        let name = cstring_from_os_str(fifo.as_os_str(), "fixture FIFO").unwrap();
        assert_eq!(unsafe { crate::libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        for path in [&file, &fifo] {
            let error = DirectoryEntries::open(path).err().expect("only directories are admitted");
            assert_eq!(error.raw_os_error(), Some(crate::libc::ENOTDIR));
        }
        assert_eq!(std::fs::read(file).unwrap(), b"kept");
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn directory_entry_link_contexts_retire_their_native_handles() {
        use std::os::unix::fs::MetadataExt;

        let tmp = TestTempDir::new("rustdesk_directory_link_handles");
        std::fs::create_dir_all(&tmp.path).unwrap();
        std::fs::write(tmp.join("one"), b"one").unwrap();
        std::fs::write(tmp.join("two"), b"two").unwrap();
        let metadata = std::fs::metadata(&tmp.path).unwrap();
        let handles = || std::fs::read_dir("/proc/self/fd").unwrap().filter(|entry| {
            match std::fs::metadata(entry.as_ref().unwrap().path()) {
                Ok(current) => (current.dev(), current.ino()) == (metadata.dev(), metadata.ino()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
                Err(error) => panic!("cannot observe directory handle: {error}"),
            }
        }).count();
        assert_eq!(handles(), 0);
        for limit in [1, 8, 1, 8] {
            let entries = DirectoryEntries::open(&tmp.path).unwrap()
                .map_entries(|entries| entries.collect::<Vec<_>>());
            assert!((1..=2).contains(&handles()));
            let mut usage = FileEnumerationUsage::default();
            let result = read_directory_listing(entries, Path::new(""), true,
                FileEnumerationBudget::for_max_entries(limit), &mut usage)
                .map(|listing| listing.entries);
            assert_eq!(result.is_ok(), limit == 8);
            if let Err(error) = result { assert_err_contains(error, FILE_ENUMERATION_BUDGET_EXCEEDED); }
            assert_eq!(handles(), 0);
        }
    }

    #[cfg(all(target_os = "linux", not(target_env = "musl")))]
    fn assert_directory_entry_parent_metadata(scenario: &str) {
        use std::os::unix::fs::symlink;

        let tmp = TestTempDir::new("rustdesk_directory_entry_parent");
        let source = tmp.join("source");
        let retained = tmp.join("retained");
        let foreign = tmp.join("foreign");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("entry"), b"original").unwrap();
        filetime::set_file_mtime(source.join("entry"),
            filetime::FileTime::from_unix_time(1_600_000_000, 0)).unwrap();
        let entries = DirectoryEntries::open(&source).unwrap().map_entries(|entries| {
            entries.collect::<std::io::Result<Vec<_>>>().unwrap()
                .into_iter().map(Ok).collect::<Vec<_>>()
        });
        assert_eq!(entries.entries.len(), 1);

        let expected = match scenario {
            "fresh" => {
                std::fs::write(source.join("entry"), b"updated").unwrap();
                filetime::set_file_mtime(source.join("entry"),
                    filetime::FileTime::from_unix_time(1_600_000_001, 0)).unwrap();
                Some((7, 1_600_000_001))
            }
            "renamed" => {
                std::fs::rename(&source, &retained).unwrap();
                Some((8, 1_600_000_000))
            }
            "directory" => {
                std::fs::rename(&source, &retained).unwrap();
                std::fs::create_dir_all(source.join("entry")).unwrap();
                Some((8, 1_600_000_000))
            }
            "symlink" => {
                std::fs::rename(&source, &retained).unwrap();
                std::fs::create_dir(&foreign).unwrap();
                std::fs::write(foreign.join("entry"), b"foreign replacement").unwrap();
                symlink(&foreign, &source).unwrap();
                Some((8, 1_600_000_000))
            }
            "vanished" => {
                std::fs::rename(&source, &retained).unwrap();
                std::fs::remove_file(retained.join("entry")).unwrap();
                std::fs::create_dir(&source).unwrap();
                std::fs::write(source.join("entry"), b"foreign replacement").unwrap();
                None
            }
            _ => panic!("unknown parent fixture scenario"),
        };
        let mut usage = FileEnumerationUsage::default();
        let listed = read_directory_listing(entries, Path::new(""), true,
            FileEnumerationBudget::for_max_entries(8), &mut usage).map(|listing| listing.entries)
            .expect("read metadata from the enumerated parent");
        println!("DIRECTORY_ENTRY_PARENT=observed scenario={scenario} listed={} charged={} fields={:?}",
            listed.len(), usage.entries,
            listed.iter().map(|e| (e.entry_type.enum_value(), e.size, e.modified_time))
                .collect::<Vec<_>>());
        assert_eq!(usage.entries, 1);
        match expected {
            Some((size, modified_time)) => {
                assert_eq!(listed.len(), 1);
                assert_eq!(listed[0].name, "entry");
                assert_eq!(listed[0].entry_type.enum_value(), Ok(FileType::File));
                assert_eq!(listed[0].size, size);
                assert_eq!(listed[0].modified_time, modified_time);
                assert!(!listed[0].is_hidden);
            }
            None => assert!(listed.is_empty(), "another parent cannot revive a vanished entry"),
        }
        if scenario == "fresh" {
            assert_eq!(std::fs::read(source.join("entry")).unwrap(), b"updated");
        } else if scenario != "vanished" {
            assert_eq!(std::fs::read(retained.join("entry")).unwrap(), b"original");
        } else {
            assert!(!retained.join("entry").exists());
        }
        if scenario == "symlink" || scenario == "vanished" {
            assert_eq!(std::fs::read(source.join("entry")).unwrap(), b"foreign replacement");
        }
        if scenario == "directory" { assert!(source.join("entry").is_dir()); }
    }

    #[test]
    #[cfg(all(target_os = "linux", not(target_env = "musl")))]
    fn directory_entry_parent_rename_retains_its_live_file() {
        assert_directory_entry_parent_metadata("renamed");
    }

    #[test]
    #[cfg(all(target_os = "linux", not(target_env = "musl")))]
    fn directory_entry_parent_replacement_cannot_supply_a_different_type() {
        assert_directory_entry_parent_metadata("directory");
    }

    #[test]
    #[cfg(all(target_os = "linux", not(target_env = "musl")))]
    fn directory_entry_parent_symlink_cannot_supply_foreign_metadata() {
        assert_directory_entry_parent_metadata("symlink");
    }

    #[test]
    #[cfg(all(target_os = "linux", not(target_env = "musl")))]
    fn directory_entry_parent_replacement_cannot_revive_a_vanished_file() {
        assert_directory_entry_parent_metadata("vanished");
    }

    #[test]
    #[cfg(all(target_os = "linux", not(target_env = "musl")))]
    fn directory_entry_parent_metadata_reads_fresh_child_changes() {
        assert_directory_entry_parent_metadata("fresh");
    }

    #[cfg(target_os = "linux")]
    fn recursive_owner_fixture() -> (TestTempDir, PathBuf, FileEnumerationUsage, DirectoryListing) {
        let tmp = TestTempDir::new("rustdesk_recursive_owner");
        let source = tmp.join("source");
        std::fs::create_dir_all(source.join("branch/original-empty")).unwrap();
        std::fs::write(source.join("branch/original.bin"), b"original").unwrap();
        std::fs::create_dir_all(tmp.join("foreign/foreign-empty")).unwrap();
        std::fs::write(tmp.join("foreign/foreign.bin"), b"foreign").unwrap();
        let mut usage = FileEnumerationUsage::default();
        let listing = DirectoryContext::open(&source).unwrap().list(Path::new(""), true,
            FileEnumerationBudget::for_max_entries(32), &mut usage, 0).unwrap();
        assert_eq!(listing.entries.len(), 1);
        assert_eq!(usage.entries, 1);
        (tmp, source, usage, listing)
    }

    #[cfg(target_os = "linux")]
    fn assert_recursive_owner_parent(empty: bool) {
        let (tmp, source, mut usage, listing) = recursive_owner_fixture();
        std::fs::rename(&source, tmp.join("retained")).unwrap();
        std::fs::create_dir_all(&source).unwrap();
        std::fs::rename(tmp.join("foreign"), source.join("branch")).unwrap();
        let budget = FileEnumerationBudget::for_max_entries(32);
        let names = if empty {
            empty_dirs_from_listing(listing, Path::new(""), true, budget, &mut usage, 0)
                .unwrap().into_iter().map(|entry| entry.path).collect::<Vec<_>>()
        } else {
            recursive_files_from_listing(listing, Path::new(""), true, budget, &mut usage, 0)
                .unwrap().into_iter().map(|entry| entry.name).collect::<Vec<_>>()
        };
        println!("RECURSIVE_OWNER=observed scenario=parent-replacement empty={empty} names={names:?}");
        let expected = if empty { get_string(&source.join("branch/original-empty")) }
            else { "branch/original.bin".to_owned() };
        assert_eq!(names, vec![expected]);
        assert_eq!(std::fs::read(tmp.join("retained/branch/original.bin")).unwrap(), b"original");
        assert_eq!(std::fs::read(source.join("branch/foreign.bin")).unwrap(), b"foreign");
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn recursive_owner_files_retain_the_listed_parent() {
        assert_recursive_owner_parent(false);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn recursive_owner_empty_dirs_retain_the_listed_parent() {
        assert_recursive_owner_parent(true);
    }

    #[cfg(target_os = "linux")]
    fn assert_recursive_owner_replacement(empty: bool, symlink: bool) {
        let (tmp, source, mut usage, listing) = recursive_owner_fixture();
        std::fs::rename(source.join("branch"), tmp.join("retained-branch")).unwrap();
        if symlink {
            std::os::unix::fs::symlink(tmp.join("foreign"), source.join("branch")).unwrap();
        } else {
            std::fs::write(source.join("branch"), b"replacement-file").unwrap();
        }
        let budget = FileEnumerationBudget::for_max_entries(32);
        let result = if empty {
            empty_dirs_from_listing(listing, Path::new(""), true, budget, &mut usage, 0)
                .map(|entries| entries.len())
        } else {
            recursive_files_from_listing(listing, Path::new(""), true, budget, &mut usage, 0)
                .map(|entries| entries.len())
        };
        println!("RECURSIVE_OWNER=observed scenario=child-replacement empty={empty} symlink={symlink} result={result:?}");
        let error = result.expect_err("an advertised directory cannot become a link or file");
        assert!(error.downcast_ref::<std::io::Error>().is_some());
        assert_eq!(usage.entries, 1);
        assert_eq!(std::fs::read(tmp.join("retained-branch/original.bin")).unwrap(), b"original");
        assert_eq!(std::fs::read(tmp.join("foreign/foreign.bin")).unwrap(), b"foreign");
        if !symlink {
            assert_eq!(std::fs::read(source.join("branch")).unwrap(), b"replacement-file");
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn recursive_owner_files_refuse_a_replaced_child_symlink() {
        assert_recursive_owner_replacement(false, true);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn recursive_owner_empty_dirs_refuse_a_replaced_child_symlink() {
        assert_recursive_owner_replacement(true, true);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn recursive_owner_refuses_a_child_replaced_by_a_file() {
        assert_recursive_owner_replacement(false, false);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn recursive_owner_vanished_child_preserves_the_remaining_files() {
        let tmp = TestTempDir::new("rustdesk_recursive_owner_vanished");
        std::fs::create_dir_all(tmp.join("branch")).unwrap();
        std::fs::write(tmp.join("stable.bin"), b"stable").unwrap();
        let budget = FileEnumerationBudget::for_max_entries(8);
        let mut usage = FileEnumerationUsage::default();
        let listing = DirectoryContext::open(&tmp.path).unwrap()
            .list(Path::new(""), true, budget, &mut usage, 0).unwrap();
        std::fs::remove_dir(tmp.join("branch")).unwrap();
        let result = recursive_files_from_listing(listing, Path::new(""), true,
            budget, &mut usage, 0);
        println!("RECURSIVE_OWNER=observed scenario=vanished result={result:?} charged={}", usage.entries);
        let files = result.expect("a vanished child must not suppress remaining files");
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, "stable.bin");
        assert_eq!(usage.entries, 2);
        assert_eq!(std::fs::read(tmp.join("stable.bin")).unwrap(), b"stable");
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn recursive_owner_public_paths_preserve_aliases_links_and_file_roots() {
        let tmp = TestTempDir::new("rustdesk_recursive_owner_public");
        let root = tmp.join("source");
        std::fs::create_dir_all(root.join("branch/empty")).unwrap();
        std::fs::write(root.join("branch/file"), b"kept").unwrap();
        std::fs::write(root.join(".hidden"), b"hidden").unwrap();
        std::fs::create_dir(tmp.join("outside-dir")).unwrap();
        std::fs::write(tmp.join("outside-file"), b"outside").unwrap();
        for (target, name) in [(tmp.join("outside-dir"), "dir-link"),
            (tmp.join("outside-file"), "file-link"), (tmp.join("missing"), "broken-link")] {
            std::os::unix::fs::symlink(target, root.join(name)).unwrap();
        }
        let alias = tmp.join("alias");
        std::os::unix::fs::symlink(&root, &alias).unwrap();
        for selected in [&root, &alias] {
            for hidden in [false, true] {
                let mut names = get_recursive_files(selected.to_str().unwrap(), hidden).unwrap()
                    .into_iter().map(|entry| entry.name).collect::<Vec<_>>();
                names.sort();
                assert_eq!(names, if hidden { vec![".hidden", "branch/file"] }
                    else { vec!["branch/file"] });
                let empty = get_empty_dirs_recursive(selected.to_str().unwrap(), hidden).unwrap();
                assert_eq!(empty.len(), 1);
                assert_eq!(empty[0].path, get_string(&selected.join("branch/empty")));
            }
        }
        let file = root.join("branch/file");
        let file_alias = tmp.join("file-alias");
        std::os::unix::fs::symlink(&file, &file_alias).unwrap();
        for selected in [&file, &file_alias] {
            let files = get_recursive_files(selected.to_str().unwrap(), true).unwrap();
            assert_eq!(files.len(), 1);
            assert_eq!(files[0].name, "");
            assert_eq!(files[0].size, 4);
            assert!(get_empty_dirs_recursive(selected.to_str().unwrap(), true).unwrap().is_empty());
        }
        assert_eq!(std::fs::read(tmp.join("outside-file")).unwrap(), b"outside");
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn recursive_owner_handles_retire_after_success_and_budget_refusal() {
        use std::os::unix::fs::MetadataExt;

        let tmp = TestTempDir::new("rustdesk_recursive_owner_handles");
        std::fs::create_dir_all(tmp.join("branch")).unwrap();
        std::fs::write(tmp.join("branch/file"), b"kept").unwrap();
        let identities = [&tmp.path, &tmp.join("branch")].map(|path| {
            let m = std::fs::metadata(path).unwrap();
            (m.dev(), m.ino())
        });
        let handles = || std::fs::read_dir("/proc/self/fd").unwrap().filter(|entry| {
            match std::fs::metadata(entry.as_ref().unwrap().path()) {
                Ok(m) => identities.contains(&(m.dev(), m.ino())),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
                Err(e) => panic!("cannot observe directory handle: {e}"),
            }
        }).count();
        assert_eq!(handles(), 0);
        for empty in [false, true] {
            for limit in [1, 8, 1, 8] {
                let mut budget = FileEnumerationBudget::for_max_entries(8);
                budget.max_dirs = limit;
                let mut usage = FileEnumerationUsage::default();
                let listing = DirectoryContext::open(&tmp.path).unwrap()
                    .list(Path::new(""), true, budget, &mut usage, 0).unwrap();
                assert_eq!(handles(), 1);
                let result = if empty {
                    empty_dirs_from_listing(listing, Path::new(""), true, budget, &mut usage, 0)
                        .map(|v| v.len())
                } else {
                    recursive_files_from_listing(listing, Path::new(""), true, budget, &mut usage, 0)
                        .map(|v| v.len())
                };
                assert_eq!(result.is_ok(), limit == 8);
                if let Err(error) = result { assert_err_contains(error, FILE_ENUMERATION_BUDGET_EXCEEDED); }
                assert_eq!(handles(), 0);
            }
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn recursive_owner_real_directory_admission_uses_its_current_child() {
        let (tmp, source, mut usage, listing) = recursive_owner_fixture();
        std::fs::rename(source.join("branch"), tmp.join("retained-branch")).unwrap();
        std::fs::create_dir(source.join("branch")).unwrap();
        std::fs::write(source.join("branch/current.bin"), b"current").unwrap();
        let files = recursive_files_from_listing(listing, Path::new(""), true,
            FileEnumerationBudget::for_max_entries(32), &mut usage, 0).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, "branch/current.bin");
        assert_eq!(files[0].size, 7);
        assert_eq!(std::fs::read(tmp.join("retained-branch/original.bin")).unwrap(), b"original");
    }

    fn directory_entry_fixture(
        directory: bool,
    ) -> (TestTempDir, DirectoryEntries<Vec<std::io::Result<std::fs::DirEntry>>>) {
        let tmp = TestTempDir::new("rustdesk_directory_entry");
        std::fs::create_dir_all(&tmp.path).expect("create entry parent");
        if directory {
            std::fs::create_dir(tmp.join("a-vanished")).expect("create disappearing directory");
        } else {
            std::fs::write(tmp.join("a-vanished"), b"old").expect("create disappearing file");
        }
        std::fs::write(tmp.join("b-visible"), b"retained").expect("create visible sibling");
        let entries = DirectoryEntries::open(&tmp.path)
            .expect("enumerate the real parent").map_entries(|entries| {
                let mut entries = entries.collect::<std::io::Result<Vec<_>>>()
                    .expect("retain its real directory entries");
                entries.sort_by_key(std::fs::DirEntry::file_name);
                assert_eq!(entries.len(), 2);
                assert_eq!(entries[0].file_name(), "a-vanished");
                if directory {
                    std::fs::remove_dir(entries[0].path()).expect("remove the enumerated directory");
                } else {
                    std::fs::remove_file(entries[0].path()).expect("remove the enumerated file");
                }
                assert_eq!(std::fs::symlink_metadata(entries[0].path()).unwrap_err().kind(),
                    std::io::ErrorKind::NotFound);
                entries.into_iter().map(Ok).collect()
            });
        (tmp, entries)
    }

    fn assert_directory_entry_disappearance(directory: bool) {
        let (tmp, entries) = directory_entry_fixture(directory);
        let mut usage = FileEnumerationUsage::default();
        let result = read_directory_listing(entries, Path::new(""), true,
            FileEnumerationBudget::for_max_entries(8), &mut usage).map(|listing| listing.entries);
        println!("DIRECTORY_ENTRY_DISAPPEARED=observed kind={} result={} charged={}",
            if directory { "directory" } else { "file" },
            if result.is_ok() { "ok" } else { "error" }, usage.entries);
        let listed = result.expect("a disappeared entry must not suppress its sibling");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "b-visible");
        assert_eq!(listed[0].entry_type.enum_value(), Ok(FileType::File));
        assert_eq!(listed[0].size, 8);
        assert_eq!(usage.entries, 2);
        assert_eq!(std::fs::read(tmp.join("b-visible")).unwrap(), b"retained");
        let public = read_dir(&tmp.path, true).expect("the directory remains listable");
        assert_eq!(public.entries, listed);
    }

    #[test]
    fn directory_entry_vanished_file_preserves_the_remaining_listing() {
        assert_directory_entry_disappearance(false);
    }

    #[test]
    fn directory_entry_vanished_directory_preserves_the_remaining_listing() {
        assert_directory_entry_disappearance(true);
    }

    #[test]
    fn directory_entry_vanished_names_still_consume_the_scan_budget() {
        let (tmp, entries) = directory_entry_fixture(false);
        let mut usage = FileEnumerationUsage::default();
        let error = read_directory_listing(entries, Path::new(""), true,
            FileEnumerationBudget::for_max_entries(1), &mut usage).map(|listing| listing.entries)
            .expect_err("a removed entry must not increase the scan allowance");
        assert_err_contains(error, FILE_ENUMERATION_BUDGET_EXCEEDED);
        assert_eq!(usage.entries, 1);
        assert_eq!(std::fs::read(tmp.join("b-visible")).unwrap(), b"retained");
    }

    #[test]
    fn directory_entry_missing_root_remains_an_error() {
        let tmp = TestTempDir::new("rustdesk_directory_entry_missing_root");
        let error = read_dir(&tmp.path, true).expect_err("a missing root cannot become a listing");
        assert_eq!(error.downcast_ref::<std::io::Error>().map(std::io::Error::kind),
            Some(std::io::ErrorKind::NotFound));
    }

    #[test]
    #[cfg(unix)]
    fn directory_entry_broken_link_keeps_its_own_metadata() {
        let tmp = TestTempDir::new("rustdesk_directory_entry_broken_link");
        std::fs::create_dir_all(&tmp.path).unwrap();
        std::os::unix::fs::symlink(tmp.join("missing-target"), tmp.join("link")).unwrap();
        let directory = read_dir(&tmp.path, true).expect("list the symlink itself");
        assert_eq!(directory.entries.len(), 1);
        assert_eq!(directory.entries[0].name, "link");
        assert_eq!(directory.entries[0].entry_type.enum_value(), Ok(FileType::FileLink));
        assert_eq!(directory.entries[0].size, 0);
        assert!(std::fs::symlink_metadata(tmp.join("link")).unwrap().is_symlink());
    }

    #[cfg(unix)]
    fn directory_entry_link_target_permission_fixture(directory: bool) {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        assert_ne!(unsafe { crate::libc::geteuid() }, 0, "requires a nonroot receiver");
        let tmp = TestTempDir::new("rustdesk_link_target_permission");
        let listed = tmp.join("listed");
        let blocked = tmp.join("blocked");
        let target = blocked.join("target");
        std::fs::create_dir_all(&listed).unwrap();
        std::fs::create_dir(&blocked).unwrap();
        if directory {
            std::fs::create_dir(&target).unwrap();
        } else {
            std::fs::write(&target, b"unchanged target").unwrap();
        }
        let link = listed.join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        std::fs::write(listed.join("visible"), b"unchanged sibling").unwrap();
        let before = std::fs::symlink_metadata(&link).unwrap();
        let permissions = std::fs::metadata(&blocked).unwrap().permissions();
        std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0)).unwrap();
        let native_error = std::fs::metadata(&link).unwrap_err();
        let result = read_dir(&listed, true);
        std::fs::set_permissions(&blocked, permissions).unwrap();
        let after = std::fs::symlink_metadata(&link).unwrap();
        let unchanged = (before.dev(), before.ino()) == (after.dev(), after.ino())
            && std::fs::read_link(&link).unwrap() == target
            && std::fs::read(listed.join("visible")).unwrap() == b"unchanged sibling";
        assert!(unchanged);
        if directory {
            assert!(target.is_dir());
        } else {
            assert_eq!(std::fs::read(&target).unwrap(), b"unchanged target");
        }
        assert_eq!(native_error.kind(), std::io::ErrorKind::PermissionDenied);
        println!("DIRECTORY_ENTRY_TARGET=observed kind={} native_errno={} refused={} unchanged={unchanged}",
            if directory { "directory" } else { "file" },
            native_error.raw_os_error().unwrap(), result.is_err());
        let error = result.expect_err("target permission failure cannot become a file-link classification");
        assert_eq!(error.downcast_ref::<std::io::Error>().map(std::io::Error::kind),
            Some(std::io::ErrorKind::PermissionDenied));
    }

    #[test]
    #[cfg(unix)]
    fn directory_entry_link_directory_permission_failure_is_reported() {
        directory_entry_link_target_permission_fixture(true);
    }

    #[test]
    #[cfg(unix)]
    fn directory_entry_link_file_permission_failure_is_reported() {
        directory_entry_link_target_permission_fixture(false);
    }

    #[test]
    #[cfg(unix)]
    fn directory_entry_link_cycle_preserves_the_link_entry() {
        let tmp = TestTempDir::new("rustdesk_link_target_cycle");
        std::fs::create_dir_all(&tmp.path).unwrap();
        let link = tmp.join("loop");
        std::os::unix::fs::symlink("loop", &link).unwrap();
        let error = std::fs::metadata(&link).unwrap_err();
        assert_eq!(error.raw_os_error(), Some(crate::libc::ELOOP));
        let directory = read_dir(&tmp.path, true).unwrap();
        assert_eq!(directory.entries.len(), 1);
        assert_eq!(directory.entries[0].name, "loop");
        assert_eq!(directory.entries[0].entry_type.enum_value(), Ok(FileType::FileLink));
        assert_eq!(directory.entries[0].size, 0);
        assert_eq!(std::fs::read_link(&link).unwrap(), Path::new("loop"));
        println!("DIRECTORY_ENTRY_TARGET=observed kind=cycle native_errno={} retained=true", crate::libc::ELOOP);
    }

    #[test]
    #[cfg(unix)]
    fn directory_entry_link_nondirectory_target_preserves_the_link_entry() {
        let tmp = TestTempDir::new("rustdesk_link_target_nondirectory");
        let listed = tmp.join("listed");
        std::fs::create_dir_all(&listed).unwrap();
        let plain = tmp.join("plain");
        std::fs::write(&plain, b"unchanged").unwrap();
        let target = plain.join("child");
        let link = listed.join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let error = std::fs::metadata(&link).unwrap_err();
        assert_eq!(error.raw_os_error(), Some(crate::libc::ENOTDIR));
        let directory = read_dir(&listed, true).unwrap();
        assert_eq!(directory.entries.len(), 1);
        assert_eq!(directory.entries[0].entry_type.enum_value(), Ok(FileType::FileLink));
        assert_eq!(directory.entries[0].size, 0);
        assert_eq!(std::fs::read_link(&link).unwrap(), target);
        assert_eq!(std::fs::read(&plain).unwrap(), b"unchanged");
        println!("DIRECTORY_ENTRY_TARGET=observed kind=nondirectory native_errno={} retained=true", crate::libc::ENOTDIR);
    }

    #[test]
    #[cfg(unix)]
    fn directory_enumeration_refuses_metadata_permission_failure() {
        use std::os::unix::fs::PermissionsExt;

        assert_ne!(
            unsafe { crate::libc::geteuid() },
            0,
            "requires a nonroot receiver"
        );
        let tmp = TestTempDir::new("rustdesk_enum_metadata_permission");
        std::fs::create_dir_all(&tmp.path).expect("create directory");
        std::fs::write(tmp.join("visible.txt"), b"visible").expect("create file");
        std::fs::set_permissions(&tmp.path, std::fs::Permissions::from_mode(0o400))
            .expect("allow enumeration but deny metadata lookup");
        let entries = std::fs::read_dir(&tmp.path)
            .expect("the directory iterator itself must be admitted")
            .collect::<std::io::Result<Vec<_>>>()
            .expect("the iterator must return its real entry");
        let result = read_dir_with_budget(
            &tmp.path,
            true,
            FileEnumerationBudget::for_max_entries(8),
        );
        std::fs::set_permissions(&tmp.path, std::fs::Permissions::from_mode(0o700))
            .expect("restore fixture permissions before assertions");

        assert_eq!(entries.len(), 1);
        let error = result.expect_err("metadata refusal must not become an empty listing");
        assert_eq!(
            error
                .downcast_ref::<std::io::Error>()
                .map(std::io::Error::kind),
            Some(std::io::ErrorKind::PermissionDenied)
        );
        assert_eq!(
            std::fs::read(tmp.join("visible.txt")).expect("read unchanged file"),
            b"visible"
        );
    }

    #[test]
    #[cfg(unix)]
    fn directory_enumeration_refuses_special_files() {
        use std::os::unix::{ffi::OsStrExt, fs::FileTypeExt, net::UnixDatagram};

        for kind in ["fifo", "socket"] {
            let tmp = TestTempDir::new("rustdesk_enum_special");
            std::fs::create_dir_all(&tmp.path).expect("create directory");
            std::fs::write(tmp.join("ordinary.txt"), b"ordinary").expect("create regular sibling");
            let special = tmp.join(kind);
            let socket = if kind == "fifo" {
                let path = std::ffi::CString::new(special.as_os_str().as_bytes()).unwrap();
                assert_eq!(unsafe { crate::libc::mkfifo(path.as_ptr(), 0o600) }, 0);
                None
            } else {
                Some(UnixDatagram::bind(&special).expect("create filesystem socket"))
            };
            let file_type = std::fs::symlink_metadata(&special).unwrap().file_type();
            assert!(if kind == "fifo" { file_type.is_fifo() } else { file_type.is_socket() });
            let budget = FileEnumerationBudget::for_max_entries(8);
            let error = read_dir_with_budget(&tmp.path, true, budget)
                .expect_err("a special file must not be advertised as an ordinary file");
            assert_err_contains(error, "unsupported file type");
            assert_eq!(std::fs::read(tmp.join("ordinary.txt")).unwrap(), b"ordinary");
            drop(socket);
            std::fs::remove_file(&special).expect("remove the exact special fixture");
            let directory = read_dir_with_budget(&tmp.path, true, budget)
                .expect("the remaining regular file must still be listed");
            assert_eq!(directory.entries.len(), 1);
            assert_eq!(directory.entries[0].name, "ordinary.txt");
            assert_eq!(directory.entries[0].entry_type.enum_value(), Ok(FileType::File));
            assert_eq!(directory.entries[0].size, 8);
        }
    }

    #[test]
    #[cfg(unix)]
    fn recursive_enumeration_refuses_special_files_before_job_admission() {
        use std::os::unix::{ffi::OsStrExt, net::UnixDatagram};

        for kind in ["fifo", "socket"] {
            for nested in [false, true] {
                let tmp = TestTempDir::new("rustdesk_enum_special_job");
                let parent = if nested { tmp.join("child") } else { tmp.path.clone() };
                std::fs::create_dir_all(&parent).expect("create special-file parent");
                std::fs::write(tmp.join("ordinary.txt"), b"ordinary").expect("create regular sibling");
                let special = parent.join(kind);
                let socket = if kind == "fifo" {
                    let path = std::ffi::CString::new(special.as_os_str().as_bytes()).unwrap();
                    assert_eq!(unsafe { crate::libc::mkfifo(path.as_ptr(), 0o600) }, 0);
                    None
                } else {
                    Some(UnixDatagram::bind(&special).expect("create filesystem socket"))
                };
                let budget = FileEnumerationBudget::for_max_entries(8);
                let path = get_string(&tmp.path);
                let files = get_recursive_files_with_budget(&path, true, budget);
                let empty_dirs = get_empty_dirs_recursive_with_budget(&path, true, budget);
                let job = TransferJob::new_read_with_budget(
                    219, JobType::Generic, String::new(), tmp.path.clone(),
                    0, true, false, false, budget,
                );
                for result in [files.map(|_| ()), empty_dirs.map(|_| ()), job.map(|_| ())] {
                    let error = result.expect_err("a special file must refuse the complete scan/job");
                    assert_err_contains(error, "unsupported file type");
                }
                assert_eq!(std::fs::read(tmp.join("ordinary.txt")).unwrap(), b"ordinary");
                drop(socket);
                std::fs::remove_file(&special).expect("remove the exact special fixture");
                let job = TransferJob::new_read_with_budget(
                    219, JobType::Generic, String::new(), tmp.path.clone(),
                    0, true, false, false, budget,
                ).expect("regular-file job admission must recover");
                assert_eq!(job.files().len(), 1);
                assert_eq!(job.files()[0].name, "ordinary.txt");
                assert_eq!(job.total_size(), 8);
            }
        }
    }

    #[test]
    #[cfg(unix)]
    fn recursive_enumeration_refuses_unreadable_children_before_job_admission() {
        use std::os::unix::fs::PermissionsExt;

        assert_ne!(
            unsafe { crate::libc::geteuid() },
            0,
            "requires a nonroot receiver"
        );
        let tmp = TestTempDir::new("rustdesk_enum_child_permission");
        let blocked = tmp.join("blocked");
        std::fs::create_dir_all(&blocked).expect("create child directory");
        std::fs::create_dir(tmp.join("empty")).expect("create readable empty sibling");
        std::fs::write(tmp.join("visible.txt"), b"visible").expect("create readable sibling");
        std::fs::write(blocked.join("private.txt"), b"private").expect("create child payload");
        std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o000))
            .expect("deny child enumeration");
        let budget = FileEnumerationBudget::for_max_entries(8);
        let files = get_recursive_files_with_budget(&get_string(&tmp.path), true, budget);
        let empty_dirs = get_empty_dirs_recursive_with_budget(&get_string(&tmp.path), true, budget);
        let job = TransferJob::new_read_with_budget(
            92,
            JobType::Generic,
            "remote".to_owned(),
            tmp.path.clone(),
            0,
            true,
            false,
            false,
            budget,
        );
        std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o700))
            .expect("restore fixture permissions before assertions");

        for result in [files.map(|_| ()), empty_dirs.map(|_| ()), job.map(|_| ())] {
            let error = result.expect_err("an unreadable child must refuse the complete operation");
            assert_eq!(
                error
                    .downcast_ref::<std::io::Error>()
                    .map(std::io::Error::kind),
                Some(std::io::ErrorKind::PermissionDenied)
            );
        }
        assert_eq!(
            std::fs::read(blocked.join("private.txt")).expect("read unchanged child"),
            b"private"
        );
    }

    #[test]
    #[cfg(unix)]
    fn directory_enumeration_refuses_unrepresentable_file_names() {
        use std::os::unix::ffi::OsStringExt;

        let tmp = TestTempDir::new("rustdesk_enum_non_utf8");
        std::fs::create_dir_all(&tmp.path).expect("create directory");
        let file = tmp.path.join(std::ffi::OsString::from_vec(b"name\xff".to_vec()));
        std::fs::write(&file, b"unchanged").expect("create non-UTF8 file");
        let error = read_dir_with_budget(
            &tmp.path,
            true,
            FileEnumerationBudget::for_max_entries(8),
        )
        .expect_err("an unrepresentable filename must not silently disappear");
        assert_err_contains(error, "file name is not valid UTF-8");
        assert_eq!(std::fs::read(file).expect("read unchanged file"), b"unchanged");
    }

    #[test]
    #[cfg(unix)]
    fn directory_enumeration_budgets_excluded_hidden_entries() {
        let tmp = TestTempDir::new("rustdesk_enum_hidden_budget");
        std::fs::create_dir_all(&tmp.path).expect("create directory");
        std::fs::write(tmp.join(".one"), b"1").expect("create hidden file");
        std::fs::write(tmp.join(".two"), b"2").expect("create hidden file");
        let directory = read_dir_with_budget(
            &tmp.path,
            false,
            FileEnumerationBudget::for_max_entries(2),
        )
        .expect("hidden exclusion remains valid within the scan budget");
        assert!(directory.entries.is_empty());
        let error = read_dir_with_budget(
            &tmp.path,
            false,
            FileEnumerationBudget::for_max_entries(1),
        )
        .expect_err("hidden exclusion must not bypass the scanned-entry bound");
        assert_err_contains(error, "entries exceed limit");
    }

    #[test]
    fn directory_enumeration_budgets_returned_root_paths() {
        let tmp = TestTempDir::new("rustdesk_enum_root_path_budget");
        std::fs::create_dir_all(&tmp.path).expect("create empty directory");
        let path = get_string(&tmp.path);
        let ordinary_budget = FileEnumerationBudget::for_max_entries(8);
        let directory = read_dir_with_budget(&tmp.path, true, ordinary_budget)
            .expect("admit the empty directory with an ordinary budget");
        assert_eq!(directory.path, path);
        assert!(directory.entries.is_empty());
        let empty_dirs = get_empty_dirs_recursive_with_budget(&path, true, ordinary_budget)
            .expect("admit the empty-directory result with an ordinary budget");
        assert_eq!(empty_dirs.len(), 1);
        assert_eq!(empty_dirs[0].path, path);

        let budget = FileEnumerationBudget {
            max_serialized_bytes: path.len() - 1,
            ..ordinary_budget
        };
        let results = [
            (
                "directory",
                read_dir_with_budget(&tmp.path, true, budget).map(|dir| vec![dir]),
            ),
            (
                "empty directories",
                get_empty_dirs_recursive_with_budget(&path, true, budget),
            ),
        ];
        let mut admitted = Vec::new();
        for (operation, result) in results {
            match result {
                Err(error) => assert_err_contains(error, FILE_ENUMERATION_BUDGET_EXCEEDED),
                Ok(directories) => {
                    assert_eq!(directories.len(), 1);
                    let bytes = directories[0]
                        .write_to_bytes()
                        .expect("encode the actual directory result");
                    assert!(bytes.len() > budget.max_serialized_bytes);
                    admitted.push(operation);
                }
            }
        }
        assert!(
            admitted.is_empty(),
            "directory paths bypassed the byte budget: {:?}",
            admitted
        );
        assert_eq!(
            std::fs::read_dir(&tmp.path)
                .expect("inspect unchanged empty directory")
                .count(),
            0
        );
    }

    #[test]
    fn empty_directory_enumeration_budgets_repeated_absolute_paths() {
        let tmp = TestTempDir::new("rustdesk_enum_repeated_path_budget");
        let root = tmp.join(&"p".repeat(200));
        std::fs::create_dir_all(&root).expect("create long shared directory prefix");
        let mut expected = Vec::new();
        for index in 0..16 {
            let directory = root.join(format!("empty_{index:02}"));
            std::fs::create_dir(&directory).expect("create empty child directory");
            expected.push(get_string(&directory));
        }
        expected.sort();
        let ordinary_budget = FileEnumerationBudget::for_max_entries(32);
        let directories = get_empty_dirs_recursive_with_budget(
            &get_string(&root),
            true,
            ordinary_budget,
        )
        .expect("admit real empty directories with an ordinary budget");
        assert!(directories.iter().all(|directory| directory.entries.is_empty()));
        let mut actual: Vec<_> = directories
            .iter()
            .map(|directory| directory.path.clone())
            .collect();
        actual.sort();
        assert_eq!(actual, expected);
        let response = ReadEmptyDirsResponse {
            empty_dirs: directories,
            ..Default::default()
        };
        let wire_bytes = response
            .write_to_bytes()
            .expect("encode the actual repeated-directory result");
        let result = get_empty_dirs_recursive_with_budget(
            &get_string(&root),
            true,
            FileEnumerationBudget {
                max_serialized_bytes: wire_bytes.len() - 1,
                ..ordinary_budget
            },
        );
        match result {
            Err(error) => assert_err_contains(error, FILE_ENUMERATION_BUDGET_EXCEEDED),
            Ok(directories) => {
                let refused_response = ReadEmptyDirsResponse {
                    empty_dirs: directories,
                    ..Default::default()
                };
                assert_eq!(
                    refused_response
                        .write_to_bytes()
                        .expect("encode the oversized admitted result")
                        .len(),
                    wire_bytes.len()
                );
                panic!(
                    "repeated directory paths returned {} bytes above the {}-byte budget",
                    wire_bytes.len(),
                    wire_bytes.len() - 1
                );
            }
        }
        assert_eq!(
            std::fs::read_dir(&root)
                .expect("inspect unchanged child directory inventory")
                .count(),
            16
        );
    }

    #[test]
    fn enumeration_string_budget_matches_json_and_preserves_state() {
        let controls: String = (0u8..32).map(char::from).collect();
        for value in ["", "plain", "שלום😀", "\"\\\n\t\r", &controls] {
            let encoded = serde_json::to_vec(value).expect("serialize the actual JSON string");
            let charged = 128 + encoded.len() - 2;
            let budget = FileEnumerationBudget {
                max_serialized_bytes: charged,
                ..FileEnumerationBudget::for_max_entries(8)
            };
            let mut usage = FileEnumerationUsage::default();
            usage.add_serialized_string(value, budget)
                .expect("the exact encoded-string allowance is inclusive");
            assert_eq!(usage.approx_serialized_bytes, charged);
            let before = usage.approx_serialized_bytes;
            let error = usage.add_serialized_string(value, budget)
                .expect_err("a second string must not exceed the admitted total");
            assert_err_contains(error, FILE_ENUMERATION_BUDGET_EXCEEDED);
            assert_eq!(usage.approx_serialized_bytes, before);

            let mut refused = FileEnumerationUsage::default();
            let error = refused.add_serialized_string(value, FileEnumerationBudget {
                max_serialized_bytes: charged - 1,
                ..budget
            }).expect_err("one byte below the encoded-string allowance must refuse");
            assert_err_contains(error, FILE_ENUMERATION_BUDGET_EXCEEDED);
            assert_eq!(refused.approx_serialized_bytes, 0);
        }
    }

    #[test]
    #[cfg(unix)]
    fn directory_enumeration_budgets_escaped_file_names() {
        let tmp = TestTempDir::new("rustdesk_enum_escaped_name");
        std::fs::create_dir_all(&tmp.path).expect("create directory");
        let name = format!("{}\"\\\nשלום", "\u{1}".repeat(200));
        let file = tmp.join(&name);
        std::fs::write(&file, b"unchanged").expect("create escaped-name file");
        let encoded = serde_json::to_vec(&name).expect("serialize the actual file name");
        let ordinary_budget = FileEnumerationBudget::for_max_entries(8);
        let error = read_dir_with_budget(&tmp.path, true, FileEnumerationBudget {
            max_serialized_bytes: encoded.len() - 1,
            ..ordinary_budget
        }).expect_err("a file name larger than the whole JSON allowance must refuse");
        assert_err_contains(error, FILE_ENUMERATION_BUDGET_EXCEEDED);
        let directory = read_dir_with_budget(&tmp.path, true, ordinary_budget)
            .expect("the same native file remains listable with sufficient allowance");
        assert_eq!(directory.entries.len(), 1);
        assert_eq!(directory.entries[0].name, name);
        assert_eq!(directory.entries[0].size, 9);
        assert_eq!(std::fs::read(file).expect("read unchanged file"), b"unchanged");
    }

    #[test]
    #[cfg(unix)]
    fn directory_enumeration_budgets_escaped_directory_paths() {
        let tmp = TestTempDir::new("rustdesk_enum_escaped_path");
        let root = tmp.join(&format!("{}\"\\\nשלום", "\u{1}".repeat(200)));
        std::fs::create_dir_all(&root).expect("create escaped-path directory");
        let path = get_string(&root);
        let encoded = serde_json::to_vec(&path).expect("serialize the actual directory path");
        let ordinary_budget = FileEnumerationBudget::for_max_entries(8);
        let budget = FileEnumerationBudget {
            max_serialized_bytes: encoded.len() - 1,
            ..ordinary_budget
        };
        for (operation, result) in [
            ("directory", read_dir_with_budget(&root, true, budget).map(|dir| vec![dir])),
            ("empty directories", get_empty_dirs_recursive_with_budget(&path, true, budget)),
        ] {
            let error = result.expect_err(operation);
            assert_err_contains(error, FILE_ENUMERATION_BUDGET_EXCEEDED);
        }
        let directory = read_dir_with_budget(&root, true, ordinary_budget)
            .expect("the empty directory remains listable with sufficient allowance");
        assert_eq!(directory.path, path);
        assert!(directory.entries.is_empty());
        let directories = get_empty_dirs_recursive_with_budget(&path, true, ordinary_budget)
            .expect("empty-directory enumeration recovers with sufficient allowance");
        assert_eq!(directories.len(), 1);
        assert_eq!(directories[0].path, path);
        assert!(directories[0].entries.is_empty());
    }

    #[test]
    fn recursive_enumeration_budgets_complete_relative_paths() {
        let tmp = TestTempDir::new("rustdesk_enum_prefix_budget");
        let parent = tmp.join("abcdefgh/ijklmnop");
        std::fs::create_dir_all(&parent).expect("create nested directory");
        std::fs::write(parent.join("qrstuvwx"), b"payload").expect("create leaf");
        let relative_parent = Path::new("abcdefgh").join("ijklmnop");
        let relative_file = relative_parent.join("qrstuvwx");
        let exact_bytes = [Path::new("abcdefgh"), relative_parent.as_path(), relative_file.as_path()]
            .iter()
            .map(|path| {
                128 + serde_json::to_vec(&get_string(path))
                    .expect("serialize the platform's actual relative path").len() - 2
            })
            .sum::<usize>();
        let budget = FileEnumerationBudget {
            max_entries: 8,
            max_dirs: 8,
            max_depth: 3,
            max_serialized_bytes: exact_bytes,
        };
        let files = get_recursive_files_with_budget(&get_string(&tmp.path), true, budget)
            .expect("the complete relative paths fit the exact byte budget");
        assert_eq!(files.len(), 1);
        assert_eq!(
            files[0].name,
            get_string(Path::new("abcdefgh/ijklmnop/qrstuvwx"))
        );
        let error = get_recursive_files_with_budget(
            &get_string(&tmp.path),
            true,
            FileEnumerationBudget {
                max_serialized_bytes: exact_bytes - 1,
                ..budget
            },
        )
        .expect_err("relative path prefixes must contribute to the byte bound");
        assert_err_contains(error, &format!(
            "approx serialized bytes {} exceed limit {}", exact_bytes, exact_bytes - 1
        ));
    }

    #[test]
    #[cfg(unix)]
    fn file_enumeration_refuses_unrepresentable_modification_times() {
        let tmp = TestTempDir::new("rustdesk_enum_timestamp");
        std::fs::create_dir_all(&tmp.path).expect("create directory");
        let file = tmp.join("before_epoch.txt");
        std::fs::write(&file, b"unchanged").expect("create file");
        filetime::set_file_mtime(&file, filetime::FileTime::from_unix_time(-1, 0))
            .expect("set a real pre-epoch modification time");
        std::fs::metadata(&file)
            .expect("read fixture metadata")
            .modified()
            .expect("read fixture modification time")
            .duration_since(UNIX_EPOCH)
            .expect_err("the native filesystem must retain the pre-epoch time");
        let budget = FileEnumerationBudget::for_max_entries(8);
        let directory = read_dir_with_budget(&tmp.path, true, budget);
        let single_file = get_recursive_files_with_budget(&get_string(&file), true, budget);
        for result in [directory.map(|_| ()), single_file.map(|_| ())] {
            let error = result.expect_err("an unrepresentable time must not become epoch zero");
            assert!(error.downcast_ref::<std::time::SystemTimeError>().is_some());
        }
        assert_eq!(std::fs::read(file).expect("read unchanged file"), b"unchanged");
    }

    #[test]
    fn budgeted_read_dir_rejects_too_many_entries_before_returning_vector() {
        let tmp = TestTempDir::new("rustdesk_budgeted_read_dir");
        std::fs::create_dir_all(&tmp.path).expect("create temp dir");
        std::fs::write(tmp.join("one.txt"), b"1").expect("write one");
        std::fs::write(tmp.join("two.txt"), b"2").expect("write two");
        std::fs::write(tmp.join("three.txt"), b"3").expect("write three");

        let err = read_dir_with_budget(
            &tmp.path,
            true,
            FileEnumerationBudget {
                max_entries: 2,
                max_dirs: 1,
                max_depth: 1,
                max_serialized_bytes: MAX_FILE_ENUM_SERIALIZED_BYTES,
            },
        )
        .expect_err("third entry must trip the budget during directory read");
        assert_err_contains(err, "entries exceed limit");
    }

    fn assert_default_local_entry_budget(
        enumerate: impl Fn(&Path, bool) -> ResultType<usize>,
        expected_entries: usize,
    ) {
        let tmp = TestTempDir::new("rustdesk_default_local_entries");
        std::fs::create_dir_all(&tmp.path).expect("create local directory");
        for index in 0..10_000 {
            std::fs::File::create(tmp.join(&format!("entry-{index:05}")))
                .expect("create local entry");
        }
        let sentinel = tmp.join("entry-00000");
        std::fs::write(&sentinel, b"retained").expect("write local sentinel");
        for include_hidden in [false, true] {
            assert_eq!(enumerate(&tmp.path, include_hidden).expect("10000 entries fit"),
                expected_entries);
        }

        let extra = tmp.join(".extra");
        std::fs::write(&extra, b"excess").expect("create the excess entry");
        for include_hidden in [false, true] {
            let error = enumerate(&tmp.path, include_hidden)
                .expect_err("entry 10001 must be refused even when hidden");
            assert_err_contains(error, "entries exceed limit 10000");
        }
        assert_eq!(std::fs::read_dir(&tmp.path).expect("inspect refused directory").count(), 10_001);
        assert_eq!(std::fs::read(&sentinel).expect("read unchanged sentinel"), b"retained");
        assert_eq!(std::fs::read(&extra).expect("read unchanged excess entry"), b"excess");

        std::fs::remove_file(extra).expect("remove only the excess fixture entry");
        for include_hidden in [false, true] {
            assert_eq!(enumerate(&tmp.path, include_hidden).expect("bounded listing recovers"),
                expected_entries);
        }
    }

    #[test]
    fn default_local_directory_listing_bounds_native_entries() {
        assert_default_local_entry_budget(
            |path, hidden| read_dir(path, hidden).map(|directory| directory.entries.len()),
            10_000,
        );
    }

    #[test]
    fn default_local_recursive_listing_bounds_native_entries() {
        assert_default_local_entry_budget(
            |path, hidden| get_recursive_files(&get_string(path), hidden).map(|files| files.len()),
            10_000,
        );
    }

    #[test]
    fn default_local_empty_directory_listing_bounds_native_entries() {
        assert_default_local_entry_budget(
            |path, hidden| get_empty_dirs_recursive(&get_string(path), hidden).map(|dirs| dirs.len()),
            0,
        );
    }

    fn assert_default_local_depth_budget(enumerate: impl Fn(&str) -> ResultType<usize>) {
        let tmp = TestTempDir::new("rustdesk_default_local_depth");
        let mut parent = tmp.path.clone();
        for _ in 0..64 {
            parent.push("d");
        }
        std::fs::create_dir_all(&parent).expect("create depth-64 empty directory");
        let sentinel = tmp.join("sentinel");
        std::fs::write(&sentinel, b"retained").expect("write local sentinel");
        let path = get_string(&tmp.path);
        assert_eq!(enumerate(&path).expect("depth 64 fits"), 1);

        let extra = parent.join("d");
        std::fs::create_dir(&extra).expect("create depth-65 directory");
        let error = enumerate(&path).expect_err("depth 65 must be refused");
        assert_err_contains(error, "depth 65 exceeds limit 64");
        assert_eq!(std::fs::read(&sentinel).expect("read unchanged sentinel"), b"retained");
        assert!(extra.is_dir());

        std::fs::remove_dir(extra).expect("remove only the excess fixture directory");
        assert_eq!(enumerate(&path).expect("bounded traversal recovers"), 1);
    }

    #[test]
    fn default_local_recursive_listing_bounds_native_depth() {
        assert_default_local_depth_budget(|path| get_recursive_files(path, true).map(|files| files.len()));
    }

    #[test]
    fn default_local_empty_directory_listing_bounds_native_depth() {
        assert_default_local_depth_budget(|path| get_empty_dirs_recursive(path, true).map(|dirs| dirs.len()));
    }

    fn default_send_job(path: PathBuf) -> ResultType<TransferJob> {
        TransferJob::new_read(
            541, JobType::Generic, String::new(), path, 0, true, false, true,
        )
    }

    #[test]
    fn default_send_job_bounds_native_entry_enumeration() {
        let tmp = TestTempDir::new("rustdesk_default_send_entries");
        std::fs::create_dir_all(&tmp.path).expect("create source directory");
        for index in 0..10_000 {
            std::fs::File::create(tmp.join(&format!("entry-{index:05}")))
                .expect("create source entry");
        }
        let sentinel = tmp.join("entry-00000");
        std::fs::write(&sentinel, b"retained").expect("write source sentinel");
        let job = default_send_job(tmp.path.clone()).expect("exactly 10000 entries fit");
        assert_eq!(job.files().len(), 10_000);
        assert_eq!(job.total_size(), 8);
        drop(job);

        let extra = tmp.join("extra");
        std::fs::File::create(&extra).expect("create the over-limit entry");
        let error = default_send_job(tmp.path.clone()).err()
            .expect("the default send constructor must refuse entry 10001");
        assert_err_contains(error, "entries exceed limit 10000");
        assert_eq!(std::fs::read_dir(&tmp.path).expect("inspect refused source").count(), 10_001);
        assert_eq!(std::fs::read(&sentinel).expect("read unchanged sentinel"), b"retained");

        std::fs::remove_file(extra).expect("remove only the excess fixture entry");
        let job = default_send_job(tmp.path.clone()).expect("a bounded source remains retryable");
        assert_eq!(job.files().len(), 10_000);
        assert_eq!(job.total_size(), 8);
    }

    #[test]
    fn default_send_job_bounds_native_directory_depth() {
        let tmp = TestTempDir::new("rustdesk_default_send_depth");
        let mut parent = tmp.path.clone();
        for _ in 0..64 {
            parent.push("d");
        }
        std::fs::create_dir_all(&parent).expect("create the exact depth boundary");
        let sentinel = parent.join("leaf");
        std::fs::write(&sentinel, b"retained").expect("write source sentinel");
        let job = default_send_job(tmp.path.clone()).expect("depth 64 fits");
        assert_eq!(job.files().len(), 1);
        assert_eq!(job.total_size(), 8);
        drop(job);

        let extra = parent.join("d");
        std::fs::create_dir(&extra).expect("create a depth-65 directory");
        std::fs::write(extra.join("deeper"), b"extra").expect("write deep source");
        let error = default_send_job(tmp.path.clone()).err()
            .expect("the default send constructor must refuse depth 65");
        assert_err_contains(error, "depth 65 exceeds limit 64");
        assert_eq!(std::fs::read(&sentinel).expect("read unchanged sentinel"), b"retained");
        assert_eq!(std::fs::read(extra.join("deeper")).expect("read unchanged deep file"), b"extra");

        std::fs::remove_file(extra.join("deeper")).expect("remove only the extra fixture file");
        std::fs::remove_dir(extra).expect("remove only the extra fixture directory");
        let job = default_send_job(tmp.path.clone()).expect("a bounded source remains retryable");
        assert_eq!(job.files().len(), 1);
        assert_eq!(job.total_size(), 8);
    }

    #[test]
    fn budgeted_recursive_listing_rejects_excessive_depth() {
        let tmp = TestTempDir::new("rustdesk_budgeted_recursive_depth");
        let nested = tmp.join("a").join("b");
        std::fs::create_dir_all(&nested).expect("create nested dirs");
        std::fs::write(nested.join("leaf.txt"), b"leaf").expect("write leaf");

        let err = get_recursive_files_with_budget(
            &tmp.path.to_string_lossy(),
            true,
            FileEnumerationBudget {
                max_entries: 16,
                max_dirs: 16,
                max_depth: 1,
                max_serialized_bytes: MAX_FILE_ENUM_SERIALIZED_BYTES,
            },
        )
        .expect_err("depth-two traversal must trip the recursive budget");
        assert_err_contains(err, "depth 2 exceeds limit 1");
    }

    #[test]
    fn path_traversal_e2e_write_rejects_relative_escape() {
        let tmp_root = TestTempDir::new("rustdesk_e2e_relative");
        let downloads = tmp_root.join("downloads");
        std::fs::create_dir_all(&downloads).expect("create downloads dir");

        let err = new_write_job(1, downloads, "../traversal_proof.txt")
            .expect_err("relative path traversal must be rejected");
        assert_err_contains(err, "path traversal");
        assert!(!tmp_root.join("traversal_proof.txt").exists());
    }

    #[test]
    fn path_traversal_e2e_write_rejects_absolute_path() {
        let tmp_root = TestTempDir::new("rustdesk_e2e_absolute");
        let downloads = tmp_root.join("downloads");
        let absolute_target = tmp_root.join("fake_ssh").join("authorized_keys");
        std::fs::create_dir_all(&downloads).expect("create downloads dir");

        let err = new_write_job(2, downloads, &absolute_target.to_string_lossy())
            .expect_err("absolute path must be rejected");
        assert_err_contains(err, "absolute path");
        assert!(!absolute_target.exists());
    }

    #[test]
    #[cfg_attr(windows, ignore = "requires symlink privilege to create test symlink")]
    fn path_traversal_e2e_write_rejects_symlink_escape() {
        let tmp_root = TestTempDir::new("rustdesk_e2e_symlink");
        let downloads = tmp_root.join("downloads");
        let outside = tmp_root.join("outside");
        let escaped_target = outside.join("escape.txt");
        std::fs::create_dir_all(&downloads).expect("create downloads dir");
        std::fs::create_dir_all(&outside).expect("create outside dir");

        let symlink_path = downloads.join("link");
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            symlink(&outside, &symlink_path).expect("create symlink for test");
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::symlink_dir;
            symlink_dir(&outside, &symlink_path).expect("create directory symlink for test");
        }

        let err = new_write_job(3, downloads, "link/escape.txt")
            .expect_err("symlink traversal must be rejected");
        assert_err_contains(err, "symlink");
        assert!(!escaped_target.exists());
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
        assert_err_contains(err, "null bytes");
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
        assert_err_contains(err, "path traversal");
    }

    #[cfg(windows)]
    #[test]
    fn set_files_rejects_unc_absolute_path() {
        let mut job = new_validation_job(105);
        let err = job
            .set_files(vec![new_file_entry("\\\\server\\share\\payload.txt")])
            .expect_err("UNC absolute path must be rejected");
        assert_err_contains(err, "absolute path");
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
    fn create_dir_rejects_parent_traversal_before_any_component_is_created() {
        let tmp_root = TestTempDir::new("rustdesk_create_dir_parent_traversal");
        let invalid = tmp_root.join("early/../target");

        create_dir(&get_string(&invalid))
            .expect_err("a create path containing parent traversal must be refused");

        assert!(
            !tmp_root.path.exists(),
            "complete path validation must precede every directory creation"
        );
    }

    #[cfg(unix)]
    #[test]
    fn create_dir_refuses_a_symlink_parent_without_mutating_its_target() {
        use std::os::unix::fs::symlink;

        let tmp_root = TestTempDir::new("rustdesk_create_dir_symlink_parent");
        let base = tmp_root.join("base");
        let outside = tmp_root.join("outside");
        std::fs::create_dir_all(&base).expect("create base directory");
        std::fs::create_dir_all(&outside).expect("create outside directory");
        symlink(&outside, base.join("link")).expect("create directory symlink");

        create_dir(&get_string(&base.join("link/forbidden")))
            .expect_err("directory creation through a symlink parent must be refused");

        assert!(
            !outside.join("forbidden").exists(),
            "a symlink parent must not redirect directory creation"
        );
    }

    #[cfg(windows)]
    #[test]
    fn create_dir_refuses_a_junction_parent_without_mutating_its_target() {
        let tmp_root = TestTempDir::new("rustdesk_create_dir_junction_parent");
        let base = tmp_root.join("base");
        let outside = tmp_root.join("outside");
        std::fs::create_dir_all(&base).expect("create base directory");
        std::fs::create_dir_all(&outside).expect("create outside directory");
        assert!(
            make_junction(&base.join("link"), &outside),
            "mklink /J must create the parent junction"
        );

        create_dir(&get_string(&base.join("link/forbidden")))
            .expect_err("directory creation through a junction parent must be refused");

        assert!(
            !outside.join("forbidden").exists(),
            "a junction parent must not redirect directory creation"
        );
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
    fn rename_file_refuses_a_symlink_parent_without_mutating_its_target() {
        use std::os::unix::fs::symlink;

        let tmp_root = TestTempDir::new("rustdesk_rename_symlink_parent");
        let base = tmp_root.join("base");
        let outside = tmp_root.join("outside");
        let source = outside.join("source.txt");
        std::fs::create_dir_all(&base).expect("create base directory");
        std::fs::create_dir_all(&outside).expect("create outside directory");
        std::fs::write(&source, b"DO-NOT-TOUCH").expect("create outside source");
        symlink(&outside, base.join("link")).expect("create parent symlink");

        rename_file(&get_string(&base.join("link/source.txt")), "renamed.txt")
            .expect_err("rename through a symlink parent must be refused");

        assert_eq!(
            std::fs::read(&source).expect("read outside source"),
            b"DO-NOT-TOUCH"
        );
        assert!(!outside.join("renamed.txt").exists());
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
        let parent = open_parent_dir_no_follow(&tmp_root.path, false)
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
        let parent = open_parent_dir_no_follow(&work, false).expect("acquire exact parent");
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
    fn rename_file_refuses_a_junction_parent_without_mutating_its_target() {
        let tmp_root = TestTempDir::new("rustdesk_rename_junction_parent");
        let base = tmp_root.join("base");
        let outside = tmp_root.join("outside");
        let source = outside.join("source.txt");
        std::fs::create_dir_all(&base).expect("create base directory");
        std::fs::create_dir_all(&outside).expect("create outside directory");
        std::fs::write(&source, b"DO-NOT-TOUCH").expect("create outside source");
        assert!(
            make_junction(&base.join("link"), &outside),
            "mklink /J must create the parent junction"
        );

        rename_file(&get_string(&base.join("link/source.txt")), "renamed.txt")
            .expect_err("rename through a junction parent must be refused");

        assert_eq!(
            std::fs::read(&source).expect("read outside source"),
            b"DO-NOT-TOUCH"
        );
        assert!(!outside.join("renamed.txt").exists());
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

    #[cfg(windows)]
    #[test]
    fn set_files_rejects_windows_drive_absolute_path() {
        let mut job = new_validation_job(106);
        let err = job
            .set_files(vec![new_file_entry("C:\\Windows\\Temp\\payload.txt")])
            .expect_err("drive-letter absolute path must be rejected");
        assert_err_contains(err, "absolute path");
    }

    #[cfg(windows)]
    #[test]
    fn set_files_rejects_windows_verbatim_drive_absolute_path() {
        let mut job = new_validation_job(1061);
        let err = job
            .set_files(vec![new_file_entry(r"\\?\C:\Windows\Temp\x.txt")])
            .expect_err("verbatim drive absolute path must be rejected");
        assert_err_contains(err, "absolute path");
    }
}
