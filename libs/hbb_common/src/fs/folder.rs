//! An open directory. Everything that a transfer does in it is relative to this handle.

use super::receive::Existing;
#[cfg(unix)]
use crate::libc;
use std::{ffi::OsStr, fs::File, io, path::Path};
#[cfg(unix)]
use std::convert::TryFrom;

#[cfg(unix)]
#[derive(Debug)]
pub(super) struct Folder(File);

#[cfg(unix)]
impl Folder {
    /// Opens `below` in the directory `selected`. Links are followed in `selected` only, as `open_folder`
    /// describes.
    pub(super) fn open(selected: &Path, below: &Path, create: bool) -> io::Result<Self> {
        super::open_folder(selected, below, create).map(Self)
    }

    pub(super) fn create_file(&self, name: &OsStr) -> io::Result<File> {
        create_new_file(&self.0, &super::cstring_from_os_str(name, "received file")?)
    }

    pub(super) fn open_file(&self, name: &OsStr) -> io::Result<File> {
        let name = super::cstring_from_os_str(name, "received file")?;
        super::open_regular_child(&self.0, &name)
    }

    /// Whether no other account can have put this file here.
    pub(super) fn is_own(&self, file: &File) -> bool {
        use std::os::unix::fs::MetadataExt;
        file.metadata().map_or(false, |found| found.nlink() <= 1 && self.is_own_user(found.uid()).unwrap_or(false))
    }

    /// Whether this is the owner of what this process creates here.
    fn is_own_user(&self, owner: u32) -> io::Result<bool> {
        use std::os::unix::fs::MetadataExt;
        if owner == unsafe { libc::geteuid() } { return Ok(true); }
        // FAT, SMB, Android's shared storage and others give every file the same owner.
        let name = super::receive::random_part_name(OsStr::new(""));
        let new = self.create_file(&name)?;
        let own = new.metadata()?.uid();
        self.remove(&name, &new)?;
        Ok(own == owner)
    }

    /// Removes a directory in which earlier versions kept unfinished files, if nothing else is in it and no
    /// such version uses it. Returns whether it did.
    #[cfg(target_os = "linux")]
    pub(super) fn remove_old_container(&self, name: &OsStr) -> io::Result<bool> {
        use std::os::unix::{fs::MetadataExt, io::AsRawFd};
        const FILES: [&[u8]; 4] = [b"payload.download", b"resume.digest", b"resume.digest.tmp", b"claim.download.lock"];
        let open = |parent: &File, name: &std::ffi::CStr| {
            super::unix_open_directory_at_no_follow(parent.as_raw_fd(), name, None)
        };
        let name = super::cstring_from_os_str(name, "directory of unfinished files")?;
        let container = open(&self.0, &name)?;
        if !self.is_own_user(container.metadata()?.uid())? { return Ok(false); }
        // The locks stay until everything is removed.
        let mut files = Vec::new();
        for entry in super::unix_directory_entry_names(&container)? {
            let is_key = entry.as_bytes().len() == 64 && entry.as_bytes().iter().all(u8::is_ascii_hexdigit);
            if entry.as_bytes() == b"identity" {
                files.push((container.try_clone()?, entry.clone(), super::open_regular_child(&container, &entry)?));
            } else if is_key {
                let directory = open(&container, &entry)?;
                for entry in super::unix_directory_entry_names(&directory)? {
                    let file = super::open_regular_child(&directory, &entry)?;
                    if !FILES.contains(&entry.as_bytes()) || !super::try_lock(&file) { return Ok(false); }
                    files.push((directory.try_clone()?, entry, file));
                }
            } else {
                return Ok(false);
            }
        }
        for (directory, entry, _) in &files {
            if unsafe { libc::unlinkat(directory.as_raw_fd(), entry.as_ptr(), 0) } != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        let container = open(&self.0, &name)?;
        super::unix_remove_directory_tree(&self.0, name, container, true)?;
        Ok(true)
    }

    /// What has this name. Fails if that is a directory.
    pub(super) fn existing(&self, name: &OsStr) -> io::Result<Option<Existing>> {
        use std::os::unix::io::AsRawFd;
        let name = super::cstring_from_os_str(name, "destination")?;
        let Some(found) = super::unix_optional_fstatat_no_follow(self.0.as_raw_fd(), &name)? else {
            return Ok(None);
        };
        if super::unix_file_type(&found) == libc::S_IFDIR as libc::mode_t { return Err(name_is_a_directory()); }
        Ok(Some(Existing { size: found.st_size as u64, modified: u64::try_from(found.st_mtime).unwrap_or(0) }))
    }

    pub(super) fn holds(&self, name: &OsStr, file: &File) -> io::Result<bool> {
        use std::os::unix::io::AsRawFd;
        let name = super::cstring_from_os_str(name, "received file")?;
        Ok(match super::unix_optional_fstatat_no_follow(self.0.as_raw_fd(), &name)? {
            Some(named) => super::unix_same_object(&named, &super::unix_fstat(file)?),
            None => false,
        })
    }

    pub(super) fn rename(&self, from: &OsStr, _file: &File, to: &OsStr) -> io::Result<()> {
        use std::os::unix::io::AsRawFd;
        let folder = self.0.as_raw_fd();
        let from = super::cstring_from_os_str(from, "received file")?;
        let to = super::cstring_from_os_str(to, "destination")?;
        if unsafe { libc::renameat(folder, from.as_ptr(), folder, to.as_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Removes `name` if it is still `file`.
    pub(super) fn remove(&self, name: &OsStr, file: &File) -> io::Result<()> {
        use std::os::unix::io::AsRawFd;
        if !self.holds(name, file)? { return Ok(()); }
        let name = super::cstring_from_os_str(name, "received file")?;
        if unsafe { libc::unlinkat(self.0.as_raw_fd(), name.as_ptr(), 0) } != 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::NotFound { return Err(error); }
        }
        Ok(())
    }

    pub(super) fn sync(&self) -> io::Result<()> { super::sync_folder(&self.0) }

    pub(super) fn names(&self) -> io::Result<Vec<std::ffi::OsString>> {
        use std::os::unix::ffi::OsStringExt;
        let names = super::unix_directory_entry_names(&self.0)?;
        Ok(names.into_iter().map(|name| std::ffi::OsString::from_vec(name.into_bytes())).collect())
    }
}

/// The file gets the permissions of any new file: the umask or the directory's default ACL decide.
#[cfg(unix)]
fn create_new_file(folder: &File, name: &std::ffi::CStr) -> io::Result<File> {
    use std::os::unix::io::{AsRawFd, FromRawFd};
    let fd = unsafe {
        libc::openat(folder.as_raw_fd(), name.as_ptr(), libc::O_RDWR | libc::O_CREAT | libc::O_EXCL
            | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NOCTTY, 0o666 as libc::c_uint)
    };
    if fd < 0 { return Err(io::Error::last_os_error()); }
    Ok(unsafe { File::from_raw_fd(fd) })
}

#[cfg(windows)]
#[derive(Debug)]
pub(super) struct Folder(std::os::windows::io::OwnedHandle);

#[cfg(windows)]
impl Folder {
    pub(super) fn open(selected: &Path, below: &Path, create: bool) -> io::Result<Self> {
        super::nt_nofollow::open_folder(selected, below, create).map(Self)
    }

    pub(super) fn create_file(&self, name: &OsStr) -> io::Result<File> {
        super::nt_nofollow::open_part(&self.0, name, true)
    }

    pub(super) fn open_file(&self, name: &OsStr) -> io::Result<File> {
        super::nt_nofollow::open_part(&self.0, name, false)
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
        super::nt_nofollow::existing(&self.0, name)
    }

    /// The rename below acts on the file itself, whatever name it has.
    pub(super) fn holds(&self, _name: &OsStr, _file: &File) -> io::Result<bool> { Ok(true) }

    pub(super) fn rename(&self, _from: &OsStr, file: &File, to: &OsStr) -> io::Result<()> {
        super::nt_nofollow::rename_part(file, to)
    }

    pub(super) fn remove(&self, _name: &OsStr, file: &File) -> io::Result<()> {
        super::nt_nofollow::remove_part(file)
    }

    /// NTFS keeps its directories in a journal, and there is no such operation for them.
    pub(super) fn sync(&self) -> io::Result<()> { Ok(()) }

    pub(super) fn names(&self) -> io::Result<Vec<std::ffi::OsString>> {
        super::nt_nofollow::names(&self.0)
    }
}

pub(super) fn name_is_a_directory() -> io::Error {
    io::Error::new(io::ErrorKind::AlreadyExists, "a directory has the name of this file")
}
