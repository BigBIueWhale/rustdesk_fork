use crate::ipc;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use crate::ipc::Connection;
use crate::ipc::Data;
#[cfg(target_os = "windows")]
use crate::{clipboard::ClipboardSide, ipc::ClipboardNonFile};
#[cfg(target_os = "windows")]
use clipboard::ContextSend;
#[cfg(target_os = "windows")]
use hbb_common::config::keys::*;
#[cfg(not(any(target_os = "ios")))]
use hbb_common::fs::serialize_transfer_job;
use hbb_common::{
    allow_err, bail,
    config::Config,
    fs::{self, get_string, DigestCheckResult},
    log,
    message_proto::*,
    tokio::{
        self,
        sync::{mpsc, OwnedSemaphorePermit, Semaphore},
        task::spawn_blocking,
    },
    ResultType,
};
use serde_derive::Serialize;
#[cfg(any(target_os = "android", target_os = "ios", feature = "flutter"))]
use std::iter::FromIterator;
#[cfg(not(any(target_os = "ios")))]
use std::path::PathBuf;
use std::{
    collections::{HashMap, VecDeque},
    fmt,
    io::{self, Write},
    ops::{Deref, DerefMut},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex as StdMutex, OnceLock, RwLock,
    },
};
#[cfg(not(target_os = "ios"))]
use std::sync::mpsc as std_mpsc;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CmConnectionTerminal {
    Close,
    Disconnected,
}

impl CmConnectionTerminal {
    pub(crate) fn into_data(self) -> ipc::Data {
        match self {
            Self::Close => ipc::Data::Close,
            Self::Disconnected => ipc::Data::Disconnected,
        }
    }
}

// R-S11gy: desktop CM results cross two in-process ownership hops (producer -> CM IPC and
// CM IPC -> Connection); Android uses the second shape directly. Keep one common nonblocking,
// count-and-byte-bounded, exact-connection mailbox so a stalled consumer cannot turn either hop
// into ambient process-lifetime retention. ReadBlock bytes are serde-skipped and counted separately.
const CM_EGRESS_WAKE_CAPACITY: usize = 1;
const CM_EGRESS_MAX_MESSAGES: usize = 256;
const CM_EGRESS_MAX_MESSAGE_BYTES: usize =
    ipc::CM_IPC_MAX_FRAME_BYTES + ipc::CM_FILE_BLOCK_MAX_FRAME_BYTES;
const CM_EGRESS_MAX_QUEUED_BYTES: usize = CM_EGRESS_MAX_MESSAGE_BYTES * 2
    + std::mem::size_of::<QueuedCmEgress>() * CM_EGRESS_MAX_MESSAGES;

#[derive(Clone, Copy)]
struct CmEgressLimits {
    max_messages: usize,
    max_message_bytes: usize,
    max_queued_bytes: usize,
}

const CM_EGRESS_LIMITS: CmEgressLimits = CmEgressLimits {
    max_messages: CM_EGRESS_MAX_MESSAGES,
    max_message_bytes: CM_EGRESS_MAX_MESSAGE_BYTES,
    max_queued_bytes: CM_EGRESS_MAX_QUEUED_BYTES,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CmEgressFailure {
    WrongMessageClass,
    MessageTooLarge,
    MessageCapacity,
    ByteCapacity,
    Encoding,
    AccountingOverflow,
    StorageUnavailable,
}

impl fmt::Display for CmEgressFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let reason = match self {
            Self::WrongMessageClass => "unexpected message class",
            Self::MessageTooLarge => "message exceeds the encoded-byte ceiling",
            Self::MessageCapacity => "message-count capacity reached",
            Self::ByteCapacity => "retained-byte capacity reached",
            Self::Encoding => "message size could not be encoded",
            Self::AccountingOverflow => "resource accounting overflowed",
            Self::StorageUnavailable => "queue storage is unavailable",
        };
        write!(f, "connection-manager egress {reason}")
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CmEgressAdmissionError {
    Failed(CmEgressFailure),
    ReceiverGone,
}

impl fmt::Display for CmEgressAdmissionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Failed(failure) => write!(f, "{failure}"),
            Self::ReceiverGone => write!(f, "connection-manager egress receiver is gone"),
        }
    }
}

impl std::error::Error for CmEgressAdmissionError {}

struct CmEgressSizeCounter {
    bytes: usize,
    limit: usize,
    failure: Option<CmEgressFailure>,
}

impl Write for CmEgressSizeCounter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let Some(next) = self.bytes.checked_add(buf.len()) else {
            self.failure = Some(CmEgressFailure::AccountingOverflow);
            return Err(io::Error::new(
                io::ErrorKind::Other,
                "CM egress size overflow",
            ));
        };
        if next > self.limit {
            self.failure = Some(CmEgressFailure::MessageTooLarge);
            return Err(io::Error::new(
                io::ErrorKind::Other,
                "CM egress message too large",
            ));
        }
        self.bytes = next;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn is_cm_egress_data(data: &Data) -> bool {
    match data {
        Data::Close
        | Data::CmErr(_)
        | Data::CmLost
        | Data::CmIsBusy
        | Data::ChatMessage { .. }
        | Data::CmFileResponse(_)
        | Data::FileTransferLog(_)
        | Data::VoiceCallCommand(_) => true,
        #[cfg(target_os = "windows")]
        Data::ClipboardFile(_) | Data::CopiedFilesFollow | Data::NoCopiedFiles { .. } | Data::ClipboardIsClosed => true,
        _ => false,
    }
}

fn cm_egress_encoded_bytes(data: &Data, limit: usize) -> Result<usize, CmEgressFailure> {
    let raw_bytes = match data {
        Data::CmFileResponse(envelope) => envelope.response.content().map_or(0, |data| data.len()),
        _ => 0,
    };
    if raw_bytes > ipc::CM_FILE_BLOCK_MAX_FRAME_BYTES {
        return Err(CmEgressFailure::MessageTooLarge);
    }
    let mut counter = CmEgressSizeCounter {
        bytes: 0,
        limit: limit.min(ipc::CM_IPC_MAX_FRAME_BYTES),
        failure: None,
    };
    if serde_json::to_writer(&mut counter, data).is_err() {
        return Err(counter.failure.unwrap_or(CmEgressFailure::Encoding));
    }
    counter
        .bytes
        .checked_add(raw_bytes)
        .filter(|bytes| *bytes <= limit)
        .ok_or(CmEgressFailure::MessageTooLarge)
}

struct QueuedCmEgress {
    data: Data,
    retained_bytes: usize,
}

struct CmEgressState {
    queue: VecDeque<QueuedCmEgress>,
    queued_bytes: usize,
    terminal: Option<CmEgressFailure>,
    receiver_open: bool,
}

impl Default for CmEgressState {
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
pub(crate) struct CmEgressSender {
    state: Arc<StdMutex<CmEgressState>>,
    wake: mpsc::Sender<()>,
    limits: CmEgressLimits,
}

pub(crate) struct CmEgressReceiver {
    state: Arc<StdMutex<CmEgressState>>,
    wake: mpsc::Receiver<()>,
}

pub(crate) enum CmEgressItem {
    Data(Data),
    Failed(CmEgressFailure),
}

pub(crate) fn cm_egress_channel() -> (CmEgressSender, CmEgressReceiver) {
    cm_egress_channel_with_limits(CM_EGRESS_LIMITS)
}

fn cm_egress_channel_with_limits(limits: CmEgressLimits) -> (CmEgressSender, CmEgressReceiver) {
    let state = Arc::new(StdMutex::new(CmEgressState::default()));
    let (wake, receiver) = mpsc::channel(CM_EGRESS_WAKE_CAPACITY);
    (
        CmEgressSender {
            state: Arc::clone(&state),
            wake,
            limits,
        },
        CmEgressReceiver {
            state,
            wake: receiver,
        },
    )
}

fn lock_cm_egress(state: &StdMutex<CmEgressState>) -> std::sync::MutexGuard<'_, CmEgressState> {
    match state.lock() {
        Ok(state) => state,
        Err(poisoned) => {
            log::error!("connection-manager egress state was poisoned");
            poisoned.into_inner()
        }
    }
}

impl CmEgressSender {
    fn wake_receiver(&self) -> Result<(), CmEgressAdmissionError> {
        match self.wake.try_send(()) {
            Ok(()) | Err(mpsc::error::TrySendError::Full(_)) => Ok(()),
            Err(mpsc::error::TrySendError::Closed(_)) => {
                let mut state = lock_cm_egress(&self.state);
                state.receiver_open = false;
                state.queue.clear();
                state.queued_bytes = 0;
                Err(CmEgressAdmissionError::ReceiverGone)
            }
        }
    }

    fn fail_with_state(
        &self,
        mut state: std::sync::MutexGuard<'_, CmEgressState>,
        failure: CmEgressFailure,
    ) -> Result<(), CmEgressAdmissionError> {
        if !state.receiver_open {
            return Err(CmEgressAdmissionError::ReceiverGone);
        }
        if let Some(existing) = state.terminal {
            return Err(CmEgressAdmissionError::Failed(existing));
        }
        state.queue.clear();
        state.queued_bytes = 0;
        state.terminal = Some(failure);
        drop(state);
        self.wake_receiver()?;
        Err(CmEgressAdmissionError::Failed(failure))
    }

    fn fail(&self, failure: CmEgressFailure) -> Result<(), CmEgressAdmissionError> {
        self.fail_with_state(lock_cm_egress(&self.state), failure)
    }

    pub(crate) fn send(&self, mut data: Data) -> Result<(), CmEgressAdmissionError> {
        // Exact responses have no coalescing semantics. Any refusal retires the complete mailbox;
        // continuing after one response disappeared would make CM and Connection state diverge.
        if !is_cm_egress_data(&data) {
            return self.fail(CmEgressFailure::WrongMessageClass);
        }
        {
            let state = lock_cm_egress(&self.state);
            if !state.receiver_open {
                return Err(CmEgressAdmissionError::ReceiverGone);
            }
            if let Some(failure) = state.terminal {
                return Err(CmEgressAdmissionError::Failed(failure));
            }
        }
        let encoded_bytes = match cm_egress_encoded_bytes(&data, self.limits.max_message_bytes) {
            Ok(bytes) => bytes,
            Err(failure) => return self.fail(failure),
        };
        let retained_bytes = match encoded_bytes.checked_add(std::mem::size_of::<QueuedCmEgress>())
        {
            Some(bytes) => bytes,
            None => return self.fail(CmEgressFailure::AccountingOverflow),
        };
        {
            let mut state = lock_cm_egress(&self.state);
            if !state.receiver_open {
                return Err(CmEgressAdmissionError::ReceiverGone);
            }
            if let Some(failure) = state.terminal {
                return Err(CmEgressAdmissionError::Failed(failure));
            }
            let Some(next_count) = state.queue.len().checked_add(1) else {
                return self.fail_with_state(state, CmEgressFailure::AccountingOverflow);
            };
            if next_count > self.limits.max_messages {
                return self.fail_with_state(state, CmEgressFailure::MessageCapacity);
            }
            let Some(next_bytes) = state.queued_bytes.checked_add(retained_bytes) else {
                return self.fail_with_state(state, CmEgressFailure::AccountingOverflow);
            };
            if next_bytes > self.limits.max_queued_bytes {
                return self.fail_with_state(state, CmEgressFailure::ByteCapacity);
            }
            if state.queue.try_reserve(1).is_err() {
                return self.fail_with_state(state, CmEgressFailure::StorageUnavailable);
            }
            if let Data::CmFileResponse(envelope) = &mut data {
                if let Some(data) = envelope.response.content_mut() {
                    // A raw view can otherwise keep an unrelated, much larger IPC buffer alive.
                    let mut owned = Vec::new();
                    if owned.try_reserve_exact(data.len()).is_err() {
                        return self.fail_with_state(state, CmEgressFailure::StorageUnavailable);
                    }
                    owned.extend_from_slice(data.as_ref());
                    *data = owned.into();
                }
            }
            state.queue.push_back(QueuedCmEgress {
                data,
                retained_bytes,
            });
            state.queued_bytes = next_bytes;
        }
        self.wake_receiver()
    }
}

impl CmEgressReceiver {
    fn take_next(&mut self) -> Result<Option<CmEgressItem>, ()> {
        let mut state = lock_cm_egress(&self.state);
        if let Some(failure) = state.terminal.take() {
            state.receiver_open = false;
            state.queue.clear();
            state.queued_bytes = 0;
            return Ok(Some(CmEgressItem::Failed(failure)));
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
            return Ok(Some(CmEgressItem::Failed(
                CmEgressFailure::AccountingOverflow,
            )));
        };
        state.queued_bytes = next_bytes;
        Ok(Some(CmEgressItem::Data(queued.data)))
    }

    pub(crate) async fn recv(&mut self) -> Option<CmEgressItem> {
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
}

impl Drop for CmEgressReceiver {
    fn drop(&mut self) {
        self.wake.close();
        let mut state = lock_cm_egress(&self.state);
        state.receiver_open = false;
        state.queue.clear();
        state.queued_bytes = 0;
        state.terminal = None;
    }
}

#[cfg(not(any(target_os = "ios")))]
const MAX_CONCURRENT_FILE_METADATA_SCANS: usize = 4;
#[cfg(not(any(target_os = "ios")))]
static FILE_METADATA_SCAN_SEMAPHORE: OnceLock<Arc<Semaphore>> = OnceLock::new();

#[cfg(not(any(target_os = "ios")))]
pub fn try_acquire_file_metadata_scan() -> Result<OwnedSemaphorePermit, String> {
    let semaphore = FILE_METADATA_SCAN_SEMAPHORE
        .get_or_init(|| Arc::new(Semaphore::new(MAX_CONCURRENT_FILE_METADATA_SCANS)))
        .clone();
    semaphore.try_acquire_owned().map_err(|_| {
        format!(
            "file metadata scan rejected: {} concurrent scans already active",
            MAX_CONCURRENT_FILE_METADATA_SCANS
        )
    })
}

#[derive(Serialize, Clone)]
pub struct Client {
    pub id: i32,
    pub registry_generation: i64,
    pub authorized: bool,
    pub disconnected: bool,
    #[serde(rename = "elapsed_seconds")]
    duration: CmConnectionDuration,
    pub is_file_transfer: bool,
    pub is_view_camera: bool,
    pub is_terminal: bool,
    /// The session ignores what comes from here, so there is no button that would end it.
    pub only_shown: bool,
    pub port_forward: String,
    pub conn_type: ipc::CmAuthConnType,
    pub name: String,
    pub peer_id: String,
    pub keyboard: bool,
    pub clipboard: bool,
    pub audio: bool,
    pub file: bool,
    pub privacy_mode: bool,
    pub in_voice_call: bool,
    pub incoming_voice_call: bool,
    pub voice_call_id: i64,
    #[serde(skip)]
    last_voice_call_id: i64,
    #[serde(skip)]
    source_generation: u64,
    #[serde(skip)]
    cm_auth_token: String,
    #[serde(skip)]
    #[cfg(not(any(target_os = "ios")))]
    tx: CmEgressSender,
}

#[derive(Clone)]
enum CmConnectionDuration {
    Running(Option<hbb_common::connection_time::BootTime>),
    Finished(Option<std::time::Duration>),
}

impl CmConnectionDuration {
    fn elapsed(&self) -> Option<std::time::Duration> {
        match self {
            Self::Running(Some(start)) => match start.elapsed() {
                Ok(elapsed) => Some(elapsed),
                Err(error) => {
                    log::error!("Connection duration is unavailable: {error}");
                    None
                }
            },
            Self::Running(None) => None,
            Self::Finished(elapsed) => *elapsed,
        }
    }

    fn finish(&mut self) {
        *self = Self::Finished(self.elapsed());
    }
}

impl serde::Serialize for CmConnectionDuration {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serde::Serialize::serialize(&self.elapsed().map(|elapsed| elapsed.as_secs()), serializer)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct CmClientOwner {
    id: i32,
    generation: i64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CmClientAdmissionError {
    InvalidConnectionId,
    MissingAuthorityToken,
    GenerationExhausted,
    StaleSourceGeneration,
    ActiveIdCollision,
    FileOperationInFlight,
    CallbackAdmissionFailed,
    AdmissionReservationLost,
}

impl fmt::Display for CmClientAdmissionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let reason = match self {
            Self::InvalidConnectionId => "connection ID is not positive",
            Self::MissingAuthorityToken => "connection authority token is empty",
            Self::GenerationExhausted => "client registry generation is exhausted",
            Self::StaleSourceGeneration => "client source generation is stale",
            Self::ActiveIdCollision => "connection ID is owned by an active peer generation",
            Self::FileOperationInFlight => "connection ID has an unfinished file operation",
            Self::CallbackAdmissionFailed => "connection owner was not admitted by its callback receiver",
            Self::AdmissionReservationLost => "connection admission reservation was lost",
        };
        write!(f, "{reason}")
    }
}

#[derive(Default)]
struct CmClientRegistry {
    clients: HashMap<i32, Client>,
    generation: i64,
    in_flight_file_operations: HashMap<i32, i64>,
    pending_admissions: HashMap<i32, i64>,
}

impl CmClientRegistry {
    fn prepare_admission(
        &mut self,
        client: &mut Client,
        source_generation: u64,
    ) -> Result<CmClientOwner, CmClientAdmissionError> {
        if client.id <= 0 {
            return Err(CmClientAdmissionError::InvalidConnectionId);
        }
        if client.cm_auth_token.is_empty() {
            return Err(CmClientAdmissionError::MissingAuthorityToken);
        }
        if self.in_flight_file_operations.contains_key(&client.id) {
            return Err(CmClientAdmissionError::FileOperationInFlight);
        }
        if self.pending_admissions.contains_key(&client.id) {
            return Err(CmClientAdmissionError::ActiveIdCollision);
        }
        if let Some(current) = self.clients.get(&client.id) {
            if source_generation < current.source_generation {
                return Err(CmClientAdmissionError::StaleSourceGeneration);
            }
            if source_generation == current.source_generation && !current.disconnected {
                return Err(CmClientAdmissionError::ActiveIdCollision);
            }
        }
        let generation = self
            .generation
            .checked_add(1)
            .ok_or(CmClientAdmissionError::GenerationExhausted)?;
        self.generation = generation;
        client.registry_generation = generation;
        client.source_generation = source_generation;
        if !client.authorized {
            client.duration = CmConnectionDuration::Finished(Some(std::time::Duration::ZERO));
        }
        self.pending_admissions.insert(client.id, generation);
        Ok(CmClientOwner {
            id: client.id,
            generation,
        })
    }

    fn commit_admission(
        &mut self,
        client: &Client,
        owner: CmClientOwner,
    ) -> Result<Option<Client>, CmClientAdmissionError> {
        if self.pending_admissions.get(&owner.id) != Some(&owner.generation)
            || client.id != owner.id
            || client.registry_generation != owner.generation
        {
            return Err(CmClientAdmissionError::AdmissionReservationLost);
        }
        self.pending_admissions.remove(&owner.id);
        self.clients
            .retain(|_, current| !(current.disconnected && current.peer_id == client.peer_id));
        Ok(self.clients.insert(client.id, client.clone()))
    }

    fn abort_admission(&mut self, owner: CmClientOwner) {
        if self.pending_admissions.get(&owner.id) == Some(&owner.generation) {
            self.pending_admissions.remove(&owner.id);
        }
    }

    #[cfg(test)]
    fn admit(
        &mut self,
        client: &mut Client,
        source_generation: u64,
    ) -> Result<(CmClientOwner, Option<Client>), CmClientAdmissionError> {
        let owner = self.prepare_admission(client, source_generation)?;
        let replaced = self.commit_admission(client, owner)?;
        Ok((owner, replaced))
    }

    fn record_is_current(&self, owner: CmClientOwner) -> bool {
        self.clients
            .get(&owner.id)
            .map(|client| client.registry_generation == owner.generation)
            .unwrap_or(false)
    }

    fn is_current(&self, owner: CmClientOwner) -> bool {
        !self.pending_admissions.contains_key(&owner.id) && self.record_is_current(owner)
    }

    fn begin_file_operation(&mut self, owner: CmClientOwner) -> bool {
        if !self.is_current(owner) || self.in_flight_file_operations.contains_key(&owner.id) {
            return false;
        }
        self.in_flight_file_operations.insert(owner.id, owner.generation);
        true
    }

    fn finish_file_operation(&mut self, owner: CmClientOwner) -> bool {
        if self.in_flight_file_operations.get(&owner.id) != Some(&owner.generation) {
            return false;
        }
        self.in_flight_file_operations.remove(&owner.id);
        true
    }

    fn current_mut(&mut self, owner: CmClientOwner) -> Option<&mut Client> {
        if self.pending_admissions.contains_key(&owner.id) {
            return None;
        }
        self.clients
            .get_mut(&owner.id)
            .filter(|client| client.registry_generation == owner.generation)
    }

    fn update_voice_call(
        &mut self,
        owner: CmClientOwner,
        event: ipc::CmVoiceCallEvent,
    ) -> Option<Client> {
        let client = self
            .current_mut(owner)
            .filter(|client| !client.disconnected && client.conn_type.allows_voice_call())?;
        match event {
            ipc::CmVoiceCallEvent::Incoming { call_id } => {
                if call_id <= 0
                    || call_id <= client.last_voice_call_id
                    || client.voice_call_id != 0
                    || client.incoming_voice_call
                    || client.in_voice_call
                {
                    return None;
                }
                client.voice_call_id = call_id;
                client.last_voice_call_id = call_id;
                client.incoming_voice_call = true;
                client.in_voice_call = false;
            }
            ipc::CmVoiceCallEvent::Started { call_id } => {
                if call_id <= 0
                    || call_id != client.voice_call_id
                    || !client.incoming_voice_call
                    || client.in_voice_call
                {
                    return None;
                }
                client.incoming_voice_call = false;
                client.in_voice_call = true;
            }
            ipc::CmVoiceCallEvent::Closed { call_id, .. } => {
                if call_id <= 0
                    || call_id != client.voice_call_id
                    || client.incoming_voice_call == client.in_voice_call
                {
                    return None;
                }
                client.voice_call_id = 0;
                client.incoming_voice_call = false;
                client.in_voice_call = false;
            }
        }
        Some(client.clone())
    }

    fn retire(&mut self, owner: CmClientOwner, close: bool) -> bool {
        if !self.record_is_current(owner) {
            return false;
        }
        if close {
            self.clients.remove(&owner.id);
        } else if let Some(client) = self.clients.get_mut(&owner.id) {
            client.duration.finish();
            client.disconnected = true;
        }
        true
    }
}

struct CmPendingAdmission {
    owner: CmClientOwner,
    armed: bool,
}

impl CmPendingAdmission {
    fn new(owner: CmClientOwner) -> Self {
        Self { owner, armed: true }
    }

    fn commit(mut self, client: &Client) -> Result<Option<Client>, CmClientAdmissionError> {
        let replaced = CLIENTS.write().unwrap().commit_admission(client, self.owner)?;
        self.armed = false;
        Ok(replaced)
    }
}

impl Drop for CmPendingAdmission {
    fn drop(&mut self) {
        if self.armed {
            CLIENTS.write().unwrap().abort_admission(self.owner);
        }
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
struct IpcTaskRunner<T: InvokeUiCM, S> {
    stream: ipc::ConnectionTmpl<S>,
    cm: ConnectionManager<T>,
    tx: CmEgressSender,
    rx: CmEgressReceiver,
    close: bool,
    conn_id: i32,
    client_owner: Option<CmClientTaskOwner<T>>,
    file_authority: CmFileAuthority,
    cm_auth_token: String,
    #[cfg(target_os = "windows")]
    file_transfer_enabled: bool,
    #[cfg(target_os = "windows")]
    file_transfer_enabled_peer: bool,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn cm_message_is_admissible_before_login(data: &Data) -> bool {
    match data {
        Data::Login { .. } | Data::Close | Data::Disconnected => true,
        #[cfg(target_os = "windows")]
        Data::AuthorizedClipboardNonFile { .. } => true,
        // The options of a login are applied before the login is announced here. This one only sets
        // a switch of this pipe connection, which does nothing without a valid login.
        #[cfg(target_os = "windows")]
        Data::ClipboardFileEnabled(_) => true,
        _ => false,
    }
}

#[cfg(not(any(target_os = "ios")))]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct CmFileAuthority {
    conn_id: i32,
    allows_fs: bool,
    token_valid: bool,
}

#[cfg(not(any(target_os = "ios")))]
impl CmFileAuthority {
    fn absent() -> Self {
        Self::default()
    }

    fn from_login(
        id: i32,
        authorized: bool,
        conn_type: ipc::CmAuthConnType,
        file: bool,
        authority: ipc::CmConnectionAuthority,
    ) -> Self {
        Self {
            conn_id: id,
            allows_fs: id > 0
                && authorized
                && file
                && authority.valid
                && authority.file
                && conn_type.allows_file_authority(),
            token_valid: authority.valid,
        }
    }

    fn allows_fs(self, token_matches: bool) -> bool {
        self.allows_fs && self.token_valid && token_matches
    }
}

#[cfg(not(any(target_os = "ios")))]
struct CmTransferJob {
    generation: u64,
    job: fs::TransferJob,
    /// The question about a file whose part another job has. It is answered after a tick.
    waiting_request: Option<u64>,
    /// How many messages of a read job the line has not taken yet.
    on_the_way: usize,
}

/// How many messages the read jobs of a connection make ahead of the line. A line can be slower than any drive, and
/// what is made ahead takes memory and delays every other answer. A few hide the way through two processes.
#[cfg(not(any(target_os = "ios")))]
const MAX_READS_ON_THE_WAY: usize = 4;

#[cfg(not(any(target_os = "ios")))]
fn can_read_on(jobs: &[CmTransferJob]) -> bool {
    jobs.iter().map(|transfer| transfer.on_the_way).sum::<usize>() < MAX_READS_ON_THE_WAY
        && jobs.iter().any(|transfer| transfer.job.is_read_step_ready())
}

#[cfg(not(any(target_os = "ios")))]
#[derive(Clone, Copy)]
struct CmFileResponder<'a> {
    tx: &'a CmEgressSender,
    conn_id: i32,
    cm_auth_token: &'a str,
}

#[cfg(not(any(target_os = "ios")))]
impl CmFileResponder<'_> {
    fn send(self, response: ipc::CmFileResponseKind) -> Result<(), CmEgressAdmissionError> {
        self.tx.send(Data::CmFileResponse(ipc::CmFileResponse {
            conn_id: self.conn_id,
            cm_auth_token: self.cm_auth_token.to_owned(),
            response: Box::new(response),
        }))
    }
}

#[cfg(not(any(target_os = "ios")))]
fn cm_file_entry_type(entry_type: FileType) -> ipc::CmFileEntryType {
    match entry_type {
        FileType::Dir => ipc::CmFileEntryType::Directory,
        FileType::DirLink => ipc::CmFileEntryType::DirectoryLink,
        FileType::DirDrive => ipc::CmFileEntryType::DirectoryDrive,
        FileType::File => ipc::CmFileEntryType::File,
        FileType::FileLink => ipc::CmFileEntryType::FileLink,
    }
}

#[cfg(not(any(target_os = "ios")))]
fn cm_file_directory(directory: FileDirectory) -> Result<ipc::CmFileDirectory, String> {
    let mut entries = Vec::new();
    entries.try_reserve_exact(directory.entries.len())
        .map_err(|_| "Not enough memory for directory entries".to_owned())?;
    for entry in directory.entries {
        let entry_type = entry
            .entry_type
            .enum_value()
            .map_err(|value| format!("unknown file entry type {value}"))?;
        entries.push(ipc::CmFileEntry {
            entry_type: cm_file_entry_type(entry_type),
            name: entry.name,
            is_hidden: entry.is_hidden,
            size: entry.size,
            modified_time: entry.modified_time,
        });
    }
    Ok(ipc::CmFileDirectory {
        id: directory.id,
        path: directory.path,
        entries,
        piece: directory.piece.into_option().map(Into::into),
    })
}

#[cfg(not(any(target_os = "ios")))]
fn received_files(files: Vec<ipc::CmReceiveFile>) -> Vec<FileEntry> {
    files.into_iter().map(|file| FileEntry {
        name: file.name,
        size: file.size,
        modified_time: file.modified_time,
        ..Default::default()
    }).collect()
}

#[cfg(not(any(target_os = "ios")))]
fn cm_file_directories(directories: Vec<FileDirectory>) -> Result<Vec<ipc::CmFileDirectory>, String> {
    let mut converted = Vec::new();
    converted.try_reserve_exact(directories.len())
        .map_err(|_| "Not enough memory for directories".to_owned())?;
    for directory in directories {
        converted.push(cm_file_directory(directory)?);
    }
    Ok(converted)
}

lazy_static::lazy_static! {
    static ref CLIENTS: RwLock<CmClientRegistry> = Default::default();
    static ref CM_ADMISSION: StdMutex<()> = StdMutex::new(());
}

#[cfg(any(target_os = "android", test))]
pub(crate) fn with_cm_admission_barrier<T>(operation: impl FnOnce() -> T) -> T {
    let _admission_lock = CM_ADMISSION.lock().unwrap();
    operation()
}

#[cfg(not(target_os = "ios"))]
lazy_static::lazy_static! {
    static ref CM_FILE_OPERATION_CHANGED: tokio::sync::Notify = tokio::sync::Notify::new();
    static ref CM_FILE_OPERATION_LIMIT: Arc<Semaphore> =
        Arc::new(Semaphore::new(CM_FILE_OPERATION_DRAIN_CAPACITY));
}

#[cfg(not(target_os = "ios"))]
const CM_FILE_OPERATION_DRAIN_CAPACITY: usize = 32;

#[cfg(not(target_os = "ios"))]
struct CmFileOperationReaper {
    sender: std_mpsc::SyncSender<CmFileOperationJoin>,
    _thread: std::thread::JoinHandle<()>,
}

#[cfg(not(target_os = "ios"))]
struct CmFileOperationJoin {
    task: tokio::task::JoinHandle<()>,
    _permit: Arc<OwnedSemaphorePermit>,
    completion: Option<Box<dyn FnOnce() + Send>>,
}

#[cfg(not(target_os = "ios"))]
impl CmFileOperationJoin {
    fn complete(mut self) {
        if let Some(completion) = self.completion.take() {
            if let Err(_panic) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(completion)) {
                log::error!("CM file operation failed while retiring its joined owner");
                std::process::abort();
            }
        }
    }
}

#[cfg(not(target_os = "ios"))]
static CM_FILE_OPERATION_REAPER: OnceLock<
    Result<CmFileOperationReaper, String>,
> = OnceLock::new();

#[cfg(not(target_os = "ios"))]
fn cm_file_operation_reaper(
) -> Result<&'static std_mpsc::SyncSender<CmFileOperationJoin>, &'static str> {
    CM_FILE_OPERATION_REAPER
        .get_or_init(|| {
            // One reservation can retain a selected-operation join and, if its
            // result is abandoned, one receive-retirement join. Both keep the
            // same permit; neither creates another admissible connection slot.
            let (sender, receiver) =
                std_mpsc::sync_channel::<CmFileOperationJoin>(2 * CM_FILE_OPERATION_DRAIN_CAPACITY);
            std::thread::Builder::new()
                .name("rustdesk-cm-file-drain".to_owned())
                .spawn(move || {
                    while let Ok(mut join) = receiver.recv() {
                        if let Err(error) = hbb_common::futures::executor::block_on(&mut join.task) {
                            log::error!("CM file operation failed during cancellation drain: {error}");
                            std::process::abort();
                        }
                        join.complete();
                    }
                })
                .map(|thread| CmFileOperationReaper {
                    sender,
                    _thread: thread,
                })
                .map_err(|error| format!("cannot start CM file drain: {error}"))
        })
        .as_ref()
        .map(|reaper| &reaper.sender)
        .map_err(|error| {
            log::error!("{error}");
            "CM file drain is unavailable"
        })
}

#[cfg(not(target_os = "ios"))]
struct CmFileOperationTask {
    join: Option<CmFileOperationJoin>,
}

#[cfg(not(target_os = "ios"))]
impl CmFileOperationTask {
    async fn join(&mut self) -> Result<(), tokio::task::JoinError> {
        let result = match self.join.as_mut() {
            Some(join) => (&mut join.task).await,
            None => return Ok(()),
        };
        if let Err(error) = &result {
            log::error!("CM file operation lost its exact task: {error}");
            std::process::abort();
        }
        if let Some(join) = self.join.take() {
            join.complete();
        }
        result
    }
}

#[cfg(not(target_os = "ios"))]
impl Drop for CmFileOperationTask {
    fn drop(&mut self) {
        if let Some(join) = self.join.take() {
            let Ok(reaper) = cm_file_operation_reaper() else {
                log::error!("CM file operation lost its drain before handoff");
                std::process::abort();
            };
            if reaper.try_send(join).is_err() {
                log::error!("CM file-operation drain capacity or worker failed");
                std::process::abort();
            }
        }
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
static EXIT_ON_IDLE: AtomicBool = AtomicBool::new(false);

#[cfg(not(any(target_os = "ios")))]
fn cm_voice_call_sender(
    id: i32,
    registry_generation: i64,
    call_id: i64,
    incoming: bool,
) -> Option<CmEgressSender> {
    let owner = CmClientOwner {
        id,
        generation: registry_generation,
    };
    let clients = CLIENTS.read().unwrap();
    clients
        .clients
        .get(&id)
        .filter(|client| {
            clients.is_current(owner)
                && !client.disconnected
                && client.conn_type.allows_voice_call()
                && call_id > 0
                && client.voice_call_id == call_id
                && if incoming {
                    client.incoming_voice_call && !client.in_voice_call
                } else {
                    client.in_voice_call && !client.incoming_voice_call
                }
        })
        .map(|client| client.tx.clone())
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn set_exit_on_idle(exit_on_idle: bool) {
    EXIT_ON_IDLE.store(exit_on_idle, Ordering::SeqCst);
}

#[derive(Clone)]
pub struct ConnectionManager<T: InvokeUiCM> {
    pub ui_handler: T,
    source_generation: u64,
}

pub trait InvokeUiCM: Send + Clone + 'static + Sized {
    fn admit_connection(&self, client: &Client) -> Result<(), String>;

    fn publish_connection(&self, client: &Client);

    fn remove_connection(&self, id: i32, registry_generation: i64, close: bool);

    fn new_message(&self, id: i32, registry_generation: i64, text: String);

    fn change_theme(&self, dark: String);

    fn change_language(&self);

    fn update_voice_call_state(&self, client: &Client);

    fn file_transfer_log(
        &self,
        id: i32,
        registry_generation: i64,
        action: &str,
        log: &str,
    );
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Clone, Copy)]
struct NoUiCmHandler {
    /// Another process shows the session, and hears through it what happens to the files here.
    tells_session: bool,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl InvokeUiCM for NoUiCmHandler {
    fn admit_connection(&self, _client: &Client) -> Result<(), String> {
        Ok(())
    }

    fn publish_connection(&self, _client: &Client) {}

    fn remove_connection(&self, _id: i32, _registry_generation: i64, _close: bool) {}

    fn new_message(&self, _id: i32, _registry_generation: i64, _text: String) {}

    fn change_theme(&self, _dark: String) {}

    fn change_language(&self) {}

    fn update_voice_call_state(&self, _client: &Client) {}

    fn file_transfer_log(&self, id: i32, generation: i64, action: &str, log: &str) {
        if !self.tells_session { return; }
        let Some(tx) = sender_of(CmClientOwner { id, generation }) else { return };
        if let Err(error) = tx.send(Data::FileTransferLog((action.to_owned(), log.to_owned()))) {
            log::debug!("the session of these files has ended: {error}");
        }
    }
}

impl<T: InvokeUiCM> Deref for ConnectionManager<T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        &self.ui_handler
    }
}

impl<T: InvokeUiCM> DerefMut for ConnectionManager<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.ui_handler
    }
}

impl<T: InvokeUiCM> ConnectionManager<T> {
    pub fn new(ui_handler: T, source_generation: u64) -> Self {
        Self {
            ui_handler,
            source_generation,
        }
    }

    fn add_connection(
        &self,
        id: i32,
        is_file_transfer: bool,
        is_view_camera: bool,
        is_terminal: bool,
        only_shown: bool,
        port_forward: String,
        conn_type: ipc::CmAuthConnType,
        peer_id: String,
        name: String,
        authorized: bool,
        connected_at: Option<hbb_common::connection_time::BootTime>,
        keyboard: bool,
        clipboard: bool,
        audio: bool,
        file: bool,
        privacy_mode: bool,
        cm_auth_token: String,
        #[cfg(not(any(target_os = "ios")))] tx: CmEgressSender,
    ) -> Result<CmClientOwner, CmClientAdmissionError> {
        let mut client = Client {
            id,
            registry_generation: 0,
            authorized,
            disconnected: false,
            duration: CmConnectionDuration::Running(connected_at),
            is_file_transfer,
            is_view_camera,
            is_terminal,
            only_shown,
            port_forward,
            conn_type,
            name,
            peer_id,
            keyboard,
            clipboard,
            audio,
            file,
            privacy_mode,
            #[cfg(not(any(target_os = "ios")))]
            tx,
            in_voice_call: false,
            incoming_voice_call: false,
            voice_call_id: 0,
            last_voice_call_id: 0,
            source_generation: 0,
            cm_auth_token,
        };
        let _admission_lock = CM_ADMISSION.lock().unwrap();
        let owner = CLIENTS
            .write()
            .unwrap()
            .prepare_admission(&mut client, self.source_generation)?;
        let pending = CmPendingAdmission::new(owner);
        if let Err(error) = self.ui_handler.admit_connection(&client) {
            log::warn!("CM client callback admission rejected {}:{}: {}", id, owner.generation, error);
            return Err(CmClientAdmissionError::CallbackAdmissionFailed);
        }
        let replaced = pending.commit(&client)?;
        #[cfg(not(any(target_os = "ios")))]
        if let Some(replaced) = replaced.filter(|client| !client.disconnected) {
            if let Err(error) = replaced.tx.send(Data::Close) {
                log::debug!(
                    "superseded CM client {} was already terminal: {}",
                    replaced.id,
                    error
                );
            }
        }
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        SESSION_BEGINS.notify_one();
        self.ui_handler.publish_connection(&client);
        Ok(owner)
    }

    fn remove_connection(&self, owner: CmClientOwner, close: bool) {
        if !CLIENTS.write().unwrap().retire(owner, close) {
            log::debug!(
                "ignored stale CM client cleanup for {}:{}",
                owner.id,
                owner.generation
            );
            return;
        }

        #[cfg(target_os = "windows")]
        {
            crate::clipboard::try_empty_clipboard_files(ClipboardSide::Host, owner.id);
        }

        self.ui_handler
            .remove_connection(owner.id, owner.generation, close);

        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        if EXIT_ON_IDLE.load(Ordering::SeqCst) && CLIENTS.read().unwrap().clients.is_empty() {
            log::info!("R-T4: no-ui connection manager idle after last IPC client; exiting");
            quit_cm();
        }
    }

    fn is_current_client_owner(&self, owner: CmClientOwner) -> bool {
        CLIENTS.read().unwrap().is_current(owner)
    }

    #[cfg(not(target_os = "ios"))]
    fn begin_file_operation(&self, owner: CmClientOwner) -> bool {
        CLIENTS.write().unwrap().begin_file_operation(owner)
    }

    #[cfg(not(target_os = "ios"))]
    fn finish_file_operation(&self, owner: CmClientOwner) {
        if CLIENTS.write().unwrap().finish_file_operation(owner) {
            CM_FILE_OPERATION_CHANGED.notify_waiters();
        }
    }

    fn new_message(&self, owner: CmClientOwner, text: String) {
        if CLIENTS.read().unwrap().is_current(owner) {
            self.ui_handler
                .new_message(owner.id, owner.generation, text);
        }
    }

    fn file_transfer_log(
        &self,
        owner: CmClientOwner,
        action: &str,
        log: &str,
    ) -> bool {
        if !matches!(action, "transfer" | "remove" | "create_dir" | "rename") {
            log::warn!("rejected unknown CM file-log action");
            return false;
        }
        if !CLIENTS.read().unwrap().is_current(owner) {
            log::debug!(
                "ignored stale CM file log for {}:{}",
                owner.id,
                owner.generation
            );
            return false;
        }
        self.ui_handler
            .file_transfer_log(owner.id, owner.generation, action, log);
        true
    }

    fn update_voice_call(&self, owner: CmClientOwner, event: ipc::CmVoiceCallEvent) -> bool {
        let client = CLIENTS.write().unwrap().update_voice_call(owner, event);
        if let Some(client) = client {
            self.ui_handler.update_voice_call_state(&client);
            true
        } else {
            false
        }
    }
}

#[cfg(not(any(target_os = "ios")))]
fn sender_of(owner: CmClientOwner) -> Option<CmEgressSender> {
    let clients = CLIENTS.read().unwrap();
    let client = clients.clients.get(&owner.id)?;
    (clients.is_current(owner) && !client.disconnected).then(|| client.tx.clone())
}

#[inline]
#[cfg(not(any(target_os = "ios")))]
pub fn close(id: i32, registry_generation: i64) -> bool {
    let owner = CmClientOwner {
        id,
        generation: registry_generation,
    };
    if let Some(tx) = sender_of(owner) {
        match tx.send(Data::Close) {
            Ok(()) => true,
            Err(error) => {
                log::error!("CM disconnect admission failed: {}", error);
                false
            }
        }
    } else {
        log::debug!(
            "ignored stale CM disconnect for {}:{}",
            id,
            registry_generation
        );
        false
    }
}

#[inline]
pub fn remove(id: i32, registry_generation: i64) -> bool {
    let owner = CmClientOwner {
        id,
        generation: registry_generation,
    };
    let mut clients = CLIENTS.write().unwrap();
    if clients.is_current(owner)
        && clients
            .clients
            .get(&id)
            .map(|client| client.disconnected)
            .unwrap_or(false)
    {
        clients.clients.remove(&id).is_some()
    } else {
        log::debug!(
            "ignored stale or active CM history dismissal for {}:{}",
            id,
            registry_generation
        );
        false
    }
}

// server mode send chat to peer
#[inline]
#[cfg(not(any(target_os = "ios")))]
pub fn send_chat(id: i32, registry_generation: i64, text: String) {
    let owner = CmClientOwner {
        id,
        generation: registry_generation,
    };
    let tx = {
        let clients = CLIENTS.read().unwrap();
        clients
            .clients
            .get(&id)
            .filter(|client| clients.is_current(owner) && !client.disconnected)
            .map(|client| client.tx.clone())
    };
    if let Some(tx) = tx {
        allow_err!(tx.send(Data::ChatMessage { text }));
    } else {
        log::debug!(
            "ignored stale CM chat command for {}:{}",
            id,
            registry_generation
        );
    }
}

#[cfg(any(target_os = "android", target_os = "ios", feature = "flutter"))]
#[inline]
pub fn get_clients_state() -> String {
    let clients = CLIENTS.read().unwrap();
    let state = Vec::from_iter(clients.clients.values());
    match serde_json::to_string(&state) {
        Ok(state) => state,
        Err(error) => {
            log::error!("failed to serialize CM client state: {error}");
            String::new()
        }
    }
}

#[inline]
pub fn get_clients_length() -> usize {
    let clients = CLIENTS.read().unwrap();
    clients.clients.len()
}

/// Wakes what rests in a connection manager between two sessions, as soon as the next one is there.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) static SESSION_BEGINS: tokio::sync::Notify = tokio::sync::Notify::const_new();

#[inline]
#[cfg(not(target_os = "ios"))]
pub fn has_active_clients() -> bool {
    let clients = CLIENTS.read().unwrap();
    clients.clients.values().any(|c| !c.disconnected)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl<T, S> IpcTaskRunner<T, S>
where
    T: InvokeUiCM,
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    /// Waits for a file operation. A slow drive can need minutes to save something, and the session must not take this for a
    /// manager that is stuck.
    async fn wait_for_file_operation<R>(
        &mut self,
        mut result: tokio::sync::oneshot::Receiver<R>,
    ) -> Result<R, tokio::sync::oneshot::error::RecvError> {
        let period = std::time::Duration::from_millis(ipc::CM_IS_BUSY_PERIOD_MS);
        loop {
            match tokio::time::timeout(period, &mut result).await {
                Ok(result) => return result,
                Err(_) => {
                    if let Err(error) = self.send_response(Data::CmIsBusy, None).await {
                        log::info!("The session does not hear that its files are being saved: {error}");
                        return result.await;
                    }
                }
            }
        }
    }

    async fn send_response(&mut self, data: Data, raw: Option<bytes::Bytes>) -> ResultType<()> {
        hbb_common::timeout(5_000, async {
            self.stream.send(&data).await?;
            if let Some(raw) = raw {
                self.stream.send_raw(raw).await?;
            }
            Ok::<(), hbb_common::anyhow::Error>(())
        })
        .await
        .map_err(|_| hbb_common::anyhow::anyhow!("connection-manager response send timed out"))?
    }

    /// Tells the viewer about files that were copied before it came. It has asked for them: they must not
    /// replace something newer that was copied there. Returns whether there are any.
    #[cfg(target_os = "windows")]
    fn announce_copied_files(&self) -> bool {
        let takes_files = self.file_transfer_enabled && self.file_transfer_enabled_peer;
        let has_route = self.client_owner.as_ref().map_or(false, |o| o.cliprdr_route.is_some());
        if !takes_files || !has_route || !crate::clipboard::has_local_files() {
            return false;
        }
        let conn_id = self.conn_id;
        let announced = ContextSend::proc(|context| Ok(context.announce_files(conn_id)?));
        if let Err(error) = &announced {
            log::error!("failed to announce the copied files to {conn_id}: {error}");
        }
        announced.is_ok()
    }

    async fn run(&mut self) {
        self.run_with_authority_validator(
            |id, conn_type, cm_auth_token| async move {
                ipc::validate_cm_connection_authority(id, conn_type, &cm_auth_token).await
            },
            || {
                #[cfg(target_os = "windows")]
                {
                    ContextSend::is_enabled()
                }
                #[cfg(not(target_os = "windows"))]
                {
                    false
                }
            },
        )
        .await;
    }

    async fn run_with_authority_validator<V, VFut, C>(
        &mut self,
        mut validate_connection_authority: V,
        mut _clipboard_context_enabled: C,
    ) where
        V: FnMut(i32, ipc::CmAuthConnType, String) -> VFut,
        VFut: std::future::Future<Output = ResultType<ipc::CmConnectionAuthority>>,
        C: FnMut() -> bool,
    {
        use hbb_common::tokio::time::{Duration, Instant};

        /// How often the window hears of a file that is being read.
        const LOG_INTERVAL: Duration = Duration::from_millis(200);
        let mut logged_at: Option<Instant> = None;

        #[cfg(target_os = "windows")]
        let (mut _idle_clip_sender, mut rx_clip) = {
            let (sender, receiver) = clipboard::clipboard_file_egress_channel();
            (Some(sender), receiver)
        };
        #[cfg(not(target_os = "windows"))]
        let (_tx_clip, mut rx_clip) = clipboard::clipboard_file_egress_channel();
        loop {
            let can_read = self.client_owner.as_ref().map_or(false, |owner| can_read_on(&owner.read_jobs));
            tokio::select! {
                res = self.stream.next() => {
                    match res {
                        Err(err) => {
                            log::info!("cm ipc connection closed: {}", err);
                            break;
                        }
                        Ok(Some(data)) => {
                            if self.client_owner.is_none()
                                && !cm_message_is_admissible_before_login(&data)
                            {
                                log::warn!(
                                    "Rejected CM message before server-validated Login"
                                );
                                break;
                            }
                            match data {
                                Data::Login{id, is_file_transfer, is_view_camera, is_terminal, only_shown, port_forward, conn_type, peer_id, name, authorized, connected_at, keyboard, clipboard, audio, file, file_transfer_enabled: _file_transfer_enabled, privacy_mode, cm_auth_token} => {
                                    log::debug!("conn_id: {}", id);
                                    if self.client_owner.is_some() {
                                        log::warn!(
                                            "Rejected repeated CM login on connection {}: requested conn_id={}",
                                            self.conn_id,
                                            id
                                        );
                                        break;
                                    }
                                    let connection_authority = match validate_connection_authority(
                                        id,
                                        conn_type,
                                        cm_auth_token.clone(),
                                    )
                                    .await
                                    {
                                        Ok(authority) => authority,
                                        Err(err) => {
                                            log::warn!(
                                                "Rejected CM login without server-validated authority: conn_id={}, err={}",
                                                id,
                                                err
                                            );
                                            ipc::CmConnectionAuthority::default()
                                        }
                                    };
                                    if !authorized || !connection_authority.valid {
                                        log::warn!(
                                            "Rejected CM login without matching authorized server connection: conn_id={}",
                                            id
                                        );
                                        break;
                                    }
                                    let file_authority = CmFileAuthority::from_login(
                                        id,
                                        authorized,
                                        conn_type,
                                        file,
                                        connection_authority,
                                    );
                                    // R-S19: no other session type exchanges files with the
                                    // clipboard, so none hears of the files that are copied here.
                                    #[cfg(target_os = "windows")]
                                    let controlled_clip = if conn_type.allows_clipboard_authority() {
                                        match clipboard::register_cliprdr_controlled(id) {
                                            Ok(route) => Some(route),
                                            Err(error) => {
                                                log::error!(
                                                    "failed to register exact CM file-clipboard route for {}: {}",
                                                    id,
                                                    error
                                                );
                                                break;
                                            }
                                        }
                                    } else {
                                        None
                                    };
                                    #[cfg(target_os = "windows")]
                                    if controlled_clip.is_some() && _clipboard_context_enabled() {
                                        log::debug!("Clipboard is enabled");
                                        if let Err(error) = self
                                            .stream
                                            .send(&Data::ClipboardFile(clipboard::ClipboardFile::MonitorReady))
                                            .await
                                        {
                                            log::error!(
                                                "failed to publish CM file-clipboard readiness: {error}"
                                            );
                                            break;
                                        }
                                    }
                                    let client_owner = match self.cm.add_connection(
                                        id,
                                        is_file_transfer,
                                        is_view_camera,
                                        is_terminal,
                                        only_shown,
                                        port_forward,
                                        conn_type,
                                        peer_id,
                                        name,
                                        authorized,
                                        connected_at,
                                        keyboard,
                                        clipboard,
                                        audio,
                                        file,
                                        privacy_mode,
                                        cm_auth_token.clone(),
                                        self.tx.clone(),
                                    ) {
                                        Ok(owner) => owner,
                                        Err(error) => {
                                            log::warn!(
                                                "Rejected CM client-registry admission for connection {}: {}",
                                                id,
                                                error
                                            );
                                            break;
                                        }
                                    };
                                    self.conn_id = id;
                                    #[allow(unused_mut)]
                                    let mut client_owner =
                                        CmClientTaskOwner::new(self.cm.clone(), client_owner);
                                    #[cfg(target_os = "windows")]
                                    {
                                        self.file_transfer_enabled = _file_transfer_enabled;
                                        if let Some((receiver, route)) = controlled_clip {
                                            client_owner.cliprdr_route = Some(route);
                                            _idle_clip_sender = None;
                                            rx_clip = receiver;
                                        }
                                    }
                                    self.client_owner = Some(client_owner);
                                    self.file_authority = file_authority;
                                    self.cm_auth_token = cm_auth_token;
                                    if let Err(error) = self.stream.send(&Data::CmReady).await {
                                        log::error!("failed to answer the login: {error}");
                                        break;
                                    }
                                    continue;
                                }
                                Data::Close => {
                                    log::info!("cm ipc connection closed from connection request");
                                    break;
                                }
                                Data::Disconnected => {
                                    self.close = false;
                                    log::info!("cm ipc connection disconnect");
                                    break;
                                }
                                Data::ChatMessage { text } => {
                                    let Some(owner) = self.client_owner.as_ref().map(CmClientTaskOwner::owner) else {
                                        log::warn!("Rejected CM chat before client-registry admission");
                                        break;
                                    };
                                    self.cm.new_message(owner, text);
                                }
                                Data::AuthorizedFS { cm_auth_token, mut fs } => {
                                    if !self.file_authority.allows_fs(cm_auth_token == self.cm_auth_token) {
                                        log::warn!(
                                            "Rejected CM AuthorizedFS without matching authorized file-capable login: conn_id={}",
                                            self.file_authority.conn_id
                                        );
                                        break;
                                    }
                                    let Some(owner) = self.client_owner.as_ref().map(CmClientTaskOwner::owner) else {
                                        log::warn!(
                                            "Rejected CM filesystem work before client-registry admission"
                                        );
                                        break;
                                    };
                                    if !self.cm.is_current_client_owner(owner) {
                                        log::warn!(
                                            "Rejected CM filesystem work from a stale client owner"
                                        );
                                        break;
                                    }
                                    if let Some(content) = fs.content_mut() {
                                        self.stream.set_max_packet_length(
                                            ipc::CM_FILE_BLOCK_MAX_FRAME_BYTES,
                                        );
                                        let bytes = match hbb_common::timeout(
                                            ipc::CM_FILE_BLOCK_READ_TIMEOUT_MS,
                                            self.stream.next_raw(),
                                        )
                                        .await
                                        {
                                            Ok(Ok(bytes)) => bytes,
                                            Ok(Err(error)) => {
                                                log::error!("failed to receive CM file block: {error}");
                                                break;
                                            }
                                            Err(_) => {
                                                log::error!("timed out receiving CM file block");
                                                break;
                                            }
                                        };
                                        self.stream
                                            .set_max_packet_length(ipc::CM_IPC_MAX_FRAME_BYTES);
                                        *content = bytes.into();
                                    }
                                    let Some(mut owner) = self.client_owner.take() else {
                                        log::warn!("Rejected desktop CM file operation without its registry owner");
                                        break;
                                    };
                                    let owner_key = owner.owner();
                                    let permit = match owner.begin_selected_file_operation() {
                                        Ok(permit) => permit,
                                        Err(error) => {
                                            self.client_owner = Some(owner);
                                            log::warn!("Rejected desktop CM file operation: {error}");
                                            break;
                                        }
                                    };
                                    // They come for every block. The first changes nothing that the window shows, and
                                    // nobody reads the other one so often.
                                    let is_report = matches!(fs, ipc::FS::ReadTaken { .. })
                                        || matches!(fs, ipc::FS::WriteBlock { .. } | ipc::FS::WriteBundle { .. }
                                            | ipc::FS::WriteAhead { .. })
                                            && logged_at.map_or(false, |at| at.elapsed() < LOG_INTERVAL);
                                    let operation_tx = self.tx.clone();
                                    let operation_token = self.cm_auth_token.clone();
                                    let operation_id = self.conn_id;
                                    let (result_tx, result_rx) = tokio::sync::oneshot::channel();
                                    let task = tokio::spawn(async move {
                                        let result = handle_fs(
                                            fs,
                                            &mut owner.write_jobs,
                                            &mut owner.read_jobs,
                                            CmFileResponder {
                                                tx: &operation_tx,
                                                conn_id: operation_id,
                                                cm_auth_token: &operation_token,
                                            },
                                            true,
                                        )
                                        .await;
                                        owner.finish_selected_file_operation();
                                        let _ = result_tx.send((owner, result));
                                    });
                                    #[cfg(test)]
                                    publish_cm_test_selected_file_abort_handle(
                                        operation_id,
                                        task.abort_handle(),
                                    );
                                    let mut operation = CmFileOperationTask {
                                        join: Some(CmFileOperationJoin {
                                            task,
                                            _permit: permit,
                                            completion: None,
                                        }),
                                    };
                                    let outcome = self.wait_for_file_operation(result_rx).await;
                                    let joined = operation.join().await;
                                    let (owner, result) = match (outcome, joined) {
                                        (Ok(outcome), Ok(())) => outcome,
                                        (outcome, joined) => {
                                            log::error!(
                                                "Desktop CM file operation lost its exact outcome: result={}, join={joined:?}",
                                                outcome.is_ok()
                                            );
                                            break;
                                        }
                                    };
                                    let log = serialize_cm_transfer_jobs(&owner.write_jobs);
                                    self.client_owner = Some(owner);
                                    let job_log = match result {
                                        Ok(job_log) => job_log,
                                        Err(error) => {
                                            log::error!("failed to publish CM file response: {error}");
                                            break;
                                        }
                                    };
                                    if let Some(job_log) = job_log {
                                        if !self.cm.file_transfer_log(owner_key, "transfer", &job_log) {
                                            break;
                                        }
                                    }
                                    if !is_report {
                                        logged_at = Some(Instant::now());
                                        if !self.cm.file_transfer_log(owner_key, "transfer", &log) {
                                            break;
                                        }
                                    }
                                }
                                Data::FS(_) => {
                                    log::warn!(
                                        "Rejected unauthenticated CM Data::FS on desktop IPC: conn_id={}",
                                        self.file_authority.conn_id
                                    );
                                    break;
                                }
                                Data::FileTransferLog((action, log)) => {
                                    let Some(owner) = self.client_owner.as_ref().map(CmClientTaskOwner::owner) else {
                                        log::warn!(
                                            "Rejected CM file log before client-registry admission"
                                        );
                                        break;
                                    };
                                    if !self.cm.file_transfer_log(owner, &action, &log) {
                                        break;
                                    }
                                }
                                #[cfg(target_os = "windows")]
                                Data::ClipboardAnswerComes => clipboard::answer_is_coming(self.conn_id),
                                #[cfg(target_os = "windows")]
                                Data::ClipboardFile(_clip) => {
                                    let is_stopping_allowed = _clip.is_beginning_message();
                                    let is_clipboard_enabled = ContextSend::is_enabled();
                                    let file_transfer_enabled = self.file_transfer_enabled;
                                    let stop = !is_stopping_allowed && !(is_clipboard_enabled && file_transfer_enabled);
                                    log::debug!(
                                        "Process clipboard message from client peer, stop: {}, is_stopping_allowed: {}, is_clipboard_enabled: {}, file_transfer_enabled: {}",
                                        stop, is_stopping_allowed, is_clipboard_enabled, file_transfer_enabled);
                                    if let Some(refusal) = _clip.refusal().filter(|_| stop) {
                                        // The viewer pastes, and without an answer it waits for one.
                                        allow_err!(clipboard::send_data(self.conn_id, refusal));
                                    } else if stop {
                                        ContextSend::set_is_stopped();
                                    } else {
                                        let conn_id = self.conn_id;
                                        if let Err(error) =
                                            ContextSend::proc(|context| -> ResultType<()> {
                                                context
                                                    .server_clip_file(conn_id, _clip)
                                                    .map_err(|e| e.into())
                                            })
                                        {
                                            log::error!(
                                                "failed to process CM file-clipboard message: {error}"
                                            );
                                            break;
                                        }
                                    }
                                }
                                Data::ClipboardFileEnabled(_enabled) => {
                                    #[cfg(target_os = "windows")]
                                    {
                                        self.file_transfer_enabled_peer = _enabled;
                                    }
                                }
                                #[cfg(target_os = "windows")]
                                Data::ClipboardReplaced => ContextSend::forget_unset_files(),
                                #[cfg(target_os = "windows")]
                                Data::AnnounceCopiedFiles => {
                                    // The list itself comes back through this loop, so it follows the answer.
                                    let answer = if !crate::clipboard::is_accessible() {
                                        Data::ClipboardIsClosed
                                    } else if self.announce_copied_files() {
                                        Data::CopiedFilesFollow
                                    } else {
                                        Data::NoCopiedFiles { is_empty: crate::clipboard::has_nothing() }
                                    };
                                    if let Err(error) = self.send_response(answer, None).await {
                                        log::error!("the host does not learn whether there are files: {error}");
                                        break;
                                    }
                                }
                                Data::VoiceCallEvent(event) => {
                                    let Some(owner) = self.client_owner.as_ref().map(CmClientTaskOwner::owner) else {
                                        log::warn!("Rejected CM voice event before client-registry admission");
                                        break;
                                    };
                                    if !self.cm.update_voice_call(owner, event) {
                                        log::warn!("Rejected CM voice event without current call authority");
                                        break;
                                    }
                                }
                                #[cfg(target_os = "windows")]
                                Data::AuthorizedClipboardNonFile { also_brought, id, conn_type, cm_auth_token } => {
                                    let connection_authority = match validate_connection_authority(
                                        id,
                                        conn_type,
                                        cm_auth_token,
                                    )
                                    .await
                                    {
                                        Ok(authority) => authority,
                                        Err(err) => {
                                            log::warn!(
                                                "Rejected CM non-file clipboard read without server-validated authority: conn_id={}, err={}",
                                                id,
                                                err
                                            );
                                            ipc::CmConnectionAuthority::default()
                                        }
                                    };
                                    if !connection_authority.valid
                                        || !connection_authority.clipboard
                                        || !conn_type.allows_clipboard_authority()
                                    {
                                        log::warn!(
                                            "Rejected CM non-file clipboard read without matching clipboard-capable Remote authority: conn_id={}",
                                            id
                                        );
                                        if let Err(error) = self
                                            .send_response(Data::ClipboardNonFile(Some((
                                                "clipboard authority denied".to_owned(),
                                                vec![],
                                            ))), None)
                                            .await
                                        {
                                            log::error!(
                                                "failed to publish CM clipboard-authority refusal: {error}"
                                            );
                                            break;
                                        }
                                        continue;
                                    }
                                    let contents = crate::clipboard::check_clipboard_cm(also_brought)
                                        .and_then(|multi| {
                                            ClipboardNonFile::prepare_contents(multi.clipboards)
                                                .map_err(Into::into)
                                        });
                                    match contents {
                                        Ok((main_data, raw_contents)) => {
                                            // A clip may be larger than any other message here.
                                            self.stream.set_max_packet_length(
                                                ipc::CM_IPC_MAX_FRAME_BYTES.max(raw_contents.len()),
                                            );
                                            let raw = (!raw_contents.is_empty()).then_some(raw_contents);
                                            let sent = self
                                                .send_response(Data::ClipboardNonFile(Some((
                                                    "".to_owned(),
                                                    main_data,
                                                ))), raw)
                                                .await;
                                            self.stream.set_max_packet_length(ipc::CM_IPC_MAX_FRAME_BYTES);
                                            if let Err(error) = sent {
                                                log::error!(
                                                    "failed to publish CM non-file clipboard response: {error}"
                                                );
                                                break;
                                            }
                                        }
                                        Err(e) => {
                                            log::debug!("Failed to get clipboard content. {}", e);
                                            if let Err(error) = self
                                                .send_response(Data::ClipboardNonFile(Some((
                                                    format!("{}", e),
                                                    vec![],
                                                ))), None)
                                                .await
                                            {
                                                log::error!(
                                                    "failed to publish CM clipboard-read refusal: {error}"
                                                );
                                                break;
                                            }
                                        }
                                    }
                                }
                                #[cfg(target_os = "windows")]
                                Data::ClipboardNonFile(_) => {
                                    log::warn!("Rejected response-only CM non-file clipboard message");
                                    break;
                                }
                                _ => {

                                }
                            }
                        }
                        Ok(None) => {
                            log::warn!("Rejected malformed data on CM IPC stream");
                            break;
                        }
                    }
                }
                Some(item) = self.rx.recv() => {
                    let mut data = match item {
                        CmEgressItem::Data(data) => data,
                        CmEgressItem::Failed(failure) => {
                            log::error!("connection-manager output retired: {failure}");
                            break;
                        }
                    };
                    let raw_block = match &mut data {
                        Data::CmFileResponse(envelope) => envelope.response.content_mut().map(std::mem::take),
                        _ => None,
                    };
                    if let Err(e) = self.send_response(data, raw_block).await {
                        log::error!("error encountered in IPC task, quitting: {}", e);
                        break;
                    }
                },
                clip_file = rx_clip.recv() => match clip_file {
                    Some(clipboard::ClipboardFileEgressItem::Message(clip)) => {
                        #[cfg(target_os = "windows")]
                        {
                            let is_stopping_allowed = clip.is_stopping_allowed();
                            let is_clipboard_enabled = ContextSend::is_enabled();
                            let file_transfer_enabled = self.file_transfer_enabled;
                            let file_transfer_enabled_peer = self.file_transfer_enabled_peer;
                            let stop = is_stopping_allowed && !(is_clipboard_enabled && file_transfer_enabled && file_transfer_enabled_peer);
                            log::debug!(
                                "Process clipboard message from clip, stop: {}, is_stopping_allowed: {}, is_clipboard_enabled: {}, file_transfer_enabled: {}, file_transfer_enabled_peer: {}",
                                stop, is_stopping_allowed, is_clipboard_enabled, file_transfer_enabled, file_transfer_enabled_peer);
                            if stop {
                                ContextSend::set_is_stopped();
                            } else {
                                if clip.is_beginning_message() && crate::get_builtin_option(OPTION_ONE_WAY_FILE_TRANSFER) == "Y" {
                                    // If one way file transfer is enabled, don't send clipboard file to client
                                    // Don't call `ContextSend::set_is_stopped()`, because it will stop bidirectional file copy&paste.
                                } else {
                                    if let Err(error) = self.tx.send(Data::ClipboardFile(clip)) {
                                        log::error!(
                                            "failed to publish CM file-clipboard message: {error}"
                                        );
                                        break;
                                    }
                                }
                            }
                        }
                    }
                    Some(clipboard::ClipboardFileEgressItem::Failed(failure)) => {
                        log::error!("connection-manager file-clipboard route failed: {failure}");
                        break;
                    }
                    None => {
                        log::error!("connection-manager file-clipboard route closed before its IPC owner");
                        break;
                    }
                },
                // Only a message can change this, so nothing has to look again meanwhile.
                _ = std::future::ready(()), if can_read => {
                    let Some(owner) = self.client_owner.as_ref().map(CmClientTaskOwner::owner) else {
                        log::warn!(
                            "Rejected CM read-job tick before client-registry admission"
                        );
                        break;
                    };
                    if !self.cm.is_current_client_owner(owner) {
                        log::warn!(
                            "Rejected CM read-job tick from a stale client owner"
                        );
                        break;
                    }
                    let Some(mut owner) = self.client_owner.take() else {
                        log::warn!("Rejected CM read-job tick without its registry owner");
                        break;
                    };
                    let owner_key = owner.owner();
                    let permit = match owner.begin_selected_file_operation() {
                        Ok(permit) => permit,
                        Err(error) => {
                            self.client_owner = Some(owner);
                            log::warn!("Rejected CM read-job tick: {error}");
                            break;
                        }
                    };
                    let tx = self.tx.clone();
                    let token = self.cm_auth_token.clone();
                    let conn_id = self.conn_id;
                    let (result_tx, result_rx) = tokio::sync::oneshot::channel();
                    let task = tokio::spawn(async move {
                        let result = handle_read_jobs_tick(
                            &mut owner.read_jobs,
                            CmFileResponder {
                                tx: &tx,
                                conn_id,
                                cm_auth_token: &token,
                            },
                        )
                        .await;
                        owner.finish_selected_file_operation();
                        let _ = result_tx.send((owner, result));
                    });
                    let mut operation = CmFileOperationTask {
                        join: Some(CmFileOperationJoin {
                            task,
                            _permit: permit,
                            completion: None,
                        }),
                    };
                    let outcome = self.wait_for_file_operation(result_rx).await;
                    let joined = operation.join().await;
                    let (owner, result) = match (outcome, joined) {
                        (Ok(outcome), Ok(())) => outcome,
                        (outcome, joined) => {
                            log::error!(
                                "CM read-job tick lost its exact outcome: result={}, join={joined:?}",
                                outcome.is_ok()
                            );
                            break;
                        }
                    };
                    let log = logged_at.map_or(true, |at| at.elapsed() >= LOG_INTERVAL)
                        .then(|| serialize_cm_transfer_jobs(&owner.read_jobs));
                    self.client_owner = Some(owner);
                    let job_log = match result {
                        Ok(job_log) => job_log,
                        Err(error) => {
                            log::error!("failed to publish CM read-job response: {error}");
                            break;
                        }
                    };
                    if let Some(job_log) = job_log {
                        if !self.cm.file_transfer_log(owner_key, "transfer", &job_log) {
                            break;
                        }
                    }
                    if let Some(log) = log {
                        logged_at = Some(Instant::now());
                        if !self.cm.file_transfer_log(owner_key, "transfer", &log) {
                            break;
                        }
                    }
                }
            }
        }
        if let Some(owner) = self.client_owner.take() {
            owner.retire(self.close).await;
        }
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn ipc_task<T: InvokeUiCM>(stream: Connection, cm: ConnectionManager<T>) {
    log::debug!("ipc task begin");
    let (tx, rx) = cm_egress_channel();
    let mut task_runner = IpcTaskRunner {
        stream,
        cm,
        tx,
        rx,
        close: true,
        conn_id: 0,
        client_owner: None,
        file_authority: CmFileAuthority::absent(),
        cm_auth_token: String::new(),
        #[cfg(target_os = "windows")]
        file_transfer_enabled: false,
        #[cfg(target_os = "windows")]
        file_transfer_enabled_peer: false,
    };

    task_runner.run().await;
    log::debug!("ipc task end");
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tokio::main(flavor = "current_thread")]
pub async fn start_ipc<T: InvokeUiCM>(cm: ConnectionManager<T>) {
    #[cfg(target_os = "windows")]
    if !crate::common::is_administrator_files() {
        let enabled = crate::Connection::is_permission_enabled_locally(OPTION_ENABLE_FILE_TRANSFER);
        let mut lock = crate::ui_interface::IS_FILE_TRANSFER_ENABLED
            .lock()
            .unwrap();
        ContextSend::enable(enabled);
        *lock = Some(enabled);
    }
    #[cfg(target_os = "windows")]
    let endpoint = ipc::windows_cm_endpoint_from_env();
    #[cfg(not(target_os = "windows"))]
    let endpoint: ResultType<String> = Ok("_cm".to_owned());
    let listener = match endpoint {
        Ok(endpoint) => ipc::new_listener(&endpoint).await,
        Err(err) => Err(err),
    };
    match listener {
        Ok(mut incoming) => {
            // With administrator rights, this process has one session. Without one it does not stay.
            #[cfg(target_os = "windows")]
            let ends_alone = crate::common::is_administrator_files();
            #[cfg(not(target_os = "windows"))]
            let ends_alone = false;
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
            loop {
                let next = async {
                    if !ends_alone { return incoming.next().await; }
                    tokio::time::timeout_at(deadline, incoming.next()).await.ok().flatten()
                };
                let Some(result) = next.await else { break };
                match result {
                    Ok(stream) => {
                        log::debug!("Got new connection");
                        let mut stream = Connection::new(stream);
                        stream.set_max_packet_length(ipc::CM_IPC_MAX_FRAME_BYTES);
                        if !ipc::authorize_cm_ipc_connection(&stream) {
                            log::warn!("Rejected unauthorized _cm IPC peer");
                            continue;
                        }
                        let session = ipc_task(stream, cm.clone());
                        if ends_alone {
                            // Its files are saved then, and it does not matter whether it has ever logged in.
                            session.await;
                            break;
                        }
                        tokio::spawn(session);
                    }
                    Err(err) => {
                        log::error!("Couldn't get cm client: {:?}", err);
                    }
                }
            }
        }
        Err(err) => {
            log::error!("Failed to start cm ipc server: {}", err);
        }
    }
    quit_cm();
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn start_cm_no_ui() {
    set_exit_on_idle(true);
    #[cfg(target_os = "linux")]
    std::thread::spawn(crate::ipc::start_pa);
    #[cfg(windows)]
    let tells_session = crate::common::is_administrator_files();
    #[cfg(not(windows))]
    let tells_session = false;
    start_ipc(ConnectionManager::new(NoUiCmHandler { tells_session }, 0));
}

#[cfg(not(target_os = "ios"))]
struct CmClientTaskOwner<T: InvokeUiCM> {
    cm: ConnectionManager<T>,
    owner: CmClientOwner,
    armed: bool,
    close: bool,
    file_operation_complete: bool,
    file_operation_registered: bool,
    permit: Option<Arc<OwnedSemaphorePermit>>,
    write_jobs: Vec<CmTransferJob>,
    read_jobs: Vec<CmTransferJob>,
    #[cfg(target_os = "windows")]
    cliprdr_route: Option<clipboard::ClipboardFileRouteLease>,
}

#[cfg(not(target_os = "ios"))]
impl<T: InvokeUiCM> CmClientTaskOwner<T> {
    fn new(cm: ConnectionManager<T>, owner: CmClientOwner) -> Self {
        Self {
            cm, owner, armed: true, close: true, file_operation_complete: true,
            file_operation_registered: false, permit: None,
            write_jobs: Vec::new(), read_jobs: Vec::new(),
            #[cfg(target_os = "windows")]
            cliprdr_route: None,
        }
    }

    fn owner(&self) -> CmClientOwner {
        self.owner
    }

    fn begin_selected_file_operation(&mut self) -> Result<Arc<OwnedSemaphorePermit>, String> {
        cm_file_operation_reaper().map_err(str::to_owned)?;
        let permit = match &self.permit {
            Some(permit) => Arc::clone(permit),
            None => Arc::new(CM_FILE_OPERATION_LIMIT.clone().try_acquire_owned()
                .map_err(|error| format!("CM file drain capacity unavailable: {error}"))?),
        };
        if !self.file_operation_registered {
            if !self.cm.begin_file_operation(self.owner) {
                return Err("CM file owner is stale or busy".to_owned());
            }
            self.file_operation_registered = true;
        }
        self.permit = Some(Arc::clone(&permit));
        self.file_operation_complete = false;
        Ok(permit)
    }

    fn finish_selected_file_operation(&mut self) {
        self.file_operation_complete = true;
        if self.write_jobs.is_empty() && self.read_jobs.is_empty() {
            self.cm.finish_file_operation(self.owner);
            self.file_operation_registered = false;
            self.permit = None;
        }
    }

    async fn retire(mut self, close: bool) {
        self.close = close;
        if let Some(mut retirement) = self.start_retirement() {
            if retirement.join().await.is_err() {
                std::process::abort();
            }
        }
    }

    fn start_retirement(&mut self) -> Option<CmFileOperationTask> {
        if !self.armed {
            return None;
        }
        if !self.file_operation_complete {
            log::error!("CM file-operation owner was dropped before its selected work completed");
            std::process::abort();
        }
        self.armed = false;
        if self.write_jobs.is_empty() && self.read_jobs.is_empty() {
            self.cm.remove_connection(self.owner, self.close);
            if self.file_operation_registered {
                self.cm.finish_file_operation(self.owner);
            }
            return None;
        }
        let Some(permit) = self.permit.take() else {
            log::error!("CM receive jobs lost their admitted cleanup capacity");
            std::process::abort();
        };
        let mut final_owner = Self::new(self.cm.clone(), self.owner);
        final_owner.close = self.close;
        final_owner.file_operation_complete = false;
        final_owner.file_operation_registered = self.file_operation_registered;
        #[cfg(target_os = "windows")]
        {
            final_owner.cliprdr_route = self.cliprdr_route.take();
        }
        let writes = std::mem::take(&mut self.write_jobs);
        let reads = std::mem::take(&mut self.read_jobs);
        let task = spawn_blocking(move || {
            // The process can end after this, and what has arrived is on the drive then.
            for transfer in writes { transfer.job.end(); }
            drop(reads);
        });
        Some(CmFileOperationTask {
            join: Some(CmFileOperationJoin {
                task,
                _permit: permit,
                completion: Some(Box::new(move || {
                    final_owner.file_operation_complete = true;
                    drop(final_owner);
                })),
            }),
        })
    }
}

#[cfg(not(target_os = "ios"))]
impl<T: InvokeUiCM> Drop for CmClientTaskOwner<T> {
    fn drop(&mut self) {
        drop(self.start_retirement());
    }
}

#[cfg(any(target_os = "android", test))]
async fn wait_for_prior_android_file_operation(
    id: i32,
    terminal: &mut tokio::sync::oneshot::Receiver<CmConnectionTerminal>,
) -> bool {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let notified = CM_FILE_OPERATION_CHANGED.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if !CLIENTS
            .read()
            .unwrap()
            .in_flight_file_operations
            .contains_key(&id)
        {
            return true;
        }
        tokio::select! {
            biased;
            _ = &mut *terminal => return false,
            result = tokio::time::timeout_at(deadline, &mut notified) => {
                if result.is_err() {
                    log::warn!("Android CM login timed out waiting for prior file operation: conn_id={id}");
                    return false;
                }
            }
        }
    }
}

#[cfg(any(target_os = "android", test))]
pub async fn start_listen<T: InvokeUiCM>(
    cm: ConnectionManager<T>,
    mut rx: mpsc::Receiver<Data>,
    mut terminal: tokio::sync::oneshot::Receiver<CmConnectionTerminal>,
    tx: CmEgressSender,
) {
    let mut current_id = 0;
    let mut current_owner = None;
    let mut current_cm_auth_token = String::new();
    let mut file_authority = CmFileAuthority::absent();
    loop {
        let command = tokio::select! {
            biased;
            terminal = &mut terminal => {
                match terminal {
                    Ok(terminal) => Some(terminal.into_data()),
                    Err(_) => None,
                }
            }
            command = rx.recv() => command,
        };
        if let Some(owner) = current_owner.as_ref().map(CmClientTaskOwner::owner) {
            if !cm.is_current_client_owner(owner) {
                log::warn!(
                    "Terminating superseded Android CM listener: conn_id={}, registry_generation={}",
                    owner.id,
                    owner.generation
                );
                break;
            }
        }
        match command {
            Some(Data::Login {
                id,
                is_file_transfer,
                is_view_camera,
                is_terminal,
                only_shown,
                port_forward,
                conn_type,
                peer_id,
                name,
                authorized,
                connected_at,
                keyboard,
                clipboard,
                audio,
                file,
                privacy_mode,
                cm_auth_token,
                ..
            }) => {
                if current_owner.is_some() {
                    log::warn!(
                        "Rejected repeated Android CM login: current conn_id={}, requested conn_id={}",
                        current_id,
                        id
                    );
                    break;
                }
                let connection_authority = ipc::CmConnectionAuthority {
                    valid: !cm_auth_token.is_empty(),
                    file,
                    clipboard: clipboard && conn_type.allows_clipboard_authority(),
                };
                if !authorized || !connection_authority.valid {
                    log::warn!(
                        "Rejected Android CM login without matching authorized connection: conn_id={}",
                        id
                    );
                    break;
                }
                if !wait_for_prior_android_file_operation(id, &mut terminal).await {
                    break;
                }
                let admitted_file_authority = CmFileAuthority::from_login(
                    id,
                    authorized,
                    conn_type,
                    file,
                    connection_authority,
                );
                let owner = match cm.add_connection(
                    id,
                    is_file_transfer,
                    is_view_camera,
                    is_terminal,
                    only_shown,
                    port_forward,
                    conn_type,
                    peer_id,
                    name,
                    authorized,
                    connected_at,
                    keyboard,
                    clipboard,
                    audio,
                    file,
                    privacy_mode,
                    cm_auth_token.clone(),
                    tx.clone(),
                ) {
                    Ok(owner) => owner,
                    Err(error) => {
                        log::warn!(
                            "Rejected Android CM client-registry admission for connection {}: {}",
                            id,
                            error
                        );
                        break;
                    }
                };
                current_id = id;
                current_owner = Some(CmClientTaskOwner::new(cm.clone(), owner));
                current_cm_auth_token = cm_auth_token;
                file_authority = admitted_file_authority;
            }
            Some(Data::ChatMessage { text }) => {
                let Some(owner) = current_owner.as_ref().map(CmClientTaskOwner::owner) else {
                    log::warn!("Rejected Android CM chat before client-registry admission");
                    break;
                };
                cm.new_message(owner, text);
            }
            Some(Data::FS(fs)) => {
                if !file_authority.allows_fs(true) {
                    log::warn!(
                        "Rejected Android CM Data::FS before authorized file-capable login: conn_id={}",
                        file_authority.conn_id
                    );
                    continue;
                }
                let Some(mut owner) = current_owner.take() else {
                    log::warn!("Rejected Android CM file command without a registry owner");
                    break;
                };
                let permit = match owner.begin_selected_file_operation() {
                    Ok(permit) => permit,
                    Err(error) => {
                        log::warn!("Rejected Android CM file operation: {error}");
                        current_owner = Some(owner);
                        break;
                    }
                };
                let operation_tx = tx.clone();
                let operation_token = current_cm_auth_token.clone();
                let operation_id = current_id;
                let (result_tx, result_rx) = tokio::sync::oneshot::channel();
                let task = tokio::spawn(async move {
                    // CM-side read jobs are driven by the desktop timer only.
                    let mut read_jobs_placeholder = Vec::new();
                    let result = handle_fs(
                        fs,
                        &mut owner.write_jobs,
                        &mut read_jobs_placeholder,
                        CmFileResponder {
                            tx: &operation_tx,
                            conn_id: operation_id,
                            cm_auth_token: &operation_token,
                        },
                        false,
                    )
                    .await;
                    owner.finish_selected_file_operation();
                    let _ = result_tx.send((owner, result));
                });
                let mut operation = CmFileOperationTask {
                    join: Some(CmFileOperationJoin {
                        task,
                        _permit: permit,
                        completion: None,
                    }),
                };
                let outcome = result_rx.await;
                let joined = operation.join().await;
                let (owner, result) = match (outcome, joined) {
                    (Ok(outcome), Ok(())) => outcome,
                    (outcome, joined) => {
                        log::error!(
                            "Android CM file operation lost its exact outcome: result={}, join={joined:?}",
                            outcome.is_ok()
                        );
                        break;
                    }
                };
                current_owner = Some(owner);
                if let Err(error) = result {
                    log::error!("failed to publish Android CM file response: {error}");
                    break;
                }
            }
            Some(Data::Close) => {
                break;
            }
            Some(Data::VoiceCallEvent(event)) => {
                let Some(owner) = current_owner.as_ref().map(CmClientTaskOwner::owner) else {
                    log::warn!("Rejected Android CM voice event before client-registry admission");
                    break;
                };
                if !cm.update_voice_call(owner, event) {
                    log::warn!("Rejected Android CM voice event without current call authority");
                    break;
                }
            }
            None => {
                break;
            }
            _ => {}
        }
    }
    if let Some(owner) = current_owner {
        owner.retire(true).await;
    }
}

/// Tells the sender what is here of the file that it announces.
#[cfg(not(any(target_os = "ios")))]
async fn answer_write_digest(
    transfer: &mut CmTransferJob,
    digest: FileTransferDigest,
    is_resume: bool,
    request_id: u64,
    responder: CmFileResponder<'_>,
) -> Result<(), CmEgressAdmissionError> {
    let (id, file_num, job) = (digest.id, digest.file_num, &mut transfer.job);
    let result = match job.inspect_receive_digest(&digest, is_resume).await {
        Ok((DigestCheckResult::InUse, _)) => {
            transfer.waiting_request = Some(request_id);
            return Ok(());
        }
        // Nobody has to be asked. The file is opened before the sender starts.
        Ok((DigestCheckResult::NoSuchFile, _)) => match job.confirm_with_offset(file_num, 0).await {
            Ok(confirmation) => ipc::CmWriteDigestResult::SendConfirm { skip: confirmation.skip() },
            Err(error) => ipc::CmWriteDigestResult::Error(fs::explain(&error, fs::Task::Write)),
        },
        Ok((DigestCheckResult::Refused, _)) => ipc::CmWriteDigestResult::SendConfirm { skip: true },
        Ok((DigestCheckResult::NeedConfirm(digest), _)) => ipc::CmWriteDigestResult::Digest {
            last_modified: digest.last_modified,
            file_size: digest.file_size,
            is_identical: digest.is_identical,
            transferred_size: digest.transferred_size,
            exists: digest.exists,
        },
        Err(error) => ipc::CmWriteDigestResult::Error(fs::explain(&error, fs::Task::Write)),
    };
    responder.send(ipc::CmFileResponseKind::WriteDigest {
        id,
        generation: transfer.generation,
        request_id,
        file_num,
        result,
    })
}

#[cfg(not(any(target_os = "ios")))]
fn get_transfer_job_for_connection(
    jobs: &mut [CmTransferJob],
    id: i32,
    conn_id: i32,
    generation: u64,
) -> Option<&mut CmTransferJob> {
    jobs.iter_mut().find(|job| {
        job.job.id() == id && job.job.conn_id == conn_id && job.generation == generation
    })
}

#[cfg(not(any(target_os = "ios")))]
fn remove_transfer_job_for_connection(
    jobs: &mut Vec<CmTransferJob>,
    id: i32,
    conn_id: i32,
    generation: u64,
) -> Option<CmTransferJob> {
    jobs.iter()
        .position(|job| {
            job.job.id() == id && job.job.conn_id == conn_id && job.generation == generation
        })
        .map(|index| jobs.remove(index))
}

#[cfg(not(any(target_os = "ios")))]
fn active_jobs_for_connection(jobs: &[CmTransferJob], conn_id: i32) -> usize {
    jobs.iter().filter(|job| job.job.conn_id == conn_id).count()
}

#[cfg(not(any(target_os = "ios")))]
fn has_job_for_connection(jobs: &[CmTransferJob], id: i32, conn_id: i32) -> bool {
    jobs.iter()
        .any(|job| job.job.id() == id && job.job.conn_id == conn_id)
}

#[cfg(not(any(target_os = "ios")))]
fn serialize_cm_transfer_jobs(jobs: &[CmTransferJob]) -> String {
    let jobs = jobs.iter().map(|job| &job.job).collect::<Vec<_>>();
    match serde_json::to_string(&jobs) {
        Ok(value) => value,
        Err(err) => {
            log::error!("failed to serialize transfer jobs: {}", err);
            "[]".to_owned()
        }
    }
}

#[cfg(not(any(target_os = "ios")))]
fn reject_write_job(
    responder: CmFileResponder,
    id: i32,
    generation: u64,
    file_num: i32,
    err: String,
) -> Result<(), CmEgressAdmissionError> {
    responder.send(ipc::CmFileResponseKind::WriteFailed {
        id,
        generation,
        file_num,
        error: err,
    })
}

#[cfg(not(any(target_os = "ios")))]
async fn fail_write_job(
    write_jobs: &mut Vec<CmTransferJob>,
    id: i32,
    conn_id: i32,
    file_num: i32,
    generation: u64,
    mut error: String,
    responder: CmFileResponder<'_>,
) -> Result<(), CmEgressAdmissionError> {
    if let Some(job) = remove_transfer_job_for_connection(write_jobs, id, conn_id, generation) {
        let (_retired, cleanup) = retire_cm_receive_job(job).await;
        append_cm_receive_cleanup_failure(&mut error, cleanup);
    }
    reject_write_job(responder, id, generation, file_num, error)
}

#[cfg(not(any(target_os = "ios")))]
async fn retire_cm_receive_job(mut job: CmTransferJob) -> (CmTransferJob, ResultType<()>) {
    // The selected CM operation retains its registry owner and capacity permit
    // while awaiting this exact native cleanup, including after outer-task loss.
    match spawn_blocking(move || {
        let result = job.job.retire_current_file_state();
        (job, result)
    })
    .await
    {
        Ok(outcome) => outcome,
        Err(error) => {
            log::error!("CM receive retirement lost its exact task: {error}");
            std::process::abort();
        }
    }
}

#[cfg(not(any(target_os = "ios")))]
fn append_cm_receive_cleanup_failure(error: &mut String, cleanup: ResultType<()>) -> bool {
    let Err(cleanup_error) = cleanup else {
        return false;
    };
    error.push_str(&format!(
        "; the incomplete file could not be removed: {}", fs::explain(&cleanup_error, fs::Task::Write)
    ));
    true
}

#[cfg(not(any(target_os = "ios")))]
async fn handle_fs(
    fs: ipc::FS,
    write_jobs: &mut Vec<CmTransferJob>,
    read_jobs: &mut Vec<CmTransferJob>,
    responder: CmFileResponder<'_>,
    return_job_log: bool,
) -> Result<Option<String>, CmEgressAdmissionError> {
    let mut job_log = None;
    match fs {
        ipc::FS::ReadEmptyDirs {
            dir,
            include_hidden,
            request_id,
        } => {
            read_empty_dirs(&dir, include_hidden, request_id, responder).await?;
        }
        ipc::FS::ReadDir {
            dir,
            include_hidden,
            request_id,
        } => {
            read_dir(&dir, include_hidden, request_id, responder).await?;
        }
        ipc::FS::RemoveDir {
            path,
            id: _,
            recursive,
            request_id,
        } => {
            remove_dir(path, request_id, recursive, responder).await?;
        }
        ipc::FS::RemoveFile {
            path, request_id, ..
        } => {
            remove_file(path, request_id, responder).await?;
        }
        ipc::FS::CreateDir {
            path, request_id, ..
        } => {
            create_dir(path, request_id, responder).await?;
        }
        ipc::FS::NewWrite {
            path,
            id,
            file_num,
            files,
            piece,
            overwrite_detection,
            total_size,
            age,
            conn_id,
            generation,
        } => {
            if conn_id != responder.conn_id {
                reject_write_job(
                    responder,
                    id,
                    generation,
                    file_num,
                    "write job connection authority mismatch".to_owned(),
                )?;
                return Ok(None);
            }
            if has_job_for_connection(write_jobs, id, conn_id) {
                reject_write_job(
                    responder,
                    id,
                    generation,
                    file_num,
                    format!("duplicate write job id {}", id),
                )?;
                return Ok(None);
            }
            if active_jobs_for_connection(write_jobs, conn_id)
                >= fs::MAX_ACTIVE_FILE_TRANSFER_WRITE_JOBS_PER_CONN
            {
                reject_write_job(
                    responder,
                    id,
                    generation,
                    file_num,
                    format!(
                        "too many active write jobs for connection (limit {})",
                        fs::MAX_ACTIVE_FILE_TRANSFER_WRITE_JOBS_PER_CONN
                    ),
                )?;
                return Ok(None);
            }
            // cm has no show_hidden context
            // dummy remote, show_hidden, is_remote
            let mut job = fs::TransferJob::new_write(
                id,
                fs::JobType::Generic,
                "".to_string(),
                PathBuf::from(&path),
                file_num,
                false,
                false,
                overwrite_detection,
            );
            if let Err(e) = job.take_list(received_files(files), piece.map(Into::into)).await {
                log::warn!("Reject the transfer file list for {}: {}", hbb_common::log_field(&path), e);
                reject_write_job(responder, id, generation, file_num, fs::explain(&e, fs::Task::Write))?;
                return Ok(None);
            }
            if job.total_size() != total_size {
                reject_write_job(
                    responder,
                    id,
                    generation,
                    file_num,
                    format!(
                        "write job total size {} does not match admitted file sizes {}",
                        total_size,
                        job.total_size()
                    ),
                )?;
                return Ok(None);
            }
            job.conn_id = conn_id;
            job.set_age(age);
            write_jobs.push(CmTransferJob { generation, job, waiting_request: None, on_the_way: 0 });
        }
        ipc::FS::CancelWrite {
            id,
            conn_id,
            generation,
        } => {
            let (file_num, result) = if let Some(job) =
                remove_transfer_job_for_connection(write_jobs, id, conn_id, generation)
            {
                let file_num = job.job.file_num();
                let (job, result) = retire_cm_receive_job(job).await;
                let result = result
                    .map_err(|error| format!("the incomplete file could not be removed: {}",
                        fs::explain(&error, fs::Task::Write)));
                if return_job_log {
                    let error = result.as_ref().err().map(String::as_str).unwrap_or("");
                    job_log = Some(serialize_transfer_job(&job.job, false, true, error));
                }
                (file_num, result)
            } else {
                (
                    -1,
                    Err(format!(
                        "unknown write job id {} generation {} during cancellation",
                        id, generation
                    )),
                )
            };
            responder.send(ipc::CmFileResponseKind::WriteCancelled {
                id,
                generation,
                file_num,
                result,
            })?;
        }
        ipc::FS::WriteDone {
            id,
            file_num,
            conn_id,
            generation,
        } => {
            let result = if let Some(mut job) =
                remove_transfer_job_for_connection(write_jobs, id, conn_id, generation)
            {
                let mut result = job
                    .job
                    .finalize_write(file_num)
                    .await
                    .map_err(|error| fs::explain(&error, fs::Task::Write));
                if let Err(error) = result.as_mut() {
                    let (retired, cleanup) = retire_cm_receive_job(job).await;
                    job = retired;
                    append_cm_receive_cleanup_failure(error, cleanup);
                }
                if return_job_log {
                    let error = result.as_ref().err().map(String::as_str).unwrap_or("");
                    job_log = Some(serialize_transfer_job(
                        &job.job,
                        result.is_ok(),
                        false,
                        error,
                    ));
                }
                result
            } else {
                Err(format!(
                    "unknown write job id {} generation {} file {}",
                    id, generation, file_num
                ))
            };
            responder.send(ipc::CmFileResponseKind::WriteFinalized {
                id,
                generation,
                result,
            })?;
        }
        ipc::FS::WriteError {
            id,
            file_num,
            conn_id,
            err,
            generation,
        } => {
            let result = if let Some(job) =
                remove_transfer_job_for_connection(write_jobs, id, conn_id, generation)
            {
                let (job, cleanup) = retire_cm_receive_job(job).await;
                let mut terminal_error = format!("peer file transfer failed: {err}");
                let cleanup_failed =
                    append_cm_receive_cleanup_failure(&mut terminal_error, cleanup);
                if return_job_log {
                    job_log = Some(serialize_transfer_job(
                        &job.job,
                        false,
                        false,
                        if cleanup_failed { &terminal_error } else { &err },
                    ));
                }
                if cleanup_failed {
                    Err(terminal_error)
                } else {
                    Ok(())
                }
            } else {
                Err(format!(
                    "unknown write job id {} generation {} file {}",
                    id, generation, file_num
                ))
            };
            responder.send(ipc::CmFileResponseKind::WriteFinalized {
                id,
                generation,
                result,
            })?;
        }
        ipc::FS::WriteTick => {
            let mut failed = Vec::new();
            for transfer in write_jobs.iter_mut() {
                if let Err(error) = transfer.job.tick().await {
                    failed.push((transfer.job.id(), transfer.job.conn_id, transfer.job.file_num(), transfer.generation,
                        fs::explain(&error, fs::Task::Write)));
                }
            }
            for (id, conn_id, file_num, generation, error) in failed {
                fail_write_job(write_jobs, id, conn_id, file_num, generation, error, responder).await?;
            }
            for transfer in write_jobs.iter_mut() {
                let Some(digest) = transfer.job.waiting_digest() else { continue };
                let Some(request_id) = transfer.waiting_request.take() else { continue };
                answer_write_digest(transfer, digest, true, request_id, responder).await?;
            }
        }
        ipc::FS::WriteList { id, files, piece, conn_id, generation } => {
            let (file_num, taken) = match get_transfer_job_for_connection(write_jobs, id, conn_id, generation) {
                Some(job) => (job.job.file_num(), job.job.take_list(received_files(files), piece.map(Into::into)).await
                    .map_err(|error| fs::explain(&error, fs::Task::Write))),
                None => (0, Err(format!("unknown write job id {id} generation {generation}"))),
            };
            if let Err(error) = taken {
                fail_write_job(write_jobs, id, conn_id, file_num, generation, error, responder).await?;
            }
        }
        ipc::FS::SkipWrite { id, file_num, conn_id, reason, generation } => {
            let skipped = match get_transfer_job_for_connection(write_jobs, id, conn_id, generation) {
                Some(job) => job.job.skip_received_file(file_num, &reason).await
                    .map_err(|error| fs::explain(&error, fs::Task::Write)),
                None => Err(format!("unknown write job id {id} generation {generation}")),
            };
            if let Err(error) = skipped {
                fail_write_job(write_jobs, id, conn_id, file_num, generation, error, responder).await?;
            }
        }
        ipc::FS::WriteBlock {
            id,
            file_num,
            conn_id,
            data,
            compressed,
            generation,
        } => {
            let write_result = if let Some(job) =
                get_transfer_job_for_connection(write_jobs, id, conn_id, generation)
            {
                job.job
                    .write(FileTransferBlock {
                        id,
                        file_num,
                        data,
                        compressed,
                        ..Default::default()
                    })
                    .await
                    .map_err(|error| fs::explain(&error, fs::Task::Write))
            } else {
                Err(format!(
                    "unknown write job id {} generation {}",
                    id, generation
                ))
            };
            if let Err(error) = write_result {
                fail_write_job(write_jobs, id, conn_id, file_num, generation, error, responder).await?;
            }
        }
        ipc::FS::WriteAhead { id, conn_id, generation, files, overwrite, resumes } => {
            let asked = FileTransferAhead { id, files: ipc::files_ahead(files), ..Default::default() };
            let (file_num, answers) = match get_transfer_job_for_connection(write_jobs, id, conn_id, generation) {
                Some(job) => (job.job.file_num(), job.job.look_ahead(&asked, overwrite, resumes).await
                    .map_err(|error| fs::explain(&error, fs::Task::Write))),
                None => (0, Err(format!("unknown write job id {id} generation {generation}"))),
            };
            match answers {
                Ok(answers) => responder.send(ipc::CmFileResponseKind::WriteAheadAnswers {
                    id,
                    generation,
                    files: answers.files,
                    answers: answers.answers.iter().map(|answer| answer.value()).collect(),
                    saved: answers.saved,
                })?,
                Err(error) =>
                    fail_write_job(write_jobs, id, conn_id, file_num, generation, error, responder).await?,
            }
        }
        ipc::FS::WriteBundle { id, conn_id, generation, files, sizes, data, compressed } => {
            let file_num = files.first().copied().unwrap_or(0);
            let bundle = FileTransferBundle { id, files, sizes, data, compressed, ..Default::default() };
            let written = match get_transfer_job_for_connection(write_jobs, id, conn_id, generation) {
                Some(job) => job.job.write_bundle(bundle).await.map_err(|error| fs::explain(&error, fs::Task::Write)),
                None => Err(format!("unknown write job id {id} generation {generation}")),
            };
            if let Err(error) = written {
                fail_write_job(write_jobs, id, conn_id, file_num, generation, error, responder).await?;
            }
        }
        ipc::FS::ReadAheadAnswers { id, conn_id, generation, files, answers } => {
            let answers = ipc::answers_ahead(id, files, answers);
            let taken = match get_transfer_job_for_connection(read_jobs, id, conn_id, generation) {
                Some(job) => job.job.take_answers_ahead(&answers).map_err(|error| (job.job.file_num(), error.to_string())),
                None => Ok(()),
            };
            if let Err((file_num, error)) = taken {
                remove_transfer_job_for_connection(read_jobs, id, conn_id, generation);
                responder.send(ipc::CmFileResponseKind::ReadError { id, generation, file_num, error, continues: false })?;
            }
        }
        ipc::FS::CheckDigest {
            id,
            file_num,
            conn_id,
            file_size,
            last_modified,
            is_upload,
            is_resume,
            generation,
            request_id,
        } => {
            let _ = is_upload;
            if let Some(job) = get_transfer_job_for_connection(write_jobs, id, conn_id, generation) {
                let digest = FileTransferDigest {
                    id,
                    file_num,
                    last_modified,
                    file_size,
                    ..Default::default()
                };
                answer_write_digest(job, digest, is_resume, request_id, responder).await?;
            } else {
                let error = format!("unknown write job id {id} generation {generation}");
                responder.send(ipc::CmFileResponseKind::WriteDigest {
                    id,
                    generation,
                    request_id,
                    file_num,
                    result: ipc::CmWriteDigestResult::Error(error),
                })?;
            }
        }
        ipc::FS::SendConfirm {
            id,
            file_num,
            confirmation,
            conn_id,
            generation,
        } => {
            let result = if let Some(job) =
                get_transfer_job_for_connection(write_jobs, id, conn_id, generation)
            {
                if job.job.file_num() != file_num {
                    Err(format!(
                        "confirmation file {} does not match active write file {}",
                        file_num,
                        job.job.file_num()
                    ))
                } else {
                    let request = FileTransferSendConfirmRequest {
                        id,
                        file_num,
                        union: confirmation.map(Into::into),
                        ..Default::default()
                    };
                    job.job
                        .confirm(&request)
                        .await
                        .map_err(|error| fs::explain(&error, fs::Task::Write))
                }
            } else {
                Err(format!(
                    "unknown write job id {} generation {}",
                    id, generation
                ))
            };
            if let Err(error) = result {
                fail_write_job(write_jobs, id, conn_id, file_num, generation, error, responder).await?;
            }
        }
        ipc::FS::Rename {
            path,
            new_name,
            request_id,
            ..
        } => {
            rename_file(path, new_name, request_id, responder).await?;
        }
        ipc::FS::ReadFile {
            path,
            id,
            file_num,
            include_hidden,
            conn_id,
            overwrite_detection,
            pieces,
            generation,
        } => {
            start_read_job(
                path,
                file_num,
                include_hidden,
                id,
                conn_id,
                generation,
                overwrite_detection,
                pieces,
                read_jobs,
                responder,
            )
            .await?;
        }
        // Cancel an ongoing read job (file transfer from server to client).
        // Note: This only cancels jobs in `read_jobs`. It does NOT cancel `ReadAllFiles`
        // operations, which are one-shot directory scans that complete quickly and don't
        // have persistent job tracking.
        ipc::FS::CancelRead {
            id,
            conn_id,
            generation,
        } => {
            if let Some(job) =
                remove_transfer_job_for_connection(read_jobs, id, conn_id, generation)
            {
                if return_job_log {
                    job_log = Some(serialize_transfer_job(&job.job, false, true, ""));
                }
            }
        }
        ipc::FS::SendConfirmForRead {
            id,
            file_num,
            confirmation,
            conn_id,
            generation,
        } => {
            let result = if let Some(job) =
                get_transfer_job_for_connection(read_jobs, id, conn_id, generation)
            {
                if job.job.file_num() != file_num {
                    Err(format!(
                        "confirmation file {} does not match active read file {}",
                        file_num,
                        job.job.file_num()
                    ))
                } else {
                    let req = FileTransferSendConfirmRequest {
                        id,
                        file_num,
                        union: confirmation.map(Into::into),
                        ..Default::default()
                    };
                    job.job
                        .confirm(&req)
                        .await
                        .map_err(|error| fs::explain(&error, fs::Task::Read))
                }
            } else {
                Err(format!(
                    "unknown read job id {} generation {}",
                    id, generation
                ))
            };
            if let Err(error) = result {
                let _ = remove_transfer_job_for_connection(read_jobs, id, conn_id, generation);
                responder.send(ipc::CmFileResponseKind::ReadError {
                    id,
                    generation,
                    file_num,
                    error,
                    continues: false,
                })?;
            }
        }
        ipc::FS::ReadTaken { id, conn_id, generation } => {
            if let Some(transfer) = get_transfer_job_for_connection(read_jobs, id, conn_id, generation) {
                transfer.on_the_way = transfer.on_the_way.saturating_sub(1);
            }
        }
        // Recursively list all files in a directory.
        // This is a one-shot operation that cannot be cancelled via CancelRead.
        // The operation typically completes quickly as it only reads directory metadata,
        // not file contents.
        ipc::FS::ReadAllFiles {
            path,
            id,
            include_hidden,
            piece,
            request_id,
            ..
        } => {
            read_all_files(path, include_hidden, piece, id, request_id, responder).await?;
        }
    }
    for (jobs, is_read) in [(&mut *read_jobs, true), (&mut *write_jobs, false)] {
        for transfer in jobs.iter_mut() {
            if let Some(start) = transfer.job.take_untold_start() {
                responder.send(ipc::CmFileResponseKind::Start {
                    id: start.id, generation: transfer.generation, file_num: start.file_num, offset: start.offset, is_read })?;
            }
        }
    }
    for transfer in write_jobs.iter_mut() {
        for (file_num, reason) in transfer.job.take_untold_failures() {
            responder.send(ipc::CmFileResponseKind::WriteSkipped {
                id: transfer.job.id(), generation: transfer.generation, file_num, reason })?;
        }
        if let Some(names) = transfer.job.take_names_changed_here() {
            let names = names.to_message();
            responder.send(ipc::CmFileResponseKind::WriteRenamed {
                id: transfer.job.id(), generation: transfer.generation, names: (names.count, names.name, names.stored) })?;
        }
    }
    Ok(job_log)
}

/// Start a read job in CM for file transfer from server to client (Windows only).
///
/// This creates a `TransferJob` using `new_read()`, validates it, and sends the
/// initial file list back to Connection via IPC.
///
/// NOTE: This is the CM-side equivalent of `create_and_start_read_job()` in
/// `src/server/connection.rs`. On non-Windows platforms, Connection handles
/// read jobs directly. Both use `TransferJob::new_read()` with similar logic.
/// When modifying job creation or validation, ensure both paths stay in sync.
#[cfg(not(any(target_os = "ios")))]
async fn start_read_job(
    path: String,
    file_num: i32,
    include_hidden: bool,
    id: i32,
    conn_id: i32,
    generation: u64,
    overwrite_detection: bool,
    pieces: Option<ipc::CmPieces>,
    read_jobs: &mut Vec<CmTransferJob>,
    responder: CmFileResponder<'_>,
) -> Result<(), CmEgressAdmissionError> {
    let respond = |result| {
        responder.send(ipc::CmFileResponseKind::ReadJobInit {
            id,
            generation,
            result,
        })
    };
    if conn_id != responder.conn_id {
        respond(Err("read job connection authority mismatch".to_owned()))?;
        return Ok(());
    }
    if has_job_for_connection(read_jobs, id, conn_id) {
        respond(Err(format!("duplicate read job id {}", id)))?;
        return Ok(());
    }
    if active_jobs_for_connection(read_jobs, conn_id)
        >= fs::MAX_ACTIVE_FILE_TRANSFER_READ_JOBS_PER_CONN
    {
        respond(Err(format!(
            "too many active read jobs for connection (limit {})",
            fs::MAX_ACTIVE_FILE_TRANSFER_READ_JOBS_PER_CONN
        )))?;
        return Ok(());
    }
    let _metadata_scan_permit = match try_acquire_file_metadata_scan() {
        Ok(permit) => permit,
        Err(msg) => {
            respond(Err(msg))?;
            return Ok(());
        }
    };
    let result = spawn_blocking(move || -> ResultType<fs::TransferJob> {
        let source_path = PathBuf::from(&path);
        let generic = fs::JobType::Generic;
        if let Some(pieces) = pieces {
            let styles = (hbb_common::path_style::PathStyle::LOCAL,
                hbb_common::path_style::PathStyle::new(pieces.for_windows));
            let mut job = fs::TransferJob::new_read_in_pieces(id, generic, String::new(), source_path, file_num,
                include_hidden, true, overwrite_detection, fs::Pieces { styles, start_at: pieces.start_at })?;
            if pieces.ahead { job.announce_ahead(); }
            Ok(job)
        } else {
            fs::TransferJob::new_read(id, generic, String::new(), source_path, file_num, include_hidden, true,
                overwrite_detection)
        }
    })
    .await;

    match result {
        Ok(Ok(mut job)) => {
            let directory = match cm_file_directory(job.list_for_receiver()) {
                Ok(directory) => directory,
                Err(error) => {
                    respond(Err(error))?;
                    return Ok(());
                }
            };
            respond(Ok(directory))?;

            // Attach connection id so CM can route read blocks back correctly
            job.conn_id = conn_id;
            read_jobs.push(CmTransferJob { generation, job, waiting_request: None, on_the_way: 0 });
        }
        Ok(Err(e)) => {
            respond(Err(fs::explain(&e, fs::Task::Read)))?;
        }
        Err(e) => {
            respond(Err(format!("validation task failed: {}", e)))?;
        }
    }
    Ok(())
}

/// Process read jobs periodically, reading file blocks and sending them via IPC.
///
/// NOTE: This is the CM-side equivalent of `handle_read_jobs()` in
/// `libs/hbb_common/src/fs.rs`. The logic mirrors that implementation
/// but communicates via IPC instead of direct network stream.
/// When modifying job processing logic, ensure both implementations stay in sync.
#[cfg(not(any(target_os = "ios")))]
async fn handle_read_jobs_tick(
    jobs: &mut Vec<CmTransferJob>,
    responder: CmFileResponder<'_>,
) -> Result<Option<String>, CmEgressAdmissionError> {
    let Some(index) = jobs.iter().position(|transfer| transfer.job.is_read_step_ready()) else {
        return Ok(None);
    };
    // One step is one turn, as in `fs::handle_read_jobs`. A job that ends or fails is taken out of the last place.
    jobs[index..].rotate_left(1);
    let index = jobs.len() - 1;
    let transfer = &mut jobs[index];
    let generation = transfer.generation;
    // Every step makes one message.
    transfer.on_the_way += 1;
    let job = &mut transfer.job;
    if let Some(error) = job.take_not_sent() {
        responder.send(ipc::CmFileResponseKind::ReadError {
            id: job.id,
            generation,
            file_num: -1,
            error,
            continues: true,
        })?;
        return Ok(None);
    }

    let started = match job.next_list().await {
        Ok(Some(list)) => {
            let (id, result) = (job.id, cm_file_directory(list));
            responder.send(ipc::CmFileResponseKind::ReadList { id, generation, result })?;
            return Ok(None);
        }
        Ok(None) => match job.next_ahead().await {
            Ok(fs::Next::Message(message)) => match cm_message_ahead(message, generation) {
                Some(response) => Ok(Some(response)),
                None => Err(hbb_common::anyhow::anyhow!("unexpected message of a read job")),
            },
            Ok(fs::Next::Answer) => {
                // Only this step makes no message.
                transfer.on_the_way -= 1;
                return Ok(None);
            }
            Ok(fs::Next::File) => init_read_job_for_cm(job, generation).await,
            Err(error) => Err(error),
        },
        Err(error) => Err(error),
    };
    match started {
        Ok(Some(response)) => {
            responder.send(response)?;
            return Ok(None);
        }
        Ok(None) => {}
        Err(err) => {
            let file_num = job.file_num();
            let skipped = job.skip_failed_file(&err).await;
            let continues = skipped.is_ok();
            let error = skipped.unwrap_or_else(|error| error);
            let log = serialize_transfer_job(job, false, false, &error);
            responder.send(ipc::CmFileResponseKind::ReadError {
                id: job.id,
                generation,
                file_num,
                error,
                continues,
            })?;
            if continues { return Ok(None); }
            drop(jobs.remove(index));
            return Ok(Some(log));
        }
    }

    #[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
    pause_cm_test_read_tick_before_block(job.id, job.conn_id).await;
    let (response, job_log) = match job.read().await {
        Err(err) => {
            let file_num = job.file_num();
            let skipped = job.skip_failed_file(&err).await;
            let continues = skipped.is_ok();
            let error = skipped.unwrap_or_else(|error| error);
            let log = serialize_transfer_job(job, false, false, &error);
            (
                ipc::CmFileResponseKind::ReadError {
                    id: job.id,
                    generation,
                    file_num,
                    error,
                    continues,
                },
                if continues { None } else { Some(log) },
            )
        }
        Ok(Some(block)) => (
            ipc::CmFileResponseKind::ReadBlock {
                id: block.id,
                generation,
                file_num: block.file_num,
                data: block.data,
                compressed: block.compressed,
            },
            None,
        ),
        Ok(None) if job.job_completed() => {
            let error = job.job_error();
            let log = serialize_transfer_job(
                job,
                error.is_none(),
                false,
                error.as_deref().unwrap_or_default(),
            );
            let response = match error {
                Some(error) => ipc::CmFileResponseKind::ReadError {
                    id: job.id,
                    generation,
                    file_num: job.file_num(),
                    error,
                    continues: false,
                },
                None => ipc::CmFileResponseKind::ReadDone {
                    id: job.id,
                    generation,
                    file_num: job.file_num(),
                },
            };
            (response, Some(log))
        }
        Ok(None) => {
            // It says that it can go on, but does not.
            let error = fs::NOT_READ_ON.to_owned();
            let log = serialize_transfer_job(job, false, false, &error);
            let (id, file_num) = (job.id, job.file_num());
            (ipc::CmFileResponseKind::ReadError { id, generation, file_num, error, continues: false }, Some(log))
        }
    };
    responder.send(response)?;
    if job_log.is_some() {
        drop(jobs.remove(index));
    }
    Ok(job_log)
}

#[cfg(not(any(target_os = "ios")))]
fn cm_message_ahead(message: file_response::Union, generation: u64) -> Option<ipc::CmFileResponseKind> {
    match message {
        file_response::Union::Ahead(ahead) => Some(ipc::CmFileResponseKind::ReadAhead {
            id: ahead.id,
            generation,
            files: ipc::cm_files_ahead(&ahead.files),
        }),
        file_response::Union::Bundle(bundle) => Some(ipc::CmFileResponseKind::ReadBundle {
            id: bundle.id,
            generation,
            files: bundle.files,
            sizes: bundle.sizes,
            data: bundle.data,
            compressed: bundle.compressed,
        }),
        _ => None,
    }
}

/// Initialize a read job's data stream and return any digest produced for overwrite detection.
///
/// NOTE: This is the CM-side equivalent of `TransferJob::init_data_stream()` in
/// `libs/hbb_common/src/fs.rs`. It calls `init_data_stream_for_cm()` and returns
/// the digest so the exact command owner can admit it before continuing.
/// When modifying initialization or digest logic, ensure both paths stay in sync.
#[cfg(not(any(target_os = "ios")))]
async fn init_read_job_for_cm(
    job: &mut fs::TransferJob,
    generation: u64,
) -> ResultType<Option<ipc::CmFileResponseKind>> {
    // Initialize data stream and get digest info if overwrite detection is needed
    match job.init_data_stream_for_cm().await? {
        Some((last_modified, file_size)) => Ok(Some(ipc::CmFileResponseKind::ReadDigest {
            id: job.id,
            generation,
            file_num: job.file_num(),
            last_modified,
            file_size,
            is_resume: true,
        })),
        None => Ok(None),
    }
}

#[cfg(not(any(target_os = "ios")))]
async fn read_all_files(
    path: String,
    include_hidden: bool,
    piece: bool,
    id: i32,
    request_id: u64,
    responder: CmFileResponder<'_>,
) -> Result<(), CmEgressAdmissionError> {
    let _metadata_scan_permit = match try_acquire_file_metadata_scan() {
        Ok(permit) => permit,
        Err(msg) => {
            return responder.send(ipc::CmFileResponseKind::AllFiles {
                request_id,
                result: Err(msg),
            });
        }
    };
    let result = spawn_blocking(move || fs::list_to_remove(id, path, include_hidden, piece)).await;

    let result = match result {
        Ok(Ok(directory)) => cm_file_directory(directory),
        Ok(Err(e)) => Err(fs::explain(&e, fs::Task::Read)),
        Err(e) => Err(format!("task failed: {}", e)),
    };

    responder.send(ipc::CmFileResponseKind::AllFiles { request_id, result })
}

#[cfg(not(any(target_os = "ios")))]
async fn read_empty_dirs(
    dir: &str,
    include_hidden: bool,
    request_id: u64,
    responder: CmFileResponder<'_>,
) -> Result<(), CmEgressAdmissionError> {
    let path = dir.to_owned();
    let path_clone = dir.to_owned();

    let _metadata_scan_permit = match try_acquire_file_metadata_scan() {
        Ok(permit) => permit,
        Err(msg) => {
            return responder.send(ipc::CmFileResponseKind::ReadEmptyDirectories {
                request_id,
                path: path_clone,
                result: Err(msg),
            });
        }
    };
    let result = match spawn_blocking(move || {
        fs::get_empty_dirs_recursive(&path, include_hidden)
    })
    .await
    {
        Ok(Ok(fds)) => cm_file_directories(fds),
        Ok(Err(error)) => Err(fs::explain(&error, fs::Task::Read)),
        Err(error) => Err(format!("metadata task failed: {}", error)),
    };
    responder.send(ipc::CmFileResponseKind::ReadEmptyDirectories {
        request_id,
        path: path_clone,
        result,
    })
}

#[cfg(not(any(target_os = "ios")))]
async fn read_dir(
    dir: &str,
    include_hidden: bool,
    request_id: u64,
    responder: CmFileResponder<'_>,
) -> Result<(), CmEgressAdmissionError> {
    let requested_path = dir.to_owned();
    let path = {
        if dir.is_empty() {
            Config::get_home()
        } else {
            fs::get_path(dir)
        }
    };
    let _metadata_scan_permit = match try_acquire_file_metadata_scan() {
        Ok(permit) => permit,
        Err(msg) => {
            return responder.send(ipc::CmFileResponseKind::ReadDirectory {
                request_id,
                path: requested_path,
                result: Err(msg),
            });
        }
    };
    let result =
        match spawn_blocking(move || fs::read_dir(&path, include_hidden)).await
        {
            Ok(Ok(directory)) => cm_file_directory(directory),
            Ok(Err(error)) => Err(fs::explain(&error, fs::Task::Read)),
            Err(error) => Err(format!("metadata task failed: {}", error)),
        };
    responder.send(ipc::CmFileResponseKind::ReadDirectory {
        request_id,
        path: requested_path,
        result,
    })
}

#[cfg(not(any(target_os = "ios")))]
fn handle_result<S: std::fmt::Display>(
    res: std::result::Result<ResultType<()>, S>,
    request_id: u64,
    operation: ipc::CmFileOperation,
    responder: CmFileResponder<'_>,
) -> Result<(), CmEgressAdmissionError> {
    let result = match res {
        Err(error) => Err(error.to_string()),
        Ok(Err(error)) => Err(fs::explain(&error, fs::Task::Write)),
        Ok(Ok(())) => Ok(()),
    };
    responder.send(ipc::CmFileResponseKind::Operation {
        request_id,
        operation,
        result,
    })
}

#[cfg(not(any(target_os = "ios")))]
async fn remove_file(
    path: String,
    request_id: u64,
    responder: CmFileResponder<'_>,
) -> Result<(), CmEgressAdmissionError> {
    let operation = ipc::CmFileOperation::RemoveFile { path: path.clone() };
    handle_result(
        spawn_blocking(move || fs::remove_file(&path)).await,
        request_id,
        operation,
        responder,
    )
}

#[cfg(not(any(target_os = "ios")))]
async fn create_dir(
    path: String,
    request_id: u64,
    responder: CmFileResponder<'_>,
) -> Result<(), CmEgressAdmissionError> {
    let operation = ipc::CmFileOperation::CreateDirectory { path: path.clone() };
    handle_result(
        spawn_blocking(move || {
            #[cfg(test)]
            pause_cm_test_create_dir_before_effect(&path);
            fs::create_dir(&path)
        })
        .await,
        request_id,
        operation,
        responder,
    )
}

#[cfg(test)]
struct CmTestCreateDirPause {
    path: String,
    entered: tokio::sync::oneshot::Sender<()>,
    resume: std_mpsc::Receiver<()>,
}

#[cfg(test)]
static CM_TEST_CREATE_DIR_PAUSE: OnceLock<StdMutex<Option<CmTestCreateDirPause>>> = OnceLock::new();

#[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
struct CmTestReadTickPause {
    conn_id: i32,
    job_id: i32,
    entered: tokio::sync::oneshot::Sender<()>,
    resume: tokio::sync::oneshot::Receiver<()>,
}

#[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
static CM_TEST_READ_TICK_PAUSE: OnceLock<StdMutex<Option<CmTestReadTickPause>>> =
    OnceLock::new();

#[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
async fn pause_cm_test_read_tick_before_block(job_id: i32, conn_id: i32) {
    let gate = CM_TEST_READ_TICK_PAUSE.get_or_init(|| StdMutex::new(None));
    let pause = {
        let mut slot = gate.lock().unwrap();
        if slot
            .as_ref()
            .map(|pause| (pause.job_id, pause.conn_id))
            == Some((job_id, conn_id))
        {
            slot.take()
        } else {
            None
        }
    };
    if let Some(pause) = pause {
        let _ = pause.entered.send(());
        let _ = pause.resume.await;
    }
}

#[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
static CM_TEST_SELECTED_FILE_TASK_ABORT: OnceLock<
    StdMutex<Option<(i32, tokio::sync::oneshot::Sender<tokio::task::AbortHandle>)>>,
> = OnceLock::new();

#[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
fn publish_cm_test_selected_file_abort_handle(
    id: i32,
    handle: tokio::task::AbortHandle,
) {
    let gate = CM_TEST_SELECTED_FILE_TASK_ABORT.get_or_init(|| StdMutex::new(None));
    let mut slot = gate.lock().unwrap();
    if slot.as_ref().map(|(expected, _)| *expected) == Some(id) {
        if let Some((_, sender)) = slot.take() {
            let _ = sender.send(handle);
        }
    }
}

#[cfg(test)]
fn pause_cm_test_create_dir_before_effect(path: &str) {
    let mut slot = CM_TEST_CREATE_DIR_PAUSE
        .get_or_init(|| StdMutex::new(None))
        .lock()
        .unwrap();
    let pause = if slot.as_ref().map(|pause| pause.path.as_str()) == Some(path) {
        slot.take()
    } else {
        None
    };
    drop(slot);
    if let Some(pause) = pause {
        let _ = pause.entered.send(());
        let _ = pause.resume.recv();
    }
}

#[cfg(not(any(target_os = "ios")))]
async fn rename_file(
    path: String,
    new_name: String,
    request_id: u64,
    responder: CmFileResponder<'_>,
) -> Result<(), CmEgressAdmissionError> {
    let operation = ipc::CmFileOperation::Rename {
        path: path.clone(),
        new_name: new_name.clone(),
    };
    handle_result(
        spawn_blocking(move || fs::rename_file(&path, &new_name)).await,
        request_id,
        operation,
        responder,
    )
}

#[cfg(not(any(target_os = "ios")))]
async fn remove_dir(
    path: String,
    request_id: u64,
    recursive: bool,
    responder: CmFileResponder<'_>,
) -> Result<(), CmEgressAdmissionError> {
    let operation = ipc::CmFileOperation::RemoveDirectory {
        path: path.clone(),
        recursive,
    };
    let path = fs::get_path(&path);
    handle_result(
        spawn_blocking(move || {
            if recursive {
                fs::remove_empty_directory_tree(&path)
            } else {
                fs::remove_directory(&path)
            }
        })
        .await,
        request_id,
        operation,
        responder,
    )
}

#[cfg(any(target_os = "android", target_os = "ios", feature = "flutter"))]
#[inline]
pub fn handle_incoming_voice_call(
    id: i32,
    registry_generation: i64,
    call_id: i64,
    accept: bool,
) -> bool {
    #[cfg(not(any(target_os = "ios")))]
    if let Some(tx) = cm_voice_call_sender(id, registry_generation, call_id, true) {
        return match tx.send(Data::VoiceCallCommand(ipc::CmVoiceCallCommand::Respond {
            call_id,
            accept,
        })) {
            Ok(()) => true,
            Err(error) => {
                log::error!("CM voice response admission failed: {}", error);
                false
            }
        };
    };
    false
}

#[cfg(any(target_os = "android", target_os = "ios", feature = "flutter"))]
#[inline]
pub fn close_voice_call(id: i32, registry_generation: i64, call_id: i64) -> bool {
    #[cfg(not(any(target_os = "ios")))]
    if let Some(tx) = cm_voice_call_sender(id, registry_generation, call_id, false) {
        return match tx.send(Data::VoiceCallCommand(ipc::CmVoiceCallCommand::Stop {
            call_id,
        })) {
            Ok(()) => true,
            Err(error) => {
                log::error!("CM voice close admission failed: {}", error);
                false
            }
        };
    };
    false
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn quit_cm() {
    // in case of std::process::exit not work
    log::info!("quit cm");
    CLIENTS.write().unwrap().clients.clear();
    crate::platform::quit_gui();
}

#[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
mod owner_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// The first word of the manager is that it has taken the login.
    async fn next_after_login<S>(peer: &mut ipc::ConnectionTmpl<S>) -> ResultType<Option<Data>>
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    {
        loop {
            match peer.next().await {
                Ok(Some(Data::CmReady)) => {}
                other => return other,
            }
        }
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    mod receive_cleanup;

    use crate::ipc::Data;
    use hbb_common::tokio::runtime::Runtime;
    use std::fs;

    #[derive(Clone, Default)]
    struct CmTaskOwnerTestUi {
        added: Arc<AtomicBool>,
        reject_admission: Arc<AtomicBool>,
        admission_pause: Arc<StdMutex<Option<CmAdmissionPause>>>,
        removed: Arc<StdMutex<Vec<(i32, i64, bool)>>>,
        file_logs: Arc<StdMutex<Vec<(i32, i64, String, String)>>>,
        voice_states: Arc<StdMutex<Vec<(i32, i64, bool, bool)>>>,
    }

    struct CmAdmissionPause {
        entered: std::sync::mpsc::SyncSender<()>,
        resume: std::sync::mpsc::Receiver<()>,
    }

    impl InvokeUiCM for CmTaskOwnerTestUi {
        fn admit_connection(&self, _client: &Client) -> Result<(), String> {
            if self.reject_admission.load(Ordering::Acquire) {
                Err("test receiver refused admission".to_owned())
            } else {
                if let Some(pause) = lock_cm_egress_test(&self.admission_pause).take() {
                    pause.entered.send(()).map_err(|error| error.to_string())?;
                    pause.resume.recv().map_err(|error| error.to_string())?;
                }
                Ok(())
            }
        }

        fn publish_connection(&self, _client: &Client) {
            self.added.store(true, Ordering::Release);
        }

        fn remove_connection(&self, id: i32, registry_generation: i64, close: bool) {
            if id == 2_000_200_011 {
                println!("CM_SELECTED_FILE_CHILD_LOSS=owner-retired-before-abort");
                io::stdout().flush().unwrap();
            }
            lock_cm_egress_test(&self.removed).push((id, registry_generation, close));
        }

        fn new_message(&self, _id: i32, _registry_generation: i64, _text: String) {}

        fn change_theme(&self, _dark: String) {}

        fn change_language(&self) {}

        fn update_voice_call_state(&self, client: &Client) {
            lock_cm_egress_test(&self.voice_states).push((
                client.id,
                client.registry_generation,
                client.incoming_voice_call,
                client.in_voice_call,
            ));
        }

        fn file_transfer_log(
            &self,
            id: i32,
            registry_generation: i64,
            action: &str,
            log: &str,
        ) {
            lock_cm_egress_test(&self.file_logs).push((
                id,
                registry_generation,
                action.to_owned(),
                log.to_owned(),
            ));
        }
    }

    fn lock_cm_egress_test<T>(mutex: &StdMutex<T>) -> std::sync::MutexGuard<'_, T> {
        mutex
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[cfg(not(target_os = "ios"))]
    struct CmFileTestDir {
        path: PathBuf,
    }

    #[cfg(not(target_os = "ios"))]
    impl CmFileTestDir {
        fn new(label: &str) -> Self {
            let nonce = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "rustdesk_cm_file_{}_{}_{}",
                label,
                std::process::id(),
                nonce
            ));
            fs::create_dir(&path).expect("create CM file test directory");
            Self { path }
        }

        fn join(&self, name: &str) -> PathBuf {
            self.path.join(name)
        }
    }

    #[cfg(not(target_os = "ios"))]
    impl Drop for CmFileTestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[cfg(not(target_os = "ios"))]
    async fn next_cm_file_test_response(rx: &mut CmEgressReceiver) -> ipc::CmFileResponseKind {
        let item = tokio::time::timeout(std::time::Duration::from_secs(1), rx.recv())
            .await
            .expect("CM file response must be bounded")
            .expect("CM file response sender must remain live");
        match item {
            CmEgressItem::Data(Data::CmFileResponse(response)) => *response.response,
            _ => panic!("unexpected CM file response item"),
        }
    }

    fn cm_test_login_with_conn_type(id: i32, conn_type: ipc::CmAuthConnType) -> Data {
        let file = conn_type == ipc::CmAuthConnType::FileTransfer;
        Data::Login {
            id,
            is_file_transfer: file,
            is_view_camera: conn_type == ipc::CmAuthConnType::ViewCamera,
            is_terminal: conn_type == ipc::CmAuthConnType::Terminal,
            only_shown: false,
            port_forward: if conn_type == ipc::CmAuthConnType::PortForward {
                "127.0.0.1:1".to_owned()
            } else {
                String::new()
            },
            conn_type,
            peer_id: format!("peer-{id}"),
            name: "name".to_owned(),
            authorized: true,
            connected_at: Some(hbb_common::connection_time::BootTime::now().unwrap()),
            keyboard: true,
            clipboard: true,
            audio: true,
            file,
            file_transfer_enabled: false,
            privacy_mode: false,
            cm_auth_token: "test-token".to_owned(),
        }
    }

    fn cm_test_login_with_file_authority(id: i32, file: bool) -> Data {
        cm_test_login_with_conn_type(
            id,
            if file {
                ipc::CmAuthConnType::FileTransfer
            } else {
                ipc::CmAuthConnType::Remote
            },
        )
    }

    fn cm_test_login(id: i32) -> Data {
        cm_test_login_with_file_authority(id, false)
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    /// A drive that is slow for minutes. The session hears that the manager is at work.
    #[tokio::test]
    async fn a_manager_says_that_it_still_saves_a_file() {
        let (runner_io, peer_io) = tokio::io::duplex(64 * 1024);
        let mut peer = ipc::ConnectionTmpl::new(peer_io);
        let (tx, rx) = cm_egress_channel();
        let mut runner = IpcTaskRunner {
            stream: ipc::ConnectionTmpl::new(runner_io),
            cm: ConnectionManager::new(CmTaskOwnerTestUi::default(), 0),
            tx,
            rx,
            close: true,
            conn_id: 0,
            client_owner: None,
            file_authority: CmFileAuthority::absent(),
            cm_auth_token: String::new(),
            #[cfg(target_os = "windows")]
            file_transfer_enabled: false,
            #[cfg(target_os = "windows")]
            file_transfer_enabled_peer: false,
        };
        for signs in [0, 2] {
            let (saved, result) = tokio::sync::oneshot::channel();
            let drive = async {
                for _ in 0..signs {
                    assert!(matches!(peer.next().await.unwrap(), Some(Data::CmIsBusy)));
                }
                saved.send("saved").unwrap();
            };
            let waits = runner.wait_for_file_operation(result);
            let both = async { tokio::join!(waits, drive) };
            let limit = std::time::Duration::from_millis(ipc::CM_IS_BUSY_PERIOD_MS * (signs + 1) + 500);
            assert_eq!(tokio::time::timeout(limit, both).await.unwrap().0, Ok("saved"));
        }
        // A session that is gone does not keep the file from being saved.
        drop(peer);
        let (saved, result) = tokio::sync::oneshot::channel();
        let drive = async {
            tokio::time::sleep(std::time::Duration::from_millis(ipc::CM_IS_BUSY_PERIOD_MS + 200)).await;
            saved.send("saved").unwrap();
        };
        assert_eq!(tokio::join!(runner.wait_for_file_operation(result), drive).0, Ok("saved"));
    }

    async fn admitted_cm_transport_test<S>(
        id: i32,
        conn_type: ipc::CmAuthConnType,
        runner_io: S,
        peer_io: S,
    ) -> (
        tokio::task::JoinHandle<()>,
        ipc::ConnectionTmpl<S>,
        CmTaskOwnerTestUi,
    )
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        assert!(CLIENTS.read().unwrap().clients.get(&id)
            .map(|client| client.disconnected).unwrap_or(true));
        let ui = CmTaskOwnerTestUi::default();
        let mut runner_stream = ipc::ConnectionTmpl::new(runner_io);
        runner_stream.set_max_packet_length(ipc::CM_IPC_MAX_FRAME_BYTES);
        let mut peer = ipc::ConnectionTmpl::new(peer_io);
        peer.set_max_packet_length(ipc::CM_IPC_MAX_FRAME_BYTES);
        let (tx, rx) = cm_egress_channel();
        let mut runner = IpcTaskRunner {
            stream: runner_stream,
            cm: ConnectionManager::new(ui.clone(), 0),
            tx,
            rx,
            close: true,
            conn_id: 0,
            client_owner: None,
            file_authority: CmFileAuthority::absent(),
            cm_auth_token: String::new(),
            #[cfg(target_os = "windows")]
            file_transfer_enabled: false,
            #[cfg(target_os = "windows")]
            file_transfer_enabled_peer: false,
        };
        // A server applies the options of a login before it announces the login.
        #[cfg(target_os = "windows")]
        peer.send(&Data::ClipboardFileEnabled(true)).await.unwrap();
        peer.send(&cm_test_login_with_conn_type(id, conn_type))
            .await
            .unwrap();
        let task = tokio::spawn(async move {
            runner
                .run_with_authority_validator(
                    |_, _, _| async {
                        Ok(ipc::CmConnectionAuthority {
                            valid: true,
                            file: true,
                            clipboard: true,
                        })
                    },
                    || false,
                )
                .await;
        });
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while !ui.added.load(Ordering::Acquire) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("authenticated CM file login must be admitted");
        (task, peer, ui)
    }

    /// It cannot see that itself on Windows, and the viewer waits for the answer.
    #[cfg(target_os = "windows")]
    #[tokio::test]
    async fn the_host_learns_whether_files_were_copied() {
        let (task, mut peer, _ui) = admitted_cm_raw_test(9_300_077, ipc::CmAuthConnType::Remote).await;
        peer.send(&Data::AnnounceCopiedFiles).await.unwrap();
        let answer = async {
            loop {
                match peer.next().await.unwrap() {
                    Some(Data::CmReady | Data::ClipboardFile(clipboard::ClipboardFile::MonitorReady)) => {}
                    answer => return answer,
                }
            }
        };
        let answer = tokio::time::timeout(std::time::Duration::from_secs(5), answer).await.unwrap();
        assert!(matches!(answer, Some(Data::NoCopiedFiles { .. })), "{answer:?}");
        drop(peer);
        tokio::time::timeout(std::time::Duration::from_secs(5), task).await.unwrap().unwrap();
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    async fn admitted_cm_raw_test(
        id: i32,
        conn_type: ipc::CmAuthConnType,
    ) -> (
        tokio::task::JoinHandle<()>,
        ipc::ConnectionTmpl<tokio::io::DuplexStream>,
        CmTaskOwnerTestUi,
    ) {
        let (runner_io, peer_io) = tokio::io::duplex(ipc::CM_FILE_BLOCK_MAX_FRAME_BYTES * 2);
        admitted_cm_transport_test(id, conn_type, runner_io, peer_io).await
    }

    #[cfg(target_os = "linux")]
    async fn admitted_cm_native_output_test(
        id: i32,
    ) -> (
        tokio::task::JoinHandle<()>,
        ipc::ConnectionTmpl<tokio::net::UnixStream>,
        std::os::unix::net::UnixStream,
        CmTaskOwnerTestUi,
    ) {
        use hbb_common::libc;
        use std::os::fd::AsRawFd;

        let (runner, peer) = std::os::unix::net::UnixStream::pair().unwrap();
        let requested: libc::c_int = 4096;
        assert_eq!(unsafe {
            libc::setsockopt(runner.as_raw_fd(), libc::SOL_SOCKET, libc::SO_SNDBUF,
                (&requested as *const libc::c_int).cast(), std::mem::size_of_val(&requested) as _)
        }, 0);
        let mut actual: libc::c_int = 0;
        let mut size = std::mem::size_of_val(&actual) as libc::socklen_t;
        assert_eq!(unsafe {
            libc::getsockopt(runner.as_raw_fd(), libc::SOL_SOCKET, libc::SO_SNDBUF,
                (&mut actual as *mut libc::c_int).cast(), &mut size)
        }, 0);
        assert!(actual > 0 && actual < 64 * 1024);
        runner.set_nonblocking(true).unwrap();
        peer.set_nonblocking(true).unwrap();
        let observer = peer.try_clone().unwrap();
        let (task, peer, ui) = admitted_cm_transport_test(
            id, ipc::CmAuthConnType::FileTransfer,
            tokio::net::UnixStream::from_std(runner).unwrap(),
            tokio::net::UnixStream::from_std(peer).unwrap(),
        ).await;
        (task, peer, observer, ui)
    }

    #[cfg(target_os = "linux")]
    async fn observe_cm_native_output(socket: &std::os::unix::net::UnixStream) {
        use hbb_common::libc;
        use std::os::fd::AsRawFd;

        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                let mut byte = 0u8;
                let count = unsafe {
                    libc::recv(socket.as_raw_fd(), (&mut byte as *mut u8).cast(), 1,
                        libc::MSG_PEEK | libc::MSG_DONTWAIT)
                };
                if count == 1 { break; }
                assert_eq!(count, -1, "the native writer must remain connected");
                assert_eq!(std::io::Error::last_os_error().kind(), std::io::ErrorKind::WouldBlock);
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
        }).await.expect("the actual kernel socket must contain response bytes");
    }

    #[cfg(target_os = "linux")]
    async fn retire_cm_stalled_output_test(
        mut task: tokio::task::JoinHandle<()>,
        id: i32,
        generation: i64,
        ui: &CmTaskOwnerTestUi,
        stale_sender: CmEgressSender,
    ) {
        let natural = match tokio::time::timeout(
            std::time::Duration::from_millis(6500), &mut task,
        ).await {
            Ok(result) => { result.expect("CM response timeout must not panic"); true }
            Err(_) => {
                task.abort();
                assert!(task.await.unwrap_err().is_cancelled());
                false
            }
        };
        assert_eq!(*lock_cm_egress_test(&ui.removed), vec![(id, generation, true)]);
        assert!(!CLIENTS.read().unwrap().clients.contains_key(&id));
        assert!(matches!(stale_sender.send(Data::Close), Err(CmEgressAdmissionError::ReceiverGone)));
        assert!(natural, "CM stalled output required watchdog cancellation instead of terminal retirement");
    }

    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "current_thread")]
    async fn cm_file_log_reports_native_read_outcomes() {
        use std::os::unix::fs::PermissionsExt;

        let temp = CmFileTestDir::new("terminal_read_logs");
        let mut missing = Vec::new();
        for (offset, name, content, denied) in [
            (0, "complete.zip", b"completed bytes".as_slice(), false),
            (1, "empty.zip", b"".as_slice(), false),
            (2, "unreadable.zip", b"not readable".as_slice(), true),
        ] {
            let id = 2_000_230_001 + offset;
            let source = temp.join(name);
            fs::write(&source, content).unwrap();
            if denied {
                fs::set_permissions(&source, fs::Permissions::from_mode(0)).unwrap();
                assert_eq!(fs::File::open(&source).unwrap_err().kind(),
                    std::io::ErrorKind::PermissionDenied);
            }
            let (mut task, mut peer, observer, ui) = admitted_cm_native_output_test(id).await;
            let owner = CLIENTS.read().unwrap().clients[&id].registry_generation;
            peer.send(&Data::AuthorizedFS {
                cm_auth_token: "test-token".to_owned(),
                fs: ipc::FS::ReadFile {
                    path: source.to_string_lossy().into_owned(), id: 17, file_num: 0,
                    include_hidden: true, conn_id: id, pieces: None, overwrite_detection: false,
                    generation: 4,
                },
            }).await.unwrap();
            let mut received = Vec::new();
            let mut initialized = 0;
            let error = loop {
                let response = tokio::time::timeout(std::time::Duration::from_secs(2), next_after_login(&mut peer))
                    .await.unwrap().unwrap().unwrap();
                let Data::CmFileResponse(envelope) = response else {
                    panic!("expected typed file reply");
                };
                match *envelope.response {
                    ipc::CmFileResponseKind::ReadJobInit { id: 17, generation: 4, result: Ok(_) } => {
                        initialized += 1;
                    }
                    ipc::CmFileResponseKind::ReadBlock {
                        id: 17, generation: 4, file_num: 0, compressed: false, ..
                    } => {
                        let raw = tokio::time::timeout(
                            std::time::Duration::from_secs(2), peer.next_raw(),
                        ).await.unwrap().unwrap();
                        received.extend_from_slice(&raw);
                    }
                    ipc::CmFileResponseKind::ReadDone { id: 17, generation: 4, file_num: 1 } => {
                        break String::new();
                    }
                    ipc::CmFileResponseKind::ReadError { id: 17, generation: 4, error, .. } => {
                        break error;
                    }
                    reply => panic!("unexpected file outcome: {reply:?}"),
                }
            };
            peer.send(&Data::Close).await.unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(2), &mut task)
                .await.unwrap().unwrap();
            drop(peer);
            drop(observer);
            assert_eq!(*lock_cm_egress_test(&ui.removed), vec![(id, owner, true)]);
            assert!(!CLIENTS.read().unwrap().clients.contains_key(&id));
            assert!(!cm_read_tick_source_open(&source));
            assert_eq!(initialized, 1);
            assert_eq!(!error.is_empty(), denied);
            assert_eq!(received.as_slice(), if denied { b"" } else { content });

            let logs = lock_cm_egress_test(&ui.file_logs);
            let mut terminal = Vec::new();
            for (connection, generation, action, log) in logs.iter() {
                assert_eq!((*connection, *generation, action.as_str()), (id, owner, "transfer"));
                let value: serde_json::Value = serde_json::from_str(log).unwrap();
                let entries = value.as_array().cloned().unwrap_or_else(|| vec![value]);
                for entry in entries {
                    if entry["done"] == true || entry["error"].as_str().map_or(false, |e| !e.is_empty()) {
                        terminal.push(entry);
                    }
                }
            }
            println!("CM_FILE_LOG_CASE={name} bytes={} terminal_logs={} owner_retired=true source_closed=true",
                received.len(), terminal.len());
            if terminal.len() != 1 {
                missing.push((name, terminal.len()));
            } else {
                let log = &terminal[0];
                assert_eq!(log["connId"], id);
                assert_eq!(log["id"], 17);
                assert_eq!(log["dataSource"], source.to_string_lossy().as_ref());
                assert_eq!(log["done"], !denied);
                assert_eq!(log["cancel"], false);
                assert_eq!(log["error"], error);
                assert_eq!(log["finishedSize"], received.len());
            }
            if denied {
                fs::set_permissions(&source, fs::Permissions::from_mode(0o600)).unwrap();
            }
        }
        assert!(missing.is_empty(), "native terminal outcomes missing from CM UI: {missing:?}");
    }

    /// The next message of the connection manager about the file with number 17, with its content.
    #[cfg(target_os = "linux")]
    async fn next_read_response(peer: &mut ipc::ConnectionTmpl<tokio::net::UnixStream>, patience: std::time::Duration)
        -> Option<(ipc::CmFileResponseKind, usize)> {
        let response = tokio::time::timeout(patience, next_after_login(peer)).await.ok()?.unwrap().unwrap();
        let Data::CmFileResponse(envelope) = response else { panic!("expected typed file reply") };
        let length = match *envelope.response {
            ipc::CmFileResponseKind::ReadBlock { .. } => peer.next_raw().await.unwrap().len(),
            _ => 0,
        };
        Some((*envelope.response, length))
    }

    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "current_thread")]
    async fn the_manager_reads_a_file_only_as_fast_as_the_line_takes_it() {
        const BLOCKS: usize = 40;
        let temp = CmFileTestDir::new("read_brake");
        let source = temp.join("large.zip");
        fs::write(&source, vec![7; BLOCKS * 128 * 1024]).unwrap();
        let id = 2_000_230_201;
        let (task, mut peer, _observer, _ui) = admitted_cm_native_output_test(id).await;
        peer.send(&Data::AuthorizedFS {
            cm_auth_token: "test-token".to_owned(),
            fs: ipc::FS::ReadFile {
                path: source.to_string_lossy().into_owned(), id: 17, file_num: 0, include_hidden: true, conn_id: id,
                pieces: None, overwrite_detection: false, generation: 4,
            },
        }).await.unwrap();
        let patience = std::time::Duration::from_millis(300);
        let mut blocks = 0;
        while let Some((response, _)) = next_read_response(&mut peer, patience).await {
            blocks += usize::from(matches!(response, ipc::CmFileResponseKind::ReadBlock { .. }));
        }
        assert!(blocks <= 4, "{blocks} blocks came although the line has taken none");
        // Each report brings the next one, and there is no clock.
        let taken = Data::AuthorizedFS {
            cm_auth_token: "test-token".to_owned(),
            fs: ipc::FS::ReadTaken { id: 17, conn_id: id, generation: 4 },
        };
        let is_done = loop {
            peer.send(&taken).await.unwrap();
            match next_read_response(&mut peer, patience * 10).await {
                Some((ipc::CmFileResponseKind::ReadBlock { .. }, _)) => blocks += 1,
                response => break matches!(response, Some((ipc::CmFileResponseKind::ReadDone { .. }, _))),
            }
        };
        // The last one is empty.
        assert_eq!((is_done, blocks), (true, BLOCKS + 1));
        task.abort();
    }

    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "current_thread")]
    async fn cm_file_operation_reports_native_outcomes() {
        use std::os::unix::fs::PermissionsExt;

        let temp = CmFileTestDir::new("operation_logs");
        let id = 2_000_230_101;
        let (mut task, mut peer, observer, ui) = admitted_cm_native_output_test(id).await;
        let owner = CLIENTS.read().unwrap().clients[&id].registry_generation;
        let mut request_id = 0_u64;
        for denied in [false, true] {
            for kind in ["create_dir", "rename", "remove_file", "remove_dir", "remove_tree"] {
                request_id += 1;
                let parent = temp.join(&format!("{kind}-{denied}"));
                fs::create_dir(&parent).unwrap();
                let path = parent.join("source");
                let target = parent.join("renamed");
                let directory = matches!(kind, "create_dir" | "remove_dir" | "remove_tree");
                if kind != "create_dir" {
                    if directory {
                        fs::create_dir(&path).unwrap();
                        if kind == "remove_tree" {
                            if denied { fs::write(path.join("keep"), b"retained").unwrap(); }
                            else { fs::create_dir(path.join("empty")).unwrap(); }
                        }
                    } else {
                        fs::write(&path, b"retained").unwrap();
                    }
                }
                if denied && kind != "remove_tree" {
                    fs::set_permissions(&parent, fs::Permissions::from_mode(0o500)).unwrap();
                }
                let path_text = path.to_string_lossy().into_owned();
                let job_id = request_id as i32;
                let (command, operation) = match kind {
                    "create_dir" => (
                        ipc::FS::CreateDir { path: path_text.clone(), id: job_id, request_id },
                        ipc::CmFileOperation::CreateDirectory { path: path_text.clone() },
                    ),
                    "rename" => (
                        ipc::FS::Rename { path: path_text.clone(), new_name: "renamed".to_owned(), id: job_id, request_id },
                        ipc::CmFileOperation::Rename { path: path_text.clone(), new_name: "renamed".to_owned() },
                    ),
                    "remove_file" => (
                        ipc::FS::RemoveFile { path: path_text.clone(), id: job_id, file_num: 0, request_id },
                        ipc::CmFileOperation::RemoveFile { path: path_text.clone() },
                    ),
                    _ => (
                        ipc::FS::RemoveDir { path: path_text.clone(), id: job_id, recursive: kind == "remove_tree", request_id },
                        ipc::CmFileOperation::RemoveDirectory { path: path_text.clone(), recursive: kind == "remove_tree" },
                    ),
                };
                let pause = if kind == "create_dir" {
                    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
                    let (resume_tx, resume_rx) = std_mpsc::sync_channel(1);
                    let mut slot = CM_TEST_CREATE_DIR_PAUSE.get_or_init(|| StdMutex::new(None)).lock().unwrap();
                    assert!(slot.is_none());
                    *slot = Some(CmTestCreateDirPause {
                        path: path_text.clone(), entered: entered_tx, resume: resume_rx,
                    });
                    Some((entered_rx, resume_tx))
                } else { None };
                peer.send(&Data::AuthorizedFS {
                    cm_auth_token: "test-token".to_owned(), fs: command,
                }).await.unwrap();
                if let Some((entered, resume)) = pause {
                    tokio::time::timeout(std::time::Duration::from_secs(2), entered).await.unwrap().unwrap();
                    let early_effect = path.exists();
                    resume.send(()).unwrap();
                    assert!(!early_effect);
                }
                let Data::CmFileResponse(response) = tokio::time::timeout(
                    std::time::Duration::from_secs(2), next_after_login(&mut peer),
                ).await.unwrap().unwrap().unwrap() else { panic!("typed native operation response"); };
                assert_eq!(response.conn_id, id);
                assert_eq!(response.cm_auth_token, "test-token");
                let ipc::CmFileResponseKind::Operation { request_id: actual_id, operation: actual, result } =
                    *response.response else { panic!("operation result"); };
                assert_eq!(actual_id, request_id);
                assert_eq!(actual, operation);
                assert_eq!(result.is_err(), denied);
                if denied {
                    assert_eq!(path.exists(), kind != "create_dir");
                    if !directory { assert_eq!(fs::read(&path).unwrap(), b"retained"); }
                    if kind == "remove_tree" { assert_eq!(fs::read(path.join("keep")).unwrap(), b"retained"); }
                } else if kind == "create_dir" {
                    assert!(path.is_dir());
                } else {
                    assert!(!path.exists());
                    if kind == "rename" { assert_eq!(fs::read(&target).unwrap(), b"retained"); }
                }
                fs::set_permissions(&parent, fs::Permissions::from_mode(0o700)).unwrap();
            }
        }
        peer.send(&Data::Close).await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), &mut task).await.unwrap().unwrap();
        drop((peer, observer));
        assert_eq!(*lock_cm_egress_test(&ui.removed), vec![(id, owner, true)]);
        assert!(!CLIENTS.read().unwrap().clients.contains_key(&id));
    }

    #[cfg(target_os = "linux")]
    fn cm_read_tick_source_open(path: &std::path::Path) -> bool {
        std::fs::read_dir("/proc/self/fd").unwrap().any(|entry| {
            match std::fs::read_link(entry.unwrap().path()) {
                Ok(target) => target == path,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
                Err(error) => panic!("inspect owned read-tick descriptor: {error}"),
            }
        })
    }

    #[cfg(target_os = "linux")]
    fn cm_read_tick_test_jobs(
        temp: &CmFileTestDir,
        paused: bool,
        missing: bool,
    ) -> (Vec<CmTransferJob>, PathBuf, PathBuf, PathBuf) {
        let first = temp.join("first.zip");
        let next = temp.join("next.zip");
        let parked = temp.join("parked.zip");
        std::fs::write(&first, b"bad").unwrap();
        std::fs::write(&next, b"healthy!").unwrap();
        std::fs::write(&parked, b"paused").unwrap();
        let make_job = |id, generation, path: &PathBuf| {
            let mut job = hbb_common::fs::TransferJob::new_read(
                id, hbb_common::fs::JobType::Generic, String::new(), path.clone(),
                0, false, true, true,
            ).unwrap();
            job.conn_id = 42;
            CmTransferJob { generation, job, waiting_request: None, on_the_way: 0 }
        };
        let mut jobs = Vec::new();
        if paused {
            let mut job = make_job(500, 3, &parked);
            job.job.is_last_job = true;
            jobs.push(job);
        }
        jobs.push(make_job(501, 7, &first));
        jobs.push(make_job(502, 9, &next));
        if missing {
            std::fs::rename(&first, temp.join("displaced.zip")).unwrap();
        } else {
            std::fs::OpenOptions::new().write(true).open(&first).unwrap().set_len(2).unwrap();
        }
        (jobs, first, next, parked)
    }

    #[cfg(target_os = "linux")]
    async fn cm_read_tick_native_response(
        rx: &mut CmEgressReceiver,
        sender: &mut ipc::ConnectionTmpl<tokio::net::UnixStream>,
        peer: &mut ipc::ConnectionTmpl<tokio::net::UnixStream>,
    ) -> ipc::CmFileResponseKind {
        let Some(CmEgressItem::Data(data)) = rx.take_next().expect("live bounded response queue") else {
            panic!("selected tick did not admit a response");
        };
        let decoded = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            sender.send(&data).await.expect("write actual native IPC frame");
            next_after_login(peer).await.expect("read actual native IPC frame").expect("one IPC frame")
        }).await.expect("native IPC response deadline");
        let Data::CmFileResponse(envelope) = decoded else { panic!("expected typed CM file response"); };
        assert_eq!(envelope.conn_id, 42);
        assert_eq!(envelope.cm_auth_token, "tick-token");
        *envelope.response
    }

    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "current_thread")]
    async fn cm_read_tick_retires_only_the_selected_failed_job_before_next_work() {
        for paused in [false, true] {
            for missing in [false, true] {
                let temp = CmFileTestDir::new("one_selected_read_tick");
                let (mut jobs, first, next, parked) = cm_read_tick_test_jobs(&temp, paused, missing);
                let (tx, mut rx) = cm_egress_channel();
                let responder = CmFileResponder { tx: &tx, conn_id: 42, cm_auth_token: "tick-token" };
                handle_read_jobs_tick(&mut jobs, responder).await.expect("run the selected tick");
                assert_eq!(jobs.len(), if paused { 2 } else { 1 });
                assert!(jobs.iter().all(|transfer| transfer.job.id() != 501));
                assert!(!cm_read_tick_source_open(&first), "failed source must be retired");
                assert!(!cm_read_tick_source_open(&parked), "paused source must remain unopened");
                assert!(!cm_read_tick_source_open(&next), "later work cannot share this tick");
                let next_job = jobs.iter().find(|transfer| transfer.job.id() == 502).unwrap();
                assert!(!next_job.job.file_is_waiting());
                assert_eq!((next_job.job.file_num(), next_job.job.finished_size(), next_job.job.transferred()),
                    (0, 0, 0));
                assert_eq!(lock_cm_egress(&tx.state).queue.len(), 1);

                let (sender, peer) = tokio::net::UnixStream::pair().unwrap();
                let mut sender = ipc::ConnectionTmpl::new(sender);
                let mut peer = ipc::ConnectionTmpl::new(peer);
                match cm_read_tick_native_response(&mut rx, &mut sender, &mut peer).await {
                    ipc::CmFileResponseKind::ReadError { id: 501, generation: 7, file_num: 0, error, continues: false } => {
                        assert!(!error.is_empty());
                        if !missing { assert!(error.contains("it became shorter")); }
                    }
                    response => panic!("wrong exact failed-job response: {response:?}"),
                }
                assert!(rx.take_next().unwrap().is_none(), "later work cannot share this tick");
                handle_read_jobs_tick(&mut jobs, responder).await.expect("run a separate next tick");
                assert!(cm_read_tick_source_open(&next));
                assert_eq!(lock_cm_egress(&tx.state).queue.len(), 1);
                match cm_read_tick_native_response(&mut rx, &mut sender, &mut peer).await {
                    ipc::CmFileResponseKind::ReadDigest { id: 502, generation: 9, file_num: 0, file_size: 8, .. } => {}
                    response => panic!("next exact job did not admit its own digest: {response:?}"),
                }
                assert!(rx.take_next().unwrap().is_none());
                drop(jobs);
                assert!(!cm_read_tick_source_open(&next), "the exact next source must close on retirement");
                assert_eq!(std::fs::read(&next).unwrap(), b"healthy!");
            }
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "current_thread")]
    async fn cm_read_tick_response_refusal_retains_selected_ownership_until_drain() {
        let temp = CmFileTestDir::new("read_tick_response_refusal");
        let (mut jobs, first, next, parked) = cm_read_tick_test_jobs(&temp, true, false);
        let (tx, mut rx) = cm_egress_channel_with_limits(CmEgressLimits {
            max_messages: 0,
            ..CM_EGRESS_LIMITS
        });
        let result = handle_read_jobs_tick(&mut jobs,
            CmFileResponder { tx: &tx, conn_id: 42, cm_auth_token: "tick-token" }).await;
        assert_eq!(result, Err(CmEgressAdmissionError::Failed(CmEgressFailure::MessageCapacity)));
        assert_eq!(jobs.len(), 3, "the refusing caller retains its complete owned tree");
        assert!(cm_read_tick_source_open(&first));
        assert!(!cm_read_tick_source_open(&next));
        assert!(!cm_read_tick_source_open(&parked));
        assert!(!jobs[2].job.file_is_waiting());
        assert!(matches!(rx.take_next().unwrap(),
            Some(CmEgressItem::Failed(CmEgressFailure::MessageCapacity))));
        drop(jobs);
        assert!(!cm_read_tick_source_open(&first));
        assert!(!cm_read_tick_source_open(&next));
    }

    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "current_thread")]
    async fn r_s11fi_cm_stalled_directory_response_retires_native_socket_owner() {
        let id = 2_000_200_020;
        let temp = CmFileTestDir::new("native_directory_output");
        for index in 0..512 {
            std::fs::write(temp.join(&format!("{index:04}_{}", "n".repeat(192))), b"keep").unwrap();
        }
        let (task, mut peer, observer, ui) = admitted_cm_native_output_test(id).await;
        let generation = CLIENTS.read().unwrap().clients[&id].registry_generation;
        let stale_sender = CLIENTS.read().unwrap().clients[&id].tx.clone();
        peer.send(&Data::AuthorizedFS {
            cm_auth_token: "test-token".to_owned(),
            fs: ipc::FS::ReadDir { dir: get_string(&temp.path), include_hidden: true, request_id: 7 },
        }).await.unwrap();
        observe_cm_native_output(&observer).await;
        retire_cm_stalled_output_test(task, id, generation, &ui, stale_sender).await;
        assert_eq!(std::fs::read_dir(&temp.path).unwrap().count(), 512);

        let (mut task, mut peer, _observer, ui) = admitted_cm_native_output_test(id).await;
        assert!(CLIENTS.read().unwrap().clients[&id].registry_generation > generation);
        peer.send(&Data::AuthorizedFS {
            cm_auth_token: "test-token".to_owned(),
            fs: ipc::FS::ReadDir { dir: get_string(&temp.path), include_hidden: true, request_id: 8 },
        }).await.unwrap();
        let response = tokio::time::timeout(std::time::Duration::from_secs(2), next_after_login(&mut peer))
            .await.unwrap().unwrap().unwrap();
        let Data::CmFileResponse(envelope) = response else { panic!("expected typed directory reply"); };
        let ipc::CmFileResponseKind::ReadDirectory { request_id, result: Ok(directory), .. } =
            *envelope.response else { panic!("expected fresh directory result"); };
        assert_eq!(request_id, 8);
        assert_eq!(directory.entries.len(), 512);
        assert_eq!(directory.path, get_string(&temp.path));
        peer.send(&Data::Close).await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), &mut task).await.unwrap().unwrap();
        assert_eq!(lock_cm_egress_test(&ui.removed).len(), 1);
    }

    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "current_thread")]
    async fn r_s11fi_cm_stalled_read_block_retires_native_source_and_recovers() {
        let id = 2_000_200_021;
        let temp = CmFileTestDir::new("native_read_output");
        let source = temp.join("source.zip");
        let content = vec![0x5a; 128 * 1024];
        std::fs::write(&source, &content).unwrap();
        let request = Data::AuthorizedFS {
            cm_auth_token: "test-token".to_owned(),
            fs: ipc::FS::ReadFile { path: get_string(&source), id: 17, file_num: 0,
                include_hidden: true, conn_id: id, pieces: None, overwrite_detection: false, generation: 4 },
        };
        let (task, mut peer, observer, ui) = admitted_cm_native_output_test(id).await;
        let generation = CLIENTS.read().unwrap().clients[&id].registry_generation;
        let stale_sender = CLIENTS.read().unwrap().clients[&id].tx.clone();
        peer.send(&request).await.unwrap();
        for expected_init in [true, false] {
            let response = tokio::time::timeout(std::time::Duration::from_secs(2), next_after_login(&mut peer))
                .await.unwrap().unwrap().unwrap();
            let Data::CmFileResponse(envelope) = response else { panic!("expected typed file reply"); };
            assert!(match *envelope.response {
                ipc::CmFileResponseKind::ReadJobInit { id: 17, generation: 4, result: Ok(_) } => expected_init,
                ipc::CmFileResponseKind::ReadBlock { id: 17, generation: 4, file_num: 0, compressed: false, .. } => !expected_init,
                _ => false,
            });
        }
        observe_cm_native_output(&observer).await;
        retire_cm_stalled_output_test(task, id, generation, &ui, stale_sender).await;
        assert_eq!(std::fs::read(&source).unwrap(), content);
        let source_open = std::fs::read_dir("/proc/self/fd").unwrap().any(|entry| {
            match std::fs::read_link(entry.unwrap().path()) {
                Ok(path) => path == source,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
                Err(error) => panic!("inspect native source handle: {error}"),
            }
        });
        assert!(!source_open, "the retired CM runner must close its exact source descriptor");

        let (mut task, mut peer, _observer, ui) = admitted_cm_native_output_test(id).await;
        assert!(CLIENTS.read().unwrap().clients[&id].registry_generation > generation);
        peer.send(&request).await.unwrap();
        let mut received = Vec::new();
        loop {
            let response = tokio::time::timeout(std::time::Duration::from_secs(2), next_after_login(&mut peer))
                .await.unwrap().unwrap().unwrap();
            let Data::CmFileResponse(envelope) = response else { panic!("expected typed file reply"); };
            match *envelope.response {
                ipc::CmFileResponseKind::ReadJobInit { id: 17, generation: 4, result: Ok(_) } => {}
                ipc::CmFileResponseKind::ReadBlock { id: 17, generation: 4, file_num: 0, compressed: false, .. } => {
                    let raw = tokio::time::timeout(std::time::Duration::from_secs(2), peer.next_raw())
                        .await.unwrap().unwrap();
                    received.extend_from_slice(&raw);
                }
                ipc::CmFileResponseKind::ReadDone { id: 17, generation: 4, file_num: 1 } => break,
                reply => panic!("unexpected fresh-transfer reply: {reply:?}"),
            }
        }
        assert_eq!(received, content);
        peer.send(&Data::Close).await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), &mut task).await.unwrap().unwrap();
        assert_eq!(lock_cm_egress_test(&ui.removed).len(), 1);
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    async fn admitted_cm_file_raw_test(
        id: i32,
    ) -> (
        tokio::task::JoinHandle<()>,
        ipc::ConnectionTmpl<tokio::io::DuplexStream>,
        CmTaskOwnerTestUi,
    ) {
        admitted_cm_raw_test(id, ipc::CmAuthConnType::FileTransfer).await
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[tokio::test(flavor = "current_thread")]
    async fn r_s11is_desktop_cm_cancellation_drains_selected_file_operation() {
        let id = 2_000_200_010;
        let temp = CmFileTestDir::new("desktop_cancel_selected_file_operation");
        let directory = temp.join("must-finish-before-successor");
        let path = directory.to_string_lossy().into_owned();
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (resume_tx, resume_rx) = std_mpsc::sync_channel(1);
        let gate = CM_TEST_CREATE_DIR_PAUSE.get_or_init(|| StdMutex::new(None));
        {
            let mut slot = gate.lock().unwrap();
            assert!(slot.is_none());
            *slot = Some(CmTestCreateDirPause {
                path: path.clone(),
                entered: entered_tx,
                resume: resume_rx,
            });
        }

        let (task, mut peer, ui) = admitted_cm_file_raw_test(id).await;
        let generation = CLIENTS
            .read()
            .unwrap()
            .clients
            .get(&id)
            .map(|client| client.registry_generation)
            .unwrap();
        peer.send(&Data::AuthorizedFS {
            cm_auth_token: "test-token".to_owned(),
            fs: ipc::FS::CreateDir {
                path,
                id: 1,
                request_id: 1,
            },
        })
        .await
        .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), entered_rx)
            .await
            .expect("real filesystem worker must enter its pre-effect gate")
            .expect("real filesystem worker must signal entry");

        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert!(!directory.exists());
        assert_eq!(
            CLIENTS
                .read()
                .unwrap()
                .clients
                .get(&id)
                .map(|client| client.registry_generation),
            Some(generation)
        );
        assert!(lock_cm_egress_test(&ui.removed).is_empty());
        let mut successor = registry_test_client(id, "same-peer");
        assert!(matches!(
            CLIENTS.write().unwrap().admit(&mut successor, 1),
            Err(CmClientAdmissionError::FileOperationInFlight)
        ));

        resume_tx.send(()).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                let registry = CLIENTS.read().unwrap();
                if !registry.clients.contains_key(&id)
                    && !registry.in_flight_file_operations.contains_key(&id)
                {
                    break;
                }
                drop(registry);
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("cancelled desktop file work must retire before successor admission");
        assert!(directory.is_dir());
        assert_eq!(
            *lock_cm_egress_test(&ui.removed),
            vec![(id, generation, true)]
        );

        let (successor_task, successor_peer, successor_ui) =
            admitted_cm_file_raw_test(id).await;
        successor_task.abort();
        assert!(tokio::time::timeout(std::time::Duration::from_secs(2), successor_task)
            .await
            .expect("idle successor cancellation must finish")
            .unwrap_err()
            .is_cancelled());
        drop(successor_peer);
        assert_eq!(lock_cm_egress_test(&successor_ui.removed).len(), 1);
        assert!(!CLIENTS.read().unwrap().clients.contains_key(&id));
    }

    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "current_thread")]
    async fn r_s11is_desktop_selected_file_child_loss_is_process_fatal() {
        use std::os::unix::process::ExitStatusExt;

        const TEST_NAME: &str =
            "ui_cm_interface::tests::r_s11is_desktop_selected_file_child_loss_is_process_fatal";
        const CHILD_PATH: &str = "RUSTDESK_CM_TEST_SELECTED_FILE_CHILD_LOSS_PATH";
        const CHILD_READY: &str = "CM_SELECTED_FILE_CHILD_LOSS=selected-worker-paused";
        const CHILD_REMOVED: &str = "CM_SELECTED_FILE_CHILD_LOSS=owner-retired-before-abort";

        if let Some(path) = std::env::var_os(CHILD_PATH) {
            let id = 2_000_200_011;
            let directory = PathBuf::from(path);
            let path = directory.to_string_lossy().into_owned();
            let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
            let (_resume_tx, resume_rx) = std_mpsc::sync_channel(1);
            let pause = CM_TEST_CREATE_DIR_PAUSE.get_or_init(|| StdMutex::new(None));
            {
                let mut slot = pause.lock().unwrap();
                assert!(slot.is_none());
                *slot = Some(CmTestCreateDirPause {
                    path: path.clone(),
                    entered: entered_tx,
                    resume: resume_rx,
                });
            }
            let (abort_tx, abort_rx) = tokio::sync::oneshot::channel();
            let hook = CM_TEST_SELECTED_FILE_TASK_ABORT.get_or_init(|| StdMutex::new(None));
            {
                let mut slot = hook.lock().unwrap();
                assert!(slot.is_none());
                *slot = Some((id, abort_tx));
            }

            let (_runner, mut peer, _ui) = admitted_cm_file_raw_test(id).await;
            peer.send(&Data::AuthorizedFS {
                cm_auth_token: "test-token".to_owned(),
                fs: ipc::FS::CreateDir {
                    path,
                    id: 1,
                    request_id: 1,
                },
            })
            .await
            .unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(2), entered_rx)
                .await
                .expect("selected filesystem worker must enter its pre-effect gate")
                .expect("selected filesystem worker must signal entry");
            let abort = tokio::time::timeout(std::time::Duration::from_secs(2), abort_rx)
                .await
                .expect("desktop runner must publish its exact selected child task")
                .expect("selected child task must retain an abort handle");
            assert!(!directory.exists());
            assert!(CLIENTS.read().unwrap().clients.contains_key(&id));
            assert!(CLIENTS
                .read()
                .unwrap()
                .in_flight_file_operations
                .contains_key(&id));
            println!("{CHILD_READY}");
            io::stdout().flush().unwrap();
            abort.abort();
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            panic!("selected child task loss must terminate before owner retirement");
        }

        let temp = CmFileTestDir::new("desktop_selected_child_loss");
        let directory = temp.join("must-not-be-created-after-child-loss");
        let child_path = directory.clone();
        let (timed_out, output) = tokio::task::spawn_blocking(move || {
            let mut child = std::process::Command::new(std::env::current_exe().unwrap())
                .arg("--exact")
                .arg(TEST_NAME)
                .arg("--nocapture")
                .env(CHILD_PATH, child_path)
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .expect("start isolated selected-child-loss test process");
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
            loop {
                match child.try_wait() {
                    Ok(Some(_)) => break,
                    Ok(None) if std::time::Instant::now() >= deadline => {
                        let _ = child.kill();
                        return (true, child.wait_with_output().unwrap());
                    }
                    Ok(None) => std::thread::sleep(std::time::Duration::from_millis(10)),
                    Err(error) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        panic!("cannot observe selected-child-loss test process: {error}");
                    }
                }
            }
            (false, child.wait_with_output().unwrap())
        })
        .await
        .expect("selected-child-loss process must be joined");
        assert!(
            !timed_out,
            "selected-child-loss process timed out: {output:?}"
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains(CHILD_READY),
            "selected worker did not reach abort point: {output:?}"
        );
        assert!(
            !stdout.contains(CHILD_REMOVED),
            "selected owner retired before process abort: {output:?}"
        );
        assert_eq!(
            output.status.signal(),
            Some(nix::libc::SIGABRT),
            "selected child loss did not fail closed: {output:?}"
        );
        assert!(!directory.exists());
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[tokio::test(flavor = "current_thread")]
    async fn r_s11is_desktop_read_tick_cancellation_drains_exact_owner() {
        let id = 2_000_200_012;
        let job_id = 77;
        let temp = CmFileTestDir::new("desktop_read_tick_cancel");
        fs::write(temp.join("sample.bin"), b"read-job-owner").unwrap();
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (resume_tx, resume_rx) = tokio::sync::oneshot::channel();
        let gate = CM_TEST_READ_TICK_PAUSE.get_or_init(|| StdMutex::new(None));
        {
            let mut slot = gate.lock().unwrap();
            assert!(slot.is_none());
            *slot = Some(CmTestReadTickPause {
                conn_id: id,
                job_id,
                entered: entered_tx,
                resume: resume_rx,
            });
        }

        let (task, mut peer, ui) = admitted_cm_file_raw_test(id).await;
        let generation = CLIENTS
            .read()
            .unwrap()
            .clients
            .get(&id)
            .map(|client| client.registry_generation)
            .unwrap();
        peer.send(&Data::AuthorizedFS {
            cm_auth_token: "test-token".to_owned(),
            fs: ipc::FS::ReadFile {
                path: temp.path.to_string_lossy().into_owned(),
                id: job_id,
                file_num: 0,
                include_hidden: false,
                conn_id: id,
                pieces: None, overwrite_detection: false,
                generation: 1,
            },
        })
        .await
        .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(3), entered_rx)
            .await
            .expect("real read job must reach its selected timer tick")
            .expect("selected timer tick must signal entry");
        assert_eq!(
            CLIENTS
                .read()
                .unwrap()
                .in_flight_file_operations
                .get(&id),
            Some(&generation)
        );

        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert_eq!(
            CLIENTS
                .read()
                .unwrap()
                .clients
                .get(&id)
                .map(|client| client.registry_generation),
            Some(generation)
        );
        assert!(lock_cm_egress_test(&ui.removed).is_empty());
        let mut successor = registry_test_client(id, "same-peer");
        assert!(matches!(
            CLIENTS.write().unwrap().admit(&mut successor, 1),
            Err(CmClientAdmissionError::FileOperationInFlight)
        ));

        resume_tx.send(()).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                let registry = CLIENTS.read().unwrap();
                if !registry.clients.contains_key(&id)
                    && !registry.in_flight_file_operations.contains_key(&id)
                {
                    break;
                }
                drop(registry);
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("cancelled read tick must finish before owner retirement");
        assert_eq!(*lock_cm_egress_test(&ui.removed), vec![(id, generation, true)]);
        drop(peer);

        let (successor_task, successor_peer, successor_ui) =
            admitted_cm_file_raw_test(id).await;
        successor_task.abort();
        assert!(successor_task.await.unwrap_err().is_cancelled());
        drop(successor_peer);
        assert_eq!(lock_cm_egress_test(&successor_ui.removed).len(), 1);
        assert!(!CLIENTS.read().unwrap().clients.contains_key(&id));
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn cm_file_raw_test_header(id: i32) -> Data {
        Data::AuthorizedFS {
            cm_auth_token: "test-token".to_owned(),
            fs: ipc::FS::WriteBlock {
                id: 7,
                file_num: 0,
                conn_id: id,
                data: bytes::Bytes::new(),
                compressed: false,
                generation: 1,
            },
        }
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[tokio::test(flavor = "current_thread")]
    async fn r_s11is_cm_file_raw_ceiling_rejects_oversize_after_accepting_exact_limit() {
        let valid_id = 2_000_200_001;
        let (valid_task, mut valid_peer, valid_ui) = admitted_cm_file_raw_test(valid_id).await;
        valid_peer
            .send(&cm_file_raw_test_header(valid_id))
            .await
            .unwrap();
        valid_peer
            .send_raw(bytes::Bytes::from(vec![0; ipc::CM_FILE_BLOCK_MAX_FRAME_BYTES]))
            .await
            .unwrap();
        let response = tokio::time::timeout(std::time::Duration::from_secs(2), next_after_login(&mut valid_peer))
            .await
            .expect("exact-limit block must reach the file handler")
            .expect("exact-limit response must be readable")
            .expect("exact-limit response must be present");
        assert!(matches!(
            response,
            Data::CmFileResponse(envelope)
                if matches!(
                    *envelope.response,
                    ipc::CmFileResponseKind::WriteFailed {
                        id: 7,
                        generation: 1,
                        file_num: 0,
                        ..
                    }
                )
        ));
        assert!(!valid_task.is_finished());
        valid_peer.send(&Data::Close).await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), valid_task)
            .await
            .expect("valid CM stream must retire on Close")
            .expect("valid CM runner must not panic");
        assert_eq!(lock_cm_egress_test(&valid_ui.removed).len(), 1);

        let oversized_id = 2_000_200_002;
        let (oversized_task, mut oversized_peer, oversized_ui) =
            admitted_cm_file_raw_test(oversized_id).await;
        oversized_peer
            .send(&cm_file_raw_test_header(oversized_id))
            .await
            .unwrap();
        oversized_peer
            .send_raw(bytes::Bytes::from(vec![0; ipc::CM_FILE_BLOCK_MAX_FRAME_BYTES + 1]))
            .await
            .expect("oversize raw frame must be submitted while the peer is open");
        tokio::time::timeout(std::time::Duration::from_secs(2), oversized_task)
            .await
            .expect("oversize CM file block must retire with peer still open")
            .expect("oversize CM runner must not panic");
        assert_eq!(lock_cm_egress_test(&oversized_ui.removed).len(), 1);
        assert!(!CLIENTS.read().unwrap().clients.contains_key(&oversized_id));
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[tokio::test(flavor = "current_thread")]
    async fn r_s11is_cm_file_raw_timeout_retires_authenticated_runner() {
        let id = 2_000_200_003;
        let (task, mut peer, ui) = admitted_cm_file_raw_test(id).await;
        peer.send(&cm_file_raw_test_header(id)).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert!(!task.is_finished());
        tokio::time::timeout(
            std::time::Duration::from_millis(ipc::CM_FILE_BLOCK_READ_TIMEOUT_MS + 1_500),
            task,
        )
        .await
        .expect("missing CM raw block must retire within the receiver deadline")
        .expect("missing CM raw block must not panic");
        assert_eq!(lock_cm_egress_test(&ui.removed).len(), 1);
        assert!(!CLIENTS.read().unwrap().clients.contains_key(&id));
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[tokio::test(flavor = "current_thread")]
    async fn r_s11iu_cm_voice_state_requires_current_voice_capable_desktop_owner() {
        for (offset, conn_type, message) in [
            (
                0,
                ipc::CmAuthConnType::FileTransfer,
                Data::VoiceCallEvent(ipc::CmVoiceCallEvent::Incoming { call_id: 1 }),
            ),
            (1, ipc::CmAuthConnType::Terminal, Data::VoiceCallEvent(ipc::CmVoiceCallEvent::Started { call_id: 1 })),
            (
                2,
                ipc::CmAuthConnType::PortForward,
                Data::VoiceCallEvent(ipc::CmVoiceCallEvent::Closed { call_id: 1, reason: String::new() }),
            ),
        ] {
            let id = 2_000_200_004 + offset;
            let (task, mut peer, ui) = admitted_cm_raw_test(id, conn_type).await;
            peer.send(&message).await.unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(2), task)
                .await
                .expect("non-voice CM message must retire with peer still open")
                .expect("non-voice CM runner must not panic");
            assert!(lock_cm_egress_test(&ui.voice_states).is_empty());
            assert_eq!(lock_cm_egress_test(&ui.removed).len(), 1);
            assert!(!CLIENTS.read().unwrap().clients.contains_key(&id));
        }

        for (offset, conn_type) in [
            ipc::CmAuthConnType::Remote,
            ipc::CmAuthConnType::ViewCamera,
        ]
        .iter()
        .copied()
        .enumerate()
        {
            let id = 2_000_200_007 + offset as i32;
            let (task, mut peer, ui) = admitted_cm_raw_test(id, conn_type).await;
            peer.send(&Data::VoiceCallEvent(ipc::CmVoiceCallEvent::Incoming { call_id: 1 })).await.unwrap();
            peer.send(&Data::VoiceCallEvent(ipc::CmVoiceCallEvent::Started { call_id: 1 })).await.unwrap();
            peer.send(&Data::VoiceCallEvent(ipc::CmVoiceCallEvent::Closed { call_id: 1, reason: String::new() }))
                .await
                .unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(2), async {
                while lock_cm_egress_test(&ui.voice_states).len() != 3 {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("voice-capable CM owner must deliver all three state updates");
            let states = lock_cm_egress_test(&ui.voice_states);
            assert_eq!(
                states
                    .iter()
                    .map(|(_, _, incoming, active)| (*incoming, *active))
                    .collect::<Vec<_>>(),
                vec![(true, false), (false, true), (false, false)]
            );
            drop(states);
            peer.send(&Data::Close).await.unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(2), task)
                .await
                .expect("voice-capable CM stream must retire on Close")
                .expect("voice-capable CM runner must not panic");
            assert_eq!(lock_cm_egress_test(&ui.removed).len(), 1);
        }
    }

    #[cfg(target_os = "windows")]
    #[derive(Clone, Default)]
    struct CmRouteTestUi {
        added: Arc<StdMutex<Vec<(i32, i64)>>>,
        removed: Arc<StdMutex<Vec<(i32, i64, bool, bool)>>>,
        file_logs: Arc<StdMutex<Vec<(i32, i64, String, String)>>>,
    }

    #[cfg(target_os = "windows")]
    impl InvokeUiCM for CmRouteTestUi {
        fn admit_connection(&self, _client: &Client) -> Result<(), String> {
            Ok(())
        }

        fn publish_connection(&self, client: &Client) {
            lock_cm_egress_test(&self.added).push((client.id, client.registry_generation));
        }

        fn remove_connection(&self, id: i32, registry_generation: i64, close: bool) {
            let route_was_live = clipboard::register_cliprdr_controlled(id).is_err();
            lock_cm_egress_test(&self.removed).push((
                id,
                registry_generation,
                close,
                route_was_live,
            ));
        }

        fn new_message(&self, _id: i32, _registry_generation: i64, _text: String) {}

        fn change_theme(&self, _dark: String) {}

        fn change_language(&self) {}

        fn update_voice_call_state(&self, _client: &Client) {}

        fn file_transfer_log(
            &self,
            id: i32,
            registry_generation: i64,
            action: &str,
            log: &str,
        ) {
            lock_cm_egress_test(&self.file_logs).push((
                id,
                registry_generation,
                action.to_owned(),
                log.to_owned(),
            ));
        }
    }

    #[cfg(target_os = "windows")]
    type CmRouteTestStream = ipc::ConnectionTmpl<tokio::io::DuplexStream>;

    #[cfg(target_os = "windows")]
    fn cm_route_test_runner(
        ui: CmRouteTestUi,
    ) -> (
        IpcTaskRunner<CmRouteTestUi, tokio::io::DuplexStream>,
        CmRouteTestStream,
    ) {
        let (runner_io, peer_io) = tokio::io::duplex(64 * 1024);
        let mut runner_stream = ipc::ConnectionTmpl::new(runner_io);
        runner_stream.set_max_packet_length(ipc::CM_IPC_MAX_FRAME_BYTES);
        let mut peer_stream = ipc::ConnectionTmpl::new(peer_io);
        peer_stream.set_max_packet_length(ipc::CM_IPC_MAX_FRAME_BYTES);
        let (tx, rx) = cm_egress_channel();
        (
            IpcTaskRunner {
                stream: runner_stream,
                cm: ConnectionManager::new(ui, 0),
                tx,
                rx,
                close: true,
                conn_id: 0,
                client_owner: None,
                file_authority: CmFileAuthority::absent(),
                cm_auth_token: String::new(),
                file_transfer_enabled: false,
                file_transfer_enabled_peer: false,
            },
            peer_stream,
        )
    }

    #[cfg(target_os = "windows")]
    async fn run_cm_route_test_runner(
        mut runner: IpcTaskRunner<CmRouteTestUi, tokio::io::DuplexStream>,
        validation_calls: Arc<std::sync::atomic::AtomicUsize>,
        clipboard_context_enabled: bool,
    ) {
        runner
            .run_with_authority_validator(
                move |_id, _conn_type, _cm_auth_token| {
                    validation_calls.fetch_add(1, Ordering::AcqRel);
                    let authority: ResultType<ipc::CmConnectionAuthority> =
                        Ok(ipc::CmConnectionAuthority {
                            valid: true,
                            file: true,
                            clipboard: true,
                        });
                    std::future::ready(authority)
                },
                move || clipboard_context_enabled,
            )
            .await;
    }

    #[cfg(target_os = "windows")]
    async fn join_cm_route_test_runner(task: tokio::task::JoinHandle<()>) {
        tokio::time::timeout(std::time::Duration::from_secs(3), task)
            .await
            .expect("CM stream runner must terminate within its focused bound")
            .expect("CM stream runner must not panic");
    }

    #[cfg(target_os = "windows")]
    fn assert_controlled_route_vacant(id: i32) {
        let (receiver, lease) = clipboard::register_cliprdr_controlled(id)
            .expect("controlled route must be vacant");
        drop(receiver);
        drop(lease);
    }

    #[cfg(target_os = "windows")]
    #[tokio::test(flavor = "current_thread")]
    async fn r_s11it_first_login_activates_once_and_cleanup_precedes_route_release() {
        let id = 2_000_100_001;
        assert!(CLIENTS.write().unwrap().clients.remove(&id).is_none());
        assert_controlled_route_vacant(id);
        let ui = CmRouteTestUi::default();
        let (runner, mut peer) = cm_route_test_runner(ui.clone());
        let validation_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let first_login = cm_test_login(id);
        peer.send(&first_login).await.unwrap();
        let task = tokio::spawn(run_cm_route_test_runner(
            runner,
            Arc::clone(&validation_calls),
            true,
        ));

        let readiness = tokio::time::timeout(std::time::Duration::from_secs(3), next_after_login(&mut peer))
            .await
            .expect("CM readiness must be bounded")
            .expect("CM readiness frame must be readable")
            .expect("CM readiness frame must be valid");
        assert!(matches!(
            readiness,
            Data::ClipboardFile(clipboard::ClipboardFile::MonitorReady)
        ));
        peer.send(&cm_test_login(id)).await.unwrap();
        join_cm_route_test_runner(task).await;

        assert_eq!(validation_calls.load(Ordering::Acquire), 1);
        let added = lock_cm_egress_test(&ui.added);
        assert_eq!(added.len(), 1);
        assert_eq!(added[0].0, id);
        let admitted_generation = added[0].1;
        drop(added);
        assert_eq!(
            *lock_cm_egress_test(&ui.removed),
            vec![(id, admitted_generation, true, true)]
        );
        assert!(!CLIENTS.read().unwrap().clients.contains_key(&id));
        assert_controlled_route_vacant(id);
    }

    #[cfg(target_os = "windows")]
    #[tokio::test(flavor = "current_thread")]
    async fn only_a_remote_session_has_a_file_clipboard_route() {
        for (offset, conn_type) in [
            ipc::CmAuthConnType::FileTransfer,
            ipc::CmAuthConnType::ViewCamera,
            ipc::CmAuthConnType::Terminal,
            ipc::CmAuthConnType::PortForward,
        ]
        .into_iter()
        .enumerate()
        {
            let id = 2_000_100_010 + offset as i32;
            let ui = CmRouteTestUi::default();
            let (runner, mut peer) = cm_route_test_runner(ui.clone());
            peer.send(&cm_test_login_with_conn_type(id, conn_type))
                .await
                .unwrap();
            let task = tokio::spawn(run_cm_route_test_runner(runner, Default::default(), true));
            tokio::time::timeout(std::time::Duration::from_secs(3), async {
                while lock_cm_egress_test(&ui.added).is_empty() {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("the session must be admitted without a route");

            assert_controlled_route_vacant(id);
            peer.send(&Data::Close).await.unwrap();
            // The session was told nothing about the clipboard, and it lasted until this end.
            assert!(!matches!(next_after_login(&mut peer).await, Ok(Some(_))));
            join_cm_route_test_runner(task).await;
            assert_eq!(lock_cm_egress_test(&ui.removed).len(), 1);
        }
    }

    #[cfg(target_os = "windows")]
    #[tokio::test(flavor = "current_thread")]
    async fn r_s11it_prelogin_effect_is_terminal_and_inert() {
        let id = 2_000_100_002;
        assert!(CLIENTS.write().unwrap().clients.remove(&id).is_none());
        assert_controlled_route_vacant(id);
        let ui = CmRouteTestUi::default();
        let (runner, mut peer) = cm_route_test_runner(ui.clone());
        let validation_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        peer.send(&Data::FileTransferLog((
            "prelogin".to_owned(),
            "must-not-publish".to_owned(),
        )))
        .await
        .unwrap();
        drop(peer);
        let task = tokio::spawn(run_cm_route_test_runner(
            runner,
            Arc::clone(&validation_calls),
            false,
        ));
        join_cm_route_test_runner(task).await;

        assert_eq!(validation_calls.load(Ordering::Acquire), 0);
        assert!(lock_cm_egress_test(&ui.added).is_empty());
        assert!(lock_cm_egress_test(&ui.removed).is_empty());
        assert!(lock_cm_egress_test(&ui.file_logs).is_empty());
        assert!(!CLIENTS.read().unwrap().clients.contains_key(&id));
        assert_controlled_route_vacant(id);
    }

    #[cfg(target_os = "windows")]
    #[tokio::test(flavor = "current_thread")]
    async fn r_s11it_malformed_frame_is_terminal_without_activation() {
        let id = 2_000_100_003;
        assert!(CLIENTS.write().unwrap().clients.remove(&id).is_none());
        assert_controlled_route_vacant(id);
        let ui = CmRouteTestUi::default();
        let (runner, mut peer) = cm_route_test_runner(ui.clone());
        let validation_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        peer.send_raw(bytes::Bytes::from_static(b"{not-json"))
            .await
            .unwrap();
        drop(peer);
        let task = tokio::spawn(run_cm_route_test_runner(
            runner,
            Arc::clone(&validation_calls),
            false,
        ));
        join_cm_route_test_runner(task).await;

        assert_eq!(validation_calls.load(Ordering::Acquire), 0);
        assert!(lock_cm_egress_test(&ui.added).is_empty());
        assert!(lock_cm_egress_test(&ui.removed).is_empty());
        assert!(!CLIENTS.read().unwrap().clients.contains_key(&id));
        assert_controlled_route_vacant(id);
    }

    #[cfg(target_os = "windows")]
    #[tokio::test(flavor = "current_thread")]
    async fn r_s11it_route_collision_cannot_mutate_client_registry() {
        let id = 2_000_100_004;
        assert!(CLIENTS.write().unwrap().clients.remove(&id).is_none());
        assert_controlled_route_vacant(id);

        let incumbent_ui = CmRouteTestUi::default();
        let (incumbent_runner, mut incumbent_peer) =
            cm_route_test_runner(incumbent_ui.clone());
        let incumbent_validation_calls =
            Arc::new(std::sync::atomic::AtomicUsize::new(0));
        incumbent_peer.send(&cm_test_login(id)).await.unwrap();
        let incumbent_task = tokio::spawn(run_cm_route_test_runner(
            incumbent_runner,
            Arc::clone(&incumbent_validation_calls),
            false,
        ));
        let incumbent_generation = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            async {
                loop {
                    if let Some((_, generation)) =
                        lock_cm_egress_test(&incumbent_ui.added).first().copied()
                    {
                        break generation;
                    }
                    tokio::task::yield_now().await;
                }
            },
        )
        .await
        .expect("incumbent CM route must activate within its focused bound");

        let refused_ui = CmRouteTestUi::default();
        let (refused_runner, mut refused_peer) = cm_route_test_runner(refused_ui.clone());
        let refused_validation_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        refused_peer.send(&cm_test_login(id)).await.unwrap();
        drop(refused_peer);
        let refused_task = tokio::spawn(run_cm_route_test_runner(
            refused_runner,
            Arc::clone(&refused_validation_calls),
            false,
        ));
        join_cm_route_test_runner(refused_task).await;

        assert_eq!(incumbent_validation_calls.load(Ordering::Acquire), 1);
        assert_eq!(refused_validation_calls.load(Ordering::Acquire), 1);
        assert!(lock_cm_egress_test(&refused_ui.added).is_empty());
        assert!(lock_cm_egress_test(&refused_ui.removed).is_empty());
        assert!(lock_cm_egress_test(&incumbent_ui.removed).is_empty());
        assert_eq!(
            CLIENTS
                .read()
                .unwrap()
                .clients
                .get(&id)
                .map(|client| client.registry_generation),
            Some(incumbent_generation)
        );
        assert!(clipboard::register_cliprdr_controlled(id).is_err());

        incumbent_peer.send(&Data::Close).await.unwrap();
        join_cm_route_test_runner(incumbent_task).await;
        assert_eq!(
            *lock_cm_egress_test(&incumbent_ui.removed),
            vec![(id, incumbent_generation, true, true)]
        );
        assert!(!CLIENTS.read().unwrap().clients.contains_key(&id));
        assert_controlled_route_vacant(id);
    }

    #[cfg(target_os = "windows")]
    #[tokio::test(flavor = "current_thread")]
    async fn r_s11it_readiness_failure_releases_route_without_client_commit() {
        let id = 2_000_100_005;
        assert!(CLIENTS.write().unwrap().clients.remove(&id).is_none());
        assert_controlled_route_vacant(id);
        let ui = CmRouteTestUi::default();
        let (runner, mut peer) = cm_route_test_runner(ui.clone());
        let validation_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        peer.send(&cm_test_login(id)).await.unwrap();
        drop(peer);
        let task = tokio::spawn(run_cm_route_test_runner(
            runner,
            Arc::clone(&validation_calls),
            true,
        ));
        join_cm_route_test_runner(task).await;

        assert_eq!(validation_calls.load(Ordering::Acquire), 1);
        assert!(lock_cm_egress_test(&ui.added).is_empty());
        assert!(lock_cm_egress_test(&ui.removed).is_empty());
        assert!(!CLIENTS.read().unwrap().clients.contains_key(&id));
        assert_controlled_route_vacant(id);
    }

    async fn wait_for_cm_test_admission(
        future: &mut std::pin::Pin<Box<impl std::future::Future<Output = ()>>>,
        added: &AtomicBool,
    ) {
        tokio::time::timeout(std::time::Duration::from_secs(1), async {
            tokio::select! {
                _ = future => panic!("Android CM future ended before terminal ownership"),
                _ = async {
                    while !added.load(Ordering::Acquire) {
                        tokio::task::yield_now().await;
                    }
                } => {}
            }
        })
        .await
        .expect("Android CM future must admit its exact registry owner");
    }

    #[cfg(not(target_os = "ios"))]
    #[tokio::test(flavor = "current_thread")]
    async fn r_s11iu_cm_voice_state_requires_current_voice_capable_android_owner() {
        for (offset, conn_type, message) in [
            (
                0,
                ipc::CmAuthConnType::FileTransfer,
                Data::VoiceCallEvent(ipc::CmVoiceCallEvent::Incoming { call_id: 1 }),
            ),
            (1, ipc::CmAuthConnType::Terminal, Data::VoiceCallEvent(ipc::CmVoiceCallEvent::Started { call_id: 1 })),
            (
                2,
                ipc::CmAuthConnType::PortForward,
                Data::VoiceCallEvent(ipc::CmVoiceCallEvent::Closed { call_id: 1, reason: String::new() }),
            ),
        ] {
            let id = 2_000_000_010 + offset;
            assert!(CLIENTS.write().unwrap().clients.remove(&id).is_none());
            let ui = CmTaskOwnerTestUi::default();
            let manager = ConnectionManager::new(ui.clone(), 60 + offset as u64);
            let (command_tx, command_rx) = mpsc::channel(2);
            let (_terminal_tx, terminal_rx) = tokio::sync::oneshot::channel();
            let (egress_tx, _egress_rx) = cm_egress_channel();
            command_tx
                .send(cm_test_login_with_conn_type(id, conn_type))
                .await
                .unwrap();
            let mut future = Box::pin(start_listen(manager, command_rx, terminal_rx, egress_tx));
            wait_for_cm_test_admission(&mut future, &ui.added).await;
            command_tx.send(message).await.unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(1), future)
                .await
                .expect("non-voice Android CM message must retire with sender still open");
            assert!(lock_cm_egress_test(&ui.voice_states).is_empty());
            assert_eq!(lock_cm_egress_test(&ui.removed).len(), 1);
            assert!(!CLIENTS.read().unwrap().clients.contains_key(&id));
        }

        for (offset, conn_type) in [
            ipc::CmAuthConnType::Remote,
            ipc::CmAuthConnType::ViewCamera,
        ]
        .iter()
        .copied()
        .enumerate()
        {
            let id = 2_000_000_013 + offset as i32;
            assert!(CLIENTS.write().unwrap().clients.remove(&id).is_none());
            let ui = CmTaskOwnerTestUi::default();
            let manager = ConnectionManager::new(ui.clone(), 63 + offset as u64);
            let (command_tx, command_rx) = mpsc::channel(4);
            let (_terminal_tx, terminal_rx) = tokio::sync::oneshot::channel();
            let (egress_tx, _egress_rx) = cm_egress_channel();
            command_tx
                .send(cm_test_login_with_conn_type(id, conn_type))
                .await
                .unwrap();
            let mut future = Box::pin(start_listen(manager, command_rx, terminal_rx, egress_tx));
            wait_for_cm_test_admission(&mut future, &ui.added).await;
            command_tx.send(Data::VoiceCallEvent(ipc::CmVoiceCallEvent::Incoming { call_id: 1 })).await.unwrap();
            command_tx.send(Data::VoiceCallEvent(ipc::CmVoiceCallEvent::Started { call_id: 1 })).await.unwrap();
            command_tx
                .send(Data::VoiceCallEvent(ipc::CmVoiceCallEvent::Closed { call_id: 1, reason: String::new() }))
                .await
                .unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(1), async {
                tokio::select! {
                    _ = &mut future => panic!("voice-capable Android CM owner ended early"),
                    _ = async {
                        while lock_cm_egress_test(&ui.voice_states).len() != 3 {
                            tokio::task::yield_now().await;
                        }
                    } => {}
                }
            })
            .await
            .expect("voice-capable Android CM owner must deliver all three state updates");
            let states = lock_cm_egress_test(&ui.voice_states);
            assert_eq!(
                states
                    .iter()
                    .map(|(_, _, incoming, active)| (*incoming, *active))
                    .collect::<Vec<_>>(),
                vec![(true, false), (false, true), (false, false)]
            );
            drop(states);
            command_tx.send(Data::Close).await.unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(1), future)
                .await
                .expect("voice-capable Android CM listener must retire on Close");
            assert_eq!(lock_cm_egress_test(&ui.removed).len(), 1);
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn r_s11iu_android_cm_future_terminally_retires_its_registry_owner() {
        let id = 2_000_000_001;
        CLIENTS.write().unwrap().clients.remove(&id);
        let ui = CmTaskOwnerTestUi::default();
        let manager = ConnectionManager::new(ui.clone(), 41);
        let (command_tx, command_rx) = mpsc::channel(2);
        let (terminal_tx, terminal_rx) = tokio::sync::oneshot::channel();
        let (egress_tx, _egress_rx) = cm_egress_channel();
        command_tx.send(cm_test_login(id)).await.unwrap();
        let mut future = Box::pin(start_listen(manager, command_rx, terminal_rx, egress_tx));

        wait_for_cm_test_admission(&mut future, &ui.added).await;
        assert!(CLIENTS.read().unwrap().clients.contains_key(&id));
        terminal_tx.send(CmConnectionTerminal::Close).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(1), future)
            .await
            .expect("terminal Android CM cleanup must complete");

        assert!(!CLIENTS.read().unwrap().clients.contains_key(&id));
        assert_eq!(lock_cm_egress_test(&ui.removed).len(), 1);
        assert_eq!(lock_cm_egress_test(&ui.removed)[0].0, id);
        assert!(lock_cm_egress_test(&ui.removed)[0].2);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn r_s11iu_android_terminal_preempts_queued_file_work() {
        let id = 2_000_000_015;
        assert!(CLIENTS.write().unwrap().clients.remove(&id).is_none());
        let temp = CmFileTestDir::new("terminal_preempts_file_work");
        let first_queued_directory = temp.join("first-must-not-exist");
        let second_queued_directory = temp.join("second-must-not-exist");
        let ui = CmTaskOwnerTestUi::default();
        let manager = ConnectionManager::new(ui.clone(), 65);
        let (command_tx, command_rx) = mpsc::channel(2);
        let (terminal_tx, terminal_rx) = tokio::sync::oneshot::channel();
        let (egress_tx, mut egress_rx) = cm_egress_channel();
        command_tx
            .send(cm_test_login_with_file_authority(id, true))
            .await
            .unwrap();
        let mut future = Box::pin(start_listen(manager, command_rx, terminal_rx, egress_tx));
        wait_for_cm_test_admission(&mut future, &ui.added).await;
        let generation = CLIENTS
            .read()
            .unwrap()
            .clients
            .get(&id)
            .map(|client| client.registry_generation)
            .unwrap();

        // Fill the ordinary queue and keep its sender open: only the separate terminal
        // lane can prevent these already queued, authorized commands from reaching disk.
        for (request_id, path) in [
            first_queued_directory.as_path(),
            second_queued_directory.as_path(),
        ]
        .into_iter()
        .enumerate()
        {
            command_tx
                .send(Data::FS(ipc::FS::CreateDir {
                    path: path.to_string_lossy().into_owned(),
                    id: 1,
                    request_id: request_id as u64,
                }))
                .await
                .unwrap();
        }
        terminal_tx.send(CmConnectionTerminal::Close).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(1), future)
            .await
            .expect("terminal intent must retire the Android CM consumer before queued work");

        assert!(!first_queued_directory.exists());
        assert!(!second_queued_directory.exists());
        assert!(!CLIENTS.read().unwrap().clients.contains_key(&id));
        assert_eq!(
            *lock_cm_egress_test(&ui.removed),
            vec![(id, generation, true)]
        );
        assert!(tokio::time::timeout(std::time::Duration::from_secs(1), egress_rx.recv())
            .await
            .expect("retired CM egress must close")
            .is_none());

        // Terminal intent may arrive while one filesystem command is already
        // selected. That command must keep its owner through the disk effect;
        // the next queued command must never start after terminal publication.
        let overlap_id = 2_000_000_016;
        assert!(CLIENTS.write().unwrap().clients.remove(&overlap_id).is_none());
        let selected_directory = temp.join("selected-before-terminal");
        let skipped_directory = temp.join("queued-after-terminal");
        let (selected_tx, selected_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std_mpsc::sync_channel(1);
        let gate = CM_TEST_CREATE_DIR_PAUSE.get_or_init(|| StdMutex::new(None));
        {
            let mut slot = gate.lock().unwrap();
            assert!(slot.is_none());
            *slot = Some(CmTestCreateDirPause {
                path: selected_directory.to_string_lossy().into_owned(),
                entered: selected_tx,
                resume: release_rx,
            });
        }
        let overlap_ui = CmTaskOwnerTestUi::default();
        let overlap_manager = ConnectionManager::new(overlap_ui.clone(), 66);
        let (overlap_tx, overlap_rx) = mpsc::channel(2);
        let (overlap_terminal_tx, overlap_terminal_rx) = tokio::sync::oneshot::channel();
        let (overlap_egress_tx, mut overlap_egress_rx) = cm_egress_channel();
        overlap_tx
            .send(cm_test_login_with_file_authority(overlap_id, true))
            .await
            .unwrap();
        let overlap = tokio::spawn(start_listen(
            overlap_manager,
            overlap_rx,
            overlap_terminal_rx,
            overlap_egress_tx,
        ));
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while !overlap_ui.added.load(Ordering::Acquire) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("overlap owner must be admitted");
        let overlap_generation = CLIENTS
            .read()
            .unwrap()
            .clients
            .get(&overlap_id)
            .map(|client| client.registry_generation)
            .unwrap();
        overlap_tx
            .send(Data::FS(ipc::FS::CreateDir {
                path: selected_directory.to_string_lossy().into_owned(),
                id: 1,
                request_id: 4,
            }))
            .await
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), selected_rx)
            .await
            .expect("selected operation must reach its pre-effect gate")
            .expect("selected operation must report its gate");
        overlap_tx
            .send(Data::FS(ipc::FS::CreateDir {
                path: skipped_directory.to_string_lossy().into_owned(),
                id: 1,
                request_id: 5,
            }))
            .await
            .unwrap();
        overlap_terminal_tx.send(CmConnectionTerminal::Close).unwrap();
        assert!(!selected_directory.exists());
        assert!(!skipped_directory.exists());
        assert!(lock_cm_egress_test(&overlap_ui.removed).is_empty());
        assert_eq!(
            CLIENTS
                .read()
                .unwrap()
                .in_flight_file_operations
                .get(&overlap_id),
            Some(&overlap_generation)
        );
        let mut premature_successor = registry_test_client(overlap_id, "same-peer");
        assert!(matches!(
            CLIENTS.write().unwrap().admit(&mut premature_successor, 67),
            Err(CmClientAdmissionError::FileOperationInFlight)
        ));

        release_tx.send(()).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), overlap)
            .await
            .expect("selected operation and terminal cleanup must finish")
            .expect("terminal overlap listener must not panic");
        assert!(selected_directory.is_dir());
        assert!(!skipped_directory.exists());
        assert_eq!(
            *lock_cm_egress_test(&overlap_ui.removed),
            vec![(overlap_id, overlap_generation, true)]
        );
        assert!(!CLIENTS.read().unwrap().in_flight_file_operations.contains_key(&overlap_id));
        assert!(matches!(
            next_cm_file_test_response(&mut overlap_egress_rx).await,
            ipc::CmFileResponseKind::Operation {
                request_id: 4,
                result: Ok(()),
                ..
            }
        ));
        assert!(tokio::time::timeout(
            std::time::Duration::from_secs(1),
            overlap_egress_rx.recv()
        )
        .await
        .expect("terminal overlap egress must close")
        .is_none());

        // Once selected, the real blocking filesystem operation is allowed to finish,
        // but cancellation may not retire its registry owner or admit a same-ID
        // successor before its effect and transfer-job cleanup are complete.
        let in_flight_directory = temp.join("selected-operation-must-finish-first");
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (resume_tx, resume_rx) = std_mpsc::sync_channel(1);
        let gate = CM_TEST_CREATE_DIR_PAUSE.get_or_init(|| StdMutex::new(None));
        {
            let mut slot = gate.lock().unwrap();
            assert!(slot.is_none());
            *slot = Some(CmTestCreateDirPause {
                path: in_flight_directory.to_string_lossy().into_owned(),
                entered: entered_tx,
                resume: resume_rx,
            });
        }
        let predecessor_ui = CmTaskOwnerTestUi::default();
        let predecessor_manager = ConnectionManager::new(predecessor_ui.clone(), 66);
        let (predecessor_tx, predecessor_rx) = mpsc::channel(2);
        let (_predecessor_terminal_tx, predecessor_terminal_rx) = tokio::sync::oneshot::channel();
        let (predecessor_egress_tx, predecessor_egress_rx) = cm_egress_channel();
        predecessor_tx
            .send(cm_test_login_with_file_authority(id, true))
            .await
            .unwrap();
        let predecessor = tokio::spawn(start_listen(
            predecessor_manager,
            predecessor_rx,
            predecessor_terminal_rx,
            predecessor_egress_tx,
        ));
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while !predecessor_ui.added.load(Ordering::Acquire) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("predecessor CM login must be admitted");
        let predecessor_generation = CLIENTS
            .read()
            .unwrap()
            .clients
            .get(&id)
            .map(|client| client.registry_generation)
            .unwrap();
        predecessor_tx
            .send(Data::FS(ipc::FS::CreateDir {
                path: in_flight_directory.to_string_lossy().into_owned(),
                id: 1,
                request_id: 3,
            }))
            .await
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), entered_rx)
            .await
            .expect("production CreateDir worker must reach its pre-effect gate")
            .expect("production CreateDir worker must report its gate");

        predecessor.abort();
        assert!(predecessor.await.unwrap_err().is_cancelled());
        drop(predecessor_egress_rx);
        assert!(!in_flight_directory.exists());
        assert_eq!(
            CLIENTS
                .read()
                .unwrap()
                .clients
                .get(&id)
                .map(|client| client.registry_generation),
            Some(predecessor_generation)
        );
        assert!(lock_cm_egress_test(&predecessor_ui.removed).is_empty());
        let mut direct_successor = registry_test_client(id, "same-peer");
        assert!(matches!(
            CLIENTS.write().unwrap().admit(&mut direct_successor, 67),
            Err(CmClientAdmissionError::FileOperationInFlight)
        ));

        let successor_ui = CmTaskOwnerTestUi::default();
        let successor_manager = ConnectionManager::new(successor_ui.clone(), 67);
        let (successor_tx, successor_rx) = mpsc::channel(2);
        let (successor_terminal_tx, successor_terminal_rx) = tokio::sync::oneshot::channel();
        let (successor_egress_tx, _successor_egress_rx) = cm_egress_channel();
        successor_tx
            .send(cm_test_login_with_file_authority(id, true))
            .await
            .unwrap();
        let successor = tokio::spawn(start_listen(
            successor_manager,
            successor_rx,
            successor_terminal_rx,
            successor_egress_tx,
        ));
        tokio::task::yield_now().await;
        assert!(!successor_ui.added.load(Ordering::Acquire));
        resume_tx.send(()).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while lock_cm_egress_test(&predecessor_ui.removed).is_empty() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("cancelled predecessor must drain and retire after the file effect");
        assert!(in_flight_directory.is_dir());
        assert_eq!(
            *lock_cm_egress_test(&predecessor_ui.removed),
            vec![(id, predecessor_generation, true)]
        );
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while !successor_ui.added.load(Ordering::Acquire) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("successor must admit after predecessor drain");
        successor_terminal_tx.send(CmConnectionTerminal::Close).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), successor)
            .await
            .expect("successor must retire")
            .expect("successor listener must not panic");
        assert!(!CLIENTS.read().unwrap().clients.contains_key(&id));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn r_s11iu_android_cm_future_cancellation_retires_its_registry_owner() {
        let id = 2_000_000_002;
        CLIENTS.write().unwrap().clients.remove(&id);
        let ui = CmTaskOwnerTestUi::default();
        let manager = ConnectionManager::new(ui.clone(), 42);
        let (command_tx, command_rx) = mpsc::channel(2);
        let (_terminal_tx, terminal_rx) = tokio::sync::oneshot::channel();
        let (egress_tx, _egress_rx) = cm_egress_channel();
        command_tx.send(cm_test_login(id)).await.unwrap();
        let mut future = Box::pin(start_listen(manager, command_rx, terminal_rx, egress_tx));

        wait_for_cm_test_admission(&mut future, &ui.added).await;
        assert!(CLIENTS.read().unwrap().clients.contains_key(&id));
        drop(future);

        assert!(!CLIENTS.read().unwrap().clients.contains_key(&id));
        assert_eq!(lock_cm_egress_test(&ui.removed).len(), 1);
        assert_eq!(lock_cm_egress_test(&ui.removed)[0].0, id);
        assert!(lock_cm_egress_test(&ui.removed)[0].2);
    }

    #[cfg(not(target_os = "ios"))]
    #[tokio::test(flavor = "current_thread")]
    async fn r_s11iu_refused_android_callback_preserves_the_existing_cm_owner() {
        let id = 2_000_000_020;
        let (predecessor_tx, mut predecessor_rx) = cm_egress_channel();
        let predecessor_owner = {
            let mut registry = CLIENTS.write().unwrap();
            assert!(!registry.clients.contains_key(&id));
            let mut predecessor = registry_test_client(id, "same-peer");
            predecessor.tx = predecessor_tx;
            registry.admit(&mut predecessor, 70).unwrap().0
        };
        let ui = CmTaskOwnerTestUi::default();
        ui.reject_admission.store(true, Ordering::Release);
        let (command_tx, command_rx) = mpsc::channel(2);
        let (_terminal_tx, terminal_rx) = tokio::sync::oneshot::channel();
        let (egress_tx, _egress_rx) = cm_egress_channel();
        command_tx.send(cm_test_login(id)).await.unwrap();
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            start_listen(
                ConnectionManager::new(ui.clone(), 71),
                command_rx,
                terminal_rx,
                egress_tx,
            ),
        )
        .await
        .expect("refused callback must terminate the CM listener");
        {
            let registry = CLIENTS.read().unwrap();
            assert!(registry.record_is_current(predecessor_owner));
            assert!(!registry.pending_admissions.contains_key(&id));
        }
        assert!(!ui.added.load(Ordering::Acquire));
        assert!(lock_cm_egress_test(&ui.removed).is_empty());
        assert!(tokio::time::timeout(std::time::Duration::from_millis(20), predecessor_rx.recv())
            .await
            .is_err());

        ui.reject_admission.store(false, Ordering::Release);
        let (successor_tx, successor_rx) = mpsc::channel(2);
        let (successor_terminal_tx, successor_terminal_rx) = tokio::sync::oneshot::channel();
        let (successor_egress_tx, _successor_egress_rx) = cm_egress_channel();
        successor_tx.send(cm_test_login(id)).await.unwrap();
        let successor = tokio::spawn(start_listen(
            ConnectionManager::new(ui.clone(), 71),
            successor_rx,
            successor_terminal_rx,
            successor_egress_tx,
        ));
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while !ui.added.load(Ordering::Acquire) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("accepted successor must publish after registry commit");
        assert!(!CLIENTS.read().unwrap().record_is_current(predecessor_owner));
        assert!(matches!(
            tokio::time::timeout(std::time::Duration::from_secs(1), predecessor_rx.recv())
                .await
                .expect("superseded predecessor must receive Close"),
            Some(CmEgressItem::Data(Data::Close))
        ));
        successor_terminal_tx.send(CmConnectionTerminal::Close).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), successor)
            .await
            .expect("accepted successor must retire")
            .expect("accepted successor listener must not panic");
        assert!(!CLIENTS.read().unwrap().clients.contains_key(&id));
    }

    #[cfg(not(target_os = "ios"))]
    #[test]
    fn r_s11iu_service_stop_waits_for_callback_admission_publication() {
        let id = 2_000_000_021;
        assert!(!CLIENTS.read().unwrap().clients.contains_key(&id));
        let ui = CmTaskOwnerTestUi::default();
        let (entered_tx, entered_rx) = std::sync::mpsc::sync_channel(1);
        let (resume_tx, resume_rx) = std::sync::mpsc::sync_channel(1);
        *lock_cm_egress_test(&ui.admission_pause) = Some(CmAdmissionPause {
            entered: entered_tx,
            resume: resume_rx,
        });
        let (egress_tx, _egress_rx) = cm_egress_channel();
        let manager = ConnectionManager::new(ui.clone(), 72);
        let admission = std::thread::spawn(move || {
            manager.add_connection(
                id,
                false,
                false,
                false,
                false,
                String::new(),
                ipc::CmAuthConnType::Remote,
                "peer".to_owned(),
                "owner".to_owned(),
                true,
                Some(hbb_common::connection_time::BootTime::now().unwrap()),
                true,
                true,
                true,
                true,
                false,
                "test-token".to_owned(),
                egress_tx,
            )
        });
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("Service callback must enter before stop");
        let (stop_started_tx, stop_started_rx) = std::sync::mpsc::sync_channel(1);
        let (stop_done_tx, stop_done_rx) = std::sync::mpsc::sync_channel(1);
        let stopped_ui = ui.clone();
        let stop = std::thread::spawn(move || {
            stop_started_tx.send(()).unwrap();
            with_cm_admission_barrier(|| {
                assert!(stopped_ui.added.load(Ordering::Acquire));
                assert!(CLIENTS.read().unwrap().clients.contains_key(&id));
                stop_done_tx.send(()).unwrap();
            });
        });
        stop_started_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("stop must attempt the admission barrier");
        assert!(stop_done_rx
            .recv_timeout(std::time::Duration::from_millis(50))
            .is_err());
        resume_tx.send(()).expect("release admitted Service callback");
        let owner = admission
            .join()
            .expect("admission thread must not panic")
            .expect("accepted Service callback must commit");
        stop_done_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("stop barrier must complete after publication");
        stop.join().expect("stop thread must not panic");
        assert!(CLIENTS.write().unwrap().retire(owner, true));
    }

    #[cfg(not(target_os = "ios"))]
    #[tokio::test(flavor = "current_thread")]
    async fn r_s11iu_superseded_android_cm_owner_cannot_dispatch_filesystem_work() {
        let id = 2_000_000_003;
        CLIENTS.write().unwrap().clients.remove(&id);
        let temp = CmFileTestDir::new("stale_android_owner");
        let stale_directory = temp.join("must-not-exist");

        let predecessor_ui = CmTaskOwnerTestUi::default();
        let predecessor_manager = ConnectionManager::new(predecessor_ui.clone(), 51);
        let (predecessor_tx, predecessor_rx) = mpsc::channel(2);
        let (_predecessor_terminal_tx, predecessor_terminal_rx) =
            tokio::sync::oneshot::channel();
        let (predecessor_egress_tx, mut predecessor_egress_rx) = cm_egress_channel();
        predecessor_tx
            .send(cm_test_login_with_file_authority(id, true))
            .await
            .unwrap();
        let mut predecessor = Box::pin(start_listen(
            predecessor_manager,
            predecessor_rx,
            predecessor_terminal_rx,
            predecessor_egress_tx,
        ));
        wait_for_cm_test_admission(&mut predecessor, &predecessor_ui.added).await;
        let predecessor_generation = CLIENTS
            .read()
            .unwrap()
            .clients
            .get(&id)
            .map(|client| client.registry_generation)
            .unwrap();

        let successor_ui = CmTaskOwnerTestUi::default();
        let successor_manager = ConnectionManager::new(successor_ui.clone(), 52);
        let (successor_tx, successor_rx) = mpsc::channel(2);
        let (successor_terminal_tx, successor_terminal_rx) = tokio::sync::oneshot::channel();
        let (successor_egress_tx, _successor_egress_rx) = cm_egress_channel();
        successor_tx
            .send(cm_test_login_with_file_authority(id, true))
            .await
            .unwrap();
        let mut successor = Box::pin(start_listen(
            successor_manager,
            successor_rx,
            successor_terminal_rx,
            successor_egress_tx,
        ));
        wait_for_cm_test_admission(&mut successor, &successor_ui.added).await;
        let successor_generation = CLIENTS
            .read()
            .unwrap()
            .clients
            .get(&id)
            .map(|client| client.registry_generation)
            .unwrap();
        assert!(successor_generation > predecessor_generation);

        predecessor_tx
            .send(Data::FS(ipc::FS::CreateDir {
                path: stale_directory.to_string_lossy().into_owned(),
                id: 1,
                request_id: 1,
            }))
            .await
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(1), predecessor)
            .await
            .expect("superseded Android CM listener must terminate before filesystem dispatch");
        assert!(!stale_directory.exists());
        assert!(lock_cm_egress_test(&predecessor_ui.removed).is_empty());
        let predecessor_close = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            predecessor_egress_rx.recv(),
        )
        .await
        .expect("superseded predecessor close must be bounded");
        assert!(matches!(
            predecessor_close,
            Some(CmEgressItem::Data(Data::Close))
        ));
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_secs(1),
                predecessor_egress_rx.recv(),
            )
            .await
            .expect("superseded predecessor egress retirement must be bounded")
            .is_none()
        );

        successor_terminal_tx
            .send(CmConnectionTerminal::Close)
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(1), successor)
            .await
            .expect("successor Android CM listener must cleanly terminate");
        assert!(!CLIENTS.read().unwrap().clients.contains_key(&id));
        assert_eq!(
            *lock_cm_egress_test(&successor_ui.removed),
            vec![(id, successor_generation, true)]
        );
    }

    #[test]
    fn a_folder_of_the_host_reaches_the_server_process_with_all_that_it_says() {
        let kinds = [
            (FileType::Dir, ipc::CmFileEntryType::Directory),
            (FileType::DirLink, ipc::CmFileEntryType::DirectoryLink),
            (FileType::DirDrive, ipc::CmFileEntryType::DirectoryDrive),
            (FileType::File, ipc::CmFileEntryType::File),
            (FileType::FileLink, ipc::CmFileEntryType::FileLink),
        ];
        let mut folder = FileDirectory { id: 41, path: "/home/Ünï".to_owned(), ..Default::default() };
        for (index, (kind, _)) in kinds.iter().enumerate() {
            folder.entries.push(FileEntry {
                entry_type: (*kind).into(),
                name: format!("entry {index}"),
                is_hidden: index % 2 == 1,
                size: u64::MAX - index as u64,
                modified_time: 7 + index as u64,
                ..Default::default()
            });
        }
        let sent = cm_file_directories(vec![folder.clone(), FileDirectory::default()]).unwrap();
        assert_eq!((sent.len(), sent[0].id, sent[0].path.as_str()), (2, 41, "/home/Ünï"));
        assert!(sent[1].entries.is_empty() && sent[1].piece.is_none());
        let expected: Vec<_> = kinds.iter().enumerate().map(|(index, (_, kind))| ipc::CmFileEntry {
            entry_type: kind.clone(),
            name: format!("entry {index}"),
            is_hidden: index % 2 == 1,
            size: u64::MAX - index as u64,
            modified_time: 7 + index as u64,
        }).collect();
        assert_eq!(sent[0].entries, expected);

        folder.entries[2].entry_type = hbb_common::protobuf::EnumOrUnknown::from_i32(99);
        assert!(cm_file_directories(vec![folder]).is_err());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn r_s11gy_cm_egress_is_fifo_and_releases_capacity_on_receive() {
        let sample = Data::ChatMessage {
            text: "one".to_owned(),
        };
        let sample_bytes =
            cm_egress_encoded_bytes(&sample, 1024).unwrap() + std::mem::size_of::<QueuedCmEgress>();
        let (tx, mut rx) = cm_egress_channel_with_limits(CmEgressLimits {
            max_messages: 1,
            max_message_bytes: 1024,
            max_queued_bytes: sample_bytes,
        });
        tx.send(sample).unwrap();
        match rx.recv().await.unwrap() {
            CmEgressItem::Data(Data::ChatMessage { text }) => assert_eq!(text, "one"),
            _ => panic!("unexpected CM egress item"),
        }
        tx.send(Data::ChatMessage {
            text: "two".to_owned(),
        })
        .unwrap();
        match rx.recv().await.unwrap() {
            CmEgressItem::Data(Data::ChatMessage { text }) => assert_eq!(text, "two"),
            _ => panic!("unexpected CM egress item"),
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn r_s11gy_cm_egress_capacity_and_wrong_class_are_terminal() {
        let (tx, mut rx) = cm_egress_channel_with_limits(CmEgressLimits {
            max_messages: 1,
            max_message_bytes: 1024,
            max_queued_bytes: 4096,
        });
        tx.send(Data::Close).unwrap();
        assert_eq!(
            tx.send(Data::Close),
            Err(CmEgressAdmissionError::Failed(
                CmEgressFailure::MessageCapacity
            ))
        );
        {
            let state = lock_cm_egress(&tx.state);
            assert!(state.queue.is_empty());
            assert_eq!(state.queued_bytes, 0);
            assert_eq!(state.terminal, Some(CmEgressFailure::MessageCapacity));
        }
        assert_eq!(
            tx.send(Data::ChatMessage {
                text: "stale".to_owned(),
            }),
            Err(CmEgressAdmissionError::Failed(
                CmEgressFailure::MessageCapacity
            ))
        );
        assert!(matches!(
            rx.recv().await,
            Some(CmEgressItem::Failed(CmEgressFailure::MessageCapacity))
        ));
        assert_eq!(
            tx.send(Data::Close),
            Err(CmEgressAdmissionError::ReceiverGone)
        );

        let (tx, mut rx) = cm_egress_channel_with_limits(CmEgressLimits {
            max_messages: 1,
            max_message_bytes: 1024,
            max_queued_bytes: 4096,
        });
        assert_eq!(
            tx.send(Data::Disconnected),
            Err(CmEgressAdmissionError::Failed(
                CmEgressFailure::WrongMessageClass
            ))
        );
        assert!(matches!(
            rx.recv().await,
            Some(CmEgressItem::Failed(CmEgressFailure::WrongMessageClass))
        ));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn r_s11gy_cm_egress_encoded_byte_limits_are_terminal() {
        let small = Data::ChatMessage {
            text: "bounded".to_owned(),
        };
        let retained =
            cm_egress_encoded_bytes(&small, 1024).unwrap() + std::mem::size_of::<QueuedCmEgress>();
        let (tx, mut rx) = cm_egress_channel_with_limits(CmEgressLimits {
            max_messages: 2,
            max_message_bytes: 1024,
            max_queued_bytes: retained,
        });
        tx.send(small).unwrap();
        assert_eq!(
            tx.send(Data::Close),
            Err(CmEgressAdmissionError::Failed(
                CmEgressFailure::ByteCapacity
            ))
        );
        assert!(matches!(
            rx.recv().await,
            Some(CmEgressItem::Failed(CmEgressFailure::ByteCapacity))
        ));

        let (tx, mut rx) = cm_egress_channel_with_limits(CmEgressLimits {
            max_messages: 1,
            max_message_bytes: 32,
            max_queued_bytes: 4096,
        });
        assert_eq!(
            tx.send(Data::ChatMessage {
                text: "x".repeat(64),
            }),
            Err(CmEgressAdmissionError::Failed(
                CmEgressFailure::MessageTooLarge
            ))
        );
        assert!(matches!(
            rx.recv().await,
            Some(CmEgressItem::Failed(CmEgressFailure::MessageTooLarge))
        ));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn r_s11gy_cm_egress_accounts_serde_skipped_raw_blocks_and_receiver_retirement() {
        let read_block = |len| {
            Data::CmFileResponse(ipc::CmFileResponse {
                conn_id: 7,
                cm_auth_token: "token".to_owned(),
                response: Box::new(ipc::CmFileResponseKind::ReadBlock {
                    id: 1,
                    generation: 2,
                    file_num: 3,
                    data: bytes::Bytes::from(vec![0xa5; len]),
                    compressed: false,
                }),
            })
        };
        let data = read_block(64);
        let structured_only = cm_egress_encoded_bytes(&read_block(0), 4096).unwrap();
        let with_raw = cm_egress_encoded_bytes(&data, 4096).unwrap();
        assert_eq!(with_raw, structured_only + 64);

        let (tx, mut rx) = cm_egress_channel_with_limits(CmEgressLimits {
            max_messages: 1,
            max_message_bytes: with_raw,
            max_queued_bytes: with_raw + std::mem::size_of::<QueuedCmEgress>(),
        });
        tx.send(data).unwrap();
        match rx.recv().await.unwrap() {
            CmEgressItem::Data(Data::CmFileResponse(response)) => match *response.response {
                ipc::CmFileResponseKind::ReadBlock { data, .. } => assert_eq!(data.len(), 64),
                _ => panic!("unexpected CM file response"),
            },
            _ => panic!("unexpected CM egress item"),
        }

        let (tx, mut rx) = cm_egress_channel();
        assert_eq!(
            tx.send(read_block(ipc::CM_FILE_BLOCK_MAX_FRAME_BYTES + 1)),
            Err(CmEgressAdmissionError::Failed(
                CmEgressFailure::MessageTooLarge
            ))
        );
        assert!(matches!(
            rx.recv().await,
            Some(CmEgressItem::Failed(CmEgressFailure::MessageTooLarge))
        ));

        let (tx, rx) = cm_egress_channel();
        drop(rx);
        assert_eq!(
            tx.send(Data::Close),
            Err(CmEgressAdmissionError::ReceiverGone)
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn r_s11gy_cm_egress_wakes_without_polling_and_sender_retirement_closes() {
        let (tx, mut rx) = cm_egress_channel();
        let waiting = tokio::spawn(async move { rx.recv().await });
        tokio::task::yield_now().await;
        assert!(!waiting.is_finished());
        tx.send(Data::ChatMessage {
            text: "wake".to_owned(),
        })
        .unwrap();
        assert!(matches!(
            waiting.await.unwrap(),
            Some(CmEgressItem::Data(Data::ChatMessage { text })) if text == "wake"
        ));

        let (tx, mut rx) = cm_egress_channel();
        let waiting = tokio::spawn(async move { rx.recv().await });
        tokio::task::yield_now().await;
        assert!(!waiting.is_finished());
        drop(tx);
        assert!(waiting.await.unwrap().is_none());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn r_s11ha_cm_file_job_log_is_returned_to_the_exact_command_owner() {
        let (tx, mut rx) = cm_egress_channel();
        let mut write_jobs = Vec::new();
        let mut read_jobs = Vec::new();
        let responder = CmFileResponder {
            tx: &tx,
            conn_id: 41,
            cm_auth_token: "token",
        };
        let started = handle_fs(
            ipc::FS::NewWrite {
                path: std::env::temp_dir()
                    .join("rustdesk-r-s11ha-direct-log")
                    .to_string_lossy()
                    .into_owned(),
                id: 9,
                file_num: 0,
                files: vec![ipc::CmReceiveFile {
                    name: "sample.txt".to_owned(),
                    size: 0,
                    modified_time: 0,
                }],
                piece: None, overwrite_detection: false,
                total_size: 0,
                age: 0,
                conn_id: 41,
                generation: 7,
            },
            &mut write_jobs,
            &mut read_jobs,
            responder,
            true,
        )
        .await
        .expect("new write command must not require a response");
        assert!(started.is_none());
        assert_eq!(write_jobs.len(), 1);

        let terminal_log = handle_fs(
            ipc::FS::CancelWrite {
                id: 9,
                conn_id: 41,
                generation: 7,
            },
            &mut write_jobs,
            &mut read_jobs,
            responder,
            true,
        )
        .await
        .expect("cancel response path must remain available")
        .expect("cancelled exact job must return its terminal log");
        assert!(write_jobs.is_empty());
        let terminal_log: serde_json::Value = serde_json::from_str(&terminal_log).unwrap();
        assert_eq!(
            terminal_log.get("cancel").and_then(|v| v.as_bool()),
            Some(true)
        );
        assert_eq!(
            terminal_log.get("done").and_then(|v| v.as_bool()),
            Some(false)
        );
        match next_cm_file_test_response(&mut rx).await {
            ipc::CmFileResponseKind::WriteCancelled {
                id,
                generation,
                file_num,
                result,
            } => {
                assert_eq!((id, generation, file_num), (9, 7, 0));
                result.expect("cancellation cleanup must complete");
            }
            response => panic!("unexpected cancellation response: {response:?}"),
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn r_s11ha_cm_file_job_log_can_be_omitted_without_retaining_the_job() {
        let (tx, _rx) = cm_egress_channel();
        let mut write_jobs = Vec::new();
        let mut read_jobs = Vec::new();
        let responder = CmFileResponder {
            tx: &tx,
            conn_id: 42,
            cm_auth_token: "token",
        };
        assert!(handle_fs(
            ipc::FS::NewWrite {
                path: std::env::temp_dir()
                    .join("rustdesk-r-s11ha-omitted-log")
                    .to_string_lossy()
                    .into_owned(),
                id: 10,
                file_num: 0,
                files: vec![ipc::CmReceiveFile {
                    name: "sample.txt".to_owned(),
                    size: 0,
                    modified_time: 0,
                }],
                piece: None, overwrite_detection: false,
                total_size: 0,
                age: 0,
                conn_id: 42,
                generation: 8,
            },
            &mut write_jobs,
            &mut read_jobs,
            responder,
            false,
        )
        .await
        .unwrap()
        .is_none());
        assert_eq!(write_jobs.len(), 1);
        assert!(handle_fs(
            ipc::FS::CancelWrite {
                id: 10,
                conn_id: 42,
                generation: 8,
            },
            &mut write_jobs,
            &mut read_jobs,
            responder,
            false,
        )
        .await
        .unwrap()
        .is_none());
        assert!(write_jobs.is_empty());
    }

    #[cfg(not(target_os = "ios"))]
    #[tokio::test(flavor = "current_thread")]
    async fn r_s11c_4d_cm_dropped_owner_retires_partial_receive() {
        let temp = CmFileTestDir::new("owner_loss");
        let final_path = temp.join("orphaned.bin");
        let (tx, _rx) = cm_egress_channel();
        let responder = CmFileResponder {
            tx: &tx,
            conn_id: 57,
            cm_auth_token: "token-57",
        };
        let mut write_jobs = Vec::new();
        let mut read_jobs = Vec::new();

        handle_fs(
            ipc::FS::NewWrite {
                path: temp.path.to_string_lossy().into_owned(),
                id: 77,
                file_num: 0,
                files: vec![ipc::CmReceiveFile {
                    name: "orphaned.bin".to_owned(),
                    size: 32,
                    modified_time: 0,
                }],
                piece: None, overwrite_detection: false,
                total_size: 32,
                age: 0,
                conn_id: 57,
                generation: 16,
            },
            &mut write_jobs,
            &mut read_jobs,
            responder,
            false,
        )
        .await
        .expect("admit CM receive job");
        handle_fs(
            ipc::FS::WriteBlock {
                id: 77,
                file_num: 0,
                conn_id: 57,
                data: bytes::Bytes::from_static(b"partial before owner loss"),
                compressed: false,
                generation: 16,
            },
            &mut write_jobs,
            &mut read_jobs,
            responder,
            false,
        )
        .await
        .expect("write partial CM receive");
        assert_eq!(write_jobs.len(), 1);
        assert!(crate::receive_test::part(&temp.path, "orphaned.bin").is_some());

        drop(write_jobs);
        assert!(!final_path.exists());
        // Without the sender's digest, nothing could continue it.
        assert_eq!(fs::read_dir(&temp.path).unwrap().count(), 0);
    }

    #[cfg(not(target_os = "ios"))]
    #[tokio::test(flavor = "current_thread")]
    async fn r_s11c_4d_cm_write_commit_is_truthful_and_generation_scoped() {
        let temp = CmFileTestDir::new("commit");
        let final_path = temp.join("payload.bin");
        let payload = bytes::Bytes::from_static(b"exact committed payload");
        let (tx, mut rx) = cm_egress_channel();
        let responder = CmFileResponder {
            tx: &tx,
            conn_id: 51,
            cm_auth_token: "token-51",
        };
        let mut write_jobs = Vec::new();
        let mut read_jobs = Vec::new();

        handle_fs(
            ipc::FS::NewWrite {
                path: temp.path.to_string_lossy().into_owned(),
                id: 71,
                file_num: 0,
                files: vec![ipc::CmReceiveFile {
                    name: "payload.bin".to_owned(),
                    size: payload.len() as u64,
                    modified_time: 1_600_000_000,
                }],
                piece: None, overwrite_detection: false,
                total_size: payload.len() as u64,
                age: 0,
                conn_id: 51,
                generation: 9,
            },
            &mut write_jobs,
            &mut read_jobs,
            responder,
            false,
        )
        .await
        .expect("admit exact CM write job");
        handle_fs(
            ipc::FS::WriteBlock {
                id: 71,
                file_num: 0,
                conn_id: 51,
                data: payload.clone(),
                compressed: false,
                generation: 9,
            },
            &mut write_jobs,
            &mut read_jobs,
            responder,
            false,
        )
        .await
        .expect("write exact CM file block");
        let part = crate::receive_test::part(&temp.path, "payload.bin").unwrap();
        assert!(!final_path.exists());

        handle_fs(
            ipc::FS::WriteDone {
                id: 71,
                file_num: 1,
                conn_id: 51,
                generation: 10,
            },
            &mut write_jobs,
            &mut read_jobs,
            responder,
            false,
        )
        .await
        .expect("stale finalization must produce an explicit response");
        match next_cm_file_test_response(&mut rx).await {
            ipc::CmFileResponseKind::WriteFinalized {
                id,
                generation,
                result,
            } => {
                assert_eq!((id, generation), (71, 10));
                assert!(result.unwrap_err().contains("unknown write job"));
            }
            response => panic!("unexpected stale finalization response: {response:?}"),
        }
        assert_eq!(write_jobs.len(), 1);
        assert!(part.exists());
        assert!(!final_path.exists());

        handle_fs(
            ipc::FS::WriteDone {
                id: 71,
                file_num: 1,
                conn_id: 51,
                generation: 9,
            },
            &mut write_jobs,
            &mut read_jobs,
            responder,
            false,
        )
        .await
        .expect("exact finalization must produce an explicit response");
        match next_cm_file_test_response(&mut rx).await {
            ipc::CmFileResponseKind::WriteFinalized {
                id,
                generation,
                result,
            } => {
                assert_eq!((id, generation), (71, 9));
                result.expect("exact receive write must commit");
            }
            response => panic!("unexpected exact finalization response: {response:?}"),
        }
        assert!(write_jobs.is_empty());
        assert_eq!(fs::read(final_path).expect("read committed file"), payload);
        assert_eq!(fs::read_dir(&temp.path).unwrap().count(), 1);
    }

    #[cfg(not(target_os = "ios"))]
    #[cfg(unix)]
    #[tokio::test(flavor = "current_thread")]
    async fn r_s11fi_cm_next_file_setup_failure_leaves_out_only_that_file() {
        async fn next_response(rx: &mut CmEgressReceiver) -> ipc::CmFileResponseKind {
            let item = tokio::time::timeout(std::time::Duration::from_secs(1), rx.recv())
                .await
                .expect("CM response must be bounded")
                .expect("CM response must be present");
            let CmEgressItem::Data(Data::CmFileResponse(response)) = item else {
                panic!("expected an exact CM file response");
            };
            assert_eq!(response.conn_id, 58);
            assert_eq!(response.cm_auth_token, "token-58");
            *response.response
        }

        let temp = CmFileTestDir::new("next_setup_failure");
        let (tx, mut rx) = cm_egress_channel();
        let responder = CmFileResponder {
            tx: &tx,
            conn_id: 58,
            cm_auth_token: "token-58",
        };
        let mut write_jobs = Vec::new();
        let mut read_jobs = Vec::new();
        handle_fs(
            ipc::FS::NewWrite {
                path: temp.path.to_string_lossy().into_owned(),
                id: 78,
                file_num: 0,
                files: ["first.bin", "second.bin"]
                    .iter()
                    .map(|name| ipc::CmReceiveFile {
                        name: (*name).to_owned(),
                        size: 1,
                        modified_time: 0,
                    })
                    .collect(),
                piece: None, overwrite_detection: false,
                total_size: 2,
                age: 0,
                conn_id: 58,
                generation: 17,
            },
            &mut write_jobs,
            &mut read_jobs,
            responder,
            false,
        )
        .await
        .expect("admit both CM files");
        for (file_num, data) in [(0, b"A".as_slice()), (1, b"B".as_slice())] {
            handle_fs(
                ipc::FS::WriteBlock {
                    id: 78,
                    file_num,
                    conn_id: 58,
                    data: bytes::Bytes::copy_from_slice(data),
                    compressed: false,
                    generation: 17,
                },
                &mut write_jobs,
                &mut read_jobs,
                responder,
                false,
            )
            .await
            .expect("CM must publish a result for refused filesystem work");
            if file_num == 0 {
                std::fs::create_dir(temp.join("second.bin")).expect("take the name of the next file");
            }
        }
        assert_eq!(write_jobs.len(), 1);
        handle_fs(
            ipc::FS::WriteDone {
                id: 78,
                file_num: 2,
                conn_id: 58,
                generation: 17,
            },
            &mut write_jobs,
            &mut read_jobs,
            responder,
            false,
        )
        .await
        .expect("Done must publish the missing file");
        // The sender learns it at once, and at the end.
        match next_response(&mut rx).await {
            ipc::CmFileResponseKind::WriteSkipped { id: 78, generation: 17, file_num: 1, reason } =>
                assert!(reason.contains("second.bin: a directory"), "{reason}"),
            response => panic!("unexpected response: {response:?}"),
        }
        match next_response(&mut rx).await {
            ipc::CmFileResponseKind::WriteFinalized {
                id,
                generation,
                result,
            } => {
                assert_eq!((id, generation), (78, 17));
                let error = result.unwrap_err();
                assert!(error.contains("second.bin: a directory has the name of this file"), "{error}");
            }
            response => panic!("unexpected Done response: {:?}", response),
        }
        assert!(write_jobs.is_empty());
        assert!(read_jobs.is_empty());
        assert_eq!(std::fs::read(temp.join("first.bin")).unwrap(), b"A");
        assert!(temp.join("second.bin").is_dir());
        assert_eq!(std::fs::read_dir(&temp.path).unwrap().count(), 2);
    }

    #[cfg(not(target_os = "ios"))]
    #[tokio::test(flavor = "current_thread")]
    async fn r_s11c_4d_cm_incomplete_done_fails_explicitly() {
        let temp = CmFileTestDir::new("cleanup");
        let (tx, mut rx) = cm_egress_channel();
        let responder = CmFileResponder {
            tx: &tx,
            conn_id: 52,
            cm_auth_token: "token-52",
        };
        let mut write_jobs = Vec::new();
        let mut read_jobs = Vec::new();

        handle_fs(
            ipc::FS::NewWrite {
                path: temp.path.to_string_lossy().into_owned(),
                id: 72,
                file_num: 0,
                files: vec![ipc::CmReceiveFile {
                    name: "incomplete.bin".to_owned(),
                    size: 1,
                    modified_time: 0,
                }],
                piece: None, overwrite_detection: false,
                total_size: 1,
                age: 0,
                conn_id: 52,
                generation: 11,
            },
            &mut write_jobs,
            &mut read_jobs,
            responder,
            false,
        )
        .await
        .expect("admit incomplete-write fixture");
        handle_fs(
            ipc::FS::WriteDone {
                id: 72,
                file_num: 1,
                conn_id: 52,
                generation: 11,
            },
            &mut write_jobs,
            &mut read_jobs,
            responder,
            false,
        )
        .await
        .expect("incomplete finalization must produce an explicit response");
        match next_cm_file_test_response(&mut rx).await {
            ipc::CmFileResponseKind::WriteFinalized { result, .. } => {
                assert!(result.unwrap_err().contains("incomplete"));
            }
            response => panic!("unexpected incomplete finalization response: {response:?}"),
        }
        assert!(write_jobs.is_empty());
        assert!(!temp.join("incomplete.bin").exists());
    }

    #[cfg(not(target_os = "ios"))]
    #[tokio::test(flavor = "current_thread")]
    async fn r_s11is_cm_receive_rejects_an_inconsistent_aggregate_size() {
        let temp = CmFileTestDir::new("size_mismatch");
        let (tx, mut rx) = cm_egress_channel();
        let responder = CmFileResponder {
            tx: &tx,
            conn_id: 58,
            cm_auth_token: "token-58",
        };
        let mut write_jobs = Vec::new();
        let mut read_jobs = Vec::new();

        handle_fs(
            ipc::FS::NewWrite {
                path: temp.path.to_string_lossy().into_owned(),
                id: 78,
                file_num: 0,
                files: vec![ipc::CmReceiveFile {
                    name: "incoming.bin".to_owned(),
                    size: 8,
                    modified_time: 0,
                }],
                piece: None, overwrite_detection: false,
                total_size: 9,
                age: 0,
                conn_id: 58,
                generation: 17,
            },
            &mut write_jobs,
            &mut read_jobs,
            responder,
            false,
        )
        .await
        .expect("reject the inconsistent write request with a typed response");
        match next_cm_file_test_response(&mut rx).await {
            ipc::CmFileResponseKind::WriteFailed { error, .. } => {
                assert!(error.contains("does not match admitted file sizes"));
            }
            response => panic!("unexpected write rejection response: {response:?}"),
        }
        assert!(write_jobs.is_empty());
        assert!(crate::receive_test::part(&temp.path, "incoming.bin").is_none());
    }

    #[cfg(not(target_os = "ios"))]
    #[tokio::test(flavor = "current_thread")]
    async fn r_s11c_4d_cm_peer_error_discards_the_exact_partial_write() {
        let temp = CmFileTestDir::new("peer_error");
        let (tx, mut rx) = cm_egress_channel();
        let responder = CmFileResponder {
            tx: &tx,
            conn_id: 53,
            cm_auth_token: "token-53",
        };
        let mut write_jobs = Vec::new();
        let mut read_jobs = Vec::new();

        handle_fs(
            ipc::FS::NewWrite {
                path: temp.path.to_string_lossy().into_owned(),
                id: 74,
                file_num: 0,
                files: vec![ipc::CmReceiveFile {
                    name: "failed.bin".to_owned(),
                    size: 7,
                    modified_time: 0,
                }],
                piece: None, overwrite_detection: false,
                total_size: 7,
                age: 0,
                conn_id: 53,
                generation: 13,
            },
            &mut write_jobs,
            &mut read_jobs,
            responder,
            false,
        )
        .await
        .expect("admit peer-error fixture");
        handle_fs(
            ipc::FS::WriteBlock {
                id: 74,
                file_num: 0,
                conn_id: 53,
                data: bytes::Bytes::from_static(b"partial"),
                compressed: false,
                generation: 13,
            },
            &mut write_jobs,
            &mut read_jobs,
            responder,
            false,
        )
        .await
        .expect("write peer-error fixture");
        handle_fs(
            ipc::FS::WriteError {
                id: 74,
                file_num: 0,
                conn_id: 53,
                err: "peer read failed".to_owned(),
                generation: 13,
            },
            &mut write_jobs,
            &mut read_jobs,
            responder,
            false,
        )
        .await
        .expect("peer error must produce exact cleanup finality");
        match next_cm_file_test_response(&mut rx).await {
            ipc::CmFileResponseKind::WriteFinalized { result, .. } => {
                result.expect("the exact partial job was found and retired");
            }
            response => panic!("unexpected peer-error finalization response: {response:?}"),
        }
        assert!(write_jobs.is_empty());
        assert!(!temp.join("failed.bin").exists());
        assert!(crate::receive_test::part(&temp.path, "failed.bin").is_none());
    }

    #[cfg(not(target_os = "ios"))]
    #[tokio::test(flavor = "current_thread")]
    async fn cm_transfers_a_large_folder_in_pieces() {
        for ahead in [false, true] { transfer_a_large_folder(ahead).await; }
    }

    /// With `ahead` the files are announced before their turn, and come several at once.
    #[cfg(not(target_os = "ios"))]
    async fn transfer_a_large_folder(ahead: bool) {
        const FILES: usize = 10_050;
        let temp = CmFileTestDir::new("pieces");
        let mut bundles = 0;
        let (from, to) = (temp.join("from"), temp.join("to"));
        fs::create_dir_all(from.join("empty")).unwrap();
        for index in 0..FILES { fs::write(from.join(format!("{index:05}")), index.to_string()).unwrap(); }
        let (tx, mut rx) = cm_egress_channel();
        let responder = CmFileResponder { tx: &tx, conn_id: 56, cm_auth_token: "token-56" };
        let (mut write_jobs, mut read_jobs) = (Vec::new(), Vec::new());
        // One connection manager sends to another. Between them is what the server and the viewer do.
        handle_fs(ipc::FS::ReadFile { path: get_string(&from), id: 80, file_num: 0, include_hidden: true, conn_id: 56,
            overwrite_detection: ahead, pieces: Some(ipc::CmPieces { for_windows: false, start_at: String::new(), ahead }), generation: 16 }, &mut write_jobs, &mut read_jobs, responder, false)
            .await.unwrap();
        let mut lists = Vec::new();
        loop {
            let response = loop {
                match rx.take_next().unwrap() {
                    Some(CmEgressItem::Data(Data::CmFileResponse(response))) => break *response.response,
                    None => { handle_read_jobs_tick(&mut read_jobs, responder).await.unwrap(); }
                    _ => panic!("unexpected item"),
                }
            };
            let command = match response {
                ipc::CmFileResponseKind::ReadJobInit { result, .. } | ipc::CmFileResponseKind::ReadList { result, .. } => {
                    let list = result.unwrap();
                    let piece = list.piece.clone().unwrap();
                    let files: Vec<_> = list.entries.into_iter().map(|file| ipc::CmReceiveFile { name: file.name,
                        size: file.size, modified_time: file.modified_time }).collect();
                    let is_first = lists.is_empty();
                    lists.push((piece.first, files.len(), piece.more, piece.empty_dirs.clone()));
                    let total_size = piece.size_before + files.iter().map(|file| file.size).sum::<u64>();
                    if is_first {
                        ipc::FS::NewWrite { path: get_string(&to), id: 81, file_num: 0, files, piece: Some(piece),
                            overwrite_detection: ahead, total_size, age: 0, conn_id: 56, generation: 17 }
                    } else {
                        ipc::FS::WriteList { id: 81, files, piece: Some(piece), conn_id: 56, generation: 17 }
                    }
                }
                ipc::CmFileResponseKind::ReadBlock { file_num, data, compressed, .. } =>
                    ipc::FS::WriteBlock { id: 81, file_num, conn_id: 56, data, compressed, generation: 17 },
                ipc::CmFileResponseKind::ReadAhead { files, .. } =>
                    ipc::FS::WriteAhead { id: 81, conn_id: 56, generation: 17, files, overwrite: None, resumes: false },
                ipc::CmFileResponseKind::WriteAheadAnswers { files, answers, .. } =>
                    ipc::FS::ReadAheadAnswers { id: 80, conn_id: 56, generation: 16, files, answers },
                ipc::CmFileResponseKind::ReadBundle { files, sizes, data, compressed, .. } => {
                    bundles += 1;
                    ipc::FS::WriteBundle { id: 81, conn_id: 56, generation: 17, files, sizes, data, compressed }
                }
                ipc::CmFileResponseKind::ReadDone { file_num, .. } =>
                    ipc::FS::WriteDone { id: 81, file_num, conn_id: 56, generation: 17 },
                ipc::CmFileResponseKind::WriteFinalized { result, .. } => { result.unwrap(); break; }
                response => panic!("{response:?}"),
            };
            handle_fs(command, &mut write_jobs, &mut read_jobs, responder, false).await.unwrap();
        }
        // No file had to wait for a question of its own.
        assert_eq!(bundles > 0, ahead);
        // A slow machine lists less in the time that a piece may take.
        assert!(lists.len() > 1 && lists.iter().all(|(_, files, _, _)| *files <= 10_000));
        assert_eq!(lists.iter().map(|(_, files, _, _)| files).sum::<usize>(), FILES);
        assert_eq!(lists.iter().filter(|(_, _, more, _)| !more).count(), 1);
        assert_eq!(lists.iter().flat_map(|list| &list.3).collect::<Vec<_>>(), ["empty"]);
        assert!(to.join("empty").is_dir() && write_jobs.is_empty() && read_jobs.is_empty());
        assert_eq!(fs::read_dir(&to).unwrap().count(), FILES + 1);
        for index in [0, 9_999, 10_000, FILES - 1] {
            assert_eq!(fs::read_to_string(to.join(format!("{index:05}"))).unwrap(), index.to_string());
        }
    }

    #[cfg(not(target_os = "ios"))]
    #[tokio::test(flavor = "current_thread")]
    async fn r_s11c_4d_cm_new_file_is_confirmed_and_another_is_not_replaced() {
        let temp = CmFileTestDir::new("unconfirmed");
        fs::write(temp.join("mine"), b"mine").unwrap();
        let (tx, mut rx) = cm_egress_channel();
        let responder = CmFileResponder { tx: &tx, conn_id: 55, cm_auth_token: "token-55" };
        let (mut write_jobs, mut read_jobs) = (Vec::new(), Vec::new());
        // The last one is a viewer of an earlier version. It could not go on with a part.
        for (id, name, is_present) in [(76, "new", true), (77, "new", true), (78, "mine", true), (79, "new", false)] {
            let block = ipc::FS::WriteBlock { id, file_num: 0, conn_id: 55,
                data: bytes::Bytes::from_static(b"abc"), compressed: false, generation: 15 };
            for command in [
                ipc::FS::NewWrite { path: get_string(&temp.path), id, file_num: 0,
                    files: vec![ipc::CmReceiveFile { name: name.to_owned(), size: 6, modified_time: 19 }],
                    piece: is_present.then(|| hbb_common::message_proto::FileListPiece::default().into()),
                    overwrite_detection: true, total_size: 6, age: 0, conn_id: 55, generation: 15 },
                ipc::FS::CheckDigest { id, file_num: 0, conn_id: 55, file_size: 6, last_modified: 19,
                    is_upload: true, is_resume: true, generation: 15, request_id: id as u64 },
                block,
            ] {
                handle_fs(command, &mut write_jobs, &mut read_jobs, responder, false).await.unwrap();
            }
            match next_cm_file_test_response(&mut rx).await {
                ipc::CmFileResponseKind::WriteDigest { result, .. } => match (id, result) {
                    (76 | 79, ipc::CmWriteDigestResult::SendConfirm { skip: false }) => {}
                    // The connection was lost after three bytes.
                    (77, ipc::CmWriteDigestResult::Digest { is_identical: true, transferred_size: 3, .. }) => {}
                    (78, ipc::CmWriteDigestResult::Digest { file_size: 4, transferred_size: 0, .. }) => {}
                    (_, result) => panic!("{name}: {result:?}"),
                },
                response => panic!("{name}: {response:?}"),
            }
            if id == 78 {
                match next_cm_file_test_response(&mut rx).await {
                    ipc::CmFileResponseKind::WriteFailed { id: 78, error, .. } =>
                        assert!(error.contains("without asking"), "{error}"),
                    response => panic!("{name}: {response:?}"),
                }
            }
            write_jobs.clear();
        }
        assert_eq!(fs::read(temp.join("mine")).unwrap(), b"mine");
        assert!(!temp.join("new").exists() && crate::receive_test::part(&temp.path, "mine").is_none());
    }

    #[cfg(not(target_os = "ios"))]
    #[tokio::test(flavor = "current_thread")]
    async fn r_s11c_4d_cm_answers_later_while_a_dead_connection_has_the_part() {
        let temp = CmFileTestDir::new("dead_connection");
        let (tx, mut rx) = cm_egress_channel();
        let responder = |conn_id| CmFileResponder { tx: &tx, conn_id, cm_auth_token: "token" };
        let mut read_jobs = Vec::new();
        let start = |conn_id, id, name: &str| [
            ipc::FS::NewWrite { path: get_string(&temp.path), id, file_num: 0,
                files: vec![ipc::CmReceiveFile { name: name.to_owned(), size: 6, modified_time: 19 }],
                piece: Some(hbb_common::message_proto::FileListPiece::default().into()),
                overwrite_detection: true, total_size: 6, age: 0, conn_id, generation: 15 },
            ipc::FS::CheckDigest { id, file_num: 0, conn_id, file_size: 6, last_modified: 19,
                is_upload: true, is_resume: true, generation: 15, request_id: id as u64 },
        ];
        let (mut dead, mut alive) = (Vec::new(), Vec::new());
        for command in start(61, 1, "file") {
            handle_fs(command, &mut dead, &mut read_jobs, responder(61), false).await.unwrap();
        }
        handle_fs(ipc::FS::WriteBlock { id: 1, file_num: 0, conn_id: 61, data: bytes::Bytes::from_static(b"abc"),
            compressed: false, generation: 15 }, &mut dead, &mut read_jobs, responder(61), false).await.unwrap();
        assert!(matches!(next_cm_file_test_response(&mut rx).await,
            ipc::CmFileResponseKind::WriteDigest { id: 1, result: ipc::CmWriteDigestResult::SendConfirm { skip: false }, .. }));
        // The question about the same file waits, and the one after it does not.
        for command in start(62, 2, "file").into_iter().chain(start(62, 3, "other")) {
            handle_fs(command, &mut alive, &mut read_jobs, responder(62), false).await.unwrap();
        }
        assert!(matches!(next_cm_file_test_response(&mut rx).await, ipc::CmFileResponseKind::WriteDigest { id: 3, .. }));
        hbb_common::tokio::time::sleep(std::time::Duration::from_millis(2100)).await;
        handle_fs(ipc::FS::WriteTick, &mut alive, &mut read_jobs, responder(62), false).await.unwrap();
        handle_fs(ipc::FS::WriteTick, &mut dead, &mut read_jobs, responder(61), false).await.unwrap();
        match next_cm_file_test_response(&mut rx).await {
            ipc::CmFileResponseKind::WriteFailed { id: 1, error, .. } => assert!(error.contains("another transfer"), "{error}"),
            response => panic!("{response:?}"),
        }
        for _ in 0..2 {
            handle_fs(ipc::FS::WriteTick, &mut alive, &mut read_jobs, responder(62), false).await.unwrap();
        }
        assert!(matches!(next_cm_file_test_response(&mut rx).await, ipc::CmFileResponseKind::WriteDigest { id: 2, request_id: 2,
            result: ipc::CmWriteDigestResult::Digest { transferred_size: 3, .. }, .. }));
        drop(tx);
        assert!(rx.recv().await.is_none());
    }

    #[cfg(not(target_os = "ios"))]
    #[tokio::test(flavor = "current_thread")]
    async fn r_s11c_4d_a_file_that_cannot_be_continued_begins_again() {
        let temp = CmFileTestDir::new("resume_failure");
        let (tx, mut rx) = cm_egress_channel();
        let responder = CmFileResponder {
            tx: &tx,
            conn_id: 54,
            cm_auth_token: "token-54",
        };
        let mut write_jobs = Vec::new();
        let mut read_jobs = Vec::new();

        handle_fs(
            ipc::FS::NewWrite {
                path: temp.path.to_string_lossy().into_owned(),
                id: 75,
                file_num: 0,
                files: vec![ipc::CmReceiveFile {
                    name: "resume.bin".to_owned(),
                    size: 7,
                    modified_time: 0,
                }],
                piece: None, overwrite_detection: true,
                total_size: 7,
                age: 0,
                conn_id: 54,
                generation: 14,
            },
            &mut write_jobs,
            &mut read_jobs,
            responder,
            false,
        )
        .await
        .expect("admit resume fixture");
        handle_fs(
            ipc::FS::SendConfirm {
                id: 75,
                file_num: 0,
                confirmation: Some(ipc::CmFileConfirmation::Resume {
                    offset: 1,
                    prefix_sha256: vec![0; 32].into(),
                }),
                conn_id: 54,
                generation: 14,
            },
            &mut write_jobs,
            &mut read_jobs,
            responder,
            false,
        )
        .await
        .expect("resume refusal must be published");

        // Nothing of what the viewer has asked for is taken for the beginning of the file.
        assert!(matches!(next_cm_file_test_response(&mut rx).await, ipc::CmFileResponseKind::Start {
            id: 75, generation: 14, file_num: 0, offset: 0, is_read: false }));
        assert_eq!(write_jobs.len(), 1);
        handle_fs(ipc::FS::WriteBlock { id: 75, file_num: 0, data: b"content".to_vec().into(), compressed: false, conn_id: 54,
            generation: 14 }, &mut write_jobs, &mut read_jobs, responder, false).await.unwrap();
        handle_fs(ipc::FS::WriteDone { id: 75, file_num: 1, conn_id: 54, generation: 14 }, &mut write_jobs, &mut read_jobs,
            responder, false).await.unwrap();
        assert_eq!(fs::read(temp.path.join("resume.bin")).unwrap(), b"content");

        // The same for a file that the manager reads.
        handle_fs(ipc::FS::ReadFile { path: temp.path.join("resume.bin").to_string_lossy().into_owned(), id: 76, file_num: 0,
            include_hidden: true, conn_id: 54, overwrite_detection: true, pieces: None, generation: 15 },
            &mut write_jobs, &mut read_jobs, responder, false).await.unwrap();
        while read_jobs[0].job.is_read_step_ready() { handle_read_jobs_tick(&mut read_jobs, responder).await.unwrap(); }
        handle_fs(ipc::FS::SendConfirmForRead { id: 76, file_num: 0, confirmation: Some(ipc::CmFileConfirmation::Resume {
            offset: 1, prefix_sha256: vec![0; 32].into() }), conn_id: 54, generation: 15 },
            &mut write_jobs, &mut read_jobs, responder, false).await.unwrap();
        handle_read_jobs_tick(&mut read_jobs, responder).await.unwrap();
        loop {
            match next_cm_file_test_response(&mut rx).await {
                ipc::CmFileResponseKind::Start { id: 76, generation: 15, file_num: 0, offset: 0, is_read: true } => break,
                ipc::CmFileResponseKind::ReadError { error, .. } => panic!("{error}"),
                ipc::CmFileResponseKind::ReadBlock { .. } => panic!("a block before the start"),
                _ => {}
            }
        }
        assert!(matches!(next_cm_file_test_response(&mut rx).await, ipc::CmFileResponseKind::ReadBlock { id: 76, data, .. }
            if data.as_ref() == b"content"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn r_s11is_cm_file_response_refusal_is_returned_to_the_command_owner() {
        let (tx, mut rx) = cm_egress_channel_with_limits(CmEgressLimits {
            max_messages: 0,
            ..CM_EGRESS_LIMITS
        });
        let mut write_jobs = Vec::new();
        let mut read_jobs = Vec::new();
        let result = handle_fs(
            ipc::FS::CheckDigest {
                id: 11,
                file_num: 0,
                conn_id: 43,
                file_size: 0,
                last_modified: 0,
                is_upload: true,
                is_resume: false,
                generation: 9,
                request_id: 17,
            },
            &mut write_jobs,
            &mut read_jobs,
            CmFileResponder {
                tx: &tx,
                conn_id: 43,
                cm_auth_token: "token",
            },
            false,
        )
        .await;
        assert_eq!(
            result,
            Err(CmEgressAdmissionError::Failed(
                CmEgressFailure::MessageCapacity
            ))
        );
        assert!(matches!(
            rx.recv().await,
            Some(CmEgressItem::Failed(CmEgressFailure::MessageCapacity))
        ));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn r_s11is_read_job_commits_only_after_initial_response_admission() {
        let (tx, mut rx) = cm_egress_channel_with_limits(CmEgressLimits {
            max_messages: 0,
            ..CM_EGRESS_LIMITS
        });
        let dir = std::env::temp_dir().join("rustdesk-r-s11is-read-job-admission");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("sample.txt"), b"sample").unwrap();
        let mut read_jobs = Vec::new();
        let result = start_read_job(
            dir.to_string_lossy().into_owned(),
            0,
            false,
            12,
            44,
            10,
            false,
            None,
            &mut read_jobs,
            CmFileResponder {
                tx: &tx,
                conn_id: 44,
                cm_auth_token: "token",
            },
        )
        .await;
        assert_eq!(
            result,
            Err(CmEgressAdmissionError::Failed(
                CmEgressFailure::MessageCapacity
            ))
        );
        assert!(read_jobs.is_empty());
        assert!(matches!(
            rx.recv().await,
            Some(CmEgressItem::Failed(CmEgressFailure::MessageCapacity))
        ));
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(not(any(target_os = "ios")))]
    fn cm_authority(valid: bool, file: bool) -> ipc::CmConnectionAuthority {
        ipc::CmConnectionAuthority {
            valid,
            file,
            clipboard: false,
        }
    }

    #[test]
    #[cfg(not(any(target_os = "ios")))]
    fn cm_file_authority_rejects_absent_and_unauthorized_login() {
        assert!(!CmFileAuthority::absent().allows_fs(true));
        assert!(!CmFileAuthority::from_login(
            1,
            false,
            ipc::CmAuthConnType::FileTransfer,
            true,
            cm_authority(true, true)
        )
        .allows_fs(true));
        assert!(!CmFileAuthority::from_login(
            0,
            true,
            ipc::CmAuthConnType::FileTransfer,
            true,
            cm_authority(true, true)
        )
        .allows_fs(true));
        assert!(!CmFileAuthority::from_login(
            1,
            true,
            ipc::CmAuthConnType::FileTransfer,
            false,
            cm_authority(true, true)
        )
        .allows_fs(true));
        assert!(!CmFileAuthority::from_login(
            1,
            true,
            ipc::CmAuthConnType::FileTransfer,
            true,
            cm_authority(false, true)
        )
        .allows_fs(true));
        assert!(!CmFileAuthority::from_login(
            1,
            true,
            ipc::CmAuthConnType::FileTransfer,
            true,
            cm_authority(true, false)
        )
        .allows_fs(true));
    }

    #[test]
    #[cfg(not(any(target_os = "ios")))]
    fn cm_file_authority_allows_only_authorized_file_capable_sessions() {
        assert!(CmFileAuthority::from_login(
            7,
            true,
            ipc::CmAuthConnType::FileTransfer,
            true,
            cm_authority(true, true)
        )
        .allows_fs(true));
        assert!(!CmFileAuthority::from_login(
            7,
            true,
            ipc::CmAuthConnType::Remote,
            true,
            cm_authority(true, true)
        )
        .allows_fs(true));
        assert!(!CmFileAuthority::from_login(
            7,
            true,
            ipc::CmAuthConnType::FileTransfer,
            true,
            cm_authority(true, true)
        )
        .allows_fs(false));
        assert!(!CmFileAuthority::from_login(
            7,
            true,
            ipc::CmAuthConnType::ViewCamera,
            true,
            cm_authority(true, true)
        )
        .allows_fs(true));
        assert!(!CmFileAuthority::from_login(
            7,
            true,
            ipc::CmAuthConnType::Terminal,
            true,
            cm_authority(true, true)
        )
        .allows_fs(true));
        assert!(!CmFileAuthority::from_login(
            7,
            true,
            ipc::CmAuthConnType::PortForward,
            true,
            cm_authority(true, true)
        )
        .allows_fs(true));
        assert!(!CmFileAuthority::from_login(
            7,
            true,
            ipc::CmAuthConnType::Remote,
            true,
            cm_authority(false, true)
        )
        .allows_fs(true));
    }

    #[test]
    #[cfg(not(any(target_os = "ios")))]
    fn cm_presentation_contract_omits_connection_only_permissions() {
        let login = Data::Login {
            id: 7,
            is_file_transfer: false,
            is_view_camera: false,
            is_terminal: false,
            only_shown: false,
            peer_id: "peer".to_owned(),
            name: "owner".to_owned(),
            authorized: true,
            connected_at: Some(hbb_common::connection_time::BootTime::now().unwrap()),
            port_forward: String::new(),
            conn_type: ipc::CmAuthConnType::Remote,
            keyboard: true,
            clipboard: true,
            audio: true,
            file: true,
            file_transfer_enabled: true,
            privacy_mode: true,
            cm_auth_token: "token".to_owned(),
        };
        let login_json = serde_json::to_value(login).unwrap();
        let login_payload = login_json
            .get("c")
            .and_then(serde_json::Value::as_object)
            .unwrap();
        assert_eq!(
            login_payload
                .get("keyboard")
                .and_then(serde_json::Value::as_bool),
            Some(true)
        );
        for key in ["restart", "recording", "block_input"] {
            assert!(
                !login_payload.contains_key(key),
                "CM login unexpectedly serialized {key}"
            );
        }
        assert!(!login_payload.contains_key("from_switch"));

        let (tx, _rx) = cm_egress_channel();
        let client = Client {
            id: 7,
            registry_generation: 1,
            authorized: true,
            disconnected: false,
            duration: CmConnectionDuration::Finished(Some(std::time::Duration::ZERO)),
            is_file_transfer: false,
            is_view_camera: false,
            is_terminal: false,
            only_shown: false,
            port_forward: String::new(),
            conn_type: ipc::CmAuthConnType::Remote,
            name: "owner".to_owned(),
            peer_id: "peer".to_owned(),
            keyboard: true,
            clipboard: true,
            audio: true,
            file: true,
            privacy_mode: true,
            in_voice_call: false,
            incoming_voice_call: false,
            voice_call_id: 0,
            last_voice_call_id: 0,
            source_generation: 0,
            cm_auth_token: "token".to_owned(),
            tx,
        };
        let client_json = serde_json::to_value(client).unwrap();
        let client_payload = client_json.as_object().unwrap();
        assert_eq!(
            client_payload
                .get("keyboard")
                .and_then(serde_json::Value::as_bool),
            Some(true)
        );
        assert_eq!(
            client_payload
                .get("conn_type")
                .and_then(|value| value.get("t"))
                .and_then(serde_json::Value::as_str),
            Some("Remote")
        );
        for key in ["restart", "recording", "block_input"] {
            assert!(
                !client_payload.contains_key(key),
                "CM client unexpectedly serialized {key}"
            );
        }
        assert!(!client_payload.contains_key("from_switch"));
        assert!(!client_payload.contains_key("cm_auth_token"));
    }

    #[cfg(not(any(target_os = "ios")))]
    fn registry_test_client(id: i32, peer_id: &str) -> Client {
        let (tx, _rx) = cm_egress_channel();
        Client {
            id,
            registry_generation: 0,
            authorized: true,
            disconnected: false,
            duration: CmConnectionDuration::Running(Some(hbb_common::connection_time::BootTime::now().unwrap())),
            is_file_transfer: false,
            is_view_camera: false,
            is_terminal: false,
            only_shown: false,
            port_forward: String::new(),
            conn_type: ipc::CmAuthConnType::Remote,
            name: "owner".to_owned(),
            peer_id: peer_id.to_owned(),
            keyboard: true,
            clipboard: true,
            audio: true,
            file: true,
            privacy_mode: true,
            in_voice_call: false,
            incoming_voice_call: false,
            voice_call_id: 0,
            last_voice_call_id: 0,
            source_generation: 0,
            cm_auth_token: format!("token-{peer_id}"),
            tx,
        }
    }

    #[test]
    #[cfg(not(any(target_os = "ios")))]
    fn cm_connection_duration_follows_registry_lifetime() {
        fn seconds(client: &Client) -> u64 {
            let encoded = serde_json::to_value(client).unwrap();
            assert!(encoded.get("duration").is_none());
            encoded["elapsed_seconds"].as_u64().unwrap()
        }

        let mut registry = CmClientRegistry::default();
        let mut waiting = registry_test_client(8, "waiting");
        waiting.authorized = false;
        let (waiting_owner, _) = registry.admit(&mut waiting, 1).unwrap();
        assert!(matches!(waiting.duration, CmConnectionDuration::Finished(_)));
        assert_eq!(seconds(&waiting), 0);
        assert!(registry.retire(waiting_owner, true));

        let mut first = registry_test_client(7, "first");
        let (first_owner, _) = registry.admit(&mut first, 1).unwrap();
        assert_eq!(seconds(&first), 0);
        let current = registry.current_mut(first_owner).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        assert!(seconds(current) >= 1);

        assert!(registry.retire(first_owner, false));
        let stopped = registry.current_mut(first_owner).unwrap().clone();
        assert!(stopped.disconnected);
        let final_duration = stopped.duration.elapsed();
        let final_seconds = seconds(&stopped);
        std::thread::sleep(std::time::Duration::from_millis(1100));
        assert!(registry.retire(first_owner, false));
        let current = registry.current_mut(first_owner).unwrap();
        assert_eq!(current.duration.elapsed(), final_duration);
        assert_eq!(seconds(current), final_seconds);
        assert_eq!(seconds(&stopped), final_seconds);

        let mut replacement = registry_test_client(7, "replacement");
        let (new_owner, _) = registry.admit(&mut replacement, 2).unwrap();
        assert_ne!(new_owner, first_owner);
        assert!(!registry.retire(first_owner, false));
        let current = registry.current_mut(new_owner).unwrap();
        assert!(!current.disconnected);
        assert!(matches!(current.duration, CmConnectionDuration::Running(_)));
        assert_eq!(seconds(current), 0);
        for start in [None, Some(serde_json::from_value(serde_json::json!(u64::MAX)).unwrap())] {
            current.duration = CmConnectionDuration::Running(start);
            assert!(serde_json::to_value(&*current).unwrap()["elapsed_seconds"].is_null());
            current.duration.finish();
            assert!(serde_json::to_value(&*current).unwrap()["elapsed_seconds"].is_null());
        }
        assert!(registry.retire(new_owner, true));
        assert!(registry.clients.is_empty());
        println!("CM_DURATION_NATIVE=pass pending=zero elapsed=boot-clock stop=frozen clone=preserved replacement=fresh stale=ignored unavailable=null registry=empty");
    }

    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cm_connection_duration_survives_process_and_admission_delay() {
        use hbb_common::anyhow::{anyhow, ensure};
        use tokio::io::{AsyncBufReadExt, BufReader};
        const CHILD_SOCKET: &str = "RUSTDESK_CM_DURATION_TEST_SOCKET";
        const ID: i32 = 2_000_300_117;
        const CASE: &str = "ui_cm_interface::tests::cm_connection_duration_survives_process_and_admission_delay";

        if let Some(path) = std::env::var_os(CHILD_SOCKET) {
            let io = tokio::net::UnixStream::connect(path).await.unwrap();
            let mut peer = ipc::ConnectionTmpl::new(io);
            peer.send(&cm_test_login(ID)).await.unwrap();
            println!("CM_DURATION_CHILD=login-sent");
            io::stdout().flush().unwrap();
            assert!(matches!(peer.next().await.unwrap(), Some(Data::CmReady)), "the login is not answered");
            assert!(matches!(peer.next().await.unwrap(), Some(Data::ChatMessage { text }) if text == "finish"));
            peer.send(&Data::Disconnected).await.unwrap();
            return;
        }

        let directory = CmFileTestDir::new("duration");
        let path = directory.join("cm.sock");
        let listener = tokio::net::UnixListener::bind(&path).unwrap();
        let mut child = tokio::process::Command::new(std::env::current_exe().unwrap())
            .args([CASE, "--exact", "--nocapture", "--test-threads=1"])
            .env(CHILD_SOCKET, &path)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::inherit())
            .kill_on_drop(true)
            .spawn().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
        let mut runner_task: Option<tokio::task::JoinHandle<()>> = None;
        let ui = CmTaskOwnerTestUi::default();
        let outcome = tokio::time::timeout(std::time::Duration::from_secs(8), async {
            let (runner_io, _) = listener.accept().await?;
            loop {
                let line = output.next_line().await?.ok_or_else(|| anyhow!("clock child exited before sending login"))?;
                if line.ends_with("CM_DURATION_CHILD=login-sent") { break; }
            }
            // The serialized Login is already queued by a separate process.
            tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
            let (tx, rx) = cm_egress_channel();
            let mut runner = IpcTaskRunner {
                stream: ipc::ConnectionTmpl::new(runner_io),
                cm: ConnectionManager::new(ui.clone(), 0),
                tx: tx.clone(), rx, close: true, conn_id: 0, client_owner: None,
                file_authority: CmFileAuthority::absent(),
                cm_auth_token: String::new(),
            };
            runner_task = Some(tokio::spawn(async move {
                runner.run_with_authority_validator(
                    |_, _, _| async { Ok(ipc::CmConnectionAuthority { valid: true, file: false, clipboard: false }) },
                    || false,
                ).await;
            }));
            while !ui.added.load(Ordering::Acquire) {
                tokio::task::yield_now().await;
            }
            {
                let registry = CLIENTS.read().unwrap();
                let client = registry.clients.get(&ID).ok_or_else(|| anyhow!("CM did not retain admitted client"))?;
                let value = serde_json::to_value(client)?;
                ensure!(value["elapsed_seconds"].as_u64().filter(|value| *value >= 1).is_some(), "CM lost time before admission");
            }
            tx.send(Data::ChatMessage { text: "finish".to_owned() }).map_err(|error| anyhow!("{error}"))?;
            while output.next_line().await?.is_some() {}
            ensure!(child.wait().await?.success(), "clock child failed");
            runner_task.as_mut().ok_or_else(|| anyhow!("CM runner disappeared"))?.await?;
            runner_task = None;
            let frozen = {
                let registry = CLIENTS.read().unwrap();
                let client = registry.clients.get(&ID).ok_or_else(|| anyhow!("CM lost disconnected history"))?;
                ensure!(client.disconnected, "CM did not observe disconnect");
                client.duration.elapsed().ok_or_else(|| anyhow!("final duration unavailable"))?
            };
            tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
            ensure!(CLIENTS.read().unwrap().clients.get(&ID).and_then(|client| client.duration.elapsed()) == Some(frozen), "disconnected duration advanced");
            Ok::<(), hbb_common::anyhow::Error>(())
        }).await;
        if child.try_wait().unwrap().is_none() {
            child.start_kill().unwrap();
            child.wait().await.unwrap();
        }
        if let Some(task) = runner_task {
            task.abort();
            assert!(task.await.unwrap_err().is_cancelled());
        }
        if let Some(client) = CLIENTS.write().unwrap().clients.remove(&ID) {
            assert!(client.disconnected || outcome.is_err() || outcome.as_ref().unwrap().is_err());
        }
        drop(listener);
        outcome.expect("two-process CM duration scenario timed out").unwrap();
        println!("CM_DURATION_PROCESS=pass sender=child receiver=production-ipc queued_delay_ms=1100 origin=preserved stop=frozen child=joined runner=joined authority=fixture");
    }

    #[test]
    #[cfg(not(any(target_os = "ios")))]
    fn r_s11iu_stale_owner_cannot_mutate_or_retire_a_reused_client_id() {
        let mut registry = CmClientRegistry::default();
        let mut first = registry_test_client(7, "first");
        let (first_owner, replaced) = registry.admit(&mut first, 11).unwrap();
        assert!(replaced.is_none());

        let mut second = registry_test_client(7, "second");
        let (second_owner, replaced) = registry.admit(&mut second, 12).unwrap();
        assert_eq!(
            replaced.map(|client| client.peer_id),
            Some("first".to_owned())
        );
        assert_ne!(first_owner, second_owner);
        assert!(!registry.retire(first_owner, true));
        assert!(registry.current_mut(first_owner).is_none());

        let current = registry.current_mut(second_owner).unwrap();
        current.in_voice_call = true;
        assert!(registry
            .clients
            .get(&second_owner.id)
            .map(|client| client.in_voice_call)
            .unwrap_or(false));
        assert!(registry.retire(second_owner, true));
        assert!(registry.clients.is_empty());
    }

    #[test]
    #[cfg(not(any(target_os = "ios")))]
    fn r_s11iu_registry_rejects_stale_and_same_source_active_collisions() {
        let mut registry = CmClientRegistry::default();
        let mut current = registry_test_client(7, "current");
        let (owner, _) = registry.admit(&mut current, 12).unwrap();
        let generation = registry.generation;

        let mut stale = registry_test_client(7, "stale");
        assert!(matches!(
            registry.admit(&mut stale, 11),
            Err(CmClientAdmissionError::StaleSourceGeneration)
        ));
        let mut duplicate = registry_test_client(7, "duplicate");
        assert!(matches!(
            registry.admit(&mut duplicate, 12),
            Err(CmClientAdmissionError::ActiveIdCollision)
        ));
        let mut missing_token = registry_test_client(8, "missing-token");
        missing_token.cm_auth_token.clear();
        assert!(matches!(
            registry.admit(&mut missing_token, 12),
            Err(CmClientAdmissionError::MissingAuthorityToken)
        ));
        assert_eq!(registry.generation, generation);
        assert!(registry.is_current(owner));
    }

    #[test]
    #[cfg(not(any(target_os = "ios")))]
    fn r_s11iu_disconnected_owner_can_be_replaced_but_cannot_retire_replacement() {
        let mut registry = CmClientRegistry::default();
        let mut first = registry_test_client(7, "peer");
        let (first_owner, _) = registry.admit(&mut first, 12).unwrap();
        assert!(registry.retire(first_owner, false));

        let mut replacement = registry_test_client(7, "peer");
        let (replacement_owner, replaced) = registry.admit(&mut replacement, 12).unwrap();
        assert!(replaced.is_none());
        assert!(!registry.retire(first_owner, true));
        assert!(registry.is_current(replacement_owner));
    }

    #[test]
    #[cfg(not(any(target_os = "ios")))]
    fn r_s11iu_generation_exhaustion_does_not_commit_a_client() {
        let mut registry = CmClientRegistry {
            clients: HashMap::new(),
            generation: i64::MAX,
            in_flight_file_operations: HashMap::new(),
            pending_admissions: HashMap::new(),
        };
        let mut client = registry_test_client(7, "peer");
        assert!(matches!(
            registry.admit(&mut client, 12),
            Err(CmClientAdmissionError::GenerationExhausted)
        ));
        assert!(registry.clients.is_empty());
        assert_eq!(client.registry_generation, 0);
    }

    #[tokio::test]
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    async fn a_process_without_a_window_tells_its_session_about_the_files() {
        let id = 2_000_200_013;
        for tells_session in [true, false] {
            let (tx, mut session) = cm_egress_channel();
            let owner = {
                let mut client = registry_test_client(id, "files");
                client.tx = tx;
                CLIENTS.write().unwrap().admit(&mut client, 73).unwrap().0
            };
            let manager = ConnectionManager::new(NoUiCmHandler { tells_session }, 0);
            assert!(manager.file_transfer_log(owner, "transfer", "half"));
            let told = tokio::time::timeout(std::time::Duration::from_millis(100), session.recv()).await;
            let expected = tells_session.then(|| ("transfer".to_owned(), "half".to_owned()));
            let told = told.ok().flatten().map(|item| match item {
                CmEgressItem::Data(Data::FileTransferLog(log)) => log,
                _ => panic!("something else"),
            });
            assert_eq!(told, expected);
            CLIENTS.write().unwrap().clients.remove(&id);
        }
    }

    #[test]
    #[cfg(not(any(target_os = "ios")))]
    fn r_s11iu_file_log_publication_requires_exact_current_owner() {
        let id = 2_000_200_001;
        let ui = CmTaskOwnerTestUi::default();
        let manager = ConnectionManager::new(ui.clone(), 0);
        let predecessor_owner = {
            let mut registry = CLIENTS.write().unwrap();
            assert!(registry.clients.remove(&id).is_none());
            let mut predecessor = registry_test_client(id, "file-log-predecessor");
            registry.admit(&mut predecessor, 71).unwrap().0
        };
        assert!(manager.file_transfer_log(
            predecessor_owner,
            "transfer",
            "predecessor"
        ));

        let successor_owner = {
            let mut registry = CLIENTS.write().unwrap();
            let mut successor = registry_test_client(id, "file-log-successor");
            registry.admit(&mut successor, 72).unwrap().0
        };
        assert!(!manager.file_transfer_log(predecessor_owner, "transfer", "stale"));
        assert!(!manager.file_transfer_log(successor_owner, "unknown", "invalid"));
        assert!(manager.file_transfer_log(successor_owner, "rename", "successor"));

        assert_eq!(
            lock_cm_egress_test(&ui.file_logs).as_slice(),
            &[
                (
                    id,
                    predecessor_owner.generation,
                    "transfer".to_owned(),
                    "predecessor".to_owned(),
                ),
                (
                    id,
                    successor_owner.generation,
                    "rename".to_owned(),
                    "successor".to_owned(),
                ),
            ]
        );
        assert!(CLIENTS
            .write()
            .unwrap()
            .retire(successor_owner, true));
    }

    #[test]
    #[cfg(not(any(target_os = "ios")))]
    fn read_all_files_success() {
        let rt = Runtime::new().unwrap();
        rt.block_on(async {
            let (tx, mut rx) = cm_egress_channel();
            let dir = std::env::temp_dir().join("rustdesk_read_all_test");
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("test.txt"), b"hello").unwrap();

            let path_str = dir.to_string_lossy().to_string();
            super::read_all_files(
                path_str,
                false,
                false,
                1,
                2,
                CmFileResponder {
                    tx: &tx,
                    conn_id: 7,
                    cm_auth_token: "token",
                },
            )
            .await
            .unwrap();

            match rx.recv().await.unwrap() {
                CmEgressItem::Data(Data::CmFileResponse(response)) => match *response.response {
                    ipc::CmFileResponseKind::AllFiles { request_id, result } => {
                        assert_eq!(request_id, 2);
                        assert!(!result.unwrap().entries.is_empty());
                    }
                    _ => panic!("unexpected CM file response"),
                },
                _ => panic!("unexpected data"),
            }
            let _ = fs::remove_dir_all(&dir);
        });
    }

    #[test]
    #[cfg(not(any(target_os = "ios")))]
    fn read_dir_success() {
        let rt = Runtime::new().unwrap();
        rt.block_on(async {
            let (tx, mut rx) = cm_egress_channel();
            let dir = std::env::temp_dir().join("rustdesk_read_dir_test");
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();

            super::read_dir(
                &dir.to_string_lossy(),
                false,
                3,
                CmFileResponder {
                    tx: &tx,
                    conn_id: 7,
                    cm_auth_token: "token",
                },
            )
            .await
            .unwrap();

            match rx.recv().await.unwrap() {
                CmEgressItem::Data(Data::CmFileResponse(response)) => match *response.response {
                    ipc::CmFileResponseKind::ReadDirectory {
                        request_id,
                        path,
                        result,
                    } => {
                        assert_eq!(request_id, 3);
                        assert_eq!(path, dir.to_string_lossy());
                        assert!(result.unwrap().path.contains("rustdesk_read_dir_test"));
                    }
                    _ => panic!("unexpected CM file response"),
                },
                _ => panic!("unexpected data"),
            }
            let _ = fs::remove_dir_all(&dir);
        });
    }

    /// Tests that symlink creation works on this platform.
    /// This is a helper to verify the test environment supports symlinks.
    #[test]
    #[cfg(not(any(target_os = "ios")))]
    fn test_symlink_creation_works() {
        let base_dir = std::env::temp_dir().join("rustdesk_symlink_test");
        let _ = fs::remove_dir_all(&base_dir);
        fs::create_dir_all(&base_dir).unwrap();

        // Create target file in a subdirectory
        let target_dir = base_dir.join("target_dir");
        fs::create_dir_all(&target_dir).unwrap();
        let target_file = target_dir.join("target.txt");
        fs::write(&target_file, b"content").unwrap();

        // Create symlink in a different directory
        let link_dir = base_dir.join("link_dir");
        fs::create_dir_all(&link_dir).unwrap();
        let link_path = link_dir.join("link.txt");

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            if symlink(&target_file, &link_path).is_err() {
                let _ = fs::remove_dir_all(&base_dir);
                return;
            }
        }

        #[cfg(windows)]
        {
            use std::os::windows::fs::symlink_file;
            if symlink_file(&target_file, &link_path).is_err() {
                // Skip if no permission (needs admin or dev mode on Windows)
                let _ = fs::remove_dir_all(&base_dir);
                return;
            }
        }

        let _ = fs::remove_dir_all(&base_dir);
    }
}
