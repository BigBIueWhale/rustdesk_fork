//! The files that a paste on the other computer can ask for: what was copied here, and folders with all that is in
//! them. The list is the same on every system. What cannot be pasted is left out and named, because one locked
//! folder must not keep all the others from being pasted.

use crate::LeftOut;
use hbb_common::fs::{explain_io, Links, Task};
use std::{
    collections::HashSet,
    fs::Metadata,
    io,
    path::{Path, PathBuf},
};

/// How long the path of a pasted file can be in UTF-16 in the usual list. Windows has given its format.
pub(crate) const MAX_PATH_UNITS: usize = 259;
/// The same in the list with longer paths, and the longest path of Windows.
pub(crate) const MAX_LONG_PATH_UNITS: usize = 32_767;
pub(crate) const PATH_TOO_LONG: &str = "its path is too long for a paste, but not for the file transfer";

/// Calls `add` with the place of each file, the folder that its path in the paste begins after, and what it is.
/// `first_error` is there if there is nothing to paste at all. A path of more than `longest` units is left out.
pub(crate) fn list(
    copied: &[PathBuf],
    longest: usize,
    add: &mut dyn FnMut(&Path, &Path, &Metadata) -> io::Result<()>,
) -> Result<LeftOut, (PathBuf, io::Error)> {
    let mut listing = Listing {
        add,
        longest,
        around: PathBuf::new(),
        names: HashSet::new(),
        links: Links::new(copied.iter().map(PathBuf::as_path), true),
        left_out: LeftOut::default(),
        first_error: None,
        is_empty: true,
    };
    for path in copied {
        // Search results come from different folders.
        listing.around = path.parent().unwrap_or(path).to_owned();
        listing.add(path, true);
    }
    match listing.first_error {
        Some(error) if listing.is_empty => Err(error),
        _ => Ok(listing.left_out),
    }
}

struct Listing<'a> {
    add: &'a mut dyn FnMut(&Path, &Path, &Metadata) -> io::Result<()>,
    longest: usize,
    around: PathBuf,
    /// Of the items themselves, and all others that can meet.
    names: HashSet<String>,
    links: Links,
    left_out: LeftOut,
    first_error: Option<(PathBuf, io::Error)>,
    is_empty: bool,
}

impl Listing<'_> {
    fn add(&mut self, path: &Path, is_chosen: bool) {
        if let Err(error) = self.try_add(path, is_chosen) {
            let name = path.strip_prefix(&self.around).unwrap_or(path);
            self.left_out.add(&name.to_string_lossy(), &explain_io(&error, Task::Read));
            self.first_error.get_or_insert_with(|| (path.to_owned(), error));
        }
    }

    fn try_add(&mut self, path: &Path, is_chosen: bool) -> io::Result<()> {
        let refused = |reason: &str| io::Error::new(io::ErrorKind::Other, reason);
        let is_link = !is_chosen && std::fs::symlink_metadata(path)?.file_type().is_symlink();
        let metadata = if is_link {
            self.links.follow(path.parent().unwrap_or(path), path).map_err(|reason| refused(&reason))?
        } else {
            std::fs::metadata(path)?
        };
        if path.file_name().is_none() { return Err(refused("a whole file system has no name")); }
        let name = path.strip_prefix(&self.around).unwrap_or(path).to_string_lossy();
        if name.encode_utf16().count() > self.longest { return Err(refused(PATH_TOO_LONG)); }
        // What is no Unicode is replaced, and then two names can be the same.
        if (is_chosen || name.contains('\u{fffd}')) && !self.names.insert(name.into_owned()) {
            return Err(refused("another copied file has the same name"));
        }
        // Reading a pipe would wait for somebody who writes to it.
        if !metadata.is_file() && !metadata.is_dir() { return Err(refused("it is a device, a pipe or a socket")); }
        let entries = if metadata.is_dir() { Some(std::fs::read_dir(path)?) } else { None };
        if entries.is_none() { check_readable(path)?; }
        (self.add)(path, &self.around, &metadata)?;
        self.is_empty = false;
        for entry in entries.into_iter().flatten().flatten() { self.add(&entry.path(), false); }
        Ok(())
    }
}

#[cfg(unix)]
fn check_readable(path: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    if unsafe { hbb_common::libc::access(path.as_ptr(), hbb_common::libc::R_OK) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(unix))]
fn check_readable(path: &Path) -> io::Result<()> { std::fs::File::open(path).map(|_| ()) }
