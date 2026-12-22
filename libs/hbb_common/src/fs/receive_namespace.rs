//! Receive staging on Linux.
//!
//! The receiver may run as root while an unprivileged user can rename entries of the destination
//! directory, and Linux renames and removes by name, never by descriptor. Two rules follow.
//!
//! *Directories* are only created, trusted and removed in an *anchor*: a directory in which nobody
//! but this user and root can exchange entries. `mkdir` does not return what it created, so
//! anywhere else a receiver could be led into an unrelated private directory. Anchors are the
//! destination itself if it qualifies, otherwise this user's home, otherwise the destination's
//! nearest qualifying ancestor. If none of these can hold staging, `/var/tmp` may.
//!
//! * A *container* is this user's private directory in an anchor. Its few possible names are fixed,
//!   so no separate record has to be kept, recovered or retired. An entry can be older than the
//!   anchor's protection: whoever could write there may have given that name to any private
//!   directory of this user in it. So a container carries a mark with its own name, and only what
//!   receivers create is ever removed from it. Its lock excludes enrollment and retirement from
//!   each other; an active transfer does not hold it.
//! * An *artifacts* directory in a container belongs to one destination file. It holds the lease,
//!   the resume digest and, if files can be renamed from there into the destination, the payload.
//!
//! *Files* are created with `O_EXCL`, which returns exactly the created object. If no anchor shares
//! the destination's mount, the payload therefore gets a random name in the destination, recorded
//! in the artifacts directory together with a handle that outlives the process and is not reused.
//! Another user who can exchange that name can, by the same permission check on the same directory,
//! also exchange the final name, so this gives nobody anything new. The exchange is noticed: the
//! saved file is resumed only if its handle matches, and publication fails unless the final name
//! is the received object.
//!
//! Such a record lies on another filesystem than its payload, and not every filesystem can be told
//! from others after a restart. The payload's random name identifies its directory anyway. Only the
//! absence of that name proves nothing if another directory can look the same, and then the record
//! stays.

use super::{
    cstring_from_os_str, io_invalid_input, open_parent_dir_no_follow, open_regular_child_no_follow,
    remove_recv_child_at, sync_recv_directory, sync_recv_regular_file, unix_directory_entry_names,
    unix_fstat, unix_fstatat_no_follow, unix_require_same_object, unix_same_object,
    EmptyDirectoryRemovalState, ReceiveFileCreation, ReceiveOwnedArtifact,
    RegularFileAccess, RESERVED_NAME_PREFIX,
};
use crate::{libc, log, sha2::{Digest, Sha256}};
use std::{
    ffi::{CStr, CString, OsStr, OsString},
    fs::File,
    io::{self, Read, Write},
    os::unix::{ffi::{OsStrExt, OsStringExt}, fs::{FileExt, MetadataExt}, io::{AsRawFd, FromRawFd}},
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

/// More than one, because in a sticky directory another user can take a name first.
const CONTAINER_NAMES: u32 = 8;
const CONTAINER_MARK: &str = "identity";
/// `NFS_SUPER_MAGIC` and `FUSE_SUPER_MAGIC` in linux/magic.h.
const NFS_MAGIC: u32 = 0x6969;
const FUSE_MAGIC: u32 = 0x65735546;
const PROBE_ROLE: &str = "probe";
/// Symbolic links in an artifacts directory. They are only ever read, never followed: a link is
/// created complete, in one step.
const DESTINATION_PATH: &str = "destination";
const PAYLOAD_NAME: &str = "payload.name";
const PAYLOAD_HANDLE: &str = "payload.handle";
const BOOKKEEPING: [&str; 3] = [DESTINATION_PATH, PAYLOAD_NAME, PAYLOAD_HANDLE];
const ARTIFACTS: [&str; 4] = [".download", ".digest", ".digest.tmp", ".download.lock"];

fn refused(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, message)
}

fn after_cleanup(error: io::Error, cleanup: io::Result<()>, context: &str) -> io::Error {
    match cleanup {
        Ok(()) => error,
        Err(cleanup) => io::Error::new(error.kind(),
            format!("{error}; {context} cleanup failed: {cleanup}")),
    }
}

fn name(value: &str) -> io::Result<CString> {
    cstring_from_os_str(OsStr::new(value), "receive namespace")
}

fn container_name(index: u32) -> io::Result<CString> {
    // Users of one sticky directory need distinct names.
    name(&format!("{RESERVED_NAME_PREFIX}{index:08x}{:024x}", unsafe { libc::geteuid() }))
}

fn random_name(role: &str) -> io::Result<CString> {
    name(&format!("{RESERVED_NAME_PREFIX}{}.{role}", crate::uuid::Uuid::new_v4().simple()))
}

/// Whether this is what a process leaves that dies in `unlinks_open_files`.
fn is_probe(entry: &CStr) -> bool {
    entry.to_bytes().starts_with(RESERVED_NAME_PREFIX.as_bytes())
        && entry.to_bytes().strip_suffix(PROBE_ROLE.as_bytes()).is_some_and(|rest| rest.ends_with(b"."))
}

/// Whether nothing would be lost with this entry of a private directory.
fn is_spent(entry: &CStr, bookkeeping: &[&str]) -> bool {
    is_probe(entry) || bookkeeping.iter().any(|name| entry.to_bytes() == name.as_bytes())
}

fn lock(file: &File, operation: i32) -> io::Result<()> {
    loop {
        if unsafe { libc::flock(file.as_raw_fd(), operation) } == 0 { return Ok(()); }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted { return Err(error); }
    }
}

fn open_directory(parent: &File, child: &CStr, access: i32) -> io::Result<File> {
    let fd = unsafe {
        libc::openat(parent.as_raw_fd(), child.as_ptr(),
            access | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
    };
    if fd < 0 { return Err(io::Error::last_os_error()); }
    Ok(unsafe { File::from_raw_fd(fd) })
}

/// Resolves `path` without following links and without entering another mount, which can be another
/// user's filesystem that never answers.
fn openat2(parent: &File, path: &CStr, flags: i32) -> io::Result<File> {
    let mut how: libc::open_how = unsafe { std::mem::zeroed() };
    how.flags = (flags | libc::O_CLOEXEC) as u64;
    how.resolve = libc::RESOLVE_NO_XDEV | libc::RESOLVE_NO_SYMLINKS | libc::RESOLVE_NO_MAGICLINKS;
    let fd = unsafe {
        libc::syscall(libc::SYS_openat2, parent.as_raw_fd(), path.as_ptr(),
            &how as *const libc::open_how, std::mem::size_of::<libc::open_how>())
    };
    if fd < 0 { return Err(io::Error::last_os_error()); }
    Ok(unsafe { File::from_raw_fd(fd as i32) })
}

/// Opens an entry of `parent` itself. `EXDEV` means that another filesystem is mounted there.
fn entry_at(parent: &File, child: &CStr, flags: i32) -> io::Result<File> {
    match openat2(parent, child, flags | libc::O_NOFOLLOW) {
        // Kernels before 5.6 do not have this call, and some container runtimes refuse it.
        Err(error) if matches!(error.raw_os_error(), Some(libc::ENOSYS) | Some(libc::EPERM)) => {
            let fd = unsafe {
                libc::openat(parent.as_raw_fd(), child.as_ptr(),
                    flags | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            };
            if fd < 0 { return Err(io::Error::last_os_error()); }
            Ok(unsafe { File::from_raw_fd(fd) })
        }
        opened => opened,
    }
}

/// What has this name in `parent` itself, whatever it is, or `None`.
fn object_at(parent: &File, child: &CStr) -> io::Result<Option<File>> {
    match entry_at(parent, child, libc::O_PATH) {
        Err(error) if matches!(error.raw_os_error(), Some(libc::ENOENT) | Some(libc::EXDEV)) => Ok(None),
        opened => opened.map(Some),
    }
}

fn directory_at(parent: &File, child: &CStr) -> io::Result<File> {
    entry_at(parent, child, libc::O_RDONLY | libc::O_DIRECTORY)
}

fn mkdir_at(parent: &File, child: &CStr) -> io::Result<()> {
    if unsafe { libc::mkdirat(parent.as_raw_fd(), child.as_ptr(), 0o700) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn unlink_at(parent: &File, child: &CStr, flags: i32) -> io::Result<()> {
    if unsafe { libc::unlinkat(parent.as_raw_fd(), child.as_ptr(), flags) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn unlink_if_present(parent: &File, child: &CStr) -> io::Result<()> {
    match unlink_at(parent, child, 0) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

fn rename_at(from: &File, old: &CStr, to: &File, new: &CStr) -> io::Result<()> {
    if unsafe { libc::renameat(from.as_raw_fd(), old.as_ptr(), to.as_raw_fd(), new.as_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn symlink_at(target: &CStr, parent: &File, link: &str) -> io::Result<()> {
    let link = name(link)?;
    if unsafe { libc::symlinkat(target.as_ptr(), parent.as_raw_fd(), link.as_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn read_link_at(parent: &File, link: &str) -> io::Result<Option<CString>> {
    let link = name(link)?;
    let mut target = vec![0u8; libc::PATH_MAX as usize];
    let length = unsafe {
        libc::readlinkat(parent.as_raw_fd(), link.as_ptr(), target.as_mut_ptr().cast(), target.len())
    };
    if length < 0 {
        let error = io::Error::last_os_error();
        return if error.kind() == io::ErrorKind::NotFound { Ok(None) } else { Err(error) };
    }
    target.truncate(length as usize);
    cstring_from_os_str(&OsString::from_vec(target), "receive record").map(Some)
}

fn entries(directory: &File) -> io::Result<Vec<CString>> {
    // A dup shares its directory offset. Reopen the retained object so retries
    // cannot mistake an exhausted enumeration for an empty directory.
    let scan = directory_at(directory, &name(".")?)?;
    unix_directory_entry_names(&scan, &mut EmptyDirectoryRemovalState::default())
}

fn is_same(left: &File, right: &File) -> io::Result<bool> {
    Ok(unix_same_object(&unix_fstat(left)?, &unix_fstat(right)?))
}

/// Whether `child` still names the retained object.
fn names(parent: &File, child: &CStr, object: &File) -> io::Result<bool> {
    match object_at(parent, child)? {
        Some(named) => is_same(&named, object),
        None => Ok(false),
    }
}

fn is_private(directory: &File) -> io::Result<bool> {
    let metadata = directory.metadata()?;
    // A set-group-ID parent passes that bit on to new directories. There it only selects the
    // group of new entries and grants no access.
    Ok(metadata.is_dir() && metadata.uid() == unsafe { libc::geteuid() }
        && metadata.mode() & 0o5777 == 0o700)
}

fn require_private(directory: &File) -> io::Result<()> {
    if is_private(directory)? { return Ok(()); }
    Err(refused("receive namespace must be an effective-owner private directory"))
}

/// Whether only root and this user can create, exchange or remove this user's entries here.
fn is_protected(directory: &File) -> io::Result<bool> {
    let metadata = directory.metadata()?;
    // The group class includes the POSIX ACL mask. In a sticky directory only the owner of an
    // entry, the owner of the directory and root can move or remove the entry.
    Ok([0, unsafe { libc::geteuid() }].contains(&metadata.uid())
        && (metadata.mode() & 0o022 == 0 || metadata.mode() & 0o1000 != 0))
}

/// Whether an error says that a directory cannot hold staging, and not that the system failed.
fn is_unusable(error: &io::Error) -> bool {
    matches!(error.raw_os_error(), Some(libc::ENOENT) | Some(libc::EACCES) | Some(libc::EPERM)
        | Some(libc::EROFS) | Some(libc::ENOTDIR) | Some(libc::ELOOP) | Some(libc::EXDEV))
}

/// Whether this filesystem really unlinks a file that is still open. NFS and some user-space
/// filesystems give it another name in the same directory until it is closed.
pub(super) fn unlinks_open_files(directory: &File) -> io::Result<bool> {
    let probe = random_name(PROBE_ROLE)?;
    let file = open_regular_child_no_follow(directory, &probe, RegularFileAccess::Write,
        ReceiveFileCreation::CreateNew)?;
    unlink_at(directory, &probe, 0)?;
    Ok(file.metadata()?.nlink() == 0)
}

/// The mount and device that both ends of a rename must share.
fn filesystem(directory: &File) -> io::Result<(u64, u64)> {
    let mut information = String::new();
    File::open(format!("/proc/thread-self/fdinfo/{}", directory.as_raw_fd()))?
        .read_to_string(&mut information)?;
    let mount = information.lines().find_map(|line| line.strip_prefix("mnt_id:"))
        .and_then(|value| value.trim().parse().ok())
        .ok_or_else(|| io_invalid_input("receive directory has no mount identity"))?;
    Ok((mount, directory.metadata()?.dev()))
}

fn open_if_usable(directory: &Path) -> io::Result<Option<File>> {
    match open_parent_dir_no_follow(directory, false) {
        Ok(directory) => Ok(Some(directory)),
        Err(error) if is_unusable(&error) || error.kind() == io::ErrorKind::InvalidInput => Ok(None),
        Err(error) => Err(error),
    }
}

fn home() -> io::Result<Option<File>> {
    // NSS names the home of the identity that will own the staged files. Neither the environment
    // nor a peer chooses it. Whether it is protected is decided on the opened directory.
    match crate::platform::linux::get_effective_home_dir_trusted() {
        Some(home) => open_if_usable(&home),
        None => Ok(None),
    }
}

/// Offers the possible anchors for `destination`, best first, until `visit` accepts one. The flag
/// tells it whether files can be renamed from that anchor into the destination.
fn visit_anchors<T>(destination: &File,
    mut visit: impl FnMut(File, bool) -> io::Result<Option<T>>) -> io::Result<Option<T>> {
    let expected = filesystem(destination)?;
    let current = name(".")?;
    let mut offer = |anchor: File, local: bool| -> io::Result<Option<T>> {
        if is_protected(&anchor)? { visit(anchor, local) } else { Ok(None) }
    };
    if let Some(found) = offer(directory_at(destination, &current)?, true)? {
        return Ok(Some(found));
    }
    let mut home = home()?;
    let home_is_local = match &home {
        Some(home) => filesystem(home)? == expected,
        None => false,
    };
    if home_is_local {
        if let Some(home) = home.take() {
            if let Some(found) = offer(home, true)? { return Ok(Some(found)); }
        }
    }
    // Every candidate is judged on its own, so moving a directory during this walk can change
    // which anchor is found but not what an anchor guarantees.
    let above = name("..")?;
    let mut below = open_directory(destination, &current, libc::O_PATH)?;
    for _ in 0..libc::PATH_MAX {
        let directory = match open_directory(&below, &above, libc::O_PATH) {
            Ok(directory) => directory,
            Err(error) if is_unusable(&error) => break,
            Err(error) => return Err(error),
        };
        if filesystem(&directory)? != expected || is_same(&directory, &below)? { break; }
        match directory_at(&directory, &current) {
            Ok(anchor) => {
                if let Some(found) = offer(anchor, true)? { return Ok(Some(found)); }
            }
            Err(error) if is_unusable(&error) => {}
            Err(error) => return Err(error),
        }
        below = directory;
    }
    if let Some(home) = home {
        // The payload cannot be renamed from here and is named in the destination instead.
        if let Some(found) = offer(home, false)? { return Ok(Some(found)); }
    }
    // For users whose home cannot hold staging, for example because it is on NFS. Unlike /tmp, the
    // system keeps this directory across restarts.
    match open_if_usable(Path::new("/var/tmp"))? {
        Some(temporary) => {
            let local = filesystem(&temporary)? == expected;
            offer(temporary, local)
        }
        None => Ok(None),
    }
}

#[derive(Debug)]
struct Container {
    name: CString,
    directory: File,
}

impl Container {
    /// Whether receivers of this user made this directory. Without a mark it counts only if there is
    /// nothing to lose: the mark follows the probes.
    fn is_own(&self) -> io::Result<bool> {
        Ok(entries(&self.directory)?.iter().all(|entry| is_probe(entry)) || self.is_marked()?)
    }

    /// Whether the mark in here was written for this name; other programs, too, call files `identity`.
    /// Another user cannot move a real container here from another directory, because Linux demands
    /// write permission on a directory that gets a new parent.
    fn is_marked(&self) -> io::Result<bool> {
        let mark = match open_regular_child_no_follow(&self.directory, &name(CONTAINER_MARK)?,
            RegularFileAccess::Read, ReceiveFileCreation::Existing) {
            Ok(mark) => mark,
            Err(error) if matches!(error.kind(), io::ErrorKind::NotFound
                | io::ErrorKind::InvalidInput | io::ErrorKind::PermissionDenied) => return Ok(false),
            Err(error) => return Err(error),
        };
        if let Err(error) = ReceiveOwnedArtifact::Digest.validate(&mark) {
            return if error.kind() == io::ErrorKind::PermissionDenied { Ok(false) } else { Err(error) };
        }
        let mut content = Vec::new();
        mark.take(self.name.to_bytes().len() as u64 + 1).read_to_end(&mut content)?;
        Ok(content == self.name.to_bytes())
    }

    /// `systemd-tmpfiles` removes what was not used for a while from /var/tmp, file by file. The mark
    /// must not go before what it vouches for.
    fn refresh(&self) -> io::Result<()> {
        let mark = open_regular_child_no_follow(&self.directory, &name(CONTAINER_MARK)?,
            RegularFileAccess::Read, ReceiveFileCreation::Existing)?;
        if unsafe { libc::futimens(mark.as_raw_fd(), std::ptr::null()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

/// Opens and locks one of this user's containers. `None` means that the name is free or belongs to
/// something else.
fn open_container(anchor: &File, name: CString) -> io::Result<Option<Container>> {
    let directory = match directory_at(anchor, &name) {
        Ok(directory) => directory,
        Err(error) if is_unusable(&error) => return Ok(None),
        Err(error) => return Err(error),
    };
    if !is_private(&directory)? || directory.metadata()?.dev() != anchor.metadata()?.dev() {
        return Ok(None);
    }
    // Another program may hold the lock of a directory that is not a container.
    let container = Container { name, directory };
    if !container.is_own()? { return Ok(None); }
    lock(&container.directory, libc::LOCK_EX)?;
    // The last owner removes a container under its lock while others may wait for it.
    let current = names(anchor, &container.name, &container.directory)? && container.is_own()?;
    Ok(if current { Some(container) } else { None })
}

fn visit_containers<T>(anchor: &File,
    mut visit: impl FnMut(Container) -> io::Result<Option<T>>) -> io::Result<Option<T>> {
    for index in 0..CONTAINER_NAMES {
        if let Some(container) = open_container(anchor, container_name(index)?)? {
            if let Some(found) = visit(container)? { return Ok(Some(found)); }
        }
    }
    Ok(None)
}

/// Makes a new or interrupted container usable. Returns whether this filesystem can hold one.
fn prepare_container(container: &Container) -> io::Result<bool> {
    let mark = name(CONTAINER_MARK)?;
    let present = entries(&container.directory)?;
    if present.contains(&mark) { return container.refresh().map(|()| true); }
    for probe in &present { unlink_at(&container.directory, probe, 0)?; }
    // An open lease that keeps another name would stay behind in a directory that has to go.
    if !unlinks_open_files(&container.directory)? { return Ok(false); }
    // The mark is complete whenever it exists.
    let unfinished = random_name(PROBE_ROLE)?;
    let mut file = open_regular_child_no_follow(&container.directory, &unfinished,
        RegularFileAccess::Write, ReceiveFileCreation::CreateNew)?;
    file.write_all(container.name.to_bytes())?;
    sync_recv_regular_file(&file)?;
    rename_at(&container.directory, &unfinished, &container.directory, &mark)?;
    // An artifacts directory must not become durable before the mark.
    sync_recv_directory(&container.directory)?;
    Ok(true)
}

/// An existing container of this user in `anchor`, or a new one. `None` means that this directory
/// cannot hold one.
fn create_container(anchor: &File) -> io::Result<Option<Container>> {
    // See `unlinks_open_files`. A container here would be left behind by the attempt itself,
    // because NFS removes the other name only some time after the file was closed.
    if filesystem_status(anchor)?.f_type as u32 == NFS_MAGIC { return Ok(None); }
    for _ in 0..16 {
        let mut found = visit_containers(anchor, |container| Ok(Some(container)))?;
        for index in 0..CONTAINER_NAMES {
            if found.is_some() { break; }
            let name = container_name(index)?;
            match mkdir_at(anchor, &name) {
                Ok(()) => match directory_at(anchor, &name) {
                    Ok(directory) if !is_private(&directory)? => {
                        // This filesystem does not keep modes or owners.
                        unlink_at(anchor, &name, libc::AT_REMOVEDIR)?;
                        sync_recv_directory(anchor)?;
                        return Ok(None);
                    }
                    Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                    _ => {}
                },
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) if is_unusable(&error) => return Ok(None),
                Err(error) => return Err(error),
            }
            // A competing receiver of this user may have made the directory, or already used and
            // removed ours. Only a name that something else occupies leads to the next one, so that
            // competitors meet in one container.
            found = open_container(anchor, name.clone())?;
            if found.is_none() && matches!(entry_at(anchor, &name, libc::O_PATH),
                Err(error) if error.kind() == io::ErrorKind::NotFound) {
                break;
            }
            if found.is_none() && index + 1 == CONTAINER_NAMES { return Ok(None); }
        }
        let Some(container) = found else { continue };
        let prepared = prepare_container(&container);
        if let Ok(true) = prepared { return Ok(Some(container)); }
        let cleanup = retire_container(anchor, &container);
        return match prepared {
            Ok(_) => cleanup.map(|()| None),
            Err(error) => Err(after_cleanup(error, cleanup, "receive container")),
        };
    }
    Err(io::Error::new(io::ErrorKind::WouldBlock, "receive staging directory keeps changing"))
}

fn private_child(parent: &File, child: &CStr) -> io::Result<File> {
    match mkdir_at(parent, child) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    let directory = directory_at(parent, child)?;
    require_private(&directory)?;
    sync_recv_directory(&directory)?;
    sync_recv_directory(parent)?;
    Ok(directory)
}

fn filesystem_status(directory: &File) -> io::Result<libc::statfs> {
    let mut status: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstatfs(directory.as_raw_fd(), &mut status) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(status)
}

/// The artifacts directories of one destination within one anchor's containers.
#[derive(Debug)]
struct Family {
    // Empty if the anchor is the destination: its artifacts directories need no qualification.
    prefix: String,
    // The prefix that the same destination gets if it is reached the other way: on the anchor's own
    // mount instead of another, such as a bind mount, or the reverse.
    alias: String,
    // No other directory can get this prefix. Then a payload that is not in the destination is gone.
    distinct: bool,
}

impl Family {
    /// The prefix selects saved state and grants nothing: resumed content is proved against the
    /// sender's file, and it is only ever published into the retained destination.
    fn new(anchor: &File, destination: &File, local: bool) -> io::Result<Self> {
        if is_same(anchor, destination)? {
            return Ok(Self { prefix: String::new(), alias: String::new(), distinct: true });
        }
        let filesystem = filesystem_status(destination)?;
        let kind = filesystem.f_type as u32;
        let metadata = destination.metadata()?;
        // FUSE makes up its handles anew for every mount. Some of its filesystems keep inode numbers.
        let handle = if kind == FUSE_MAGIC { None } else { durable_handle(destination)? };
        let mut digest = Sha256::new();
        digest.update(b"rustdesk.receive.directory.v1\0");
        digest.update(kind.to_le_bytes());
        match &handle {
            Some(handle) => digest.update(handle.to_bytes()),
            None => digest.update(metadata.ino().to_le_bytes()),
        }
        let same_mount = format!("{:x}-", digest.clone().finalize());

        let fsid: [u32; 2] = unsafe { std::mem::transmute(filesystem.f_fsid) };
        // XFS and others report their device number as the kernel encodes it. After a restart
        // another filesystem can have that number, and the same handles.
        let device = metadata.dev();
        let (major, minor) = (u64::from(libc::major(device)), u64::from(libc::minor(device)));
        let number = minor & 0xff | major << 8 | (minor & !0xff) << 12;
        let lasting = fsid != [0, 0] && fsid != [number as u32, (number >> 32) as u32];
        for part in fsid { digest.update(part.to_le_bytes()); }
        // FUSE and NFS report nothing. The handles of NFS contain the server's, which usually
        // differ between its exports. Its device number would only last until the next mount.
        if fsid == [0, 0] && (kind != NFS_MAGIC || handle.is_none()) {
            digest.update(device.to_le_bytes());
        }
        let other_mount = format!("{:x}-", digest.finalize());
        Ok(if local {
            Self { prefix: same_mount, alias: other_mount, distinct: handle.is_some() }
        } else {
            Self { prefix: other_mount, alias: same_mount, distinct: handle.is_some() && lasting }
        })
    }

    fn child(&self, final_name: &CStr) -> io::Result<CString> {
        let mut digest = Sha256::new();
        digest.update(b"rustdesk.receive.file.v1\0");
        digest.update(final_name.to_bytes());
        name(&format!("{}{:x}", self.prefix, digest.finalize()))
    }

    fn contains(&self, child: &CStr) -> bool { has_prefix(child, &self.prefix) }

    /// Whether a transfer into this destination can find `child`, reached either way.
    fn covers(&self, child: &CStr) -> bool { self.contains(child) || has_prefix(child, &self.alias) }
}

fn has_prefix(child: &CStr, prefix: &str) -> bool {
    // A digest has 64 letters.
    child.to_bytes().len() == prefix.len() + 64 && child.to_bytes().starts_with(prefix.as_bytes())
}

/// Whether an entry of a container has the name of an artifacts directory.
fn is_artifacts_name(entry: &CStr) -> bool {
    let digests: Vec<_> = entry.to_bytes().split(|byte| *byte == b'-').collect();
    digests.len() <= 2 && digests.iter().all(|digest| digest.len() == 64
        && digest.iter().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')))
}

/// An identity of an object that is stable across processes and restarts and never reused, where the
/// filesystem has one. An inode number alone can return with another file.
fn durable_handle(object: &File) -> io::Result<Option<CString>> {
    #[repr(C)]
    struct FileHandle { bytes: u32, kind: i32, handle: [u8; 128] }
    let mut handle = FileHandle { bytes: 128, kind: 0, handle: [0; 128] };
    let mut mount: libc::c_int = 0;
    let itself = name("")?;
    if unsafe {
        libc::syscall(libc::SYS_name_to_handle_at, object.as_raw_fd(), itself.as_ptr(),
            &mut handle as *mut FileHandle, &mut mount as *mut libc::c_int, libc::AT_EMPTY_PATH)
    } != 0 {
        let error = io::Error::last_os_error();
        return match error.raw_os_error() {
            Some(libc::EOPNOTSUPP) | Some(libc::EOVERFLOW) | Some(libc::ENOSYS)
                | Some(libc::EPERM) => Ok(None),
            _ => Err(error),
        };
    }
    let used = handle.handle.get(..handle.bytes as usize)
        .ok_or_else(|| io_invalid_input("receive file handle has an invalid length"))?;
    let mut text = format!("{:x}:", handle.kind);
    for byte in used { text.push_str(&format!("{byte:02x}")); }
    name(&text).map(Some)
}

/// What stands in a destination at the name of a recorded payload.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Recorded {
    /// The payload, proved by its handle.
    Proved,
    /// A private file of this user. More cannot be proved here.
    Likely,
    /// Nothing, or what another user put there.
    Missing,
}

fn recorded_payload(destination: &File, artifacts: &File, staged: &CStr) -> io::Result<Recorded> {
    let Some(named) = object_at(destination, staged)? else { return Ok(Recorded::Missing) };
    let recorded = read_link_at(artifacts, PAYLOAD_HANDLE)?;
    let found = durable_handle(&named)?;
    // Whatever happened to its owner, mode or links since: this is the payload.
    if recorded.is_some() && recorded == found { return Ok(Recorded::Proved); }
    let differs = recorded.is_some() && found.is_some()
        && filesystem_status(destination)?.f_type as u32 != FUSE_MAGIC;
    let metadata = named.metadata()?;
    let private = metadata.is_file() && metadata.mode() & 0o7077 == 0
        && metadata.uid() == unsafe { libc::geteuid() } && metadata.nlink() == 1;
    Ok(if private && !differs { Recorded::Likely } else { Recorded::Missing })
}

/// Removes a payload that is named in the destination, and its record. Returns false and keeps the
/// record if the payload may still be in another directory, which only looks like `destination`.
/// Whoever could exchange the name between check and removal could also remove what is there.
fn forget_payload(destination: &File, artifacts: &File, distinct: bool) -> io::Result<bool> {
    let Some(staged) = read_link_at(artifacts, PAYLOAD_NAME)? else { return Ok(true) };
    if recorded_payload(destination, artifacts, &staged)? != Recorded::Missing {
        unlink_if_present(destination, &staged)?;
        sync_recv_directory(destination)?;
    } else if !distinct {
        return Ok(false);
    }
    // The name goes last: without it nothing would lead to a payload that is still there.
    for link in [PAYLOAD_HANDLE, PAYLOAD_NAME] { unlink_if_present(artifacts, &name(link)?)?; }
    sync_recv_directory(artifacts)?;
    Ok(true)
}

fn relative_path(from: &Path, to: &Path) -> PathBuf {
    let shared = from.components().zip(to.components()).take_while(|(a, b)| a == b).count();
    from.components().skip(shared).map(|_| Component::ParentDir)
        .chain(to.components().skip(shared)).collect()
}

fn path_of(object: &File) -> io::Result<PathBuf> {
    std::fs::read_link(format!("/proc/thread-self/fd/{}", object.as_raw_fd()))
}

/// Records where a payload staged outside its destination belongs. The path starts at the anchor
/// and stays on its mount.
fn record_destination(anchor: &File, destination: &File, artifacts: &File) -> io::Result<()> {
    let relative = relative_path(&path_of(anchor)?, &path_of(destination)?);
    let relative = cstring_from_os_str(relative.as_os_str(), "receive destination")?;
    // The destination may have been renamed since the payload was staged.
    match read_link_at(artifacts, DESTINATION_PATH)? {
        Some(recorded) if recorded == relative => return Ok(()),
        Some(_) => unlink_at(artifacts, &name(DESTINATION_PATH)?, 0)?,
        None => {}
    }
    symlink_at(&relative, artifacts, DESTINATION_PATH)
}

/// Whether the destination of a payload that is staged outside it is known to be gone. If that
/// cannot be told, the payload stays.
fn is_orphaned(anchor: &File, artifacts: &File, child: &CStr) -> io::Result<bool> {
    let Some(path) = read_link_at(artifacts, DESTINATION_PATH)? else { return Ok(false) };
    // The path leads through directories of other users.
    let destination = match openat2(anchor, &path, libc::O_PATH | libc::O_DIRECTORY) {
        Ok(destination) => destination,
        Err(error) => return Ok(matches!(error.raw_os_error(),
            Some(libc::ENOENT) | Some(libc::ENOTDIR) | Some(libc::ELOOP))),
    };
    // On FUSE it can be the same directory under a new inode number. That only costs the resume.
    Ok(!Family::new(anchor, &destination, true)?.contains(child))
}

fn retire_private_temporary(parent: &File, temporary: &CStr) -> io::Result<()> {
    let file = match open_regular_child_no_follow(parent, temporary,
        RegularFileAccess::Read, ReceiveFileCreation::Existing) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    ReceiveOwnedArtifact::Payload.validate(&file)?;
    remove_recv_child_at(parent, temporary, &file)?;
    sync_recv_directory(parent)
}

/// Removes a private directory unless something else than `bookkeeping` is left in it.
fn remove_spent(parent: &File, child: &CStr, directory: &File, bookkeeping: &[&str]) -> io::Result<()> {
    let left = entries(directory)?;
    if !left.iter().all(|entry| is_spent(entry, bookkeeping)) { return Ok(()); }
    for entry in &left { unlink_at(directory, entry, 0)?; }
    unlink_at(parent, child, libc::AT_REMOVEDIR)
}

/// Removes an artifacts directory once it holds nothing but records that lead nowhere. For
/// `distinct` see `forget_payload`.
fn retire_artifacts(container: &File, child: &CStr, artifacts: &File, destination: &File,
    distinct: bool) -> io::Result<()> {
    // Removal may have succeeded before its parent barrier failed. Retry
    // that retained parent without touching a successor at the old name.
    if artifacts.metadata()?.nlink() == 0 {
        return sync_recv_directory(container);
    }
    require_private(artifacts)?;
    unix_require_same_object(&unix_fstat(artifacts)?,
        &unix_fstatat_no_follow(container.as_raw_fd(), child)?, "receive file namespace")?;
    // Saved payloads, digests and another owner's lease remain untouched.
    if !entries(artifacts)?.iter().all(|entry| is_spent(entry, &BOOKKEEPING)) { return Ok(()); }
    // Without a digest nothing can resume a payload that is still in the destination.
    if forget_payload(destination, artifacts, distinct)? {
        remove_spent(container, child, artifacts, &BOOKKEEPING)?;
    }
    sync_recv_directory(container)
}

fn open_artifact(artifacts: &File, suffix: &str) -> io::Result<Option<(CString, File)>> {
    let artifact = ReceiveNamespace::artifact_name(suffix)?;
    match open_regular_child_no_follow(artifacts, &artifact, RegularFileAccess::ReadWrite,
        ReceiveFileCreation::Existing) {
        Ok(file) => {
            ReceiveOwnedArtifact::Digest.validate(&file)?;
            Ok(Some((artifact, file)))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Locks the lease, if there is one. The container's lock excludes enrollment, so nobody owns a
/// lease that can be locked. The error of a lease that has an owner is `WouldBlock`.
fn idle_lease(artifacts: &File) -> io::Result<Option<File>> {
    let Some((_, lease)) = open_artifact(artifacts, ".download.lock")? else { return Ok(None) };
    match lock(&lease, libc::LOCK_EX | libc::LOCK_NB) {
        Ok(()) => Ok(Some(lease)),
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => Err(io::Error::new(
            io::ErrorKind::WouldBlock, "a transfer into this directory is still active")),
        Err(error) => Err(error),
    }
}

/// An entry of an artifacts directory that no receiver created, or a payload that took the place of
/// the one that the lease records.
fn foreign_entry(artifacts: &File, lease: Option<&File>) -> io::Result<Option<CString>> {
    let recorded = match lease {
        Some(lease) => recorded_inode(lease)?,
        None => None,
    };
    let payload = ReceiveNamespace::artifact_name(".download")?;
    let files = ARTIFACTS.iter().map(|suffix| ReceiveNamespace::artifact_name(suffix))
        .collect::<io::Result<Vec<_>>>()?;
    for entry in entries(artifacts)? {
        let Some(found) = object_at(artifacts, &entry)? else { return Ok(Some(entry)) };
        let metadata = found.metadata()?;
        let known = if is_probe(&entry) || files.contains(&entry) {
            metadata.is_file() && (entry != payload || recorded.map_or(true, |inode| inode == metadata.ino()))
        } else {
            metadata.file_type().is_symlink() && is_spent(&entry, &BOOKKEEPING)
        };
        if !known || metadata.uid() != unsafe { libc::geteuid() } { return Ok(Some(entry)); }
    }
    Ok(None)
}

/// Retires what a dead receiver left for another file. A saved transfer stays unless its destination
/// is gone or `discard` asks for its removal.
fn retire_idle(anchor: &File, container: &File, child: &CStr, destination: &File, family: &Family,
    discard: bool) -> io::Result<()> {
    // Something else is in there. It is not for this code to judge.
    if !is_artifacts_name(child) { return Ok(()); }
    let artifacts = directory_at(container, child)?;
    require_private(&artifacts)?;
    // It stays locked until this is done.
    let lease = match idle_lease(&artifacts) {
        Err(error) if error.kind() == io::ErrorKind::WouldBlock && !discard => return Ok(()),
        lease => lease?,
    };
    if foreign_entry(&artifacts, lease.as_ref())?.is_some() { return Ok(()); }
    let payload = open_artifact(&artifacts, ".download")?;
    let digest = open_artifact(&artifacts, ".digest")?;
    let stays = if let Some(staged) = read_link_at(&artifacts, PAYLOAD_NAME)? {
        match recorded_payload(destination, &artifacts, &staged)? {
            // Its name is random, so this is its directory. If the prefix has changed since, no
            // transfer can find the record any more.
            Recorded::Proved => family.covers(child) && digest.is_some() && !discard,
            Recorded::Likely => false,
            Recorded::Missing => !(family.contains(child) && family.distinct),
        }
    } else {
        !discard && match (&payload, &digest) {
            (Some(_), Some(_)) => !is_orphaned(anchor, &artifacts, child)?,
            // Without a digest it can never be resumed. Remove the payload that its receiver
            // recorded, but not one that took its place.
            (Some((_, payload)), None) => match &lease {
                Some(lease) => recorded_inode(lease)? != Some(payload.metadata()?.ino()),
                None => true,
            },
            (None, digest) => digest.is_some(),
        }
    };
    if stays { return Ok(()); }
    for suffix in ARTIFACTS {
        if let Some((artifact, file)) = open_artifact(&artifacts, suffix)? {
            remove_recv_child_at(&artifacts, &artifact, &file)?;
        }
    }
    sync_recv_directory(&artifacts)?;
    retire_artifacts(container, child, &artifacts, destination, family.distinct)
}

fn recorded_inode(lease: &File) -> io::Result<Option<u64>> {
    let mut record = [0u8; 32];
    let length = lease.read_at(&mut record, 0)?;
    Ok(std::str::from_utf8(&record[..length]).ok().and_then(|text| text.parse().ok()))
}

/// Removes the container once it holds nothing that is live or resumable. The caller holds its lock.
fn retire_container(anchor: &File, container: &Container) -> io::Result<()> {
    // As for the artifacts: after a failed barrier the name may belong to a successor.
    if !names(anchor, &container.name, &container.directory)? { return sync_recv_directory(anchor); }
    if !entries(&container.directory)?.iter().all(|entry| is_spent(entry, &[CONTAINER_MARK])) {
        return Ok(());
    }
    if !is_protected(anchor)? {
        return Err(refused("receive staging remains because other users can now change its parent"));
    }
    remove_spent(anchor, &container.name, &container.directory, &[CONTAINER_MARK])?;
    sync_recv_directory(anchor)
}

/// The refusal to remove something with a directory that was not put there by a transfer.
fn unassignable(directory: &File, entry: &CStr) -> io::Error {
    let path = path_of(directory).unwrap_or_default().join(OsStr::from_bytes(entry.to_bytes()));
    io::Error::new(io::ErrorKind::PermissionDenied, format!(
        "{} cannot be assigned to an unfinished transfer of this user", path.display()))
}

/// Opens an artifacts directory that goes with the directory of its container, and locks its lease.
/// Fails if a transfer owns it or if anything is in there that no receiver created.
fn take_artifacts(container: &File, child: &CStr) -> io::Result<(File, Option<File>)> {
    let artifacts = match directory_at(container, child) {
        Ok(artifacts) if is_artifacts_name(child) && is_private(&artifacts)? => artifacts,
        Err(error) if !is_unusable(&error) => return Err(error),
        _ => return Err(unassignable(container, child)),
    };
    let lease = idle_lease(&artifacts)?;
    match foreign_entry(&artifacts, lease.as_ref())? {
        Some(entry) => Err(unassignable(&artifacts, &entry)),
        None => Ok((artifacts, lease)),
    }
}

/// Discards everything that is staged for files in `directory`, which is about to be removed.
/// Listings leave staging out, so its removal belongs to that request. Nothing is removed while a
/// transfer into the directory is active, or if anything else would go with it.
pub(super) fn discard(directory: &File) -> io::Result<()> {
    for remove in [false, true] {
        visit_anchors(directory, |anchor, local| -> io::Result<Option<()>> {
            let family = Family::new(&anchor, directory, local)?;
            // A container in the directory itself goes with it, for whatever destination.
            let inside = is_same(&anchor, directory)?;
            visit_containers(&anchor, |container| {
                for child in entries(&container.directory)? {
                    if is_spent(&child, &[CONTAINER_MARK]) { continue; }
                    if inside {
                        let (artifacts, _lease) = take_artifacts(&container.directory, &child)?;
                        if remove {
                            for entry in entries(&artifacts)? { unlink_at(&artifacts, &entry, 0)?; }
                            unlink_at(&container.directory, &child, libc::AT_REMOVEDIR)?;
                        }
                    } else if family.covers(&child) {
                        if remove {
                            retire_idle(&anchor, &container.directory, &child, directory, &family, true)?;
                        } else {
                            idle_lease(&directory_at(&container.directory, &child)?)?;
                        }
                    }
                }
                if remove { retire_container(&anchor, &container)?; }
                Ok(None)
            })
        })?;
    }
    for entry in entries(directory)? {
        // The container of another user, a payload without a record, or something unrelated.
        let own_probe = is_probe(&entry) && match object_at(directory, &entry)? {
            Some(probe) => probe.metadata()?.uid() == unsafe { libc::geteuid() },
            None => false,
        };
        if !own_probe { return Err(unassignable(directory, &entry)); }
        unlink_if_present(directory, &entry)?;
    }
    Ok(())
}

#[derive(Debug)]
pub(super) enum ReceiveInspection {
    Destination(Option<File>),
    Namespace(ReceiveNamespace),
}

#[derive(Debug)]
pub(super) struct ReceiveNamespace {
    pub(super) destination: File,
    pub(super) artifacts: File,
    anchor: File,
    container: Container,
    family: Family,
    child: CString,
    // Files can be renamed from the artifacts directory into the destination.
    local: bool,
    // This process has had the recorded payload in the destination, so it is nowhere else.
    located: AtomicBool,
}

impl ReceiveNamespace {
    /// Returns with the container locked, so that the caller can take the per-file lease before
    /// `complete_enrollment` admits anyone else.
    pub(super) fn acquire(destination: File, final_name: &CStr) -> io::Result<Self> {
        // Staging may lie elsewhere, so an unwritable destination has to be refused here.
        let current = name(".")?;
        if unsafe {
            libc::faccessat(destination.as_raw_fd(), current.as_ptr(), libc::W_OK | libc::X_OK,
                libc::AT_EACCESS)
        } != 0 {
            return Err(io::Error::last_os_error());
        }
        if let Some(existing) = Self::find(&destination, final_name)? {
            existing.container.refresh()?;
            existing.record_destination()?;
            return Ok(existing);
        }
        Self::create(&destination, final_name)?.ok_or_else(|| refused(
            "files cannot be received here, because no directory can hold their private staging: it \
             needs a local filesystem and must not be writable for other users, which neither your \
             home directory nor /var/tmp fulfils; if other users can write to your home directory, \
             remove that permission, for example with: chmod go-w ~"))
    }

    pub(super) fn inspect(destination: File, final_name: &CStr) -> io::Result<ReceiveInspection> {
        if let Some(existing) = Self::find(&destination, final_name)? {
            return Ok(ReceiveInspection::Namespace(existing));
        }
        // Nothing is staged for this file. Publication exchanges the name atomically, so the
        // opened object is one complete file whether or not a transfer starts meanwhile.
        match open_regular_child_no_follow(&destination, final_name,
            RegularFileAccess::Read, ReceiveFileCreation::Existing) {
            Ok(file) => Ok(ReceiveInspection::Destination(Some(file))),
            Err(error) if error.kind() == io::ErrorKind::NotFound =>
                Ok(ReceiveInspection::Destination(None)),
            Err(error) => Err(error),
        }
    }

    /// Looks in every anchor, because permissions may have changed since the file was staged.
    fn find(destination: &File, final_name: &CStr) -> io::Result<Option<Self>> {
        visit_anchors(destination, |anchor, local| {
            let family = Family::new(&anchor, destination, local)?;
            let child = family.child(final_name)?;
            let found = visit_containers(&anchor, |container| {
                match directory_at(&container.directory, &child) {
                    Ok(artifacts) => {
                        require_private(&artifacts)?;
                        Ok(Some((container, artifacts)))
                    }
                    Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
                    Err(error) => Err(error),
                }
            })?;
            let Some((container, artifacts)) = found else { return Ok(None) };
            Ok(Some(Self { destination: destination.try_clone()?, artifacts, anchor, container,
                family, child, local, located: AtomicBool::new(false) }))
        })
    }

    fn create(destination: &File, final_name: &CStr) -> io::Result<Option<Self>> {
        visit_anchors(destination, |anchor, local| {
            let Some(container) = create_container(&anchor)? else { return Ok(None) };
            let family = Family::new(&anchor, destination, local)?;
            let child = family.child(final_name)?;
            let enrolled = (|| -> io::Result<_> {
                sync_recv_directory(&anchor)?;
                Ok((private_child(&container.directory, &child)?, destination.try_clone()?))
            })();
            let error = match enrolled {
                Ok((artifacts, destination)) => {
                    let created = Self { destination, artifacts, anchor, container, family, child,
                        local, located: AtomicBool::new(false) };
                    return match created.record_destination() {
                        Ok(()) => Ok(Some(created)),
                        Err(error) => Err(after_cleanup(error, created.retire(|| Ok(())),
                            "receive file namespace")),
                    };
                }
                Err(error) => error,
            };
            // Creation may have succeeded before a later step failed.
            let cleanup = (|| -> io::Result<()> {
                match directory_at(&container.directory, &child) {
                    Ok(artifacts) => retire_artifacts(&container.directory, &child, &artifacts,
                        destination, family.distinct)?,
                    Err(error) if error.kind() == io::ErrorKind::NotFound =>
                        sync_recv_directory(&container.directory)?,
                    Err(error) => return Err(error),
                }
                retire_container(&anchor, &container)
            })();
            Err(after_cleanup(error, cleanup, "receive file namespace"))
        })
    }

    fn record_destination(&self) -> io::Result<()> {
        if !self.local || is_same(&self.anchor, &self.destination)? { return Ok(()); }
        record_destination(&self.anchor, &self.destination, &self.artifacts)
    }

    pub(super) fn complete_enrollment(&self) -> io::Result<()> {
        lock(&self.container.directory, libc::LOCK_UN)
    }

    pub(super) fn retire_digest_preparation(&self) -> io::Result<()> {
        retire_private_temporary(&self.artifacts, &Self::artifact_name(".digest.tmp")?)
    }

    /// The directory and the name of the payload.
    pub(super) fn payload_at(&self) -> io::Result<(&File, CString)> {
        Ok(match read_link_at(&self.artifacts, PAYLOAD_NAME)? {
            Some(staged) => (&self.destination, staged),
            None => (&self.artifacts, Self::artifact_name(".download")?),
        })
    }

    /// Opens a saved payload that is named in the destination; `None` if it is not named there.
    /// It counts as absent unless it is proved to be the recorded object.
    pub(super) fn open_payload_in_destination(&self) -> io::Result<Option<File>> {
        let Some(staged) = read_link_at(&self.artifacts, PAYLOAD_NAME)? else { return Ok(None) };
        if recorded_payload(&self.destination, &self.artifacts, &staged)? != Recorded::Proved {
            return Err(io::ErrorKind::NotFound.into());
        }
        self.located.store(true, Ordering::Relaxed);
        let payload = open_regular_child_no_follow(&self.destination, &staged,
            RegularFileAccess::ReadWrite, ReceiveFileCreation::Existing)?;
        let opened = durable_handle(&payload)?;
        if opened != read_link_at(&self.artifacts, PAYLOAD_HANDLE)?
            || ReceiveOwnedArtifact::Payload.validate(&payload).is_err() {
            return Err(io::ErrorKind::NotFound.into());
        }
        Ok(Some(payload))
    }

    /// Creates the payload of a transfer that is staged outside its destination. `None` leaves the
    /// creation in the artifacts directory to the caller.
    pub(super) fn create_payload(&self) -> io::Result<Option<File>> {
        if is_same(&self.anchor, &self.destination)? { return Ok(None); }
        if self.local {
            // The destination's own filesystem creates the file, so that it takes the group, ACL,
            // label and quota that belong there. Only then it gets its name in the artifacts.
            let current = name(".")?;
            let fd = unsafe {
                libc::openat(self.destination.as_raw_fd(), current.as_ptr(),
                    libc::O_TMPFILE | libc::O_RDWR | libc::O_CLOEXEC, 0o600 as libc::c_uint)
            };
            if fd < 0 {
                let error = io::Error::last_os_error();
                if error.raw_os_error() != Some(libc::EOPNOTSUPP) { return Err(error); }
                return Ok(None);
            }
            let payload = unsafe { File::from_raw_fd(fd) };
            let source = name(&format!("/proc/thread-self/fd/{}", payload.as_raw_fd()))?;
            let staged = Self::artifact_name(".download")?;
            if unsafe {
                libc::linkat(libc::AT_FDCWD, source.as_ptr(), self.artifacts.as_raw_fd(),
                    staged.as_ptr(), libc::AT_SYMLINK_FOLLOW)
            } == 0 {
                if let Err(error) = ReceiveOwnedArtifact::Payload.validate(&payload) {
                    let cleanup = remove_recv_child_at(&self.artifacts, &staged, &payload);
                    return Err(after_cleanup(error, cleanup, "receive payload"));
                }
                return Ok(Some(payload));
            }
            let error = io::Error::last_os_error();
            // Project quotas and encryption policies can separate directories of one mount.
            if error.raw_os_error() != Some(libc::EXDEV) { return Err(error); }
        }
        // Record first: a payload without a record could never be found again. The retirement of
        // this namespace undoes every step from here on.
        let staged = random_name("part")?;
        symlink_at(&staged, &self.artifacts, PAYLOAD_NAME)?;
        self.located.store(true, Ordering::Relaxed);
        sync_recv_directory(&self.artifacts)?;
        let payload = open_regular_child_no_follow(&self.destination, &staged,
            RegularFileAccess::ReadWrite, ReceiveFileCreation::CreateNew)?;
        if let Err(error) = ReceiveOwnedArtifact::Payload.validate(&payload) {
            let error = io::Error::new(error.kind(), format!(
                "files cannot be received safely here, because this filesystem does not keep an \
                 unfinished file private to the receiving user: {error}"));
            let cleanup = remove_recv_child_at(&self.destination, &staged, &payload);
            return Err(after_cleanup(error, cleanup, "receive payload"));
        }
        if let Some(handle) = durable_handle(&payload)? {
            symlink_at(&handle, &self.artifacts, PAYLOAD_HANDLE)?;
        }
        sync_recv_directory(&self.destination)?;
        Ok(Some(payload))
    }

    /// Whether a recorded payload that is not in the destination is gone.
    fn is_distinct(&self) -> bool {
        self.family.distinct || self.located.load(Ordering::Relaxed)
    }

    /// Makes room for the record of a new payload.
    pub(super) fn forget_payload(&self) -> io::Result<()> {
        if forget_payload(&self.destination, &self.artifacts, self.is_distinct())? { return Ok(()); }
        // The payload may be in a directory that looks like this one. Its record gets an artifacts
        // directory of its own, which the next transfer into the right directory retires.
        let Some(staged) = read_link_at(&self.artifacts, PAYLOAD_NAME)? else { return Ok(()) };
        self.exclusively(|| {
            let aside = private_child(&self.container.directory, &self.family.child(&staged)?)?;
            // The name goes last, as above.
            for link in [PAYLOAD_HANDLE, PAYLOAD_NAME] {
                let link = name(link)?;
                match rename_at(&self.artifacts, &link, &aside, &link) {
                    Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                    _ => {}
                }
            }
            sync_recv_directory(&aside)?;
            sync_recv_directory(&self.artifacts)
        })
    }

    /// Runs `work` while nobody else can enroll or retire in this container.
    fn exclusively(&self, work: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
        lock(&self.container.directory, libc::LOCK_EX)?;
        let result = work();
        let released = lock(&self.container.directory, libc::LOCK_UN);
        match (result, released) {
            (Ok(()), result) | (result, Ok(())) => result,
            (Err(error), Err(release)) => Err(io::Error::new(error.kind(),
                format!("{error}; receive container lock release failed: {release}"))),
        }
    }

    pub(super) fn retire(&self, remove_lease: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
        self.exclusively(|| {
            remove_lease()?;
            retire_artifacts(&self.container.directory, &self.child, &self.artifacts,
                &self.destination, self.is_distinct())?;
            self.retire_abandoned()?;
            retire_container(&self.anchor, &self.container)
        })
    }

    /// Retires what dead receivers left in this container. Another transfer's leftovers cannot fail
    /// this one: they stay where they are.
    fn retire_abandoned(&self) -> io::Result<()> {
        if !names(&self.anchor, &self.container.name, &self.container.directory)? { return Ok(()); }
        let mark = name(CONTAINER_MARK)?;
        for child in entries(&self.container.directory)? {
            if child == mark || child == self.child { continue; }
            if let Err(error) = retire_idle(&self.anchor, &self.container.directory, &child,
                &self.destination, &self.family, false) {
                log::warn!("cannot retire abandoned receive staging {}: {error}", child.to_string_lossy());
            }
        }
        Ok(())
    }

    pub(super) fn artifact_name(suffix: &str) -> io::Result<CString> {
        match suffix {
            ".download" => name("payload.download"),
            ".digest" => name("resume.digest"),
            ".digest.tmp" => name("resume.digest.tmp"),
            ".download.lock" => name("claim.download.lock"),
            _ => Err(io_invalid_input("unknown receive artifact role")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{FileDigest, ReceiveClaimCleanup, ReceiveWriteClaim};
    use std::{
        fs::{OpenOptions, Permissions},
        io::Write,
        os::unix::fs::{symlink, OpenOptionsExt, PermissionsExt},
        path::{Path, PathBuf},
    };

    // Fixtures that cannot stage in their destination share this user's home container.
    static HOME_STAGING: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn fixture(prefix: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("{prefix}-{}", crate::uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        set_mode(&root, 0o700);
        root
    }

    fn set_mode(path: &Path, mode: u32) {
        std::fs::set_permissions(path, Permissions::from_mode(mode)).unwrap();
        assert_eq!(std::fs::metadata(path).unwrap().mode() & 0o7777, mode);
    }

    fn container_in(directory: &Path) -> PathBuf {
        directory.join(container_name(0).unwrap().to_str().unwrap())
    }

    fn path_of(file: &File) -> PathBuf {
        std::fs::read_link(format!("/proc/thread-self/fd/{}", file.as_raw_fd())).unwrap()
    }

    fn private_file(path: &Path, bytes: &[u8]) {
        OpenOptions::new().write(true).create_new(true).mode(0o600).open(path).unwrap()
            .write_all(bytes).unwrap();
    }

    /// Everything at and below `path`.
    fn contents(path: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
        let kind = std::fs::symlink_metadata(path).unwrap().file_type();
        let mut found = std::collections::BTreeMap::new();
        if kind.is_dir() {
            for entry in std::fs::read_dir(path).unwrap() { found.extend(contents(&entry.unwrap().path())); }
        }
        found.insert(path.to_owned(), if kind.is_file() { std::fs::read(path).unwrap() } else { Vec::new() });
        found
    }

    fn receive(path: &Path, bytes: &[u8]) {
        let (mut stream, mut claim) =
            ReceiveWriteClaim::start_new(path.to_owned(), FileDigest::default()).unwrap();
        stream.write_all(bytes).unwrap();
        claim.finish(bytes.len() as u64, 31).unwrap();
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }

    /// Leaves what a killed receiver leaves after three bytes of six.
    fn die_receiving(path: &Path, digest: FileDigest) {
        let (mut stream, mut claim) = ReceiveWriteClaim::start_new(path.to_owned(), digest).unwrap();
        stream.write_all(b"abc").unwrap();
        claim.cleanup_on_drop = ReceiveClaimCleanup::None;
    }

    fn count(directory: &Path) -> usize {
        std::fs::read_dir(directory).unwrap().count()
    }

    #[test]
    fn inspection_without_saved_state_preserves_destination_layout() {
        use super::super::{DigestCheckResult, FileTransferDigest};
        let mut failures = Vec::new();
        for mode in [0o777, 0o555] {
            for present in [false, true] {
                for resume in [false, true] {
                    let root = fixture("receive-inspection-layout");
                    let destination = root.join("incoming");
                    if present { std::fs::write(&destination, b"original").unwrap(); }
                    let snapshot = || std::fs::metadata(&destination).ok().map(|m|
                        (m.dev(), m.ino(), m.uid(), m.gid(), m.mode(), m.nlink(), m.len(), m.mtime(), m.mtime_nsec()));
                    let original = snapshot();
                    set_mode(&root, mode);
                    let result = super::super::inspect_write_destination(resume, &destination,
                        &FileTransferDigest { id: 881, file_num: 0, file_size: 8,
                            last_modified: 31, ..Default::default() });
                    let preserved = snapshot() == original
                        && (!present || std::fs::read(&destination).unwrap() == b"original");
                    let correct = match &result {
                        Ok(DigestCheckResult::NoSuchFile) => !present,
                        Ok(DigestCheckResult::NeedConfirm(digest)) => present
                            && digest.file_size == 8 && digest.transferred_size == 0,
                        Err(_) => false,
                    };
                    let staged = ReceiveNamespace::find(&File::open(&root).unwrap(),
                        &name("incoming").unwrap()).unwrap().is_some();
                    let clean = count(&root) == usize::from(present) && !staged;
                    let parent_preserved = std::fs::metadata(&root).unwrap().mode() & 0o7777 == mode;
                    println!("RECEIVE_INSPECTION_LAYOUT=observed mode={mode:o} present={present} resume={resume} correct={correct} preserved={preserved} namespace_absent={clean} parent_preserved={parent_preserved} error={:?}",
                        result.err().map(|e| e.to_string()));
                    set_mode(&root, 0o700);
                    std::fs::remove_dir_all(&root).unwrap();
                    if !(correct && preserved && clean && parent_preserved) {
                        failures.push((mode, present, resume));
                    }
                }
            }
        }
        assert!(failures.is_empty(), "read-only inspection changed layout or failed: {failures:?}");
    }

    #[tokio::test]
    async fn fresh_confirmation_replaces_saved_partial() {
        use super::super::{file_transfer_send_confirm_request::Union, DigestCheckResult,
            FileEntry, FileTransferBlock, FileTransferDigest, FileTransferSendConfirmRequest,
            JobType, ReceiveClaimCleanup, TransferJob};
        use crate::protobuf::Message as _;
        use std::os::unix::fs::FileExt;

        let mut failures = Vec::new();
        for saved in ["none", "matching", "nonmatching"] {
            for prior_final in [false, true] {
                for producer in [false, true] {
                    let root = std::env::temp_dir().join(format!(
                        "receive-fresh-confirmation-{}", crate::uuid::Uuid::new_v4()));
                    std::fs::create_dir(&root).unwrap();
                    let destination = root.join("incoming");
                    if prior_final { std::fs::write(&destination, b"original").unwrap(); }
                    let original = std::fs::read(&destination).ok();
                    let saved_payload = if saved == "none" { None } else {
                        let digest = FileDigest { size: 3,
                            modified: if saved == "matching" { 17 } else { 16 } };
                        let (mut stream, mut claim) =
                            ReceiveWriteClaim::start_new(destination.clone(), digest).unwrap();
                        stream.write_all(b"ol").unwrap();
                        stream.sync_all().unwrap();
                        let payload = claim.download_file.try_clone().unwrap();
                        // Retain the same durable files that abrupt owner loss leaves.
                        // No lease or active transfer survives into the new job.
                        claim.cleanup_on_drop = ReceiveClaimCleanup::None;
                        drop((stream, claim));
                        Some(payload)
                    };
                    let mut receiver = TransferJob::new_write(581, JobType::Generic,
                        String::new(), root.clone(), 0, false, true, true);
                    receiver.set_files(vec![FileEntry { name: "incoming".into(),
                        size: 3, modified_time: 17, ..Default::default() }]).unwrap();
                    let (inspection, path) = receiver.inspect_receive_digest(&FileTransferDigest {
                        id: 581, file_num: 0, file_size: 3, last_modified: 17,
                        ..Default::default()
                    }, true).await.unwrap();
                    assert_eq!(path, destination);
                    match inspection {
                        DigestCheckResult::NeedConfirm(digest) =>
                            assert_eq!(digest.transferred_size, if saved == "matching" { 2 } else { 0 }),
                        DigestCheckResult::NoSuchFile => assert!(!prior_final && saved != "matching"),
                    }
                    if let Some(payload) = &saved_payload {
                        let mut bytes = [0; 2];
                        payload.read_exact_at(&mut bytes, 0).unwrap();
                        assert_eq!(&bytes, b"ol");
                        assert_eq!(payload.metadata().unwrap().nlink(), 1);
                    }
                    assert_eq!(std::fs::read(&destination).ok(), original);
                    let request = FileTransferSendConfirmRequest { id: 581, file_num: 0,
                        union: Some(Union::OffsetBlk(0)), ..Default::default() };
                    let wire = request.write_to_bytes().unwrap();
                    let decoded = FileTransferSendConfirmRequest::parse_from_bytes(&wire).unwrap();
                    if producer {
                        assert_eq!(receiver.confirm_with_offset(0, 0).await.unwrap(), decoded);
                    } else {
                        receiver.confirm(&decoded).await.unwrap();
                    }
                    assert_eq!(std::fs::read(&destination).ok(), original);
                    let written = receiver.write(FileTransferBlock { id: 581, file_num: 0,
                        data: b"new".to_vec().into(), ..Default::default() }).await;
                    assert_eq!(std::fs::read(&destination).ok(), original);
                    let result = match written {
                        Ok(()) => receiver.finalize_write(1).await,
                        Err(error) => Err(error),
                    };
                    let completed = result.is_ok();
                    if completed {
                        assert_eq!(std::fs::read(&destination).unwrap(), b"new");
                        assert_eq!((receiver.finished_size(), receiver.transferred()), (3, 3));
                    } else {
                        assert_eq!(std::fs::read(&destination).ok(), original);
                        failures.push(format!("{saved}/{prior_final}/{producer}: {result:?}"));
                    }
                    receiver.retire_current_file_state().unwrap();
                    drop((receiver, saved_payload));
                    std::fs::remove_dir_all(&root).unwrap();
                    println!("RECEIVE_FRESH_CONFIRMATION=observed saved={saved} prior_final={prior_final} producer={producer} completed={completed} inspection=preserved final_before_commit=preserved result={result:?} fixture=retired");
                }
            }
        }
        assert!(failures.is_empty(), "fresh receive failures: {failures:?}");
    }

    #[tokio::test]
    async fn fresh_confirmation_preserves_refused_artifacts() {
        use super::super::{file_transfer_send_confirm_request::Union, FileEntry,
            FileTransferBlock, FileTransferSendConfirmRequest, JobType,
            ReceiveClaimCleanup, TransferJob};
        use std::os::unix::fs::FileExt;

        let snapshot = |file: &File| {
            let metadata = file.metadata().unwrap();
            assert!(metadata.len() < 128);
            let mut bytes = vec![0; metadata.len() as usize];
            file.read_exact_at(&mut bytes, 0).unwrap();
            (metadata.dev(), metadata.ino(), metadata.mode(), metadata.nlink(), bytes)
        };
        for case in ["active", "payload-shared", "payload-linked", "digest-linked", "digest-invalid"] {
            for producer in [false, true] {
                let root = std::env::temp_dir().join(format!(
                    "receive-fresh-refusal-{}", crate::uuid::Uuid::new_v4()));
                std::fs::create_dir(&root).unwrap();
                let destination = root.join("incoming");
                std::fs::write(&destination, b"original").unwrap();
                let (mut stream, mut claim) = ReceiveWriteClaim::start_new(
                    destination.clone(), FileDigest { size: 3, modified: 17 }).unwrap();
                stream.write_all(b"ol").unwrap();
                stream.sync_all().unwrap();
                let payload = claim.download_file.try_clone().unwrap();
                let resume = claim.digest_file.try_clone().unwrap();
                if case == "payload-shared" {
                    payload.set_permissions(std::fs::Permissions::from_mode(0o644)).unwrap();
                } else if case.ends_with("-linked") {
                    let suffix = if case == "payload-linked" { ".download" } else { ".digest" };
                    let selected = ReceiveNamespace::artifact_name(suffix).unwrap();
                    let held = cstring_from_os_str(root.join("held").as_os_str(), "fixture link").unwrap();
                    assert_eq!(unsafe { libc::linkat(claim._lease.parent.as_raw_fd(), selected.as_ptr(),
                        libc::AT_FDCWD, held.as_ptr(), 0) }, 0);
                } else if case == "digest-invalid" {
                    resume.set_len(8).unwrap();
                    resume.write_all_at(b"not-json", 0).unwrap();
                }
                claim.cleanup_on_drop = ReceiveClaimCleanup::None;
                drop(stream);
                let active = if case == "active" { Some(claim) } else { drop(claim); None };
                let before = (snapshot(&payload), snapshot(&resume));
                let mut receiver = TransferJob::new_write(582, JobType::Generic,
                    String::new(), root.clone(), 0, false, true, true);
                receiver.set_files(vec![FileEntry { name: "incoming".into(),
                    size: 3, modified_time: 17, ..Default::default() }]).unwrap();
                let refused = if producer {
                    receiver.confirm_with_offset(0, 0).await.map(|_| ())
                } else {
                    receiver.confirm(&FileTransferSendConfirmRequest { id: 582, file_num: 0,
                        union: Some(Union::OffsetBlk(0)), ..Default::default() }).await
                };
                assert!(refused.is_err(), "restart admitted {case}");
                assert!(!receiver.file_confirmed());
                assert_eq!((receiver.finished_size(), receiver.transferred()), (0, 0));
                assert!(receiver.write(FileTransferBlock { id: 582, file_num: 0,
                    data: b"new".to_vec().into(), ..Default::default() }).await.is_err());
                receiver.retire_current_file_state().unwrap();
                assert_eq!((snapshot(&payload), snapshot(&resume)), before);
                assert_eq!(std::fs::read(&destination).unwrap(), b"original");
                drop((receiver, active, payload, resume));
                std::fs::remove_dir_all(&root).unwrap();
                println!("RECEIVE_FRESH_CONFIRMATION_REFUSAL=observed case={case} producer={producer} confirmation=refused later_write=refused state=preserved fixture=retired");
            }
        }
    }

    #[test]
    fn interrupted_digest_preparation_requires_private_file_and_exclusive_lease() {
        use super::super::{ReceiveClaimCleanup, ReceivePathLease};
        for case in ["empty", "partial", "complete", "shared", "linked", "symlink", "directory"] {
            let root = std::env::temp_dir().join(format!(
                "receive-digest-preparation-{}", crate::uuid::Uuid::new_v4()));
            std::fs::create_dir(&root).unwrap();
            let target = root.join("incoming");
            std::fs::write(&target, b"original").unwrap();
            let (mut stream, mut claim) = ReceiveWriteClaim::start_new(
                target.clone(), FileDigest { size: 6, modified: 31 }).unwrap();
            stream.write_all(b"abc").unwrap();
            stream.sync_all().unwrap();
            let parent = std::fs::read_link(format!("/proc/thread-self/fd/{}", claim._lease.parent.as_raw_fd())).unwrap();
            let temporary = parent.join("resume.digest.tmp");
            let payload = parent.join("payload.download");
            let digest = parent.join("resume.digest");
            let digest_before = std::fs::read(&digest).unwrap();
            let bytes: &[u8] = match case {
                "empty" => b"", "partial" => b"{", "complete" => &digest_before,
                _ => b"uncommitted",
            };
            let content = if case == "symlink" { root.join("held") }
                else if case == "directory" {
                    std::fs::create_dir(&temporary).unwrap();
                    temporary.join("held")
                } else { temporary.clone() };
            let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&content).unwrap();
            file.write_all(bytes).unwrap();
            drop(file);
            if case == "shared" {
                std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o644)).unwrap();
            } else if case == "linked" {
                std::fs::hard_link(&temporary, root.join("held")).unwrap();
            } else if case == "symlink" { symlink(&content, &temporary).unwrap(); }
            let identity = |path: &Path| {
                let m = std::fs::symlink_metadata(path).unwrap();
                (m.dev(), m.ino(), m.mode(), m.nlink())
            };
            let before = identity(&temporary);
            let lease_path = parent.join("claim.download.lock");
            let active_lease = identity(&lease_path);
            assert_eq!(ReceivePathLease::acquire(&target, false).unwrap_err().kind(), io::ErrorKind::WouldBlock);
            assert_eq!(identity(&lease_path), active_lease);
            assert_eq!(identity(&temporary), before);
            assert_eq!(std::fs::read(&content).unwrap(), bytes);
            drop(stream);
            claim.cleanup_on_drop = ReceiveClaimCleanup::Lease;
            claim.cleanup().unwrap();
            let acquired = ReceivePathLease::acquire(&target, false);
            let accepted = matches!(case, "empty" | "partial" | "complete");
            if accepted {
                let mut lease = acquired.unwrap();
                assert!(!temporary.exists());
                lease.retire().unwrap();
            } else {
                assert!(acquired.is_err(), "unsafe temporary admitted: {case}");
                assert!(!lease_path.exists(), "refused preparation retained its own lease: {case}");
                assert_eq!(identity(&temporary), before);
                assert_eq!(std::fs::read(&content).unwrap(), bytes);
            }
            assert_eq!(std::fs::read(&target).unwrap(), b"original");
            assert_eq!(std::fs::read(&payload).unwrap(), b"abc");
            assert_eq!(std::fs::read(&digest).unwrap(), digest_before);
            std::fs::remove_dir_all(&root).unwrap();
            println!("RECEIVE_DIGEST_PREPARATION=pass case={case} retired={accepted} active_lease=preserved saved_pair=preserved final=preserved fixture=retired");
        }
    }

    #[test]
    fn retirement_retries_the_containing_directory_barrier() {
        let root = fixture("receive-retirement-sync");
        let target = root.join("incoming");
        let digest = FileDigest { size: 9, modified: 31 };
        let (mut stream, mut claim) = ReceiveWriteClaim::start_new(target.clone(), digest).unwrap();
        stream.write_all(b"published").unwrap();
        // Keep the exact directory and working namespace operations, but make
        // fsync fail in the kernel. O_PATH cannot provide a durability barrier.
        let path_only = open_directory(&claim._lease.namespace.anchor, &name(".").unwrap(),
            libc::O_PATH).unwrap();
        assert!(is_same(&path_only, &claim._lease.namespace.anchor).unwrap());
        let original = std::mem::replace(&mut claim._lease.namespace.anchor, path_only);
        let first = claim.finish(9, 31);
        assert_eq!(first.unwrap_err().raw_os_error(), Some(libc::EBADF));
        assert!(claim.published);
        assert_eq!(claim._lease.namespace.container.directory.metadata().unwrap().nlink(), 0);
        assert!(!claim._lease.retired);

        // A new transfer may already own the old container name. Retrying the
        // predecessor must sync its parent without removing that successor.
        let (mut next_stream, next) = ReceiveWriteClaim::start_new(target.clone(), digest).unwrap();
        next_stream.write_all(b"successor").unwrap();
        let retry = claim.retire();
        let repeated_failure = retry.as_ref().err().and_then(|error| error.raw_os_error()) == Some(libc::EBADF);
        let still_pending = !claim._lease.retired;
        let container = &next._lease.namespace.container;
        let successor_preserved = names(&original, &container.name, &container.directory).unwrap()
            && names(&container.directory, &next._lease.namespace.child,
                &next._lease.namespace.artifacts).unwrap()
            && next.download_file.metadata().unwrap().len() == 9;
        drop(std::mem::replace(&mut claim._lease.namespace.anchor, original));
        claim.retire().unwrap();
        let recovered = claim._lease.retired;
        claim.cleanup().unwrap();
        let mut successor_bytes = Vec::new();
        File::open(path_of(&next.download_file)).unwrap().read_to_end(&mut successor_bytes).unwrap();
        assert_eq!(successor_bytes, b"successor");
        drop((stream, next_stream));
        next.cleanup().unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"published");
        assert_eq!(count(&root), 1);
        std::fs::remove_dir_all(&root).unwrap();
        println!("RECEIVE_RETIREMENT_SYNC=observed first_failure=EBADF container=unlinked repeated_failure={repeated_failure} still_pending={still_pending} successor_preserved={successor_preserved} recovered={recovered} final_bytes=exact fixture=retired");
        assert!(repeated_failure && still_pending && successor_preserved && recovered);
    }

    #[test]
    fn refused_enrollment_preserves_preparation_and_live_owners() {
        use super::super::{create_dir, get_empty_dirs_recursive, get_recursive_files, read_dir,
            remove_directory, remove_empty_directory_tree, remove_file, rename_file, FileEntry,
            JobType, TransferJob};
        assert_ne!(unsafe { libc::geteuid() }, 0, "permission refusal needs an ordinary principal");
        for case in ["fresh", "preparing", "live"] {
            let root = fixture("receive-enrollment");
            let container = container_in(&root);
            if case == "preparing" {
                // What an enrollment leaves when its process dies before it takes the lease.
                let abandoned = ReceiveNamespace::acquire(File::open(&root).unwrap(),
                    &name("next").unwrap()).unwrap();
                abandoned.complete_enrollment().unwrap();
                assert_eq!(count(&path_of(&abandoned.artifacts)), 0);
            }
            let mut live = if case == "live" {
                let (mut stream, claim) = ReceiveWriteClaim::start_new(
                    root.join("current"), FileDigest::default()).unwrap();
                stream.write_all(b"old").unwrap();
                Some((stream, claim))
            } else { None };
            let staged = std::fs::metadata(&container).ok().map(|m| (m.ino(), count(&container)));
            assert_eq!(staged.is_some(), case != "fresh");
            set_mode(&root, 0o555);
            for _ in 0..2 {
                let error = ReceiveNamespace::acquire(File::open(&root).unwrap(), &name("next").unwrap())
                    .unwrap_err();
                assert_eq!(error.raw_os_error(), Some(libc::EACCES));
                assert_eq!(std::fs::metadata(&container).ok().map(|m| (m.ino(), count(&container))), staged);
            }
            set_mode(&root, 0o700);
            if let Some((_, claim)) = &mut live {
                // Another peer has this user's authority over files, but no way into the staging.
                private_file(&root.join("mine"), b"peer bytes");
                let payload = path_of(&claim.download_file);
                let artifacts = payload.parent().unwrap();
                assert!(artifacts.starts_with(&container));
                let text = |path: &Path| path.to_str().unwrap().to_owned();
                let below = |base: &Path, name: &str| TransferJob::new_write(9, JobType::Generic,
                    String::new(), base.to_owned(), 0, true, true, true)
                    .with_files(vec![FileEntry { name: name.to_owned(), size: 10, ..Default::default() }]);
                let inside = payload.strip_prefix(&root).unwrap().to_str().unwrap();
                assert!(below(&root, inside).is_err() && below(artifacts, "payload.download").is_err()
                    && below(&payload, "").is_err());
                assert!(ReceiveWriteClaim::start_new(payload.clone(), FileDigest::default()).is_err());
                assert!(rename_file(&text(&payload), "taken").is_err() && remove_file(&text(&payload)).is_err()
                    && create_dir(&text(&container.join("sub"))).is_err());
                assert!(read_dir(&container, true).is_err() && get_recursive_files(&text(&container), true).is_err()
                    && get_empty_dirs_recursive(&text(&container), true).is_err());
                assert!(remove_directory(&container).is_err() && remove_empty_directory_tree(&container).is_err());
                for alias in [container.file_name().unwrap().to_str().unwrap(), ".RustDesk-Receive-x",
                    ".ru\u{17f}tdes\u{212a}-receive-x", ".rustdesk\u{200b}-receive-x",
                    ".ru\u{fb05}desk-receive-x", ".RU\u{fb06}DESK-receive-x", ".rustdesk-rece\u{131}ve-x",
                    ".rust\u{1bca0}desk-receive-\u{1bca3}x", "\u{1d173}.rustdesk-rece\u{1d17a}ive-x"] {
                    assert!(rename_file(&text(&root.join("mine")), alias).is_err(), "{alias}");
                    assert!(create_dir(&text(&root.join(alias).join("a"))).is_err(), "{alias}");
                }
                let listed: Vec<_> = read_dir(&root, true).unwrap().entries.iter().map(|e| e.name.clone()).collect();
                assert_eq!(listed, ["mine"]);
                assert_eq!(get_recursive_files(&text(&root), true).unwrap().len(), 1);
                // The directory cannot go while a transfer into it runs, not even when it looks empty.
                std::fs::remove_file(root.join("mine")).unwrap();
                // Nothing is discarded then, neither here nor for the dead transfer beside it.
                die_receiving(&root.join("dead"), FileDigest { size: 6, modified: 17 });
                let staged = count(&container);
                for remove in [remove_directory, remove_empty_directory_tree] {
                    let refusal = remove(&root).unwrap_err().to_string();
                    assert!(refusal.contains("listings leave out") && refusal.contains("still active"));
                }
                assert_eq!((count(&container), std::fs::read(&payload).unwrap()), (staged, b"old".to_vec()));
                let (stream, mut dead) = ReceiveWriteClaim::prepare_resume(root.join("dead"),
                    FileDigest { size: 6, modified: 17 }, 6, 3).unwrap();
                dead.cleanup_on_drop = ReceiveClaimCleanup::Artifacts;
                drop((stream, dead));
                claim.finish(3, 31).unwrap();
                assert_eq!(std::fs::read(root.join("current")).unwrap(), b"old");
            }
            receive(&root.join("next"), b"new");
            assert_eq!(count(&root), if case == "live" { 2 } else { 1 });
            drop(live);
            std::fs::remove_dir_all(&root).unwrap();
            println!("RECEIVE_ENROLLMENT_REFUSAL=observed case={case} attempts=2 error=EACCES prior_owner=preserved retry=exact fixture=retired");
        }
    }

    /// A payload can be named in its destination while its record lies elsewhere. After a restart
    /// another directory can look like that destination.
    fn payloads_outlive_transfers_into_directories_that_look_the_same(directory: &dyn Fn(&str) -> PathBuf) {
        use super::super::ReceivePathLease;
        let digest = FileDigest { size: 6, modified: 17 };
        let (right, similar) = (directory("right"), directory("similar"));
        let open = |path: &Path| File::open(path).unwrap();
        // Some container runtimes refuse handles. Then nothing is resumed, but nothing may get lost.
        let handles = durable_handle(&open(&right)).unwrap().is_some();
        let hidden = |path: &Path| -> Vec<PathBuf> {
            std::fs::read_dir(path).unwrap().map(|entry| entry.unwrap().path())
                .filter(|path| path.to_str().unwrap().ends_with(".part")).collect()
        };
        // What a receiver leaves that dies where nothing on the destination's mount is protected.
        let die = |leaf: &str| {
            let path = right.join(leaf);
            let mut lease = ReceivePathLease::acquire(&path, true).unwrap();
            lease.namespace.local = false;
            let (mut stream, mut claim) = ReceiveWriteClaim::create_in_lease(path, digest, lease).unwrap();
            stream.write_all(b"abc").unwrap();
            claim.cleanup_on_drop = ReceiveClaimCleanup::None;
        };
        let similar_to_right = |leaf: &str| {
            let mut namespace = ReceiveNamespace::acquire(open(&right), &name(leaf).unwrap()).unwrap();
            namespace.complete_enrollment().unwrap();
            namespace.destination = open(&similar);
            namespace.local = false;
            namespace.family.distinct = false;
            namespace
        };
        die("saved");
        assert_eq!((hidden(&right).len(), count(&right)), (1, 1));

        // Neither the sweep after another file nor a new transfer of the same file loses it.
        let other = similar_to_right("other");
        other.retire(|| Ok(())).unwrap();
        // Nor does a transfer that reaches the same directory through another mount.
        let family = Family::new(&other.anchor, &open(&right), true).unwrap();
        let elsewhere = Family::new(&other.anchor, &open(&right), false).unwrap();
        assert_eq!((&family.prefix, &family.alias), (&elsewhere.alias, &elsewhere.prefix));
        if handles {
            let container = path_of(&other.container.directory);
            let saved = |family: &Family| container.join(
                family.child(&name("saved").unwrap()).unwrap().to_str().unwrap());
            std::fs::rename(saved(&family), saved(&elsewhere)).unwrap();
            receive(&right.join("other"), b"other");
            std::fs::remove_file(right.join("other")).unwrap();
            std::fs::rename(saved(&elsewhere), saved(&family)).unwrap();
        }
        let (mut stream, mut claim) = if handles {
            ReceiveWriteClaim::prepare_resume(right.join("saved"), digest, 6, 3)
        } else { ReceiveWriteClaim::restart(right.join("saved"), digest) }.unwrap();
        stream.write_all(if handles { b"def".as_slice() } else { b"abcdef" }).unwrap();
        claim.finish(6, 17).unwrap();
        assert_eq!(std::fs::read(right.join("saved")).unwrap(), b"abcdef");
        assert_eq!(count(&right), 1);
        drop((stream, claim, other));

        die("again");
        let mut same = similar_to_right("again");
        same.family.prefix = format!("{}-", "0".repeat(64));
        for suffix in [".digest", ".download.lock"] {
            unlink_at(&same.artifacts, &ReceiveNamespace::artifact_name(suffix).unwrap(), 0).unwrap();
        }
        same.forget_payload().unwrap();
        assert!(read_link_at(&same.artifacts, PAYLOAD_NAME).unwrap().is_none());
        drop(same.create_payload().unwrap().unwrap());
        assert_eq!((hidden(&right).len(), hidden(&similar).len()), (1, 1));
        same.retire(|| Ok(())).unwrap();
        assert_eq!((hidden(&right).len(), count(&similar)), (1, 0));
        drop(same);

        // The next transfer into the right directory finds the payload, even under another key, and
        // whatever happened to its mode and links.
        if handles {
            let payload = hidden(&right).remove(0);
            set_mode(&payload, 0o644);
            std::fs::hard_link(&payload, similar.join("linked")).unwrap();
        }
        receive(&right.join("next"), b"next");
        assert_eq!((hidden(&right).len(), count(&right)), (0, 2));
        assert_eq!(count(&similar), usize::from(handles));
        println!("RECEIVE_GENERATION_RETIREMENT=observed layout=similar-directory handles={handles} foreign_record=preserved leftover=retired");
    }

    #[test]
    fn generation_lock_retires_only_after_last_owner() {
        let _home = HOME_STAGING.lock().unwrap();
        // One generation of the container serves every transfer that overlaps it.
        for (layout, mode) in [("protected", 0o700), ("protected-setgid", 0o2700), ("shared-setgid", 0o2777)] {
            let outer = fixture("receive-generation");
            let root = outer.join("destination");
            std::fs::create_dir(&root).unwrap();
            set_mode(&root, mode);
            let shared = layout == "shared-setgid";
            let (mut one, mut first) = ReceiveWriteClaim::start_new(root.join("one"), FileDigest::default()).unwrap();
            let (mut two, mut second) = ReceiveWriteClaim::start_new(root.join("two"), FileDigest::default()).unwrap();
            // Nothing the receiver names may stand in a directory that other users can change.
            assert_eq!(is_same(&first._lease.namespace.anchor, &first._lease.namespace.destination).unwrap(), !shared);
            assert!(is_protected(&first._lease.namespace.anchor).unwrap());
            assert_eq!(count(&root), usize::from(!shared));
            let generation = first._lease.namespace.container.directory.try_clone().unwrap();
            let payload = first.download_file.metadata().unwrap();
            assert_eq!(payload.gid(), std::fs::metadata(&root).unwrap().gid());
            one.write_all(b"one").unwrap();
            first.finish(3, 31).unwrap();
            let published = std::fs::metadata(root.join("one")).unwrap();
            assert_eq!((published.ino(), published.mode() & 0o7777, published.nlink()), (payload.ino(), 0o600, 1));
            let shared_preserved = generation.metadata().unwrap().nlink() != 0;

            let (mut three, mut third) = ReceiveWriteClaim::start_new(root.join("three"), FileDigest::default()).unwrap();
            let contender_shared = is_same(&generation, &third._lease.namespace.container.directory).unwrap();
            three.write_all(b"three").unwrap();
            third.finish(5, 33).unwrap();
            let remaining_preserved = generation.metadata().unwrap().nlink() != 0;
            two.write_all(b"two").unwrap();
            second.finish(3, 32).unwrap();
            // Completed claim objects and an old descriptor remain alive deliberately.
            let last_retired = generation.metadata().unwrap().nlink() == 0;

            let (mut four, mut fourth) = ReceiveWriteClaim::start_new(root.join("four"), FileDigest::default()).unwrap();
            let replacement = fourth._lease.namespace.container.directory.try_clone().unwrap();
            let fresh_generation = !is_same(&generation, &replacement).unwrap();
            first._lease.namespace.retire(|| Ok(())).unwrap();
            let stale_retry_preserved = replacement.metadata().unwrap().nlink() != 0;
            four.write_all(b"four").unwrap();
            fourth.finish(4, 34).unwrap();
            let next_retired = replacement.metadata().unwrap().nlink() == 0;
            // An ordinary listing shows the received files and nothing else.
            assert_eq!(count(&root), 4);
            for (file, bytes) in [("one", b"one".as_slice()), ("two", b"two"),
                ("three", b"three"), ("four", b"four")] {
                assert_eq!(std::fs::read(root.join(file)).unwrap(), bytes);
            }
            drop((one, two, three, four, first, second, third, fourth));
            println!("RECEIVE_GENERATION_RETIREMENT=observed layout={layout} shared_preserved={shared_preserved} contender_shared={contender_shared} remaining_preserved={remaining_preserved} last_retired={last_retired} fresh_generation={fresh_generation} stale_retry_preserved={stale_retry_preserved} next_retired={next_retired} final_bytes=exact fixture=retired");
            assert!(shared_preserved && contender_shared && remaining_preserved && last_retired
                && fresh_generation && stale_retry_preserved && next_retired);

            // A dead owner's partial stays resumable, but not longer than its destination exists.
            let digest = FileDigest { size: 6, modified: 17 };
            let directory = |name: &str| {
                let path = outer.join(name);
                std::fs::create_dir(&path).unwrap();
                set_mode(&path, mode);
                path
            };
            let resume = |path: PathBuf| ReceiveWriteClaim::prepare_resume(path, digest, 6, 3).unwrap();
            die_receiving(&root.join("resumed"), digest);
            let removed = directory("removed");
            die_receiving(&removed.join("lost"), digest);
            std::fs::remove_dir_all(&removed).unwrap();
            // Following the planted link would find the very directory that the partial belongs to.
            let exchanged = directory("exchanged");
            die_receiving(&exchanged.join("lost"), digest);
            std::fs::rename(&exchanged, outer.join("elsewhere")).unwrap();
            symlink(outer.join("elsewhere"), &exchanged).unwrap();
            // A resume that is refused again leaves the partial, now under the directory's new name.
            let renamed = directory("renamed");
            die_receiving(&renamed.join("kept"), digest);
            let kept = outer.join("renamed-since");
            std::fs::rename(&renamed, &kept).unwrap();
            let claim = resume(kept.join("kept")).1;
            let mark = path_of(&claim._lease.namespace.container.directory).join(CONTAINER_MARK);
            drop(claim);
            // Its mark counts as used again, so that it does not expire before the partial.
            filetime::set_file_mtime(&mark, filetime::FileTime::from_unix_time(31, 0)).unwrap();
            drop(resume(kept.join("kept")));
            assert!(std::fs::metadata(&mark).unwrap().mtime() > 31);

            let (mut stream, mut claim) = resume(root.join("resumed"));
            let generation = claim._lease.namespace.container.directory.try_clone().unwrap();
            stream.write_all(b"def").unwrap();
            claim.finish(6, 17).unwrap();
            assert_eq!(std::fs::read(root.join("resumed")).unwrap(), b"abcdef");
            if shared {
                // Only the mark and the partial whose destination still exists are left.
                assert_eq!(entries(&generation).unwrap().len(), 2);
            }
            let (mut last_stream, mut last) = resume(kept.join("kept"));
            last_stream.write_all(b"def").unwrap();
            last.finish(6, 17).unwrap();
            assert_eq!(std::fs::read(kept.join("kept")).unwrap(), b"abcdef");
            assert_eq!(generation.metadata().unwrap().nlink(), 0);
            assert_eq!((count(&root), count(&kept)), (5, 1));

            // Removing a directory discards what is saved for it.
            let discarded = directory("discarded");
            die_receiving(&discarded.join("lost"), digest);
            super::super::remove_directory(&discarded).unwrap();
            assert!(!discarded.exists());
            receive(&root.join("after"), b"after");
            assert_eq!(count(&root), 6);
            if shared { payloads_outlive_transfers_into_directories_that_look_the_same(&directory); }
            let left = visit_anchors(&File::open(&root).unwrap(), |anchor, _| visit_containers(&anchor, |c| Ok(Some(c))));
            assert!(left.unwrap().is_none(), "staging outlived every transfer");
            drop((stream, claim, last_stream, last, generation, replacement));
            std::fs::remove_dir_all(&outer).unwrap();
        }
    }

    #[test]
    fn generation_retirement_error_releases_exclusion() {
        for phase in ["lost-protection", "replacement"] {
            let root = fixture("receive-generation-error");
            let (mut stream, mut claim) =
                ReceiveWriteClaim::start_new(root.join("incoming"), FileDigest::default()).unwrap();
            stream.write_all(b"exact").unwrap();
            let container = container_in(&root);
            let held = root.join("held");
            if phase == "lost-protection" {
                set_mode(&root, 0o777);
            } else {
                std::fs::rename(&container, &held).unwrap();
                std::fs::create_dir(&container).unwrap();
                set_mode(&container, 0o700);
                private_file(&container.join("foreign"), b"preserve");
            }
            let before = std::fs::metadata(&container).unwrap().ino();
            let result = claim.finish(5, 31);
            let refusal = result.as_ref().err().is_some_and(|e| e.kind() == io::ErrorKind::PermissionDenied);
            assert_eq!(refusal, phase == "lost-protection");
            assert!(claim.published);
            assert_eq!(std::fs::read(root.join("incoming")).unwrap(), b"exact");
            assert_eq!(std::fs::metadata(&container).unwrap().ino(), before);
            let probe = File::open(if phase == "replacement" { &held } else { &container }).unwrap();
            let released = lock(&probe, libc::LOCK_EX | libc::LOCK_NB).is_ok();
            lock(&probe, libc::LOCK_UN).unwrap();
            set_mode(&root, 0o700);
            claim.cleanup().unwrap();
            let recovered = if phase == "replacement" {
                std::fs::read(container.join("foreign")).unwrap() == b"preserve" && count(&held) == 1
            } else { !container.exists() && count(&root) == 1 };
            drop((stream, probe));
            std::fs::remove_dir_all(&root).unwrap();
            println!("RECEIVE_GENERATION_ERROR=observed phase={phase} refusal={refusal} exclusion_released={released} retry_retired={recovered} final_bytes=exact fixture=retired");
            assert!(released && recovered);
        }
    }

    #[test]
    fn setup_recovers_only_private_identity_prefixes() {
        // Every prefix of an enrollment that a process can leave behind is retired by the next
        // transfer. Anything that is not private to this user, unknown or resumable stays.
        for case in ["container", "probe", "artifacts", "lease", "digest", "payload", "replaced", "saved",
            "unknown", "beside", "unrelated", "foreign-mark", "moved", "shared", "file", "symlink"] {
            let root = fixture("receive-setup");
            let container = container_in(&root);
            let outside = root.join("outside");
            match case {
                "shared" => {
                    std::fs::create_dir(&container).unwrap();
                    set_mode(&container, 0o755);
                }
                "file" => private_file(&container, b"unrelated"),
                "symlink" => {
                    std::fs::create_dir(&outside).unwrap();
                    set_mode(&outside, 0o700);
                    symlink(&outside, &container).unwrap();
                }
                _ => {
                    std::fs::create_dir(&container).unwrap();
                    set_mode(&container, 0o700);
                }
            }
            let artifacts = container.join("ab".repeat(32));
            if matches!(case, "artifacts" | "lease" | "digest" | "payload" | "replaced" | "saved"
                | "unknown" | "unrelated") {
                std::fs::create_dir(&artifacts).unwrap();
                set_mode(&artifacts, 0o700);
                // The mark is durable before anything else is in the container.
                if case != "unrelated" {
                    private_file(&container.join(CONTAINER_MARK), container_name(0).unwrap().to_bytes());
                }
            }
            match case {
                // Receivers made this container, but not everything that is in it now.
                "beside" => {
                    private_file(&container.join(CONTAINER_MARK), container_name(0).unwrap().to_bytes());
                    private_file(&container.join("notes"), b"unrelated");
                }
                // While others could write here, one of them gave a container's name to something
                // private of this user: a directory of keys, or a container with another name.
                "foreign-mark" => {
                    private_file(&container.join(CONTAINER_MARK), b"ssh-ed25519 unrelated");
                    private_file(&container.join("id_ed25519"), b"unrelated");
                }
                "moved" => {
                    private_file(&container.join(CONTAINER_MARK), container_name(1).unwrap().to_bytes());
                    std::fs::create_dir(&artifacts).unwrap();
                    set_mode(&artifacts, 0o700);
                    private_file(&artifacts.join("payload.download"), b"partial");
                }
                _ => {}
            }
            if matches!(case, "payload" | "replaced" | "saved") {
                private_file(&artifacts.join("payload.download"), b"partial");
            }
            if matches!(case, "lease" | "digest" | "payload" | "replaced" | "saved") {
                // The lease records which payload its owner created.
                let inode = std::fs::metadata(artifacts.join("payload.download")).map_or(0, |m| m.ino());
                private_file(&artifacts.join("claim.download.lock"),
                    (inode + u64::from(case == "replaced")).to_string().as_bytes());
            }
            match case {
                "digest" => private_file(&artifacts.join("resume.digest.tmp"), b"{"),
                "saved" => private_file(&artifacts.join("resume.digest"), br#"{"size":9,"modified":1}"#),
                "unknown" => private_file(&artifacts.join("foreign"), b"unrelated"),
                _ => {}
            }
            if case == "probe" { private_file(&container.join(random_name(PROBE_ROLE).unwrap().to_str().unwrap()), b""); }
            let recovered = matches!(case, "container" | "probe" | "artifacts" | "lease" | "digest" | "payload");
            let occupied = matches!(case, "unrelated" | "foreign-mark" | "moved" | "shared" | "file" | "symlink");
            let identity = || std::fs::symlink_metadata(&container).ok()
                .map(|m| (m.ino(), m.mode(), m.len()));
            let before = identity();
            if occupied {
                // Something unusable at the first name does not cost the destination its staging.
                let namespace = ReceiveNamespace::acquire(File::open(&root).unwrap(),
                    &name("incoming").unwrap()).unwrap();
                assert!(is_same(&namespace.anchor, &namespace.destination).unwrap());
                assert_eq!(namespace.container.name, container_name(1).unwrap());
                namespace.complete_enrollment().unwrap();
            }
            receive(&root.join("incoming"), b"exact");
            assert!(!root.join(container_name(1).unwrap().to_str().unwrap()).exists());
            if recovered {
                assert!(!container.exists(), "staging survived its owner: {case}");
                assert_eq!(count(&root), 1);
            } else {
                assert_eq!(identity().map(|m| (m.0, m.1)), before.map(|m| (m.0, m.1)));
                match case {
                    "saved" | "replaced" => assert_eq!(std::fs::read(artifacts.join("payload.download")).unwrap(), b"partial"),
                    "unknown" => assert_eq!(std::fs::read(artifacts.join("foreign")).unwrap(), b"unrelated"),
                    // Without the mark even an empty directory in it is not taken for staging.
                    "unrelated" => assert_eq!((count(&container), count(&artifacts)), (1, 0)),
                    "shared" => assert_eq!(count(&container), 0),
                    "file" => assert_eq!(std::fs::read(&container).unwrap(), b"unrelated"),
                    "symlink" => std::fs::remove_dir(&outside).unwrap(),
                    _ => {}
                }
            }
            // What receivers created goes with the directory. Anything else blocks its removal and
            // stays as it is. The listing shows no reason, so the error has to.
            std::fs::remove_file(root.join("incoming")).unwrap();
            let left = contents(&root);
            let removed = super::super::remove_directory(&root);
            if occupied || matches!(case, "unknown" | "beside" | "replaced") {
                let refusal = removed.unwrap_err().to_string();
                assert!(refusal.contains("cannot be assigned") && refusal.contains(container.to_str().unwrap()),
                    "{case}: {refusal}");
                assert!(contents(&root) == left, "{case}");
                std::fs::remove_dir_all(&root).unwrap();
            } else {
                removed.unwrap();
                assert!(!root.exists());
            }
        }
    }
}
