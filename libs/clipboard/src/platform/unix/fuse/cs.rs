//! fuse server implement
//! we use fuse to provide file readers, warping data transfer to file interfaces
//!
//! # Name encoding
//!
//! There are different collection of characters forbidden in file names on different platforms:
//! - windows: `\/:*?"<>|`
//! - macos: `:/`
//! - linux: `/`
//!
//! what makes it troublesome is windows also used '\' as path separator.
//!
//! For now, we transfer all file names with windows separators, UTF-16 encoded.
//! *Need a way to transfer file names with '\' safely*.
//! Maybe we can use URL encoded file names and '/' separators as a new standard, while keep the support to old schemes.
//!
//! # Note
//! - all files on FS should be read only, and mark the owner to be the current user
//! - any write operations, hard links, and symbolic links on the FS should be denied

use std::{
    collections::{BTreeMap, HashMap},
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
        mpsc::{Receiver, SyncSender, TrySendError},
        Arc,
    },
    time::{Duration, Instant, SystemTime},
};

use fuser::{ReplyDirectory, FUSE_ROOT_ID};
use hbb_common::{give_back::GiveBack, log};
use parking_lot::{Condvar, Mutex};

use crate::{
    platform::unix::{
        filetype::{FileDescription, FileType, Inode, MAX_NAME_LEN, PERM_RWX},
        BLOCK_SIZE,
    },
    read_ahead::{Found, ReadAhead, Request},
    send_data, ClipboardFile, CliprdrError,
};

// A stream ID is never reused, including across reads and FUSE context replacement.
static FUSE_STREAM_ID: AtomicU32 = AtomicU32::new(0);

fn allocate_fuse_stream_id(counter: &AtomicU32) -> Result<i32, CliprdrError> {
    counter
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
        .map(|id| (id + 1) as i32)
        .map_err(|_| CliprdrError::ClipboardInternalError)
}

#[derive(Debug, Clone)]
pub(crate) struct FuseFileContentResponse {
    pub conn_id: i32,
    pub clip: ClipboardFile,
}

#[derive(Debug, Clone, Copy, Eq, Hash, PartialEq)]
struct FuseFileContentResponseKey {
    conn_id: i32,
    stream_id: i32,
}

#[derive(Debug)]
struct FuseFileContentResponseRoute {
    key: FuseFileContentResponseKey,
    tx: SyncSender<ClipboardFile>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct FuseFileContentResponseRouter {
    route: Arc<Mutex<Option<FuseFileContentResponseRoute>>>,
    ahead: Arc<FilesAhead>,
}

/// Small files that were asked for before the program reads them. The connection brings the answers while the server of
/// the mount waits.
#[derive(Debug, Default)]
struct FilesAhead {
    /// With the connection that has the files.
    files: Mutex<Option<(i32, ReadAhead)>>,
    has_come: Condvar,
}

impl FilesAhead {
    fn begin(&self, files: &[FileDescription]) {
        let sizes = files.iter().map(|file| (file.kind == FileType::File).then_some(file.size)).collect();
        *self.files.lock() = files.first().map(|file| (file.conn_id, ReadAhead::new(sizes)));
    }

    /// What is known of the file, and what to ask for now.
    fn read(&self, conn_id: i32, index: i32, offset: u64, length: u64) -> (Found, Vec<Request>) {
        let mut files = self.files.lock();
        let Some((_, files)) = files.as_mut().filter(|(owner, _)| *owner == conn_id) else {
            return (Found::Nothing, Vec::new());
        };
        let now = Instant::now();
        let found = files.read(index, offset, length, now);
        let end = offset.saturating_add(length);
        (found, files.next_requests(end, now, || allocate_fuse_stream_id(&FUSE_STREAM_ID).ok()))
    }

    /// Returns whether it is the answer to one of these requests.
    fn take(&self, response: &mut FuseFileContentResponse) -> bool {
        let ClipboardFile::FileContentsResponse { msg_flags, stream_id, requested_data } = &mut response.clip else {
            return false;
        };
        let mut files = self.files.lock();
        let Some((_, files)) = files.as_mut().filter(|(owner, _)| *owner == response.conn_id) else { return false };
        // Only the owner of the request takes the content.
        if !files.has_asked(*stream_id) { return false; }
        let content = (*msg_flags == 1).then(|| std::mem::take(requested_data));
        files.take(*stream_id, content, Instant::now());
        self.has_come.notify_all();
        true
    }

    /// Waits for a file that is on the way. Without one, it has to be asked for again.
    fn wait(&self, conn_id: i32, index: i32, offset: u64, length: u64, timeout: Duration) -> std::io::Result<Option<Vec<u8>>> {
        let until = Instant::now() + timeout;
        let mut files = self.files.lock();
        loop {
            let Some((_, ahead)) = files.as_mut().filter(|(owner, _)| *owner == conn_id) else { return Ok(None) };
            match ahead.read(index, offset, length, Instant::now()) {
                Found::Content(content) => return Ok(Some(content)),
                Found::Nothing => return Ok(None),
                Found::OnTheWay => {}
            }
            if self.has_come.wait_until(&mut files, until).timed_out() {
                if let Some((_, ahead)) = files.as_mut() { ahead.give_up(); }
                return Err(std::io::ErrorKind::TimedOut.into());
            }
        }
    }

    fn give_up(&self) {
        if let Some((_, files)) = self.files.lock().as_mut() { files.give_up(); }
    }
}

#[derive(Debug)]
struct FuseFileContentResponseGuard {
    router: FuseFileContentResponseRouter,
    key: FuseFileContentResponseKey,
}

impl FuseFileContentResponse {
    fn key(&self) -> Result<FuseFileContentResponseKey, CliprdrError> {
        match &self.clip {
            ClipboardFile::FileContentsResponse { stream_id, .. } => {
                Ok(FuseFileContentResponseKey {
                    conn_id: self.conn_id,
                    stream_id: *stream_id,
                })
            }
            _ => Err(CliprdrError::InvalidRequest {
                description: "non file-content response routed to FUSE".to_owned(),
            }),
        }
    }
}

impl FuseFileContentResponseRouter {
    fn register(
        &self,
        conn_id: i32,
    ) -> Result<(i32, Receiver<ClipboardFile>, FuseFileContentResponseGuard), CliprdrError> {
        let mut route = self.route.lock();
        if route.is_some() {
            return Err(CliprdrError::ClipboardOccupied);
        }
        let stream_id = allocate_fuse_stream_id(&FUSE_STREAM_ID)?;
        let key = FuseFileContentResponseKey { conn_id, stream_id };
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        *route = Some(FuseFileContentResponseRoute { key, tx });
        Ok((
            stream_id,
            rx,
            FuseFileContentResponseGuard {
                router: self.clone(),
                key,
            },
        ))
    }

    pub(crate) fn dispatch(&self, mut response: FuseFileContentResponse) -> Result<(), CliprdrError> {
        let key = response.key()?;
        if self.ahead.take(&mut response) {
            return Ok(());
        }
        let route = {
            let mut active = self.route.lock();
            match active.as_ref() {
                Some(route) if route.key == key => active.take(),
                _ => None,
            }
        };
        let Some(route) = route else {
            log::debug!("dropping FUSE file-content response without an active read route");
            return Ok(());
        };

        route.tx.try_send(response.clip).map_err(|e| match e {
            TrySendError::Full(_) => {
                log::warn!("FUSE file-content response queue is full; dropping peer response");
                CliprdrError::ClipboardOccupied
            }
            TrySendError::Disconnected(_) => {
                log::error!("failed to send file contents response to fuse: channel closed");
                CliprdrError::ClipboardInternalError
            }
        })
    }

    fn unregister(&self, key: FuseFileContentResponseKey) {
        let mut route = self.route.lock();
        if route.as_ref().map(|route| route.key) == Some(key) {
            route.take();
        }
    }

    #[cfg(test)]
    fn active_route_count(&self) -> usize {
        self.route.lock().is_some() as usize
    }
}

impl Drop for FuseFileContentResponseGuard {
    fn drop(&mut self) {
        self.router.unregister(self.key);
    }
}

impl From<FileType> for fuser::FileType {
    fn from(value: FileType) -> Self {
        match value {
            FileType::File => Self::RegularFile,
            FileType::Directory => Self::Directory,
            FileType::Symlink => Self::Symlink,
        }
    }
}

/// fuse client
/// this is a proxy to the fuse server
#[derive(Debug)]
pub struct FuseClient {
    server: Arc<Mutex<FuseServer>>,
}

impl fuser::Filesystem for FuseClient {
    fn init(
        &mut self,
        req: &fuser::Request<'_>,
        config: &mut fuser::KernelConfig,
    ) -> Result<(), libc::c_int> {
        let mut server = self.server.lock();
        server.init(req, config)
    }

    fn lookup(
        &mut self,
        req: &fuser::Request<'_>,
        parent: u64,
        name: &std::ffi::OsStr,
        reply: fuser::ReplyEntry,
    ) {
        let mut server = self.server.lock();
        server.lookup(req, parent, name, reply)
    }

    fn opendir(&mut self, req: &fuser::Request<'_>, ino: u64, flags: i32, reply: fuser::ReplyOpen) {
        let mut server = self.server.lock();
        server.opendir(req, ino, flags, reply)
    }

    fn readdir(
        &mut self,
        req: &fuser::Request<'_>,
        ino: u64,
        fh: u64,
        offset: i64,
        reply: fuser::ReplyDirectory,
    ) {
        let mut server = self.server.lock();
        server.readdir(req, ino, fh, offset, reply)
    }

    fn releasedir(
        &mut self,
        req: &fuser::Request<'_>,
        ino: u64,
        fh: u64,
        _flags: i32,
        reply: fuser::ReplyEmpty,
    ) {
        let mut server = self.server.lock();
        server.releasedir(req, ino, fh, _flags, reply)
    }

    fn open(&mut self, req: &fuser::Request<'_>, ino: u64, flags: i32, reply: fuser::ReplyOpen) {
        let mut server = self.server.lock();
        server.open(req, ino, flags, reply)
    }

    fn read(
        &mut self,
        req: &fuser::Request<'_>,
        ino: u64,
        fh: u64,
        offset: i64,
        size: u32,
        flags: i32,
        lock_owner: Option<u64>,
        reply: fuser::ReplyData,
    ) {
        let mut server = self.server.lock();
        server.read(req, ino, fh, offset, size, flags, lock_owner, reply)
    }

    fn release(
        &mut self,
        req: &fuser::Request<'_>,
        ino: u64,
        fh: u64,
        _flags: i32,
        _lock_owner: Option<u64>,
        _flush: bool,
        reply: fuser::ReplyEmpty,
    ) {
        let mut server = self.server.lock();
        server.release(req, ino, fh, _flags, _lock_owner, _flush, reply)
    }

    fn getattr(
        &mut self,
        req: &fuser::Request<'_>,
        ino: u64,
        fh: Option<u64>,
        reply: fuser::ReplyAttr,
    ) {
        let mut server = self.server.lock();
        server.getattr(req, ino, fh, reply)
    }

    fn statfs(&mut self, req: &fuser::Request<'_>, ino: u64, reply: fuser::ReplyStatfs) {
        let mut server = self.server.lock();
        server.statfs(req, ino, reply)
    }
}

/// fuse server
/// provides a read-only file system
#[derive(Debug)]
pub(crate) struct FuseServer {
    generation: AtomicU64,
    files: Vec<FuseNode>,
    _give_back: GiveBack,
    // file handle counter
    file_handle_counter: AtomicU64,
    // timeout
    timeout: Duration,
    // active file-read response routes
    response_router: FuseFileContentResponseRouter,
}

impl FuseServer {
    /// create a new fuse server
    pub fn new(timeout: Duration) -> (Self, FuseFileContentResponseRouter) {
        let response_router = FuseFileContentResponseRouter::default();
        (
            Self {
                generation: AtomicU64::new(0),
                files: Vec::new(),
                _give_back: GiveBack::default(),
                file_handle_counter: AtomicU64::new(0),
                timeout,
                response_router: response_router.clone(),
            },
            response_router,
        )
    }

    pub fn client(server: Arc<Mutex<Self>>) -> FuseClient {
        FuseClient { server }
    }
}

impl FuseServer {
    pub fn load_file_list(&mut self, files: Vec<FileDescription>) -> Result<(), CliprdrError> {
        self.response_router.ahead.begin(&files);
        let tree = FuseNode::build_tree(files)?;
        let give_back = GiveBack::after(tree.len());
        self.files = tree;
        // After the former list, not before it.
        self._give_back = give_back;
        self.generation.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
}

impl fuser::Filesystem for FuseServer {
    fn init(
        &mut self,
        _req: &fuser::Request<'_>,
        _config: &mut fuser::KernelConfig,
    ) -> Result<(), libc::c_int> {
        if self.files.is_empty() {
            // create a root file
            let root = FuseNode::new_root();
            self.files.push(root);
        }
        Ok(())
    }

    fn lookup(
        &mut self,
        _req: &fuser::Request<'_>,
        parent: u64,
        name: &std::ffi::OsStr,
        reply: fuser::ReplyEntry,
    ) {
        if name.len() > MAX_NAME_LEN {
            log::debug!("fuse: name too long");
            reply.error(libc::ENAMETOOLONG);
            return;
        }

        let entries = &self.files;

        let generation = self.generation.load(Ordering::Relaxed);

        let parent_entry = match entries.get(parent as usize - 1) {
            Some(f) => f,
            None => {
                log::error!("fuse: parent not found");
                reply.error(libc::ENOENT);
                return;
            }
        };

        if parent_entry.attributes.kind != FileType::Directory {
            log::error!("fuse: parent is not a directory");
            reply.error(libc::ENOTDIR);
            return;
        }

        if let Some(child) = parent_entry.child(name, entries) {
            let ttl = std::time::Duration::new(0, 0);
            reply.entry(&ttl, &(&child.attributes).into(), generation);
            log::debug!("fuse: found child");
            return;
        }
        // error
        reply.error(libc::ENOENT);
        log::debug!("fuse: child not found");
    }

    fn opendir(
        &mut self,
        _req: &fuser::Request<'_>,
        ino: u64,
        _flags: i32,
        reply: fuser::ReplyOpen,
    ) {
        let files = &self.files;
        let Some(entry) = files.get(ino as usize - 1) else {
            reply.error(libc::ENOENT);
            log::error!("fuse: opendir: entry not found");
            return;
        };
        if entry.attributes.kind != FileType::Directory {
            reply.error(libc::ENOTDIR);
            log::error!("fuse: opendir: entry is not a directory");
            return;
        }
        // in gc, deny open
        if entry.marked() {
            log::error!("fuse: opendir: entry is in gc");
            reply.error(libc::EBUSY);
            return;
        }

        let fh = self.alloc_fd();
        entry.add_handler(fh);
        reply.opened(fh, 0);
    }

    fn readdir(
        &mut self,
        _req: &fuser::Request<'_>,
        ino: u64,
        fh: u64,
        offset: i64,
        mut reply: ReplyDirectory,
    ) {
        let files = &self.files;
        let Some(entry) = files.get(ino as usize - 1) else {
            reply.error(libc::ENOENT);
            log::error!("fuse: readdir: entry not found");
            return;
        };
        if !entry.have_handler(fh) {
            reply.error(libc::EBADF);
            log::error!("fuse: readdir: entry has no such handler");
            return;
        }
        if entry.attributes.kind != FileType::Directory {
            reply.error(libc::ENOTDIR);
            log::error!("fuse: readdir: entry is not a directory");
            return;
        }

        for (next, inode, kind, name) in entry.list(files, offset as usize) {
            if reply.add(inode, next as i64, kind.into(), name) {
                break;
            }
        }

        reply.ok();
    }

    fn releasedir(
        &mut self,
        _req: &fuser::Request<'_>,
        ino: u64,
        fh: u64,
        _flags: i32,
        reply: fuser::ReplyEmpty,
    ) {
        let files = &self.files;
        let Some(entry) = files.get(ino as usize - 1) else {
            reply.error(libc::ENOENT);
            log::error!("fuse: releasedir: entry not found");
            return;
        };
        if entry.attributes.kind != FileType::Directory {
            reply.error(libc::ENOTDIR);
            log::error!("fuse: releasedir: entry is not a directory");
            return;
        }
        if !entry.have_handler(fh) {
            reply.error(libc::EBADF);
            log::error!("fuse: releasedir: entry has no such handler");
            return;
        }

        let _ = entry.unregister_handler(fh);
        reply.ok();
    }

    fn open(&mut self, _req: &fuser::Request<'_>, ino: u64, _flags: i32, reply: fuser::ReplyOpen) {
        let files = &self.files;
        let Some(entry) = files.get(ino as usize - 1) else {
            reply.error(libc::ENOENT);
            log::error!("fuse: open: entry not found");
            return;
        };

        // todo: support link file
        if entry.attributes.kind != FileType::File {
            reply.error(libc::ENFILE);
            log::error!("fuse: open: entry is not a file");
            return;
        }

        // check gc
        if entry.marked() {
            reply.error(libc::EBUSY);
            log::error!("fuse: open: entry is in gc");
            return;
        }

        let fh = self.alloc_fd();
        entry.add_handler(fh);
        reply.opened(fh, 0);
    }

    fn read(
        &mut self,
        _req: &fuser::Request<'_>,
        ino: u64,
        fh: u64,
        offset: i64,
        size: u32,
        _flags: i32,
        _lock_owner: Option<u64>,
        reply: fuser::ReplyData,
    ) {
        let files = &self.files;
        let Some(entry) = files.get(ino as usize - 1) else {
            reply.error(libc::ENOENT);
            log::error!("fuse: read: entry not found");
            return;
        };
        if !entry.have_handler(fh) {
            reply.error(libc::EBADF);
            log::error!("fuse: read: entry has no such handler");
            return;
        }
        if entry.attributes.kind != FileType::File {
            reply.error(libc::ENFILE);
            log::error!("fuse: read: entry is not a file");
            return;
        }

        if entry.marked() {
            reply.error(libc::EBUSY);
            log::error!("fuse: read: entry is in gc");
            return;
        }

        let bytes = match self.read_node(entry, offset, size) {
            Ok(b) => b,
            Err(e) => {
                log::error!("failed to read entry: {:?}", e);
                reply.error(libc::EIO);
                return;
            }
        };

        reply.data(bytes.as_slice());
    }

    fn release(
        &mut self,
        _req: &fuser::Request<'_>,
        ino: u64,
        fh: u64,
        _flags: i32,
        _lock_owner: Option<u64>,
        _flush: bool,
        reply: fuser::ReplyEmpty,
    ) {
        let files = &self.files;
        let Some(entry) = files.get(ino as usize - 1) else {
            reply.error(libc::ENOENT);
            log::error!("fuse: release: entry not found");
            return;
        };

        if entry.unregister_handler(fh).is_err() {
            reply.error(libc::EBADF);
            log::error!("fuse: release: entry has no such handler");
            return;
        }
        reply.ok();
    }

    fn getattr(
        &mut self,
        _req: &fuser::Request<'_>,
        ino: u64,
        _fh: Option<u64>,
        reply: fuser::ReplyAttr,
    ) {
        let files = &self.files;
        let Some(entry) = files.get(ino as usize - 1) else {
            reply.error(libc::ENOENT);
            log::error!("fuse: getattr: entry not found");
            return;
        };

        let attr = (&entry.attributes).into();
        reply.attr(&std::time::Duration::default(), &attr)
    }

    fn statfs(&mut self, _req: &fuser::Request<'_>, _ino: u64, reply: fuser::ReplyStatfs) {
        let mut blocks = 0;
        for file in self.files.iter() {
            blocks += file.attributes.size / (BLOCK_SIZE as u64)
                + (file.attributes.size % (BLOCK_SIZE as u64) != 0) as u64;
        }
        reply.statfs(blocks, 0, 0, 0, 0, BLOCK_SIZE, 512, BLOCK_SIZE)
    }
}

impl FuseServer {
    // get files and directory path right in root of FUSE fs
    pub fn list_root(&self) -> Vec<PathBuf> {
        let files = &self.files;
        let children = &files[0].children;
        let mut paths = Vec::with_capacity(children.len());
        for inode in children.iter().copied() {
            let idx = inode as usize - 1;
            paths.push(PathBuf::from(&files[idx].name));
        }
        paths
    }

    /// allocate a new file descriptor
    fn alloc_fd(&self) -> u64 {
        self.file_handle_counter.fetch_add(1, Ordering::Relaxed)
    }

    fn read_node(
        &self,
        node: &FuseNode,
        offset: i64,
        size: u32,
    ) -> Result<Vec<u8>, std::io::Error> {
        let (n_position_high, n_position_low) =
            ((offset >> 32) as i32, (offset & (u32::MAX as i64)) as i32);
        let ahead = &self.response_router.ahead;
        let (index, start, length) = (node.index as i32, offset as u64, u64::from(size));
        let (found, requests) = ahead.read(node.conn_id, index, start, length);
        let ask_ahead = || {
            for Request { index, length, stream_id } in requests {
                let request = ClipboardFile::FileContentsRequest {
                    stream_id,
                    list_index: index,
                    dw_flags: 2,
                    n_position_low: 0,
                    n_position_high: 0,
                    cb_requested: length,
                    have_clip_data_id: false,
                    clip_data_id: 0,
                };
                if let Err(error) = send_data(node.conn_id, request) {
                    log::debug!("cannot ask for the next files of a paste: {error}");
                    return ahead.give_up();
                }
            }
        };
        let ask_ahead = match found {
            Found::Content(content) => {
                ask_ahead();
                return Ok(content);
            }
            Found::OnTheWay => {
                ask_ahead();
                if let Some(content) = ahead.wait(node.conn_id, index, start, length, self.timeout)? {
                    return Ok(content);
                }
                None
            }
            // Its own request goes first.
            Found::Nothing => Some(ask_ahead),
        };
        let (stream_id, rx, _response_route) = self
            .response_router
            .register(node.conn_id)
            .map_err(|e| {
                log::error!("failed to register file-content response route: {:?}", e);
                std::io::Error::new(std::io::ErrorKind::Other, e)
            })?;
        let request = ClipboardFile::FileContentsRequest {
            stream_id,
            list_index: node.index as i32,
            dw_flags: 2,
            n_position_low,
            n_position_high,
            cb_requested: size as i32,
            have_clip_data_id: false,
            clip_data_id: 0,
        };
        send_data(node.conn_id, request).map_err(|e| {
            log::error!("failed to send file-content request: {:?}", e);
            std::io::Error::new(std::io::ErrorKind::Other, e)
        })?;
        if let Some(ask_ahead) = ask_ahead { ask_ahead(); }
        let reply = rx.recv_timeout(self.timeout).map_err(|e| {
            log::error!("failed to receive file-content response: {:?}", e);
            std::io::Error::new(std::io::ErrorKind::TimedOut, e)
        })?;

        match reply {
            ClipboardFile::FileContentsResponse {
                msg_flags,
                stream_id: response_stream_id,
                requested_data,
            } => {
                if response_stream_id != stream_id || !matches!(msg_flags, 1 | 2) {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "invalid file-content response",
                    ));
                }
                if msg_flags == 2 {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::Other,
                        "file-content request failed",
                    ));
                }
                if requested_data.len() > size as usize {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "file-content response exceeds requested size",
                    ));
                }
                Ok(requested_data)
            }
            _ => Err(std::io::Error::new(
                std::io::ErrorKind::Other,
                "invalid reply",
            )),
        }
    }
}
/// a node in the FUSE file tree
#[derive(Debug)]
struct FuseNode {
    /// connection id
    pub conn_id: i32,

    /// file index in peer's file list
    /// NOTE:
    /// it is NOT the same as inode, this is the index in the file list
    pub index: usize,

    /// parent inode
    pub parent: Option<u64>,

    /// file name
    pub name: String,
    /// file attributes
    pub attributes: InodeAttributes,
    /// children inodes
    pub children: Vec<Inode>,
    /// The children by name. A copied folder can have tens of thousands.
    names: HashMap<String, Inode>,

    /// marked gc
    pub file_handlers: FileHandles,
}

impl FuseNode {
    pub fn from_description(inode: Inode, desc: FileDescription) -> Self {
        Self {
            conn_id: desc.conn_id,
            index: inode as usize - 2,
            name: desc
                .name
                .to_str()
                .map(|s| s.to_string())
                .unwrap_or_default(),
            parent: None,
            attributes: InodeAttributes::from_description(inode, desc),
            children: Vec::new(),
            names: HashMap::new(),
            file_handlers: FileHandles::new(),
        }
    }

    pub fn new_root() -> Self {
        Self {
            conn_id: 0,
            index: 0,
            name: String::from("/"),
            parent: None,
            attributes: InodeAttributes::new_root(),
            children: Vec::new(),
            names: HashMap::new(),
            file_handlers: FileHandles::new(),
        }
    }

    #[allow(unused)]
    pub fn is_file(&self) -> bool {
        self.attributes.kind == FileType::File
    }

    pub fn marked(&self) -> bool {
        self.file_handlers.marked()
    }

    pub fn add_handler(&self, fh: u64) {
        self.file_handlers.add_handler(fh)
    }

    pub fn unregister_handler(&self, fh: u64) -> Result<(), std::io::Error> {
        self.file_handlers.unregister(fh)
    }

    pub fn have_handler(&self, fh: u64) -> bool {
        self.file_handlers.have_handler(fh)
    }

    /// add a child inode
    fn add_child(&mut self, inode: Inode, name: &str) {
        self.children.push(inode);
        self.names.entry(name.to_owned()).or_insert(inode);
    }

    fn child<'a>(&self, name: &std::ffi::OsStr, nodes: &'a [FuseNode]) -> Option<&'a FuseNode> {
        let inode = self.names.get(name.to_str()?)?;
        nodes.get(*inode as usize - 1)
    }

    /// The entries of this directory from `offset` on. Each comes with the offset of the next one.
    fn list<'a>(
        &'a self,
        nodes: &'a [FuseNode],
        offset: usize,
    ) -> impl Iterator<Item = (usize, Inode, FileType, &'a str)> + 'a {
        let dots = [Some((self.attributes.inode, ".")), self.parent.map(|parent| (parent, ".."))];
        let dots: Vec<_> = dots.into_iter().flatten().collect();
        // A folder is listed in many small pieces, so none may begin at the start again.
        let children = &self.children[self.children.len().min(offset.saturating_sub(dots.len()))..];
        let first_child = offset.max(dots.len());
        let children = children.iter().enumerate().map(move |(index, inode)| {
            let child = &nodes[*inode as usize - 1];
            (first_child + index + 1, *inode, child.attributes.kind, child.name.as_str())
        });
        dots.into_iter()
            .enumerate()
            .skip(offset)
            .map(|(index, (inode, name))| (index + 1, inode, FileType::Directory, name))
            .chain(children)
    }

    /// calculate the file tree from a pre-ordered file list
    /// ## implement detail:
    /// - a new root entry will be prepended to the list
    /// - all file names will be trimed to the last component
    pub fn build_tree(files: Vec<FileDescription>) -> Result<Vec<Self>, CliprdrError> {
        // capacity set to file count + 1 (root)
        let mut tree_list = Vec::with_capacity(files.len() + 1);
        let root = Self::new_root();
        tree_list.push(root);

        // build the tree first
        // root map, name -> inode
        let mut sub_root_map = HashMap::new();
        sub_root_map.insert(Path::new("/").to_path_buf(), FUSE_ROOT_ID);
        sub_root_map.insert(Path::new("").to_path_buf(), FUSE_ROOT_ID);

        for file in files.into_iter() {
            let name = file.name.clone();

            let inode = tree_list.len() as u64 + FUSE_ROOT_ID;
            let parent_inode = match name.parent() {
                Some(parent) => sub_root_map.get(parent).copied().unwrap_or(FUSE_ROOT_ID),
                None => {
                    // parent should be root
                    FUSE_ROOT_ID
                }
            };
            let base_name = name.file_name().ok_or_else(|| {
                let err = std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("invalid file name {}", file.name.display()),
                );
                CliprdrError::FileError {
                    path: file.name.to_string_lossy().to_string(),
                    err,
                }
            })?;

            let mut desc = file.clone();

            if desc.kind == FileType::Directory {
                sub_root_map.insert(desc.name.clone(), inode);
            }

            desc.name = Path::new(base_name).to_path_buf();

            let mut fuse_node = FuseNode::from_description(inode, desc);
            fuse_node.parent = Some(parent_inode);
            tree_list[parent_inode as usize - 1].add_child(inode, &fuse_node.name);
            tree_list.push(fuse_node);
        }
        Ok(tree_list)
    }
}

#[derive(Debug, Clone)]
pub struct InodeAttributes {
    inode: Inode,
    size: u64,
    // file reference meta
    // should be the only mutable field in this struct
    last_accessed: std::time::SystemTime,
    last_modified: std::time::SystemTime,
    last_metadata_changed: std::time::SystemTime,
    creation_time: std::time::SystemTime,
    kind: FileType,
    perm: u16,

    // not implemented
    _xattrs: BTreeMap<Vec<u8>, Vec<u8>>,
}

impl InodeAttributes {
    pub fn new(inode: u64, size: u64, perm: u16, kind: FileType) -> Self {
        Self {
            inode,
            size,
            last_accessed: std::time::SystemTime::now(),
            last_modified: std::time::SystemTime::now(),
            last_metadata_changed: std::time::SystemTime::now(),
            creation_time: std::time::SystemTime::now(),
            kind,
            perm,
            _xattrs: BTreeMap::new(),
        }
    }

    pub fn from_description(inode: u64, desc: FileDescription) -> Self {
        Self {
            inode,
            size: desc.size,
            last_modified: desc.last_modified,
            last_metadata_changed: desc.last_metadata_changed,
            creation_time: desc.creation_time,
            last_accessed: SystemTime::now(),
            kind: desc.kind,
            perm: desc.perm,

            _xattrs: BTreeMap::new(),
        }
    }

    pub fn new_root() -> Self {
        Self::new(FUSE_ROOT_ID, 0, PERM_RWX, FileType::Directory)
    }

    pub fn access(&mut self) {
        self.last_accessed = std::time::SystemTime::now();
    }
}

impl From<&InodeAttributes> for fuser::FileAttr {
    fn from(value: &InodeAttributes) -> Self {
        let blocks = if value.size % BLOCK_SIZE as u64 == 0 {
            value.size / BLOCK_SIZE as u64
        } else {
            value.size / BLOCK_SIZE as u64 + 1
        };
        Self {
            ino: value.inode,
            size: value.size,
            blocks,
            atime: value.last_accessed,
            mtime: value.last_modified,
            ctime: value.last_metadata_changed,
            crtime: value.creation_time,
            kind: value.kind.into(),

            // read only
            perm: value.perm,

            nlink: 1,
            // set to current user
            uid: unsafe { libc::getuid() },
            // set to current user
            gid: unsafe { libc::getgid() },
            rdev: 0,
            blksize: BLOCK_SIZE,
            // todo: support macos flags
            flags: 0,
        }
    }
}

#[derive(Debug)]
struct FileHandles {
    waiter: Condvar,
    handlers: Mutex<Vec<u64>>,
    gc: AtomicBool,
}

impl FileHandles {
    pub fn new() -> Self {
        Self {
            waiter: Condvar::new(),
            // the vector in handlers is sorted, from small to big
            // prove:
            // - later allocated handler will be bigger than previous ones
            // - new handlers will append to the end of the vector
            // - dropping old handlers won't affect the ordering
            handlers: Mutex::new(Vec::new()),
            gc: AtomicBool::new(false),
        }
    }

    pub fn add_handler(&self, fh: u64) {
        if self.marked() {
            panic!("adding new handler to a marked ref counter");
        }
        self.handlers.lock().push(fh);
    }

    pub fn marked(&self) -> bool {
        self.gc.load(Ordering::Relaxed)
    }

    pub fn have_handler(&self, handler: u64) -> bool {
        let handlers = self.handlers.lock();
        handlers.binary_search(&handler).is_ok()
    }

    pub fn unregister(&self, handler: u64) -> Result<(), std::io::Error> {
        let mut handlers = self.handlers.lock();

        let Ok(idx) = handlers.binary_search(&handler) else {
            let e = std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid handler");
            return Err(e);
        };

        handlers.remove(idx);
        self.waiter.notify_all();
        Ok(())
    }
}

#[cfg(test)]
mod fuse_test {
    use super::*;

    // todo: more tests needed!
    fn desc_gen(name: &str, kind: FileType) -> FileDescription {
        desc_gen_for_conn(0, name, kind)
    }

    fn desc_gen_for_conn(conn_id: i32, name: &str, kind: FileType) -> FileDescription {
        FileDescription {
            conn_id,
            name: PathBuf::from(name),
            kind,
            atime: SystemTime::UNIX_EPOCH,
            last_modified: SystemTime::UNIX_EPOCH,
            last_metadata_changed: SystemTime::UNIX_EPOCH,
            creation_time: SystemTime::UNIX_EPOCH,

            size: 0,
            perm: 0,
        }
    }
    fn generate_descriptions(prefix: &str) -> Vec<FileDescription> {
        let (d0_path, f0_path, f1_path, d1_path, f2_path, f3_path) = if prefix.is_empty() {
            (
                "folder0".to_string(),
                "folder0/file0".to_string(),
                "folder0/file1".to_string(),
                "folder1".to_string(),
                "folder1/file2".to_string(),
                "folder1/📄3".to_string(),
            )
        } else {
            (
                format!("{}/folder0", prefix),
                format!("{}/folder0/file0", prefix),
                format!("{}/folder0/file1", prefix),
                format!("{}/folder1", prefix),
                format!("{}/folder1/file2", prefix),
                format!("{}/folder1/📄3", prefix),
            )
        };
        let folder0 = desc_gen(&d0_path, FileType::Directory);
        let file0 = desc_gen(&f0_path, FileType::File);
        let file1 = desc_gen(&f1_path, FileType::File);
        let folder1 = desc_gen(&d1_path, FileType::Directory);
        let file2 = desc_gen(&f2_path, FileType::File);
        let file3 = desc_gen(&f3_path, FileType::File);

        vec![folder0, file0, file1, folder1, file2, file3]
    }

    fn build_tree(prefix: &str) {
        let source_list = generate_descriptions(prefix);

        let build_res = FuseNode::build_tree(source_list);
        assert!(build_res.is_ok());
        let tree_list = build_res.unwrap();

        assert_eq!(tree_list.len(), 7);

        assert_eq!(tree_list[0].name, "/");
        assert_eq!(tree_list[1].name, "folder0");
        assert_eq!(tree_list[2].name, "file0");
        assert_eq!(tree_list[3].name, "file1");
        assert_eq!(tree_list[4].name, "folder1");
        assert_eq!(tree_list[5].name, "file2");
        assert_eq!(tree_list[6].name, "📄3");

        assert_eq!(tree_list[0].children, vec![2, 5]);
        assert_eq!(tree_list[1].children, vec![3, 4]);
        assert!(tree_list[2].children.is_empty());
        assert!(tree_list[3].children.is_empty());
        assert_eq!(tree_list[4].children, vec![6, 7]);
        assert!(tree_list[5].children.is_empty());
        assert!(tree_list[6].children.is_empty());

        for (idx, node) in tree_list.iter().skip(1).enumerate() {
            assert_eq!(idx, node.index)
        }
    }

    /// Every file of a folder is looked up, and the folder is listed in pieces of about a hundred.
    #[test]
    fn a_folder_with_very_many_files_is_quick() {
        const FILES: usize = 60_000;
        let mut files = vec![desc_gen("folder", FileType::Directory)];
        files.extend((0..FILES).map(|index| desc_gen(&format!("folder/{index}"), FileType::File)));
        files.push(desc_gen("beside", FileType::File));
        let nodes = FuseNode::build_tree(files).unwrap();
        let started = std::time::Instant::now();
        let folder = nodes[0].child("folder".as_ref(), &nodes).unwrap();
        for index in 0..FILES {
            let name = index.to_string();
            let file = folder.child(name.as_ref(), &nodes).unwrap();
            assert_eq!((&file.name, file.index), (&name, index + 1));
        }
        assert!(folder.child("beside".as_ref(), &nodes).is_none());

        let mut names = Vec::new();
        let mut offset = 0;
        loop {
            let piece: Vec<_> = folder.list(&nodes, offset).take(97).collect();
            let Some((next, ..)) = piece.last() else { break };
            assert_eq!(*next, offset + piece.len());
            offset = *next;
            names.extend(piece.iter().map(|(_, inode, _, name)| (*inode, name.to_string())));
        }
        // It takes minutes if each step goes through the whole folder.
        assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
        assert_eq!(names.len(), FILES + 2);
        assert_eq!(names[..2], [(2, ".".to_owned()), (1, "..".to_owned())]);
        assert!(names[2..].iter().enumerate().all(|(index, (inode, name))| {
            *inode == index as u64 + 3 && *name == index.to_string()
        }));

        let root: Vec<_> = nodes[0].list(&nodes, 0).map(|(next, _, _, name)| (next, name)).collect();
        assert_eq!(root, [(1, "."), (2, "folder"), (3, "beside")]);
        assert_eq!(nodes[0].list(&nodes, 1).count(), 2);
        assert_eq!(nodes[0].list(&nodes, 99).count(), 0);
    }

    /// Linux allows 85 of these characters in a name, and Windows three times as many.
    #[cfg(target_os = "linux")]
    #[test]
    fn long_names_that_differ_only_at_the_end_stay_apart() {
        let long = |end: &str| "名".repeat(100) + end;
        let (first, second) = (long("1"), long("2"));
        let files = vec![
            desc_gen(&first, FileType::Directory),
            desc_gen(&format!("{first}/{}", long("a.txt")), FileType::File),
            desc_gen(&format!("{first}/{}", long("b.txt")), FileType::File),
            desc_gen(&second, FileType::Directory),
            desc_gen(&format!("{second}/{}", long("a.txt")), FileType::File),
        ];
        let files = FileDescription::sanitize_relative_names(files).unwrap();
        let nodes = FuseNode::build_tree(files).unwrap();
        let mut found = Vec::new();
        for folder in &nodes[0].children {
            let folder = &nodes[*folder as usize - 1];
            assert!(nodes[0].child(folder.name.as_ref(), &nodes).is_some());
            for file in &folder.children {
                let name = &nodes[*file as usize - 1].name;
                assert!(name.len() <= MAX_NAME_LEN && name.ends_with(".txt"), "{name}");
                found.push(folder.child(name.as_ref(), &nodes).unwrap().index);
            }
        }
        assert_eq!(found, [1, 2, 4], "every file is the one that was copied");
    }

    fn build_single_file(prefix: &str) {
        let raw_name = "simple_test_file.txt";
        let f_name = if prefix == "" {
            raw_name.to_string()
        } else {
            prefix.to_string() + "/" + raw_name
        };
        let desc = desc_gen(&f_name, FileType::File);
        let tree = FuseNode::build_tree(vec![desc]).unwrap();

        assert_eq!(tree.len(), 2);
        assert_eq!(tree[0].name, "/");
        assert_eq!(tree[0].children, vec![2]);

        assert_eq!(tree[1].name, raw_name);
        assert_eq!(tree[1].index, 0);
        assert_eq!(tree[1].attributes.kind, FileType::File);
    }

    #[test]
    fn test_parse_single() {
        build_single_file("");
        build_single_file("/");
        build_single_file("test");
        build_single_file("/test");
        build_single_file("🗂");
        build_single_file("/🗂");
    }

    #[test]
    fn test_parse_tree() {
        build_tree("");
        build_tree("/");
        build_tree("test");
        build_tree("/test");
        build_tree("/test/test");
        build_tree("🗂");
        build_tree("/🗂");
        build_tree("🗂/test");
    }

    /// A program copies a folder from the mount. The other computer needs some time for each answer.
    #[test]
    fn a_folder_is_read_without_waiting_for_each_file() {
        const FILES: usize = 300;
        let (conn_id, mut requests, _route) = crate::register_cliprdr_viewer("read-ahead");
        let (mut server, router) = FuseServer::new(Duration::from_secs(5));
        let size = |index: usize| (index * 37 % 3000) as u64;
        let files = (0..FILES).map(|index| {
            let mut file = desc_gen_for_conn(conn_id, &format!("folder/{index:03}"), FileType::File);
            file.size = size(index);
            file
        });
        let mut folder = desc_gen_for_conn(conn_id, "folder", FileType::Directory);
        folder.size = 0;
        server.load_file_list(std::iter::once(folder).chain(files).collect()).unwrap();

        // It answers everything that has come until then, and refuses one file for the first time.
        let host = std::thread::spawn(move || {
            let (mut ways, mut refused, mut ended) = (0, false, false);
            while !ended {
                let mut asked = vec![requests.blocking_recv()];
                std::thread::sleep(Duration::from_millis(5));
                while let Ok(Some(next)) = requests.try_next() { asked.push(Some(next)); }
                ways += 1;
                for item in asked {
                    let Some(crate::ClipboardFileEgressItem::Message(clip)) = item else { ended = true; break };
                    let ClipboardFile::FileContentsRequest { stream_id, list_index, cb_requested, n_position_low: 0, .. } = clip
                        else { panic!("{clip:?}") };
                    let refuses = list_index == 100 && !std::mem::replace(&mut refused, true);
                    let content = vec![list_index as u8; size(list_index as usize - 1).min(cb_requested as u64) as usize];
                    let clip = ClipboardFile::FileContentsResponse {
                        msg_flags: if refuses { 2 } else { 1 },
                        stream_id,
                        requested_data: if refuses { Vec::new() } else { content },
                    };
                    crate::admit_peer_message(conn_id, &clip).unwrap();
                    router.dispatch(FuseFileContentResponse { conn_id, clip }).unwrap();
                }
            }
            ways
        });
        for index in 0..FILES {
            if size(index) == 0 { continue; }
            // The system reads whole pages.
            let content = server.read_node(&server.files[index + 2], 0, 4096).unwrap();
            assert_eq!(content, vec![(index + 1) as u8; size(index) as usize], "{index}");
        }
        drop(_route);
        let ways = host.join().unwrap();
        assert!(ways < 40, "{ways} ways for {FILES} files");
    }

    #[test]
    fn fuse_request_accepts_only_one_response() {
        let (_server, router) = FuseServer::new(Duration::from_secs(1));
        let (stream_id, rx, _response_route) = router.register(11).unwrap();
        let response = FuseFileContentResponse {
            conn_id: 11,
            clip: ClipboardFile::FileContentsResponse {
                msg_flags: 1,
                stream_id,
                requested_data: vec![1, 2, 3],
            },
        };

        for _ in 0..64 {
            router.dispatch(response.clone()).unwrap();
        }
        assert!(matches!(
            rx.try_recv(),
            Ok(ClipboardFile::FileContentsResponse { .. })
        ));
        assert!(matches!(
            rx.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Disconnected)
        ));
        assert_eq!(router.active_route_count(), 0);
    }

    #[test]
    fn file_content_response_requires_matching_connection_id() {
        let conn_id = 31337;
        let (_server, router) = FuseServer::new(Duration::from_millis(50));
        let (stream_id, rx, _response_route) = router.register(conn_id).unwrap();

        router
            .dispatch(FuseFileContentResponse {
                conn_id: conn_id + 1,
                clip: ClipboardFile::FileContentsResponse {
                    msg_flags: 1,
                    stream_id,
                    requested_data: b"wrong-connection".to_vec(),
                },
            })
            .unwrap();
        assert!(matches!(
            rx.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Empty)
        ));

        router
            .dispatch(FuseFileContentResponse {
                conn_id,
                clip: ClipboardFile::FileContentsResponse {
                    msg_flags: 1,
                    stream_id: stream_id + 1,
                    requested_data: b"wrong-stream".to_vec(),
                },
            })
            .unwrap();
        assert!(matches!(
            rx.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Empty)
        ));

        router
            .dispatch(FuseFileContentResponse {
                conn_id,
                clip: ClipboardFile::FileContentsResponse {
                    msg_flags: 1,
                    stream_id,
                    requested_data: b"right".to_vec(),
                },
            })
            .unwrap();

        let ClipboardFile::FileContentsResponse { requested_data, .. } =
            rx.recv_timeout(Duration::from_millis(50)).unwrap()
        else {
            panic!("unexpected response type");
        };
        assert_eq!(requested_data, b"right");
    }

    #[test]
    fn file_content_response_route_is_removed_after_read() {
        let conn_id = 31337;
        let (_server, router) = FuseServer::new(Duration::from_millis(50));
        let (old_stream_id, _old_rx, old_route) = router.register(conn_id).unwrap();
        drop(old_route);

        router
            .dispatch(FuseFileContentResponse {
                conn_id,
                clip: ClipboardFile::FileContentsResponse {
                    msg_flags: 1,
                    stream_id: old_stream_id,
                    requested_data: b"stale".to_vec(),
                },
            })
            .unwrap();

        let (stream_id, rx, _response_route) = router.register(conn_id).unwrap();
        assert_ne!(stream_id, old_stream_id);
        router
            .dispatch(FuseFileContentResponse {
                conn_id,
                clip: ClipboardFile::FileContentsResponse {
                    msg_flags: 1,
                    stream_id,
                    requested_data: b"fresh".to_vec(),
                },
            })
            .unwrap();

        let ClipboardFile::FileContentsResponse { requested_data, .. } =
            rx.recv_timeout(Duration::from_millis(50)).unwrap()
        else {
            panic!("unexpected response type");
        };
        assert_eq!(requested_data, b"fresh");
    }

    #[test]
    fn overlapping_file_content_read_is_rejected() {
        let (_server, router) = FuseServer::new(Duration::from_millis(50));
        let (_stream_id, _rx, _response_route) = router.register(1).unwrap();

        assert!(matches!(
            router.register(1),
            Err(CliprdrError::ClipboardOccupied)
        ));
        assert!(matches!(
            router.register(2),
            Err(CliprdrError::ClipboardOccupied)
        ));
    }

    #[test]
    fn file_content_response_route_rejects_non_response_message() {
        let (_server, router) = FuseServer::new(Duration::from_millis(50));
        assert!(matches!(
            router.dispatch(FuseFileContentResponse {
                conn_id: 1,
                clip: ClipboardFile::MonitorReady,
            }),
            Err(CliprdrError::InvalidRequest { .. })
        ));
    }

    #[test]
    fn read_node_routes_response_after_request() {
        let conn_id = 31337;
        let (mut rx, _route) = crate::register_cliprdr_controlled(conn_id).unwrap();

        let (mut server, router) = FuseServer::new(Duration::from_millis(500));
        server
            .load_file_list(vec![desc_gen_for_conn(
                conn_id,
                "payload.txt",
                FileType::File,
            )])
            .unwrap();
        let node = &server.files[1];
        let response_router = router.clone();

        let response_thread = std::thread::spawn(move || {
            let request = match rx.blocking_recv().unwrap() {
                crate::ClipboardFileEgressItem::Message(request) => request,
                crate::ClipboardFileEgressItem::Failed(failure) => {
                    panic!("file-clipboard route failed before request: {failure}")
                }
            };
            let ClipboardFile::FileContentsRequest {
                stream_id: request_stream_id,
                ..
            } = request
            else {
                panic!("unexpected request type");
            };

            response_router
                .dispatch(FuseFileContentResponse {
                    conn_id: conn_id + 1,
                    clip: ClipboardFile::FileContentsResponse {
                        msg_flags: 1,
                        stream_id: request_stream_id,
                        requested_data: b"wrong-connection".to_vec(),
                    },
                })
                .unwrap();
            response_router
                .dispatch(FuseFileContentResponse {
                    conn_id,
                    clip: ClipboardFile::FileContentsResponse {
                        msg_flags: 1,
                        stream_id: request_stream_id + 1,
                        requested_data: b"wrong-stream".to_vec(),
                    },
                })
                .unwrap();
            response_router
                .dispatch(FuseFileContentResponse {
                    conn_id,
                    clip: ClipboardFile::FileContentsResponse {
                        msg_flags: 1,
                        stream_id: request_stream_id,
                        requested_data: b"right".to_vec(),
                    },
                })
                .unwrap();
        });

        let data = server.read_node(node, 0, 5).unwrap();
        response_thread.join().unwrap();
        assert_eq!(data, b"right");
    }

    fn next_read_stream_id(rx: &mut crate::ClipboardFileEgressReceiver) -> i32 {
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(item) = rx.take_next().unwrap() {
                let crate::ClipboardFileEgressItem::Message(ClipboardFile::FileContentsRequest {
                    stream_id,
                    ..
                }) = item
                else {
                    panic!("unexpected file-content request");
                };
                return stream_id;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "file-content request timed out"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn read_node_keeps_failed_request_and_next_read_responses_separate() {
        let conn_id = 31340;
        let (mut rx, _route) = crate::register_cliprdr_controlled(conn_id).unwrap();
        let (mut server, router) = FuseServer::new(Duration::from_secs(2));
        server
            .load_file_list(vec![desc_gen_for_conn(
                conn_id,
                "payload.txt",
                FileType::File,
            )])
            .unwrap();
        let peer_router = router.clone();
        let peer = std::thread::spawn(move || {
            let old_stream_id = next_read_stream_id(&mut rx);
            peer_router
                .dispatch(FuseFileContentResponse {
                    conn_id,
                    clip: ClipboardFile::FileContentsResponse {
                        msg_flags: 2,
                        stream_id: old_stream_id,
                        requested_data: Vec::new(),
                    },
                })
                .unwrap();
            peer_router
                .dispatch(FuseFileContentResponse {
                    conn_id,
                    clip: ClipboardFile::FileContentsResponse {
                        msg_flags: 1,
                        stream_id: old_stream_id,
                        requested_data: b"stale".to_vec(),
                    },
                })
                .unwrap();
            let stream_id = next_read_stream_id(&mut rx);
            assert_ne!(
                stream_id, old_stream_id,
                "completed failed read was retried"
            );
            for _ in 0..64 {
                peer_router
                    .dispatch(FuseFileContentResponse {
                        conn_id,
                        clip: ClipboardFile::FileContentsResponse {
                            msg_flags: 1,
                            stream_id: old_stream_id,
                            requested_data: b"stale".to_vec(),
                        },
                    })
                    .unwrap();
            }
            peer_router
                .dispatch(FuseFileContentResponse {
                    conn_id,
                    clip: ClipboardFile::FileContentsResponse {
                        msg_flags: 1,
                        stream_id,
                        requested_data: b"fresh".to_vec(),
                    },
                })
                .unwrap();
        });
        let failed = server.read_node(&server.files[1], 0, 5);
        let result = server.read_node(&server.files[1], 5, 5);
        peer.join().unwrap();
        assert_eq!(failed.unwrap_err().kind(), std::io::ErrorKind::Other);
        assert_eq!(result.unwrap(), b"fresh");
        assert_eq!(router.active_route_count(), 0);
    }

    #[test]
    fn read_node_refuses_invalid_flags_and_oversized_response() {
        let conn_id = 31341;
        let (mut rx, _route) = crate::register_cliprdr_controlled(conn_id).unwrap();
        let (mut server, router) = FuseServer::new(Duration::from_secs(2));
        server
            .load_file_list(vec![desc_gen_for_conn(
                conn_id,
                "payload.txt",
                FileType::File,
            )])
            .unwrap();
        for (msg_flags, requested_data) in [(3, b"right".to_vec()), (1, b"too-long".to_vec())] {
            let peer_router = router.clone();
            let mut peer_rx = rx;
            let peer = std::thread::spawn(move || {
                let stream_id = next_read_stream_id(&mut peer_rx);
                peer_router
                    .dispatch(FuseFileContentResponse {
                        conn_id,
                        clip: ClipboardFile::FileContentsResponse {
                            msg_flags,
                            stream_id,
                            requested_data,
                        },
                    })
                    .unwrap();
                peer_rx
            });
            let result = server.read_node(&server.files[1], 0, 5);
            rx = peer.join().unwrap();
            assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::InvalidData);
            assert_eq!(router.active_route_count(), 0);
        }
    }

    #[test]
    fn fuse_stream_ids_preserve_unsigned_bits_and_refuse_exhaustion() {
        let counter = AtomicU32::new(i32::MAX as u32);
        assert_eq!(allocate_fuse_stream_id(&counter).unwrap(), i32::MIN);
        let counter = AtomicU32::new(u32::MAX - 1);
        assert_eq!(allocate_fuse_stream_id(&counter).unwrap(), -1);
        assert!(allocate_fuse_stream_id(&counter).is_err());
        assert!(allocate_fuse_stream_id(&counter).is_err());
        assert_eq!(counter.load(Ordering::Relaxed), u32::MAX);
    }

    #[test]
    fn read_node_drops_route_when_send_fails() {
        let conn_id = 31338;
        let (mut server, router) = FuseServer::new(Duration::from_millis(50));
        server
            .load_file_list(vec![desc_gen_for_conn(
                conn_id,
                "payload.txt",
                FileType::File,
            )])
            .unwrap();
        let node = &server.files[1];

        assert_eq!(router.active_route_count(), 0);
        let err = server.read_node(node, 0, 5).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::Other);
        assert_eq!(router.active_route_count(), 0);
    }

    #[test]
    fn read_node_drops_route_when_response_times_out() {
        let conn_id = 31339;
        let (_rx, _route) = crate::register_cliprdr_controlled(conn_id).unwrap();
        let (mut server, router) = FuseServer::new(Duration::from_millis(1));
        server
            .load_file_list(vec![desc_gen_for_conn(
                conn_id,
                "payload.txt",
                FileType::File,
            )])
            .unwrap();
        let node = &server.files[1];

        assert_eq!(router.active_route_count(), 0);
        let err = server.read_node(node, 0, 5).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::TimedOut);
        assert_eq!(router.active_route_count(), 0);
    }

    #[test]
    fn router_dispatch_without_active_route_drops_response() {
        let (_server, router) = FuseServer::new(Duration::from_millis(50));
        router
            .dispatch(FuseFileContentResponse {
                conn_id: 1,
                clip: ClipboardFile::FileContentsResponse {
                    msg_flags: 1,
                    stream_id: 2,
                    requested_data: b"stale".to_vec(),
                },
            })
            .unwrap();
    }

    #[test]
    fn router_dispatch_to_disconnected_route_fails_closed() {
        let (_server, router) = FuseServer::new(Duration::from_millis(50));
        let (stream_id, rx, _response_route) = router.register(1).unwrap();
        drop(rx);

        assert!(matches!(
            router.dispatch(FuseFileContentResponse {
                conn_id: 1,
                clip: ClipboardFile::FileContentsResponse {
                    msg_flags: 1,
                    stream_id,
                    requested_data: b"stale".to_vec(),
                },
            }),
            Err(CliprdrError::ClipboardInternalError)
        ));
    }

    #[test]
    fn old_route_guard_does_not_remove_new_request() {
        let (_server, router) = FuseServer::new(Duration::from_millis(50));
        let (stream_id1, rx1, route1) = router.register(1).unwrap();
        drop(rx1);
        assert!(matches!(
            router.dispatch(FuseFileContentResponse {
                conn_id: 1,
                clip: ClipboardFile::FileContentsResponse {
                    msg_flags: 1,
                    stream_id: stream_id1,
                    requested_data: b"closed".to_vec(),
                },
            }),
            Err(CliprdrError::ClipboardInternalError)
        ));
        let (stream_id2, rx2, _route2) = router.register(1).unwrap();
        assert_ne!(stream_id1, stream_id2);
        drop(route1);
        router
            .dispatch(FuseFileContentResponse {
                conn_id: 1,
                clip: ClipboardFile::FileContentsResponse {
                    msg_flags: 1,
                    stream_id: stream_id2,
                    requested_data: b"fresh".to_vec(),
                },
            })
            .unwrap();
        let ClipboardFile::FileContentsResponse { requested_data, .. } =
            rx2.recv_timeout(Duration::from_millis(50)).unwrap()
        else {
            panic!("unexpected response type");
        };
        assert_eq!(requested_data, b"fresh");
    }

    #[test]
    fn response_key_uses_connection_and_stream() {
        let conn_id = 1;
        let stream_id = 2;
        let response = FuseFileContentResponse {
            conn_id,
            clip: ClipboardFile::FileContentsResponse {
                msg_flags: 1,
                stream_id,
                requested_data: Vec::new(),
            },
        };
        assert_eq!(
            response.key().unwrap(),
            FuseFileContentResponseKey { conn_id, stream_id }
        );
    }

    #[test]
    fn response_key_rejects_non_response() {
        let response = FuseFileContentResponse {
            conn_id: 1,
            clip: ClipboardFile::MonitorReady,
        };
        assert!(matches!(
            response.key(),
            Err(CliprdrError::InvalidRequest { .. })
        ));
    }
}
