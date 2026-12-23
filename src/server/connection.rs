use super::{input_service::*, *};
#[cfg(feature = "unix-file-copy-paste")]
use crate::clipboard::try_empty_clipboard_files;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use crate::clipboard::{ClipboardSide, ClipboardWriteOwner};
#[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
use crate::clipboard_file::*;
use crate::clipboard::{gate::Gate, wire};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use crate::clipboard::age;
use crate::input::{MOUSE_TYPE_MASK, MOUSE_TYPE_TRACKPAD, MOUSE_TYPE_WHEEL};
#[cfg(target_os = "linux")]
use crate::platform::{linux::own_child::OwnChild, linux_desktop_manager};
#[cfg(any(target_os = "windows", target_os = "linux"))]
use crate::platform::WallPaperRemover;
// R-X9 (slices 2-4): the `portable_service::client as portable_client` import is excised
// with the portable run-mode (the CM RequestStart->start_portable_service trigger and the
// portable_check running-state probe are removed below).
#[cfg(windows)]
use crate::virtual_display_manager;
use crate::{
    client::{
        native_opus_format_admission, native_opus_format_key, native_opus_format_within_limit,
        new_voice_call_close, new_voice_call_response, start_audio_thread,
        AudioFormatAdmission, AudioFrameAdmission, NativeOpusFormatAdmission, OwnedMediaThread,
    },
    display_service, ipc, privacy_mode, video_service, VERSION,
};
#[cfg(any(target_os = "android", target_os = "ios"))]
use crate::common::DEVICE_NAME;
#[cfg(target_os = "android")]
use crate::flutter::connection_manager::run_channel;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use hbb_common::anyhow::anyhow;
use hbb_common::tokio::sync::oneshot;
use super::frame_pacer::Opening;
mod latency_probe;
use latency_probe::LatencyProbe;
mod old_viewer;
mod wake;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod administrator_files;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use administrator_files::AdministratorFiles;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod cm_backlog;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use cm_backlog::CmBacklog;
mod cm_outbox;
use cm_outbox::CmOutbox;
#[cfg(any(windows, test))]
mod after_picture;
#[cfg(windows)]
use after_picture::AfterPicture;
#[cfg(any(target_os = "windows", all(test, feature = "unix-file-copy-paste")))]
mod viewer_files;
#[cfg(target_os = "windows")]
use viewer_files::ViewerFiles;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod paste_hold;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use paste_hold::PasteHold;
#[cfg(all(test, target_os = "linux"))]
mod idle_timeout_tests;
#[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
mod session_type_tests;
#[cfg(any(target_os = "android", test))]
mod phone_files;
#[cfg(any(target_os = "android", test))]
mod held_modifiers;
#[cfg(target_os = "android")]
use held_modifiers::hold_modifiers;
mod host_end;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(super) use host_end::settled_password;
use host_end::{HostEnd, HostEndRequest, HostEndRequests, HostEndWatch};
mod session_place;
use session_place::SessionPlace;
#[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
mod host_end_tests;
#[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
mod peer_display_tests;
#[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
mod session_place_tests;
#[cfg(all(test, target_os = "linux"))]
mod tunnel_tests;
#[cfg(test)]
mod wake_tests;
#[cfg(all(test, target_os = "linux"))]
mod voice_call_tests;
#[cfg(all(test, target_os = "linux", feature = "unix-file-copy-paste"))]
mod first_clip_tests;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod last_remote;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod resolution_work;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use resolution_work::ResolutionWork;
mod video_delivery;
use video_delivery::VideoDelivery;
mod video_peer;
use video_peer::VideoPeer;
use hbb_common::{
    config::{self, keys, Config},
    fs::{self, can_enable_overwrite_detection, JobType},
    path_style::PathStyle,
    futures::{
        future::{BoxFuture, OptionFuture},
        stream::FuturesUnordered,
        FutureExt, SinkExt, StreamExt,
    },
    get_time, get_version_number,
    message_proto::{option_message::BoolOption, permission_info::Permission},
    sleep, timeout,
    tokio::{
        net::TcpStream,
        sync::mpsc,
        time::{self, Duration, Instant},
    },
    tokio_util::codec::{BytesCodec, Framed},
    VIDEO_FRAME_RECEIPT_VERSION,
};
#[cfg(target_os = "android")]
use scrap::android::{
    call_main_service_has_file_access_for_generation, call_main_service_key_event_for_generation,
    call_main_service_pointer_input_for_generation,
};
use scrap::camera;
use serde_derive::Serialize;
use serde_json::{json, value::Value};
#[cfg(any(not(any(target_os = "android", target_os = "ios")), test))]
use std::sync::{atomic::AtomicUsize, mpsc as std_mpsc};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fmt,
    num::NonZeroI64,
    path::PathBuf,
    sync::{
        atomic::{AtomicU32, AtomicU64, Ordering},
        Condvar, Mutex as StdMutex, OnceLock,
    },
};
// R-F1/R-D6/R-S5/R-A9: port-forward/RDP relay tuning. The R-T3 writer-task refactor removed the old
// SEND_TIMEOUT_*/H1 consts, so the sealed tunnel loop carries its own. SEND bounds a write to the
// LOCAL target socket (a stuck local service must not stall the relay); IDLE tears down a silent
// tunnel (mirrors upstream H1 = 1 h). The relay rides the KEYED session stream — send_bytes SEALS,
// next() decrypts — and NEVER set_raw's (R-A3), so every byte on the wire is ciphertext (R-A9).
const PORT_FORWARD_SEND_TIMEOUT: u64 = 120_000;
const PORT_FORWARD_IDLE_TIMEOUT: Duration = Duration::from_secs(3600);
const MAX_PEER_DISPLAY_DIMENSION: i32 = 16_384;
const MAX_PEER_CAPTURE_DISPLAY_ENTRIES: usize = 32;
const DISPLAY_CONTROL_LOG_INTERVAL: Duration = Duration::from_secs(5);
const MAX_CM_FILE_ERROR_BYTES: usize = 4096;
const MAX_PENDING_CM_FILE_REQUESTS: usize = 32;
const CM_COMMAND_QUEUE_CAPACITY: usize = 2;
const CM_COMMAND_QUEUE_SEND_TIMEOUT: Duration = Duration::from_secs(5);
const CM_QUEUE_CLOSED: &str = "connection-manager command queue is closed";
const CM_IPC_COMMAND_SEND_TIMEOUT_MS: u64 = 5_000;
const CM_OWNER_TERMINAL_DRAIN_TIMEOUT: Duration = Duration::from_secs(6);
const MAX_PENDING_CONTROLLED_FILE_WRITES: usize = 256;
const MAX_PENDING_CONTROLLED_FILE_WRITE_BYTES: usize = hbb_common::cpace::MAX_SESSION_PACKET * 2;
const CONTROLLED_FILE_WRITE_TIMEOUT: Duration = Duration::from_secs(30);
const INPUT_QUEUE_CAPACITY: usize = 256;
const INPUT_QUEUE_MAX_BYTES: usize = 256 * 1024;
const INPUT_EVENT_MAX_BYTES: usize = 4 * 1024;
const INPUT_KEY_SEQUENCE_MAX_BYTES: usize = 1024;
const INPUT_MODIFIER_MAX_ENTRIES: usize = 16;
const INPUT_SCROLL_MAX_DELTA: i32 = 64;

fn capture_display_has_exactly_one_operation(displays: &CaptureDisplays) -> bool {
    usize::from(!displays.add.is_empty())
        + usize::from(!displays.sub.is_empty())
        + usize::from(!displays.set.is_empty())
        == 1
}

fn switch_display_resolution_is_well_formed(width: i32, height: i32) -> bool {
    (width == 0 && height == 0)
        || (width > 0
            && height > 0
            && width <= MAX_PEER_DISPLAY_DIMENSION
            && height <= MAX_PEER_DISPLAY_DIMENSION)
}

#[derive(Default)]
struct DisplayControlRejectLog {
    last_log_at: Option<Instant>,
    suppressed: u64,
}

impl DisplayControlRejectLog {
    fn on_reject(&mut self) -> Option<u64> {
        let now = Instant::now();
        if let Some(last) = self.last_log_at {
            if now.saturating_duration_since(last) < DISPLAY_CONTROL_LOG_INTERVAL {
                self.suppressed += 1;
                return None;
            }
        }
        self.last_log_at = Some(now);
        Some(std::mem::take(&mut self.suppressed))
    }
}

#[derive(Debug)]
enum CmReadPhase {
    Initializing,
    Reading { file_num: i32 },
    AwaitingPeerConfirm { file_num: i32 },
}

#[derive(Debug)]
struct CmReadAuthority {
    generation: u64,
    phase: CmReadPhase,
    path: String,
    first_file_num: i32,
    // How many files the lists have had so far, and whether another list follows.
    file_count: Option<usize>,
    list_goes_on: bool,
    /// Files are announced before their turn. Then some can be left out without a word.
    ahead: bool,
}

impl CmReadAuthority {
    /// Admits the first list of this job or the next one.
    fn admit_list(&mut self, list: &FileDirectory) -> bool {
        let first = usize::try_from(list.piece.first).ok();
        let continues = match (&self.phase, self.file_count) {
            (CmReadPhase::Initializing, None) => true,
            // All files before it are done with.
            (CmReadPhase::Reading { file_num }, Some(count)) => self.list_goes_on && first == Some(count)
                && usize::try_from(*file_num).map_or(false, |file_num| file_num == count || file_num + 1 == count
                    || self.ahead && file_num < count),
            _ => false,
        };
        let Some(count) = first.and_then(|first| first.checked_add(list.entries.len())) else { return false };
        if !continues || list.path != self.path || usize::try_from(self.first_file_num).map_or(true, |file| file > count) {
            return false;
        }
        self.file_count = Some(count);
        self.list_goes_on = list.piece.more;
        true
    }
}

#[derive(Debug)]
enum CmWritePhase {
    Active,
    Cancelling {
        pending_peer_error: Option<(i32, String)>,
    },
    CheckingDigest {
        request_id: u64,
        file_num: i32,
    },
    AwaitingPeerConfirm {
        file_num: i32,
    },
    Finalizing {
        file_num: i32,
        peer_error: Option<String>,
    },
}

#[derive(Debug)]
struct CmWriteAuthority {
    generation: u64,
    phase: CmWritePhase,
}

#[derive(Debug)]
enum CmFileRequestAuthority {
    ReadDirectory {
        id: i32,
        path: String,
    },
    ReadEmptyDirectories {
        path: String,
    },
    AllFiles {
        id: i32,
        path: String,
    },
    Operation {
        id: i32,
        file_num: i32,
        operation: ipc::CmFileOperation,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ControlledFileWriteKind {
    Response,
    TransferData,
    /// A step of a file that the connection manager reads. It hears when the line has taken it.
    ManagerRead { generation: u64 },
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ControlledFileWriteContext {
    job_id: Option<i32>,
    file_num: i32,
    operation: &'static str,
    kind: ControlledFileWriteKind,
}

impl ControlledFileWriteContext {
    fn response(job_id: Option<i32>, file_num: i32, operation: &'static str) -> Self {
        Self {
            job_id,
            file_num,
            operation,
            kind: ControlledFileWriteKind::Response,
        }
    }

    fn transfer_data(job_id: Option<i32>, file_num: i32) -> Self {
        Self {
            job_id,
            file_num,
            operation: "controlled file transfer data",
            kind: ControlledFileWriteKind::TransferData,
        }
    }
}

#[derive(Clone, Copy)]
struct ControlledFileWriteLimits {
    count: usize,
    bytes: usize,
    timeout: Duration,
}

const CONTROLLED_FILE_WRITE_LIMITS: ControlledFileWriteLimits = ControlledFileWriteLimits {
    count: MAX_PENDING_CONTROLLED_FILE_WRITES,
    bytes: MAX_PENDING_CONTROLLED_FILE_WRITE_BYTES,
    timeout: CONTROLLED_FILE_WRITE_TIMEOUT,
};

#[derive(Debug)]
struct ControlledFileWriteReservation {
    id: u64,
}

struct ControlledFileWriteCompletion {
    context: Option<ControlledFileWriteContext>,
    result: Result<(), String>,
}

struct ControlledFileWriteTracker {
    next_id: u64,
    pending_bytes: usize,
    limits: ControlledFileWriteLimits,
    contexts: HashMap<u64, (ControlledFileWriteContext, usize)>,
    completions: FuturesUnordered<BoxFuture<'static, (u64, Result<(), String>)>>,
}

impl ControlledFileWriteTracker {
    fn new() -> Self {
        Self::with_limits(CONTROLLED_FILE_WRITE_LIMITS)
    }

    fn with_limits(limits: ControlledFileWriteLimits) -> Self {
        Self {
            next_id: 0,
            pending_bytes: 0,
            limits,
            contexts: HashMap::new(),
            completions: FuturesUnordered::new(),
        }
    }

    fn reserve(
        &mut self,
        context: ControlledFileWriteContext,
        bytes: usize,
    ) -> Result<ControlledFileWriteReservation, String> {
        if self.contexts.len() >= self.limits.count {
            return Err(format!(
                "controlled file writer completion capacity reached (limit {})",
                self.limits.count
            ));
        }
        let pending_bytes = self
            .pending_bytes
            .checked_add(bytes)
            .ok_or_else(|| "controlled file writer byte accounting overflowed".to_owned())?;
        if pending_bytes > self.limits.bytes {
            return Err(format!(
                "controlled file writer byte capacity reached ({} pending + {} bytes; limit {})",
                self.pending_bytes, bytes, self.limits.bytes
            ));
        }
        let id = self
            .next_id
            .checked_add(1)
            .ok_or_else(|| "controlled file writer completion sequence exhausted".to_owned())?;
        if self.contexts.contains_key(&id) {
            return Err("controlled file writer completion identity was reused".to_owned());
        }
        self.next_id = id;
        self.pending_bytes = pending_bytes;
        self.contexts.insert(id, (context, bytes));
        Ok(ControlledFileWriteReservation { id })
    }

    fn attach(
        &mut self,
        reservation: ControlledFileWriteReservation,
        receipt: hbb_common::tcp::WriterReceipt,
    ) -> Result<(), String> {
        if !self.contexts.contains_key(&reservation.id) {
            return Err("controlled file writer reservation was lost before attachment".to_owned());
        }
        let id = reservation.id;
        let timeout = self.limits.timeout;
        self.completions.push(
            async move {
                let result = match time::timeout(timeout, receipt).await {
                    Ok(Ok(Ok(()))) => Ok(()),
                    Ok(Ok(Err(err))) => Err(format!("transport writer failed: {err}")),
                    Ok(Err(_)) => {
                        Err("transport writer retired before exact completion".to_owned())
                    }
                    Err(_) => Err("transport writer completion timed out".to_owned()),
                };
                (id, result)
            }
            .boxed(),
        );
        Ok(())
    }

    fn cancel(
        &mut self,
        reservation: ControlledFileWriteReservation,
    ) -> Result<Option<ControlledFileWriteContext>, String> {
        let Some((context, bytes)) = self.contexts.remove(&reservation.id) else {
            return Ok(None);
        };
        self.pending_bytes = self
            .pending_bytes
            .checked_sub(bytes)
            .ok_or_else(|| "controlled file writer byte accounting underflowed".to_owned())?;
        Ok(Some(context))
    }

    fn is_empty(&self) -> bool {
        self.contexts.is_empty()
    }

    fn has_transfer_data(&self) -> bool {
        self.contexts
            .values()
            .any(|(context, _)| context.kind == ControlledFileWriteKind::TransferData)
    }

    async fn next(&mut self) -> Option<ControlledFileWriteCompletion> {
        let (id, mut result) = self.completions.next().await?;
        let context = match self.contexts.remove(&id) {
            Some((context, bytes)) => {
                match self.pending_bytes.checked_sub(bytes) {
                    Some(pending_bytes) => self.pending_bytes = pending_bytes,
                    None => {
                        self.pending_bytes = 0;
                        result =
                            Err("controlled file writer byte accounting underflowed".to_owned());
                    }
                }
                Some(context)
            }
            None => {
                result =
                    Err("controlled file writer completion identity was not pending".to_owned());
                None
            }
        };
        Some(ControlledFileWriteCompletion { context, result })
    }

    fn retire(&mut self) -> Vec<ControlledFileWriteContext> {
        self.completions = FuturesUnordered::new();
        self.pending_bytes = 0;
        self.contexts
            .drain()
            .map(|(_, (context, _))| context)
            .collect()
    }
}

fn controlled_file_response_context(message: &Message) -> Option<ControlledFileWriteContext> {
    let Some(message::Union::FileResponse(response)) = message.union.as_ref() else {
        return None;
    };
    Some(match response.union.as_ref() {
        Some(file_response::Union::Dir(value)) => {
            ControlledFileWriteContext::response(Some(value.id), -1, "file directory response")
        }
        Some(file_response::Union::Block(value)) => ControlledFileWriteContext::response(
            Some(value.id),
            value.file_num,
            "file block response",
        ),
        Some(file_response::Union::Error(value)) => ControlledFileWriteContext::response(
            Some(value.id),
            value.file_num,
            "file error response",
        ),
        Some(file_response::Union::Done(value)) => ControlledFileWriteContext::response(
            Some(value.id),
            value.file_num,
            "file completion response",
        ),
        Some(file_response::Union::Digest(value)) => ControlledFileWriteContext::response(
            Some(value.id),
            value.file_num,
            "file digest response",
        ),
        Some(file_response::Union::EmptyDirs(_)) => {
            ControlledFileWriteContext::response(None, -1, "empty-directory response")
        }
        Some(file_response::Union::Ahead(value)) => {
            let first = value.files.first().map_or(-1, |file| file.file_num);
            ControlledFileWriteContext::response(Some(value.id), first, "file announcement")
        }
        Some(file_response::Union::Start(value)) =>
            ControlledFileWriteContext::response(Some(value.id), value.file_num, "file start response"),
        Some(file_response::Union::Bundle(value)) => {
            let first = value.files.first().copied().unwrap_or(-1);
            ControlledFileWriteContext::response(Some(value.id), first, "file bundle response")
        }
        Some(_) => ControlledFileWriteContext::response(None, -1, "unknown file response"),
        None => ControlledFileWriteContext::response(None, -1, "empty file response"),
    })
}

async fn enqueue_controlled_file_message(
    file_writes: &mut ControlledFileWriteTracker,
    stream: &mut super::Stream,
    message: &Message,
    context: ControlledFileWriteContext,
) -> Result<(), String> {
    let payload_bytes = usize::try_from(message.compute_size())
        .map_err(|_| "controlled file message size does not fit usize".to_owned())?;
    let retained_bytes = payload_bytes
        .checked_add(hbb_common::sodiumoxide::crypto::secretbox::MACBYTES)
        .ok_or_else(|| "controlled file message size accounting overflowed".to_owned())?;
    let reservation = file_writes.reserve(context, retained_bytes)?;
    let receipt = match stream.send_with_receipt(message).await {
        Ok(receipt) => receipt,
        Err(err) => {
            let cancel_result = file_writes.cancel(reservation);
            return match cancel_result {
                Ok(_) => Err(format!(
                    "failed to admit controlled file message to transport writer: {err}"
                )),
                Err(cancel_err) => Err(format!(
                    "failed to admit controlled file message to transport writer: {err}; {cancel_err}"
                )),
            };
        }
    };
    file_writes.attach(reservation, receipt)
}

async fn enqueue_controlled_file_transfer_step(
    file_writes: &mut ControlledFileWriteTracker,
    read_jobs: &mut Vec<fs::TransferJob>,
    stream: &mut super::Stream,
    context: ControlledFileWriteContext,
) -> Result<String, String> {
    let reservation = file_writes.reserve(context, hbb_common::cpace::MAX_SESSION_PACKET)?;
    let (log, receipt) = match fs::handle_read_jobs(read_jobs, stream).await {
        Ok(result) => result,
        Err(err) => {
            let cancel_result = file_writes.cancel(reservation);
            return match cancel_result {
                Ok(_) => Err(err.to_string()),
                Err(cancel_err) => Err(format!(
                    "controlled file transfer producer failed: {err}; {cancel_err}"
                )),
            };
        }
    };
    let Some(receipt) = receipt else {
        return match file_writes.cancel(reservation) {
            Ok(Some(_)) => Ok(log),
            Ok(None) => {
                Err("controlled file writer reservation disappeared before cancellation".to_owned())
            }
            Err(err) => Err(err),
        };
    };
    file_writes.attach(reservation, receipt)?;
    Ok(log)
}

static NEXT_AUTHED_CONN_GENERATION: AtomicU64 = AtomicU64::new(1);

fn next_authed_conn_generation() -> ResultType<u64> {
    NEXT_AUTHED_CONN_GENERATION
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |generation| {
            generation.checked_add(1)
        })
        .map_err(|_| {
            hbb_common::anyhow::anyhow!("authenticated connection generation exhausted")
        })
}

#[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
pub(crate) fn close_connection_admission() {
    last_remote::close();
}

#[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
pub(crate) fn retire_connection_workers() -> ResultType<()> {
    let mut failures = Vec::new();
    if last_remote::join_worker().is_err() {
        failures.push("final-Remote cleanup worker panicked during retirement");
    }
    if let Some(wakelock) = WAKELOCK_WORKER.get() {
        wakelock.sender.close();
        let worker = wakelock.worker.lock().unwrap().take();
        if let Some(worker) = worker {
            if worker.join().is_err() {
                failures.push("wakelock worker panicked during retirement");
            }
        }
    }
    if !failures.is_empty() {
        bail!(failures.join("; "));
    }
    Ok(())
}

pub(crate) fn final_remote_cleanup_is_drained() -> bool {
    #[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
    return last_remote::is_drained();
    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    true
}

#[cfg(test)]
mod authed_conn_registry_tests {
    use super::{
        ensure_authed_conn_registry_admission, mark_exact_authed_conn_retiring,
        publish_exact_authed_conn, remove_exact_authed_conn, AuthConnType, AuthedConn,
        SessionKey,
    };

    fn registry_entry(conn_id: i32, registry_generation: u64) -> AuthedConn {
        AuthedConn {
            conn_id,
            conn_type: AuthConnType::Remote,
            session_key: SessionKey {
                peer_id: "peer".to_owned(),
                name: "owner".to_owned(),
                session_id: 1,
            },
            host_end: hbb_common::tokio::sync::watch::channel(None).0,
            registry_generation,
            published: true,
            retiring: false,
            silent: None,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            cm_auth_token: "token".to_owned(),
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            cm_file: false,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            cm_clipboard: true,
        }
    }

    #[test]
    fn r_s11iu_authenticated_registry_refuses_id_overlap_and_stale_removal() {
        let mut registry = vec![registry_entry(7, 11)];

        assert!(ensure_authed_conn_registry_admission(&registry, 0).is_err());
        assert!(ensure_authed_conn_registry_admission(&registry, 7).is_err());
        assert!(ensure_authed_conn_registry_admission(&registry, 8).is_ok());
        assert!(!remove_exact_authed_conn(&mut registry, 7, 12));
        assert_eq!(registry[0].registry_generation, 11);
        assert!(mark_exact_authed_conn_retiring(&mut registry, 7, 11));
        assert!(!registry[0].is_live());
        assert!(remove_exact_authed_conn(&mut registry, 7, 11));
        assert!(registry.is_empty());

        let mut reservation = registry_entry(8, 12);
        reservation.published = false;
        registry.push(reservation);
        assert!(!registry[0].is_live());
        assert!(ensure_authed_conn_registry_admission(&registry, 8).is_err());
        assert!(!publish_exact_authed_conn(&mut registry, 8, 13));
        assert!(publish_exact_authed_conn(&mut registry, 8, 12));
        assert!(registry[0].is_live());
        assert!(!publish_exact_authed_conn(&mut registry, 8, 12));
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct WakelockSnapshot {
    connection_count: usize,
    remote_count: usize,
}

struct WakelockSnapshotState {
    snapshot: WakelockSnapshot,
    pending: bool,
    publisher_alive: bool,
    receiver_alive: bool,
}

struct WakelockSnapshotCell {
    state: StdMutex<WakelockSnapshotState>,
    changed: Condvar,
}

struct WakelockSnapshotPublisher {
    inner: Arc<WakelockSnapshotCell>,
}

struct WakelockSnapshotReceiver {
    inner: Arc<WakelockSnapshotCell>,
}

struct WakelockWorker {
    sender: WakelockSnapshotPublisher,
    worker: StdMutex<Option<std::thread::JoinHandle<()>>>,
}

static WAKELOCK_WORKER: OnceLock<WakelockWorker> = OnceLock::new();

lazy_static::lazy_static! {
    // R-T15(b)/R-S10: the inherited LOGIN_FAILURES limiter is excised (see update/check_failure) —
    // an unbounded/never-decaying/full-IPv6-keyed map on dead paths; CPace's GUESS_FAILURES is live.
    static ref AUTHED_CONNS: Arc::<Mutex<Vec<AuthedConn>>> = Default::default();
    pub static ref CONTROL_PERMISSIONS_ARRAY: Arc::<Mutex<Vec<(i32, ControlPermissions)>>> = Default::default();
    static ref WAKELOCK_KEEP_AWAKE_OPTION: Arc::<Mutex<Option<bool>>> = Default::default();
}

// Admission and shutdown count every unpublished, live, and retiring reservation.
pub(crate) fn authenticated_connection_reservation_count() -> usize {
    AUTHED_CONNS.lock().unwrap().len()
}

#[cfg(windows)]
// Service replacement decisions use only published, non-retiring port-forward authority.
pub(crate) fn live_port_forward_connection_count() -> usize {
    AUTHED_CONNS
        .lock()
        .unwrap()
        .iter()
        .filter(|connection| {
            connection.is_live() && connection.conn_type == AuthConnType::PortForward
        })
        .count()
}

#[cfg(target_os = "linux")]
lazy_static::lazy_static! {
    static ref CM_PEER_IDENTITIES: Mutex<CmPeerIdentityRegistry> = Default::default();
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
trait CmOwnedProcess: Send {
    type Identity: Copy + Eq + fmt::Debug;

    fn identity(&self) -> Self::Identity;
    fn try_reap_exited(&mut self) -> ResultType<bool>;
    fn end(&mut self) -> ResultType<()>;
}

/// A connection manager that has not answered for so long is ended when a session needs one. A slow computer
/// may need the time to start it, so the next one gets twice as long.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn cm_patience(replacements: &AtomicU32) -> Duration {
    Duration::from_secs(45) * 2u32.pow(replacements.load(Ordering::Relaxed).min(4))
}

/// How many managers were ended because they did not answer.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
static CM_REPLACEMENTS: AtomicU32 = AtomicU32::new(0);

#[cfg(not(any(target_os = "android", target_os = "ios")))]
struct CmProcessGeneration<P: CmOwnedProcess> {
    role: &'static str,
    identity: P::Identity,
    process: StdMutex<P>,
    /// Since when it has answered nobody.
    silent_since: StdMutex<Option<Instant>>,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl<P: CmOwnedProcess> CmProcessGeneration<P> {
    fn note_answer(&self) {
        *self.silent_since.lock().unwrap() = None;
    }

    fn note_silence(&self, since: Instant) {
        self.silent_since.lock().unwrap().get_or_insert(since);
    }
}

/// Ends the manager if it has been silent for too long.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn end_hung_cm_process<P: CmOwnedProcess>(
    state: &StdMutex<Option<Arc<CmProcessGeneration<P>>>>,
    replacements: &AtomicU32,
) -> ResultType<()> {
    let mut state = state
        .lock()
        .map_err(|_| anyhow!("connection-manager process state lock poisoned"))?;
    let Some(generation) = state.as_ref() else {
        return Ok(());
    };
    let silent_since = *generation.silent_since.lock().unwrap();
    if silent_since.map_or(true, |since| since.elapsed() < cm_patience(replacements)) {
        return Ok(());
    }
    log::error!("The connection manager {:?} does not answer and is ended", generation.identity);
    generation.process.lock().unwrap().end()?;
    replacements.fetch_add(1, Ordering::Relaxed);
    state.take();
    Ok(())
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn lease_existing_cm_process<P: CmOwnedProcess>(
    state: &StdMutex<Option<Arc<CmProcessGeneration<P>>>>,
    expected_role: &'static str,
) -> ResultType<Arc<CmProcessGeneration<P>>> {
    let state = state
        .lock()
        .map_err(|_| anyhow!("connection-manager process state lock poisoned"))?;
    let generation = state
        .as_ref()
        .ok_or_else(|| anyhow!("no server-owned connection-manager generation"))?;
    if generation.role != expected_role {
        bail!(
            "connection-manager role mismatch: expected {}, retained {}",
            expected_role,
            generation.role
        );
    }
    Ok(generation.clone())
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn lease_or_launch_cm_process<P, F>(
    state: &StdMutex<Option<Arc<CmProcessGeneration<P>>>>,
    role: &'static str,
    launch: F,
) -> ResultType<Arc<CmProcessGeneration<P>>>
where
    P: CmOwnedProcess,
    F: FnOnce() -> ResultType<P>,
{
    let mut state = state
        .lock()
        .map_err(|_| anyhow!("connection-manager process state lock poisoned"))?;
    if let Some(generation) = state.as_ref() {
        if generation.role != role {
            bail!(
                "connection-manager role mismatch: requested {}, retained {}",
                role,
                generation.role
            );
        }
        let exited = if Arc::strong_count(generation) == 1 {
            generation
                .process
                .lock()
                .map_err(|_| anyhow!("connection-manager child lock poisoned"))?
                .try_reap_exited()?
        } else {
            false
        };
        if !exited {
            return Ok(generation.clone());
        }
        state.take();
    }

    let process = launch()?;
    let generation = Arc::new(CmProcessGeneration {
        role,
        identity: process.identity(),
        process: StdMutex::new(process),
        silent_since: StdMutex::new(None),
    });
    *state = Some(generation.clone());
    Ok(generation)
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
fn retire_failed_cm_process_if_exited<P: CmOwnedProcess>(
    state: &StdMutex<Option<Arc<CmProcessGeneration<P>>>>,
    failed: &Arc<CmProcessGeneration<P>>,
) -> ResultType<()> {
    let mut state = state
        .lock()
        .map_err(|_| anyhow!("connection-manager process state lock poisoned"))?;
    let Some(current) = state.as_ref() else {
        return Ok(());
    };
    if !Arc::ptr_eq(current, failed) || Arc::strong_count(current) != 2 {
        return Ok(());
    }
    let exited = current
        .process
        .lock()
        .map_err(|_| anyhow!("connection-manager child lock poisoned"))?
        .try_reap_exited()?;
    if exited {
        state.take();
    }
    Ok(())
}

#[cfg(target_os = "macos")]
struct MacosCmProcess(std::process::Child);

#[cfg(target_os = "macos")]
impl CmOwnedProcess for MacosCmProcess {
    type Identity = u32;

    fn identity(&self) -> Self::Identity {
        self.0.id()
    }

    fn try_reap_exited(&mut self) -> ResultType<bool> {
        self.0
            .try_wait()
            .map(|status| status.is_some())
            .map_err(|err| anyhow!("failed to reap connection-manager child: {err}"))
    }

    fn end(&mut self) -> ResultType<()> {
        self.0.kill().map_err(Into::into)
    }
}

#[cfg(target_os = "linux")]
impl CmOwnedProcess for OwnChild {
    type Identity = u32;

    fn identity(&self) -> Self::Identity {
        self.id()
    }

    fn try_reap_exited(&mut self) -> ResultType<bool> {
        Ok(self.try_wait()?.is_some())
    }

    fn end(&mut self) -> ResultType<()> {
        self.kill().map_err(Into::into)
    }
}

#[cfg(target_os = "windows")]
impl CmOwnedProcess for crate::platform::WindowsConnectionManagerProcess {
    type Identity = crate::ipc::WindowsProcessIdentityKey;

    fn identity(&self) -> Self::Identity {
        crate::platform::WindowsConnectionManagerProcess::identity(self)
    }

    fn try_reap_exited(&mut self) -> ResultType<bool> {
        crate::platform::WindowsConnectionManagerProcess::try_reap_exited(self)
    }

    fn end(&mut self) -> ResultType<()> {
        crate::platform::WindowsConnectionManagerProcess::end(self)
    }
}

#[cfg(target_os = "macos")]
type PlatformCmProcess = MacosCmProcess;
#[cfg(target_os = "windows")]
type PlatformCmProcess = crate::platform::WindowsConnectionManagerProcess;
#[cfg(target_os = "linux")]
type PlatformCmProcess = OwnChild;

#[cfg(not(any(target_os = "android", target_os = "ios")))]
lazy_static::lazy_static! {
    static ref OWNED_CM_PROCESS: StdMutex<Option<Arc<CmProcessGeneration<PlatformCmProcess>>>> =
        StdMutex::new(None);
}

#[cfg(target_os = "linux")]
lazy_static::lazy_static! {
    /// The one without a window, for a computer without a desktop. It can be there beside the other one.
    static ref OWNED_CM_PROCESS_WITHOUT_UI: StdMutex<Option<Arc<CmProcessGeneration<PlatformCmProcess>>>> =
        StdMutex::new(None);
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn owned_cm_process(
    _role: &str,
) -> &'static StdMutex<Option<Arc<CmProcessGeneration<PlatformCmProcess>>>> {
    #[cfg(target_os = "linux")]
    if _role == "--cm-no-ui" {
        return &OWNED_CM_PROCESS_WITHOUT_UI;
    }
    &OWNED_CM_PROCESS
}

#[cfg(target_os = "linux")]
struct CmPeerIdentityRegistration {
    conn_id: i32,
    cm_auth_token: String,
}

#[cfg(target_os = "linux")]
impl Drop for CmPeerIdentityRegistration {
    fn drop(&mut self) {
        if !CM_PEER_IDENTITIES
            .lock()
            .unwrap()
            .retire(self.conn_id, &self.cm_auth_token)
        {
            log::debug!(
                "ignored stale connection-manager peer identity cleanup for {}",
                self.conn_id
            );
        }
    }
}

#[cfg(target_os = "linux")]
#[derive(Default)]
struct CmPeerIdentityRegistry {
    entries: Vec<CmPeerIdentityEntry>,
}

#[cfg(target_os = "linux")]
struct CmPeerIdentityEntry {
    conn_id: i32,
    cm_auth_token: String,
    peer_identity: crate::ipc::LinuxProcessIdentity,
}

#[cfg(target_os = "linux")]
impl CmPeerIdentityRegistry {
    fn register(
        &mut self,
        conn_id: i32,
        cm_auth_token: &str,
        peer_identity: crate::ipc::LinuxProcessIdentity,
    ) -> ResultType<()> {
        if conn_id <= 0 || cm_auth_token.is_empty() || peer_identity.pid() == 0 {
            bail!("invalid connection-manager peer identity owner");
        }
        if self.entries.iter().any(|entry| entry.conn_id == conn_id) {
            bail!("connection-manager peer identity ID is already owned");
        }
        self.entries.push(CmPeerIdentityEntry {
            conn_id,
            cm_auth_token: cm_auth_token.to_owned(),
            peer_identity,
        });
        Ok(())
    }

    fn retire(&mut self, conn_id: i32, cm_auth_token: &str) -> bool {
        let Some(position) = self.entries.iter().position(|entry| {
            entry.conn_id == conn_id && entry.cm_auth_token == cm_auth_token
        }) else {
            return false;
        };
        self.entries.remove(position);
        true
    }

    fn get(&self, conn_id: i32, cm_auth_token: &str) -> Option<&crate::ipc::LinuxProcessIdentity> {
        self.entries
            .iter()
            .find(|entry| entry.conn_id == conn_id && entry.cm_auth_token == cm_auth_token)
            .map(|entry| &entry.peer_identity)
    }
}

#[cfg(target_os = "linux")]
fn register_cm_peer_identity_for_conn(
    conn_id: i32,
    cm_auth_token: &str,
    cm_peer_identity: crate::ipc::LinuxProcessIdentity,
) -> ResultType<CmPeerIdentityRegistration> {
    CM_PEER_IDENTITIES
        .lock()
        .unwrap()
        .register(conn_id, cm_auth_token, cm_peer_identity)?;
    Ok(CmPeerIdentityRegistration {
        conn_id,
        cm_auth_token: cm_auth_token.to_owned(),
    })
}

#[cfg(target_os = "linux")]
fn cm_peer_identity_for_live_audio_subscriber<'a>(
    authed_conns: &[AuthedConn],
    peer_identities: &'a CmPeerIdentityRegistry,
    conn_id: i32,
) -> Option<&'a crate::ipc::LinuxProcessIdentity> {
    let conn = authed_conns
        .iter()
        .find(|conn| conn.is_live() && conn.conn_id == conn_id)?;
    peer_identities.get(conn_id, &conn.cm_auth_token)
}

#[cfg(target_os = "linux")]
pub(crate) fn expected_cm_peer_identity_for_conn_ids(
    conn_ids: &[i32],
) -> ResultType<crate::ipc::LinuxProcessIdentity> {
    if conn_ids.is_empty() {
        bail!("no active audio subscriber");
    }

    let authed_conns = AUTHED_CONNS.lock().unwrap();
    let peer_identities = CM_PEER_IDENTITIES.lock().unwrap();
    let mut expected_peer_identity = None;
    for conn_id in conn_ids {
        let Some(cm_peer_identity) = cm_peer_identity_for_live_audio_subscriber(
            &authed_conns,
            &peer_identities,
            *conn_id,
        )
        else {
            bail!("missing live exact connection-manager peer identity for audio subscriber {}", conn_id);
        };
        if !crate::ipc::linux_cm_child_identity_is_live(cm_peer_identity, std::process::id()) {
            bail!(
                "stale connection-manager peer identity for audio subscriber {}",
                conn_id
            );
        }
        match &expected_peer_identity {
            Some(expected) if expected != cm_peer_identity => {
                bail!("audio subscribers span multiple connection-manager processes")
            }
            Some(_) => {}
            None => expected_peer_identity = Some(cm_peer_identity.clone()),
        }
    }

    let Some(expected_peer_identity) = expected_peer_identity else {
        bail!("missing connection-manager peer identity for audio subscribers");
    };
    Ok(expected_peer_identity)
}

#[cfg(all(test, target_os = "linux"))]
mod cm_peer_identity_registry_tests {
    use super::*;

    #[test]
    fn r_s11iu_linux_cm_peer_identity_rejects_collision_and_stale_retirement() {
        let mut registry = CmPeerIdentityRegistry::default();
        let predecessor = crate::ipc::LinuxProcessIdentity::for_test(101, 1000, "11".to_owned());
        let successor = crate::ipc::LinuxProcessIdentity::for_test(102, 1000, "12".to_owned());

        registry.register(7, "predecessor", predecessor.clone()).unwrap();
        assert!(registry.register(7, "successor", successor.clone()).is_err());
        assert_eq!(registry.get(7, "predecessor"), Some(&predecessor));
        assert_eq!(registry.get(7, "successor"), None);
        assert!(!registry.retire(7, "successor"));
        assert_eq!(registry.get(7, "predecessor"), Some(&predecessor));

        assert!(registry.retire(7, "predecessor"));
        registry.register(7, "successor", successor.clone()).unwrap();
        assert!(!registry.retire(7, "predecessor"));
        assert_eq!(registry.get(7, "successor"), Some(&successor));
        assert_eq!(registry.get(7, "predecessor"), None);
        assert!(registry.retire(7, "successor"));
        assert_eq!(registry.get(7, "successor"), None);
    }

    #[test]
    fn r_s11iu_linux_cm_peer_identity_requires_positive_exact_owner() {
        let mut registry = CmPeerIdentityRegistry::default();
        let peer = crate::ipc::LinuxProcessIdentity::for_test(101, 1000, "11".to_owned());
        assert!(registry.register(0, "owner", peer.clone()).is_err());
        assert!(registry.register(7, "", peer.clone()).is_err());
        assert!(registry
            .register(
                7,
                "owner",
                crate::ipc::LinuxProcessIdentity::for_test(0, 1000, "11".to_owned())
            )
            .is_err());
        assert!(registry.entries.is_empty());
        registry.register(7, "owner", peer.clone()).unwrap();
        assert!(registry.register(7, "owner", peer).is_err());
        assert_eq!(registry.entries.len(), 1);
    }

    #[test]
    fn r_s11iu_linux_audio_peer_requires_live_exact_connection_owner() {
        let mut registry = CmPeerIdentityRegistry::default();
        let predecessor = crate::ipc::LinuxProcessIdentity::for_test(101, 1000, "11".to_owned());
        let successor = crate::ipc::LinuxProcessIdentity::for_test(102, 1000, "12".to_owned());
        registry.register(7, "predecessor", predecessor.clone()).unwrap();
        let mut connections = vec![AuthedConn {
            conn_id: 7,
            conn_type: AuthConnType::Remote,
            session_key: SessionKey {
                peer_id: String::new(),
                name: String::new(),
                session_id: 1,
            },
            host_end: hbb_common::tokio::sync::watch::channel(None).0,
            registry_generation: 1,
            published: true,
            retiring: false,
            silent: None,
            cm_auth_token: "predecessor".to_owned(),
            cm_file: false,
            cm_clipboard: false,
        }];
        assert_eq!(
            cm_peer_identity_for_live_audio_subscriber(&connections, &registry, 7),
            Some(&predecessor)
        );
        connections[0].published = false;
        assert_eq!(cm_peer_identity_for_live_audio_subscriber(&connections, &registry, 7), None);
        connections[0].published = true;
        connections[0].retiring = true;
        assert_eq!(cm_peer_identity_for_live_audio_subscriber(&connections, &registry, 7), None);
        connections[0].retiring = false;
        connections[0].cm_auth_token = "successor".to_owned();
        connections[0].registry_generation = 2;
        assert_eq!(cm_peer_identity_for_live_audio_subscriber(&connections, &registry, 7), None);
        assert!(registry.retire(7, "predecessor"));
        registry.register(7, "successor", successor.clone()).unwrap();
        assert_eq!(
            cm_peer_identity_for_live_audio_subscriber(&connections, &registry, 7),
            Some(&successor)
        );
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    // Avoid data-dependent early exits.
    let mut x: u8 = 0;
    for i in 0..a.len() {
        x |= a[i] ^ b[i];
    }
    x == 0
}

fn cm_file_response_session_authorized(
    authorized: bool,
    is_file_transfer: bool,
    expected_conn_id: i32,
    expected_token: &str,
    response_conn_id: i32,
    response_token: &str,
) -> bool {
    authorized
        && is_file_transfer
        && cm_file_response_matches_connection(
            expected_conn_id,
            expected_token,
            response_conn_id,
            response_token,
        )
}

fn cm_file_response_matches_connection(
    expected_conn_id: i32,
    expected_token: &str,
    response_conn_id: i32,
    response_token: &str,
) -> bool {
    !expected_token.is_empty()
        && response_conn_id == expected_conn_id
        && constant_time_eq(response_token.as_bytes(), expected_token.as_bytes())
}

fn cm_file_request_session_authorized(
    authorized: bool,
    is_file_transfer: bool,
    file_capability: bool,
    cm_file_login_published: bool,
) -> bool {
    authorized && is_file_transfer && file_capability && cm_file_login_published
}

fn cm_receive_files(files: Vec<FileEntry>) -> Vec<ipc::CmReceiveFile> {
    files.into_iter().map(|file| ipc::CmReceiveFile {
        name: file.name,
        size: file.size,
        modified_time: file.modified_time,
    }).collect()
}

fn cm_read_file_num_authorized(
    authority: &CmReadAuthority,
    file_num: i32,
    allow_terminal_index: bool,
) -> bool {
    if file_num < authority.first_file_num {
        return false;
    }
    let Some(file_count) = authority.file_count else {
        return false;
    };
    let Ok(file_num) = usize::try_from(file_num) else {
        return false;
    };
    file_num < file_count || (allow_terminal_index && file_num == file_count)
}

fn cm_read_progress_authorized(authority: &CmReadAuthority, file_num: i32) -> bool {
    if !cm_read_file_num_authorized(authority, file_num, false) {
        return false;
    }
    matches!(
        authority.phase,
        CmReadPhase::Reading {
            file_num: current_file_num,
        } if file_num == current_file_num
            || current_file_num.checked_add(1) == Some(file_num)
            || authority.ahead && current_file_num < file_num
    )
}

fn cm_read_terminal_authorized(authority: &CmReadAuthority, file_num: i32, done: bool) -> bool {
    if !cm_read_file_num_authorized(authority, file_num, true) {
        return false;
    }
    match authority.phase {
        CmReadPhase::Reading {
            file_num: _current_file_num,
        } if done => !authority.list_goes_on && authority.file_count == usize::try_from(file_num).ok(),
        CmReadPhase::Reading {
            file_num: current_file_num,
        } => file_num == current_file_num || current_file_num.checked_add(1) == Some(file_num)
            || authority.ahead && current_file_num < file_num,
        CmReadPhase::AwaitingPeerConfirm {
            file_num: expected_file_num,
        } => !done && expected_file_num == file_num,
        CmReadPhase::Initializing => false,
    }
}

fn active_cm_write_authority_generation(
    jobs: &HashMap<i32, CmWriteAuthority>,
    id: i32,
) -> Option<u64> {
    let authority = jobs.get(&id)?;
    if matches!(authority.phase, CmWritePhase::Active) {
        Some(authority.generation)
    } else {
        None
    }
}

fn cm_write_finalization_authorized(phase: &CmWritePhase, is_peer_error: bool) -> bool {
    matches!(phase, CmWritePhase::Active)
        || (is_peer_error
            && matches!(
                phase,
                CmWritePhase::CheckingDigest { .. } | CmWritePhase::AwaitingPeerConfirm { .. }
            ))
}

fn cm_write_failure_authorized(authority: &CmWriteAuthority, generation: u64) -> bool {
    authority.generation == generation
}

fn cm_write_cancellation_authorized(
    authority: &CmWriteAuthority,
    generation: u64,
) -> bool {
    authority.generation == generation
        && matches!(authority.phase, CmWritePhase::Cancelling { .. })
}

fn cm_write_cancellation_outcome(
    pending_peer_error: Option<(i32, String)>,
    file_num: i32,
    result: Result<(), String>,
) -> Option<(i32, String)> {
    match (pending_peer_error, result) {
        (None, Ok(())) => None,
        (Some(error), Ok(())) => Some(error),
        (None, Err(error)) => Some((
            file_num,
            if error.len() <= MAX_CM_FILE_ERROR_BYTES {
                error
            } else {
                "the incomplete file could not be removed (details exceeded limit)".to_owned()
            },
        )),
        (Some((file_num, error)), Err(cleanup_error)) => {
            let combined = format!("{error}; {cleanup_error}");
            if combined.len() <= MAX_CM_FILE_ERROR_BYTES {
                Some((file_num, combined))
            } else {
                Some((
                    file_num,
                    "digest refused; the incomplete file could not be removed (details exceeded limit)"
                        .to_owned(),
                ))
            }
        }
    }
}

// R-X14 / R-T15 (line 254): the Linux-headless OS-auth limiter helpers
// (should_check/should_record_linux_headless_os_auth_*) are excised — the inherited per-site
// failure counter for the headless OS-login is gone (the limiter is reconstituted wholesale at the
// CPace key-confirmation choke point, R-P14c). The os_login->PAM desktop-start they guarded was
// already removed (linux_desktop_manager, 62177b1); headless is also policy-pinned off (R-S16).

// R-X8: should_use_terminal_os_login_scope removed — the terminal is SessionUser-only
// (one PAKE password -> the service user's shell, R-F1); no peer-supplied OS credential.

#[cfg(any(target_os = "windows", target_os = "linux"))]
lazy_static::lazy_static! {
    static ref WALLPAPER_REMOVER: Arc<Mutex<Option<WallPaperRemover>>> = Default::default();
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn remove_wallpaper() {
    // multi connections set once
    let mut wallpaper = WALLPAPER_REMOVER.lock().unwrap();
    if wallpaper.is_none() {
        match WallPaperRemover::new() {
            Ok(remover) => {
                *wallpaper = Some(remover);
            }
            Err(e) => {
                log::warn!("Wallpaper was not removed: {e}");
            }
        }
    }
}

/// Restores a wallpaper that an interrupted process left removed.
#[cfg(target_os = "linux")]
fn recover_wallpaper() {
    let wallpaper = WALLPAPER_REMOVER.lock().unwrap();
    if wallpaper.is_none() {
        if let Err(error) = WallPaperRemover::recover() {
            log::warn!("Interrupted wallpaper removal was not recovered: {error}");
        }
    }
}
const AUDIO_EGRESS_WAKE_CAPACITY: usize = 1;
/// A sound server can deliver several frames at once. After an outage, no more than these are late: 80 ms
/// on Linux.
const AUDIO_EGRESS_FRAMES: usize = 8;
const VIDEO_EGRESS_WAKE_CAPACITY: usize = 1;
const VIDEO_EGRESS_MAX_DISPLAYS: usize = 32;
const CONTROL_EGRESS_WAKE_CAPACITY: usize = 1;
const CONTROL_EGRESS_MAX_MESSAGES: usize = 256;
const CONTROL_EGRESS_MAX_PAYLOAD_BYTES: usize =
    hbb_common::cpace::MAX_SESSION_PACKET - hbb_common::sodiumoxide::crypto::secretbox::MACBYTES;
const CONTROL_EGRESS_MAX_QUEUED_BYTES: usize = hbb_common::cpace::MAX_SESSION_PACKET * 2
    + std::mem::size_of::<QueuedControlEgress>() * CONTROL_EGRESS_MAX_MESSAGES;

#[derive(Clone, Copy)]
struct ControlEgressLimits {
    max_messages: usize,
    max_payload_bytes: usize,
    max_queued_bytes: usize,
}

const CONTROL_EGRESS_LIMITS: ControlEgressLimits = ControlEgressLimits {
    max_messages: CONTROL_EGRESS_MAX_MESSAGES,
    max_payload_bytes: CONTROL_EGRESS_MAX_PAYLOAD_BYTES,
    max_queued_bytes: CONTROL_EGRESS_MAX_QUEUED_BYTES,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ControlEgressFailure {
    WrongMessageClass,
    MessageTooLarge {
        payload_bytes: usize,
        limit: usize,
    },
    MessageCapacity {
        queued: usize,
        limit: usize,
    },
    ByteCapacity {
        queued_bytes: usize,
        message_bytes: usize,
        limit: usize,
    },
    AccountingOverflow,
    StorageUnavailable,
}

impl fmt::Display for ControlEgressFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WrongMessageClass => {
                write!(f, "media message reached the controlled control egress")
            }
            Self::MessageTooLarge {
                payload_bytes,
                limit,
            } => write!(
                f,
                "controlled control message is too large ({payload_bytes} bytes; limit {limit})"
            ),
            Self::MessageCapacity { queued, limit } => write!(
                f,
                "controlled control message capacity reached ({queued} queued; limit {limit})"
            ),
            Self::ByteCapacity {
                queued_bytes,
                message_bytes,
                limit,
            } => write!(
                f,
                "controlled control byte capacity reached ({queued_bytes} queued + {message_bytes} message bytes; limit {limit})"
            ),
            Self::AccountingOverflow => {
                write!(f, "controlled control message size accounting overflowed")
            }
            Self::StorageUnavailable => {
                write!(f, "controlled control queue storage is unavailable")
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ControlEgressAdmissionError {
    Failed(ControlEgressFailure),
    ReceiverGone,
}

impl fmt::Display for ControlEgressAdmissionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Failed(failure) => write!(f, "{failure}"),
            Self::ReceiverGone => write!(f, "controlled control receiver is gone"),
        }
    }
}

struct QueuedControlEgress {
    message: Arc<Message>,
    retained_bytes: usize,
}

struct ControlEgressState {
    queue: VecDeque<QueuedControlEgress>,
    queued_bytes: usize,
    terminal: Option<ControlEgressFailure>,
    receiver_open: bool,
    /// The newest clip that has not been taken yet. It can be large, so it is outside the limits of
    /// the queue, whose overflow ends the session.
    clip: Option<Arc<Message>>,
}

impl Default for ControlEgressState {
    fn default() -> Self {
        Self {
            queue: VecDeque::new(),
            queued_bytes: 0,
            terminal: None,
            receiver_open: true,
            clip: None,
        }
    }
}

#[derive(Clone)]
pub(crate) struct Sender {
    state: Arc<StdMutex<ControlEgressState>>,
    wake: mpsc::Sender<()>,
    limits: ControlEgressLimits,
}

pub(crate) struct ControlEgressReceiver {
    state: Arc<StdMutex<ControlEgressState>>,
    wake: mpsc::Receiver<()>,
}

pub(crate) enum ControlEgressItem {
    Message(Arc<Message>),
    Failed(ControlEgressFailure),
}

pub(crate) fn control_egress_channel() -> (Sender, ControlEgressReceiver) {
    control_egress_channel_with_limits(CONTROL_EGRESS_LIMITS)
}

fn control_egress_channel_with_limits(
    limits: ControlEgressLimits,
) -> (Sender, ControlEgressReceiver) {
    let state = Arc::new(StdMutex::new(ControlEgressState::default()));
    let (wake, receiver) = mpsc::channel(CONTROL_EGRESS_WAKE_CAPACITY);
    (
        Sender {
            state: Arc::clone(&state),
            wake,
            limits,
        },
        ControlEgressReceiver {
            state,
            wake: receiver,
        },
    )
}

fn lock_control_egress_state(
    state: &StdMutex<ControlEgressState>,
) -> std::sync::MutexGuard<'_, ControlEgressState> {
    match state.lock() {
        Ok(state) => state,
        Err(poisoned) => {
            log::error!("controlled control egress state was poisoned");
            poisoned.into_inner()
        }
    }
}

fn is_cursor_position(message: &Message) -> bool {
    matches!(&message.union, Some(message::Union::CursorPosition(_)))
}

fn is_control_egress_message(message: &Message) -> bool {
    match &message.union {
        Some(message::Union::AudioFrame(_)) | Some(message::Union::VideoFrame(_)) => false,
        Some(message::Union::Misc(misc)) => !matches!(
            &misc.union,
            Some(misc::Union::AudioFormat(_) | misc::Union::SwitchDisplay(_))
        ),
        _ => true,
    }
}

impl Sender {
    fn wake_receiver(&self) -> Result<(), ControlEgressAdmissionError> {
        match self.wake.try_send(()) {
            Ok(()) | Err(mpsc::error::TrySendError::Full(_)) => Ok(()),
            Err(mpsc::error::TrySendError::Closed(_)) => {
                let mut state = lock_control_egress_state(&self.state);
                state.receiver_open = false;
                state.queue.clear();
                state.queued_bytes = 0;
                Err(ControlEgressAdmissionError::ReceiverGone)
            }
        }
    }

    fn fail(&self, failure: ControlEgressFailure) -> Result<(), ControlEgressAdmissionError> {
        let state = lock_control_egress_state(&self.state);
        self.fail_with_state(state, failure)
    }

    fn fail_with_state(
        &self,
        mut state: std::sync::MutexGuard<'_, ControlEgressState>,
        failure: ControlEgressFailure,
    ) -> Result<(), ControlEgressAdmissionError> {
        if !state.receiver_open {
            return Err(ControlEgressAdmissionError::ReceiverGone);
        }
        if let Some(existing) = state.terminal {
            return Err(ControlEgressAdmissionError::Failed(existing));
        }
        state.queue.clear();
        state.queued_bytes = 0;
        state.terminal = Some(failure);
        drop(state);
        self.wake_receiver()?;
        Err(ControlEgressAdmissionError::Failed(failure))
    }

    pub(crate) fn send(&self, message: Arc<Message>) -> Result<(), ControlEgressAdmissionError> {
        // R-S11gw: service callbacks are synchronous, but their exact connection writer can be
        // back-pressured. Bound retained work before the async transport; only a trailing cursor
        // position has latest-value semantics. Exact messages never disappear behind coalescing.
        if !is_control_egress_message(&message) {
            return self.fail(ControlEgressFailure::WrongMessageClass);
        }
        if wire::is_clip(&message) {
            {
                let mut state = lock_control_egress_state(&self.state);
                if !state.receiver_open {
                    return Err(ControlEgressAdmissionError::ReceiverGone);
                }
                if let Some(failure) = state.terminal {
                    return Err(ControlEgressAdmissionError::Failed(failure));
                }
                state.clip = Some(message);
            }
            return self.wake_receiver();
        }
        let payload_bytes = match usize::try_from(message.compute_size()) {
            Ok(payload_bytes) => payload_bytes,
            Err(_) => return self.fail(ControlEgressFailure::AccountingOverflow),
        };
        if payload_bytes > self.limits.max_payload_bytes {
            return self.fail(ControlEgressFailure::MessageTooLarge {
                payload_bytes,
                limit: self.limits.max_payload_bytes,
            });
        }
        let retained_bytes =
            match payload_bytes.checked_add(std::mem::size_of::<QueuedControlEgress>()) {
                Some(retained_bytes) => retained_bytes,
                None => return self.fail(ControlEgressFailure::AccountingOverflow),
            };
        let replace_cursor = is_cursor_position(&message);
        {
            let mut state = lock_control_egress_state(&self.state);
            if !state.receiver_open {
                return Err(ControlEgressAdmissionError::ReceiverGone);
            }
            if let Some(failure) = state.terminal {
                return Err(ControlEgressAdmissionError::Failed(failure));
            }

            let replaced_bytes = if replace_cursor {
                state
                    .queue
                    .back()
                    .filter(|queued| is_cursor_position(&queued.message))
                    .map(|queued| queued.retained_bytes)
            } else {
                None
            };
            let Some(next_count) = state
                .queue
                .len()
                .checked_add(usize::from(replaced_bytes.is_none()))
            else {
                return self.fail_with_state(state, ControlEgressFailure::AccountingOverflow);
            };
            if next_count > self.limits.max_messages {
                return self.fail_with_state(
                    state,
                    ControlEgressFailure::MessageCapacity {
                        queued: next_count,
                        limit: self.limits.max_messages,
                    },
                );
            }
            let replaced_bytes = replaced_bytes.unwrap_or(0);
            let Some(queued_bytes) = state.queued_bytes.checked_sub(replaced_bytes) else {
                return self.fail_with_state(state, ControlEgressFailure::AccountingOverflow);
            };
            let Some(next_bytes) = queued_bytes.checked_add(retained_bytes) else {
                return self.fail_with_state(state, ControlEgressFailure::AccountingOverflow);
            };
            if next_bytes > self.limits.max_queued_bytes {
                return self.fail_with_state(
                    state,
                    ControlEgressFailure::ByteCapacity {
                        queued_bytes,
                        message_bytes: retained_bytes,
                        limit: self.limits.max_queued_bytes,
                    },
                );
            }
            if replaced_bytes != 0 {
                state.queue.pop_back();
            } else if state.queue.try_reserve(1).is_err() {
                return self.fail_with_state(state, ControlEgressFailure::StorageUnavailable);
            }
            state.queue.push_back(QueuedControlEgress {
                message,
                retained_bytes,
            });
            state.queued_bytes = next_bytes;
        }
        self.wake_receiver()
    }

    pub(crate) fn same_channel(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.state, &other.state)
    }
}

impl ControlEgressReceiver {
    fn take_next(&mut self) -> Result<Option<ControlEgressItem>, ()> {
        let mut state = lock_control_egress_state(&self.state);
        if let Some(failure) = state.terminal.take() {
            state.receiver_open = false;
            state.queue.clear();
            state.queued_bytes = 0;
            return Ok(Some(ControlEgressItem::Failed(failure)));
        }
        if !state.receiver_open {
            return Err(());
        }
        let Some(queued) = state.queue.pop_front() else {
            return Ok(state.clip.take().map(ControlEgressItem::Message));
        };
        let Some(queued_bytes) = state.queued_bytes.checked_sub(queued.retained_bytes) else {
            state.receiver_open = false;
            state.queue.clear();
            state.queued_bytes = 0;
            return Ok(Some(ControlEgressItem::Failed(
                ControlEgressFailure::AccountingOverflow,
            )));
        };
        state.queued_bytes = queued_bytes;
        Ok(Some(ControlEgressItem::Message(queued.message)))
    }

    pub(crate) async fn recv(&mut self) -> Option<ControlEgressItem> {
        loop {
            match self.take_next() {
                Ok(Some(item)) => return Some(item),
                Ok(None) => {}
                Err(()) => return None,
            }
            if self.wake.recv().await.is_none() {
                let mut state = lock_control_egress_state(&self.state);
                state.receiver_open = false;
                state.queue.clear();
                state.queued_bytes = 0;
                return None;
            }
        }
    }

    #[cfg(test)]
    fn blocking_recv(&mut self) -> Option<ControlEgressItem> {
        loop {
            match self.take_next() {
                Ok(Some(item)) => return Some(item),
                Ok(None) => {}
                Err(()) => return None,
            }
            if self.wake.blocking_recv().is_none() {
                let mut state = lock_control_egress_state(&self.state);
                state.receiver_open = false;
                state.queue.clear();
                state.queued_bytes = 0;
                return None;
            }
        }
    }
}

impl Drop for ControlEgressReceiver {
    fn drop(&mut self) {
        self.wake.close();
        let mut state = lock_control_egress_state(&self.state);
        state.receiver_open = false;
        state.queue.clear();
        state.queued_bytes = 0;
        state.terminal = None;
        state.clip = None;
    }
}

#[derive(Default)]
struct AudioEgressState {
    format: Option<(Instant, Arc<Message>)>,
    frames: VecDeque<(Instant, Arc<Message>)>,
}

#[derive(Clone)]
pub(crate) struct AudioEgressSender {
    state: Arc<Mutex<AudioEgressState>>,
    wake: mpsc::Sender<()>,
}

pub(crate) struct AudioEgressReceiver {
    state: Arc<Mutex<AudioEgressState>>,
    wake: mpsc::Receiver<()>,
}

pub(crate) fn audio_egress_channel() -> (AudioEgressSender, AudioEgressReceiver) {
    let state = Arc::new(Mutex::new(AudioEgressState::default()));
    let (wake, receiver) = mpsc::channel(AUDIO_EGRESS_WAKE_CAPACITY);
    (
        AudioEgressSender {
            state: Arc::clone(&state),
            wake,
        },
        AudioEgressReceiver {
            state,
            wake: receiver,
        },
    )
}

fn lock_audio_egress_state(
    state: &Mutex<AudioEgressState>,
) -> std::sync::MutexGuard<'_, AudioEgressState> {
    match state.lock() {
        Ok(state) => state,
        Err(poisoned) => {
            log::error!("audio egress state was poisoned");
            poisoned.into_inner()
        }
    }
}

impl AudioEgressSender {
    pub(crate) fn send(&self, msg: Arc<Message>) {
        let queued = (Instant::now(), msg);
        {
            let mut state = lock_audio_egress_state(&self.state);
            match &queued.1.union {
                Some(message::Union::AudioFrame(_)) => {
                    if state.frames.len() == AUDIO_EGRESS_FRAMES {
                        state.frames.pop_front();
                    }
                    state.frames.push_back(queued);
                }
                Some(message::Union::Misc(misc))
                    if matches!(&misc.union, Some(misc::Union::AudioFormat(_))) =>
                {
                    // A new codec generation must be observed before any frame encoded for it.
                    // Retire pending old-generation frames rather than delivering them afterwards.
                    state.format = Some(queued);
                    state.frames.clear();
                }
                _ => {
                    log::error!("refusing a non-audio message on the audio egress mailbox");
                    return;
                }
            }
        }

        match self.wake.try_send(()) {
            Ok(()) | Err(mpsc::error::TrySendError::Full(_)) => {}
            Err(mpsc::error::TrySendError::Closed(_)) => {
                // The receiver is terminal. Release any retained local audio immediately even if
                // an exact service unsubscribe is still propagating.
                let mut state = lock_audio_egress_state(&self.state);
                state.format = None;
                state.frames.clear();
            }
        }
    }
}

impl AudioEgressReceiver {
    fn take_next(&mut self) -> Option<(Instant, Arc<Message>)> {
        let mut state = lock_audio_egress_state(&self.state);
        state.format.take().or_else(|| state.frames.pop_front())
    }

    pub(crate) async fn recv(&mut self) -> Option<(Instant, Arc<Message>)> {
        loop {
            if let Some(queued) = self.take_next() {
                return Some(queued);
            }
            self.wake.recv().await?;
        }
    }

    #[cfg(test)]
    fn blocking_recv(&mut self) -> Option<(Instant, Arc<Message>)> {
        loop {
            if let Some(queued) = self.take_next() {
                return Some(queued);
            }
            self.wake.blocking_recv()?;
        }
    }
}

impl Drop for AudioEgressReceiver {
    fn drop(&mut self) {
        self.wake.close();
        let mut state = lock_audio_egress_state(&self.state);
        state.format = None;
        state.frames.clear();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct VideoFrameIdentity {
    source: VideoSource,
    display: usize,
    generation: u64,
}

pub(crate) struct VideoEgressFrame {
    queued_at: Instant,
    message: Arc<Message>,
    identity: VideoFrameIdentity,
    independent: bool,
    /// The capture that was running when the frame was queued.
    capture: Option<u64>,
}

impl VideoEgressFrame {
    fn identity(&self) -> VideoFrameIdentity {
        self.identity
    }

    fn is_independent(&self) -> bool {
        self.independent
    }

    #[cfg(test)]
    pub(crate) fn test_identity_generation(&self) -> u64 {
        self.identity.generation
    }

    #[cfg(test)]
    pub(crate) fn test_wire_generation(&self) -> Option<u64> {
        match self.message.union.as_ref() {
            Some(message::Union::VideoFrame(frame)) => Some(frame.generation),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn test_message(&self) -> &Message {
        &self.message
    }
}

pub(crate) enum VideoEgressItem {
    SwitchDisplay((Instant, Arc<Message>)),
    Frame(VideoEgressFrame),
    RefreshRequired { display: usize },
}

enum PendingVideoEgress {
    Frame(VideoEgressFrame),
    RefreshRequired,
}

struct VideoDisplayEgress {
    pending: Option<PendingVideoEgress>,
    awaiting_independent: bool,
    ready: bool,
}

impl Default for VideoDisplayEgress {
    fn default() -> Self {
        Self {
            pending: None,
            // A fresh or switched decoder has no GOP history. It must not receive a delta before
            // this mailbox has admitted an independently decodable key/raw frame.
            awaiting_independent: true,
            ready: false,
        }
    }
}

/// Tells which capture of the screen is running, if one is. Only on Android can one end, and another
/// begin, while sessions continue.
struct ScreenCapture(Box<dyn Fn() -> Option<u64> + Send>);

impl Default for ScreenCapture {
    fn default() -> Self {
        Self(Box::new(|| Some(0)))
    }
}

#[derive(Default)]
struct VideoEgressState {
    switch_display: Option<(Instant, Arc<Message>)>,
    displays: HashMap<usize, VideoDisplayEgress>,
    ready_displays: VecDeque<usize>,
    screen_capture: ScreenCapture,
}

impl VideoEgressState {
    /// Takes nothing of a display that may not send now. Leaves out every frame whose capture has ended and adds it to
    /// `ended`.
    fn take_of(
        &mut self,
        may_send: impl Fn(usize) -> bool,
        ended: &mut Vec<VideoFrameIdentity>,
    ) -> Option<VideoEgressItem> {
        if let Some(switch) = self.switch_display.take() {
            return Some(VideoEgressItem::SwitchDisplay(switch));
        }
        let mut turn = 0;
        while let Some(&display) = self.ready_displays.get(turn) {
            if !may_send(display) {
                turn += 1;
                continue;
            }
            self.ready_displays.remove(turn);
            let Some(slot) = self.displays.get_mut(&display) else {
                continue;
            };
            slot.ready = false;
            match slot.pending.take() {
                Some(PendingVideoEgress::Frame(frame)) => {
                    let running = (self.screen_capture.0)();
                    if frame.identity.source.is_monitor()
                        && (running.is_none() || running != frame.capture)
                    {
                        // The viewer misses this frame, so the next one must not depend on it.
                        slot.awaiting_independent = true;
                        ended.push(frame.identity());
                        continue;
                    }
                    return Some(VideoEgressItem::Frame(frame));
                }
                Some(PendingVideoEgress::RefreshRequired) => {
                    return Some(VideoEgressItem::RefreshRequired { display });
                }
                None => {}
            }
        }
        None
    }
}

#[derive(Clone)]
pub(crate) struct VideoEgressSender {
    state: Arc<StdMutex<VideoEgressState>>,
    wake: mpsc::Sender<()>,
}

pub(crate) struct VideoEgressReceiver {
    state: Arc<StdMutex<VideoEgressState>>,
    wake: mpsc::Receiver<()>,
    connection_id: Option<i32>,
}

pub(crate) fn video_egress_channel() -> (VideoEgressSender, VideoEgressReceiver) {
    let state = Arc::new(StdMutex::new(VideoEgressState::default()));
    let (wake, receiver) = mpsc::channel(VIDEO_EGRESS_WAKE_CAPACITY);
    (
        VideoEgressSender {
            state: Arc::clone(&state),
            wake,
        },
        VideoEgressReceiver {
            state,
            wake: receiver,
            connection_id: None,
        },
    )
}

fn lock_video_egress_state(
    state: &StdMutex<VideoEgressState>,
) -> std::sync::MutexGuard<'_, VideoEgressState> {
    match state.lock() {
        Ok(state) => state,
        Err(poisoned) => {
            log::error!("video egress state was poisoned");
            poisoned.into_inner()
        }
    }
}

impl VideoEgressSender {
    #[cfg(any(target_os = "android", test))]
    fn follow_capture(&self, running: impl Fn() -> Option<u64> + Send + 'static) {
        lock_video_egress_state(&self.state).screen_capture = ScreenCapture(Box::new(running));
    }

    fn trace_occupancy(&self, connection_id: i32, offered_generation: u64) {
        if !video_service::presentation_trace_enabled() {
            return;
        }
        let (displays, ready, frames, protobuf_bytes, refresh) = {
            let state = lock_video_egress_state(&self.state);
            let (mut frames, mut protobuf_bytes, mut refresh) = (0usize, 0u64, 0usize);
            for slot in state.displays.values() {
                match &slot.pending {
                    Some(PendingVideoEgress::Frame(frame)) => {
                        frames += 1;
                        protobuf_bytes = protobuf_bytes.saturating_add(frame.message.compute_size());
                    }
                    Some(PendingVideoEgress::RefreshRequired) => refresh += 1,
                    None => {}
                }
            }
            (
                state.displays.len(),
                state.ready_displays.len(),
                frames,
                protobuf_bytes,
                refresh,
            )
        };
        log::info!(
            "RUSTDESK_PRESENTATION_TRACE stage=server-video-mailbox connection={connection_id} offered_generation={offered_generation} displays={displays} ready={ready} frames={frames} protobuf_bytes={protobuf_bytes} refresh={refresh}"
        );
    }

    fn wake_receiver(&self) -> bool {
        match self.wake.try_send(()) {
            Ok(()) | Err(mpsc::error::TrySendError::Full(_)) => true,
            Err(mpsc::error::TrySendError::Closed(_)) => {
                let mut state = lock_video_egress_state(&self.state);
                state.switch_display = None;
                state.displays.clear();
                state.ready_displays.clear();
                false
            }
        }
    }

    fn mark_ready(state: &mut VideoEgressState, display: usize) {
        let Some(slot) = state.displays.get_mut(&display) else {
            return;
        };
        if !slot.ready {
            slot.ready = true;
            state.ready_displays.push_back(display);
        }
    }

    fn send_video_frame(
        &self,
        message: Arc<Message>,
        source: VideoSource,
        display: usize,
        generation: u64,
    ) -> Vec<VideoFrameIdentity> {
        let identity = VideoFrameIdentity {
            source,
            display,
            generation,
        };
        let Some(message::Union::VideoFrame(frame)) = &message.union else {
            log::error!("refusing a non-video-frame message on the video egress mailbox");
            return vec![identity];
        };
        if usize::try_from(frame.display).ok() != Some(display) {
            log::error!("refusing a controlled video frame whose display ownership mismatches");
            return vec![identity];
        }
        if generation == 0 || frame.generation != generation {
            log::error!("refusing a controlled video frame whose wire generation mismatches");
            return vec![identity];
        }
        let independent = crate::client::io_loop::starts_video_sequence(frame);
        let mut retired = Vec::new();
        {
            let mut state = lock_video_egress_state(&self.state);
            let queued = VideoEgressFrame {
                queued_at: Instant::now(),
                message,
                identity,
                independent,
                capture: (state.screen_capture.0)(),
            };
            if !state.displays.contains_key(&display)
                && state.displays.len() >= VIDEO_EGRESS_MAX_DISPLAYS
            {
                log::error!(
                    "controlled video egress display capacity {} reached",
                    VIDEO_EGRESS_MAX_DISPLAYS
                );
                return vec![identity];
            }
            let slot = state.displays.entry(display).or_default();
            let previous = slot.pending.take();
            if let Some(PendingVideoEgress::Frame(previous)) = &previous {
                retired.push(previous.identity());
            }
            if independent {
                slot.awaiting_independent = false;
                slot.pending = Some(PendingVideoEgress::Frame(queued));
            } else if slot.awaiting_independent {
                retired.push(identity);
                slot.pending = Some(PendingVideoEgress::RefreshRequired);
            } else if previous.is_some() {
                // Replacing a dependent frame would make the replacement undecodable. Retire the
                // pending GOP and ask the encoder for a new independently decodable sequence.
                retired.push(identity);
                slot.awaiting_independent = true;
                slot.pending = Some(PendingVideoEgress::RefreshRequired);
            } else {
                slot.pending = Some(PendingVideoEgress::Frame(queued));
            }
            Self::mark_ready(&mut state, display);
        }
        if !self.wake_receiver() && !retired.contains(&identity) {
            // A stale service subscriber can race exact connection teardown. Once the receiver is
            // closed, this frame has no consumer and its newly prepared round must be retired by
            // the sender that still owns the connection ID.
            retired.push(identity);
        }
        retired
    }

    fn send_switch_display(&self, message: Arc<Message>) -> Vec<VideoFrameIdentity> {
        let mut retired = Vec::new();
        {
            let mut state = lock_video_egress_state(&self.state);
            state.switch_display = Some((Instant::now(), message));
            retired.extend(
                state
                    .displays
                    .values()
                    .filter_map(|slot| match &slot.pending {
                        Some(PendingVideoEgress::Frame(frame)) => Some(frame.identity()),
                        _ => None,
                    }),
            );
            state.displays.clear();
            state.ready_displays.clear();
        }
        self.wake_receiver();
        retired
    }
}

impl VideoEgressReceiver {
    fn with_connection_owner(mut self, connection_id: i32) -> Self {
        self.connection_id = Some(connection_id);
        self
    }

    fn take_of(&mut self, may_send: impl Fn(usize) -> bool) -> Option<VideoEgressItem> {
        let mut ended = Vec::new();
        let item = lock_video_egress_state(&self.state).take_of(may_send, &mut ended);
        self.retire(ended);
        item
    }

    fn retire(&self, frames: Vec<VideoFrameIdentity>) {
        if let Some(connection_id) = self.connection_id {
            for frame in frames {
                video_service::retire_video_frame_round(
                    frame.source,
                    frame.display,
                    frame.generation,
                    connection_id,
                );
            }
        }
    }

    /// When the first thing in here may go, if `opening` tells it for each display.
    fn opens(&self, now: Instant, opening: impl Fn(usize) -> Opening) -> Option<Instant> {
        let state = lock_video_egress_state(&self.state);
        if state.switch_display.is_some() {
            return Some(now);
        }
        let displays = state.ready_displays.iter();
        displays
            .filter_map(|display| match opening(*display) {
                Opening::Now => Some(now),
                Opening::At(time) => Some(time),
                Opening::Later => None,
            })
            .min()
    }

    /// The viewer has lost pictures, so what waits here may depend on them.
    fn forget(&mut self) {
        let mut waiting = Vec::new();
        {
            let mut state = lock_video_egress_state(&self.state);
            for slot in state.displays.values_mut() {
                if let Some(PendingVideoEgress::Frame(frame)) = slot.pending.take() {
                    waiting.push(frame.identity());
                }
                slot.awaiting_independent = true;
                slot.ready = false;
            }
            state.ready_displays.clear();
        }
        self.retire(waiting);
    }

    /// Returns when something has come in, or `false` if nothing can come any more.
    async fn has_changed(&mut self) -> bool {
        self.wake.recv().await.is_some()
    }

    #[cfg(test)]
    fn take_next(&mut self) -> Option<VideoEgressItem> {
        self.take_of(|_| true)
    }

    #[cfg(test)]
    pub(crate) fn try_recv(&mut self) -> Option<VideoEgressItem> {
        self.take_next()
    }
}

impl Drop for VideoEgressReceiver {
    fn drop(&mut self) {
        self.wake.close();
        let mut state = lock_video_egress_state(&self.state);
        state.switch_display = None;
        state.displays.clear();
        state.ready_displays.clear();
        drop(state);
        if let Some(connection_id) = self.connection_id {
            // This receiver is local connection-lifetime authority. Retire after closing admission
            // so a concurrent or later stale subscriber either lands in this retirement or sees
            // the closed wake and retires its exact newly prepared generation itself.
            video_service::retire_video_frame_connection(connection_id);
        }
    }
}

#[derive(Clone, Default)]
pub struct ConnInner {
    id: i32,
    tx: Option<Sender>,
    tx_video: Option<VideoEgressSender>,
    tx_audio: Option<AudioEgressSender>,
    #[cfg(target_os = "windows")]
    cm_clipboard_authority: Option<ipc::CmClipboardAuthority>,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
struct InputMouse {
    msg: MouseEvent,
    conn_id: i32,
    username: String,
    argb: u32,
    simulate: bool,
    show_cursor: bool,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
enum MessageInput {
    Mouse(InputMouse),
    Key((KeyEvent, bool)),
    SpecialKey(KeyEvent),
    Pointer((PointerDeviceEvent, i32)),
    BlockOn,
    BlockOff,
    /// The peer repeats the keys that are still held, but not the modifiers.
    ReleaseRepeating,
    Ready(tokio::sync::oneshot::Sender<()>),
    #[cfg(target_os = "windows")]
    WakeScreen,
}

fn protobuf_input_size<M: hbb_common::protobuf::Message>(message: &M) -> ResultType<usize> {
    usize::try_from(message.compute_size())
        .map_err(|_| hbb_common::anyhow::anyhow!("remote input event size is not representable"))
}

fn validate_mouse_input(event: &MouseEvent) -> ResultType<usize> {
    if event.modifiers.len() > INPUT_MODIFIER_MAX_ENTRIES {
        bail!("mouse input has too many modifiers");
    }
    let event_type = event.mask & MOUSE_TYPE_MASK;
    if event_type == MOUSE_TYPE_WHEEL || event_type == MOUSE_TYPE_TRACKPAD {
        for delta in [event.x, event.y] {
            let magnitude = delta
                .checked_abs()
                .ok_or_else(|| hbb_common::anyhow::anyhow!("scroll delta is not representable"))?;
            if magnitude > INPUT_SCROLL_MAX_DELTA {
                bail!("scroll delta exceeds its protocol limit");
            }
        }
    }
    validate_input_size(protobuf_input_size(event)?)
}

/// A whole text has no release. Viewers up to hardened.6 do not say that it goes down, and nothing would be typed.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn a_text_goes_down(event: &mut KeyEvent) {
    if matches!(event.union, Some(key_event::Union::Seq(_))) && event.mode == KeyboardMode::Legacy.into() {
        event.down = true;
    }
}

fn validate_key_input(event: &KeyEvent) -> ResultType<usize> {
    if event.modifiers.len() > INPUT_MODIFIER_MAX_ENTRIES {
        bail!("keyboard input has too many modifiers");
    }
    let mode = event
        .mode
        .enum_value()
        .map_err(|_| hbb_common::anyhow::anyhow!("keyboard input has an unknown mode"))?;
    let structurally_valid = match (mode, &event.union) {
        (KeyboardMode::Map, Some(key_event::Union::Chr(_))) => true,
        (
            KeyboardMode::Translate,
            Some(
                key_event::Union::Chr(_)
                | key_event::Union::Seq(_)
                | key_event::Union::ControlKey(_),
            ),
        ) => true,
        (KeyboardMode::Translate, Some(key_event::Union::Win2winHotkey(_))) => {
            cfg!(target_os = "windows")
        }
        (
            KeyboardMode::Legacy,
            Some(
                key_event::Union::Chr(_)
                | key_event::Union::Unicode(_)
                | key_event::Union::Seq(_)
                | key_event::Union::ControlKey(_),
            ),
        ) => true,
        _ => false,
    };
    if !structurally_valid {
        bail!("keyboard input mode and payload are inconsistent");
    }
    // Legacy mode sends characters. Map and Translate send the codes of physical keys.
    if let (
        KeyboardMode::Legacy,
        Some(key_event::Union::Chr(code) | key_event::Union::Unicode(code)),
    ) = (mode, &event.union)
    {
        if char::from_u32(*code).is_none() {
            bail!("keyboard input is not a Unicode character");
        }
    }
    #[cfg(target_os = "android")]
    validate_android_physical_key(mode, event)?;
    if let Some(key_event::Union::Win2winHotkey(code)) = &event.union {
        if event.press
            || (event.down && code & 0x0000_FFFF == 0)
            || (!event.down && code & 0x0000_FFFF != 0)
        {
            bail!("Win2win hotkey down/release shape is inconsistent");
        }
    }
    if matches!(
        &event.union,
        Some(key_event::Union::Seq(sequence)) if sequence.len() > INPUT_KEY_SEQUENCE_MAX_BYTES
    ) {
        bail!("keyboard sequence exceeds its structural limit");
    }
    validate_input_size(protobuf_input_size(event)?)
}

/// Android key codes are small positive numbers. On the desktops `validate_owned_key_event` checks
/// the codes of physical keys.
#[cfg(any(target_os = "android", test))]
fn validate_android_physical_key(mode: KeyboardMode, event: &KeyEvent) -> ResultType<()> {
    if let (
        KeyboardMode::Map | KeyboardMode::Translate,
        Some(key_event::Union::Chr(code)),
    ) = (mode, &event.union)
    {
        if *code > u32::from(u16::MAX) {
            bail!("physical key exceeds the Android key code range");
        }
    }
    Ok(())
}

fn validate_pointer_input(event: &PointerDeviceEvent) -> ResultType<usize> {
    if event.modifiers.len() > INPUT_MODIFIER_MAX_ENTRIES {
        bail!("pointer input has too many modifiers");
    }
    validate_input_size(protobuf_input_size(event)?)
}

fn validate_input_size(payload_bytes: usize) -> ResultType<usize> {
    if payload_bytes > INPUT_EVENT_MAX_BYTES {
        bail!("remote input event exceeds its byte limit");
    }
    Ok(payload_bytes.max(1))
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl MessageInput {
    fn validated_weight(&self) -> ResultType<usize> {
        let payload_bytes = match self {
            Self::Mouse(input) => validate_mouse_input(&input.msg)?
                .checked_add(input.username.len())
                .ok_or_else(|| hbb_common::anyhow::anyhow!("remote mouse input size overflow"))?,
            Self::Key((event, _)) => validate_key_input(event)?,
            Self::SpecialKey(event) => validate_key_input(event)?,
            Self::Pointer((event, _)) => validate_pointer_input(event)?,
            Self::BlockOn | Self::BlockOff | Self::ReleaseRepeating | Self::Ready(_) => 1,
            #[cfg(target_os = "windows")]
            Self::WakeScreen => 1,
        };
        validate_input_size(payload_bytes)
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
struct QueuedInput {
    input: Option<MessageInput>,
    weight: usize,
    queued_bytes: Arc<AtomicUsize>,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl Drop for QueuedInput {
    fn drop(&mut self) {
        self.queued_bytes.fetch_sub(self.weight, Ordering::AcqRel);
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
struct InputQueue {
    sender: std_mpsc::SyncSender<QueuedInput>,
    queued_bytes: Arc<AtomicUsize>,
    execution: Arc<InputExecutionGate>,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl InputQueue {
    fn try_enqueue(&self, input: MessageInput) -> ResultType<()> {
        // Publish-before-reset and close-before-publication share this short lock.
        // It never covers native execution or an await.
        let _reset = self.execution.reset.lock().unwrap();
        if self.execution.is_unavailable() || owned_input_admission_is_closed() {
            bail!("remote input worker admission is closed");
        }
        let weight = input.validated_weight()?;
        let mut current = self.queued_bytes.load(Ordering::Acquire);
        loop {
            let Some(next) = current.checked_add(weight) else {
                bail!("remote input queue byte accounting overflow");
            };
            if next > INPUT_QUEUE_MAX_BYTES {
                bail!("remote input queue reached its byte capacity");
            }
            match self.queued_bytes.compare_exchange_weak(
                current,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(observed) => current = observed,
            }
        }
        let queued = QueuedInput {
            input: Some(input),
            weight,
            queued_bytes: Arc::clone(&self.queued_bytes),
        };
        match self.sender.try_send(queued) {
            Ok(()) => Ok(()),
            Err(std_mpsc::TrySendError::Full(_)) => {
                bail!("remote input queue reached its item capacity")
            }
            Err(std_mpsc::TrySendError::Disconnected(_)) => {
                bail!("remote input worker is unavailable")
            }
        }
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
struct InputWorker {
    execution: Arc<InputExecutionGate>,
    completion: Arc<InputWorkerCompletion>,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn set_peer_keyboard_disabled(
    current: &mut bool,
    disabled: bool,
    worker: Option<&InputWorker>,
) -> ResultType<()> {
    if worker.map(|worker| worker.execution.is_unavailable()).unwrap_or(false) {
        bail!("remote input cleanup is pending or its worker has stopped");
    }
    if *current == disabled {
        return Ok(());
    }
    *current = disabled;
    if disabled {
        if let Some(worker) = worker {
            worker.release_input().await?;
        }
    }
    Ok(())
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl InputWorker {
    async fn release_input(&self) -> ResultType<()> {
        let receiver = self.execution.request_reset()?;
        if matches!(tokio::time::timeout(Duration::from_secs(5), receiver).await, Ok(Ok(())))
            && !self.execution.is_cancelled()
        {
            return Ok(());
        }
        // An initiating deadline closes admission; it cannot detach native cleanup.
        self.execution.cancel();
        let completion = Arc::clone(&self.completion);
        match tokio::task::spawn_blocking(move || completion.wait()).await {
            Ok(true) => bail!("remote input cleanup did not acknowledge its request"),
            Ok(false) => bail!("remote input worker failed during cleanup"),
            Err(error) => bail!("remote input cleanup join failed: {error}"),
        }
    }
}

const INPUT_EXECUTION_CANCELLED: usize = 1;
const INPUT_EXECUTION_RESETTING: usize = 2;
const INPUT_EXECUTION_ACTIVE: usize = 4;

#[cfg(not(any(target_os = "android", target_os = "ios")))]
struct InputWorkerCompletion {
    result: StdMutex<Option<bool>>,
    changed: Condvar,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl InputWorkerCompletion {
    fn new() -> Self {
        Self {
            result: StdMutex::new(None),
            changed: Condvar::new(),
        }
    }

    fn complete(&self, succeeded: bool) {
        let mut result = self.lock_result();
        *result = Some(succeeded);
        self.changed.notify_all();
    }

    fn wait(&self) -> bool {
        let mut result = self.lock_result();
        loop {
            if let Some(succeeded) = *result {
                return succeeded;
            }
            result = match self.changed.wait(result) {
                Ok(result) => result,
                Err(poisoned) => {
                    log::error!("remote input worker completion wait was poisoned");
                    poisoned.into_inner()
                }
            };
        }
    }

    fn lock_result(&self) -> std::sync::MutexGuard<'_, Option<bool>> {
        match self.result.lock() {
            Ok(result) => result,
            Err(poisoned) => {
                log::error!("remote input worker completion state was poisoned");
                poisoned.into_inner()
            }
        }
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn spawn_input_worker_supervisor(
    name: String,
    queued_bytes: Arc<AtomicUsize>,
) -> std::io::Result<(
    std_mpsc::SyncSender<std::thread::JoinHandle<()>>,
    Arc<InputWorkerCompletion>,
    Arc<InputWorkAdmission>,
)> {
    let admission = Arc::new(InputWorkAdmission::new().map_err(|err| {
        std::io::Error::new(std::io::ErrorKind::BrokenPipe, err.to_string())
    })?);
    let supervisor_admission = Arc::clone(&admission);
    let (join_tx, join_rx) = std_mpsc::sync_channel::<std::thread::JoinHandle<()>>(1);
    let completion = Arc::new(InputWorkerCompletion::new());
    let supervisor_completion = Arc::clone(&completion);
    std::thread::Builder::new().name(name).spawn(move || {
        let succeeded = match join_rx.recv() {
            Ok(join) => {
                let succeeded = join.join().is_ok();
                if !succeeded {
                    log::error!("remote input worker panicked before supervisor join");
                }
                succeeded
            }
            Err(_) => {
                log::error!("remote input worker handle was not delivered to its supervisor");
                false
            }
        };
        let remaining = queued_bytes.load(Ordering::Acquire);
        if remaining != 0 {
            log::error!(
                "remote input worker exited with {remaining} bytes still charged to its queue"
            );
        }
        supervisor_completion.complete(succeeded);
        drop(supervisor_admission);
    })?;
    Ok((join_tx, completion, admission))
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Default)]
struct InputExecutionGate {
    state: AtomicUsize,
    reset: StdMutex<Option<tokio::sync::oneshot::Sender<()>>>,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
struct InputDispatchGuard<'a> {
    gate: &'a InputExecutionGate,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl Drop for InputDispatchGuard<'_> {
    fn drop(&mut self) {
        self.gate
            .state
            .fetch_sub(INPUT_EXECUTION_ACTIVE, Ordering::AcqRel);
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl InputExecutionGate {
    fn is_cancelled(&self) -> bool {
        self.state.load(Ordering::Acquire) & INPUT_EXECUTION_CANCELLED != 0
    }

    fn is_resetting(&self) -> bool {
        self.state.load(Ordering::Acquire) & INPUT_EXECUTION_RESETTING != 0
    }

    fn is_unavailable(&self) -> bool {
        self.state.load(Ordering::Acquire)
            & (INPUT_EXECUTION_CANCELLED | INPUT_EXECUTION_RESETTING) != 0
    }

    fn request_reset(&self) -> ResultType<tokio::sync::oneshot::Receiver<()>> {
        let mut pending = self.reset.lock().unwrap();
        let mut state = self.state.load(Ordering::Acquire);
        loop {
            if state & (INPUT_EXECUTION_CANCELLED | INPUT_EXECUTION_RESETTING) != 0 {
                bail!("remote input cleanup cannot be admitted");
            }
            match self.state.compare_exchange_weak(
                state, state | INPUT_EXECUTION_RESETTING, Ordering::AcqRel, Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(observed) => state = observed,
            }
        }
        let (sender, receiver) = tokio::sync::oneshot::channel();
        *pending = Some(sender);
        Ok(receiver)
    }

    fn take_reset(&self) -> Option<tokio::sync::oneshot::Sender<()>> {
        self.reset.lock().unwrap().take()
    }

    fn finish_reset(&self, sender: tokio::sync::oneshot::Sender<()>) -> bool {
        if self.state.compare_exchange(
            INPUT_EXECUTION_RESETTING, 0, Ordering::AcqRel, Ordering::Acquire,
        ).is_ok() && sender.send(()).is_ok() {
            true
        } else {
            self.cancel();
            false
        }
    }

    fn cancel(&self) {
        // Revocation is nonblocking. A successful dispatch CAS defines an operation as
        // started/admitted even if its native body enters later; no operation can start after this.
        self.state
            .fetch_or(INPUT_EXECUTION_CANCELLED, Ordering::AcqRel);
    }

    fn dispatch(&self, action: impl FnOnce()) -> bool {
        self.dispatch_with_admission_hook(|| {}, action)
    }

    fn dispatch_with_admission_hook(&self, admitted: impl FnOnce(), action: impl FnOnce()) -> bool {
        let mut state = self.state.load(Ordering::Acquire);
        loop {
            if state & (INPUT_EXECUTION_CANCELLED | INPUT_EXECUTION_RESETTING) != 0 {
                return false;
            }
            let Some(active) = state.checked_add(INPUT_EXECUTION_ACTIVE) else {
                log::error!("remote input execution admission overflow");
                return false;
            };
            match self.state.compare_exchange_weak(
                state,
                active,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(observed) => state = observed,
            }
        }
        // This CAS is the operation's start/admission point; native execution may follow later.
        admitted();
        let _dispatch = InputDispatchGuard { gate: self };
        action();
        true
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Default)]
struct InputOwnerState {
    count: usize,
    transition_uncertain: bool,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Default)]
struct InputKeyOwnerRegistry {
    owners: StdMutex<HashMap<OwnedPhysicalKey, InputOwnerState>>,
    mouse_buttons: StdMutex<HashMap<OwnedMouseButton, InputOwnerState>>,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl InputKeyOwnerRegistry {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<OwnedPhysicalKey, InputOwnerState>> {
        match self.owners.lock() {
            Ok(owners) => owners,
            Err(poisoned) => {
                log::error!("remote input key-owner registry was poisoned");
                poisoned.into_inner()
            }
        }
    }

    fn lock_mouse_buttons(
        &self,
    ) -> std::sync::MutexGuard<'_, HashMap<OwnedMouseButton, InputOwnerState>> {
        match self.mouse_buttons.lock() {
            Ok(buttons) => buttons,
            Err(poisoned) => {
                log::error!("remote input mouse-button owner registry was poisoned");
                poisoned.into_inner()
            }
        }
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
lazy_static::lazy_static! {
    static ref INPUT_KEY_OWNERS: Arc<InputKeyOwnerRegistry> = Default::default();
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
struct InputKeyOwnership {
    registry: Arc<InputKeyOwnerRegistry>,
    held: HashSet<OwnedPhysicalKey>,
    held_mouse_buttons: HashSet<OwnedMouseButton>,
}

#[cfg(all(test, target_os = "linux"))]
#[path = "input_release_native_tests.rs"]
mod input_release_native_tests;

#[cfg(all(test, target_os = "linux"))]
#[path = "input_lifetime_native_tests.rs"]
mod input_lifetime_native_tests;

#[cfg(all(test, target_os = "linux"))]
#[path = "cursor_lifetime_native_tests.rs"]
mod cursor_lifetime_native_tests;

#[cfg(all(test, target_os = "linux"))]
#[path = "connection_workers_native_tests.rs"]
mod connection_workers_native_tests;

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl InputKeyOwnership {
    fn new(registry: Arc<InputKeyOwnerRegistry>) -> Self {
        Self {
            registry,
            held: HashSet::new(),
            held_mouse_buttons: HashSet::new(),
        }
    }

    fn dispatch(
        &mut self,
        event: &KeyEvent,
        mut action: impl FnMut(&KeyEvent, &[ControlKey]) -> ResultType<()>,
    ) -> ResultType<bool> {
        let registry = Arc::clone(&self.registry);
        let mut owners = registry.lock();
        validate_owned_key_event(event)?;
        #[cfg(target_os = "windows")]
        let mut pinned_event = event.clone();
        #[cfg(target_os = "windows")]
        pin_owned_key_event(&mut pinned_event)?;
        #[cfg(target_os = "windows")]
        let event = &pinned_event;
        let key = owned_physical_key(event);
        let releasing_uncertain_key = key.as_ref().map_or(false, |key| {
            !event.down
                && self.held.contains(key)
                && owners
                    .get(key)
                    .map_or(false, |state| state.transition_uncertain)
        });
        if owners.values().any(|state| state.transition_uncertain) && !releasing_uncertain_key {
            bail!("an aggregate physical key transition is uncertain");
        }
        if registry
            .lock_mouse_buttons()
            .values()
            .any(|state| state.transition_uncertain)
        {
            bail!("an aggregate mouse-button transition is uncertain");
        }
        let Some(key) = key else {
            self.dispatch_action(event, &owners, &mut action)?;
            return Ok(true);
        };
        if event.down {
            if self.held.contains(&key) {
                if owners
                    .get(&key)
                    .map_or(true, |state| state.transition_uncertain)
                {
                    bail!("physical key transition is uncertain");
                }
                self.dispatch_action(event, &owners, &mut action)?;
                return Ok(true);
            }
            if owners
                .get(&key)
                .map_or(false, |state| state.transition_uncertain)
            {
                bail!("physical key transition is uncertain");
            }
            let first_owner = !owners.contains_key(&key);
            self.held.insert(key);
            let state = owners.entry(key).or_default();
            state.count += 1;
            if first_owner {
                state.transition_uncertain = true;
                self.dispatch_action(event, &owners, &mut action)?;
                let Some(state) = owners.get_mut(&key) else {
                    bail!("physical key ownership disappeared after key-down");
                };
                state.transition_uncertain = false;
            }
            return Ok(first_owner);
        }
        if !self.held.contains(&key) {
            return Ok(false);
        }
        let final_owner = owners.get(&key).map(|state| state.count) == Some(1);
        if final_owner {
            // Do not retire either ownership record until native release reports success.
            if let Some(state) = owners.get_mut(&key) {
                state.transition_uncertain = true;
            }
            self.dispatch_action(event, &owners, &mut action)?;
        }
        self.held.remove(&key);
        Self::release_owner(&mut owners, &key);
        Ok(final_owner)
    }

    fn dispatch_press(
        &mut self,
        event: &KeyEvent,
        mut action: impl FnMut(&KeyEvent, &[ControlKey]) -> ResultType<()>,
    ) -> ResultType<()> {
        let registry = Arc::clone(&self.registry);
        let mut owners = registry.lock();
        validate_owned_key_event(event)?;
        if owners.values().any(|state| state.transition_uncertain) {
            bail!("an aggregate physical key transition is uncertain");
        }
        if registry
            .lock_mouse_buttons()
            .values()
            .any(|state| state.transition_uncertain)
        {
            bail!("an aggregate mouse-button transition is uncertain");
        }
        let mut event = event.clone();
        #[cfg(target_os = "windows")]
        pin_owned_key_event(&mut event)?;
        event.press = false;
        event.down = true;
        let Some(key) = owned_physical_key(&event) else {
            return self.dispatch_action(&event, &owners, &mut action);
        };
        if self.held.contains(&key) || owners.contains_key(&key) {
            bail!("physical press is ambiguous while the key is already owned");
        }
        self.held.insert(key);
        owners.insert(
            key,
            InputOwnerState {
                count: 1,
                transition_uncertain: true,
            },
        );
        self.dispatch_action(&event, &owners, &mut action)?;
        if let Some(state) = owners.get_mut(&key) {
            state.transition_uncertain = false;
        }
        event.down = false;
        if let Some(state) = owners.get_mut(&key) {
            state.transition_uncertain = true;
        }
        self.dispatch_action(&event, &owners, &mut action)?;
        self.held.remove(&key);
        Self::release_owner(&mut owners, &key);
        Ok(())
    }

    fn dispatch_action(
        &self,
        event: &KeyEvent,
        owners: &HashMap<OwnedPhysicalKey, InputOwnerState>,
        action: &mut impl FnMut(&KeyEvent, &[ControlKey]) -> ResultType<()>,
    ) -> ResultType<()> {
        let preserve_modifiers = owners
            .keys()
            .filter_map(owned_physical_modifier)
            .collect::<Vec<_>>();
        let mut event = event.clone();
        for modifier in &preserve_modifiers {
            if !event
                .modifiers
                .iter()
                .any(|candidate| candidate.value() == modifier.value())
            {
                event.modifiers.push((*modifier).into());
            }
        }
        action(&event, &preserve_modifiers)
    }

    fn dispatch_mouse(
        &mut self,
        event: &MouseEvent,
        native: bool,
        action: impl FnOnce(&MouseEvent, &[ControlKey], bool) -> ResultType<()>,
    ) -> ResultType<()> {
        let registry = Arc::clone(&self.registry);
        let owners = registry.lock();
        if owners.values().any(|state| state.transition_uncertain) {
            bail!("an aggregate physical key transition is uncertain");
        }
        let mut event = event.clone();
        Self::merge_owned_modifiers(&mut event.modifiers, &owners);
        let preserve_modifiers = owners
            .keys()
            .filter_map(owned_physical_modifier)
            .collect::<Vec<_>>();
        if !native {
            return action(&event, &preserve_modifiers, true);
        }
        let mut button_owners = registry.lock_mouse_buttons();
        let transition = owned_mouse_button(&event);
        let releasing_uncertain_button = transition.map_or(false, |(button, down)| {
            !down
                && self.held_mouse_buttons.contains(&button)
                && button_owners
                    .get(&button)
                    .map_or(false, |state| state.transition_uncertain)
        });
        if button_owners
            .values()
            .any(|state| state.transition_uncertain)
            && !releasing_uncertain_button
        {
            bail!("an aggregate mouse-button transition is uncertain");
        }
        let Some((button, down)) = transition else {
            return action(&event, &preserve_modifiers, true);
        };
        if down {
            if button_owners
                .get(&button)
                .map_or(false, |state| state.transition_uncertain)
            {
                bail!("mouse-button transition is uncertain");
            }
            if !self.held_mouse_buttons.insert(button) {
                return action(&event, &preserve_modifiers, false);
            }
            let first_owner = !button_owners.contains_key(&button);
            let state = button_owners.entry(button).or_default();
            state.count += 1;
            if first_owner {
                state.transition_uncertain = true;
                action(&event, &preserve_modifiers, true)?;
                let Some(state) = button_owners.get_mut(&button) else {
                    bail!("mouse-button ownership disappeared after button-down");
                };
                state.transition_uncertain = false;
            } else {
                action(&event, &preserve_modifiers, false)?;
            }
            return Ok(());
        }
        if !self.held_mouse_buttons.contains(&button) {
            return action(&event, &preserve_modifiers, false);
        }
        let final_owner = button_owners.get(&button).map(|state| state.count) == Some(1);
        if final_owner {
            if let Some(state) = button_owners.get_mut(&button) {
                state.transition_uncertain = true;
            }
        }
        action(&event, &preserve_modifiers, final_owner)?;
        self.held_mouse_buttons.remove(&button);
        Self::release_mouse_button_owner(&mut button_owners, button);
        Ok(())
    }

    fn dispatch_pointer(
        &self,
        event: &PointerDeviceEvent,
        action: impl FnOnce(&PointerDeviceEvent) -> ResultType<()>,
    ) -> ResultType<()> {
        let registry = Arc::clone(&self.registry);
        let owners = registry.lock();
        if owners.values().any(|state| state.transition_uncertain) {
            bail!("an aggregate physical key transition is uncertain");
        }
        if registry
            .lock_mouse_buttons()
            .values()
            .any(|state| state.transition_uncertain)
        {
            bail!("an aggregate mouse-button transition is uncertain");
        }
        let mut event = event.clone();
        Self::merge_owned_modifiers(&mut event.modifiers, &owners);
        action(&event)
    }

    fn held_modifiers(&self) -> Vec<ControlKey> {
        self.held.iter().filter_map(owned_physical_modifier).collect()
    }

    fn merge_owned_modifiers(
        modifiers: &mut Vec<hbb_common::protobuf::EnumOrUnknown<ControlKey>>,
        owners: &HashMap<OwnedPhysicalKey, InputOwnerState>,
    ) {
        for modifier in owners.keys().filter_map(owned_physical_modifier) {
            if !modifiers
                .iter()
                .any(|candidate| candidate.value() == modifier.value())
            {
                modifiers.push(modifier.into());
            }
        }
    }

    fn release_all(
        &mut self,
        action: impl FnMut(&OwnedPhysicalKey) -> ResultType<()>,
    ) -> ResultType<()> {
        self.release_those(|_| true, action)
    }

    fn release_those(
        &mut self,
        which: impl Fn(&OwnedPhysicalKey) -> bool,
        mut action: impl FnMut(&OwnedPhysicalKey) -> ResultType<()>,
    ) -> ResultType<()> {
        let registry = Arc::clone(&self.registry);
        let mut owners = registry.lock();
        let held_keys = self.held.iter().copied().filter(|key| which(key)).collect::<Vec<_>>();
        for key in held_keys {
            let Some(state) = owners.get_mut(&key) else {
                bail!("remote input key has no aggregate owner during teardown");
            };
            if state.count == 0 {
                bail!("remote input key has an empty aggregate lease during teardown");
            }
            if state.count == 1 {
                // Retain both leases on failure or unwind, including uncertain presses.
                state.transition_uncertain = true;
                action(&key)?;
            }
            self.held.remove(&key);
            Self::release_owner(&mut owners, &key);
        }
        Ok(())
    }

    fn release_all_mouse_buttons(
        &mut self,
        mut action: impl FnMut(OwnedMouseButton) -> ResultType<()>,
    ) -> ResultType<()> {
        let registry = Arc::clone(&self.registry);
        let mut owners = registry.lock_mouse_buttons();
        let held_buttons = self.held_mouse_buttons.iter().copied().collect::<Vec<_>>();
        for button in held_buttons {
            if owners.get(&button).map(|state| state.count) == Some(1) {
                if let Some(state) = owners.get_mut(&button) {
                    state.transition_uncertain = true;
                }
                action(button)?;
            }
            self.held_mouse_buttons.remove(&button);
            Self::release_mouse_button_owner(&mut owners, button);
        }
        Ok(())
    }

    fn release_remaining(&mut self) -> ResultType<()> {
        self.release_all(release_owned_physical_key)?;
        self.release_all_mouse_buttons(|button| {
            if let Err(first_err) = release_owned_mouse_button(button) {
                if let Err(retry_err) = release_owned_mouse_button(button) {
                    bail!(
                        "mouse-button release failed twice: first={first_err}, retry={retry_err}"
                    );
                }
                log::warn!("mouse-button release required a retry: {first_err}");
            }
            Ok(())
        })
    }

    fn release_mouse_button_owner(
        owners: &mut HashMap<OwnedMouseButton, InputOwnerState>,
        button: OwnedMouseButton,
    ) -> bool {
        let Some(count) = owners.get_mut(&button) else {
            log::error!("remote mouse-button ownership was released without an aggregate owner");
            return false;
        };
        if count.count <= 1 {
            owners.remove(&button);
            true
        } else {
            count.count -= 1;
            false
        }
    }

    fn release_owner(
        owners: &mut HashMap<OwnedPhysicalKey, InputOwnerState>,
        key: &OwnedPhysicalKey,
    ) -> bool {
        let Some(count) = owners.get_mut(key) else {
            log::error!("remote input key ownership was released without an aggregate owner");
            return false;
        };
        match count.count {
            0 => {
                log::error!("remote input key ownership aggregate reached zero prematurely");
                owners.remove(key);
                false
            }
            1 => {
                owners.remove(key);
                true
            }
            _ => {
                count.count -= 1;
                false
            }
        }
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
struct InputWorkerCleanup {
    conn_id: i32,
    keys: InputKeyOwnership,
    _native: InputDispatchLease,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Default)]
struct InputBlockState {
    owners: HashSet<i32>,
    applied: bool,
    released_at: Option<Instant>,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Default)]
struct InputBlockOwnerRegistry {
    state: StdMutex<InputBlockState>,
}

/// Ctrl+Alt+Del lifts a block on Windows. The person at the machine then has this long to end privacy
/// mode before the peer can block again, because the peer must first release its own block.
const NO_NEW_INPUT_BLOCK_FOR: Duration = Duration::from_secs(15);

#[cfg(target_os = "windows")]
fn apply_block_input(blocked: bool) -> (bool, String) {
    match dispatch_windows_owned_input(move || Ok(crate::platform::block_input(blocked))) {
        Ok(result) => result,
        Err(err) => (false, format!("Windows owned-input executor failed: {err}")),
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn apply_block_input(blocked: bool) -> (bool, String) {
    crate::platform::block_input(blocked)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl InputBlockOwnerRegistry {
    fn set(&self, conn_id: i32, blocked: bool) -> (bool, String) {
        self.set_with(conn_id, blocked, apply_block_input)
    }

    fn was_released_within(&self, time: Duration) -> bool {
        let state = match self.state.lock() {
            Ok(state) => state,
            Err(poisoned) => poisoned.into_inner(),
        };
        state
            .released_at
            .map_or(false, |released_at| released_at.elapsed() < time)
    }

    fn set_with(
        &self,
        conn_id: i32,
        blocked: bool,
        mut apply: impl FnMut(bool) -> (bool, String),
    ) -> (bool, String) {
        let mut state = match self.state.lock() {
            Ok(state) => state,
            Err(poisoned) => {
                log::error!("remote block-input owner registry was poisoned");
                poisoned.into_inner()
            }
        };
        if blocked {
            if state.owners.contains(&conn_id) {
                return (true, String::new());
            }
            if !state.applied {
                let result = apply(true);
                if !result.0 {
                    return result;
                }
                state.applied = true;
            }
            state.owners.insert(conn_id);
            return (true, String::new());
        }
        state.owners.remove(&conn_id);
        if state.owners.is_empty() && state.applied {
            let result = apply(false);
            if result.0 {
                state.applied = false;
                state.released_at = Some(Instant::now());
            }
            return result;
        }
        (true, String::new())
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn release_block_owner_with_retry(
    registry: &InputBlockOwnerRegistry,
    conn_id: i32,
    mut apply: impl FnMut(bool) -> (bool, String),
) -> ResultType<()> {
    let (released, details) = registry.set_with(conn_id, false, &mut apply);
    if released {
        return Ok(());
    }
    log::error!("Failed to release local input; retrying aggregate transition: {details}");
    let (retried, retry_details) = registry.set_with(conn_id, false, apply);
    if retried {
        Ok(())
    } else {
        bail!("could not prove local input was unblocked: {retry_details}")
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
lazy_static::lazy_static! {
    static ref INPUT_BLOCK_OWNERS: InputBlockOwnerRegistry = Default::default();
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn run_input_cleanup_action(context: &str, action: impl FnOnce()) -> bool {
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(action)).is_ok() {
        true
    } else {
        log::error!("remote input cleanup panicked while {context}");
        false
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl Drop for InputWorkerCleanup {
    fn drop(&mut self) {
        if !run_input_cleanup_action("releasing blocked local input", || {
            if let Err(err) =
                release_block_owner_with_retry(&INPUT_BLOCK_OWNERS, self.conn_id, apply_block_input)
            {
                log::error!("Could not prove local input was unblocked during teardown: {err}");
                std::process::abort();
            }
        }) {
            std::process::abort();
        }
        if !run_input_cleanup_action("releasing owned keys and buttons", || {
            if let Err(err) = self.keys.release_remaining() {
                log::error!("Could not prove release of all remote-owned keys: {err}");
                std::process::abort();
            }
        }) {
            std::process::abort();
        }
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SpecialKeyAction {
    CtrlAltDel,
    LockScreen,
}

/// A held key repeats itself, at the latest after this pause. The system chooses it, and the longest one is a second.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
const SPECIAL_KEY_REPEATS_WITHIN: Duration = Duration::from_millis(1100);

/// When these two were pressed the last time. No viewer says that they are released: its menu has only a press for them. So a pause
/// tells the next press from the repetition of a held key.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Default)]
struct SpecialKeyState {
    ctrl_alt_del: Option<Instant>,
    lock_screen: Option<Instant>,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl SpecialKeyState {
    fn action(event: &KeyEvent) -> Option<SpecialKeyAction> {
        let Some(key_event::Union::ControlKey(key)) = &event.union else {
            return None;
        };
        if key.value() == ControlKey::CtrlAltDel.value() {
            Some(SpecialKeyAction::CtrlAltDel)
        } else if key.value() == ControlKey::LockScreen.value() {
            Some(SpecialKeyAction::LockScreen)
        } else {
            None
        }
    }

    fn observe(&mut self, event: &KeyEvent, now: Instant) -> Option<Option<SpecialKeyAction>> {
        let action = Self::action(event)?;
        let last = match action {
            SpecialKeyAction::CtrlAltDel => &mut self.ctrl_alt_del,
            SpecialKeyAction::LockScreen => &mut self.lock_screen,
        };
        if event.press {
            return Some(Some(action));
        }
        if !event.down {
            *last = None;
            return Some(None);
        }
        let repeats = last.map_or(false, |last| now.saturating_duration_since(last) < SPECIAL_KEY_REPEATS_WITHIN);
        *last = Some(now);
        Some((!repeats).then_some(action))
    }
}

#[cfg(target_os = "windows")]
fn dispatch_windows_service_owned_sas(
    runtime: &tokio::runtime::Handle,
    execution: &InputExecutionGate,
) {
    let (result_tx, result_rx) = std_mpsc::sync_channel(1);
    let task = runtime.spawn(async move {
        let result = ipc::request_windows_service_owned_sas().await;
        if result_tx.send(result).is_err() {
            log::debug!("Ctrl+Alt+Del result receiver ended before service dispatch completed");
        }
    });
    let mut cancellation_requested = false;
    loop {
        match result_rx.recv_timeout(std::time::Duration::from_millis(50)) {
            Ok(Ok(())) => return,
            Ok(Err(err)) => {
                log::warn!(
                    "Service-owned Ctrl+Alt+Del dispatch did not reach a known accepted result: {err}"
                );
                return;
            }
            Err(std_mpsc::RecvTimeoutError::Disconnected) => return,
            Err(std_mpsc::RecvTimeoutError::Timeout) => {
                if execution.is_cancelled() && !cancellation_requested {
                    cancellation_requested = true;
                    task.abort();
                }
            }
        }
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn try_enqueue_input(queue: &InputQueue, input: MessageInput) -> ResultType<()> {
    queue.try_enqueue(input)
}

#[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
mod desktop_input_queue_tests {
    use super::*;
    use crate::input::{
        MOUSE_BUTTON_LEFT, MOUSE_BUTTON_RIGHT, MOUSE_TYPE_DOWN, MOUSE_TYPE_MASK,
        MOUSE_TYPE_TRACKPAD, MOUSE_TYPE_UP, MOUSE_TYPE_WHEEL,
    };

    #[test]
    fn desktop_input_queue_fails_closed_when_full_or_disconnected() {
        let (sender, receiver) = std_mpsc::sync_channel(1);
        let queued_bytes = Arc::new(AtomicUsize::new(0));
        let queue = InputQueue {
            sender,
            queued_bytes: Arc::clone(&queued_bytes),
            execution: Arc::new(InputExecutionGate::default()),
        };
        assert!(try_enqueue_input(&queue, MessageInput::BlockOn).is_ok());
        assert!(try_enqueue_input(&queue, MessageInput::BlockOff).is_err());

        let received = receiver.recv().unwrap();
        assert!(matches!(
            received.input.as_ref(),
            Some(MessageInput::BlockOn)
        ));
        drop(received);
        assert_eq!(queued_bytes.load(Ordering::Acquire), 0);
        drop(receiver);
        assert!(try_enqueue_input(&queue, MessageInput::BlockOff).is_err());
        assert_eq!(queued_bytes.load(Ordering::Acquire), 0);
    }

    #[test]
    fn desktop_input_queue_rejects_oversized_key_sequences() {
        let (sender, _receiver) = std_mpsc::sync_channel(1);
        let queue = InputQueue {
            sender,
            queued_bytes: Arc::new(AtomicUsize::new(0)),
            execution: Arc::new(InputExecutionGate::default()),
        };
        let mut event = KeyEvent::new();
        event.set_seq("x".repeat(INPUT_KEY_SEQUENCE_MAX_BYTES + 1));
        assert!(try_enqueue_input(&queue, MessageInput::Key((event, false))).is_err());
    }

    #[test]
    fn desktop_input_validators_enforce_structural_and_serialized_boundaries() {
        let mut mouse = MouseEvent::new();
        let mut key = KeyEvent::new();
        key.set_control_key(ControlKey::Alt);
        let mut pointer = PointerDeviceEvent::new();
        for _ in 0..INPUT_MODIFIER_MAX_ENTRIES {
            mouse.modifiers.push(ControlKey::Alt.into());
            key.modifiers.push(ControlKey::Alt.into());
            pointer.modifiers.push(ControlKey::Alt.into());
        }
        assert!(validate_mouse_input(&mouse).is_ok());
        assert!(validate_key_input(&key).is_ok());
        assert!(validate_pointer_input(&pointer).is_ok());

        mouse.modifiers.push(ControlKey::Alt.into());
        key.modifiers.push(ControlKey::Alt.into());
        pointer.modifiers.push(ControlKey::Alt.into());
        assert!(validate_mouse_input(&mouse).is_err());
        assert!(validate_key_input(&key).is_err());
        assert!(validate_pointer_input(&pointer).is_err());

        // A viewer of hardened.6 sends a text like this. The release of a key stays one.
        let mut sequence = KeyEvent::new();
        sequence.set_seq("x".repeat(INPUT_KEY_SEQUENCE_MAX_BYTES));
        a_text_goes_down(&mut sequence);
        let mut release = KeyEvent::new();
        release.set_chr('x'.into());
        a_text_goes_down(&mut release);
        assert!(sequence.down && !release.down);
        assert!(validate_key_input(&sequence).is_ok());
        sequence.set_seq("x".repeat(INPUT_KEY_SEQUENCE_MAX_BYTES + 1));
        assert!(validate_key_input(&sequence).is_err());
        let mut inconsistent = KeyEvent::new();
        inconsistent.mode = KeyboardMode::Map.into();
        inconsistent.set_seq("not a raw-position key".to_owned());
        assert!(validate_key_input(&inconsistent).is_err());
        assert_eq!(
            validate_input_size(INPUT_EVENT_MAX_BYTES).unwrap(),
            INPUT_EVENT_MAX_BYTES
        );
        assert!(validate_input_size(INPUT_EVENT_MAX_BYTES + 1).is_err());
    }

    #[test]
    fn key_validation_admits_only_unicode_characters_in_legacy_mode() {
        let key = |mode: KeyboardMode, union| {
            let mut event = KeyEvent::new();
            event.mode = mode.into();
            event.union = Some(union);
            event
        };
        for union in [key_event::Union::Chr, key_event::Union::Unicode] {
            for code in ['a' as u32, 0xd7ff, 0xe000, 0x1f600, 0x10_ffff] {
                assert!(validate_key_input(&key(KeyboardMode::Legacy, union(code))).is_ok());
            }
            for code in [0xd800, 0xdfff, 0x11_0000, u32::MAX] {
                assert!(validate_key_input(&key(KeyboardMode::Legacy, union(code))).is_err());
            }
        }
        // A physical key has no character, so its code may be one that is not a character.
        for mode in [KeyboardMode::Map, KeyboardMode::Translate] {
            let accepted = |code| {
                let event = key(mode, key_event::Union::Chr(code));
                assert!(validate_key_input(&event).is_ok());
                validate_android_physical_key(mode, &event).is_ok()
            };
            assert!(accepted(0));
            assert!(accepted(0xd800));
            assert!(accepted(0xffff));
            assert!(!accepted(0x1_0000));
            assert!(!accepted(u32::MAX));
        }
    }

    #[test]
    fn desktop_scroll_validation_enforces_checked_protocol_bounds() {
        for event_type in [MOUSE_TYPE_WHEEL, MOUSE_TYPE_TRACKPAD] {
            for delta in [-INPUT_SCROLL_MAX_DELTA, INPUT_SCROLL_MAX_DELTA] {
                let mut event = MouseEvent::new();
                event.mask = event_type;
                event.x = delta;
                event.y = -delta;
                assert!(validate_mouse_input(&event).is_ok());
            }

            for delta in [
                INPUT_SCROLL_MAX_DELTA + 1,
                -INPUT_SCROLL_MAX_DELTA - 1,
                i32::MIN,
            ] {
                let mut event = MouseEvent::new();
                event.mask = event_type;
                event.x = delta;
                assert!(validate_mouse_input(&event).is_err());
            }
        }
    }

    #[test]
    fn desktop_input_queue_enforces_item_capacity_and_releases_all_charges() {
        let (sender, receiver) = std_mpsc::sync_channel(INPUT_QUEUE_CAPACITY);
        let queued_bytes = Arc::new(AtomicUsize::new(0));
        let queue = InputQueue {
            sender,
            queued_bytes: Arc::clone(&queued_bytes),
            execution: Arc::new(InputExecutionGate::default()),
        };
        for _ in 0..INPUT_QUEUE_CAPACITY {
            try_enqueue_input(&queue, MessageInput::BlockOn).unwrap();
        }
        assert_eq!(queued_bytes.load(Ordering::Acquire), INPUT_QUEUE_CAPACITY);
        assert!(try_enqueue_input(&queue, MessageInput::BlockOff).is_err());
        assert_eq!(queued_bytes.load(Ordering::Acquire), INPUT_QUEUE_CAPACITY);

        assert_eq!(receiver.try_iter().count(), INPUT_QUEUE_CAPACITY);
        assert_eq!(queued_bytes.load(Ordering::Acquire), 0);
    }

    #[test]
    fn desktop_input_queue_byte_accounting_is_checked_and_rolls_back_on_failure() {
        let (sender, receiver) = std_mpsc::sync_channel(1);
        let queued_bytes = Arc::new(AtomicUsize::new(INPUT_QUEUE_MAX_BYTES - 1));
        let execution = Arc::new(InputExecutionGate::default());
        let queue = InputQueue {
            sender,
            queued_bytes: Arc::clone(&queued_bytes),
            execution: Arc::clone(&execution),
        };
        try_enqueue_input(&queue, MessageInput::BlockOn).unwrap();
        assert_eq!(queued_bytes.load(Ordering::Acquire), INPUT_QUEUE_MAX_BYTES);
        assert!(try_enqueue_input(&queue, MessageInput::BlockOff).is_err());
        assert_eq!(queued_bytes.load(Ordering::Acquire), INPUT_QUEUE_MAX_BYTES);
        drop(receiver.recv().unwrap());
        assert_eq!(
            queued_bytes.load(Ordering::Acquire),
            INPUT_QUEUE_MAX_BYTES - 1
        );

        queued_bytes.store(usize::MAX, Ordering::Release);
        assert!(try_enqueue_input(&queue, MessageInput::BlockOff).is_err());
        assert_eq!(queued_bytes.load(Ordering::Acquire), usize::MAX);
        queued_bytes.store(0, Ordering::Release);

        execution.cancel();
        assert!(try_enqueue_input(&queue, MessageInput::BlockOff).is_err());
        assert_eq!(queued_bytes.load(Ordering::Acquire), 0);
    }

    #[test]
    fn desktop_input_cancellation_is_nonblocking_and_closes_admission() {
        let gate = Arc::new(InputExecutionGate::default());
        let (admitted_tx, admitted_rx) = std_mpsc::channel();
        let (started_tx, started_rx) = std_mpsc::channel();
        let (release_tx, release_rx) = std_mpsc::channel();
        let dispatch_gate = Arc::clone(&gate);
        let dispatch = std::thread::spawn(move || {
            dispatch_gate.dispatch_with_admission_hook(
                || {
                    admitted_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                },
                || {
                    started_tx.send(()).unwrap();
                },
            )
        });
        admitted_rx.recv().unwrap();

        gate.cancel();
        assert!(gate.is_cancelled());
        assert!(!gate.dispatch(|| panic!("work was admitted after cancellation")));
        assert!(started_rx
            .recv_timeout(std::time::Duration::from_millis(50))
            .is_err());

        release_tx.send(()).unwrap();
        started_rx.recv().unwrap();
        assert!(dispatch.join().unwrap());
    }

    #[test]
    fn desktop_input_reset_closes_full_queue_and_dispatch() {
        let (sender, receiver) = std_mpsc::sync_channel(INPUT_QUEUE_CAPACITY);
        let execution = Arc::new(InputExecutionGate::default());
        let queue = InputQueue {
            sender, queued_bytes: Arc::new(AtomicUsize::new(0)),
            execution: Arc::clone(&execution),
        };
        for _ in 0..INPUT_QUEUE_CAPACITY {
            queue.try_enqueue(MessageInput::BlockOn).unwrap();
        }
        let mut result = execution.request_reset().unwrap();
        assert!(execution.is_resetting());
        assert!(queue.try_enqueue(MessageInput::BlockOff).is_err());
        assert!(!execution.dispatch(|| panic!("reset admitted native work")));
        assert_eq!(receiver.try_iter().count(), INPUT_QUEUE_CAPACITY);
        assert_eq!(queue.queued_bytes.load(Ordering::Acquire), 0);
        assert!(execution.finish_reset(execution.take_reset().unwrap()));
        assert_eq!(result.try_recv(), Ok(()));
        queue.try_enqueue(MessageInput::BlockOff).unwrap();
        drop(receiver.recv().unwrap());
        assert_eq!(queue.queued_bytes.load(Ordering::Acquire), 0);
    }

    #[test]
    fn desktop_input_reset_has_one_owner_until_acknowledgement() {
        let gate = InputExecutionGate::default();
        let mut first = gate.request_reset().unwrap();
        assert!(gate.request_reset().is_err());
        let owner = gate.take_reset().unwrap();
        assert!(gate.request_reset().is_err());
        assert!(gate.finish_reset(owner));
        assert_eq!(first.try_recv(), Ok(()));
        let second = gate.request_reset().unwrap();
        drop(second);
        assert!(!gate.finish_reset(gate.take_reset().unwrap()));
        assert!(gate.is_cancelled());
    }

    #[test]
    fn desktop_input_reset_cannot_erase_cancellation() {
        let gate = InputExecutionGate::default();
        let mut result = gate.request_reset().unwrap();
        let owner = gate.take_reset().unwrap();
        gate.cancel();
        assert!(!gate.finish_reset(owner));
        assert_eq!(result.try_recv(), Err(tokio::sync::oneshot::error::TryRecvError::Closed));
        assert!(gate.is_cancelled() && gate.is_unavailable());
        assert!(gate.request_reset().is_err());
        assert!(!gate.dispatch(|| panic!("cancelled reset reopened dispatch")));
    }

    #[test]
    fn desktop_input_reset_dropped_waiter_closes_admission() {
        let gate = InputExecutionGate::default();
        drop(gate.request_reset().unwrap());
        assert!(!gate.finish_reset(gate.take_reset().unwrap()));
        assert!(gate.is_cancelled());
        assert!(!gate.dispatch(|| panic!("retired reset waiter reopened dispatch")));
    }

    #[test]
    fn desktop_input_reset_preserves_an_admitted_native_call() {
        let gate = Arc::new(InputExecutionGate::default());
        let (entered_tx, entered_rx) = std_mpsc::channel();
        let (release_tx, release_rx) = std_mpsc::channel();
        let worker_gate = Arc::clone(&gate);
        let worker = std::thread::spawn(move || {
            worker_gate.dispatch_with_admission_hook(
                || { entered_tx.send(()).unwrap(); release_rx.recv().unwrap(); },
                || {},
            )
        });
        entered_rx.recv().unwrap();
        let mut result = gate.request_reset().unwrap();
        assert!(!gate.dispatch(|| panic!("new work overtook reset")));
        assert_eq!(result.try_recv(), Err(tokio::sync::oneshot::error::TryRecvError::Empty));
        release_tx.send(()).unwrap();
        assert!(worker.join().unwrap());
        assert!(gate.finish_reset(gate.take_reset().unwrap()));
        assert_eq!(result.try_recv(), Ok(()));
        assert!(gate.dispatch(|| {}));
    }

    #[test]
    fn desktop_input_reset_publication_lock_cannot_block_cancellation() {
        let gate = Arc::new(InputExecutionGate::default());
        let publication = gate.reset.lock().unwrap();
        let (done_tx, done_rx) = std_mpsc::channel();
        let cancelled_gate = Arc::clone(&gate);
        let worker = std::thread::spawn(move || {
            cancelled_gate.cancel();
            done_tx.send(()).unwrap();
        });
        let completed = done_rx.recv_timeout(Duration::from_secs(1)).is_ok();
        drop(publication);
        worker.join().unwrap();
        assert!(completed && gate.is_cancelled());
        assert!(gate.request_reset().is_err());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn desktop_input_reset_refuses_reenable_during_retirement() {
        let execution = Arc::new(InputExecutionGate::default());
        let pending = execution.request_reset().unwrap();
        let worker = InputWorker {
            execution: Arc::clone(&execution),
            completion: Arc::new(InputWorkerCompletion::new()),
        };
        let mut disabled = true;
        assert!(set_peer_keyboard_disabled(&mut disabled, false, Some(&worker)).await.is_err());
        assert!(disabled);
        drop(pending);
        assert!(!execution.finish_reset(execution.take_reset().unwrap()));
        assert!(set_peer_keyboard_disabled(&mut disabled, false, Some(&worker)).await.is_err());
        assert!(disabled);
        let mut unstarted = false;
        set_peer_keyboard_disabled(&mut unstarted, true, None).await.unwrap();
        assert!(unstarted);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn desktop_input_reset_failed_ack_retains_exact_join() {
        let execution = Arc::new(InputExecutionGate::default());
        let (release_tx, release_rx) = std_mpsc::channel();
        let (join_tx, completion, admission) = spawn_input_worker_supervisor(
            "input-reset-failed-ack".to_owned(), Arc::new(AtomicUsize::new(0)),
        ).unwrap();
        join_tx.try_send(std::thread::spawn(move || {
            // EOF also retires this fixture's worker if an assertion unwinds.
            let _ = release_rx.recv();
        })).unwrap();
        drop(join_tx);
        drop(admission);
        let worker = InputWorker {
            execution: Arc::clone(&execution), completion: Arc::clone(&completion),
        };
        let mut disabled = false;
        let mut update = Box::pin(set_peer_keyboard_disabled(&mut disabled, true, Some(&worker)));
        assert!(hbb_common::futures::poll!(update.as_mut()).is_pending());
        drop(execution.take_reset().unwrap());
        assert!(hbb_common::futures::poll!(update.as_mut()).is_pending());
        assert!(execution.is_cancelled());
        tokio::time::sleep(Duration::from_millis(1)).await;
        assert!(completion.lock_result().is_none());
        release_tx.send(()).unwrap();
        assert!(update.await.is_err());
        assert!(disabled);
        assert_eq!(*completion.lock_result(), Some(true));
    }

    #[test]
    fn desktop_special_keys_are_structurally_validated_and_queue_accounted() {
        let (sender, receiver) = std_mpsc::sync_channel(1);
        let queued_bytes = Arc::new(AtomicUsize::new(0));
        let queue = InputQueue {
            sender,
            queued_bytes: Arc::clone(&queued_bytes),
            execution: Arc::new(InputExecutionGate::default()),
        };
        let mut oversized = special_key(ControlKey::LockScreen, true, false);
        for _ in 0..=INPUT_MODIFIER_MAX_ENTRIES {
            oversized.modifiers.push(ControlKey::Alt.into());
        }
        assert!(try_enqueue_input(&queue, MessageInput::SpecialKey(oversized)).is_err());
        assert_eq!(queued_bytes.load(Ordering::Acquire), 0);

        let valid = special_key(ControlKey::LockScreen, true, false);
        let expected_weight = validate_key_input(&valid).unwrap();
        try_enqueue_input(&queue, MessageInput::SpecialKey(valid)).unwrap();
        assert_eq!(queued_bytes.load(Ordering::Acquire), expected_weight);
        let queued = receiver.recv().unwrap();
        assert!(matches!(queued.input, Some(MessageInput::SpecialKey(_))));
        drop(queued);
        assert_eq!(queued_bytes.load(Ordering::Acquire), 0);
    }

    #[test]
    fn desktop_key_teardown_releases_only_the_last_connection_owner() {
        let registry = Arc::new(InputKeyOwnerRegistry::default());
        let mut first = InputKeyOwnership::new(Arc::clone(&registry));
        let mut second = InputKeyOwnership::new(Arc::clone(&registry));
        let mut down = KeyEvent::new();
        down.set_control_key(ControlKey::Control);
        down.down = true;

        assert!(first.dispatch(&down, |_, _| Ok(())).unwrap());
        assert!(!second.dispatch(&down, |_, _| Ok(())).unwrap());
        let mut releases = Vec::new();
        first
            .release_all(|key| {
                releases.push(*key);
                Ok(())
            })
            .unwrap();
        assert!(releases.is_empty());
        second
            .release_all(|key| {
                releases.push(*key);
                Ok(())
            })
            .unwrap();
        assert_eq!(releases.len(), 1);
        assert_eq!(releases, vec![owned_physical_key(&down).unwrap()]);
        assert!(registry.lock().is_empty());

        let mut stray_up = down;
        stray_up.down = false;
        assert!(!first.dispatch(&stray_up, |_, _| Ok(())).unwrap());

        let mut invalid = KeyEvent::new();
        invalid.mode = KeyboardMode::Map.into();
        invalid.set_chr(0x1_002a);
        invalid.down = true;
        assert!(first
            .dispatch(&invalid, |_, _| panic!("invalid native key dispatched"))
            .is_err());
        assert!(first
            .dispatch_press(&invalid, |_, _| panic!("invalid native key clicked"))
            .is_err());
        assert!(first.held.is_empty());
        assert!(registry.lock().is_empty());
    }

    #[test]
    fn desktop_map_and_translate_share_backend_physical_key_identity() {
        let mut map = KeyEvent::new();
        map.mode = KeyboardMode::Map.into();
        map.set_chr(42);
        let mut translate = map.clone();
        translate.mode = KeyboardMode::Translate.into();
        assert_eq!(owned_physical_key(&map), owned_physical_key(&translate));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_win2win_click_and_source_release_have_no_physical_owner() {
        let mut down = KeyEvent::new();
        down.mode = KeyboardMode::Translate.into();
        down.set_win2win_hotkey((0x41 << 16) | ('a' as u32));
        down.down = true;
        assert!(validate_key_input(&down).is_ok());
        assert!(owned_physical_key(&down).is_none());

        let mut up = down;
        up.set_win2win_hotkey(0x41 << 16);
        up.down = false;
        assert!(validate_key_input(&up).is_ok());
        assert!(owned_physical_key(&up).is_none());
    }

    #[test]
    fn desktop_legacy_and_raw_control_share_backend_physical_key_identity() {
        #[cfg(target_os = "linux")]
        let code = rdev::linux_keycode_from_key(rdev::Key::ControlLeft).unwrap() as u32;
        #[cfg(target_os = "windows")]
        let code = rdev::win_scancode_from_key(rdev::Key::ControlLeft).unwrap() as u32;
        #[cfg(target_os = "macos")]
        let code = rdev::macos_keycode_from_key(rdev::Key::ControlLeft).unwrap() as u32;

        let mut legacy = KeyEvent::new();
        legacy.set_control_key(ControlKey::Control);
        let mut raw = KeyEvent::new();
        raw.mode = KeyboardMode::Map.into();
        raw.set_chr(code);
        assert_eq!(owned_physical_key(&legacy), owned_physical_key(&raw));
    }

    #[test]
    fn desktop_dispatch_preserves_modifiers_owned_by_other_connections() {
        let registry = Arc::new(InputKeyOwnerRegistry::default());
        let mut first = InputKeyOwnership::new(Arc::clone(&registry));
        let mut second = InputKeyOwnership::new(Arc::clone(&registry));
        let mut control = KeyEvent::new();
        control.set_control_key(ControlKey::Control);
        control.down = true;
        assert!(first.dispatch(&control, |_, _| Ok(())).unwrap());

        let mut character = KeyEvent::new();
        character.set_chr('x' as u32);
        character.down = true;
        assert!(second
            .dispatch(&character, |event, preserve_modifiers| {
                assert!(preserve_modifiers.contains(&ControlKey::Control));
                assert!(event
                    .modifiers
                    .iter()
                    .any(|modifier| modifier.value() == ControlKey::Control.value()));
                Ok(())
            })
            .unwrap());
        first.release_all(|_| Ok(())).unwrap();
        second.release_all(|_| Ok(())).unwrap();
        assert!(registry.lock().is_empty());
    }

    #[test]
    fn a_key_that_repeats_is_let_go_in_a_stall_and_pressed_by_its_next_repetition() {
        let mut owner = InputKeyOwnership::new(Arc::new(InputKeyOwnerRegistry::default()));
        let mut control = KeyEvent::new();
        control.set_control_key(ControlKey::Control);
        control.down = true;
        let mut backspace = KeyEvent::new();
        backspace.set_control_key(ControlKey::Backspace);
        backspace.down = true;
        for key in [&control, &backspace] {
            assert!(owner.dispatch(key, |_, _| Ok(())).unwrap());
        }
        let mut released = Vec::new();
        let repeats = |key: &OwnedPhysicalKey| owned_physical_modifier(key).is_none();
        owner
            .release_those(repeats, |key| Ok(released.push(*key)))
            .unwrap();
        assert_eq!(released.len(), 1);
        assert_eq!(owner.held_modifiers(), [ControlKey::Control]);
        assert!(owner.dispatch(&backspace, |_, _| Ok(())).unwrap(), "pressed anew");
        owner.release_all(|_| Ok(())).unwrap();
    }

    #[test]
    fn desktop_dispatch_preserves_exact_right_side_modifiers() {
        let registry = Arc::new(InputKeyOwnerRegistry::default());
        let mut owner = InputKeyOwnership::new(Arc::clone(&registry));
        for modifier in [
            ControlKey::RShift,
            ControlKey::RControl,
            ControlKey::RAlt,
            ControlKey::RWin,
        ] {
            let mut event = KeyEvent::new();
            event.set_control_key(modifier);
            event.down = true;
            assert!(owner.dispatch(&event, |_, _| Ok(())).unwrap());
        }

        let mut other = InputKeyOwnership::new(Arc::clone(&registry));
        let mut character = KeyEvent::new();
        character.set_chr('x' as u32);
        character.down = true;
        other
            .dispatch(&character, |event, preserve_modifiers| {
                for modifier in [
                    ControlKey::RShift,
                    ControlKey::RControl,
                    ControlKey::RAlt,
                    ControlKey::RWin,
                ] {
                    assert!(preserve_modifiers.contains(&modifier));
                    assert!(event
                        .modifiers
                        .iter()
                        .any(|candidate| candidate.value() == modifier.value()));
                }
                Ok(())
            })
            .unwrap();
        owner.release_all(|_| Ok(())).unwrap();
        other.release_all(|_| Ok(())).unwrap();
        assert!(registry.lock().is_empty());
    }

    #[test]
    fn desktop_key_failure_retains_ownership_until_release_succeeds() {
        let registry = Arc::new(InputKeyOwnerRegistry::default());
        let mut owner = InputKeyOwnership::new(Arc::clone(&registry));
        let mut event = KeyEvent::new();
        event.set_control_key(ControlKey::Control);
        event.down = true;
        assert!(owner.dispatch(&event, |_, _| Ok(())).unwrap());

        event.down = false;
        assert!(owner
            .dispatch(&event, |_, _| bail!("injected key-up failure"))
            .is_err());
        assert_eq!(owner.held.len(), 1);
        let owners = registry.lock();
        assert_eq!(owners.values().map(|state| state.count).sum::<usize>(), 1);
        assert!(owners.values().all(|state| state.transition_uncertain));
        drop(owners);
        let mut other = InputKeyOwnership::new(Arc::clone(&registry));
        let mut other_down = KeyEvent::new();
        other_down.set_control_key(ControlKey::Shift);
        other_down.down = true;
        assert!(other.dispatch(&other_down, |_, _| Ok(())).is_err());

        assert!(owner.dispatch(&event, |_, _| Ok(())).unwrap());
        assert!(owner.held.is_empty());
        assert!(registry.lock().is_empty());
    }

    #[test]
    fn desktop_key_teardown_failure_keeps_registry_for_fail_stop() {
        let registry = Arc::new(InputKeyOwnerRegistry::default());
        let mut owner = InputKeyOwnership::new(Arc::clone(&registry));
        let mut event = KeyEvent::new();
        event.set_control_key(ControlKey::RControl);
        event.down = true;
        owner.dispatch(&event, |_, _| Ok(())).unwrap();

        assert!(owner
            .release_all(|_| bail!("injected teardown release failure"))
            .is_err());
        assert_eq!(owner.held.len(), 1);
        let owners = registry.lock();
        assert_eq!(owners.values().map(|state| state.count).sum::<usize>(), 1);
        assert!(owners.values().all(|state| state.transition_uncertain));
        drop(owners);

        owner.release_all(|_| Ok(())).unwrap();
        assert!(owner.held.is_empty());
        assert!(registry.lock().is_empty());
    }

    fn mouse_button_event(button: i32, down: bool) -> MouseEvent {
        let mut event = MouseEvent::new();
        event.mask = (button << 3) | if down { MOUSE_TYPE_DOWN } else { MOUSE_TYPE_UP };
        event
    }

    #[test]
    fn desktop_mouse_button_uses_aggregate_multi_connection_transitions() {
        let registry = Arc::new(InputKeyOwnerRegistry::default());
        let mut first = InputKeyOwnership::new(Arc::clone(&registry));
        let mut second = InputKeyOwnership::new(Arc::clone(&registry));
        let down = mouse_button_event(MOUSE_BUTTON_LEFT, true);
        let up = mouse_button_event(MOUSE_BUTTON_LEFT, false);
        let transitions = Arc::new(StdMutex::new(Vec::new()));

        let dispatch = |owner: &mut InputKeyOwnership, event: &MouseEvent| {
            let transitions = Arc::clone(&transitions);
            owner
                .dispatch_mouse(event, true, move |event, _, inject_native| {
                    if inject_native {
                        transitions
                            .lock()
                            .unwrap()
                            .push((event.mask & MOUSE_TYPE_MASK) == MOUSE_TYPE_DOWN);
                    }
                    Ok(())
                })
                .unwrap();
        };
        dispatch(&mut first, &down);
        dispatch(&mut second, &down);
        dispatch(&mut first, &up);
        dispatch(&mut second, &up);
        assert_eq!(*transitions.lock().unwrap(), vec![true, false]);
        assert!(registry.lock_mouse_buttons().is_empty());
    }

    #[test]
    fn desktop_mouse_button_failures_retain_ownership_until_proven_release() {
        let registry = Arc::new(InputKeyOwnerRegistry::default());
        let mut owner = InputKeyOwnership::new(Arc::clone(&registry));
        let down = mouse_button_event(MOUSE_BUTTON_LEFT, true);
        let up = mouse_button_event(MOUSE_BUTTON_LEFT, false);

        assert!(owner
            .dispatch_mouse(&down, true, |_, _, inject_native| {
                assert!(inject_native);
                bail!("injected mouse-down failure")
            })
            .is_err());
        assert!(owner.held_mouse_buttons.contains(&OwnedMouseButton::Left));
        assert_eq!(
            registry
                .lock_mouse_buttons()
                .get(&OwnedMouseButton::Left)
                .map(|state| state.count),
            Some(1)
        );
        assert!(registry
            .lock_mouse_buttons()
            .values()
            .all(|state| state.transition_uncertain));
        let mut other = InputKeyOwnership::new(Arc::clone(&registry));
        let movement = MouseEvent::new();
        assert!(other
            .dispatch_mouse(&movement, true, |_, _, _| Ok(()))
            .is_err());

        owner
            .dispatch_mouse(&up, true, |_, _, inject_native| {
                assert!(inject_native);
                bail!("injected mouse-up failure")
            })
            .unwrap_err();
        assert!(owner.held_mouse_buttons.contains(&OwnedMouseButton::Left));

        owner
            .dispatch_mouse(&up, true, |_, _, inject_native| {
                assert!(inject_native);
                Ok(())
            })
            .unwrap();
        assert!(owner.held_mouse_buttons.is_empty());
        assert!(registry.lock_mouse_buttons().is_empty());
    }

    #[test]
    fn desktop_mouse_disconnect_failure_keeps_registry_for_fail_stop() {
        let registry = Arc::new(InputKeyOwnerRegistry::default());
        let mut owner = InputKeyOwnership::new(Arc::clone(&registry));
        let down = mouse_button_event(MOUSE_BUTTON_RIGHT, true);
        owner.dispatch_mouse(&down, true, |_, _, _| Ok(())).unwrap();

        assert!(owner
            .release_all_mouse_buttons(|_| bail!("injected disconnect release failure"))
            .is_err());
        assert!(owner.held_mouse_buttons.contains(&OwnedMouseButton::Right));
        assert_eq!(
            registry
                .lock_mouse_buttons()
                .get(&OwnedMouseButton::Right)
                .map(|state| state.count),
            Some(1)
        );
        assert!(registry
            .lock_mouse_buttons()
            .values()
            .all(|state| state.transition_uncertain));

        owner.release_all_mouse_buttons(|_| Ok(())).unwrap();
        assert!(owner.held_mouse_buttons.is_empty());
        assert!(registry.lock_mouse_buttons().is_empty());
    }

    #[test]
    fn desktop_key_state_survives_unwind_until_cleanup_release() {
        let registry = Arc::new(InputKeyOwnerRegistry::default());
        let mut owner = InputKeyOwnership::new(Arc::clone(&registry));
        let mut down = KeyEvent::new();
        down.set_control_key(ControlKey::Control);
        down.down = true;
        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = owner.dispatch(&down, |_, _| panic!("injected key-down panic"));
        }));
        assert!(panic.is_err());
        assert_eq!(owner.held.len(), 1);
        assert!(registry
            .lock()
            .values()
            .all(|state| state.transition_uncertain));

        let mut releases = Vec::new();
        owner
            .release_all(|key| {
                releases.push(*key);
                Ok(())
            })
            .unwrap();
        assert_eq!(releases.len(), 1);
        assert_eq!(releases, vec![owned_physical_key(&down).unwrap()]);
        assert!(registry.lock().is_empty());

        let mut owner = InputKeyOwnership::new(Arc::clone(&registry));
        assert!(owner.dispatch(&down, |_, _| Ok(())).unwrap());
        let mut up = down;
        up.down = false;
        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = owner.dispatch(&up, |_, _| panic!("injected key-up panic"));
        }));
        assert!(panic.is_err());
        assert_eq!(owner.held.len(), 1);
        assert!(registry
            .lock()
            .values()
            .all(|state| state.transition_uncertain));
        let mut releases = Vec::new();
        owner
            .release_all(|key| {
                releases.push(*key);
                Ok(())
            })
            .unwrap();
        assert_eq!(releases.len(), 1);
        assert!(registry.lock().is_empty());
    }

    #[test]
    fn desktop_block_input_is_released_only_by_the_final_owner() {
        let registry = InputBlockOwnerRegistry::default();
        let transitions = Arc::new(StdMutex::new(Vec::new()));
        let apply = |blocked, transitions: &Arc<StdMutex<Vec<bool>>>| {
            transitions.lock().unwrap().push(blocked);
            (true, String::new())
        };
        assert!(
            registry
                .set_with(1, true, |blocked| apply(blocked, &transitions))
                .0
        );
        assert!(
            registry
                .set_with(2, true, |blocked| apply(blocked, &transitions))
                .0
        );
        assert!(
            registry
                .set_with(1, false, |blocked| apply(blocked, &transitions))
                .0
        );
        assert_eq!(*transitions.lock().unwrap(), vec![true]);
        assert!(
            registry
                .set_with(2, false, |blocked| apply(blocked, &transitions))
                .0
        );
        assert_eq!(*transitions.lock().unwrap(), vec![true, false]);
    }

    #[test]
    fn desktop_block_input_remembers_only_a_real_release() {
        let registry = InputBlockOwnerRegistry::default();
        let hour = Duration::from_secs(3_600);
        assert!(registry.set_with(1, true, |_| (true, String::new())).0);
        assert!(!registry.was_released_within(hour));
        assert!(!registry.set_with(1, false, |_| (false, String::new())).0);
        assert!(!registry.was_released_within(hour));
        assert!(registry.set_with(1, false, |_| (true, String::new())).0);
        assert!(registry.was_released_within(hour));
        assert!(!registry.was_released_within(Duration::ZERO));
    }

    #[test]
    fn desktop_block_input_failed_release_remains_retryable() {
        let registry = InputBlockOwnerRegistry::default();
        assert!(registry.set_with(1, true, |_| (true, String::new())).0);
        assert!(
            !registry
                .set_with(1, false, |_| (false, "injected failure".to_owned()))
                .0
        );
        assert!(registry.set_with(1, false, |_| (true, String::new())).0);
        let state = registry.state.lock().unwrap();
        assert!(!state.applied);
        assert!(state.owners.is_empty());
    }

    #[test]
    fn desktop_block_cleanup_failure_retains_applied_state_for_fail_stop() {
        let registry = InputBlockOwnerRegistry::default();
        assert!(registry.set_with(7, true, |_| (true, String::new())).0);
        let attempts = AtomicUsize::new(0);
        let result = release_block_owner_with_retry(&registry, 7, |_| {
            attempts.fetch_add(1, Ordering::AcqRel);
            (false, "injected unblock failure".to_owned())
        });
        assert!(result.is_err());
        assert_eq!(attempts.load(Ordering::Acquire), 2);
        let state = registry.state.lock().unwrap();
        assert!(state.applied);
        assert!(state.owners.is_empty());
    }

    #[test]
    fn desktop_owned_executor_orders_block_and_input_on_one_stable_thread() {
        let executor = Arc::new(OwnedInputExecutor::spawn("owned-input-test").unwrap());
        let registry = Arc::new(InputBlockOwnerRegistry::default());
        let operations = Arc::new(StdMutex::new(Vec::new()));
        let (blocked_tx, blocked_rx) = std_mpsc::channel();
        let (second_owned_tx, second_owned_rx) = std_mpsc::channel();
        let (first_released_tx, first_released_rx) = std_mpsc::channel();

        let first_executor = Arc::clone(&executor);
        let first_registry = Arc::clone(&registry);
        let first_operations = Arc::clone(&operations);
        let first = std::thread::spawn(move || {
            let caller = std::thread::current().id();
            assert!(
                first_registry
                    .set_with(1, true, move |blocked| {
                        let operations = Arc::clone(&first_operations);
                        first_executor
                            .dispatch(move || {
                                operations
                                    .lock()
                                    .unwrap()
                                    .push(("block-on", std::thread::current().id()));
                                Ok((blocked, String::new()))
                            })
                            .unwrap()
                    })
                    .0
            );
            blocked_tx.send(()).unwrap();
            second_owned_rx.recv().unwrap();
            assert!(first_registry.set_with(1, false, |_| unreachable!()).0);
            first_released_tx.send(()).unwrap();
            caller
        });

        let second_executor = Arc::clone(&executor);
        let second_registry = Arc::clone(&registry);
        let second_operations = Arc::clone(&operations);
        let second = std::thread::spawn(move || {
            let caller = std::thread::current().id();
            blocked_rx.recv().unwrap();
            assert!(second_registry.set_with(2, true, |_| unreachable!()).0);
            let operations = Arc::clone(&second_operations);
            second_executor
                .dispatch(move || {
                    operations
                        .lock()
                        .unwrap()
                        .push(("input", std::thread::current().id()));
                    Ok(())
                })
                .unwrap();
            second_owned_tx.send(()).unwrap();
            first_released_rx.recv().unwrap();
            let off_executor = Arc::clone(&second_executor);
            assert!(
                second_registry
                    .set_with(2, false, move |blocked| {
                        let operations = Arc::clone(&second_operations);
                        off_executor
                            .dispatch(move || {
                                operations
                                    .lock()
                                    .unwrap()
                                    .push(("block-off", std::thread::current().id()));
                                Ok((!blocked, String::new()))
                            })
                            .unwrap()
                    })
                    .0
            );
            caller
        });

        let first_caller = first.join().unwrap();
        let second_caller = second.join().unwrap();
        let operations = operations.lock().unwrap();
        assert_eq!(
            operations.iter().map(|entry| entry.0).collect::<Vec<_>>(),
            vec!["block-on", "input", "block-off"]
        );
        let executor_thread = operations[0].1;
        assert!(operations.iter().all(|entry| entry.1 == executor_thread));
        assert_ne!(first_caller, executor_thread);
        assert_ne!(second_caller, executor_thread);
        assert_ne!(first_caller, second_caller);
    }

    #[test]
    fn desktop_key_owner_transition_is_linearized_with_physical_dispatch() {
        let registry = Arc::new(InputKeyOwnerRegistry::default());
        let mut first = InputKeyOwnership::new(Arc::clone(&registry));
        let second = InputKeyOwnership::new(Arc::clone(&registry));
        let mut down = KeyEvent::new();
        down.set_control_key(ControlKey::Control);
        down.down = true;
        assert!(first.dispatch(&down, |_, _| Ok(())).unwrap());

        let mut up = down.clone();
        up.down = false;
        let (up_entered_tx, up_entered_rx) = std_mpsc::channel();
        let (release_up_tx, release_up_rx) = std_mpsc::channel();
        let dispatch_order = Arc::new(StdMutex::new(Vec::new()));
        let up_order = Arc::clone(&dispatch_order);
        let first_thread = std::thread::spawn(move || {
            assert!(first
                .dispatch(&up, |_, _| {
                    up_order.lock().unwrap().push(false);
                    up_entered_tx.send(()).unwrap();
                    release_up_rx.recv().unwrap();
                    Ok(())
                })
                .unwrap());
            first
        });
        up_entered_rx.recv().unwrap();

        let (down_dispatched_tx, down_dispatched_rx) = std_mpsc::channel();
        let down_order = Arc::clone(&dispatch_order);
        let second_thread = std::thread::spawn(move || {
            let mut second = second;
            assert!(second
                .dispatch(&down, |_, _| {
                    down_order.lock().unwrap().push(true);
                    down_dispatched_tx.send(()).unwrap();
                    Ok(())
                })
                .unwrap());
            second
        });
        assert!(down_dispatched_rx
            .recv_timeout(std::time::Duration::from_millis(50))
            .is_err());
        release_up_tx.send(()).unwrap();
        down_dispatched_rx.recv().unwrap();

        let first = first_thread.join().unwrap();
        let mut second = second_thread.join().unwrap();
        assert_eq!(*dispatch_order.lock().unwrap(), vec![false, true]);
        assert!(first.held.is_empty());
        let mut final_releases = Vec::new();
        second
            .release_all(|key| {
                final_releases.push(*key);
                Ok(())
            })
            .unwrap();
        assert_eq!(final_releases.len(), 1);
        assert!(registry.lock().is_empty());
    }

    #[test]
    fn desktop_input_cleanup_contains_panics() {
        assert!(!run_input_cleanup_action(
            "testing panic containment",
            || { panic!("expected cleanup panic") }
        ));
        assert!(run_input_cleanup_action(
            "testing successful cleanup",
            || {}
        ));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn desktop_input_join_ownership_survives_cancelled_async_wait() {
        let (release_tx, release_rx) = std_mpsc::channel();
        let (join_tx, completion, admission) = spawn_input_worker_supervisor(
            "test-input-supervisor".to_owned(),
            Arc::new(AtomicUsize::new(0)),
        )
        .unwrap();
        let worker = std::thread::spawn(move || {
            let _ = release_rx.recv();
        });
        join_tx.try_send(worker).unwrap();
        drop(admission);
        let first_completion = Arc::clone(&completion);
        let first_wait = tokio::task::spawn_blocking(move || first_completion.wait());
        tokio::task::yield_now().await;
        first_wait.abort();

        let final_completion = Arc::clone(&completion);
        let final_wait = tokio::task::spawn_blocking(move || final_completion.wait());
        tokio::task::yield_now().await;
        assert!(!final_wait.is_finished());
        release_tx.send(()).unwrap();
        assert!(final_wait.await.unwrap());
    }

    #[test]
    fn desktop_input_drop_delegates_join_without_waiting_for_dispatch() {
        let execution = Arc::new(InputExecutionGate::default());
        let worker_execution = Arc::clone(&execution);
        let (entered_tx, entered_rx) = std_mpsc::channel();
        let (release_tx, release_rx) = std_mpsc::channel();
        let (join_tx, completion, admission) = spawn_input_worker_supervisor(
            "test-input-supervisor".to_owned(),
            Arc::new(AtomicUsize::new(0)),
        )
        .unwrap();
        let worker = std::thread::spawn(move || {
            worker_execution.dispatch(|| {
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            });
        });
        join_tx.try_send(worker).unwrap();
        drop(admission);
        entered_rx.recv().unwrap();

        let input_worker = InputWorker {
            execution,
            completion: Arc::clone(&completion),
        };
        input_worker.execution.cancel();
        drop(input_worker);
        assert!(completion.lock_result().is_none());

        release_tx.send(()).unwrap();
        assert!(completion.wait());
    }

    fn special_key(key: ControlKey, down: bool, press: bool) -> KeyEvent {
        let mut event = KeyEvent::new();
        event.set_control_key(key);
        event.down = down;
        event.press = press;
        event
    }

    #[test]
    fn a_viewer_can_lock_and_send_ctrl_alt_del_again_and_again() {
        let mut state = SpecialKeyState::default();
        let start = Instant::now();
        let mut at = |ms: u64, event: KeyEvent| state.observe(&event, start + Duration::from_millis(ms));
        let del = |down| special_key(ControlKey::CtrlAltDel, down, false);
        let lock = |down| special_key(ControlKey::LockScreen, down, false);
        assert_eq!(at(0, del(true)), Some(Some(SpecialKeyAction::CtrlAltDel)));
        assert_eq!(at(10, lock(true)), Some(Some(SpecialKeyAction::LockScreen)));
        // It is held for a while.
        for ms in [1000, 1030, 1060, 2000] {
            assert_eq!(at(ms, del(true)), Some(None));
        }
        // From the menu, there is never a release in between.
        assert_eq!(at(3200, del(true)), Some(Some(SpecialKeyAction::CtrlAltDel)));
        assert_eq!(at(3200, lock(true)), Some(Some(SpecialKeyAction::LockScreen)));
        // If there is one, nobody has to wait.
        assert_eq!(at(3210, del(false)), Some(None));
        assert_eq!(at(3220, del(true)), Some(Some(SpecialKeyAction::CtrlAltDel)));
        assert_eq!(at(3230, special_key(ControlKey::LockScreen, false, true)), Some(Some(SpecialKeyAction::LockScreen)));

        let mut ordinary = KeyEvent::new();
        ordinary.set_control_key(ControlKey::Return);
        assert_eq!(at(3240, ordinary), None);
    }
}

#[derive(Clone, Debug, Hash, Eq, PartialEq)]
pub struct SessionKey {
    peer_id: String,
    name: String,
    session_id: u64,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
struct StartCmIpcPara {
    conn_id: i32,
    cm_auth_token: String,
    rx_to_cm: mpsc::Receiver<ipc::Data>,
    cm_terminal: oneshot::Receiver<crate::ui_cm_interface::CmConnectionTerminal>,
    tx_from_cm: crate::ui_cm_interface::CmEgressSender,
    #[cfg(target_os = "linux")]
    rx_desktop_ready: oneshot::Receiver<()>,
    #[cfg(target_os = "linux")]
    tx_cm_stream_ready: oneshot::Sender<()>,
    #[cfg(target_os = "linux")]
    headless_cm: bool,
    owner_closed: oneshot::Receiver<()>,
}

#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum AuthConnType {
    Remote,
    FileTransfer,
    PortForward,
    ViewCamera,
    Terminal,
}

impl AuthConnType {
    /// Whether the session watches the encoded video that viewers share. Only then does it get a
    /// `VideoPeer`, the one way to influence that video.
    fn watches_video(self) -> bool {
        matches!(self, Self::Remote | Self::ViewCamera)
    }

    /// Whether the host shows its screen to the session. A ViewCamera session gets cameras only
    /// (`Connection::video_source`).
    fn sees_screen(self) -> bool {
        self == Self::Remote
    }

    fn requested_by(login: &LoginRequest) -> Self {
        match login.union {
            Some(login_request::Union::FileTransfer(_)) => Self::FileTransfer,
            Some(login_request::Union::PortForward(_)) => Self::PortForward,
            Some(login_request::Union::ViewCamera(_)) => Self::ViewCamera,
            Some(login_request::Union::Terminal(_)) => Self::Terminal,
            _ => Self::Remote,
        }
    }
}

/// Zero is a viewer up to 1.4.7-hardened.6 (`old_viewer`).
fn login_video_frame_receipt_version_is_compatible(login: &LoginRequest) -> bool {
    let is_video_session = matches!(
        login.union.as_ref(),
        None | Some(login_request::Union::ViewCamera(_))
    );
    !is_video_session || [0, VIDEO_FRAME_RECEIPT_VERSION].contains(&login.video_frame_receipt_version)
}

#[cfg(target_os = "windows")]
impl AuthConnType {
    fn to_cm_auth_conn_type(self) -> ipc::CmAuthConnType {
        match self {
            Self::Remote => ipc::CmAuthConnType::Remote,
            Self::FileTransfer => ipc::CmAuthConnType::FileTransfer,
            Self::PortForward => ipc::CmAuthConnType::PortForward,
            Self::ViewCamera => ipc::CmAuthConnType::ViewCamera,
            Self::Terminal => ipc::CmAuthConnType::Terminal,
        }
    }
}

#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Eq, PartialEq)]
enum WindowsTerminalProcessAuthority {
    ProcessOwner,
    ActiveSessionUser,
}

enum CmLoginFollowup {
    NoAction,
    ReadInitialDirectory {
        path: String,
        include_hidden: bool,
    },
}

#[cfg(any(target_os = "windows", test))]
fn windows_terminal_process_authority(
    service_owned: bool,
    local_system: bool,
) -> Result<WindowsTerminalProcessAuthority, &'static str> {
    match (service_owned, local_system) {
        (true, true) => Ok(WindowsTerminalProcessAuthority::ActiveSessionUser),
        (false, false) => Ok(WindowsTerminalProcessAuthority::ProcessOwner),
        (true, false) => Err("Service-owned Windows terminal server is not LocalSystem."),
        (false, true) => Err("Unclassified LocalSystem server cannot provide a terminal."),
    }
}

struct ControlledAudioThread {
    format: (u32, u32),
    decoder: OwnedMediaThread,
}

/// What a viewer was told about a display without a picture.
struct ToldMissing {
    text: String,
    /// When a picture may be asked for once more, after the capture has begun to work again.
    next_picture: Option<Instant>,
}

pub struct Connection {
    inner: ConnInner,
    display_idx: usize,
    // R-T8 (§20): this run loop is the single producer of frames for its FramedStream.
    // The stream retains read I/O while its dedicated writer exclusively owns framed output. Every other
    // producer (video/audio/clipboard/camera/CM) reaches the wire only by sending on an
    // `mpsc` whose receiver this loop drains, so all output funnels through one writer and
    // frame/seal order equals wire order. See `FramedStream`'s contract doc in hbb_common.
    stream: super::Stream,
    server: super::ServerPtrWeak,
    read_jobs: Vec<fs::TransferJob>,
    file_confirmations: fs::FileConfirmations,
    file_timer: crate::RustDeskInterval,
    file_transfer: Option<(String, bool)>,
    view_camera: bool,
    #[cfg(target_os = "linux")]
    camera_catalog: Option<Arc<camera::CameraCatalog>>,
    terminal: bool,
    // R-F1/R-S5: the dialed LOCAL target socket of a port-forward/RDP tunnel — a PLAINTEXT loopback/
    // LAN connection to the actual service (e.g. localhost:3389). The peer side of the relay is
    // self.stream, the KEYED session, so the tunnel is SEALED on the wire (R-A9); only the last hop
    // to the local target is raw. `port_forward_address` is surfaced to the CM for display.
    port_forward_socket: Option<Framed<TcpStream, BytesCodec>>,
    port_forward_address: String,
    tx_to_cm: mpsc::Sender<ipc::Data>,
    /// What the manager has not taken yet, if this session carries files.
    cm_outbox: CmOutbox,
    authorized: bool,
    connected_at: Option<hbb_common::connection_time::BootTime>,
    credential_generation: u64,
    host_end: HostEndWatch,
    #[cfg(target_os = "android")]
    android_server_generation: u64,
    keyboard: bool,
    clipboard: bool,
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    clipboard_writes: ClipboardWriteOwner,
    clips_out: wire::Outbox,
    /// What the viewer was told about displays without a picture, until one goes out.
    told_missing: HashMap<usize, ToldMissing>,
    clips_in: wire::Inbox,
    /// When the copy was made that the viewer has announced. A large one needs minutes to arrive.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    announced_copy: Option<age::Copied>,
    /// The viewer has asked for the clip before the services have begun.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    clip_waits_for_services: bool,
    /// The viewer has asked for the clip, and the connection manager looks whether it is files.
    #[cfg(target_os = "windows")]
    wants_clip: bool,
    /// The clipboard was closed when the manager looked, as on a locked computer. It looks again until it can.
    #[cfg(target_os = "windows")]
    looks_again: bool,
    /// When the viewer has logged in.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    login_time: age::Copied,
    /// What a paste of the viewer waits for.
    clip_gate: Gate,
    audio: bool,
    file: bool,
    restart: bool,
    recording: bool,
    block_input: bool,
    privacy_mode: bool,
    control_permissions: Option<ControlPermissions>,
    latency_probe: LatencyProbe,
    /// If the session can go on with another connection.
    moving: Option<(hbb_common::tcp::moving::Kind, hbb_common::tcp::moving::Signals)>,
    network_delay: u32,
    /// `VideoDelivery::beside_other_data`
    beside_other_data: (Option<Instant>, crate::server::video_qos::BesideOtherData),
    /// Since the last latency probe.
    picture_was_overtaken: bool,
    lock_after_session_end: bool,
    show_remote_cursor: bool,
    // by peer
    ip: String,
    // by peer
    disable_keyboard: bool,
    // by peer
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    show_my_cursor: bool,
    // by peer
    disable_clipboard: bool,
    // by peer
    disable_audio: bool,
    // by peer
    #[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
    enable_file_transfer: bool,
    // The accepted peer-audio format and its exact decoder worker are one
    // voice-call-owned lifetime; neither can survive or replace the other.
    controlled_audio: Option<ControlledAudioThread>,
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    tx_input: InputQueue,
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    rx_input: Option<std_mpsc::Receiver<QueuedInput>>,
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    input_worker: Option<InputWorker>,
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    resolution_work: Option<ResolutionWork>,
    lr: LoginRequest,
    peer_argb: u32,
    chat_unanswered: bool,
    file_transferred: bool,
    #[cfg(windows)]
    portable: PortableState,
    voice_call_request_timestamp: Option<NonZeroI64>,
    voice_call_id: i64,
    voice_call_generation: i64,
    voice_call_input: Option<audio_service::VoiceCallInputLease>,
    options_in_login: Option<OptionMessage>,
    /// The viewer has asked for files or a terminal with administrator rights, which only Windows knows.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    wants_administrator: bool,
    /// Whether it has got them, or why not.
    #[cfg(windows)]
    administrator: Result<(), String>,
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    administrator_files: Option<AdministratorFiles>,
    #[cfg(target_os = "android")]
    pressed_modifiers: HashSet<ControlKey>,
    #[cfg(target_os = "android")]
    peer_pointer: scrap::android::PeerPointer,
    #[cfg(target_os = "linux")]
    linux_headless_handle: LinuxHeadlessHandle,
    closed: bool,
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    start_cm_ipc_para: Option<StartCmIpcPara>,
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    cm_ipc_owner: Option<oneshot::Sender<()>>,
    cm_terminal: Option<oneshot::Sender<crate::ui_cm_interface::CmConnectionTerminal>>,
    cm_command_failure: Option<String>,
    #[cfg(target_os = "windows")]
    viewer_files: ViewerFiles,
    /// The Windows session stays although the viewer has chosen another one, and it has to learn that.
    #[cfg(windows)]
    session_stays: AfterPicture,
    cm_auth_token: String,
    cm_file_login_published: bool,
    auto_disconnect_timer: Option<(Instant, u16)>,
    authed_conn_id: Option<self::raii::AuthedConnID>,
    file_remove_log_control: FileRemoveLogControl,
    last_supported_encoding: Option<SupportedEncoding>,
    services_subed: bool,
    delayed_read_dir: Option<(String, bool)>,
    #[cfg(target_os = "macos")]
    retina: Retina,
    follow_remote_cursor: bool,
    follow_remote_window: bool,
    multi_ui_session: bool,
    cm_file_authority_counter: u64,
    cm_read_jobs: HashMap<i32, CmReadAuthority>,
    cm_write_jobs: HashMap<i32, CmWriteAuthority>,
    cm_file_job_ids_seen: HashSet<i32>,
    cm_file_requests: HashMap<u64, CmFileRequestAuthority>,
    file_writes: ControlledFileWriteTracker,
    file_flow_failure: Option<(ControlledFileWriteContext, String)>,
    // Steps of the connection manager that the line has taken, by job and generation. It has not heard of it yet.
    taken_reads: Vec<(i32, u64)>,
    peer_text_gate: crate::peer_text::PeerTextGate,
    terminal_service_id: String,
    terminal_persistent: bool,
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    terminal_service_lease: Option<terminal_service::TerminalServiceLease>,
    display_control_reject_log: DisplayControlRejectLog,
    /// The largest number of displays that the peer was told about.
    displays_announced: usize,
    /// The last field, so that everything above is gone when the place becomes free.
    session_place: Option<SessionPlace>,
}

impl ConnInner {
    pub(crate) fn new(id: i32, tx: Option<Sender>, tx_video: Option<VideoEgressSender>) -> Self {
        Self::with_audio(id, tx, tx_video, None)
    }

    pub(crate) fn with_audio(
        id: i32,
        tx: Option<Sender>,
        tx_video: Option<VideoEgressSender>,
        tx_audio: Option<AudioEgressSender>,
    ) -> Self {
        Self {
            id,
            tx,
            tx_video,
            tx_audio,
            #[cfg(target_os = "windows")]
            cm_clipboard_authority: None,
        }
    }

    fn retire_video_frames(&self, retired: Vec<VideoFrameIdentity>) {
        for frame in retired {
            video_service::retire_video_frame_round(
                frame.source,
                frame.display,
                frame.generation,
                self.id,
            );
        }
    }

    pub(crate) fn send_video_frame(
        &self,
        msg: Arc<Message>,
        source: VideoSource,
        display: usize,
        generation: u64,
    ) {
        if let Some(tx) = self.tx_video.as_ref() {
            self.retire_video_frames(tx.send_video_frame(msg, source, display, generation));
            tx.trace_occupancy(self.id, generation);
        } else {
            video_service::retire_video_frame_round(source, display, generation, self.id);
        }
    }

    #[cfg(target_os = "windows")]
    pub(crate) fn cm_clipboard_authority(&self) -> Option<ipc::CmClipboardAuthority> {
        self.cm_clipboard_authority.clone()
    }

    #[cfg(target_os = "windows")]
    fn set_cm_clipboard_authority(
        &mut self,
        conn_type: ipc::CmAuthConnType,
        cm_auth_token: String,
    ) {
        self.cm_clipboard_authority = Some(ipc::CmClipboardAuthority {
            id: self.id,
            conn_type,
            cm_auth_token,
        });
    }
}

impl Subscriber for ConnInner {
    #[inline]
    fn id(&self) -> i32 {
        self.id
    }

    #[inline]
    fn send(&mut self, msg: Arc<Message>) {
        let tx_by_audio = match &msg.union {
            Some(message::Union::AudioFrame(_)) => true,
            Some(message::Union::Misc(misc)) => {
                matches!(&misc.union, Some(misc::Union::AudioFormat(_)))
            }
            _ => false,
        };
        if tx_by_audio {
            if let Some(tx) = self.tx_audio.as_ref() {
                tx.send(msg);
            }
            return;
        }

        match &msg.union {
            Some(message::Union::VideoFrame(_)) => {
                log::error!("video frame bypassed exact acknowledgement-round enqueue");
            }
            Some(message::Union::Misc(misc))
                if matches!(&misc.union, Some(misc::Union::SwitchDisplay(_))) =>
            {
                if let Some(tx) = self.tx_video.as_ref() {
                    self.retire_video_frames(tx.send_switch_display(msg));
                }
            }
            _ => {
                if let Some(tx) = self.tx.as_ref() {
                    if let Err(err) = tx.send(msg) {
                        log::warn!("controlled control egress rejected a service message: {err}");
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod display_control_validation_tests {
    use super::*;

    #[test]
    fn r_s11go_controlled_display_requests_are_exact_or_terminal() {
        assert!(!capture_display_has_exactly_one_operation(
            &CaptureDisplays::new()
        ));
        for displays in [
            CaptureDisplays {
                add: vec![0],
                ..Default::default()
            },
            CaptureDisplays {
                sub: vec![0],
                ..Default::default()
            },
            CaptureDisplays {
                set: vec![0],
                ..Default::default()
            },
        ] {
            assert!(capture_display_has_exactly_one_operation(&displays));
        }
        assert!(!capture_display_has_exactly_one_operation(
            &CaptureDisplays {
                add: vec![0],
                set: vec![0],
                ..Default::default()
            }
        ));

        assert!(switch_display_resolution_is_well_formed(0, 0));
        assert!(switch_display_resolution_is_well_formed(1, 1));
        assert!(!switch_display_resolution_is_well_formed(1, 0));
        assert!(!switch_display_resolution_is_well_formed(-1, -1));
        assert!(!switch_display_resolution_is_well_formed(
            MAX_PEER_DISPLAY_DIMENSION + 1,
            MAX_PEER_DISPLAY_DIMENSION + 1,
        ));
    }
}

#[cfg(test)]
mod cm_process_generation_tests {
    use super::*;

    struct FakeCmProcess {
        identity: u64,
        exited: bool,
        reap_error: bool,
        reap_count: Arc<AtomicUsize>,
    }

    impl CmOwnedProcess for FakeCmProcess {
        type Identity = u64;

        fn identity(&self) -> Self::Identity {
            self.identity
        }

        fn try_reap_exited(&mut self) -> ResultType<bool> {
            self.reap_count.fetch_add(1, Ordering::SeqCst);
            if self.reap_error {
                bail!("synthetic process liveness query failed");
            }
            Ok(self.exited)
        }

        fn end(&mut self) -> ResultType<()> {
            self.exited = true;
            Ok(())
        }
    }

    #[test]
    fn a_manager_that_has_not_answered_for_long_is_ended_and_replaced() {
        let state = StdMutex::new(None);
        let launches = AtomicUsize::new(0);
        let lease = || {
            lease_or_launch_cm_process(&state, "--cm", || {
                Ok(FakeCmProcess {
                    identity: launches.fetch_add(1, Ordering::SeqCst) as u64 + 1,
                    exited: false,
                    reap_error: false,
                    reap_count: Default::default(),
                })
            })
            .unwrap()
        };
        let replacements = AtomicU32::new(0);
        let next = || {
            end_hung_cm_process(&state, &replacements).unwrap();
            lease()
        };
        let ago = |seconds| Instant::now() - Duration::from_secs(seconds);
        let first = lease();
        first.note_silence(Instant::now());
        assert_eq!(next().identity, 1, "it may still be starting");
        first.note_answer();
        first.note_silence(ago(46));
        first.note_silence(Instant::now());
        first.note_answer();
        assert_eq!(next().identity, 1, "it has answered meanwhile");

        first.note_silence(ago(46));
        first.note_silence(Instant::now());
        let second = next();
        assert_eq!(second.identity, 2);
        assert!(first.process.lock().unwrap().exited);
        // A slow computer gets there in the end.
        second.note_silence(ago(46));
        assert_eq!(next().identity, 2);
        second.note_answer();
        second.note_silence(ago(91));
        let third = next();
        assert_eq!(third.identity, 3);
        third.note_silence(ago(91));
        assert_eq!(next().identity, 3);
        replacements.store(u32::MAX, Ordering::Relaxed);
        assert_eq!(cm_patience(&replacements), Duration::from_secs(720));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_child_that_hangs_is_ended() {
        let child = std::process::Command::new("sleep").arg("600").spawn().unwrap();
        let mut process = OwnChild::new(child);
        assert!(!process.try_reap_exited().unwrap());
        process.end().unwrap();
        let start = Instant::now();
        while !process.try_reap_exited().unwrap() {
            assert!(start.elapsed() < Duration::from_secs(5), "it still runs");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn active_authentication_lease_prevents_reap_and_generation_replacement() {
        let state = StdMutex::new(None);
        let launches = AtomicUsize::new(0);
        let reaps = Arc::new(AtomicUsize::new(0));
        let launch = || {
            let identity = launches.fetch_add(1, Ordering::SeqCst) as u64 + 1;
            Ok(FakeCmProcess {
                identity,
                exited: false,
                reap_error: false,
                reap_count: reaps.clone(),
            })
        };

        let first = lease_or_launch_cm_process(&state, "--cm", launch).unwrap();
        let second = lease_or_launch_cm_process(&state, "--cm", launch).unwrap();
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(launches.load(Ordering::SeqCst), 1);

        first.process.lock().unwrap().exited = true;
        let third = lease_or_launch_cm_process(&state, "--cm", launch).unwrap();
        assert!(Arc::ptr_eq(&first, &third));
        assert_eq!(reaps.load(Ordering::SeqCst), 0);
        assert_eq!(launches.load(Ordering::SeqCst), 1);

        drop(second);
        drop(third);
        drop(first);
        let replacement = lease_or_launch_cm_process(&state, "--cm", launch).unwrap();
        assert_eq!(replacement.identity, 2);
        assert_eq!(reaps.load(Ordering::SeqCst), 1);
        assert_eq!(launches.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn failed_authentication_retires_only_the_unshared_exited_generation() {
        let state = StdMutex::new(None);
        let reaps = Arc::new(AtomicUsize::new(0));
        let generation = lease_or_launch_cm_process(&state, "--cm", || {
            Ok(FakeCmProcess {
                identity: 7,
                exited: true,
                reap_error: false,
                reap_count: reaps.clone(),
            })
        })
        .unwrap();
        let other_authentication = generation.clone();

        retire_failed_cm_process_if_exited(&state, &generation).unwrap();
        assert_eq!(reaps.load(Ordering::SeqCst), 0);
        assert!(lease_existing_cm_process(&state, "--cm").is_ok());

        drop(other_authentication);
        retire_failed_cm_process_if_exited(&state, &generation).unwrap();
        assert_eq!(reaps.load(Ordering::SeqCst), 1);
        assert!(lease_existing_cm_process(&state, "--cm").is_err());
        assert!(lease_existing_cm_process(&state, "--cm-no-ui").is_err());
    }

    #[test]
    fn concurrent_selection_launches_one_generation() {
        let state = Arc::new(StdMutex::new(None));
        let launches = Arc::new(AtomicUsize::new(0));
        let reaps = Arc::new(AtomicUsize::new(0));
        let start = Arc::new(std::sync::Barrier::new(9));

        std::thread::scope(|scope| {
            let mut workers = Vec::new();
            for _ in 0..8 {
                let state = state.clone();
                let launches = launches.clone();
                let reaps = reaps.clone();
                let start = start.clone();
                workers.push(scope.spawn(move || {
                    start.wait();
                    lease_or_launch_cm_process(&state, "--cm", || {
                        let identity = launches.fetch_add(1, Ordering::SeqCst) as u64 + 1;
                        Ok(FakeCmProcess {
                            identity,
                            exited: false,
                            reap_error: false,
                            reap_count: reaps,
                        })
                    })
                    .unwrap()
                }));
            }
            start.wait();
            for worker in workers {
                assert_eq!(worker.join().unwrap().identity, 1);
            }
        });

        assert_eq!(launches.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn uncertain_liveness_preserves_the_exact_generation() {
        let state = StdMutex::new(None);
        let launches = AtomicUsize::new(0);
        let reaps = Arc::new(AtomicUsize::new(0));
        let generation = lease_or_launch_cm_process(&state, "--cm", || {
            launches.fetch_add(1, Ordering::SeqCst);
            Ok(FakeCmProcess {
                identity: 11,
                exited: false,
                reap_error: true,
                reap_count: reaps.clone(),
            })
        })
        .unwrap();
        drop(generation);

        assert!(lease_or_launch_cm_process(&state, "--cm", || {
            launches.fetch_add(1, Ordering::SeqCst);
            Ok(FakeCmProcess {
                identity: 12,
                exited: false,
                reap_error: false,
                reap_count: reaps.clone(),
            })
        })
        .is_err());
        assert_eq!(launches.load(Ordering::SeqCst), 1);
        assert_eq!(reaps.load(Ordering::SeqCst), 1);
        assert_eq!(
            lease_existing_cm_process(&state, "--cm").unwrap().identity,
            11
        );
    }
}

#[cfg(test)]
mod control_egress_tests {
    use super::*;

    fn control() -> Arc<Message> {
        Arc::new(Message::new())
    }

    fn cursor(x: i32) -> Arc<Message> {
        let mut message = Message::new();
        message.set_cursor_position(CursorPosition {
            x,
            y: x,
            ..Default::default()
        });
        Arc::new(message)
    }

    fn screenshot(bytes: usize) -> Arc<Message> {
        let mut message = Message::new();
        message.set_screenshot_response(ScreenshotResponse {
            data: vec![0; bytes].into(),
            ..Default::default()
        });
        Arc::new(message)
    }

    fn received_message(item: ControlEgressItem) -> Arc<Message> {
        match item {
            ControlEgressItem::Message(message) => message,
            ControlEgressItem::Failed(failure) => {
                panic!("expected a message, got terminal failure: {failure}")
            }
        }
    }

    #[test]
    fn r_s11gw_cursor_positions_replace_only_the_trailing_cursor() {
        let (sender, mut receiver) = control_egress_channel();
        let first_cursor = cursor(1);
        let barrier = control();
        let latest_cursor = cursor(3);

        sender.send(Arc::clone(&first_cursor)).unwrap();
        sender.send(Arc::clone(&barrier)).unwrap();
        sender.send(cursor(2)).unwrap();
        sender.send(Arc::clone(&latest_cursor)).unwrap();

        let first = received_message(receiver.blocking_recv().unwrap());
        let second = received_message(receiver.blocking_recv().unwrap());
        let third = received_message(receiver.blocking_recv().unwrap());
        assert!(Arc::ptr_eq(&first, &first_cursor));
        assert!(Arc::ptr_eq(&second, &barrier));
        assert!(Arc::ptr_eq(&third, &latest_cursor));
        assert!(receiver.take_next().unwrap().is_none());
    }

    /// A clip larger than a message may be ended the session here.
    #[test]
    fn a_clip_of_any_size_waits_until_a_newer_one_replaces_it() {
        let clip = |bytes| {
            let mut message = Message::new();
            message.set_multi_clipboards(MultiClipboards {
                clipboards: vec![Clipboard {
                    content: vec![0; bytes].into(),
                    ..Default::default()
                }],
                ..Default::default()
            });
            Arc::new(message)
        };
        let (sender, mut receiver) = control_egress_channel();
        let old = clip(CONTROL_EGRESS_MAX_PAYLOAD_BYTES + 1);
        let old_weak = Arc::downgrade(&old);
        let new = clip(2 * CONTROL_EGRESS_MAX_PAYLOAD_BYTES);
        let other = control();
        sender.send(old).unwrap();
        sender.send(Arc::clone(&new)).unwrap();
        assert!(old_weak.upgrade().is_none());
        sender.send(Arc::clone(&other)).unwrap();
        // The clip does not hold up anything else.
        let first = received_message(receiver.blocking_recv().unwrap());
        let second = received_message(receiver.blocking_recv().unwrap());
        assert!(Arc::ptr_eq(&first, &other));
        assert!(Arc::ptr_eq(&second, &new));
        assert!(receiver.take_next().unwrap().is_none());
    }

    #[test]
    fn r_s11gw_count_saturation_is_terminal_and_releases_exact_messages() {
        let limits = ControlEgressLimits {
            max_messages: 2,
            max_payload_bytes: CONTROL_EGRESS_MAX_PAYLOAD_BYTES,
            max_queued_bytes: CONTROL_EGRESS_MAX_QUEUED_BYTES,
        };
        let (sender, mut receiver) = control_egress_channel_with_limits(limits);
        let first = control();
        let second = control();
        let first_weak = Arc::downgrade(&first);
        let second_weak = Arc::downgrade(&second);
        sender.send(first).unwrap();
        sender.send(second).unwrap();

        assert_eq!(
            sender.send(control()),
            Err(ControlEgressAdmissionError::Failed(
                ControlEgressFailure::MessageCapacity {
                    queued: 3,
                    limit: 2,
                }
            ))
        );
        assert!(first_weak.upgrade().is_none());
        assert!(second_weak.upgrade().is_none());
        assert!(matches!(
            receiver.blocking_recv(),
            Some(ControlEgressItem::Failed(
                ControlEgressFailure::MessageCapacity {
                    queued: 3,
                    limit: 2
                }
            ))
        ));
        assert!(receiver.blocking_recv().is_none());

        let (sender, mut receiver) = control_egress_channel();
        let mut retained = Vec::new();
        for _ in 0..256 {
            let message = control();
            retained.push(Arc::downgrade(&message));
            sender.send(message).unwrap();
        }
        let failure = ControlEgressFailure::MessageCapacity {
            queued: 257,
            limit: 256,
        };
        assert_eq!(sender.send(control()), Err(ControlEgressAdmissionError::Failed(failure)));
        assert!(retained.iter().all(|message| message.upgrade().is_none()));
        assert!(matches!(
            receiver.take_next(),
            Ok(Some(ControlEgressItem::Failed(actual))) if actual == failure
        ));
        assert!(receiver.take_next().is_err());
        assert_eq!(sender.send(control()), Err(ControlEgressAdmissionError::ReceiverGone));
        println!("CONTROL_EGRESS_DEFAULT=observed accepted=256 refused=1 retained=0 terminal_once=true");
    }

    #[test]
    fn r_s11gw_byte_and_wire_bounds_fail_the_exact_round_closed() {
        let small_cursor = cursor(1);
        let large_cursor = cursor(i32::MAX);
        let small_cursor_weak = Arc::downgrade(&small_cursor);
        let large_payload_bytes = usize::try_from(large_cursor.compute_size()).unwrap();
        let large_retained_bytes = large_payload_bytes + std::mem::size_of::<QueuedControlEgress>();
        let (sender, mut receiver) = control_egress_channel_with_limits(ControlEgressLimits {
            max_messages: 1,
            max_payload_bytes: large_payload_bytes,
            max_queued_bytes: large_retained_bytes,
        });
        sender.send(small_cursor).unwrap();
        sender.send(Arc::clone(&large_cursor)).unwrap();
        assert!(small_cursor_weak.upgrade().is_none());
        let replaced = received_message(receiver.blocking_recv().unwrap());
        assert!(Arc::ptr_eq(&replaced, &large_cursor));
        let after_drain = cursor(i32::MAX);
        sender.send(Arc::clone(&after_drain)).unwrap();
        let drained = received_message(receiver.blocking_recv().unwrap());
        assert!(Arc::ptr_eq(&drained, &after_drain));

        let message = screenshot(64);
        let payload_bytes = usize::try_from(message.compute_size()).unwrap();
        let retained_bytes = payload_bytes + std::mem::size_of::<QueuedControlEgress>();
        let (sender, mut receiver) = control_egress_channel_with_limits(ControlEgressLimits {
            max_messages: 2,
            max_payload_bytes: payload_bytes,
            max_queued_bytes: retained_bytes - 1,
        });
        assert!(matches!(
            sender.send(message),
            Err(ControlEgressAdmissionError::Failed(
                ControlEgressFailure::ByteCapacity { .. }
            ))
        ));
        assert!(matches!(
            receiver.blocking_recv(),
            Some(ControlEgressItem::Failed(
                ControlEgressFailure::ByteCapacity { .. }
            ))
        ));

        let message = screenshot(64);
        let payload_bytes = usize::try_from(message.compute_size()).unwrap();
        let (sender, mut receiver) = control_egress_channel_with_limits(ControlEgressLimits {
            max_messages: 2,
            max_payload_bytes: payload_bytes - 1,
            max_queued_bytes: CONTROL_EGRESS_MAX_QUEUED_BYTES,
        });
        assert_eq!(
            sender.send(message),
            Err(ControlEgressAdmissionError::Failed(
                ControlEgressFailure::MessageTooLarge {
                    payload_bytes,
                    limit: payload_bytes - 1,
                }
            ))
        );
        assert!(matches!(
            receiver.blocking_recv(),
            Some(ControlEgressItem::Failed(
                ControlEgressFailure::MessageTooLarge { .. }
            ))
        ));
    }

    #[test]
    fn r_s11gw_media_bypass_and_receiver_retirement_are_visible() {
        let mut audio = Message::new();
        audio.set_audio_frame(AudioFrame::default());
        let mut audio_misc = Misc::new();
        audio_misc.set_audio_format(AudioFormat::default());
        let mut audio_format = Message::new();
        audio_format.set_misc(audio_misc);
        let mut video = Message::new();
        video.set_video_frame(VideoFrame::default());
        let mut switch_misc = Misc::new();
        switch_misc.set_switch_display(SwitchDisplay::default());
        let mut switch_display = Message::new();
        switch_display.set_misc(switch_misc);

        for media in [audio, audio_format, video, switch_display] {
            let (sender, mut receiver) = control_egress_channel();
            assert_eq!(
                sender.send(Arc::new(media)),
                Err(ControlEgressAdmissionError::Failed(
                    ControlEgressFailure::WrongMessageClass
                ))
            );
            assert!(matches!(
                receiver.blocking_recv(),
                Some(ControlEgressItem::Failed(
                    ControlEgressFailure::WrongMessageClass
                ))
            ));
        }

        let (sender, receiver) = control_egress_channel();
        let pending = control();
        let pending_weak = Arc::downgrade(&pending);
        sender.send(pending).unwrap();
        drop(receiver);
        assert!(pending_weak.upgrade().is_none());
        assert_eq!(
            sender.send(control()),
            Err(ControlEgressAdmissionError::ReceiverGone)
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn r_s11gw_async_receiver_waits_without_polling_and_closes() {
        let (sender, mut receiver) = control_egress_channel();
        assert!(time::timeout(Duration::from_millis(20), receiver.recv())
            .await
            .is_err());
        let expected = control();
        sender.send(Arc::clone(&expected)).unwrap();
        let actual = time::timeout(Duration::from_secs(1), receiver.recv())
            .await
            .unwrap()
            .map(received_message)
            .unwrap();
        assert!(Arc::ptr_eq(&actual, &expected));
        drop(sender);
        assert!(time::timeout(Duration::from_secs(1), receiver.recv())
            .await
            .unwrap()
            .is_none());

        for overflow in [false, true] {
            let (sender, mut receiver) = control_egress_channel();
            let stale = overflow.then(|| sender.clone());
            let barrier = Arc::new(tokio::sync::Barrier::new(9));
            let mut producers = tokio::task::JoinSet::new();
            let per_producer = if overflow { 64 } else { 16 };
            for producer in 0..8 {
                let sender = sender.clone();
                let barrier = Arc::clone(&barrier);
                producers.spawn(async move {
                    barrier.wait().await;
                    let mut accepted = 0;
                    let mut refused = 0;
                    let mut unexpected = 0;
                    let mut retained = Vec::new();
                    for sequence in 0..per_producer {
                        let mut response = ScreenshotResponse::new();
                        response.sid = format!("{producer}:{sequence}");
                        let mut message = Message::new();
                        message.set_screenshot_response(response);
                        let message = Arc::new(message);
                        retained.push(Arc::downgrade(&message));
                        match sender.send(message) {
                            Ok(()) => accepted += 1,
                            Err(ControlEgressAdmissionError::Failed(
                                ControlEgressFailure::MessageCapacity { queued: 257, limit: 256 },
                            )) => refused += 1,
                            Err(_) => unexpected += 1,
                        }
                    }
                    (accepted, refused, unexpected, retained)
                });
            }
            drop(sender);
            let mut delivered = Vec::new();
            let mut terminal = None;
            let mut outcomes = Vec::new();
            let completed = time::timeout(Duration::from_secs(2), async {
                barrier.wait().await;
                if !overflow {
                    while let Some(item) = receiver.recv().await {
                        match item {
                            ControlEgressItem::Message(message) => delivered.push(message),
                            ControlEgressItem::Failed(failure) => {
                                terminal = Some(failure);
                                break;
                            }
                        }
                    }
                }
                while let Some(outcome) = producers.join_next().await {
                    outcomes.push(outcome);
                }
            })
            .await;
            // Keep exact task ownership on timeout and join before any assertion.
            producers.abort_all();
            while let Some(outcome) = producers.join_next().await {
                outcomes.push(outcome);
            }
            assert!(completed.is_ok(), "competing producers and receiver must finish");
            assert_eq!(outcomes.len(), 8);
            let (mut accepted, mut refused, mut unexpected) = (0, 0, 0);
            let mut retained = Vec::new();
            for outcome in outcomes {
                let (ok, full, other, owners) = outcome.unwrap();
                accepted += ok;
                refused += full;
                unexpected += other;
                retained.extend(owners);
            }
            assert_eq!(unexpected, 0);
            if overflow {
                let failure = ControlEgressFailure::MessageCapacity {
                    queued: 257,
                    limit: 256,
                };
                assert_eq!((accepted, refused), (256, 256));
                assert_eq!(
                    stale.as_ref().unwrap().send(control()),
                    Err(ControlEgressAdmissionError::Failed(failure))
                );
                match receiver.take_next() {
                    Ok(Some(ControlEgressItem::Failed(failure))) => terminal = Some(failure),
                    _ => panic!("saturation must publish one terminal outcome"),
                }
                assert_eq!(terminal, Some(failure));
                assert!(receiver.take_next().is_err());
                assert_eq!(
                    stale.as_ref().unwrap().send(control()),
                    Err(ControlEgressAdmissionError::ReceiverGone)
                );
            } else {
                assert_eq!((accepted, refused), (128, 0));
                assert!(terminal.is_none());
                assert_eq!(delivered.len(), 128);
                let mut next = [0; 8];
                for message in &delivered {
                    let Some(message::Union::ScreenshotResponse(response)) = &message.union else {
                        panic!("producer response changed class");
                    };
                    let (producer, sequence) = response.sid.split_once(':').unwrap();
                    let producer: usize = producer.parse().unwrap();
                    let sequence: usize = sequence.parse().unwrap();
                    assert!(producer < next.len());
                    assert_eq!(sequence, next[producer]);
                    next[producer] += 1;
                }
                assert_eq!(next, [16; 8]);
            }
            let delivered_count = delivered.len();
            drop(delivered);
            drop(receiver);
            assert!(retained.iter().all(|message| message.upgrade().is_none()));
            println!(
                "CONTROL_EGRESS_CONCURRENCY=observed mode={} producers=8 offered={} accepted={accepted} refused={refused} delivered={delivered_count} retained=0 workers=joined",
                if overflow { "overflow" } else { "drain" },
                per_producer * 8,
            );
        }
    }
}

#[cfg(test)]
mod audio_egress_tests {
    use super::*;

    fn frame(data: &[u8]) -> Arc<Message> {
        let mut message = Message::new();
        message.set_audio_frame(AudioFrame {
            data: data.to_vec().into(),
            ..Default::default()
        });
        Arc::new(message)
    }

    fn format(sample_rate: u32) -> Arc<Message> {
        let mut misc = Misc::new();
        misc.set_audio_format(AudioFormat {
            sample_rate,
            channels: 2,
            ..Default::default()
        });
        let mut message = Message::new();
        message.set_misc(misc);
        Arc::new(message)
    }

    fn frame_data(message: &Message) -> &[u8] {
        match &message.union {
            Some(message::Union::AudioFrame(frame)) => &frame.data,
            _ => panic!("expected an audio frame"),
        }
    }

    fn format_sample_rate(message: &Message) -> u32 {
        match &message.union {
            Some(message::Union::Misc(misc)) => match &misc.union {
                Some(misc::Union::AudioFormat(format)) => format.sample_rate,
                _ => panic!("expected an audio format"),
            },
            _ => panic!("expected an audio format"),
        }
    }

    #[test]
    fn r_s11eh_audio_egress_keeps_a_burst_but_nothing_old() {
        let (sender, mut receiver) = audio_egress_channel();
        let all: Vec<[u8; 1]> = (0..AUDIO_EGRESS_FRAMES as u8 + 3).map(|number| [number]).collect();
        // The first three are too old when the connection can send again.
        for (count, kept) in [(3, &all[..3]), (all.len(), &all[3..])] {
            all[..count].iter().for_each(|number| sender.send(frame(number)));
            for number in kept {
                let (_, actual) = receiver.blocking_recv().unwrap();
                assert_eq!(frame_data(&actual), number);
            }
            assert!(receiver.take_next().is_none());
        }
    }

    #[test]
    fn r_s11eh_audio_format_precedes_its_frames() {
        let (sender, mut receiver) = audio_egress_channel();
        sender.send(frame(b"of the former format"));
        sender.send(format(48_000));
        sender.send(frame(b"first"));

        let (_, actual_format) = receiver
            .blocking_recv()
            .expect("the pending format must remain available");
        let (_, actual_frame) = receiver
            .blocking_recv()
            .expect("the pending frame must remain available");
        assert_eq!(format_sample_rate(&actual_format), 48_000);
        assert_eq!(frame_data(&actual_frame), b"first");
        assert!(receiver.take_next().is_none());
    }

    #[test]
    fn r_s11eh_new_audio_format_retires_an_old_pending_frame() {
        let (sender, mut receiver) = audio_egress_channel();
        sender.send(format(24_000));
        sender.send(frame(b"old-generation"));
        sender.send(format(48_000));
        sender.send(frame(b"new-generation"));

        let (_, actual_format) = receiver
            .blocking_recv()
            .expect("the replacement format must remain available");
        let (_, actual_frame) = receiver
            .blocking_recv()
            .expect("the replacement frame must remain available");
        assert_eq!(format_sample_rate(&actual_format), 48_000);
        assert_eq!(frame_data(&actual_frame), b"new-generation");
        assert!(receiver.take_next().is_none());
    }

    #[test]
    fn r_s11eh_conn_inner_routes_audio_away_from_control_and_video() {
        let (control_sender, mut control_receiver) = control_egress_channel();
        let (video_sender, mut video_receiver) = video_egress_channel();
        let (audio_sender, mut audio_receiver) = audio_egress_channel();
        let mut subscriber = ConnInner::with_audio(
            41,
            Some(control_sender),
            Some(video_sender),
            Some(audio_sender),
        );

        subscriber.send(format(48_000));
        subscriber.send(frame(b"audio"));
        let control = Arc::new(Message::new());
        subscriber.send(Arc::clone(&control));
        let mut video = Message::new();
        video.set_video_frame(VideoFrame {
            display: 0,
            generation: 1,
            union: Some(video_frame::Union::Rgb(RGB::new())),
            ..Default::default()
        });
        subscriber.send_video_frame(Arc::new(video), VideoSource::Monitor, 0, 1);

        let actual_control = match control_receiver
            .blocking_recv()
            .expect("control traffic must retain its existing channel")
        {
            ControlEgressItem::Message(message) => message,
            ControlEgressItem::Failed(failure) => {
                panic!("control traffic became terminal: {failure}")
            }
        };
        assert!(Arc::ptr_eq(&actual_control, &control));
        assert!(control_receiver.take_next().unwrap().is_none());
        assert!(matches!(
            video_receiver.take_next(),
            Some(VideoEgressItem::Frame(_))
        ));
        assert!(video_receiver.take_next().is_none());

        let (_, actual_format) = audio_receiver
            .blocking_recv()
            .expect("audio format must use the audio mailbox");
        let (_, actual_frame) = audio_receiver
            .blocking_recv()
            .expect("audio frame must use the audio mailbox");
        assert_eq!(format_sample_rate(&actual_format), 48_000);
        assert_eq!(frame_data(&actual_frame), b"audio");
    }

    #[test]
    fn r_s11eh_audio_egress_closes_after_the_exact_sender_retires() {
        let (sender, mut receiver) = audio_egress_channel();
        drop(sender);
        assert!(receiver.blocking_recv().is_none());

        let (sender, receiver) = audio_egress_channel();
        let pending = frame(b"retained-until-receiver-close");
        let pending_weak = Arc::downgrade(&pending);
        sender.send(pending);
        drop(receiver);
        assert!(
            pending_weak.upgrade().is_none(),
            "receiver retirement must release retained audio without another producer send"
        );
        drop(sender);
    }

    #[tokio::test]
    async fn r_s11eh_async_audio_egress_waits_without_polling_and_closes() {
        let (sender, mut receiver) = audio_egress_channel();
        assert!(
            time::timeout(Duration::from_millis(20), receiver.recv())
                .await
                .is_err(),
            "an empty audio mailbox must remain pending"
        );

        let expected = frame(b"async");
        sender.send(Arc::clone(&expected));
        let (_, actual) = time::timeout(Duration::from_secs(1), receiver.recv())
            .await
            .expect("audio wake must be bounded")
            .expect("the live sender must keep the mailbox open");
        assert!(Arc::ptr_eq(&actual, &expected));

        drop(sender);
        assert!(time::timeout(Duration::from_secs(1), receiver.recv())
            .await
            .expect("sender retirement must wake the receiver")
            .is_none());
    }
}

#[cfg(test)]
mod video_login_tests {
    use super::*;

    #[test]
    fn r_s11fk_video_login_requires_exact_version_without_affecting_nonvideo_sessions() {
        let mut remote = LoginRequest::new();
        assert!(login_video_frame_receipt_version_is_compatible(&remote), "hardened.6");
        remote.video_frame_receipt_version = VIDEO_FRAME_RECEIPT_VERSION + 1;
        assert!(!login_video_frame_receipt_version_is_compatible(&remote));
        remote.video_frame_receipt_version = VIDEO_FRAME_RECEIPT_VERSION;
        assert!(login_video_frame_receipt_version_is_compatible(&remote));

        let mut camera = LoginRequest::new();
        camera.set_view_camera(ViewCamera::new());
        assert!(login_video_frame_receipt_version_is_compatible(&camera));
        camera.video_frame_receipt_version = VIDEO_FRAME_RECEIPT_VERSION;
        assert!(login_video_frame_receipt_version_is_compatible(&camera));

        let mut file = LoginRequest::new();
        file.set_file_transfer(FileTransfer::new());
        assert!(login_video_frame_receipt_version_is_compatible(&file));

        let mut terminal = LoginRequest::new();
        terminal.set_terminal(Terminal::new());
        assert!(login_video_frame_receipt_version_is_compatible(&terminal));
    }
}

#[cfg(test)]
mod video_egress_tests {
    use super::*;

    fn encoded_video(display: usize, key: bool, data: &[u8], generation: u64) -> Arc<Message> {
        let mut video = VideoFrame::new();
        video.display = i32::try_from(display).expect("test display must fit i32");
        video.generation = generation;
        video.set_vp9s(EncodedVideoFrames {
            frames: vec![EncodedVideoFrame {
                data: data.to_vec().into(),
                key,
                ..Default::default()
            }],
            ..Default::default()
        });
        let mut message = Message::new();
        message.set_video_frame(video);
        Arc::new(message)
    }

    fn switch_display(display: usize) -> Arc<Message> {
        let mut misc = Misc::new();
        misc.set_switch_display(SwitchDisplay {
            display: i32::try_from(display).expect("test display must fit i32"),
            ..Default::default()
        });
        let mut message = Message::new();
        message.set_misc(misc);
        Arc::new(message)
    }

    fn identity(source: VideoSource, display: usize, generation: u64) -> VideoFrameIdentity {
        VideoFrameIdentity {
            source,
            display,
            generation,
        }
    }

    #[test]
    fn r_s11fb_latest_independent_frame_replaces_only_the_same_display() {
        let (sender, mut receiver) = video_egress_channel();
        assert!(sender
            .send_video_frame(
                encoded_video(0, true, b"old", 1),
                VideoSource::Monitor,
                0,
                1
            )
            .is_empty());
        assert_eq!(
            sender.send_video_frame(
                encoded_video(0, true, b"latest", 2),
                VideoSource::Monitor,
                0,
                2,
            ),
            vec![identity(VideoSource::Monitor, 0, 1)]
        );

        let Some(VideoEgressItem::Frame(frame)) = receiver.take_next() else {
            panic!("the latest independent frame must remain ready");
        };
        assert_eq!(frame.identity(), identity(VideoSource::Monitor, 0, 2));
        assert!(frame.is_independent());
        assert!(receiver.take_next().is_none());
    }

    #[test]
    fn r_s11fb_fresh_display_rejects_dependent_until_independent() {
        let (sender, mut receiver) = video_egress_channel();
        assert_eq!(
            sender.send_video_frame(
                encoded_video(0, false, b"delta", 9),
                VideoSource::Monitor,
                0,
                9,
            ),
            vec![identity(VideoSource::Monitor, 0, 9)]
        );
        assert!(matches!(
            receiver.take_next(),
            Some(VideoEgressItem::RefreshRequired { display: 0 })
        ));

        assert!(sender
            .send_video_frame(
                encoded_video(0, true, b"key", 10),
                VideoSource::Monitor,
                0,
                10
            )
            .is_empty());
        let Some(VideoEgressItem::Frame(frame)) = receiver.take_next() else {
            panic!("an independent frame must open a fresh display");
        };
        assert_eq!(frame.identity(), identity(VideoSource::Monitor, 0, 10));
        assert!(frame.is_independent());
    }

    #[test]
    fn r_s11fb_dependent_replacement_requests_an_independent_sequence() {
        let (sender, mut receiver) = video_egress_channel();
        assert!(sender
            .send_video_frame(
                encoded_video(0, true, b"key", 10),
                VideoSource::Monitor,
                0,
                10
            )
            .is_empty());
        assert!(matches!(
            receiver.take_next(),
            Some(VideoEgressItem::Frame(_))
        ));
        assert!(sender
            .send_video_frame(
                encoded_video(0, false, b"one", 11),
                VideoSource::Monitor,
                0,
                11
            )
            .is_empty());
        assert_eq!(
            sender.send_video_frame(
                encoded_video(0, false, b"two", 12),
                VideoSource::Monitor,
                0,
                12,
            ),
            vec![
                identity(VideoSource::Monitor, 0, 11),
                identity(VideoSource::Monitor, 0, 12),
            ]
        );
        assert!(matches!(
            receiver.take_next(),
            Some(VideoEgressItem::RefreshRequired { display: 0 })
        ));

        assert_eq!(
            sender.send_video_frame(
                encoded_video(0, false, b"three", 13),
                VideoSource::Monitor,
                0,
                13,
            ),
            vec![identity(VideoSource::Monitor, 0, 13)]
        );
        assert!(matches!(
            receiver.take_next(),
            Some(VideoEgressItem::RefreshRequired { display: 0 })
        ));

        assert!(sender
            .send_video_frame(
                encoded_video(0, true, b"key", 14),
                VideoSource::Monitor,
                0,
                14
            )
            .is_empty());
        let Some(VideoEgressItem::Frame(frame)) = receiver.take_next() else {
            panic!("an independent frame must reopen the display");
        };
        assert_eq!(frame.identity(), identity(VideoSource::Monitor, 0, 14));
    }

    #[test]
    fn r_s11fb_displays_are_isolated_and_round_robin_ready() {
        let (sender, mut receiver) = video_egress_channel();
        assert!(sender
            .send_video_frame(
                encoded_video(2, true, b"two", 20),
                VideoSource::Monitor,
                2,
                20
            )
            .is_empty());
        assert!(sender
            .send_video_frame(
                encoded_video(7, true, b"seven", 21),
                VideoSource::Camera(0),
                7,
                21
            )
            .is_empty());

        let Some(VideoEgressItem::Frame(first)) = receiver.take_next() else {
            panic!("first display must be ready");
        };
        assert!(sender
            .send_video_frame(
                encoded_video(2, true, b"two-again", 22),
                VideoSource::Monitor,
                2,
                22,
            )
            .is_empty());
        let Some(VideoEgressItem::Frame(second)) = receiver.take_next() else {
            panic!("second display must be ready");
        };
        let Some(VideoEgressItem::Frame(third)) = receiver.take_next() else {
            panic!("requeued first display must follow already-ready second display");
        };
        assert_eq!(first.identity(), identity(VideoSource::Monitor, 2, 20));
        assert_eq!(second.identity(), identity(VideoSource::Camera(0), 7, 21));
        assert_eq!(third.identity(), identity(VideoSource::Monitor, 2, 22));
        assert!(receiver.take_next().is_none());
    }

    #[test]
    fn a_frame_of_an_ended_capture_is_not_handed_out() {
        const REFRESH: u64 = u64::MAX;
        fn take(receiver: &mut VideoEgressReceiver) -> Option<u64> {
            Some(match receiver.take_next()? {
                VideoEgressItem::Frame(frame) => frame.test_wire_generation().unwrap(),
                VideoEgressItem::RefreshRequired { .. } => REFRESH,
                VideoEgressItem::SwitchDisplay(_) => panic!("nobody switches"),
            })
        }
        let (sender, receiver) = video_egress_channel();
        let mut receiver = receiver.with_connection_owner(5_600_001);
        // Zero while nothing is captured.
        let running = Arc::new(AtomicU64::new(1));
        sender.follow_capture({
            let running = Arc::clone(&running);
            move || Some(running.load(Ordering::SeqCst)).filter(|capture| *capture != 0)
        });
        let send = |source, key, generation| {
            let message = encoded_video(0, key, b"screen", generation);
            sender.send_video_frame(message, source, 0, generation);
        };
        let monitor = VideoSource::Monitor;

        send(monitor, true, 1);
        assert_eq!(take(&mut receiver), Some(1));
        send(monitor, true, 2);
        running.store(0, Ordering::SeqCst);
        assert_eq!(take(&mut receiver), None);
        // The sharing begins again while the last frame of the former one still waits.
        running.store(1, Ordering::SeqCst);
        send(monitor, true, 3);
        running.store(2, Ordering::SeqCst);
        assert_eq!(take(&mut receiver), None);

        send(monitor, false, 4);
        assert_eq!(take(&mut receiver), Some(REFRESH), "it depends on a lost one");
        send(monitor, true, 5);
        assert_eq!(take(&mut receiver), Some(5));
        running.store(0, Ordering::SeqCst);
        send(VideoSource::Camera(0), true, 6);
        assert_eq!(take(&mut receiver), Some(6), "a camera is not the screen");
    }

    #[test]
    fn r_s11fb_switch_display_precedes_new_video_and_retires_old_video() {
        let (sender, mut receiver) = video_egress_channel();
        assert!(sender
            .send_video_frame(
                encoded_video(0, true, b"old", 30),
                VideoSource::Monitor,
                0,
                30
            )
            .is_empty());
        assert_eq!(
            sender.send_switch_display(switch_display(1)),
            vec![identity(VideoSource::Monitor, 0, 30)]
        );
        assert!(sender
            .send_video_frame(
                encoded_video(1, true, b"new", 31),
                VideoSource::Monitor,
                1,
                31
            )
            .is_empty());

        assert!(matches!(
            receiver.take_next(),
            Some(VideoEgressItem::SwitchDisplay(_))
        ));
        let Some(VideoEgressItem::Frame(frame)) = receiver.take_next() else {
            panic!("new-display video must follow the switch");
        };
        assert_eq!(frame.identity(), identity(VideoSource::Monitor, 1, 31));
    }

    #[test]
    fn r_s11fb_display_ownership_is_fixed_capacity() {
        let (sender, _receiver) = video_egress_channel();
        for display in 0..VIDEO_EGRESS_MAX_DISPLAYS {
            assert!(sender
                .send_video_frame(
                    encoded_video(display, true, b"bounded", display as u64 + 1),
                    VideoSource::Monitor,
                    display,
                    display as u64 + 1,
                )
                .is_empty());
        }
        let rejected = VIDEO_EGRESS_MAX_DISPLAYS;
        assert_eq!(
            sender.send_video_frame(
                encoded_video(rejected, true, b"overflow", 999),
                VideoSource::Monitor,
                rejected,
                999,
            ),
            vec![identity(VideoSource::Monitor, rejected, 999)]
        );
    }

    #[tokio::test]
    async fn the_mailbox_wakes_its_session_and_offers_only_what_may_go() {
        let (sender, mut receiver) = video_egress_channel();
        let now = Instant::now();
        let later = now + Duration::from_millis(9);
        let opening = |display| match display {
            0 => Opening::Later,
            1 => Opening::At(later),
            _ => Opening::Now,
        };
        assert!(time::timeout(Duration::from_millis(20), receiver.has_changed()).await.is_err());
        for (display, due) in [(0, None), (1, Some(later)), (2, Some(now))] {
            sender.send_video_frame(encoded_video(display, true, b"key", 40), VideoSource::Monitor, display, 40);
            let changed = time::timeout(Duration::from_secs(1), receiver.has_changed()).await;
            assert!(changed.expect("video wake must be bounded"));
            assert_eq!(receiver.opens(now, opening), due);
        }
        let mut take = |may_send: fn(usize) -> bool| match receiver.take_of(may_send) {
            Some(VideoEgressItem::Frame(frame)) => Some(frame.identity.display),
            _ => None,
        };
        // The two before it do not hold it up, and keep their turn.
        assert_eq!([take(|display| display == 2), take(|display| display == 2)], [Some(2), None]);
        assert_eq!([take(|_| true), take(|_| true), take(|_| true)], [Some(0), Some(1), None]);
        drop(sender);
        let changed = time::timeout(Duration::from_secs(1), receiver.has_changed()).await;
        assert!(!changed.expect("sender retirement must wake the receiver"));
    }

    #[test]
    fn after_a_move_nothing_goes_that_may_depend_on_a_lost_picture() {
        let (sender, mut receiver) = video_egress_channel();
        let send = |key, generation| {
            sender.send_video_frame(encoded_video(0, key, b"picture", generation), VideoSource::Monitor, 0, generation)
        };
        send(true, 1);
        assert!(matches!(receiver.take_next(), Some(VideoEgressItem::Frame(_))));
        send(false, 2);
        receiver.forget();
        assert!(receiver.take_next().is_none());
        send(false, 3);
        assert!(matches!(receiver.take_next(), Some(VideoEgressItem::RefreshRequired { display: 0 })));
        send(true, 4);
        assert!(matches!(receiver.take_next(), Some(VideoEgressItem::Frame(_))));
    }

    #[test]
    fn r_s11fb_closed_receiver_retires_a_stale_subscriber_enqueue() {
        let (sender, receiver) = video_egress_channel();
        drop(receiver);

        assert_eq!(
            sender.send_video_frame(
                encoded_video(0, true, b"closed", 50),
                VideoSource::Monitor,
                0,
                50,
            ),
            vec![identity(VideoSource::Monitor, 0, 50)]
        );
    }
}

const SEC30: Duration = Duration::from_secs(30);
/// How often the window at this computer hears of a transfer that goes on.
const FILE_LOG_INTERVAL: Duration = Duration::from_millis(200);

/// The next message of the peer. If this side cannot keep another one, the session only stays alive.
async fn next_message(stream: &mut super::Stream, is_full: bool) -> Option<Result<hbb_common::bytes::BytesMut, std::io::Error>> {
    if is_full {
        Some(Err(stream.tcp().keep_up().await))
    } else {
        stream.next().await
    }
}

/// Why an open connection has to end, if it does. Any message keeps a peer from being silent, but a
/// peer that has not logged in gets no more time than a silent one. `login_limit` is `None` once it
/// has.
fn expiry_reason(
    login_limit: Option<Duration>,
    open_for: Duration,
    silent_for: Duration,
    silence_limit: Duration,
) -> Option<&'static str> {
    if silent_for >= silence_limit {
        Some("Timeout")
    } else if login_limit.map_or(false, |limit| open_for >= limit) {
        Some("No login request")
    } else {
        None
    }
}

#[cfg(test)]
mod session_admission_tests {
    use super::*;

    #[test]
    fn talking_without_a_login_does_not_extend_a_session() {
        let second = Duration::from_secs(1);
        let login = Some(SEC30);
        let none = Duration::ZERO;
        assert_eq!(expiry_reason(login, SEC30 - second, none, SEC30), None);
        assert_eq!(expiry_reason(login, SEC30, none, SEC30), Some("No login request"));
        assert_eq!(expiry_reason(None, SEC30 * 100, SEC30 - second, SEC30), None);
        assert_eq!(expiry_reason(None, SEC30, SEC30, SEC30), Some("Timeout"));
        assert_eq!(expiry_reason(None, SEC30, SEC30, SEC30 * 10), None);
    }
}

/// What the run loop of a connection receives on.
struct ConnectionMailboxes {
    tx_from_cm_holder: crate::ui_cm_interface::CmEgressSender,
    rx_from_cm: crate::ui_cm_interface::CmEgressReceiver,
    rx: ControlEgressReceiver,
    rx_video: VideoEgressReceiver,
    rx_audio: AudioEgressReceiver,
    #[cfg(any(target_os = "android", target_os = "ios"))]
    rx_to_cm: mpsc::Receiver<ipc::Data>,
    #[cfg(any(target_os = "android", target_os = "ios"))]
    cm_terminal_rx: oneshot::Receiver<crate::ui_cm_interface::CmConnectionTerminal>,
    #[cfg(any(target_os = "android", target_os = "ios"))]
    tx_from_cm: crate::ui_cm_interface::CmEgressSender,
}

impl Connection {
    fn new(
        stream: super::Stream,
        id: i32,
        server: super::ServerPtrWeak,
        control_permissions: Option<ControlPermissions>,
        credential_generation: u64,
        android_generation: Option<u64>,
    ) -> (Self, ConnectionMailboxes) {
        #[cfg(not(target_os = "android"))]
        let _ = android_generation;
        // R-T15c: no legacy `Hash` challenge is constructed/sent -- CPace is the sole authenticator.
        let (tx_from_cm_holder, rx_from_cm) = crate::ui_cm_interface::cm_egress_channel();
        // holding tx_from_cm_holder to avoid cpu burning of rx_from_cm.recv when all sender closed
        let tx_from_cm = tx_from_cm_holder.clone();
        let (tx_to_cm, rx_to_cm) = mpsc::channel::<ipc::Data>(CM_COMMAND_QUEUE_CAPACITY);
        let (cm_terminal, cm_terminal_rx) = oneshot::channel();
        let (tx, rx) = control_egress_channel();
        let (tx_video, rx_video) = video_egress_channel();
        #[cfg(target_os = "android")]
        tx_video.follow_capture(move || {
            scrap::android::video_capture_for_generation(android_generation?)
        });
        let (tx_audio, rx_audio) = audio_egress_channel();
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let (tx_input, rx_input) = std_mpsc::sync_channel(INPUT_QUEUE_CAPACITY);
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let input_execution = Arc::new(InputExecutionGate::default());
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let tx_input = InputQueue {
            sender: tx_input,
            queued_bytes: Arc::new(AtomicUsize::new(0)),
            execution: Arc::clone(&input_execution),
        };
        #[cfg(target_os = "linux")]
        let (tx_cm_stream_ready, rx_cm_stream_ready) = oneshot::channel();
        #[cfg(target_os = "linux")]
        let (tx_desktop_ready, rx_desktop_ready) = oneshot::channel();
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let (cm_ipc_owner, cm_ipc_owner_closed) = oneshot::channel();
        #[cfg(target_os = "linux")]
        let linux_headless_handle =
            LinuxHeadlessHandle::new(rx_cm_stream_ready, tx_desktop_ready);
        #[cfg(target_os = "linux")]
        // Both halves of the readiness handshake must use the same connection-local decision.
        // Re-sampling desktop state in the spawned bootstrap task could make one half wait while
        // the other half deliberately omitted the result.
        let headless_cm = linux_headless_handle.is_headless;

        let cm_auth_token = crate::encode64(hbb_common::rand::random::<[u8; 32]>());
        let clip_gate = Gate::default();
        let conn = Self {
            inner: ConnInner::with_audio(id, Some(tx), Some(tx_video), Some(tx_audio)),
            // Remote control learns it at the login.
            display_idx: 0,
            stream,
            server,
            read_jobs: Vec::new(),
            file_confirmations: fs::FileConfirmations::default(),
            file_timer: crate::rustdesk_interval(time::interval(SEC30)),
            file_transfer: None,
            view_camera: false,
            #[cfg(target_os = "linux")]
            camera_catalog: None,
            terminal: false,
            port_forward_socket: None,
            port_forward_address: "".to_owned(),
            tx_to_cm,
            cm_outbox: Default::default(),
            authorized: false,
            connected_at: None,
            credential_generation,
            host_end: HostEndWatch::new(credential_generation),
            #[cfg(target_os = "android")]
            android_server_generation: android_generation.unwrap_or_default(),
            keyboard: Self::permission(keys::OPTION_ENABLE_KEYBOARD, &control_permissions),
            clipboard: Self::permission(keys::OPTION_ENABLE_CLIPBOARD, &control_permissions),
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            clipboard_writes: ClipboardWriteOwner::controlled(),
            clips_out: Default::default(),
            told_missing: Default::default(),
            clips_in: wire::Inbox::new(clip_gate.clone()),
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            announced_copy: None,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            clip_waits_for_services: false,
            #[cfg(target_os = "windows")]
            wants_clip: false,
            #[cfg(target_os = "windows")]
            looks_again: false,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            login_time: age::just_now(),
            clip_gate,
            audio: Self::permission(keys::OPTION_ENABLE_AUDIO, &control_permissions),
            // to-do: make sure is the option correct here
            file: Self::permission(keys::OPTION_ENABLE_FILE_TRANSFER, &control_permissions),
            restart: Self::permission(keys::OPTION_ENABLE_REMOTE_RESTART, &control_permissions),
            recording: Self::permission(keys::OPTION_ENABLE_RECORD_SESSION, &control_permissions),
            block_input: Self::permission(keys::OPTION_ENABLE_BLOCK_INPUT, &control_permissions),
            privacy_mode: Self::permission(keys::OPTION_ENABLE_PRIVACY_MODE, &control_permissions),
            control_permissions,
            latency_probe: LatencyProbe::new(Instant::now()),
            moving: None,
            network_delay: 0,
            beside_other_data: Default::default(),
            picture_was_overtaken: false,
            lock_after_session_end: false,
            show_remote_cursor: false,
            follow_remote_cursor: false,
            follow_remote_window: false,
            multi_ui_session: false,
            ip: "".to_owned(),
            disable_audio: false,
            #[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
            enable_file_transfer: false,
            disable_clipboard: false,
            disable_keyboard: false,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            show_my_cursor: false,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            tx_input,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            rx_input: Some(rx_input),
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            input_worker: None,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            resolution_work: None,
            lr: Default::default(),
            peer_argb: 0u32,
            chat_unanswered: false,
            file_transferred: false,
            #[cfg(windows)]
            portable: Default::default(),
            controlled_audio: None,
            voice_call_request_timestamp: None,
            voice_call_id: 0,
            voice_call_generation: 0,
            voice_call_input: None,
            options_in_login: None,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            wants_administrator: false,
            #[cfg(windows)]
            administrator: Err(String::new()),
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            administrator_files: None,
            #[cfg(target_os = "android")]
            pressed_modifiers: Default::default(),
            #[cfg(target_os = "android")]
            peer_pointer: Default::default(),
            #[cfg(target_os = "linux")]
            linux_headless_handle,
            closed: false,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            start_cm_ipc_para: Some(StartCmIpcPara {
                conn_id: id,
                cm_auth_token: cm_auth_token.clone(),
                rx_to_cm,
                cm_terminal: cm_terminal_rx,
                tx_from_cm,
                #[cfg(target_os = "linux")]
                rx_desktop_ready,
                #[cfg(target_os = "linux")]
                tx_cm_stream_ready,
                #[cfg(target_os = "linux")]
                headless_cm,
                owner_closed: cm_ipc_owner_closed,
            }),
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            cm_ipc_owner: Some(cm_ipc_owner),
            cm_terminal: Some(cm_terminal),
            cm_command_failure: None,
            #[cfg(target_os = "windows")]
            viewer_files: Default::default(),
            #[cfg(windows)]
            session_stays: Default::default(),
            cm_auth_token,
            cm_file_login_published: false,
            auto_disconnect_timer: None,
            authed_conn_id: None,
            file_remove_log_control: FileRemoveLogControl::new(id),
            last_supported_encoding: None,
            services_subed: false,
            delayed_read_dir: None,
            #[cfg(target_os = "macos")]
            retina: Retina::default(),
            cm_file_authority_counter: 0,
            cm_read_jobs: HashMap::new(),
            cm_write_jobs: HashMap::new(),
            cm_file_job_ids_seen: HashSet::new(),
            cm_file_requests: HashMap::new(),
            file_writes: ControlledFileWriteTracker::new(),
            file_flow_failure: None,
            taken_reads: Vec::new(),
            peer_text_gate: Default::default(),
            terminal_service_id: "".to_owned(),
            terminal_persistent: false,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            terminal_service_lease: None,
            display_control_reject_log: Default::default(),
            displays_announced: 0,
            session_place: None,
        };
        let mailboxes = ConnectionMailboxes {
            tx_from_cm_holder,
            rx_from_cm,
            rx,
            rx_video,
            rx_audio,
            #[cfg(any(target_os = "android", target_os = "ios"))]
            rx_to_cm,
            #[cfg(any(target_os = "android", target_os = "ios"))]
            cm_terminal_rx,
            #[cfg(any(target_os = "android", target_os = "ios"))]
            tx_from_cm,
        };
        (conn, mailboxes)
    }

    pub async fn start(
        addr: SocketAddr,
        stream: super::Stream,
        id: i32,
        server: super::ServerPtrWeak,
        control_permissions: Option<ControlPermissions>,
        credential_generation: u64,
        android_generation: Option<u64>,
        cancellation: hbb_common::tokio_util::sync::CancellationToken,
    ) {
        // Android is not supported yet, so we always set control_permissions to None.
        #[cfg(target_os = "android")]
        let control_permissions = None;
        let _raii_control_permissions_id =
            raii::ControlPermissionsID::new(id, &control_permissions);
        let (mut conn, mailboxes) = Self::new(
            stream,
            id,
            server,
            control_permissions,
            credential_generation,
            android_generation,
        );
        conn.session_place = SessionPlace::reserve(id);
        conn.serve(mailboxes, addr, cancellation).await;
    }

    async fn serve(
        self,
        mailboxes: ConnectionMailboxes,
        addr: SocketAddr,
        cancellation: hbb_common::tokio_util::sync::CancellationToken,
    ) {
        let ConnectionMailboxes {
            tx_from_cm_holder: _tx_from_cm_holder,
            mut rx_from_cm,
            mut rx,
            rx_video,
            mut rx_audio,
            #[cfg(any(target_os = "android", target_os = "ios"))]
            rx_to_cm,
            #[cfg(any(target_os = "android", target_os = "ios"))]
            cm_terminal_rx,
            #[cfg(any(target_os = "android", target_os = "ios"))]
            tx_from_cm,
        } = mailboxes;
        // The connection is dropped before the mailboxes that its services still send to.
        let mut conn = self;
        #[cfg(target_os = "android")]
        if crate::before_unlock::is_active() {
            conn.clipboard = false;
            conn.file = false;
            conn.audio = false;
        }
        let id = conn.inner.id();
        let mut rx_video = rx_video.with_connection_owner(id);
        let addr = hbb_common::try_into_v4(addr);
        if !conn.on_open(addr).await {
            conn.closed = true;
            // sleep to ensure msg got received.
            sleep(1.).await;
            return;
        }
        #[cfg(target_os = "android")]
        let mut cm_channel = {
            // A task of its own: this loop waits until there is room for a block of a file, and nobody
            // would make room meanwhile. It ends when the connection drops its sender.
            let task = tokio::spawn(run_channel(
                rx_to_cm,
                cm_terminal_rx,
                tx_from_cm,
                conn.android_server_generation,
            ));
            Some(Box::pin(async move { task.await? }))
        };
        #[cfg(not(target_os = "android"))]
        let mut cm_channel = None::<std::future::Pending<hbb_common::ResultType<()>>>;
        #[cfg(target_os = "android")]
        conn.send_permission(Permission::Keyboard, conn.keyboard)
            .await;
        #[cfg(not(target_os = "android"))]
        if !conn.keyboard {
            conn.send_permission(Permission::Keyboard, false).await;
        }
        if !conn.clipboard {
            conn.send_permission(Permission::Clipboard, false).await;
        }
        if !conn.audio {
            conn.send_permission(Permission::Audio, false).await;
        }
        if !conn.file {
            conn.send_permission(Permission::File, false).await;
        }
        if !conn.restart {
            conn.send_permission(Permission::Restart, false).await;
        }
        if !conn.recording {
            conn.send_permission(Permission::Recording, false).await;
        }
        if !conn.block_input {
            conn.send_permission(Permission::BlockInput, false).await;
        }
        if !conn.privacy_mode {
            conn.send_permission(Permission::PrivacyMode, false).await;
        }
        let keyed_at = Instant::now();
        let mut last_recv_time = keyed_at;

        let mut second_timer = crate::rustdesk_interval(time::interval(Duration::from_secs(1)));
        let mut signals = conn.stream.signals();
        let mut pictures = VideoDelivery::new(id);
        let mut reported_independent_video_displays = HashSet::new();

        #[cfg(all(
            feature = "unix-file-copy-paste",
            not(any(target_os = "windows", target_os = "android", target_os = "ios"))
        ))]
        let (mut rx_clip, _cliprdr_route) = match clipboard::register_cliprdr_controlled(id) {
            Ok(route) => route,
            Err(error) => {
                let reason =
                    format!("failed to register exact controlled file-clipboard route: {error}");
                log::error!("#{id} {reason}");
                conn.on_close(&reason, false).await;
                return;
            }
        };
        let mut file_logged_at = None;
        loop {
            if let Some((_, moving)) = conn.moving.as_ref() {
                signals = moving.clone();
            }
            if let Some(end) = conn.host_end.due() {
                conn.end(end).await;
                // The connection manager does not wait for the peer. On Android it still has to take
                // the microphone away from the recorder.
                let retire_cm = async {
                    if let Some(Err(error)) = OptionFuture::from(cm_channel.take()).await {
                        log::error!("#{id}: connection-manager cleanup failed: {error}");
                    }
                };
                tokio::join!(conn.explain_end(end), retire_cm);
                break;
            }
            if let Some(error) = conn.cm_command_failure.take() {
                conn.on_close(
                    &format!("connection-manager command publication failed: {error}"),
                    false,
                )
                .await;
                break;
            }
            if let Some((context, error)) = conn.file_flow_failure.take() {
                let reason = format!(
                    "controlled {} failed before peer operation completion (job={:?}, file={}): {}",
                    context.operation, context.job_id, context.file_num, error
                );
                conn.on_close(&reason, false).await;
                break;
            }

            #[cfg(all(
                feature = "unix-file-copy-paste",
                not(any(target_os = "windows", target_os = "android", target_os = "ios"))
            ))]
            let file_clipboard_egress = rx_clip.recv();
            #[cfg(not(all(
                feature = "unix-file-copy-paste",
                not(any(target_os = "windows", target_os = "android", target_os = "ios"))
            )))]
            let file_clipboard_egress = std::future::pending::<Option<()>>();
            let file_goes_on = conn.read_jobs.iter().any(|job| job.is_read_step_ready());
            let restart_due = conn.video_peer().and_then(VideoPeer::restart_due);
            let picture_due = pictures.look(&rx_video, conn.stream.sent_bytes());
            // It also changes without a receipt: nobody watches a slow display any more, and on the other one nothing moves.
            if let (Some(rate), Some(video)) = (pictures.new_decoder_rate(), conn.video_peer()) {
                video.update_qos(|qos, id| qos.user_decoder_rate(id, rate));
            }
            if let (Some((speed, is_most)), Some(video)) = (pictures.new_line_speed(), conn.video_peer()) {
                video.update_qos(|qos, id| {
                    qos.user_line_speed(id, speed);
                    qos.user_line_is_full(id, is_most.then_some(speed));
                });
            }
            // Whatever was switched off was handled in an earlier round.
            if let Err(err) = conn.recheck_clips().await {
                if conn.clips_out.is_flooded() {
                    conn.send_close_reason_no_retry(wire::FLOODED).await;
                }
                conn.on_close(&err.to_string(), false).await;
                break;
            }

            let outbox_is_full = conn.cm_outbox.is_full();
            let file_commands = conn.file_commands();
            tokio::select! {
                _ = conn.host_end.wait() => {}
                message = conn.clips_out.next(&signals), if !conn.clips_out.is_empty() => {
                    if let Some(message) = message {
                        if video_service::presentation_trace_enabled() {
                            log::info!("RUSTDESK_PRESENTATION_TRACE stage=server-paste connection={id} bytes={} {}", message.compute_size(), conn.clips_out.describe(&signals));
                        }
                        if let Err(err) = conn.clips_out.send(&message, &mut conn.stream).await {
                            conn.on_close(&err.to_string(), false).await;
                            break;
                        }
                    }
                }
                completion = conn.file_confirmations.next() => {
                    match completion.job {
                        Ok(Some(mut job)) => {
                            if let Some(start) = job.take_untold_start() { conn.send(fs::new_start(start)).await; }
                            conn.read_jobs.push(job);
                            conn.file_timer = crate::rustdesk_interval(time::interval(crate::common::FILE_CLOCK));
                        }
                        Ok(None) => {
                            if let Some(log) = completion.cancelled_log {
                                conn.send_to_cm(ipc::Data::FileTransferLog((
                                    "transfer".to_owned(), log,
                                ))).await;
                            }
                        }
                        Err(error) => {
                            conn.send(fs::new_error(completion.id, fs::explain(&error, fs::Task::Read),
                                completion.file_num)).await;
                        }
                    }
                }
                cm_result = async {
                    match cm_channel.as_mut() {
                        Some(channel) => channel.await,
                        None => std::future::pending().await,
                    }
                }, if cm_channel.is_some() => {
                    cm_channel.take();
                    let reason = match cm_result {
                        Ok(()) => "connection-manager channel ended before its connection",
                        Err(ref error) => {
                            log::error!("#{id}: Android connection-manager channel failed: {error}");
                            "connection-manager channel failed"
                        }
                    };
                    conn.on_close(reason, false).await;
                    break;
                }

                completion = conn.file_writes.next(), if !conn.file_writes.is_empty() => {
                    let Some(completion) = completion else {
                        conn.on_close(
                            "controlled file writer completion set ended while ownership was pending",
                            false,
                        ).await;
                        break;
                    };
                    if let Err(error) = completion.result {
                        let context = completion.context.unwrap_or_else(|| {
                            ControlledFileWriteContext::response(
                                None,
                                -1,
                                "file writer completion",
                            )
                        });
                        let reason = format!(
                            "controlled {} failed before peer operation completion (job={:?}, file={}): {}",
                            context.operation, context.job_id, context.file_num, error
                        );
                        conn.on_close(&reason, false).await;
                        break;
                    }
                    if let Some(ControlledFileWriteContext {
                        job_id: Some(id),
                        kind: ControlledFileWriteKind::ManagerRead { generation },
                        ..
                    }) = completion.context {
                        conn.taken_reads.push((id, generation));
                    }
                }
                // Like a file that this process reads: it waits while the session keeps enough for the next connection.
                _ = signals.room(), if !conn.taken_reads.is_empty() => {
                    conn.report_taken_reads().await;
                }

                // R-T9 (§20): graceful shutdown — drain this session cleanly instead of being
                // SIGKILL'd mid-write (which would truncate a file block on the peer and skip the
                // CM Close). Send a CloseReason, then break so the post-loop tail runs its full
                // cleanup (remove_connection + on_close → CM Close, capture/resolution restore).
                _ = cancellation.cancelled() => {
                    log::info!("#{} graceful shutdown — closing session", id);
                    conn.send_close_reason_no_retry("Server is shutting down").await;
                    break;
                }

                Some(item) = rx_from_cm.recv() => {
                    let data = match item {
                        crate::ui_cm_interface::CmEgressItem::Data(data) => data,
                        crate::ui_cm_interface::CmEgressItem::Failed(failure) => {
                            conn.on_close(&failure.to_string(), false).await;
                            break;
                        }
                    };
                    match data {
                        ipc::Data::Close => {
                            conn.chat_unanswered = false; // seen
                            conn.file_transferred = false; //seen
                            conn.send_close_reason_no_retry("").await;
                            conn.on_close("connection manager", true).await;
                            break;
                        }
                        ipc::Data::CmErr(e) => {
                            if e != "expected" {
                                // cm closed before connection
                                conn.on_close(&format!("connection manager error: {}", e), false).await;
                                break;
                            }
                        }
                        ipc::Data::CmLost => conn.on_cm_lost().await,
                        // The process that writes files with administrator rights has no window. The manager has one.
                        ipc::Data::FileTransferLog(log) if conn.is_only_shown() => {
                            conn.send_to_cm(ipc::Data::FileTransferLog(log)).await;
                        }
                        ipc::Data::ChatMessage{text} => {
                            let mut misc = Misc::new();
                            misc.set_chat_message(ChatMessage {
                                text,
                                ..Default::default()
                            });
                            let mut msg_out = Message::new();
                            msg_out.set_misc(misc);
                            conn.send(msg_out).await;
                            conn.chat_unanswered = false;
                        }
                        // R-S16(d)(ii) / R-S19: there is NO runtime `SwitchPermission` widener.
                        // Inherited, a CM-driven IPC message reassigned conn.keyboard / clipboard /
                        // audio / file / restart / recording / block_input / privacy_mode at runtime,
                        // BYPASSING `permission()` (and thus the pinned policy). With the policy fixed
                        // at the config funnel (PINNED_SETTINGS, UNCONDITIONAL — R-S16/R-R2b) and every
                        // capability derived from AuthConnType (R-S19), a mid-session re-widener has no
                        // place: it could re-grant a capability the pin resolved off. The WHOLE pipeline
                        // — the CM-side senders, the FFI shim, and the `Data::SwitchPermission` IPC
                        // variant itself — is excised (not merely covered by R-S11's allowlist), and the
                        // headless `--service` has no CM to send one anyway. R-A6 asserts the widener is
                        // absent. (The peer's inbound `disable_*` overlays only ever RESTRICT the cached
                        // booleans, so they are unaffected — R-S16(d)(ii).)
                        ipc::Data::CmFileResponse(response) => {
                            conn.handle_cm_file_response(response).await;
                        }
                        #[cfg(target_os = "windows")]
                        ipc::Data::ClipboardFile(clip) => {
                            if !conn.is_remote() {
                                continue;
                            }
                            conn.on_cm_clip(clip).await;
                        }
                        #[cfg(target_os = "windows")]
                        ipc::Data::NoCopiedFiles { is_empty } => conn.on_no_copied_files(is_empty).await,
                        #[cfg(target_os = "windows")]
                        ipc::Data::CopiedFilesFollow => conn.on_copied_files_follow(),
                        #[cfg(target_os = "windows")]
                        ipc::Data::ClipboardIsClosed => conn.on_clipboard_closed(),
                        // R-X9 (slices 2-4): the CM `DataPortableService::RequestStart` ->
                        // start_portable_service handler is excised — the portable SYSTEM
                        // helper is gone. Such a message now falls through to the catch-all
                        // `_ => {}` below and is ignored (no portable process is ever started).
                        ipc::Data::VoiceCallCommand(command) => {
                            conn.handle_cm_voice_call(command).await;
                        }
                        _ => {}
                    }
                },
                // Files for a manager that was busy.
                is_taken = conn.cm_outbox.pass_on(&file_commands), if !conn.cm_outbox.is_empty() => {
                    if !is_taken {
                        conn.on_close(CM_QUEUE_CLOSED, false).await;
                        break;
                    }
                    conn.stream.tcp().withhold_reports(conn.cm_outbox.has_enough());
                }
                res = next_message(&mut conn.stream, outbox_is_full) => {
                    if let Some(res) = res {
                        match res {
                            Err(err) => {
                                conn.on_close(&err.to_string(), true).await;
                                break;
                            },
                            Ok(bytes) => {
                                if conn.host_end.due().is_some() {
                                    continue;
                                }
                                last_recv_time = Instant::now();
                                conn.latency_probe.peer_was_heard();
                                pictures.has_arrived(bytes.len());
                                if !conn.authorized && hbb_common::tcp::moving::is_ask(&bytes) {
                                    if conn.give_connection_away(&bytes).await {
                                        break;
                                    }
                                    continue;
                                }
                                let msg_in = match Message::parse_from_bytes(&bytes) {
                                    Ok(msg) => msg,
                                    Err(err) => {
                                        let reason =
                                            format!("Malformed post-key Message frame: {err}");
                                        log::warn!("{reason}");
                                        conn.on_close(&reason, true).await;
                                        break;
                                    }
                                };
                                let receipt = match msg_in.union.as_ref() {
                                    Some(message::Union::VideoFrameReceipt(receipt)) => Some(receipt.clone()),
                                    Some(message::Union::TestDelay(answer)) => old_viewer::receipt(answer),
                                    _ => None,
                                };
                                if let Some(receipt) = receipt {
                                    if pictures.receipt(conn.authenticated_video_source(), &receipt) {
                                        #[cfg(windows)]
                                        conn.session_stays.picture_shown(Instant::now());
                                    }
                                    continue;
                                }
                                if let Some(message::Union::TestDelay(answer)) = msg_in.union.as_ref() {
                                    if pictures.answer(answer) {
                                        continue;
                                    }
                                    conn.beside_other_data = pictures.beside_other_data();
                                    if let Some(video) = conn.video_peer() {
                                        video.update_qos(|qos, id| qos.user_line_load(id, pictures.load(qos.spf())));
                                    }
                                }
                                let msg_in = if conn.is_authed_remote_conn() {
                                    #[cfg(target_os = "android")]
                                    if wire::tells_of_copy(&msg_in) && conn.can_sub_clipboard_service() {
                                        crate::clipboard::android_host::viewer_copied();
                                    }
                                    #[cfg(not(any(target_os = "android", target_os = "ios")))]
                                    conn.note_announced_copy(&msg_in);
                                    // Parts of a clip or a list of files. Together they are a message
                                    // like every other.
                                    let whole = conn.clips_in.receive(msg_in);
                                    if conn.clips_in.take_news_of_files() {
                                        #[cfg(target_os = "windows")]
                                        conn.send_to_cm(ipc::Data::ClipboardAnswerComes).await;
                                        #[cfg(feature = "unix-file-copy-paste")]
                                        clipboard::answer_is_coming(conn.inner.id());
                                    }
                                    match whole {
                                        Some(msg_in) => msg_in,
                                        None => continue,
                                    }
                                } else {
                                    msg_in
                                };
                                #[cfg(not(any(target_os = "android", target_os = "ios")))]
                                let ends_copy = wire::ends_copy(&msg_in, conn.asks_for_files());
                                if !conn.on_message(msg_in).await {
                                    break;
                                }
                                #[cfg(not(any(target_os = "android", target_os = "ios")))]
                                if ends_copy {
                                    conn.clip_gate.settle_when_set();
                                }
                                // R-F1/R-D6/R-S5: the login path authorizes INSIDE on_message
                                // (send_logon_response_and_keep_alive dials the target + sets
                                // port_forward_socket). This fork has no attended CM accept step
                                // (approve-mode is pinned to "password"; the Data::Authorize echo is
                                // excised), so break to the sealed relay (try_port_forward_loop) HERE
                                // the moment a tunnel is authorized. Unconditional (no latency-probe
                                // guard): the port-forward viewer never replies to TestDelay
                                // (connect_and_login), so no latency-probe frame can be injected into
                                // the forwarded stream — and a TestDelay is only ever emitted BEFORE
                                // this login iteration, so it precedes PeerInfo on the wire.
                                if conn.port_forward_socket.is_some() && conn.authorized {
                                    break;
                                }
                            }
                        }
                    } else {
                        conn.on_close("Reset by the peer", true).await;
                        break;
                    }
                },
                // The session goes on with another connection. What was on its way to the peer and is
                // worth nothing later was dropped, so the pictures begin again.
                _ = async { signals.moved().await } => {
                    last_recv_time = Instant::now();
                    conn.latency_probe.begin_anew(Instant::now());
                    conn.release_input().await;
                    if !conn.begin_pictures_anew(&mut pictures, &mut rx_video) {
                        conn.on_close("video service retired before refresh", false).await;
                        break;
                    }
                }
                // A file waits while the session keeps enough of it for the next connection.
                _ = async {
                    signals.room().await;
                    crate::common::next_file_step(file_goes_on, &mut conn.file_timer).await
                }, if !conn.file_writes.has_transfer_data() => {
                    if !conn.read_jobs.is_empty() {
                        if file_logged_at.map_or(true, |at: Instant| at.elapsed() >= FILE_LOG_INTERVAL) {
                            file_logged_at = Some(Instant::now());
                            conn.send_to_cm(ipc::Data::FileTransferLog((
                                "transfer".to_string(),
                                fs::serialize_transfer_jobs(&conn.read_jobs),
                            )))
                            .await;
                        }
                        let context = conn
                            .read_jobs
                            .iter()
                            .find(|job| job.is_read_step_ready())
                            .or_else(|| conn.read_jobs.first())
                            .map(|job| {
                                ControlledFileWriteContext::transfer_data(
                                    Some(job.id()),
                                    job.file_num(),
                                )
                            })
                            .unwrap_or_else(|| {
                                ControlledFileWriteContext::transfer_data(None, -1)
                            });
                        match enqueue_controlled_file_transfer_step(
                            &mut conn.file_writes,
                            &mut conn.read_jobs,
                            &mut conn.stream,
                            context,
                        ).await {
                            Ok(log) => {
                                if !log.is_empty() {
                                    conn.send_to_cm(ipc::Data::FileTransferLog((
                                        "transfer".to_string(),
                                        log,
                                    )))
                                    .await;
                                }
                            }
                            Err(err) =>  {
                                conn.on_close(&err.to_string(), false).await;
                                break;
                            }
                        }
                    } else {
                        conn.file_timer = crate::rustdesk_interval(time::interval_at(Instant::now() + SEC30, SEC30));
                    }
                }
                written = pictures.written() => {
                    if let Err(err) = written {
                        conn.on_close(&err.to_string(), false).await;
                        break;
                    }
                },
                changed = rx_video.has_changed() => {
                    // The next round looks at it.
                    if !changed {
                        conn.on_close("video egress mailbox retired", false).await;
                        break;
                    }
                },
                _ = video_delivery::until(picture_due) => {
                    let Some(item) = pictures.take(&mut rx_video) else {
                        continue;
                    };
                    if conn.host_end.due().is_some() {
                        continue;
                    }
                    match item {
                        VideoEgressItem::SwitchDisplay((_queued_at, value)) => {
                            if let Err(err) = conn.stream.send(&value as &Message).await {
                                conn.on_close(&err.to_string(), false).await;
                                break;
                            }
                        }
                        VideoEgressItem::Frame(frame) => {
                            match pictures.send(&frame, &mut conn.stream, conn.network_delay).await {
                                Ok(()) => {
                                    // It takes the cover off the display, so whatever is wrong later has to be told once more.
                                    conn.told_missing.remove(&frame.identity.display);
                                    if frame.is_independent()
                                        && reported_independent_video_displays
                                            .insert(frame.identity.display)
                                    {
                                        let wall_ms = std::time::SystemTime::now()
                                            .duration_since(std::time::UNIX_EPOCH)
                                            .unwrap_or_default()
                                            .as_millis();
                                        let queue_us = frame.queued_at.elapsed().as_micros();
                                        log::info!(
                                            "RUSTDESK_PRESENTATION_STAGE stage=server-independent-enqueued connection={id} display={} wire_generation={} wall_ms={wall_ms} queue_us={queue_us}",
                                            frame.identity.display,
                                            frame.identity.generation,
                                        );
                                    }
                                    if let Err(err) = conn.ask_old_viewer(frame.identity).await {
                                        conn.on_close(&err.to_string(), false).await;
                                        break;
                                    }
                                }
                                Err(err) => {
                                    conn.on_close(&err.to_string(), false).await;
                                    break;
                                }
                            }
                        }
                        VideoEgressItem::RefreshRequired { display } => {
                            conn.picture_was_overtaken = true;
                            if !conn.go_on_with_a_key_frame(display) {
                                conn.on_close("video service retired before refresh", false).await;
                                break;
                            }
                        }
                    }
                },
                Some((instant, value)) = rx_audio.recv() => {
                    if instant.elapsed() > Duration::from_secs(1)
                        && matches!(&value.union, Some(message::Union::AudioFrame(_)))
                    {
                        continue;
                    }
                    if let Err(err) = conn.stream.send(&value as &Message).await {
                        conn.on_close(&err.to_string(), false).await;
                        break;
                    }
                },
                item = rx.recv() => {
                    let Some(item) = item else {
                        conn.on_close("controlled control egress retired", false).await;
                        break;
                    };
                    if conn.host_end.due().is_some() {
                        continue;
                    }
                    let value = match item {
                        ControlEgressItem::Message(message) => message,
                        ControlEgressItem::Failed(failure) => {
                            conn.on_close(&failure.to_string(), false).await;
                            break;
                        }
                    };
                    #[allow(unused_mut)]
                    let mut msg = value;

                    match &msg.union {
                        Some(message::Union::Misc(m)) => {
                            match &m.union {
                                Some(misc::Union::StopService(_)) => {
                                    conn.send_close_reason_no_retry("").await;
                                    conn.on_close("stop service", false).await;
                                    break;
                                }
                                _ => {},
                            }
                        }
                        Some(message::Union::PeerInfo(pi)) => {
                            conn.note_announced_displays(pi.displays.len());
                            if !conn.refresh_video_display(None) {
                                conn.on_close("video service retired before refresh", false).await;
                                break;
                            }
                            #[cfg(target_os = "macos")]
                            conn.retina.set_displays(&pi.displays);
                        }
                        Some(message::Union::CursorPosition(pos)) => {
                            #[cfg(not(any(target_os = "android", target_os = "ios")))]
                            {
                                if conn.follow_remote_cursor {
                                    conn.handle_cursor_switch_display(pos.clone()).await;
                                }
                            }
                            #[cfg(target_os = "macos")]
                            if let Some(new_msg) = conn.retina.on_cursor_pos(&pos, conn.display_idx) {
                                msg = Arc::new(new_msg);
                            }
                        }
                        Some(message::Union::MultiClipboards(clips)) => {
                            #[cfg(target_os = "windows")]
                            conn.viewer_files.are_replaced();
                            #[cfg(not(target_os = "ios"))]
                            let text = crate::clipboard::get_msg_if_not_support_multi_clip(
                                &conn.lr.version,
                                &conn.lr.my_platform,
                                clips,
                            );
                            #[cfg(target_os = "ios")]
                            let text = None::<Message>;
                            let clip = text.unwrap_or_else(|| Message::clone(&msg));
                            if let Err(err) = conn.send_clip(clip).await {
                                conn.on_close(&err.to_string(), false).await;
                                break;
                            }
                            continue;
                        }
                        _ => {}
                    }

                    let msg: &Message = &msg;
                    if let Err(err) = conn.stream.send(msg).await {
                        conn.on_close(&err.to_string(), false).await;
                        break;
                    }
                },
                _ = second_timer.tick() => {
                    // The peer can be gone without a notice. Its files are saved, and its next session finds
                    // the unfinished one free. The tick leaves the queue to them, because the next one comes soon.
                    let commands = conn.file_commands();
                    let is_queue_empty = conn.cm_outbox.is_empty() && commands.capacity() == commands.max_capacity();
                    if !conn.cm_write_jobs.is_empty() && is_queue_empty {
                        if let Err(error) = conn.send_fs(ipc::FS::WriteTick).await {
                            log::warn!("#{id}: the files in progress are not looked after: {error}");
                        }
                    }
                    #[cfg(target_os = "windows")]
                    conn.look_again().await;
                    #[cfg(windows)]
                    conn.portable_check();
                    #[cfg(windows)]
                    if conn.session_stays.take_due(Instant::now()) {
                        conn.explain_session_stays().await;
                    }
                    #[cfg(target_os = "linux")]
                    if conn.is_authed_view_camera_conn()
                        && conn.camera_catalog.as_ref().map_or(false, |catalog| catalog.is_retired())
                    {
                        conn.send_close_reason_no_retry(crate::client::CAMERA_FAILED).await;
                        conn.on_close("camera capture failed", false).await;
                        break;
                    }
                    #[cfg(not(any(target_os = "android", target_os = "ios")))]
                    if let Some(lease) = conn.terminal_service_lease.as_ref() {
                        if let Err(err) = lease.ensure_attached_authority() {
                            log::warn!(
                                "Closing terminal connection after asynchronous authority revocation: ip={} conn_id={} err='{}'",
                                conn.ip,
                                conn.inner.id(),
                                err
                            );
                            conn.send_close_reason_no_retry(
                                crate::client::TERMINAL_REVOKED,
                            )
                            .await;
                            conn.on_close("terminal authority revoked", false).await;
                            break;
                        }
                    }
                    raii::AuthedConnID::check_wake_lock_on_setting_changed();
                    conn.explain_missing_picture().await;
                    if !conn.tell_missing_displays().await {
                        conn.on_close("video service retired before refresh", false).await;
                        break;
                    }
                    if let Some((instant, minute)) = conn.auto_disconnect_timer.as_ref() {
                        if instant.elapsed().as_secs() > u64::from(*minute) * 60 {
                            conn.send_close_reason_no_retry(crate::client::CLOSED_FOR_INACTIVITY).await;
                            conn.on_close("auto disconnect", true).await;
                            break;
                        }
                    }
                    for data in conn.file_remove_log_control.on_timer().drain(..) {
                        conn.send_to_cm(data).await;
                    }
                }
                _ = async {
                    match restart_due {
                        Some(due) => time::sleep_until(due).await,
                        None => std::future::pending().await,
                    }
                } => {
                    if !conn.grant_due_restarts() {
                        conn.on_close("video service retired before refresh", false).await;
                        break;
                    }
                }
                _ = time::sleep_until(conn.latency_probe.deadline()) => {
                    if outbox_is_full {
                        // It is this side that does not listen.
                        last_recv_time = Instant::now();
                        conn.latency_probe.peer_was_heard();
                    }
                    let reason = expiry_reason(
                        conn.login_limit(), keyed_at.elapsed(), last_recv_time.elapsed(),
                        conn.moving.as_ref().map_or(SEC30, |(kind, _)| kind.keep),
                    );
                    if let Some(reason) = reason {
                        conn.on_close(reason, true).await;
                        break;
                    }
                    let was_silent = conn.latency_probe.peer_is_silent();
                    let sequence = match conn.latency_probe.on_timer(Instant::now()) {
                        Ok(sequence) => sequence,
                        Err(error) => {
                            conn.on_close(error, false).await;
                            break;
                        }
                    };
                    if let Some(sequence) = sequence {
                        let mut msg_out = Message::new();
                        msg_out.set_test_delay(TestDelay{
                            time: sequence,
                            last_delay: conn.network_delay,
                            target_bitrate: video_service::VIDEO_QOS.lock().unwrap().bitrate(),
                            ..Default::default()
                        });
                        if let Err(error) = conn.send_checked(msg_out).await {
                            conn.on_close(&format!("Latency probe send failed: {error}"), false).await;
                            break;
                        }
                    }
                    #[cfg(not(any(target_os = "android", target_os = "ios")))]
                    if conn.latency_probe.peer_stalls() && conn.input_worker.is_some() {
                        // One to two seconds without a repetition: the network is away, or the key is up.
                        let release = MessageInput::ReleaseRepeating;
                        if let Err(error) = try_enqueue_input(&conn.tx_input, release) {
                            log::warn!("#{id}: a key may repeat until the viewer is silent: {error}");
                        }
                    }
                    if conn.latency_probe.peer_is_silent() && !was_silent {
                        conn.publish_silence(true);
                        conn.release_input().await;
                    }
                    if let Some(video) = conn.video_peer() {
                        if let Some(age) = conn.latency_probe.pending_age(Instant::now()) {
                            video.update_qos(|qos, id| qos.user_delay_response_elapsed(id, age.as_millis()));
                        }
                    }
                }
                clip_file = file_clipboard_egress => {
                    #[cfg(all(
                        feature = "unix-file-copy-paste",
                        not(any(target_os = "windows", target_os = "android", target_os = "ios"))
                    ))]
                    match clip_file {
                        Some(clipboard::ClipboardFileEgressItem::Message(clip)) => {
                            if crate::is_support_file_copy_paste(&conn.lr.version) {
                                conn.handle_file_clip(clip).await;
                            }
                        }
                        Some(clipboard::ClipboardFileEgressItem::Failed(failure)) => {
                            conn.on_close(
                                &format!("controlled file-clipboard route failed: {failure}"),
                                false,
                            )
                            .await;
                            break;
                        }
                        None => {
                            conn.on_close(
                                "controlled file-clipboard route closed before its network round",
                                false,
                            )
                            .await;
                            break;
                        }
                    }
                    #[cfg(not(all(
                        feature = "unix-file-copy-paste",
                        not(any(target_os = "windows", target_os = "android", target_os = "ios"))
                    )))]
                    {
                        let _ = clip_file;
                        unreachable!("inactive file-clipboard future resolved");
                    }
                }
            }
        }

        let retired_file_writes = conn.file_writes.retire();
        if !retired_file_writes.is_empty() {
            log::debug!(
                "#{} retiring {} controlled file writer completions with the connection round",
                id,
                retired_file_writes.len()
            );
        }

        // R-F1/R-D6/R-S5/R-A9: run the SEALED port-forward/RDP relay. A no-op unless this is a tunnel
        // session (port_forward_socket is Some); then it relays the local target socket <-> the KEYED
        // self.stream until either side closes — every wire-bound byte sealed by send_bytes, every
        // inbound byte decrypted by next(), never a set_raw plaintext downgrade (R-A3/R-A9).
        if let Err(err) = conn
            .try_port_forward_loop(&mut rx_from_cm, &cancellation)
            .await
        {
            // Otherwise the viewer takes this for an outage, and tells its user so.
            if let Err(error) = conn.stream.flush_writer().await {
                log::debug!("#{id}: the viewer does not learn that a tunnel is closed: {error}");
            }
            conn.on_close(&err.to_string(), false).await;
        }

        #[cfg(feature = "unix-file-copy-paste")]
        {
            conn.try_empty_file_clipboard();
        }

        // R-T4 (§20): privacy-off (screen-unblank), the video-fetch notify, `remove_connection`,
        // cursor-record-stop, and the synchronous CM `Data::Close` notification have MOVED into
        // `Connection`'s `Drop` so they run on cancellation too, not only on this normal-exit tail
        // (a dropped session previously left the console blanked + the Server map/CM diverged).
        // The async `on_close` (CloseReason + lock_screen) remains here on the normal path. (R-X7:
        // the
        // temporary-password rotation that ran here on authorized-exit is removed with the OTP.)
        conn.on_close("End", true).await;
        #[cfg(target_os = "android")]
        if let Some(channel) = cm_channel {
            if let Err(error) = channel.await {
                log::error!("#{id}: Android connection-manager cleanup failed: {error}");
            }
        }
        log::info!("#{} connection loop exited", id);
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    async fn start_input_worker(&mut self) -> bool {
        if self.input_worker.is_some() {
            return true;
        }
        let Some(receiver) = self.rx_input.take() else {
            log::error!("remote input receiver is unavailable before worker startup");
            return false;
        };
        let Some(tx) = self.inner.tx.clone() else {
            log::error!("remote input response sender is unavailable before worker startup");
            return false;
        };
        let execution = Arc::clone(&self.tx_input.execution);
        let queued_bytes = Arc::clone(&self.tx_input.queued_bytes);
        let id = self.inner.id();
        let (join_tx, completion, admission) = match spawn_input_worker_supervisor(
            format!("remote-input-supervisor-{id}"),
            queued_bytes,
        ) {
            Ok(supervisor) => supervisor,
            Err(err) => {
                log::error!("Failed to start remote input worker supervisor: {err}");
                return false;
            }
        };
        let worker_execution = Arc::clone(&execution);
        let clip_gate = self.clip_gate.clone();
        #[cfg(target_os = "windows")]
        let input_runtime = tokio::runtime::Handle::current();
        let join = match std::thread::Builder::new()
            .name(format!("remote-input-{id}"))
            .spawn(move || {
                Self::handle_input(
                    id,
                    receiver,
                    tx,
                    worker_execution,
                    clip_gate,
                    #[cfg(target_os = "windows")]
                    input_runtime,
                )
            }) {
            Ok(join) => join,
            Err(err) => {
                log::error!("Failed to start remote input worker: {err}");
                drop(join_tx);
                let completion = Arc::clone(&completion);
                let _ = tokio::task::spawn_blocking(move || completion.wait()).await;
                return false;
            }
        };
        if let Err(err) = join_tx.try_send(join) {
            log::error!("Failed to transfer remote input worker to its supervisor");
            execution.cancel();
            let join = match err {
                std_mpsc::TrySendError::Full(join) | std_mpsc::TrySendError::Disconnected(join) => {
                    join
                }
            };
            drop(join_tx);
            if let Err(err) = tokio::task::spawn_blocking(move || {
                if join.join().is_err() {
                    log::error!("Undelivered remote input worker panicked before exact join");
                }
                drop(admission);
            }).await {
                log::error!("Failed to join undelivered remote input worker: {err}");
            }
            let completion = Arc::clone(&completion);
            let _ = tokio::task::spawn_blocking(move || completion.wait()).await;
            return false;
        }
        self.input_worker = Some(InputWorker {
            execution,
            completion,
        });
        drop(admission);
        drop(join_tx);
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        let readiness = match try_enqueue_input(&self.tx_input, MessageInput::Ready(ready_tx)) {
            Ok(()) => matches!(
                tokio::time::timeout(std::time::Duration::from_secs(5), ready_rx).await,
                Ok(Ok(()))
            ),
            Err(err) => {
                log::error!("Could not request remote input readiness: {err}");
                false
            }
        };
        if !readiness {
            log::error!("Remote native input did not become ready");
            self.stop_input_worker().await;
            return false;
        }
        true
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn handle_input(
        conn_id: i32,
        receiver: std_mpsc::Receiver<QueuedInput>,
        tx: Sender,
        execution: Arc<InputExecutionGate>,
        clip_gate: Gate,
        #[cfg(target_os = "windows")] runtime: tokio::runtime::Handle,
    ) {
        let native = match InputDispatchLease::new() {
            Ok(native) => native,
            Err(err) => {
                log::error!("Could not initialize owned native input: {err}");
                return;
            }
        };
        let mut cleanup = InputWorkerCleanup {
            conn_id,
            keys: InputKeyOwnership::new(Arc::clone(&INPUT_KEY_OWNERS)),
            _native: native,
        };
        let mut special_keys = SpecialKeyState::default();
        let mut pastes = PasteHold::new(clip_gate);
        loop {
            if execution.is_cancelled() {
                break;
            }
            if let Some(acknowledge) = execution.take_reset() {
                // Admission closed before this drain. No prior publisher can
                // escape it, and the currently admitted native call has returned.
                while receiver.try_recv().is_ok() {}
                pastes.clear();
                let retired = release_block_owner_with_retry(
                    &INPUT_BLOCK_OWNERS, conn_id, apply_block_input,
                ).and_then(|()| cleanup.keys.release_remaining());
                if let Err(error) = retired {
                    log::error!("remote input restriction could not retire owned input: {error}");
                    execution.cancel();
                    break;
                }
                special_keys = SpecialKeyState::default();
                if !execution.finish_reset(acknowledge) {
                    break;
                }
                continue;
            }
            let now = std::time::Instant::now();
            let waited = pastes.next(now);
            if let Some(kind) = pastes.news(now) {
                // The user sees why nothing happens.
                if let Err(err) = tx.send(Arc::new(wire::news(kind))) {
                    log::debug!("no viewer to tell about a paste that waits: {err}");
                }
            }
            let received = match waited {
                Some(input) => Ok((Some(input), None)),
                None => {
                    let pause = if pastes.is_waiting() { 10 } else { 50 };
                    receiver
                        .recv_timeout(std::time::Duration::from_millis(pause))
                        .map(|mut queued| (queued.input.take(), Some(queued)))
                }
            };
            match received {
                // The queue is charged for an input until it is carried out or held.
                Ok((input, _queued)) => {
                    let Some(mut v) = input else {
                        log::error!("remote input queue yielded an empty item");
                        break;
                    };
                    if _queued.is_some() {
                        match pastes.admit(v, &cleanup.keys.held_modifiers(), now) {
                            Some(input) => v = input,
                            None => continue,
                        }
                    }
                    let mut input_result = Ok(());
                    let dispatched = execution.dispatch(|| {
                        let _admission = match InputWorkAdmission::new() {
                            Ok(admission) => admission,
                            Err(err) => {
                                input_result = Err(err);
                                return;
                            }
                        };
                        input_result = match v {
                            MessageInput::Ready(ready) => ready.send(()).map_err(|_| {
                                hbb_common::anyhow::anyhow!("remote input startup receiver ended")
                            }),
                            #[cfg(target_os = "windows")]
                            MessageInput::WakeScreen => activate_owned_screen(),
                            MessageInput::Mouse(mouse_input) => cleanup.keys.dispatch_mouse(
                                &mouse_input.msg,
                                mouse_input.simulate,
                                |event, preserve_modifiers, inject_native| {
                                    handle_owned_mouse(
                                        event,
                                        mouse_input.conn_id,
                                        mouse_input.username,
                                        mouse_input.argb,
                                        mouse_input.simulate && inject_native,
                                        mouse_input.show_cursor,
                                        preserve_modifiers,
                                    )
                                },
                            ),
                            MessageInput::Key((mut msg, press)) => {
                                msg.press = false;
                                if press {
                                    cleanup.keys.dispatch_press(&msg, handle_owned_key)
                                } else {
                                    cleanup.keys.dispatch(&msg, handle_owned_key).map(|_| ())
                                }
                            }
                            MessageInput::SpecialKey(event) => {
                                if let Some(Some(action)) = special_keys.observe(&event, Instant::now()) {
                                    match action {
                                        SpecialKeyAction::CtrlAltDel => {
                                            #[cfg(target_os = "windows")]
                                            dispatch_windows_service_owned_sas(
                                                &runtime, &execution,
                                            );
                                            Ok(())
                                        }
                                        SpecialKeyAction::LockScreen => {
                                            handle_owned_lock_screen(|event| {
                                                cleanup
                                                    .keys
                                                    .dispatch(event, handle_owned_key)
                                                    .map(|_| ())
                                            })
                                        }
                                    }
                                } else {
                                    Ok(())
                                }
                            }
                            MessageInput::ReleaseRepeating => cleanup.keys.release_those(
                                |key| owned_physical_modifier(key).is_none(),
                                release_owned_physical_key,
                            ),
                            MessageInput::Pointer((msg, id)) => cleanup
                                .keys
                                .dispatch_pointer(&msg, |event| handle_owned_pointer(event, id)),
                            MessageInput::BlockOn
                                if cfg!(target_os = "windows")
                                    && INPUT_BLOCK_OWNERS
                                        .was_released_within(NO_NEW_INPUT_BLOCK_FOR) =>
                            {
                                Self::send_block_input_error(
                                    &tx,
                                    back_notification::BlockInputState::BlkOnFailed,
                                    "Local input was released a moment ago. Try again later."
                                        .to_owned(),
                                );
                                Ok(())
                            }
                            MessageInput::BlockOn => {
                                let (ok, msg) = INPUT_BLOCK_OWNERS.set(conn_id, true);
                                if !ok {
                                    Self::send_block_input_error(
                                        &tx,
                                        back_notification::BlockInputState::BlkOnFailed,
                                        msg,
                                    );
                                    Err(hbb_common::anyhow::anyhow!(
                                        "Windows owned-input executor could not block local input"
                                    ))
                                } else {
                                    Ok(())
                                }
                            }
                            MessageInput::BlockOff => {
                                let (ok, msg) = INPUT_BLOCK_OWNERS.set(conn_id, false);
                                if !ok {
                                    Self::send_block_input_error(
                                        &tx,
                                        back_notification::BlockInputState::BlkOffFailed,
                                        msg,
                                    );
                                    Err(hbb_common::anyhow::anyhow!(
                                    "Windows owned-input executor could not unblock local input"
                                ))
                                } else {
                                    Ok(())
                                }
                            }
                        };
                    });
                    if !dispatched {
                        if execution.is_resetting() && !execution.is_cancelled() {
                            continue;
                        }
                        break;
                    }
                    if let Err(err) = input_result {
                        log::error!(
                            "remote input dispatch failed; stopping worker for cleanup: {err}"
                        );
                        break;
                    }
                }
                Err(err) => {
                    if std_mpsc::RecvTimeoutError::Disconnected == err {
                        break;
                    }
                }
            }
        }
        drop(receiver);
        drop(cleanup);
        execution.cancel();
        // Wake a reset waiter only after exact native retirement on this path.
        drop(execution.take_reset());
        log::debug!("Input thread exited");
    }

    async fn send_permission(&mut self, permission: Permission, enabled: bool) {
        let mut misc = Misc::new();
        misc.set_permission_info(PermissionInfo {
            permission: permission.into(),
            enabled,
            ..Default::default()
        });
        let mut msg_out = Message::new();
        msg_out.set_misc(misc);
        self.send(msg_out).await;
    }

    async fn check_privacy_mode_on(&mut self) -> bool {
        // Turning privacy mode on or off can hold its lock for seconds.
        let holder = tokio::task::spawn_blocking(privacy_mode::get_privacy_mode_conn_id).await;
        match holder {
            Ok(None) => return true,
            Ok(Some(holder)) if session_place::may_make_way(holder, &self.session_key()) => {
                self.ask_to_retry(session_place::EARLIER_SESSION).await
            }
            _ => self.send_login_error(host_end::PRIVACY_MODE_IS_ON).await,
        }
        false
    }

    async fn on_open(&mut self, addr: SocketAddr) -> bool {
        log::debug!("#{} Connection opened from {}.", self.inner.id, addr);
        if self.session_place.is_none() {
            self.ask_to_retry(session_place::NO_PLACE).await;
            return false;
        }
        self.ip = addr.ip().to_string();
        // R-T15c: the server no longer sends a `Hash` challenge here -- under CPace the viewer sends its
        // login proactively (Client::start) the moment the stream is keyed.
        true
    }

    /// Asks a viewer that knows no receipts whether it has got this picture, right behind it.
    async fn ask_old_viewer(&mut self, picture: VideoFrameIdentity) -> ResultType<()> {
        if self.lr.video_frame_receipt_version != 0 {
            return Ok(());
        }
        let Some(number) = old_viewer::question(picture) else {
            bail!("no question for {picture:?}");
        };
        let mut message = Message::new();
        // The viewer shows the two other values, so they are those of the last latency probe.
        message.set_test_delay(TestDelay {
            time: number,
            last_delay: self.network_delay,
            target_bitrate: video_service::VIDEO_QOS.lock().unwrap().bitrate(),
            ..Default::default()
        });
        self.stream.send(&message).await
    }

    /// How long the peer may take to log in, or `None` if it has.
    fn login_limit(&self) -> Option<Duration> {
        (!self.authorized).then_some(SEC30)
    }

    /// Refuses the login if every place for it is taken and none passes to this viewer.
    async fn settle_session_place(&mut self) -> bool {
        let conn_type = AuthConnType::requested_by(&self.lr);
        let viewer = self.session_key();
        let admitted = match self.session_place.as_ref() {
            Some(place) => place.admits(conn_type, &viewer).await,
            None => false,
        };
        if !admitted {
            self.ask_to_retry(session_place::NO_PLACE).await;
        }
        admitted
    }

    /// Refuses a login that can succeed a little later. The viewer tries again by itself after `reason`.
    async fn ask_to_retry(&mut self, reason: &str) {
        // The viewer closes at the first message and tries again. A tunnel's viewer reads nothing but
        // the answer to its login, which is the second one.
        self.send_close_reason_no_retry(reason).await;
        self.send_login_error(reason).await;
        self.let_peer_leave().await;
    }

    /// Lets go of what the peer holds down. Otherwise a key repeats for as long as the network is away.
    async fn release_input(&mut self) {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        if let Some(worker) = self.input_worker.as_ref() {
            if let Err(error) = worker.release_input().await {
                log::error!("#{}: the keys of a silent viewer stay down: {error}", self.inner.id());
            }
        }
    }

    /// Tells everything that may count on this session whether its peer still answers.
    fn publish_silence(&self, silent: bool) {
        if let Some(session) = self.authed_conn_id.as_ref() {
            session.set_silent(silent);
        }
        if let Some(video) = self.video_peer() {
            video.update_qos(|qos, id| qos.user_silent(id, silent));
        }
    }

    // Authorizes the connection and returns the action that may run only after the CM login has
    // been queued. `None` closes the connection.
    async fn send_logon_response_and_keep_alive(&mut self) -> Option<CmLoginFollowup> {
        if Config::with_current_permanent_password_generation(self.credential_generation, || ())
            .is_none()
        {
            self.send_login_error(host_end::PASSWORD_CHANGED_DURING_LOGIN)
                .await;
            return None;
        }
        // R-X7 / §18: the responder 2FA gate is removed. 2FA was pinned-off-dead
        // (`2fa` ∈ PINNED_SETTINGS = "" ⇒ `require_2fa` always None ⇒ this branch never
        // executed), so the whole responder 2FA machinery — the `require_2fa` field, the
        // `Auth2fa` message handler, the trusted-device bypass, and the raii session-2FA
        // state — is excised here. (The earlier Telegram-push leak that lived in this gate
        // was already removed in R-SV7; the viewer-side `send2fa` sender, the `Auth2FA` proto
        // field, src/auth_2fa.rs, the totp-rs dep, and the Sciter 2FA UI are now excised too —
        // R-X7 complete: no 2FA path survives on either side or on the wire.)
        if let Some(keep_alive) = self.prepare_terminal_authority_for_authorization().await {
            return keep_alive.then_some(CmLoginFollowup::NoAction);
        }
        // R-F1/R-D6/R-S5: dial the peer-named LOCAL target of a port-forward/RDP tunnel NOW (the
        // funnel gate in the PortForward login arm already passed — enable-tunnel is pinned Y). A
        // dial failure fails the login CLOSED; on success self.port_forward_socket is Some and the
        // sealed relay (try_port_forward_loop) runs after the main loop. No-op for non-tunnel logins.
        if !self.connect_port_forward_if_needed().await {
            return None;
        }
        if Config::with_current_permanent_password_generation(self.credential_generation, || ())
            .is_none()
        {
            self.send_login_error(host_end::PASSWORD_CHANGED_DURING_LOGIN)
                .await;
            return None;
        }
        let auth_conn_type = if self.file_transfer.is_some() {
            AuthConnType::FileTransfer
        } else if self.port_forward_socket.is_some() {
            AuthConnType::PortForward
        } else if self.view_camera {
            AuthConnType::ViewCamera
        } else if self.terminal {
            AuthConnType::Terminal
        } else {
            AuthConnType::Remote
        };
        // R-S19 (CWE-863): confine every peer-triggerable capability to the authorized AuthConnType
        // NOW — at authorization time, before any peer LoginRequest option is applied
        // (self.update_options below) — so no login-time option can transiently re-grant a capability
        // the session type was not authorized for (the ordering window behind CVE-2026-58056). Under
        // the pinned access-mode=full (R-S16) every capability boolean is seeded true, so this
        // derivation is the ONLY real session-type confinement.
        self.confine_capabilities_to_conn_type(auth_conn_type);
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let cm_file = self.file && auth_conn_type == AuthConnType::FileTransfer;
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let cm_clipboard =
            auth_conn_type == AuthConnType::Remote && self.can_sub_clipboard_service();
        let authed_conn_id = match self::raii::AuthedConnID::new(
            self.inner.id(),
            auth_conn_type,
            self.session_key(),
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            self.cm_auth_token.clone(),
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            cm_file,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            cm_clipboard,
        )
        .await
        {
            Ok(owner) => owner,
            Err(error) => {
                self.authorized = false;
                log::error!("Authenticated session admission failed: {error}");
                self.send_login_error("Authenticated session resources are unavailable")
                    .await;
                return None;
            }
        };
        self.enter_registry(authed_conn_id);
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        if auth_conn_type == AuthConnType::Remote && !self.start_input_worker().await {
            self.authorized = false;
            let reason = "Remote input service is unavailable";
            #[cfg(target_os = "linux")]
            let reason = crate::platform::linux::crashes::why_no_desktop().unwrap_or(reason.to_owned());
            self.send_login_error(reason).await;
            return None;
        }
        let publication =
            Config::with_current_permanent_password_generation(self.credential_generation, || {
                self.authorized = true;
                let result = self
                    .authed_conn_id
                    .as_mut()
                    .ok_or_else(|| {
                        hbb_common::anyhow::anyhow!(
                            "authenticated connection owner disappeared"
                        )
                    })
                    .and_then(self::raii::AuthedConnID::commit_publication);
                if result.is_err() {
                    self.authorized = false;
                }
                result
            });
        match publication {
            None => {
                self.authorized = false;
                #[cfg(not(any(target_os = "android", target_os = "ios")))]
                self.stop_input_worker().await;
                self.send_login_error(host_end::PASSWORD_CHANGED_DURING_LOGIN)
                    .await;
                return None;
            }
            Some(Err(error)) => {
                self.authorized = false;
                #[cfg(not(any(target_os = "android", target_os = "ios")))]
                self.stop_input_worker().await;
                log::error!("Authenticated session publication failed: {error}");
                self.send_login_error("Authenticated session resources are unavailable")
                    .await;
                return None;
            }
            Some(Ok(())) => {
                self.connected_at = match hbb_common::connection_time::BootTime::now() {
                    Ok(start) => Some(start),
                    Err(error) => {
                        log::error!("Connection duration is unavailable: {error}");
                        None
                    }
                };
            }
        }
        if let Some(owner) = self.authed_conn_id.as_ref() {
            owner.publish_resources();
        }
        // Privacy mode may have been turned on since the login began.
        if auth_conn_type.sees_screen() && !self.check_privacy_mode_on().await {
            self.authorized = false;
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            self.stop_input_worker().await;
            return None;
        }
        let decoding = self
            .lr
            .option
            .as_ref()
            .and_then(|option| option.supported_decoding.as_ref())
            .cloned();
        if let Some(owner) = self.authed_conn_id.as_mut() {
            owner.open_video_peer(decoding);
        }
        #[cfg(target_os = "windows")]
        self.inner.set_cm_clipboard_authority(
            auth_conn_type.to_cm_auth_conn_type(),
            self.cm_auth_token.clone(),
        );
        #[allow(unused_mut)]
        let mut username = crate::platform::get_active_username();
        // On a headless unix box there is no logind/console session for `get_active_username` to
        // resolve, so it returns empty. File transfer runs in the CM process as the `--server` owner
        // (the same process owner used by the terminal — R-F1), so report that real user rather than an
        // empty console user. Windows/Android keep their WTS/console-session semantics untouched.
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if username.is_empty() {
            username = hbb_common::whoami::username();
        }
        let mut res = LoginResponse::new();
        let mut pi = PeerInfo {
            username: username.clone(),
            version: VERSION.to_owned(),
            video_frame_receipt_version: if matches!(
                auth_conn_type,
                AuthConnType::Remote | AuthConnType::ViewCamera
            ) {
                VIDEO_FRAME_RECEIPT_VERSION
            } else {
                0
            },
            clipboard_parts_version: wire::CLIPBOARD_PARTS_VERSION,
            ..Default::default()
        };
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        if auth_conn_type == AuthConnType::Remote && self.can_sub_clipboard_service() {
            pi.clipboard_age = super::clipboard_service::age_of_clip().into();
            self.login_time = age::just_now();
        }

        #[cfg(not(target_os = "android"))]
        {
            pi.hostname = crate::whoami_hostname();
            pi.platform = hbb_common::whoami::platform().to_string();
        }
        #[cfg(target_os = "android")]
        {
            pi.hostname = DEVICE_NAME.lock().unwrap().clone();
            pi.platform = "Android".into();
        }
        #[cfg(all(target_os = "macos", not(feature = "unix-file-copy-paste")))]
        let mut platform_additions = serde_json::Map::new();
        #[cfg(any(
            target_os = "windows",
            target_os = "linux",
            all(target_os = "macos", feature = "unix-file-copy-paste")
        ))]
        let mut platform_additions = serde_json::Map::new();
        #[cfg(target_os = "linux")]
        {
            if crate::platform::current_is_wayland() {
                platform_additions.insert("is_wayland".into(), json!(true));
            }
            #[cfg(target_os = "linux")]
            if crate::platform::is_headless_allowed() {
                if linux_desktop_manager::is_headless() {
                    platform_additions.insert("headless".into(), json!(true));
                }
            }
        }
        #[cfg(target_os = "windows")]
        {
            // Only a Remote session can use the offer. A tunnel, a file transfer or a terminal neither
            // waits for a trial nor starts one.
            if auth_conn_type == AuthConnType::Remote {
                privacy_mode::settle_offer().await;
            }
            platform_additions.insert(
                "is_installed".into(),
                json!(crate::platform::is_installed()),
            );
            if crate::platform::is_installed() {
                platform_additions.extend(virtual_display_manager::get_platform_additions());
            }
            platform_additions.insert(
                "supported_privacy_mode_impl".into(),
                json!(privacy_mode::get_supported_privacy_mode_impl()),
            );
        }
        #[cfg(target_os = "macos")]
        {
            platform_additions.insert(
                "supported_privacy_mode_impl".into(),
                json!(privacy_mode::get_supported_privacy_mode_impl()),
            );
        }

        #[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
        {
            let is_both_windows = cfg!(target_os = "windows")
                && self.lr.my_platform == hbb_common::whoami::Platform::Windows.to_string();
            #[cfg(feature = "unix-file-copy-paste")]
            let is_unix_and_peer_supported = crate::is_support_file_copy_paste(&self.lr.version);
            #[cfg(not(feature = "unix-file-copy-paste"))]
            let is_unix_and_peer_supported = false;
            let is_both_macos = cfg!(target_os = "macos")
                && self.lr.my_platform == hbb_common::whoami::Platform::MacOS.to_string();
            let is_peer_support_paste_if_macos =
                crate::is_support_file_paste_if_macos(&self.lr.version);
            let has_file_clipboard = is_both_windows
                || (is_unix_and_peer_supported
                    && (!is_both_macos || is_peer_support_paste_if_macos));
            platform_additions.insert("has_file_clipboard".into(), json!(has_file_clipboard));
        }

        #[cfg(any(target_os = "windows", target_os = "linux"))]
        {
            platform_additions.insert("support_view_camera".into(), json!(true));
        }

        #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
        if !platform_additions.is_empty() {
            pi.platform_additions = serde_json::to_string(&platform_additions).unwrap_or("".into());
        }

        #[allow(unused_mut)]
        let mut sas_enabled = false;
        #[cfg(windows)]
        if crate::platform::is_root() {
            sas_enabled = true;
        }
        // The pre-logon SYSTEM session has no interactive user or reachable profile, so a Windows
        // file-transfer login there reports no console user — the viewer's matching Windows-only gate
        // then refuses it. On unix, file transfer serves at the CM service privilege regardless of any
        // console session (like the terminal process owner, R-F1), so the process-owner username above
        // stands with no prelogin blanking. Mirrors the terminal's Windows-only is_prelogin handling
        // (select_terminal_launch_authority); on a headless unix box is_prelogin() is true (no seat0), which
        // must NOT blank the file-transfer user.
        #[cfg(target_os = "windows")]
        if self.file_transfer.is_some() && crate::platform::is_prelogin() {
            username = "".to_owned();
        }
        // Terminal feature is supported on desktop only
        #[allow(unused_mut)]
        let mut terminal = cfg!(not(any(target_os = "android", target_os = "ios")));
        #[cfg(target_os = "windows")]
        {
            terminal = terminal && portable_pty::win::check_support().is_ok();
        }
        pi.username = username;
        pi.sas_enabled = sas_enabled;
        pi.features = Some(Features {
            privacy_mode: privacy_mode::is_privacy_mode_supported(),
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            terminal,
            file_list_pieces: true,
            files_ahead: true,
            #[cfg(windows)]
            is_administrator: self.administrator.is_ok(),
            #[cfg(windows)]
            no_administrator: self.administrator.clone().err().unwrap_or_default(),
            ..Default::default()
        })
        .into();

        let mut sub_service = false;
        #[allow(unused_mut)]
        let mut wait_session_id_confirm = false;
        #[cfg(windows)]
        if !self.terminal {
            self.handle_windows_specific_session(&mut pi, &mut wait_session_id_confirm);
        }
        // R-F1/R-D6/R-S5: a port-forward/RDP tunnel needs no screen / encoding / display enumeration.
        // Send the minimal PeerInfo (the viewer's connect_and_login only waits for it before it starts
        // relaying) and RETURN, skipping the remote-desktop branch below (which enumerates displays +
        // negotiates a video encoder — wrong for a tunnel and failure-prone on a headless box). The
        // sealed relay then runs in try_port_forward_loop once the main loop breaks.
        if self.port_forward_socket.is_some() {
            res.set_peer_info(pi);
            let mut msg_out = Message::new();
            msg_out.set_login_response(res);
            if let Err(error) = self.send_login_response(msg_out, auth_conn_type).await {
                log::warn!("#{}: a tunnel gets no login response: {error}", self.inner.id());
                return None;
            }
            return Some(CmLoginFollowup::NoAction);
        }
        if self.file_transfer.is_some() || self.terminal {
            res.set_peer_info(pi);
        } else if self.view_camera {
            let supported_encoding = scrap::codec::Encoder::supported_encoding();
            self.last_supported_encoding = Some(supported_encoding.clone());
            log::info!("peer info supported_encoding: {:?}", supported_encoding);
            pi.encoding = Some(supported_encoding).into();

            #[cfg(target_os = "linux")]
            {
                if let Err(error) = self.prepare_camera_catalog().await {
                    log::error!("Camera login could not acquire its device: {error}");
                    self.send_login_error("Camera is unavailable").await;
                    return None;
                }
                pi.displays = self.camera_catalog.as_ref()
                    .and_then(|catalog| catalog.display(camera::PRIMARY_CAMERA_IDX))
                    .cloned().into_iter().collect();
            }
            #[cfg(not(target_os = "linux"))]
            { pi.displays = camera::Cameras::all_info().unwrap_or(Vec::new()); }
            self.note_announced_displays(pi.displays.len());
            pi.current_display = camera::PRIMARY_CAMERA_IDX as _;
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            {
                pi.resolutions = Some(SupportedResolutions {
                    resolutions: pi.displays.get(pi.current_display as usize)
                    .and_then(|display| display.original_resolution.as_ref()).cloned()
                    .into_iter()
                    .collect(),
                    ..Default::default()
                })
                .into();
            }
            res.set_peer_info(pi);
        } else {
            let supported_encoding = scrap::codec::Encoder::supported_encoding();
            self.last_supported_encoding = Some(supported_encoding.clone());
            log::info!("peer info supported_encoding: {:?}", supported_encoding);
            pi.encoding = Some(supported_encoding).into();

            #[cfg(target_os = "windows")]
            if let Err(err) = try_enqueue_input(&self.tx_input, MessageInput::WakeScreen) {
                log::error!("Could not activate the screen through its Remote input worker: {err}");
                self.send_login_error("Remote input worker is unavailable").await;
                return None;
            }

            match super::display_service::update_get_sync_displays_on_login(
                #[cfg(target_os = "android")]
                self.android_server_generation,
            )
            .await
            {
                Err(err) => {
                    res.set_error(format!("{}", err));
                }
                Ok((displays, main)) => {
                    // For compatibility with old versions, we need to send the displays to the peer.
                    // But the displays may be updated later, before creating the video capturer.
                    #[cfg(target_os = "macos")]
                    {
                        self.retina.set_displays(&displays);
                    }
                    self.note_announced_displays(displays.len());
                    pi.displays = displays;
                    self.display_idx = main;
                    pi.current_display = main as _;
                    #[cfg(not(any(target_os = "android", target_os = "ios")))]
                    {
                        let resolutions = match pi.displays.get(self.display_idx) {
                            Some(display) => self
                                .login_resolutions(display.name.clone())
                                .await
                                .unwrap_or_else(|error| {
                                    log::error!("The resolutions to choose from are unknown: {error}");
                                    vec![]
                                }),
                            None => vec![],
                        };
                        pi.resolutions = Some(SupportedResolutions {
                            resolutions,
                            ..Default::default()
                        })
                        .into();
                    }
                    res.set_peer_info(pi);
                    sub_service = true;
                }
            }
            self.on_remote_authorized();
        }
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        if self.terminal {
            let Some(lease) = self.terminal_service_lease.as_ref() else {
                log::error!("Terminal service lease is missing before login response");
                return None;
            };
            if let Err(err) = lease.validate_for_activation() {
                log::warn!(
                    "Terminal authority validation failed before login response: ip={} conn_id={} err='{}'",
                    self.ip,
                    self.inner.id(),
                    err
                );
                return None;
            }
        }
        let mut msg_out = Message::new();
        msg_out.set_login_response(res);
        if let Err(err) = self.send_login_response(msg_out, auth_conn_type).await {
            log::warn!(
                "Failed to send login response: ip={} conn_id={} err='{}'",
                self.ip,
                self.inner.id(),
                err
            );
            return None;
        }
        // The viewer of a tunnel takes every byte from here on for one of its target.
        if auth_conn_type != AuthConnType::PortForward {
            self.name_network_cards();
        }
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        if self.terminal {
            let Some(lease) = self.terminal_service_lease.as_mut() else {
                log::error!("Terminal service lease is missing after authorization");
                return None;
            };
            if let Err(err) = lease.activate(self.inner.clone()) {
                log::error!("Failed to activate terminal service lease: {}", err);
                return None;
            }
        }
        #[cfg(any(windows, target_os = "linux"))]
        self.explain_failed_update().await;
        if let Some(o) = self.options_in_login.take() {
            if let Err(err) = self.update_options(&o).await {
                log::error!("Failed to apply login options: {}", err);
                return None;
            }
        }
        let mut cm_login_followup = CmLoginFollowup::NoAction;
        if let Some((dir, show_hidden)) = self.file_transfer.clone() {
            // R-S19 (CVE-2026-58056 / CWE-863, Appendix C #24): capability confinement for FileTransfer
            // (keyboard / block_input / privacy_mode / restart / audio / clipboard cleared; file kept
            // for the file transfer) is now done structurally in
            // confine_capabilities_to_conn_type above — BEFORE update_options, which closes the
            // login-time ordering window the old in-branch clears left open (a peer's
            // LoginRequest.option{block_input:Yes} fired once before the clear landed). This branch
            // keeps only its non-capability action: the initial directory read.
            #[cfg(target_os = "android")]
            self.explain_limited_file_access().await;
            let dir = if !dir.is_empty() && std::path::Path::new(&dir).is_dir() {
                &dir
            } else {
                ""
            };
            if !wait_session_id_confirm {
                // The desktop CM validates its per-connection authority from Data::Login.
                // Preserve FIFO authority by returning this operation to the caller, which
                // queues Login first. Sending AuthorizedFS here made a fresh file-transfer
                // connection deterministically fail before the CM could authenticate it.
                cm_login_followup = CmLoginFollowup::ReadInitialDirectory {
                    path: dir.to_owned(),
                    include_hidden: show_hidden,
                };
            } else {
                self.delayed_read_dir = Some((dir.to_owned(), show_hidden));
            }
        } else if self.terminal {
            // Terminal activation completed immediately after the checked login-response write.
        } else if self.view_camera {
            if !wait_session_id_confirm {
                self.try_sub_camera_displays();
            }
            // keyboard/clipboard/file confined in confine_capabilities_to_conn_type above (R-S19);
            // audio is kept for voice calls. Still notify the peer so its UI reflects no keyboard.
            self.send_permission(Permission::Keyboard, false).await;
        } else if sub_service {
            if !wait_session_id_confirm {
                self.begin_monitor_services().await;
            }
        }
        Some(cm_login_followup)
    }

    /// From here on, other sessions can end this one. A request made since the entry was added waits.
    fn enter_registry(&mut self, mut owner: raii::AuthedConnID) {
        self.host_end.follow(owner.take_end_requests());
        self.authed_conn_id = Some(owner);
    }

    #[cfg(target_os = "linux")]
    async fn prepare_camera_catalog(&mut self) -> ResultType<()> {
        let server = self.server.upgrade()
            .ok_or_else(|| hbb_common::anyhow::anyhow!("Camera server retired"))?;
        let pool = Arc::clone(&server.read().unwrap().camera_pool);
        let started = std::time::Instant::now();
        loop {
            let pool = Arc::clone(&pool);
            let catalog = tokio::task::spawn_blocking(move || pool.lock().unwrap().acquire()).await??;
            if server.write().unwrap().reserve_camera_connection(self.inner.id(), Arc::clone(&catalog))? {
                self.camera_catalog = Some(catalog);
                self.display_idx = camera::PRIMARY_CAMERA_IDX;
                return Ok(());
            }
            if started.elapsed() >= std::time::Duration::from_secs(3) {
                bail!("Camera generation changed during login");
            }
        }
    }

    fn try_sub_camera_displays(&mut self) {
        if let Some(s) = self.server.upgrade() {
            let mut s = s.write().unwrap();

            #[cfg(not(target_os = "linux"))]
            s.try_add_primary_camera_service();
            s.add_camera_connection(self.inner.clone());
        }
    }

    #[inline]
    fn is_remote(&self) -> bool {
        // R-F1/R-S5: a port-forward/RDP tunnel is NOT a remote-desktop session — exclude it so the
        // login display-check, the monitor/video sub-services, and remote-only clipboard paths never
        // fire for a tunnel (they would enumerate/capture a screen the tunnel does not use — wrong,
        // and failure-prone on a headless box).
        self.file_transfer.is_none()
            && self.port_forward_socket.is_none()
            && !self.view_camera
            && !self.terminal
    }

    fn try_sub_monitor_services(&mut self) {
        let is_remote = self.is_remote();
        if is_remote && !self.services_subed {
            self.services_subed = true;
            if let Some(s) = self.server.upgrade() {
                let mut noperms = Vec::new();
                if !self.peer_keyboard_enabled() && !self.show_remote_cursor {
                    noperms.push(NAME_CURSOR);
                }
                if !self.show_remote_cursor {
                    noperms.push(NAME_POS);
                }
                if !self.follow_remote_window {
                    noperms.push(NAME_WINDOW_FOCUS);
                }
                if !self.can_sub_clipboard_service() {
                    noperms.push(super::clipboard_service::NAME);
                }
                #[cfg(feature = "unix-file-copy-paste")]
                if !self.can_sub_file_clipboard_service() {
                    noperms.push(super::clipboard_service::FILE_NAME);
                }
                if !self.hears_system_sound() {
                    noperms.push(super::audio_service::NAME);
                }
                let mut s = s.write().unwrap();
                self.auto_disconnect_timer = Self::get_auto_disconenct_timer();
                s.add_connection(self.inner.clone(), self.display_idx, &noperms);
            }
        }
    }

    #[cfg(windows)]
    fn handle_windows_specific_session(
        &mut self,
        pi: &mut PeerInfo,
        wait_session_id_confirm: &mut bool,
    ) {
        let sessions = crate::platform::get_available_sessions(true);
        if let Some(current_sid) = crate::platform::get_current_process_session_id() {
            if crate::platform::is_installed()
                && crate::platform::is_share_rdp()
                && raii::AuthedConnID::non_port_forward_conn_count() == 1
                && sessions.len() > 1
                && sessions.iter().any(|e| e.sid == current_sid)
                && get_version_number(&self.lr.version) >= get_version_number("1.2.4")
            {
                pi.windows_sessions = Some(WindowsSessions {
                    sessions,
                    current_sid,
                    ..Default::default()
                })
                .into();
                *wait_session_id_confirm = true;
            }
        }
    }

    fn on_remote_authorized(&self) {
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        {
            let remove = config::option2bool(
                "allow-remove-wallpaper",
                &Config::get_option("allow-remove-wallpaper"),
            );
            #[cfg(target_os = "windows")]
            if remove {
                remove_wallpaper();
            }
            #[cfg(target_os = "linux")]
            self.start_wallpaper_work(remove);
        }
    }

    /// Runs the blocking desktop-settings tools off the runtime. The work keeps this Remote's
    /// cleanup lease, so the final cleanup cannot run before the remover it must drop is stored.
    #[cfg(target_os = "linux")]
    fn start_wallpaper_work(&self, remove: bool) {
        let lease = match self
            .authed_conn_id
            .as_ref()
            .ok_or_else(|| hbb_common::anyhow::anyhow!("authenticated wallpaper owner is missing"))
            .and_then(self::raii::AuthedConnID::retain_resolution_cleanup)
        {
            Ok(lease) => lease,
            Err(error) => {
                log::error!("Wallpaper work was not admitted: {error}");
                return;
            }
        };
        tokio::task::spawn_blocking(move || {
            if remove {
                remove_wallpaper();
            } else {
                recover_wallpaper();
            }
            drop(lease);
        });
    }

    fn peer_keyboard_enabled(&self) -> bool {
        self.keyboard && !self.disable_keyboard
    }

    /// Sends a clip or a list of copied files, or lets the parts of a large one follow between other
    /// messages.
    async fn send_clip(&mut self, message: Message) -> ResultType<()> {
        let peer = wire::Peer::new(self.lr.clipboard_parts_version, &self.lr.my_platform);
        let queued = self.clips_out.queue(message, peer);
        if let Some(text) = queued.notice {
            let mut message = Message::new();
            message.set_message_box(MessageBox {
                msgtype: "nook-nocancel-hasclose".to_owned(),
                title: "Clipboard".to_owned(),
                text: text.to_owned(),
                ..Default::default()
            });
            self.stream.send(&message).await?;
        }
        for message in queued.now {
            self.clips_out.send(&message, &mut self.stream).await?;
        }
        Ok(())
    }

    /// The viewer has copied something, and it can take minutes until that is here.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn note_announced_copy(&mut self, message: &Message) {
        if let Some(age) = wire::age_of_copy(message) {
            self.announced_copy = Some(age::announced(age.as_ref()));
        }
    }

    /// The picture and the clipboard begin, and then the viewer can have the clip that it has asked for.
    async fn begin_monitor_services(&mut self) {
        self.try_sub_monitor_services();
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        if std::mem::take(&mut self.clip_waits_for_services) {
            self.answer_with_clip().await;
        }
    }

    /// The viewer wants the clip that was here before it came.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    async fn answer_with_clip(&mut self) {
        if !self.is_authed_remote_conn() || !self.can_sub_clipboard_service() {
            self.send(wire::news(clipboard_news::Kind::Nothing)).await;
            return;
        }
        if !self.services_subed {
            // The user still chooses between the sessions of Windows. "Nothing" would bring the older clip of the
            // viewer here.
            self.clip_waits_for_services = true;
            return;
        }
        // It may take a while until the clip follows.
        if let Some(age) = super::clipboard_service::age_of_clip() {
            self.send(wire::news_of_copy(age)).await;
        }
        #[cfg(target_os = "windows")]
        {
            // The connection manager announces files like a new copy. The host itself does not see them.
            self.wants_clip = true;
            self.send_to_cm(ipc::Data::AnnounceCopiedFiles).await;
        }
        #[cfg(not(target_os = "windows"))]
        {
            #[cfg(feature = "unix-file-copy-paste")]
            let files = self.can_sub_file_clipboard_service() && crate::is_support_file_copy_paste(&self.lr.version);
            #[cfg(not(feature = "unix-file-copy-paste"))]
            let files = false;
            super::clipboard_service::answer_with_clip(self.inner.id(), files);
        }
    }

    /// The connection manager has looked for files.
    #[cfg(target_os = "windows")]
    async fn on_no_copied_files(&mut self, is_empty: bool) {
        let is_asked = std::mem::take(&mut self.wants_clip);
        if is_empty {
            self.send(wire::news(clipboard_news::Kind::Nothing)).await;
        } else if is_asked {
            super::clipboard_service::answer_with_clip(self.inner.id(), false);
        } else {
            // It can be the second answer, and the clip itself is on its way because of the first one.
            self.send(wire::nothing_to_give(super::clipboard_service::age_of_clip())).await;
        }
    }

    /// The manager could not look. What the viewer wants waits until it can, however long that takes.
    #[cfg(target_os = "windows")]
    fn on_clipboard_closed(&mut self) {
        self.looks_again = true;
    }

    #[cfg(target_os = "windows")]
    async fn look_again(&mut self) {
        if std::mem::take(&mut self.looks_again) {
            self.send_to_cm(ipc::Data::AnnounceCopiedFiles).await;
        }
    }

    /// The viewer has copied something newer. It wants nothing older from here any more, and what of its own still
    /// waits for a closed clipboard is older.
    #[cfg(target_os = "windows")]
    async fn drop_older_clips(&mut self) {
        if std::mem::take(&mut self.looks_again) {
            self.wants_clip = false;
        }
        if self.viewer_files.are_replaced() && self.viewer_files.has_manager() {
            self.send_to_cm(ipc::Data::ClipboardReplaced).await;
        }
    }

    #[cfg(target_os = "windows")]
    fn on_copied_files_follow(&mut self) {
        self.wants_clip = false;
        super::clipboard_service::files_answer(self.inner.id());
    }

    /// Sends a list of copied files. The viewer first hears if they were copied just now, as with a clip.
    #[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
    async fn send_file_message(&mut self, clip: clipboard::ClipboardFile) -> ResultType<()> {
        if matches!(clip, clipboard::ClipboardFile::FormatList { .. })
            && !super::clipboard_service::takes_files_as_answer(self.inner.id())
        {
            self.stream.send(&wire::news(clipboard_news::Kind::Copied)).await?;
        }
        self.send_clip(clip_2_msg(clip)).await
    }

    /// Copying files was switched on. What was copied here during the session comes now. The viewer hears how old
    /// it is, because it may have something newer.
    #[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
    async fn offer_files_copied_meanwhile(&mut self) {
        #[cfg(target_os = "windows")]
        let may_have = self.can_sub_clipboard_service() && self.file_transfer_enabled();
        #[cfg(feature = "unix-file-copy-paste")]
        let may_have = self.can_sub_file_clipboard_service() && crate::is_support_file_copy_paste(&self.lr.version);
        // At the login, the viewer asks if it wants something.
        if !may_have || !self.services_subed || !self.is_authed_remote_conn() {
            return;
        }
        let Some(age) = age::of_clip_since(&self.login_time) else { return };
        self.send(wire::news_of_copy(age)).await;
        // If the viewer has just asked for the clip, this answers it, too.
        #[cfg(target_os = "windows")]
        self.send_to_cm(ipc::Data::AnnounceCopiedFiles).await;
        #[cfg(feature = "unix-file-copy-paste")]
        super::clipboard_service::offer_files(self.inner.id());
    }

    /// Whether this computer asks for the list of files at once when the viewer has copied some.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn asks_for_files(&self) -> bool {
        #[cfg(all(target_os = "linux", feature = "unix-file-copy-paste"))]
        return self.can_sub_file_clipboard_service();
        #[cfg(not(all(target_os = "linux", feature = "unix-file-copy-paste")))]
        false
    }

    /// Gives up the rest of what is on its way if it may not be sent any more.
    async fn recheck_clips(&mut self) -> ResultType<()> {
        if self.clips_out.is_flooded() {
            bail!(wire::FLOODED);
        }
        if self.clips_out.is_empty() {
            return Ok(());
        }
        #[cfg(feature = "unix-file-copy-paste")]
        let files = self.can_sub_file_clipboard_service();
        #[cfg(target_os = "windows")]
        let files = self.clipboard_enabled() && self.file_transfer_enabled();
        #[cfg(not(any(target_os = "windows", feature = "unix-file-copy-paste")))]
        let files = false;
        for message in self.clips_out.keep(self.can_sub_clipboard_service(), files) {
            self.stream.send(&message).await?;
        }
        Ok(())
    }

    fn clipboard_enabled(&self) -> bool {
        self.clipboard && !self.disable_clipboard
    }

    #[inline]
    fn can_sub_clipboard_service(&self) -> bool {
        self.clipboard_enabled()
            && self.peer_keyboard_enabled()
            && crate::get_builtin_option(keys::OPTION_ONE_WAY_CLIPBOARD_REDIRECTION) != "Y"
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn refresh_cm_clipboard_authority(&self) {
        if let Some(owner) = self.authed_conn_id.as_ref() {
            set_authed_conn_cm_clipboard_authority(
                self.inner.id(),
                owner.registry_generation(),
                self.is_authed_remote_conn() && self.can_sub_clipboard_service(),
            );
        }
    }

    fn audio_enabled(&self) -> bool {
        self.audio && !self.disable_audio
    }

    #[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
    fn file_transfer_enabled(&self) -> bool {
        self.file && self.enable_file_transfer
    }

    #[cfg(feature = "unix-file-copy-paste")]
    fn can_sub_file_clipboard_service(&self) -> bool {
        self.clipboard_enabled()
            && self.file_transfer_enabled()
            && crate::get_builtin_option(keys::OPTION_ONE_WAY_FILE_TRANSFER) != "Y"
    }

    async fn try_start_cm(&mut self, peer_id: String, name: String, authorized: bool) {
        let cm_conn_type = if self.file_transfer.is_some() {
            ipc::CmAuthConnType::FileTransfer
        } else if self.view_camera {
            ipc::CmAuthConnType::ViewCamera
        } else if self.terminal {
            ipc::CmAuthConnType::Terminal
        } else if !self.port_forward_address.is_empty() {
            ipc::CmAuthConnType::PortForward
        } else {
            ipc::CmAuthConnType::Remote
        };
        let publishes_file_authority = authorized
            && self.file
            && cm_conn_type == ipc::CmAuthConnType::FileTransfer;
        self.cm_file_login_published = false;
        let login = ipc::Data::Login {
            id: self.inner.id(),
            is_file_transfer: self.file_transfer.is_some(),
            is_view_camera: self.view_camera,
            is_terminal: self.terminal,
            only_shown: self.is_only_shown(),
            port_forward: self.port_forward_address.clone(),
            conn_type: cm_conn_type,
            peer_id,
            name,
            authorized,
            connected_at: self.connected_at,
            keyboard: self.keyboard,
            clipboard: self.clipboard,
            audio: self.audio,
            file: self.file,
            file_transfer_enabled: self.file,
            privacy_mode: self.privacy_mode,
            cm_auth_token: self.cm_auth_token.clone(),
        };
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        if self.administrator_files.is_some()
            && self.queue_command(self.file_commands(), login.clone()).await.is_err()
        {
            return;
        }
        if self.send_to_cm(login).await {
            self.cm_file_login_published = publishes_file_authority;
        }
    }

    /// Whether the connection manager has no say in this session: files with administrator rights, and every terminal
    /// that was asked for with them. Whether that terminal gets them can still change after the manager was told.
    fn is_only_shown(&self) -> bool {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        return self.administrator_files.is_some() || self.terminal && self.wants_administrator;
        #[cfg(any(target_os = "android", target_os = "ios"))]
        false
    }

    #[inline]
    async fn send_to_cm(&mut self, data: ipc::Data) -> bool {
        // Whoever can hold up the manager must not hold up this session.
        if self.is_only_shown() {
            if self.tx_to_cm.try_send(data).is_err() {
                log::debug!("#{}: the connection manager misses something about this session", self.inner.id());
            }
            return true;
        }
        self.publish_to_cm(data).await.is_ok()
    }

    /// Where the process gets its commands that works with the files of this session.
    fn file_commands(&self) -> mpsc::Sender<ipc::Data> {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        if let Some(files) = &self.administrator_files {
            return files.commands.clone();
        }
        self.tx_to_cm.clone()
    }

    /// Gives this to the connection manager, or to the process that works with the files of this session instead of it.
    async fn publish_to_cm(&mut self, data: ipc::Data) -> Result<(), String> {
        let commands = self.file_commands();
        if self.file_transfer.is_none() {
            return self.queue_command(commands, data).await;
        }
        // It may be saving files for minutes.
        if self.cm_outbox.is_empty() {
            match commands.try_send(data) {
                Ok(()) => return Ok(()),
                Err(mpsc::error::TrySendError::Full(data)) => self.cm_outbox.push(data),
                Err(mpsc::error::TrySendError::Closed(_)) => return Err(self.note_command_failure(CM_QUEUE_CLOSED)),
            }
        } else {
            self.cm_outbox.push(data);
            self.stream.tcp().withhold_reports(self.cm_outbox.has_enough());
        }
        Ok(())
    }

    async fn queue_command(
        &mut self,
        commands: mpsc::Sender<ipc::Data>,
        data: ipc::Data,
    ) -> Result<(), String> {
        let error = match time::timeout(CM_COMMAND_QUEUE_SEND_TIMEOUT, commands.send(data)).await {
            Ok(Ok(())) => return Ok(()),
            Ok(Err(_)) => CM_QUEUE_CLOSED,
            Err(_) => "connection-manager command queue backpressure timed out",
        };
        Err(self.note_command_failure(error))
    }

    fn note_command_failure(&mut self, error: &str) -> String {
        log::error!("#{}: {}", self.inner.id(), error);
        if self.cm_command_failure.is_none() {
            self.cm_command_failure = Some(error.to_owned());
        }
        error.to_owned()
    }

    fn publish_cm_terminal(
        &mut self,
        terminal: crate::ui_cm_interface::CmConnectionTerminal,
    ) {
        let Some(sender) = self.cm_terminal.take() else {
            return;
        };
        if sender.send(terminal).is_err() {
            log::warn!(
                "#{}: connection-manager terminal receiver retired first",
                self.inner.id()
            );
        }
    }

    #[inline]
    async fn send_fs(&mut self, data: ipc::FS) -> Result<(), String> {
        if !cm_file_request_session_authorized(
            self.authorized,
            self.file_transfer.is_some(),
            self.file,
            self.cm_file_login_published,
        ) {
            return Err("connection-manager file authority is not published".to_owned());
        }
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let data = ipc::Data::AuthorizedFS {
            cm_auth_token: self.cm_auth_token.clone(),
            fs: data,
        };
        #[cfg(any(target_os = "android", target_os = "ios"))]
        let data = ipc::Data::FS(data);
        self.publish_to_cm(data).await
    }

    /// Tells the manager that nobody wants the files of this job any more. What it has not taken yet need not reach it.
    async fn cancel_manager_write(&mut self, id: i32, generation: u64) -> Result<(), String> {
        self.cm_outbox.forget_job(id, generation);
        self.stream.tcp().withhold_reports(self.cm_outbox.has_enough());
        let conn_id = self.inner.id();
        self.send_fs(ipc::FS::CancelWrite { id, conn_id, generation }).await
    }

    /// Sends the answer to a login. If the login has succeeded, and both sides can do that, the session
    /// goes on from here when its connection is gone.
    async fn send_login_response(
        &mut self,
        mut message: Message,
        conn_type: AuthConnType,
    ) -> ResultType<()> {
        use crate::common::moving_kind;
        let mut moves = None;
        if let Some(message::Union::LoginResponse(response)) = message.union.as_mut() {
            if self.lr.can_move && response.has_peer_info() {
                moves = self.host_end.credential();
                response.can_move = moves.is_some();
            }
        }
        self.send_checked(message).await?;
        if let Some(password) = moves {
            let kind = match conn_type {
                AuthConnType::Remote => moving_kind::CONTROL,
                AuthConnType::ViewCamera => moving_kind::CAMERA,
                AuthConnType::FileTransfer => moving_kind::FILES,
                AuthConnType::Terminal => moving_kind::TERMINAL,
                AuthConnType::PortForward => moving_kind::TUNNEL,
            };
            self.stream.tcp().move_as_host(kind, password)?;
            self.moving = Some((kind, self.stream.signals()));
        }
        Ok(())
    }

    /// The peer has not logged in, but asks to continue a session on this connection. Returns whether
    /// that session has taken the connection.
    async fn give_connection_away(&mut self, ask: &[u8]) -> bool {
        use hbb_common::tcp::moving::hand_over;
        let stream = self.stream.tcp().take();
        match hand_over(stream, ask, self.credential_generation) {
            Ok(()) => true,
            Err((stream, refusal)) => {
                *self.stream.tcp() = stream;
                if let Err(error) = self.stream.send_bytes(refusal).await {
                    log::warn!("#{}: a viewer gets no answer: {error}", self.inner.id());
                }
                false
            }
        }
    }

    async fn send_login_error<T: std::string::ToString>(&mut self, err: T) {
        let mut msg_out = Message::new();
        let mut res = LoginResponse::new();
        res.set_error(err.to_string());
        msg_out.set_login_response(res);
        if let Err(err) = self.send_checked(msg_out).await {
            log::warn!(
                "#{}: failed to queue login error response: {}",
                self.inner.id(),
                err
            );
            return;
        }
        if let Err(err) = self.stream.flush_writer().await {
            log::warn!(
                "#{}: failed to flush login error response: {}",
                self.inner.id(),
                err
            );
        }
    }

    #[inline]
    pub fn send_block_input_error(
        s: &Sender,
        state: back_notification::BlockInputState,
        details: String,
    ) {
        let mut misc = Misc::new();
        let mut back_notification = BackNotification {
            details,
            ..Default::default()
        };
        back_notification.set_block_input_state(state);
        misc.set_back_notification(back_notification);
        let mut msg_out = Message::new();
        msg_out.set_misc(misc);
        if let Err(err) = s.send(Arc::new(msg_out)) {
            log::warn!("controlled control egress rejected a block-input response: {err}");
        }
    }

    #[inline]
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn input_mouse(
        &self,
        msg: MouseEvent,
        conn_id: i32,
        username: String,
        argb: u32,
        simulate: bool,
        show_cursor: bool,
    ) -> ResultType<()> {
        try_enqueue_input(
            &self.tx_input,
            MessageInput::Mouse(InputMouse {
                msg,
                conn_id,
                username,
                argb,
                simulate,
                show_cursor,
            }),
        )
    }

    #[inline]
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn input_pointer(&self, msg: PointerDeviceEvent, conn_id: i32) -> ResultType<()> {
        try_enqueue_input(&self.tx_input, MessageInput::Pointer((msg, conn_id)))
    }

    #[inline]
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn input_key(&self, msg: KeyEvent, press: bool) -> ResultType<()> {
        try_enqueue_input(&self.tx_input, MessageInput::Key((msg, press)))
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn input_special_key(&self, event: KeyEvent) -> ResultType<()> {
        try_enqueue_input(&self.tx_input, MessageInput::SpecialKey(event))
    }

    // R-X7: check_update_temporary_password (the consecutive-wrong-attempt OTP rotation — a
    // remotely-triggerable lockout) is removed with the temporary-password credential.

    #[inline]
    pub fn is_permission_enabled_locally(enable_prefix_option: &str) -> bool {
        #[cfg(feature = "flutter")]
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            let access_mode = Config::get_option("access-mode");
            if access_mode == "full" {
                return true;
            } else if access_mode == "view" {
                return false;
            }
        }
        config::option2bool(
            enable_prefix_option,
            &Config::get_option(enable_prefix_option),
        )
    }

    // R-F1/R-D6/R-S5: resolve the peer-requested port-forward target to a concrete `host:port` for
    // the LOCAL dial, and flag the RDP shortcut. "RDP"/port 0 and an empty host both resolve to the
    // box's own RDP/loopback service, so a bare RDP request lands on localhost:3389.
    fn normalize_port_forward_target(pf: &mut PortForward) -> (String, bool) {
        let mut is_rdp = false;
        if pf.host == "RDP" && pf.port == 0 {
            pf.host = "localhost".to_owned();
            pf.port = 3389;
            is_rdp = true;
        }
        if pf.host.is_empty() {
            pf.host = "localhost".to_owned();
        }
        (format!("{}:{}", pf.host, pf.port), is_rdp)
    }

    // R-F1/R-D6/R-S5: dial the LOCAL target of a port-forward/RDP tunnel (idempotent; a no-op for a
    // non-tunnel login, which returns true). The dialed socket is PLAINTEXT to the local service —
    // the wire-facing half of the relay is the KEYED self.stream, so the tunnel is sealed on the
    // wire (R-A9). A connect failure/timeout reports a login error and fails CLOSED (returns false).
    async fn connect_port_forward_if_needed(&mut self) -> bool {
        if self.port_forward_socket.is_some() {
            return true;
        }
        let Some(login_request::Union::PortForward(pf)) = self.lr.union.as_ref() else {
            return true;
        };
        let mut pf = pf.clone();
        let (mut addr, is_rdp) = Self::normalize_port_forward_target(&mut pf);
        self.port_forward_address = addr.clone();
        match timeout(3000, TcpStream::connect(&addr)).await {
            Ok(Ok(sock)) => {
                self.port_forward_socket = Some(Framed::new(sock, BytesCodec::new()));
                true
            }
            Ok(Err(e)) => {
                log::warn!(
                    "Port forward connect failed for {}: {}",
                    hbb_common::log_field(&addr),
                    e
                );
                if is_rdp {
                    addr = "RDP".to_owned();
                }
                self.send_login_error(format!(
                    "Failed to access remote {}. Please make sure it is reachable/open.",
                    addr
                ))
                .await;
                false
            }
            Err(e) => {
                log::warn!(
                    "Port forward connect timed out for {}: {}",
                    hbb_common::log_field(&addr),
                    e
                );
                if is_rdp {
                    addr = "RDP".to_owned();
                }
                self.send_login_error(format!(
                    "Failed to access remote {}. Please make sure it is reachable/open.",
                    addr
                ))
                .await;
                false
            }
        }
    }

    // R-F1/R-D6/R-S5/R-A9: the SEALED port-forward/RDP relay. Runs after the main loop for a tunnel
    // session (no-op otherwise). It shuttles bytes between the LOCAL target socket (`forward`,
    // plaintext to the service) and the KEYED session stream (`self.stream`, encrypted to the peer):
    //   local target --forward.next()-->  self.stream.send_bytes(..)  [SEALS -> ciphertext on wire]
    //   peer         --self.stream.next()--> forward.send(..)         [next() already DECRYPTED it]
    // The session transport exposes only framing and keeps its directional cipher engaged;
    // every relayed byte stays inside the seal (R-S5/R-A3).
    async fn try_port_forward_loop(
        &mut self,
        rx_from_cm: &mut crate::ui_cm_interface::CmEgressReceiver,
        cancellation: &hbb_common::tokio_util::sync::CancellationToken,
    ) -> ResultType<()> {
        use hbb_common::tcp::moving::TUNNEL_MESSAGE;
        if let Some(forward) = self.port_forward_socket.take() {
            log::info!("Running port forwarding loop");
            let program = hbb_common::tcp::ProgramEnd::of(forward.get_ref())?;
            let (writer, mut reader) = forward.split();
            let mut local_writer = Some(writer);
            let mut local_read_closed = false;
            let pending_write = None;
            tokio::pin!(pending_write);
            let Self { stream, host_end, authed_conn_id, .. } = self;
            let signals = stream.signals();
            // A viewer from before sessions could move sends all that its program has written during the
            // login as its first message, and that may be long.
            if stream.can_move() {
                stream.tcp().expect_at_most(TUNNEL_MESSAGE);
            }
            let mut last_recv_time = Instant::now();
            let mut idle_timer = crate::rustdesk_interval(time::interval(Duration::from_secs(1)));
            // Retain the same relay future across nonterminal CM messages so a pending
            // socket write keeps its bytes. Terminal controls remain live during that write.
            let relay = async {
                loop {
                    // Read EOF must not discard a write already admitted to the local target.
                    // The viewer gets all that the target had sent, however slow the network is, or away.
                    let is_ending = local_read_closed && local_writer.is_some();
                    if is_ending {
                        stream.tcp().say_end();
                        if signals.is_delivered() && !stream.is_lost() {
                            program.is_whole();
                            stream.flush_writer().await?;
                            bail!("Forward reset by the peer");
                        }
                    }
                    let takes_message = local_writer.is_some();
                    tokio::select! {
                        result = async {
                            match pending_write.as_mut().as_pin_mut() {
                                Some(write) => write.await,
                                None => std::future::pending().await,
                            }
                        } => {
                            local_writer = Some(result?);
                            pending_write.set(None);
                        }
                        // The target waits while the session keeps enough of it for the next connection.
                        res = async {
                            signals.room().await;
                            reader.next().await
                        }, if !local_read_closed => {
                            if let Some(res) = res {
                                last_recv_time = Instant::now();
                                // local target -> seal on the keyed stream -> peer.
                                stream.send_bytes(res?.into()).await?;
                            } else {
                                local_read_closed = true;
                            }
                        },
                        res = async {
                            if takes_message {
                                stream.next().await
                            } else {
                                Some(Err(stream.tcp().keep_up().await))
                            }
                        } => {
                            if let Some(res) = res {
                                last_recv_time = Instant::now();
                                // peer -> decrypted frame -> local target.
                                let bytes = res?;
                                stream.tcp().expect_at_most(TUNNEL_MESSAGE);
                                let Some(mut writer) = local_writer.take() else {
                                    bail!("Local tunnel writer is unavailable");
                                };
                                // Keep one write owned here; reverse traffic may progress while
                                // its socket is backpressured, but no next peer frame is admitted.
                                pending_write.set(Some(async move {
                                    timeout(PORT_FORWARD_SEND_TIMEOUT, writer.send(bytes)).await??;
                                    Ok::<_, hbb_common::anyhow::Error>(writer)
                                }));
                            } else {
                                program.is_whole();
                                bail!("Stream reset by the peer");
                            }
                        },
                        _ = signals.moved() => last_recv_time = Instant::now(),
                        _ = signals.delivered(), if is_ending && !signals.is_delivered() => {}
                        _ = idle_timer.tick() => {
                            if let Some(session) = authed_conn_id.as_ref() {
                                session.set_silent(stream.is_lost());
                            }
                            if last_recv_time.elapsed() >= PORT_FORWARD_IDLE_TIMEOUT {
                                bail!("Timeout");
                            }
                        }
                    }
                }
            };
            tokio::pin!(relay);
            loop {
                tokio::select! {
                    biased;
                    _ = cancellation.cancelled() => {
                        bail!("Server is shutting down");
                    }
                    // The peer reads this stream as bytes of the target, so it cannot be told why.
                    _ = host_end.wait() => bail!("The host ended the session"),
                    item = rx_from_cm.recv() => {
                        let data = match item {
                            Some(crate::ui_cm_interface::CmEgressItem::Data(data)) => data,
                            Some(crate::ui_cm_interface::CmEgressItem::Failed(failure)) => {
                                bail!(failure.to_string());
                            }
                            None => bail!("Connection manager channel closed"),
                        };
                        match data {
                            ipc::Data::Close => {
                                bail!("Close requested from connection manager");
                            }
                            ipc::Data::CmErr(e) => {
                                log::error!("Connection manager error: {e}");
                                bail!("{e}");
                            }
                            _ => {}
                        }
                    }
                    result = &mut relay => return result,
                }
            }
        }
        Ok(())
    }

    fn permission(
        enable_prefix_option: &str,
        control_permissions: &Option<ControlPermissions>,
    ) -> bool {
        // R-S16(d)(i): the controlled-side policy (the pinned PINNED_SETTINGS funnel)
        // is the single source of truth — UNCONDITIONALLY on every build (R-R2b). The
        // rendezvous-server-pushed `control_permissions` capability bits are never
        // consulted, closing that server-push vector by construction (not merely by the
        // mediator's absence under R-D4): `is_permission_enabled_locally` is the only path.
        let _ = control_permissions;
        Self::is_permission_enabled_locally(enable_prefix_option)
    }

    async fn handle_login_request_without_validation(&mut self, lr: &LoginRequest) {
        self.lr = lr.clone();
        self.peer_argb = crate::str2color(&format!("{}{}", &lr.my_id, &lr.my_platform), 0xff);
        if let Some(o) = lr.option.as_ref() {
            self.options_in_login = Some(o.clone());
        }
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    async fn run_cm_ipc_until_owner_closed<F, T>(
        owner_closed: oneshot::Receiver<()>,
        bootstrap_complete: oneshot::Receiver<()>,
        task: F,
    ) -> Option<T>
    where
        F: std::future::Future<Output = T>,
    {
        let mut owner_closed = owner_closed;
        let mut bootstrap_complete = bootstrap_complete.fuse();
        let mut task = Box::pin(task);
        loop {
            tokio::select! {
                biased;
                bootstrap = &mut bootstrap_complete => {
                    match bootstrap {
                        Ok(()) => break,
                        // A closed signal grants no terminal-drain authority. Its fused
                        // receiver retires while the worker still owns its exact result.
                        Err(_) => continue,
                    }
                }
                _ = &mut owner_closed => return None,
                result = &mut task => return Some(result),
            }
        }
        tokio::select! {
            result = &mut task => Some(result),
            _ = &mut owner_closed => {
                time::timeout(CM_OWNER_TERMINAL_DRAIN_TIMEOUT, &mut task)
                    .await
                    .ok()
            }
        }
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn try_start_cm_ipc(&mut self) {
        if let Some(p) = self.start_cm_ipc_para.take() {
            #[cfg(windows)]
            if self.wants_administrator && self.file_transfer.is_some() {
                self.administrator = administrator_files::AdministratorProcess::start().map(|process| {
                    self.administrator_files = Some(AdministratorFiles::serve(
                        process,
                        p.conn_id,
                        p.cm_auth_token.clone(),
                        p.tx_from_cm.clone(),
                    ));
                });
            }
            #[cfg(windows)]
            if self.wants_administrator && self.terminal {
                let session_id = crate::platform::get_current_process_session_id().unwrap_or_default();
                self.administrator = crate::platform::check_administrator_rights(session_id);
            }
            let only_shows = self.is_only_shown();
            let without_cm = if self.administrator_files.is_some() {
                WithoutCm::GoesOn(None)
            } else if self.file_transfer.is_some() {
                WithoutCm::Ends
            } else {
                // A tunnel has no place for a message.
                let is_tunnel = !self.port_forward_address.is_empty();
                WithoutCm::GoesOn(self.inner.tx.clone().filter(|_| !is_tunnel))
            };
            tokio::spawn(async move {
                let tx_from_cm_failure = p.tx_from_cm.clone();
                let (bootstrap_complete, bootstrap_completed) = oneshot::channel();
                let result = Self::run_cm_ipc_until_owner_closed(
                    p.owner_closed,
                    bootstrap_completed,
                    start_ipc(
                        PlatformCmSource {
                            #[cfg(target_os = "linux")]
                            rx_desktop_ready: Some(p.rx_desktop_ready),
                            #[cfg(target_os = "linux")]
                            headless_cm: p.headless_cm,
                        },
                        p.rx_to_cm,
                        p.cm_terminal,
                        p.tx_from_cm,
                        #[cfg(target_os = "linux")]
                        Some(p.tx_cm_stream_ready).filter(|_| p.headless_cm),
                        p.conn_id,
                        p.cm_auth_token,
                        bootstrap_complete,
                        without_cm,
                        only_shows,
                    ),
                )
                .await;
                if let Some(Err(err)) = result {
                    log::warn!("ipc to connection manager exit: {}", err);
                    // https://github.com/rustdesk/rustdesk-server-pro/discussions/382#discussioncomment-10525725, cm may start failed
                    #[cfg(windows)]
                    if crate::platform::is_prelogin() {
                        return;
                    }
                    if let Err(report_err) =
                        tx_from_cm_failure.send(Data::CmErr(err.to_string()))
                    {
                        log::warn!(
                            "failed to publish connection-manager bridge failure: {}",
                            report_err
                        );
                    }
                }
            });
            #[cfg(all(windows, feature = "flutter"))]
            std::thread::spawn(move || {
                if crate::is_server() {
                    crate::platform::start_missing_tray();
                }
            });
        }
    }

    async fn on_message(&mut self, msg: Message) -> bool {
        if let Some(message::Union::Misc(misc)) = &msg.union {
            // Move the CloseReason forward, as this message needs to be received when unauthorized, especially for kcp.
            if let Some(misc::Union::CloseReason(s)) = &misc.union {
                log::info!("receive close reason: {}", hbb_common::log_field(s));
                self.on_close("Peer close", true).await;
                return false;
            }
        }
        // After handling CloseReason messages, proceed to process other message types
        if let Some(message::Union::LoginRequest(lr)) = msg.union {
            // A login either authorizes this connection or ends it. Another one would replace the
            // version, name and platform that the session was authorized with.
            if self.authorized {
                self.on_close("repeated login request", true).await;
                return false;
            }
            if let Some(login_request::Union::WakeComputer(request)) = &lr.union {
                self.wake_computer(request).await;
                return false;
            }
            if !login_video_frame_receipt_version_is_compatible(&lr) {
                self.send_login_error(crate::client::LOGIN_MSG_OTHER_VIDEO_PROTOCOL)
                    .await;
                sleep(1.).await;
                return false;
            }
            // R-X14 / R-S18: the peer MUST NOT select an OS user or trigger a PAM os-login (the
            // second OS-credential subsystem — try_start_x_session / pam::Client). CPace's password
            // is the sole credential (R-P1). The OSLogin os_login field is now DELETED from
            // LoginRequest (message.proto, R-S18 cleanup) — the peer cannot even encode an OS
            // username/password, so no PAM / X-session login can run on its behalf and the session
            // uses the box's local desktop context only. (allow-linux-headless=N pins the headless
            // path off; the field deletion closes the peer-driven trigger by construction.)
            self.handle_login_request_without_validation(&lr).await;
            // A dead session of the same viewer may also hold privacy mode or a persistent terminal.
            if !self.settle_session_place().await {
                return false;
            }
            #[cfg(target_os = "android")]
            if crate::before_unlock::is_active()
                && AuthConnType::requested_by(&lr) != AuthConnType::Remote
            {
                // A transfer that was interrupted by the restart goes on after the unlocking.
                self.ask_to_retry(crate::before_unlock::ONLY_CONTROL).await;
                return false;
            }
            match lr.union {
                Some(login_request::Union::FileTransfer(ft)) => {
                    if !Self::permission(
                        keys::OPTION_ENABLE_FILE_TRANSFER,
                        &self.control_permissions,
                    ) {
                        self.send_login_error("No permission of file transfer")
                            .await;
                        sleep(1.).await;
                        return false;
                    }
                    self.file_transfer = Some((ft.dir, ft.show_hidden));
                    #[cfg(windows)]
                    {
                        self.wants_administrator = ft.as_administrator;
                    }
                }
                Some(login_request::Union::ViewCamera(_vc)) => {
                    if !Self::permission(keys::OPTION_ENABLE_CAMERA, &self.control_permissions) {
                        self.send_login_error("No permission of viewing camera")
                            .await;
                        sleep(1.).await;
                        return false;
                    }
                    self.view_camera = true;
                }
                // R-X8/R-D8/R-F1: the terminal is GRANTED to the authenticated owner — full access
                // is the one pinned mode. The pinned enable-terminal=Y (R-S16, UNCONDITIONAL) makes
                // Self::permission(OPTION_ENABLE_TERMINAL) resolve true, so this arm AUTHORIZES the
                // LoginRequest.Terminal below (self.terminal is set; the root PTY is the owner's by
                // design — they already hold the box's sudo password, and §2 does not confine a
                // password-knower). Still defensive: the terminal is the service user's shell (R-F1),
                // the Windows-LogonUserW / Linux os_login SECOND credential stays excised (R-X14/
                // R-S18 — the plain PTY adds no second credential), and the pin is funnel-locked so
                // no runtime write can narrow it (R-A6). The check below is that funnel gate itself.
                Some(login_request::Union::Terminal(terminal)) => {
                    if !Self::permission(keys::OPTION_ENABLE_TERMINAL, &self.control_permissions) {
                        self.send_login_error("No permission of terminal").await;
                        sleep(1.).await;
                        return false;
                    }
                    // R-S18: the upstream "os_login.username set but not installed -> refuse"
                    // check is gone with the os_login field — the fork's terminal is SessionUser-
                    // only (no peer OS-login), so there is no such request to refuse.
                    self.terminal = true;
                    if let Some(o) = self.options_in_login.as_ref() {
                        self.terminal_persistent =
                            o.terminal_persistent.enum_value() == Ok(BoolOption::Yes);
                    }
                    self.terminal_service_id = terminal.service_id;
                    #[cfg(windows)]
                    {
                        self.wants_administrator = terminal.as_administrator;
                    }
                }
                // R-F1/R-D6/R-S5: the port-forward/RDP tunnel is GRANTED, not refused. enable-tunnel
                // is pinned Y (R-S16, UNCONDITIONAL), so this funnel gate resolves true — the fork
                // does NOT deny the forward (that is R-S5's "or refuse" fallback, OVERRIDDEN here by
                // R-F1/R-D6/R-A9). Instead it relays the tunnel INSIDE the sealed session stream
                // (R-S5 option 1: the bytes stay in the secretbox; see try_port_forward_loop, which
                // never set_raw's — R-A3). Here we only FIX the target address; the dial happens at
                // authorize (connect_port_forward_if_needed). normalize resolves "RDP" -> localhost:3389.
                Some(login_request::Union::PortForward(mut pf)) => {
                    if !Self::permission(keys::OPTION_ENABLE_TUNNEL, &self.control_permissions) {
                        self.send_login_error("No permission of IP tunneling").await;
                        sleep(1.).await;
                        return false;
                    }
                    let (addr, _is_rdp) = Self::normalize_port_forward_target(&mut pf);
                    self.port_forward_address = addr;
                }
                _ => {
                    if !self.check_privacy_mode_on().await {
                        return false;
                    }
                }
            }

            if !hbb_common::is_direct_address(&lr.username) {
                self.send_login_error(crate::client::LOGIN_MSG_OFFLINE)
                    .await;
                return false;
            }

            // R-X8: nobody is logged in whose terminal this could be. On macOS the agent that serves
            // the login window runs as root, so a terminal would be a root shell.
            #[cfg(any(target_os = "windows", target_os = "macos"))]
            if self.terminal && Self::is_before_logon() {
                self.send_login_error(
                    "No active console user logged on, please connect and logon first.",
                )
                .await;
                sleep(1.).await;
                return false;
            }

            // R-X8: terminal cm_ipc starts unconditionally now (was gated on the removed
            // OS-login scope; SessionUser is the only terminal mode).
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            self.try_start_cm_ipc();

            #[cfg(target_os = "linux")]
            {
                let err_msg = self.linux_headless_handle.try_start_desktop();
                if !err_msg.is_empty() {
                    self.send_login_error(err_msg).await;
                    return false;
                }
            }

            // R-S18 / R-S2 / R-S6: LoginRequest is now session metadata only. CPace at the choke
            // point is the sole authenticator, so no legacy salted-hash password field is parsed
            // or re-validated here.
            debug_assert!(
                self.stream.is_secured(),
                "R-A1: login reached on an unkeyed stream"
            );
            if !self.stream.is_secured() {
                self.send_login_error(crate::client::LOGIN_MSG_PASSWORD_WRONG)
                    .await;
                return false;
            }

            #[cfg(target_os = "linux")]
            if let Err(error) = self.linux_headless_handle.wait_desktop_cm_ready().await {
                log::error!(
                    "#{}: Linux headless connection-manager readiness failed: {}",
                    self.inner.id(),
                    error
                );
                self.send_login_error(crate::client::LOGIN_MSG_DESKTOP_SESSION_NOT_READY)
                    .await;
                return false;
            }
            let Some(cm_login_followup) = self.send_logon_response_and_keep_alive().await else {
                return false;
            };
            self.try_start_cm(self.ip.clone(), lr.my_name, self.authorized)
                .await;
            if let CmLoginFollowup::ReadInitialDirectory {
                path,
                include_hidden,
            } = cm_login_followup
            {
                if let Err(error) = self.read_dir(&path, include_hidden).await {
                    log::error!(
                        "Failed to reserve initial file directory request after CM login: {}",
                        error
                    );
                    return false;
                }
            }
        } else if let Some(message::Union::TestDelay(t)) = msg.union {
            if t.from_client {
                let mut msg_out = Message::new();
                msg_out.set_test_delay(t);
                self.inner.send(msg_out.into());
            } else {
                let video = self.video_peer().is_some();
                let was_silent = self.latency_probe.peer_is_silent();
                if let Some(elapsed) = self.latency_probe.complete(t.time, Instant::now(), video) {
                    if was_silent {
                        self.publish_silence(false);
                    }
                    let new_delay = elapsed.as_millis().min(u128::from(u32::MAX)) as u32;
                    if let Some(video) = self.video_peer() {
                        let (last, beside) = self.beside_other_data;
                        let was_alone = last.map_or(true, |last| last + elapsed < Instant::now());
                        let was_overtaken = self.picture_was_overtaken;
                        video.update_qos(|qos, id| match was_alone {
                            true => qos.user_network_delay(id, new_delay),
                            false => qos.user_delay_beside_other_data(id, beside, was_overtaken),
                        });
                    }
                    self.picture_was_overtaken = false;
                    self.network_delay = new_delay;
                }
            }
        } else if self.authorized {
            // R-F1/R-S5: an authorized port-forward/RDP tunnel does NOT process application messages
            // (mouse/keyboard/clipboard/…) — its bytes are raw relay traffic handled by
            // try_port_forward_loop, not on_message. The main loop breaks to that relay the instant
            // the tunnel is authorized, so this is a defensive guard: ignore any stray app message on
            // a tunnel connection rather than mis-dispatch it as input.
            if self.port_forward_socket.is_some() {
                return true;
            }
            // CVE-2026-58056 / CWE-863 (Appendix C #24): confine desktop INPUT, host
            // mutation, and video observation/control to the session's AuthConnType, not the broad
            // `self.authorized` state.
            // Upstream gates these on per-capability flags, and a FileTransfer login (unlike
            // terminal/view-camera) never cleared them — so a peer authorized only for FileTransfer
            // could inject input and capture the screen. Here input is Remote-only, and desktop
            // host mutation is Remote-only, and video observation/control is Remote-or-ViewCamera
            // (view-camera legitimately drives its own camera displays —
            // handle_switch_display/capture_displays have `view_camera` branches). The other message
            // families that a FileTransfer session uses (file transfer, chat, options) are
            // unaffected, so it keeps working. This is the allowlist-keyed-by-AuthConnType the
            // finding's own fix direction calls for; the per-handler capability checks below stay as
            // secondary defense.
            {
                let is_remote_input = matches!(
                    &msg.union,
                    Some(message::Union::MouseEvent(_))
                        | Some(message::Union::PointerDeviceEvent(_))
                        | Some(message::Union::KeyEvent(_))
                );
                // Remote-only host mutations (R-S19): reboot, privacy-mode screen blanking,
                // virtual-display topology, and physical display resolution. ViewCamera drives its
                // own camera subscriptions but cannot mutate the host display state whose finality is
                // serialized by Remote cleanup leases.
                let is_remote_control = match &msg.union {
                    Some(message::Union::Misc(m)) => matches!(
                        &m.union,
                        Some(misc::Union::RestartRemoteDevice(_))
                            | Some(misc::Union::TogglePrivacyMode(_))
                            | Some(misc::Union::ToggleVirtualDisplay(_))
                            | Some(misc::Union::ChangeResolution(_))
                            | Some(misc::Union::ChangeDisplayResolution(_))
                    ),
                    _ => false,
                };
                // Remote and ViewCamera are the only video sessions. This set is deliberately limited
                // to observation, camera/monitor selection, refresh, and per-viewer video feedback; it
                // contains no host display mutation.
                let is_desktop_capture = match &msg.union {
                    Some(message::Union::ScreenshotRequest(_)) => true,
                    Some(message::Union::Misc(m)) => matches!(
                        &m.union,
                        Some(misc::Union::SwitchDisplay(_))
                            | Some(misc::Union::CaptureDisplays(_))
                            | Some(misc::Union::RefreshVideo(_))
                            | Some(misc::Union::RefreshVideoDisplay(_))
                            | Some(misc::Union::NeedsKeyFrame(_))
                            | Some(misc::Union::AutoAdjustFps(_))
                            | Some(misc::Union::ClientRecordStatus(_))
                            // MessageQuery answers with make_display_changed_msg — display
                            // geometry/resolution, the same monitor metadata ViewCamera legitimately
                            // needs but a FileTransfer/Terminal/PortForward peer has no business reading.
                            | Some(misc::Union::MessageQuery(_))
                    ),
                    _ => false,
                };
                if ((is_remote_input || is_remote_control) && !self.is_authed_remote_conn())
                    || (is_desktop_capture
                        && !self.is_authed_remote_conn()
                        && !self.is_authed_view_camera_conn())
                {
                    return true;
                }
                // It was meant for what the screen showed before the network went. Nobody knows what
                // it would do now, and the window has said that it is not carried out.
                if is_remote_input
                    && self.latency_probe.peer_is_silent()
                    && crate::client::is_new_input(&msg)
                {
                    return true;
                }
            }
            match msg.union {
                #[allow(unused_mut)]
                Some(message::Union::MouseEvent(mut me)) => {
                    if self.is_authed_view_camera_conn() {
                        return true;
                    }
                    #[cfg(target_os = "android")]
                    {
                        if let Err(err) = validate_mouse_input(&me) {
                            log::warn!(
                                "Closing Android connection after invalid mouse input: {err}"
                            );
                            return false;
                        }
                        match call_main_service_pointer_input_for_generation(
                            self.android_server_generation,
                            self.inner.id(),
                            &mut self.peer_pointer,
                            "mouse",
                            me.mask,
                            me.x,
                            me.y,
                        ) {
                            Ok(true) => {}
                            Ok(false) => {
                                log::warn!(
                                    "Closing Android connection after input owner or queue refusal: conn_id={}",
                                    self.inner.id()
                                );
                                return false;
                            }
                            Err(err) => {
                                log::warn!(
                                    "Closing Android connection after input JNI failure: conn_id={} err={err}",
                                    self.inner.id()
                                );
                                return false;
                            }
                        }
                    }
                    #[cfg(not(any(target_os = "android", target_os = "ios")))]
                    if self.is_authed_remote_conn() && self.peer_keyboard_enabled() {
                        #[cfg(target_os = "macos")]
                        self.retina.on_mouse_event(&mut me, self.display_idx);
                        if let Err(err) = self.input_mouse(
                            me,
                            self.inner.id(),
                            self.lr.my_name.clone(),
                            self.peer_argb,
                            true,
                            self.show_my_cursor,
                        ) {
                            log::warn!(
                                "Closing connection after mouse input queue failure: ip={} conn_id={} err='{}'",
                                self.ip,
                                self.inner.id(),
                                err
                            );
                            return false;
                        }
                    } else if self.show_my_cursor {
                        #[cfg(target_os = "macos")]
                        self.retina.on_mouse_event(&mut me, self.display_idx);
                        if let Err(err) = self.input_mouse(
                            me,
                            self.inner.id(),
                            self.lr.my_name.clone(),
                            self.peer_argb,
                            false,
                            true,
                        ) {
                            log::warn!(
                                "Closing connection after cursor input queue failure: ip={} conn_id={} err='{}'",
                                self.ip,
                                self.inner.id(),
                                err
                            );
                            return false;
                        }
                    }
                    self.update_auto_disconnect_timer();
                }
                Some(message::Union::PointerDeviceEvent(pde)) => {
                    if self.is_authed_view_camera_conn() {
                        return true;
                    }
                    #[cfg(target_os = "android")]
                    {
                        if let Err(err) = validate_pointer_input(&pde) {
                            log::warn!(
                                "Closing Android connection after invalid pointer input: {err}"
                            );
                            return false;
                        }
                        let dispatch_result = match pde.union {
                            Some(pointer_device_event::Union::TouchEvent(touch)) => {
                                match touch.union {
                                    Some(touch_event::Union::PanStart(pan_start)) => {
                                        call_main_service_pointer_input_for_generation(
                                            self.android_server_generation,
                                            self.inner.id(),
                                            &mut self.peer_pointer,
                                            "touch",
                                            4,
                                            pan_start.x,
                                            pan_start.y,
                                        )
                                    }
                                    Some(touch_event::Union::PanUpdate(pan_update)) => {
                                        call_main_service_pointer_input_for_generation(
                                            self.android_server_generation,
                                            self.inner.id(),
                                            &mut self.peer_pointer,
                                            "touch",
                                            5,
                                            pan_update.x,
                                            pan_update.y,
                                        )
                                    }
                                    Some(touch_event::Union::PanEnd(pan_end)) => {
                                        call_main_service_pointer_input_for_generation(
                                            self.android_server_generation,
                                            self.inner.id(),
                                            &mut self.peer_pointer,
                                            "touch",
                                            6,
                                            pan_end.x,
                                            pan_end.y,
                                        )
                                    }
                                    _ => Ok(true),
                                }
                            }
                            _ => Ok(true),
                        };
                        match dispatch_result {
                            Ok(true) => {}
                            Ok(false) => {
                                log::warn!(
                                    "Closing Android connection after pointer owner or queue refusal: conn_id={}",
                                    self.inner.id()
                                );
                                return false;
                            }
                            Err(err) => {
                                log::warn!(
                                    "Closing Android connection after pointer JNI failure: conn_id={} err={err}",
                                    self.inner.id()
                                );
                                return false;
                            }
                        }
                    }
                    #[cfg(not(any(target_os = "android", target_os = "ios")))]
                    if self.is_authed_remote_conn() && self.peer_keyboard_enabled() {
                        if let Err(err) = self.input_pointer(pde, self.inner.id()) {
                            log::warn!(
                                "Closing connection after pointer input queue failure: ip={} conn_id={} err='{}'",
                                self.ip,
                                self.inner.id(),
                                err
                            );
                            return false;
                        }
                    }
                    self.update_auto_disconnect_timer();
                }
                #[cfg(any(target_os = "ios"))]
                Some(message::Union::KeyEvent(..)) => {}
                #[cfg(any(target_os = "android"))]
                Some(message::Union::KeyEvent(mut me)) => {
                    if self.is_authed_view_camera_conn() {
                        return true;
                    }
                    if let Err(err) = validate_key_input(&me) {
                        log::warn!(
                            "Closing Android connection after invalid raw keyboard input: {err}"
                        );
                        return false;
                    }
                    hold_modifiers(&mut self.pressed_modifiers, &mut me);

                    if let Err(err) = validate_key_input(&me) {
                        log::warn!(
                            "Closing Android connection after invalid keyboard input: {err}"
                        );
                        return false;
                    }

                    let encode_result = me.write_to_bytes();

                    match encode_result {
                        Ok(data) => {
                            let result = call_main_service_key_event_for_generation(
                                self.android_server_generation,
                                self.inner.id(),
                                &data,
                            );
                            match result {
                                Ok(true) => {}
                                Ok(false) => {
                                    log::warn!(
                                        "Closing Android connection after key owner or queue refusal: conn_id={}",
                                        self.inner.id()
                                    );
                                    return false;
                                }
                                Err(err) => {
                                    log::warn!(
                                        "Closing Android connection after key JNI failure: conn_id={} err={err}",
                                        self.inner.id()
                                    );
                                    return false;
                                }
                            }
                        }
                        Err(e) => {
                            log::debug!("encode key event fail: {}", e);
                        }
                    }
                }
                #[cfg(not(any(target_os = "android", target_os = "ios")))]
                Some(message::Union::KeyEvent(mut me)) => {
                    if self.is_authed_view_camera_conn() {
                        return true;
                    }
                    if self.is_authed_remote_conn() && self.peer_keyboard_enabled() {
                        a_text_goes_down(&mut me);
                        if SpecialKeyState::action(&me).is_some() {
                            if let Err(err) = self.input_special_key(me) {
                                log::warn!(
                                    "Closing connection after special-key input queue failure: ip={} conn_id={} err='{}'",
                                    self.ip,
                                    self.inner.id(),
                                    err
                                );
                                return false;
                            }
                            self.update_auto_disconnect_timer();
                            return true;
                        }
                        let key = match me.mode.enum_value() {
                            Ok(KeyboardMode::Map) => {
                                Some(crate::keyboard::keycode_to_rdev_key(me.chr()))
                            }
                            Ok(KeyboardMode::Translate) => {
                                if let Some(key_event::Union::Chr(code)) = me.union {
                                    Some(crate::keyboard::keycode_to_rdev_key(code & 0x0000FFFF))
                                } else {
                                    None
                                }
                            }
                            _ => None,
                        }
                        .filter(crate::keyboard::is_modifier);

                        // handle all down as press
                        // fix unexpected repeating key on remote linux, seems also fix abnormal alt/shift, which
                        // make sure all key are released
                        // https://github.com/rustdesk/rustdesk/issues/6793
                        let is_press = if cfg!(target_os = "linux") {
                            (me.press || me.down) && !(crate::is_modifier(&me) || key.is_some())
                        } else {
                            me.press
                        };

                        let input_result = if is_press {
                            match me.union {
                                Some(key_event::Union::Unicode(_))
                                | Some(key_event::Union::Seq(_)) => self.input_key(me, false),
                                _ => self.input_key(me, true),
                            }
                        } else {
                            self.input_key(me, false)
                        };
                        if let Err(err) = input_result {
                            log::warn!(
                                "Closing connection after keyboard input queue failure: ip={} conn_id={} err='{}'",
                                self.ip,
                                self.inner.id(),
                                err
                            );
                            return false;
                        }
                    }
                    self.update_auto_disconnect_timer();
                }
                #[cfg(target_os = "android")]
                Some(message::Union::ClipboardNews(news))
                    if news.kind.enum_value() == Ok(clipboard_news::Kind::Wanted) =>
                {
                    if self.is_authed_remote_conn() && self.can_sub_clipboard_service() {
                        crate::clipboard::android_host::look(news.age.as_ref());
                    }
                }
                #[cfg(not(any(target_os = "android", target_os = "ios")))]
                Some(message::Union::ClipboardNews(news))
                    if news.kind.enum_value() == Ok(clipboard_news::Kind::Wanted) =>
                {
                    self.answer_with_clip().await;
                }
                Some(message::Union::Clipboard(cb)) => {
                    // R-S19: the host clipboard is Remote-only. Only a Remote session keeps
                    // self.clipboard, and this sink also checks the type itself.
                    if self.clipboard && self.is_authed_remote_conn() {
                        #[cfg(target_os = "windows")]
                        self.drop_older_clips().await;
                        #[cfg(not(any(target_os = "android", target_os = "ios")))]
                        age::brings(self.announced_copy.take().unwrap_or_else(age::just_now));
                        #[cfg(not(any(target_os = "android", target_os = "ios")))]
                        self.clipboard_writes
                            .writer()
                            .update_controlled(vec![cb]);
                        #[cfg(target_os = "android")]
                        crate::clipboard::handle_msg_clipboard(cb);
                        #[cfg(target_os = "ios")]
                        {
                            let _ = cb;
                            log::warn!(
                                "refusing in-process mobile peer clipboard SET until a platform worker/service boundary exists"
                            );
                        }
                    }
                }
                Some(message::Union::MultiClipboards(_mcb)) => {
                    // R-S19: host clipboard-TEXT write is Remote-only (see the Clipboard arm above).
                    #[cfg(not(any(target_os = "android", target_os = "ios")))]
                    if self.clipboard && self.is_authed_remote_conn() {
                        #[cfg(target_os = "windows")]
                        self.drop_older_clips().await;
                        age::brings(self.announced_copy.take().unwrap_or_else(age::just_now));
                        self.clipboard_writes
                            .writer()
                            .update_controlled(_mcb.clipboards);
                    }
                    #[cfg(target_os = "android")]
                    if self.clipboard && self.is_authed_remote_conn() {
                        crate::clipboard::handle_msg_multi_clipboards(_mcb);
                    }
                    #[cfg(target_os = "ios")]
                    {
                        let _ = _mcb;
                        log::warn!(
                            "refusing in-process mobile peer multi-clipboard SET until a platform worker/service boundary exists"
                        );
                    }
                }
                #[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
                Some(message::Union::Cliprdr(clip)) => {
                    #[cfg(target_os = "windows")]
                    let is_allowed = self.is_authed_remote_conn() && self.clipboard && self.file;
                    // Without a manager nobody would answer.
                    #[cfg(target_os = "windows")]
                    let is_served = is_allowed && self.viewer_files.has_manager();
                    #[cfg(feature = "unix-file-copy-paste")]
                    let is_served = self.can_sub_file_clipboard_service()
                        && crate::is_support_file_copy_paste(&self.lr.version);
                    let clip = msg_2_clip(clip);
                    let refusal = match &clip {
                        Ok(clip) if !is_served => refusal_msg(clip),
                        Ok(_) => None,
                        Err(refusal) => refusal.clone(),
                    };
                    // The viewer pastes, and without an answer it waits for one.
                    if let Some(refusal) = refusal.filter(|_| self.is_authed_remote_conn()) {
                        allow_err!(self.send_clip(refusal).await);
                    }
                    if let Ok(clip) = clip {
                        if matches!(clip, clipboard::ClipboardFile::FormatList { .. })
                            && self.is_authed_remote_conn()
                            && self.clipboard_enabled()
                            && self.file_transfer_enabled()
                        {
                            // Newer than what the viewer has asked for. Files that still wait are replaced by these.
                            #[cfg(target_os = "windows")]
                            if std::mem::take(&mut self.looks_again) {
                                self.wants_clip = false;
                            }
                            age::brings(self.announced_copy.take().unwrap_or_else(age::just_now));
                            crate::clipboard::files_were_copied();
                        }
                        // R-S19: only a Remote session exchanges files with the Windows clipboard; the
                        // CM's replies go to no other type either. Do NOT add file_transfer_enabled here
                        // (that toggle can lag the first handshake message); the CM applies it to
                        // non-beginning messages.
                        #[cfg(target_os = "windows")]
                        if is_allowed {
                            self.viewer_files.viewer_says(&clip);
                        }
                        #[cfg(target_os = "windows")]
                        if is_served {
                            self.send_to_cm(ipc::Data::ClipboardFile(clip)).await;
                        }
                        // R-A2 / R-S16 policy parity: gate inbound clipboard-FILE processing on the SAME
                        // capability as the subscription (can_sub_file_clipboard_service = clipboard +
                        // file-transfer enabled, NOT one-way) — not merely the peer-reported version. The
                        // text-clipboard arms gate on `if self.clipboard`; this file-clipboard arm gated
                        // ONLY on the version, so a keyed peer could drive the cliprdr FUSE context +
                        // inject file:// URLs into the host clipboard even with file-transfer disabled
                        // (one-way-file-transfer=Y / enable-file-transfer=N). Close that asymmetry.
                        #[cfg(feature = "unix-file-copy-paste")]
                        if is_served {
                            let mut out_msgs = vec![];

                            #[cfg(target_os = "macos")]
                            if clipboard::platform::unix::macos::should_handle_msg(&clip) {
                                if let Err(e) = clipboard::ContextSend::make_sure_enabled() {
                                    log::error!("failed to restart clipboard context: {}", e);
                                } else {
                                    let _ =
                                        clipboard::ContextSend::proc(|context| -> ResultType<()> {
                                            context
                                                .server_clip_file(self.inner.id(), clip)
                                                .map_err(|e| e.into())
                                        });
                                }
                            } else {
                                out_msgs = unix_file_clip::serve_clip_messages(
                                    ClipboardSide::Host,
                                    clip,
                                    self.inner.id(),
                                );
                            }

                            #[cfg(not(target_os = "macos"))]
                            {
                                out_msgs = unix_file_clip::serve_clip_messages(
                                    ClipboardSide::Host,
                                    clip,
                                    self.inner.id(),
                                );
                            }

                            for msg in out_msgs.into_iter() {
                                if let Some(message::Union::Cliprdr(cliprdr)) = msg.union.as_ref() {
                                    if let Some(cliprdr::Union::Files(_)) = cliprdr.union.as_ref() {
                                        // Files announcement: not forwarded (egress removed).
                                        continue;
                                    }
                                }
                                allow_err!(self.send_clip(msg).await);
                            }
                        }
                    }
                }
                Some(message::Union::FileAction(fa)) => {
                    let handle_fa = self.file_transfer.is_some();
                    if handle_fa {
                        if self.delayed_read_dir.is_some() {
                            if let Some(file_action::Union::ReadDir(rd)) = fa.union {
                                self.delayed_read_dir = Some((rd.path, rd.include_hidden));
                            }
                            return true;
                        }
                        if crate::get_builtin_option(keys::OPTION_ONE_WAY_FILE_TRANSFER) == "Y" {
                            let mut job_id = None;
                            match &fa.union {
                                Some(file_action::Union::Send(s)) => {
                                    job_id = Some(s.id);
                                }
                                Some(file_action::Union::RemoveFile(rf)) => {
                                    job_id = Some(rf.id);
                                }
                                Some(file_action::Union::Rename(r)) => {
                                    job_id = Some(r.id);
                                }
                                Some(file_action::Union::Create(c)) => {
                                    job_id = Some(c.id);
                                }
                                Some(file_action::Union::RemoveDir(rd)) => {
                                    job_id = Some(rd.id);
                                }
                                _ => {}
                            }
                            if let Some(job_id) = job_id {
                                self.send(fs::new_error(job_id, "one-way-file-transfer-tip", 0))
                                    .await;
                                return true;
                            }
                        }
                        #[cfg(target_os = "android")]
                        if let Some(refusal) = phone_files::refuse(&fa) {
                            self.send(refusal).await;
                            return true;
                        }
                        match fa.union {
                            Some(file_action::Union::ReadEmptyDirs(rd)) => {
                                if let Err(error) =
                                    self.read_empty_dirs(&rd.path, rd.include_hidden).await
                                {
                                    self.send(fs::new_error(0, error, 0)).await;
                                }
                            }
                            Some(file_action::Union::ReadDir(rd)) => {
                                if let Err(error) =
                                    self.read_dir(&rd.path, rd.include_hidden).await
                                {
                                    self.send(fs::new_folder_error(rd.path, error)).await;
                                }
                            }
                            Some(file_action::Union::AllFiles(f)) => {
                                if crate::common::need_fs_cm_send_files() {
                                    let request_id = match self.reserve_cm_file_request(
                                        CmFileRequestAuthority::AllFiles {
                                            id: f.id,
                                            path: f.path.clone(),
                                        },
                                    ) {
                                        Ok(request_id) => request_id,
                                        Err(error) => {
                                            self.send(fs::new_error(f.id, error, -1)).await;
                                            return true;
                                        }
                                    };
                                    if let Err(error) = self.send_fs(ipc::FS::ReadAllFiles {
                                        path: f.path,
                                        id: f.id,
                                        include_hidden: f.include_hidden,
                                        piece: f.piece,
                                        conn_id: self.inner.id(),
                                        request_id,
                                    })
                                    .await
                                    {
                                        self.cm_file_requests.remove(&request_id);
                                        self.send(fs::new_error(f.id, error, -1)).await;
                                        return true;
                                    }
                                } else {
                                    let _metadata_scan_permit =
                                        match crate::ui_cm_interface::try_acquire_file_metadata_scan(
                                        ) {
                                            Ok(permit) => permit,
                                            Err(msg) => {
                                                self.send(fs::new_error(f.id, msg, -1)).await;
                                                return true;
                                            }
                                        };
                                    match fs::list_to_remove(f.id, f.path.clone(), f.include_hidden, f.piece) {
                                        Err(err) => {
                                            log::error!(
                                                "Failed to get recursive files for {}: {}",
                                                hbb_common::log_field(&f.path),
                                                err
                                            );
                                            self.send(fs::new_error(f.id, fs::explain(&err, fs::Task::Read), -1)).await;
                                        }
                                        Ok(list) => {
                                            self.send(fs::new_list(list)).await;
                                        }
                                    }
                                }
                            }
                            Some(file_action::Union::Send(s)) => {
                                // server to client
                                let id = s.id;
                                if s.file_num < 0 {
                                    self.send(fs::new_error(id, "invalid file number", s.file_num))
                                        .await;
                                    return true;
                                }
                                let path = s.path.clone();
                                let job_type = match JobType::try_from(s.file_type.value()) {
                                    Ok(job_type) => job_type,
                                    Err(error) => {
                                        self.send(fs::new_error(id, error, s.file_num)).await;
                                        return true;
                                    }
                                };
                                match job_type {
                                    JobType::Generic => {
                                        let od = can_enable_overwrite_detection(
                                            get_version_number(&self.lr.version),
                                        );
                                        if crate::common::need_fs_cm_send_files() {
                                            // Delegate file reading to CM on Windows
                                            let generation = match self.reserve_cm_read_job(
                                                id,
                                                path.clone(),
                                                s.file_num,
                                            ) {
                                                Ok(generation) => generation,
                                                Err(msg) => {
                                                    self.send(fs::new_error(id, msg, -1)).await;
                                                    return true;
                                                }
                                            };
                                            if let Some(job) = self.cm_read_jobs.get_mut(&id) {
                                                job.ahead = s.pieces && s.ahead;
                                            }
                                            if let Err(error) = self.send_fs(ipc::FS::ReadFile {
                                                path,
                                                id,
                                                file_num: s.file_num,
                                                include_hidden: s.include_hidden,
                                                conn_id: self.inner.id(),
                                                overwrite_detection: od,
                                                pieces: s.pieces.then(|| ipc::CmPieces {
                                                    for_windows: s.for_windows,
                                                    start_at: s.start_at.clone(),
                                                    ahead: s.ahead,
                                                }),
                                                generation,
                                            })
                                            .await
                                            {
                                                self.cm_read_jobs.remove(&id);
                                                self.send(fs::new_error(id, error, s.file_num))
                                                    .await;
                                                return true;
                                            }
                                        } else {
                                            // Handle file reading in Connection on non-Windows
                                            let pieces = s.pieces.then(|| fs::Pieces {
                                                styles: (PathStyle::LOCAL, PathStyle::new(s.for_windows)),
                                                start_at: s.start_at,
                                            });
                                            let source_path = PathBuf::from(&path);
                                            self.create_and_start_read_job(
                                                id,
                                                job_type,
                                                source_path,
                                                s.file_num,
                                                s.include_hidden,
                                                od,
                                                pieces,
                                                s.ahead,
                                            )
                                            .await;
                                        }
                                    }
                                }
                                self.file_transferred = true;
                            }
                            Some(file_action::Union::Receive(r)) => {
                                // client to server
                                // note: 1.1.10 introduced identical file detection, which breaks original logic of send/recv files
                                // whenever got send/recv request, check peer version to ensure old version of rustdesk
                                let od = can_enable_overwrite_detection(get_version_number(
                                    &self.lr.version,
                                ));
                                let generation = match self.reserve_write_job(r.id) {
                                    Ok(generation) => generation,
                                    Err(msg) => {
                                        self.send(fs::new_error(r.id, msg, r.file_num)).await;
                                        return true;
                                    }
                                };
                                if let Err(error) = self.send_fs(ipc::FS::NewWrite {
                                    path: r.path.clone(),
                                    id: r.id,
                                    file_num: r.file_num,
                                    files: cm_receive_files(r.files),
                                    piece: r.piece.into_option().map(Into::into),
                                    overwrite_detection: od,
                                    total_size: r.total_size,
                                    age: r.age,
                                    conn_id: self.inner.id(),
                                    generation,
                                })
                                .await
                                {
                                    self.cm_write_jobs.remove(&r.id);
                                    self.send(fs::new_error(r.id, error, r.file_num)).await;
                                    return true;
                                }
                                self.file_transferred = true;
                            }
                            Some(file_action::Union::RemoveDir(d)) => {
                                let operation = ipc::CmFileOperation::RemoveDirectory {
                                    path: d.path.clone(),
                                    recursive: d.recursive,
                                };
                                let request_id = match self.reserve_cm_file_request(
                                    CmFileRequestAuthority::Operation {
                                        id: d.id,
                                        file_num: 0,
                                        operation,
                                    },
                                ) {
                                    Ok(request_id) => request_id,
                                    Err(error) => {
                                        self.send(fs::new_error(d.id, error, 0)).await;
                                        return true;
                                    }
                                };
                                if let Err(error) = self.send_fs(ipc::FS::RemoveDir {
                                    path: d.path.clone(),
                                    id: d.id,
                                    recursive: d.recursive,
                                    request_id,
                                })
                                .await
                                {
                                    self.cm_file_requests.remove(&request_id);
                                    self.send(fs::new_error(d.id, error, 0)).await;
                                    return true;
                                }
                                self.file_remove_log_control.on_remove_dir(d);
                            }
                            Some(file_action::Union::RemoveFile(f)) => {
                                let operation = ipc::CmFileOperation::RemoveFile {
                                    path: f.path.clone(),
                                };
                                let request_id = match self.reserve_cm_file_request(
                                    CmFileRequestAuthority::Operation {
                                        id: f.id,
                                        file_num: f.file_num,
                                        operation,
                                    },
                                ) {
                                    Ok(request_id) => request_id,
                                    Err(error) => {
                                        self.send(fs::new_error(f.id, error, f.file_num)).await;
                                        return true;
                                    }
                                };
                                if let Err(error) = self.send_fs(ipc::FS::RemoveFile {
                                    path: f.path.clone(),
                                    id: f.id,
                                    file_num: f.file_num,
                                    request_id,
                                })
                                .await
                                {
                                    self.cm_file_requests.remove(&request_id);
                                    self.send(fs::new_error(f.id, error, f.file_num)).await;
                                    return true;
                                }
                                self.file_remove_log_control.on_remove_file(f);
                            }
                            Some(file_action::Union::Create(c)) => {
                                let operation = ipc::CmFileOperation::CreateDirectory {
                                    path: c.path.clone(),
                                };
                                let request_id = match self.reserve_cm_file_request(
                                    CmFileRequestAuthority::Operation {
                                        id: c.id,
                                        file_num: 0,
                                        operation,
                                    },
                                ) {
                                    Ok(request_id) => request_id,
                                    Err(error) => {
                                        self.send(fs::new_error(c.id, error, 0)).await;
                                        return true;
                                    }
                                };
                                if let Err(error) = self.send_fs(ipc::FS::CreateDir {
                                    path: c.path.clone(),
                                    id: c.id,
                                    request_id,
                                })
                                .await
                                {
                                    self.cm_file_requests.remove(&request_id);
                                    self.send(fs::new_error(c.id, error, 0)).await;
                                    return true;
                                }
                                self.send_to_cm(ipc::Data::FileTransferLog((
                                    "create_dir".to_string(),
                                    serde_json::to_string(&FileActionLog {
                                        id: c.id,
                                        conn_id: self.inner.id(),
                                        path: c.path,
                                        dir: true,
                                    })
                                    .unwrap_or_default(),
                                )))
                                .await;
                            }
                            Some(file_action::Union::Cancel(c)) => {
                                self.file_confirmations.cancel(c.id);
                                if let Some(generation) =
                                    self.begin_cm_write_cancellation(c.id)
                                {
                                    if let Err(error) = self.cancel_manager_write(c.id, generation).await {
                                        self.cm_write_jobs.remove(&c.id);
                                        log::warn!(
                                            "Failed to cancel CM write job {}: {}",
                                            c.id,
                                            error
                                        );
                                    }
                                }
                                self.cancel_manager_read(c.id).await;
                                if let Some(job) = fs::remove_job(c.id, &mut self.read_jobs) {
                                    self.send_to_cm(ipc::Data::FileTransferLog((
                                        "transfer".to_string(),
                                        fs::serialize_transfer_job(&job, false, true, ""),
                                    )))
                                    .await;
                                }
                            }
                            Some(file_action::Union::SendConfirm(r)) => {
                                let confirmation = match r.union.as_ref()
                                    .map(ipc::CmFileConfirmation::try_from)
                                    .transpose()
                                {
                                    Ok(confirmation) => confirmation,
                                    Err(error) => {
                                        self.send(fs::new_error(r.id, error, r.file_num)).await;
                                        return true;
                                    }
                                };
                                if self.file_confirmations.contains(r.id) {
                                    self.file_confirmations.cancel(r.id);
                                    self.send(fs::new_error(r.id,
                                        "file confirmation is already pending", r.file_num)).await;
                                } else if self.read_jobs.iter().any(|job| job.id() == r.id) {
                                    let (id, file_num) = (r.id, r.file_num);
                                    if let Err(error) = self.file_confirmations.start(&mut self.read_jobs, r) {
                                        let _ = fs::remove_job(id, &mut self.read_jobs);
                                        self.send(fs::new_error(id, error, file_num)).await;
                                    }
                                } else if let Some(generation) =
                                    self.consume_cm_read_confirmation(r.id, r.file_num, r.skip())
                                {
                                    if let Err(error) = self.send_fs(ipc::FS::SendConfirmForRead {
                                        id: r.id,
                                        file_num: r.file_num,
                                        confirmation,
                                        conn_id: self.inner.id(),
                                        generation,
                                    })
                                    .await
                                    {
                                        self.cm_read_jobs.remove(&r.id);
                                        self.send(fs::new_error(r.id, error, r.file_num)).await;
                                    }
                                } else if self.cm_read_jobs.contains_key(&r.id) {
                                    return true;
                                } else if let Some(generation) =
                                    self.consume_cm_write_confirmation(r.id, r.file_num)
                                {
                                    if let Err(error) = self.send_fs(ipc::FS::SendConfirm {
                                        id: r.id,
                                        file_num: r.file_num,
                                        confirmation,
                                        conn_id: self.inner.id(),
                                        generation,
                                    })
                                    .await
                                    {
                                        self.cm_write_jobs.remove(&r.id);
                                        self.send(fs::new_error(r.id, error, r.file_num)).await;
                                    }
                                }
                            }
                            Some(file_action::Union::AheadAnswers(answers)) => {
                                let id = answers.id;
                                if self.file_confirmations.contains(id) {
                                    self.file_confirmations.cancel(id);
                                    self.send(fs::new_error(id, "file confirmation is already pending", -1)).await;
                                } else if let Some(job) = fs::get_job(id, &mut self.read_jobs) {
                                    if let Err(error) = job.take_answers_ahead(&answers) {
                                        let file_num = job.file_num();
                                        fs::remove_job(id, &mut self.read_jobs);
                                        self.send(fs::new_error(id, error, file_num)).await;
                                    }
                                } else if let Some(generation) = self.cm_read_jobs.get(&id).map(|job| job.generation) {
                                    let answers = ipc::FS::ReadAheadAnswers {
                                        id,
                                        conn_id: self.inner.id(),
                                        generation,
                                        // One more than allowed is enough to be refused.
                                        answers: answers.answers.iter().map(|answer| answer.value())
                                            .take(fs::MAX_FILES_AHEAD + 1).collect(),
                                        files: answers.files.into_iter().take(fs::MAX_FILES_AHEAD + 1).collect(),
                                    };
                                    if let Err(error) = self.send_fs(answers).await {
                                        self.cm_read_jobs.remove(&id);
                                        self.send(fs::new_error(id, error, -1)).await;
                                    }
                                }
                            }
                            Some(file_action::Union::Rename(r)) => {
                                let operation = ipc::CmFileOperation::Rename {
                                    path: r.path.clone(),
                                    new_name: r.new_name.clone(),
                                };
                                let request_id = match self.reserve_cm_file_request(
                                    CmFileRequestAuthority::Operation {
                                        id: r.id,
                                        file_num: 0,
                                        operation,
                                    },
                                ) {
                                    Ok(request_id) => request_id,
                                    Err(error) => {
                                        self.send(fs::new_error(r.id, error, 0)).await;
                                        return true;
                                    }
                                };
                                if let Err(error) = self.send_fs(ipc::FS::Rename {
                                    id: r.id,
                                    path: r.path.clone(),
                                    new_name: r.new_name.clone(),
                                    request_id,
                                })
                                .await
                                {
                                    self.cm_file_requests.remove(&request_id);
                                    self.send(fs::new_error(r.id, error, 0)).await;
                                    return true;
                                }
                                self.send_to_cm(ipc::Data::FileTransferLog((
                                    "rename".to_string(),
                                    serde_json::to_string(&FileRenameLog {
                                        conn_id: self.inner.id(),
                                        path: r.path,
                                        new_name: r.new_name,
                                    })
                                    .unwrap_or_default(),
                                )))
                                .await;
                            }
                            _ => {}
                        }
                    }
                }
                Some(message::Union::FileResponse(fr)) => match fr.union {
                    Some(file_response::Union::Block(block)) => {
                        let generation = match self.active_cm_write_generation(block.id, "Block") {
                            Some(generation) => generation,
                            None => return true,
                        };
                        if let Err(error) = self.send_fs(ipc::FS::WriteBlock {
                            id: block.id,
                            file_num: block.file_num,
                            conn_id: self.inner.id(),
                            data: block.data,
                            compressed: block.compressed,
                            generation,
                        })
                        .await
                        {
                            self.cm_write_jobs.remove(&block.id);
                            self.send(fs::new_error(block.id, error, block.file_num))
                                .await;
                        }
                    }
                    Some(file_response::Union::Ahead(ahead)) => {
                        let Some(generation) = self.active_cm_write_generation(ahead.id, "Ahead") else {
                            return true;
                        };
                        // One more than allowed is enough to be refused.
                        let files = &ahead.files[..ahead.files.len().min(fs::MAX_FILES_AHEAD + 1)];
                        let asked = ipc::FS::WriteAhead {
                            id: ahead.id,
                            conn_id: self.inner.id(),
                            generation,
                            files: ipc::cm_files_ahead(files),
                            overwrite: ahead.overwrite,
                            resumes: ahead.resumes,
                        };
                        if let Err(error) = self.send_fs(asked).await {
                            self.cm_write_jobs.remove(&ahead.id);
                            self.send(fs::new_error(ahead.id, error, -1)).await;
                        }
                    }
                    Some(file_response::Union::Bundle(bundle)) => {
                        let Some(generation) = self.active_cm_write_generation(bundle.id, "Bundle") else {
                            return true;
                        };
                        let id = bundle.id;
                        let files = ipc::FS::WriteBundle {
                            id,
                            conn_id: self.inner.id(),
                            generation,
                            files: bundle.files.into_iter().take(fs::MAX_FILES_AHEAD + 1).collect(),
                            sizes: bundle.sizes.into_iter().take(fs::MAX_FILES_AHEAD + 1).collect(),
                            data: bundle.data,
                            compressed: bundle.compressed,
                        };
                        if let Err(error) = self.send_fs(files).await {
                            self.cm_write_jobs.remove(&id);
                            self.send(fs::new_error(id, error, -1)).await;
                        }
                    }
                    Some(file_response::Union::Done(d)) => {
                        let generation = match self
                            .begin_cm_write_finalization(d.id, d.file_num, None, "Done")
                        {
                            Some(generation) => generation,
                            None => return true,
                        };
                        if let Err(error) = self.send_fs(ipc::FS::WriteDone {
                            id: d.id,
                            file_num: d.file_num,
                            conn_id: self.inner.id(),
                            generation,
                        })
                        .await
                        {
                            self.cm_write_jobs.remove(&d.id);
                            self.send(fs::new_error(d.id, error, d.file_num)).await;
                        }
                    }
                    Some(file_response::Union::Digest(d)) => {
                        let generation = match self.active_cm_write_generation(d.id, "Digest") {
                            Some(generation) => generation,
                            None => return true,
                        };
                        let request_id = match self.next_cm_file_authority() {
                            Ok(request_id) => request_id,
                            Err(error) => {
                                self.send(fs::new_error(d.id, error, d.file_num)).await;
                                return true;
                            }
                        };
                        let Some(authority) = self.cm_write_jobs.get_mut(&d.id) else {
                            return true;
                        };
                        if authority.generation != generation
                            || !matches!(authority.phase, CmWritePhase::Active)
                        {
                            return true;
                        }
                        authority.phase = CmWritePhase::CheckingDigest {
                            request_id,
                            file_num: d.file_num,
                        };
                        if let Err(error) = self
                            .send_fs(ipc::FS::CheckDigest {
                            id: d.id,
                            file_num: d.file_num,
                            conn_id: self.inner.id(),
                            file_size: d.file_size,
                            last_modified: d.last_modified,
                            is_upload: true,
                            is_resume: d.is_resume,
                            generation,
                            request_id,
                        })
                            .await
                        {
                            self.cm_write_jobs.remove(&d.id);
                            self.send(fs::new_error(d.id, error, d.file_num)).await;
                        }
                    }
                    Some(file_response::Union::Dir(list)) => {
                        let Some(generation) = self.active_cm_write_generation(list.id, "Dir") else {
                            return true;
                        };
                        if let Err(error) = self.send_fs(ipc::FS::WriteList {
                            id: list.id,
                            files: cm_receive_files(list.entries),
                            piece: list.piece.into_option().map(Into::into),
                            conn_id: self.inner.id(),
                            generation,
                        })
                        .await
                        {
                            self.cm_write_jobs.remove(&list.id);
                            self.send(fs::new_error(list.id, error, -1)).await;
                        }
                    }
                    Some(file_response::Union::Error(e)) if e.transfer_continues => {
                        let Some(generation) = self.active_cm_write_generation(e.id, "Error") else {
                            return true;
                        };
                        if let Err(error) = self.send_fs(ipc::FS::SkipWrite {
                            id: e.id,
                            file_num: e.file_num,
                            conn_id: self.inner.id(),
                            reason: e.error,
                            generation,
                        })
                        .await
                        {
                            self.cm_write_jobs.remove(&e.id);
                            self.send(fs::new_error(e.id, error, e.file_num)).await;
                        }
                    }
                    Some(file_response::Union::Error(e)) => {
                        if self.file_confirmations.cancel(e.id) {
                            return true;
                        }
                        let peer_error = if e.error.len() <= MAX_CM_FILE_ERROR_BYTES {
                            e.error
                        } else {
                            "peer file transfer error exceeded limit".to_owned()
                        };
                        let generation = match self.begin_cm_write_finalization(
                            e.id,
                            e.file_num,
                            Some(peer_error.clone()),
                            "Error",
                        ) {
                            Some(generation) => generation,
                            None => return true,
                        };
                        if let Err(error) = self
                            .send_fs(ipc::FS::WriteError {
                            id: e.id,
                            file_num: e.file_num,
                            conn_id: self.inner.id(),
                            err: peer_error,
                            generation,
                        })
                            .await
                        {
                            self.cm_write_jobs.remove(&e.id);
                            self.send(fs::new_error(e.id, error, e.file_num)).await;
                        }
                    }
                    _ => {}
                },
                Some(message::Union::Misc(misc)) => match misc.union {
                    Some(misc::Union::SwitchDisplay(s)) => {
                        if !self.handle_switch_display(s).await {
                            return false;
                        }
                    }
                    Some(misc::Union::CaptureDisplays(displays)) => {
                        if !capture_display_has_exactly_one_operation(&displays) {
                            self.note_display_control_reject(format_args!(
                                "capture display message must have exactly one non-empty operation"
                            ));
                            return false;
                        }
                        if !self.validate_peer_display_indexes_syntax(&displays.add, "capture add")
                            || !self
                                .validate_peer_display_indexes_syntax(&displays.sub, "capture sub")
                            || !self
                                .validate_peer_display_indexes_syntax(&displays.set, "capture set")
                        {
                            return false;
                        }
                        let Some(add) =
                            self.validate_peer_display_indexes(&displays.add, "capture add")
                        else {
                            return false;
                        };
                        let Some(sub) =
                            self.validate_peer_display_indexes(&displays.sub, "capture sub")
                        else {
                            return false;
                        };
                        let Some(set) =
                            self.validate_peer_display_indexes(&displays.set, "capture set")
                        else {
                            return false;
                        };
                        if !self.capture_displays(&add, &sub, &set).await {
                            return false;
                        }
                    }
                    #[cfg(windows)]
                    Some(misc::Union::ToggleVirtualDisplay(t)) => {
                        self.toggle_virtual_display(t).await;
                    }
                    Some(misc::Union::TogglePrivacyMode(t)) => {
                        self.toggle_privacy_mode(t).await;
                    }
                    #[cfg(target_os = "android")]
                    Some(misc::Union::ChatMessage(_)) if crate::before_unlock::is_active() => {
                        self.explain_nobody_is_there("Chat").await;
                    }
                    Some(misc::Union::ChatMessage(c)) => {
                        if let Some(text) = self.peer_text_gate.admit_chat(c.text) {
                            self.send_to_cm(ipc::Data::ChatMessage { text }).await;
                            self.chat_unanswered = true;
                        }
                        self.update_auto_disconnect_timer();
                    }
                    Some(misc::Union::Option(o)) => {
                        if let Err(err) = self.update_options(&o).await {
                            log::warn!(
                                "Closing connection after option authority failure: ip={} conn_id={} err='{}'",
                                self.ip,
                                self.inner.id(),
                                err
                            );
                            return false;
                        }
                    }
                    Some(misc::Union::RefreshVideo(r)) => {
                        if r {
                            // Refresh every display this session is watching.
                            // Compatibility with old versions and sciter(remote).
                            if !self.request_video_refresh(None) {
                                return false;
                            }
                        }
                        self.update_auto_disconnect_timer();
                    }
                    Some(misc::Union::RefreshVideoDisplay(display)) => {
                        let Some(display) =
                            self.validate_peer_display_index(display, "refresh video display")
                        else {
                            return false;
                        };
                        if !self.request_video_refresh(Some(display)) {
                            return false;
                        }
                        self.update_auto_disconnect_timer();
                    }
                    // The viewer asks by itself, so this is no sign of its user (`update_auto_disconnect_timer`).
                    Some(misc::Union::NeedsKeyFrame(display)) => {
                        let Some(display) = self.validate_peer_display_index(display, "key frame display") else {
                            return false;
                        };
                        if !self.give_key_frame(display) {
                            return false;
                        }
                    }
                    Some(misc::Union::RestartRemoteDevice(_)) => {
                        #[cfg(not(any(target_os = "android", target_os = "ios")))]
                        if self.restart {
                            self.restart_computer();
                        }
                    }
                    Some(misc::Union::AudioFormat(format)) => {
                        // R-S19: peer->host audio playback is voice-call only. The input lease is
                        // installed (for Remote AND ViewCamera) exactly when the operator accepts a voice
                        // call, and the honest client streams AudioFormat only after that accept — so
                        // this gate admits both legitimate voice flows while refusing stray host-audio
                        // playback from any session outside an accepted call.
                        if !self.disable_audio && self.voice_call_input.is_some() {
                            if !native_opus_format_within_limit(format.sample_rate, format.channels)
                            {
                                log::warn!(
                                    "dropping unsupported Opus format before controlled audio thread setup: sample_rate={}, channels={}",
                                    format.sample_rate,
                                    format.channels
                                );
                            } else {
                                match native_opus_format_admission(
                                    self.controlled_audio.as_ref().map(|audio| audio.format),
                                    format.sample_rate,
                                    format.channels,
                                ) {
                                    NativeOpusFormatAdmission::AcceptFirst => {
                                        let mut decoder = start_audio_thread();
                                        let format_key = native_opus_format_key(
                                            format.sample_rate,
                                            format.channels,
                                        );
                                        match decoder.admit_format(format) {
                                            AudioFormatAdmission::Queued => {
                                                self.controlled_audio = Some(ControlledAudioThread {
                                                    format: format_key,
                                                    decoder,
                                                });
                                            }
                                            AudioFormatAdmission::Duplicate
                                            | AudioFormatAdmission::Changed
                                            | AudioFormatAdmission::Unsupported
                                            | AudioFormatAdmission::Closed => {
                                                log::error!(
                                                    "fresh controlled audio decoder refused its first validated format"
                                                );
                                                decoder.stop().await;
                                            }
                                        }
                                    }
                                    NativeOpusFormatAdmission::Duplicate => {
                                        log::debug!(
                                            "dropping repeated peer Opus format without recreating controlled audio thread"
                                        );
                                    }
                                    NativeOpusFormatAdmission::Changed => {
                                        log::warn!(
                                            "dropping peer Opus format change after controlled audio setup: sample_rate={}, channels={}",
                                            format.sample_rate,
                                            format.channels
                                        );
                                    }
                                }
                            }
                        }
                    }
                    #[cfg(not(any(target_os = "android", target_os = "ios")))]
                    Some(misc::Union::ChangeResolution(r)) => self.change_resolution(None, &r).await,
                    #[cfg(not(any(target_os = "android", target_os = "ios")))]
                    Some(misc::Union::ChangeDisplayResolution(dr)) => {
                        self.change_resolution(Some(dr.display), &dr.resolution).await
                    }
                    Some(misc::Union::AutoAdjustFps(fps)) => {
                        if let Some(video) = self.video_peer() {
                            video.update_qos(|qos, id| qos.user_auto_adjust_fps(id, fps));
                        }
                    }
                    Some(misc::Union::ClientRecordStatus(status)) => {
                        if let Some(video) = self.video_peer_mut() {
                            video.set_recording(status, Instant::now());
                        }
                    }
                    #[cfg(windows)]
                    Some(misc::Union::SelectedSid(sid)) => {
                        if let Some(current_process_sid) =
                            crate::platform::get_current_process_session_id()
                        {
                            let sessions = crate::platform::get_available_sessions(false);
                            if crate::platform::is_installed()
                                && crate::platform::is_share_rdp()
                                && current_process_sid != sid
                                && sessions.iter().any(|e| e.sid == sid)
                            {
                                if self.is_authed_remote_conn() && raii::AuthedConnID::conn_count() == 1 {
                                    // The service ends this process to serve the other session, and the
                                    // viewer comes back by itself. Until then it sees this one.
                                    crate::platform::windows::ask_for_session(sid);
                                } else if self.file_transfer.is_some() || self.terminal {
                                    self.explain_session_stays().await;
                                } else {
                                    self.session_stays.want();
                                }
                            }
                            if self.file_transfer.is_some() {
                                if let Some((dir, show_hidden)) = self.delayed_read_dir.take() {
                                    if let Err(error) = self.read_dir(&dir, show_hidden).await {
                                        self.send(fs::new_error(0, error, 0)).await;
                                    }
                                }
                            } else if self.view_camera {
                                self.try_sub_camera_displays();
                            } else if !self.terminal {
                                self.begin_monitor_services().await;
                            }
                        }
                    }
                    Some(misc::Union::MessageQuery(mq)) => {
                        let Some(display) = self.validate_peer_display_index(
                            mq.switch_display,
                            "message query switch display",
                        ) else {
                            return true;
                        };
                        if let Some(msg_out) = video_service::make_display_changed_msg(
                            display,
                            None,
                            self.video_source(),
                            #[cfg(target_os = "linux")]
                            self.camera_catalog.as_ref(),
                        ) {
                            self.send(msg_out).await;
                        }
                    }
                    _ => {}
                },
                Some(message::Union::AudioFrame(frame)) => {
                    // R-S19: peer->host audio frames are voice-call only. The voice authority is
                    // cleared before controlled_audio admission closes and its exact decoder joins.
                    if !self.disable_audio && self.voice_call_input.is_some() {
                        if let Some(audio) = &self.controlled_audio {
                            match audio.decoder.admit_frame(frame) {
                                AudioFrameAdmission::Queued => {}
                                AudioFrameAdmission::ReplacedOldest => {
                                    log::debug!(
                                        "controlled audio mailbox retired its oldest queued frame"
                                    );
                                }
                                AudioFrameAdmission::AwaitingFormat => {
                                    log::error!(
                                        "controlled audio decoder lost its admitted format"
                                    );
                                }
                                AudioFrameAdmission::Oversized => {
                                    log::warn!("controlled audio mailbox refused an oversized packet");
                                }
                                AudioFrameAdmission::Closed => {
                                    log::warn!(
                                        "controlled audio decoder is closed; dropping peer audio frame"
                                    );
                                }
                                AudioFrameAdmission::ResourceUnavailable => {
                                    log::error!("controlled audio mailbox could not reserve frame storage; admission closed");
                                }
                            }
                        } else {
                            log::warn!(
                                "Processing audio frame without the voice call audio decoder."
                            );
                        }
                    }
                }
                Some(message::Union::VoiceCallRequest(request)) => {
                    if request.is_connect {
                        #[cfg(target_os = "android")]
                        if crate::before_unlock::is_active() {
                            self.explain_nobody_is_there("Voice call").await;
                            let refusal = new_voice_call_response(request.req_timestamp, false);
                            self.send(refusal).await;
                            return true;
                        }
                        if !self.can_drive_voice_call() {
                            return true;
                        }
                        let Some(request_id) =
                            NonZeroI64::new(request.req_timestamp).filter(|id| id.get() > 0)
                        else {
                            log::debug!("Ignored voice-call request with a nonpositive ID");
                            return true;
                        };
                        if self.voice_call_input.is_some()
                            || self.voice_call_request_timestamp.is_some()
                        {
                            log::warn!(
                                "dropping overlapping voice-call request before owner replacement"
                            );
                            return true;
                        }
                        let Some(call_id) = self.voice_call_generation.checked_add(1)
                            .filter(|id| *id > 0)
                        else {
                            log::error!("Controlled voice-call identity exhausted");
                            return true;
                        };
                        self.voice_call_generation = call_id;
                        self.voice_call_id = call_id;
                        self.voice_call_request_timestamp = Some(request_id);
                        if !self.send_to_cm(Data::VoiceCallEvent(
                            ipc::CmVoiceCallEvent::Incoming { call_id },
                        )).await {
                            self.voice_call_request_timestamp = None;
                            self.voice_call_id = 0;
                            self.on_close("connection-manager voice request publication failed", false)
                                .await;
                            return false;
                        }
                    } else {
                        self.close_voice_call().await;
                    }
                }
                Some(message::Union::VoiceCallResponse(_response)) => {
                    // TODO: Maybe we can do a voice call from cm directly.
                }
                Some(message::Union::ScreenshotRequest(request)) => {
                    if let Some(tx) = self.inner.tx.clone() {
                        if !crate::peer_text::is_bounded_peer_screenshot_request_id(&request.sid) {
                            log::warn!(
                                "dropping screenshot request with an invalid request id from conn_id={}",
                                self.inner.id()
                            );
                            return true;
                        }
                        let Some(display) =
                            self.validate_peer_display_index(request.display, "screenshot request")
                        else {
                            return true;
                        };
                        // R-S11ef/R-S19: the exact connection/channel owns the request and its
                        // source selects the only capture loop allowed to fulfill it.
                        if crate::video_service::set_take_screenshot(
                            self.inner.id(),
                            self.video_source(),
                            display,
                            request.sid.clone(),
                            tx,
                        ) {
                            if !self.request_video_refresh(Some(display)) {
                                return false;
                            }
                        }
                    }
                }
                Some(message::Union::TerminalAction(action)) => {
                    // R-X8/R-D8: the handler stays compiled into the one binary (§14) and is gated
                    // by platform. On the desktop box the terminal is GRANTED (enable-terminal=Y,
                    // full access — the one mode), so an authorized Terminal session sets
                    // self.terminal and a terminal service lease (the service user's shell,
                    // no second credential, R-X14/R-S18) and handle_terminal_action drives the
                    // owner's PTY. It fails closed if no Terminal service lease was authorized.
                    #[cfg(not(any(target_os = "android", target_os = "ios")))]
                    if let Err(err) = self.handle_terminal_action(action).await {
                        log::warn!(
                            "Closing terminal connection after authority failure: ip={} conn_id={} err='{}'",
                            self.ip,
                            self.inner.id(),
                            err
                        );
                        return false;
                    }
                    #[cfg(any(target_os = "android", target_os = "ios"))]
                    {
                        // Terminal is unsupported on mobile — a TerminalAction is ignored.
                        let _ = action;
                        log::warn!(
                            "Terminal action ignored — terminal not available on this build"
                        );
                    }
                }
                _ => {}
            }
        }
        true
    }

    #[cfg(target_os = "windows")]
    fn is_before_logon() -> bool {
        crate::platform::is_prelogin()
    }

    #[cfg(target_os = "macos")]
    fn is_before_logon() -> bool {
        // The user of this process cannot change under the check, but the console user can.
        crate::platform::is_root() || crate::platform::is_prelogin()
    }

    #[cfg(target_os = "linux")]
    fn select_terminal_launch_authority(
        &self,
    ) -> ResultType<terminal_service::TerminalLaunchAuthority> {
        Ok(terminal_service::process_owner_launch_authority())
    }

    #[cfg(target_os = "macos")]
    fn select_terminal_launch_authority(
        &self,
    ) -> ResultType<terminal_service::TerminalLaunchAuthority> {
        if Self::is_before_logon() {
            bail!("no user is logged in whose terminal this could be");
        }
        Ok(terminal_service::process_owner_launch_authority())
    }

    #[cfg(target_os = "windows")]
    fn select_terminal_launch_authority(
        &mut self,
    ) -> ResultType<terminal_service::TerminalLaunchAuthority> {
        match windows_terminal_process_authority(
            crate::common::is_service_owned_server_process(),
            crate::platform::is_root(),
        ) {
            Ok(WindowsTerminalProcessAuthority::ProcessOwner) => {
                Ok(terminal_service::process_owner_launch_authority())
            }
            Ok(WindowsTerminalProcessAuthority::ActiveSessionUser) => {
                self.windows_service_session_launch_authority()
            }
            Err(message) => bail!(message),
        }
    }

    #[cfg(target_os = "windows")]
    fn windows_service_session_launch_authority(
        &mut self,
    ) -> ResultType<terminal_service::TerminalLaunchAuthority> {
        let session_id = crate::platform::get_current_process_session_id().ok_or_else(|| {
            hbb_common::anyhow::anyhow!("Failed to get server process session ID")
        })?;
        if session_id == 0 {
            bail!("Service-owned terminal server is not in a user session");
        }
        use crate::platform::SessionRights;
        if self.wants_administrator {
            let authority = self.administrator.clone().and_then(|_| {
                terminal_service::windows_session_launch_authority(session_id, SessionRights::Administrator)
                    .map_err(|err| err.to_string())
            });
            match authority {
                Ok(authority) => {
                    self.administrator = Ok(());
                    return Ok(authority);
                }
                Err(reason) => self.administrator = Err(reason),
            }
        }
        terminal_service::windows_session_launch_authority(session_id, SessionRights::User)
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    async fn prepare_terminal_authority_for_authorization(&mut self) -> Option<bool> {
        if !self.terminal || self.terminal_service_lease.is_some() {
            return None;
        }
        // R-X8: terminal authorization is SessionUser-only — the terminal runs as the
        // service/session user (one PAKE password -> that user's shell, R-F1). The OS
        // second-credential mode (peer os_login username/password -> LogonUserW -> admin
        // check) and its rate-limit + concurrency machinery are excised; CPace's
        // GUESS_FAILURES (R-P14c) is the sole online-guess limiter.
        if let Err(err) = self.prepare_terminal_service() {
            log::warn!(
                "Terminal service authorization failed: ip={} conn_id={} err='{}'",
                self.ip,
                self.inner.id(),
                err
            );
            if terminal_service::is_attached(&self.terminal_service_id) {
                self.ask_to_retry(session_place::EARLIER_SESSION).await;
                return Some(false);
            }
            self.send_login_error("Failed to establish terminal authority.")
                .await;
            sleep(1.).await;
            return Some(false);
        }
        None
    }

    #[cfg(any(target_os = "android", target_os = "ios"))]
    async fn prepare_terminal_authority_for_authorization(&mut self) -> Option<bool> {
        None
    }

    // R-T15(b) / R-S10 / R-X8: the entire inherited connection-level failure limiter — the
    // LOGIN_FAILURES map + its IPv6-prefix helpers AND the check_failure / update_failure_with_scope
    // shims — is EXCISED. The legacy unkeyed/salted-hash login is gone (R-A1 refuses unkeyed streams
    // before Connection::start; R-S2/R-S6 collapsed the password proof into CPace), and R-X8 removed
    // the last consumer (the terminal OS-credential scope). The sole live online-guess limiter is now
    // the bounded, decaying, per-v4-source GUESS_FAILURES in cpace.rs (R-P14c).

    fn video_peer(&self) -> Option<&VideoPeer> {
        self.authed_conn_id
            .as_ref()
            .and_then(raii::AuthedConnID::video_peer)
    }

    fn video_peer_mut(&mut self) -> Option<&mut VideoPeer> {
        self.authed_conn_id
            .as_mut()
            .and_then(raii::AuthedConnID::video_peer_mut)
    }

    /// Without access to all files a phone shows only a part of them, and folders look empty.
    #[cfg(target_os = "android")]
    async fn explain_limited_file_access(&mut self) {
        match call_main_service_has_file_access_for_generation(self.android_server_generation) {
            Ok(true) => return,
            Ok(false) => {}
            Err(err) => {
                log::error!("Cannot ask for the file access of this phone: {err}");
                return;
            }
        }
        let mut msg_out = Message::new();
        msg_out.set_message_box(MessageBox {
            msgtype: "nook-nocancel-hasclose".to_owned(),
            title: "Transfer file".to_owned(),
            text: "The phone shows only a part of its files, because RustDesk may not access all of \
                   them. You can still send files to folders such as Download. To see all files, \
                   allow the access on the phone, on the page \"Share screen\"."
                .to_owned(),
            ..Default::default()
        });
        self.send(msg_out).await;
    }

    #[cfg(target_os = "android")]
    async fn explain_nobody_is_there(&mut self, title: &str) {
        let mut msg_out = Message::new();
        msg_out.set_message_box(MessageBox {
            msgtype: "nook-nocancel-hasclose".to_owned(),
            title: title.to_owned(),
            text: crate::before_unlock::NO_CALLS.to_owned(),
            ..Default::default()
        });
        self.send(msg_out).await;
    }

    /// Whoever has updated this computer from afar has to know. Once for each start of the server.
    #[cfg(any(windows, target_os = "linux"))]
    async fn explain_failed_update(&mut self) {
        #[cfg(target_os = "linux")]
        const LOG: &str = "The log says more: sudo journalctl -u rustdesk";
        #[cfg(windows)]
        const LOG: &str = "The event log of Windows says more, under Application, source RustDesk";
        static IS_SAID: std::sync::Once = std::sync::Once::new();
        let mut failed = None;
        IS_SAID.call_once(|| failed = crate::trial::failed_update());
        let Some(failed) = failed else {
            return;
        };
        let mut msg_out = Message::new();
        msg_out.set_message_box(MessageBox {
            msgtype: "nook-nocancel-hasclose".to_owned(),
            title: "The update did not work".to_owned(),
            text: format!(
                "RustDesk {failed} did not work on this computer, so the version before it is back. \
                 Whatever it was to repair is open again. {LOG}"
            ),
            ..Default::default()
        });
        self.send(msg_out).await;
    }

    /// Tells a viewer once that no codec is left for it, so that it does not wait for a picture.
    async fn explain_missing_picture(&mut self) {
        if !self.video_peer_mut().map_or(false, VideoPeer::lost_its_codec) {
            return;
        }
        let mut msg_out = Message::new();
        msg_out.set_message_box(MessageBox {
            msgtype: "nook-nocancel-hasclose".to_owned(),
            title: "No picture".to_owned(),
            text: "The remote computer is not sending video in a format that this device can decode."
                .to_owned(),
            ..Default::default()
        });
        self.send(msg_out).await;
    }

    /// Tells the viewer which of its displays have no picture and why, because it cannot tell a capture that has failed from a
    /// screen that rests. Returns false if no picture can be asked for any more.
    async fn tell_missing_displays(&mut self) -> bool {
        let Some(server) = self.server.upgrade().filter(|_| self.video_peer().is_some()) else {
            return true;
        };
        let watched = video_service::watched_displays(&server.read().unwrap(), self.video_source(), self.inner.id());
        self.told_missing.retain(|display, _| watched.contains_key(display));
        for (display, text) in &watched {
            let Some(text) = text else { continue };
            if self.told_missing.get(display).map_or(false, |told| told.text == *text) {
                continue;
            }
            self.told_missing.insert(*display, ToldMissing { text: text.clone(), next_picture: None });
            let mut message = Message::new();
            message.set_message_box(MessageBox {
                msgtype: "custom-nook-nocancel-hasclose".to_owned(),
                title: crate::client::NO_PICTURE.to_owned(),
                text: text.clone(),
                display: u32::try_from(display + 1).unwrap_or(0),
                ..Default::default()
            });
            self.send(message).await;
        }
        // It works again, and nothing has changed on the screen meanwhile. Only a picture takes the cover off. None gets through
        // while the line of this viewer stands still, and each one that is made goes to the others as well.
        const PAUSE: Duration = Duration::from_secs(10);
        let now = Instant::now();
        let mut works = Vec::new();
        for (display, told) in &mut self.told_missing {
            if matches!(watched.get(display), Some(None)) && told.next_picture.map_or(true, |next| next <= now) {
                told.next_picture = Some(now + PAUSE);
                works.push(*display);
            }
        }
        works.into_iter().all(|display| self.ask_for_key_frame(display))
    }

    /// The session goes on with another connection, and whatever was on the way to the viewer is lost.
    fn begin_pictures_anew(&mut self, pictures: &mut VideoDelivery, mailbox: &mut VideoEgressReceiver) -> bool {
        pictures.begin_anew();
        mailbox.forget();
        if let Some(video) = self.video_peer() {
            video.update_qos(|qos, id| qos.user_moved(id));
        }
        if self.video_peer().is_none() {
            return true;
        }
        let Some(server) = self.video_server() else {
            return false;
        };
        let (source, id) = (self.video_source(), self.inner.id());
        let watched = video_service::watched_displays(&server.read().unwrap(), source, id);
        watched.into_keys().all(|display| {
            // First the wish, or the capture could go on without it.
            let goes_on = self.give_key_frame(display);
            video_service::go_on_without_the_last_frame(source, display, id);
            goes_on
        })
    }

    /// The viewer has lost a frame of `display` that the next ones depend on, and can take one again.
    fn go_on_with_a_key_frame(&self, display: usize) -> bool {
        let goes_on = self.ask_for_key_frame(display);
        video_service::go_on_without_the_last_frame(self.video_source(), display, self.inner.id());
        goes_on
    }

    /// The viewer cannot go on without a key frame of `display`.
    fn give_key_frame(&mut self, display: usize) -> bool {
        // Whoever asks does not know why there is none.
        self.told_missing.remove(&display);
        if !self.video_peer().map_or(false, VideoPeer::is_served) {
            // It could not decode that one either, and knows why (`explain_missing_picture`).
            return true;
        }
        let Some(server) = self.video_server() else {
            return false;
        };
        let watched = video_service::watched_displays(&server.read().unwrap(), self.video_source(), self.inner.id());
        match watched.get(&display) {
            Some(None) => self.ask_for_key_frame(display),
            _ => self.request_video_refresh(Some(display)),
        }
    }

    fn video_server(&self) -> Option<Arc<RwLock<Server>>> {
        let server = self.server.upgrade();
        if server.is_none() {
            log::warn!(
                "refusing video refresh after the controlled server owner retired: conn_id={}",
                self.inner.id()
            );
        }
        server
    }

    /// Restarts the capture of `display`, or of every display, that this session is watching. This and
    /// the three functions below return false once the server is gone.
    fn refresh_video_display(&self, display: Option<usize>) -> bool {
        let Some(server) = self.video_server() else {
            return false;
        };
        video_service::refresh_watched(
            &server.read().unwrap(),
            self.video_source(),
            self.inner.id(),
            video_service::OPTION_REFRESH,
            |watched| display.map_or(true, |display| display == watched),
        );
        true
    }

    /// This viewer was too slow for a frame that the next ones depend on. The others go on as if nothing had happened.
    fn ask_for_key_frame(&self, display: usize) -> bool {
        let Some(server) = self.video_server() else {
            return false;
        };
        video_service::refresh_watched(
            &server.read().unwrap(),
            self.video_source(),
            self.inner.id(),
            video_service::OPTION_KEY_FRAME,
            |watched| display == watched,
        );
        true
    }

    /// Does the same at the peer's request, at a bounded rate. `grant_due_restarts` grants a request
    /// that came too early.
    fn request_video_refresh(&mut self, display: Option<usize>) -> bool {
        let Some(server) = self.video_server() else {
            return false;
        };
        // Whoever asks does not know why there is none.
        self.told_missing.retain(|told, _| display.map_or(false, |display| display != *told));
        let (source, id, now) = (self.video_source(), self.inner.id(), Instant::now());
        if let Some(video) = self.video_peer_mut() {
            video_service::refresh_watched(&server.read().unwrap(), source, id, video_service::OPTION_REFRESH, |watched| {
                display.map_or(true, |display| display == watched)
                    && video.request_refresh(watched, now)
            });
        }
        true
    }

    fn grant_due_restarts(&mut self) -> bool {
        let Some(server) = self.video_server() else {
            return false;
        };
        let (source, id, now) = (self.video_source(), self.inner.id(), Instant::now());
        if let Some(video) = self.video_peer_mut() {
            let due = video.take_due(now);
            video_service::refresh_watched(&server.read().unwrap(), source, id, video_service::OPTION_REFRESH, |watched| {
                due.contains(&watched)
            });
        }
        true
    }

    fn note_display_control_reject(&mut self, detail: fmt::Arguments<'_>) {
        let Some(suppressed) = self.display_control_reject_log.on_reject() else {
            return;
        };
        if suppressed > 0 {
            log::warn!(
                "refusing peer display-control message: {detail}; ip={} conn_id={} (suppressed {} similar events)",
                self.ip,
                self.inner.id(),
                suppressed
            );
        } else {
            log::warn!(
                "refusing peer display-control message: {detail}; ip={} conn_id={}",
                self.ip,
                self.inner.id()
            );
        }
    }

    fn note_announced_displays(&mut self, displays: usize) {
        self.displays_announced = self.displays_announced.max(displays);
    }

    /// The number of displays now, or in the last list if they cannot be listed.
    fn peer_display_count(&mut self) -> usize {
        if self.view_camera {
            #[cfg(target_os = "linux")]
            { self.camera_catalog.as_ref().map_or(0, |_| 1) }
            #[cfg(not(target_os = "linux"))]
            { camera::Cameras::get_sync_cameras().len() }
        } else {
            #[cfg(target_os = "android")]
            let displays =
                display_service::try_get_displays_for_generation(self.android_server_generation);
            #[cfg(not(target_os = "android"))]
            let displays = display_service::try_get_displays();
            match displays {
                Ok(displays) => displays.len(),
                Err(err) => {
                    self.note_display_control_reject(format_args!(
                        "failed to enumerate displays: {err}"
                    ));
                    display_service::get_sync_displays().len()
                }
            }
        }
    }

    /// Admits a display that this host has announced to the peer, or that has appeared since. The peer
    /// can ask only once and cannot know yet that a display is gone. So its request takes effect as if
    /// it had come before that: the service of the display goes on trying to capture it.
    fn validate_peer_display_index(&mut self, raw_display: i32, context: &str) -> Option<usize> {
        if !self.validate_peer_display_index_syntax(raw_display, context) {
            return None;
        }
        let display = usize::try_from(raw_display).ok()?;
        if display < self.displays_announced || display < self.peer_display_count() {
            return Some(display);
        }
        self.note_display_control_reject(format_args!(
            "{context}: display index {display} was never announced"
        ));
        None
    }

    fn validate_peer_display_index_syntax(&mut self, raw_display: i32, context: &str) -> bool {
        if raw_display < 0 {
            self.note_display_control_reject(format_args!(
                "{context}: negative display index {raw_display}"
            ));
            return false;
        }
        true
    }

    fn validate_peer_display_indexes_syntax(&mut self, displays: &[i32], context: &str) -> bool {
        if displays.len() > MAX_PEER_CAPTURE_DISPLAY_ENTRIES {
            self.note_display_control_reject(format_args!(
                "{context}: {} display entries exceeds cap {}",
                displays.len(),
                MAX_PEER_CAPTURE_DISPLAY_ENTRIES
            ));
            return false;
        }
        let mut seen = HashSet::with_capacity(displays.len());
        for raw in displays {
            let display = match usize::try_from(*raw) {
                Ok(display) => display,
                Err(_) => {
                    self.note_display_control_reject(format_args!(
                        "{context}: negative display index {raw}"
                    ));
                    return false;
                }
            };
            if !seen.insert(display) {
                self.note_display_control_reject(format_args!(
                    "{context}: duplicate display index {display}"
                ));
                return false;
            }
        }
        true
    }

    /// Returns `None` if one of `displays` is not admitted. The caller has checked the syntax.
    fn validate_peer_display_indexes(
        &mut self,
        displays: &[i32],
        context: &str,
    ) -> Option<Vec<usize>> {
        displays
            .iter()
            .map(|raw| self.validate_peer_display_index(*raw, context))
            .collect()
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn validate_peer_resolution_dims(&mut self, r: &Resolution, context: &str) -> bool {
        if r.width <= 0
            || r.height <= 0
            || r.width > MAX_PEER_DISPLAY_DIMENSION
            || r.height > MAX_PEER_DISPLAY_DIMENSION
        {
            self.note_display_control_reject(format_args!(
                "{context}: invalid resolution {}x{}",
                r.width, r.height
            ));
            return false;
        }
        true
    }

    async fn handle_switch_display(&mut self, s: SwitchDisplay) -> bool {
        if !switch_display_resolution_is_well_formed(s.width, s.height) {
            self.note_display_control_reject(format_args!(
                "switch display resolution: invalid dimensions {}x{}",
                s.width, s.height
            ));
            return false;
        }
        #[cfg(any(target_os = "android", target_os = "ios"))]
        if s.width != 0 {
            self.note_display_control_reject(format_args!(
                "switch display resolution is unsupported on this controlled platform"
            ));
            return false;
        }
        let Some(display_idx) = self.validate_peer_display_index(s.display, "switch display")
        else {
            return false;
        };
        let Some(server) = self.server.upgrade() else {
            self.note_display_control_reject(format_args!(
                "switch display server owner is no longer active"
            ));
            return false;
        };
        if self.display_idx != display_idx {
            self.switch_display_to(display_idx, server);

            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            if self.is_authed_remote_conn() && s.width != 0 && s.height != 0 {
                self.change_resolution(
                    None,
                    &Resolution {
                        width: s.width,
                        height: s.height,
                        ..Default::default()
                    },
                ).await;
            }

            // Send display changed message.
            // 1. For compatibility with old versions ( < 1.2.4 ).
            // 2. Sciter version.
            // 3. Update `SupportedResolutions`.
            if let Some(msg_out) =
                video_service::make_display_changed_msg(self.display_idx, None, self.video_source(),
                    #[cfg(target_os = "linux")] self.camera_catalog.as_ref())
            {
                self.send(msg_out).await;
            }
        }
        true
    }

    fn video_source(&self) -> VideoSource {
        if self.view_camera {
            #[cfg(target_os = "linux")]
            { VideoSource::Camera(self.camera_catalog.as_ref().map_or(0, |catalog| catalog.generation())) }
            #[cfg(not(target_os = "linux"))]
            { VideoSource::Camera(0) }
        } else {
            VideoSource::Monitor
        }
    }

    fn switch_display_to(&mut self, display_idx: usize, server: Arc<RwLock<Server>>) {
        let new_service_name = video_service::get_service_name(self.video_source(), display_idx);
        let old_service_name =
            video_service::get_service_name(self.video_source(), self.display_idx);
        let mut lock = server.write().unwrap();
        lock.ensure_video_service(self.video_source(), display_idx);
        // For versions greater than 1.2.4, a `CaptureDisplays` message will be sent immediately.
        // Unnecessary capturers will be removed then.
        if !crate::common::is_support_multi_ui_session(&self.lr.version) {
            lock.subscribe(&old_service_name, self.inner.clone(), false);
        }
        lock.subscribe(&new_service_name, self.inner.clone(), true);
        self.display_idx = display_idx;
    }

    async fn capture_displays(&mut self, add: &[usize], sub: &[usize], set: &[usize]) -> bool {
        let video_source = self.video_source();
        let Some(server) = self.server.upgrade() else {
            self.note_display_control_reject(format_args!(
                "capture display server owner is no longer active"
            ));
            return false;
        };
        let mut lock = server.write().unwrap();
        for display in add.iter() {
            lock.ensure_video_service(video_source, *display);
        }
        for display in set.iter() {
            lock.ensure_video_service(video_source, *display);
        }
        if !add.is_empty() {
            lock.capture_displays(self.inner.clone(), video_source, add, false);
        } else if !sub.is_empty() {
            for display in sub {
                lock.subscribe(&video_service::get_service_name(video_source, *display), self.inner.clone(), false);
            }
        } else {
            lock.capture_displays(self.inner.clone(), video_source, set, true);
        }
        self.multi_ui_session = lock.get_subbed_displays_count(self.inner.id()) > 1;
        if self.follow_remote_window {
            lock.subscribe(
                NAME_WINDOW_FOCUS,
                self.inner.clone(),
                !self.multi_ui_session,
            );
        }
        true
    }

    #[cfg(windows)]
    async fn explain_session_stays(&mut self) {
        let mut msg_out = Message::new();
        msg_out.set_message_box(MessageBox {
            msgtype: "custom-nook-nocancel-hasclose".to_owned(),
            title: "Windows session".to_owned(),
            text: "The Windows session stays the same. Only remote control can change it, and only while nothing \
                else is connected to this computer, such as files or a tunnel."
                .to_owned(),
            ..Default::default()
        });
        self.send(msg_out).await;
    }

    #[cfg(windows)]
    async fn toggle_virtual_display(&mut self, t: ToggleVirtualDisplay) {
        if !config::option2bool(
            keys::OPTION_ENABLE_VIRTUAL_DISPLAY,
            &Config::get_option(keys::OPTION_ENABLE_VIRTUAL_DISPLAY),
        ) {
            self.note_display_control_reject(format_args!(
                "refusing peer virtual-display toggle under pinned policy: display={} on={}",
                t.display, t.on
            ));
            return;
        }
        if t.display < 0 {
            self.note_display_control_reject(format_args!(
                "virtual-display toggle with negative display index: display={} on={}",
                t.display, t.on
            ));
            return;
        }
        let make_msg = |text: String| {
            let mut msg_out = Message::new();
            let res = MessageBox {
                msgtype: "nook-nocancel-hasclose".to_owned(),
                title: "Virtual display".to_owned(),
                text,
                link: "".to_owned(),
                ..Default::default()
            };
            msg_out.set_message_box(res);
            msg_out
        };

        if t.on {
            if !virtual_display_manager::is_virtual_display_supported() {
                self.send(make_msg("idd_not_support_under_win10_2004_tip".to_string()))
                    .await;
            } else {
                if let Err(e) = virtual_display_manager::plug_in_monitor(t.display as _, Vec::new())
                {
                    log::error!("Failed to plug in virtual display: {}", e);
                    self.send(make_msg(format!(
                        "Failed to plug in virtual display: {}",
                        e
                    )))
                    .await;
                }
            }
        } else {
            if let Err(e) = virtual_display_manager::plug_out_monitor(t.display, false, true) {
                log::error!("Failed to plug out virtual display {}: {}", t.display, e);
                self.send(make_msg(format!(
                    "Failed to plug out virtual displays: {}",
                    e
                )))
                .await;
            }
        }
    }

    async fn toggle_privacy_mode(&mut self, t: TogglePrivacyMode) {
        if t.on {
            self.turn_on_privacy(t.impl_key).await;
        } else {
            self.turn_off_privacy(t.impl_key).await;
        }
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    async fn login_resolutions(&mut self, name: String) -> Result<Vec<Resolution>, String> {
        let owner = self.authed_conn_id.as_ref()
            .ok_or_else(|| "authenticated resolution owner is missing".to_owned())?
            .retain_resolution_cleanup()
            .map_err(|error| error.to_string())?;
        let mut work = ResolutionWork::start(owner, move || {
            Ok(crate::platform::resolutions(&name))
        });
        work.wait().await
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    async fn change_resolution(&mut self, d: Option<i32>, r: &Resolution) {
        if !self.is_authed_remote_conn() || !self.keyboard {
            return;
        }
        if !self.validate_peer_resolution_dims(r, "change resolution") {
            return;
        }
        let display_idx = match d {
            Some(display) => {
                if !self.validate_peer_display_index_syntax(display, "change resolution") {
                    return;
                }
                let Ok(display) = usize::try_from(display) else {
                    return;
                };
                display
            }
            None => self.display_idx,
        };
        if self.resolution_work.is_some() {
            self.note_display_control_reject(format_args!("previous resolution work is still owned"));
            return;
        }
        let owner = match self.authed_conn_id.as_ref()
            .ok_or_else(|| hbb_common::anyhow::anyhow!("authenticated resolution owner is missing"))
            .and_then(self::raii::AuthedConnID::retain_resolution_cleanup)
        {
            Ok(owner) => owner,
            Err(error) => {
                self.note_display_control_reject(format_args!("resolution work authority: {error}"));
                return;
            }
        };
        let (width, height) = (r.width, r.height);
        self.resolution_work = Some(ResolutionWork::start(owner, move || {
            Self::apply_resolution_change(display_idx, width, height).map_err(|error| error.to_string())
        }));
        if let Some(work) = self.resolution_work.as_mut() {
            let result = work.wait().await;
            self.resolution_work.take();
            if let Err(error) = result {
                log::error!("Resolution transaction failed: {error}");
            }
        }
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn apply_resolution_change(display_idx: usize, width: i32, height: i32) -> ResultType<()> {
        let displays = display_service::try_get_displays()?;
        let Some(display) = displays.get(display_idx) else {
            bail!("resolution display index {display_idx} outside display_count={}", displays.len());
        };
        let name = display.name();
        let supported_modes = crate::platform::resolutions(&name);
        if !supported_modes.iter().any(|mode| mode.width == width && mode.height == height) {
            bail!("change resolution for '{name}': unsupported mode {width}x{height}");
        }
        #[allow(unused_mut)]
        let mut record_changed = true;
        #[cfg(windows)]
        if virtual_display_manager::amyuni_idd::is_my_display(&name) {
            record_changed = false;
        }
        #[cfg(not(target_os = "macos"))]
        let scale = 1.0;
        #[cfg(target_os = "macos")]
        let scale = display.scale();
        let original = (
            ((display.width() as f64) / scale).round() as _,
            (display.height() as f64 / scale).round() as _,
        );
        #[cfg(target_os = "linux")]
        let original = crate::platform::linux::own_resolution(&name).map_or(original, |own| (own.width, own.height));
        if record_changed {
            display_service::remember_original_resolution(&name, original);
        }
        crate::platform::change_resolution(&name, width as _, height as _)
    }

    async fn handle_cm_voice_call(&mut self, command: ipc::CmVoiceCallCommand) {
        if !self.can_drive_voice_call() {
            return;
        }
        match command {
            ipc::CmVoiceCallCommand::Respond { call_id, accept }
                if call_id > 0
                    && call_id == self.voice_call_id
                    && self.voice_call_request_timestamp.is_some()
                    && self.voice_call_input.is_none() =>
            {
                self.handle_voice_call(accept).await;
            }
            ipc::CmVoiceCallCommand::Stop { call_id }
                if call_id > 0
                    && call_id == self.voice_call_id
                    && self.voice_call_request_timestamp.is_none()
                    && self.voice_call_input.is_some() =>
            {
                if self.close_voice_call().await {
                    self.send(new_voice_call_close()).await;
                }
            }
            _ => log::debug!("Ignored CM voice command without current call authority"),
        }
    }

    async fn handle_voice_call(&mut self, accepted: bool) {
        if !self.can_drive_voice_call() {
            return;
        }
        if let Some(ts) = self.voice_call_request_timestamp.take() {
            // Establish synchronous Drop-visible ownership before the first await.
            // If response transmission is cancelled, Connection::drop still releases
            // this exact call without clearing another call's process-wide input.
            let accepted = if accepted {
                match crate::audio_service::acquire_voice_call_input(
                    crate::get_default_sound_input(),
                ) {
                    Ok(input_lease) => {
                        self.voice_call_input = Some(input_lease);
                        true
                    }
                    Err(err) => {
                        log::error!("Failed to acquire controlled voice-call input: {err}");
                        false
                    }
                }
            } else {
                false
            };
            let msg = new_voice_call_response(ts.get(), accepted);
            let call_id = self.voice_call_id;
            if accepted {
                self.send_to_cm(Data::VoiceCallEvent(
                    ipc::CmVoiceCallEvent::Started { call_id },
                )).await;
            } else {
                self.voice_call_id = 0;
                self.send_to_cm(Data::VoiceCallEvent(
                    ipc::CmVoiceCallEvent::Closed { call_id, reason: String::new() },
                )).await;
            }
            self.send(msg).await;
            self.update_audio_subscriptions();
        } else {
            log::warn!("Possible a voice call attack.");
        }
    }

    #[cfg(target_os = "windows")]
    async fn on_cm_clip(&mut self, clip: clipboard::ClipboardFile) {
        if let Some(list) = self.viewer_files.manager_says(&clip) {
            self.send_to_cm(ipc::Data::ClipboardFile(list)).await;
        }
        match clip {
            // Files announcement: consumed without forwarding (upstream
            // intercepted it here to audit-only); the egress is removed.
            clipboard::ClipboardFile::Files { .. } => {}
            _ => {
                allow_err!(self.send_file_message(clip).await);
            }
        }
    }

    /// The connection manager is gone, and with it the window in which a person here could end a call.
    async fn on_cm_lost(&mut self) {
        #[cfg(target_os = "windows")]
        {
            self.viewer_files.manager_is_lost();
            // It has taken the question with it. Until the next one is there, this waits.
            if self.wants_clip {
                self.send_to_cm(ipc::Data::AnnounceCopiedFiles).await;
            }
        }
        if self.voice_call_request_timestamp.is_some() {
            self.handle_voice_call(false).await;
        } else if self.close_voice_call().await {
            self.send(new_voice_call_close()).await;
        }
    }

    async fn stop_controlled_audio(&mut self) {
        if let Some(mut audio) = self.controlled_audio.take() {
            audio.decoder.stop().await;
        }
    }

    async fn close_voice_call(&mut self) -> bool {
        if !self.can_drive_voice_call()
            || (self.voice_call_input.is_none() && self.voice_call_request_timestamp.is_none())
        {
            return false;
        }
        drop(self.voice_call_input.take());
        self.voice_call_request_timestamp = None;
        let call_id = std::mem::replace(&mut self.voice_call_id, 0);
        self.send_to_cm(Data::VoiceCallEvent(
            ipc::CmVoiceCallEvent::Closed { call_id, reason: String::new() },
        )).await;
        self.stop_controlled_audio().await;
        self.update_audio_subscriptions();
        true
    }

    fn hears_system_sound(&self) -> bool {
        self.is_authed_remote_conn() && self.audio_enabled() && self.voice_call_input.is_none()
    }

    /// The peer of an accepted call hears the microphone, and any other Remote the system sound.
    fn update_audio_subscriptions(&mut self) {
        if let Some(s) = self.server.upgrade() {
            s.write().unwrap().subscribe(
                super::audio_service::NAME,
                self.inner.clone(),
                self.hears_system_sound(),
            );
        }
        let listens = self.audio_enabled();
        if let Some(call) = self.voice_call_input.as_mut() {
            call.set_listener(self.inner.clone(), listens);
        }
    }

    async fn update_options(&mut self, o: &OptionMessage) -> ResultType<()> {
        log::info!("Option update: {}", crate::peer_text::option_message_for_log(o));
        if let Ok(q) = o.disable_keyboard.enum_value() {
            if q != BoolOption::NotSet {
                #[cfg(not(any(target_os = "android", target_os = "ios")))]
                set_peer_keyboard_disabled(
                    &mut self.disable_keyboard, q == BoolOption::Yes, self.input_worker.as_ref(),
                ).await?;
                #[cfg(any(target_os = "android", target_os = "ios"))]
                { self.disable_keyboard = q == BoolOption::Yes; }
            }
        }
        if let Some(video) = self.video_peer_mut() {
            video.apply_options(o, Instant::now());
        }
        if let Ok(q) = o.lock_after_session_end.enum_value() {
            if q != BoolOption::NotSet {
                self.lock_after_session_end = q == BoolOption::Yes;
            }
        }
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        if let Ok(q) = o.show_remote_cursor.enum_value() {
            if q != BoolOption::NotSet {
                // R-S19: cursor-position / window-focus capture is Remote-only screen metadata; force
                // the peer-set overlay flag false for non-Remote so the NAME_CURSOR/NAME_POS subscribes
                // below (and the disable_keyboard re-subscribe) never capture for FileTransfer/Terminal.
                self.show_remote_cursor = q == BoolOption::Yes && self.is_authed_remote_conn();
                if let Some(s) = self.server.upgrade() {
                    s.write().unwrap().subscribe(
                        NAME_CURSOR,
                        self.inner.clone(),
                        self.peer_keyboard_enabled() || self.show_remote_cursor,
                    );
                    s.write().unwrap().subscribe(
                        NAME_POS,
                        self.inner.clone(),
                        self.show_remote_cursor,
                    );
                }
            }
        }
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        if let Ok(q) = o.follow_remote_cursor.enum_value() {
            if q != BoolOption::NotSet {
                self.follow_remote_cursor = q == BoolOption::Yes;
            }
        }
        if let Ok(q) = o.follow_remote_window.enum_value() {
            if q != BoolOption::NotSet {
                // R-S19: window-focus capture is Remote-only metadata (see show_remote_cursor above).
                self.follow_remote_window = q == BoolOption::Yes && self.is_authed_remote_conn();
                if let Some(s) = self.server.upgrade() {
                    s.write().unwrap().subscribe(
                        NAME_WINDOW_FOCUS,
                        self.inner.clone(),
                        self.follow_remote_window,
                    );
                }
            }
        }
        if let Ok(q) = o.disable_audio.enum_value() {
            if q != BoolOption::NotSet {
                self.disable_audio = q == BoolOption::Yes;
                if self.disable_audio {
                    self.stop_controlled_audio().await;
                }
                self.update_audio_subscriptions();
            }
        }
        #[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
        if let Ok(q) = o.enable_file_transfer.enum_value() {
            if q != BoolOption::NotSet {
                let was_on = self.file_transfer_enabled();
                self.enable_file_transfer = q == BoolOption::Yes;
                #[cfg(target_os = "windows")]
                self.send_to_cm(ipc::Data::ClipboardFileEnabled(
                    self.clipboard && self.file_transfer_enabled(),
                ))
                .await;
                #[cfg(feature = "unix-file-copy-paste")]
                if !self.enable_file_transfer {
                    self.try_empty_file_clipboard();
                }
                #[cfg(feature = "unix-file-copy-paste")]
                if let Some(s) = self.server.upgrade() {
                    s.write().unwrap().subscribe(
                        super::clipboard_service::FILE_NAME,
                        self.inner.clone(),
                        self.can_sub_file_clipboard_service(),
                    );
                }
                if !was_on {
                    self.offer_files_copied_meanwhile().await;
                }
            }
        }
        if let Ok(q) = o.disable_clipboard.enum_value() {
            if q != BoolOption::NotSet {
                self.disable_clipboard = q == BoolOption::Yes;
                #[cfg(not(any(target_os = "android", target_os = "ios")))]
                self.refresh_cm_clipboard_authority();
                if let Some(s) = self.server.upgrade() {
                    s.write().unwrap().subscribe(
                        super::clipboard_service::NAME,
                        self.inner.clone(),
                        self.can_sub_clipboard_service(),
                    );
                }
            }
        }
        if let Ok(q) = o.disable_keyboard.enum_value() {
            if q != BoolOption::NotSet {
                #[cfg(not(any(target_os = "android", target_os = "ios")))]
                self.refresh_cm_clipboard_authority();
                if let Some(s) = self.server.upgrade() {
                    s.write().unwrap().subscribe(
                        super::clipboard_service::NAME,
                        self.inner.clone(),
                        self.can_sub_clipboard_service(),
                    );
                    #[cfg(feature = "unix-file-copy-paste")]
                    s.write().unwrap().subscribe(
                        super::clipboard_service::FILE_NAME,
                        self.inner.clone(),
                        self.can_sub_file_clipboard_service(),
                    );
                    s.write().unwrap().subscribe(
                        NAME_CURSOR,
                        self.inner.clone(),
                        self.peer_keyboard_enabled() || self.show_remote_cursor,
                    );
                }
            }
        }
        // For compatibility with old versions ( < 1.2.4 ).
        if hbb_common::get_version_number(&self.lr.version)
            < hbb_common::get_version_number("1.2.4")
        {
            if let Ok(q) = o.privacy_mode.enum_value() {
                if self.keyboard {
                    match q {
                        BoolOption::Yes => {
                            self.turn_on_privacy("".to_owned()).await;
                        }
                        BoolOption::No => {
                            self.turn_off_privacy("".to_owned()).await;
                        }
                        _ => {}
                    }
                }
            }
        }
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        if let Ok(q) = o.block_input.enum_value() {
            if self.keyboard && self.block_input {
                match q {
                    BoolOption::Yes => {
                        try_enqueue_input(&self.tx_input, MessageInput::BlockOn)?;
                    }
                    BoolOption::No => {
                        try_enqueue_input(&self.tx_input, MessageInput::BlockOff)?;
                    }
                    _ => {}
                }
            } else {
                if q != BoolOption::NotSet {
                    let state = if q == BoolOption::Yes {
                        back_notification::BlockInputState::BlkOnFailed
                    } else {
                        back_notification::BlockInputState::BlkOffFailed
                    };
                    if let Some(tx) = &self.inner.tx {
                        Self::send_block_input_error(tx, state, "No permission".to_string());
                    }
                }
            }
        }
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        if let Ok(q) = o.terminal_persistent.enum_value() {
            // terminal_persistent is a Terminal-session capability; self.terminal is set only in the
            // Terminal login arm, so key the apply on the session type (R-S19) rather than let any
            // conn type drive terminal state — the non-Terminal apply is inert (empty service_id) but
            // confining it structurally keeps the capability a function of the AuthConnType.
            if self.terminal && q != BoolOption::NotSet {
                self.update_terminal_persistence(q == BoolOption::Yes)?;
            }
        }
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        if let Ok(q) = o.show_my_cursor.enum_value() {
            if q != BoolOption::NotSet {
                use crate::whiteboard;
                if q == BoolOption::Yes {
                    #[cfg(target_os = "windows")]
                    let is_lower_win10 =
                        !crate::platform::windows::is_win_10_or_greater();
                    #[cfg(not(target_os = "windows"))]
                    let is_lower_win10 = false;
                    #[cfg(target_os = "linux")]
                    let is_linux_supported = crate::whiteboard::is_supported();
                    #[cfg(not(target_os = "linux"))]
                    let is_linux_supported = false;
                    let not_support_msg = if is_lower_win10 {
                        "Windows 10 or greater is required."
                    } else if cfg!(target_os = "linux") && !is_linux_supported {
                        "This feature is not supported on native Wayland, please install XWayland or switch to X11."
                    } else {
                        ""
                    };
                    if not_support_msg.is_empty() {
                        // R-S19: the whiteboard cursor overlay is a Remote-only screen-interaction
                        // feature; do not spawn the --whiteboard overlay process for other types.
                        if self.is_authed_remote_conn() {
                            self.show_my_cursor = true;
                            whiteboard::register_whiteboard(self.inner.id);
                        } else {
                            self.show_my_cursor = false;
                            whiteboard::unregister_whiteboard(self.inner.id);
                        }
                    } else {
                        self.show_my_cursor = false;
                        whiteboard::unregister_whiteboard(self.inner.id);
                        let mut msg_out = Message::new();
                        let res = MessageBox {
                            msgtype: "nook-nocancel-hasclose".to_owned(),
                            title: "Show my cursor".to_owned(),
                            text: not_support_msg.to_owned(),
                            link: "".to_owned(),
                            ..Default::default()
                        };
                        msg_out.set_message_box(res);
                        self.send(msg_out).await;
                    }
                } else {
                    self.show_my_cursor = false;
                    whiteboard::unregister_whiteboard(self.inner.id);
                }
            }
        }
        Ok(())
    }

    async fn turn_on_privacy(&mut self, impl_key: String) {
        if !self.is_authed_remote_conn() || !self.privacy_mode {
            let msg_out = crate::common::make_privacy_mode_msg(
                back_notification::PrivacyModeState::PrvOnFailedDenied,
                impl_key,
            );
            self.send(msg_out).await;
            return;
        }

        let msg_out = if !privacy_mode::is_privacy_mode_requestable() {
            crate::common::make_privacy_mode_msg_with_details(
                back_notification::PrivacyModeState::PrvNotSupported,
                "Unsupported. 1 Multi-screen is not supported. 2 Please confirm the license is activated.".to_string(),
                impl_key,
            )
        } else {
            let is_pre_privacy_on = privacy_mode::is_in_privacy_mode();
            let pre_impl_key = privacy_mode::get_cur_impl_key();

            if is_pre_privacy_on {
                if let Some(pre_impl_key) = pre_impl_key {
                    if !privacy_mode::is_current_privacy_mode_impl(&pre_impl_key) {
                        let off_msg = crate::common::make_privacy_mode_msg(
                            back_notification::PrivacyModeState::PrvOffSucceeded,
                            pre_impl_key,
                        );
                        self.send(off_msg).await;
                    }
                }
            }

            let turn_on_res = privacy_mode::turn_on_privacy(
                &impl_key,
                self.inner.id,
                self.cm_auth_token.clone(),
            )
            .await;
            // Keep this order. First take the backend's name, which every answer below carries: once a
            // failure has ended this privacy mode, another session can replace the backend. Then check
            // the capture. Only after that may anything happen to the other viewers, because a failed
            // check takes privacy mode back. The report comes last.
            let impl_key = privacy_mode::chosen_impl_key(impl_key);
            match turn_on_res {
                Some(Ok(res)) => {
                    if res {
                        let mut err_msg = privacy_mode::check_privacy_mode_err(
                            self.inner.id,
                            self.display_idx,
                            5_000,
                        );
                        if err_msg.is_empty()
                            && !host_end::end_other_screen_viewers(self.inner.id).await
                        {
                            err_msg = "Another viewer of the screen could not be stopped.".to_owned();
                        }
                        if err_msg.is_empty() {
                            crate::common::make_privacy_mode_msg(
                                back_notification::PrivacyModeState::PrvOnSucceeded,
                                impl_key,
                            )
                        } else {
                            log::error!(
                                "Check privacy mode failed: {}, turn off privacy mode.",
                                &err_msg
                            );
                            if let Some(Err(error)) = privacy_mode::turn_off_privacy_for_owner(
                                self.inner.id,
                                &self.cm_auth_token,
                                None,
                            ) {
                                log::error!(
                                    "Failed to roll back privacy mode after capture validation: {error}"
                                );
                            }
                            crate::common::make_privacy_mode_msg_with_details(
                                back_notification::PrivacyModeState::PrvOnFailed,
                                err_msg,
                                impl_key,
                            )
                        }
                    } else {
                        crate::common::make_privacy_mode_msg(
                            back_notification::PrivacyModeState::PrvOnFailedPlugin,
                            impl_key,
                        )
                    }
                }
                Some(Err(e)) => {
                    log::error!("Failed to turn on privacy mode. {}", e);
                    if let Some(Err(cleanup_error)) =
                        privacy_mode::retire_privacy_for_owner(self.inner.id, &self.cm_auth_token)
                    {
                        log::error!(
                            "Failed to retire exact privacy owner after activation error: {cleanup_error}"
                        );
                    }
                    crate::common::make_privacy_mode_msg_with_details(
                        privacy_mode::state_of_failed_request(&e),
                        e.to_string(),
                        impl_key,
                    )
                }
                None => crate::common::make_privacy_mode_msg_with_details(
                    back_notification::PrivacyModeState::PrvOffFailed,
                    "Not supported".to_string(),
                    impl_key,
                ),
            }
        };
        self.send(msg_out).await;
    }

    async fn turn_off_privacy(&mut self, impl_key: String) {
        let msg_out = if !privacy_mode::is_privacy_mode_supported() {
            crate::common::make_privacy_mode_msg_with_details(
                back_notification::PrivacyModeState::PrvNotSupported,
                // This error message is used for magnifier. It is ok to use it here.
                "Unsupported. 1 Multi-screen is not supported. 2 Please confirm the license is activated.".to_string(),
                impl_key,
            )
        } else {
            Self::turn_off_privacy_to_msg(self.inner.id, &self.cm_auth_token, impl_key)
        };
        self.send(msg_out).await;
    }

    fn turn_off_privacy_to_msg(
        conn_id: i32,
        cm_auth_token: &str,
        impl_key: String,
    ) -> Message {
        Self::turn_off_privacy_result_to_msg(
            privacy_mode::turn_off_privacy_for_owner(conn_id, cm_auth_token, None),
            impl_key,
        )
    }

    fn turn_off_privacy_result_to_msg(
        turn_off_res: Option<hbb_common::ResultType<()>>,
        impl_key: String,
    ) -> Message {
        match turn_off_res {
            Some(Ok(_)) => crate::common::make_privacy_mode_msg(
                back_notification::PrivacyModeState::PrvOffSucceeded,
                impl_key,
            ),
            Some(Err(e)) => {
                log::error!("Failed to turn off privacy mode {}", e);
                crate::common::make_privacy_mode_msg_with_details(
                    back_notification::PrivacyModeState::PrvOffFailed,
                    e.to_string(),
                    impl_key,
                )
            }
            None => crate::common::make_privacy_mode_msg_with_details(
                back_notification::PrivacyModeState::PrvOffFailed,
                "Not supported".to_string(),
                impl_key,
            ),
        }
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    async fn stop_input_worker(&mut self) {
        let Some(worker) = self.input_worker.as_ref() else {
            return;
        };
        worker.execution.cancel();
        let completion = Arc::clone(&worker.completion);
        match tokio::task::spawn_blocking(move || completion.wait()).await {
            Ok(true) => {
                self.input_worker.take();
            }
            Ok(false) => {
                self.input_worker.take();
                log::error!("remote input worker panicked while stopping");
            }
            Err(err) => log::error!("remote input worker join task failed: {err}"),
        }
        if self.input_worker.is_none() {
            let queued_bytes = self.tx_input.queued_bytes.load(Ordering::Acquire);
            if queued_bytes != 0 {
                log::error!(
                    "remote input worker stopped with {queued_bytes} bytes still charged to its queue"
                );
            }
        }
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn restart_computer(&self) {
        let mut limit = Duration::from_secs(90);
        let mut inner = self.inner.clone();
        let mut tell = move |text: &str| {
            let mut msg_out = Message::new();
            msg_out.set_message_box(MessageBox {
                msgtype: "nook-nocancel-hasclose".to_owned(),
                title: "Restart remote device".to_owned(),
                text: text.to_owned(),
                ..Default::default()
            });
            inner.send(Arc::new(msg_out));
        };
        #[cfg(target_os = "linux")]
        if crate::platform::linux::is_updating() {
            limit += crate::platform::linux::LIMIT_OF_UPDATE;
            tell("The remote computer is installing an update. It restarts afterwards.");
        }
        crate::platform::restart_computer();
        tokio::spawn(async move {
            // After a restart, nobody is here any more.
            time::sleep(limit).await;
            #[cfg(target_os = "linux")]
            crate::platform::linux::forget_restart();
            tell("The remote computer has not restarted.");
        });
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn lock_screen_with_input_arbiter() -> ResultType<()> {
        let _native = InputDispatchLease::new()?;
        let mut keys = InputKeyOwnership::new(Arc::clone(&INPUT_KEY_OWNERS));
        let lock_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            handle_owned_lock_screen(|event| keys.dispatch(event, handle_owned_key).map(|_| ()))
        }));
        let result = match lock_result {
            Ok(result) => result,
            Err(_) => Err(hbb_common::anyhow::anyhow!(
                "lock-screen input dispatch unwound"
            )),
        };
        if !run_input_cleanup_action("releasing lock-screen keys", || {
            if let Err(err) = keys.release_remaining() {
                log::error!("Could not prove lock-screen input cleanup: {err}");
                std::process::abort();
            }
        }) {
            std::process::abort();
        }
        result
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    async fn lock_screen_after_session() {
        let (join_tx, completion, admission) = match spawn_input_worker_supervisor(
            "lock-screen-supervisor".to_owned(), Arc::new(AtomicUsize::new(0)),
        ) {
            Ok(supervisor) => supervisor,
            Err(err) => {
                log::error!("Could not admit post-session lock-screen input: {err}");
                return;
            }
        };
        match std::thread::Builder::new().name("lock-screen-input".to_owned()).spawn(|| {
            if let Err(err) = Self::lock_screen_with_input_arbiter() {
                log::error!("Could not dispatch post-session lock-screen input: {err}");
            }
        }) {
            Ok(join) => {
                if let Err(err) = join_tx.try_send(join) {
                    let join = match err {
                        std_mpsc::TrySendError::Full(join) | std_mpsc::TrySendError::Disconnected(join) => join,
                    };
                    drop(join_tx);
                    if let Err(err) = tokio::task::spawn_blocking(move || {
                        if join.join().is_err() {
                            log::error!("Undelivered lock-screen worker panicked before exact join");
                        }
                        drop(admission);
                    }).await {
                        log::error!("Could not join undelivered lock-screen worker: {err}");
                    }
                    return;
                }
            }
            Err(err) => log::error!("Could not start lock-screen input worker: {err}"),
        }
        drop(join_tx);
        drop(admission);
        match tokio::task::spawn_blocking(move || completion.wait()).await {
            Ok(true) => {}
            Ok(false) => log::error!("Lock-screen input worker did not complete normally"),
            Err(err) => log::error!("Could not wait for lock-screen input completion: {err}"),
        }
    }

    async fn on_close(&mut self, reason: &str, lock: bool) {
        self.host_end.stopped();
        if self.closed {
            return;
        }
        drop(self.voice_call_input.take());
        if let Err(error) = self.file_confirmations.close_and_wait().await {
            log::error!("Controlled file confirmation retirement failed: {error}");
        }
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        if let Err(error) = self.clipboard_writes.close_and_wait().await {
            log::error!("Controlled clipboard write retirement failed: {error}");
        }
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        if let Some(work) = self.resolution_work.as_mut() {
            work.cancel_pending();
            if let Err(error) = work.wait().await {
                log::error!("Resolution work retirement failed: {error}");
            }
            self.resolution_work.take();
        }
        self.voice_call_request_timestamp = None;
        self.voice_call_id = 0;
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        self.stop_input_worker().await;
        self.stop_controlled_audio().await;
        let viewer = self.session_key();
        let is_back = session_place::has_another_session(self.inner.id(), &viewer);
        if lock && self.lock_after_session_end && self.keyboard && !is_back {
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            Self::lock_screen_after_session().await;
        }
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let terminal = if self.chat_unanswered || self.file_transferred && cfg!(feature = "flutter") {
            crate::ui_cm_interface::CmConnectionTerminal::Disconnected
        } else {
            crate::ui_cm_interface::CmConnectionTerminal::Close
        };
        #[cfg(any(target_os = "android", target_os = "ios"))]
        let terminal = crate::ui_cm_interface::CmConnectionTerminal::Close;
        self.publish_cm_terminal(terminal);
        // Set this only after the synchronous terminal publication. If this future
        // is cancelled while waiting for a worker above, Drop still publishes Close.
        self.closed = true;
        log::info!("#{} Connection closed: {}", self.inner.id(), reason);
        // R-F1/R-S5: drop the dialed LOCAL target socket promptly on close (try_port_forward_loop
        // already took it for a running tunnel; this covers a tunnel that closed BEFORE relaying).
        self.port_forward_socket.take();
    }

    /// The viewer decides by the reason whether to connect again (`client::host_reason_passes`).
    async fn send_close_reason_no_retry(&mut self, reason: &str) {
        let reason = Some(reason).filter(|reason| !reason.is_empty());
        let reason = reason.unwrap_or(crate::client::CLOSED_BY_HOST);
        if !crate::client::host_reason_passes(reason) {
            // Also if the viewer does not get this message, because its network is away.
            self.stream.tcp().end_on_purpose();
        }
        let mut misc = Misc::new();
        misc.set_close_reason(reason.to_string());
        let mut msg_out = Message::new();
        msg_out.set_misc(misc);
        if let Err(err) = self.stream.send(&msg_out).await {
            log::warn!(
                "#{} R-T9: failed to queue CloseReason before closing: {}",
                self.inner.id(),
                err
            );
            return;
        }
        if let Err(err) = self.stream.flush_writer().await {
            log::warn!(
                "#{} R-T9: failed to flush CloseReason before closing: {}",
                self.inner.id(),
                err
            );
        }
    }

    fn next_cm_file_authority(&mut self) -> Result<u64, String> {
        self.cm_file_authority_counter = self
            .cm_file_authority_counter
            .checked_add(1)
            .ok_or_else(|| "connection file authority exhausted".to_owned())?;
        Ok(self.cm_file_authority_counter)
    }

    fn reserve_cm_file_request(
        &mut self,
        authority: CmFileRequestAuthority,
    ) -> Result<u64, String> {
        if self.cm_file_requests.len() >= MAX_PENDING_CM_FILE_REQUESTS {
            return Err(format!(
                "too many pending connection file requests (limit {})",
                MAX_PENDING_CM_FILE_REQUESTS
            ));
        }
        let request_id = self.next_cm_file_authority()?;
        if self
            .cm_file_requests
            .insert(request_id, authority)
            .is_some()
        {
            return Err("duplicate connection file request authority".to_owned());
        }
        Ok(request_id)
    }

    fn valid_cm_file_error(error: String) -> String {
        if error.len() <= MAX_CM_FILE_ERROR_BYTES {
            error
        } else {
            "connection manager error exceeded limit".to_owned()
        }
    }

    fn cm_file_directory_to_proto(
        directory: ipc::CmFileDirectory,
        allow_windows_virtual_drives: bool,
    ) -> Result<FileDirectory, String> {
        let mut entries = Vec::new();
        entries.try_reserve_exact(directory.entries.len())
            .map_err(|_| "Not enough memory for directory entries".to_owned())?;
        for entry in directory.entries {
            let entry_type = match entry.entry_type {
                ipc::CmFileEntryType::Directory => FileType::Dir,
                ipc::CmFileEntryType::DirectoryLink => FileType::DirLink,
                ipc::CmFileEntryType::DirectoryDrive => FileType::DirDrive,
                ipc::CmFileEntryType::File => FileType::File,
                ipc::CmFileEntryType::FileLink => FileType::FileLink,
            };
            entries.push(FileEntry {
                entry_type: entry_type.into(),
                name: entry.name,
                is_hidden: entry.is_hidden,
                size: entry.size,
                modified_time: entry.modified_time,
                ..Default::default()
            });
        }
        if allow_windows_virtual_drives {
            for entry in &entries {
                let entry_type = entry
                    .entry_type
                    .enum_value()
                    .map_err(|value| format!("invalid connection manager entry type {value}"))?;
                if entry_type == FileType::DirDrive {
                    let bytes = entry.name.as_bytes();
                    if !cfg!(windows)
                        || directory.path != "/"
                        || bytes.len() != 2
                        || !bytes[0].is_ascii_uppercase()
                        || bytes[1] != b':'
                    {
                        return Err("invalid connection manager drive entry".to_owned());
                    }
                } else {
                    if entry.name.is_empty() {
                        return Err("invalid empty connection manager directory entry".to_owned());
                    }
                    fs::validate_file_name_no_traversal(&entry.name).map_err(|error| {
                        format!("invalid connection manager directory: {}", error)
                    })?;
                }
            }
        } else {
            if entries
                .iter()
                .any(|entry| entry.entry_type.enum_value().ok() == Some(FileType::DirDrive))
            {
                return Err("unexpected connection manager drive entry".to_owned());
            }
            fs::validate_transfer_file_list(&entries).map_err(|error| format!("invalid connection manager directory: {}", error))?;
        }
        let directory = FileDirectory {
            id: directory.id,
            path: directory.path,
            entries,
            piece: directory.piece.map(Into::into).into(),
            ..Default::default()
        };
        let serialized_len = directory.compute_size();
        if serialized_len > fs::MAX_FILE_ENUM_SERIALIZED_BYTES as u64 {
            return Err(format!(
                "connection manager directory exceeds {} serialized bytes",
                fs::MAX_FILE_ENUM_SERIALIZED_BYTES
            ));
        }
        Ok(directory)
    }

    fn active_cm_write_generation(&self, id: i32, kind: &str) -> Option<u64> {
        if self.authorized && self.file_transfer.is_some() {
            if let Some(generation) = active_cm_write_authority_generation(&self.cm_write_jobs, id)
            {
                return Some(generation);
            }
        }
        log::debug!(
            "Dropping FileResponse::{} for non-file, unknown, or inactive write job id={}, conn_id={}",
            kind,
            id,
            self.inner.id()
        );
        None
    }

    fn begin_cm_write_finalization(
        &mut self,
        id: i32,
        file_num: i32,
        peer_error: Option<String>,
        kind: &str,
    ) -> Option<u64> {
        if !self.authorized || self.file_transfer.is_none() {
            return None;
        }
        let conn_id = self.inner.id();
        let authority = self.cm_write_jobs.get_mut(&id)?;
        if !cm_write_finalization_authorized(&authority.phase, peer_error.is_some()) {
            log::debug!(
                "Dropping FileResponse::{} for out-of-phase write job id={}, conn_id={}",
                kind,
                id,
                conn_id
            );
            return None;
        }
        let generation = authority.generation;
        authority.phase = CmWritePhase::Finalizing {
            file_num,
            peer_error,
        };
        Some(generation)
    }

    fn begin_cm_write_cancellation(&mut self, id: i32) -> Option<u64> {
        if !self.authorized || self.file_transfer.is_none() {
            return None;
        }
        let authority = self.cm_write_jobs.get_mut(&id)?;
        if matches!(
            authority.phase,
            CmWritePhase::Cancelling { .. } | CmWritePhase::Finalizing { .. }
        ) {
            return None;
        }
        let generation = authority.generation;
        authority.phase = CmWritePhase::Cancelling {
            pending_peer_error: None,
        };
        Some(generation)
    }

    fn consume_cm_write_confirmation(&mut self, id: i32, file_num: i32) -> Option<u64> {
        let authority = self.cm_write_jobs.get_mut(&id)?;
        if !matches!(
            authority.phase,
            CmWritePhase::AwaitingPeerConfirm {
                file_num: expected_file_num,
            } if expected_file_num == file_num
        ) {
            return None;
        }
        authority.phase = CmWritePhase::Active;
        Some(authority.generation)
    }

    async fn handle_cm_file_response(&mut self, envelope: ipc::CmFileResponse) {
        if !cm_file_response_session_authorized(
            self.authorized,
            self.file_transfer.is_some(),
            self.inner.id(),
            &self.cm_auth_token,
            envelope.conn_id,
            &envelope.cm_auth_token,
        ) {
            log::warn!("Rejected connection-manager file response without exact session authority");
            return;
        }

        match *envelope.response {
            ipc::CmFileResponseKind::ReadDirectory {
                request_id,
                path,
                result,
            } => {
                if !matches!(
                    self.cm_file_requests.get(&request_id),
                    Some(CmFileRequestAuthority::ReadDirectory { .. })
                ) {
                    return;
                }
                let Some(CmFileRequestAuthority::ReadDirectory {
                    id,
                    path: expected_path,
                }) = self.cm_file_requests.remove(&request_id)
                else {
                    return;
                };
                if path != expected_path {
                    self.send(fs::new_folder_error(
                        expected_path,
                        "connection manager response path mismatch",
                    ))
                    .await;
                    return;
                }
                let expected_result_path = (!expected_path.is_empty())
                    .then(|| fs::get_string(&fs::get_path(&expected_path)));
                match result.and_then(|directory| {
                    if expected_result_path
                        .as_ref()
                        .is_some_and(|expected| directory.path != *expected)
                    {
                        return Err("connection manager directory path mismatch".to_owned());
                    }
                    Self::cm_file_directory_to_proto(directory, expected_path == "/")
                }) {
                    Ok(directory) if directory.id == id => {
                        let mut response = FileResponse::new();
                        response.set_dir(directory);
                        let mut message = Message::new();
                        message.set_file_response(response);
                        self.send(message).await;
                    }
                    Ok(_) => {
                        self.send(fs::new_folder_error(
                            expected_path,
                            "connection manager response id mismatch",
                        ))
                        .await
                    }
                    Err(error) => {
                        self.send(fs::new_folder_error(
                            expected_path,
                            Self::valid_cm_file_error(error),
                        ))
                        .await
                    }
                }
            }
            ipc::CmFileResponseKind::ReadEmptyDirectories {
                request_id,
                path,
                result,
            } => {
                if !matches!(
                    self.cm_file_requests.get(&request_id),
                    Some(CmFileRequestAuthority::ReadEmptyDirectories { .. })
                ) {
                    return;
                }
                let Some(CmFileRequestAuthority::ReadEmptyDirectories {
                    path: expected_path,
                }) = self.cm_file_requests.remove(&request_id)
                else {
                    return;
                };
                if path != expected_path {
                    self.send(fs::new_error(
                        0,
                        "connection manager response path mismatch",
                        0,
                    ))
                    .await;
                    return;
                }
                match result.and_then(|directories| {
                    let mut converted = Vec::new();
                    converted.try_reserve_exact(directories.len())
                        .map_err(|_| "Not enough memory for directories".to_owned())?;
                    for directory in directories {
                        converted.push(Self::cm_file_directory_to_proto(directory, false)?);
                    }
                    Ok(converted)
                }) {
                    Ok(empty_dirs) => {
                        let mut response = FileResponse::new();
                        response.set_empty_dirs(ReadEmptyDirsResponse {
                            path,
                            empty_dirs,
                            ..Default::default()
                        });
                        let mut message = Message::new();
                        message.set_file_response(response);
                        self.send(message).await;
                    }
                    Err(error) => {
                        self.send(fs::new_error(0, Self::valid_cm_file_error(error), 0))
                            .await
                    }
                }
            }
            ipc::CmFileResponseKind::Operation {
                request_id,
                operation,
                result,
            } => {
                if !matches!(
                    self.cm_file_requests.get(&request_id),
                    Some(CmFileRequestAuthority::Operation {
                        operation: expected_operation,
                        ..
                    }) if expected_operation == &operation
                ) {
                    return;
                }
                let Some(CmFileRequestAuthority::Operation {
                    id,
                    file_num,
                    operation: _,
                }) = self.cm_file_requests.remove(&request_id)
                else {
                    return;
                };
                match result {
                    Ok(()) => self.send(fs::new_done(id, file_num)).await,
                    Err(error) => {
                        let error = Self::valid_cm_file_error(error);
                        // The window got its entry with the request.
                        let log = self
                            .file_remove_log_control
                            .on_failure(id, operation, &error);
                        self.send_to_cm(log).await;
                        self.send(fs::new_error(id, error, file_num)).await
                    }
                }
            }
            ipc::CmFileResponseKind::AllFiles { request_id, result } => {
                if !matches!(
                    self.cm_file_requests.get(&request_id),
                    Some(CmFileRequestAuthority::AllFiles { .. })
                ) {
                    return;
                }
                let Some(CmFileRequestAuthority::AllFiles { id, path }) =
                    self.cm_file_requests.remove(&request_id)
                else {
                    return;
                };
                match result
                    .and_then(|directory| Self::cm_file_directory_to_proto(directory, false))
                {
                    Ok(directory) if directory.id == id && directory.path == path => {
                        let mut response = FileResponse::new();
                        response.set_dir(directory);
                        let mut message = Message::new();
                        message.set_file_response(response);
                        self.send(message).await;
                    }
                    Ok(_) => {
                        self.send(fs::new_error(
                            id,
                            "connection manager response id mismatch",
                            -1,
                        ))
                        .await
                    }
                    Err(error) => {
                        self.send(fs::new_error(id, Self::valid_cm_file_error(error), -1))
                            .await
                    }
                }
            }
            ipc::CmFileResponseKind::ReadJobInit {
                id,
                generation,
                result,
            } => {
                let Some(authority) = self.cm_read_jobs.get_mut(&id) else {
                    return;
                };
                if authority.generation != generation
                    || !matches!(authority.phase, CmReadPhase::Initializing)
                {
                    return;
                }
                match result
                    .and_then(|directory| Self::cm_file_directory_to_proto(directory, false))
                {
                    Ok(directory) if directory.id == id && authority.admit_list(&directory) => {
                        authority.phase = CmReadPhase::Reading {
                            file_num: authority.first_file_num,
                        };
                        self.send(fs::new_list(directory)).await;
                        self.file_transferred = true;
                    }
                    Ok(_) => {
                        let error = "connection manager read job metadata mismatch";
                        self.refuse_manager_read(id, 0, error).await;
                    }
                    Err(error) => {
                        self.refuse_manager_read(id, 0, Self::valid_cm_file_error(error)).await;
                    }
                }
            }
            ipc::CmFileResponseKind::ReadList { id, generation, result } => {
                let Some(authority) = self.cm_read_jobs.get_mut(&id).filter(|job| job.generation == generation) else {
                    return;
                };
                let admitted = result.and_then(|list| Self::cm_file_directory_to_proto(list, false)).and_then(|list| {
                    if list.id == id && authority.admit_list(&list) { Ok(list) }
                    else { Err("connection manager read job metadata mismatch".to_owned()) }
                });
                match admitted {
                    Ok(list) => self.send_manager_read(fs::new_list(list), id, generation).await,
                    Err(error) => {
                        self.refuse_manager_read(id, 0, Self::valid_cm_file_error(error)).await;
                    }
                }
            }
            ipc::CmFileResponseKind::ReadBlock {
                id,
                generation,
                file_num,
                data,
                compressed,
            } => {
                if !self.advance_cm_read(id, generation, file_num) {
                    return self.refuse_read_out_of_turn(id, generation, file_num).await;
                }
                if data.len() > ipc::CM_FILE_BLOCK_MAX_FRAME_BYTES {
                    let error = "connection manager file block exceeded limit";
                    return self.refuse_manager_read(id, file_num, error).await;
                }
                let mut block = FileTransferBlock::new();
                block.id = id;
                block.file_num = file_num;
                block.data = data;
                block.compressed = compressed;
                self.send_manager_read(fs::new_block(block), id, generation).await;
            }
            ipc::CmFileResponseKind::ReadAhead { id, generation, files } => {
                if self.cm_read_jobs.get(&id).map_or(true, |job| job.generation != generation) { return; }
                let mut response = FileResponse::new();
                response.set_ahead(FileTransferAhead { id, files: ipc::files_ahead(files), ..Default::default() });
                let mut message = Message::new();
                message.set_file_response(response);
                self.send_manager_read(message, id, generation).await;
            }
            ipc::CmFileResponseKind::ReadBundle { id, generation, files, sizes, data, compressed } => {
                let (Some(first), Some(last)) = (files.first().copied(), files.last().copied()) else {
                    return self.refuse_read_out_of_turn(id, generation, -1).await;
                };
                if !self.advance_cm_read(id, generation, first) || !self.advance_cm_read(id, generation, last) {
                    return self.refuse_read_out_of_turn(id, generation, first).await;
                }
                if data.len() > ipc::CM_FILE_BLOCK_MAX_FRAME_BYTES {
                    let error = "connection manager file block exceeded limit";
                    return self.refuse_manager_read(id, first, error).await;
                }
                let mut response = FileResponse::new();
                response.set_bundle(FileTransferBundle { id, files, sizes, data, compressed, ..Default::default() });
                let mut message = Message::new();
                message.set_file_response(response);
                self.send_manager_read(message, id, generation).await;
            }
            ipc::CmFileResponseKind::ReadDone {
                id,
                generation,
                file_num,
            } => {
                if !self.remove_cm_read_authority(id, generation, file_num, true) {
                    return;
                }
                self.send(fs::new_done(id, file_num)).await;
            }
            ipc::CmFileResponseKind::ReadError {
                id,
                generation,
                file_num,
                error,
                continues,
            } => {
                if continues {
                    // Files that are not in the list have no number.
                    let known = if file_num < 0 {
                        self.cm_read_jobs.get(&id).map_or(false, |job| job.generation == generation)
                    } else {
                        self.advance_cm_read(id, generation, file_num)
                    };
                    if known {
                        let message = fs::new_file_error(id, Self::valid_cm_file_error(error), file_num);
                        self.send_manager_read(message, id, generation).await;
                    } else {
                        self.refuse_read_out_of_turn(id, generation, file_num).await;
                    }
                    return;
                }
                if !self.remove_cm_read_authority(id, generation, file_num, false) {
                    return;
                }
                self.send(fs::new_error(
                    id,
                    Self::valid_cm_file_error(error),
                    file_num,
                ))
                .await;
            }
            ipc::CmFileResponseKind::ReadDigest {
                id,
                generation,
                file_num,
                last_modified,
                file_size,
                is_resume,
            } => {
                if !self.begin_cm_read_confirmation(id, generation, file_num) {
                    return self.refuse_read_out_of_turn(id, generation, file_num).await;
                }
                let digest = FileTransferDigest {
                    id,
                    file_num,
                    last_modified,
                    file_size,
                    is_upload: false,
                    is_resume,
                    ..Default::default()
                };
                let mut response = FileResponse::new();
                response.set_digest(digest);
                let mut message = Message::new();
                message.set_file_response(response);
                self.send_manager_read(message, id, generation).await;
            }
            ipc::CmFileResponseKind::WriteFailed {
                id,
                generation,
                file_num,
                error,
            } => {
                if !self.remove_failed_cm_write_authority(id, generation) {
                    return;
                }
                self.send(fs::new_error(
                    id,
                    Self::valid_cm_file_error(error),
                    file_num,
                ))
                .await;
            }
            ipc::CmFileResponseKind::WriteAheadAnswers { id, generation, files, answers, saved } => {
                if self.cm_write_jobs.get(&id).map_or(false, |job| job.generation == generation) {
                    let mut action = FileAction::new();
                    action.set_ahead_answers(FileAheadAnswers { saved, ..ipc::answers_ahead(id, files, answers) });
                    let mut message = Message::new();
                    message.set_file_action(action);
                    self.send(message).await;
                }
            }
            ipc::CmFileResponseKind::Start { id, generation, file_num, offset, is_read } => {
                let known = if is_read { self.cm_read_jobs.get(&id).map(|job| job.generation) }
                    else { self.cm_write_jobs.get(&id).map(|job| job.generation) };
                if known == Some(generation) {
                    self.send(fs::new_start(FileTransferStart { id, file_num, offset, ..Default::default() })).await;
                }
            }
            ipc::CmFileResponseKind::WriteSkipped { id, generation, file_num, reason } => {
                if self.cm_write_jobs.get(&id).map_or(false, |job| job.generation == generation) {
                    self.send(fs::new_file_error(id, Self::valid_cm_file_error(reason), file_num)).await;
                }
            }
            ipc::CmFileResponseKind::WriteRenamed { id, generation, names } => {
                if self.cm_write_jobs.get(&id).map_or(false, |job| job.generation == generation) {
                    let mut message = fs::new_file_error(id, "", -1);
                    message.mut_file_response().mut_error().changed_names = Some(ipc::changed_names_message(names)).into();
                    self.send(message).await;
                }
            }
            ipc::CmFileResponseKind::WriteCancelled {
                id,
                generation,
                file_num,
                result,
            } => {
                let Some(authority) = self.cm_write_jobs.get(&id) else {
                    return;
                };
                if !cm_write_cancellation_authorized(authority, generation) {
                    return;
                }
                let CmWritePhase::Cancelling { pending_peer_error } = &authority.phase else {
                    return;
                };
                let pending_peer_error = pending_peer_error.clone();
                self.cm_write_jobs.remove(&id);
                if let Some((file_num, error)) =
                    cm_write_cancellation_outcome(pending_peer_error, file_num, result)
                {
                    self.send(fs::new_error(
                        id,
                        Self::valid_cm_file_error(error),
                        file_num,
                    ))
                    .await;
                }
            }
            ipc::CmFileResponseKind::WriteFinalized {
                id,
                generation,
                result,
            } => {
                let Some(authority) = self.cm_write_jobs.get(&id) else {
                    return;
                };
                if authority.generation != generation {
                    return;
                }
                let CmWritePhase::Finalizing {
                    file_num,
                    peer_error,
                } = &authority.phase
                else {
                    return;
                };
                let file_num = *file_num;
                let peer_error = peer_error.clone();
                self.cm_write_jobs.remove(&id);
                match (result, peer_error) {
                    (Ok(()), None) => self.send(fs::new_done(id, file_num)).await,
                    (Ok(()), Some(error)) => self.send(fs::new_error(id, error, file_num)).await,
                    (Err(error), _) => {
                        self.send(fs::new_error(
                            id,
                            Self::valid_cm_file_error(error),
                            file_num,
                        ))
                        .await
                    }
                }
            }
            ipc::CmFileResponseKind::WriteDigest {
                id,
                generation,
                request_id,
                file_num,
                result,
            } => {
                let Some(authority) = self.cm_write_jobs.get_mut(&id) else {
                    return;
                };
                if authority.generation != generation
                    || !matches!(
                        authority.phase,
                        CmWritePhase::CheckingDigest {
                            request_id: expected_request_id,
                            file_num: expected_file_num,
                        } if expected_request_id == request_id && expected_file_num == file_num
                    )
                {
                    return;
                }
                match result {
                    ipc::CmWriteDigestResult::SendConfirm { skip } => {
                        authority.phase = CmWritePhase::Active;
                        let request = FileTransferSendConfirmRequest {
                            id,
                            file_num,
                            union: if skip {
                                Some(file_transfer_send_confirm_request::Union::Skip(true))
                            } else {
                                Some(file_transfer_send_confirm_request::Union::OffsetBlk(0))
                            },
                            ..Default::default()
                        };
                        self.send(fs::new_send_confirm(request)).await;
                    }
                    ipc::CmWriteDigestResult::Digest {
                        last_modified,
                        file_size,
                        is_identical,
                        transferred_size,
                        exists,
                    } => {
                        authority.phase = CmWritePhase::AwaitingPeerConfirm { file_num };
                        let digest = FileTransferDigest {
                            id,
                            file_num,
                            last_modified,
                            file_size,
                            is_upload: true,
                            is_identical,
                            transferred_size,
                            exists,
                            ..Default::default()
                        };
                        let mut response = FileResponse::new();
                        response.set_digest(digest);
                        let mut message = Message::new();
                        message.set_file_response(response);
                        self.send(message).await;
                    }
                    ipc::CmWriteDigestResult::Error(error) => {
                        authority.phase = CmWritePhase::Cancelling {
                            pending_peer_error: Some((file_num, Self::valid_cm_file_error(error))),
                        };
                        if let Err(cancel_error) = self.cancel_manager_write(id, generation).await {
                            self.cm_write_jobs.remove(&id);
                            self.send(fs::new_error(id, cancel_error, file_num)).await;
                        }
                    }
                }
            }
        }
    }

    fn advance_cm_read(&mut self, id: i32, generation: u64, file_num: i32) -> bool {
        let Some(authority) = self.cm_read_jobs.get_mut(&id) else {
            return false;
        };
        if authority.generation != generation || !cm_read_progress_authorized(authority, file_num) {
            return false;
        }
        authority.phase = CmReadPhase::Reading { file_num };
        true
    }

    fn begin_cm_read_confirmation(&mut self, id: i32, generation: u64, file_num: i32) -> bool {
        if !self.advance_cm_read(id, generation, file_num) {
            return false;
        }
        let Some(authority) = self.cm_read_jobs.get_mut(&id) else {
            return false;
        };
        authority.phase = CmReadPhase::AwaitingPeerConfirm { file_num };
        true
    }

    fn consume_cm_read_confirmation(&mut self, id: i32, file_num: i32, skip: bool) -> Option<u64> {
        let authority = self.cm_read_jobs.get_mut(&id)?;
        if !matches!(
            authority.phase,
            CmReadPhase::AwaitingPeerConfirm {
                file_num: expected_file_num,
            } if expected_file_num == file_num
        ) {
            return None;
        }
        let next_file_num = if skip {
            file_num.checked_add(1)?
        } else {
            file_num
        };
        if !cm_read_file_num_authorized(authority, next_file_num, true) {
            return None;
        }
        authority.phase = CmReadPhase::Reading {
            file_num: next_file_num,
        };
        Some(authority.generation)
    }

    fn remove_cm_read_authority(
        &mut self,
        id: i32,
        generation: u64,
        file_num: i32,
        done: bool,
    ) -> bool {
        let Some(authority) = self.cm_read_jobs.get(&id) else {
            return false;
        };
        if authority.generation != generation
            || !cm_read_terminal_authorized(authority, file_num, done)
        {
            return false;
        }
        self.cm_read_jobs.remove(&id);
        true
    }

    fn remove_failed_cm_write_authority(&mut self, id: i32, generation: u64) -> bool {
        let Some(authority) = self.cm_write_jobs.get(&id) else {
            return false;
        };
        if !cm_write_failure_authorized(authority, generation) {
            return false;
        }
        self.cm_write_jobs.remove(&id);
        true
    }

    fn active_read_job_count(&self) -> usize {
        self.cm_read_jobs.len() + self.file_confirmations.len()
            + self.read_jobs.iter().filter(|job| !job.is_last_job).count()
    }

    fn has_read_job_id(&self, id: i32) -> bool {
        self.cm_read_jobs.contains_key(&id) || self.file_confirmations.contains(id)
            || self.read_jobs.iter().any(|job| job.id() == id)
    }

    fn ensure_can_start_read_job(&self, id: i32) -> Result<(), String> {
        if self.cm_file_job_ids_seen.contains(&id)
            || self.has_read_job_id(id)
            || self.cm_write_jobs.contains_key(&id)
        {
            return Err(format!("duplicate file transfer job id {}", id));
        }
        if self.active_read_job_count() >= fs::MAX_ACTIVE_FILE_TRANSFER_READ_JOBS_PER_CONN {
            return Err(format!(
                "too many active read jobs for connection (limit {})",
                fs::MAX_ACTIVE_FILE_TRANSFER_READ_JOBS_PER_CONN
            ));
        }
        Ok(())
    }

    fn reserve_cm_read_job(
        &mut self,
        id: i32,
        path: String,
        first_file_num: i32,
    ) -> Result<u64, String> {
        self.ensure_can_start_read_job(id)?;
        let generation = self.next_cm_file_authority()?;
        if !self.cm_file_job_ids_seen.insert(id) {
            return Err(format!("reused read job id {}", id));
        }
        if self
            .cm_read_jobs
            .insert(
                id,
                CmReadAuthority {
                    generation,
                    phase: CmReadPhase::Initializing,
                    path,
                    first_file_num,
                    file_count: None,
                    list_goes_on: false,
                    ahead: false,
                },
            )
            .is_some()
        {
            return Err(format!("duplicate read job id {}", id));
        }
        Ok(generation)
    }

    fn reserve_write_job(&mut self, id: i32) -> Result<u64, String> {
        if self.cm_file_job_ids_seen.contains(&id)
            || self.cm_write_jobs.contains_key(&id)
            || self.has_read_job_id(id)
        {
            return Err(format!("duplicate file transfer job id {}", id));
        }
        if self.cm_write_jobs.len() >= fs::MAX_ACTIVE_FILE_TRANSFER_WRITE_JOBS_PER_CONN {
            return Err(format!(
                "too many active write jobs for connection (limit {})",
                fs::MAX_ACTIVE_FILE_TRANSFER_WRITE_JOBS_PER_CONN
            ));
        }
        let generation = self.next_cm_file_authority()?;
        if !self.cm_file_job_ids_seen.insert(id) {
            return Err(format!("reused write job id {}", id));
        }
        if self
            .cm_write_jobs
            .insert(
                id,
                CmWriteAuthority {
                    generation,
                    phase: CmWritePhase::Active,
                },
            )
            .is_some()
        {
            return Err(format!("duplicate write job id {}", id));
        }
        Ok(generation)
    }

    async fn process_new_read_job(&mut self, mut job: fs::TransferJob) {
        self.send(fs::new_list(job.list_for_receiver())).await;
        job.is_remote = true;
        job.conn_id = self.inner.id();
        self.read_jobs.push(job);
        self.file_timer = crate::rustdesk_interval(time::interval(crate::common::FILE_CLOCK));
    }

    async fn read_empty_dirs(
        &mut self,
        dir: &str,
        include_hidden: bool,
    ) -> Result<(), String> {
        let dir = dir.to_string();
        let request_id =
            self.reserve_cm_file_request(CmFileRequestAuthority::ReadEmptyDirectories {
                path: dir.clone(),
            })?;
        if let Err(error) = self
            .send_fs(ipc::FS::ReadEmptyDirs {
                dir,
                include_hidden,
                request_id,
            })
            .await
        {
            self.cm_file_requests.remove(&request_id);
            return Err(error);
        }
        Ok(())
    }

    async fn read_dir(&mut self, dir: &str, include_hidden: bool) -> Result<(), String> {
        let request_id = self.reserve_cm_file_request(CmFileRequestAuthority::ReadDirectory {
            id: 0,
            path: dir.to_owned(),
        })?;
        let dir = dir.to_string();
        if let Err(error) = self
            .send_fs(ipc::FS::ReadDir {
                dir,
                include_hidden,
                request_id,
            })
            .await
        {
            self.cm_file_requests.remove(&request_id);
            return Err(error);
        }
        Ok(())
    }

    /// Create a new read job and start processing it (Connection-side).
    ///
    /// This is a generic Connection-side read job creation helper used for
    /// generic file transfers on non-Windows platforms.
    ///
    /// On Windows, generic file reads are delegated to CM via `start_read_job()` in
    /// `src/ui_cm_interface.rs` for elevated access.
    ///
    /// Both Connection-side and CM-side implementations use `TransferJob::new_read()`
    /// with similar parameters. When modifying job creation logic, ensure both paths
    /// stay in sync.
    async fn create_and_start_read_job(
        &mut self,
        id: i32,
        job_type: fs::JobType,
        source_path: PathBuf,
        file_num: i32,
        include_hidden: bool,
        overwrite_detection: bool,
        pieces: Option<fs::Pieces>,
        ahead: bool,
    ) {
        if let Err(msg) = self.ensure_can_start_read_job(id) {
            self.send(fs::new_error(id, msg, -1)).await;
            return;
        }
        let _metadata_scan_permit = match crate::ui_cm_interface::try_acquire_file_metadata_scan() {
            Ok(permit) => permit,
            Err(msg) => {
                self.send(fs::new_error(id, msg, -1)).await;
                return;
            }
        };
        let listed = tokio::task::spawn_blocking(move || if let Some(pieces) = pieces {
            fs::TransferJob::new_read_in_pieces(id, job_type, String::new(), source_path, file_num, include_hidden,
                false, overwrite_detection, pieces)
        } else {
            fs::TransferJob::new_read(id, job_type, String::new(), source_path, file_num, include_hidden, false,
                overwrite_detection)
        }).await;
        match listed.map_err(Into::into).and_then(|job| job) {
            Err(err) => {
                self.send(fs::new_error(id, fs::explain(&err, fs::Task::Read), 0)).await;
            }
            Ok(mut job) => {
                if ahead { job.announce_ahead(); }
                self.process_new_read_job(job).await;
            }
        }
    }

    fn record_controlled_file_flow_failure(
        &mut self,
        context: ControlledFileWriteContext,
        error: impl Into<String>,
    ) {
        let error = error.into();
        log::error!(
            "controlled {} failed before peer operation completion (job={:?}, file={}): {}",
            context.operation,
            context.job_id,
            context.file_num,
            error
        );
        if self.file_flow_failure.is_none() {
            self.file_flow_failure = Some((context, error));
        }
    }

    #[inline]
    /// Lets the connection manager go on with files whose last messages the line has taken.
    async fn report_taken_reads(&mut self) {
        for (id, generation) in std::mem::take(&mut self.taken_reads) {
            if self.cm_read_jobs.get(&id).map_or(true, |job| job.generation != generation) {
                continue;
            }
            let conn_id = self.inner.id();
            if let Err(error) = self.send_fs(ipc::FS::ReadTaken { id, conn_id, generation }).await {
                self.cm_read_jobs.remove(&id);
                self.send(fs::new_error(id, error, -1)).await;
            }
        }
    }

    /// Ends a read job of the connection manager. The manager has to hear of it, because what such a job has on the
    /// way keeps the places of the others.
    async fn cancel_manager_read(&mut self, id: i32) {
        let Some(authority) = self.cm_read_jobs.remove(&id) else { return };
        let cancel = ipc::FS::CancelRead { id, conn_id: self.inner.id(), generation: authority.generation };
        if let Err(error) = self.send_fs(cancel).await {
            log::warn!("Failed to cancel CM read job {id}: {error}");
        }
    }

    async fn refuse_manager_read(&mut self, id: i32, file_num: i32, error: impl std::string::ToString) {
        self.cancel_manager_read(id).await;
        self.send(fs::new_error(id, error, file_num)).await;
    }

    /// A job that was cancelled can still have messages on the way. Every other one that does not fit ends its job.
    async fn refuse_read_out_of_turn(&mut self, id: i32, generation: u64, file_num: i32) {
        if self.cm_read_jobs.get(&id).map_or(false, |job| job.generation == generation) {
            self.refuse_manager_read(id, file_num, "connection manager read a file out of turn").await;
        }
    }

    /// Sends a step of a file that the connection manager reads.
    /// Passes a message of a read job on. The manager hears when the line has taken it, and stops after some messages of which
    /// it hears nothing.
    async fn send_manager_read(&mut self, msg: Message, id: i32, generation: u64) {
        let Some(mut context) = controlled_file_response_context(&msg) else { return };
        context.job_id = Some(id);
        context.kind = ControlledFileWriteKind::ManagerRead { generation };
        if let Err(error) = enqueue_controlled_file_message(
            &mut self.file_writes,
            &mut self.stream,
            &msg,
            context.clone(),
        )
        .await
        {
            self.record_controlled_file_flow_failure(context, error);
        }
    }

    async fn send(&mut self, msg: Message) {
        if let Some(context) = controlled_file_response_context(&msg) {
            if let Err(error) = enqueue_controlled_file_message(
                &mut self.file_writes,
                &mut self.stream,
                &msg,
                context.clone(),
            )
            .await
            {
                self.record_controlled_file_flow_failure(context, error);
            }
            return;
        }
        allow_err!(self.stream.send(&msg).await);
    }

    #[inline]
    async fn send_checked(&mut self, msg: Message) -> ResultType<()> {
        self.stream.send(&msg).await
    }

    pub fn keyed_connections() -> usize {
        session_place::keyed_connections()
    }

    // R-X9 (slices 2-4): the portable-service running-state half of this check is excised.
    // The portable SYSTEM helper is gone, so `portable_client::running()` is permanently
    // false; the `CmShowElevation` prompt send and the `portable_service_running` misc
    // (proto field 20, also excised) are removed. The UAC / foreground-window-elevated
    // status senders are KEPT and unchanged in behavior: their old `!running` guard term
    // was always true on the installed-service fork (portable never ran), so they now send
    // on any value change exactly as before.
    #[cfg(windows)]
    fn portable_check(&mut self) {
        if self.portable.is_installed || !self.is_remote() || !self.keyboard {
            return;
        }
        if self.authorized {
            let p = &mut self.portable;
            let uac = crate::video_service::IS_UAC_RUNNING.lock().unwrap().clone();
            if p.last_uac != uac {
                p.last_uac = uac;
                let mut misc = Misc::new();
                misc.set_uac(uac);
                let mut msg = Message::new();
                msg.set_misc(misc);
                self.inner.send(msg.into());
            }
            let foreground_window_elevated = crate::video_service::IS_FOREGROUND_WINDOW_ELEVATED
                .lock()
                .unwrap()
                .clone();
            if p.last_foreground_window_elevated != foreground_window_elevated {
                p.last_foreground_window_elevated = foreground_window_elevated;
                let mut misc = Misc::new();
                misc.set_foreground_window_elevated(foreground_window_elevated);
                let mut msg = Message::new();
                msg.set_misc(misc);
                self.inner.send(msg.into());
            }
        }
    }

    fn get_auto_disconenct_timer() -> Option<(Instant, u16)> {
        if Config::get_option("allow-auto-disconnect") == "Y" {
            let mut minute: u16 = Config::get_option("auto-disconnect-timeout")
                .parse()
                .unwrap_or(10);
            if minute == 0 {
                minute = 10;
            }
            Some((Instant::now(), minute))
        } else {
            None
        }
    }

    fn update_auto_disconnect_timer(&mut self) {
        self.auto_disconnect_timer
            .as_mut()
            .map(|t| t.0 = Instant::now());
    }


    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    async fn handle_cursor_switch_display(&mut self, pos: CursorPosition) {
        if self.multi_ui_session {
            return;
        }
        let displays = super::display_service::get_sync_displays();
        let d_index = displays.iter().position(|d| {
            let scale = d.scale;
            pos.x >= d.x
                && pos.y >= d.y
                && (pos.x - d.x) as f64 * scale < d.width as f64
                && (pos.y - d.y) as f64 * scale < d.height as f64
        });
        if let Some(d_index) = d_index {
            if self.display_idx != d_index {
                let mut misc = Misc::new();
                misc.set_follow_current_display(d_index as i32);
                let mut msg_out = Message::new();
                msg_out.set_misc(misc);
                self.send(msg_out).await;
            }
        }
    }

    #[inline]
    fn session_key(&self) -> SessionKey {
        SessionKey {
            peer_id: self.lr.my_id.clone(),
            name: self.lr.my_name.clone(),
            session_id: self.lr.session_id,
        }
    }

    // R-S19 (CWE-863): derive every peer-triggerable capability boolean from the authorized
    // AuthConnType. Called once at authorization time, BEFORE any peer LoginRequest option is applied
    // (update_options), so no login-time option can transiently re-grant a capability the session
    // type was not authorized for (the shape of CVE-2026-58056). Under the pinned access-mode=full
    // (R-S16) every boolean is seeded true, so this — not the per-capability flags — is the only real
    // session-type confinement. Remote keeps full control; each narrower type keeps only what it
    // legitimately needs. This is the single source of truth that replaces the ad-hoc, incomplete
    // per-login-branch clears. Verified retained-capability set (all-platform research):
    //   ViewCamera KEEPS audio  -> voice calls (handle_voice_call / is_authed_view_camera_conn sub).
    //   FileTransfer KEEPS file -> file transfer itself. The clipboard, text and files, is Remote-only.
    // Clearing self.audio for FileTransfer/Terminal also closes the outbound host-audio-capture path,
    // because the update_options audio_service subscribe reads audio_enabled() (= self.audio && ...).
    fn confine_capabilities_to_conn_type(&mut self, conn_type: AuthConnType) {
        match conn_type {
            // The sovereign owner's single access-mode=full session (R-S16/§2): full control.
            AuthConnType::Remote => {}
            // File transfer: keeps file; loses desktop input, block-input, privacy, restart,
            // session-recording, host-audio capture, and the clipboard.
            AuthConnType::FileTransfer => {
                self.clipboard = false;
                self.keyboard = false;
                self.block_input = false;
                self.privacy_mode = false;
                self.restart = false;
                self.recording = false;
                self.audio = false;
            }
            // View camera: keeps audio (voice calls); loses desktop input/control, clipboard, file.
            AuthConnType::ViewCamera => {
                self.keyboard = false;
                self.block_input = false;
                self.privacy_mode = false;
                self.restart = false;
                self.clipboard = false;
                self.file = false;
            }
            // Terminal: keeps only its own PTY; loses every desktop/content capability.
            AuthConnType::Terminal => {
                self.keyboard = false;
                self.block_input = false;
                self.privacy_mode = false;
                self.restart = false;
                self.recording = false;
                self.clipboard = false;
                self.file = false;
                self.audio = false;
            }
            // Port forward never reaches app-message dispatch (early-return in on_message); clear all
            // for hygiene so no stale capability lingers on the tunnel connection.
            AuthConnType::PortForward => {
                self.keyboard = false;
                self.block_input = false;
                self.privacy_mode = false;
                self.restart = false;
                self.recording = false;
                self.clipboard = false;
                self.file = false;
                self.audio = false;
            }
        }
    }

    fn is_authed_remote_conn(&self) -> bool {
        if let Some(id) = self.authed_conn_id.as_ref() {
            return id.conn_type() == AuthConnType::Remote;
        }
        false
    }

    fn is_authed_view_camera_conn(&self) -> bool {
        if let Some(id) = self.authed_conn_id.as_ref() {
            return id.conn_type() == AuthConnType::ViewCamera;
        }
        false
    }

    fn authenticated_video_source(&self) -> Option<VideoSource> {
        if self.is_authed_remote_conn() {
            Some(VideoSource::Monitor)
        } else if self.is_authed_view_camera_conn() {
            #[cfg(target_os = "linux")]
            { self.camera_catalog.as_ref().map(|catalog| VideoSource::Camera(catalog.generation())) }
            #[cfg(not(target_os = "linux"))]
            { Some(VideoSource::Camera(0)) }
        } else {
            None
        }
    }

    fn can_drive_voice_call(&self) -> bool {
        #[cfg(target_os = "android")]
        if crate::before_unlock::is_active() {
            return false;
        }
        self.is_authed_remote_conn() || self.is_authed_view_camera_conn()
    }

    #[cfg(feature = "unix-file-copy-paste")]
    async fn handle_file_clip(&mut self, clip: clipboard::ClipboardFile) {
        // The same gate as for the peer's messages, so nothing is sent that it could not answer.
        if !self.can_sub_file_clipboard_service() {
            log::debug!("Dropped a local file-clipboard message: this session exchanges no files");
            return;
        }
        // Maybe we should end the connection, because copy&paste files causes everything to wait.
        allow_err!(
            self.send_file_message(clip)
                .await
        );
    }

    #[inline]
    #[cfg(feature = "unix-file-copy-paste")]
    fn try_empty_file_clipboard(&mut self) {
        try_empty_clipboard_files(ClipboardSide::Host, self.inner.id());
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn update_terminal_persistence(&mut self, persistent: bool) -> ResultType<()> {
        self.terminal_persistent = persistent;
        let Some(lease) = &self.terminal_service_lease else {
            bail!("Terminal service lease is not set while updating persistence");
        };
        lease.set_persistent(persistent)
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn prepare_terminal_service(&mut self) -> ResultType<()> {
        if self.terminal_service_id.is_empty() {
            self.terminal_service_id = terminal_service::generate_service_id();
        }
        let launch_authority = self.select_terminal_launch_authority()?;
        let lease = terminal_service::prepare(
            self.terminal_service_id.clone(),
            self.terminal_persistent,
            launch_authority,
            self.host_end.credential(),
        )?;
        self.terminal_service_id = lease.service_id().to_owned();
        self.terminal_service_lease = Some(lease);
        Ok(())
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    async fn handle_terminal_action(&mut self, action: TerminalAction) -> ResultType<()> {
        let Some(lease) = &self.terminal_service_lease else {
            bail!("Terminal service lease is not set.");
        };
        if let Err(err) = lease.enqueue_action(action) {
            if terminal_service::is_fatal_authority_error(&err) {
                return Err(err);
            }
            let mut response = TerminalResponse::new();
            let mut error = TerminalError::new();
            error.message = "Failed to queue terminal action".to_owned();
            response.set_error(error);
            let mut msg_out = Message::new();
            msg_out.set_terminal_response(response);
            self.send(msg_out).await;
        }

        Ok(())
    }
}

#[cfg(test)]
mod cm_file_response_authority_tests {
    use super::*;

    #[test]
    fn a_failed_removal_is_reported_instead_of_a_finished_one() {
        let mut control = FileRemoveLogControl::new(41);
        for id in [1, 2] {
            control.on_remove_file(FileRemoveFile {
                id,
                path: format!("/file-{id}"),
                ..Default::default()
            });
        }
        let operation = ipc::CmFileOperation::RemoveFile { path: "/file-2".to_owned() };
        let ipc::Data::FileTransferLog((action, log)) =
            control.on_failure(2, operation, "Permission denied")
        else {
            panic!("expected an entry for the window");
        };
        let log: serde_json::Value = serde_json::from_str(&log).unwrap();
        assert_eq!(action, "remove");
        assert_eq!(
            log,
            serde_json::json!({"id": 2, "connId": 41, "path": "/file-2", "dir": false,
                "newName": null, "error": "Permission denied"})
        );
        control.instant -= Duration::from_secs(2);
        assert_eq!(control.on_timer().len(), 1);
    }

    #[test]
    fn request_binding_requires_published_authorized_file_transfer_login() {
        assert!(cm_file_request_session_authorized(true, true, true, true));
        assert!(!cm_file_request_session_authorized(false, true, true, true));
        assert!(!cm_file_request_session_authorized(true, false, true, true));
        assert!(!cm_file_request_session_authorized(true, true, false, true));
        assert!(!cm_file_request_session_authorized(true, true, true, false));
    }

    #[test]
    fn session_binding_requires_exact_file_transfer_connection_and_token() {
        assert!(cm_file_response_session_authorized(
            true,
            true,
            7,
            "session-token",
            7,
            "session-token"
        ));
        assert!(!cm_file_response_session_authorized(
            false,
            true,
            7,
            "session-token",
            7,
            "session-token"
        ));
        assert!(!cm_file_response_session_authorized(
            true,
            false,
            7,
            "session-token",
            7,
            "session-token"
        ));
        assert!(!cm_file_response_session_authorized(
            true,
            true,
            7,
            "session-token",
            8,
            "session-token"
        ));
        assert!(!cm_file_response_session_authorized(
            true,
            true,
            7,
            "session-token",
            7,
            "stale-token"
        ));
    }

    #[test]
    fn read_response_requires_monotonic_file_and_confirmation_phases() {
        let mut authority = CmReadAuthority {
            generation: 10,
            phase: CmReadPhase::Initializing,
            path: "/source".to_owned(),
            first_file_num: 1,
            file_count: Some(3),
            list_goes_on: false,
            ahead: false,
        };
        assert!(!cm_read_progress_authorized(&authority, 1));

        authority.phase = CmReadPhase::Reading { file_num: 1 };
        assert!(cm_read_progress_authorized(&authority, 1));
        assert!(cm_read_progress_authorized(&authority, 2));
        assert!(!cm_read_progress_authorized(&authority, 0));
        assert!(!cm_read_progress_authorized(&authority, 3));
        assert!(!cm_read_terminal_authorized(&authority, 2, true));
        assert!(cm_read_terminal_authorized(&authority, 3, true));
        assert!(cm_read_terminal_authorized(&authority, 2, false));

        authority.phase = CmReadPhase::AwaitingPeerConfirm { file_num: 1 };
        assert!(!cm_read_progress_authorized(&authority, 1));
        assert!(!cm_read_terminal_authorized(&authority, 3, true));
        assert!(cm_read_terminal_authorized(&authority, 1, false));
        assert!(!cm_read_terminal_authorized(&authority, 2, false));
    }

    #[test]
    fn read_lists_continue_only_after_their_files() {
        let list = |first, files, more, path: &str| FileDirectory {
            path: path.to_owned(),
            entries: vec![FileEntry::default(); files],
            piece: Some(FileListPiece { first, more, ..Default::default() }).into(),
            ..Default::default()
        };
        let mut authority = CmReadAuthority {
            generation: 1,
            phase: CmReadPhase::Initializing,
            path: "/a".to_owned(),
            first_file_num: 4,
            file_count: None,
            list_goes_on: false,
            ahead: false,
        };
        // A transfer that goes on starts in the piece in which it stopped.
        assert!(!authority.admit_list(&list(0, 3, true, "/a")) && !authority.admit_list(&list(-1, 9, true, "/a")));
        assert!(authority.admit_list(&list(3, 2, true, "/a")));
        authority.phase = CmReadPhase::Reading { file_num: 4 };
        assert!(cm_read_progress_authorized(&authority, 4) && !cm_read_progress_authorized(&authority, 5));
        // Not finished, although all known files are sent.
        assert!(!cm_read_terminal_authorized(&authority, 5, true));
        for wrong in [list(4, 2, true, "/a"), list(6, 2, true, "/a"), list(5, 2, true, "/b")] {
            assert!(!authority.admit_list(&wrong));
        }
        assert!(authority.admit_list(&list(5, 0, true, "/a")) && authority.admit_list(&list(5, 3, false, "/a")));
        assert!(cm_read_progress_authorized(&authority, 5) && !authority.admit_list(&list(8, 1, false, "/a")));
        authority.phase = CmReadPhase::Reading { file_num: 7 };
        assert!(cm_read_terminal_authorized(&authority, 8, true) && !authority.admit_list(&list(8, 1, false, "/a")));
    }

    #[test]
    fn r_s11fi_write_progress_requires_active_but_failure_requires_only_exact_generation() {
        let mut jobs = HashMap::new();
        jobs.insert(
            4,
            CmWriteAuthority {
                generation: 20,
                phase: CmWritePhase::Active,
            },
        );
        assert_eq!(active_cm_write_authority_generation(&jobs, 4), Some(20));
        assert!(cm_write_failure_authorized(jobs.get(&4).unwrap(), 20));
        assert!(!cm_write_failure_authorized(jobs.get(&4).unwrap(), 21));
        assert!(!cm_write_cancellation_authorized(
            jobs.get(&4).unwrap(),
            20
        ));

        jobs.get_mut(&4).unwrap().phase = CmWritePhase::AwaitingPeerConfirm { file_num: 1 };
        assert_eq!(active_cm_write_authority_generation(&jobs, 4), None);
        assert!(cm_write_failure_authorized(jobs.get(&4).unwrap(), 20));

        jobs.get_mut(&4).unwrap().phase = CmWritePhase::CheckingDigest {
            request_id: 9,
            file_num: 1,
        };
        assert_eq!(active_cm_write_authority_generation(&jobs, 4), None);
        assert!(cm_write_failure_authorized(jobs.get(&4).unwrap(), 20));

        jobs.get_mut(&4).unwrap().phase = CmWritePhase::Finalizing {
            file_num: 1,
            peer_error: None,
        };
        assert_eq!(active_cm_write_authority_generation(&jobs, 4), None);
        assert!(cm_write_failure_authorized(jobs.get(&4).unwrap(), 20));

        jobs.get_mut(&4).unwrap().phase = CmWritePhase::Cancelling {
            pending_peer_error: None,
        };
        assert_eq!(active_cm_write_authority_generation(&jobs, 4), None);
        assert!(cm_write_failure_authorized(jobs.get(&4).unwrap(), 20));
        assert!(cm_write_cancellation_authorized(
            jobs.get(&4).unwrap(),
            20
        ));
        assert!(!cm_write_cancellation_authorized(
            jobs.get(&4).unwrap(),
            21
        ));

        jobs.insert(
            4,
            CmWriteAuthority {
                generation: 21,
                phase: CmWritePhase::Active,
            },
        );
        assert_eq!(active_cm_write_authority_generation(&jobs, 4), Some(21));
    }

    #[test]
    fn write_finalization_accepts_error_while_confirmation_is_pending() {
        assert!(cm_write_finalization_authorized(
            &CmWritePhase::Active,
            false
        ));
        let awaiting = CmWritePhase::AwaitingPeerConfirm { file_num: 2 };
        assert!(!cm_write_finalization_authorized(&awaiting, false));
        assert!(cm_write_finalization_authorized(&awaiting, true));
        let checking = CmWritePhase::CheckingDigest {
            request_id: 3,
            file_num: 2,
        };
        assert!(!cm_write_finalization_authorized(&checking, false));
        assert!(cm_write_finalization_authorized(&checking, true));
        assert!(!cm_write_finalization_authorized(
            &CmWritePhase::Finalizing {
                file_num: 2,
                peer_error: None,
            },
            true
        ));
        assert!(!cm_write_finalization_authorized(
            &CmWritePhase::Cancelling {
                pending_peer_error: None,
            },
            true
        ));
    }

    #[test]
    fn digest_refusal_waits_for_exact_cleanup_outcome() {
        assert_eq!(cm_write_cancellation_outcome(None, 0, Ok(())), None);
        assert_eq!(
            cm_write_cancellation_outcome(None, 0, Err("cleanup failed".to_owned())),
            Some((0, "cleanup failed".to_owned()))
        );
        assert_eq!(
            cm_write_cancellation_outcome(
                None,
                0,
                Err("x".repeat(MAX_CM_FILE_ERROR_BYTES + 1))
            ),
            Some((
                0,
                "the incomplete file could not be removed (details exceeded limit)".to_owned()
            ))
        );
        assert_eq!(
            cm_write_cancellation_outcome(
                Some((2, "digest refused".to_owned())),
                0,
                Ok(())
            ),
            Some((2, "digest refused".to_owned()))
        );
        assert_eq!(
            cm_write_cancellation_outcome(
                Some((2, "digest refused".to_owned())),
                0,
                Err("the incomplete file could not be removed: generation changed".to_owned())
            ),
            Some((
                2,
                "digest refused; the incomplete file could not be removed: generation changed".to_owned()
            ))
        );
        assert_eq!(
            cm_write_cancellation_outcome(
                Some((2, "x".repeat(MAX_CM_FILE_ERROR_BYTES))),
                0,
                Err("cleanup failed".to_owned())
            ),
            Some((
                2,
                "digest refused; the incomplete file could not be removed (details exceeded limit)"
                    .to_owned()
            ))
        );
    }

    #[test]
    fn cm_error_text_is_bounded_before_network_construction() {
        assert_eq!(Connection::valid_cm_file_error("short".to_owned()), "short");
        assert_eq!(
            Connection::valid_cm_file_error("x".repeat(MAX_CM_FILE_ERROR_BYTES + 1)),
            "connection manager error exceeded limit"
        );
    }
}

#[cfg(target_os = "linux")]
fn current_euid() -> u32 {
    unsafe { hbb_common::libc::geteuid() as u32 }
}

#[cfg(target_os = "linux")]
async fn uid_for_username(username: &str) -> ResultType<String> {
    if username.is_empty() {
        bail!("Cannot resolve uid for empty username");
    }
    let lookup_name = username.to_owned();
    let uid = hbb_common::tokio::task::spawn_blocking(move || {
        hbb_common::users::get_user_by_name(&lookup_name).map(|user| user.uid())
    })
    .await
    .map_err(|err| hbb_common::anyhow::anyhow!("Failed to join uid lookup: {}", err))?
    .ok_or_else(|| hbb_common::anyhow::anyhow!("Failed to resolve uid for {}", username))?;
    Ok(uid.to_string())
}

#[cfg(target_os = "linux")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LinuxDesktopReadyWait {
    Wake,
    OwnerClosed,
}

#[cfg(target_os = "linux")]
async fn wait_for_linux_desktop_ready(
    receiver: &mut Option<oneshot::Receiver<()>>,
    ms_timeout: u64,
) -> LinuxDesktopReadyWait {
    let Some(pending) = receiver.as_mut() else {
        time::sleep(Duration::from_millis(ms_timeout)).await;
        return LinuxDesktopReadyWait::Wake;
    };
    match timeout(ms_timeout, pending).await {
        Ok(Err(_)) => {
            receiver.take();
            LinuxDesktopReadyWait::OwnerClosed
        }
        Ok(Ok(())) => {
            receiver.take();
            LinuxDesktopReadyWait::Wake
        }
        Err(_) => LinuxDesktopReadyWait::Wake,
    }
}

#[cfg(target_os = "linux")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LinuxCmStreamReadyWait {
    Ready,
    OwnerClosed,
    TimedOut,
}

#[cfg(target_os = "linux")]
async fn wait_for_linux_cm_stream_ready(
    receiver: oneshot::Receiver<()>,
    ms_timeout: u64,
) -> LinuxCmStreamReadyWait {
    match timeout(ms_timeout, receiver).await {
        Ok(Ok(())) => LinuxCmStreamReadyWait::Ready,
        Ok(Err(_)) => LinuxCmStreamReadyWait::OwnerClosed,
        Err(_) => LinuxCmStreamReadyWait::TimedOut,
    }
}

#[cfg(all(test, target_os = "linux"))]
mod cm_startup_lifecycle_tests {
    use super::*;

    #[tokio::test]
    async fn a_session_goes_on_without_a_manager_and_says_so_once() {
        let (commands, receiver) = mpsc::channel(CM_COMMAND_QUEUE_CAPACITY);
        let mut backlog = CmBacklog::new(receiver);
        let (viewer, mut told) = control_egress_channel();
        let mut without_cm = WithoutCm::GoesOn(Some(viewer));
        for _ in 0..3 {
            for number in 0..5 {
                let text = number.to_string();
                let sent = commands.send(ipc::Data::ChatMessage { text });
                let (sent, waited) = tokio::join!(
                    time::timeout(Duration::from_secs(5), sent),
                    without_cm.goes_on(&mut backlog, anyhow!("no manager"), 0.02),
                );
                sent.expect("the session is held up").unwrap();
                waited.unwrap();
            }
        }
        // The only sender went with the first notice, so the queue ends after it.
        let Some(ControlEgressItem::Message(message)) = told.recv().await else {
            panic!("the viewer was not told");
        };
        let text = &message.message_box().text;
        assert!(text.contains("copying from there") && text.contains("pasting files into it"), "{text}");
        assert!(told.recv().await.is_none());

        // What was said meanwhile reaches the manager that comes at last.
        for number in 0..15 {
            match backlog.recv().await {
                Some(ipc::Data::ChatMessage { text }) => assert_eq!(text, (number % 5).to_string()),
                other => panic!("{other:?}"),
            }
        }
        drop(commands);
        assert!(without_cm.goes_on(&mut backlog, anyhow!("no manager"), 60.).await.is_err());
    }

    #[tokio::test]
    async fn a_file_transfer_ends_without_a_manager() {
        let (_commands, receiver) = mpsc::channel(CM_COMMAND_QUEUE_CAPACITY);
        let mut backlog = CmBacklog::new(receiver);
        let ended = WithoutCm::Ends.goes_on(&mut backlog, anyhow!("no manager"), 60.).await;
        assert_eq!(ended.unwrap_err().to_string(), "no manager");
    }

    /// The managers that a session gets, one after the other.
    struct Managers(mpsc::Receiver<tokio::net::UnixStream>);

    impl CmSource for Managers {
        type Stream = tokio::net::UnixStream;
        const RETRY_SECONDS: f32 = 0.05;

        fn patience(&self) -> Duration {
            Duration::from_millis(300)
        }

        async fn open(&mut self, _: &mut CmBacklog) -> ResultType<OpenCm<Self::Stream>> {
            let stream = self.0.try_recv().map_err(|_| anyhow!("no manager"))?;
            Ok(OpenCm {
                stream: ipc::ConnectionTmpl::new(stream),
                process: Weak::new(),
                peer_identity: crate::ipc::current_linux_process_identity()?,
            })
        }
    }

    struct Session {
        commands: mpsc::Sender<ipc::Data>,
        terminal: oneshot::Sender<crate::ui_cm_interface::CmConnectionTerminal>,
        events: crate::ui_cm_interface::CmEgressReceiver,
        managers: mpsc::Sender<tokio::net::UnixStream>,
        bridge: tokio::task::JoinHandle<ResultType<()>>,
    }

    impl Session {
        fn new(conn_id: i32, without_cm: WithoutCm) -> Self {
            Self::with_manager(conn_id, without_cm, false)
        }

        fn with_manager(conn_id: i32, without_cm: WithoutCm, only_shows: bool) -> Self {
            let (commands, rx_to_cm) = mpsc::channel(CM_COMMAND_QUEUE_CAPACITY);
            let (terminal, cm_terminal) = oneshot::channel();
            let (tx_from_cm, events) = crate::ui_cm_interface::cm_egress_channel();
            let (managers, source) = mpsc::channel(1);
            let bridge = async move {
                // Whoever waits for the first manager is not part of these tests.
                let (bootstrap, _bootstrap_complete) = oneshot::channel();
                let token = "token".to_owned();
                start_ipc(
                    Managers(source), rx_to_cm, cm_terminal, tx_from_cm, None, conn_id, token, bootstrap,
                    without_cm, only_shows,
                )
                .await
            };
            Self { commands, terminal, events, managers, bridge: tokio::spawn(bridge) }
        }

        async fn next_manager(&self) -> Manager {
            let (session, manager) = tokio::net::UnixStream::pair().unwrap();
            self.managers.send(session).await.unwrap();
            Manager(ipc::ConnectionTmpl::new(manager))
        }

        async fn tell(&self, data: ipc::Data) {
            let sent = time::timeout(Duration::from_secs(5), self.commands.send(data));
            sent.await.expect("the session is held up").unwrap();
        }

        async fn hears_that_the_manager_is_lost(&mut self) {
            let event = time::timeout(Duration::from_secs(5), self.events.recv()).await.unwrap();
            assert!(matches!(
                event,
                Some(crate::ui_cm_interface::CmEgressItem::Data(ipc::Data::CmLost))
            ));
        }
    }

    const ONLY_SHOWN: i32 = 6_300_009;

    struct Manager(ipc::ConnectionTmpl<tokio::net::UnixStream>);

    impl Manager {
        async fn hears(&mut self) -> String {
            let data = time::timeout(Duration::from_secs(10), self.0.next()).await;
            match data.expect("the manager hears nothing").unwrap().unwrap() {
                ipc::Data::Login { id, only_shown, .. } => {
                    self.0.send(&ipc::Data::CmReady).await.unwrap();
                    assert_eq!(only_shown, id == ONLY_SHOWN);
                    format!("login {id}")
                }
                ipc::Data::ClipboardFileEnabled(enabled) => format!("files {enabled}"),
                ipc::Data::ChatMessage { text } => text,
                ipc::Data::VoiceCallEvent(_) => "call".to_owned(),
                ipc::Data::Disconnected | ipc::Data::Close => "end".to_owned(),
                other => panic!("{other:?}"),
            }
        }
    }

    fn login(id: i32) -> ipc::Data {
        ipc::Data::Login {
            id,
            is_file_transfer: false,
            is_view_camera: false,
            is_terminal: false,
            only_shown: id == ONLY_SHOWN,
            peer_id: String::new(),
            name: String::new(),
            authorized: true,
            connected_at: None,
            port_forward: String::new(),
            conn_type: ipc::CmAuthConnType::Remote,
            keyboard: true,
            clipboard: true,
            audio: true,
            file: true,
            file_transfer_enabled: true,
            privacy_mode: false,
            cm_auth_token: "token".to_owned(),
        }
    }

    fn chat(text: &str) -> ipc::Data {
        ipc::Data::ChatMessage { text: text.to_owned() }
    }

    #[tokio::test]
    async fn a_manager_has_no_say_in_a_session_with_administrator_rights() {
        const ID: i32 = 6_300_010;
        let forged = |token: &str| {
            ipc::Data::CmFileResponse(ipc::CmFileResponse {
                conn_id: ID,
                cm_auth_token: token.to_owned(),
                response: Box::new(ipc::CmFileResponseKind::ReadDone { id: 1, generation: 1, file_num: 0 }),
            })
        };
        for only_shows in [false, true] {
            let mut session = Session::with_manager(ID, WithoutCm::GoesOn(None), only_shows);
            let mut manager = session.next_manager().await;
            session.tell(login(ID)).await;
            assert_eq!(manager.hears().await, format!("login {ID}"));
            // Whoever reaches into the manager knows this token.
            manager.0.send(&forged("token")).await.unwrap();
            if only_shows {
                // As the button of the manager does, and an error that only this program itself can have.
                for data in [ipc::Data::Close, ipc::Data::CmErr("gone".to_owned()), chat("nobody asked")] {
                    manager.0.send(&data).await.unwrap();
                }
                // It is still told what happens.
                session.tell(chat("shown")).await;
                assert_eq!(manager.hears().await, "shown");
                let heard = time::timeout(Duration::from_millis(300), session.events.recv()).await;
                assert!(heard.is_err(), "{:?}", heard.map(|event| event.is_some()));
                assert!(!session.bridge.is_finished());
                continue;
            }
            let event = time::timeout(Duration::from_secs(5), session.events.recv()).await.unwrap();
            assert!(matches!(
                event,
                Some(crate::ui_cm_interface::CmEgressItem::Data(ipc::Data::CmFileResponse(_)))
            ));
        }
    }

    /// The manager shows the session, but the programs of the user can reach into it.
    #[tokio::test]
    async fn files_with_administrator_rights_never_pass_the_connection_manager() {
        const ID: i32 = ONLY_SHOWN;
        let (mut conn, mailboxes, viewer) = session_type_tests::connection(ID).await;
        conn.file_transfer = Some((String::new(), false));
        conn.authorized = true;
        conn.file = true;
        conn.enter_registry(raii::AuthedConnID::published_for_test(ID, AuthConnType::FileTransfer));
        let mut manager = conn.start_cm_ipc_para.take().unwrap();
        let (source, processes) = mpsc::channel(1);
        let (session, process) = tokio::net::UnixStream::pair().unwrap();
        source.send(session).await.unwrap();
        let mut process = Manager(ipc::ConnectionTmpl::new(process));
        conn.administrator_files = Some(AdministratorFiles::serve(
            Managers(processes),
            ID,
            conn.cm_auth_token.clone(),
            manager.tx_from_cm.clone(),
        ));

        conn.try_start_cm("peer".to_owned(), "name".to_owned(), true).await;
        conn.send_fs(ipc::FS::WriteTick).await.unwrap();
        assert_eq!(process.hears().await, format!("login {ID}"));
        let heard = time::timeout(Duration::from_secs(5), process.0.next()).await.unwrap();
        assert!(matches!(heard, Ok(Some(ipc::Data::AuthorizedFS { fs: ipc::FS::WriteTick, .. }))));
        assert!(matches!(manager.rx_to_cm.recv().await, Some(ipc::Data::Login { only_shown: true, .. })));
        assert!(manager.rx_to_cm.try_recv().is_err(), "the manager has got a file command");

        // The process has no window, so the manager shows what it writes.
        let address = SocketAddr::from(([127, 0, 0, 1], 1));
        tokio::spawn(conn.serve(mailboxes, address, hbb_common::tokio_util::sync::CancellationToken::new()));
        process.0.send(&ipc::Data::FileTransferLog(("transfer".to_owned(), "half".to_owned()))).await.unwrap();
        let shown = time::timeout(Duration::from_secs(5), async {
            loop {
                if let Some(ipc::Data::FileTransferLog(log)) = manager.rx_to_cm.recv().await { return log; }
            }
        });
        assert_eq!(shown.await.unwrap(), ("transfer".to_owned(), "half".to_owned()));

        drop(viewer);
        assert_eq!(process.hears().await, "end");
    }

    /// The button of the manager works in every session except those in which nothing listens to it.
    #[tokio::test]
    async fn the_manager_only_shows_a_terminal_that_was_asked_for_with_administrator_rights() {
        // Files for which these rights were refused go through the manager, which can end them.
        for (id, terminal, asked) in [(6_300_011, true, false), (6_300_012, true, true), (6_300_013, false, true)] {
            let (mut conn, _mailboxes, _viewer) = session_type_tests::connection(id).await;
            conn.terminal = terminal;
            conn.file_transfer = (!terminal).then(|| (String::new(), false));
            conn.wants_administrator = asked;
            // Whether it has got them does not matter: the answer can come after the login.
            let mut manager = conn.start_cm_ipc_para.take().unwrap();
            conn.try_start_cm("peer".to_owned(), "name".to_owned(), true).await;
            let Some(ipc::Data::Login { only_shown, .. }) = manager.rx_to_cm.recv().await else { panic!("no login") };
            assert_eq!(only_shown, terminal && asked);
        }
    }

    #[tokio::test]
    async fn a_session_outlives_its_managers_and_each_learns_who_is_here() {
        use ipc::{CmVoiceCallEvent::*, Data::*};
        const ID: i32 = 6_300_001;
        let (viewer, mut told) = control_egress_channel();
        let mut session = Session::new(ID, WithoutCm::GoesOn(Some(viewer)));
        let mut manager = session.next_manager().await;
        for data in [
            login(ID),
            ClipboardFileEnabled(true),
            VoiceCallEvent(Incoming { call_id: 1 }),
            VoiceCallEvent(Started { call_id: 1 }),
            ClipboardFileEnabled(false),
        ] {
            session.tell(data).await;
        }
        let first = format!("login {ID}");
        for expected in [first.as_str(), "files true", "call", "call", "files false"] {
            assert_eq!(manager.hears().await, expected);
        }
        drop(manager);
        session.hears_that_the_manager_is_lost().await;
        // The session ends the call, which the next manager does not know.
        session.tell(VoiceCallEvent(Closed { call_id: 1, reason: String::new() })).await;
        session.tell(chat("one")).await;

        for number in 2..5 {
            let mut manager = session.next_manager().await;
            for expected in [first.as_str(), "files false", "one"] {
                assert_eq!(manager.hears().await, expected, "manager {number}");
            }
            session.tell(VoiceCallEvent(Incoming { call_id: number })).await;
            assert_eq!(manager.hears().await, "call");
            drop(manager);
            session.hears_that_the_manager_is_lost().await;
            session.tell(chat("one")).await;
        }
        // The viewer was told once, and the only sender went with that.
        assert!(matches!(told.recv().await, Some(ControlEgressItem::Message(_))));
        assert!(told.recv().await.is_none());

        let mut manager = session.next_manager().await;
        for expected in [first.as_str(), "files false", "one"] {
            assert_eq!(manager.hears().await, expected);
        }
        let Session { terminal, bridge, commands: _commands, .. } = session;
        assert!(terminal.send(crate::ui_cm_interface::CmConnectionTerminal::Disconnected).is_ok());
        assert_eq!(manager.hears().await, "end");
        bridge.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn a_message_that_a_hanging_manager_did_not_take_reaches_the_next_one() {
        const ID: i32 = 6_300_002;
        let session = Session::new(ID, WithoutCm::GoesOn(None));
        let _hanging = session.next_manager().await;
        session.tell(login(ID)).await;
        // More than the system keeps for a reader.
        let long = "x".repeat(1 << 20);
        session.tell(chat(&long)).await;
        let mut manager = session.next_manager().await;
        assert_eq!(manager.hears().await, format!("login {ID}"));
        assert!(manager.hears().await == long, "the message is lost");
    }

    /// A drive can need longer to save something than a manager may be silent.
    #[tokio::test]
    async fn a_manager_that_is_busy_is_not_lost() {
        const BLOCKS: i32 = 20;
        let transfer = |id: i32, is_busy: bool| async move {
            let mut session = Session::new(id, WithoutCm::Ends);
            let mut manager = session.next_manager().await;
            session.tell(login(id)).await;
            assert_eq!(manager.hears().await, format!("login {id}"));
            let commands = session.commands.clone();
            // More than the system keeps for a reader.
            let blocks = tokio::spawn(async move {
                for file_num in 0..BLOCKS {
                    let fs = ipc::FS::WriteBlock { id: 1, file_num, conn_id: id, data: vec![7; 100_000].into(),
                        compressed: false, generation: 1 };
                    let block = ipc::Data::AuthorizedFS { cm_auth_token: "token".to_owned(), fs };
                    if commands.send(block).await.is_err() { return; }
                }
            });
            let patience = Duration::from_millis(CM_IPC_COMMAND_SEND_TIMEOUT_MS) + Duration::from_secs(2);
            let end = Instant::now() + patience;
            while Instant::now() < end {
                time::sleep(Duration::from_millis(500)).await;
                if is_busy { manager.0.send(&ipc::Data::CmIsBusy).await.unwrap(); }
            }
            if !is_busy {
                let error = time::timeout(Duration::from_secs(1), session.bridge).await.unwrap().unwrap().unwrap_err();
                assert!(error.to_string().contains("says nothing"), "{error}");
                return;
            }
            for expected in 0..BLOCKS {
                let data = time::timeout(Duration::from_secs(5), manager.0.next()).await.unwrap().unwrap();
                assert!(matches!(data, Some(ipc::Data::AuthorizedFS { fs: ipc::FS::WriteBlock { file_num, .. }, .. })
                    if file_num == expected), "{expected}");
                assert_eq!(manager.0.next_raw().await.unwrap().len(), 100_000);
            }
            blocks.await.unwrap();
            // Nothing of this concerns the session.
            assert!(time::timeout(Duration::from_millis(50), session.events.recv()).await.is_err());
            assert!(session.terminal.send(crate::ui_cm_interface::CmConnectionTerminal::Disconnected).is_ok());
            assert_eq!(manager.hears().await, "end");
            session.bridge.await.unwrap().unwrap();
        };
        tokio::join!(transfer(6_300_014, true), transfer(6_300_015, false));
    }

    /// The manager was busy when the session was cut, and answers after that. Its window keeps the row of this viewer if it
    /// hears how the session has ended.
    #[tokio::test]
    async fn a_late_answer_does_not_keep_the_end_from_the_manager() {
        const ID: i32 = 6_300_016;
        let session = Session::new(ID, WithoutCm::Ends);
        let mut manager = session.next_manager().await;
        session.tell(login(ID)).await;
        assert_eq!(manager.hears().await, format!("login {ID}"));
        // More than the system keeps for a reader, so the end has to wait behind it.
        let long = "x".repeat(1 << 20);
        session.tell(chat(&long)).await;
        time::sleep(Duration::from_millis(200)).await;
        let Session { terminal, events, bridge, commands: _commands, managers: _managers } = session;
        drop(events);
        for _ in 0..3 { manager.0.send(&chat("late")).await.unwrap(); }
        time::sleep(Duration::from_millis(200)).await;
        assert!(terminal.send(crate::ui_cm_interface::CmConnectionTerminal::Disconnected).is_ok());
        manager.0.send(&chat("later")).await.unwrap();
        assert!(manager.hears().await == long);
        assert_eq!(manager.hears().await, "end");
        bridge.await.unwrap().unwrap();
    }

    /// The system takes the connection for it, and nobody reads it.
    #[tokio::test]
    async fn a_manager_that_does_not_answer_the_login_is_lost() {
        const ID: i32 = 6_300_004;
        let mut session = Session::new(ID, WithoutCm::GoesOn(None));
        let _hanging = session.next_manager().await;
        session.tell(login(ID)).await;
        session.hears_that_the_manager_is_lost().await;
        let mut manager = session.next_manager().await;
        assert_eq!(manager.hears().await, format!("login {ID}"));
        // One that has answered may be silent for as long as it likes.
        let more = time::timeout(Duration::from_secs(1), session.events.recv()).await;
        assert!(more.is_err(), "the session has left it");
        session.tell(chat("one")).await;
        assert_eq!(manager.hears().await, "one");
    }

    #[tokio::test]
    async fn a_file_transfer_ends_with_its_manager() {
        const ID: i32 = 6_300_003;
        let mut session = Session::new(ID, WithoutCm::Ends);
        let mut manager = session.next_manager().await;
        session.tell(login(ID)).await;
        assert_eq!(manager.hears().await, format!("login {ID}"));
        drop(manager);
        assert!(session.bridge.await.unwrap().is_err());
        assert!(session.events.recv().await.is_none());
    }

    #[derive(Clone, Copy)]
    enum BootstrapSignal {
        Pending,
        Closed,
        Positive,
    }

    async fn native_cm_owner_observation(
        preclosed: bool,
        signal: BootstrapSignal,
    ) -> (Option<u8>, Vec<u8>) {
        use tokio::io::AsyncReadExt;

        let (owner, owner_closed) = oneshot::channel();
        let mut owner = Some(owner);
        if preclosed {
            owner.take();
        }
        let (bootstrap, bootstrap_complete) = oneshot::channel();
        let mut bootstrap = Some(bootstrap);
        match signal {
            BootstrapSignal::Pending => {}
            BootstrapSignal::Closed => { bootstrap.take(); }
            BootstrapSignal::Positive => { bootstrap.take().unwrap().send(()).unwrap(); }
        }
        let (writer, mut peer) = tokio::net::UnixStream::pair().unwrap();
        writer.writable().await.unwrap();
        let worker = async move {
            let mut stream = ipc::ConnectionTmpl::new(writer);
            stream.send(&ipc::Data::Close).await.unwrap();
            7u8
        };
        let result = time::timeout(
            Duration::from_secs(1),
            Connection::run_cm_ipc_until_owner_closed(owner_closed, bootstrap_complete, worker),
        ).await.expect("the exact guard invocation must terminate without a detached worker");
        drop(owner);
        drop(bootstrap);
        let mut bytes = Vec::new();
        time::timeout(Duration::from_secs(1), peer.read_to_end(&mut bytes))
            .await.expect("the exact native writer must close").unwrap();
        (result, bytes)
    }

    #[tokio::test(flavor = "current_thread")]
    async fn cm_closed_owner_prevents_unacknowledged_native_bootstrap_io() {
        for signal in [BootstrapSignal::Pending, BootstrapSignal::Closed] {
            let (result, bytes) = native_cm_owner_observation(true, signal).await;
            assert_eq!(result, None, "closed ownership must win before worker polling");
            assert!(bytes.is_empty(), "unacknowledged startup must emit no native frame after owner closure");
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn cm_positive_bootstrap_preserves_native_terminal_io() {
        for (preclosed, signal) in [
            (false, BootstrapSignal::Pending),
            (true, BootstrapSignal::Positive),
        ] {
            let (result, bytes) = native_cm_owner_observation(preclosed, signal).await;
            assert_eq!(result, Some(7));
            assert!(!bytes.is_empty(), "a live owner or positive bootstrap must permit native completion");
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn closed_desktop_readiness_is_terminal() {
        let (sender, receiver) = oneshot::channel();
        let mut receiver = Some(receiver);
        drop(sender);

        assert_eq!(
            wait_for_linux_desktop_ready(&mut receiver, 5_000).await,
            LinuxDesktopReadyWait::OwnerClosed
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn desktop_readiness_signal_remains_a_wake_only() {
        let (sender, receiver) = oneshot::channel();
        let mut receiver = Some(receiver);
        sender.send(()).unwrap();

        assert_eq!(
            wait_for_linux_desktop_ready(&mut receiver, 5_000).await,
            LinuxDesktopReadyWait::Wake
        );
        assert!(receiver.is_none());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn desktop_readiness_timeout_preserves_the_pending_wake() {
        let (_sender, receiver) = oneshot::channel();
        let mut receiver = Some(receiver);

        assert_eq!(
            wait_for_linux_desktop_ready(&mut receiver, 1).await,
            LinuxDesktopReadyWait::Wake
        );
        assert!(receiver.is_some());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn cm_stream_ready_requires_the_exact_positive_signal() {
        let (sender, receiver) = oneshot::channel();
        sender.send(()).unwrap();

        assert_eq!(
            wait_for_linux_cm_stream_ready(receiver, 5_000).await,
            LinuxCmStreamReadyWait::Ready
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn closed_cm_stream_ready_is_terminal() {
        let (sender, receiver) = oneshot::channel();
        drop(sender);

        assert_eq!(
            wait_for_linux_cm_stream_ready(receiver, 5_000).await,
            LinuxCmStreamReadyWait::OwnerClosed
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn cm_stream_ready_timeout_is_terminal() {
        let (_sender, receiver) = oneshot::channel();

        assert_eq!(
            wait_for_linux_cm_stream_ready(receiver, 1).await,
            LinuxCmStreamReadyWait::TimedOut
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn connection_owner_closure_cancels_pending_cm_bootstrap() {
        let (owner, owner_closed) = oneshot::channel::<()>();
        let (_bootstrap, bootstrap_complete) = oneshot::channel::<()>();
        drop(owner);

        assert_eq!(
            Connection::run_cm_ipc_until_owner_closed(
                owner_closed,
                bootstrap_complete,
                std::future::pending::<()>(),
            )
            .await,
            None
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn live_connection_allows_cm_bootstrap_completion() {
        let (owner, owner_closed) = oneshot::channel::<()>();
        let (_bootstrap, bootstrap_complete) = oneshot::channel::<()>();
        let result =
            Connection::run_cm_ipc_until_owner_closed(owner_closed, bootstrap_complete, async {
                7
            })
            .await;
        drop(owner);

        assert_eq!(result, Some(7));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn completed_bootstrap_allows_bounded_terminal_completion_after_owner_closure() {
        let (owner, owner_closed) = oneshot::channel::<()>();
        let (bootstrap, bootstrap_complete) = oneshot::channel::<()>();
        let (bridge_started, bridge_is_running) = oneshot::channel::<()>();
        let (finish_bridge, bridge_finished) = oneshot::channel::<()>();
        bootstrap.send(()).unwrap();

        let task = tokio::spawn(Connection::run_cm_ipc_until_owner_closed(
            owner_closed,
            bootstrap_complete,
            async move {
                bridge_started.send(()).unwrap();
                bridge_finished.await.unwrap();
                7
            },
        ));
        bridge_is_running.await.unwrap();
        drop(owner);
        finish_bridge.send(()).unwrap();

        assert_eq!(task.await.unwrap(), Some(7));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn cm_command_queue_has_exact_capacity_and_recovers_after_dequeue() {
        let (sender, mut receiver) = mpsc::channel(CM_COMMAND_QUEUE_CAPACITY);
        let message = |text: &str| ipc::Data::ChatMessage {
            text: text.to_owned(),
        };
        sender.try_send(message("one")).unwrap();
        sender.try_send(message("two")).unwrap();
        assert!(matches!(
            sender.try_send(message("three")),
            Err(mpsc::error::TrySendError::Full(_))
        ));

        assert!(matches!(
            receiver.recv().await,
            Some(ipc::Data::ChatMessage { text }) if text == "one"
        ));
        sender.try_send(message("three")).unwrap();
        assert!(matches!(
            receiver.recv().await,
            Some(ipc::Data::ChatMessage { text }) if text == "two"
        ));
        assert!(matches!(
            receiver.recv().await,
            Some(ipc::Data::ChatMessage { text }) if text == "three"
        ));
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn cm_launch_env() -> [(&'static str, String); 1] {
    [(
        crate::common::CM_LAUNCH_PARENT_ENV,
        std::process::id().to_string(),
    )]
}

#[cfg(target_os = "linux")]
fn lease_or_launch_platform_cm(
    expected_role: &'static str,
) -> ResultType<Arc<CmProcessGeneration<PlatformCmProcess>>> {
    lease_or_launch_cm_process(owned_cm_process(expected_role), expected_role, || {
        let child =
            crate::common::run_me_with_env_and_parent_death(vec![expected_role], cm_launch_env())?;
        Ok(OwnChild::new(child))
    })
}

#[cfg(target_os = "macos")]
fn lease_or_launch_platform_cm(
    expected_role: &'static str,
) -> ResultType<Arc<CmProcessGeneration<PlatformCmProcess>>> {
    lease_or_launch_cm_process(&OWNED_CM_PROCESS, expected_role, || {
        let child = crate::run_me_with_env(vec![expected_role], cm_launch_env())?;
        Ok(MacosCmProcess(child))
    })
}

#[cfg(target_os = "windows")]
fn lease_or_launch_platform_cm(
    expected_role: &'static str,
) -> ResultType<Arc<CmProcessGeneration<PlatformCmProcess>>> {
    if expected_role != "--cm" {
        bail!("unsupported Windows connection-manager role {expected_role}");
    }
    lease_or_launch_cm_process(&OWNED_CM_PROCESS, expected_role, || {
        crate::platform::run_connection_manager_user_helper(
            expected_role,
            crate::platform::SessionRights::User,
        )
    })
}

#[cfg(all(target_os = "windows", feature = "windows-cm-lifecycle-probe"))]
pub fn windows_cm_lifecycle_probe_lease(
) -> ResultType<crate::ipc::WindowsProcessIdentityKey> {
    let generation = lease_or_launch_platform_cm("--cm")?;
    Ok(generation.identity)
}

#[cfg(target_os = "linux")]
async fn connect_authenticated_cm(
    ms_timeout: u64,
    uid: u32,
    expected_arg: &'static str,
) -> ResultType<(
    ipc::ConnectionTmpl<parity_tokio_ipc::ConnectionClient>,
    crate::ipc::LinuxProcessIdentity,
)> {
    let connect = async {
        let stream = crate::ipc::connect_for_uid(ms_timeout, uid, "_cm").await?;
        let identity =
            crate::ipc::authenticate_cm_endpoint(&stream, uid, std::process::id(), expected_arg)?;
        Ok((stream, identity))
    };
    let generation = lease_existing_cm_process(owned_cm_process(expected_arg), expected_arg);
    let result: ResultType<_> = connect.await;
    if let (Ok(generation), Err(_)) = (generation, &result) {
        generation.note_silence(Instant::now());
    }
    result
}

#[cfg(target_os = "macos")]
async fn connect_authenticated_cm_inner(
    ms_timeout: u64,
    expected_arg: &'static str,
) -> ResultType<ipc::ConnectionTmpl<parity_tokio_ipc::ConnectionClient>> {
    let generation = lease_existing_cm_process(&OWNED_CM_PROCESS, expected_arg)?;
    let stream = crate::ipc::connect(ms_timeout, "_cm").await?;
    crate::ipc::authenticate_macos_cm_endpoint(&stream, expected_arg, generation.identity)?;
    Ok(stream)
}

#[cfg(target_os = "windows")]
async fn connect_authenticated_cm_inner(
    ms_timeout: u64,
    expected_arg: &'static str,
) -> ResultType<ipc::ConnectionTmpl<parity_tokio_ipc::ConnectionClient>> {
    let generation = lease_existing_cm_process(&OWNED_CM_PROCESS, expected_arg)?;
    let endpoint = generation.process.lock().unwrap().endpoint().to_owned();
    crate::ipc::connect_authenticated_windows_cm(
        ms_timeout,
        &endpoint,
        expected_arg,
        generation.identity,
    )
    .await
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
pub(crate) async fn connect_authenticated_cm(
    ms_timeout: u64,
    expected_arg: &'static str,
) -> ResultType<ipc::ConnectionTmpl<parity_tokio_ipc::ConnectionClient>> {
    let generation = lease_existing_cm_process(&OWNED_CM_PROCESS, expected_arg)?;
    let result = connect_authenticated_cm_inner(ms_timeout, expected_arg).await;
    if result.is_err() {
        generation.note_silence(Instant::now());
        if let Err(err) = retire_failed_cm_process_if_exited(&OWNED_CM_PROCESS, &generation) {
            log::warn!("Failed to retire exited connection-manager generation: {err}");
        }
    }
    result
}

/// How long a session waits until it tries again to get its connection manager.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
const CM_RETRY_SECONDS: f32 = 30.;

#[cfg(not(any(target_os = "android", target_os = "ios")))]
struct OpenCm<S = parity_tokio_ipc::ConnectionClient> {
    stream: ipc::ConnectionTmpl<S>,
    process: Weak<CmProcessGeneration<PlatformCmProcess>>,
    #[cfg(target_os = "linux")]
    peer_identity: crate::ipc::LinuxProcessIdentity,
}

/// What a viewer reads whose session goes on without a connection manager.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn missing_cm_message() -> Message {
    let mut msg_out = Message::new();
    msg_out.set_message_box(MessageBox {
        msgtype: "custom-nook-nocancel-hasclose".to_owned(),
        title: "Connection manager".to_owned(),
        text: "The window that shows the connections does not run on the remote computer. The session goes on. \
            Chat, calls and, on Windows, copying from there and pasting files into it work again as soon as it runs."
            .to_owned(),
        ..Default::default()
    });
    msg_out
}

/// Whether a session of this type is of use without a connection manager. The files of a file transfer are
/// read and written by the manager, with the rights of the user, and the server never does that itself.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
enum WithoutCm {
    Ends,
    /// The viewer that has not been told yet.
    GoesOn(Option<Sender>),
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl WithoutCm {
    /// Waits until it is time to try again, or fails with the session.
    async fn goes_on(
        &mut self,
        rx_to_cm: &mut CmBacklog,
        err: hbb_common::anyhow::Error,
        pause: f32,
    ) -> ResultType<()> {
        let Self::GoesOn(viewer) = self else {
            return Err(err);
        };
        if rx_to_cm.is_closed() {
            return Err(err);
        }
        log::error!("The session goes on without a connection manager: {err}");
        if let Some(viewer) = viewer.take() {
            if viewer.send(Arc::new(missing_cm_message())).is_err() {
                log::debug!("no viewer to tell about the missing connection manager");
            }
        }
        rx_to_cm.sleep(pause).await;
        Ok(())
    }
}

/// Where a session gets its connection manager.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
trait CmSource {
    type Stream;
    const RETRY_SECONDS: f32 = CM_RETRY_SECONDS;

    /// How long a manager may take to answer the login. The system can take a connection for one that hangs.
    fn patience(&self) -> Duration {
        cm_patience(&CM_REPLACEMENTS)
    }

    fn open(
        &mut self,
        rx_to_cm: &mut CmBacklog,
    ) -> impl std::future::Future<Output = ResultType<OpenCm<Self::Stream>>> + Send;
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
struct PlatformCmSource {
    #[cfg(target_os = "linux")]
    rx_desktop_ready: Option<oneshot::Receiver<()>>,
    #[cfg(target_os = "linux")]
    headless_cm: bool,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl CmSource for PlatformCmSource {
    type Stream = parity_tokio_ipc::ConnectionClient;

    async fn open(&mut self, rx_to_cm: &mut CmBacklog) -> ResultType<OpenCm> {
        open_cm(
            rx_to_cm,
            #[cfg(target_os = "linux")]
            &mut self.rx_desktop_ready,
            #[cfg(target_os = "linux")]
            self.headless_cm,
        )
        .await
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
// - Resolve target CM socket (headless/non-headless, optional UID-scoped path on Linux).
// - Start CM when missing.
async fn open_cm(
    rx_to_cm: &mut CmBacklog,
    #[cfg(target_os = "linux")] rx_desktop_ready: &mut Option<oneshot::Receiver<()>>,
    #[cfg(target_os = "linux")] headless_cm: bool,
) -> ResultType<OpenCm> {
    use hbb_common::anyhow::anyhow;

    // On a normal desktop the connection-manager (`--cm`) runs in the console user's session, so we
    // wait until that user has logged in (`is_prelogin()` clears) before spawning it. But on a
    // headless direct-`--server` box there is no seat0/console user and none will ever arrive, so
    // this wait would spin forever and the CM (which serves file transfer, host audio, chat/voice)
    // would never start. In that case run the CM as the `--server` process owner — the service user,
    // the same process owner the terminal and screen-capture already use (R-S8/R-F1) — instead of
    // waiting. `headless_service_user` records which case we took so the spawn below picks the
    // matching same-user launch. An installed Linux service or macOS LaunchAgent owns the exact
    // user-context server; an unexpected root server must not invent a second privilege transition.
    let headless_service_user = loop {
        if rx_to_cm.is_closed() {
            bail!("connection owner closed before connection-manager target selection");
        }
        if crate::platform::is_headless_no_console_user() {
            break true;
        }
        if !crate::platform::is_prelogin() {
            break false;
        }
        rx_to_cm.sleep(1.).await;
    };
    #[cfg(not(target_os = "linux"))]
    let headless_cm = false;
    for role in ["--cm", "--cm-no-ui"] {
        end_hung_cm_process(owned_cm_process(role), &CM_REPLACEMENTS)?;
    }
    let mut stream = None;
    #[allow(unused_mut)]
    #[allow(unused_assignments)]
    let mut role = "--cm";
    #[cfg(target_os = "linux")]
    let mut cm_peer_identity = None;
    if !headless_cm {
        #[cfg(target_os = "linux")]
        {
            match connect_authenticated_cm(1000, current_euid(), "--cm").await {
                Ok((s, identity)) => {
                    stream = Some(s);
                    cm_peer_identity = Some(identity);
                }
                Err(err) => {
                    log::debug!("No trusted existing _cm endpoint: {}", err);
                }
            }
        }
        #[cfg(target_os = "macos")]
        match connect_authenticated_cm(1000, "--cm").await {
            Ok(s) => {
                stream = Some(s);
            }
            Err(err) => {
                log::debug!("No trusted existing _cm endpoint: {}", err);
            }
        }
        #[cfg(target_os = "windows")]
        match connect_authenticated_cm(1000, "--cm").await {
            Ok(s) => {
                stream = Some(s);
            }
            Err(err) => {
                log::debug!("No trusted existing _cm endpoint: {}", err);
            }
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        if let Ok(s) = crate::ipc::connect(1000, "_cm").await {
            stream = Some(s);
        }
    }
    if stream.is_none() {
        #[allow(unused_mut)]
        #[cfg(target_os = "linux")]
        let mut user = None;

        // Cm run as user, wait until desktop session is ready.
        #[cfg(target_os = "linux")]
        if headless_cm {
            let mut username = linux_desktop_manager::get_username();
            loop {
                if rx_to_cm.is_closed() {
                    bail!("connection owner closed while waiting for headless connection-manager user");
                }
                if !username.is_empty() {
                    break;
                }
                // `rx_desktop_ready` is used as a wake-up signal from desktop/session state changes
                // (for example wait_desktop_cm_ready paths). It is not itself a proof of CM readiness.
                if wait_for_linux_desktop_ready(rx_desktop_ready, 1_000).await
                    == LinuxDesktopReadyWait::OwnerClosed
                {
                    bail!(
                        "desktop readiness owner closed before headless connection-manager startup"
                    );
                }
                username = linux_desktop_manager::get_username();
            }
            let uid = uid_for_username(&username).await?;
            user = Some((uid, username));
            role = "--cm-no-ui";
        } else if headless_service_user && crate::platform::linux::serves_without_desktop() {
            // Its window needs a screen, but the owner's files do not.
            user = Some((current_euid().to_string(), String::new()));
            role = "--cm-no-ui";
        }
        #[cfg(target_os = "linux")]
        let cm_uid: Option<u32> = match &user {
            Some((uid, _)) => Some(
                uid.parse::<u32>()
                    .map_err(|_| anyhow!("Invalid uid {}", uid))?,
            ),
            None => None,
        };
        #[cfg(target_os = "linux")]
        if let Some(uid) = cm_uid {
            match connect_authenticated_cm(1000, uid, "--cm-no-ui").await {
                Ok((s, identity)) => {
                    stream = Some(s);
                    cm_peer_identity = Some(identity);
                }
                Err(err) => {
                    log::debug!("No trusted existing uid-scoped _cm endpoint: {}", err);
                }
            }
        }
        if stream.is_none() {
            if rx_to_cm.is_closed() {
                bail!("connection owner closed before connection-manager launch");
            }
            // The headless path and ordinary user-owned server start the CM without crossing a
            // credential boundary. Windows is the sole exception: its installed LocalSystem server
            // needs the typed current-image helper transition into the active desktop session.
            if crate::platform::is_root() && !headless_service_user {
                #[cfg(target_os = "windows")]
                {
                    let mut res = None;
                    for _ in 0..10 {
                        log::debug!("Start cm");
                        match lease_or_launch_platform_cm("--cm") {
                            Ok(_) => {
                                res = None;
                                break;
                            }
                            Err(err) => {
                                log::error!("Failed to run cm: {err}");
                                res = Some(err);
                            }
                        }
                        rx_to_cm.sleep(1.).await;
                    }
                    if let Some(err) = res {
                        return Err(err);
                    }
                }
                #[cfg(any(target_os = "linux", target_os = "macos"))]
                bail!(
                    "Refusing root-to-user connection-manager launch; the user-context service must own it"
                );
                #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
                bail!("Refusing unsupported root-to-user connection-manager launch");
            } else {
                log::debug!("Start cm");
                #[cfg(target_os = "linux")]
                lease_or_launch_platform_cm(role)?;
                #[cfg(target_os = "macos")]
                lease_or_launch_platform_cm("--cm")?;
                #[cfg(target_os = "windows")]
                lease_or_launch_platform_cm("--cm")?;
            }
            for _ in 0..20 {
                if rx_to_cm.is_closed() {
                    bail!("connection owner closed while waiting for connection-manager startup");
                }
                rx_to_cm.sleep(0.3).await;
                #[cfg(target_os = "linux")]
                {
                    if let Some(uid) = cm_uid {
                        match connect_authenticated_cm(1000, uid, "--cm-no-ui").await {
                            Ok((s, identity)) => {
                                stream = Some(s);
                                cm_peer_identity = Some(identity);
                                break;
                            }
                            Err(err) => {
                                log::debug!("Waiting for trusted uid-scoped _cm endpoint: {}", err);
                            }
                        }
                        continue;
                    }
                }
                #[cfg(target_os = "linux")]
                {
                    match connect_authenticated_cm(1000, current_euid(), "--cm").await {
                        Ok((s, identity)) => {
                            stream = Some(s);
                            cm_peer_identity = Some(identity);
                            break;
                        }
                        Err(err) => {
                            log::debug!("Waiting for trusted _cm endpoint: {}", err);
                        }
                    }
                    continue;
                }
                #[cfg(target_os = "macos")]
                {
                    match connect_authenticated_cm(1000, "--cm").await {
                        Ok(s) => {
                            stream = Some(s);
                            break;
                        }
                        Err(err) => {
                            log::debug!("Waiting for trusted _cm endpoint: {}", err);
                        }
                    }
                    continue;
                }
                #[cfg(target_os = "windows")]
                {
                    match connect_authenticated_cm(1000, "--cm").await {
                        Ok(s) => {
                            stream = Some(s);
                            break;
                        }
                        Err(err) => {
                            log::debug!("Waiting for trusted _cm endpoint: {}", err);
                        }
                    }
                    continue;
                }
                #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
                if let Ok(s) = crate::ipc::connect(1000, "_cm").await {
                    stream = Some(s);
                    break;
                }
            }
        }
    }
    Ok(OpenCm {
        stream: stream.ok_or_else(|| anyhow!("Failed to connect to connection manager"))?,
        process: lease_existing_cm_process(owned_cm_process(role), role)
            .map_or_else(|_| Weak::new(), |generation| Arc::downgrade(&generation)),
        #[cfg(target_os = "linux")]
        peer_identity: cm_peer_identity
            .ok_or_else(|| anyhow!("missing authenticated _cm peer identity"))?,
    })
}

/// How the work of a connection manager for a session has ended.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
enum CmEnd {
    SessionOver,
    /// Its process has ended or takes nothing any more. The message did not reach it.
    Lost(hbb_common::anyhow::Error, Option<ipc::Data>),
    /// It has not answered the login of then. A message can have been on its way to it.
    Silent(Instant, Option<ipc::Data>),
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
// Bridges the messages between a session and its connection manager, and gets another one when it is lost.
async fn start_ipc<C: CmSource>(
    mut cm_source: C,
    rx_to_cm: mpsc::Receiver<ipc::Data>,
    mut cm_terminal: oneshot::Receiver<crate::ui_cm_interface::CmConnectionTerminal>,
    tx_from_cm: crate::ui_cm_interface::CmEgressSender,
    #[cfg(target_os = "linux")] mut tx_stream_ready: Option<oneshot::Sender<()>>,
    conn_id: i32,
    cm_auth_token: String,
    bootstrap_complete: oneshot::Sender<()>,
    mut without_cm: WithoutCm,
    only_shows: bool,
) -> ResultType<()>
where
    C::Stream: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    use hbb_common::anyhow::anyhow;
    let mut rx_to_cm = CmBacklog::new(rx_to_cm);
    let mut bootstrap_complete = Some(bootstrap_complete);
    loop {
        let cm = loop {
            match cm_source.open(&mut rx_to_cm).await {
                Ok(cm) => break cm,
                Err(err) => without_cm.goes_on(&mut rx_to_cm, err, C::RETRY_SECONDS).await?,
            }
        };
        let opened = Instant::now();
        #[cfg(target_os = "linux")]
        let _cm_peer_identity_registration = register_cm_peer_identity_for_conn(
            conn_id,
            &cm_auth_token,
            cm.peer_identity,
        )?;
        if let Some(bootstrap_complete) = bootstrap_complete.take() {
            bootstrap_complete
                .send(())
                .map_err(|_| anyhow!("connection-manager bootstrap owner disappeared"))?;
        }
        #[cfg(target_os = "linux")]
        if let Some(tx_stream_ready) = tx_stream_ready.take() {
            tx_stream_ready
                .send(())
                .map_err(|_| anyhow!("Linux headless CM readiness receiver disappeared"))?;
        }
        let mut stream = cm.stream;
        let end = serve_cm(
            &mut stream,
            &mut rx_to_cm,
            &mut cm_terminal,
            &tx_from_cm,
            conn_id,
            &cm_auth_token,
            cm_source.patience(),
            &cm.process,
            only_shows,
        );
        let (err, undelivered) = match end.await? {
            CmEnd::SessionOver => return Ok(()),
            CmEnd::Lost(err, undelivered) => (err, undelivered),
            CmEnd::Silent(since, undelivered) => {
                if let Some(process) = cm.process.upgrade() {
                    process.note_silence(since);
                }
                (anyhow!("the connection manager does not answer the login"), undelivered)
            }
        };
        if matches!(without_cm, WithoutCm::Ends) {
            return Err(err);
        }
        rx_to_cm.begin_again(undelivered);
        // Nobody at this computer could end a call now.
        tx_from_cm.send(Data::CmLost)?;
        if opened.elapsed().as_secs_f32() < C::RETRY_SECONDS {
            without_cm.goes_on(&mut rx_to_cm, err, C::RETRY_SECONDS).await?;
        } else {
            log::error!("The connection manager is lost, and the next one takes its place: {err}");
            rx_to_cm.sleep(1.).await;
        }
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn serve_cm<S>(
    stream: &mut ipc::ConnectionTmpl<S>,
    rx_to_cm: &mut CmBacklog,
    cm_terminal: &mut oneshot::Receiver<crate::ui_cm_interface::CmConnectionTerminal>,
    tx_from_cm: &crate::ui_cm_interface::CmEgressSender,
    conn_id: i32,
    cm_auth_token: &str,
    patience: Duration,
    process: &Weak<CmProcessGeneration<PlatformCmProcess>>,
    only_shows: bool,
) -> ResultType<CmEnd>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    use hbb_common::anyhow::anyhow;
    let mut cm_file_response_enabled = false;
    // While the manager takes a message, it can say that it is busy, and for how long does not matter.
    let silence = Duration::from_millis(CM_IPC_COMMAND_SEND_TIMEOUT_MS);
    let mut heard_at = Instant::now();
    let mut sending = None;
    let mut session_is_over = false;
    // A session that is over takes no answers, and the manager still has to hear that it is.
    let answer = |data| {
        if let Err(error) = tx_from_cm.send(data) {
            log::debug!("#{conn_id}: an answer of the connection manager came too late: {error}");
        }
    };
    // The login that the manager has not answered yet.
    let mut asked: Option<Instant> = None;
    loop {
        tokio::select! {
            biased;
            terminal = &mut *cm_terminal, if !session_is_over => {
                let terminal = terminal
                    .map_err(|_| anyhow!("connection-manager terminal owner disappeared"))?
                    .into_data();
                // After the rest of the last message.
                stream.enqueue(&terminal, None)?;
                session_is_over = true;
                heard_at = Instant::now();
            }
            _ = time::sleep_until(heard_at + silence), if stream.is_writing() => {
                let err = anyhow!("the connection manager takes nothing and says nothing");
                if session_is_over {
                    return Err(err);
                }
                return Ok(CmEnd::Lost(err, sending));
            }
            event = async {
                tokio::select! {
                    res = stream.exchange() => hbb_common::futures::future::Either::Left(res),
                    res = rx_to_cm.recv(), if sending.is_none() && !session_is_over => {
                        hbb_common::futures::future::Either::Right(res)
                    }
                }
            } => match event {
            hbb_common::futures::future::Either::Left(res) => {
                heard_at = Instant::now();
                match res {
                    Err(err) if session_is_over => return Err(err),
                    Err(err) => {
                        return Ok(CmEnd::Lost(err, sending));
                    }
                    Ok(ipc::Exchange::Written) => {
                        if session_is_over {
                            return Ok(CmEnd::SessionOver);
                        }
                        sending = None;
                    }
                    Ok(ipc::Exchange::Received(Some(ipc::Data::CmReady))) => {
                        asked = None;
                        if let Some(process) = process.upgrade() {
                            process.note_answer();
                        }
                    }
                    // Every program of the user can speak through the manager. It must neither answer for the process
                    // with administrator rights, nor end the session in which the owner can end that program.
                    Ok(ipc::Exchange::Received(Some(_))) if only_shows => {}
                    Ok(ipc::Exchange::Received(Some(ipc::Data::CmIsBusy))) => {}
                    Ok(ipc::Exchange::Received(Some(data))) => {
                        match data {
                            ipc::Data::CmFileResponse(mut envelope)
                                if envelope.response.content().is_some() =>
                            {
                                if !cm_file_response_enabled
                                    || !cm_file_response_matches_connection(
                                        conn_id,
                                        cm_auth_token,
                                        envelope.conn_id,
                                        &envelope.cm_auth_token,
                                    )
                                {
                                    bail!("connection-manager read block lacks exact connection authority");
                                }
                                stream.set_max_packet_length(ipc::CM_FILE_BLOCK_MAX_FRAME_BYTES);
                                let raw_data = timeout(
                                    ipc::CM_FILE_BLOCK_READ_TIMEOUT_MS,
                                    stream.next_raw(),
                                )
                                .await??;
                                stream.set_max_packet_length(ipc::CM_IPC_MAX_FRAME_BYTES);
                                if let Some(content) = envelope.response.content_mut() {
                                    *content = raw_data.into();
                                }
                                answer(ipc::Data::CmFileResponse(envelope));
                            }
                            _ => answer(data),
                        }
                    }
                    Ok(ipc::Exchange::Received(None)) => {
                        let err = anyhow!("authenticated connection-manager IPC stream ended");
                        return Ok(CmEnd::Lost(err, None));
                    }
                }
            }
            hbb_common::futures::future::Either::Right(res) => {
                match res {
                    Some(mut data) => {
                        if let Data::Login {
                            authorized,
                            conn_type,
                            file,
                            ..
                        } = &data
                        {
                            cm_file_response_enabled = *authorized
                                && *file
                                && conn_type.allows_file_authority();
                        }
                        let content = match &mut data {
                            Data::AuthorizedFS { fs, .. } => fs.content_mut().map(std::mem::take),
                            _ => None,
                        };
                        heard_at = Instant::now();
                        // The answer can be here before the login is known to be written.
                        if matches!(data, Data::Login { .. }) {
                            asked = Some(heard_at);
                        }
                        if let Err(err) = stream.enqueue(&data, content) {
                            return Ok(CmEnd::Lost(err, Some(data)));
                        }
                        // If this manager is lost, the next one gets it.
                        sending = Some(data);
                    }
                    None => {
                        bail!("expected");
                    }
                }
            }
            },
            since = async {
                match asked {
                    Some(since) => time::sleep_until(since + patience).await,
                    None => std::future::pending().await,
                }
                asked
            } => {
                if let Some(since) = since {
                    return Ok(CmEnd::Silent(since, sending));
                }
            }
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct FileActionLog {
    id: i32,
    conn_id: i32,
    path: String,
    dir: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct FileRenameLog {
    conn_id: i32,
    path: String,
    new_name: String,
}

struct FileRemoveLogControl {
    conn_id: i32,
    instant: Instant,
    removed_files: Vec<FileRemoveFile>,
    removed_dirs: Vec<FileRemoveDir>,
}

impl FileRemoveLogControl {
    fn new(conn_id: i32) -> Self {
        FileRemoveLogControl {
            conn_id,
            instant: Instant::now(),
            removed_files: vec![],
            removed_dirs: vec![],
        }
    }

    fn on_remove_file(&mut self, f: FileRemoveFile) -> Option<ipc::Data> {
        self.instant = Instant::now();
        self.removed_files.push(f.clone());
        Some(ipc::Data::FileTransferLog((
            "remove".to_string(),
            serde_json::to_string(&FileActionLog {
                id: f.id,
                conn_id: self.conn_id,
                path: f.path,
                dir: false,
            })
            .unwrap_or_default(),
        )))
    }

    fn on_remove_dir(&mut self, d: FileRemoveDir) -> Option<ipc::Data> {
        self.instant = Instant::now();
        let direct_child = |parent: &str, child: &str| {
            PathBuf::from(child).parent().map(|x| x.to_path_buf()) == Some(PathBuf::from(parent))
        };
        self.removed_files
            .retain(|f| !direct_child(&f.path, &d.path));
        self.removed_dirs
            .retain(|x| !direct_child(&d.path, &x.path));
        if !self
            .removed_dirs
            .iter()
            .any(|x| direct_child(&x.path, &d.path))
        {
            self.removed_dirs.push(d.clone());
        }
        Some(ipc::Data::FileTransferLog((
            "remove".to_string(),
            serde_json::to_string(&FileActionLog {
                id: d.id,
                conn_id: self.conn_id,
                path: d.path,
                dir: true,
            })
            .unwrap_or_default(),
        )))
    }

    /// Corrects the entry of an operation that failed.
    fn on_failure(&mut self, id: i32, operation: ipc::CmFileOperation, error: &str) -> ipc::Data {
        let (action, path, new_name, dir) = match operation {
            ipc::CmFileOperation::RemoveDirectory { path, .. } => {
                self.removed_dirs.retain(|d| d.id != id || d.path != path);
                ("remove", path, None, true)
            }
            ipc::CmFileOperation::RemoveFile { path } => {
                self.removed_files.retain(|f| f.id != id || f.path != path);
                ("remove", path, None, false)
            }
            ipc::CmFileOperation::CreateDirectory { path } => ("create_dir", path, None, true),
            ipc::CmFileOperation::Rename { path, new_name } => {
                ("rename", path, Some(new_name), false)
            }
        };
        let log = serde_json::json!({
            "id": id, "connId": self.conn_id, "path": path, "dir": dir,
            "newName": new_name, "error": error,
        });
        ipc::Data::FileTransferLog((action.to_owned(), log.to_string()))
    }

    fn on_timer(&mut self) -> Vec<ipc::Data> {
        if self.instant.elapsed().as_secs() < 1 {
            return vec![];
        }
        let mut v: Vec<ipc::Data> = vec![];
        self.removed_files
            .drain(..)
            .map(|f| {
                v.push(ipc::Data::FileTransferLog((
                    "remove".to_string(),
                    serde_json::to_string(&FileActionLog {
                        id: f.id,
                        conn_id: self.conn_id,
                        path: f.path,
                        dir: false,
                    })
                    .unwrap_or_default(),
                )));
            })
            .count();
        self.removed_dirs
            .drain(..)
            .map(|d| {
                v.push(ipc::Data::FileTransferLog((
                    "remove".to_string(),
                    serde_json::to_string(&FileActionLog {
                        id: d.id,
                        conn_id: self.conn_id,
                        path: d.path,
                        dir: true,
                    })
                    .unwrap_or_default(),
                )));
            })
            .count();
        v
    }
}

fn wakelock_snapshot_channel() -> (WakelockSnapshotPublisher, WakelockSnapshotReceiver) {
    let inner = Arc::new(WakelockSnapshotCell {
        state: StdMutex::new(WakelockSnapshotState {
            snapshot: WakelockSnapshot::default(),
            pending: false,
            publisher_alive: true,
            receiver_alive: true,
        }),
        changed: Condvar::new(),
    });
    (
        WakelockSnapshotPublisher {
            inner: inner.clone(),
        },
        WakelockSnapshotReceiver { inner },
    )
}

fn publish_wakelock_snapshot(
    sender: &WakelockSnapshotPublisher,
    snapshot: WakelockSnapshot,
) -> bool {
    let mut state = sender.inner.state.lock().unwrap();
    if !state.publisher_alive || !state.receiver_alive {
        return false;
    }
    state.snapshot = snapshot;
    state.pending = true;
    drop(state);
    sender.inner.changed.notify_one();
    true
}

fn wait_for_wakelock_snapshot(receiver: &mut WakelockSnapshotReceiver) -> Option<WakelockSnapshot> {
    let mut state = receiver.inner.state.lock().unwrap();
    while !state.pending && state.publisher_alive {
        state = receiver.inner.changed.wait(state).unwrap();
    }
    if !state.publisher_alive {
        state.pending = false;
        return None;
    }
    state.pending = false;
    Some(state.snapshot)
}

impl WakelockSnapshotPublisher {
    fn close(&self) {
        let mut state = self.inner.state.lock().unwrap();
        state.publisher_alive = false;
        state.pending = false;
        drop(state);
        self.inner.changed.notify_one();
    }
}

impl Drop for WakelockSnapshotPublisher {
    fn drop(&mut self) {
        self.close();
    }
}

impl Drop for WakelockSnapshotReceiver {
    fn drop(&mut self) {
        let mut state = self.inner.state.lock().unwrap();
        state.receiver_alive = false;
        state.pending = false;
        drop(state);
        self.inner.changed.notify_one();
    }
}

fn run_wakelock_worker(mut receiver: WakelockSnapshotReceiver) {
    // Check if we should keep awake during incoming sessions
    use crate::platform::{get_wakelock, WakeLock};
    let mut wakelock: Option<WakeLock> = None;
    let mut last_display = false;
    while let Some(snapshot) = wait_for_wakelock_snapshot(&mut receiver) {
        let keep_awake =
            config::Config::get_bool_option(keys::OPTION_KEEP_AWAKE_DURING_INCOMING_SESSIONS);
        *WAKELOCK_KEEP_AWAKE_OPTION.lock().unwrap() = Some(keep_awake);
        if snapshot.connection_count == 0 || !keep_awake {
            if wakelock.is_some() {
                wakelock = None;
                log::info!("drop wakelock");
            }
        } else {
            let mut display = snapshot.remote_count > 0;
            if let Some(_w) = wakelock.as_mut() {
                if display != last_display {
                    #[cfg(any(target_os = "windows", target_os = "macos"))]
                    {
                        log::info!("set wakelock display to {display}");
                        if let Err(e) = _w.set_display(display) {
                            log::error!("failed to set wakelock display to {display}: {e:?}");
                        }
                    }
                }
            } else {
                if cfg!(target_os = "linux") {
                    display = true;
                }
                wakelock = Some(get_wakelock(display));
            }
            last_display = display;
        }
    }
}

/// The caller holds `AUTHED_CONNS`, so nobody else starts the worker meanwhile. A start that
/// failed is tried again for the next session.
fn wakelock_worker() -> Result<&'static WakelockWorker, String> {
    // Accepted sessions may publish their final snapshot while root admission is closed.
    if let Some(worker) = WAKELOCK_WORKER.get() {
        return Ok(worker);
    }
    #[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
    let Some(_not_ending) = last_remote::not_ending() else {
        return Err("the server is ending".to_owned());
    };
    let worker = start_wakelock_worker()?;
    Ok(WAKELOCK_WORKER.get_or_init(|| worker))
}

fn start_wakelock_worker() -> Result<WakelockWorker, String> {
    let (sender, receiver) = wakelock_snapshot_channel();
    let worker = std::thread::Builder::new()
        .name("rustdesk-wakelock".to_owned())
        .spawn(move || run_wakelock_worker(receiver))
        .map_err(|error| format!("failed to start wakelock worker: {error}"))?;
    Ok(WakelockWorker {
        sender,
        worker: StdMutex::new(Some(worker)),
    })
}

#[cfg(test)]
mod wakelock_snapshot_tests {
    use super::*;

    #[test]
    fn wakelock_publication_keeps_only_the_latest_coherent_snapshot() {
        let (sender, mut receiver) = wakelock_snapshot_channel();
        assert!(publish_wakelock_snapshot(
            &sender,
            WakelockSnapshot {
                connection_count: 1,
                remote_count: 1,
            }
        ));
        assert!(publish_wakelock_snapshot(
            &sender,
            WakelockSnapshot {
                connection_count: 2,
                remote_count: 1,
            }
        ));

        assert_eq!(
            wait_for_wakelock_snapshot(&mut receiver),
            Some(WakelockSnapshot {
                connection_count: 2,
                remote_count: 1,
            })
        );
        assert!(!receiver.inner.state.lock().unwrap().pending);
    }

    #[test]
    fn identical_wakelock_snapshot_requests_option_reevaluation() {
        let (sender, mut receiver) = wakelock_snapshot_channel();
        assert!(publish_wakelock_snapshot(
            &sender,
            WakelockSnapshot::default()
        ));
        assert_eq!(
            wait_for_wakelock_snapshot(&mut receiver),
            Some(WakelockSnapshot::default())
        );
        assert!(!receiver.inner.state.lock().unwrap().pending);
    }

    #[test]
    fn wakelock_receiver_retirement_closes_publication() {
        let (sender, receiver) = wakelock_snapshot_channel();
        drop(receiver);
        assert!(!publish_wakelock_snapshot(
            &sender,
            WakelockSnapshot::default()
        ));
    }

    #[test]
    fn wakelock_publisher_retirement_is_observable() {
        let (sender, mut receiver) = wakelock_snapshot_channel();
        drop(sender);
        assert_eq!(wait_for_wakelock_snapshot(&mut receiver), None);
    }
}

#[cfg(windows)]
pub struct PortableState {
    pub last_uac: bool,
    pub last_foreground_window_elevated: bool,
    // R-X9 (slices 2-4): `last_running` (portable-service running-state tracking) removed
    // with the portable run-mode; the UAC / foreground-elevated trackers are kept.
    pub is_installed: bool,
}

#[cfg(windows)]
impl Default for PortableState {
    fn default() -> Self {
        Self {
            is_installed: crate::platform::is_installed(),
            last_uac: Default::default(),
            last_foreground_window_elevated: Default::default(),
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        self.clipboard_writes.close();
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        drop(self.resolution_work.take());
        if !self.closed {
            // R-T4: cancellation can drop the run-loop future at any `.await`, skipping
            // `on_close()`. The dedicated one-shot terminal path cannot be starved by the bounded
            // command queue, so publish Close at the start of Drop; the normal path consumes the
            // sender in `on_close()` and does not double-send.
            self.publish_cm_terminal(crate::ui_cm_interface::CmConnectionTerminal::Close);
        }
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        drop(self.cm_ipc_owner.take());
        drop(self.voice_call_input.take());
        drop(self.controlled_audio.take());
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        if let Some(worker) = self.input_worker.take() {
            worker.execution.cancel();
            drop(worker);
        }
        // R-T4 (§20): the per-connection cleanup that was previously straight-line AFTER the
        // run-loop — and so LOST on cancellation (a dropped session could leave the physical
        // console BLANKED, a local-security regression; and the `Server`'s own connection map
        // diverged from the RAII-pruned globals) — runs HERE in `Drop`, which executes on BOTH
        // normal exit AND cancellation (the run-loop future being dropped at its `.await`). These
        // effects survive future cancellation. Exact-owner privacy retirement is transferred to
        // its retained bounded worker and never waits here for the global privacy transaction or
        // native restore. Final-Remote wallpaper, resolution, privacy, virtual-display, and cursor
        // cleanup is submitted by the exact authenticated-Remote lease after this connection leaves
        // the registry; a claimed cleanup is serialized against successor admission and executes on
        // its retained process-lifetime worker. The server lock is taken with `if let Ok` (never
        // `.unwrap()` — a poisoned-lock panic in Drop would abort), and each effect is best-effort.
        let id = self.inner.id();
        if let Some(tx) = self.inner.tx.as_ref() {
            video_service::cancel_take_screenshot(id, tx);
        }
        if let Err(error) =
            privacy_mode::request_privacy_retirement_for_owner(id, &self.cm_auth_token)
        {
            log::error!("Failed to submit exact connection privacy retirement: {error}");
        }
        video_service::retire_video_frame_connection(id);
        if let Some(s) = self.server.upgrade() {
            if let Ok(mut s) = s.write() {
                s.remove_connection(&self.inner);
            }
        }

        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        drop(self.terminal_service_lease.take());
    }
}

#[cfg(target_os = "linux")]
struct LinuxHeadlessHandle {
    is_headless_allowed: bool,
    is_headless: bool,
    wait_ipc_timeout: u64,
    rx_cm_stream_ready: Option<oneshot::Receiver<()>>,
    tx_desktop_ready: Option<oneshot::Sender<()>>,
}

#[cfg(target_os = "linux")]
impl LinuxHeadlessHandle {
    fn new(
        rx_cm_stream_ready: oneshot::Receiver<()>,
        tx_desktop_ready: oneshot::Sender<()>,
    ) -> Self {
        let is_headless_allowed = crate::is_server() && crate::platform::is_headless_allowed();
        let is_headless = is_headless_allowed && linux_desktop_manager::is_headless();
        Self {
            is_headless_allowed,
            is_headless,
            wait_ipc_timeout: 10_000,
            rx_cm_stream_ready: Some(rx_cm_stream_ready),
            tx_desktop_ready: Some(tx_desktop_ready),
        }
    }

    pub fn try_start_desktop(&mut self) -> String {
        // R-X14 / R-S18: there is no peer os_login to consider — the field is deleted from
        // LoginRequest. The controlled side never spawns an X session or authenticates a peer OS
        // credential; the PAM/session-spawn path is excised from linux_desktop_manager (Appendix C
        // #17), so the collapsed call only reports whether a seat0 desktop session already exists
        // for capture (R-S14). On the shipped build allow-linux-headless is pinned off (R-S16),
        // so this returns "".
        if self.is_headless_allowed {
            linux_desktop_manager::try_start_desktop("", "")
        } else {
            "".to_string()
        }
    }

    async fn wait_desktop_cm_ready(&mut self) -> ResultType<()> {
        if !self.is_headless {
            return Ok(());
        }
        let Some(sender) = self.tx_desktop_ready.take() else {
            bail!("Linux headless desktop readiness request was already consumed");
        };
        if sender.send(()).is_err() {
            log::debug!("connection-manager bootstrap no longer awaits the desktop-ready wake");
        }
        let Some(receiver) = self.rx_cm_stream_ready.take() else {
            bail!("Linux headless CM readiness result was already consumed");
        };
        match wait_for_linux_cm_stream_ready(receiver, self.wait_ipc_timeout).await {
            LinuxCmStreamReadyWait::Ready => Ok(()),
            LinuxCmStreamReadyWait::OwnerClosed => {
                bail!("Linux headless connection-manager bridge ended before becoming ready")
            }
            LinuxCmStreamReadyWait::TimedOut => {
                bail!("Linux headless connection-manager readiness timed out")
            }
        }
    }
}

extern "C" fn connection_shutdown_hook() {
    // https://stackoverflow.com/questions/35980148/why-does-an-atexit-handler-panic-when-it-accesses-stdout
    // Please make sure there is no print in the call stack
    #[cfg(target_os = "windows")]
    {
        *WALLPAPER_REMOVER.lock().unwrap() = None;
    }
    #[cfg(target_os = "linux")]
    if let Some(remover) = WALLPAPER_REMOVER.lock().unwrap().take() {
        // Dropping the remover would log a failure, and the logger may already be gone. A failed
        // restoration stays in the durable record.
        let _unreported = remover.restore();
    }
}

#[cfg(target_os = "macos")]
#[derive(Debug, Default)]
struct Retina {
    displays: Vec<DisplayInfo>,
}

#[cfg(target_os = "macos")]
impl Retina {
    #[inline]
    fn set_displays(&mut self, displays: &Vec<DisplayInfo>) {
        self.displays = displays.clone();
    }

    #[inline]
    fn on_mouse_event(&mut self, e: &mut MouseEvent, current: usize) {
        let evt_type = e.mask & crate::input::MOUSE_TYPE_MASK;
        // Delta-based events do not contain absolute coordinates.
        // Avoid applying Retina coordinate scaling to them.
        if evt_type == crate::input::MOUSE_TYPE_WHEEL
            || evt_type == crate::input::MOUSE_TYPE_TRACKPAD
            || evt_type == crate::input::MOUSE_TYPE_MOVE_RELATIVE
        {
            return;
        }
        let Some(d) = self.displays.get(current) else {
            return;
        };
        let s = d.scale;
        if s > 1.0 && e.x >= d.x && e.y >= d.y && e.x < d.x + d.width && e.y < d.y + d.height {
            e.x = d.x + ((e.x - d.x) as f64 / s) as i32;
            e.y = d.y + ((e.y - d.y) as f64 / s) as i32;
        }
    }

    #[inline]
    fn on_cursor_pos(&mut self, pos: &CursorPosition, current: usize) -> Option<Message> {
        let Some(d) = self.displays.get(current) else {
            return None;
        };
        let s = d.scale;
        if s > 1.0
            && pos.x >= d.x
            && pos.y >= d.y
            && (pos.x - d.x) as f64 * s < d.width as f64
            && (pos.y - d.y) as f64 * s < d.height as f64
        {
            let mut pos = pos.clone();
            pos.x = d.x + ((pos.x - d.x) as f64 * s) as i32;
            pos.y = d.y + ((pos.y - d.y) as f64 * s) as i32;
            let mut msg = Message::new();
            msg.set_cursor_position(pos);
            return Some(msg);
        }
        None
    }
}

/// Get control permission state from CONTROL_PERMISSIONS_ARRAY.
/// Returns: Some(false) if any disable, Some(true) if any enable (and no disable), None if not set.
pub fn get_control_permission_state(
    permission: hbb_common::rendezvous_proto::control_permissions::Permission,
    disable_if_has_disabled: bool,
) -> Option<bool> {
    let control_permissions = CONTROL_PERMISSIONS_ARRAY.lock().unwrap();
    let mut has_enable = false;
    let mut has_disable = false;
    for (_, cp) in control_permissions.iter() {
        match crate::get_control_permission(cp.permissions, permission) {
            Some(false) => has_disable = true,
            Some(true) => has_enable = true,
            None => {}
        }
    }
    if disable_if_has_disabled {
        if has_disable {
            Some(false)
        } else if has_enable {
            Some(true)
        } else {
            None
        }
    } else {
        if has_enable {
            Some(true)
        } else if has_disable {
            Some(false)
        } else {
            None
        }
    }
}

struct AuthedConn {
    pub conn_id: i32,
    pub conn_type: AuthConnType,
    pub session_key: SessionKey,
    host_end: HostEndRequest,
    registry_generation: u64,
    published: bool,
    retiring: bool,
    /// Since when the peer has not answered (`LatencyProbe::peer_is_silent`).
    silent: Option<Instant>,
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub cm_auth_token: String,
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub cm_file: bool,
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub cm_clipboard: bool,
}

impl AuthedConn {
    fn is_live(&self) -> bool {
        self.published && !self.retiring
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn set_authed_conn_cm_clipboard_authority(
    conn_id: i32,
    registry_generation: u64,
    cm_clipboard: bool,
) {
    if let Some(conn) = AUTHED_CONNS
        .lock()
        .unwrap()
        .iter_mut()
        .find(|conn| {
            conn.is_live()
                && conn.conn_id == conn_id
                && conn.registry_generation == registry_generation
        })
    {
        conn.cm_clipboard = cm_clipboard;
    }
}

fn ensure_authed_conn_registry_admission(
    authed_conns: &[AuthedConn],
    conn_id: i32,
) -> ResultType<()> {
    if conn_id <= 0 {
        bail!("authenticated connection ID must be positive");
    }
    if authed_conns.iter().any(|conn| conn.conn_id == conn_id) {
        bail!("authenticated connection ID is already reserved");
    }
    Ok(())
}

fn remove_exact_authed_conn(
    authed_conns: &mut Vec<AuthedConn>,
    conn_id: i32,
    registry_generation: u64,
) -> bool {
    let position = authed_conns.iter().position(|conn| {
        conn.conn_id == conn_id && conn.registry_generation == registry_generation
    });
    position.map(|position| authed_conns.remove(position)).is_some()
}

fn mark_exact_authed_conn_retiring(
    authed_conns: &mut [AuthedConn],
    conn_id: i32,
    registry_generation: u64,
) -> bool {
    let Some(conn) = authed_conns.iter_mut().find(|conn| {
        !conn.retiring
            && conn.conn_id == conn_id
            && conn.registry_generation == registry_generation
    }) else {
        return false;
    };
    conn.retiring = true;
    true
}

fn publish_exact_authed_conn(
    authed_conns: &mut [AuthedConn],
    conn_id: i32,
    registry_generation: u64,
) -> bool {
    let Some(conn) = authed_conns.iter_mut().find(|conn| {
        !conn.published
            && !conn.retiring
            && conn.conn_id == conn_id
            && conn.registry_generation == registry_generation
    }) else {
        return false;
    };
    conn.published = true;
    true
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn validate_cm_connection_authority(
    conn_id: i32,
    conn_type: ipc::CmAuthConnType,
    cm_auth_token: &str,
) -> ipc::CmConnectionAuthority {
    if conn_id <= 0 || cm_auth_token.is_empty() {
        return ipc::CmConnectionAuthority::default();
    }
    let authed_conns = AUTHED_CONNS.lock().unwrap();
    let Some(conn) = authed_conns.iter().find(|conn| {
        conn.is_live()
            && conn.conn_id == conn_id
            && conn.cm_auth_token == cm_auth_token
            && match (conn.conn_type, conn_type) {
                (AuthConnType::Remote, ipc::CmAuthConnType::Remote)
                | (AuthConnType::FileTransfer, ipc::CmAuthConnType::FileTransfer)
                | (AuthConnType::ViewCamera, ipc::CmAuthConnType::ViewCamera)
                | (AuthConnType::Terminal, ipc::CmAuthConnType::Terminal)
                | (AuthConnType::PortForward, ipc::CmAuthConnType::PortForward) => true,
                _ => false,
            }
    }) else {
        return ipc::CmConnectionAuthority::default();
    };
    ipc::CmConnectionAuthority {
        valid: true,
        file: conn.cm_file && conn_type.allows_file_authority(),
        clipboard: conn.cm_clipboard && conn_type.allows_clipboard_authority(),
    }
}

mod raii {
    // AUTHED_CONNS: exact authenticated-admission reservations, including live and retiring entries
    // CONTROL_PERMISSIONS_ARRAY: all non-None control permissions

    use super::*;
    pub struct AuthedConnID {
        conn_id: i32,
        conn_type: AuthConnType,
        registry_generation: u64,
        published: bool,
        end_requests: Option<HostEndRequests>,
        video_peer: Option<VideoPeer>,
        #[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
        final_remote_cleanup: Option<Arc<last_remote::RemoteLease>>,
    }

    impl AuthedConnID {
        pub async fn new(
            conn_id: i32,
            conn_type: AuthConnType,
            session_key: SessionKey,
            #[cfg(not(any(target_os = "android", target_os = "ios")))] cm_auth_token: String,
            #[cfg(not(any(target_os = "android", target_os = "ios")))] cm_file: bool,
            #[cfg(not(any(target_os = "android", target_os = "ios")))] cm_clipboard: bool,
        ) -> ResultType<Self> {
            let registry_generation = next_authed_conn_generation()?;
            let (host_end, end_requests) = tokio::sync::watch::channel(None);
            let owner = {
                let mut authed_conns = AUTHED_CONNS.lock().unwrap();
                #[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
                let Some(_not_ending) = last_remote::not_ending() else {
                    bail!("the server is ending");
                };
                ensure_authed_conn_registry_admission(&authed_conns, conn_id)?;
                authed_conns.push(AuthedConn {
                    conn_id,
                    conn_type,
                    session_key,
                    host_end,
                    registry_generation,
                    published: false,
                    retiring: false,
                    silent: None,
                    #[cfg(not(any(target_os = "android", target_os = "ios")))]
                    cm_auth_token,
                    #[cfg(not(any(target_os = "android", target_os = "ios")))]
                    cm_file,
                    #[cfg(not(any(target_os = "android", target_os = "ios")))]
                    cm_clipboard,
                });
                Self {
                    conn_id,
                    conn_type,
                    registry_generation,
                    published: false,
                    end_requests: Some(end_requests),
                    video_peer: None,
                    #[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
                    final_remote_cleanup: None,
                }
            };
            #[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
            if conn_type == AuthConnType::Remote {
                let mut owner = owner;
                owner.final_remote_cleanup = Some(Arc::new(last_remote::RemoteLease::acquire().await?));
                return Ok(owner);
            }
            Ok(owner)
        }

        /// A published session that holds none of the native resources of a Remote.
        #[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
        pub(super) fn published_for_test(conn_id: i32, conn_type: AuthConnType) -> Self {
            let registry_generation = next_authed_conn_generation().unwrap();
            let (host_end, end_requests) = tokio::sync::watch::channel(None);
            AUTHED_CONNS.lock().unwrap().push(AuthedConn {
                conn_id,
                conn_type,
                session_key: SessionKey {
                    peer_id: String::new(),
                    name: String::new(),
                    session_id: conn_id as u64,
                },
                host_end,
                registry_generation,
                published: true,
                retiring: false,
                silent: None,
                cm_auth_token: format!("test-{conn_id}"),
                cm_file: false,
                cm_clipboard: false,
            });
            Self {
                conn_id,
                conn_type,
                registry_generation,
                published: true,
                end_requests: Some(end_requests),
                video_peer: None,
                final_remote_cleanup: None,
            }
        }

        pub(super) fn commit_publication(&mut self) -> ResultType<()> {
            if self.published {
                bail!("authenticated connection owner was already published");
            }
            {
                let mut authed_conns = AUTHED_CONNS.lock().unwrap();
                if !publish_exact_authed_conn(
                    &mut authed_conns,
                    self.conn_id,
                    self.registry_generation,
                ) {
                    bail!("authenticated connection reservation is no longer current");
                }
            }
            self.published = true;
            Ok(())
        }

        pub(super) fn publish_resources(&self) {
            // A computer that cannot be kept awake can still be controlled.
            if let Err(error) = Self::publish_wakelock_state() {
                log::error!("The computer is not kept awake for this session: {error}");
            }
            use std::sync::Once;
            static _ONCE: Once = Once::new();
            _ONCE.call_once(|| {
                // It cannot fail for the first few functions.
                let _ = unsafe { hbb_common::libc::atexit(connection_shutdown_hook) };
            });
        }

        pub(super) fn set_silent(&self, silent: bool) {
            let mut authed_conns = AUTHED_CONNS.lock().unwrap();
            if let Some(conn) = authed_conns.iter_mut().find(|conn| {
                conn.conn_id == self.conn_id
                    && conn.registry_generation == self.registry_generation
            }) {
                conn.silent = silent.then(|| conn.silent.unwrap_or_else(Instant::now));
            }
        }

        pub(super) fn take_end_requests(&mut self) -> Option<HostEndRequests> {
            self.end_requests.take()
        }

        /// Gives a published Remote or ViewCamera session its share of the video state.
        pub(super) fn open_video_peer(&mut self, decoding: Option<SupportedDecoding>) {
            if self.published && self.conn_type.watches_video() && self.video_peer.is_none() {
                self.video_peer = Some(VideoPeer::open(self.conn_id, decoding));
            }
        }

        pub(super) fn video_peer(&self) -> Option<&VideoPeer> {
            self.video_peer.as_ref()
        }

        pub(super) fn video_peer_mut(&mut self) -> Option<&mut VideoPeer> {
            self.video_peer.as_mut()
        }

        fn publish_wakelock_state() -> ResultType<()> {
            let authed_conns = AUTHED_CONNS.lock().unwrap();
            let snapshot = WakelockSnapshot {
                connection_count: authed_conns.iter().filter(|conn| conn.is_live()).count(),
                remote_count: authed_conns
                    .iter()
                    .filter(|conn| conn.is_live() && conn.conn_type == AuthConnType::Remote)
                    .count(),
            };
            let publication = match wakelock_worker() {
                Ok(worker) if publish_wakelock_snapshot(&worker.sender, snapshot) => Ok(()),
                Ok(_) => Err("wakelock worker stopped before snapshot publication".to_owned()),
                Err(error) => Err(error),
            };
            drop(authed_conns);
            publication.map_err(|error| hbb_common::anyhow::anyhow!(error))
        }

        pub fn check_wake_lock_on_setting_changed() {
            let current =
                config::Config::get_bool_option(keys::OPTION_KEEP_AWAKE_DURING_INCOMING_SESSIONS);
            let cached = *WAKELOCK_KEEP_AWAKE_OPTION.lock().unwrap();
            if cached != Some(current) {
                if let Err(error) = Self::publish_wakelock_state() {
                    log::error!("Wakelock option reevaluation failed: {error}");
                }
            }
        }

        #[cfg(windows)]
        #[cfg(windows)]
        pub fn conn_count() -> usize {
            AUTHED_CONNS.lock().unwrap().iter().filter(|c| c.is_live()).count()
        }

        pub fn non_port_forward_conn_count() -> usize {
            AUTHED_CONNS
                .lock()
                .unwrap()
                .iter()
                .filter(|c| c.is_live() && c.conn_type != AuthConnType::PortForward)
                .count()
        }

        pub fn conn_type(&self) -> AuthConnType {
            self.conn_type
        }

        #[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
        pub(super) fn retain_resolution_cleanup(&self) -> ResultType<Arc<last_remote::RemoteLease>> {
            if !self.published || self.conn_type != AuthConnType::Remote {
                bail!("resolution work requires a published Remote owner");
            }
            let Some(lease) = self.final_remote_cleanup.as_ref() else {
                bail!("resolution cleanup lease is missing");
            };
            Ok(Arc::clone(lease))
        }

        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        pub fn registry_generation(&self) -> u64 {
            self.registry_generation
        }
    }

    impl Drop for AuthedConnID {
        fn drop(&mut self) {
            let marked_retiring = mark_exact_authed_conn_retiring(
                &mut AUTHED_CONNS.lock().unwrap(),
                self.conn_id,
                self.registry_generation,
            );
            if !marked_retiring {
                let error = format!(
                    "refusing stale authenticated connection cleanup for ID {} generation {}",
                    self.conn_id,
                    self.registry_generation
                );
                log::error!("{error}");
                return;
            }

            drop(self.video_peer.take());
            if self.published {
                #[cfg(not(any(target_os = "android", target_os = "ios")))]
                clear_relative_mouse_active(self.conn_id);
                #[cfg(not(any(target_os = "android", target_os = "ios")))]
                {
                    use crate::whiteboard;
                    whiteboard::unregister_whiteboard(self.conn_id);
                }
            }

            let removed = {
                let mut authed_conns = AUTHED_CONNS.lock().unwrap();
                remove_exact_authed_conn(
                    &mut authed_conns,
                    self.conn_id,
                    self.registry_generation,
                )
            };
            if !removed {
                let error = format!(
                    "authenticated connection ID {} generation {} disappeared during cleanup",
                    self.conn_id,
                    self.registry_generation
                );
                log::error!("{error}");
                return;
            }

            #[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
            drop(self.final_remote_cleanup.take());
            if self.published {
                if let Err(error) = Self::publish_wakelock_state() {
                    log::error!("Wakelock retirement snapshot publication failed: {error}");
                }
            }
        }
    }

    pub struct ControlPermissionsID {
        id: i32,
        control_permissions: Option<ControlPermissions>,
    }

    impl Drop for ControlPermissionsID {
        fn drop(&mut self) {
            if self.control_permissions.is_some() {
                let mut lock = CONTROL_PERMISSIONS_ARRAY.lock().unwrap();
                lock.retain(|(conn_id, _)| *conn_id != self.id);
            }
        }
    }
    impl ControlPermissionsID {
        pub fn new(id: i32, control_permissions: &Option<ControlPermissions>) -> Self {
            if let Some(s) = control_permissions {
                CONTROL_PERMISSIONS_ARRAY
                    .lock()
                    .unwrap()
                    .push((id, s.clone()));
            }
            Self {
                id,
                control_permissions: control_permissions.clone(),
            }
        }
    }
}

mod test {
    #[allow(unused)]
    use super::*;

    #[test]
    fn windows_terminal_process_authority_is_role_exact() {
        assert_eq!(
            windows_terminal_process_authority(true, true),
            Ok(WindowsTerminalProcessAuthority::ActiveSessionUser)
        );
        assert_eq!(
            windows_terminal_process_authority(false, false),
            Ok(WindowsTerminalProcessAuthority::ProcessOwner)
        );
        assert!(windows_terminal_process_authority(true, false).is_err());
        assert!(windows_terminal_process_authority(false, true).is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn retina() {
        let mut retina = Retina {
            displays: vec![DisplayInfo {
                x: 10,
                y: 10,
                width: 1000,
                height: 1000,
                scale: 2.0,
                ..Default::default()
            }],
        };
        let mut mouse: MouseEvent = MouseEvent {
            x: 510,
            y: 510,
            ..Default::default()
        };
        retina.on_mouse_event(&mut mouse, 0);
        assert_eq!(mouse.x, 260);
        assert_eq!(mouse.y, 260);
        let pos = CursorPosition {
            x: 260,
            y: 260,
            ..Default::default()
        };
        let msg = retina.on_cursor_pos(&pos, 0).unwrap();
        let pos = msg.cursor_position();
        assert_eq!(pos.x, 510);
        assert_eq!(pos.y, 510);
    }
}

#[cfg(test)]
mod controlled_file_write_tests {
    use super::*;

    fn limits(count: usize, bytes: usize) -> ControlledFileWriteLimits {
        ControlledFileWriteLimits {
            count,
            bytes,
            timeout: Duration::from_millis(25),
        }
    }

    #[hbb_common::tokio::test]
    async fn r_s11fh_controlled_file_writer_success_releases_exact_count_and_bytes() {
        let mut tracker = ControlledFileWriteTracker::with_limits(limits(2, 16));
        let context = ControlledFileWriteContext::response(Some(7), 3, "test file response");
        let reservation = tracker.reserve(context.clone(), 16).unwrap();
        let (completion, receipt) = hbb_common::tokio::sync::oneshot::channel();
        tracker.attach(reservation, receipt).unwrap();
        assert!(!tracker.is_empty());
        completion.send(Ok(())).unwrap();

        let completed = tracker.next().await.unwrap();
        assert_eq!(completed.context, Some(context));
        assert_eq!(completed.result, Ok(()));
        assert!(tracker.is_empty());
        assert_eq!(tracker.pending_bytes, 0);

        let replacement = tracker
            .reserve(
                ControlledFileWriteContext::response(Some(8), 4, "replacement response"),
                16,
            )
            .unwrap();
        assert!(tracker.cancel(replacement).unwrap().is_some());
        assert_eq!(tracker.pending_bytes, 0);
    }

    #[test]
    fn r_s11fh_controlled_file_writer_count_byte_and_sequence_limits_fail_closed() {
        let mut tracker = ControlledFileWriteTracker::with_limits(limits(1, 8));
        let first = tracker
            .reserve(
                ControlledFileWriteContext::response(Some(1), 0, "first response"),
                8,
            )
            .unwrap();
        assert!(tracker
            .reserve(
                ControlledFileWriteContext::response(Some(2), 0, "count overflow"),
                0,
            )
            .unwrap_err()
            .contains("completion capacity"));
        tracker.cancel(first).unwrap();
        assert!(tracker
            .reserve(
                ControlledFileWriteContext::response(Some(3), 0, "byte overflow"),
                9,
            )
            .unwrap_err()
            .contains("byte capacity"));

        tracker.next_id = u64::MAX;
        assert!(tracker
            .reserve(
                ControlledFileWriteContext::response(Some(4), 0, "sequence overflow"),
                1,
            )
            .unwrap_err()
            .contains("sequence exhausted"));
        assert!(tracker.is_empty());
        assert_eq!(tracker.pending_bytes, 0);
    }

    #[hbb_common::tokio::test]
    async fn r_s11fh_controlled_file_writer_failure_and_retirement_are_explicit() {
        let mut tracker = ControlledFileWriteTracker::with_limits(limits(2, 16));
        let failed_context = ControlledFileWriteContext::response(Some(5), 2, "failed response");
        let reservation = tracker.reserve(failed_context.clone(), 4).unwrap();
        let (completion, receipt) = hbb_common::tokio::sync::oneshot::channel();
        tracker.attach(reservation, receipt).unwrap();
        completion
            .send(Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "test writer failure",
            )))
            .unwrap();
        let completed = tracker.next().await.unwrap();
        assert_eq!(completed.context, Some(failed_context));
        assert!(completed
            .result
            .unwrap_err()
            .contains("test writer failure"));

        let canceled_context =
            ControlledFileWriteContext::response(Some(11), 4, "canceled receipt");
        let reservation = tracker.reserve(canceled_context.clone(), 4).unwrap();
        let (completion, receipt) = hbb_common::tokio::sync::oneshot::channel();
        tracker.attach(reservation, receipt).unwrap();
        drop(completion);
        let completed = tracker.next().await.unwrap();
        assert_eq!(completed.context, Some(canceled_context));
        assert!(completed
            .result
            .unwrap_err()
            .contains("retired before exact completion"));

        let retained_context = ControlledFileWriteContext::transfer_data(Some(6), 9);
        let reservation = tracker.reserve(retained_context.clone(), 4).unwrap();
        let (_completion, receipt) = hbb_common::tokio::sync::oneshot::channel();
        tracker.attach(reservation, receipt).unwrap();
        assert!(tracker.has_transfer_data());
        assert_eq!(tracker.retire(), vec![retained_context]);
        assert!(tracker.is_empty());
        assert_eq!(tracker.pending_bytes, 0);
    }

    #[hbb_common::tokio::test]
    async fn r_s11fh_controlled_file_writer_timeout_is_terminal_and_bounded() {
        let mut tracker = ControlledFileWriteTracker::with_limits(limits(1, 8));
        let context = ControlledFileWriteContext::response(Some(10), 0, "timed response");
        let reservation = tracker.reserve(context.clone(), 1).unwrap();
        let (_completion, receipt) = hbb_common::tokio::sync::oneshot::channel();
        tracker.attach(reservation, receipt).unwrap();

        let completed = tracker.next().await.unwrap();
        assert_eq!(completed.context, Some(context));
        assert!(completed.result.unwrap_err().contains("timed out"));
        assert!(tracker.is_empty());
    }

    #[hbb_common::tokio::test]
    async fn r_s11fh_controlled_file_frame_retains_its_exact_keyed_writer_receipt() {
        let (sender_side, receiver_side) = hbb_common::tokio::io::duplex(64);
        let local_addr = std::net::SocketAddr::from(([127, 0, 0, 1], 0));
        let mut sender_tcp = hbb_common::tcp::FramedStream::from(sender_side, local_addr);
        let mut receiver_tcp = hbb_common::tcp::FramedStream::from(receiver_side, local_addr);
        sender_tcp.set_max_packet_length(8 * 1024);
        receiver_tcp.set_max_packet_length(8 * 1024);
        sender_tcp.set_session_keys(hbb_common::cpace::DirectionalKeys {
            send: [0x31; 32],
            recv: [0x42; 32],
        });
        receiver_tcp.set_session_keys(hbb_common::cpace::DirectionalKeys {
            send: [0x42; 32],
            recv: [0x31; 32],
        });
        let mut sender = hbb_common::Stream::Tcp(sender_tcp);
        let mut receiver = hbb_common::Stream::Tcp(receiver_tcp);
        let message = fs::new_block(FileTransferBlock {
            id: 73,
            file_num: 6,
            data: vec![0x5a; 4_096].into(),
            ..Default::default()
        });
        let context = controlled_file_response_context(&message)
            .expect("the exact file response context must derive from its protobuf");
        let mut tracker = ControlledFileWriteTracker::with_limits(ControlledFileWriteLimits {
            count: 2,
            bytes: 8 * 1024,
            timeout: Duration::from_secs(1),
        });

        enqueue_controlled_file_message(&mut tracker, &mut sender, &message, context.clone())
            .await
            .expect("the exact controlled file frame must enter the bounded writer");
        assert!(
            hbb_common::tokio::time::timeout(Duration::from_millis(20), tracker.next())
                .await
                .is_err()
        );

        let encoded = receiver
            .next()
            .await
            .expect("the exact controlled file frame must arrive")
            .expect("the exact controlled file frame must authenticate");
        let decoded = Message::parse_from_bytes(encoded.as_ref())
            .expect("the exact controlled file frame must decode");
        assert!(matches!(
            decoded.union,
            Some(message::Union::FileResponse(response))
                if matches!(
                    &response.union,
                    Some(file_response::Union::Block(block))
                        if block.id == 73 && block.file_num == 6
                )
        ));

        let completed = tracker.next().await.unwrap();
        assert_eq!(completed.context, Some(context));
        assert_eq!(completed.result, Ok(()));
        assert!(tracker.is_empty());
    }
}
