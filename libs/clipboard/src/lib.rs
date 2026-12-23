use std::{
    collections::VecDeque,
    fmt,
    sync::{Arc, Mutex, RwLock},
};

#[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
use hbb_common::log;
#[cfg(any(
    target_os = "windows",
    all(target_os = "macos", feature = "unix-file-copy-paste")
))]
use hbb_common::ResultType;
use hbb_common::{lazy_static, tokio::sync::mpsc};
use serde_derive::{Deserialize, Serialize};
use thiserror::Error;

#[cfg(any(
    target_os = "windows",
    all(target_os = "macos", feature = "unix-file-copy-paste")
))]
pub mod context_send;
#[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
mod exchange;
#[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
pub use exchange::{best_list_format_id, long_paths_format};
#[cfg(any(target_os = "windows", feature = "unix-file-copy-paste", test))]
mod paste_names;
#[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
mod copied_files;
#[cfg(any(windows, test))]
mod dropped_files;
#[cfg(any(windows, test))]
mod pasted_range;
#[cfg(any(windows, test))]
mod pastes;
#[cfg(any(windows, all(target_os = "linux", feature = "unix-file-copy-paste"), test))]
mod read_ahead;
pub mod platform;
#[cfg(any(
    target_os = "windows",
    all(target_os = "macos", feature = "unix-file-copy-paste")
))]
pub use context_send::*;

#[cfg(target_os = "windows")]
const ERR_CODE_SERVER_FUNCTION_NONE: u32 = 0x00000001;
#[cfg(target_os = "windows")]
const ERR_CODE_INVALID_PARAMETER: u32 = 0x00000002;
#[cfg(target_os = "windows")]
const ERR_CODE_SEND_MSG: u32 = 0x00000003;

#[cfg(any(
    target_os = "windows",
    all(target_os = "macos", feature = "unix-file-copy-paste")
))]
pub(crate) use platform::create_cliprdr_context;

// to-do: This trait may be removed, because unix file copy paste does not need it.
/// Ability to handle Clipboard File from remote rustdesk client
///
/// # Note
/// There actually should be 2 parts to implement a useable clipboard file service,
/// but this only contains the RPC server part.
/// The local listener and transport part is too platform specific to wrap up in typeclasses.
pub trait CliprdrServiceContext: Send + Sync {
    /// set to be stopped
    fn set_is_stopped(&mut self) -> Result<(), CliprdrError>;
    /// clear the content on clipboard
    fn empty_clipboard(&mut self, conn_id: i32) -> Result<bool, CliprdrError>;
    /// run as a server for clipboard RPC
    fn server_clip_file(&mut self, conn_id: i32, msg: ClipboardFile) -> Result<(), CliprdrError>;
    /// cancel the paste task.
    fn cancel(&mut self);
    /// tell a connection about files that were copied before it was there.
    #[cfg(target_os = "windows")]
    fn announce_files(&mut self, conn_id: i32) -> Result<(), CliprdrError>;
    /// forget the local files a retired connection was reading.
    #[cfg(target_os = "windows")]
    fn release_files(&mut self, conn_id: i32);
    /// something newer has come than files that still wait for the clipboard.
    #[cfg(target_os = "windows")]
    fn forget_unset_files(&mut self);
}

#[derive(Error, Debug)]
pub enum CliprdrError {
    #[error("invalid cliprdr name")]
    CliprdrName,
    #[error("failed to init cliprdr")]
    CliprdrInit,
    #[error("cliprdr out of memory")]
    CliprdrOutOfMemory,
    #[error("cliprdr internal error")]
    ClipboardInternalError,
    #[error("cliprdr occupied")]
    ClipboardOccupied,
    #[error("conversion failure")]
    ConversionFailure,
    #[error("failure to read clipboard")]
    OpenClipboard,
    #[error("failure to read file metadata or content, path: {path}, err: {err}")]
    FileError { path: String, err: std::io::Error },
    #[error("invalid request: {description}")]
    InvalidRequest { description: String },
    #[error("common request: {description}")]
    CommonError { description: String },
    #[error("unknown cliprdr error")]
    Unknown(u32),
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(tag = "t", content = "c")]
pub enum ClipboardFile {
    NotifyCallback {
        r#type: String,
        title: String,
        text: String,
    },
    MonitorReady,
    FormatList {
        format_list: Vec<(i32, String)>,
    },
    FormatListResponse {
        msg_flags: i32,
    },
    FormatDataRequest {
        requested_format_id: i32,
    },
    FormatDataResponse {
        msg_flags: i32,
        #[serde(with = "base64_bytes")]
        format_data: Vec<u8>,
    },
    FileContentsRequest {
        stream_id: i32,
        list_index: i32,
        dw_flags: i32,
        n_position_low: i32,
        n_position_high: i32,
        cb_requested: i32,
        have_clip_data_id: bool,
        clip_data_id: i32,
    },
    FileContentsResponse {
        msg_flags: i32,
        stream_id: i32,
        #[serde(with = "base64_bytes")]
        requested_data: Vec<u8>,
    },
    TryEmpty,
    Files {
        files: Vec<(String, u64)>,
    },
}

/// Copied files and folders that cannot be pasted.
#[derive(Clone, Debug, Default)]
pub struct LeftOut {
    count: usize,
    first: Vec<String>,
}

impl LeftOut {
    pub fn add(&mut self, name: &str, reason: &str) {
        const SHOWN: usize = 3;
        self.count += 1;
        if self.first.len() == SHOWN { return; }
        let length = name.chars().count();
        // The end of a path says more than its beginning.
        let mut shown = if length > 80 { "\u{2026}".to_owned() } else { String::new() };
        for c in name.chars().skip(length.saturating_sub(80)) {
            // A name can hold characters that rearrange the text. These do not.
            if matches!(c, '\\' | '\'' | '"') { shown.push(c) } else { shown.extend(c.escape_debug()) }
        }
        self.first.push(format!("{shown} ({reason})"));
    }

    pub fn is_empty(&self) -> bool { self.count == 0 }

    /// The person at the viewer sees this, whichever side has the files.
    pub fn notice(&self) -> ClipboardFile {
        ClipboardFile::NotifyCallback {
            r#type: "custom-warn-nocancel-nook-hasclose".to_owned(),
            title: "Clipboard".to_owned(),
            text: self.to_string(),
        }
    }
}

impl fmt::Display for LeftOut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} of the copied files and folders cannot be pasted: {}", self.count, self.first.join(", "))?;
        match self.count - self.first.len() {
            0 => Ok(()),
            more => write!(f, " and {more} more"),
        }
    }
}

/// The longest list of copied files that Windows sends or takes: about 159,000. As base64 it still
/// fits into one IPC message of the connection manager. `wf_cliprdr.c` has the same number.
pub const MAX_NATIVE_FILE_LIST_BYTES: usize = 90 * 1024 * 1024;

/// The same for a list that Linux or macOS sends. Their paste takes it in parts.
#[cfg(feature = "unix-file-copy-paste")]
pub const MAX_UNIX_FILE_LIST_BYTES: usize = 256 * 1024 * 1024;

/// JSON would write every byte as a number.
mod base64_bytes {
    use hbb_common::base64::{engine::general_purpose::STANDARD, Engine as _};
    use serde::{de::Error as _, Deserialize as _, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(deserializer)?;
        STANDARD.decode(text).map_err(D::Error::custom)
    }
}

// R-S11gz: native file-clipboard callbacks are synchronous while the owning connection consumes
// asynchronously. One exact route therefore owns a finite FIFO and a one-token wake rather than a
// process-global unbounded channel. Heap capacity is counted because that is the memory retained by
// Vec/String even when their current lengths are smaller.
const CLIPBOARD_FILE_EGRESS_WAKE_CAPACITY: usize = 1;
const CLIPBOARD_FILE_EGRESS_MAX_MESSAGES: usize = 256;
#[cfg(not(feature = "unix-file-copy-paste"))]
const CLIPBOARD_FILE_EGRESS_MAX_MESSAGE_HEAP_BYTES: usize = MAX_NATIVE_FILE_LIST_BYTES;
#[cfg(feature = "unix-file-copy-paste")]
const CLIPBOARD_FILE_EGRESS_MAX_MESSAGE_HEAP_BYTES: usize = MAX_UNIX_FILE_LIST_BYTES;
const CLIPBOARD_FILE_EGRESS_MAX_QUEUED_BYTES: usize = CLIPBOARD_FILE_EGRESS_MAX_MESSAGE_HEAP_BYTES * 2
    + std::mem::size_of::<QueuedClipboardFile>() * CLIPBOARD_FILE_EGRESS_MAX_MESSAGES;

#[derive(Clone, Copy)]
struct ClipboardFileEgressLimits {
    max_messages: usize,
    max_message_heap_bytes: usize,
    max_queued_bytes: usize,
}

const CLIPBOARD_FILE_EGRESS_LIMITS: ClipboardFileEgressLimits = ClipboardFileEgressLimits {
    max_messages: CLIPBOARD_FILE_EGRESS_MAX_MESSAGES,
    max_message_heap_bytes: CLIPBOARD_FILE_EGRESS_MAX_MESSAGE_HEAP_BYTES,
    max_queued_bytes: CLIPBOARD_FILE_EGRESS_MAX_QUEUED_BYTES,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClipboardFileEgressFailure {
    MessageTooLarge,
    MessageCapacity,
    ByteCapacity,
    AccountingOverflow,
    StorageUnavailable,
}

impl fmt::Display for ClipboardFileEgressFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let reason = match self {
            Self::MessageTooLarge => "message exceeds the retained-heap ceiling",
            Self::MessageCapacity => "message-count capacity reached",
            Self::ByteCapacity => "retained-byte capacity reached",
            Self::AccountingOverflow => "resource accounting overflowed",
            Self::StorageUnavailable => "queue storage is unavailable",
        };
        write!(f, "file-clipboard egress {reason}")
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ClipboardFileEgressAdmissionError {
    Failed(ClipboardFileEgressFailure),
    ReceiverGone,
}

impl fmt::Display for ClipboardFileEgressAdmissionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Failed(failure) => write!(f, "{failure}"),
            Self::ReceiverGone => write!(f, "file-clipboard egress receiver is gone"),
        }
    }
}

struct QueuedClipboardFile {
    data: ClipboardFile,
    retained_bytes: usize,
}

struct ClipboardFileEgressState {
    queue: VecDeque<QueuedClipboardFile>,
    queued_bytes: usize,
    terminal: Option<ClipboardFileEgressFailure>,
    receiver_open: bool,
}

impl Default for ClipboardFileEgressState {
    fn default() -> Self {
        Self {
            queue: VecDeque::new(),
            queued_bytes: 0,
            terminal: None,
            receiver_open: true,
        }
    }
}

#[derive(Clone)]
pub struct ClipboardFileEgressSender {
    state: Arc<Mutex<ClipboardFileEgressState>>,
    wake: mpsc::Sender<()>,
    limits: ClipboardFileEgressLimits,
    #[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
    exchange: Arc<Mutex<crate::exchange::FileClipboardExchange>>,
}

pub struct ClipboardFileEgressReceiver {
    state: Arc<Mutex<ClipboardFileEgressState>>,
    wake: mpsc::Receiver<()>,
}

pub enum ClipboardFileEgressItem {
    Message(ClipboardFile),
    Failed(ClipboardFileEgressFailure),
}

#[cfg(test)]
static CLIPBOARD_FILE_EGRESS_CHANNEL_MINTS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

pub fn clipboard_file_egress_channel() -> (ClipboardFileEgressSender, ClipboardFileEgressReceiver) {
    #[cfg(test)]
    CLIPBOARD_FILE_EGRESS_CHANNEL_MINTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    clipboard_file_egress_channel_with_limits(CLIPBOARD_FILE_EGRESS_LIMITS)
}

fn clipboard_file_egress_channel_with_limits(
    limits: ClipboardFileEgressLimits,
) -> (ClipboardFileEgressSender, ClipboardFileEgressReceiver) {
    let state = Arc::new(Mutex::new(ClipboardFileEgressState::default()));
    let (wake, receiver) = mpsc::channel(CLIPBOARD_FILE_EGRESS_WAKE_CAPACITY);
    (
        ClipboardFileEgressSender {
            state: Arc::clone(&state),
            wake,
            limits,
            #[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
            exchange: Default::default(),
        },
        ClipboardFileEgressReceiver {
            state,
            wake: receiver,
        },
    )
}

fn lock_clipboard_file_egress(
    state: &Mutex<ClipboardFileEgressState>,
) -> std::sync::MutexGuard<'_, ClipboardFileEgressState> {
    match state.lock() {
        Ok(state) => state,
        Err(poisoned) => {
            drop(poisoned);
            hbb_common::log::error!("file-clipboard egress state was poisoned; aborting");
            std::process::abort();
        }
    }
}

fn checked_heap_add(total: &mut usize, amount: usize) -> Result<(), ClipboardFileEgressFailure> {
    *total = total
        .checked_add(amount)
        .ok_or(ClipboardFileEgressFailure::AccountingOverflow)?;
    Ok(())
}

fn checked_allocation_bytes<T>(capacity: usize) -> Result<usize, ClipboardFileEgressFailure> {
    capacity
        .checked_mul(std::mem::size_of::<T>())
        .ok_or(ClipboardFileEgressFailure::AccountingOverflow)
}

fn clipboard_file_heap_bytes(data: &ClipboardFile) -> Result<usize, ClipboardFileEgressFailure> {
    let mut bytes = 0usize;
    match data {
        ClipboardFile::NotifyCallback {
            r#type,
            title,
            text,
        } => {
            checked_heap_add(&mut bytes, r#type.capacity())?;
            checked_heap_add(&mut bytes, title.capacity())?;
            checked_heap_add(&mut bytes, text.capacity())?;
        }
        ClipboardFile::FormatList { format_list } => {
            checked_heap_add(
                &mut bytes,
                checked_allocation_bytes::<(i32, String)>(format_list.capacity())?,
            )?;
            for (_, format) in format_list {
                checked_heap_add(&mut bytes, format.capacity())?;
            }
        }
        ClipboardFile::FormatDataResponse { format_data, .. } => {
            checked_heap_add(&mut bytes, format_data.capacity())?;
        }
        ClipboardFile::FileContentsResponse { requested_data, .. } => {
            checked_heap_add(&mut bytes, requested_data.capacity())?;
        }
        ClipboardFile::Files { files } => {
            checked_heap_add(
                &mut bytes,
                checked_allocation_bytes::<(String, u64)>(files.capacity())?,
            )?;
            for (path, _) in files {
                checked_heap_add(&mut bytes, path.capacity())?;
            }
        }
        ClipboardFile::MonitorReady
        | ClipboardFile::FormatListResponse { .. }
        | ClipboardFile::FormatDataRequest { .. }
        | ClipboardFile::FileContentsRequest { .. }
        | ClipboardFile::TryEmpty => {}
    }
    Ok(bytes)
}

impl ClipboardFileEgressSender {
    fn wake_receiver(&self) -> Result<(), ClipboardFileEgressAdmissionError> {
        match self.wake.try_send(()) {
            Ok(()) | Err(mpsc::error::TrySendError::Full(_)) => Ok(()),
            Err(mpsc::error::TrySendError::Closed(_)) => {
                let mut state = lock_clipboard_file_egress(&self.state);
                state.receiver_open = false;
                state.queue.clear();
                state.queued_bytes = 0;
                Err(ClipboardFileEgressAdmissionError::ReceiverGone)
            }
        }
    }

    fn fail_with_state(
        &self,
        mut state: std::sync::MutexGuard<'_, ClipboardFileEgressState>,
        failure: ClipboardFileEgressFailure,
    ) -> Result<(), ClipboardFileEgressAdmissionError> {
        if !state.receiver_open {
            return Err(ClipboardFileEgressAdmissionError::ReceiverGone);
        }
        if let Some(existing) = state.terminal {
            return Err(ClipboardFileEgressAdmissionError::Failed(existing));
        }
        state.queue.clear();
        state.queued_bytes = 0;
        state.terminal = Some(failure);
        drop(state);
        self.wake_receiver()?;
        Err(ClipboardFileEgressAdmissionError::Failed(failure))
    }

    fn fail(
        &self,
        failure: ClipboardFileEgressFailure,
    ) -> Result<(), ClipboardFileEgressAdmissionError> {
        self.fail_with_state(lock_clipboard_file_egress(&self.state), failure)
    }

    fn send(&self, mut data: ClipboardFile) -> Result<(), ClipboardFileEgressAdmissionError> {
        if let ClipboardFile::FormatDataResponse {
            msg_flags,
            format_data,
        } = &mut data
        {
            if format_data.capacity() > self.limits.max_message_heap_bytes {
                // Too many files. That ends this paste, which waits for an answer, and nothing else.
                hbb_common::log::error!(
                    "the list of the copied files is too long: {} bytes",
                    format_data.len()
                );
                *msg_flags = 2;
                *format_data = Vec::new();
            }
        }
        #[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
        self.exchange.lock().unwrap().record_local(&data);
        {
            let state = lock_clipboard_file_egress(&self.state);
            if !state.receiver_open {
                return Err(ClipboardFileEgressAdmissionError::ReceiverGone);
            }
            if let Some(failure) = state.terminal {
                return Err(ClipboardFileEgressAdmissionError::Failed(failure));
            }
        }
        let heap_bytes = match clipboard_file_heap_bytes(&data) {
            Ok(bytes) => bytes,
            Err(failure) => return self.fail(failure),
        };
        if heap_bytes > self.limits.max_message_heap_bytes {
            return self.fail(ClipboardFileEgressFailure::MessageTooLarge);
        }
        let retained_bytes =
            match heap_bytes.checked_add(std::mem::size_of::<QueuedClipboardFile>()) {
                Some(bytes) => bytes,
                None => return self.fail(ClipboardFileEgressFailure::AccountingOverflow),
            };
        {
            let mut state = lock_clipboard_file_egress(&self.state);
            if !state.receiver_open {
                return Err(ClipboardFileEgressAdmissionError::ReceiverGone);
            }
            if let Some(failure) = state.terminal {
                return Err(ClipboardFileEgressAdmissionError::Failed(failure));
            }
            let Some(next_count) = state.queue.len().checked_add(1) else {
                return self.fail_with_state(state, ClipboardFileEgressFailure::AccountingOverflow);
            };
            if next_count > self.limits.max_messages {
                return self.fail_with_state(state, ClipboardFileEgressFailure::MessageCapacity);
            }
            let Some(next_bytes) = state.queued_bytes.checked_add(retained_bytes) else {
                return self.fail_with_state(state, ClipboardFileEgressFailure::AccountingOverflow);
            };
            if next_bytes > self.limits.max_queued_bytes {
                return self.fail_with_state(state, ClipboardFileEgressFailure::ByteCapacity);
            }
            if state.queue.try_reserve(1).is_err() {
                return self.fail_with_state(state, ClipboardFileEgressFailure::StorageUnavailable);
            }
            state.queue.push_back(QueuedClipboardFile {
                data,
                retained_bytes,
            });
            state.queued_bytes = next_bytes;
        }
        self.wake_receiver()
    }
}

impl ClipboardFileEgressReceiver {
    fn take_next(&mut self) -> Result<Option<ClipboardFileEgressItem>, ()> {
        let mut state = lock_clipboard_file_egress(&self.state);
        if let Some(failure) = state.terminal.take() {
            state.receiver_open = false;
            state.queue.clear();
            state.queued_bytes = 0;
            return Ok(Some(ClipboardFileEgressItem::Failed(failure)));
        }
        if !state.receiver_open {
            return Err(());
        }
        let Some(queued) = state.queue.pop_front() else {
            return Ok(None);
        };
        let Some(next_bytes) = state.queued_bytes.checked_sub(queued.retained_bytes) else {
            state.receiver_open = false;
            state.queue.clear();
            state.queued_bytes = 0;
            return Ok(Some(ClipboardFileEgressItem::Failed(
                ClipboardFileEgressFailure::AccountingOverflow,
            )));
        };
        state.queued_bytes = next_bytes;
        Ok(Some(ClipboardFileEgressItem::Message(queued.data)))
    }

    pub async fn recv(&mut self) -> Option<ClipboardFileEgressItem> {
        loop {
            match self.take_next() {
                Ok(Some(item)) => return Some(item),
                Ok(None) => {}
                Err(()) => return None,
            }
            if self.wake.recv().await.is_none() {
                return None;
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn try_next(&mut self) -> Result<Option<ClipboardFileEgressItem>, ()> { self.take_next() }

    #[cfg(test)]
    pub(crate) fn blocking_recv(&mut self) -> Option<ClipboardFileEgressItem> {
        loop {
            match self.take_next() {
                Ok(Some(item)) => return Some(item),
                Ok(None) => {}
                Err(()) => return None,
            }
            self.wake.blocking_recv()?;
        }
    }
}

impl Drop for ClipboardFileEgressReceiver {
    fn drop(&mut self) {
        self.wake.close();
        let mut state = lock_clipboard_file_egress(&self.state);
        state.receiver_open = false;
        state.queue.clear();
        state.queued_bytes = 0;
        state.terminal = None;
    }
}

enum ClipboardFileRouteOwner {
    Viewer { peer_id: String },
    Controlled,
}

struct ClipboardFileRoute {
    owner: ClipboardFileRouteOwner,
    conn_id: i32,
    route_generation: u64,
    sender: ClipboardFileEgressSender,
}

lazy_static::lazy_static! {
    static ref CLIPBOARD_FILE_ROUTES: RwLock<Vec<ClipboardFileRoute>> = Default::default();
    static ref VIEWER_CLIPBOARD_ROUTE_ID: Mutex<i32> = Mutex::new(0);
    static ref CLIPBOARD_FILE_ROUTE_GENERATION: Mutex<u64> = Mutex::new(0);
}

pub struct ClipboardFileRouteLease {
    conn_id: i32,
    route_generation: u64,
}

impl Drop for ClipboardFileRouteLease {
    fn drop(&mut self) {
        #[cfg(target_os = "windows")]
        pastes::connection_ends(self.conn_id);
        let mut routes = CLIPBOARD_FILE_ROUTES.write().unwrap();
        if let Some(index) = routes.iter().position(|route| {
            route.conn_id == self.conn_id && route.route_generation == self.route_generation
        }) {
            routes.remove(index);
        }
        // Native callbacks take the route lock while the context is locked.
        drop(routes);
        #[cfg(target_os = "windows")]
        release_native_files(self.conn_id);
    }
}

/// Forgets the native copy of the list a connection was sent.
#[cfg(target_os = "windows")]
fn release_native_files(conn_id: i32) {
    if let Err(error) = ContextSend::proc(|context| {
        context.release_files(conn_id);
        Ok(())
    }) {
        log::error!("failed to release a connection's clipboard file list: {error}");
    }
}

/// The flag of an answer to a request that was not served.
pub const RESPONSE_FAIL: i32 = 2;
/// How much of a file one request can ask for.
pub const MAX_FILE_CONTENTS_BYTES: usize = 8 * 1024 * 1024;

impl ClipboardFile {
    /// The answer that ends the wait of a peer if this is a request that is not served. Without one its paste
    /// stands still for half a minute.
    pub fn refusal(&self) -> Option<ClipboardFile> {
        match self {
            ClipboardFile::FormatDataRequest { .. } => Some(ClipboardFile::FormatDataResponse {
                msg_flags: RESPONSE_FAIL,
                format_data: Vec::new(),
            }),
            ClipboardFile::FileContentsRequest { stream_id, .. } => {
                Some(ClipboardFile::FileContentsResponse {
                    msg_flags: RESPONSE_FAIL,
                    stream_id: *stream_id,
                    requested_data: Vec::new(),
                })
            }
            _ => None,
        }
    }

    pub fn is_stopping_allowed(&self) -> bool {
        matches!(
            self,
            ClipboardFile::MonitorReady
                | ClipboardFile::FormatList { .. }
                | ClipboardFile::FormatDataRequest { .. }
        )
    }

    pub fn is_beginning_message(&self) -> bool {
        matches!(
            self,
            ClipboardFile::MonitorReady | ClipboardFile::FormatList { .. }
        )
    }
}

pub fn current_cliprdr_viewer_id(peer_id: &str) -> Option<i32> {
    CLIPBOARD_FILE_ROUTES
        .read()
        .unwrap()
        .iter()
        .rev()
        .find_map(|route| match &route.owner {
            ClipboardFileRouteOwner::Viewer {
                peer_id: route_peer,
            } if route_peer == peer_id => Some(route.conn_id),
            _ => None,
        })
}

fn next_viewer_conn_id() -> i32 {
    let mut lock = VIEWER_CLIPBOARD_ROUTE_ID.lock().unwrap();
    let Some(next) = lock.checked_sub(1) else {
        hbb_common::log::error!("file-clipboard viewer connection identity exhausted");
        std::process::abort();
    };
    *lock = next;
    next
}

fn next_route_generation() -> u64 {
    let mut lock = CLIPBOARD_FILE_ROUTE_GENERATION.lock().unwrap();
    let Some(next) = lock.checked_add(1) else {
        hbb_common::log::error!("file-clipboard route generation exhausted");
        std::process::abort();
    };
    *lock = next;
    next
}

pub fn register_cliprdr_viewer(
    peer_id: &str,
) -> (i32, ClipboardFileEgressReceiver, ClipboardFileRouteLease) {
    // Viewer route IDs are strictly negative; controlled connection IDs are strictly positive and
    // zero remains the Unix broadcast sentinel. Windows carries this opaque identity as u32 and
    // casts it back to i32 in every callback, preserving the exact bits.
    let conn_id = next_viewer_conn_id();
    let route_generation = next_route_generation();
    let (sender, receiver) = clipboard_file_egress_channel();
    CLIPBOARD_FILE_ROUTES
        .write()
        .unwrap()
        .push(ClipboardFileRoute {
            owner: ClipboardFileRouteOwner::Viewer {
                peer_id: peer_id.to_owned(),
            },
            conn_id,
            route_generation,
            sender,
        });
    (
        conn_id,
        receiver,
        ClipboardFileRouteLease {
            conn_id,
            route_generation,
        },
    )
}

pub fn register_cliprdr_controlled(
    conn_id: i32,
) -> Result<(ClipboardFileEgressReceiver, ClipboardFileRouteLease), CliprdrError> {
    if conn_id <= 0 {
        return Err(CliprdrError::InvalidRequest {
            description: "controlled file-clipboard connection id must be positive".to_owned(),
        });
    }
    let mut routes = CLIPBOARD_FILE_ROUTES.write().unwrap();
    if routes.iter().any(|route| route.conn_id == conn_id) {
        return Err(CliprdrError::InvalidRequest {
            description: format!(
                "controlled file-clipboard route already exists for connection {conn_id}"
            ),
        });
    }
    let route_generation = next_route_generation();
    let (sender, receiver) = clipboard_file_egress_channel();
    routes.push(ClipboardFileRoute {
        owner: ClipboardFileRouteOwner::Controlled,
        conn_id,
        route_generation,
        sender,
    });
    drop(routes);
    Ok((
        receiver,
        ClipboardFileRouteLease {
            conn_id,
            route_generation,
        },
    ))
}

#[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
fn route_exchange(conn_id: i32) -> Option<Arc<Mutex<crate::exchange::FileClipboardExchange>>> {
    CLIPBOARD_FILE_ROUTES
        .read()
        .unwrap()
        .iter()
        .find(|route| route.conn_id == conn_id)
        .map(|route| Arc::clone(&route.sender.exchange))
}

/// Admits one message received from `conn_id`'s peer. Every receiver calls this exactly once per
/// message, before the message has any effect; a connection without a live route has no authority.
#[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
pub fn admit_peer_message(conn_id: i32, message: &ClipboardFile) -> Result<(), CliprdrError> {
    route_exchange(conn_id)
        .ok_or_else(|| CliprdrError::InvalidRequest {
            description: "this connection has no file-clipboard route".to_owned(),
        })?
        .lock()
        .unwrap()
        .admit(message)
}

/// The peer of this connection sends an answer in pieces, and another one has come.
#[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
pub fn answer_is_coming(conn_id: i32) {
    if let Some(exchange) = route_exchange(conn_id) {
        exchange.lock().unwrap().answer_is_coming();
        #[cfg(target_os = "windows")]
        pasted_range::answer_is_coming(conn_id);
    }
}

/// Records a request that is sent to `conn_id`'s peer without passing through its route.
#[cfg(target_os = "linux")]
#[cfg(feature = "unix-file-copy-paste")]
pub fn record_direct_request(conn_id: i32, message: &ClipboardFile) -> Result<(), CliprdrError> {
    route_exchange(conn_id)
        .ok_or_else(|| CliprdrError::InvalidRequest {
            description: "this connection has no file-clipboard route".to_owned(),
        })?
        .lock()
        .unwrap()
        .record_local(message);
    Ok(())
}

/// Takes the list announced to `conn_id` to send it. From then on its peer may read those files.
#[cfg(feature = "unix-file-copy-paste")]
pub fn serve_announced_files(conn_id: i32) -> Option<platform::unix::serv_files::SharedFileList> {
    route_exchange(conn_id)?.lock().unwrap().serve()
}

/// Whether the copied folders have to be looked into again before `conn_id` gets its list. That can take long.
#[cfg(feature = "unix-file-copy-paste")]
pub fn announced_files_are_old(conn_id: i32) -> bool {
    let files = route_exchange(conn_id).and_then(|exchange| exchange.lock().unwrap().announced_files());
    files.map_or(false, |files| files.lock().is_old(conn_id, std::time::Instant::now()))
}

/// Looks into them, and is then like `serve_announced_files`. If they are gone, the former list stays, and the paste says so.
#[cfg(feature = "unix-file-copy-paste")]
pub fn renew_announced_files(conn_id: i32) -> Option<platform::unix::serv_files::SharedFileList> {
    /// Another question meanwhile waits for the same list.
    static RENEWAL: Mutex<()> = Mutex::new(());
    let _one_after_the_other = RENEWAL.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let exchange = route_exchange(conn_id)?;
    let files = exchange.lock().unwrap().announced_files()?;
    if files.lock().is_old(conn_id, std::time::Instant::now()) {
        let copied = files.lock().copied().to_vec();
        match platform::unix::serv_files::list_local_files(&copied) {
            Ok(renewed) => exchange.lock().unwrap().renew(&files, renewed),
            Err(error) => hbb_common::log::warn!("the copied files cannot be listed again: {error}"),
        }
    }
    drop(files);
    let served = exchange.lock().unwrap().serve();
    served
}

/// The list `conn_id` was last sent, which holds the only files its peer may read.
#[cfg(feature = "unix-file-copy-paste")]
pub fn served_files(conn_id: i32) -> Option<platform::unix::serv_files::SharedFileList> {
    route_exchange(conn_id)?.lock().unwrap().served_files()
}

/// The file clipboard was withdrawn from a live connection. Returns whether a local paste was
/// waiting for its peer.
#[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
pub fn retire_file_exchange(conn_id: i32) -> bool {
    let paste_waiting =
        route_exchange(conn_id).map_or(false, |exchange| exchange.lock().unwrap().retire());
    #[cfg(target_os = "windows")]
    release_native_files(conn_id);
    paste_waiting
}

/// The owner of this route's receiver dropped a list request instead of sending it.
#[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
pub fn forget_unsent_list_request(conn_id: i32) {
    if let Some(exchange) = route_exchange(conn_id) {
        exchange.lock().unwrap().forget_unsent_list_request();
    }
}

#[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
#[inline]
pub fn send_data(conn_id: i32, data: ClipboardFile) -> Result<(), CliprdrError> {
    // The controlled clipboard service announces in two steps: `serv_files::sync_files`, then this
    // broadcast.
    #[cfg(feature = "unix-file-copy-paste")]
    if conn_id == 0 {
        let files = platform::unix::serv_files::take_synced_files().ok_or_else(|| {
            CliprdrError::InvalidRequest {
                description: "no copied files to announce".to_owned(),
            }
        })?;
        send_data_to_all(files, data, |route| {
            matches!(route.owner, ClipboardFileRouteOwner::Controlled)
        });
        return Ok(());
    }
    send_data_to_channel(conn_id, data)
}

#[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
fn unreadable_copy(error: &CliprdrError) -> ClipboardFile {
    ClipboardFile::NotifyCallback {
        r#type: "custom-warn-nocancel-nook-hasclose".to_owned(),
        title: "Clipboard".to_owned(),
        text: format!("The copied files cannot be pasted: {error}"),
    }
}

/// Nothing of what was just copied can be pasted. A paste would bring the copy before it.
#[cfg(feature = "unix-file-copy-paste")]
pub fn tell_unreadable_copy(to_viewers: bool, error: &CliprdrError) {
    let notice = unreadable_copy(error);
    let routes: Vec<_> = CLIPBOARD_FILE_ROUTES.read().unwrap().iter()
        .filter(|route| matches!(route.owner, ClipboardFileRouteOwner::Viewer { .. }) == to_viewers)
        .map(|route| route.sender.clone()).collect();
    for sender in routes {
        if let Err(error) = sender.send(notice.clone()) { log::error!("file-clipboard broadcast route retired: {error}"); }
    }
}

/// Tells every viewer connection which files the local user just copied.
#[cfg(feature = "unix-file-copy-paste")]
pub fn announce_files_to_viewers(
    files: platform::unix::serv_files::SharedFileList,
    format_list: ClipboardFile,
) {
    send_data_to_all(files, format_list, |route| {
        matches!(route.owner, ClipboardFileRouteOwner::Viewer { .. })
    });
}

/// Tells one connection about files that were copied before it was there.
#[cfg(feature = "unix-file-copy-paste")]
pub fn announce_files(
    conn_id: i32,
    files: platform::unix::serv_files::SharedFileList,
    format_list: ClipboardFile,
) {
    send_data_to_all(files, format_list, |route| route.conn_id == conn_id);
}

#[inline]
fn send_data_to_channel(conn_id: i32, data: ClipboardFile) -> Result<(), CliprdrError> {
    let sender = CLIPBOARD_FILE_ROUTES
        .read()
        .unwrap()
        .iter()
        .find(|route| route.conn_id == conn_id)
        .map(|route| route.sender.clone())
        .ok_or_else(|| CliprdrError::InvalidRequest {
            description: "conn_id not found".to_string(),
        })?;
    sender
        .send(data)
        .map_err(|error| CliprdrError::CommonError {
            description: error.to_string(),
        })
}

#[inline]
#[cfg(target_os = "windows")]
pub fn send_data_exclude(conn_id: i32, data: ClipboardFile) {
    let senders = CLIPBOARD_FILE_ROUTES
        .read()
        .unwrap()
        .iter()
        .filter(|route| route.conn_id != conn_id)
        .map(|route| route.sender.clone())
        .collect::<Vec<_>>();
    for sender in senders {
        if let Err(error) = sender.send(data.clone()) {
            log::error!("file-clipboard broadcast route retired: {error}");
        }
    }
}

#[inline]
#[cfg(feature = "unix-file-copy-paste")]
fn send_data_to_all(
    files: platform::unix::serv_files::SharedFileList,
    format_list: ClipboardFile,
    is_recipient: impl Fn(&ClipboardFileRoute) -> bool,
) {
    let ClipboardFile::FormatList {
        format_list: formats,
    } = &format_list
    else {
        log::error!("refusing a file-clipboard announcement without a format list");
        return;
    };
    let Some(descriptor_format_id) = crate::exchange::descriptor_format_id(formats) else {
        log::error!("refusing a file-clipboard announcement without a file list format");
        return;
    };
    let senders = CLIPBOARD_FILE_ROUTES
        .read()
        .unwrap()
        .iter()
        .filter(|route| is_recipient(route))
        .map(|route| route.sender.clone())
        .collect::<Vec<_>>();
    for sender in senders {
        sender
            .exchange
            .lock()
            .unwrap()
            .announce(descriptor_format_id, files.clone());
        if let Err(error) = sender.send(format_list.clone()) {
            log::error!("file-clipboard broadcast route retired: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hbb_common::tokio;

    // Announcements reach every viewer route in the process, so tests that own one take turns.
    static VIEWER_ROUTES: Mutex<()> = Mutex::new(());

    fn scalar(id: i32) -> ClipboardFile {
        ClipboardFile::FormatListResponse { msg_flags: id }
    }

    /// A longer message would end the connection manager's connection, and with it the session.
    #[test]
    fn the_longest_file_list_fits_into_an_ipc_message() {
        const IPC_BYTES: usize = 128 * 1024 * 1024;
        let list = ClipboardFile::FormatDataResponse {
            msg_flags: 1,
            format_data: vec![0xff; 1000],
        };
        let json = hbb_common::serde_json::to_string(&list).unwrap();
        let ClipboardFile::FormatDataResponse { msg_flags: 1, format_data } =
            hbb_common::serde_json::from_str(&json).unwrap()
        else {
            panic!("another message");
        };
        assert_eq!(format_data, [0xff; 1000]);
        assert!(json.len() < 1500);
        assert!(MAX_NATIVE_FILE_LIST_BYTES.div_ceil(3) * 4 + 10_000 < IPC_BYTES);
    }

    /// As a copied folder of a large program has it.
    #[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
    #[test]
    fn one_long_path_does_not_make_a_long_list_too_long() {
        let mut format_data = vec![0; 4 + 592 * 80_000];
        let path = [u16::from(b'a'); 260];
        exchange::write_long_paths(&mut format_data, [(79_999, &path[..])].into_iter());
        let sent = format_data.len();
        assert_eq!(sent, 4 + 592 * 80_000 + 4 + 8 + 520);
        let (sender, mut receiver) = clipboard_file_egress_channel();
        sender.send(ClipboardFile::FormatDataResponse { msg_flags: 1, format_data }).unwrap();
        let Some(ClipboardFileEgressItem::Message(ClipboardFile::FormatDataResponse { msg_flags, format_data })) =
            receiver.blocking_recv()
        else {
            panic!("another message");
        };
        assert_eq!((msg_flags, format_data.len()), (1, sent));
    }

    #[test]
    fn r_s11gz_file_clipboard_egress_is_fifo_and_releases_capacity() {
        let limits = ClipboardFileEgressLimits {
            max_messages: 2,
            max_message_heap_bytes: 0,
            max_queued_bytes: std::mem::size_of::<QueuedClipboardFile>() * 2,
        };
        let (sender, mut receiver) = clipboard_file_egress_channel_with_limits(limits);
        sender.send(scalar(1)).unwrap();
        sender.send(scalar(2)).unwrap();

        assert!(matches!(
            receiver.blocking_recv(),
            Some(ClipboardFileEgressItem::Message(
                ClipboardFile::FormatListResponse { msg_flags: 1 }
            ))
        ));
        sender.send(scalar(3)).unwrap();
        assert!(matches!(
            receiver.blocking_recv(),
            Some(ClipboardFileEgressItem::Message(
                ClipboardFile::FormatListResponse { msg_flags: 2 }
            ))
        ));
        assert!(matches!(
            receiver.blocking_recv(),
            Some(ClipboardFileEgressItem::Message(
                ClipboardFile::FormatListResponse { msg_flags: 3 }
            ))
        ));
    }

    #[test]
    fn r_s11gz_file_clipboard_egress_capacity_failure_is_terminal_and_clears_payloads() {
        let limits = ClipboardFileEgressLimits {
            max_messages: 1,
            max_message_heap_bytes: 0,
            max_queued_bytes: std::mem::size_of::<QueuedClipboardFile>(),
        };
        let (sender, mut receiver) = clipboard_file_egress_channel_with_limits(limits);
        sender.send(scalar(1)).unwrap();
        assert_eq!(
            sender.send(scalar(2)),
            Err(ClipboardFileEgressAdmissionError::Failed(
                ClipboardFileEgressFailure::MessageCapacity
            ))
        );
        {
            let state = lock_clipboard_file_egress(&sender.state);
            assert!(state.queue.is_empty());
            assert_eq!(state.queued_bytes, 0);
        }
        assert!(matches!(
            receiver.blocking_recv(),
            Some(ClipboardFileEgressItem::Failed(
                ClipboardFileEgressFailure::MessageCapacity
            ))
        ));
        assert!(receiver.blocking_recv().is_none());
    }

    #[test]
    fn r_s11gz_file_clipboard_egress_counts_retained_capacity_and_total_bytes() {
        let oversized = || {
            let mut data = Vec::with_capacity(65);
            data.push(1);
            data
        };
        let limits = ClipboardFileEgressLimits {
            max_messages: 2,
            max_message_heap_bytes: 64,
            max_queued_bytes: usize::MAX,
        };
        let (sender, mut receiver) = clipboard_file_egress_channel_with_limits(limits);
        // A list that is too long becomes a refusal.
        sender
            .send(ClipboardFile::FormatDataResponse { msg_flags: 1, format_data: oversized() })
            .unwrap();
        assert!(matches!(
            receiver.blocking_recv(),
            Some(ClipboardFileEgressItem::Message(
                ClipboardFile::FormatDataResponse { msg_flags: 2, format_data }
            )) if format_data.is_empty()
        ));
        assert_eq!(
            sender.send(ClipboardFile::FileContentsResponse {
                msg_flags: 0,
                stream_id: 0,
                requested_data: oversized(),
            }),
            Err(ClipboardFileEgressAdmissionError::Failed(
                ClipboardFileEgressFailure::MessageTooLarge
            ))
        );
        assert!(matches!(
            receiver.blocking_recv(),
            Some(ClipboardFileEgressItem::Failed(
                ClipboardFileEgressFailure::MessageTooLarge
            ))
        ));

        let entry = std::mem::size_of::<QueuedClipboardFile>();
        let limits = ClipboardFileEgressLimits {
            max_messages: 2,
            max_message_heap_bytes: 64,
            max_queued_bytes: entry * 2 + 63,
        };
        let (sender, mut receiver) = clipboard_file_egress_channel_with_limits(limits);
        let data = || ClipboardFile::FormatDataResponse {
            msg_flags: 0,
            format_data: Vec::with_capacity(32),
        };
        sender.send(data()).unwrap();
        assert_eq!(
            sender.send(data()),
            Err(ClipboardFileEgressAdmissionError::Failed(
                ClipboardFileEgressFailure::ByteCapacity
            ))
        );
        assert!(matches!(
            receiver.blocking_recv(),
            Some(ClipboardFileEgressItem::Failed(
                ClipboardFileEgressFailure::ByteCapacity
            ))
        ));
    }

    #[hbb_common::tokio::test(flavor = "current_thread")]
    async fn r_s11gz_file_clipboard_egress_wakes_and_receiver_retirement_is_final() {
        let (sender, mut receiver) = clipboard_file_egress_channel();
        let waiting = hbb_common::tokio::spawn(async move { receiver.recv().await });
        hbb_common::tokio::task::yield_now().await;
        assert!(!waiting.is_finished());
        sender.send(scalar(7)).unwrap();
        assert!(matches!(
            waiting.await.unwrap(),
            Some(ClipboardFileEgressItem::Message(
                ClipboardFile::FormatListResponse { msg_flags: 7 }
            ))
        ));

        let (sender, receiver) = clipboard_file_egress_channel();
        let stale = sender.clone();
        drop(receiver);
        assert_eq!(
            stale.send(scalar(8)),
            Err(ClipboardFileEgressAdmissionError::ReceiverGone)
        );

        let (sender, mut receiver) = clipboard_file_egress_channel();
        drop(sender);
        assert!(receiver.recv().await.is_none());
    }

    #[test]
    fn r_s11gz_viewer_routes_are_fresh_negative_and_controlled_routes_are_disjoint() {
        let _turn = VIEWER_ROUTES.lock().unwrap();
        let peer = "r-s11gz-exact-viewer-round";
        let (first_id, first_receiver, first_lease) = register_cliprdr_viewer(peer);
        let (second_id, mut second_receiver, second_lease) = register_cliprdr_viewer(peer);
        assert!(first_id < 0 && second_id < first_id);
        assert!(!Arc::ptr_eq(&first_receiver.state, &second_receiver.state));
        assert_eq!(current_cliprdr_viewer_id(peer), Some(second_id));

        let controlled_id = 2_000_000_001;
        let (mut controlled_receiver, controlled_lease) =
            register_cliprdr_controlled(controlled_id).unwrap();
        assert!(register_cliprdr_controlled(controlled_id).is_err());

        send_data_to_channel(second_id, scalar(21)).unwrap();
        send_data_to_channel(controlled_id, scalar(22)).unwrap();
        assert!(matches!(
            second_receiver.blocking_recv(),
            Some(ClipboardFileEgressItem::Message(
                ClipboardFile::FormatListResponse { msg_flags: 21 }
            ))
        ));
        assert!(matches!(
            controlled_receiver.blocking_recv(),
            Some(ClipboardFileEgressItem::Message(
                ClipboardFile::FormatListResponse { msg_flags: 22 }
            ))
        ));

        drop(second_lease);
        assert_eq!(current_cliprdr_viewer_id(peer), Some(first_id));
        drop(first_lease);
        assert_eq!(current_cliprdr_viewer_id(peer), None);
        drop(controlled_lease);
    }

    #[cfg(feature = "unix-file-copy-paste")]
    mod exchange_routes {
        use super::super::*;
        use crate::platform::unix::serv_files::{list_local_files, SharedFileList};

        struct Fixture(std::path::PathBuf);

        impl Fixture {
            fn new(content: &[u8]) -> Self {
                let path = std::env::temp_dir().join(format!(
                    "clipboard-exchange-{}-{:016x}",
                    std::process::id(),
                    rand::random::<u64>()
                ));
                std::fs::write(&path, content).unwrap();
                Self(path)
            }

            fn list(&self) -> SharedFileList {
                list_local_files(&[self.0.to_string_lossy().into_owned()]).unwrap()
            }
        }

        impl Drop for Fixture {
            fn drop(&mut self) {
                std::fs::remove_file(&self.0).unwrap();
            }
        }

        const FORMAT: i32 = 49334;

        fn formats() -> ClipboardFile {
            ClipboardFile::FormatList {
                format_list: vec![
                    (
                        FORMAT,
                        crate::exchange::FILE_GROUP_DESCRIPTOR_FORMAT.to_owned(),
                    ),
                    (49267, crate::exchange::FILE_CONTENTS_FORMAT.to_owned()),
                ],
            }
        }

        const FETCH: ClipboardFile = ClipboardFile::FormatDataRequest {
            requested_format_id: FORMAT,
        };

        #[test]
        fn announced_files_belong_to_the_viewer_connections_told_about_them() {
            let _turn = super::VIEWER_ROUTES.lock().unwrap();
            let first_file = Fixture::new(b"first");
            let second_file = Fixture::new(b"second");
            let (told, _told_receiver, _told_lease) = register_cliprdr_viewer("exchange-told");
            let controlled = 2_000_200_001;
            let (_controlled_receiver, _controlled_lease) =
                register_cliprdr_controlled(controlled).unwrap();

            let first = first_file.list();
            announce_files_to_viewers(first.clone(), formats());
            let (later, _later_receiver, _later_lease) = register_cliprdr_viewer("exchange-later");

            for refused in [later, controlled, 0] {
                assert!(admit_peer_message(refused, &FETCH).is_err());
                assert!(serve_announced_files(refused).is_none());
            }
            let fetch = || {
                admit_peer_message(told, &FETCH)?;
                assert!(served_files(told).is_none(), "a request is not an answer");
                Ok::<_, CliprdrError>(serve_announced_files(told).unwrap())
            };
            assert!(served_files(told).is_none(), "announcing is not sending");
            assert!(Arc::ptr_eq(&fetch().unwrap(), &first));

            // A paste in progress keeps its list until the peer asks for the newer one.
            let second = second_file.list();
            announce_files_to_viewers(second.clone(), formats());
            assert!(Arc::ptr_eq(&served_files(told).unwrap(), &first));
            assert!(Arc::ptr_eq(&fetch().unwrap(), &second));
            assert!(Arc::ptr_eq(&served_files(told).unwrap(), &second));

            retire_file_exchange(told);
            assert!(served_files(told).is_none());
            assert!(Arc::ptr_eq(&fetch().unwrap(), &second));
        }

        #[test]
        fn the_same_copy_has_the_same_list_for_a_while_and_then_what_is_in_the_folder() {
            let _turn = super::VIEWER_ROUTES.lock().unwrap();
            let folder = std::env::temp_dir().join(format!("paste-again-{}", std::process::id()));
            std::fs::create_dir(&folder).unwrap();
            std::fs::write(folder.join("a"), "a").unwrap();
            let files = crate::platform::unix::serv_files::list_local_files(&[folder.to_str().unwrap().to_owned()]).unwrap();
            let (viewer, _receiver, _lease) = register_cliprdr_viewer("exchange-again");
            announce_files_to_viewers(files.clone(), formats());
            let ask = || {
                admit_peer_message(viewer, &FETCH).unwrap();
                let files = renew_announced_files(viewer).unwrap();
                let names = files.lock().file_list_pdu(viewer, false).len() / 592;
                (files, names)
            };
            assert_eq!(ask().1, 2);
            std::fs::write(folder.join("b"), "b").unwrap();
            assert!(!announced_files_are_old(viewer));
            assert!(Arc::ptr_eq(&ask().0, &files), "a paste may still go on");

            files.lock().make_older();
            assert!(announced_files_are_old(viewer));
            let (renewed, names) = ask();
            assert_eq!(names, 3, "the new file is missing");
            assert!(!announced_files_are_old(viewer) && Arc::ptr_eq(&ask().0, &renewed));
            assert!(Arc::ptr_eq(&served_files(viewer).unwrap(), &renewed));

            // The folder is gone: the paste says so for each file.
            std::fs::remove_dir_all(&folder).unwrap();
            renewed.lock().make_older();
            assert!(Arc::ptr_eq(&ask().0, &renewed));
        }

        #[test]
        fn files_copied_before_a_connection_are_announced_to_it_alone() {
            let _turn = super::VIEWER_ROUTES.lock().unwrap();
            let file = Fixture::new(b"content");
            let (old, _old_receiver, _old_lease) = register_cliprdr_viewer("exchange-old");
            let (new, mut receiver, _new_lease) = register_cliprdr_viewer("exchange-new");
            let files = file.list();
            announce_files(new, files.clone(), formats());
            assert!(matches!(
                receiver.blocking_recv(),
                Some(ClipboardFileEgressItem::Message(ClipboardFile::FormatList { .. }))
            ));
            admit_peer_message(new, &FETCH).unwrap();
            assert!(Arc::ptr_eq(&serve_announced_files(new).unwrap(), &files));
            assert!(admit_peer_message(old, &FETCH).is_err());
        }

        #[test]
        fn a_replacement_round_inherits_no_files() {
            let _turn = super::VIEWER_ROUTES.lock().unwrap();
            let file = Fixture::new(b"content");
            let (old, receiver, lease) = register_cliprdr_viewer("exchange-round");
            announce_files_to_viewers(file.list(), formats());
            admit_peer_message(old, &FETCH).unwrap();
            assert!(serve_announced_files(old).is_some());
            drop(receiver);
            drop(lease);
            assert!(served_files(old).is_none());
            let (new, _receiver, _lease) = register_cliprdr_viewer("exchange-round");
            assert!(admit_peer_message(new, &FETCH).is_err());
        }

        #[test]
        fn one_connection_cannot_answer_another() {
            let _turn = super::VIEWER_ROUTES.lock().unwrap();
            let (asked, _asked_receiver, _asked_lease) = register_cliprdr_viewer("exchange-asked");
            let (other, _other_receiver, _other_lease) = register_cliprdr_viewer("exchange-other");
            send_data_to_channel(
                asked,
                ClipboardFile::FormatDataRequest {
                    requested_format_id: 1,
                },
            )
            .unwrap();
            let list = ClipboardFile::FormatDataResponse {
                msg_flags: 1,
                format_data: Vec::new(),
            };
            assert!(admit_peer_message(other, &list).is_err());
            admit_peer_message(asked, &list).unwrap();
            assert!(admit_peer_message(asked, &list).is_err());
        }
    }

    #[test]
    fn r_s11it_controlled_route_collision_mints_no_generation_or_channel() {
        let controlled_id = 2_000_100_006;
        let (receiver, lease) = register_cliprdr_controlled(controlled_id).unwrap();
        let generation_after_admission = *CLIPBOARD_FILE_ROUTE_GENERATION.lock().unwrap();
        let channels_after_admission =
            CLIPBOARD_FILE_EGRESS_CHANNEL_MINTS.load(std::sync::atomic::Ordering::Relaxed);

        assert!(register_cliprdr_controlled(controlled_id).is_err());
        assert_eq!(
            *CLIPBOARD_FILE_ROUTE_GENERATION.lock().unwrap(),
            generation_after_admission
        );
        assert_eq!(
            CLIPBOARD_FILE_EGRESS_CHANNEL_MINTS.load(std::sync::atomic::Ordering::Relaxed),
            channels_after_admission
        );

        drop(receiver);
        drop(lease);
    }
}
