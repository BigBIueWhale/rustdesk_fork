//! An open directory. Everything that a transfer does in it is relative to this handle.

use super::receive::Existing;
#[cfg(unix)]
use crate::libc;
use std::{ffi::OsStr, fs::File, io, path::Path};
#[cfg(unix)]
use std::convert::TryFrom;

/// The drive with the folder that the user has selected is gone, or the folder is.
#[derive(Debug)]
pub(super) struct Gone;

impl std::fmt::Display for Gone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the folder for these files or its drive is gone")
    }
}

impl std::error::Error for Gone {}

fn gone() -> io::Error { io::Error::new(io::ErrorKind::Other, Gone) }

/// The drive on which a path is now.
pub(super) fn drive_at(path: &Path) -> io::Result<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(std::fs::metadata(path)?.dev())
    }
    #[cfg(windows)]
    super::nt_nofollow::drive_at(path)
}

/// Opens the selected folder. During a job it is not created again.
fn open_selected<T>(drive: Option<u64>, open: impl FnOnce() -> io::Result<T>, drive_of: impl FnOnce(&T) -> io::Result<u64>)
    -> io::Result<(T, u64)> {
    let selected = match open() {
        Err(error) if error.kind() == io::ErrorKind::NotFound && drive.is_some() => return Err(gone()),
        opened => opened?,
    };
    let found = drive_of(&selected)?;
    if drive.map_or(false, |drive| drive != found) { return Err(gone()); }
    Ok((selected, found))
}

/// What it takes until a new name is on the drive.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum NewName {
    /// Its folder is synchronized.
    NeedsFolder,
    /// The file, too. Over SMB, nothing happens for a folder (`cifs_dir_fsync`), and a file reaches the drive of the other
    /// computer with its name.
    NeedsFile,
    /// The file, before the next rename. On FAT, Linux makes a new entry for the name (`vfat_rename`), which has neither size nor
    /// content until the file is written once more. The entries of several files share a sector.
    NeedsFileAtOnce,
}

#[cfg(unix)]
#[derive(Debug)]
pub(super) struct Folder {
    directory: File,
    drive: u64,
    /// The owner that new files have here, if it is not this user.
    owner: std::sync::OnceLock<Option<u32>>,
}

/// Not every filesystem has permissions.
pub(super) fn set_mode(file: &File, mode: u32) {
    #[cfg(unix)]
    if unsafe { libc::fchmod(std::os::unix::io::AsRawFd::as_raw_fd(file), (mode & 0o777) as libc::mode_t) } != 0 {
        crate::log::debug!("cannot set the permissions of a received file: {}", io::Error::last_os_error());
    }
    #[cfg(not(unix))]
    let _ = (file, mode);
}

#[cfg(unix)]
impl Folder {
    /// Opens `below` in the directory `selected`. Links are followed in `selected` only, as `open_folder`
    /// describes.
    /// `drive` is the one that the job began with, see `Target`.
    pub(super) fn open(selected: &Path, below: &Path, create: bool, drive: Option<u64>) -> io::Result<Self> {
        use std::os::unix::fs::MetadataExt;
        let (selected, drive) = open_selected(drive,
            || super::open_folder(selected, Path::new(""), create && drive.is_none()),
            |selected| Ok(selected.metadata()?.dev()))?;
        let directory = super::open_folder_in(selected, below, create, true)?;
        Ok(Self { directory, drive, owner: std::sync::OnceLock::new() })
    }

    /// Makes an empty folder and returns its drive. It is not worth waiting for the drive to write it.
    pub(super) fn make(selected: &Path, below: &Path, drive: Option<u64>) -> io::Result<u64> {
        use std::os::unix::fs::MetadataExt;
        let (selected, drive) = open_selected(drive,
            || super::open_folder(selected, Path::new(""), drive.is_none()),
            |selected| Ok(selected.metadata()?.dev()))?;
        super::open_folder_in(selected, below, true, false)?;
        Ok(drive)
    }

    pub(super) fn drive(&self) -> u64 { self.drive }

    pub(super) fn identity(&self) -> io::Result<(u64, u64)> {
        use std::os::unix::fs::MetadataExt;
        self.directory.metadata().map(|found| (found.dev(), found.ino()))
    }

    /// A name in here for a system call.
    fn name(&self, name: &OsStr, purpose: &str) -> io::Result<std::ffi::CString> {
        #[cfg(all(test, target_os = "linux"))]
        let found = super::tests::found_in_any_case(&self.directory, name);
        #[cfg(all(test, target_os = "linux"))]
        let name = found.as_deref().unwrap_or(name);
        super::cstring_from_os_str(name, purpose)
    }

    /// The directory decides about that.
    pub(super) fn can_replace(&self, _name: &OsStr) -> io::Result<()> { Ok(()) }

    pub(super) fn create_file(&self, name: &OsStr) -> io::Result<File> {
        create_new_file(&self.directory, &self.name(name, "received file")?)
    }

    pub(super) fn open_file(&self, name: &OsStr) -> io::Result<File> {
        let name = self.name(name, "received file")?;
        super::open_regular_child(&self.directory, &name)
    }

    /// Whether no other account can have put this file here.
    pub(super) fn is_own(&self, file: &File) -> bool {
        use std::os::unix::fs::MetadataExt;
        file.metadata().map_or(false, |found| found.nlink() <= 1 && self.is_own_user(found.uid()).unwrap_or(false))
    }

    /// Whether this is the owner of what this process creates here.
    fn is_own_user(&self, owner: u32) -> io::Result<bool> {
        if owner == unsafe { libc::geteuid() } { return Ok(true); }
        // FAT, SMB, Android's shared storage and others give every file the same owner.
        Ok(*self.owner.get_or_init(|| self.owner_of_new_files().ok()) == Some(owner))
    }

    fn owner_of_new_files(&self) -> io::Result<u32> {
        use std::os::unix::fs::MetadataExt;
        let name = super::receive::random_part_name(OsStr::new(""));
        let new = self.create_file(&name)?;
        let owner = new.metadata()?.uid();
        self.remove(&name, &new)?;
        Ok(owner)
    }

    /// Removes a directory in which earlier versions kept unfinished files, if nothing else is in it and no
    /// such version uses it. Returns whether it did.
    #[cfg(target_os = "linux")]
    pub(super) fn remove_old_container(&self, name: &OsStr) -> io::Result<bool> {
        use std::{io::Read, os::unix::io::AsRawFd};
        const FILES: [&[u8]; 4] = [b"payload.download", b"resume.digest", b"resume.digest.tmp", b"claim.download.lock"];
        let open = |parent: &File, name: &std::ffi::CStr| {
            super::unix_open_directory_at_no_follow(parent.as_raw_fd(), name, None)
        };
        let name = super::cstring_from_os_str(name, "directory of unfinished files")?;
        let container = open(&self.directory, &name)?;
        // The locks stay until everything is removed.
        let (mut files, mut directories, mut is_marked) = (Vec::new(), Vec::new(), false);
        for entry in super::unix_directory_entry_names(&container)? {
            let is_key = entry.as_bytes().len() == 64 && entry.as_bytes().iter().all(u8::is_ascii_hexdigit);
            if entry.as_bytes() == b"identity" {
                // It has the name of its directory. Other programs, too, call files like this.
                let mark = super::open_regular_child(&container, &entry)?;
                let mut content = Vec::new();
                (&mark).take(name.to_bytes().len() as u64 + 1).read_to_end(&mut content)?;
                is_marked = self.is_own(&mark) && content == name.to_bytes();
                files.push((container.try_clone()?, entry, mark));
            } else if is_key {
                let directory = open(&container, &entry)?;
                for file_name in super::unix_directory_entry_names(&directory)? {
                    let file = super::open_regular_child(&directory, &file_name)?;
                    if !FILES.contains(&file_name.as_bytes()) || !self.is_own(&file) || !super::try_lock(&file) {
                        return Ok(false);
                    }
                    files.push((directory.try_clone()?, file_name, file));
                }
                directories.push(entry);
            } else {
                return Ok(false);
            }
        }
        if !is_marked && !(files.is_empty() && directories.is_empty()) { return Ok(false); }
        let remove = |directory: &File, name: &std::ffi::CStr, flags: libc::c_int| {
            if unsafe { libc::unlinkat(directory.as_raw_fd(), name.as_ptr(), flags) } == 0 { return Ok(()); }
            Err(io::Error::last_os_error())
        };
        // The mark goes last, so that the next attempt recognizes what is left.
        for (directory, entry, _) in files.iter().filter(|(_, entry, _)| entry.as_bytes() != b"identity") {
            remove(directory, entry, 0)?;
        }
        for directory in &directories { remove(&container, directory, libc::AT_REMOVEDIR)?; }
        if is_marked { remove(&container, &std::ffi::CString::new("identity")?, 0)?; }
        // Nothing but an empty directory goes, whatever has this name now.
        remove(&self.directory, &name, libc::AT_REMOVEDIR)?;
        Ok(true)
    }

    /// What has this name. Fails if that is a directory.
    pub(super) fn existing(&self, name: &OsStr) -> io::Result<Option<Existing>> {
        use std::os::unix::io::AsRawFd;
        let name = self.name(name, "destination")?;
        let Some(found) = super::unix_optional_fstatat_no_follow(self.directory.as_raw_fd(), &name)? else {
            return Ok(None);
        };
        if super::unix_file_type(&found) == libc::S_IFDIR as libc::mode_t { return Err(name_is_a_directory()); }
        let is_own_file = found.st_uid == unsafe { libc::geteuid() }
            && super::unix_file_type(&found) == libc::S_IFREG as libc::mode_t;
        let time = |seconds: i64, nanoseconds: i64| std::time::UNIX_EPOCH.checked_add(std::time::Duration::new(
            u64::try_from(seconds).ok()?, u32::try_from(nanoseconds).ok()?));
        Ok(Some(Existing {
            size: found.st_size as u64,
            modified: u64::try_from(found.st_mtime).unwrap_or(0),
            // The second one also notices a file that somebody has moved here or copied with its time.
            touched: time(found.st_mtime as i64, found.st_mtime_nsec as i64)
                .max(time(found.st_ctime as i64, found.st_ctime_nsec as i64)),
            mode: is_own_file.then(|| u32::from(found.st_mode) & 0o777),
        }))
    }

    pub(super) fn holds(&self, name: &OsStr, file: &File) -> io::Result<bool> {
        use std::os::unix::io::AsRawFd;
        let name = self.name(name, "received file")?;
        Ok(match super::unix_optional_fstatat_no_follow(self.directory.as_raw_fd(), &name)? {
            Some(named) => super::unix_same_object(&named, &super::unix_fstat(file)?),
            None => false,
        })
    }

    pub(super) fn rename(&self, from: &OsStr, file: &File, to: &OsStr) -> io::Result<()> {
        use std::os::unix::io::AsRawFd;
        let _ = file;
        let folder = self.directory.as_raw_fd();
        let from = self.name(from, "received file")?;
        let to = self.name(to, "destination")?;
        #[cfg(all(test, target_os = "linux"))]
        super::power_cut::is_renamed(&self.directory, file, &from, &to);
        if unsafe { libc::renameat(folder, from.as_ptr(), folder, to.as_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Fails with `AlreadyExists` if something has the name.
    pub(super) fn rename_new(&self, from: &OsStr, file: &File, to: &OsStr) -> io::Result<()> {
        let _ = file;
        let (from, to) = (self.name(from, "received file")?, self.name(to, "destination")?);
        #[cfg(all(test, target_os = "linux"))]
        super::power_cut::is_renamed(&self.directory, file, &from, &to);
        let renamed = super::unix_rename_no_replace(&self.directory, &from, &to);
        #[cfg(all(test, target_os = "linux"))]
        if renamed.is_err() { super::power_cut::is_not_renamed(&self.directory, &to); }
        renamed
    }

    /// Removes `name` if it is still `file`.
    pub(super) fn remove(&self, name: &OsStr, file: &File) -> io::Result<()> {
        use std::os::unix::io::AsRawFd;
        if !self.holds(name, file)? { return Ok(()); }
        let name = self.name(name, "received file")?;
        if unsafe { libc::unlinkat(self.directory.as_raw_fd(), name.as_ptr(), 0) } != 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::NotFound { return Err(error); }
        }
        Ok(())
    }

    pub(super) fn sync(&self) -> io::Result<()> { super::sync_folder(&self.directory) }

    /// What it takes until a new name is on the drive, apart from `sync`.
    pub(super) fn new_name(&self) -> NewName {
        #[cfg(all(test, target_os = "linux"))]
        if super::power_cut::is_fat(&self.directory) { return NewName::NeedsFileAtOnce; }
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            use std::os::unix::io::AsRawFd;
            const MSDOS_SUPER_MAGIC: u32 = 0x4d44;
            const CIFS_SUPER_MAGIC: u32 = 0xff53_4d42;
            const SMB2_SUPER_MAGIC: u32 = 0xfe53_4d42;
            let mut found = std::mem::MaybeUninit::<libc::statfs>::uninit();
            if unsafe { libc::fstatfs(self.directory.as_raw_fd(), found.as_mut_ptr()) } != 0 { return NewName::NeedsFolder; }
            match unsafe { found.assume_init() }.f_type as u32 {
                MSDOS_SUPER_MAGIC => NewName::NeedsFileAtOnce,
                CIFS_SUPER_MAGIC | SMB2_SUPER_MAGIC => NewName::NeedsFile,
                _ => NewName::NeedsFolder,
            }
        }
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        NewName::NeedsFolder
    }

    /// Synchronizes the names and files that are here already. Linux does it for the whole drive.
    pub(super) fn sync_drive(&self) -> io::Result<()> {
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::io::{AsRawFd, FromRawFd};
            // The directory itself may only be open to look for names.
            let readable = unsafe {
                libc::openat(self.directory.as_raw_fd(), b".\0".as_ptr().cast(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC)
            };
            if readable < 0 { return Ok(()); }
            let readable = unsafe { File::from_raw_fd(readable) };
            if unsafe { libc::syncfs(readable.as_raw_fd()) } != 0 { super::unless_unsupported(Err(io::Error::last_os_error()))?; }
            #[cfg(test)]
            super::power_cut::drive_is_synced(&readable);
        }
        self.sync()
    }

    /// Calls `each` for the names in here until it returns false.
    pub(super) fn each_name(&self, each: &mut dyn FnMut(std::ffi::OsString) -> bool) -> io::Result<()> {
        use std::os::unix::ffi::OsStrExt;
        super::unix_each_entry(&self.directory, &mut |name| each(OsStr::from_bytes(name.to_bytes()).to_owned()))
    }
}

/// The file gets the permissions of any new file: the umask or the directory's default ACL decide.
#[cfg(unix)]
fn create_new_file(folder: &File, name: &std::ffi::CStr) -> io::Result<File> {
    use std::os::unix::io::{AsRawFd, FromRawFd};
    #[cfg(test)]
    if super::tests::DRIVE_REFUSES_NAMES.load(std::sync::atomic::Ordering::SeqCst)
        && name.to_bytes().iter().any(|byte| *byte < 32 || b"<>:\"|?*\\".contains(byte)) {
        return Err(io::Error::from_raw_os_error(libc::EINVAL));
    }
    let fd = unsafe {
        libc::openat(folder.as_raw_fd(), name.as_ptr(), libc::O_RDWR | libc::O_CREAT | libc::O_EXCL
            | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NOCTTY, 0o666 as libc::c_uint)
    };
    if fd < 0 { return Err(io::Error::last_os_error()); }
    let file = unsafe { File::from_raw_fd(fd) };
    #[cfg(all(test, target_os = "linux"))]
    {
        super::power_cut::name_is_new(folder, name);
        super::power_cut::content_is_new(&file);
    }
    Ok(file)
}

#[cfg(windows)]
#[derive(Debug)]
pub(super) struct Folder {
    directory: super::nt_nofollow::Directory,
    drive: u64,
}

#[cfg(windows)]
impl Folder {
    pub(super) fn open(selected: &Path, below: &Path, create: bool, drive: Option<u64>) -> io::Result<Self> {
        use super::nt_nofollow::{drive_of, open_folder, open_folder_in};
        let (selected, drive) = open_selected(drive,
            || open_folder(selected, Path::new(""), create && drive.is_none()), drive_of)?;
        Ok(Self { directory: open_folder_in(selected, below, create)?, drive })
    }

    pub(super) fn drive(&self) -> u64 { self.drive }

    pub(super) fn make(selected: &Path, below: &Path, drive: Option<u64>) -> io::Result<u64> {
        Self::open(selected, below, true, drive).map(|folder| folder.drive)
    }

    pub(super) fn identity(&self) -> io::Result<(u64, u64)> { super::nt_nofollow::identity(&self.directory) }

    pub(super) fn can_replace(&self, name: &OsStr) -> io::Result<()> {
        super::nt_nofollow::can_replace(&self.directory, name)
    }

    pub(super) fn rename_new(&self, _from: &OsStr, file: &File, to: &OsStr) -> io::Result<()> {
        super::nt_nofollow::rename_part(&self.directory, file, to, false)
    }

    pub(super) fn create_file(&self, name: &OsStr) -> io::Result<File> {
        super::nt_nofollow::open_part(&self.directory, name, true)
    }

    pub(super) fn open_file(&self, name: &OsStr) -> io::Result<File> {
        super::nt_nofollow::open_part(&self.directory, name, false)
    }

    /// Whether no other account can have put this file here.
    pub(super) fn is_own(&self, file: &File) -> bool {
        let is_own = || -> io::Result<bool> {
            if super::nt_nofollow::number_of_links(file)? > 1 { return Ok(false); }
            let Some(owner) = super::nt_nofollow::foreign_owner(file)? else { return Ok(true) };
            // A share can give every file the same owner.
            let name = super::receive::random_part_name(OsStr::new(""));
            let new = self.create_file(&name)?;
            let own = super::nt_nofollow::foreign_owner(&new);
            self.remove(&name, &new)?;
            Ok(own? == Some(owner))
        };
        is_own().unwrap_or(false)
    }

    pub(super) fn existing(&self, name: &OsStr) -> io::Result<Option<Existing>> {
        super::nt_nofollow::existing(&self.directory, name)
    }

    /// The rename below acts on the file itself, whatever name it has.
    pub(super) fn holds(&self, _name: &OsStr, _file: &File) -> io::Result<bool> { Ok(true) }

    pub(super) fn rename(&self, _from: &OsStr, file: &File, to: &OsStr) -> io::Result<()> {
        super::nt_nofollow::rename_part(&self.directory, file, to, true)
    }

    pub(super) fn remove(&self, _name: &OsStr, file: &File) -> io::Result<()> {
        super::nt_nofollow::remove_part(file)
    }

    /// NTFS keeps its directories in a journal, and there is no such operation for them.
    pub(super) fn sync(&self) -> io::Result<()> { Ok(()) }

    /// Nothing can be done for a folder here.
    pub(super) fn new_name(&self) -> NewName { NewName::NeedsFile }

    /// What is flushed for a file includes all earlier changes of the drive, because they are in one journal.
    pub(super) fn sync_drive(&self) -> io::Result<()> {
        let name = super::receive::random_part_name(OsStr::new(""));
        let file = self.create_file(&name)?;
        let synced = super::sync_file(&file);
        self.remove(&name, &file).and(synced)
    }

    pub(super) fn each_name(&self, each: &mut dyn FnMut(std::ffi::OsString) -> bool) -> io::Result<()> {
        super::nt_nofollow::each_name(&self.directory, each)
    }
}

pub(super) fn name_is_a_directory() -> io::Error {
    io::Error::new(io::ErrorKind::AlreadyExists, "a directory has the name of this file")
}
