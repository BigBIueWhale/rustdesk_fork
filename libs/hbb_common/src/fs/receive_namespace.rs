//! Receive staging on Linux.
//!
//! The receiver may run as root while an unprivileged user can rename entries of the destination
//! directory, and Linux renames and removes by name, never by descriptor. Staging therefore keeps
//! one rule: apart from the final file name, every name the receiver creates, renames from or
//! removes is in a directory that only this user and root can change.
//!
//! * An *anchor* is such a directory: the destination itself if it qualifies, otherwise this
//!   user's home, otherwise the destination's nearest qualifying ancestor.
//! * The *container* is this user's private directory in the anchor. Its name is fixed, so no
//!   separate record has to be kept, recovered or retired. An entry can be older than the anchor's
//!   protection and may have been moved there, so the container carries a mark that only this
//!   user can have put inside it. Its lock excludes enrollment and retirement from each other; an
//!   active transfer does not hold it.
//! * An *artifacts* directory in the container belongs to one destination file. It holds the lease
//!   and, while a transfer can be resumed, the payload and its digest.
//!
//! If no anchor shares the destination's mount, the payload stays unnamed. It can be given a name
//! that does not exist yet, because that links the open file itself. It cannot replace a file or
//! outlive this process: both need a second name, and here another user could exchange that name.

use super::{
    cstring_from_os_str, io_invalid_input, open_parent_dir_no_follow, open_regular_child_no_follow,
    remove_recv_child_at, sync_recv_directory, unix_directory_entry_names, unix_fstat,
    unix_fstatat_no_follow, unix_optional_fstatat_no_follow, unix_require_same_object,
    unix_same_object, EmptyDirectoryRemovalState, ReceiveFileCreation, ReceiveOwnedArtifact,
    RegularFileAccess,
};
use crate::{libc, log, sha2::{Digest, Sha256}};
use std::{
    ffi::{CStr, CString, OsStr},
    fs::File,
    io::{self, Read},
    os::unix::{fs::MetadataExt, io::{AsRawFd, FromRawFd}},
};

const CONTAINER_MARK: &str = "rustdesk-receive-staging";
/// In an artifacts directory outside the destination: a link to the destination directory.
const DESTINATION_LINK: &str = "destination";

fn refused(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, message)
}

fn cannot_replace() -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported,
        "an existing file cannot be replaced safely here, because no directory that is protected \
         from other users can stage files for this one; remove or rename the existing file first")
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

fn container_name() -> io::Result<CString> {
    // Users of one sticky directory need distinct names.
    name(&format!(".rustdesk-receive-{:032x}", unsafe { libc::geteuid() }))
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

fn directory_at(parent: &File, child: &CStr) -> io::Result<File> {
    open_directory(parent, child, libc::O_RDONLY)
}

fn mkdir_at(parent: &File, child: &CStr) -> io::Result<()> {
    if unsafe { libc::mkdirat(parent.as_raw_fd(), child.as_ptr(), 0o700) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn rmdir_at(parent: &File, child: &CStr) -> io::Result<()> {
    if unsafe { libc::unlinkat(parent.as_raw_fd(), child.as_ptr(), libc::AT_REMOVEDIR) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Removes a private directory in which only `bookkeeping` may be left. Returns whether it did.
fn remove_spent(parent: &File, child: &CStr, directory: &File, bookkeeping: &str) -> io::Result<bool> {
    let bookkeeping = name(bookkeeping)?;
    let left = entries(directory)?;
    if left.iter().any(|entry| *entry != bookkeeping) { return Ok(false); }
    if !left.is_empty()
        && unsafe { libc::unlinkat(directory.as_raw_fd(), bookkeeping.as_ptr(), 0) } != 0 {
        return Err(io::Error::last_os_error());
    }
    rmdir_at(parent, child)?;
    Ok(true)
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
        | Some(libc::EROFS) | Some(libc::ENOTDIR) | Some(libc::ELOOP))
}

fn mount_id(directory: &File) -> io::Result<u64> {
    let mut information = String::new();
    File::open(format!("/proc/thread-self/fdinfo/{}", directory.as_raw_fd()))?
        .read_to_string(&mut information)?;
    information.lines().find_map(|line| line.strip_prefix("mnt_id:"))
        .and_then(|value| value.trim().parse().ok())
        .ok_or_else(|| io_invalid_input("receive directory has no mount identity"))
}

/// The mount and device that both ends of a rename must share.
fn filesystem(directory: &File) -> io::Result<(u64, u64)> {
    Ok((mount_id(directory)?, directory.metadata()?.dev()))
}

fn home() -> io::Result<Option<File>> {
    // NSS names the home of the identity that will own the staged files. Neither the environment
    // nor a peer chooses it. Whether it is protected is decided on the opened directory.
    let Some(home) = crate::platform::linux::get_effective_home_dir_trusted() else {
        return Ok(None);
    };
    match open_parent_dir_no_follow(&home, false) {
        Ok(home) => Ok(Some(home)),
        Err(error) if is_unusable(&error) || error.kind() == io::ErrorKind::InvalidInput => Ok(None),
        Err(error) => Err(error),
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
    match home {
        // Only coordination can live here; the payload has to stay unnamed.
        Some(home) => offer(home, false),
        None => Ok(None),
    }
}

/// This user's container in `anchor`, locked. `None` means that there is none, or that this
/// directory cannot hold one.
fn open_container(anchor: &File, create: bool) -> io::Result<Option<File>> {
    let container = container_name()?;
    // The last owner removes the container under its lock, and whoever waited then starts over.
    for _ in 0..16 {
        let mut created = false;
        if create {
            match mkdir_at(anchor, &container) {
                Ok(()) => created = true,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) if is_unusable(&error) => return Ok(None),
                Err(error) => return Err(error),
            }
        }
        let directory = match directory_at(anchor, &container) {
            Ok(directory) => directory,
            Err(error) if create && error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) if is_unusable(&error) => return Ok(None),
            Err(error) => return Err(error),
        };
        if !is_private(&directory)? || directory.metadata()?.dev() != anchor.metadata()?.dev() {
            // Another user holds the name in a sticky directory, or the filesystem ignores modes.
            if created {
                rmdir_at(anchor, &container)?;
                sync_recv_directory(anchor)?;
            }
            return Ok(None);
        }
        lock(&directory, libc::LOCK_EX)?;
        if names(anchor, &container, &directory)? {
            // While the anchor was open to others, one of them may have moved an unrelated
            // directory of this user here. Whoever could move an empty one could also remove it.
            let present = entries(&directory)?;
            let ours = present.is_empty() || present.contains(&name(CONTAINER_MARK)?);
            return Ok(if ours { Some(directory) } else { None });
        }
        if !create { return Ok(None); }
    }
    Err(io::Error::new(io::ErrorKind::WouldBlock, "receive staging directory keeps changing"))
}

/// Whether `child` still names the retained object.
fn names(parent: &File, child: &CStr, object: &File) -> io::Result<bool> {
    Ok(match unix_optional_fstatat_no_follow(parent.as_raw_fd(), child)? {
        Some(named) => unix_same_object(&named, &unix_fstat(object)?),
        None => false,
    })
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

fn directory_key(directory: &File) -> io::Result<String> {
    let mut filesystem: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstatfs(directory.as_raw_fd(), &mut filesystem) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let mut digest = Sha256::new();
    digest.update(b"rustdesk.receive.directory.v1\0");
    // This selects saved state and grants nothing: resumed content is proved against the sender's
    // file, and it is only ever published into the retained destination.
    let fsid = unsafe { std::slice::from_raw_parts(
        (&filesystem.f_fsid as *const libc::fsid_t).cast::<u8>(),
        std::mem::size_of::<libc::fsid_t>(),
    ) };
    digest.update(fsid);
    digest.update((filesystem.f_type as u64).to_le_bytes());
    digest.update(directory.metadata()?.ino().to_le_bytes());
    Ok(format!("{:x}", digest.finalize()))
}

fn child_name(anchor: &File, destination: &File, final_name: &CStr) -> io::Result<CString> {
    let mut digest = Sha256::new();
    digest.update(b"rustdesk.receive.file.v1\0");
    digest.update(final_name.to_bytes());
    let file = format!("{:x}", digest.finalize());
    if is_same(anchor, destination)? { return name(&file); }
    // One container then serves several destination directories.
    name(&format!("{}-{file}", directory_key(destination)?))
}

fn mark_container(container: &File) -> io::Result<()> {
    match open_regular_child_no_follow(container, &name(CONTAINER_MARK)?,
        RegularFileAccess::Write, ReceiveFileCreation::CreateNew) {
        // An artifacts directory must not become durable before the mark.
        Ok(_) => sync_recv_directory(container),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error),
    }
}

fn record_destination(destination: &File, artifacts: &File) -> io::Result<()> {
    let path = std::fs::read_link(format!("/proc/thread-self/fd/{}", destination.as_raw_fd()))?;
    let path = cstring_from_os_str(path.as_os_str(), "receive destination")?;
    let link = name(DESTINATION_LINK)?;
    if unsafe { libc::symlinkat(path.as_ptr(), artifacts.as_raw_fd(), link.as_ptr()) } != 0 {
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::AlreadyExists { return Err(error); }
    }
    Ok(())
}

/// Names an open file. The source is the retained object, never a name that could be exchanged.
fn link_file(file: &File, directory: &File, child: &CStr) -> io::Result<()> {
    let source = name(&format!("/proc/thread-self/fd/{}", file.as_raw_fd()))?;
    if unsafe {
        libc::linkat(libc::AT_FDCWD, source.as_ptr(), directory.as_raw_fd(), child.as_ptr(),
            libc::AT_SYMLINK_FOLLOW)
    } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The counterpart of `ReceiveOwnedArtifact::Payload` for a payload that has no name yet.
pub(super) fn validate_unnamed_payload(file: &File) -> io::Result<()> {
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.nlink() != 0 || metadata.mode() & 0o7077 != 0 {
        return Err(refused("unnamed receive payload must be a private file without any link"));
    }
    Ok(())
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

fn retire_artifacts(container: &File, child: &CStr, artifacts: &File) -> io::Result<()> {
    // Removal may have succeeded before its parent barrier failed. Retry
    // that retained parent without touching a successor at the old name.
    if artifacts.metadata()?.nlink() == 0 {
        return sync_recv_directory(container);
    }
    require_private(artifacts)?;
    unix_require_same_object(&unix_fstat(artifacts)?,
        &unix_fstatat_no_follow(container.as_raw_fd(), child)?, "receive file namespace")?;
    // Saved payloads, digests and another owner's lease remain untouched.
    if !remove_spent(container, child, artifacts, DESTINATION_LINK)? { return Ok(()); }
    sync_recv_directory(container)
}

/// Whether a payload staged outside its destination belongs to a directory that no longer exists.
fn is_orphaned(artifacts: &File, child: &CStr) -> io::Result<bool> {
    let link = name(DESTINATION_LINK)?;
    if unix_optional_fstatat_no_follow(artifacts.as_raw_fd(), &link)?.is_none() {
        return Ok(false);
    }
    let fd = unsafe {
        libc::openat(artifacts.as_raw_fd(), link.as_ptr(),
            libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC)
    };
    if fd < 0 {
        let error = io::Error::last_os_error();
        return match error.raw_os_error() {
            Some(libc::ENOENT) | Some(libc::ENOTDIR) => Ok(true),
            _ => Err(error),
        };
    }
    let destination = unsafe { File::from_raw_fd(fd) };
    // Another mount hides the destination. Asking that filesystem anything could block this lock.
    if mount_id(&destination)? != mount_id(artifacts)? { return Ok(false); }
    Ok(!child.to_bytes().starts_with(directory_key(&destination)?.as_bytes()))
}

fn retire_abandoned(container: &File, child: &CStr) -> io::Result<()> {
    let artifacts = directory_at(container, child)?;
    require_private(&artifacts)?;
    let open = |suffix: &str, access: RegularFileAccess| -> io::Result<Option<(CString, File)>> {
        let artifact = ReceiveNamespace::artifact_name(suffix)?;
        match open_regular_child_no_follow(&artifacts, &artifact, access, ReceiveFileCreation::Existing) {
            Ok(file) => {
                ReceiveOwnedArtifact::Digest.validate(&file)?;
                Ok(Some((artifact, file)))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    };
    // Enrollment is excluded, so a lease that can be locked has no owner. Keep it locked.
    let lease = open(".download.lock", RegularFileAccess::Write)?;
    if let Some((_, lease)) = &lease {
        match lock(lease, libc::LOCK_EX | libc::LOCK_NB) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(()),
            Err(error) => return Err(error),
        }
    }
    let mut saved = false;
    for suffix in [".download", ".digest"] {
        let artifact = ReceiveNamespace::artifact_name(suffix)?;
        saved |= unix_optional_fstatat_no_follow(artifacts.as_raw_fd(), &artifact)?.is_some();
    }
    // A saved artifact is kept for its destination file, whose next transfer resumes or discards it.
    if saved && !is_orphaned(&artifacts, child)? { return Ok(()); }
    for suffix in [".download", ".digest", ".digest.tmp", ".download.lock"] {
        if let Some((artifact, file)) = open(suffix, RegularFileAccess::Read)? {
            remove_recv_child_at(&artifacts, &artifact, &file)?;
        }
    }
    sync_recv_directory(&artifacts)?;
    retire_artifacts(container, child, &artifacts)
}

/// Removes the container once it holds nothing that is live or resumable. The caller holds its lock.
fn retire_container(anchor: &File, container: &File) -> io::Result<()> {
    let container_name = container_name()?;
    // As for the artifacts: after a failed barrier the name may belong to a successor.
    if !names(anchor, &container_name, container)? { return sync_recv_directory(anchor); }
    let mark = name(CONTAINER_MARK)?;
    for child in entries(container)? {
        if child == mark { continue; }
        if let Err(error) = retire_abandoned(container, &child) {
            // Another transfer's leftovers stay where they are and cannot fail this one.
            log::warn!("cannot retire abandoned receive staging {}: {error}", child.to_string_lossy());
        }
    }
    if entries(container)?.iter().any(|entry| *entry != mark) { return Ok(()); }
    if !is_protected(anchor)? {
        return Err(refused("receive staging remains because other users can now change its parent"));
    }
    if !remove_spent(anchor, &container_name, container, CONTAINER_MARK)? { return Ok(()); }
    sync_recv_directory(anchor)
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
    container: File,
    child: CString,
    // Files can be renamed from the artifacts directory into the destination.
    local: bool,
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
        if let Some(existing) = Self::find(&destination, final_name)? { return Ok(existing); }
        Self::create(&destination, final_name)?.ok_or_else(|| refused(
            "no directory that is protected from other users can hold receive staging"))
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
            let Some(container) = open_container(&anchor, false)? else { return Ok(None) };
            let child = child_name(&anchor, destination, final_name)?;
            let artifacts = match directory_at(&container, &child) {
                Ok(artifacts) => artifacts,
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(error),
            };
            require_private(&artifacts)?;
            Ok(Some(Self { destination: destination.try_clone()?, artifacts, anchor, container,
                child, local }))
        })
    }

    fn create(destination: &File, final_name: &CStr) -> io::Result<Option<Self>> {
        visit_anchors(destination, |anchor, local| {
            let Some(container) = open_container(&anchor, true)? else { return Ok(None) };
            let child = child_name(&anchor, destination, final_name)?;
            let enrolled = (|| -> io::Result<_> {
                sync_recv_directory(&anchor)?;
                mark_container(&container)?;
                let artifacts = private_child(&container, &child)?;
                if local && !is_same(&anchor, destination)? {
                    record_destination(destination, &artifacts)?;
                }
                Ok((artifacts, destination.try_clone()?))
            })();
            match enrolled {
                Ok((artifacts, destination)) => Ok(Some(Self { destination, artifacts, anchor,
                    container, child, local })),
                Err(error) => {
                    // Creation may have succeeded before a later step failed.
                    let cleanup = (|| -> io::Result<()> {
                        match directory_at(&container, &child) {
                            Ok(artifacts) => retire_artifacts(&container, &child, &artifacts)?,
                            Err(error) if error.kind() == io::ErrorKind::NotFound =>
                                sync_recv_directory(&container)?,
                            Err(error) => return Err(error),
                        }
                        retire_container(&anchor, &container)
                    })();
                    Err(after_cleanup(error, cleanup, "receive file namespace"))
                }
            }
        })
    }

    pub(super) fn complete_enrollment(&self) -> io::Result<()> {
        lock(&self.container, libc::LOCK_UN)
    }

    pub(super) fn retire_digest_preparation(&self) -> io::Result<()> {
        retire_private_temporary(&self.artifacts, &Self::artifact_name(".digest.tmp")?)
    }

    /// Creates the payload of a transfer that is staged outside its destination. The destination's
    /// own filesystem creates it, so that it takes the group, ACL, label and quota that belong
    /// there. The flag tells whether it also has its name in the artifacts directory; without one
    /// it can neither be resumed nor replace a file. `None` leaves the creation there to the caller.
    pub(super) fn create_payload(&self, final_name: &CStr) -> io::Result<Option<(File, bool)>> {
        if is_same(&self.anchor, &self.destination)? { return Ok(None); }
        let current = name(".")?;
        let fd = unsafe {
            libc::openat(self.destination.as_raw_fd(), current.as_ptr(),
                libc::O_TMPFILE | libc::O_RDWR | libc::O_CLOEXEC, 0o600 as libc::c_uint)
        };
        if fd < 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(libc::EOPNOTSUPP) { return Err(error); }
            if self.local { return Ok(None); }
            return Err(io::Error::new(io::ErrorKind::Unsupported,
                "files cannot be received safely here, because this directory cannot hold private \
                 staging and its filesystem does not support unnamed files"));
        }
        let payload = unsafe { File::from_raw_fd(fd) };
        if self.local {
            let staged = Self::artifact_name(".download")?;
            match link_file(&payload, &self.artifacts, &staged) {
                Ok(()) => {
                    if let Err(error) = ReceiveOwnedArtifact::Payload.validate(&payload) {
                        let cleanup = remove_recv_child_at(&self.artifacts, &staged, &payload)
                            .and_then(|()| sync_recv_directory(&self.artifacts));
                        return Err(after_cleanup(error, cleanup, "receive payload"));
                    }
                    return Ok(Some((payload, true)));
                }
                // Project quotas and encryption policies can separate directories of one mount.
                Err(error) if error.raw_os_error() == Some(libc::EXDEV) => {}
                Err(error) => return Err(error),
            }
        }
        if unix_optional_fstatat_no_follow(self.destination.as_raw_fd(), final_name)?.is_some() {
            return Err(cannot_replace());
        }
        validate_unnamed_payload(&payload)?;
        Ok(Some((payload, false)))
    }

    pub(super) fn publish_unnamed(&self, payload: &File, final_name: &CStr) -> io::Result<()> {
        match link_file(payload, &self.destination, final_name) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Err(cannot_replace()),
            result => result,
        }
    }

    pub(super) fn retire(&self, remove_lease: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
        lock(&self.container, libc::LOCK_EX)?;
        let result = (|| {
            remove_lease()?;
            retire_artifacts(&self.container, &self.child, &self.artifacts)?;
            retire_container(&self.anchor, &self.container)
        })();
        let released = lock(&self.container, libc::LOCK_UN);
        match (result, released) {
            (Ok(()), result) | (result, Ok(())) => result,
            (Err(error), Err(release)) => Err(io::Error::new(error.kind(),
                format!("{error}; receive container lock release failed: {release}"))),
        }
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
        directory.join(container_name().unwrap().to_str().unwrap())
    }

    fn path_of(file: &File) -> PathBuf {
        std::fs::read_link(format!("/proc/thread-self/fd/{}", file.as_raw_fd())).unwrap()
    }

    fn private_file(path: &Path, bytes: &[u8]) {
        OpenOptions::new().write(true).create_new(true).mode(0o600).open(path).unwrap()
            .write_all(bytes).unwrap();
    }

    fn receive(path: &Path, bytes: &[u8]) {
        let (mut stream, mut claim) =
            ReceiveWriteClaim::start_new(path.to_owned(), FileDigest::default()).unwrap();
        stream.write_all(bytes).unwrap();
        claim.finish(bytes.len() as u64, 31).unwrap();
        assert_eq!(std::fs::read(path).unwrap(), bytes);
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
                let resume = claim.digest_file.as_ref().unwrap().try_clone().unwrap();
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
        assert_eq!(claim._lease.namespace.container.metadata().unwrap().nlink(), 0);
        assert!(!claim._lease.retired);

        // A new transfer may already own the old container name. Retrying the
        // predecessor must sync its parent without removing that successor.
        let (mut next_stream, next) = ReceiveWriteClaim::start_new(target.clone(), digest).unwrap();
        next_stream.write_all(b"successor").unwrap();
        let retry = claim.retire();
        let repeated_failure = retry.as_ref().err().and_then(|error| error.raw_os_error()) == Some(libc::EBADF);
        let still_pending = !claim._lease.retired;
        let successor_preserved = names(&original, &container_name().unwrap(),
            &next._lease.namespace.container).unwrap()
            && names(&next._lease.namespace.container, &next._lease.namespace.child,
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
                if let Some((_, claim)) = &live {
                    assert_eq!(claim.download_file.metadata().unwrap().len(), 3);
                }
            }
            set_mode(&root, 0o700);
            if let Some((_, claim)) = &mut live {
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
            assert!(first.digest_file.is_some() && second.digest_file.is_some());
            let generation = first._lease.namespace.container.try_clone().unwrap();
            let payload = first.download_file.metadata().unwrap();
            assert_eq!(payload.gid(), std::fs::metadata(&root).unwrap().gid());
            one.write_all(b"one").unwrap();
            first.finish(3, 31).unwrap();
            let published = std::fs::metadata(root.join("one")).unwrap();
            assert_eq!((published.ino(), published.mode() & 0o7777, published.nlink()), (payload.ino(), 0o600, 1));
            let shared_preserved = generation.metadata().unwrap().nlink() != 0;

            let (mut three, mut third) = ReceiveWriteClaim::start_new(root.join("three"), FileDigest::default()).unwrap();
            let contender_shared = is_same(&generation, &third._lease.namespace.container).unwrap();
            three.write_all(b"three").unwrap();
            third.finish(5, 33).unwrap();
            let remaining_preserved = generation.metadata().unwrap().nlink() != 0;
            two.write_all(b"two").unwrap();
            second.finish(3, 32).unwrap();
            // Completed claim objects and an old descriptor remain alive deliberately.
            let last_retired = generation.metadata().unwrap().nlink() == 0;

            let (mut four, mut fourth) = ReceiveWriteClaim::start_new(root.join("four"), FileDigest::default()).unwrap();
            let replacement = fourth._lease.namespace.container.try_clone().unwrap();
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
            let gone = outer.join("gone");
            std::fs::create_dir(&gone).unwrap();
            set_mode(&gone, mode);
            for target in [root.join("resumed"), gone.join("lost")] {
                let (mut stream, mut claim) = ReceiveWriteClaim::start_new(target, digest).unwrap();
                stream.write_all(b"abc").unwrap();
                claim.cleanup_on_drop = ReceiveClaimCleanup::None;
            }
            std::fs::remove_dir_all(&gone).unwrap();
            let (mut stream, mut claim) =
                ReceiveWriteClaim::prepare_resume(root.join("resumed"), digest, 6, 3).unwrap();
            let generation = claim._lease.namespace.container.try_clone().unwrap();
            stream.write_all(b"def").unwrap();
            claim.finish(6, 17).unwrap();
            assert_eq!(std::fs::read(root.join("resumed")).unwrap(), b"abcdef");
            assert_eq!(generation.metadata().unwrap().nlink(), 0);
            assert_eq!(count(&root), 5);
            drop((stream, claim, generation, replacement));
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
                std::fs::read(container.join("foreign")).unwrap() == b"preserve" && count(&held) == 0
            } else { !container.exists() && count(&root) == 1 };
            drop((stream, probe));
            std::fs::remove_dir_all(&root).unwrap();
            println!("RECEIVE_GENERATION_ERROR=observed phase={phase} refusal={refusal} exclusion_released={released} retry_retired={recovered} final_bytes=exact fixture=retired");
            assert!(released && recovered);
        }
    }

    #[test]
    fn setup_recovers_only_private_identity_prefixes() {
        let _home = HOME_STAGING.lock().unwrap();
        // Every prefix of an enrollment that a process can leave behind is retired by the next
        // transfer. Anything that is not private to this user, unknown or resumable stays.
        for case in ["container", "artifacts", "lease", "digest", "saved", "unknown",
            "unrelated", "shared", "file", "symlink"] {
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
            if matches!(case, "artifacts" | "lease" | "digest" | "saved" | "unknown" | "unrelated") {
                std::fs::create_dir(&artifacts).unwrap();
                set_mode(&artifacts, 0o700);
                // The mark is durable before anything else is in the container.
                if case != "unrelated" { private_file(&container.join(CONTAINER_MARK), b""); }
            }
            if matches!(case, "lease" | "digest" | "saved") {
                private_file(&artifacts.join("claim.download.lock"), b"");
            }
            match case {
                "digest" => private_file(&artifacts.join("resume.digest.tmp"), b"{"),
                "saved" => private_file(&artifacts.join("payload.download"), b"partial"),
                "unknown" => private_file(&artifacts.join("foreign"), b"unrelated"),
                _ => {}
            }
            let recovered = matches!(case, "container" | "artifacts" | "lease" | "digest");
            let identity = || std::fs::symlink_metadata(&container).ok()
                .map(|m| (m.ino(), m.mode(), m.len()));
            let before = identity();
            receive(&root.join("incoming"), b"exact");
            if recovered {
                assert!(!container.exists(), "staging survived its owner: {case}");
                assert_eq!(count(&root), 1);
            } else {
                assert_eq!(identity().map(|m| (m.0, m.1)), before.map(|m| (m.0, m.1)));
                match case {
                    "saved" => assert_eq!(std::fs::read(artifacts.join("payload.download")).unwrap(), b"partial"),
                    "unknown" => assert_eq!(std::fs::read(artifacts.join("foreign")).unwrap(), b"unrelated"),
                    // Without the mark even an empty directory in it is not taken for staging.
                    "unrelated" => assert_eq!((count(&container), count(&artifacts)), (1, 0)),
                    "shared" => assert_eq!(count(&container), 0),
                    "file" => assert_eq!(std::fs::read(&container).unwrap(), b"unrelated"),
                    _ => assert_eq!(count(&outside), 0),
                }
            }
            std::fs::remove_dir_all(&root).unwrap();
        }
    }
}
