use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{
        atomic::{AtomicBool, AtomicI32, Ordering},
        Arc, Mutex, RwLock, Weak,
    },
    time::Duration,
};

use bytes::Bytes;

pub use connection::*;
use hbb_common::{
    allow_err,
    anyhow::Context,
    bail,
    config::{Config, PermanentPasswordCredentialSnapshot, PermanentPasswordPrsRead},
    log,
    message_proto::*,
    protobuf::{Enum, Message as _},
    rendezvous_proto::*,
    tokio, ResultType, Stream,
};
use scrap::camera;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use service::ServiceTmpl;
use service::{EmptyExtraFieldService, GenericService, Service, Subscriber};
use video_service::VideoSource;

use crate::ipc::Data;

pub mod audio_service;
#[cfg(target_os = "windows")]
pub mod terminal_helper;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub mod terminal_service;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod clipboard_service;
#[cfg(target_os = "android")]
#[path = "server/phone_clipboard_service.rs"]
mod clipboard_service;
cfg_if::cfg_if! {
if #[cfg(not(target_os = "ios"))] {
// R-X6: the D-Bus deep-link module (org.rustdesk.rustdesk NewConnection) is excised.
#[cfg(not(target_os = "android"))]
pub mod input_service;
} else {
mod clipboard_service {
pub const NAME: &'static str = "";
}
}
}

#[cfg(any(target_os = "android", target_os = "ios"))]
pub mod input_service {
    pub const NAME_CURSOR: &'static str = "";
    pub const NAME_POS: &'static str = "";
    pub const NAME_WINDOW_FOCUS: &'static str = "";
}

mod connection;
pub mod display_service;
// R-X9 (slices 2-4): `pub mod portable_service;` is excised — the portable SYSTEM run-mode
// is removed; the installed LocalSystem service is the sole controlled entry.
mod service;
mod video_qos;
pub mod video_service;
pub mod incoming_recording;

#[cfg(any(target_os = "windows", test))]
#[derive(Clone)]
struct WindowsCredentialTransition {
    id: String,
    previous_storage: String,
    previous_salt: String,
    previous_tag: [u8; 32],
}

#[cfg(any(target_os = "windows", test))]
#[derive(Default)]
struct WindowsCredentialReplica {
    initialized: bool,
    storage: String,
    salt: String,
    tag: [u8; 32],
    transition: Option<WindowsCredentialTransition>,
}

#[cfg(any(target_os = "windows", test))]
impl WindowsCredentialReplica {
    fn resume_with<F, C>(
        &mut self,
        transition_id: &str,
        quiesced: bool,
        restore: F,
        clear_quiesce: C,
    ) -> ResultType<crate::ipc::WindowsCredentialReplicaState>
    where
        F: FnOnce(&str, &str) -> ResultType<()>,
        C: FnOnce(),
    {
        let Some(transition) = self.transition.as_ref() else {
            if !quiesced {
                return Ok(crate::ipc::WindowsCredentialReplicaState {
                    transition_id: None,
                    replica_tag: self.tag,
                    quiesced: false,
                });
            }
            bail!("Windows credential replica quiesce state is incomplete");
        };
        if transition.id != transition_id {
            bail!("Windows credential replica transition identity mismatch");
        }
        let transition = transition.clone();
        restore(&transition.previous_storage, &transition.previous_salt)?;
        self.storage = transition.previous_storage;
        self.salt = transition.previous_salt;
        self.tag = transition.previous_tag;
        self.transition = None;
        clear_quiesce();
        Ok(crate::ipc::WindowsCredentialReplicaState {
            transition_id: None,
            replica_tag: self.tag,
            quiesced: false,
        })
    }
}

#[cfg(target_os = "windows")]
static WINDOWS_CREDENTIAL_REPLICA: std::sync::OnceLock<std::sync::Mutex<WindowsCredentialReplica>> =
    std::sync::OnceLock::new();
#[cfg(any(target_os = "windows", test))]
static WINDOWS_CREDENTIAL_QUIESCED: AtomicBool = AtomicBool::new(false);

#[cfg(target_os = "windows")]
fn windows_credential_replica() -> &'static std::sync::Mutex<WindowsCredentialReplica> {
    WINDOWS_CREDENTIAL_REPLICA
        .get_or_init(|| std::sync::Mutex::new(WindowsCredentialReplica::default()))
}

#[cfg(target_os = "windows")]
fn initialize_windows_credential_replica(replica: &mut WindowsCredentialReplica) {
    if replica.initialized {
        return;
    }
    let (storage, salt) = Config::get_local_permanent_password_storage_and_salt();
    replica.tag = crate::ipc::windows_credential_replica_tag(&storage, &salt);
    replica.storage = storage;
    replica.salt = salt;
    replica.initialized = true;
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn windows_credential_authentication_is_quiesced() -> bool {
    WINDOWS_CREDENTIAL_QUIESCED.load(Ordering::Acquire)
}

#[cfg(any(target_os = "windows", test))]
fn quiesce_windows_credential_authentication() -> ResultType<()> {
    WINDOWS_CREDENTIAL_QUIESCED.store(true, Ordering::Release);
    if let Err(err) = Config::set_permanent_password_storage_for_runtime("", "") {
        WINDOWS_CREDENTIAL_QUIESCED.store(false, Ordering::Release);
        return Err(err);
    }
    Ok(())
}

#[cfg(any(target_os = "windows", test))]
fn resume_windows_credential_authentication() {
    WINDOWS_CREDENTIAL_QUIESCED.store(false, Ordering::Release);
}

#[cfg(target_os = "windows")]
pub(crate) fn quiesce_windows_credential_replica(
    transition_id: &str,
) -> ResultType<crate::ipc::WindowsCredentialReplicaState> {
    let mut replica = windows_credential_replica().lock().unwrap();
    initialize_windows_credential_replica(&mut replica);
    if let Some(transition) = replica.transition.as_ref() {
        if transition.id != transition_id {
            bail!("another Windows credential transition is already active");
        }
        return Ok(crate::ipc::WindowsCredentialReplicaState {
            transition_id: Some(transition.id.clone()),
            replica_tag: transition.previous_tag,
            quiesced: windows_credential_authentication_is_quiesced(),
        });
    }

    quiesce_windows_credential_authentication()?;
    replica.transition = Some(WindowsCredentialTransition {
        id: transition_id.to_owned(),
        previous_storage: replica.storage.clone(),
        previous_salt: replica.salt.clone(),
        previous_tag: replica.tag,
    });
    Ok(crate::ipc::WindowsCredentialReplicaState {
        transition_id: Some(transition_id.to_owned()),
        replica_tag: replica.tag,
        quiesced: true,
    })
}

#[cfg(target_os = "windows")]
pub(crate) fn apply_windows_credential_replica(
    transition_id: &str,
    storage: &str,
    salt: &str,
    replica_tag: [u8; 32],
) -> ResultType<crate::ipc::WindowsCredentialReplicaState> {
    if crate::ipc::windows_credential_replica_tag(storage, salt) != replica_tag {
        bail!("Windows credential replica tag does not match the supplied snapshot");
    }
    let mut replica = windows_credential_replica().lock().unwrap();
    initialize_windows_credential_replica(&mut replica);
    let Some(transition) = replica.transition.as_ref() else {
        if replica.tag == replica_tag {
            return Ok(crate::ipc::WindowsCredentialReplicaState {
                transition_id: None,
                replica_tag,
                quiesced: windows_credential_authentication_is_quiesced(),
            });
        }
        bail!("Windows credential replica has no matching active transition");
    };
    if transition.id != transition_id {
        bail!("Windows credential replica transition identity mismatch");
    }
    Config::set_permanent_password_storage_for_runtime(storage, salt)?;
    replica.storage = storage.to_owned();
    replica.salt = salt.to_owned();
    replica.tag = replica_tag;
    replica.transition = None;
    resume_windows_credential_authentication();
    Ok(crate::ipc::WindowsCredentialReplicaState {
        transition_id: None,
        replica_tag,
        quiesced: false,
    })
}

#[cfg(target_os = "windows")]
pub(crate) fn resume_windows_credential_replica(
    transition_id: &str,
) -> ResultType<crate::ipc::WindowsCredentialReplicaState> {
    let mut replica = windows_credential_replica().lock().unwrap();
    initialize_windows_credential_replica(&mut replica);
    replica.resume_with(
        transition_id,
        windows_credential_authentication_is_quiesced(),
        |storage, salt| {
            Config::set_permanent_password_storage_for_runtime(storage, salt).map(|_| ())
        },
        resume_windows_credential_authentication,
    )
}

#[cfg(target_os = "windows")]
pub(crate) fn query_windows_credential_replica() -> crate::ipc::WindowsCredentialReplicaState {
    let mut replica = windows_credential_replica().lock().unwrap();
    initialize_windows_credential_replica(&mut replica);
    crate::ipc::WindowsCredentialReplicaState {
        transition_id: replica
            .transition
            .as_ref()
            .map(|transition| transition.id.clone()),
        replica_tag: replica.tag,
        quiesced: windows_credential_authentication_is_quiesced(),
    }
}

/// The credential state that decides whether the public listener may be bound.
///
/// This and the snapshot below run for every accepted connection, so they only read memory. They
/// never contact the credential's owner and never change the credential or its generation.
pub async fn effective_permanent_password_prs_status() -> PermanentPasswordPrsRead {
    Config::read_permanent_password_prs()
}

pub async fn effective_permanent_password_credential_snapshot(
) -> PermanentPasswordCredentialSnapshot {
    Config::read_permanent_password_credential_snapshot()
}

pub type Childs = Arc<Mutex<Vec<std::process::Child>>>;
type ConnMap = HashMap<i32, ConnInner>;

lazy_static::lazy_static! {
    pub static ref CHILD_PROCESS: Childs = Default::default();
    // IDs are process-wide because controlled Server generations and the outgoing-audio
    // CLIENT_SERVER share connection-manager and live-connection bookkeeping.
    static ref LAST_CONNECTION_ID: AtomicI32 =
        AtomicI32::new(hbb_common::rand::random::<i32>() % 1000 + 1000);
    // A client server used to provide local services(audio, video, clipboard, etc.)
    // for all initiative connections.
    //
    // [Note]
    // ugly
    // Now we use this [`CLIENT_SERVER`] to do following operations:
    // - record local audio, and send to remote
    pub static ref CLIENT_SERVER: ServerPtr = new_client_server();
}

#[cfg(windows)]
lazy_static::lazy_static! {
    /// Every Remote connection subscribes to this service, so the end of privacy mode reaches its
    /// owner through that connection's own control channel.
    static ref PRIVACY_NOTICES: GenericService = {
        let notices = GenericService::new("privacy_notices".to_owned(), false);
        let (known, sender) = (notices.clone(), notices.clone());
        crate::privacy_mode::set_connection_notices(
            move |conn_id| known.is_subed(conn_id),
            move |message, conn_id| sender.send_to(message, conn_id),
        );
        notices
    };
}

fn allocate_connection_id_from(last_id: &AtomicI32) -> Option<i32> {
    last_id
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
            current.checked_add(1)
        })
        .ok()
        .and_then(|previous| previous.checked_add(1))
}

pub(crate) fn allocate_connection_id() -> Option<i32> {
    allocate_connection_id_from(&LAST_CONNECTION_ID)
}

#[cfg(test)]
mod connection_id_allocator_tests {
    use super::*;

    #[test]
    fn r_s11iu_connection_ids_fail_closed_instead_of_wrapping() {
        let last_id = AtomicI32::new(i32::MAX - 1);
        assert_eq!(allocate_connection_id_from(&last_id), Some(i32::MAX));
        assert_eq!(allocate_connection_id_from(&last_id), None);
        assert_eq!(allocate_connection_id_from(&last_id), None);
        assert_eq!(last_id.load(Ordering::Relaxed), i32::MAX);
    }

    #[test]
    fn r_s11iu_connection_ids_are_unique_across_concurrent_callers() {
        let ids = std::thread::scope(|scope| {
            let mut workers = Vec::new();
            for _ in 0..16 {
                workers.push(scope.spawn(|| {
                    (0..32)
                        .map(|_| allocate_connection_id().unwrap())
                        .collect::<Vec<_>>()
                }));
            }
            workers
                .into_iter()
                .flat_map(|worker| worker.join().unwrap())
                .collect::<Vec<_>>()
        });
        let mut sorted = ids;
        sorted.sort_unstable();
        assert!(sorted.iter().all(|id| *id > 0));
        sorted.dedup();
        assert_eq!(sorted.len(), 16 * 32);
    }
}

// ── R-T1 / R-T0 / R-T12: DMZ connection-flood bound + flood-safe observability ────────────
/// R-T0 rule 1 / R-T12: a per-event log on the shed / rate-limit / key-confirmation hot
/// paths is itself a log-amplification DoS under the very flood it reports, so events are
/// counted lock-free and a single summary line is emitted at most once per this interval.
const SECURITY_LOG_INTERVAL: std::time::Duration = std::time::Duration::from_secs(10);

lazy_static::lazy_static! {
    static ref SEC_SHED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    static ref SEC_RATE_LIMITED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    static ref SEC_KEY_CONFIRM: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    static ref SEC_LOG_STATE: std::sync::Mutex<(Option<std::time::Instant>, Option<std::net::IpAddr>)> =
        std::sync::Mutex::new((None, None));
    static ref ACCEPT_ERR_COUNT: std::sync::atomic::AtomicU64 =
        std::sync::atomic::AtomicU64::new(0);
    static ref ACCEPT_ERR_LOG_STATE: std::sync::Mutex<(Option<std::time::Instant>, Option<&'static str>)> =
        std::sync::Mutex::new((None, None));
    static ref ACCEPT_NODELAY_ERR: std::sync::atomic::AtomicU64 =
        std::sync::atomic::AtomicU64::new(0);
    static ref ACCEPT_KEEPALIVE_ERR: std::sync::atomic::AtomicU64 =
        std::sync::atomic::AtomicU64::new(0);
    static ref ACCEPT_SETUP_LOG_STATE: std::sync::Mutex<(Option<std::time::Instant>, Option<std::net::IpAddr>)> =
        std::sync::Mutex::new((None, None));
    /// R-T9 (§20): the process-wide graceful-shutdown signal. Cancelled by the SIGTERM/SIGINT
    /// handler (`direct_service::start_direct_only`); the accept loop observes it and stops
    /// accepting, and every live connection's run-loop wakes on its `cancelled()` select-arm to
    /// send a CloseReason, flush the writer, and notify the CM before the process exits.
    static ref SHUTDOWN_TOKEN: hbb_common::tokio_util::sync::CancellationToken =
        hbb_common::tokio_util::sync::CancellationToken::new();
}

/// R-T12 security-event categories whose hot-path observability is rate-limited (R-T0 rule 1).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SecurityEvent {
    /// R-T1(b): a connection that had to give way before it proved the password.
    Shed,
    /// R-S10: a source shed because it exceeded the online-guess rate.
    RateLimited,
    /// R-P3 / R-P14c: a key-confirmation tag mismatch (an online password guess).
    KeyConfirmFail,
}

#[derive(Clone, Copy)]
pub enum AcceptSetupEvent {
    NodelayFailed,
    KeepaliveFailed,
}

/// R-T12 / R-S10: record a security event and emit at most one aggregated summary line per
/// `SECURITY_LOG_INTERVAL` (with the most-recent source). Lock-light by construction: the
/// counters are lock-free atomics, and the periodic flush is gated on a non-blocking
/// `try_lock`, so a flood never serializes on it. This is the "only audit signal on a
/// serverless box" (R-S10) made flood-safe (R-T0 rule 1) — never one log line per event.
pub fn note_security_event(kind: SecurityEvent, ip: std::net::IpAddr) {
    use std::sync::atomic::Ordering::Relaxed;
    match kind {
        SecurityEvent::Shed => {
            SEC_SHED.fetch_add(1, Relaxed);
        }
        SecurityEvent::RateLimited => {
            SEC_RATE_LIMITED.fetch_add(1, Relaxed);
        }
        SecurityEvent::KeyConfirmFail => {
            SEC_KEY_CONFIRM.fetch_add(1, Relaxed);
        }
    }
    if let Ok(mut state) = SEC_LOG_STATE.try_lock() {
        state.1 = Some(ip);
        let due = match state.0 {
            None => true,
            Some(t) => t.elapsed() >= SECURITY_LOG_INTERVAL,
        };
        if due {
            let shed = SEC_SHED.swap(0, Relaxed);
            let rate_limited = SEC_RATE_LIMITED.swap(0, Relaxed);
            let key_confirmation_failures = SEC_KEY_CONFIRM.swap(0, Relaxed);
            if shed + rate_limited + key_confirmation_failures > 0 {
                state.0 = Some(std::time::Instant::now());
                log::warn!(
                    "R-S10/R-T12 security summary (last {:?}): shed={} rate_limited={} key_confirmation_failures={} recent_src={:?}",
                    SECURITY_LOG_INTERVAL,
                    shed,
                    rate_limited,
                    key_confirmation_failures,
                    state.1
                );
            }
        }
    }
}

/// R-T12: a real `accept()` error (e.g. EMFILE/ENFILE under fd-exhaustion) — observed as an
/// aggregated periodic summary so a sustained accept-error storm cannot itself log-flood while the
/// operator still sees how many accept failures were suppressed and what errno class was most recent.
pub fn note_accept_error(err: &std::io::Error) {
    use std::sync::atomic::Ordering::Relaxed;
    ACCEPT_ERR_COUNT.fetch_add(1, Relaxed);
    let class = accept_error_class(err).unwrap_or(" — transient accept error");
    if let Ok(mut state) = ACCEPT_ERR_LOG_STATE.try_lock() {
        state.1 = Some(class);
        let due = match state.0 {
            None => true,
            Some(t) => t.elapsed() >= SECURITY_LOG_INTERVAL,
        };
        if due {
            let count = ACCEPT_ERR_COUNT.swap(0, Relaxed);
            if count > 0 {
                state.0 = Some(std::time::Instant::now());
                log::warn!(
                    "R-T12 accept-error summary (last {:?}): count={} last_error={} errno={:?} last_class={}",
                    SECURITY_LOG_INTERVAL,
                    count,
                    err,
                    err.raw_os_error(),
                    state.1.unwrap_or(class)
                );
            }
        }
    }
}

/// R-T0/R-T10: accepted-socket setup failures are on the attacker-reachable accept hot path.
/// Report them, but aggregate them so a platform-level keepalive/nodelay failure cannot become
/// a log-amplification DoS under a connection flood.
pub fn note_accept_setup_error(kind: AcceptSetupEvent, ip: std::net::IpAddr, err: &std::io::Error) {
    use std::sync::atomic::Ordering::Relaxed;
    match kind {
        AcceptSetupEvent::NodelayFailed => {
            ACCEPT_NODELAY_ERR.fetch_add(1, Relaxed);
        }
        AcceptSetupEvent::KeepaliveFailed => {
            ACCEPT_KEEPALIVE_ERR.fetch_add(1, Relaxed);
        }
    }
    if let Ok(mut state) = ACCEPT_SETUP_LOG_STATE.try_lock() {
        state.1 = Some(ip);
        let due = match state.0 {
            None => true,
            Some(t) => t.elapsed() >= SECURITY_LOG_INTERVAL,
        };
        if due {
            let nodelay_failed = ACCEPT_NODELAY_ERR.swap(0, Relaxed);
            let keepalive_failed = ACCEPT_KEEPALIVE_ERR.swap(0, Relaxed);
            if nodelay_failed + keepalive_failed > 0 {
                state.0 = Some(std::time::Instant::now());
                log::warn!(
                    "R-T0/R-T10 accepted-socket setup summary (last {:?}): nodelay_failed={} keepalive_failed={} recent_src={:?} last_error={}",
                    SECURITY_LOG_INTERVAL,
                    nodelay_failed,
                    keepalive_failed,
                    state.1,
                    err
                );
            }
        }
    }
}

/// R-T12: map the fd/resource-exhaustion accept() errnos via raw_os_error() so the operator sees the
/// CAUSE, not a bare number — under the R-T1 connection flood the box hits its fd/socket ceiling and
/// accept() returns exactly these while the kernel keeps the socket readable (the busy-spin the
/// escalating back-off damps). EMFILE/ENFILE/ENOBUFS on unix; WSAEMFILE/WSAENOBUFS on Windows.
fn accept_error_class(err: &std::io::Error) -> Option<&'static str> {
    Some(match err.raw_os_error() {
        #[cfg(not(windows))]
        Some(n) if n == hbb_common::libc::EMFILE || n == hbb_common::libc::ENFILE => {
            " = process/system fd table exhausted (EMFILE/ENFILE)"
        }
        #[cfg(not(windows))]
        Some(n) if n == hbb_common::libc::ENOBUFS || n == hbb_common::libc::ENOMEM => {
            " = kernel socket buffers/memory exhausted (ENOBUFS/ENOMEM)"
        }
        #[cfg(windows)]
        Some(10024) => " = process socket table exhausted (WSAEMFILE)",
        #[cfg(windows)]
        Some(10055) => " = no buffer space (WSAENOBUFS)",
        _ => return None,
    })
}

/// Whether accept() failed because this process or host ran out of a resource. Any other error is
/// about one connection that is already gone: `accept` reports WSAECONNRESET on Windows and
/// ECONNABORTED on BSD when the peer resets first, and Linux passes on the new socket's own error.
pub fn accept_error_is_exhaustion(err: &std::io::Error) -> bool {
    accept_error_class(err).is_some()
}

/// R-T9 (§20): a clone of the process-wide shutdown token. A connection's run-loop holds one and
/// selects on `.cancelled()`, so a graceful shutdown drains it (send CloseReason → flush → CM
/// Close) instead of a mid-write SIGKILL truncating an in-flight transfer on the peer.
pub fn shutdown_token() -> hbb_common::tokio_util::sync::CancellationToken {
    SHUTDOWN_TOKEN.clone()
}

/// R-T9: the cheap synchronous check the accept loop polls — once true it stops accepting and
/// drops its `TcpListener` so new SYNs get an RST.
pub fn is_shutting_down() -> bool {
    SHUTDOWN_TOKEN.is_cancelled()
}

static SHUTDOWN_FAILURE_LATCHED: AtomicBool = AtomicBool::new(false);

fn graceful_shutdown_exit_code(failure_latched: bool) -> i32 {
    if failure_latched {
        1
    } else {
        0
    }
}

pub fn request_graceful_shutdown() {
    #[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
    close_connection_admission();
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    input_service::close_owned_input_admission();
    if !SHUTDOWN_TOKEN.is_cancelled() {
        log::info!("R-T9: graceful shutdown initiated — stop accepting, drain live sessions");
        SHUTDOWN_TOKEN.cancel();
    }
}

/// Preserve a fatal listener failure across the shared asynchronous drain. The
/// finalizer may already be running on another task, so the failure outcome must
/// be latched before cancellation makes the listener guards disappear.
pub(crate) fn request_graceful_shutdown_after_listener_failure() {
    SHUTDOWN_FAILURE_LATCHED.store(true, Ordering::Release);
    request_graceful_shutdown();
}

/// Fail-stop an authority owner after durable state can no longer be reconciled with its live
/// replica. The service supervisor must exit nonzero so its manager starts one fresh generation;
/// continuing to admit work with divergent credential state would be unsafe.
pub(crate) fn request_graceful_shutdown_after_authority_failure() {
    SHUTDOWN_FAILURE_LATCHED.store(true, Ordering::Release);
    request_graceful_shutdown();
}

/// R-T9 (§20): finish a graceful shutdown after cancellation has stopped admission. (1) stop
/// accepting — the accept loop observes the cancelled token and drops the listener (new SYNs RST);
/// (2) signal every live connection to close gracefully (each run-loop's `cancelled()` arm sends
/// its CloseReason, flushes, and delivers the CM `Close`); (3) wait up to a BOUNDED deadline —
/// deliberately shorter than the unit's `TimeoutStopSec` (30 s) so systemd's SIGKILL stays only a
/// backstop — for authenticated sessions to retire; (4) force ordinary network exit after that
/// deadline, while retaining accepted native input and final-Remote cleanup until their exact
/// off-runtime workers drain. A normal requested shutdown exits 0; an unexpected authority-
/// bearing listener loss that initiated the drain exits 1. The retained desktop lifecycle owner is
/// the sole caller, after it has joined both the exact public-listener task and the exact native
/// local-IPC worker. It then closes and joins the retained final-Remote and wakelock threads
/// before process exit, without constructing workers that were never admitted.
pub(crate) async fn finish_graceful_shutdown() -> ! {
    let deadline = std::time::Duration::from_secs(8);
    let start = std::time::Instant::now();
    loop {
        let remaining_sessions = authenticated_connection_reservation_count();
        let final_remote_cleanup_drained = final_remote_cleanup_is_drained();
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let input_drained = input_service::owned_input_is_drained();
        #[cfg(any(target_os = "android", target_os = "ios"))]
        let input_drained = true;
        if remaining_sessions == 0 && final_remote_cleanup_drained && input_drained {
            break;
        }
        if start.elapsed() >= deadline && final_remote_cleanup_drained && input_drained {
            log::warn!(
                "R-T9: drain deadline reached with {} authenticated reservation(s) remaining and final-Remote cleanup drained={} — forcing exit",
                remaining_sessions,
                final_remote_cleanup_drained
            );
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    #[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
    match tokio::task::spawn_blocking(retire_connection_workers).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => {
            log::error!("Connection worker retirement failed: {error}");
            SHUTDOWN_FAILURE_LATCHED.store(true, Ordering::Release);
        }
        Err(error) => {
            log::error!("Connection worker retirement task failed: {error}");
            SHUTDOWN_FAILURE_LATCHED.store(true, Ordering::Release);
        }
    }
    let exit_code = graceful_shutdown_exit_code(SHUTDOWN_FAILURE_LATCHED.load(Ordering::Acquire));
    log::info!("R-T9: graceful shutdown complete — exiting {exit_code}");
    std::process::exit(exit_code);
}

#[cfg(test)]
mod graceful_shutdown_tests {
    use super::graceful_shutdown_exit_code;

    #[test]
    fn r_s11e53_listener_failure_selects_nonzero_process_status() {
        assert_eq!(graceful_shutdown_exit_code(false), 0);
        assert_eq!(graceful_shutdown_exit_code(true), 1);
    }
}

pub struct Server {
    connections: ConnMap,
    services: HashMap<String, Box<dyn Service>>,
    #[cfg(target_os = "linux")]
    camera_pool: Arc<Mutex<camera::CameraCatalogPool>>,
    #[cfg(target_os = "linux")]
    camera_connections: HashMap<i32, Arc<camera::CameraCatalog>>,
    #[cfg(target_os = "linux")]
    retiring_camera_services: Vec<Box<dyn Service>>,
    #[cfg(target_os = "android")]
    android_generation: Option<std::num::NonZeroU64>,
}

pub type ServerPtr = Arc<RwLock<Server>>;
pub type ServerPtrWeak = Weak<RwLock<Server>>;

#[cfg(target_os = "android")]
fn new_client_server() -> ServerPtr {
    let mut server = Server {
        connections: HashMap::new(),
        services: HashMap::new(),
        android_generation: None,
    };
    // The Android client-side server owns outgoing voice-call audio only. It has no
    // controlled MainService generation and therefore must not construct display/video workers.
    server.add_service(Box::new(audio_service::new_for_viewer()));
    Arc::new(RwLock::new(server))
}

#[cfg(not(target_os = "android"))]
fn new_client_server() -> ServerPtr {
    new_with_audio(audio_service::new_for_viewer())
}

pub fn new(#[cfg(target_os = "android")] android_generation: std::num::NonZeroU64) -> ServerPtr {
    new_with_audio(
        audio_service::new(),
        #[cfg(target_os = "android")]
        android_generation,
    )
}

fn new_with_audio(
    audio: GenericService,
    #[cfg(target_os = "android")] android_generation: std::num::NonZeroU64,
) -> ServerPtr {
    let mut server = Server {
        connections: HashMap::new(),
        services: HashMap::new(),
        #[cfg(target_os = "linux")]
        camera_pool: Arc::new(Mutex::new(camera::CameraCatalogPool::default())),
        #[cfg(target_os = "linux")]
        camera_connections: HashMap::new(),
        #[cfg(target_os = "linux")]
        retiring_camera_services: Vec::new(),
        #[cfg(target_os = "android")]
        android_generation: Some(android_generation),
    };
    server.add_service(Box::new(audio));
    #[cfg(not(target_os = "ios"))]
    {
        server.add_service(Box::new(display_service::new(
            #[cfg(target_os = "android")]
            android_generation.get(),
        )));
        server.add_service(Box::new(clipboard_service::new(
            clipboard_service::NAME.to_owned(),
        )));
        #[cfg(feature = "unix-file-copy-paste")]
        server.add_service(Box::new(clipboard_service::new(
            clipboard_service::FILE_NAME.to_owned(),
        )));
    }
    #[cfg(windows)]
    server.add_service(Box::new(PRIVACY_NOTICES.clone()));
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        if !display_service::capture_cursor_embedded() {
            server.add_service(Box::new(input_service::new_cursor()));
            server.add_service(Box::new(input_service::new_pos()));
            #[cfg(target_os = "linux")]
            if scrap::is_x11() {
                // Wayland tells nobody which window has the focus.
                server.add_service(Box::new(input_service::new_window_focus()));
            }
            #[cfg(not(target_os = "linux"))]
            server.add_service(Box::new(input_service::new_window_focus()));
        }
    }
    // Terminal service is created per connection, not globally
    Arc::new(RwLock::new(server))
}

/// Keys a connection that was just accepted and runs its session. Until the password is proved, this
/// costs a socket and a small task.
pub async fn create_tcp_connection(
    server: ServerPtr,
    stream: tokio::net::TcpStream,
    addr: SocketAddr,
    stranger: crate::direct_service::Stranger,
    // Android binds every controlled callback to the exact foreground-service/listener
    // generation that accepted it. Other targets always pass None.
    android_generation: Option<u64>,
    // The exact owner of the accepting listener supplies the connection lifetime. Desktop/iOS
    // use the process-wide controlled-server token; Android uses the retained MainService worker
    // generation token. A connection never reloads ambient shutdown state after admission.
    cancellation: hbb_common::tokio_util::sync::CancellationToken,
) -> ResultType<()> {
    // R-P5 / R-P14 / §8: keying is the single mandatory CPace handshake, run
    // UNCONDITIONALLY: there are no identity keys (R-P5), no alternate keying path to select, and
    // no downgrade (R-P11). R-A1: an unkeyed stream never exists beyond this point.
    let own_address = stream.local_addr();
    let (stream, credential_generation) = tokio::select! {
        biased;
        _ = cancellation.cancelled() => return Ok(()),
        authenticated = authenticate_tcp_stream(stream, addr, stranger) => authenticated?,
    };
    if let Ok(own_address) = own_address {
        crate::direct_service::note_login(own_address, addr.ip());
    }
    // Allocate a session id only after CPace succeeds. Failed pre-key attempts are attacker input
    // and must not mutate authenticated-session accounting or drive an unbounded id counter.
    if cancellation.is_cancelled() {
        return Ok(());
    }
    let Some(id) = allocate_connection_id() else {
        bail!("process-wide connection IDs are exhausted");
    };

    #[cfg(target_os = "macos")]
    crate::platform::declare_remote_user_activity();
    // The session is large. In a box it takes no memory for connections that never get here.
    Box::pin(Connection::start(
        addr,
        stream,
        id,
        Arc::downgrade(&server),
        None, // Direct connections don't have control_permissions
        credential_generation,
        android_generation,
        // No session can cancel its listener or another session.
        cancellation.child_token(),
    ))
    .await;
    Ok(())
}

/// Runs the single mandatory CPace handshake (R-P14 / R-S1) and returns the keyed stream and the
/// generation of the credential that keyed it.
pub(crate) async fn authenticate_tcp_stream(
    mut stream: tokio::net::TcpStream,
    addr: SocketAddr,
    mut stranger: crate::direct_service::Stranger,
) -> ResultType<(Stream, u64)> {
    use crate::direct_service::guesses;
    use hbb_common::cpace;

    let proved = hbb_common::timeout(cpace::RESPONDER_HANDSHAKE_TIMEOUT_MS, async {
        let greeting = cpace::receive_greeting(&mut stream);
        let Some(greeting) = stranger.unless_displaced(greeting).await else {
            bail!(DISPLACED);
        };
        let greeting = greeting.map_err(refused_handshake)?;
        let (source, home) = (stranger.source(), stranger.home());
        let guesser = match guesses::guesser(source, home, greeting.ticket.as_ref()) {
            Ok(guesser) => guesser,
            Err(pause) => {
                note_security_event(SecurityEvent::RateLimited, addr.ip());
                return refuse(&mut stream, &mut stranger, Some(pause)).await;
            }
        };
        // A viewer is silent until it has the answer. If anything can be read before, the peer has
        // left, or it sends what nobody reads and the kernel would have to keep.
        let granted = tokio::select! {
            biased;
            _ = anything_to_read(&stream) => bail!("The peer did not wait for the answer"),
            granted = stranger.turn(guesser) => granted,
        };
        if !granted {
            bail!(DISPLACED);
        }
        // The PRS is this process's current credential, read from memory for each connection
        // (R-P1/R-S16): the stored one, or the runtime replica of a service-owned one. An empty PRS
        // fails closed (R-S9).
        #[cfg(target_os = "windows")]
        if windows_credential_authentication_is_quiesced() {
            bail!("Permanent password transition is in progress");
        }
        let credential = effective_permanent_password_credential_snapshot().await;
        let (prs_status, credential_generation) = credential.into_parts();
        let prs = match prs_status {
            PermanentPasswordPrsRead::Available(prs) => prs,
            PermanentPasswordPrsRead::Empty => {
                bail!("Refusing connection: no permanent password set (R-S9)")
            }
            PermanentPasswordPrsRead::UndecryptableStorage => {
                bail!("Refusing connection: permanent password storage is undecryptable (R-S9)")
            }
        };
        stranger.answered();
        let challenge = cpace::answer_greeting(&mut stream, &prs, greeting)
            .await
            .map_err(refused_handshake)?;
        let proof = challenge.receive_proof(&mut stream);
        let Some(proof) = stranger.unless_displaced(proof).await else {
            bail!(DISPLACED);
        };
        let proof = proof.map_err(refused_handshake)?;
        let confirmation = match guesses::check(guesser, || challenge.check(proof)) {
            Ok(Ok(confirmation)) => confirmation,
            Ok(Err(error)) if error.is_password_guess() => {
                note_security_event(SecurityEvent::KeyConfirmFail, addr.ip());
                return refuse(&mut stream, &mut stranger, None).await;
            }
            Ok(Err(error)) => return Err(refused_handshake(error)),
            Err(pause) => {
                note_security_event(SecurityEvent::RateLimited, addr.ip());
                return refuse(&mut stream, &mut stranger, Some(pause)).await;
            }
        };
        stranger.stay();
        // A viewer that has a ticket keeps it. It stores the new one, and connects often.
        let ticket = match guesser {
            guesses::Guesser::Viewer(_) => None,
            _ => guesses::new_ticket(),
        };
        let (keys, _) = confirmation
            .send(&mut stream, ticket)
            .await
            .map_err(refused_handshake)?;
        Ok::<_, hbb_common::anyhow::Error>((keys, credential_generation))
    })
    .await;
    let (keys, credential_generation) =
        proved.unwrap_or_else(|_| Err(hbb_common::anyhow::anyhow!("CPace handshake took too long")))?;

    crate::direct_service::set_up_session_socket(&stream, addr.ip());
    #[cfg(target_os = "windows")]
    if windows_credential_authentication_is_quiesced() {
        bail!("Permanent password transition interrupted the handshake");
    }
    // A credential replaced during the handshake is refused before anything else is done for
    // the peer. The comparison that decides is repeated below, under the generation lock and
    // together with the key installation.
    let confirmed_generation = effective_permanent_password_credential_snapshot()
        .await
        .generation();
    if confirmed_generation != credential_generation {
        bail!("CPace credential changed during handshake");
    }
    let local_addr = stream
        .local_addr()
        .unwrap_or(Config::get_any_listen_addr(true));
    let keyed = Config::with_current_permanent_password_generation(credential_generation, || {
        #[cfg(target_os = "windows")]
        if windows_credential_authentication_is_quiesced() {
            return None;
        }
        Some(Stream::keyed(stream, local_addr, keys))
    });
    match keyed.flatten() {
        Some(stream) => Ok((stream, credential_generation)),
        None => bail!("CPace credential changed before key installation"),
    }
}

/// Ends when there is something to read, or with the connection, and leaves it unread.
///
/// Not `TcpStream::peek`: on Windows, mio asks for a socket's next event only inside its `do_io`, and its
/// `peek` (1.0.3) goes past it. After a peek that found nothing, no later read of that socket would wake.
async fn anything_to_read(stream: &tokio::net::TcpStream) {
    let mut first = [std::mem::MaybeUninit::uninit()];
    stream
        .async_io(tokio::io::Interest::READABLE, || {
            socket2::SockRef::from(stream).peek(&mut first)
        })
        .await
        .ok();
}

/// Why a connection ended that had to give way (`direct_service::Strangers`).
const DISPLACED: &str = "Gave way to a newer connection before the password";

/// Ends a connection with a wrong password, or with one that is not checked now because too many
/// wrong ones were tried.
async fn refuse<T>(
    stream: &mut tokio::net::TcpStream,
    stranger: &mut crate::direct_service::Stranger,
    pause: Option<std::time::Duration>,
) -> ResultType<T> {
    let told = hbb_common::cpace::send_refusal(stream, pause);
    stranger.unless_displaced(told).await;
    bail!("The password was refused")
}

fn refused_handshake(error: hbb_common::cpace::HandshakeError) -> hbb_common::anyhow::Error {
    hbb_common::anyhow::anyhow!("CPace handshake failed: {error:?}")
}

impl Server {
    fn is_video_service_name(name: &str) -> bool {
        name.starts_with(VideoSource::Monitor.service_name_prefix())
            || name.starts_with(VideoSource::Camera(0).service_name_prefix())
    }

    fn ensure_video_service(&mut self, source: VideoSource, display: usize) -> bool {
        let service_name = video_service::get_service_name(source, display);
        if self.contains(&service_name) {
            return true;
        }
        #[cfg(target_os = "linux")]
        let camera_catalog = match source {
            VideoSource::Monitor => None,
            VideoSource::Camera(generation) => {
                self.reap_camera_services();
                if self.retiring_camera_services.len() >= 16 {
                    return false;
                }
                let Some(catalog) = self.camera_connections.values().find(|catalog| {
                    catalog.generation() == generation && !catalog.is_retired()
                        && catalog.display(display).is_some()
                }) else { return false; };
                Some(Arc::clone(catalog))
            }
        };
        #[cfg(target_os = "android")]
        let Some(android_generation) = self.android_generation
        else {
            log::error!(
                "refusing to construct an Android video service without controlled MainService authority"
            );
            return false;
        };
        self.add_service(Box::new(video_service::new(
            source,
            display,
            #[cfg(target_os = "linux")]
            camera_catalog,
            #[cfg(target_os = "android")]
            android_generation.get(),
        )));
        true
    }

    #[cfg(not(target_os = "linux"))]
    pub fn try_add_primary_camera_service(&mut self) {
        if !camera::primary_camera_exists() {
            return;
        }
        self.ensure_video_service(VideoSource::Camera(0), camera::PRIMARY_CAMERA_IDX);
    }

    #[cfg(target_os = "linux")]
    fn reap_camera_services(&mut self) {
        self.retiring_camera_services.retain(|service| {
            if service.is_finished() {
                service.join();
                false
            } else {
                true
            }
        });
    }

    #[cfg(target_os = "linux")]
    fn reserve_camera_connection(&mut self, id: i32, catalog: Arc<camera::CameraCatalog>) -> ResultType<bool> {
        if catalog.is_retired() {
            return Ok(false);
        }
        if self.camera_connections.contains_key(&id) {
            bail!("Camera connection generation is unavailable");
        }
        let source = VideoSource::Camera(catalog.generation());
        self.camera_connections.insert(id, catalog);
        if !self.ensure_video_service(source, camera::PRIMARY_CAMERA_IDX) {
            self.release_camera_connection(id);
            bail!("Camera services are still draining");
        }
        Ok(true)
    }

    #[cfg(target_os = "linux")]
    fn release_camera_connection(&mut self, id: i32) {
        if let Some(catalog) = self.camera_connections.remove(&id) {
            if !self.camera_connections.values().any(|other| Arc::ptr_eq(other, &catalog)) {
                catalog.retire();
                let name = video_service::get_service_name(VideoSource::Camera(catalog.generation()), camera::PRIMARY_CAMERA_IDX);
                if let Some(service) = self.services.remove(&name) {
                    service.stop();
                    self.retiring_camera_services.push(service);
                }
            }
        }
        self.reap_camera_services();
    }

    pub fn add_camera_connection(&mut self, conn: ConnInner) {
        #[cfg(target_os = "linux")]
        if let Some(catalog) = self.camera_connections.get(&conn.id()) {
            let name = video_service::get_service_name(VideoSource::Camera(catalog.generation()), camera::PRIMARY_CAMERA_IDX);
            if let Some(service) = self.services.get(&name) {
                service.on_subscribe(conn.clone());
            }
        }
        #[cfg(not(target_os = "linux"))]
        if camera::primary_camera_exists() {
            let primary_camera_name =
                video_service::get_service_name(VideoSource::Camera(0), camera::PRIMARY_CAMERA_IDX);
            if let Some(s) = self.services.get(&primary_camera_name) {
                s.on_subscribe(conn.clone());
            }
        }
        self.connections.insert(conn.id(), conn);
    }

    /// Of the displays, the connection begins with this one.
    pub fn add_connection(&mut self, conn: ConnInner, display: usize, noperms: &Vec<&'static str>) {
        self.ensure_video_service(VideoSource::Monitor, display);
        let first_video_service_name =
            video_service::get_service_name(VideoSource::Monitor, display);
        for s in self.services.values() {
            let name = s.name();
            if Self::is_video_service_name(&name) && name != first_video_service_name {
                continue;
            }
            if !noperms.contains(&(&name as _)) {
                s.on_subscribe(conn.clone());
            }
        }
        #[cfg(target_os = "macos")]
        self.update_enable_retina();
        self.connections.insert(conn.id(), conn);
    }

    pub fn remove_connection(&mut self, conn: &ConnInner) {
        for s in self.services.values() {
            s.on_unsubscribe(conn.id());
        }
        self.connections.remove(&conn.id());
        #[cfg(target_os = "linux")]
        self.release_camera_connection(conn.id());
        #[cfg(target_os = "macos")]
        self.update_enable_retina();
    }

    pub fn close_connections(&mut self) {
        let conn_inners: Vec<_> = self.connections.values_mut().collect();
        for c in conn_inners {
            let mut misc = Misc::new();
            misc.set_stop_service(true);
            let mut msg = Message::new();
            msg.set_misc(misc);
            c.send(Arc::new(msg));
        }
    }

    fn add_service(&mut self, service: Box<dyn Service>) {
        let name = service.name();
        self.services.insert(name, service);
    }

    pub fn contains(&self, name: &str) -> bool {
        self.services.contains_key(name)
    }

    pub fn subscribe(&mut self, name: &str, conn: ConnInner, sub: bool) {
        if let Some(s) = self.services.get(name) {
            if s.is_subed(conn.id()) == sub {
                return;
            }
            if sub {
                s.on_subscribe(conn.clone());
            } else {
                s.on_unsubscribe(conn.id());
            }
            #[cfg(target_os = "macos")]
            self.update_enable_retina();
        }
    }

    pub fn set_video_service_opt(
        &self,
        display: Option<(VideoSource, usize)>,
        opt: &str,
        value: &str,
    ) {
        for (k, v) in self.services.iter() {
            if let Some((source, display)) = display {
                if k != &video_service::get_service_name(source, display) {
                    continue;
                }
            }

            if Self::is_video_service_name(k) {
                v.set_option(opt, value);
            }
        }
    }

    fn get_subbed_displays_count(&self, conn_id: i32) -> usize {
        self.services
            .keys()
            .filter(|k| {
                Self::is_video_service_name(k)
                    && self
                        .services
                        .get(*k)
                        .map(|s| s.is_subed(conn_id))
                        .unwrap_or(false)
            })
            .count()
    }

    fn capture_displays(
        &mut self,
        conn: ConnInner,
        source: VideoSource,
        displays: &[usize],
        include: bool,
        exclude: bool,
    ) {
        let displays = displays
            .iter()
            .map(|d| video_service::get_service_name(source, *d))
            .collect::<Vec<_>>();
        let keys = self.services.keys().cloned().collect::<Vec<_>>();
        for name in keys.iter() {
            if Self::is_video_service_name(&name) {
                if displays.contains(&name) {
                    if include {
                        self.subscribe(&name, conn.clone(), true);
                    }
                } else {
                    if exclude {
                        self.subscribe(&name, conn.clone(), false);
                    }
                }
            }
        }
    }

    #[cfg(target_os = "macos")]
    fn update_enable_retina(&self) {
        let mut video_service_count = 0;
        for (name, service) in self.services.iter() {
            if Self::is_video_service_name(&name) && service.ok() {
                video_service_count += 1;
            }
        }
        *scrap::quartz::ENABLE_RETINA.lock().unwrap() = video_service_count < 2;
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        for s in self.services.values() {
            s.join();
        }
        #[cfg(target_os = "linux")]
        for service in &self.retiring_camera_services {
            service.join();
        }
    }
}

pub fn check_zombie() {
    std::thread::spawn(|| loop {
        let mut lock = CHILD_PROCESS.lock().unwrap();
        let mut i = 0;
        while i != lock.len() {
            let c = &mut (*lock)[i];
            if let Ok(Some(_)) = c.try_wait() {
                lock.remove(i);
            } else {
                i += 1;
            }
        }
        drop(lock);
        std::thread::sleep(Duration::from_millis(100));
    });
}

/// Start the host server that allows the remote peer to control the current machine.
#[cfg(any(target_os = "android", target_os = "ios"))]
#[tokio::main]
pub async fn start_server(
    _is_server: bool,
    generation: u64,
    #[cfg(target_os = "android")]
    listener_cancellation: hbb_common::tokio_util::sync::CancellationToken,
) {
    // R-D4 / R-D7: direct-only on every target (the Android JNI service entry too) — no
    // rendezvous mediator. The inherited start_all is bypassed for start_direct_only.
    // R-D7a (N1/F1): `generation` is the service-owned-listener generation the JNI `startServer`
    // established (android_begin_generation's return) and captured before spawning this thread;
    // pass it through so the accept loop runs under exactly it, never a late re-load (the
    // orphaned-listener race). iOS never starts a controlled listener, so this is Android's path.
    Config::repair_stored_password();
    crate::direct_service::start_direct_only(
        Some(generation),
        #[cfg(target_os = "android")]
        listener_cancellation,
    )
    .await;
}

/// Start the host server that allows the remote peer to control the current machine.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tokio::main]
pub async fn start_server() {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        #[cfg(target_os = "linux")]
        {
            log::info!("DISPLAY={:?}", std::env::var("DISPLAY"));
            log::info!("XAUTHORITY={:?}", std::env::var("XAUTHORITY"));
        }
        #[cfg(windows)]
        hbb_common::platform::windows::start_cpu_performance_monitor();
    });
    // The password of a service belongs to the service, which looks after it.
    if !crate::common::is_service_owned_server_process() {
        Config::repair_stored_password();
    }

    #[cfg(target_os = "linux")]
    if crate::common::is_service_owned_server_process() {
        if let Err(err) = crate::ipc::follow_linux_service() {
            log::error!("The server child got nothing from its service: {err}");
            std::process::exit(1);
        }
    }
    #[cfg(target_os = "linux")]
    if let Err(err) = std::thread::Builder::new()
        .name("former-resolutions".to_owned())
        .spawn(crate::platform::linux::recover_resolutions)
    {
        log::error!("Nobody looks for a resolution that a viewer has left behind: {err}");
    }
    // Until the root service has released the credential, this process has none. An ended lease
    // also keeps the user's own stored credential from standing in for it (R-S11b).
    #[cfg(target_os = "macos")]
    if crate::common::is_service_owned_server_process() {
        Config::set_runtime_permanent_password_lease_end(std::time::Instant::now());
    }
    // R-A4 is a pre-admission invariant on desktop: prove it before any authority-bearing
    // local IPC listener or the public direct listener is created.
    if let Err(err) = crate::direct_service::assert_startup_invariants() {
        log::error!("Controlled-server startup invariants failed closed: {err}");
        std::process::exit(1);
    }
    // Signal registration is part of controlled-server admission. Install it before the main
    // IPC, Windows service-control IPC, or public direct listener can accept work.
    let shutdown_signals =
        match crate::direct_service::install_controlled_server_shutdown_signals() {
            Ok(signals) => signals,
            Err(err) => {
                log::error!("Controlled-server shutdown setup failed closed: {err}");
                std::process::exit(1);
            }
        };
    // Desktop signal, local-IPC, and public-listener completion stay owned by this server
    // runtime; Android uses its separate foreground-service generation entry above.
    crate::direct_service::start_direct_only(shutdown_signals).await;
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
#[tokio::main(flavor = "current_thread")]
pub async fn start_ipc_url_server() {
    log::debug!("Start an ipc server for listening to url schemes");
    match crate::ipc::new_listener("_url").await {
        Ok(mut incoming) => {
            while let Some(result) = incoming.next().await {
                let conn = match result {
                    Ok(conn) => conn,
                    Err(err) => {
                        log::warn!("Failed to accept desktop URL IPC connection: {err}");
                        continue;
                    }
                };
                let mut conn = crate::ipc::Connection::new_desktop_url(conn);
                // R-X6/R-S11c-9: this URL listener bypasses the main IPC handler, so sender auth
                // happens before any rustdesk:// URL is delivered to Flutter.
                if !crate::ipc::authorize_url_ipc_sender(&conn) {
                    log::warn!("Rejected an unauthorized sender on the _url IPC channel (R-X6)");
                    continue;
                }
                let request = match conn
                    .next_desktop_url_request_timeout(
                        crate::ipc::DESKTOP_URL_IPC_IO_TIMEOUT_MS,
                    )
                    .await
                    .and_then(crate::ipc::DesktopUrlIpcRequest::validate)
                {
                    Ok(request) => request,
                    Err(err) => {
                        log::warn!("Rejected malformed desktop URL IPC request: {err}");
                        continue;
                    }
                };
                #[cfg(feature = "flutter")]
                {
                    let event = match request {
                        crate::ipc::DesktopUrlIpcRequest::OpenUrl { url } => {
                            serde_json::json!({
                                "name": "on_url_scheme_received",
                                "url": url,
                            })
                            .to_string()
                        }
                        crate::ipc::DesktopUrlIpcRequest::Activate {} => {
                            serde_json::json!({
                                "name": "on_desktop_instance_activate_requested",
                            })
                            .to_string()
                        }
                        crate::ipc::DesktopUrlIpcRequest::CloseAll {} => {
                            serde_json::json!({
                                "name": "on_desktop_instances_close_requested",
                            })
                            .to_string()
                        }
                    };
                    if crate::flutter::push_global_event(crate::flutter::APP_TYPE_MAIN, event)
                        .is_none()
                    {
                        log::warn!("No main window app found!");
                    }
                }
                #[cfg(not(feature = "flutter"))]
                {
                    let _ = request;
                    log::warn!("Desktop URL IPC request arrived without Flutter support");
                }
            }
        }
        Err(err) => {
            log::error!("{}", err);
        }
    }
}

#[cfg(test)]
mod credential_generation_tests {
    use super::*;
    use hbb_common::{
        cpace::run_initiator,
        sodiumoxide::base64,
        tcp::FramedStream,
        tokio::net::{TcpListener, TcpStream},
    };

    async fn loopback_sockets() -> (TcpStream, TcpStream, SocketAddr) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (client, accepted) = tokio::join!(TcpStream::connect(addr), listener.accept());
        let (server, peer) = accepted.unwrap();
        (client.unwrap(), server, peer)
    }

    async fn loopback_pair() -> (FramedStream, FramedStream, SocketAddr) {
        let (client, server, peer) = loopback_sockets().await;
        (
            FramedStream::from(client, peer),
            FramedStream::from(server, peer),
            peer,
        )
    }

    fn runtime_storage(raw: [u8; 32]) -> String {
        let hashed = "00".to_owned() + &base64::encode(raw, base64::Variant::Original);
        let encrypted =
            hbb_common::password_security::symmetric_crypt(hashed.as_bytes(), true).unwrap();
        "01".to_owned() + &base64::encode(encrypted, base64::Variant::Original)
    }

    fn assert_quiesce_ack_drains_final_authorization_callback() {
        use std::sync::mpsc;

        Config::set_permanent_password_storage_for_runtime(
            &runtime_storage([0x33u8; 32]),
            "test-salt",
        )
        .unwrap();
        let generation = Config::read_permanent_password_credential_snapshot().generation();
        let (entered_tx, entered_rx) = mpsc::channel();
        let (authorize_tx, authorize_rx) = mpsc::channel();
        let authorized = Arc::new(AtomicBool::new(false));
        let authorized_in_callback = Arc::clone(&authorized);
        let authorization = std::thread::spawn(move || {
            Config::with_current_permanent_password_generation(generation, || {
                entered_tx.send(()).unwrap();
                authorize_rx.recv().unwrap();
                authorized_in_callback.store(true, Ordering::Release);
            })
        });

        entered_rx.recv().unwrap();
        let (quiesced_tx, quiesced_rx) = mpsc::channel();
        let quiesce = std::thread::spawn(move || {
            quiesce_windows_credential_authentication().unwrap();
            quiesced_tx.send(()).unwrap();
        });
        let quiesce_started = std::time::Instant::now();
        while !windows_credential_authentication_is_quiesced() {
            assert!(
                quiesce_started.elapsed() < Duration::from_secs(1),
                "quiesce did not reach its authorization gate"
            );
            std::thread::yield_now();
        }
        assert!(quiesced_rx.recv_timeout(Duration::from_millis(50)).is_err());
        authorize_tx.send(()).unwrap();
        assert!(authorization.join().unwrap().is_some());
        quiesced_rx.recv().unwrap();
        quiesce.join().unwrap();

        assert!(authorized.load(Ordering::Acquire));
        assert!(windows_credential_authentication_is_quiesced());
        assert!(Config::with_current_permanent_password_generation(generation, || ()).is_none());
        resume_windows_credential_authentication();
        Config::set_permanent_password_storage_for_runtime("", "").unwrap();
    }

    #[test]
    fn windows_replica_resume_retains_quiesce_until_restoration_succeeds() {
        use std::cell::Cell;

        let mut replica = WindowsCredentialReplica {
            initialized: true,
            storage: String::new(),
            salt: String::new(),
            tag: [0; 32],
            transition: Some(WindowsCredentialTransition {
                id: "transition".to_owned(),
                previous_storage: "old-storage".to_owned(),
                previous_salt: "old-salt".to_owned(),
                previous_tag: [7; 32],
            }),
        };
        let clears = Cell::new(0);
        let failed = replica.resume_with(
            "transition",
            true,
            |_, _| Err(hbb_common::anyhow::anyhow!("injected restoration failure")),
            || clears.set(clears.get() + 1),
        );
        assert!(failed.is_err());
        assert!(replica.transition.is_some());
        assert_eq!(clears.get(), 0);

        let state = replica
            .resume_with(
                "transition",
                true,
                |storage, salt| {
                    assert_eq!(storage, "old-storage");
                    assert_eq!(salt, "old-salt");
                    Ok(())
                },
                || clears.set(clears.get() + 1),
            )
            .unwrap();
        assert_eq!(state.transition_id, None);
        assert!(!state.quiesced);
        assert_eq!(state.replica_tag, [7; 32]);
        assert!(replica.transition.is_none());
        assert_eq!(clears.get(), 1);

        let replay = replica
            .resume_with(
                "transition",
                false,
                |_, _| panic!("lost-reply replay must not restore twice"),
                || panic!("lost-reply replay must not clear quiesce twice"),
            )
            .unwrap();
        assert_eq!(replay.transition_id, None);
        assert!(!replay.quiesced);
        assert_eq!(replay.replica_tag, [7; 32]);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn rotation_and_quiesce_races_cannot_cross_final_authorization() {
        let old_prs = base64::encode([0x11u8; 32], base64::Variant::Original);
        Config::set_permanent_password_storage_for_runtime(
            &runtime_storage([0x11u8; 32]),
            "test-salt",
        )
        .unwrap();
        let old_generation = Config::read_permanent_password_credential_snapshot().generation();

        let (mut initiator, mut proxy_from_initiator, _) = loopback_pair().await;
        let (proxy_to_responder, responder, responder_addr) = loopback_sockets().await;
        let mut proxy_to_responder = FramedStream::from(proxy_to_responder, responder_addr);
        let strangers = crate::direct_service::Strangers::new(
            crate::direct_service::Room::within(1024),
        );
        let turns = tokio::spawn({
            let strangers = Arc::clone(&strangers);
            async move { strangers.grant_turns().await }
        });
        let stranger = strangers.admit(responder_addr.ip());

        let initiator_future = run_initiator(&mut initiator, &old_prs);
        let responder_future = authenticate_tcp_stream(responder, responder_addr, stranger);
        let proxy_future = async {
            let step1 = proxy_from_initiator.next().await.unwrap().unwrap();
            proxy_to_responder.send_raw(step1.to_vec()).await.unwrap();

            let step2 = proxy_to_responder.next().await.unwrap().unwrap();
            proxy_from_initiator.send_raw(step2.to_vec()).await.unwrap();

            Config::set_permanent_password_storage_for_runtime(
                &runtime_storage([0x22u8; 32]),
                "test-salt",
            )
            .unwrap();

            let step3 = proxy_from_initiator.next().await.unwrap().unwrap();
            proxy_to_responder.send_raw(step3.to_vec()).await.unwrap();
            let step4 = proxy_to_responder.next().await.unwrap().unwrap();
            proxy_from_initiator.send_raw(step4.to_vec()).await.unwrap();
        };

        let (initiator_result, responder_result, ()) =
            tokio::join!(initiator_future, responder_future, proxy_future);
        assert!(
            initiator_result.is_ok(),
            "the old CPace transcript itself completed"
        );
        assert!(
            responder_result.is_err(),
            "the responder must reject the stale generation"
        );
        turns.abort();
        assert!(
            Config::with_current_permanent_password_generation(old_generation, || ()).is_none(),
            "the stale generation cannot pass the final authorization linearization"
        );

        Config::set_permanent_password_storage_for_runtime("", "").unwrap();
        assert_quiesce_ack_drains_final_authorization_callback();
    }
}

#[cfg(test)]
mod stranger_tests {
    use super::*;
    use crate::direct_service::{Room, Strangers};
    use hbb_common::{
        tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::{TcpListener, TcpStream},
        },
        tokio_util::sync::CancellationToken,
    };

    fn server() -> ServerPtr {
        Arc::new(RwLock::new(Server {
            connections: HashMap::new(),
            services: HashMap::new(),
            #[cfg(target_os = "linux")]
            camera_pool: Default::default(),
            #[cfg(target_os = "linux")]
            camera_connections: HashMap::new(),
            #[cfg(target_os = "linux")]
            retiring_camera_services: Vec::new(),
            #[cfg(target_os = "android")]
            android_generation: None,
        }))
    }

    async fn connect() -> (TcpStream, TcpStream, SocketAddr) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (client, accepted) = tokio::join!(TcpStream::connect(addr), listener.accept());
        let (stream, peer) = accepted.unwrap();
        (client.unwrap(), stream, peer)
    }

    /// The owner may be behind the same router as somebody who tries passwords all the time.
    #[tokio::test]
    async fn wrong_passwords_of_a_neighbour_do_not_keep_a_known_viewer_out() {
        use hbb_common::{
            cpace::{run_initiator_with_ticket, HandshakeError, Ticket},
            sodiumoxide::base64,
            tcp::FramedStream,
        };

        let password = |byte| base64::encode([byte; 32], base64::Variant::Original);
        let _turn = crate::direct_service::guesses::tests::password_turn();
        Config::set_permanent_password_prs_for_runtime(&password(1)).unwrap();
        let strangers = Strangers::new(Room::within(1024));
        let turns = tokio::spawn({
            let strangers = Arc::clone(&strangers);
            async move { strangers.grant_turns().await }
        });
        let shared: std::net::IpAddr = std::net::Ipv4Addr::new(192, 0, 2, 77).into();
        let attempt = |password: String, ticket: Option<Ticket>| {
            let stranger = strangers.admit(shared);
            async move {
                let (client, stream, peer) = connect().await;
                let mut viewer = FramedStream::from(client, peer);
                let source = SocketAddr::new(shared, peer.port());
                let served = authenticate_tcp_stream(stream, source, stranger);
                let keyed = run_initiator_with_ticket(&mut viewer, &password, ticket);
                let (served, keyed) = tokio::join!(served, keyed);
                (served.is_ok(), keyed.map(|(_, ticket)| ticket))
            }
        };

        let (served, ticket) = attempt(password(1), None).await;
        let ticket = ticket.ok().flatten().unwrap();
        assert!(served);
        for _ in 0..5 {
            let (served, keyed) = attempt(password(2), None).await;
            assert!(!served && keyed.err() == Some(HandshakeError::Confirmation));
        }
        // Now nobody without a ticket gets an answer at this address, and the viewer can say why.
        let (served, keyed) = attempt(password(1), None).await;
        assert!(!served);
        assert!(matches!(keyed, Err(HandshakeError::Paused(1..=30))));
        let (served, keyed) = attempt(password(1), Some(ticket)).await;
        assert_eq!((served, keyed), (true, Ok(None)), "it keeps its ticket");
        Config::set_permanent_password_prs_for_runtime("").unwrap();
        turns.abort();
    }

    /// The whole way: the password is proved, the packet is asked for, and the connection ends.
    #[tokio::test]
    async fn a_helper_answers_only_to_its_password() {
        use crate::{client::wake::ask, wake_outcome::WakeOutcome};
        use hbb_common::{
            socket_client::connect_tcp_local, sodiumoxide::base64, wake::HardwareAddress,
        };

        let password = |byte| base64::encode([byte; 32], base64::Variant::Original);
        let _turn = crate::direct_service::guesses::tests::password_turn();
        Config::set_permanent_password_prs_for_runtime(&password(1)).unwrap();
        let strangers = Strangers::new(Room::within(1024));
        let turns = tokio::spawn({
            let strangers = Arc::clone(&strangers);
            async move { strangers.grant_turns().await }
        });
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let helper = listener.local_addr().unwrap().to_string();
        let cards = [HardwareAddress::from_bytes(&[2, 0, 0, 0, 0, 1]).unwrap()];
        for (byte, is_right) in [(1, true), (2, false)] {
            let host = async {
                let (stream, peer) = listener.accept().await.unwrap();
                let stranger = strangers.admit(peer.ip());
                let end = CancellationToken::new();
                create_tcp_connection(server(), stream, peer, stranger, None, end).await
            };
            let prs = password(byte);
            let asked = async {
                let stream = connect_tcp_local(&helper, None, 3000).await.unwrap();
                ask(stream, &helper, &prs, &cards).await
            };
            let (served, asked) = tokio::join!(host, asked);
            assert_eq!(served.is_ok(), is_right);
            match asked {
                Ok(answer) if is_right => {
                    // The test computer may have no network.
                    assert!(matches!(answer.outcome, WakeOutcome::Sent | WakeOutcome::NoNetwork));
                }
                Err(_) if !is_right => {}
                other => panic!("{other:?}"),
            }
        }
        hbb_common::config::LocalConfig::set_ticket(&helper, None).unwrap();
        Config::set_permanent_password_prs_for_runtime("").unwrap();
        turns.abort();
    }

    /// What anybody can open thousands of has to be small, and a refusal frees it at once.
    #[tokio::test]
    async fn a_connection_without_the_password_is_small_and_ends_at_the_first_wrong_byte() {
        let (mut client, stream, peer) = connect().await;
        let strangers = Strangers::new(Room::within(1024));
        let connection = create_tcp_connection(
            server(),
            stream,
            peer,
            strangers.admit(peer.ip()),
            None,
            CancellationToken::new(),
        );
        let size = std::mem::size_of_val(&connection);
        assert!(size < 4096, "{size} bytes");
        let connection = tokio::spawn(connection);
        assert_eq!(strangers.count(), 1);

        client.write_all(&[0xff; 8]).await.unwrap();
        let mut buffer = [0u8; 8];
        let ended = tokio::time::timeout(Duration::from_millis(500), client.read(&mut buffer));
        assert!(!matches!(ended.await.unwrap(), Ok(1..)));
        assert!(connection.await.unwrap().is_err());
        assert_eq!(strangers.count(), 0);
    }
}

#[cfg(test)]
mod early_look_tests {
    use super::*;
    use hbb_common::tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// The order of a login: read the greeting, look whether the viewer waits, answer, read the proof.
    #[tokio::test]
    async fn a_read_wakes_after_a_look_that_found_nothing() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut viewer = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut buffer = [0; 64];

        viewer.write_all(b"greeting").await.unwrap();
        assert_eq!(stream.read(&mut buffer).await.unwrap(), 8);
        hbb_common::timeout(100, anything_to_read(&stream))
            .await
            .expect_err("nothing was sent yet");
        stream.write_all(b"answer").await.unwrap();
        viewer.read_exact(&mut buffer[..6]).await.unwrap();
        viewer.write_all(b"proof").await.unwrap();
        let read = hbb_common::timeout(3000, stream.read(&mut buffer)).await;
        assert_eq!(read.expect("the read never woke").unwrap(), 5);

        viewer.write_all(b"surplus").await.unwrap();
        hbb_common::timeout(3000, anything_to_read(&stream))
            .await
            .expect("something is there");
        assert_eq!(stream.read(&mut buffer).await.unwrap(), 7);
        drop(viewer);
        hbb_common::timeout(3000, anything_to_read(&stream))
            .await
            .expect("the end of the connection counts too");
    }
}
