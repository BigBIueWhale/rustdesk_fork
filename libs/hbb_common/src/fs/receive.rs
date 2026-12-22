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
//! The part has the permissions of any new file of this user, because the finished file has them.

use super::{FileDigest, Folder};
use crate::{log, sha2::{Digest, Sha256}};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

const PART_SUFFIX: &str = ".rustdesk.part";
/// Parts that nobody has continued for this long are removed.
const PART_LIFETIME: Duration = Duration::from_secs(24 * 60 * 60);

/// Where a file goes: `name` as the sender calls it, below `base`, which the user has selected. For a
/// single file `name` is empty and `base` is the whole path.
#[derive(Clone, Debug)]
pub(super) struct Target {
    pub(super) base: PathBuf,
    pub(super) name: String,
}

impl Target {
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
        Ok((Folder::open(selected, below, create)?, file.ok_or_else(missing)?.to_owned()))
    }
}

/// What a received file would replace.
pub(super) struct Existing {
    pub(super) size: u64,
    pub(super) modified: u64,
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

/// The part of an earlier attempt, if it can be continued: nobody writes it, and no other account can
/// have put it there.
fn open_saved(folder: &Folder, part: &OsStr) -> Option<File> {
    match folder.open_file(part) {
        Ok(file) if folder.is_own(&file) && super::try_lock(&file) => Some(file),
        Ok(_) => None,
        Err(error) => {
            if error.kind() != io::ErrorKind::NotFound {
                log::warn!("cannot open an earlier part of a received file: {error}");
            }
            None
        }
    }
}

/// Removes old parts, and those of another version of `name`.
fn remove_leftovers(folder: &Folder, name: &OsStr) -> io::Result<()> {
    let of_this_file = format!("{}.", name.to_string_lossy());
    for part in folder.names()? {
        #[cfg(target_os = "linux")]
        if is_old_container_name(&part) {
            match folder.remove_old_container(&part) {
                Ok(true) => {}
                Ok(false) => log::info!("{part:?} is in use or has other files in it"),
                Err(error) => log::warn!("cannot remove {part:?}: {error}"),
            }
        }
        if !is_part_name(&part) { continue; }
        let Some(file) = open_saved(folder, &part) else { continue };
        let age = file.metadata()?.modified().ok()
            .and_then(|time| SystemTime::now().duration_since(time).ok()).unwrap_or_default();
        let shown = part.to_string_lossy();
        if age > PART_LIFETIME || shown.len() == of_this_file.len() + 16 + PART_SUFFIX.len()
            && shown.starts_with(&of_this_file) {
            folder.remove(&part, &file)?;
        }
    }
    Ok(())
}

/// How many bytes of this file are here already, and what it would replace.
pub(super) fn inspect(target: &Target, digest: &FileDigest) -> io::Result<(u64, Option<Existing>)> {
    let (folder, name) = match target.open(false) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok((0, None)),
        opened => opened?,
    };
    let saved = match open_saved(&folder, &part_name(&name, &part_key(&name, digest))) {
        Some(part) => part.metadata()?.len(),
        None => 0,
    };
    // The protocol cannot express a later position.
    let saved = if saved > digest.size { 0 } else { saved.min(u32::MAX.into()) };
    Ok((saved, folder.existing(&name)?))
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
    finished: bool,
}

impl Incoming {
    /// Starts from the beginning. `digest` is empty if the sender did not state it.
    pub(super) fn create(target: &Target, digest: &FileDigest, first_in_folder: bool) -> io::Result<Self> {
        let (folder, name) = target.open(true)?;
        folder.existing(&name)?;
        if first_in_folder {
            if let Err(error) = remove_leftovers(&folder, &name) {
                log::warn!("cannot remove earlier parts of received files: {error}");
            }
        }
        let known = part_name(&name, &part_key(&name, digest));
        if let Some(saved) = open_saved(&folder, &known) { folder.remove(&known, &saved)?; }
        // The first name can be taken, by another transfer of the same file or by another account.
        let mut failure = None;
        for part in [known, random_part_name(&name), random_part_name(OsStr::new(""))] {
            match folder.create_file(&part) {
                Ok(file) => {
                    let incoming = Self { folder, name, part, file, resumable: digest.size > 0, finished: false };
                    super::try_lock(&incoming.file);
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
        let file = open_saved(&folder, &part).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound,
            "the part of this file that arrived earlier is gone"))?;
        let available = file.metadata()?.len();
        if offset > available || available > digest.size {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!(
                "cannot continue after {offset} bytes: {available} of {} have arrived", digest.size)));
        }
        Ok(Self { folder, name, part, file, resumable: true, finished: false })
    }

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

    pub(super) fn finish(&mut self, size: u64, modified: Option<filetime::FileTime>) -> io::Result<()> {
        let arrived = self.file.metadata()?.len();
        if arrived != size {
            return Err(io::Error::new(io::ErrorKind::InvalidInput,
                format!("received file has {arrived} bytes, expected {size}")));
        }
        if let Err(error) = filetime::set_file_handle_times(&self.file, None, modified) {
            // FAT allows it only to the owner of the mount, and others do not have it.
            log::warn!("cannot set the time of a received file: {error}");
        }
        super::sync_file(&self.file)?;
        self.folder.rename(&self.part, &self.file, &self.name)?;
        if !self.folder.holds(&self.name, &self.file)? {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied,
                "another process exchanged the received file while it was being saved; it was not \
                 saved, and the previous file may be gone"));
        }
        self.finished = true;
        self.folder.sync().map_err(|error| io::Error::new(error.kind(), format!(
            "the file was saved, but may be lost in a power failure: {error}")))
    }

    /// Removes what has arrived.
    pub(super) fn discard(mut self) -> io::Result<()> {
        if self.finished { return Ok(()); }
        self.finished = true;
        self.folder.remove(&self.part, &self.file)
    }
}

impl Drop for Incoming {
    fn drop(&mut self) {
        // The connection was lost. Another attempt continues what has arrived.
        let arrived = || self.file.metadata().map_or(false, |part| part.len() > 0);
        if self.finished || self.resumable && arrived() { return; }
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
            Target { base: self.0.join(name), name: String::new() }
        }

        fn below(&self, name: &str) -> Target { Target { base: self.0.clone(), name: name.to_owned() } }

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

    fn receive(target: &Target, content: &[u8]) -> io::Result<()> {
        let mut incoming = Incoming::create(target, &DIGEST, true)?;
        incoming.stream(0)?.write_all(content)?;
        incoming.finish(content.len() as u64, time())
    }

    /// What is left when the connection is lost after three bytes.
    fn interrupt(target: &Target) {
        let incoming = Incoming::create(target, &DIGEST, true).unwrap();
        incoming.stream(0).unwrap().write_all(b"abc").unwrap();
    }

    #[test]
    fn a_file_is_complete_when_it_has_its_name() {
        let dir = Dir::new();
        for content in [b"abcdef", b"ABCDEF"] {
            let mut incoming = Incoming::create(&dir.below("a/b/file"), &DIGEST, true).unwrap();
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
        assert!(inspect(&dir.file("folder"), &DIGEST).is_err() && receive(&dir.file("folder"), b"abcdef").is_err());
        assert_eq!(dir.names(), ["file", "folder", "other"]);
    }

    #[test]
    fn links_are_followed_where_the_user_chose_the_path_and_nowhere_else() {
        let dir = Dir::new();
        std::fs::create_dir_all(dir.0.join("real/sub")).unwrap();
        symlink("real", dir.0.join("relative")).unwrap();
        symlink(dir.0.join("relative/sub"), dir.0.join("absolute")).unwrap();
        for (base, name) in [("relative", "one"), ("absolute", "two"), ("real/../absolute", "three")] {
            receive(&Target { base: dir.0.join(base), name: name.to_owned() }, b"abcdef").unwrap();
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
        assert!(matches!(inspect(&target, &DIGEST).unwrap(), (0, None)));
        interrupt(&target);
        assert_eq!(inspect(&target, &DIGEST).unwrap().0, 3);
        for other in [FileDigest { size: 7, ..DIGEST }, FileDigest { modified: 1, ..DIGEST }] {
            assert_eq!(inspect(&target, &other).unwrap().0, 0);
            assert!(Incoming::resume(&target, &other, 3).is_err());
        }
        assert!(Incoming::resume(&target, &DIGEST, 4).is_err());
        let mut incoming = Incoming::resume(&target, &DIGEST, 3).unwrap();
        // Nobody else can continue it meanwhile.
        assert_eq!(inspect(&target, &DIGEST).unwrap().0, 0);
        incoming.stream(3).unwrap().write_all(b"def").unwrap();
        incoming.finish(6, time()).unwrap();
        assert_eq!((dir.names(), std::fs::read(dir.0.join("file")).unwrap()), (vec!["file".to_owned()], b"abcdef".to_vec()));

        // It starts over, and it disappears on request or if nothing could recognize it.
        interrupt(&target);
        receive(&target, b"ABCDEF").unwrap();
        interrupt(&target);
        Incoming::resume(&target, &DIGEST, 3).unwrap().discard().unwrap();
        drop(Incoming::create(&target, &FileDigest::default(), true).unwrap());
        assert_eq!((dir.names(), std::fs::read(dir.0.join("file")).unwrap()), (vec!["file".to_owned()], b"ABCDEF".to_vec()));
    }

    #[test]
    fn a_long_part_continues_where_the_protocol_can_say_it() {
        let dir = Dir::new();
        let digest = FileDigest { size: 6 << 30, modified: 1 };
        drop({
            let incoming = Incoming::create(&dir.file("file"), &digest, true).unwrap();
            incoming.stream(0).unwrap().set_len(5 << 30).unwrap();
            incoming
        });
        assert_eq!(inspect(&dir.file("file"), &digest).unwrap().0, u64::from(u32::MAX));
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
                _ => first = Some(Incoming::create(&dir.file("file"), &DIGEST, true).unwrap()),
            }
            let identity = || std::fs::symlink_metadata(&part).map(|m| (m.ino(), m.mode(), m.nlink())).unwrap();
            let before = identity();
            assert_eq!(inspect(&dir.file("file"), &DIGEST).unwrap().0, 0, "{kind}");
            assert!(Incoming::resume(&dir.file("file"), &DIGEST, 3).is_err(), "{kind}");
            receive(&dir.file("file"), b"abcdef").unwrap();
            assert_eq!(identity(), before, "{kind}");
            assert_eq!(std::fs::read(&sentinel).unwrap(), b"abc", "{kind}");
            assert_eq!((dir.names().len(), std::fs::read(dir.0.join("file")).unwrap()), (3, b"abcdef".to_vec()), "{kind}");
            if let Some(mut first) = first {
                first.stream(0).unwrap().write_all(b"ABCDEF").unwrap();
                first.finish(6, time()).unwrap();
                assert_eq!(std::fs::read(dir.0.join("file")).unwrap(), b"ABCDEF");
            }
        }
    }

    #[test]
    fn an_exchanged_part_is_reported_and_an_opened_directory_is_kept() {
        let dir = Dir::new();
        let mut incoming = Incoming::create(&dir.file("file"), &DIGEST, true).unwrap();
        incoming.stream(0).unwrap().write_all(b"abcdef").unwrap();
        std::fs::rename(dir.part("file"), dir.0.join("moved")).unwrap();
        std::fs::write(dir.part("file"), b"planted").unwrap();
        assert!(incoming.finish(6, time()).unwrap_err().to_string().contains("may be gone"));
        incoming.discard().unwrap();
        assert_eq!((dir.names(), std::fs::read(dir.0.join("moved")).unwrap()),
            (vec!["file".to_owned(), "moved".to_owned()], b"abcdef".to_vec()));

        let outside = dir.0.join("outside");
        for name in ["folder", "outside"] { std::fs::create_dir(dir.0.join(name)).unwrap(); }
        let mut incoming = Incoming::create(&dir.file("folder/file"), &DIGEST, true).unwrap();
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
        for name in ["old", "new"] { interrupt(&dir.file(name)); }
        filetime::set_file_mtime(dir.part("old"), old).unwrap();
        for name in ["x.part", "x.0123456789abcdef.part", ".rustdesk.part", "x.0123.rustdesk.part"] {
            std::fs::write(dir.0.join(name), b"").unwrap();
            filetime::set_file_mtime(dir.0.join(name), old).unwrap();
        }
        // An older version of the same file.
        let version = dir.0.join(part_name(OsStr::new("file"), &part_key(OsStr::new("file"), &FileDigest { size: 9, modified: 9 })));
        std::fs::write(&version, b"").unwrap();
        receive(&dir.file("file"), b"abcdef").unwrap();
        assert!(!dir.part("old").exists() && !version.exists() && dir.part("new").exists());
        assert_eq!(dir.names().len(), 6);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn directories_of_earlier_versions_disappear_unless_they_hold_something_else() {
        let dir = Dir::new();
        let container = |id: char| dir.0.join(format!(".rustdesk-receive-{}", id.to_string().repeat(32)));
        let key = "c".repeat(64);
        for id in ['a', 'b', 'd', 'e'] {
            std::fs::create_dir_all(container(id).join(&key)).unwrap();
            std::fs::write(container(id).join("identity"), b"x").unwrap();
            for name in ["payload.download", "resume.digest", "claim.download.lock"] {
                std::fs::write(container(id).join(&key).join(name), b"x").unwrap();
            }
        }
        // One is empty, one has a foreign file, one is a link, one is in use.
        std::fs::create_dir(container('f')).unwrap();
        std::fs::write(container('b').join(&key).join("letter"), b"x").unwrap();
        symlink(container('b'), container('9')).unwrap();
        let lock = File::open(container('d').join(&key).join("claim.download.lock")).unwrap();
        assert!(super::super::try_lock(&lock));
        receive(&dir.file("file"), b"abcdef").unwrap();
        assert!(!container('a').exists() && !container('e').exists() && !container('f').exists());
        assert!(container('b').join(&key).join("payload.download").exists());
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
