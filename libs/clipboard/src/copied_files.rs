//! The files that a paste on the other computer can ask for: what was copied here, and folders with all that is in
//! them. The list is the same on every system. What cannot be pasted is left out and named, because one locked
//! folder must not keep all the others from being pasted.

use crate::{paste_names::DESCRIPTOR_BYTES, LeftOut};
use hbb_common::fs::{explain_io, Links, Task};
use std::{
    collections::HashSet,
    fs::Metadata,
    io,
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};

/// How long the path of a pasted file can be in UTF-16 in the usual list. Windows has given its format.
pub(crate) const MAX_PATH_UNITS: usize = 259;
/// The same in the list with longer paths, and the longest path of Windows.
pub(crate) const MAX_LONG_PATH_UNITS: usize = 32_767;
/// What `write_long_paths` puts before each path, and the two numbers that say how many there are of each kind.
const LONG_PATH_HEAD_BYTES: usize = 8;
const LIST_HEAD_BYTES: usize = 8;
/// How long files are opened to see whether they can be read. The virus scanner of Windows looks at each of them, which
/// took five minutes for 80,000 small ones, and the other computer does not wait so long for the list. A file that was not
/// opened and cannot be read fails when it is pasted.
const CHECK_TIME: Duration = Duration::from_secs(3);
pub(crate) const PATH_TOO_LONG: &str = "its path is too long for a paste, but not for the file transfer";

/// Calls `add` with the place of each file, the folder that its path in the paste begins after, and what it is.
/// `first_error` is there if there is nothing to paste at all. A path of more than `longest` units is left out.
///
/// The files with long paths come last, because not every computer can get them. They have no more than the room that
/// the others leave in a list of `limit` bytes. Without an error, `add` has put the file into the list.
pub(crate) fn list(
    copied: &[PathBuf],
    longest: usize,
    limit: usize,
    add: &mut dyn FnMut(&Path, &Path, &Metadata) -> io::Result<()>,
) -> Result<LeftOut, (PathBuf, io::Error)> {
    let mut listing = Listing {
        add,
        longest,
        limit,
        around: Path::new("").into(),
        names: HashSet::new(),
        links: Links::new(copied.iter().map(PathBuf::as_path), true),
        left_out: LeftOut::default(),
        first_error: None,
        usual: 0,
        long: Vec::new(),
        long_bytes: 0,
        is_empty: true,
        check_until: Instant::now() + CHECK_TIME,
    };
    for path in copied {
        // Search results come from different folders.
        listing.around = path.parent().unwrap_or(path).into();
        listing.add(path, true);
    }
    listing.add_long();
    match listing.first_error {
        Some(error) if listing.is_empty => Err(error),
        _ => Ok(listing.left_out),
    }
}

struct Listing<'a> {
    add: &'a mut dyn FnMut(&Path, &Path, &Metadata) -> io::Result<()>,
    longest: usize,
    limit: usize,
    around: Rc<Path>,
    /// Of the items themselves, and all others that can meet.
    names: HashSet<String>,
    links: Links,
    left_out: LeftOut,
    first_error: Option<(PathBuf, io::Error)>,
    /// How many files with paths of the usual length are in the list.
    usual: usize,
    /// The others, with the folder around them and their bytes in the list.
    long: Vec<(PathBuf, Rc<Path>, Metadata, usize)>,
    long_bytes: usize,
    is_empty: bool,
    check_until: Instant,
}

impl Listing<'_> {
    fn add(&mut self, path: &Path, is_chosen: bool) {
        if let Err(error) = self.try_add(path, is_chosen) { self.leave_out(path, error); }
    }

    fn leave_out(&mut self, path: &Path, error: io::Error) {
        let name = path.strip_prefix(&self.around).unwrap_or(path);
        self.left_out.add(&name.to_string_lossy(), &explain_io(&error, Task::Read));
        self.first_error.get_or_insert_with(|| (path.to_owned(), error));
    }

    fn add_long(&mut self) {
        let mut room = self.limit.saturating_sub(LIST_HEAD_BYTES + DESCRIPTOR_BYTES * self.usual);
        // A folder comes before what is in it. So after the first one without room, none is added.
        let mut is_full = false;
        for (path, around, metadata, bytes) in std::mem::take(&mut self.long) {
            self.around = around;
            is_full = is_full || bytes > room;
            let added = if is_full {
                Err(io::Error::new(io::ErrorKind::Other, PATH_TOO_LONG))
            } else {
                (self.add)(&path, &self.around, &metadata)
            };
            match added {
                Ok(()) => {
                    room -= bytes;
                    self.is_empty = false;
                }
                Err(error) => {
                    is_full = true;
                    self.leave_out(&path, error);
                }
            }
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
        let units = name.encode_utf16().count();
        if units > self.longest { return Err(refused(PATH_TOO_LONG)); }
        // What is no Unicode is replaced, and then two names can be the same.
        if (is_chosen || name.contains('\u{fffd}')) && !self.names.insert(name.into_owned()) {
            return Err(refused("another copied file has the same name"));
        }
        // Reading a pipe would wait for somebody who writes to it.
        if !metadata.is_file() && !metadata.is_dir() { return Err(refused("it is a device, a pipe or a socket")); }
        let entries = if metadata.is_dir() { Some(std::fs::read_dir(path)?) } else { None };
        if entries.is_none() && Instant::now() < self.check_until { check_readable(path)?; }
        if units > MAX_PATH_UNITS {
            let bytes = DESCRIPTOR_BYTES + LONG_PATH_HEAD_BYTES + 2 * units;
            if bytes > self.limit.saturating_sub(self.long_bytes) { return Err(refused(PATH_TOO_LONG)); }
            self.long_bytes += bytes;
            self.long.push((path.to_owned(), self.around.clone(), metadata, bytes));
        } else {
            (self.add)(path, &self.around, &metadata)?;
            self.usual += 1;
            self.is_empty = false;
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_paths_come_last_and_take_only_the_room_that_is_left() {
        let root = std::env::temp_dir().join(format!("paste-room-{}", std::process::id()));
        let deep = Path::new("a").join("d".repeat(200)).join("e".repeat(100));
        std::fs::create_dir_all(root.join(&deep)).unwrap();
        for name in ["1", "2", "3"] { std::fs::write(root.join(&deep).join(name), name).unwrap(); }
        std::fs::write(root.join("y.txt"), "").unwrap();
        std::fs::write(root.join("z.txt"), "").unwrap();
        let copied = ["a", "z.txt", "y.txt"].map(|name| root.join(name));
        // What is in the list, and what the user is told, when `refused` cannot be added.
        let paste = |limit: usize, refused: &str| {
            let mut names = Vec::new();
            let left_out = list(&copied, MAX_LONG_PATH_UNITS, limit, &mut |path, around, _| {
                let name = path.strip_prefix(around).unwrap().to_owned();
                if name.ends_with(refused) { return Err(io::Error::new(io::ErrorKind::Other, "no memory")); }
                names.push(name);
                Ok(())
            });
            (names, left_out.unwrap().to_string())
        };
        let usual = vec!["a".into(), Path::new("a").join("d".repeat(200)), "z.txt".into(), "y.txt".into()];
        let folder = DESCRIPTOR_BYTES + LONG_PATH_HEAD_BYTES + 2 * 303;
        let file = folder + 2 * 2;
        let whole = LIST_HEAD_BYTES + DESCRIPTOR_BYTES * 4 + folder + 3 * file;

        let (names, left_out) = paste(whole, "nothing");
        assert_eq!((names.len(), &names[..4], &names[4]), (8, &usual[..], &deep));
        assert!(left_out.starts_with("0 "), "{left_out}");
        // A folder that never has room is named without what is in it.
        for (limit, count, named) in [
            (whole - 1, 7, 1), (whole - file, 7, 1), (whole - file - 1, 6, 2), (whole - 3 * file - 1, 4, 4), (0, 4, 1),
        ] {
            let (names, left_out) = paste(limit, "nothing");
            assert_eq!((names.len(), &names[..4]), (count, &usual[..]), "{limit}");
            let what = format!("{named} of the copied files and folders cannot be pasted: ");
            assert!(left_out.starts_with(&what) && left_out.contains(PATH_TOO_LONG), "{left_out}");
        }
        // Without its folder a file has no place in the paste.
        let (names, left_out) = paste(whole, deep.to_str().unwrap());
        assert_eq!(names, usual);
        assert!(left_out.starts_with("4 "), "{left_out}");
        std::fs::remove_dir_all(&root).unwrap();
    }
}
