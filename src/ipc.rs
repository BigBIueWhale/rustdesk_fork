#[path = "ipc/auth.rs"]
mod ipc_auth;
#[path = "ipc/framed.rs"]
mod framed;
use framed::IpcFrameReader;
#[cfg(any(target_os = "windows", test))]
#[path = "ipc/clipboard_non_file.rs"]
mod clipboard_non_file;
#[cfg(target_os = "windows")]
pub use clipboard_non_file::ClipboardNonFile;
#[cfg(any(target_os = "macos", all(target_os = "linux", test)))]
#[path = "ipc/credential_replica.rs"]
mod credential_replica;
#[cfg(target_os = "macos")]
pub(crate) use credential_replica::start_macos_credential_replica_owner;
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[path = "ipc/uid_policy.rs"]
mod uid_policy;
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[path = "ipc/fs.rs"]
mod ipc_fs;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[path = "ipc/password.rs"]
pub(crate) mod password;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[path = "ipc/main_config.rs"]
mod main_config;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub use main_config::MainConfigKey;
#[cfg(target_os = "linux")]
#[path = "ipc/recording_policy.rs"]
pub(crate) mod recording_policy;

use crate::common::is_service_owned_server_process;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use crate::password_mutation::PasswordMutationOutcome;
use bytes::Bytes;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub use clipboard::ClipboardFile;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use hbb_common::anyhow;
#[cfg(target_os = "linux")]
use hbb_common::libc;
use hbb_common::{
    bail, bytes,
    bytes_codec::BytesCodec,
    config::{self, Config},
    futures::StreamExt as _,
    log, timeout,
    tokio::{
        self,
        io::{AsyncRead, AsyncWrite},
    },
    ResultType,
};
#[cfg(target_os = "linux")]
use ipc_auth::authenticate_linux_service_owned_password_parent;
#[cfg(target_os = "linux")]
use ipc_auth::authenticate_linux_service_owned_password_replica_server;
#[cfg(target_os = "macos")]
pub(crate) use ipc_auth::authenticate_macos_cm_endpoint;
#[cfg(target_os = "windows")]
pub(crate) use ipc_auth::authenticate_windows_cm_endpoint;
#[cfg(windows)]
pub(crate) use ipc_auth::current_windows_process_identity_key;
#[cfg(windows)]
pub(crate) use ipc_auth::ensure_peer_executable_matches_current_by_pid_opt;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use ipc_auth::ensure_user_owned_main_server_is_trusted;
#[cfg(target_os = "linux")]
use ipc_auth::linux_proc_start_time;
#[cfg(all(target_os = "linux", test))]
use ipc_auth::linux_proc_stat_start_time;
#[cfg(windows)]
pub(crate) use ipc_auth::log_rejected_windows_ipc_connection;
#[cfg(windows)]
pub(crate) use ipc_auth::seal_windows_cm_launch_parent_handle;
#[cfg(target_os = "macos")]
pub(crate) use ipc_auth::macos_deployed_helper_matches_installed_app_bytes;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use ipc_auth::{active_uid, authorize_service_scoped_ipc_connection};
#[cfg(target_os = "linux")]
pub(crate) use ipc_auth::{
    authenticate_cm_endpoint, authenticate_linux_service_owned_main_server,
    authenticate_linux_service_owned_password_requester,
    current_linux_process_identity, ensure_linux_process_identity_matches,
    ensure_linux_root_service_connection, ensure_linux_root_service_stream,
    linux_cm_child_identity_is_live, linux_process_identity_is_live,
    linux_service_owned_password_requester_is_live, LinuxProcessIdentity, PeerProcessIdentity,
};
#[cfg(target_os = "macos")]
use ipc_auth::{
    authenticate_macos_service_owned_credential_requester_identity,
    authenticate_macos_service_owned_password_requester,
    authenticate_macos_service_owned_password_right_requester,
    macos_service_owned_credential_requester_identity_is_live,
    macos_service_owned_credential_requester_matches_post_request_authorization,
    macos_service_owned_password_requester_is_live,
    macos_service_owned_password_requester_matches_post_request_last_owner,
    macos_service_owned_password_right_requester_matches_post_request_authorization,
    MacosPeerProcessIdentity, MacosServiceOwnedPasswordRequester,
};
#[cfg(windows)]
pub(crate) use ipc_auth::{
    authenticate_windows_sensitive_pipe_server, authorize_windows_sensitive_pipe_client,
    authorize_windows_service_control_requester, authorize_windows_service_credential_requester,
    ensure_windows_ipc_server_matches_current, ensure_windows_service_main_server_pid,
    preauthorize_windows_sensitive_pipe_client, windows_ipc_admits_logged_on_user,
    windows_ipc_listener_sddl, windows_named_pipe_client_access_mask,
    windows_sensitive_pipe_security, WindowsSensitivePipeClientProof, WindowsSensitivePipeSecurity,
    WindowsSensitivePipeServerProof, WindowsServiceControlRequester,
    WindowsServiceCredentialRequester,
};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) use ipc_auth::{authorize_cm_ipc_connection, authorize_whiteboard_ipc_connection};
#[cfg(windows)]
use ipc_auth::{authorize_windows_main_ipc_connection, authorize_windows_url_ipc_connection};
#[cfg(windows)]
pub(crate) use ipc_auth::{
    authorize_windows_service_owned_sas_requester,
    authorize_windows_service_owned_share_rdp_requester, WindowsProcessIdentityKey,
};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use ipc_auth::{
    ensure_user_owned_password_client_is_trusted, ensure_user_owned_password_server_is_trusted,
};
// R-X13 (§8): the ipc_auth re-exports (ensure_peer_executable_matches_current_by_fd /
// is_allowed_service_peer_uid / log_rejected_uinput_connection / peer_uid_from_fd) were the uinput
// peer-authorization accessors, removed with the uinput module. The _service-channel authorization
// keeps using is_allowed_service_peer_uid / peer_uid_from_fd INTERNALLY inside ipc_auth.
// R-X6/R-S11c-9: the `_url` deep-link IPC listener is separate from the main handle() service-accept
// gate, so it authenticates its sender before honoring a rustdesk:// URL.
#[cfg(target_os = "macos")]
pub(crate) fn authorize_url_ipc_sender(stream: &Connection) -> bool {
    authorize_service_scoped_ipc_connection(stream, "_url")
}
#[cfg(target_os = "windows")]
pub(crate) fn authorize_url_ipc_sender(stream: &Connection) -> bool {
    authorize_windows_url_ipc_connection(stream, "_url")
}
#[cfg(any(target_os = "windows", target_os = "linux"))]
use hbb_common::tokio::sync::mpsc;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use hbb_common::tokio::{
    sync::{oneshot, Notify, OwnedSemaphorePermit, Semaphore},
    task::JoinSet,
};
#[cfg(target_os = "macos")]
type ServiceIpcRequesterAuthorization = ipc_auth::ServiceScopedIpcAuthorization;
#[cfg(target_os = "linux")]
type ServiceIpcRequesterAuthorization = ();
#[cfg(target_os = "linux")]
use ipc_fs::{prepare_ipc_listener_bind, probe_existing_listener};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use ipc_fs::ensure_secure_ipc_parent_dir;
#[cfg(target_os = "macos")]
use ipc_fs::{
    check_existing_listener, scrub_secure_ipc_parent_dir,
    should_scrub_parent_entries_after_listener_check,
};
use parity_tokio_ipc::{Connection as Conn, ConnectionClient as ConnClient};
#[cfg(not(windows))]
use parity_tokio_ipc::{Endpoint, Incoming, SecurityAttributes};
use serde_derive::{Deserialize, Serialize};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::cell::Cell;
use std::collections::HashMap;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::os::unix::fs::PermissionsExt;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use std::sync::{
    atomic::{AtomicU8, Ordering as AtomicOrdering},
    Arc, OnceLock,
};
#[cfg(target_os = "linux")]
use std::{
    fs,
    path::{Path, PathBuf},
};

#[cfg(target_os = "macos")]
const MACOS_LAUNCHCTL: &str = "/bin/launchctl";
#[cfg(any(target_os = "macos", all(target_os = "linux", test)))]
const MACOS_LAUNCHCTL_STDOUT_MAX_BYTES: usize = 256 * 1024;
#[cfg(any(target_os = "macos", all(target_os = "linux", test)))]
const MACOS_LAUNCHCTL_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(2);
#[cfg(target_os = "macos")]
const MACOS_LAUNCHCTL_REAP_RESERVE: std::time::Duration = std::time::Duration::from_millis(50);
pub(crate) const SERVICE_IPC_MAX_FRAME_BYTES: usize = 32 * 1024;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
// The status budget permits 64 values of 4 KiB; JSON can escape each byte
// into six bytes. Include the response envelope within the bounded frame.
pub(crate) const MAIN_IPC_MAX_FRAME_BYTES: usize = 2 * 1024 * 1024;
#[cfg(target_os = "linux")]
pub(crate) const PULSE_AUDIO_IPC_MAX_FRAME_BYTES: usize = 8 * 1024;
#[cfg(target_os = "linux")]
pub(crate) const PULSE_AUDIO_IPC_AUDIO_FRAME_BYTES: usize = 960 * 4;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) const WHITEBOARD_IPC_MAX_FRAME_BYTES: usize = 64 * 1024;
pub(crate) const DESKTOP_URL_IPC_MAX_FRAME_BYTES: usize = 8 * 1024;
const DESKTOP_URL_IPC_MAX_LINK_BYTES: usize = 1024;
const DESKTOP_URL_IPC_MAX_ADDRESS_BYTES: usize = 512;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) const WHITEBOARD_IPC_COMMAND_CAPACITY: usize = 64;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) const WHITEBOARD_IPC_MAX_ACTIVE_CONNECTIONS: usize = 16;
pub(crate) const CM_IPC_MAX_FRAME_BYTES: usize = 128 * 1024 * 1024;
pub(crate) const CM_FILE_BLOCK_MAX_FRAME_BYTES: usize = 256 * 1024;
pub(crate) const CM_FILE_BLOCK_READ_TIMEOUT_MS: u64 = 5_000;
pub(crate) const SERVICE_IPC_REQUEST_TIMEOUT_MS: u64 = 1_000;
#[cfg(target_os = "linux")]
pub(crate) const PULSE_AUDIO_IPC_IO_TIMEOUT_MS: u64 = 1_000;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) const WHITEBOARD_IPC_IO_TIMEOUT_MS: u64 = 1_000;
pub(crate) const DESKTOP_URL_IPC_IO_TIMEOUT_MS: u64 = 1_000;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
const MAIN_IPC_TRANSACTION_TIMEOUT_MS: u64 = 2_000;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
const MAIN_IPC_MAX_OPTION_COUNT: usize = 64;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
const MAIN_IPC_MAX_OPTION_VALUE_BYTES: usize = 4 * 1024;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
const MAIN_IPC_MAX_CONFIG_VALUE_BYTES: usize = 64 * 1024;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
const MAIN_IPC_MAX_AUTH_TOKEN_BYTES: usize = 4 * 1024;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
const PASSWORD_MUTATION_ID_BYTES: usize = 36;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
const PASSWORD_MUTATION_RESULT_BUDGET: usize = 64;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
/// Maximum time a client may spend resolving one admitted password mutation.
pub const PASSWORD_MUTATION_RECOVERY_TIMEOUT_SECONDS: u64 = 600;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
const PASSWORD_MUTATION_RECOVERY_TIMEOUT: std::time::Duration =
    std::time::Duration::from_secs(PASSWORD_MUTATION_RECOVERY_TIMEOUT_SECONDS);
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) const UNATTENDED_PASSWORD_MAX_BYTES: usize = 4096;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) use password::{zeroize_sensitive_bytes, SensitivePassword};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
type MainPasswordMutationValue = SensitivePassword;
#[cfg(any(target_os = "linux", target_os = "macos"))]
struct ServiceOwnedRuntimePrsReplica {
    value: SensitivePassword,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl ServiceOwnedRuntimePrsReplica {
    fn as_sensitive_password(&self) -> &SensitivePassword {
        &self.value
    }

    fn install_for_runtime(self) -> ResultType<bool> {
        Config::set_permanent_password_prs_for_runtime(self.value.as_str())
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
enum MainPasswordMutationRequest<'a> {
    UserOwned(&'a MainPasswordMutationValue),
    #[cfg(target_os = "linux")]
    ServiceOwnedRuntimePrs(&'a ServiceOwnedRuntimePrsReplica),
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl MainPasswordMutationRequest<'_> {
    fn value(&self) -> &SensitivePassword {
        match self {
            Self::UserOwned(value) => value,
            #[cfg(target_os = "linux")]
            Self::ServiceOwnedRuntimePrs(replica) => replica.as_sensitive_password(),
        }
    }

    fn is_service_owned(&self) -> bool {
        match self {
            Self::UserOwned(_) => false,
            #[cfg(target_os = "linux")]
            Self::ServiceOwnedRuntimePrs(_) => true,
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
const SERVICE_IPC_TRANSACTION_BUDGET: usize = 4;
#[cfg(any(target_os = "linux", target_os = "macos"))]
static SERVICE_IPC_TRANSACTION_SLOTS: OnceLock<Arc<Semaphore>> = OnceLock::new();
#[cfg(any(target_os = "linux", target_os = "macos"))]
const SERVICE_PASSWORD_IPC_TRANSACTION_BUDGET: usize = 4;
#[cfg(any(target_os = "linux", target_os = "macos"))]
static SERVICE_PASSWORD_IPC_TRANSACTION_SLOTS: OnceLock<Arc<Semaphore>> = OnceLock::new();
#[cfg(any(target_os = "linux", target_os = "macos"))]
const SERVICE_CREDENTIAL_IPC_TRANSACTION_BUDGET: usize = 2;
#[cfg(any(target_os = "linux", target_os = "macos"))]
static SERVICE_CREDENTIAL_IPC_TRANSACTION_SLOTS: OnceLock<Arc<Semaphore>> = OnceLock::new();
#[cfg(any(target_os = "linux", target_os = "macos"))]
const MAIN_PASSWORD_IPC_TRANSACTION_BUDGET: usize = 16;
#[cfg(any(target_os = "linux", target_os = "macos"))]
static MAIN_PASSWORD_IPC_TRANSACTION_SLOTS: OnceLock<Arc<Semaphore>> = OnceLock::new();
#[cfg(not(any(target_os = "android", target_os = "ios")))]
// The connection manager asks once for each connection that logs in, and a tunnel can open dozens
// at the same time.
const MAIN_IPC_TRANSACTION_BUDGET: usize = 64;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
static MAIN_IPC_TRANSACTION_SLOTS: OnceLock<Arc<Semaphore>> = OnceLock::new();
#[cfg(not(any(target_os = "android", target_os = "ios")))]
const MAIN_IPC_BLOCKING_MUTATION_BUDGET: usize = 1;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
static MAIN_IPC_BLOCKING_MUTATION_SLOTS: OnceLock<Arc<Semaphore>> = OnceLock::new();
#[cfg(not(any(target_os = "android", target_os = "ios")))]
static PASSWORD_MUTATIONS: OnceLock<Arc<PasswordMutationCoordinator>> = OnceLock::new();
#[cfg(target_os = "linux")]
static LINUX_PASSWORD_ADMISSIONS: OnceLock<Arc<LinuxPasswordAdmissionCoordinator>> =
    OnceLock::new();
#[cfg(not(any(target_os = "android", target_os = "ios")))]
static MAIN_IPC_LISTENER_STATE: AtomicU8 = AtomicU8::new(0);
#[cfg(any(target_os = "linux", target_os = "macos"))]
static SERVICE_IPC_LISTENER_STATE: AtomicU8 = AtomicU8::new(0);
#[cfg(target_os = "windows")]
static WINDOWS_SERVICE_MAIN_LISTENER_STATE: AtomicU8 = AtomicU8::new(0);
#[cfg(target_os = "windows")]
const WINDOWS_SHARE_RDP_CLIENT_QUEUE_CAPACITY: usize = 1;
#[cfg(target_os = "windows")]
const WINDOWS_SHARE_RDP_CLIENT_RESULT_TIMEOUT: std::time::Duration =
    std::time::Duration::from_secs(8);
#[cfg(target_os = "windows")]
static WINDOWS_SHARE_RDP_CLIENT: OnceLock<
    std::result::Result<WindowsShareRdpClientOwner, String>,
> = OnceLock::new();

#[cfg(target_os = "windows")]
struct WindowsShareRdpClientRequest {
    enabled: bool,
    completed: std::sync::mpsc::SyncSender<std::result::Result<(), String>>,
}

/// One process-lifetime owner serializes the Flutter client's rare machine-policy requests.
/// It retains the only native thread and Tokio runtime instead of constructing a runtime in each
/// bridge worker. The one-slot queue rejects excess work rather than occupying the bridge pool.
#[cfg(target_os = "windows")]
struct WindowsShareRdpClientOwner {
    requests: mpsc::Sender<WindowsShareRdpClientRequest>,
    thread: std::sync::Mutex<Option<std::thread::JoinHandle<()>>>,
}

#[cfg(target_os = "windows")]
impl WindowsShareRdpClientOwner {
    fn start() -> std::result::Result<Self, String> {
        Self::start_with_worker(|receiver, started| {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(err) => {
                    if started
                        .send(Err(format!(
                            "failed to create Windows RDP-sharing client runtime: {err}"
                        )))
                        .is_err()
                    {
                        log::warn!(
                            "Windows RDP-sharing client owner stopped waiting for runtime startup failure"
                        );
                    }
                    return;
                }
            };
            if started.send(Ok(())).is_err() {
                return;
            }
            runtime.block_on(run_windows_share_rdp_client(receiver));
        })
    }

    fn start_with_worker<F>(worker: F) -> std::result::Result<Self, String>
    where
        F: FnOnce(
                mpsc::Receiver<WindowsShareRdpClientRequest>,
                std::sync::mpsc::SyncSender<std::result::Result<(), String>>,
            ) + Send
            + 'static,
    {
        let (requests, receiver) = mpsc::channel(WINDOWS_SHARE_RDP_CLIENT_QUEUE_CAPACITY);
        let (started, startup) = std::sync::mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("rustdesk-share-rdp-client".to_owned())
            .spawn(move || worker(receiver, started))
            .map_err(|err| format!("failed to start Windows RDP-sharing client thread: {err}"))?;

        match startup.recv() {
            Ok(Ok(())) => Ok(Self {
                requests,
                thread: std::sync::Mutex::new(Some(thread)),
            }),
            Ok(Err(err)) => match thread.join() {
                Ok(()) => Err(err),
                Err(_) => Err(format!("{err}; the client thread also panicked")),
            },
            Err(err) => match thread.join() {
                Ok(()) => Err(format!(
                    "Windows RDP-sharing client ended before startup completed: {err}"
                )),
                Err(_) => Err(
                    "Windows RDP-sharing client panicked before startup completed".to_owned(),
                ),
            },
        }
    }

    fn require_running(&self) -> ResultType<()> {
        let mut thread = self
            .thread
            .lock()
            .map_err(|_| hbb_common::anyhow::anyhow!(
                "Windows RDP-sharing client thread ownership was poisoned"
            ))?;
        let Some(worker) = thread.as_ref() else {
            bail!("Windows RDP-sharing client worker was already reaped");
        };
        if !worker.is_finished() {
            return Ok(());
        }
        let worker = thread.take().ok_or_else(|| {
            hbb_common::anyhow::anyhow!(
                "Windows RDP-sharing client worker ownership was already consumed"
            )
        })?;
        drop(thread);
        match worker.join() {
            Ok(()) => bail!("Windows RDP-sharing client worker stopped unexpectedly"),
            Err(_) => bail!("Windows RDP-sharing client worker panicked"),
        }
    }

    fn reap_unavailable_worker(
        &self,
        stopped: &'static str,
        panicked: &'static str,
    ) -> ResultType<()> {
        let mut thread = self
            .thread
            .lock()
            .map_err(|_| hbb_common::anyhow::anyhow!(
                "Windows RDP-sharing client thread ownership was poisoned"
            ))?;
        let unavailable_worker = thread.take().ok_or_else(|| {
            hbb_common::anyhow::anyhow!(
                "Windows RDP-sharing client worker was already reaped"
            )
        })?;
        drop(thread);
        match unavailable_worker.join() {
            Ok(()) => bail!(stopped),
            Err(_) => bail!(panicked),
        }
    }

    fn request(&self, enabled: bool) -> ResultType<()> {
        self.request_with_timeout(enabled, WINDOWS_SHARE_RDP_CLIENT_RESULT_TIMEOUT)
    }

    fn request_with_timeout(
        &self,
        enabled: bool,
        result_timeout: std::time::Duration,
    ) -> ResultType<()> {
        self.require_running()?;
        let (completed, completion) = std::sync::mpsc::sync_channel(1);
        match self.requests.try_send(WindowsShareRdpClientRequest {
            enabled,
            completed,
        }) {
            Ok(()) => {}
            Err(mpsc::error::TrySendError::Full(_)) => {
                bail!("A Windows RDP-sharing change is already in progress")
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {
                return self.reap_unavailable_worker(
                    "Windows RDP-sharing client worker stopped before request admission",
                    "Windows RDP-sharing client worker panicked before request admission",
                )
            }
        }

        match completion.recv_timeout(result_timeout) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(err)) => bail!("Windows RDP-sharing change failed: {err}"),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => bail!(
                "Windows RDP-sharing change did not reach a known result before the client deadline"
            ),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => self
                .reap_unavailable_worker(
                    "Windows RDP-sharing client worker ended without reporting a result",
                    "Windows RDP-sharing client worker panicked without reporting a result",
                ),
        }
    }
}

/// The desktop controlled-server's one native local-IPC worker. The worker owns its
/// current-thread Tokio runtime; the async controlled-server owner retains readiness,
/// completion, the exact native thread, and whiteboard resources on its own runtime.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) struct DesktopIpcWorker {
    readiness: oneshot::Receiver<Result<crate::whiteboard::WhiteboardClientController, String>>,
    completion: oneshot::Receiver<Result<(), String>>,
    thread: Option<std::thread::JoinHandle<()>>,
    whiteboard: crate::whiteboard::WhiteboardClientRoot,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl DesktopIpcWorker {
    pub(crate) fn startup_receivers(
        &mut self,
    ) -> (
        &mut oneshot::Receiver<Result<crate::whiteboard::WhiteboardClientController, String>>,
        &mut oneshot::Receiver<Result<(), String>>,
    ) {
        (&mut self.readiness, &mut self.completion)
    }

    pub(crate) async fn wait_for_completion(&mut self) -> Result<(), String> {
        self.whiteboard.drive_until(&mut self.completion).await
            .map_err(|_| "desktop IPC worker ended without reporting an outcome".to_owned())?
    }

    pub(crate) async fn drive_whiteboard_until<F: std::future::Future>(&mut self, operation: F) -> F::Output {
        self.whiteboard.drive_until(operation).await
    }

    pub(crate) async fn join(mut self) -> Result<(), String> {
        self.whiteboard.stop_and_join().await;
        let thread = self
            .thread
            .take()
            .ok_or_else(|| "desktop IPC worker ownership was already consumed".to_owned())?;
        tokio::task::spawn_blocking(move || thread.join())
            .await
            .map_err(|err| format!("desktop IPC join task failed: {err}"))?
            .map_err(|_| "desktop IPC worker panicked".to_owned())
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn spawn_desktop_ipc_worker() -> ResultType<DesktopIpcWorker> {
    let (whiteboard, controller) = crate::whiteboard::WhiteboardClientRoot::new()?;
    let (readiness_tx, readiness) = oneshot::channel();
    let (completion_tx, completion) = oneshot::channel();
    let thread = std::thread::Builder::new()
        .name("rustdesk-desktop-ipc".to_owned())
        .spawn(move || {
            let outcome = run_desktop_ipc(readiness_tx, controller).map_err(|err| err.to_string());
            if completion_tx.send(outcome).is_err() {
                log::error!("Desktop IPC worker completed after its lifecycle owner was lost");
            }
        })
        .map_err(|err| hbb_common::anyhow::anyhow!("failed to spawn desktop IPC worker: {err}"))?;
    Ok(DesktopIpcWorker {
        readiness,
        completion,
        thread: Some(thread),
        whiteboard,
    })
}

#[cfg(target_os = "windows")]
const WINDOWS_SERVICE_CREDENTIAL_TRANSACTION_BUDGET: usize = 6;
#[cfg(target_os = "windows")]
const WINDOWS_SERVICE_MAIN_CONTROL_TRANSACTION_BUDGET: usize = 2;
#[cfg(target_os = "windows")]
const WINDOWS_SERVICE_MAIN_TRANSACTION_DRAIN_TIMEOUT_MS: u64 = 3_000;
#[cfg(target_os = "windows")]
const WINDOWS_CREDENTIAL_SNAPSHOT_COMPONENT_MAX_BYTES: usize = 16 * 1024;
#[cfg(target_os = "windows")]
static WINDOWS_SERVICE_CREDENTIAL_TRANSACTION_SLOTS: OnceLock<Arc<Semaphore>> = OnceLock::new();
#[cfg(target_os = "windows")]
static WINDOWS_SERVICE_MAIN_CONTROL_TRANSACTION_SLOTS: OnceLock<Arc<Semaphore>> = OnceLock::new();
#[cfg(any(target_os = "linux", target_os = "macos"))]
const PRIVILEGED_MAIN_IPC_TRANSACTION_BUDGET: usize = 2;
#[cfg(any(target_os = "linux", target_os = "macos"))]
static PRIVILEGED_MAIN_IPC_TRANSACTION_SLOTS: OnceLock<Arc<Semaphore>> = OnceLock::new();
#[cfg(target_os = "macos")]
const MACOS_SERVICE_IPC_AUTHORIZATION_BUDGET: usize = 4;
#[cfg(target_os = "macos")]
static MACOS_SERVICE_IPC_AUTHORIZATION_SLOTS: OnceLock<Arc<Semaphore>> = OnceLock::new();
#[cfg(target_os = "macos")]
const MACOS_SERVICE_PASSWORD_IPC_AUTHORIZATION_BUDGET: usize = 4;
#[cfg(target_os = "macos")]
static MACOS_SERVICE_PASSWORD_IPC_AUTHORIZATION_SLOTS: OnceLock<Arc<Semaphore>> = OnceLock::new();
#[cfg(target_os = "macos")]
const MACOS_SERVICE_CREDENTIAL_IPC_AUTHORIZATION_BUDGET: usize = 2;
#[cfg(target_os = "macos")]
static MACOS_SERVICE_CREDENTIAL_IPC_AUTHORIZATION_SLOTS: OnceLock<Arc<Semaphore>> = OnceLock::new();

#[cfg(windows)]
use std::{
    ffi::OsStr,
    os::windows::{ffi::OsStrExt, io::RawHandle},
};
#[cfg(windows)]
use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::ERROR_PIPE_BUSY,
        Storage::FileSystem::{
            CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_FLAG_OVERLAPPED, FILE_SHARE_MODE,
            OPEN_EXISTING, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
        },
    },
};

#[cfg(any(target_os = "linux", target_os = "macos"))]
thread_local! {
    static USE_USER_MAIN_IPC: Cell<bool> = Cell::new(false);
}

#[must_use = "bind this guard to a local variable to keep the IPC scope active"]
/// Thread-local guard for routing root main IPC to the active user on Linux/macOS.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) struct UserMainIpcScope {
    previous: bool,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl UserMainIpcScope {
    pub(crate) fn new() -> Self {
        let previous = USE_USER_MAIN_IPC.with(|use_user_main| {
            let previous = use_user_main.get();
            use_user_main.set(true);
            previous
        });
        Self { previous }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl Drop for UserMainIpcScope {
    fn drop(&mut self) {
        USE_USER_MAIN_IPC.with(|use_user_main| use_user_main.set(self.previous));
    }
}

#[cfg(target_os = "macos")]
fn try_acquire_macos_service_ipc_authorization_slot() -> Option<OwnedSemaphorePermit> {
    let semaphore = MACOS_SERVICE_IPC_AUTHORIZATION_SLOTS
        .get_or_init(|| Arc::new(Semaphore::new(MACOS_SERVICE_IPC_AUTHORIZATION_BUDGET)))
        .clone();
    match semaphore.try_acquire_owned() {
        Ok(permit) => Some(permit),
        Err(_) => {
            log::debug!(
                "Rejected macOS _service IPC connection because service authorization work is at capacity"
            );
            None
        }
    }
}

#[cfg(target_os = "macos")]
fn try_acquire_macos_service_password_ipc_authorization_slot() -> Option<OwnedSemaphorePermit> {
    let semaphore = MACOS_SERVICE_PASSWORD_IPC_AUTHORIZATION_SLOTS
        .get_or_init(|| {
            Arc::new(Semaphore::new(
                MACOS_SERVICE_PASSWORD_IPC_AUTHORIZATION_BUDGET,
            ))
        })
        .clone();
    match semaphore.try_acquire_owned() {
        Ok(permit) => Some(permit),
        Err(_) => {
            log::debug!(
                "Rejected macOS service password IPC connection because password authorization work is at capacity"
            );
            None
        }
    }
}

#[cfg(target_os = "macos")]
fn try_acquire_macos_service_credential_ipc_authorization_slot() -> Option<OwnedSemaphorePermit> {
    let semaphore = MACOS_SERVICE_CREDENTIAL_IPC_AUTHORIZATION_SLOTS
        .get_or_init(|| {
            Arc::new(Semaphore::new(
                MACOS_SERVICE_CREDENTIAL_IPC_AUTHORIZATION_BUDGET,
            ))
        })
        .clone();
    match semaphore.try_acquire_owned() {
        Ok(permit) => Some(permit),
        Err(_) => {
            log::debug!(
                "Rejected macOS service credential IPC connection because credential authorization work is at capacity"
            );
            None
        }
    }
}

#[cfg(target_os = "macos")]
struct MacosSecurityProofWorker {
    worker: Option<std::thread::JoinHandle<()>>,
}

#[cfg(target_os = "macos")]
impl MacosSecurityProofWorker {
    fn finish(mut self) {
        let Some(worker) = self.worker.take() else {
            std::process::abort();
        };
        if worker.join().is_err() {
            log::error!("macOS Security.framework proof worker panicked");
            std::process::abort();
        }
    }
}

#[cfg(target_os = "macos")]
impl Drop for MacosSecurityProofWorker {
    fn drop(&mut self) {
        if self.worker.is_some() {
            log::error!("macOS Security.framework proof lost exact worker ownership");
            std::process::abort();
        }
    }
}

#[cfg(target_os = "macos")]
async fn run_bounded_macos_security_proof<T, F>(
    deadline: tokio::time::Instant,
    thread_name: &'static str,
    proof: F,
) -> ResultType<T>
where
    T: Send + 'static,
    F: FnOnce() -> ResultType<T> + Send + 'static,
{
    let (result_tx, result_rx) = tokio::sync::oneshot::channel();
    let worker = std::thread::Builder::new()
        .name(thread_name.to_owned())
        .spawn(move || {
            let result = proof();
            let _ = result_tx.send(result);
        })
        .map_err(|err| anyhow!("Could not start macOS Security.framework proof worker: {err}"))?;
    let owner = MacosSecurityProofWorker {
        worker: Some(worker),
    };
    let result = match tokio::time::timeout_at(deadline, result_rx).await {
        Ok(Ok(result)) => result,
        Ok(Err(_)) => {
            log::error!("macOS Security.framework proof worker ended without a result");
            std::process::abort();
        }
        Err(_) => {
            log::error!("macOS Security.framework proof exceeded its absolute deadline");
            std::process::abort();
        }
    };
    owner.finish();
    result
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn try_acquire_service_ipc_transaction_slot() -> Option<OwnedSemaphorePermit> {
    let semaphore = SERVICE_IPC_TRANSACTION_SLOTS
        .get_or_init(|| Arc::new(Semaphore::new(SERVICE_IPC_TRANSACTION_BUDGET)))
        .clone();
    match semaphore.try_acquire_owned() {
        Ok(permit) => Some(permit),
        Err(_) => {
            log::debug!("Rejected _service IPC connection because service work is at capacity");
            None
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn try_acquire_service_password_ipc_transaction_slot() -> Option<OwnedSemaphorePermit> {
    let semaphore = SERVICE_PASSWORD_IPC_TRANSACTION_SLOTS
        .get_or_init(|| Arc::new(Semaphore::new(SERVICE_PASSWORD_IPC_TRANSACTION_BUDGET)))
        .clone();
    match semaphore.try_acquire_owned() {
        Ok(permit) => Some(permit),
        Err(_) => {
            log::debug!(
                "Rejected _service_password IPC connection because password work is at capacity"
            );
            None
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn try_acquire_service_credential_ipc_transaction_slot() -> Option<OwnedSemaphorePermit> {
    let semaphore = SERVICE_CREDENTIAL_IPC_TRANSACTION_SLOTS
        .get_or_init(|| Arc::new(Semaphore::new(SERVICE_CREDENTIAL_IPC_TRANSACTION_BUDGET)))
        .clone();
    match semaphore.try_acquire_owned() {
        Ok(permit) => Some(permit),
        Err(_) => {
            log::debug!(
                "Rejected _service_credential IPC connection because credential replica work is at capacity"
            );
            None
        }
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn try_acquire_main_ipc_transaction_slot(stream: &Connection) -> Option<OwnedSemaphorePermit> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let (slots, description) = if stream.peer_uid() == Some(0) {
        (
            PRIVILEGED_MAIN_IPC_TRANSACTION_SLOTS
                .get_or_init(|| Arc::new(Semaphore::new(PRIVILEGED_MAIN_IPC_TRANSACTION_BUDGET))),
            "privileged main IPC",
        )
    } else {
        (
            MAIN_IPC_TRANSACTION_SLOTS
                .get_or_init(|| Arc::new(Semaphore::new(MAIN_IPC_TRANSACTION_BUDGET))),
            "main IPC",
        )
    };
    #[cfg(target_os = "windows")]
    let (slots, description) = (
        MAIN_IPC_TRANSACTION_SLOTS
            .get_or_init(|| Arc::new(Semaphore::new(MAIN_IPC_TRANSACTION_BUDGET))),
        "main IPC",
    );

    match slots.clone().try_acquire_owned() {
        Ok(permit) => Some(permit),
        Err(_) => {
            log::debug!("Rejected {description} connection because work is at capacity");
            None
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn try_acquire_sensitive_main_ipc_transaction_slot(
    kind: PasswordMutationKind,
) -> Option<OwnedSemaphorePermit> {
    let description = match kind {
        PasswordMutationKind::ServiceOwned => "privileged main password IPC",
        PasswordMutationKind::UserOwned => "main password IPC",
    };
    let slots = MAIN_PASSWORD_IPC_TRANSACTION_SLOTS
        .get_or_init(|| Arc::new(Semaphore::new(MAIN_PASSWORD_IPC_TRANSACTION_BUDGET)));

    match slots.clone().try_acquire_owned() {
        Ok(permit) => Some(permit),
        Err(_) => {
            log::debug!("Rejected {description} connection because work is at capacity");
            None
        }
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn try_acquire_main_ipc_blocking_mutation_slot() -> Option<OwnedSemaphorePermit> {
    MAIN_IPC_BLOCKING_MUTATION_SLOTS
        .get_or_init(|| Arc::new(Semaphore::new(MAIN_IPC_BLOCKING_MUTATION_BUDGET)))
        .clone()
        .try_acquire_owned()
        .ok()
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
struct LocalIpcListenerGuard {
    state: &'static AtomicU8,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl LocalIpcListenerGuard {
    fn activate(state: &'static AtomicU8, description: &str) -> ResultType<Self> {
        state
            .compare_exchange(0, 1, AtomicOrdering::AcqRel, AtomicOrdering::Acquire)
            .map_err(|_| hbb_common::anyhow::anyhow!("{description} started more than once"))?;
        Ok(Self { state })
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl Drop for LocalIpcListenerGuard {
    fn drop(&mut self) {
        self.state.store(2, AtomicOrdering::Release);
    }
}

#[cfg(target_os = "windows")]
fn try_acquire_windows_service_credential_transaction_slot() -> Option<OwnedSemaphorePermit> {
    WINDOWS_SERVICE_CREDENTIAL_TRANSACTION_SLOTS
        .get_or_init(|| {
            Arc::new(Semaphore::new(
                WINDOWS_SERVICE_CREDENTIAL_TRANSACTION_BUDGET,
            ))
        })
        .clone()
        .try_acquire_owned()
        .ok()
}

#[cfg(target_os = "windows")]
fn try_acquire_windows_service_control_transaction_slot() -> Option<OwnedSemaphorePermit> {
    WINDOWS_SERVICE_MAIN_CONTROL_TRANSACTION_SLOTS
        .get_or_init(|| {
            Arc::new(Semaphore::new(
                WINDOWS_SERVICE_MAIN_CONTROL_TRANSACTION_BUDGET,
            ))
        })
        .clone()
        .try_acquire_owned()
        .ok()
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PasswordMutationKind {
    UserOwned,
    ServiceOwned,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PasswordMutationState {
    Prepared,
    Pending,
    Complete(IpcMutationResult, std::time::Instant),
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
struct PasswordMutationFingerprint(hbb_common::sodiumoxide::crypto::auth::hmacsha256::Tag);

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl PartialEq for PasswordMutationFingerprint {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl Eq for PasswordMutationFingerprint {}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl Drop for PasswordMutationFingerprint {
    fn drop(&mut self) {
        zeroize_sensitive_bytes(&mut self.0 .0);
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
struct PasswordMutationEntry {
    kind: PasswordMutationKind,
    fingerprint: PasswordMutationFingerprint,
    state: PasswordMutationState,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
struct PasswordMutationLedger {
    shutting_down: bool,
    fingerprint_key: hbb_common::sodiumoxide::crypto::auth::hmacsha256::Key,
    entries: HashMap<String, PasswordMutationEntry>,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl PasswordMutationLedger {
    fn new() -> Self {
        Self {
            shutting_down: false,
            fingerprint_key: hbb_common::sodiumoxide::crypto::auth::hmacsha256::gen_key(),
            entries: HashMap::new(),
        }
    }

    fn fingerprint(&self, value: &str) -> PasswordMutationFingerprint {
        password_mutation_fingerprint(&self.fingerprint_key, value)
    }

    fn clear_sensitive_state(&mut self) {
        self.entries.clear();
        zeroize_sensitive_bytes(&mut self.fingerprint_key.0);
    }

    fn evict_oldest_complete(&mut self) -> bool {
        let oldest = self
            .entries
            .iter()
            .filter_map(|(operation_id, entry)| match entry.state {
                PasswordMutationState::Complete(_, completed_at) => {
                    Some((operation_id.clone(), completed_at))
                }
                PasswordMutationState::Prepared | PasswordMutationState::Pending => None,
            })
            .min_by_key(|(_, completed_at)| *completed_at)
            .map(|(operation_id, _)| operation_id);
        oldest
            .and_then(|operation_id| self.entries.remove(&operation_id))
            .is_some()
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
struct PasswordMutationCoordinator {
    ledger: std::sync::Mutex<PasswordMutationLedger>,
    changed: Notify,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
struct PasswordMutationPreparation {
    status: PasswordMutationStatus,
    owns_preparation: bool,
}

#[cfg(target_os = "macos")]
struct MacosServiceOwnedPasswordAdmission {
    requester: MacosServiceOwnedPasswordRequester,
}

#[cfg(target_os = "macos")]
struct MacosServiceOwnedPasswordRightAdmission {
    requester: MacosServiceOwnedPasswordRequester,
}

#[cfg(target_os = "macos")]
struct PreparedMacosServiceOwnedPasswordMutation {
    operation_id: String,
    password: SensitivePassword,
}

#[cfg(target_os = "macos")]
enum MacosServiceOwnedPasswordPreparation {
    Prepared(PreparedMacosServiceOwnedPasswordMutation),
    Status {
        operation_id: String,
        status: PasswordMutationStatus,
    },
}

#[cfg(target_os = "linux")]
#[derive(Clone, Debug, Eq, PartialEq)]
struct LinuxPasswordCaller {
    pid: u32,
    uid: u32,
    start_time: String,
}

#[cfg(target_os = "linux")]
struct LinuxServiceOwnedPasswordAdmission {
    requester: PeerProcessIdentity,
}

#[cfg(target_os = "linux")]
struct LinuxServiceOwnedPasswordReplicaWriter {
    stream: ConnClient,
    server: PeerProcessIdentity,
}

#[cfg(target_os = "linux")]
enum LinuxServiceOwnedPasswordReplicaAttempt {
    Status(PasswordMutationStatus),
    NotSent(anyhow::Error),
    Uncertain(anyhow::Error),
}

#[cfg(target_os = "linux")]
struct LinuxServiceOwnedPasswordReplicaReceiver {
    parent: LinuxProcessIdentity,
}

#[cfg(target_os = "linux")]
struct LinuxServiceOwnedRuntimePrsAdmission {
    _receiver: LinuxServiceOwnedPasswordReplicaReceiver,
}

#[cfg(target_os = "linux")]
struct LinuxServiceOwnedCredentialReplicaReceiver {
    stream: ConnClient,
    parent: LinuxProcessIdentity,
}

#[cfg(target_os = "linux")]
struct LinuxServiceOwnedCredentialRuntimePrsAdmission {
    _receiver: LinuxServiceOwnedCredentialReplicaReceiver,
    replica: ServiceOwnedRuntimePrsReplica,
}

#[cfg(target_os = "macos")]
const MACOS_CREDENTIAL_FINAL_PROOF_RESERVE_MS: u64 = 250;

#[cfg(target_os = "macos")]
struct MacosServiceOwnedCredentialReplicaReceiver {
    stream: ConnClient,
    server: ipc_auth::MacosServiceServerAuthorization,
}

#[cfg(target_os = "macos")]
struct MacosServiceOwnedRuntimePrsAdmission {
    _receiver: MacosServiceOwnedCredentialReplicaReceiver,
    replica: ServiceOwnedRuntimePrsReplica,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
enum SensitiveMainPasswordAuthority {
    UserOwned,
    #[cfg(target_os = "linux")]
    ServiceOwnedRuntimePrs(LinuxServiceOwnedPasswordReplicaReceiver),
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl SensitiveMainPasswordAuthority {
    fn mutation_kind(&self) -> PasswordMutationKind {
        match self {
            Self::UserOwned => PasswordMutationKind::UserOwned,
            #[cfg(target_os = "linux")]
            Self::ServiceOwnedRuntimePrs(_) => PasswordMutationKind::ServiceOwned,
        }
    }
}

#[cfg(target_os = "linux")]
impl LinuxServiceOwnedPasswordReplicaReceiver {
    fn authenticate<T>(stream: &T) -> ResultType<Self>
    where
        T: std::os::unix::io::AsRawFd,
    {
        if !crate::common::is_service_owned_server_process() {
            bail!(
                "Linux service-owned password replica receiver requires the exact service-owned server role"
            );
        }
        let parent = authenticate_linux_service_owned_password_parent(
            stream,
            password::USER_PASSWORD_IPC_POSTFIX,
        )?;
        Ok(Self { parent })
    }

    fn admit<T>(self, stream: &T) -> ResultType<LinuxServiceOwnedRuntimePrsAdmission>
    where
        T: std::os::unix::io::AsRawFd,
    {
        if !crate::common::is_service_owned_server_process() {
            bail!(
                "Linux service-owned password replica receiver lost its exact service-owned server role"
            );
        }
        let refreshed = authenticate_linux_service_owned_password_parent(
            stream,
            password::USER_PASSWORD_IPC_POSTFIX,
        )?;
        if refreshed != self.parent {
            bail!("Linux service-owned password replica parent identity changed before admission");
        }
        Ok(LinuxServiceOwnedRuntimePrsAdmission { _receiver: self })
    }
}

#[cfg(target_os = "linux")]
impl LinuxServiceOwnedCredentialReplicaReceiver {
    async fn connect(deadline: tokio::time::Instant) -> ResultType<Self> {
        if !crate::common::is_service_owned_server_process() {
            bail!("Linux service credential snapshots require the exact service-owned server role");
        }
        let path = Config::ipc_path_for_uid(0, password::SERVICE_CREDENTIAL_IPC_POSTFIX);
        let stream = timeout(
            password::remaining_millis(deadline)?,
            connect_unix_endpoint(&path),
        )
        .await??;
        let parent = authenticate_linux_service_owned_password_parent(
            &stream,
            password::SERVICE_CREDENTIAL_IPC_POSTFIX,
        )?;
        password::remaining_millis(deadline)?;
        Ok(Self { stream, parent })
    }

    async fn receive_and_admit(
        mut self,
        deadline: tokio::time::Instant,
    ) -> ResultType<LinuxServiceOwnedCredentialRuntimePrsAdmission> {
        if !crate::common::is_service_owned_server_process() {
            bail!("Linux service credential receiver lost the exact service-owned server role");
        }
        let operation_id = hbb_common::uuid::Uuid::new_v4();
        password::send_credential_snapshot_request_unix(&mut self.stream, operation_id, deadline)
            .await?;
        let value =
            password::receive_credential_replica_unix(&mut self.stream, operation_id, deadline)
                .await?;
        let refreshed = authenticate_linux_service_owned_password_parent(
            &self.stream,
            password::SERVICE_CREDENTIAL_IPC_POSTFIX,
        )?;
        password::remaining_millis(deadline)?;
        if refreshed != self.parent {
            bail!("Linux service credential parent identity changed before runtime PRS admission");
        }
        Ok(LinuxServiceOwnedCredentialRuntimePrsAdmission {
            _receiver: self,
            replica: ServiceOwnedRuntimePrsReplica { value },
        })
    }
}

#[cfg(target_os = "linux")]
impl LinuxServiceOwnedCredentialRuntimePrsAdmission {
    fn install(self) -> ResultType<bool> {
        self.replica.install_for_runtime()
    }
}

#[cfg(target_os = "macos")]
impl MacosServiceOwnedCredentialReplicaReceiver {
    async fn connect(deadline: tokio::time::Instant) -> ResultType<Self> {
        if !crate::common::is_service_owned_server_process() {
            bail!("macOS service credential snapshots require the exact service-owned server role");
        }
        let path = Config::ipc_path_for_uid(0, password::SERVICE_CREDENTIAL_IPC_POSTFIX);
        let stream = timeout(
            password::remaining_millis(deadline)?,
            Endpoint::connect(path),
        )
        .await??;
        let authorization = ipc_auth::macos_service_server_authorization_snapshot(
            &stream,
            "macOS service credential server",
        )?;
        let server =
            authorize_macos_service_server_snapshot_for_task(authorization, deadline).await?;
        password::remaining_millis(deadline)?;
        Ok(MacosServiceOwnedCredentialReplicaReceiver { stream, server })
    }

    async fn receive_and_admit(
        mut self,
        deadline: tokio::time::Instant,
    ) -> ResultType<MacosServiceOwnedRuntimePrsAdmission> {
        if !crate::common::is_service_owned_server_process() {
            bail!("macOS service credential receiver lost the exact service-owned server role");
        }
        let operation_id = hbb_common::uuid::Uuid::new_v4();
        password::send_credential_snapshot_request_unix(&mut self.stream, operation_id, deadline)
            .await?;
        let value =
            password::receive_credential_replica_unix(&mut self.stream, operation_id, deadline)
                .await?;
        // A proof that starts is process-fatal at the deadline. A late reply is only a failed
        // renewal, so refuse it instead of starting a proof that may not finish.
        if password::remaining_millis(deadline)? < MACOS_CREDENTIAL_FINAL_PROOF_RESERVE_MS {
            bail!("macOS service credential reply left no time for the final server proof");
        }
        let refreshed = ipc_auth::macos_service_server_authorization_snapshot(
            &self.stream,
            "macOS service credential server",
        )?;
        let refreshed =
            authorize_macos_service_server_snapshot_for_task(refreshed, deadline).await?;
        if !ipc_auth::macos_service_server_authorizations_match(&self.server, &refreshed) {
            bail!("macOS service credential server identity changed before runtime PRS admission");
        }
        Ok(MacosServiceOwnedRuntimePrsAdmission {
            _receiver: self,
            replica: ServiceOwnedRuntimePrsReplica { value },
        })
    }
}

#[cfg(target_os = "macos")]
impl MacosServiceOwnedRuntimePrsAdmission {
    fn install(self) -> ResultType<bool> {
        self.replica.install_for_runtime()
    }
}

#[cfg(target_os = "linux")]
impl LinuxServiceOwnedPasswordReplicaWriter {
    async fn connect(deadline: tokio::time::Instant) -> ResultType<Self> {
        if !crate::platform::is_root() || !crate::common::is_service_supervisor_process() {
            bail!(
                "Linux service-owned password replica writer requires the exact root service supervisor role"
            );
        }
        let expected_uid = user_main_ipc_server_uid()?;
        let path = Config::ipc_path_for_uid(expected_uid, password::USER_PASSWORD_IPC_POSTFIX);
        let stream = timeout(
            password::remaining_millis(deadline)?,
            Endpoint::connect(path),
        )
        .await??;
        let server = authenticate_linux_service_owned_password_replica_server(
            &stream,
            password::USER_PASSWORD_IPC_POSTFIX,
        )?;
        if server.uid() != expected_uid {
            bail!(
                "service-owned password replica uid mismatch: expected={}, actual={}",
                expected_uid,
                server.uid()
            );
        }
        password::remaining_millis(deadline)?;
        Ok(Self { stream, server })
    }

    fn reauthenticate(&self) -> ResultType<()> {
        if !crate::platform::is_root() || !crate::common::is_service_supervisor_process() {
            bail!(
                "Linux service-owned password replica writer lost its root service supervisor role"
            );
        }
        let refreshed = authenticate_linux_service_owned_password_replica_server(
            &self.stream,
            password::USER_PASSWORD_IPC_POSTFIX,
        )?;
        if refreshed != self.server {
            bail!("Linux service-owned password replica server identity changed before write");
        }
        Ok(())
    }

    async fn begin(
        mut self,
        operation_id: hbb_common::uuid::Uuid,
        replica: &ServiceOwnedRuntimePrsReplica,
        deadline: tokio::time::Instant,
    ) -> LinuxServiceOwnedPasswordReplicaAttempt {
        if let Err(err) = self.reauthenticate() {
            return LinuxServiceOwnedPasswordReplicaAttempt::NotSent(err);
        }
        match password::send_request_unix(
            &mut self.stream,
            operation_id,
            replica.as_sensitive_password(),
            None,
            deadline,
        )
        .await
        {
            Ok(()) => match password::receive_status_unix(
                &mut self.stream,
                operation_id,
                deadline,
            )
            .await
            {
                Ok(status) => LinuxServiceOwnedPasswordReplicaAttempt::Status(status),
                Err(err) => LinuxServiceOwnedPasswordReplicaAttempt::Uncertain(err),
            },
            Err(password::UnixSensitivePasswordSendError::NotSent(err)) => {
                LinuxServiceOwnedPasswordReplicaAttempt::NotSent(err)
            }
            Err(password::UnixSensitivePasswordSendError::Uncertain(err)) => {
                LinuxServiceOwnedPasswordReplicaAttempt::Uncertain(err)
            }
        }
    }
}

#[cfg(target_os = "linux")]
struct LinuxServiceOwnedCredentialReplicaRequester {
    identity: PeerProcessIdentity,
}

#[cfg(target_os = "linux")]
struct LinuxServiceOwnedCredentialReplicaAdmission {
    _requester: LinuxServiceOwnedCredentialReplicaRequester,
    operation_id: hbb_common::uuid::Uuid,
}

#[cfg(target_os = "linux")]
impl LinuxServiceOwnedCredentialReplicaRequester {
    fn authenticate<T>(stream: &T) -> ResultType<Self>
    where
        T: std::os::unix::io::AsRawFd,
    {
        let identity = authenticate_linux_service_owned_password_replica_server(
            stream,
            password::SERVICE_CREDENTIAL_IPC_POSTFIX,
        )?;
        Ok(Self { identity })
    }

    fn admit<T>(
        self,
        stream: &T,
        operation_id: hbb_common::uuid::Uuid,
    ) -> ResultType<LinuxServiceOwnedCredentialReplicaAdmission>
    where
        T: std::os::unix::io::AsRawFd,
    {
        let refreshed = Self::authenticate(stream)?;
        if refreshed.identity != self.identity {
            bail!("Linux service credential requester identity changed after its request");
        }
        Ok(LinuxServiceOwnedCredentialReplicaAdmission {
            _requester: self,
            operation_id,
        })
    }
}

#[cfg(target_os = "linux")]
impl LinuxServiceOwnedCredentialReplicaAdmission {
    async fn respond(
        self,
        stream: &mut Conn,
        deadline: tokio::time::Instant,
    ) -> ResultType<()> {
        let replica = service_owned_runtime_prs_replica("Linux").map_err(|err| {
            log::error!("Linux root service credential snapshot is unavailable: {err}");
            err
        })?;
        password::send_credential_replica_unix(
            stream,
            self.operation_id,
            replica.as_sensitive_password(),
            deadline,
        )
        .await
    }
}

#[cfg(target_os = "linux")]
impl From<&PeerProcessIdentity> for LinuxPasswordCaller {
    fn from(identity: &PeerProcessIdentity) -> Self {
        Self {
            pid: identity.pid(),
            uid: identity.uid(),
            start_time: identity.start_time().to_owned(),
        }
    }
}

#[cfg(target_os = "linux")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LinuxPasswordAdmissionState {
    Authorizing,
    Committing,
    Recoverable,
    Complete(IpcMutationResult, std::time::Instant),
}

#[cfg(target_os = "linux")]
struct LinuxPasswordAdmissionEntry {
    kind: PasswordMutationKind,
    fingerprint: PasswordMutationFingerprint,
    caller: LinuxPasswordCaller,
    state: LinuxPasswordAdmissionState,
}

#[cfg(target_os = "linux")]
struct LinuxPasswordAdmissionLedger {
    shutting_down: bool,
    fingerprint_key: hbb_common::sodiumoxide::crypto::auth::hmacsha256::Key,
    entries: HashMap<String, LinuxPasswordAdmissionEntry>,
}

#[cfg(target_os = "linux")]
impl LinuxPasswordAdmissionLedger {
    fn new() -> Self {
        Self {
            shutting_down: false,
            fingerprint_key: hbb_common::sodiumoxide::crypto::auth::hmacsha256::gen_key(),
            entries: HashMap::new(),
        }
    }

    fn fingerprint(&self, value: &str) -> PasswordMutationFingerprint {
        password_mutation_fingerprint(&self.fingerprint_key, value)
    }

    fn clear_sensitive_state(&mut self) {
        self.entries.clear();
        zeroize_sensitive_bytes(&mut self.fingerprint_key.0);
    }

    fn evict_oldest_complete(&mut self) -> bool {
        let oldest = self
            .entries
            .iter()
            .filter_map(|(operation_id, entry)| match entry.state {
                LinuxPasswordAdmissionState::Complete(_, completed_at) => {
                    Some((operation_id.clone(), completed_at))
                }
                LinuxPasswordAdmissionState::Authorizing
                | LinuxPasswordAdmissionState::Committing
                | LinuxPasswordAdmissionState::Recoverable => None,
            })
            .min_by_key(|(_, completed_at)| *completed_at)
            .map(|(operation_id, _)| operation_id);
        oldest
            .and_then(|operation_id| self.entries.remove(&operation_id))
            .is_some()
    }
}

#[cfg(target_os = "linux")]
struct LinuxPasswordAdmissionCoordinator {
    ledger: std::sync::Mutex<LinuxPasswordAdmissionLedger>,
    changed: Notify,
    commit_slot: Semaphore,
}

#[cfg(target_os = "linux")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LinuxPasswordAdmissionDecision {
    Authorize,
    Wait,
    Recover,
    Complete(IpcMutationResult),
    Rejected,
    ShuttingDown,
}

#[cfg(target_os = "linux")]
impl LinuxPasswordAdmissionCoordinator {
    fn new() -> Self {
        Self {
            ledger: std::sync::Mutex::new(LinuxPasswordAdmissionLedger::new()),
            changed: Notify::new(),
            commit_slot: Semaphore::new(1),
        }
    }

    fn begin(
        &self,
        operation_id: &str,
        kind: PasswordMutationKind,
        value: &str,
        caller: &LinuxPasswordCaller,
    ) -> LinuxPasswordAdmissionDecision {
        let mut ledger = self.ledger.lock().unwrap();
        let fingerprint = ledger.fingerprint(value);
        if let Some(entry) = ledger.entries.get_mut(operation_id) {
            if entry.kind != kind || entry.fingerprint != fingerprint || entry.caller != *caller {
                return LinuxPasswordAdmissionDecision::Rejected;
            }
            return match entry.state {
                LinuxPasswordAdmissionState::Authorizing
                | LinuxPasswordAdmissionState::Committing => LinuxPasswordAdmissionDecision::Wait,
                LinuxPasswordAdmissionState::Recoverable => {
                    entry.state = LinuxPasswordAdmissionState::Committing;
                    LinuxPasswordAdmissionDecision::Recover
                }
                LinuxPasswordAdmissionState::Complete(result, _) => {
                    LinuxPasswordAdmissionDecision::Complete(result)
                }
            };
        }
        if ledger.shutting_down {
            return LinuxPasswordAdmissionDecision::ShuttingDown;
        }
        if ledger.entries.len() >= PASSWORD_MUTATION_RESULT_BUDGET
            && !ledger.evict_oldest_complete()
        {
            return LinuxPasswordAdmissionDecision::Rejected;
        }
        ledger.entries.insert(
            operation_id.to_owned(),
            LinuxPasswordAdmissionEntry {
                kind,
                fingerprint,
                caller: caller.clone(),
                state: LinuxPasswordAdmissionState::Authorizing,
            },
        );
        LinuxPasswordAdmissionDecision::Authorize
    }

    fn admit_authorized(
        &self,
        admission: &LinuxServiceOwnedPasswordAdmission,
        operation_id: &str,
        value: &str,
        lookup: &hbb_common::platform::linux::LoginctlLookup<'_>,
    ) -> std::io::Result<bool> {
        let caller = LinuxPasswordCaller::from(&admission.requester);
        let mut ledger = self.ledger.lock().unwrap();
        lookup.check_pending()?;
        if ledger.shutting_down {
            return Ok(false);
        }
        let fingerprint = ledger.fingerprint(value);
        let Some(entry) = ledger.entries.get_mut(operation_id) else {
            return Ok(false);
        };
        if entry.kind != PasswordMutationKind::ServiceOwned
            || entry.fingerprint != fingerprint
            || entry.caller != caller
            || entry.state != LinuxPasswordAdmissionState::Authorizing
        {
            return Ok(false);
        }
        entry.state = LinuxPasswordAdmissionState::Committing;
        drop(ledger);
        self.changed.notify_waiters();
        Ok(true)
    }

    fn cancel_authorization(
        &self,
        operation_id: &str,
        value: &str,
        caller: &LinuxPasswordCaller,
    ) -> bool {
        let mut ledger = self.ledger.lock().unwrap();
        let fingerprint = ledger.fingerprint(value);
        let Some(entry) = ledger.entries.get(operation_id) else {
            return false;
        };
        if entry.kind != PasswordMutationKind::ServiceOwned
            || entry.fingerprint != fingerprint
            || entry.caller != *caller
            || entry.state != LinuxPasswordAdmissionState::Authorizing
        {
            return false;
        }
        ledger.entries.remove(operation_id);
        drop(ledger);
        self.changed.notify_waiters();
        true
    }

    fn complete(
        &self,
        operation_id: &str,
        caller: &LinuxPasswordCaller,
        result: IpcMutationResult,
    ) -> bool {
        let mut ledger = self.ledger.lock().unwrap();
        let Some(entry) = ledger.entries.get_mut(operation_id) else {
            return false;
        };
        if entry.caller != *caller {
            return false;
        }
        if let LinuxPasswordAdmissionState::Complete(existing, _) = entry.state {
            return existing == result;
        }
        if entry.state != LinuxPasswordAdmissionState::Committing {
            return false;
        }
        entry.state = LinuxPasswordAdmissionState::Complete(result, std::time::Instant::now());
        drop(ledger);
        self.changed.notify_waiters();
        true
    }

    fn release_failed_commit(&self, operation_id: &str, caller: &LinuxPasswordCaller) -> bool {
        let mut ledger = self.ledger.lock().unwrap();
        let Some(entry) = ledger.entries.get_mut(operation_id) else {
            return false;
        };
        if entry.caller != *caller || entry.state != LinuxPasswordAdmissionState::Committing {
            return false;
        }
        entry.state = LinuxPasswordAdmissionState::Recoverable;
        drop(ledger);
        self.changed.notify_waiters();
        true
    }

    fn begin_shutdown(&self) {
        let mut ledger = self.ledger.lock().unwrap();
        ledger.shutting_down = true;
        drop(ledger);
        self.changed.notify_waiters();
    }

    fn clear_after_transactions_drain(&self) {
        let mut ledger = self.ledger.lock().unwrap();
        if !ledger
            .entries
            .values()
            .all(|entry| matches!(entry.state, LinuxPasswordAdmissionState::Complete(_, _)))
        {
            log::error!(
                "Linux password admission transactions drained with unresolved authority; terminating instead of evicting replay authority"
            );
            std::process::abort();
        }
        ledger.clear_sensitive_state();
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl PasswordMutationCoordinator {
    fn new() -> Self {
        Self {
            ledger: std::sync::Mutex::new(PasswordMutationLedger::new()),
            changed: Notify::new(),
        }
    }

    fn prepare_if_allowed(
        &self,
        operation_id: &str,
        kind: PasswordMutationKind,
        value: &str,
        admission_allowed: bool,
    ) -> PasswordMutationPreparation {
        if !password_mutation_id_is_valid(operation_id) {
            return PasswordMutationPreparation {
                status: PasswordMutationStatus::Complete(IpcMutationResult::Rejected),
                owns_preparation: false,
            };
        }
        let mut ledger = self.ledger.lock().unwrap();
        let fingerprint = ledger.fingerprint(value);
        if let Some(entry) = ledger.entries.get(operation_id) {
            if entry.kind != kind || entry.fingerprint != fingerprint {
                return PasswordMutationPreparation {
                    status: PasswordMutationStatus::Complete(IpcMutationResult::Rejected),
                    owns_preparation: false,
                };
            }
            return PasswordMutationPreparation {
                status: password_mutation_status(entry.state),
                owns_preparation: false,
            };
        }
        if !admission_allowed {
            return PasswordMutationPreparation {
                status: PasswordMutationStatus::Complete(IpcMutationResult::Rejected),
                owns_preparation: false,
            };
        }
        if ledger.shutting_down {
            return PasswordMutationPreparation {
                status: PasswordMutationStatus::ShuttingDown,
                owns_preparation: false,
            };
        }
        if ledger.entries.len() >= PASSWORD_MUTATION_RESULT_BUDGET
            && !ledger.evict_oldest_complete()
        {
            return PasswordMutationPreparation {
                status: PasswordMutationStatus::Complete(IpcMutationResult::Rejected),
                owns_preparation: false,
            };
        }
        ledger.entries.insert(
            operation_id.to_owned(),
            PasswordMutationEntry {
                kind,
                fingerprint,
                state: PasswordMutationState::Prepared,
            },
        );
        PasswordMutationPreparation {
            status: PasswordMutationStatus::Prepared,
            owns_preparation: true,
        }
    }

    #[cfg(target_os = "linux")]
    fn prepare_linux_service_owned_runtime_prs(
        &self,
        _admission: LinuxServiceOwnedRuntimePrsAdmission,
        operation_id: &str,
        replica: &ServiceOwnedRuntimePrsReplica,
    ) -> PasswordMutationPreparation {
        self.prepare_if_allowed(
            operation_id,
            PasswordMutationKind::ServiceOwned,
            replica.as_sensitive_password().as_str(),
            replica.as_sensitive_password().as_str().len() <= UNATTENDED_PASSWORD_MAX_BYTES,
        )
    }

    #[cfg(target_os = "macos")]
    fn prepare_macos_service_owned(
        &self,
        _admission: &MacosServiceOwnedPasswordAdmission,
        operation_id: &str,
        value: &str,
    ) -> PasswordMutationPreparation {
        self.prepare_if_allowed(
            operation_id,
            PasswordMutationKind::ServiceOwned,
            value,
            true,
        )
    }

    #[cfg(test)]
    fn prepare(
        &self,
        operation_id: &str,
        kind: PasswordMutationKind,
        value: &str,
    ) -> PasswordMutationPreparation {
        self.prepare_if_allowed(operation_id, kind, value, true)
    }

    fn acknowledge(&self, operation_id: &str, kind: PasswordMutationKind, value: &str) -> bool {
        let mut ledger = self.ledger.lock().unwrap();
        let fingerprint = ledger.fingerprint(value);
        let Some(entry) = ledger.entries.get_mut(operation_id) else {
            return false;
        };
        if entry.kind != kind
            || entry.fingerprint != fingerprint
            || entry.state != PasswordMutationState::Prepared
        {
            return false;
        }
        entry.state = PasswordMutationState::Pending;
        true
    }

    fn complete(&self, operation_id: &str, kind: PasswordMutationKind, result: IpcMutationResult) {
        let mut ledger = self.ledger.lock().unwrap();
        let Some(entry) = ledger.entries.get_mut(operation_id) else {
            log::error!("password mutation completed without a ledger entry");
            return;
        };
        if entry.kind != kind || entry.state != PasswordMutationState::Pending {
            log::error!("password mutation completed from an invalid ledger state");
            return;
        }
        entry.state = PasswordMutationState::Complete(result, std::time::Instant::now());
        drop(ledger);
        self.changed.notify_waiters();
    }

    fn fail_admitted(&self, operation_id: &str, kind: PasswordMutationKind, value: &str) -> bool {
        let mut ledger = self.ledger.lock().unwrap();
        let fingerprint = ledger.fingerprint(value);
        let Some(entry) = ledger.entries.get_mut(operation_id) else {
            return false;
        };
        if entry.kind != kind
            || entry.fingerprint != fingerprint
            || !matches!(
                entry.state,
                PasswordMutationState::Prepared | PasswordMutationState::Pending
            )
        {
            return false;
        }
        entry.state = PasswordMutationState::Complete(
            IpcMutationResult::InternalFailure,
            std::time::Instant::now(),
        );
        drop(ledger);
        self.changed.notify_waiters();
        true
    }

    fn status(&self, operation_id: &str, kind: PasswordMutationKind) -> PasswordMutationStatus {
        if !password_mutation_id_is_valid(operation_id) {
            return PasswordMutationStatus::Unknown;
        }
        let ledger = self.ledger.lock().unwrap();
        ledger
            .entries
            .get(operation_id)
            .filter(|entry| entry.kind == kind)
            .map(|entry| password_mutation_status(entry.state))
            .unwrap_or(PasswordMutationStatus::Unknown)
    }

    #[cfg(target_os = "windows")]
    fn classify_during_shutdown(
        &self,
        operation_id: &str,
        kind: PasswordMutationKind,
        value: &str,
    ) -> PasswordMutationStatus {
        let ledger = self.ledger.lock().unwrap();
        let fingerprint = ledger.fingerprint(value);
        match ledger.entries.get(operation_id) {
            Some(entry) if entry.kind == kind && entry.fingerprint == fingerprint => {
                password_mutation_status(entry.state)
            }
            Some(_) => PasswordMutationStatus::Complete(IpcMutationResult::Rejected),
            None => PasswordMutationStatus::ShuttingDown,
        }
    }

    fn begin_shutdown(&self) {
        let mut ledger = self.ledger.lock().unwrap();
        ledger.shutting_down = true;
        drop(ledger);
        self.changed.notify_waiters();
    }

    async fn drain(&self) {
        loop {
            let notified = self.changed.notified();
            let drained = {
                let ledger = self.ledger.lock().unwrap();
                ledger
                    .entries
                    .values()
                    .all(|entry| matches!(entry.state, PasswordMutationState::Complete(_, _)))
            };
            if drained {
                return;
            }
            notified.await;
        }
    }

    fn clear_after_transactions_drain(&self) {
        let mut ledger = self.ledger.lock().unwrap();
        if !ledger
            .entries
            .values()
            .all(|entry| matches!(entry.state, PasswordMutationState::Complete(_, _)))
        {
            log::error!("Password mutation transactions drained with unresolved replay authority");
            std::process::abort();
        }
        ledger.clear_sensitive_state();
    }

    async fn wait_for_complete(
        &self,
        operation_id: &str,
        kind: PasswordMutationKind,
    ) -> Option<IpcMutationResult> {
        loop {
            let notified = self.changed.notified();
            match self.status(operation_id, kind) {
                PasswordMutationStatus::Complete(result) => return Some(result),
                PasswordMutationStatus::Prepared | PasswordMutationStatus::Pending => {}
                PasswordMutationStatus::Unknown | PasswordMutationStatus::ShuttingDown => {
                    return None
                }
            }
            notified.await;
        }
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
struct PasswordMutationCompletion {
    coordinator: Arc<PasswordMutationCoordinator>,
    operation_id: String,
    kind: PasswordMutationKind,
    result: IpcMutationResult,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl Drop for PasswordMutationCompletion {
    fn drop(&mut self) {
        self.coordinator
            .complete(&self.operation_id, self.kind, self.result);
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn spawn_password_mutation(
    operation_id: String,
    value: MainPasswordMutationValue,
    kind: PasswordMutationKind,
    permit: OwnedSemaphorePermit,
) -> tokio::task::JoinHandle<IpcMutationResult> {
    let coordinator = Arc::clone(password_mutations());
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let mut completion = PasswordMutationCompletion {
            coordinator,
            operation_id,
            kind,
            result: IpcMutationResult::InternalFailure,
        };
        let result = match Config::set_permanent_password_persisted(value.as_str()) {
            Ok(true) => IpcMutationResult::Applied,
            Ok(false) => IpcMutationResult::Rejected,
            Err(err) => {
                log::error!("password mutation persistence failed: {err}");
                IpcMutationResult::InternalFailure
            }
        };
        #[cfg(target_os = "macos")]
        if kind == PasswordMutationKind::ServiceOwned && result == IpcMutationResult::Applied {
            credential_replica::note_credential_commit();
        }
        completion.result = result;
        result
    })
}

#[cfg(target_os = "linux")]
fn spawn_linux_service_owned_runtime_prs_mutation(
    operation_id: String,
    replica: ServiceOwnedRuntimePrsReplica,
    permit: OwnedSemaphorePermit,
) -> tokio::task::JoinHandle<IpcMutationResult> {
    let coordinator = Arc::clone(password_mutations());
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let kind = PasswordMutationKind::ServiceOwned;
        let mut completion = PasswordMutationCompletion {
            coordinator,
            operation_id,
            kind,
            result: IpcMutationResult::InternalFailure,
        };
        let result = match replica.install_for_runtime() {
            Ok(_) => IpcMutationResult::Applied,
            Err(err) => {
                log::error!("service-owned runtime PRS installation failed: {err}");
                IpcMutationResult::InternalFailure
            }
        };
        completion.result = result;
        result
    })
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn password_mutations() -> &'static Arc<PasswordMutationCoordinator> {
    PASSWORD_MUTATIONS.get_or_init(|| Arc::new(PasswordMutationCoordinator::new()))
}

#[cfg(target_os = "linux")]
fn linux_password_admissions() -> &'static Arc<LinuxPasswordAdmissionCoordinator> {
    LINUX_PASSWORD_ADMISSIONS.get_or_init(|| Arc::new(LinuxPasswordAdmissionCoordinator::new()))
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn password_mutation_id_is_valid(operation_id: &str) -> bool {
    operation_id.len() == PASSWORD_MUTATION_ID_BYTES
        && hbb_common::uuid::Uuid::parse_str(operation_id)
            .is_ok_and(|id| id.to_string() == operation_id)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn password_mutation_fingerprint(
    key: &hbb_common::sodiumoxide::crypto::auth::hmacsha256::Key,
    value: &str,
) -> PasswordMutationFingerprint {
    PasswordMutationFingerprint(
        hbb_common::sodiumoxide::crypto::auth::hmacsha256::authenticate(value.as_bytes(), key),
    )
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn password_mutation_status(state: PasswordMutationState) -> PasswordMutationStatus {
    match state {
        PasswordMutationState::Prepared => PasswordMutationStatus::Prepared,
        PasswordMutationState::Pending => PasswordMutationStatus::Pending,
        PasswordMutationState::Complete(result, _) => PasswordMutationStatus::Complete(result),
    }
}

#[cfg(target_os = "macos")]
async fn authorize_macos_service_scoped_ipc_connection_for_task(
    authorization: ipc_auth::ServiceScopedIpcAuthorization,
    _authorization_slot: OwnedSemaphorePermit,
    deadline: tokio::time::Instant,
) -> Option<ipc_auth::ServiceScopedIpcAuthorization> {
    match run_bounded_macos_security_proof(deadline, "macos-service-ipc-proof", move || {
        let retained_authorization = authorization.clone();
        let authorized =
            ipc_auth::authorize_service_scoped_ipc_authorization_snapshot(authorization);
        Ok((retained_authorization, authorized))
    })
    .await
    {
        Ok((authorization, true)) => Some(authorization),
        Ok((_authorization, false)) => None,
        Err(err) => {
            log::error!("macOS _service IPC authorization task failed: {err}");
            None
        }
    }
}

#[cfg(target_os = "macos")]
async fn authenticate_macos_service_owned_password_requester_for_task(
    authorization: ipc_auth::ServiceScopedIpcAuthorization,
    _authorization_slot: OwnedSemaphorePermit,
    deadline: tokio::time::Instant,
) -> Option<MacosServiceOwnedPasswordRequester> {
    match run_bounded_macos_security_proof(deadline, "macos-password-ipc-proof", move || {
        authenticate_macos_service_owned_password_requester(authorization)
    })
    .await
    {
        Ok(requester) => Some(requester),
        Err(err) => {
            log::error!("macOS service password IPC authorization task failed: {err}");
            None
        }
    }
}

#[cfg(target_os = "macos")]
async fn authorize_macos_service_scoped_credential_stream_for_task(
    authorization: ipc_auth::ServiceScopedIpcAuthorization,
    _authorization_slot: OwnedSemaphorePermit,
    deadline: tokio::time::Instant,
) -> Option<ipc_auth::ServiceScopedIpcAuthorization> {
    match run_bounded_macos_security_proof(deadline, "macos-credential-ipc-proof", move || {
        let retained_authorization = authorization.clone();
        let authorized =
            ipc_auth::authorize_service_scoped_ipc_authorization_snapshot(authorization);
        Ok((retained_authorization, authorized))
    })
    .await
    {
        Ok((authorization, true)) => Some(authorization),
        Ok((_authorization, false)) => None,
        Err(err) => {
            log::error!("macOS service credential IPC authorization task failed: {err}");
            None
        }
    }
}

#[cfg(target_os = "macos")]
async fn authorize_macos_service_server_snapshot_for_task(
    authorization: ipc_auth::MacosServiceServerAuthorization,
    deadline: tokio::time::Instant,
) -> ResultType<ipc_auth::MacosServiceServerAuthorization> {
    run_bounded_macos_security_proof(deadline, "macos-service-server-proof", move || {
        ipc_auth::authorize_macos_service_server_snapshot(authorization)
    })
    .await
}

#[inline]
pub async fn connect_service(ms_timeout: u64) -> ResultType<ConnectionTmpl<ConnClient>> {
    connect(ms_timeout, crate::POSTFIX_SERVICE).await
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy, Eq, PartialEq)]
pub enum CmFileEntryType {
    Directory,
    DirectoryLink,
    DirectoryDrive,
    File,
    FileLink,
}

#[derive(Debug, Serialize, Deserialize, Clone, Eq, PartialEq)]
pub struct CmFileEntry {
    pub entry_type: CmFileEntryType,
    pub name: String,
    pub is_hidden: bool,
    pub size: u64,
    pub modified_time: u64,
}

#[derive(Debug, Serialize, Deserialize, Clone, Eq, PartialEq)]
pub struct CmFileDirectory {
    pub id: i32,
    pub path: String,
    pub entries: Vec<CmFileEntry>,
    pub piece: Option<CmFileListPiece>,
}

/// The same as `FileListPiece` in the session protocol.
#[derive(Debug, Serialize, Deserialize, Clone, Eq, PartialEq)]
pub struct CmFileListPiece {
    pub first: i32,
    pub size_before: u64,
    pub more: bool,
    pub empty_dirs: Vec<String>,
}

impl From<hbb_common::message_proto::FileListPiece> for CmFileListPiece {
    fn from(piece: hbb_common::message_proto::FileListPiece) -> Self {
        Self { first: piece.first, size_before: piece.size_before, more: piece.more, empty_dirs: piece.empty_dirs }
    }
}

impl From<CmFileListPiece> for hbb_common::message_proto::FileListPiece {
    fn from(piece: CmFileListPiece) -> Self {
        Self {
            first: piece.first,
            size_before: piece.size_before,
            more: piece.more,
            empty_dirs: piece.empty_dirs,
            ..Default::default()
        }
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, Eq, PartialEq)]
pub enum CmFileOperation {
    RemoveDirectory { path: String, recursive: bool },
    RemoveFile { path: String },
    CreateDirectory { path: String },
    Rename { path: String, new_name: String },
}

#[derive(Debug, Serialize, Deserialize, Clone, Eq, PartialEq)]
pub enum CmWriteDigestResult {
    SendConfirm {
        skip: bool,
    },
    Digest {
        last_modified: u64,
        file_size: u64,
        is_identical: bool,
        transferred_size: u64,
        exists: bool,
    },
    Error(String),
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub enum CmFileConfirmation {
    Skip(bool),
    Offset(u32),
    Resume { offset: u32, prefix_sha256: Bytes },
}

impl TryFrom<&hbb_common::message_proto::file_transfer_send_confirm_request::Union>
    for CmFileConfirmation
{
    type Error = &'static str;

    fn try_from(
        value: &hbb_common::message_proto::file_transfer_send_confirm_request::Union,
    ) -> Result<Self, Self::Error> {
        use hbb_common::message_proto::file_transfer_send_confirm_request::Union;
        Ok(match value {
            Union::Skip(skip) => Self::Skip(*skip),
            Union::OffsetBlk(offset) => Self::Offset(*offset),
            Union::Resume(resume) => Self::Resume {
                offset: resume.offset,
                prefix_sha256: resume.prefix_sha256.clone(),
            },
            _ => return Err("unsupported file confirmation action"),
        })
    }
}

impl From<CmFileConfirmation> for hbb_common::message_proto::file_transfer_send_confirm_request::Union {
    fn from(value: CmFileConfirmation) -> Self {
        match value {
            CmFileConfirmation::Skip(skip) => Self::Skip(skip),
            CmFileConfirmation::Offset(offset) => Self::OffsetBlk(offset),
            CmFileConfirmation::Resume { offset, prefix_sha256 } => {
                Self::Resume(hbb_common::message_proto::FileTransferResume {
                    offset,
                    prefix_sha256,
                    ..Default::default()
                })
            }
        }
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, Eq, PartialEq)]
pub enum CmFileResponseKind {
    ReadDirectory {
        request_id: u64,
        path: String,
        result: Result<CmFileDirectory, String>,
    },
    ReadEmptyDirectories {
        request_id: u64,
        path: String,
        result: Result<Vec<CmFileDirectory>, String>,
    },
    Operation {
        request_id: u64,
        operation: CmFileOperation,
        result: Result<(), String>,
    },
    ReadJobInit {
        id: i32,
        generation: u64,
        result: Result<CmFileDirectory, String>,
    },
    /// The next piece of the list of a read job.
    ReadList {
        id: i32,
        generation: u64,
        result: Result<CmFileDirectory, String>,
    },
    ReadBlock {
        id: i32,
        generation: u64,
        file_num: i32,
        #[serde(skip)]
        data: Bytes,
        compressed: bool,
    },
    ReadDone {
        id: i32,
        generation: u64,
        file_num: i32,
    },
    ReadError {
        id: i32,
        generation: u64,
        file_num: i32,
        error: String,
        // Only this file failed.
        continues: bool,
    },
    ReadDigest {
        id: i32,
        generation: u64,
        file_num: i32,
        last_modified: u64,
        file_size: u64,
        is_resume: bool,
    },
    AllFiles {
        request_id: u64,
        result: Result<CmFileDirectory, String>,
    },
    WriteFailed {
        id: i32,
        generation: u64,
        file_num: i32,
        error: String,
    },
    WriteCancelled {
        id: i32,
        generation: u64,
        file_num: i32,
        result: Result<(), String>,
    },
    WriteFinalized {
        id: i32,
        generation: u64,
        result: Result<(), String>,
    },
    WriteDigest {
        id: i32,
        generation: u64,
        request_id: u64,
        file_num: i32,
        result: CmWriteDigestResult,
    },
}

#[derive(Debug, Serialize, Deserialize, Clone, Eq, PartialEq)]
pub struct CmFileResponse {
    pub conn_id: i32,
    pub cm_auth_token: String,
    pub response: Box<CmFileResponseKind>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct CmReceiveFile {
    pub name: String,
    pub size: u64,
    pub modified_time: u64,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(tag = "t", content = "c")]
pub enum FS {
    ReadEmptyDirs {
        dir: String,
        include_hidden: bool,
        request_id: u64,
    },
    ReadDir {
        dir: String,
        include_hidden: bool,
        request_id: u64,
    },
    RemoveDir {
        path: String,
        id: i32,
        recursive: bool,
        request_id: u64,
    },
    RemoveFile {
        path: String,
        id: i32,
        file_num: i32,
        request_id: u64,
    },
    CreateDir {
        path: String,
        id: i32,
        request_id: u64,
    },
    NewWrite {
        path: String,
        id: i32,
        file_num: i32,
        files: Vec<CmReceiveFile>,
        piece: Option<CmFileListPiece>,
        overwrite_detection: bool,
        total_size: u64,
        conn_id: i32,
        generation: u64,
    },
    /// The next piece of the list of a write job.
    WriteList {
        id: i32,
        files: Vec<CmReceiveFile>,
        piece: Option<CmFileListPiece>,
        conn_id: i32,
        generation: u64,
    },
    CancelWrite {
        id: i32,
        conn_id: i32,
        generation: u64,
    },
    WriteBlock {
        id: i32,
        file_num: i32,
        conn_id: i32,
        data: Bytes,
        compressed: bool,
        generation: u64,
    },
    WriteDone {
        id: i32,
        file_num: i32,
        conn_id: i32,
        generation: u64,
    },
    WriteError {
        id: i32,
        file_num: i32,
        conn_id: i32,
        err: String,
        generation: u64,
    },
    /// The peer could not send this file and goes on with the next one.
    SkipWrite {
        id: i32,
        file_num: i32,
        conn_id: i32,
        reason: String,
        generation: u64,
    },
    CheckDigest {
        id: i32,
        file_num: i32,
        conn_id: i32,
        file_size: u64,
        last_modified: u64,
        is_upload: bool,
        is_resume: bool,
        generation: u64,
        request_id: u64,
    },
    SendConfirm {
        id: i32,
        file_num: i32,
        confirmation: Option<CmFileConfirmation>,
        conn_id: i32,
        generation: u64,
    },
    Rename {
        id: i32,
        path: String,
        new_name: String,
        request_id: u64,
    },
    // CM-side file reading operations (Windows only)
    // These enable Connection Manager to read files and stream them back to Connection
    ReadFile {
        path: String,
        id: i32,
        file_num: i32,
        include_hidden: bool,
        conn_id: i32,
        overwrite_detection: bool,
        // The viewer takes the list in pieces.
        pieces: bool,
        generation: u64,
    },
    CancelRead {
        id: i32,
        conn_id: i32,
        generation: u64,
    },
    SendConfirmForRead {
        id: i32,
        file_num: i32,
        confirmation: Option<CmFileConfirmation>,
        conn_id: i32,
        generation: u64,
    },
    ReadAllFiles {
        path: String,
        id: i32,
        include_hidden: bool,
        // Only the first piece is wanted.
        piece: bool,
        conn_id: i32,
        request_id: u64,
    },
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy, Eq, PartialEq)]
#[serde(tag = "t")]
pub enum CmAuthConnType {
    Remote,
    FileTransfer,
    ViewCamera,
    Terminal,
    PortForward,
}

impl CmAuthConnType {
    pub(crate) fn allows_file_authority(self) -> bool {
        matches!(self, Self::FileTransfer)
    }

    pub(crate) fn allows_clipboard_authority(self) -> bool {
        matches!(self, Self::Remote)
    }

    pub(crate) fn allows_voice_call(self) -> bool {
        matches!(self, Self::Remote | Self::ViewCamera)
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Debug, Serialize, Deserialize, Clone, Eq, PartialEq)]
#[serde(tag = "t", deny_unknown_fields)]
pub(crate) enum ServiceIpcRequest {
    LivenessProbe {},
    #[cfg(target_os = "linux")]
    IncomingRecordingPolicy {},
    #[cfg(target_os = "linux")]
    IncomingRecordingSetting {},
    #[cfg(target_os = "linux")]
    SetIncomingRecordingPolicy { operation_id: String, enabled: bool },
    #[cfg(target_os = "linux")]
    IncomingRecordingPolicyChange { operation_id: String },
    #[cfg(target_os = "macos")]
    EnsurePasswordRightReady {},
    #[cfg(target_os = "windows")]
    SetShareRdp { enabled: bool },
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Debug, Serialize, Deserialize, Clone, Eq, PartialEq)]
#[serde(tag = "t", deny_unknown_fields)]
pub(crate) enum ServiceIpcResponse {
    Liveness {},
    #[cfg(target_os = "linux")]
    IncomingRecordingPolicy { enabled: Option<bool> },
    #[cfg(target_os = "linux")]
    IncomingRecordingSetting(crate::incoming_recording_status::IncomingRecordingSetting),
    #[cfg(target_os = "linux")]
    IncomingRecordingPolicyChange {
        status: recording_policy::RecordingOperationStatus,
    },
    #[cfg(target_os = "macos")]
    PasswordRightReady { ready: bool },
    #[cfg(target_os = "windows")]
    ShareRdpSet { accepted: bool },
}

#[cfg(target_os = "linux")]
#[derive(Debug, Serialize, Deserialize, Clone, Eq, PartialEq)]
#[serde(tag = "t", deny_unknown_fields)]
pub(crate) enum LinuxPulseAudioIpcRequest {
    StartCapture {
        token: String,
        source: String,
    },
}

#[derive(Debug, Serialize, Deserialize, Clone, Eq, PartialEq)]
#[serde(tag = "t", deny_unknown_fields)]
pub(crate) enum DesktopUrlIpcRequest {
    OpenUrl { url: String },
    Activate {},
    CloseAll {},
}

impl DesktopUrlIpcRequest {
    fn from_url(url: String) -> ResultType<Self> {
        if url.len() > DESKTOP_URL_IPC_MAX_LINK_BYTES {
            bail!("desktop URL IPC link exceeds its semantic limit");
        }
        if crate::common::is_empty_uni_link(&url) {
            return Ok(Self::Activate {});
        }
        validate_desktop_url_ipc_open_url(&url)?;
        Ok(Self::OpenUrl { url })
    }

    pub(crate) fn validate(self) -> ResultType<Self> {
        if let Self::OpenUrl { url } = &self {
            validate_desktop_url_ipc_open_url(url)?;
        }
        Ok(self)
    }
}

fn validate_desktop_url_ipc_open_url(url: &str) -> ResultType<()> {
    if url.is_empty() || url.len() > DESKTOP_URL_IPC_MAX_LINK_BYTES {
        bail!("desktop URL IPC link is empty or oversized");
    }
    let prefix = crate::get_uri_prefix();
    let Some(remainder) = url.strip_prefix(&prefix) else {
        bail!("desktop URL IPC link has the wrong scheme");
    };
    let Some((authority, address)) = remainder.split_once('/') else {
        bail!("desktop URL IPC link is not a canonical operation/address pair");
    };
    if !matches!(
        authority,
        "connect"
            | "play"
            | "file-transfer"
            | "view-camera"
            | "port-forward"
            | "rdp"
            | "terminal"
    ) {
        bail!("desktop URL IPC link has an unsupported operation");
    }
    if address.is_empty() || address.len() > DESKTOP_URL_IPC_MAX_ADDRESS_BYTES {
        bail!("desktop URL IPC address is empty or oversized");
    }
    if !hbb_common::is_direct_address(address) {
        bail!("desktop URL IPC address is not a direct address");
    }
    Ok(())
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Debug, Serialize, Deserialize, Clone, Eq, PartialEq)]
#[serde(tag = "t", deny_unknown_fields)]
pub(crate) enum WhiteboardOwnerHandshake {
    ServerProof { proof: String },
    EndpointChallenge { challenge: String },
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Debug, Serialize, Deserialize, Clone, Eq, PartialEq)]
#[serde(tag = "t", deny_unknown_fields)]
pub(crate) enum WhiteboardHelperHandshake {
    ServerChallenge { challenge: String },
    EndpointProof { proof: String },
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(tag = "t", deny_unknown_fields)]
pub(crate) enum WhiteboardIpcCommand {
    Bind {
        conn_id: i32,
        token: String,
    },
    Cursor {
        conn_id: i32,
        token: String,
        cursor: crate::whiteboard::Cursor,
    },
    Close {
        conn_id: i32,
        token: String,
    },
    Shutdown,
}

#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Serialize, Deserialize, Clone, Copy, Eq, PartialEq)]
#[serde(tag = "t", deny_unknown_fields)]
pub(crate) enum WindowsServiceSasIpcRequest {
    Dispatch {},
}

#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Serialize, Deserialize, Clone, Copy, Eq, PartialEq)]
#[serde(tag = "t", deny_unknown_fields)]
pub(crate) enum WindowsServiceSasIpcResponse {
    DispatchAccepted { accepted: bool },
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy, Eq, PartialEq, Default)]
pub struct CmConnectionAuthority {
    pub valid: bool,
    pub file: bool,
    pub clipboard: bool,
}

#[cfg(target_os = "windows")]
#[derive(Debug, Serialize, Deserialize, Clone, Eq, PartialEq)]
pub struct CmClipboardAuthority {
    pub id: i32,
    pub conn_type: CmAuthConnType,
    pub cm_auth_token: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(tag = "t", content = "c")]
pub enum Data {
    Login {
        id: i32,
        is_file_transfer: bool,
        is_view_camera: bool,
        is_terminal: bool,
        peer_id: String,
        name: String,
        authorized: bool,
        connected_at: Option<hbb_common::connection_time::BootTime>,
        port_forward: String,
        conn_type: CmAuthConnType,
        keyboard: bool,
        clipboard: bool,
        audio: bool,
        file: bool,
        file_transfer_enabled: bool,
        privacy_mode: bool,
        cm_auth_token: String,
    },
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    CmEndpointChallenge {
        challenge: String,
    },
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    CmEndpointProof {
        proof: String,
    },
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    CmServerChallenge {
        challenge: String,
    },
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    CmServerProof {
        proof: String,
    },
    ChatMessage {
        text: String,
    },
    Close,
    CmFileResponse(CmFileResponse),
    FS(FS),
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    AuthorizedFS {
        cm_auth_token: String,
        fs: FS,
    },
    #[cfg(target_os = "windows")]
    ClipboardFile(ClipboardFile),
    ClipboardFileEnabled(bool),
    #[cfg(target_os = "windows")]
    AuthorizedClipboardNonFile {
        id: i32,
        conn_type: CmAuthConnType,
        cm_auth_token: String,
    },
    #[cfg(target_os = "windows")]
    ClipboardNonFile(Option<(String, Vec<ClipboardNonFile>)>),
    Empty,
    Disconnected,
    VoiceCallEvent(CmVoiceCallEvent),
    VoiceCallCommand(CmVoiceCallCommand),
    FileTransferLog((String, String)),
    CmErr(String),
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(tag = "t", deny_unknown_fields)]
pub enum CmVoiceCallEvent {
    Incoming { call_id: i64 },
    Started { call_id: i64 },
    Closed { call_id: i64, reason: String },
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(tag = "t", deny_unknown_fields)]
pub enum CmVoiceCallCommand {
    Respond { call_id: i64, accept: bool },
    Stop { call_id: i64 },
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Debug, Serialize, Deserialize, Clone, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MainStatusSnapshot {
    pub options: MainStatusOptions,
    pub file_transfer_enabled: Option<bool>,
    pub incoming_recording: crate::incoming_recording_status::IncomingRecordingStatus,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Debug, Serialize, Deserialize, Clone, Copy, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MainReadinessSnapshot {
    pub permanent_password_set: bool,
    pub user_owned_permanent_password_writable: bool,
    pub direct_listener_bound: bool,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Debug, Serialize, Deserialize, Clone, Copy, Eq, PartialEq, Hash)]
pub enum MainStatusOptionKey {
    AccessMode,
    EnableKeyboard,
    EnableClipboard,
    EnableFileTransfer,
    EnableCamera,
    EnableTerminal,
    EnableAudio,
    EnableTunnel,
    EnableRemoteRestart,
    EnableRecordSession,
    EnableBlockInput,
    EnableVirtualDisplay,
    AllowAutoDisconnect,
    AutoDisconnectTimeout,
    AllowOnlyConnectionWindowOpen,
    AllowAutoRecordIncoming,
    EnableAbr,
    AllowRemoveWallpaper,
    AllowAlwaysSoftwareRender,
    AllowLinuxHeadless,
    EnableHwcodec,
    ApproveMode,
    VerificationMethod,
    CustomRendezvousServer,
    AllowWebsocket,
    EnableDirectxCapture,
    EnableAndroidSoftwareEncodingHalfScale,
    RelayServer,
    AllowInsecureTlsFallback,
    KeepAwakeDuringIncomingSessions,
    AudioInput,
    VoiceCallInput,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl MainStatusOptionKey {
    fn as_str(self) -> &'static str {
        use hbb_common::config::keys;
        match self {
            Self::AccessMode => keys::OPTION_ACCESS_MODE,
            Self::EnableKeyboard => keys::OPTION_ENABLE_KEYBOARD,
            Self::EnableClipboard => keys::OPTION_ENABLE_CLIPBOARD,
            Self::EnableFileTransfer => keys::OPTION_ENABLE_FILE_TRANSFER,
            Self::EnableCamera => keys::OPTION_ENABLE_CAMERA,
            Self::EnableTerminal => keys::OPTION_ENABLE_TERMINAL,
            Self::EnableAudio => keys::OPTION_ENABLE_AUDIO,
            Self::EnableTunnel => keys::OPTION_ENABLE_TUNNEL,
            Self::EnableRemoteRestart => keys::OPTION_ENABLE_REMOTE_RESTART,
            Self::EnableRecordSession => keys::OPTION_ENABLE_RECORD_SESSION,
            Self::EnableBlockInput => keys::OPTION_ENABLE_BLOCK_INPUT,
            Self::EnableVirtualDisplay => keys::OPTION_ENABLE_VIRTUAL_DISPLAY,
            Self::AllowAutoDisconnect => keys::OPTION_ALLOW_AUTO_DISCONNECT,
            Self::AutoDisconnectTimeout => keys::OPTION_AUTO_DISCONNECT_TIMEOUT,
            Self::AllowOnlyConnectionWindowOpen => keys::OPTION_ALLOW_ONLY_CONN_WINDOW_OPEN,
            Self::AllowAutoRecordIncoming => keys::OPTION_ALLOW_AUTO_RECORD_INCOMING,
            Self::EnableAbr => keys::OPTION_ENABLE_ABR,
            Self::AllowRemoveWallpaper => keys::OPTION_ALLOW_REMOVE_WALLPAPER,
            Self::AllowAlwaysSoftwareRender => keys::OPTION_ALLOW_ALWAYS_SOFTWARE_RENDER,
            Self::AllowLinuxHeadless => keys::OPTION_ALLOW_LINUX_HEADLESS,
            Self::EnableHwcodec => keys::OPTION_ENABLE_HWCODEC,
            Self::ApproveMode => keys::OPTION_APPROVE_MODE,
            Self::VerificationMethod => keys::OPTION_VERIFICATION_METHOD,
            Self::CustomRendezvousServer => keys::OPTION_CUSTOM_RENDEZVOUS_SERVER,
            Self::AllowWebsocket => keys::OPTION_ALLOW_WEBSOCKET,
            Self::EnableDirectxCapture => keys::OPTION_ENABLE_DIRECTX_CAPTURE,
            Self::EnableAndroidSoftwareEncodingHalfScale => {
                keys::OPTION_ENABLE_ANDROID_SOFTWARE_ENCODING_HALF_SCALE
            }
            Self::RelayServer => keys::OPTION_RELAY_SERVER,
            Self::AllowInsecureTlsFallback => keys::OPTION_ALLOW_INSECURE_TLS_FALLBACK,
            Self::KeepAwakeDuringIncomingSessions => {
                keys::OPTION_KEEP_AWAKE_DURING_INCOMING_SESSIONS
            }
            Self::AudioInput => "audio-input",
            Self::VoiceCallInput => "voice-call-input",
        }
    }

    fn from_str(value: &str) -> Option<Self> {
        use hbb_common::config::keys;
        Some(match value {
            keys::OPTION_ACCESS_MODE => Self::AccessMode,
            keys::OPTION_ENABLE_KEYBOARD => Self::EnableKeyboard,
            keys::OPTION_ENABLE_CLIPBOARD => Self::EnableClipboard,
            keys::OPTION_ENABLE_FILE_TRANSFER => Self::EnableFileTransfer,
            keys::OPTION_ENABLE_CAMERA => Self::EnableCamera,
            keys::OPTION_ENABLE_TERMINAL => Self::EnableTerminal,
            keys::OPTION_ENABLE_AUDIO => Self::EnableAudio,
            keys::OPTION_ENABLE_TUNNEL => Self::EnableTunnel,
            keys::OPTION_ENABLE_REMOTE_RESTART => Self::EnableRemoteRestart,
            keys::OPTION_ENABLE_RECORD_SESSION => Self::EnableRecordSession,
            keys::OPTION_ENABLE_BLOCK_INPUT => Self::EnableBlockInput,
            keys::OPTION_ENABLE_VIRTUAL_DISPLAY => Self::EnableVirtualDisplay,
            keys::OPTION_ALLOW_AUTO_DISCONNECT => Self::AllowAutoDisconnect,
            keys::OPTION_AUTO_DISCONNECT_TIMEOUT => Self::AutoDisconnectTimeout,
            keys::OPTION_ALLOW_ONLY_CONN_WINDOW_OPEN => Self::AllowOnlyConnectionWindowOpen,
            keys::OPTION_ALLOW_AUTO_RECORD_INCOMING => Self::AllowAutoRecordIncoming,
            keys::OPTION_ENABLE_ABR => Self::EnableAbr,
            keys::OPTION_ALLOW_REMOVE_WALLPAPER => Self::AllowRemoveWallpaper,
            keys::OPTION_ALLOW_ALWAYS_SOFTWARE_RENDER => Self::AllowAlwaysSoftwareRender,
            keys::OPTION_ALLOW_LINUX_HEADLESS => Self::AllowLinuxHeadless,
            keys::OPTION_ENABLE_HWCODEC => Self::EnableHwcodec,
            keys::OPTION_APPROVE_MODE => Self::ApproveMode,
            keys::OPTION_VERIFICATION_METHOD => Self::VerificationMethod,
            keys::OPTION_CUSTOM_RENDEZVOUS_SERVER => Self::CustomRendezvousServer,
            keys::OPTION_ALLOW_WEBSOCKET => Self::AllowWebsocket,
            keys::OPTION_ENABLE_DIRECTX_CAPTURE => Self::EnableDirectxCapture,
            keys::OPTION_ENABLE_ANDROID_SOFTWARE_ENCODING_HALF_SCALE => {
                Self::EnableAndroidSoftwareEncodingHalfScale
            }
            keys::OPTION_RELAY_SERVER => Self::RelayServer,
            keys::OPTION_ALLOW_INSECURE_TLS_FALLBACK => Self::AllowInsecureTlsFallback,
            keys::OPTION_KEEP_AWAKE_DURING_INCOMING_SESSIONS => {
                Self::KeepAwakeDuringIncomingSessions
            }
            "audio-input" => Self::AudioInput,
            "voice-call-input" => Self::VoiceCallInput,
            _ => return None,
        })
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Debug, Serialize, Deserialize, Clone, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MainStatusOption {
    key: MainStatusOptionKey,
    value: String,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Debug, Serialize, Deserialize, Clone, Eq, PartialEq)]
pub struct MainStatusOptions(Vec<MainStatusOption>);

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl MainStatusOptions {
    fn from_map(options: HashMap<String, String>) -> ResultType<Self> {
        if options.len() > MAIN_IPC_MAX_OPTION_COUNT {
            bail!("too many main IPC options");
        }
        let mut entries = Vec::with_capacity(options.len());
        for (key, value) in options {
            entries.push(MainStatusOption::from_pair(&key, value)?);
        }
        entries.sort_by_key(|entry| entry.key.as_str());
        if entries.windows(2).any(|pair| pair[0].key == pair[1].key) {
            bail!("duplicate main IPC option");
        }
        Ok(Self(entries))
    }

    fn from_config() -> ResultType<Self> {
        #[allow(unused_mut)]
        let mut options: HashMap<String, String> = Config::get_options()
            .into_iter()
            .filter(|(key, _)| MainStatusOptionKey::from_str(key).is_some())
            .collect();
        #[cfg(target_os = "linux")]
        if is_service_owned_server_process() {
            options.insert(
                config::keys::OPTION_ALLOW_AUTO_RECORD_INCOMING.to_owned(),
                if recording_policy::enabled_for_server()? { "Y" } else { "" }.to_owned(),
            );
        }
        Self::from_map(options)
    }

    fn validate(self) -> ResultType<Self> {
        if self.0.len() > MAIN_IPC_MAX_OPTION_COUNT {
            bail!("too many main IPC options");
        }
        let mut seen = std::collections::HashSet::with_capacity(self.0.len());
        for entry in &self.0 {
            if entry.value.len() > MAIN_IPC_MAX_OPTION_VALUE_BYTES {
                bail!("main IPC option value is oversized");
            }
            if !seen.insert(entry.key) {
                bail!("duplicate main IPC option");
            }
        }
        Ok(self)
    }

    pub fn into_map(self) -> ResultType<HashMap<String, String>> {
        Ok(self
            .validate()?
            .0
            .into_iter()
            .map(|entry| (entry.key.as_str().to_owned(), entry.value))
            .collect())
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl MainStatusOption {
    fn from_pair(key: &str, value: String) -> ResultType<Self> {
        let Some(key) = MainStatusOptionKey::from_str(key) else {
            bail!("main IPC option is not allowlisted");
        };
        Self { key, value }.validate()
    }

    fn validate(self) -> ResultType<Self> {
        if self.value.len() > MAIN_IPC_MAX_OPTION_VALUE_BYTES {
            bail!("main IPC option value is oversized");
        }
        Ok(self)
    }

    fn into_pair(self) -> ResultType<(MainStatusOptionKey, String)> {
        let value = self.validate()?;
        Ok((value.key, value.value))
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Debug, Serialize, Deserialize, Clone, Copy, Eq, PartialEq)]
pub enum IpcMutationResult {
    Applied,
    Rejected,
    InternalFailure,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Debug, Serialize, Deserialize, Clone, Copy, Eq, PartialEq)]
pub enum PasswordMutationStatus {
    Prepared,
    Pending,
    Complete(IpcMutationResult),
    Unknown,
    ShuttingDown,
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn windows_credential_queue_uncertainty_status() -> PasswordMutationStatus {
    PasswordMutationStatus::Pending
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum WindowsCredentialClientDecision {
    Continue,
    Applied,
    Rejected,
    InternalFailure,
    NotAdmitted,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn windows_credential_client_decision(
    status: PasswordMutationStatus,
    recovery_required: bool,
) -> WindowsCredentialClientDecision {
    match status {
        PasswordMutationStatus::Prepared | PasswordMutationStatus::Pending => {
            WindowsCredentialClientDecision::Continue
        }
        PasswordMutationStatus::Complete(IpcMutationResult::Applied) => {
            WindowsCredentialClientDecision::Applied
        }
        PasswordMutationStatus::Complete(IpcMutationResult::Rejected) => {
            WindowsCredentialClientDecision::Rejected
        }
        PasswordMutationStatus::Complete(IpcMutationResult::InternalFailure) => {
            WindowsCredentialClientDecision::InternalFailure
        }
        PasswordMutationStatus::ShuttingDown => WindowsCredentialClientDecision::NotAdmitted,
        PasswordMutationStatus::Unknown if recovery_required => {
            WindowsCredentialClientDecision::Continue
        }
        PasswordMutationStatus::Unknown => WindowsCredentialClientDecision::NotAdmitted,
    }
}

#[cfg(any(target_os = "windows", test))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WindowsJobStopDecision {
    Empty,
    Retry,
    Abort,
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn windows_job_stop_decision(
    active_processes: Option<u32>,
    operation_error: Option<i32>,
) -> WindowsJobStopDecision {
    if active_processes == Some(0) {
        return WindowsJobStopDecision::Empty;
    }
    if matches!(operation_error, Some(5) | Some(6))
        || (active_processes.is_none() && operation_error.is_none())
    {
        return WindowsJobStopDecision::Abort;
    }
    WindowsJobStopDecision::Retry
}

#[cfg(any(target_os = "windows", test))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum WindowsCredentialOperationState {
    Active,
    Complete(IpcMutationResult, std::time::Instant),
}

#[cfg(target_os = "windows")]
pub(crate) struct WindowsUserOwnedPasswordAdmission {
    _requester: ipc_auth::WindowsSensitivePipeClientProof,
}

#[cfg(any(target_os = "windows", test))]
enum WindowsServiceOwnedPasswordRequester {
    #[cfg(target_os = "windows")]
    Authenticated {
        _proof: ipc_auth::WindowsSensitivePipeClientProof,
    },
    #[cfg(test)]
    Fixture,
}

#[cfg(any(target_os = "windows", test))]
pub(crate) struct WindowsServiceOwnedPasswordAdmission {
    _requester: WindowsServiceOwnedPasswordRequester,
}

#[cfg(any(target_os = "windows", test))]
struct WindowsCredentialOperationEntry {
    request_tag: PasswordMutationFingerprint,
    state: WindowsCredentialOperationState,
}

#[cfg(any(target_os = "windows", test))]
pub(crate) struct WindowsCredentialOperationLedger {
    request_key: hbb_common::sodiumoxide::crypto::auth::hmacsha256::Key,
    entries: HashMap<String, WindowsCredentialOperationEntry>,
    capacity: usize,
    shutting_down: bool,
}

#[cfg(any(target_os = "windows", test))]
impl WindowsCredentialOperationLedger {
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            request_key: hbb_common::sodiumoxide::crypto::auth::hmacsha256::gen_key(),
            entries: HashMap::new(),
            capacity,
            shutting_down: false,
        }
    }

    fn request_tag(&self, value: &str) -> PasswordMutationFingerprint {
        password_mutation_fingerprint(&self.request_key, value)
    }

    fn evict_oldest_complete(&mut self) -> bool {
        let oldest = self
            .entries
            .iter()
            .filter_map(|(operation_id, entry)| match entry.state {
                WindowsCredentialOperationState::Complete(_, completed_at) => {
                    Some((operation_id.clone(), completed_at))
                }
                WindowsCredentialOperationState::Active => None,
            })
            .min_by_key(|(_, completed_at)| *completed_at)
            .map(|(operation_id, _)| operation_id);
        oldest
            .and_then(|operation_id| self.entries.remove(&operation_id))
            .is_some()
    }

    pub(crate) fn status(
        &self,
        _admission: &WindowsServiceOwnedPasswordAdmission,
        operation_id: &str,
        value: &str,
    ) -> Option<PasswordMutationStatus> {
        let request_tag = self.request_tag(value);
        self.entries.get(operation_id).map(|entry| {
            if entry.request_tag != request_tag {
                PasswordMutationStatus::Complete(IpcMutationResult::Rejected)
            } else {
                match entry.state {
                    WindowsCredentialOperationState::Active => PasswordMutationStatus::Pending,
                    WindowsCredentialOperationState::Complete(result, _) => {
                        PasswordMutationStatus::Complete(result)
                    }
                }
            }
        })
    }

    pub(crate) fn classify_during_shutdown(
        &self,
        admission: &WindowsServiceOwnedPasswordAdmission,
        operation_id: &str,
        value: &str,
    ) -> PasswordMutationStatus {
        self.status(admission, operation_id, value)
            .unwrap_or(PasswordMutationStatus::ShuttingDown)
    }

    pub(crate) fn admit(
        &mut self,
        _admission: WindowsServiceOwnedPasswordAdmission,
        operation_id: &str,
        value: &str,
        transaction_active: bool,
    ) -> bool {
        if self.shutting_down || transaction_active || self.entries.contains_key(operation_id) {
            return false;
        }
        if self.entries.len() >= self.capacity && !self.evict_oldest_complete() {
            return false;
        }
        let request_tag = self.request_tag(value);
        self.entries.insert(
            operation_id.to_owned(),
            WindowsCredentialOperationEntry {
                request_tag,
                state: WindowsCredentialOperationState::Active,
            },
        );
        true
    }

    pub(crate) fn complete(
        &mut self,
        operation_id: &str,
        result: IpcMutationResult,
    ) -> ResultType<()> {
        let Some(entry) = self.entries.get_mut(operation_id) else {
            bail!("Windows credential transaction completed without replay authority");
        };
        if entry.state != WindowsCredentialOperationState::Active {
            bail!("Windows credential transaction completed from a non-active state");
        }
        entry.state = WindowsCredentialOperationState::Complete(result, std::time::Instant::now());
        Ok(())
    }

    pub(crate) fn begin_shutdown(&mut self) {
        self.shutting_down = true;
    }

    pub(crate) fn is_shutting_down(&self) -> bool {
        self.shutting_down
    }
}

#[cfg(any(target_os = "windows", test))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum WindowsCredentialTransactionPhase {
    Admitted,
    Quiesced,
    Committed,
    Complete(IpcMutationResult),
}

#[cfg(any(target_os = "windows", test))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct WindowsCredentialTransactionResolution {
    pub(crate) result: IpcMutationResult,
    pub(crate) retire_child: bool,
}

#[cfg(any(target_os = "windows", test))]
pub(crate) struct WindowsCredentialTransactionModel {
    expected_child_identity: Option<(u32, u64)>,
    phase: WindowsCredentialTransactionPhase,
    stop_requested: bool,
}

#[cfg(any(target_os = "windows", test))]
impl WindowsCredentialTransactionModel {
    pub(crate) fn admitted(expected_child_identity: Option<(u32, u64)>) -> Self {
        Self {
            expected_child_identity,
            phase: WindowsCredentialTransactionPhase::Admitted,
            stop_requested: false,
        }
    }

    pub(crate) fn exact_child_is_live(&self, observed_identity: Option<(u32, u64)>) -> bool {
        self.expected_child_identity.is_some() && self.expected_child_identity == observed_identity
    }

    pub(crate) fn note_quiesced(&mut self) -> ResultType<()> {
        match self.phase {
            WindowsCredentialTransactionPhase::Admitted
            | WindowsCredentialTransactionPhase::Quiesced => {
                self.phase = WindowsCredentialTransactionPhase::Quiesced;
                Ok(())
            }
            _ => bail!("Windows credential quiesce arrived after the durable decision"),
        }
    }

    pub(crate) fn precommit_failure(
        &mut self,
        resume_proven: bool,
        result: IpcMutationResult,
    ) -> ResultType<WindowsCredentialTransactionResolution> {
        if !matches!(
            self.phase,
            WindowsCredentialTransactionPhase::Admitted
                | WindowsCredentialTransactionPhase::Quiesced
        ) || result == IpcMutationResult::Applied
        {
            bail!("invalid Windows credential precommit completion");
        }
        self.phase = WindowsCredentialTransactionPhase::Complete(result);
        Ok(WindowsCredentialTransactionResolution {
            result,
            retire_child: self.expected_child_identity.is_some() && !resume_proven,
        })
    }

    pub(crate) fn note_committed(&mut self) -> ResultType<()> {
        if !matches!(
            self.phase,
            WindowsCredentialTransactionPhase::Admitted
                | WindowsCredentialTransactionPhase::Quiesced
        ) {
            bail!("invalid Windows credential durable commit transition");
        }
        self.phase = WindowsCredentialTransactionPhase::Committed;
        Ok(())
    }

    pub(crate) fn request_stop(&mut self) {
        self.stop_requested = true;
    }

    pub(crate) fn should_skip_replica_apply(&self) -> bool {
        self.stop_requested && self.phase == WindowsCredentialTransactionPhase::Committed
    }

    pub(crate) fn postcommit_complete(
        &mut self,
        exact_replica_applied: bool,
    ) -> ResultType<WindowsCredentialTransactionResolution> {
        match self.phase {
            WindowsCredentialTransactionPhase::Committed
            | WindowsCredentialTransactionPhase::Complete(IpcMutationResult::Applied) => {}
            _ => bail!("Windows credential postcommit completion preceded durable commit"),
        }
        let skip_replica_apply = self.should_skip_replica_apply();
        self.phase = WindowsCredentialTransactionPhase::Complete(IpcMutationResult::Applied);
        Ok(WindowsCredentialTransactionResolution {
            result: IpcMutationResult::Applied,
            retire_child: self.expected_child_identity.is_some()
                && !exact_replica_applied
                && !skip_replica_apply,
        })
    }
}

#[cfg(any(target_os = "windows", test))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WindowsCredentialStopApplyState {
    Open,
    Applying,
    StopBeforeApply,
    StopPendingApply,
    ReadyToStop,
    Stopped,
}

#[cfg(any(target_os = "windows", test))]
pub(crate) struct WindowsCredentialStopApplyModel {
    state: WindowsCredentialStopApplyState,
}

#[cfg(any(target_os = "windows", test))]
impl WindowsCredentialStopApplyModel {
    pub(crate) fn new() -> Self {
        Self {
            state: WindowsCredentialStopApplyState::Open,
        }
    }

    pub(crate) fn request_stop(&mut self) -> bool {
        match self.state {
            WindowsCredentialStopApplyState::Open => {
                self.state = WindowsCredentialStopApplyState::StopBeforeApply;
                false
            }
            WindowsCredentialStopApplyState::Applying => {
                self.state = WindowsCredentialStopApplyState::StopPendingApply;
                false
            }
            WindowsCredentialStopApplyState::StopBeforeApply
            | WindowsCredentialStopApplyState::StopPendingApply
            | WindowsCredentialStopApplyState::ReadyToStop => false,
            WindowsCredentialStopApplyState::Stopped => true,
        }
    }

    pub(crate) fn admit_apply(&mut self) -> bool {
        if self.state != WindowsCredentialStopApplyState::Open {
            return false;
        }
        self.state = WindowsCredentialStopApplyState::Applying;
        true
    }

    pub(crate) fn finish_apply(&mut self) -> bool {
        match self.state {
            WindowsCredentialStopApplyState::Applying => {
                self.state = WindowsCredentialStopApplyState::Open;
                false
            }
            WindowsCredentialStopApplyState::StopPendingApply => {
                self.state = WindowsCredentialStopApplyState::ReadyToStop;
                false
            }
            WindowsCredentialStopApplyState::Open
            | WindowsCredentialStopApplyState::StopBeforeApply
            | WindowsCredentialStopApplyState::ReadyToStop
            | WindowsCredentialStopApplyState::Stopped => false,
        }
    }

    pub(crate) fn complete_stop(&mut self) -> bool {
        if matches!(
            self.state,
            WindowsCredentialStopApplyState::StopBeforeApply
                | WindowsCredentialStopApplyState::ReadyToStop
        ) {
            self.state = WindowsCredentialStopApplyState::Stopped;
            return true;
        }
        self.state == WindowsCredentialStopApplyState::Stopped
    }

    pub(crate) fn stop_is_linearized(&self) -> bool {
        self.state == WindowsCredentialStopApplyState::Stopped
    }

    pub(crate) fn state(&self) -> WindowsCredentialStopApplyState {
        self.state
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(tag = "t", content = "c", deny_unknown_fields)]
pub enum MainIpcRequest {
    StatusSnapshot,
    ReadinessSnapshot,
    Config(MainConfigKey),
    SetVoiceCallInput(String),
    PasswordMutationStatus {
        operation_id: String,
    },
    SetOption(MainStatusOption),
    ValidateCmConnection {
        id: i32,
        conn_type: CmAuthConnType,
        cm_auth_token: String,
    },
    #[cfg(target_os = "linux")]
    ValidatePulseAudioStart {
        token: String,
    },
    #[cfg(target_os = "windows")]
    CpuUsage,
    #[cfg(target_os = "windows")]
    ControlledSessionCount,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(tag = "t", content = "c", deny_unknown_fields)]
pub enum MainIpcResponse {
    StatusSnapshot(MainStatusSnapshot),
    ReadinessSnapshot(MainReadinessSnapshot),
    Config {
        key: MainConfigKey,
        value: Option<String>,
    },
    VoiceCallInputSet(IpcMutationResult),
    PasswordMutation(PasswordMutationStatus),
    OptionSet {
        result: IpcMutationResult,
        effective: Option<MainStatusOption>,
    },
    RequestFailed(IpcMutationResult),
    CmConnectionValidation(CmConnectionAuthority),
    #[cfg(target_os = "linux")]
    PulseAudioStartValidation(bool),
    #[cfg(target_os = "windows")]
    CpuUsage(Option<f64>),
    #[cfg(target_os = "windows")]
    ControlledSessionCount(usize),
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl MainIpcResponse {
    fn validate(self) -> ResultType<Self> {
        Ok(match self {
            Self::StatusSnapshot(mut snapshot) => {
                snapshot.options = snapshot.options.validate()?;
                snapshot.incoming_recording = snapshot.incoming_recording.validate()?;
                Self::StatusSnapshot(snapshot)
            }
            Self::Config { key, value } => {
                if value
                    .as_ref()
                    .is_some_and(|value| value.len() > MAIN_IPC_MAX_CONFIG_VALUE_BYTES)
                {
                    bail!("main IPC config value is oversized");
                }
                Self::Config { key, value }
            }
            Self::OptionSet { result, effective } => Self::OptionSet {
                result,
                effective: effective.map(MainStatusOption::validate).transpose()?,
            },
            response => response,
        })
    }
}

#[cfg(any(target_os = "windows", test))]
pub(crate) const WINDOWS_SERVICE_CREDENTIAL_IPC_POSTFIX: &str = "_service_credential";
#[cfg(any(target_os = "windows", test))]
pub(crate) const WINDOWS_SERVICE_MAIN_CONTROL_IPC_POSTFIX: &str = "_service_main_control";
#[cfg(any(target_os = "windows", test))]
pub(crate) const WINDOWS_SERVICE_SAS_IPC_POSTFIX: &str = "_service_sas";
#[cfg(target_os = "windows")]
pub(crate) const WINDOWS_SERVICE_SAS_CLIENT_TIMEOUT_MS: u64 = 5_000;

#[cfg(any(target_os = "windows", test))]
pub(crate) const WINDOWS_IPC_LONGEST_PAUSE: std::time::Duration =
    std::time::Duration::from_secs(60);

/// How long a pipe listener waits after `failures` failed accepts in a row.
#[cfg(any(target_os = "windows", test))]
pub(crate) fn windows_ipc_accept_pause(failures: u32) -> std::time::Duration {
    let doublings = failures.saturating_sub(1).min(16);
    std::time::Duration::from_millis(100 << doublings).min(WINDOWS_IPC_LONGEST_PAUSE)
}

/// Who serves a local endpoint. It decides which pipe namespace the endpoint's name lives in.
#[cfg(any(target_os = "windows", test))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WindowsIpcOwner {
    /// LocalSystem, below a prefix where Windows lets only administrators create pipe names.
    Service,
    /// An ordinary user process, in the namespace every user shares.
    User,
}

#[cfg(any(target_os = "windows", test))]
fn windows_ipc_owner(postfix: &str, main_is_service_owned: bool) -> WindowsIpcOwner {
    let service_owned = match postfix {
        // The main endpoint is the one name that either kind of server may answer.
        "" => main_is_service_owned,
        crate::POSTFIX_SERVICE
        | password::SERVICE_PASSWORD_IPC_POSTFIX
        | WINDOWS_SERVICE_CREDENTIAL_IPC_POSTFIX
        | WINDOWS_SERVICE_MAIN_CONTROL_IPC_POSTFIX
        | WINDOWS_SERVICE_SAS_IPC_POSTFIX => true,
        _ => false,
    };
    if service_owned {
        WindowsIpcOwner::Service
    } else {
        WindowsIpcOwner::User
    }
}

/// Windows lets only administrators and LocalSystem create pipe names below this prefix. Who may
/// connect is still decided by each pipe's own ACL.
#[cfg(any(target_os = "windows", test))]
fn windows_service_pipe_path(app_name: &str, postfix: &str) -> String {
    format!(r"\\.\pipe\ProtectedPrefix\Administrators\{app_name}\query{postfix}")
}

#[cfg(target_os = "windows")]
fn windows_pipe_path(postfix: &str, owner: WindowsIpcOwner) -> String {
    match owner {
        WindowsIpcOwner::Service => {
            windows_service_pipe_path(&config::APP_NAME.read().unwrap(), postfix)
        }
        WindowsIpcOwner::User => Config::ipc_path(postfix),
    }
}

/// The name this process serves an endpoint under.
#[cfg(target_os = "windows")]
pub(crate) fn windows_server_pipe(postfix: &str) -> (String, WindowsIpcOwner) {
    let owner = windows_ipc_owner(postfix, is_service_owned_server_process());
    (windows_pipe_path(postfix, owner), owner)
}

/// The name this process looks for an endpoint under.
#[cfg(target_os = "windows")]
pub(crate) fn windows_client_pipe_path(postfix: &str) -> String {
    // On an installed machine the main server is the service's. Installation decides that before
    // availability does, so a stopped service is never replaced by whoever else answers.
    let main_is_service_owned = postfix.is_empty()
        && if crate::common::is_server() {
            is_service_owned_server_process()
        } else {
            crate::platform::is_installed()
        };
    windows_pipe_path(postfix, windows_ipc_owner(postfix, main_is_service_owned))
}
#[cfg(target_os = "windows")]
pub(crate) const WINDOWS_SERVICE_SUPERVISOR_PID_ENV: &str =
    "RUSTDESK_WINDOWS_SERVICE_SUPERVISOR_PID";
#[cfg(target_os = "windows")]
pub(crate) const WINDOWS_SERVICE_SUPERVISOR_CREATION_ENV: &str =
    "RUSTDESK_WINDOWS_SERVICE_SUPERVISOR_CREATION";

#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Serialize, Deserialize, Clone, Eq, PartialEq)]
#[serde(tag = "t", content = "c", deny_unknown_fields)]
enum WindowsServiceCredentialRequest {
    QuiesceCredentialReplica {
        transition_id: String,
    },
    ApplyCredentialReplica {
        transition_id: String,
        storage: String,
        salt: String,
        replica_tag: [u8; 32],
    },
    QueryCredentialReplica,
    ResumeCredentialReplica {
        transition_id: String,
    },
}

#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Serialize, Deserialize, Clone, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct WindowsCredentialReplicaState {
    pub(crate) transition_id: Option<String>,
    pub(crate) replica_tag: [u8; 32],
    pub(crate) quiesced: bool,
}

#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Serialize, Deserialize, Clone, Eq, PartialEq)]
#[serde(tag = "t", content = "c", deny_unknown_fields)]
enum WindowsServiceCredentialResponse {
    State(WindowsCredentialReplicaState),
    Rejected,
}

#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Serialize, Deserialize, Clone, Copy, Eq, PartialEq)]
#[serde(tag = "t", content = "c", deny_unknown_fields)]
enum WindowsServiceControlRequest {
    PortForwardSessionCount,
    Shutdown,
}

#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Serialize, Deserialize, Clone, Copy, Eq, PartialEq)]
#[serde(tag = "t", content = "c", deny_unknown_fields)]
enum WindowsServiceControlResponse {
    PortForwardSessionCount(usize),
    ShutdownAccepted,
}

#[tokio::main(flavor = "current_thread")]
pub async fn start(postfix: &str) -> ResultType<()> {
    if postfix.is_empty() {
        Config::ensure_loaded();
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            let listeners = prepare_main_ipc().await?;
            return run_main_ipc(listeners).await;
        }
        #[cfg(any(target_os = "android", target_os = "ios"))]
        bail!("desktop main IPC is unavailable on mobile");
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    return start_service_ipc(postfix).await;
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    bail!("unsupported IPC listener postfix: {postfix}");
}

/// Construct every desktop local listener on one new native thread, report readiness only after
/// every required listener guard is active, and return the complete post-drain outcome to the
/// retained controlled-server owner. This function is called only from that new thread, so its
/// current-thread runtime is never nested inside the server's existing Tokio runtime.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tokio::main(flavor = "current_thread")]
async fn run_desktop_ipc(
    readiness: oneshot::Sender<Result<crate::whiteboard::WhiteboardClientController, String>>,
    controller: crate::whiteboard::WhiteboardClientController,
) -> ResultType<()> {
    #[cfg(all(target_os = "linux", feature = "linux-whiteboard-lifecycle-probe"))]
    crate::linux_whiteboard_lifecycle_probe::report_desktop_ipc_thread()?;
    Config::ensure_loaded();
    let main = match prepare_main_ipc().await {
        Ok(main) => main,
        Err(err) => {
            let _ = readiness.send(Err(err.to_string()));
            return Err(err);
        }
    };
    #[cfg(target_os = "windows")]
    let service_main = if is_service_owned_server_process() {
        match prepare_windows_service_main_ipc().await {
            Ok(service_main) => Some(service_main),
            Err(err) => {
                let _ = readiness.send(Err(err.to_string()));
                return Err(err);
            }
        }
    } else {
        None
    };

    if readiness.send(Ok(controller)).is_err() {
        bail!("desktop IPC lifecycle owner stopped before readiness");
    }

    let listeners = async {
        #[cfg(target_os = "windows")]
        if let Some(service_main) = service_main {
            let (main_outcome, service_main_outcome) = tokio::join!(
                run_main_ipc(main),
                run_windows_service_main_ipc(service_main),
            );
            main_outcome?;
            return service_main_outcome;
        }
        run_main_ipc(main).await
    };
    #[cfg(all(target_os = "linux", feature = "linux-whiteboard-lifecycle-probe"))]
    let listeners = crate::linux_whiteboard_lifecycle_probe::with_requested_ipc_panic(listeners);
    listeners.await
}

#[cfg(target_os = "linux")]
#[tokio::main(flavor = "current_thread")]
pub(crate) async fn start_linux_service_ipc_with_readiness(
    startup: std::sync::mpsc::SyncSender<Result<(), String>>,
) -> ResultType<()> {
    let listeners = match prepare_service_ipc(crate::POSTFIX_SERVICE).await {
        Ok(listeners) => listeners,
        Err(err) => {
            if startup.send(Err(err.to_string())).is_err() {
                log::error!(
                    "Linux service IPC failed before readiness after its supervisor stopped waiting"
                );
            }
            return Err(err);
        }
    };
    startup.send(Ok(())).map_err(|_| {
        anyhow::anyhow!("Linux service supervisor stopped before protected IPC became ready")
    })?;
    run_service_ipc(crate::POSTFIX_SERVICE, listeners).await
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
enum SensitiveMainListenerEvent {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    Accepted(Conn),
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    AcceptFailed(String),
    #[cfg(target_os = "windows")]
    Request(crate::platform::windows::WindowsUserOwnedPasswordRequest),
    Ended,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn next_sensitive_main_listener_event(listener: &mut IpcListener) -> SensitiveMainListenerEvent {
    match listener.next().await {
        Some(Ok(stream)) => SensitiveMainListenerEvent::Accepted(stream),
        Some(Err(err)) => SensitiveMainListenerEvent::AcceptFailed(err.to_string()),
        None => SensitiveMainListenerEvent::Ended,
    }
}

#[cfg(target_os = "windows")]
async fn next_sensitive_main_listener_event(
    listener: &mut Option<
        mpsc::Receiver<crate::platform::windows::WindowsUserOwnedPasswordRequest>,
    >,
) -> SensitiveMainListenerEvent {
    match listener.as_mut() {
        Some(listener) => listener
            .recv()
            .await
            .map(SensitiveMainListenerEvent::Request)
            .unwrap_or(SensitiveMainListenerEvent::Ended),
        None => std::future::pending().await,
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
enum MainIpcListenerEvent {
    Password(SensitiveMainListenerEvent),
    Main(Option<std::io::Result<Conn>>),
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn next_main_ipc_event(
    main: impl std::future::Future<Output = Option<std::io::Result<Conn>>>,
    password: impl std::future::Future<Output = SensitiveMainListenerEvent>,
    password_first: &mut bool,
) -> MainIpcListenerEvent {
    use std::{
        future::{poll_fn, Future},
        task::Poll,
    };

    tokio::pin!(main, password);
    // Alternate after a ready event; cancelling a pending wait keeps its turn.
    poll_fn(|cx| {
        for poll_password in [*password_first, !*password_first] {
            let event = if poll_password {
                password.as_mut().poll(cx).map(MainIpcListenerEvent::Password)
            } else {
                main.as_mut().poll(cx).map(MainIpcListenerEvent::Main)
            };
            if event.is_ready() {
                *password_first = !poll_password;
                return event;
            }
        }
        Poll::Pending
    })
    .await
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
struct PreparedMainIpc {
    incoming: IpcListener,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    password_events: IpcListener,
    #[cfg(target_os = "windows")]
    password_events:
        Option<mpsc::Receiver<crate::platform::windows::WindowsUserOwnedPasswordRequest>>,
    #[cfg(target_os = "windows")]
    password_listener: Option<crate::platform::windows::WindowsSensitivePasswordListener>,
    listener_guard: LocalIpcListenerGuard,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn prepare_main_ipc() -> ResultType<PreparedMainIpc> {
    let incoming = new_listener("").await?;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let password_events = new_listener(password::USER_PASSWORD_IPC_POSTFIX).await?;
    #[cfg(target_os = "windows")]
    let (password_events, password_listener) = if crate::common::is_service_owned_server_process() {
        (None, None)
    } else {
        let (password_request_tx, password_events) = mpsc::channel(MAIN_IPC_TRANSACTION_BUDGET);
        let password_listener =
            crate::platform::windows::start_windows_user_owned_password_listener(
                password_request_tx,
            )?;
        (Some(password_events), Some(password_listener))
    };
    let listener_guard =
        LocalIpcListenerGuard::activate(&MAIN_IPC_LISTENER_STATE, "main IPC listener")?;
    Ok(PreparedMainIpc {
        incoming,
        password_events,
        #[cfg(target_os = "windows")]
        password_listener,
        listener_guard,
    })
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn run_main_ipc(listeners: PreparedMainIpc) -> ResultType<()> {
    let PreparedMainIpc {
        mut incoming,
        mut password_events,
        #[cfg(target_os = "windows")]
        password_listener,
        listener_guard,
    } = listeners;
    let mut password_first = true;
    let mut transactions = JoinSet::new();
    let shutdown = crate::server::shutdown_token();
    let mut listener_error = None;
    loop {
        tokio::select! {
            biased;
            _ = shutdown.cancelled() => break,
            completed = transactions.join_next(), if !transactions.is_empty() => {
                if let Some(Err(err)) = completed {
                    log::error!("main IPC transaction task failed: {err}");
                }
            }
            event = next_main_ipc_event(
                incoming.next(),
                next_sensitive_main_listener_event(&mut password_events),
                &mut password_first,
            ) => match event {
                MainIpcListenerEvent::Password(event) => {
                    match event {
                        #[cfg(any(target_os = "linux", target_os = "macos"))]
                        SensitiveMainListenerEvent::Accepted(stream) => {
                            let Some(authority) = sensitive_main_ipc_authority(&stream) else {
                                continue;
                            };
                            let Some(permit) = try_acquire_sensitive_main_ipc_transaction_slot(
                                authority.mutation_kind(),
                            ) else {
                                continue;
                            };
                            transactions.spawn(handle_sensitive_main_ipc_transaction(
                                stream,
                                authority,
                                permit,
                            ));
                        }
                        #[cfg(any(target_os = "linux", target_os = "macos"))]
                        SensitiveMainListenerEvent::AcceptFailed(err) => {
                            log::error!("Could not accept main password IPC client: {err}");
                        }
                        #[cfg(target_os = "windows")]
                        SensitiveMainListenerEvent::Request(request) => {
                            let (admission, operation_id, value, response) = request.into_parts();
                            let authority_allowed = current_process_allows_user_owned_permanent_password_write()
                                && !Config::is_disable_change_permanent_password();
                            let (status, worker) = begin_windows_user_owned_password_mutation(
                                admission,
                                operation_id,
                                value,
                                authority_allowed,
                            );
                            let _ = response.send(status);
                            if let Some(worker) = worker {
                                transactions.spawn(async move {
                                    if let Err(err) = worker.await {
                                        log::error!("password mutation worker failed: {err}");
                                    }
                                });
                            }
                        }
                        SensitiveMainListenerEvent::Ended => {
                            listener_error = Some("main password IPC listener ended unexpectedly".to_owned());
                            crate::server::request_graceful_shutdown_after_listener_failure();
                            break;
                        }
                    }
                }
                MainIpcListenerEvent::Main(result) => {
                    let Some(result) = result else {
                        listener_error = Some("main IPC listener ended unexpectedly".to_owned());
                        crate::server::request_graceful_shutdown_after_listener_failure();
                        break;
                    };
                    let stream = match result {
                        Ok(stream) => stream,
                        Err(err) => {
                            log::error!("Could not accept main IPC client: {err}");
                            continue;
                        }
                    };
                    let stream = Connection::new_main(stream);
                    #[cfg(windows)]
                    if !authorize_windows_main_ipc_connection(&stream, "") {
                        continue;
                    }
                    let Some(permit) = try_acquire_main_ipc_transaction_slot(&stream) else { continue; };
                    transactions.spawn(handle_main_ipc_transaction(stream, permit));
                }
            },
        }
    }
    #[cfg(target_os = "windows")]
    if let Some(listener) = password_listener.as_ref() {
        listener.quiesce().await;
    }
    password_mutations().begin_shutdown();
    #[cfg(target_os = "windows")]
    if let Some(password_events) = password_events.as_mut() {
        while let Ok(request) = password_events.try_recv() {
            let (admission, operation_id, value, response) = request.into_parts();
            let status = classify_windows_user_owned_password_during_shutdown(
                admission,
                &operation_id,
                value.as_str(),
            );
            let _ = response.send(status);
        }
    }
    while let Some(result) = transactions.join_next().await {
        if let Err(err) = result {
            log::error!("main IPC transaction did not drain cleanly: {err}");
        }
    }
    password_mutations().drain().await;
    password_mutations().clear_after_transactions_drain();
    drop(listener_guard);
    match listener_error {
        Some(err) => Err(hbb_common::anyhow::anyhow!(err)),
        None => Ok(()),
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn sensitive_main_ipc_authority(stream: &Conn) -> Option<SensitiveMainPasswordAuthority> {
    #[cfg(target_os = "linux")]
    if MainIpcAuthority::for_current_process() == MainIpcAuthority::ServiceOwned {
        return match LinuxServiceOwnedPasswordReplicaReceiver::authenticate(stream) {
            Ok(receiver) => Some(SensitiveMainPasswordAuthority::ServiceOwnedRuntimePrs(receiver)),
            Err(err) => {
                log::warn!("Rejected service-owned main password IPC client: {err}");
                None
            }
        };
    }

    match ensure_user_owned_password_client_is_trusted(stream, password::USER_PASSWORD_IPC_POSTFIX)
    {
        Ok(()) => Some(SensitiveMainPasswordAuthority::UserOwned),
        Err(err) => {
            log::warn!("Rejected user-owned main password IPC client: {err}");
            None
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn handle_sensitive_main_ipc_transaction(
    mut stream: Conn,
    authority: SensitiveMainPasswordAuthority,
    _permit: OwnedSemaphorePermit,
) {
    let deadline = tokio::time::Instant::now()
        + std::time::Duration::from_millis(MAIN_IPC_TRANSACTION_TIMEOUT_MS);
    let request = match password::receive_request_unix(
        &mut stream,
        password::SensitivePayloadKind::Password,
        deadline,
    )
    .await
    {
        Ok(request) => request,
        Err(err) => {
            log::trace!("main password IPC request was rejected: {err}");
            return;
        }
    };
    let operation_id = request.operation_id();
    let value = match request.into_password() {
        Ok(value) => value,
        Err(err) => {
            log::trace!("main password IPC value was rejected: {err}");
            return;
        }
    };
    let (status, worker) = match authority {
        SensitiveMainPasswordAuthority::UserOwned => {
            let authority_allowed = current_process_allows_user_owned_permanent_password_write()
                && !Config::is_disable_change_permanent_password();
            begin_user_owned_password_mutation(
                operation_id.to_string(),
                value,
                authority_allowed,
            )
        }
        #[cfg(target_os = "linux")]
        SensitiveMainPasswordAuthority::ServiceOwnedRuntimePrs(receiver) => {
            match receiver.admit(&stream) {
                Ok(admission) => begin_linux_service_owned_runtime_prs_mutation(
                    admission,
                    operation_id.to_string(),
                    ServiceOwnedRuntimePrsReplica { value },
                ),
                Err(err) => {
                    log::warn!(
                        "Rejected stale Linux service-owned password replica parent: {err}"
                    );
                    (
                        PasswordMutationStatus::Complete(IpcMutationResult::Rejected),
                        None,
                    )
                }
            }
        }
    };
    if let Err(err) = password::send_status_unix(&mut stream, operation_id, status, deadline).await
    {
        log::trace!("main password IPC status could not be returned: {err}");
    }
    if let Some(worker) = worker {
        if let Err(err) = worker.await {
            log::error!("password mutation worker failed: {err}");
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
struct PreparedServiceIpc {
    incoming: IpcListener,
    password_incoming: IpcListener,
    credential_incoming: IpcListener,
    listener_guard: LocalIpcListenerGuard,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn prepare_service_ipc(postfix: &str) -> ResultType<PreparedServiceIpc> {
    if postfix != crate::POSTFIX_SERVICE {
        bail!("unsupported service IPC postfix: {postfix}");
    }
    let incoming = new_listener(postfix).await?;
    let password_incoming = new_listener(password::SERVICE_PASSWORD_IPC_POSTFIX).await?;
    let credential_incoming = new_listener(password::SERVICE_CREDENTIAL_IPC_POSTFIX).await?;
    let listener_guard = LocalIpcListenerGuard::activate(
        &SERVICE_IPC_LISTENER_STATE,
        "protected service IPC listener",
    )?;
    Ok(PreparedServiceIpc {
        incoming,
        password_incoming,
        credential_incoming,
        listener_guard,
    })
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn start_service_ipc(postfix: &str) -> ResultType<()> {
    let listeners = prepare_service_ipc(postfix).await?;
    run_service_ipc(postfix, listeners).await
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn protected_service_ipc_result(listener_error: Option<String>) -> ResultType<()> {
    match listener_error {
        Some(err) => Err(anyhow::anyhow!(err)),
        None => Ok(()),
    }
}

#[cfg(target_os = "linux")]
struct LinuxPasswordAuthorizationRequest {
    coordinator: Arc<LinuxPasswordAdmissionCoordinator>,
    operation_id: String,
    value: SensitivePassword,
    identity: PeerProcessIdentity,
    reply: oneshot::Sender<ResultType<bool>>,
}

#[cfg(target_os = "linux")]
enum LinuxServiceAuthorizationCompletion {
    Service {
        stream: Connection,
        permit: OwnedSemaphorePermit,
        postfix: String,
        authorization: ResultType<()>,
        deadline: std::time::Instant,
    },
    Password {
        stream: Conn,
        permit: OwnedSemaphorePermit,
        identity: ResultType<PeerProcessIdentity>,
        deadline: std::time::Instant,
    },
    Credential {
        stream: Conn,
        permit: OwnedSemaphorePermit,
        requester: ResultType<LinuxServiceOwnedCredentialReplicaRequester>,
        deadline: std::time::Instant,
    },
    PasswordAdmission {
        reply: oneshot::Sender<ResultType<bool>>,
        result: ResultType<bool>,
    },
}

#[cfg(target_os = "linux")]
enum LinuxServiceAuthorizationEvent {
    Completed(Option<Result<LinuxServiceAuthorizationCompletion, tokio::task::JoinError>>),
    PasswordRequest(Option<LinuxPasswordAuthorizationRequest>),
}

#[cfg(target_os = "linux")]
impl LinuxServiceAuthorizationCompletion {
    fn finish(
        self,
        transactions: &mut JoinSet<()>,
        password_authorizations: &mpsc::Sender<LinuxPasswordAuthorizationRequest>,
        stopping: bool,
    ) {
        match self {
            Self::Service {
                stream,
                permit,
                postfix,
                authorization: Ok(()),
                deadline,
            }
                if !stopping && std::time::Instant::now() < deadline => {
                transactions.spawn(async move {
                    let _permit = permit;
                    handle_service_ipc_transaction(stream, &postfix, ()).await;
                });
            }
            Self::Service {
                authorization: Err(err),
                ..
            } => {
                log::warn!("Rejected Linux service IPC peer: {err}");
            }
            Self::Password {
                stream,
                permit,
                identity: Ok(identity),
                deadline,
            }
                if !stopping && std::time::Instant::now() < deadline => {
                transactions.spawn(handle_sensitive_linux_service_ipc_transaction(
                    stream,
                    identity,
                    permit,
                    password_authorizations.clone(),
                    tokio::time::Instant::from_std(deadline),
                ));
            }
            Self::Password { identity: Err(err), .. } => {
                log::warn!("Rejected Linux service password IPC peer: {err}");
            }
            Self::Credential {
                stream,
                permit,
                requester: Ok(requester),
                deadline,
            }
                if !stopping && std::time::Instant::now() < deadline => {
                transactions.spawn(handle_linux_service_credential_snapshot_transaction(
                    stream, requester, permit,
                ));
            }
            Self::Credential { requester: Err(err), .. } => {
                log::warn!("Rejected Linux service credential replica requester: {err}");
            }
            Self::PasswordAdmission { reply, result } => {
                if let Err(result) = reply.send(result) {
                    log::error!("Linux password authorization lost its retained transaction: {result:?}");
                    crate::server::request_graceful_shutdown_after_authority_failure();
                }
            }
            _ => {}
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
enum ServiceIpcAccept {
    Credential(Option<std::io::Result<Conn>>),
    Password(Option<std::io::Result<Conn>>),
    Service(Option<std::io::Result<Conn>>),
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn next_service_ipc_connection(
    credential: &mut IpcListener,
    password: &mut IpcListener,
    service: &mut IpcListener,
    next: &mut usize,
) -> ServiceIpcAccept {
    use std::{
        future::{poll_fn, Future},
        task::Poll,
    };

    let credential = credential.next();
    let password = password.next();
    let service = service.next();
    tokio::pin!(credential, password, service);
    let mut accepts = [credential.as_mut(), password.as_mut(), service.as_mut()];
    // Rotate after each completed accept, including errors. A ready endpoint
    // gets a turn within three admissions even while another queue stays full.
    poll_fn(|cx| {
        for offset in 0..accepts.len() {
            let index = (*next + offset) % accepts.len();
            if let Poll::Ready(result) = accepts[index].as_mut().poll(cx) {
                *next = (index + 1) % accepts.len();
                return Poll::Ready(match index {
                    0 => ServiceIpcAccept::Credential(result),
                    1 => ServiceIpcAccept::Password(result),
                    _ => ServiceIpcAccept::Service(result),
                });
            }
        }
        Poll::Pending
    })
    .await
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn run_service_ipc(postfix: &str, listeners: PreparedServiceIpc) -> ResultType<()> {
    let PreparedServiceIpc {
        mut incoming,
        mut password_incoming,
        mut credential_incoming,
        listener_guard,
    } = listeners;
    let mut next_service_listener = 0;
    let mut transactions = JoinSet::new();
    let shutdown = crate::server::shutdown_token();
    #[cfg(target_os = "linux")]
    let mut authorization_workers = JoinSet::<LinuxServiceAuthorizationCompletion>::new();
    #[cfg(target_os = "linux")]
    let (password_authorizations, mut password_authorization_requests) =
        mpsc::channel::<LinuxPasswordAuthorizationRequest>(SERVICE_PASSWORD_IPC_TRANSACTION_BUDGET);
    let mut listener_error = None;
    loop {
        tokio::select! {
            biased;
            _ = shutdown.cancelled() => break,
            authorization_event = async {
                #[cfg(target_os = "linux")]
                {
                    tokio::select! {
                        biased;
                        completed = authorization_workers.join_next(), if !authorization_workers.is_empty() => {
                            LinuxServiceAuthorizationEvent::Completed(completed)
                        }
                        request = password_authorization_requests.recv() => {
                            LinuxServiceAuthorizationEvent::PasswordRequest(request)
                        }
                    }
                }
                #[cfg(target_os = "macos")]
                std::future::pending::<()>().await
            } => {
                #[cfg(target_os = "linux")]
                match authorization_event {
                    LinuxServiceAuthorizationEvent::Completed(Some(Ok(completed))) => {
                        completed.finish(&mut transactions, &password_authorizations, false);
                    }
                    LinuxServiceAuthorizationEvent::Completed(Some(Err(err))) => {
                        log::error!("Linux service authorization worker failed: {err}");
                        crate::server::request_graceful_shutdown_after_authority_failure();
                    }
                    LinuxServiceAuthorizationEvent::PasswordRequest(Some(request)) => {
                        let shutdown = shutdown.clone();
                        authorization_workers.spawn_blocking(move || {
                            let LinuxPasswordAuthorizationRequest {
                                coordinator,
                                operation_id,
                                value,
                                identity,
                                reply,
                            } = request;
                            let cancelled = || shutdown.is_cancelled() || reply.is_closed();
                            let result = authorize_and_admit_linux_password_request(
                                &coordinator,
                                &operation_id,
                                value.as_str(),
                                &identity,
                                &cancelled,
                            );
                            LinuxServiceAuthorizationCompletion::PasswordAdmission { reply, result }
                        });
                    }
                    _ => {}
                }
            }
            completed = transactions.join_next(), if !transactions.is_empty() => {
                if let Some(Err(err)) = completed {
                    log::error!("protected _service IPC transaction failed: {err}");
                    #[cfg(target_os = "linux")]
                    crate::server::request_graceful_shutdown_after_authority_failure();
                }
            }
            accepted = next_service_ipc_connection(
                &mut credential_incoming, &mut password_incoming, &mut incoming,
                &mut next_service_listener,
            ) => match accepted {
                ServiceIpcAccept::Credential(result) => {
                    #[cfg(target_os = "linux")]
                    {
                        let Some(result) = result else {
                            listener_error = Some("protected service credential IPC listener ended unexpectedly".to_owned());
                            crate::server::request_graceful_shutdown_after_listener_failure();
                            break;
                        };
                        let stream = match result {
                            Ok(stream) => stream,
                            Err(err) => {
                                log::error!("Could not accept protected service credential IPC client: {err}");
                                continue;
                            }
                        };
                        // Any local account can connect. Only root and the account of the desktop
                        // may occupy the budget that the start of the server child depends on.
                        if !ipc_auth::service_scoped_ipc_peer_uid_is_admitted(
                            &stream,
                            password::SERVICE_CREDENTIAL_IPC_POSTFIX,
                        ) {
                            continue;
                        }
                        let Some(permit) = try_acquire_service_credential_ipc_transaction_slot() else {
                            continue;
                        };
                        let shutdown = shutdown.clone();
                        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(SERVICE_IPC_REQUEST_TIMEOUT_MS);
                        authorization_workers.spawn_blocking(move || {
                            let requester = if shutdown.is_cancelled() || std::time::Instant::now() >= deadline {
                                Err(anyhow::anyhow!("Linux credential requester authorization cancelled"))
                            } else {
                                LinuxServiceOwnedCredentialReplicaRequester::authenticate(&stream)
                            };
                            let requester = requester.and_then(|requester| {
                                if shutdown.is_cancelled() || std::time::Instant::now() >= deadline {
                                    bail!("Linux credential requester authorization expired");
                                }
                                Ok(requester)
                            });
                            LinuxServiceAuthorizationCompletion::Credential { stream, permit, requester, deadline }
                        });
                    }
                    #[cfg(target_os = "macos")]
                    {
                        let Some(result) = result else {
                            listener_error = Some("protected macOS service credential IPC listener ended unexpectedly".to_owned());
                            crate::server::request_graceful_shutdown_after_listener_failure();
                            break;
                        };
                        let stream = match result {
                            Ok(stream) => stream,
                            Err(err) => {
                                log::error!("Could not accept protected service credential IPC client: {err}");
                                continue;
                            }
                        };
                        // Any local account can connect. Only root and the console user may occupy
                        // the budget that keeps the server's credential lease alive.
                        if !ipc_auth::service_scoped_ipc_peer_uid_is_admitted(
                            &stream,
                            password::SERVICE_CREDENTIAL_IPC_POSTFIX,
                        ) {
                            continue;
                        }
                        let Some(permit) = try_acquire_service_credential_ipc_transaction_slot() else {
                            continue;
                        };
                        let Some(authorization_permit) =
                            try_acquire_macos_service_credential_ipc_authorization_slot()
                        else {
                            continue;
                        };
                        let authorization =
                            ipc_auth::service_scoped_ipc_authorization_snapshot_from_stream(
                                &stream,
                                password::SERVICE_CREDENTIAL_IPC_POSTFIX,
                            );
                        transactions.spawn(async move {
                            let deadline = tokio::time::Instant::now()
                                + std::time::Duration::from_millis(
                                    SERVICE_IPC_REQUEST_TIMEOUT_MS,
                                );
                            let Some(authorization) =
                                authorize_macos_service_scoped_credential_stream_for_task(
                                    authorization,
                                    authorization_permit,
                                    deadline,
                                )
                                .await
                            else {
                                return;
                            };
                            handle_macos_service_credential_snapshot_transaction(
                                stream,
                                authorization,
                                permit,
                            )
                            .await;
                        });
                    }
                }
                ServiceIpcAccept::Password(result) => {
                    let Some(result) = result else {
                        listener_error = Some("protected service password IPC listener ended unexpectedly".to_owned());
                        crate::server::request_graceful_shutdown_after_listener_failure();
                        break;
                    };
                    let stream = match result {
                        Ok(stream) => stream,
                        Err(err) => {
                            log::error!("Could not accept protected service password IPC client: {err}");
                            continue;
                        }
                    };
                    if !ipc_auth::service_scoped_ipc_peer_uid_is_admitted(
                        &stream,
                        password::SERVICE_PASSWORD_IPC_POSTFIX,
                    ) {
                        continue;
                    }
                    let Some(permit) = try_acquire_service_password_ipc_transaction_slot() else {
                        continue;
                    };
                    #[cfg(target_os = "linux")]
                    {
                        let shutdown = shutdown.clone();
                        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(SERVICE_IPC_REQUEST_TIMEOUT_MS);
                        authorization_workers.spawn_blocking(move || {
                            let cancelled = || shutdown.is_cancelled();
                            let mut lookup = hbb_common::platform::linux::LoginctlLookup::new(deadline, &cancelled);
                            let identity = lookup.check_pending().map_err(anyhow::Error::from)
                                .and_then(|_| authenticate_linux_service_owned_password_requester(&stream, &mut lookup))
                                .and_then(|identity| {
                                    lookup.check_pending()?;
                                    Ok(identity)
                                });
                            LinuxServiceAuthorizationCompletion::Password { stream, permit, identity, deadline }
                        });
                    }
                    #[cfg(target_os = "macos")]
                    {
                        let Some(authorization_permit) = try_acquire_macos_service_password_ipc_authorization_slot() else { continue; };
                        let authorization =
                            ipc_auth::service_scoped_ipc_authorization_snapshot_from_stream(
                                &stream,
                                password::SERVICE_PASSWORD_IPC_POSTFIX,
                            );
                        transactions.spawn(async move {
                            let deadline = tokio::time::Instant::now()
                                + std::time::Duration::from_millis(SERVICE_IPC_REQUEST_TIMEOUT_MS);
                            let Some(requester) = authenticate_macos_service_owned_password_requester_for_task(
                                authorization,
                                authorization_permit,
                                deadline,
                            )
                            .await else { return; };
                            handle_sensitive_macos_service_ipc_transaction(
                                stream,
                                requester,
                                permit,
                                deadline,
                            )
                            .await;
                        });
                    }
                }
                ServiceIpcAccept::Service(result) => {
                    let Some(result) = result else {
                        listener_error = Some("protected _service IPC listener ended unexpectedly".to_owned());
                        crate::server::request_graceful_shutdown_after_listener_failure();
                        break;
                    };
                    let stream = match result {
                        Ok(stream) => stream,
                        Err(err) => {
                            log::error!("Could not accept protected _service IPC client: {err}");
                            continue;
                        }
                    };
                    if !ipc_auth::service_scoped_ipc_peer_uid_is_admitted(&stream, postfix) {
                        continue;
                    }
                    let stream = Connection::new_protected_service(stream);
                    let Some(permit) = try_acquire_service_ipc_transaction_slot() else {
                        continue;
                    };
                    #[cfg(target_os = "linux")]
                    {
                        let shutdown = shutdown.clone();
                        let postfix = postfix.to_owned();
                        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(SERVICE_IPC_REQUEST_TIMEOUT_MS);
                        authorization_workers.spawn_blocking(move || {
                            let cancelled = || shutdown.is_cancelled();
                            let mut lookup = hbb_common::platform::linux::LoginctlLookup::new(deadline, &cancelled);
                            let authorization = (|| {
                                lookup.check_pending()?;
                                if !ipc_auth::authorize_linux_service_connection(&stream, &postfix, &mut lookup) {
                                    bail!("Linux service requester authority was not proved");
                                }
                                lookup.check_pending()?;
                                Ok(())
                            })();
                            LinuxServiceAuthorizationCompletion::Service { stream, permit, postfix, authorization, deadline }
                        });
                    }
                    #[cfg(target_os = "macos")]
                    {
                        let Some(authorization_permit) = try_acquire_macos_service_ipc_authorization_slot() else { continue; };
                        let authorization = ipc_auth::service_scoped_ipc_authorization_snapshot(
                            &stream,
                            postfix,
                        );
                        let postfix = postfix.to_owned();
                        transactions.spawn(async move {
                            let _permit = permit;
                            let deadline = tokio::time::Instant::now()
                                + std::time::Duration::from_millis(SERVICE_IPC_REQUEST_TIMEOUT_MS);
                            let Some(authorization) = authorize_macos_service_scoped_ipc_connection_for_task(
                                authorization, authorization_permit, deadline,
                            ).await else { return; };
                            handle_service_ipc_transaction(stream, &postfix, authorization).await;
                        });
                    }
                }
            },
        }
    }
    #[cfg(target_os = "macos")]
    password_mutations().begin_shutdown();
    #[cfg(target_os = "linux")]
    {
        linux_password_admissions().begin_shutdown();
        password_authorization_requests.close();
        while password_authorization_requests.try_recv().is_ok() {}
        while let Some(result) = authorization_workers.join_next().await {
            match result {
                Ok(completed) => completed.finish(&mut transactions, &password_authorizations, true),
                Err(err) => log::error!("Linux service authorization worker did not drain cleanly: {err}"),
            }
        }
    }
    while let Some(result) = transactions.join_next().await {
        if let Err(err) = result {
            log::error!("protected _service IPC transaction did not drain cleanly: {err}");
        }
    }
    #[cfg(target_os = "macos")]
    {
        password_mutations().drain().await;
        password_mutations().clear_after_transactions_drain();
    }
    #[cfg(target_os = "linux")]
    linux_password_admissions().clear_after_transactions_drain();
    drop(listener_guard);
    protected_service_ipc_result(listener_error)
}

#[cfg(target_os = "linux")]
async fn handle_sensitive_linux_service_ipc_transaction(
    mut stream: Conn,
    identity: PeerProcessIdentity,
    _permit: OwnedSemaphorePermit,
    password_authorizations: mpsc::Sender<LinuxPasswordAuthorizationRequest>,
    request_deadline: tokio::time::Instant,
) {
    if tokio::time::Instant::now() >= request_deadline {
        return;
    }
    let request = match password::receive_request_unix(
        &mut stream,
        password::SensitivePayloadKind::Password,
        request_deadline,
    )
    .await
    {
        Ok(request) => request,
        Err(err) => {
            log::trace!("Linux service password IPC request was rejected: {err}");
            return;
        }
    };
    let operation_id = request.operation_id();
    let value = match request.into_password() {
        Ok(value) => value,
        Err(err) => {
            log::trace!("Linux service password IPC value was rejected: {err}");
            return;
        }
    };
    let status = execute_linux_service_owned_unattended_password_request(
        operation_id.to_string(),
        value,
        identity,
        &password_authorizations,
    )
    .await;
    let response_deadline = tokio::time::Instant::now()
        + std::time::Duration::from_millis(SERVICE_IPC_REQUEST_TIMEOUT_MS);
    if let Err(err) =
        password::send_status_unix(&mut stream, operation_id, status, response_deadline).await
    {
        log::trace!("Linux service password status could not be returned: {err}");
    }
}

#[cfg(target_os = "linux")]
async fn handle_linux_service_credential_snapshot_transaction(
    mut stream: Conn,
    requester: LinuxServiceOwnedCredentialReplicaRequester,
    _permit: OwnedSemaphorePermit,
) {
    let deadline = tokio::time::Instant::now()
        + std::time::Duration::from_millis(SERVICE_IPC_REQUEST_TIMEOUT_MS);
    let operation_id =
        match password::receive_credential_snapshot_request_unix(&mut stream, deadline).await {
            Ok(operation_id) => operation_id,
            Err(err) => {
                log::trace!("Linux service credential snapshot request was rejected: {err}");
                return;
            }
        };
    let admission = match requester.admit(&stream, operation_id) {
        Ok(admission) => admission,
        Err(err) => {
            log::warn!("Rejected stale Linux service credential replica requester: {err}");
            return;
        }
    };
    if let Err(err) = admission.respond(&mut stream, deadline).await {
        log::trace!("Linux service credential snapshot could not be returned: {err}");
    }
}

#[cfg(target_os = "macos")]
async fn handle_macos_service_credential_snapshot_transaction(
    mut stream: Conn,
    authorization: ipc_auth::ServiceScopedIpcAuthorization,
    _permit: OwnedSemaphorePermit,
) {
    let deadline = tokio::time::Instant::now()
        + std::time::Duration::from_millis(SERVICE_IPC_REQUEST_TIMEOUT_MS);
    let operation_id =
        match password::receive_credential_snapshot_request_unix(&mut stream, deadline).await {
            Ok(operation_id) => operation_id,
            Err(err) => {
                log::trace!("macOS service credential snapshot request was rejected: {err}");
                return;
            }
        };
    let Some(requester) =
        authenticate_macos_service_owned_credential_requester(authorization, deadline).await
    else {
        log::warn!("Rejected macOS service credential snapshot requester");
        return;
    };
    let admission = match requester.admit(&stream, operation_id) {
        Ok(admission) => admission,
        Err(err) => {
            log::warn!("Rejected stale macOS service credential replica requester: {err}");
            return;
        }
    };
    if let Err(err) = admission.respond(&mut stream, deadline).await {
        log::trace!("macOS service credential snapshot could not be returned: {err}");
    }
}

#[cfg(target_os = "macos")]
async fn handle_sensitive_macos_service_ipc_transaction(
    mut stream: Conn,
    requester: MacosServiceOwnedPasswordRequester,
    _permit: OwnedSemaphorePermit,
    deadline: tokio::time::Instant,
) {
    let request = match password::receive_request_unix(
        &mut stream,
        password::SensitivePayloadKind::PasswordWithAuthorization,
        deadline,
    )
    .await
    {
        Ok(request) => request,
        Err(err) => {
            log::trace!("macOS service password IPC request was rejected: {err}");
            return;
        }
    };
    let operation_id = request.operation_id();
    let Some(_authorization_slot) = try_acquire_macos_service_password_ipc_authorization_slot()
    else {
        return;
    };
    let (request, admission) = match run_bounded_macos_security_proof(
        deadline,
        "macos-password-capability-proof",
        move || {
            let admission =
                grant_macos_service_owned_password_admission(requester, request.authorization());
            Ok((request, admission))
        },
    )
    .await
    {
        Ok(result) => result,
        Err(err) => {
            log::warn!("macOS password authorization capability proof failed: {err}");
            return;
        }
    };
    let value = match request.into_password() {
        Ok(value) => value,
        Err(err) => {
            log::trace!("macOS service password IPC value was rejected: {err}");
            return;
        }
    };
    let status = match admission
        .and_then(|admission| admission.prepare_mutation(&stream, operation_id.to_string(), value))
    {
        Some(MacosServiceOwnedPasswordPreparation::Prepared(mutation)) => {
            handle_macos_service_owned_unattended_password_request(mutation).await
        }
        Some(MacosServiceOwnedPasswordPreparation::Status {
            operation_id,
            status,
        }) => resolve_macos_service_owned_unattended_password_status(operation_id, status).await,
        None => PasswordMutationStatus::Complete(IpcMutationResult::Rejected),
    };
    if status == PasswordMutationStatus::Complete(IpcMutationResult::Applied) {
        // The change is durable. It has taken effect once no server can still hold the former
        // password, so that is when it is reported.
        credential_replica::superseded_replicas_expired().await;
    }
    let deadline = tokio::time::Instant::now()
        + std::time::Duration::from_millis(SERVICE_IPC_REQUEST_TIMEOUT_MS);
    if let Err(err) = password::send_status_unix(&mut stream, operation_id, status, deadline).await
    {
        log::trace!("macOS service password status could not be returned: {err}");
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn handle_main_ipc_transaction(mut stream: Connection, _permit: OwnedSemaphorePermit) {
    let request = stream
        .next_main_timeout(MAIN_IPC_TRANSACTION_TIMEOUT_MS)
        .await;
    let request = match request {
        Ok(Some(request)) => request,
        Ok(None) => {
            log::warn!("Rejected malformed main IPC request");
            return;
        }
        Err(err) => {
            log::trace!("main IPC request ended before its bounded frame: {err}");
            return;
        }
    };
    let response = handle_main_ipc_request(request, &stream).await;
    write_response_with_deadline(&mut stream, &response, "main IPC").await;
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn begin_user_owned_password_mutation(
    operation_id: String,
    value: MainPasswordMutationValue,
    authority_allowed: bool,
) -> (
    PasswordMutationStatus,
    Option<tokio::task::JoinHandle<IpcMutationResult>>,
) {
    let kind = PasswordMutationKind::UserOwned;
    let admission_allowed =
        authority_allowed && value.as_str().len() <= UNATTENDED_PASSWORD_MAX_BYTES;
    let preparation = password_mutations().prepare_if_allowed(
        &operation_id,
        kind,
        value.as_str(),
        admission_allowed,
    );
    if !preparation.owns_preparation {
        return (preparation.status, None);
    }

    let Some(permit) = try_acquire_main_ipc_blocking_mutation_slot() else {
        if !password_mutations().fail_admitted(&operation_id, kind, value.as_str()) {
            log::error!("password mutation capacity failure could not be finalized");
        }
        return (
            PasswordMutationStatus::Complete(IpcMutationResult::InternalFailure),
            None,
        );
    };
    if !password_mutations().acknowledge(&operation_id, kind, value.as_str()) {
        log::error!("password mutation preparation could not be acknowledged");
        if !password_mutations().fail_admitted(&operation_id, kind, value.as_str()) {
            log::error!("password mutation acknowledgement failure could not be finalized");
        }
        return (
            PasswordMutationStatus::Complete(IpcMutationResult::InternalFailure),
            None,
        );
    }
    let worker = spawn_password_mutation(operation_id.clone(), value, kind, permit);
    (PasswordMutationStatus::Prepared, Some(worker))
}

#[cfg(target_os = "linux")]
fn begin_linux_service_owned_runtime_prs_mutation(
    admission: LinuxServiceOwnedRuntimePrsAdmission,
    operation_id: String,
    replica: ServiceOwnedRuntimePrsReplica,
) -> (
    PasswordMutationStatus,
    Option<tokio::task::JoinHandle<IpcMutationResult>>,
) {
    let kind = PasswordMutationKind::ServiceOwned;
    let preparation = password_mutations().prepare_linux_service_owned_runtime_prs(
        admission,
        &operation_id,
        &replica,
    );
    if !preparation.owns_preparation {
        return (preparation.status, None);
    }

    let value = replica.as_sensitive_password().as_str();
    let Some(permit) = try_acquire_main_ipc_blocking_mutation_slot() else {
        if !password_mutations().fail_admitted(&operation_id, kind, value) {
            log::error!("service-owned runtime PRS capacity failure could not be finalized");
        }
        return (
            PasswordMutationStatus::Complete(IpcMutationResult::InternalFailure),
            None,
        );
    };
    if !password_mutations().acknowledge(&operation_id, kind, value) {
        log::error!("service-owned runtime PRS preparation could not be acknowledged");
        if !password_mutations().fail_admitted(&operation_id, kind, value) {
            log::error!(
                "service-owned runtime PRS acknowledgement failure could not be finalized"
            );
        }
        return (
            PasswordMutationStatus::Complete(IpcMutationResult::InternalFailure),
            None,
        );
    }
    let worker =
        spawn_linux_service_owned_runtime_prs_mutation(operation_id.clone(), replica, permit);
    (PasswordMutationStatus::Prepared, Some(worker))
}

#[cfg(target_os = "windows")]
fn begin_windows_user_owned_password_mutation(
    _admission: WindowsUserOwnedPasswordAdmission,
    operation_id: String,
    value: MainPasswordMutationValue,
    authority_allowed: bool,
) -> (
    PasswordMutationStatus,
    Option<tokio::task::JoinHandle<IpcMutationResult>>,
) {
    begin_user_owned_password_mutation(operation_id, value, authority_allowed)
}

#[cfg(target_os = "windows")]
fn classify_windows_user_owned_password_during_shutdown(
    _admission: WindowsUserOwnedPasswordAdmission,
    operation_id: &str,
    value: &str,
) -> PasswordMutationStatus {
    password_mutations().classify_during_shutdown(
        operation_id,
        PasswordMutationKind::UserOwned,
        value,
    )
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn handle_main_ipc_request(request: MainIpcRequest, stream: &Connection) -> MainIpcResponse {
    match request {
        MainIpcRequest::StatusSnapshot => {
            #[cfg(target_os = "windows")]
            let file_transfer_enabled = {
                use hbb_common::rendezvous_proto::control_permissions::Permission;
                Some(
                    crate::server::get_control_permission_state(Permission::file, false)
                        .unwrap_or_else(|| {
                            crate::server::Connection::is_permission_enabled_locally(
                                config::keys::OPTION_ENABLE_FILE_TRANSFER,
                            )
                        }),
                )
            };
            #[cfg(not(target_os = "windows"))]
            let file_transfer_enabled = None;
            #[cfg(target_os = "linux")]
            if is_service_owned_server_process() {
                if let Err(err) = recording_policy::refresh_for_server().await {
                    log::warn!("Main IPC recording policy is unavailable: {err}");
                    return MainIpcResponse::RequestFailed(IpcMutationResult::InternalFailure);
                }
            }
            let options = match MainStatusOptions::from_config() {
                Ok(options) => options,
                Err(err) => {
                    log::error!("main IPC status options are invalid: {err}");
                    return MainIpcResponse::RequestFailed(IpcMutationResult::InternalFailure);
                }
            };
            MainIpcResponse::StatusSnapshot(MainStatusSnapshot {
                options,
                file_transfer_enabled,
                incoming_recording: crate::server::incoming_recording::snapshot(),
            })
        }
        MainIpcRequest::ReadinessSnapshot => {
            MainIpcResponse::ReadinessSnapshot(MainReadinessSnapshot {
                permanent_password_set: permanent_password_is_set_for_current_process().await,
                user_owned_permanent_password_writable:
                    current_process_allows_user_owned_permanent_password_write()
                        && !Config::is_disable_change_permanent_password(),
                direct_listener_bound: crate::direct_service::is_direct_listener_bound(),
            })
        }
        MainIpcRequest::Config(key) => {
            let value = match key {
                MainConfigKey::PermanentPasswordSet {} => Some(
                    if permanent_password_is_set_for_current_process().await {
                        "Y"
                    } else {
                        "N"
                    }
                    .to_owned(),
                ),
                MainConfigKey::UserOwnedPermanentPasswordWritable {} => Some(
                    if current_process_allows_user_owned_permanent_password_write()
                        && !Config::is_disable_change_permanent_password()
                    {
                        "Y"
                    } else {
                        "N"
                    }
                    .to_owned(),
                ),
                MainConfigKey::HideConnectionManager {} => {
                    if crate::common::is_custom_client() {
                        Some(hbb_common::password_security::hide_cm().to_string())
                    } else {
                        None
                    }
                }
                MainConfigKey::VoiceCallInput {} => {
                    crate::audio_service::get_voice_call_input_device()
                }
                MainConfigKey::DirectListenerBound {} => {
                    Some(crate::direct_service::is_direct_listener_bound().to_string())
                }
            };
            if value
                .as_ref()
                .is_some_and(|value| value.len() > MAIN_IPC_MAX_CONFIG_VALUE_BYTES)
            {
                log::error!("main IPC config value exceeds its protocol limit");
                return MainIpcResponse::RequestFailed(IpcMutationResult::InternalFailure);
            }
            MainIpcResponse::Config { key, value }
        }
        MainIpcRequest::SetVoiceCallInput(value) => {
            if value.len() > MAIN_IPC_MAX_OPTION_VALUE_BYTES {
                return MainIpcResponse::VoiceCallInputSet(IpcMutationResult::Rejected);
            }
            let Some(permit) = try_acquire_main_ipc_blocking_mutation_slot() else {
                return MainIpcResponse::VoiceCallInputSet(IpcMutationResult::InternalFailure);
            };
            let applied = match tokio::task::spawn_blocking(move || {
                let _permit = permit;
                crate::audio_service::set_voice_call_input_device(value);
            })
            .await
            {
                Ok(()) => IpcMutationResult::Applied,
                Err(err) => {
                    log::error!("voice-call input mutation worker failed: {err}");
                    IpcMutationResult::InternalFailure
                }
            };
            MainIpcResponse::VoiceCallInputSet(applied)
        }
        MainIpcRequest::PasswordMutationStatus { operation_id } => {
            let kind = if MainIpcAuthority::for_current_process() == MainIpcAuthority::ServiceOwned
            {
                PasswordMutationKind::ServiceOwned
            } else {
                PasswordMutationKind::UserOwned
            };
            MainIpcResponse::PasswordMutation(password_mutations().status(&operation_id, kind))
        }
        MainIpcRequest::SetOption(value) => {
            if !MainIpcAuthority::for_current_process().allows_main_channel_option_write(value.key)
            {
                return MainIpcResponse::OptionSet {
                    result: IpcMutationResult::Rejected,
                    effective: None,
                };
            }
            let value = match value.validate() {
                Ok(value) => value,
                Err(err) => {
                    log::warn!("Rejected invalid main IPC option write: {err}");
                    return MainIpcResponse::OptionSet {
                        result: IpcMutationResult::Rejected,
                        effective: None,
                    };
                }
            };
            let Some(permit) = try_acquire_main_ipc_blocking_mutation_slot() else {
                return MainIpcResponse::OptionSet {
                    result: IpcMutationResult::InternalFailure,
                    effective: None,
                };
            };
            let applied = tokio::task::spawn_blocking(move || -> ResultType<MainStatusOption> {
                let _permit = permit;
                let _restart = CheckIfRestart::new();
                let key = value.key;
                let key_name = key.as_str().to_owned();
                Config::set_option(key_name.clone(), value.value)?;
                Ok(MainStatusOption {
                    key,
                    value: Config::get_option(&key_name),
                })
            })
            .await;
            match applied {
                Ok(Ok(effective)) => MainIpcResponse::OptionSet {
                    result: IpcMutationResult::Applied,
                    effective: Some(effective),
                },
                Ok(Err(err)) => {
                    log::error!("option persistence failed: {err}");
                    MainIpcResponse::OptionSet {
                        result: IpcMutationResult::InternalFailure,
                        effective: None,
                    }
                }
                Err(err) => {
                    log::error!("option mutation worker failed: {err}");
                    MainIpcResponse::OptionSet {
                        result: IpcMutationResult::InternalFailure,
                        effective: None,
                    }
                }
            }
        }
        MainIpcRequest::ValidateCmConnection {
            id,
            conn_type,
            cm_auth_token,
        } => {
            if id <= 0
                || cm_auth_token.is_empty()
                || cm_auth_token.len() > MAIN_IPC_MAX_AUTH_TOKEN_BYTES
            {
                return MainIpcResponse::CmConnectionValidation(CmConnectionAuthority::default());
            }
            MainIpcResponse::CmConnectionValidation(
                crate::server::validate_cm_connection_authority(id, conn_type, &cm_auth_token),
            )
        }
        #[cfg(target_os = "linux")]
        MainIpcRequest::ValidatePulseAudioStart { token } => {
            let valid = !token.is_empty()
                && token.len() <= MAIN_IPC_MAX_AUTH_TOKEN_BYTES
                && ipc_auth::linux_kernel_peer_process_identity(stream, "")
                    .map(|peer| crate::audio_service::validate_pa_capture_authority(&token, &peer))
                    .unwrap_or(false);
            MainIpcResponse::PulseAudioStartValidation(valid)
        }
        #[cfg(target_os = "windows")]
        MainIpcRequest::CpuUsage => {
            MainIpcResponse::CpuUsage(hbb_common::platform::windows::cpu_uage_one_minute())
        }
        #[cfg(target_os = "windows")]
        MainIpcRequest::ControlledSessionCount => {
            MainIpcResponse::ControlledSessionCount(crate::Connection::keyed_connections())
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn handle_service_ipc_transaction(
    mut stream: Connection,
    postfix: &str,
    authorization: ServiceIpcRequesterAuthorization,
) {
    match stream
        .next_service_request_timeout(SERVICE_IPC_REQUEST_TIMEOUT_MS)
        .await
    {
        Err(err) => log::trace!(
            "protected _service IPC request closed before a bounded request frame: {err}"
        ),
        Ok(Some(request)) => handle_service_request(request, &mut stream, authorization).await,
        Ok(None) => log::warn!(
            "Rejected malformed data on protected _service IPC channel: postfix={}, peer_uid={:?}",
            postfix,
            stream.peer_uid()
        ),
    }
}

#[cfg(target_os = "windows")]
struct PreparedWindowsServiceMainIpc {
    credential_incoming: IpcListener,
    control_incoming: IpcListener,
    listener_guard: LocalIpcListenerGuard,
}

#[cfg(target_os = "windows")]
async fn prepare_windows_service_main_ipc() -> ResultType<PreparedWindowsServiceMainIpc> {
    if !is_service_owned_server_process() || !crate::platform::is_root() {
        bail!("Windows service-main IPC requires the service-owned LocalSystem server role");
    }
    let credential_incoming = new_listener(WINDOWS_SERVICE_CREDENTIAL_IPC_POSTFIX).await?;
    let control_incoming = new_listener(WINDOWS_SERVICE_MAIN_CONTROL_IPC_POSTFIX).await?;
    let listener_guard = LocalIpcListenerGuard::activate(
        &WINDOWS_SERVICE_MAIN_LISTENER_STATE,
        "Windows service-main listeners",
    )?;
    Ok(PreparedWindowsServiceMainIpc {
        credential_incoming,
        control_incoming,
        listener_guard,
    })
}

#[cfg(target_os = "windows")]
enum WindowsServiceMainIpcEvent {
    Shutdown,
    Completed(Option<Result<(), tokio::task::JoinError>>),
    Control(Option<std::io::Result<Conn>>),
    Credential(Option<std::io::Result<Conn>>),
}

#[cfg(target_os = "windows")]
async fn next_windows_service_main_ipc_event(
    shutdown: impl std::future::Future<Output = ()>,
    completed: impl std::future::Future<Output = Option<Result<(), tokio::task::JoinError>>>,
    control: impl std::future::Future<Output = Option<std::io::Result<Conn>>>,
    credential: impl std::future::Future<Output = Option<std::io::Result<Conn>>>,
    control_first: &mut bool,
) -> WindowsServiceMainIpcEvent {
    use std::{
        future::{poll_fn, Future},
        task::Poll,
    };

    tokio::pin!(control, credential);
    tokio::select! {
        biased;
        _ = shutdown => WindowsServiceMainIpcEvent::Shutdown,
        result = completed => WindowsServiceMainIpcEvent::Completed(result),
        event = poll_fn(|cx| {
            // Join completed work before admitting more. Alternate ready
            // endpoints; cancelling a pending wait preserves its turn.
            for poll_control in [*control_first, !*control_first] {
                let event = if poll_control {
                    control.as_mut().poll(cx).map(WindowsServiceMainIpcEvent::Control)
                } else {
                    credential.as_mut().poll(cx).map(WindowsServiceMainIpcEvent::Credential)
                };
                if event.is_ready() {
                    *control_first = !poll_control;
                    return event;
                }
            }
            Poll::Pending
        }) => event,
    }
}

#[cfg(target_os = "windows")]
async fn run_windows_service_main_ipc(listeners: PreparedWindowsServiceMainIpc) -> ResultType<()> {
    let PreparedWindowsServiceMainIpc {
        mut credential_incoming,
        mut control_incoming,
        listener_guard,
    } = listeners;
    let mut transactions = JoinSet::new();
    let shutdown = crate::server::shutdown_token();
    let mut listener_error = None;
    let mut control_first = true;
    loop {
        match next_windows_service_main_ipc_event(
            shutdown.cancelled(),
            async {
                if transactions.is_empty() {
                    std::future::pending().await
                } else {
                    transactions.join_next().await
                }
            },
            control_incoming.next(),
            credential_incoming.next(),
            &mut control_first,
        ).await {
            WindowsServiceMainIpcEvent::Shutdown => break,
            WindowsServiceMainIpcEvent::Control(result) => {
                let Some(result) = result else {
                    listener_error = Some("Windows service-main control IPC listener ended unexpectedly".to_owned());
                    crate::server::request_graceful_shutdown_after_listener_failure();
                    break;
                };
                let stream = match result {
                    Ok(stream) => stream,
                    Err(err) => {
                        log::error!("Could not accept Windows service-main IPC client: {err}");
                        continue;
                    }
                };
                let stream = Connection::new_protected_service(stream);
                let Some(requester) = authorize_windows_service_control_requester(&stream) else {
                    continue;
                };
                let Some(permit) = try_acquire_windows_service_control_transaction_slot() else {
                    log::debug!("Rejected Windows service-main control connection because work is at capacity");
                    continue;
                };
                transactions.spawn(handle_windows_service_control_transaction(stream, requester, permit));
            }
            WindowsServiceMainIpcEvent::Completed(completed) => {
                if let Some(Err(err)) = completed {
                    log::error!("Windows service-main transaction task failed: {err}");
                }
            }
            WindowsServiceMainIpcEvent::Credential(result) => {
                let Some(result) = result else {
                    listener_error = Some("Windows service credential IPC listener ended unexpectedly".to_owned());
                    crate::server::request_graceful_shutdown_after_listener_failure();
                    break;
                };
                let stream = match result {
                    Ok(stream) => stream,
                    Err(err) => {
                        log::error!("Could not accept Windows service-main control IPC client: {err}");
                        continue;
                    }
                };
                let stream = Connection::new_protected_service(stream);
                let Some(requester) = authorize_windows_service_credential_requester(&stream) else {
                    continue;
                };
                let Some(permit) = try_acquire_windows_service_credential_transaction_slot() else {
                    log::debug!("Rejected Windows service credential connection because work is at capacity");
                    continue;
                };
                transactions.spawn(handle_windows_service_credential_transaction(stream, requester, permit));
            }
        }
    }
    let drain = async {
        while let Some(result) = transactions.join_next().await {
            if let Err(err) = result {
                log::error!("Windows service-main transaction did not drain cleanly: {err}");
            }
        }
    };
    if tokio::time::timeout(
        std::time::Duration::from_millis(WINDOWS_SERVICE_MAIN_TRANSACTION_DRAIN_TIMEOUT_MS),
        drain,
    )
    .await
    .is_err()
    {
        log::error!("Windows service-main transactions exceeded their shutdown deadline");
        transactions.abort_all();
        while transactions.join_next().await.is_some() {}
    }
    drop(listener_guard);
    match listener_error {
        Some(err) => Err(hbb_common::anyhow::anyhow!(err)),
        None => Ok(()),
    }
}

#[cfg(target_os = "windows")]
async fn handle_windows_service_credential_transaction(
    mut stream: Connection,
    requester: WindowsServiceCredentialRequester,
    _permit: OwnedSemaphorePermit,
) {
    let request = match stream
        .next_windows_service_credential_request_timeout(SERVICE_IPC_REQUEST_TIMEOUT_MS)
        .await
    {
        Ok(Some(request)) => request,
        Ok(None) => {
            log::warn!("Rejected malformed Windows service credential IPC request");
            return;
        }
        Err(err) => {
            log::trace!("Windows service credential IPC request timed out: {err}");
            return;
        }
    };
    match request {
        WindowsServiceCredentialRequest::QuiesceCredentialReplica { transition_id } => {
            let response = if !password_mutation_id_is_valid(&transition_id) {
                WindowsServiceCredentialResponse::Rejected
            } else {
                match requester.quiesce_replica(&stream, &transition_id) {
                    Ok(state) => WindowsServiceCredentialResponse::State(state),
                    Err(err) => {
                        log::warn!("Rejected Windows credential replica quiesce: {err}");
                        WindowsServiceCredentialResponse::Rejected
                    }
                }
            };
            write_windows_service_credential_response_with_deadline(
                &mut stream,
                &response,
                "Windows credential replica quiesce",
            )
            .await;
        }
        WindowsServiceCredentialRequest::ApplyCredentialReplica {
            transition_id,
            storage,
            salt,
            replica_tag,
        } => {
            let response = if !password_mutation_id_is_valid(&transition_id)
                || storage.len() > WINDOWS_CREDENTIAL_SNAPSHOT_COMPONENT_MAX_BYTES
                || salt.len() > WINDOWS_CREDENTIAL_SNAPSHOT_COMPONENT_MAX_BYTES
            {
                WindowsServiceCredentialResponse::Rejected
            } else {
                match requester.apply_replica(&stream, &transition_id, &storage, &salt, replica_tag)
                {
                    Ok(state) => WindowsServiceCredentialResponse::State(state),
                    Err(err) => {
                        log::warn!("Rejected Windows credential replica apply: {err}");
                        WindowsServiceCredentialResponse::Rejected
                    }
                }
            };
            write_windows_service_credential_response_with_deadline(
                &mut stream,
                &response,
                "Windows credential replica apply",
            )
            .await;
        }
        WindowsServiceCredentialRequest::QueryCredentialReplica => {
            let response = match requester.query_replica(&stream) {
                Ok(state) => WindowsServiceCredentialResponse::State(state),
                Err(err) => {
                    log::warn!("Rejected Windows credential replica query: {err}");
                    WindowsServiceCredentialResponse::Rejected
                }
            };
            write_windows_service_credential_response_with_deadline(
                &mut stream,
                &response,
                "Windows credential replica query",
            )
            .await;
        }
        WindowsServiceCredentialRequest::ResumeCredentialReplica { transition_id } => {
            let response = if !password_mutation_id_is_valid(&transition_id) {
                WindowsServiceCredentialResponse::Rejected
            } else {
                match requester.resume_replica(&stream, &transition_id) {
                    Ok(state) => WindowsServiceCredentialResponse::State(state),
                    Err(err) => {
                        log::warn!("Rejected Windows credential replica resume: {err}");
                        WindowsServiceCredentialResponse::Rejected
                    }
                }
            };
            write_windows_service_credential_response_with_deadline(
                &mut stream,
                &response,
                "Windows credential replica resume",
            )
            .await;
        }
    }
}

#[cfg(target_os = "windows")]
async fn handle_windows_service_control_transaction(
    mut stream: Connection,
    requester: WindowsServiceControlRequester,
    _permit: OwnedSemaphorePermit,
) {
    let request = match stream
        .next_windows_service_control_request_timeout(SERVICE_IPC_REQUEST_TIMEOUT_MS)
        .await
    {
        Ok(Some(request)) => request,
        Ok(None) => {
            log::warn!("Rejected malformed Windows service-main control IPC request");
            return;
        }
        Err(err) => {
            log::trace!("Windows service-main control IPC request timed out: {err}");
            return;
        }
    };
    match request {
        WindowsServiceControlRequest::PortForwardSessionCount => {
            let count = match requester.count_port_forward_sessions(&stream) {
                Ok(count) => count,
                Err(err) => {
                    log::warn!("Rejected Windows service-main session count: {err}");
                    return;
                }
            };
            let response = WindowsServiceControlResponse::PortForwardSessionCount(count);
            write_windows_service_control_response_with_deadline(
                &mut stream,
                &response,
                "Windows service-main session count",
            )
            .await;
        }
        WindowsServiceControlRequest::Shutdown => {
            let requester = match requester.prepare_shutdown(&stream) {
                Ok(requester) => requester,
                Err(err) => {
                    log::warn!("Rejected Windows service-main shutdown: {err}");
                    return;
                }
            };
            let response = WindowsServiceControlResponse::ShutdownAccepted;
            if !write_windows_service_control_response_with_deadline(
                &mut stream,
                &response,
                "Windows service-main shutdown acknowledgement",
            )
            .await
            {
                return;
            }
            if let Err(err) = requester.commit(&stream) {
                log::warn!("Rejected Windows service-main shutdown at commit: {err}");
            }
        }
    }
}

pub struct IpcListener {
    #[cfg(windows)]
    incoming: crate::platform::windows::WindowsIpcListener,
    #[cfg(not(windows))]
    incoming: Incoming,
    retry_after: Option<tokio::time::Instant>,
}

impl IpcListener {
    pub async fn next(&mut self) -> Option<std::io::Result<Conn>> {
        if let Some(retry_after) = self.retry_after {
            tokio::time::sleep_until(retry_after).await;
        }
        #[cfg(windows)]
        let result = Some(self.incoming.next().await);
        #[cfg(not(windows))]
        let result = self.incoming.next().await;
        // Preserve the deadline across select cancellation. Persistent accept
        // errors must not spin, and another listener must remain independently ready.
        self.retry_after = if matches!(result, Some(Err(_))) {
            Some(tokio::time::Instant::now() + std::time::Duration::from_millis(100))
        } else {
            None
        };
        result
    }
}

#[cfg(windows)]
pub async fn new_listener(postfix: &str) -> ResultType<IpcListener> {
    match crate::platform::windows::WindowsIpcListener::bind(postfix) {
        Ok(incoming) => {
            log::info!("Started ipc{postfix} server");
            Ok(IpcListener {
                incoming,
                retry_after: None,
            })
        }
        Err(err) => {
            log::error!("Failed to start ipc{postfix} server: {err}");
            Err(err)
        }
    }
}

#[cfg(not(windows))]
pub async fn new_listener(postfix: &str) -> ResultType<IpcListener> {
    #[cfg(target_os = "linux")]
    if whiteboard_ipc_postfix_is_valid(postfix) {
        bail!("Linux whiteboard requires its owned abstract listener");
    }
    let path = Config::ipc_path(postfix);
    #[cfg(target_os = "linux")]
    ensure_secure_ipc_parent_dir(&path, postfix)?;
    #[cfg(target_os = "macos")]
    let should_scrub_parent_entries = ensure_secure_ipc_parent_dir(&path, postfix)?;
    #[cfg(target_os = "linux")]
    if probe_existing_listener(postfix).await? {
        return Err(std::io::Error::new(std::io::ErrorKind::AddrInUse, "ipc listener is active").into());
    }
    #[cfg(target_os = "linux")]
    let bind = prepare_ipc_listener_bind(&path, postfix)?;
    #[cfg(target_os = "macos")]
    let existing_listener_alive = check_existing_listener(postfix).await?;
    #[cfg(target_os = "macos")]
    if should_scrub_parent_entries_after_listener_check(
        should_scrub_parent_entries,
        existing_listener_alive,
    ) {
        scrub_secure_ipc_parent_dir(&path, postfix)?;
    }
    #[cfg(target_os = "linux")]
    let mut endpoint = Endpoint::new(bind.path().to_owned());
    #[cfg(not(target_os = "linux"))]
    let mut endpoint = Endpoint::new(path.clone());
    let attr = SecurityAttributes::allow_everyone_create().map_err(|err| {
        log::error!("Failed to set ipc{} security: {}", postfix, err);
        hbb_common::anyhow::Error::from(err)
    })?;
    endpoint.set_security_attributes(attr);
    match endpoint.incoming() {
        Ok(incoming) => {
            #[cfg(target_os = "linux")]
            bind.finish()?;
            #[cfg(target_os = "macos")]
            {
                // Some IPC sockets are intentionally world-connectable
                // (0666) so the active (non-root) user process can connect. Authorization is
                // enforced at accept-time for these channels, and the protected `_service`
                // channel is further restricted by an explicit message allowlist.
                let socket_mode = if config::is_service_ipc_postfix(postfix) {
                    0o0666
                } else {
                    0o0600
                };
                if let Err(err) =
                    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(socket_mode))
                {
                    log::error!(
                        "Failed to set permissions on ipc{} socket at path {}: {}",
                        postfix,
                        &path,
                        err
                    );
                    std::fs::remove_file(&path).ok();
                    return Err(err.into());
                }
            }
            if postfix == crate::POSTFIX_SERVICE {
                log::info!("Started protected ipc service server: postfix={}", postfix);
            } else {
                log::info!("Started ipc{} server at path: {}", postfix, &path);
            }
            Ok(IpcListener {
                incoming,
                retry_after: None,
            })
        }
        Err(err) => {
            log::error!(
                "Failed to start ipc{} server at path {}: {}",
                postfix,
                path,
                err
            );
            Err(err.into())
        }
    }
}

pub struct CheckIfRestart {
    audio_input: String,
    voice_call_input: String,
}

impl CheckIfRestart {
    pub fn new() -> CheckIfRestart {
        CheckIfRestart {
            audio_input: Config::get_option("audio-input"),
            voice_call_input: Config::get_option("voice-call-input"),
        }
    }
}
impl Drop for CheckIfRestart {
    fn drop(&mut self) {
        if self.audio_input != Config::get_option("audio-input") {
            crate::audio_service::restart();
        }
        if self.voice_call_input != Config::get_option("voice-call-input") {
            crate::audio_service::set_voice_call_input_device(Config::get_option(
                "voice-call-input",
            ))
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MainIpcAuthority {
    UserOwned,
    ServiceOwned,
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
impl MainIpcAuthority {
    fn for_current_process() -> Self {
        #[cfg(target_os = "windows")]
        if crate::platform::is_root() {
            return Self::ServiceOwned;
        }
        if is_service_owned_server_process() {
            Self::ServiceOwned
        } else {
            Self::UserOwned
        }
    }

    fn allows_main_channel_user_owned_password_write(self) -> bool {
        matches!(self, Self::UserOwned)
    }

    /// The server of an installed computer takes settings here too, from the user at its desktop
    /// and from root. Everything that decides who gets in and what a session may do is fixed
    /// (`PINNED_SETTINGS`), so none of them gains anything by the others. Whether incoming sessions
    /// are recorded is for the administrator of the computer to decide (`recording_policy`).
    fn allows_main_channel_option_write(self, key: MainStatusOptionKey) -> bool {
        self == Self::UserOwned || key != MainStatusOptionKey::AllowAutoRecordIncoming
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[inline]
fn current_process_allows_user_owned_permanent_password_write() -> bool {
    MainIpcAuthority::for_current_process().allows_main_channel_user_owned_password_write()
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
const CM_ENDPOINT_PROOF_CONTEXT: &[u8] = b"rustdesk.cm.endpoint-proof.v1";

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
const CM_SERVER_PROOF_CONTEXT: &[u8] = b"rustdesk.cm.server-proof.v1";

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
const CM_ENDPOINT_AUTH_TIMEOUT_MS: u64 = 1_000;

#[cfg(not(any(target_os = "android", target_os = "ios")))]
const WHITEBOARD_ENDPOINT_PROOF_CONTEXT: &[u8] = b"rustdesk.whiteboard.endpoint-proof.v1";

#[cfg(not(any(target_os = "android", target_os = "ios")))]
const WHITEBOARD_SERVER_PROOF_CONTEXT: &[u8] = b"rustdesk.whiteboard.server-proof.v1";

#[cfg(not(any(target_os = "android", target_os = "ios")))]
const WHITEBOARD_ENDPOINT_NAME_CONTEXT: &[u8] = b"rustdesk.whiteboard.endpoint-name.v1";

#[cfg(any(not(any(target_os = "android", target_os = "ios")), test))]
const WHITEBOARD_ENDPOINT_POSTFIX_PREFIX: &str = "_whiteboard_";

#[cfg(any(not(any(target_os = "android", target_os = "ios")), test))]
pub(crate) fn whiteboard_ipc_postfix_is_valid(postfix: &str) -> bool {
    postfix
        .strip_prefix(WHITEBOARD_ENDPOINT_POSTFIX_PREFIX)
        .is_some_and(|suffix| {
            suffix.len() == 32
                && suffix
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        })
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
const WHITEBOARD_PROCESS_ROLE: &str = "--whiteboard";

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn helper_endpoint_hmac_key(
    helper_name: &str,
    launch_token: &str,
) -> ResultType<hbb_common::sodiumoxide::crypto::auth::hmacsha256::Key> {
    if launch_token.is_empty() {
        bail!("missing {helper_name} launch token");
    }
    let token = match crate::decode64(launch_token) {
        Ok(token) => token,
        Err(err) => bail!("invalid {helper_name} launch token: {err}"),
    };
    if token.len() != hbb_common::sodiumoxide::crypto::auth::hmacsha256::KEYBYTES {
        bail!("invalid {helper_name} launch token length");
    }
    let mut key = [0u8; hbb_common::sodiumoxide::crypto::auth::hmacsha256::KEYBYTES];
    key.copy_from_slice(&token);
    Ok(hbb_common::sodiumoxide::crypto::auth::hmacsha256::Key(key))
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn helper_launch_proof_message(
    helper_name: &str,
    context: &[u8],
    challenge: &str,
) -> ResultType<Vec<u8>> {
    if challenge.is_empty() {
        bail!("missing {helper_name} endpoint challenge");
    }
    let mut message = Vec::with_capacity(context.len() + 1 + challenge.len());
    message.extend_from_slice(context);
    message.push(0);
    message.extend_from_slice(challenge.as_bytes());
    Ok(message)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn helper_launch_proof_for_challenge(
    helper_name: &str,
    context: &[u8],
    challenge: &str,
    launch_token: &str,
) -> ResultType<String> {
    let key = helper_endpoint_hmac_key(helper_name, launch_token)?;
    let message = helper_launch_proof_message(helper_name, context, challenge)?;
    let proof = hbb_common::sodiumoxide::crypto::auth::hmacsha256::authenticate(&message, &key);
    Ok(crate::encode64(proof.as_ref()))
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn verify_helper_launch_proof(
    helper_name: &str,
    context: &[u8],
    challenge: &str,
    proof: &str,
    launch_token: &str,
) -> ResultType<()> {
    let key = helper_endpoint_hmac_key(helper_name, launch_token)?;
    let message = helper_launch_proof_message(helper_name, context, challenge)?;
    let proof = match crate::decode64(proof) {
        Ok(proof) => proof,
        Err(err) => bail!("invalid {helper_name} endpoint proof: {err}"),
    };
    let Some(proof) = hbb_common::sodiumoxide::crypto::auth::hmacsha256::Tag::from_slice(&proof)
    else {
        bail!("invalid {helper_name} endpoint proof length");
    };
    if !hbb_common::sodiumoxide::crypto::auth::hmacsha256::verify(&proof, &message, &key) {
        bail!("{helper_name} endpoint proof rejected");
    }
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn cm_role_bound_challenge(role: &str, challenge: &str) -> ResultType<String> {
    if !matches!(role, "--cm" | "--cm-no-ui") {
        bail!("invalid connection-manager role");
    }
    if challenge.is_empty() {
        bail!("missing connection-manager endpoint challenge");
    }
    Ok(format!("{role}\0{challenge}"))
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn cm_launch_proof_for_challenge(
    context: &[u8],
    challenge: &str,
    launch_token: &str,
    role: &str,
) -> ResultType<String> {
    let challenge = cm_role_bound_challenge(role, challenge)?;
    helper_launch_proof_for_challenge("connection-manager", context, &challenge, launch_token)
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn verify_cm_launch_proof(
    context: &[u8],
    challenge: &str,
    proof: &str,
    launch_token: &str,
    role: &str,
) -> ResultType<()> {
    let challenge = cm_role_bound_challenge(role, challenge)?;
    verify_helper_launch_proof(
        "connection-manager",
        context,
        &challenge,
        proof,
        launch_token,
    )
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
pub(crate) fn cm_endpoint_proof_for_challenge(
    challenge: &str,
    launch_token: &str,
    role: &str,
) -> ResultType<String> {
    cm_launch_proof_for_challenge(CM_ENDPOINT_PROOF_CONTEXT, challenge, launch_token, role)
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
pub(crate) fn verify_cm_endpoint_proof(
    challenge: &str,
    proof: &str,
    launch_token: &str,
    role: &str,
) -> ResultType<()> {
    verify_cm_launch_proof(
        CM_ENDPOINT_PROOF_CONTEXT,
        challenge,
        proof,
        launch_token,
        role,
    )
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn cm_server_proof_for_challenge(
    challenge: &str,
    launch_token: &str,
    role: &str,
) -> ResultType<String> {
    cm_launch_proof_for_challenge(CM_SERVER_PROOF_CONTEXT, challenge, launch_token, role)
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn verify_cm_server_proof(
    challenge: &str,
    proof: &str,
    launch_token: &str,
    role: &str,
) -> ResultType<()> {
    verify_cm_launch_proof(
        CM_SERVER_PROOF_CONTEXT,
        challenge,
        proof,
        launch_token,
        role,
    )
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn whiteboard_endpoint_name_suffix(launch_token: &str) -> ResultType<String> {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let key = helper_endpoint_hmac_key("whiteboard", launch_token)?;
    let tag = hbb_common::sodiumoxide::crypto::auth::hmacsha256::authenticate(
        WHITEBOARD_ENDPOINT_NAME_CONTEXT,
        &key,
    );
    let mut out = String::with_capacity(32);
    for byte in tag.as_ref().iter().take(16) {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    Ok(out)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn whiteboard_role_bound_challenge(role: &str, challenge: &str) -> ResultType<String> {
    if role != WHITEBOARD_PROCESS_ROLE {
        bail!("invalid whiteboard role");
    }
    if challenge.is_empty() {
        bail!("missing whiteboard endpoint challenge");
    }
    Ok(format!("{WHITEBOARD_PROCESS_ROLE}\0{challenge}"))
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn whiteboard_launch_proof_for_challenge(
    context: &[u8],
    challenge: &str,
    launch_token: &str,
    role: &str,
) -> ResultType<String> {
    let challenge = whiteboard_role_bound_challenge(role, challenge)?;
    helper_launch_proof_for_challenge("whiteboard", context, &challenge, launch_token)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn verify_whiteboard_launch_proof(
    context: &[u8],
    challenge: &str,
    proof: &str,
    launch_token: &str,
    role: &str,
) -> ResultType<()> {
    let challenge = whiteboard_role_bound_challenge(role, challenge)?;
    verify_helper_launch_proof("whiteboard", context, &challenge, proof, launch_token)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn whiteboard_endpoint_postfix(launch_token: &str) -> ResultType<String> {
    Ok(format!(
        "{}{}",
        WHITEBOARD_ENDPOINT_POSTFIX_PREFIX,
        whiteboard_endpoint_name_suffix(launch_token)?
    ))
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn whiteboard_endpoint_postfix_from_env() -> ResultType<String> {
    let launch_token = std::env::var(crate::common::WHITEBOARD_LAUNCH_TOKEN_ENV)
        .map_err(|err| hbb_common::anyhow::anyhow!("missing whiteboard launch token: {err}"))?;
    whiteboard_endpoint_postfix(&launch_token)
}

#[cfg(target_os = "linux")]
pub(crate) fn linux_whiteboard_endpoint_address(postfix: &str) -> ResultType<String> {
    if !whiteboard_ipc_postfix_is_valid(postfix) {
        bail!("invalid whiteboard endpoint postfix");
    }
    Ok(format!("\0{}", Config::ipc_path(postfix)))
}

#[cfg(target_os = "linux")]
pub(crate) struct LinuxWhiteboardListener(tokio::net::UnixListener);

#[cfg(target_os = "linux")]
impl LinuxWhiteboardListener {
    pub(crate) fn bind(postfix: &str) -> ResultType<Self> {
        // The kernel owns this generation's name; no socket/PID file or path cleanup exists.
        Ok(Self(tokio::net::UnixListener::bind(
            linux_whiteboard_endpoint_address(postfix)?,
        )?))
    }

    pub(crate) async fn next(&mut self) -> Option<std::io::Result<tokio::net::UnixStream>> {
        Some(self.0.accept().await.map(|(stream, _)| stream))
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn whiteboard_endpoint_proof_for_challenge(
    challenge: &str,
    launch_token: &str,
    role: &str,
) -> ResultType<String> {
    whiteboard_launch_proof_for_challenge(
        WHITEBOARD_ENDPOINT_PROOF_CONTEXT,
        challenge,
        launch_token,
        role,
    )
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn verify_whiteboard_endpoint_proof(
    challenge: &str,
    proof: &str,
    launch_token: &str,
    role: &str,
) -> ResultType<()> {
    verify_whiteboard_launch_proof(
        WHITEBOARD_ENDPOINT_PROOF_CONTEXT,
        challenge,
        proof,
        launch_token,
        role,
    )
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn whiteboard_server_proof_for_challenge(
    challenge: &str,
    launch_token: &str,
    role: &str,
) -> ResultType<String> {
    whiteboard_launch_proof_for_challenge(
        WHITEBOARD_SERVER_PROOF_CONTEXT,
        challenge,
        launch_token,
        role,
    )
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn verify_whiteboard_server_proof(
    challenge: &str,
    proof: &str,
    launch_token: &str,
    role: &str,
) -> ResultType<()> {
    verify_whiteboard_launch_proof(
        WHITEBOARD_SERVER_PROOF_CONTEXT,
        challenge,
        proof,
        launch_token,
        role,
    )
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn current_whiteboard_process_role() -> ResultType<String> {
    let mut args = std::env::args();
    let _executable = args.next();
    let role = args
        .next()
        .ok_or_else(|| hbb_common::anyhow::anyhow!("whiteboard process role is unavailable"))?;
    if args.next().is_some() || role != WHITEBOARD_PROCESS_ROLE {
        bail!("invalid whiteboard process role");
    }
    Ok(role)
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
pub(crate) async fn authenticate_cm_endpoint_launch_proof<T>(
    stream: &mut ConnectionTmpl<T>,
    launch_token: &str,
    expected_role: &str,
) -> ResultType<()>
where
    T: AsyncRead + AsyncWrite + std::marker::Unpin,
{
    match stream.next_timeout(CM_ENDPOINT_AUTH_TIMEOUT_MS).await? {
        Some(Data::CmServerChallenge { challenge }) => {
            let proof = cm_server_proof_for_challenge(&challenge, launch_token, expected_role)?;
            stream
                .send_json_timeout(&Data::CmServerProof { proof }, CM_ENDPOINT_AUTH_TIMEOUT_MS)
                .await?;
        }
        _ => bail!("connection-manager server launch challenge missing"),
    }

    let challenge = crate::encode64(hbb_common::rand::random::<[u8; 32]>());
    stream
        .send_json_timeout(
            &Data::CmEndpointChallenge {
                challenge: challenge.clone(),
            },
            CM_ENDPOINT_AUTH_TIMEOUT_MS,
        )
        .await?;
    match stream.next_timeout(CM_ENDPOINT_AUTH_TIMEOUT_MS).await? {
        Some(Data::CmEndpointProof { proof }) => {
            verify_cm_endpoint_proof(&challenge, &proof, launch_token, expected_role)
        }
        _ => bail!("connection-manager endpoint did not prove launch authority"),
    }
}

#[cfg(target_os = "windows")]
pub(crate) async fn connect_authenticated_windows_cm(
    ms_timeout: u64,
    expected_arg: &str,
    launch_token: &str,
    expected_identity: ipc_auth::WindowsProcessIdentityKey,
) -> ResultType<ConnectionTmpl<ConnClient>> {
    let mut stream = connect(ms_timeout, "_cm").await?;
    authenticate_windows_cm_endpoint(&stream, expected_arg, expected_identity)?;
    authenticate_cm_endpoint_launch_proof(&mut stream, launch_token, expected_arg).await?;
    Ok(stream)
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn current_cm_process_role() -> ResultType<String> {
    let mut args = std::env::args();
    let _executable = args.next();
    let role = args
        .next()
        .ok_or_else(|| hbb_common::anyhow::anyhow!("connection-manager role is unavailable"))?;
    if args.next().is_some() || !matches!(role.as_str(), "--cm" | "--cm-no-ui") {
        bail!("invalid connection-manager process role");
    }
    Ok(role)
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
pub(crate) async fn answer_cm_endpoint_challenge<T>(
    stream: &mut ConnectionTmpl<T>,
) -> ResultType<()>
where
    T: AsyncRead + AsyncWrite + std::marker::Unpin,
{
    let launch_token = match std::env::var(crate::common::CM_LAUNCH_TOKEN_ENV) {
        Ok(token) => token,
        Err(err) => bail!("missing connection-manager launch token: {err}"),
    };
    let role = current_cm_process_role()?;
    let server_challenge = crate::encode64(hbb_common::rand::random::<[u8; 32]>());
    stream
        .send_json_timeout(
            &Data::CmServerChallenge {
                challenge: server_challenge.clone(),
            },
            CM_ENDPOINT_AUTH_TIMEOUT_MS,
        )
        .await?;
    match stream.next_timeout(CM_ENDPOINT_AUTH_TIMEOUT_MS).await? {
        Some(Data::CmServerProof { proof }) => {
            verify_cm_server_proof(&server_challenge, &proof, &launch_token, &role)?;
        }
        _ => bail!("connection-manager server launch proof missing"),
    }

    match stream.next_timeout(CM_ENDPOINT_AUTH_TIMEOUT_MS).await? {
        Some(Data::CmEndpointChallenge { challenge }) => {
            let proof = cm_endpoint_proof_for_challenge(&challenge, &launch_token, &role)?;
            stream
                .send_json_timeout(
                    &Data::CmEndpointProof { proof },
                    CM_ENDPOINT_AUTH_TIMEOUT_MS,
                )
                .await
        }
        _ => bail!("connection-manager endpoint challenge missing"),
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) async fn authenticate_whiteboard_endpoint_launch_proof<T>(
    stream: &mut ConnectionTmpl<T>,
    launch_token: &str,
) -> ResultType<()>
where
    T: AsyncRead + AsyncWrite + std::marker::Unpin,
{
    match stream
        .next_whiteboard_helper_handshake_timeout(WHITEBOARD_IPC_IO_TIMEOUT_MS)
        .await?
    {
        WhiteboardHelperHandshake::ServerChallenge { challenge } => {
            let proof = whiteboard_server_proof_for_challenge(
                &challenge,
                launch_token,
                WHITEBOARD_PROCESS_ROLE,
            )?;
            stream
                .send_whiteboard_owner_handshake_timeout(
                    &WhiteboardOwnerHandshake::ServerProof { proof },
                    WHITEBOARD_IPC_IO_TIMEOUT_MS,
                )
                .await?;
        }
        WhiteboardHelperHandshake::EndpointProof { .. } => {
            bail!("whiteboard server launch challenge missing")
        }
    }

    let challenge = crate::encode64(hbb_common::rand::random::<[u8; 32]>());
    stream
        .send_whiteboard_owner_handshake_timeout(
            &WhiteboardOwnerHandshake::EndpointChallenge {
                challenge: challenge.clone(),
            },
            WHITEBOARD_IPC_IO_TIMEOUT_MS,
        )
        .await?;
    match stream
        .next_whiteboard_helper_handshake_timeout(WHITEBOARD_IPC_IO_TIMEOUT_MS)
        .await?
    {
        WhiteboardHelperHandshake::EndpointProof { proof } => verify_whiteboard_endpoint_proof(
            &challenge,
            &proof,
            launch_token,
            WHITEBOARD_PROCESS_ROLE,
        ),
        WhiteboardHelperHandshake::ServerChallenge { .. } => {
            bail!("whiteboard endpoint did not prove launch authority")
        }
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) async fn answer_whiteboard_endpoint_challenge<T>(
    stream: &mut ConnectionTmpl<T>,
) -> ResultType<()>
where
    T: AsyncRead + AsyncWrite + std::marker::Unpin,
{
    let launch_token = std::env::var(crate::common::WHITEBOARD_LAUNCH_TOKEN_ENV)
        .map_err(|err| hbb_common::anyhow::anyhow!("missing whiteboard launch token: {err}"))?;
    let role = current_whiteboard_process_role()?;
    let server_challenge = crate::encode64(hbb_common::rand::random::<[u8; 32]>());
    stream
        .send_whiteboard_helper_handshake_timeout(
            &WhiteboardHelperHandshake::ServerChallenge {
                challenge: server_challenge.clone(),
            },
            WHITEBOARD_IPC_IO_TIMEOUT_MS,
        )
        .await?;
    match stream
        .next_whiteboard_owner_handshake_timeout(WHITEBOARD_IPC_IO_TIMEOUT_MS)
        .await?
    {
        WhiteboardOwnerHandshake::ServerProof { proof } => {
            verify_whiteboard_server_proof(&server_challenge, &proof, &launch_token, &role)?;
        }
        WhiteboardOwnerHandshake::EndpointChallenge { .. } => {
            bail!("whiteboard server launch proof missing")
        }
    }

    match stream
        .next_whiteboard_owner_handshake_timeout(WHITEBOARD_IPC_IO_TIMEOUT_MS)
        .await?
    {
        WhiteboardOwnerHandshake::EndpointChallenge { challenge } => {
            let proof = whiteboard_endpoint_proof_for_challenge(&challenge, &launch_token, &role)?;
            stream
                .send_whiteboard_helper_handshake_timeout(
                    &WhiteboardHelperHandshake::EndpointProof { proof },
                    WHITEBOARD_IPC_IO_TIMEOUT_MS,
                )
                .await
        }
        WhiteboardOwnerHandshake::ServerProof { .. } => {
            bail!("whiteboard endpoint challenge missing")
        }
    }
}

#[cfg(target_os = "linux")]
#[derive(Clone, Copy)]
enum LinuxServiceAction {
    SetUnattendedPassword,
    SetIncomingRecording,
}

#[cfg(target_os = "linux")]
impl LinuxServiceAction {
    fn polkit_id(self) -> &'static str {
        match self {
            Self::SetUnattendedPassword => "com.carriez.RustDesk.set-unattended-password",
            Self::SetIncomingRecording => "com.carriez.RustDesk.set-incoming-recording",
        }
    }
}
#[cfg(target_os = "linux")]
const PKCHECK_PATH: &str = "/usr/bin/pkcheck";
#[cfg(target_os = "linux")]
const PKCHECK_AUTHORIZATION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);
#[cfg(target_os = "linux")]
const PKCHECK_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(25);

#[cfg(target_os = "linux")]
fn linux_trusted_authority_command_path(path: &Path) -> Option<PathBuf> {
    hbb_common::platform::trusted_executable::resolve(path)
}

#[cfg(target_os = "linux")]
fn trusted_linux_pkcheck_path() -> Option<PathBuf> {
    linux_trusted_authority_command_path(Path::new(PKCHECK_PATH))
}

#[cfg(target_os = "linux")]
fn linux_polkit_subject_for_identity(identity: &PeerProcessIdentity) -> String {
    format!(
        "{},{},{}",
        identity.pid(),
        identity.start_time(),
        identity.uid()
    )
}

#[cfg(target_os = "linux")]
fn terminate_and_reap_linux_pkcheck(
    child: &mut hbb_common::platform::linux::OwnedAuthorizationChild,
    reason: &str,
) {
    if let Err(err) = child.terminate_and_reap() {
        log::error!("Failed to reap pkcheck after {reason}: {err}");
    }
}

#[cfg(target_os = "linux")]
fn configure_linux_pkcheck_environment(command: &mut std::process::Command) {
    command.env_clear();
}

#[cfg(target_os = "linux")]
fn linux_pkcheck_authorizes_service_action(
    identity: &PeerProcessIdentity,
    action: LinuxServiceAction,
    cancelled: &dyn Fn() -> bool,
) -> bool {
    use std::os::fd::AsRawFd;

    let Some(pkcheck) = trusted_linux_pkcheck_path() else {
        log::warn!(
            "Rejected service action: no trusted pkcheck executable at {}",
            PKCHECK_PATH
        );
        return false;
    };
    let requester = match identity.retain_process() {
        Ok(requester) => requester,
        Err(err) => {
            log::warn!(
                "Rejected service action: failed to retain requester: {err}"
            );
            return false;
        }
    };
    if cancelled() {
        return false;
    }
    let subject = linux_polkit_subject_for_identity(identity);
    let mut command = std::process::Command::new(pkcheck);
    configure_linux_pkcheck_environment(&mut command);
    command
        .arg("--action-id")
        .arg(action.polkit_id())
        .arg("--process")
        .arg(&subject)
        .arg("--allow-user-interaction")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    if let Err(err) =
        hbb_common::platform::linux::configure_command_close_nonstdio_on_exec(&mut command)
    {
        log::warn!(
            "Rejected service action: failed to constrain pkcheck descriptors for action={}, subject={}, err={}",
            action.polkit_id(),
            subject,
            err
        );
        return false;
    }
    let child = hbb_common::platform::linux::OwnedAuthorizationChild::spawn(&mut command);
    let mut child = match child {
        Ok(child) => child,
        Err(err) => {
            log::warn!(
                "Rejected service action: failed to run pkcheck for action={}, subject={}, err={}",
                action.polkit_id(),
                subject,
                err
            );
            return false;
        }
    };
    let deadline = std::time::Instant::now() + PKCHECK_AUTHORIZATION_TIMEOUT;
    loop {
        if cancelled() {
            terminate_and_reap_linux_pkcheck(&mut child, "authorization cancellation");
            return false;
        }
        let mut process = libc::pollfd {
            fd: requester.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let rc = unsafe { libc::poll(&mut process, 1, 0) };
        if rc != 0 {
            if rc < 0 {
                log::warn!(
                    "Rejected service action: requester lifetime poll failed: {}",
                    std::io::Error::last_os_error()
                );
            } else {
                log::debug!(
                    "Rejected service action: requester lifetime became unavailable, events={}",
                    process.revents
                );
            }
            terminate_and_reap_linux_pkcheck(&mut child, "requester lifetime ended or uncertain");
            return false;
        }
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return true,
            Ok(Some(status)) => {
                log::warn!(
                    "Rejected service action: polkit denied action={}, subject={}, status={}",
                    action.polkit_id(),
                    subject,
                    status
                );
                return false;
            }
            Ok(None) if std::time::Instant::now() >= deadline => {
                log::warn!(
                    "Rejected service action: pkcheck exceeded its authorization deadline"
                );
                terminate_and_reap_linux_pkcheck(&mut child, "authorization timeout");
                return false;
            }
            Ok(None) => std::thread::sleep(PKCHECK_POLL_INTERVAL),
            Err(err) => {
                log::warn!(
                    "Rejected service action: failed to poll pkcheck for action={}, subject={}, err={}",
                    action.polkit_id(),
                    subject,
                    err
                );
                terminate_and_reap_linux_pkcheck(&mut child, "status failure");
                return false;
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn authorize_and_admit_linux_password_request(
    coordinator: &LinuxPasswordAdmissionCoordinator,
    operation_id: &str,
    value: &str,
    identity: &PeerProcessIdentity,
    cancelled: &dyn Fn() -> bool,
) -> ResultType<bool> {
    if cancelled() {
        return Ok(false);
    }
    if !linux_pkcheck_authorizes_service_action(
        identity,
        LinuxServiceAction::SetUnattendedPassword,
        cancelled,
    ) {
        return Ok(false);
    }
    let mut lookup = hbb_common::platform::linux::LoginctlLookup::new(
        std::time::Instant::now() + std::time::Duration::from_millis(SERVICE_IPC_REQUEST_TIMEOUT_MS),
        cancelled,
    );
    lookup.check_pending()?;
    if !linux_service_owned_password_requester_is_live(identity, &mut lookup) {
        log::warn!("Rejected service-owned unattended password change: requester changed after pkcheck authorization");
        return Ok(false);
    }
    LinuxServiceOwnedPasswordAdmission {
        requester: identity.clone(),
    }
    .admit_commit(coordinator, operation_id, value, &mut lookup)
}

#[cfg(target_os = "linux")]
impl LinuxServiceOwnedPasswordAdmission {
    fn admit_commit(
        self,
        coordinator: &LinuxPasswordAdmissionCoordinator,
        operation_id: &str,
        value: &str,
        lookup: &mut hbb_common::platform::linux::LoginctlLookup<'_>,
    ) -> ResultType<bool> {
        if !password_mutation_id_is_valid(operation_id)
            || !service_owned_password_value_is_valid("Linux", value)
            || !linux_service_owned_password_requester_is_live(&self.requester, lookup)
        {
            return Ok(false);
        }
        Ok(coordinator.admit_authorized(&self, operation_id, value, lookup)?)
    }
}

#[cfg(target_os = "linux")]
async fn execute_linux_service_owned_password_operation<Commit, CommitFuture>(
    coordinator: &Arc<LinuxPasswordAdmissionCoordinator>,
    operation_id: &str,
    value: &str,
    identity: &PeerProcessIdentity,
    password_authorizations: &mpsc::Sender<LinuxPasswordAuthorizationRequest>,
    mut commit: Commit,
) -> ResultType<IpcMutationResult>
where
    Commit: FnMut() -> CommitFuture,
    CommitFuture: std::future::Future<Output = ResultType<IpcMutationResult>>,
{
    let kind = PasswordMutationKind::ServiceOwned;
    let caller = LinuxPasswordCaller::from(identity);
    let shutdown = crate::server::shutdown_token();
    loop {
        let changed = coordinator.changed.notified();
        match coordinator.begin(operation_id, kind, value, &caller) {
            LinuxPasswordAdmissionDecision::Authorize => {
                let (reply, result) = oneshot::channel();
                let request = LinuxPasswordAuthorizationRequest {
                    coordinator: coordinator.clone(),
                    operation_id: operation_id.to_owned(),
                    value: SensitivePassword::new(value.to_owned()),
                    identity: identity.clone(),
                    reply,
                };
                let admitted = if password_authorizations.send(request).await.is_ok() {
                    match result.await {
                        Ok(Ok(admitted)) => admitted,
                        Ok(Err(err)) => {
                            log::warn!("Linux password authorization refused: {err}");
                            false
                        }
                        Err(err) => {
                            log::warn!("Linux password authorization owner stopped: {err}");
                            false
                        }
                    }
                } else {
                    log::warn!("Linux password authorization queue closed before admission");
                    false
                };
                if !admitted {
                    if !coordinator.cancel_authorization(operation_id, value, &caller) {
                        bail!("Linux password denial could not cancel its authorization claim");
                    }
                    return Ok(IpcMutationResult::Rejected);
                }
            }
            LinuxPasswordAdmissionDecision::Wait => {
                tokio::select! {
                    _ = changed => {}
                    _ = shutdown.cancelled() => {
                        bail!("Linux password authorization stopped during service shutdown")
                    }
                }
                continue;
            }
            LinuxPasswordAdmissionDecision::Recover => {}
            LinuxPasswordAdmissionDecision::Complete(result) => return Ok(result),
            LinuxPasswordAdmissionDecision::Rejected => return Ok(IpcMutationResult::Rejected),
            LinuxPasswordAdmissionDecision::ShuttingDown => {
                bail!("Linux password admission is shutting down")
            }
        }

        // Persistence and replica convergence form one service-owned transaction.
        // Already admitted requests wait here without cancelling on requester exit.
        let committed = match coordinator.commit_slot.acquire().await {
            Ok(_permit) => commit().await,
            Err(err) => Err(anyhow::anyhow!(
                "Linux password commit owner is unavailable: {err}"
            )),
        };
        let result = match committed {
            Ok(result) => result,
            Err(err) => {
                if !coordinator.release_failed_commit(operation_id, &caller) {
                    bail!("Linux password commit ownership changed after a commit failure");
                }
                return Err(err);
            }
        };
        if !coordinator.complete(operation_id, &caller, result) {
            bail!("Linux admitted password operation could not record its terminal result");
        }
        return Ok(result);
    }
}

#[cfg(target_os = "linux")]
async fn commit_service_owned_unattended_password_change(
    operation_id: String,
    value: SensitivePassword,
) -> ResultType<IpcMutationResult> {
    let durable_value = value.clone();
    let durable_result = tokio::task::spawn_blocking(move || {
        Config::set_permanent_password_persisted(durable_value.as_str())
    })
    .await
    .map_err(|err| anyhow::anyhow!("Linux root credential writer failed to join: {err}"))??;
    if !durable_result {
        return Ok(IpcMutationResult::Rejected);
    }
    let replica = match service_owned_runtime_prs_replica("Linux") {
        Ok(replica) => replica,
        Err(err) => {
            crate::server::request_graceful_shutdown_after_authority_failure();
            return Err(anyhow::anyhow!(
                "Linux durable credential changed but its runtime replica is unavailable; service generation is stopping: {err}"
            ));
        }
    };
    let ms_timeout = 1_000;
    match complete_main_password_mutation(
        operation_id,
        MainPasswordMutationRequest::ServiceOwnedRuntimePrs(&replica),
        ms_timeout,
    )
    .await
    {
        Ok(PasswordMutationOutcome::Applied) => Ok(IpcMutationResult::Applied),
        Ok(result) => {
            crate::server::request_graceful_shutdown_after_authority_failure();
            bail!(
                "Linux durable credential changed but its runtime replica finished as {result:?}; service generation is stopping"
            )
        }
        Err(err) => {
            crate::server::request_graceful_shutdown_after_authority_failure();
            Err(anyhow::anyhow!(
                "Linux durable credential changed but its runtime replica did not converge; service generation is stopping: {err}"
            ))
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn service_owned_runtime_prs_replica(platform: &str) -> ResultType<ServiceOwnedRuntimePrsReplica> {
    match Config::read_permanent_password_prs() {
        hbb_common::config::PermanentPasswordPrsRead::Available(prs) => {
            Ok(ServiceOwnedRuntimePrsReplica {
                value: SensitivePassword::new(prs),
            })
        }
        hbb_common::config::PermanentPasswordPrsRead::Empty => {
            Ok(ServiceOwnedRuntimePrsReplica {
                value: SensitivePassword::new(String::new()),
            })
        }
        hbb_common::config::PermanentPasswordPrsRead::UndecryptableStorage => {
            bail!("{platform} root service credential storage is undecryptable")
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
pub(crate) fn service_owned_password_value_is_valid(platform: &str, password: &str) -> bool {
    if unattended_password_value_is_valid(password) {
        true
    } else {
        log::warn!(
            "Rejected {platform} service-owned password request with oversized password value"
        );
        false
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn unattended_password_value_is_valid(password: &str) -> bool {
    password.len() <= UNATTENDED_PASSWORD_MAX_BYTES
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn validate_unattended_password_value(password: &SensitivePassword) -> ResultType<()> {
    if !unattended_password_value_is_valid(password.as_str()) {
        bail!("Permanent password exceeds its protocol limit");
    }
    Ok(())
}

#[cfg(target_os = "linux")]
async fn execute_linux_service_owned_unattended_password_request(
    operation_id: String,
    value: SensitivePassword,
    identity: PeerProcessIdentity,
    password_authorizations: &mpsc::Sender<LinuxPasswordAuthorizationRequest>,
) -> PasswordMutationStatus {
    if !password_mutation_id_is_valid(&operation_id)
        || !service_owned_password_value_is_valid("Linux", value.as_str())
    {
        log::warn!("Rejected service-owned unattended password change");
        return PasswordMutationStatus::Complete(IpcMutationResult::Rejected);
    }
    let commit_operation_id = operation_id.clone();
    let mut commit_value = Some(value.clone());
    let result = match execute_linux_service_owned_password_operation(
        linux_password_admissions(),
        &operation_id,
        value.as_str(),
        &identity,
        password_authorizations,
        || {
            let value = commit_value.take();
            let operation_id = commit_operation_id.clone();
            async move {
                let value = value.ok_or_else(|| {
                    hbb_common::anyhow::anyhow!(
                        "Linux password operation attempted more than one commit"
                    )
                })?;
                commit_service_owned_unattended_password_change(operation_id, value).await
            }
        },
    )
    .await
    {
        Ok(result) => PasswordMutationStatus::Complete(result),
        Err(err) => {
            log::warn!(
                "Linux service-owned password operation remains unresolved after transport failure: {err}"
            );
            PasswordMutationStatus::Pending
        }
    };
    result
}

#[cfg(target_os = "macos")]
fn grant_macos_service_owned_password_admission(
    requester: MacosServiceOwnedPasswordRequester,
    authorization: &[u8],
) -> Option<MacosServiceOwnedPasswordAdmission> {
    if !crate::platform::verify_service_owned_unattended_password_authorization(authorization) {
        log::warn!("Rejected macOS service-owned unattended password change: authorization denied");
        return None;
    }
    if !macos_service_owned_password_requester_is_live(&requester) {
        log::warn!(
            "Rejected macOS service-owned unattended password change: requester changed during authorization"
        );
        return None;
    }
    Some(MacosServiceOwnedPasswordAdmission { requester })
}

#[cfg(target_os = "macos")]
impl MacosServiceOwnedPasswordAdmission {
    fn prepare_mutation(
        self,
        stream: &Conn,
        operation_id: String,
        password: SensitivePassword,
    ) -> Option<MacosServiceOwnedPasswordPreparation> {
        if !password_mutation_id_is_valid(&operation_id)
            || !service_owned_password_value_is_valid("macOS", password.as_str())
        {
            log::warn!("Rejected macOS service-owned unattended password change");
            return None;
        }
        if !macos_service_owned_password_requester_is_live(&self.requester) {
            log::warn!(
                "Rejected macOS service-owned unattended password change: requester changed before admission"
            );
            return None;
        }
        if !macos_service_owned_password_requester_matches_post_request_last_owner(
            &self.requester,
            stream,
        ) {
            log::warn!(
                "Rejected macOS service-owned unattended password change: stream owner changed before admission"
            );
            return None;
        }
        let preparation = password_mutations().prepare_macos_service_owned(
            &self,
            &operation_id,
            password.as_str(),
        );
        if preparation.owns_preparation {
            Some(MacosServiceOwnedPasswordPreparation::Prepared(
                PreparedMacosServiceOwnedPasswordMutation {
                    operation_id,
                    password,
                },
            ))
        } else {
            Some(MacosServiceOwnedPasswordPreparation::Status {
                operation_id,
                status: preparation.status,
            })
        }
    }
}

#[cfg(target_os = "macos")]
fn grant_macos_service_owned_password_right_admission(
    requester: MacosServiceOwnedPasswordRequester,
    post_request_authorization: ipc_auth::ServiceScopedIpcAuthorization,
) -> Option<MacosServiceOwnedPasswordRightAdmission> {
    if !macos_service_owned_password_right_requester_matches_post_request_authorization(
        &requester,
        post_request_authorization,
    ) {
        return None;
    }
    Some(MacosServiceOwnedPasswordRightAdmission { requester })
}

#[cfg(target_os = "macos")]
impl MacosServiceOwnedPasswordRightAdmission {
    fn ensure_ready(self) -> bool {
        macos_service_owned_password_requester_is_live(&self.requester)
            && crate::platform::ensure_service_owned_unattended_password_authorization_right()
    }
}

#[cfg(target_os = "macos")]
async fn macos_service_owned_password_authorization_right_is_ready(
    authorization: ipc_auth::ServiceScopedIpcAuthorization,
    stream: &Connection,
    deadline: tokio::time::Instant,
) -> bool {
    let Some(_authorization_slot) = try_acquire_macos_service_password_ipc_authorization_slot()
    else {
        return false;
    };
    let post_request_authorization =
        ipc_auth::service_scoped_ipc_authorization_snapshot(stream, crate::POSTFIX_SERVICE);
    match run_bounded_macos_security_proof(deadline, "macos-password-right-proof", move || {
        let requester = authenticate_macos_service_owned_password_right_requester(authorization)?;
        let Some(admission) = grant_macos_service_owned_password_right_admission(
            requester,
            post_request_authorization,
        ) else {
            return Ok(false);
        };
        Ok(admission.ensure_ready())
    })
    .await
    {
        Ok(true) => true,
        Ok(false) => {
            log::warn!(
                "Rejected macOS service-owned unattended password change: authorization right is unavailable"
            );
            false
        }
        Err(err) => {
            log::warn!("macOS password authorization right proof failed: {err}");
            false
        }
    }
}

#[cfg(target_os = "macos")]
struct MacosServiceOwnedCredentialRequester {
    identity: MacosPeerProcessIdentity,
    argv: Vec<String>,
}

#[cfg(target_os = "macos")]
struct MacosServiceOwnedCredentialReplicaAdmission {
    _requester: MacosServiceOwnedCredentialRequester,
    operation_id: hbb_common::uuid::Uuid,
}

#[cfg(target_os = "macos")]
impl MacosServiceOwnedCredentialRequester {
    fn admit(
        self,
        stream: &Connection,
        operation_id: hbb_common::uuid::Uuid,
    ) -> ResultType<MacosServiceOwnedCredentialReplicaAdmission> {
        let post_request_authorization = ipc_auth::service_scoped_ipc_authorization_snapshot(
            stream,
            password::SERVICE_CREDENTIAL_IPC_POSTFIX,
        );
        if !macos_service_owned_credential_requester_matches_post_request_authorization(
            &self.identity,
            post_request_authorization,
        ) {
            bail!("macOS service credential requester identity changed after its request");
        }
        Ok(MacosServiceOwnedCredentialReplicaAdmission {
            _requester: self,
            operation_id,
        })
    }
}

#[cfg(target_os = "macos")]
impl MacosServiceOwnedCredentialReplicaAdmission {
    async fn respond(
        self,
        stream: &mut Conn,
        deadline: tokio::time::Instant,
    ) -> ResultType<()> {
        let replica = service_owned_runtime_prs_replica("macOS").map_err(|err| {
            log::error!("macOS root service credential snapshot is unavailable: {err}");
            err
        })?;
        password::send_credential_replica_unix(
            stream,
            self.operation_id,
            replica.as_sensitive_password(),
            deadline,
        )
        .await
    }
}

#[cfg(target_os = "macos")]
async fn authenticate_macos_service_owned_credential_requester(
    authorization: ipc_auth::ServiceScopedIpcAuthorization,
    deadline: tokio::time::Instant,
) -> Option<MacosServiceOwnedCredentialRequester> {
    let Some(_authorization_slot) = try_acquire_macos_service_credential_ipc_authorization_slot()
    else {
        return None;
    };
    let proof_deadline = deadline.into_std();
    match run_bounded_macos_security_proof(deadline, "macos-credential-snapshot-proof", move || {
        authenticate_macos_service_owned_credential_requester_blocking(
            authorization,
            proof_deadline,
        )
    })
    .await
    {
        Ok(requester) => requester,
        Err(err) => {
            log::warn!(
                "Rejected macOS service-owned credential snapshot request: peer proof task failed: {err}"
            );
            None
        }
    }
}

#[cfg(any(target_os = "macos", test))]
fn macos_service_owned_server_live_argv_is_expected(cmd: &[String]) -> bool {
    cmd.len() == 3
        && cmd.get(1).map(String::as_str) == Some("--server")
        && cmd.get(2).map(String::as_str) == Some(crate::common::SERVICE_OWNED_SERVER_ARG)
}

#[cfg(target_os = "macos")]
fn authenticate_macos_service_owned_credential_requester_blocking(
    authorization: ipc_auth::ServiceScopedIpcAuthorization,
    proof_deadline: std::time::Instant,
) -> ResultType<Option<MacosServiceOwnedCredentialRequester>> {
    let identity = authenticate_macos_service_owned_credential_requester_identity(authorization)?;
    let peer_uid = identity.uid();
    let peer_pid = identity.pid();
    let app_name = crate::get_app_name();
    let system = hbb_common::sysinfo::System::new_all();
    let Some(process) = system
        .processes()
        .values()
        .find(|process| process.pid().as_u32() == peer_pid)
    else {
        log::warn!(
            "Rejected macOS service-owned credential snapshot request: peer process disappeared, peer_pid={peer_pid}"
        );
        return Ok(None);
    };
    if !process.name().eq_ignore_ascii_case(&app_name) {
        log::warn!(
            "Rejected macOS service-owned credential snapshot request: peer process is not {app_name}, peer_pid={peer_pid}"
        );
        return Ok(None);
    }
    let argv = process.cmd().to_vec();
    if !macos_service_owned_server_live_argv_is_expected(&argv) {
        log::warn!(
            "Rejected macOS service-owned credential snapshot request: peer process is not service-owned --server, peer_pid={peer_pid}"
        );
        return Ok(None);
    }
    if !macos_launch_agent_owns_service_owned_server_pid(peer_uid, peer_pid, proof_deadline) {
        return Ok(None);
    }
    let requester = MacosServiceOwnedCredentialRequester { identity, argv };
    Ok(macos_service_owned_credential_requester_is_live(&requester).then_some(requester))
}

#[cfg(target_os = "macos")]
fn macos_service_owned_credential_requester_is_live(
    requester: &MacosServiceOwnedCredentialRequester,
) -> bool {
    if !macos_service_owned_credential_requester_identity_is_live(&requester.identity) {
        return false;
    }
    let app_name = crate::get_app_name();
    let system = hbb_common::sysinfo::System::new_all();
    let Some(process) = system
        .processes()
        .values()
        .find(|process| process.pid().as_u32() == requester.identity.pid())
    else {
        return false;
    };
    process.name().eq_ignore_ascii_case(&app_name)
        && process.cmd() == requester.argv
        && macos_service_owned_server_live_argv_is_expected(process.cmd())
}

#[cfg(target_os = "macos")]
fn macos_service_owned_server_launch_agent_label() -> String {
    format!("{}_server", crate::get_full_name())
}

#[cfg(target_os = "macos")]
fn macos_service_owned_server_launch_agent_executable() -> String {
    let app_name = crate::get_app_name();
    format!("/Applications/{app_name}.app/Contents/MacOS/{app_name}")
}

#[cfg(target_os = "macos")]
fn macos_service_owned_server_launch_agent_plist() -> String {
    format!(
        "/Library/LaunchAgents/{}.plist",
        macos_service_owned_server_launch_agent_label()
    )
}

#[cfg(target_os = "macos")]
enum MacosTrustedPathKind {
    File,
    Directory,
}

#[cfg(target_os = "macos")]
fn macos_root_wheel_path_is_trusted(
    path: &std::path::Path,
    expected_kind: MacosTrustedPathKind,
) -> bool {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let Ok(metadata) = std::fs::symlink_metadata(path) else {
        return false;
    };
    let expected_type = match expected_kind {
        MacosTrustedPathKind::File => metadata.is_file(),
        MacosTrustedPathKind::Directory => metadata.is_dir(),
    };
    expected_type
        && !metadata.file_type().is_symlink()
        && metadata.uid() == 0
        && metadata.gid() == 0
        && metadata.permissions().mode() & 0o022 == 0
        && ipc_auth::macos_path_has_no_extended_acl(path)
}

#[cfg(target_os = "macos")]
fn macos_service_owned_server_launch_agent_plist_is_trusted(path: &std::path::Path) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    macos_root_wheel_path_is_trusted(parent, MacosTrustedPathKind::Directory)
        && macos_root_wheel_path_is_trusted(path, MacosTrustedPathKind::File)
}

#[cfg(any(target_os = "macos", test))]
fn macos_service_owned_server_launch_agent_plist_value_is_expected(
    value: &plist::Value,
    expected_label: &str,
    expected_executable: &str,
) -> bool {
    let Some(dict) = value.as_dictionary() else {
        return false;
    };
    if dict.get("Label").and_then(|value| value.as_string()) != Some(expected_label) {
        return false;
    }
    let Some(program_arguments) = dict
        .get("ProgramArguments")
        .and_then(|value| value.as_array())
    else {
        return false;
    };
    let expected_arguments = [
        expected_executable,
        "--server",
        crate::common::SERVICE_OWNED_SERVER_ARG,
    ];
    if program_arguments.len() != expected_arguments.len() {
        return false;
    }
    if !program_arguments
        .iter()
        .zip(expected_arguments.iter())
        .all(|(actual, expected)| actual.as_string() == Some(*expected))
    {
        return false;
    }
    if dict.get("RunAtLoad").and_then(|value| value.as_boolean()) != Some(true) {
        return false;
    }
    let Some(keep_alive) = dict
        .get("KeepAlive")
        .and_then(|value| value.as_dictionary())
    else {
        return false;
    };
    if keep_alive.len() != 2 {
        return false;
    }
    keep_alive
        .get("SuccessfulExit")
        .and_then(|value| value.as_boolean())
        == Some(false)
        && keep_alive
            .get("AfterInitialDemand")
            .and_then(|value| value.as_boolean())
            == Some(false)
}

#[cfg(target_os = "macos")]
fn macos_service_owned_server_launch_agent_plist_content_is_expected(
    path: &std::path::Path,
) -> bool {
    let expected_label = macos_service_owned_server_launch_agent_label();
    let expected_executable = macos_service_owned_server_launch_agent_executable();
    match plist::Value::from_file(path) {
        Ok(value)
            if macos_service_owned_server_launch_agent_plist_value_is_expected(
                &value,
                &expected_label,
                &expected_executable,
            ) =>
        {
            true
        }
        Ok(_) => {
            log::warn!(
                "Rejected macOS service-owned credential snapshot request: LaunchAgent plist does not match service-owned server command shape: {}",
                path.display()
            );
            false
        }
        Err(err) => {
            log::warn!(
                "Rejected macOS service-owned credential snapshot request: failed to parse LaunchAgent plist '{}': {err}",
                path.display()
            );
            false
        }
    }
}

#[cfg(any(target_os = "macos", test))]
fn macos_launchctl_scalar_value(value: &str) -> Option<&str> {
    let value = value.trim();
    let value = value.strip_suffix(';').unwrap_or(value).trim();
    match (value.strip_prefix('"'), value.strip_suffix('"')) {
        (Some(_), None) | (None, Some(_)) => None,
        (Some(value), Some(_)) => value.strip_suffix('"'),
        (None, None) => Some(value),
    }
}

#[cfg(any(target_os = "macos", test))]
fn macos_launchctl_service_identity<'a>(
    output: &'a [u8],
    expected_target: &str,
) -> Option<(u32, &'a str)> {
    let output = std::str::from_utf8(output).ok()?;
    let mut lines = output.lines();
    let expected_header = format!("{expected_target} = {{");
    if lines.next()?.trim() != expected_header {
        return None;
    }

    let mut depth = 1usize;
    let mut pid = None;
    let mut path = None;
    let mut closed = false;
    while let Some(line) = lines.next() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if line == "}" {
            depth = depth.checked_sub(1)?;
            if depth == 0 {
                closed = true;
                break;
            }
            continue;
        }
        if line.ends_with(" = {") || line.ends_with(" => {") {
            depth = depth.checked_add(1)?;
            continue;
        }
        if depth != 1 {
            continue;
        }

        let Some((key, value)) = line.split_once(" = ") else {
            continue;
        };
        match key {
            "pid" => {
                if pid.is_some() {
                    return None;
                }
                let value = macos_launchctl_scalar_value(value)?;
                let parsed = value.parse::<u32>().ok().filter(|pid| *pid != 0)?;
                if parsed.to_string() != value {
                    return None;
                }
                pid = Some(parsed);
            }
            "path" => {
                if path.is_some() {
                    return None;
                }
                path = Some(macos_launchctl_scalar_value(value)?);
            }
            _ => {}
        }
    }
    if !closed || lines.any(|line| !line.trim().is_empty()) {
        return None;
    }
    Some((pid?, path?))
}

#[cfg(any(target_os = "macos", all(target_os = "linux", test)))]
#[derive(Debug)]
struct MacosBoundedChildOutput {
    status: std::process::ExitStatus,
    stdout: Vec<u8>,
}

#[cfg(any(target_os = "macos", all(target_os = "linux", test)))]
fn set_macos_bounded_child_stdout_nonblocking(
    stdout: &std::process::ChildStdout,
) -> ResultType<()> {
    use std::os::fd::AsRawFd;

    let fd = stdout.as_raw_fd();
    let flags = unsafe { hbb_common::libc::fcntl(fd, hbb_common::libc::F_GETFL) };
    if flags < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    if unsafe {
        hbb_common::libc::fcntl(
            fd,
            hbb_common::libc::F_SETFL,
            flags | hbb_common::libc::O_NONBLOCK,
        )
    } < 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

#[cfg(any(target_os = "macos", all(target_os = "linux", test)))]
fn terminate_and_reap_macos_bounded_child(child: &mut std::process::Child) -> ResultType<()> {
    match child.try_wait() {
        Ok(Some(_)) => return Ok(()),
        Ok(None) | Err(_) => {}
    }
    let kill_error = child.kill().err();
    match child.wait() {
        Ok(_) => Ok(()),
        Err(wait_error) => match kill_error {
            Some(kill_error) => Err(anyhow::anyhow!(
                "child termination failed ({kill_error}) and reap failed ({wait_error})"
            )),
            None => Err(anyhow::anyhow!(
                "child reap failed after termination: {wait_error}"
            )),
        },
    }
}

#[cfg(any(target_os = "macos", all(target_os = "linux", test)))]
fn macos_bounded_child_failure(
    child: &mut std::process::Child,
    reason: impl std::fmt::Display,
) -> hbb_common::anyhow::Error {
    match terminate_and_reap_macos_bounded_child(child) {
        Ok(()) => anyhow::anyhow!("{reason}"),
        Err(cleanup_error) => {
            anyhow::anyhow!("{reason}; child cleanup failed: {cleanup_error}")
        }
    }
}

/// Run only from the exactly owned blocking macOS proof worker. The nonblocking pipe keeps
/// capture, child status, and the caller's absolute deadline under one synchronous owner.
#[cfg(any(target_os = "macos", all(target_os = "linux", test)))]
fn run_macos_bounded_child_stdout(
    command: &mut std::process::Command,
    deadline: std::time::Instant,
    stdout_limit: usize,
) -> ResultType<MacosBoundedChildOutput> {
    use std::io::Read;

    if stdout_limit == 0 {
        bail!("bounded child stdout limit must be nonzero");
    }
    if std::time::Instant::now() >= deadline {
        bail!("bounded child deadline elapsed before spawn");
    }
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    let mut child = command
        .spawn()
        .map_err(|err| anyhow::anyhow!("failed to spawn bounded child: {err}"))?;
    let mut stdout = match child.stdout.take() {
        Some(stdout) => stdout,
        None => {
            return Err(macos_bounded_child_failure(
                &mut child,
                "bounded child stdout pipe is unavailable",
            ));
        }
    };
    if let Err(err) = set_macos_bounded_child_stdout_nonblocking(&stdout) {
        return Err(macos_bounded_child_failure(
            &mut child,
            format_args!("failed to make bounded child stdout nonblocking: {err}"),
        ));
    }

    let mut captured = Vec::with_capacity(stdout_limit.min(16 * 1024));
    let mut buffer = [0u8; 8 * 1024];
    let mut status = None;
    let mut stdout_closed = false;
    loop {
        while !stdout_closed {
            match stdout.read(&mut buffer) {
                Ok(0) => {
                    stdout_closed = true;
                }
                Ok(count) => {
                    if count > stdout_limit.saturating_sub(captured.len()) {
                        return Err(macos_bounded_child_failure(
                            &mut child,
                            format_args!("bounded child stdout exceeded {stdout_limit} bytes"),
                        ));
                    }
                    captured.extend_from_slice(&buffer[..count]);
                }
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(err) => {
                    return Err(macos_bounded_child_failure(
                        &mut child,
                        format_args!("failed to read bounded child stdout: {err}"),
                    ));
                }
            }
        }

        if status.is_none() {
            match child.try_wait() {
                Ok(Some(child_status)) => status = Some(child_status),
                Ok(None) => {}
                Err(err) => {
                    return Err(macos_bounded_child_failure(
                        &mut child,
                        format_args!("failed to poll bounded child: {err}"),
                    ));
                }
            }
        }
        if stdout_closed {
            if let Some(status) = status.take() {
                return Ok(MacosBoundedChildOutput {
                    status,
                    stdout: captured,
                });
            }
        }

        let now = std::time::Instant::now();
        if now >= deadline {
            return Err(macos_bounded_child_failure(
                &mut child,
                "bounded child exceeded its absolute deadline",
            ));
        }
        std::thread::sleep(
            MACOS_LAUNCHCTL_POLL_INTERVAL.min(deadline.saturating_duration_since(now)),
        );
    }
}

#[cfg(target_os = "macos")]
fn macos_launch_agent_owns_service_owned_server_pid(
    peer_uid: u32,
    peer_pid: u32,
    proof_deadline: std::time::Instant,
) -> bool {
    let label = macos_service_owned_server_launch_agent_label();
    let expected_plist = macos_service_owned_server_launch_agent_plist();
    let expected_plist_path = std::path::Path::new(&expected_plist);
    if !macos_service_owned_server_launch_agent_plist_is_trusted(expected_plist_path) {
        log::warn!(
            "Rejected macOS service-owned credential snapshot request: LaunchAgent plist is not trusted: {expected_plist}"
        );
        return false;
    }
    if !macos_service_owned_server_launch_agent_plist_content_is_expected(expected_plist_path) {
        return false;
    }
    let Some(child_deadline) = proof_deadline.checked_sub(MACOS_LAUNCHCTL_REAP_RESERVE) else {
        log::warn!(
            "Rejected macOS service-owned credential snapshot request: launchctl proof deadline is unavailable"
        );
        return false;
    };
    if std::time::Instant::now() >= child_deadline {
        log::warn!(
            "Rejected macOS service-owned credential snapshot request: launchctl proof deadline elapsed"
        );
        return false;
    }

    let target = format!("gui/{peer_uid}/{label}");
    let mut command = std::process::Command::new(MACOS_LAUNCHCTL);
    command
        .arg("print")
        .arg(&target)
        .current_dir("/")
        .env_clear()
        .env("LC_ALL", "C");
    if let Err(err) =
        hbb_common::platform::macos::configure_command_close_nonstdio_on_exec(&mut command)
    {
        log::warn!(
            "Rejected macOS service-owned credential snapshot request: failed to constrain launchctl descriptors: {err}"
        );
        return false;
    }
    let output = match run_macos_bounded_child_stdout(
        &mut command,
        child_deadline,
        MACOS_LAUNCHCTL_STDOUT_MAX_BYTES,
    ) {
        Ok(output) if output.status.success() => output,
        Ok(output) => {
            log::warn!(
                "Rejected macOS service-owned credential snapshot request: launchctl print {target} failed with status {}",
                output.status
            );
            return false;
        }
        Err(err) => {
            log::warn!(
                "Rejected macOS service-owned credential snapshot request: bounded launchctl print {target} failed: {err}"
            );
            return false;
        }
    };
    let reported_identity = macos_launchctl_service_identity(&output.stdout, &target);
    if reported_identity != Some((peer_pid, expected_plist.as_str())) {
        log::warn!(
            "Rejected macOS service-owned credential snapshot request: LaunchAgent target={target} did not report the exact top-level pid and plist path"
        );
        return false;
    }
    true
}

async fn permanent_password_is_set_for_current_process() -> bool {
    Config::has_permanent_password()
}

#[cfg(target_os = "macos")]
async fn handle_macos_service_owned_unattended_password_request(
    mutation: PreparedMacosServiceOwnedPasswordMutation,
) -> PasswordMutationStatus {
    let PreparedMacosServiceOwnedPasswordMutation {
        operation_id,
        password,
    } = mutation;
    let kind = PasswordMutationKind::ServiceOwned;
    let Some(permit) = try_acquire_main_ipc_blocking_mutation_slot() else {
        if !password_mutations().fail_admitted(&operation_id, kind, password.as_str()) {
            log::error!("macOS password admission failure could not be finalized");
        }
        return PasswordMutationStatus::Complete(IpcMutationResult::InternalFailure);
    };
    let result = if !password_mutations().acknowledge(&operation_id, kind, password.as_str()) {
        log::error!("macOS password preparation could not be acknowledged");
        if !password_mutations().fail_admitted(&operation_id, kind, password.as_str()) {
            log::error!("macOS password acknowledgement failure could not be finalized");
        }
        IpcMutationResult::InternalFailure
    } else {
        let worker = spawn_password_mutation(operation_id.clone(), password, kind, permit);
        match worker.await {
            Ok(result) => result,
            Err(err) => {
                log::error!("macOS password mutation worker failed: {err}");
                IpcMutationResult::InternalFailure
            }
        }
    };
    PasswordMutationStatus::Complete(result)
}

#[cfg(target_os = "macos")]
async fn resolve_macos_service_owned_unattended_password_status(
    operation_id: String,
    status: PasswordMutationStatus,
) -> PasswordMutationStatus {
    let kind = PasswordMutationKind::ServiceOwned;
    let result = match status {
        PasswordMutationStatus::Complete(result) => result,
        PasswordMutationStatus::Prepared | PasswordMutationStatus::Pending => {
            match tokio::time::timeout(
                Duration::from_millis(SERVICE_IPC_REQUEST_TIMEOUT_MS),
                password_mutations().wait_for_complete(&operation_id, kind),
            )
            .await
            {
                Ok(Some(result)) => result,
                Ok(None) | Err(_) => return PasswordMutationStatus::Pending,
            }
        }
        PasswordMutationStatus::Unknown | PasswordMutationStatus::ShuttingDown => {
            IpcMutationResult::InternalFailure
        }
    };
    PasswordMutationStatus::Complete(result)
}

#[cfg(target_os = "windows")]
pub(crate) async fn handle_windows_service_owned_share_rdp_request(
    enable: bool,
    stream: &mut Connection,
) {
    let accepted = match authorize_windows_service_owned_share_rdp_requester(stream) {
        Some(requester) => match requester.commit_share_rdp_change(stream, enable) {
            Ok(()) => true,
            Err(err) => {
                log::warn!("Rejected Windows service-owned RDP session-sharing change: {err}");
                false
            }
        },
        None => false,
    };
    if !accepted {
        log::warn!("Rejected Windows service-owned RDP session-sharing change");
    }
    if let Err(err) = stream
        .send_service_response_timeout(
            &ServiceIpcResponse::ShareRdpSet { accepted },
            SERVICE_IPC_REQUEST_TIMEOUT_MS,
        )
        .await
    {
        log::warn!("Failed to send Windows service-owned RDP result: {err}");
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn handle_service_request(
    request: ServiceIpcRequest,
    stream: &mut Connection,
    _authorization: ServiceIpcRequesterAuthorization,
) {
    match request {
        #[cfg(target_os = "linux")]
        ServiceIpcRequest::IncomingRecordingPolicy {} => {
            let response = recording_policy::read_service_policy().await;
            if let Err(err) = stream.send_service_response_timeout(
                &response, SERVICE_IPC_REQUEST_TIMEOUT_MS,
            ).await {
                log::debug!("Failed to return incoming recording policy: {err}");
            }
        }
        #[cfg(target_os = "linux")]
        ServiceIpcRequest::IncomingRecordingSetting {} => {
            let response = recording_policy::read_service_setting().await;
            if let Err(err) = stream.send_service_response_timeout(
                &response, SERVICE_IPC_REQUEST_TIMEOUT_MS,
            ).await {
                log::debug!("Failed to return incoming recording setting: {err}");
            }
        }
        #[cfg(target_os = "linux")]
        ServiceIpcRequest::SetIncomingRecordingPolicy { operation_id, enabled } => {
            let response = recording_policy::set_service_policy(stream, operation_id, enabled).await;
            if let Err(err) = stream.send_service_response_timeout(
                &response, SERVICE_IPC_REQUEST_TIMEOUT_MS,
            ).await {
                log::debug!("Failed to return incoming recording policy outcome: {err}");
            }
        }
        #[cfg(target_os = "linux")]
        ServiceIpcRequest::IncomingRecordingPolicyChange { operation_id } => {
            let response = recording_policy::service_change_status(stream, operation_id).await;
            if let Err(err) = stream.send_service_response_timeout(
                &response, SERVICE_IPC_REQUEST_TIMEOUT_MS,
            ).await {
                log::debug!("Failed to return incoming recording policy outcome: {err}");
            }
        }
        ServiceIpcRequest::LivenessProbe {} => {
            if let Err(err) = stream
                .send_service_response_timeout(
                    &ServiceIpcResponse::Liveness {},
                    SERVICE_IPC_REQUEST_TIMEOUT_MS,
                )
                .await
            {
                log::debug!("Failed to send service IPC liveness response: {err}");
            }
        }
        #[cfg(target_os = "macos")]
        ServiceIpcRequest::EnsurePasswordRightReady {} => {
            let deadline = tokio::time::Instant::now()
                + std::time::Duration::from_millis(SERVICE_IPC_REQUEST_TIMEOUT_MS);
            let ready = macos_service_owned_password_authorization_right_is_ready(
                _authorization,
                stream,
                deadline,
            )
            .await;
            let response_timeout = match password::remaining_millis(deadline) {
                Ok(timeout) => timeout,
                Err(err) => {
                    log::warn!("macOS password-right readiness deadline expired: {err}");
                    return;
                }
            };
            if let Err(err) = stream
                .send_service_response_timeout(
                    &ServiceIpcResponse::PasswordRightReady { ready },
                    response_timeout,
                )
                .await
            {
                log::warn!("Failed to send macOS password-right readiness result: {err}");
            }
        }
    }
}

/// Connects to a local endpoint and waits while its queue is full. Any local account can fill the
/// queue of the root service, which empties it at once. The caller sets the deadline.
#[cfg(not(windows))]
async fn connect_unix_endpoint(path: &str) -> std::io::Result<ConnClient> {
    loop {
        match Endpoint::connect(path).await {
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                tokio::time::sleep(std::time::Duration::from_millis(1)).await
            }
            result => return result,
        }
    }
}

#[inline]
async fn connect_with_path(
    ms_timeout: u64,
    path: &str,
    postfix: &str,
) -> ResultType<ConnectionTmpl<ConnClient>> {
    #[cfg(target_os = "macos")]
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(ms_timeout);
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if matches!(
        postfix,
        password::USER_PASSWORD_IPC_POSTFIX | password::SERVICE_PASSWORD_IPC_POSTFIX
    ) {
        bail!("sensitive password endpoints require the raw transport");
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    if postfix == password::SERVICE_CREDENTIAL_IPC_POSTFIX {
        bail!("the service credential endpoint requires the raw transport");
    }
    #[cfg(windows)]
    {
        let client = timeout(ms_timeout, connect_windows_named_pipe(path)).await??;
        ensure_windows_ipc_server_matches_current(&client, postfix)?;
        let mut connection = if config::is_service_ipc_postfix(postfix)
            || postfix == WINDOWS_SERVICE_CREDENTIAL_IPC_POSTFIX
            || postfix == WINDOWS_SERVICE_MAIN_CONTROL_IPC_POSTFIX
            || postfix == WINDOWS_SERVICE_SAS_IPC_POSTFIX
        {
            ConnectionTmpl::new_protected_service(client)
        } else if postfix.is_empty() {
            ConnectionTmpl::new_main(client)
        } else if postfix == "_url" {
            ConnectionTmpl::new_desktop_url(client)
        } else if whiteboard_ipc_postfix_is_valid(postfix) {
            ConnectionTmpl::new_whiteboard(client)
        } else {
            ConnectionTmpl::new(client)
        };
        if postfix == "_cm" {
            connection.set_max_packet_length(CM_IPC_MAX_FRAME_BYTES);
        }
        return Ok(connection);
    }
    #[cfg(not(windows))]
    {
        #[cfg(target_os = "macos")]
        let connect_timeout = password::remaining_millis(deadline)?;
        #[cfg(not(target_os = "macos"))]
        let connect_timeout = ms_timeout;
        let client = timeout(connect_timeout, connect_unix_endpoint(path)).await??;
        let mut connection = if config::is_service_ipc_postfix(postfix) {
            ConnectionTmpl::new_protected_service(client)
        } else if postfix.is_empty() {
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            {
                ConnectionTmpl::new_main(client)
            }
            #[cfg(any(target_os = "android", target_os = "ios"))]
            {
                bail!("desktop main IPC is unavailable on mobile");
            }
        } else {
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            {
                if postfix == "_url" {
                    ConnectionTmpl::new_desktop_url(client)
                } else if whiteboard_ipc_postfix_is_valid(postfix) {
                    ConnectionTmpl::new_whiteboard(client)
                } else {
                    #[cfg(target_os = "linux")]
                    {
                        if postfix == "_pa" {
                            ConnectionTmpl::new_pulse_audio(client)
                        } else {
                            ConnectionTmpl::new(client)
                        }
                    }
                    #[cfg(not(target_os = "linux"))]
                    {
                        ConnectionTmpl::new(client)
                    }
                }
            }
            #[cfg(any(target_os = "android", target_os = "ios"))]
            {
                ConnectionTmpl::new(client)
            }
        };
        if postfix == "_cm" {
            connection.set_max_packet_length(CM_IPC_MAX_FRAME_BYTES);
        }
        #[cfg(target_os = "linux")]
        if config::is_service_ipc_postfix(postfix) {
            ensure_linux_root_service_connection(&connection, postfix)?;
        }
        #[cfg(target_os = "macos")]
        if config::is_service_ipc_postfix(postfix) {
            let authorization = ipc_auth::macos_service_server_authorization_snapshot(
                connection.inner.get_ref(),
                "macOS _service server",
            )?;
            authorize_macos_service_server_snapshot_for_task(authorization, deadline).await?;
            password::remaining_millis(deadline)?;
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let _ = postfix;
        Ok(connection)
    }
}

#[cfg(windows)]
async fn connect_windows_named_pipe(path: &str) -> std::io::Result<ConnClient> {
    loop {
        match open_windows_named_pipe_client(path) {
            Ok(client) => return Ok(client),
            Err(err) if err.raw_os_error() == Some(ERROR_PIPE_BUSY.0 as i32) => {}
            Err(err) => return Err(err),
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

#[cfg(windows)]
fn open_windows_named_pipe_client(path: &str) -> std::io::Result<ConnClient> {
    let wide_path: Vec<u16> = OsStr::new(path)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let flags = FILE_FLAGS_AND_ATTRIBUTES(
        FILE_FLAG_OVERLAPPED.0 | SECURITY_IDENTIFICATION.0 | SECURITY_SQOS_PRESENT.0,
    );
    let handle = match unsafe {
        CreateFileW(
            PCWSTR::from_raw(wide_path.as_ptr()),
            windows_named_pipe_client_access_mask(),
            FILE_SHARE_MODE(0),
            None,
            OPEN_EXISTING,
            flags,
            None,
        )
    } {
        Ok(handle) => handle,
        Err(_) => return Err(std::io::Error::last_os_error()),
    };
    // Tokio owns the handle even if registration fails.
    unsafe { ConnClient::from_raw_handle(handle.0 as RawHandle) }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[inline]
fn select_server_uid_for_user_main_ipc(
    server_uids: &[u32],
    active_uid: Option<u32>,
    prefer_root: bool,
) -> ResultType<u32> {
    let mut server_uids = server_uids.to_vec();
    server_uids.sort_unstable();
    server_uids.dedup();

    match server_uids.as_slice() {
        [] => {
            if let Some(uid) = active_uid {
                // If no `--server` processes are found but the active user is identifiable,
                // try the active user anyway because the main process may also listen on "" IPC.
                return Ok(uid);
            } else {
                bail!("No --server process found for user main IPC")
            }
        }
        [uid] => return Ok(*uid),
        _ => {}
    }

    if prefer_root && server_uids.contains(&0) {
        return Ok(0);
    }
    if let Some(active_uid) = active_uid.filter(|uid| server_uids.contains(uid)) {
        return Ok(active_uid);
    }
    bail!("Multiple --server processes found for user main IPC");
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn running_server_uids_for_current_exe() -> ResultType<Vec<u32>> {
    let current_exe = std::env::current_exe()?;
    let current_exe_path = std::fs::canonicalize(&current_exe)?;
    let current_pid = hbb_common::sysinfo::Pid::from_u32(std::process::id());
    let mut sys = hbb_common::sysinfo::System::new();
    sys.refresh_processes();
    let mut server_uids = Vec::new();
    for process in sys.processes().values() {
        if process.pid() == current_pid {
            continue;
        }
        if process.cmd().get(1).map_or(true, |arg| arg != "--server") {
            continue;
        }
        let Ok(process_path) = std::fs::canonicalize(process.exe()) else {
            continue;
        };
        if process_path != current_exe_path {
            continue;
        }
        let Some(uid) = process.user_id().map(|uid| **uid as u32) else {
            // Root CLI management commands need a stable matching `--server` target.
            // If this key process races during enumeration, failing the command is clearer
            // than silently skipping it; `--server` is not expected to exit frequently.
            bail!("Failed to read --server process uid");
        };
        server_uids.push(uid);
    }
    Ok(server_uids)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn user_main_ipc_server_uid() -> ResultType<u32> {
    let server_uids = running_server_uids_for_current_exe()?;
    #[cfg(target_os = "linux")]
    let prefer_root = crate::platform::linux::is_login_screen_wayland();
    #[cfg(target_os = "macos")]
    let prefer_root = false;
    select_server_uid_for_user_main_ipc(&server_uids, active_uid(), prefer_root)
}

pub async fn connect(ms_timeout: u64, postfix: &str) -> ResultType<ConnectionTmpl<ConnClient>> {
    #[cfg(target_os = "linux")]
    if whiteboard_ipc_postfix_is_valid(postfix) {
        return connect_with_path(
            ms_timeout,
            &linux_whiteboard_endpoint_address(postfix)?,
            postfix,
        )
        .await;
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if matches!(
        postfix,
        password::USER_PASSWORD_IPC_POSTFIX | password::SERVICE_PASSWORD_IPC_POSTFIX
    ) {
        bail!("sensitive password endpoints require the raw transport");
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    if postfix == password::SERVICE_CREDENTIAL_IPC_POSTFIX {
        bail!("the service credential endpoint requires the raw transport");
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let use_user_main_ipc = USE_USER_MAIN_IPC.with(|use_user_main| use_user_main.get());
        let is_user_main_endpoint = postfix.is_empty();
        let current_uid = unsafe { hbb_common::libc::geteuid() as u32 };
        let is_root_main_ipc = current_uid == 0
            && is_user_main_endpoint
            && use_user_main_ipc;
        let uid = if is_root_main_ipc {
            user_main_ipc_server_uid()?
        } else {
            current_uid
        };
        return connect_for_uid(ms_timeout, uid, postfix).await;
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        #[cfg(windows)]
        let path = windows_client_pipe_path(postfix);
        #[cfg(not(windows))]
        let path = Config::ipc_path(postfix);
        connect_with_path(ms_timeout, &path, postfix).await
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn connect_sensitive_unix(
    deadline: tokio::time::Instant,
    postfix: &str,
) -> ResultType<ConnClient> {
    let path = Config::ipc_path(postfix);
    let stream = timeout(
        password::remaining_millis(deadline)?,
        connect_unix_endpoint(&path),
    )
    .await??;
    match postfix {
        password::USER_PASSWORD_IPC_POSTFIX => {
            let expected_uid = unsafe { hbb_common::libc::geteuid() as u32 };
            ensure_user_owned_password_server_is_trusted(&stream, expected_uid)?;
        }
        password::SERVICE_PASSWORD_IPC_POSTFIX => {
            #[cfg(target_os = "linux")]
            {
                ensure_linux_root_service_stream(&stream, postfix)?;
            }
            #[cfg(target_os = "macos")]
            {
                let authorization = ipc_auth::macos_service_server_authorization_snapshot(
                    &stream,
                    "macOS service password server",
                )?;
                authorize_macos_service_server_snapshot_for_task(authorization, deadline).await?;
            }
        }
        _ => bail!("unsupported sensitive Unix IPC endpoint"),
    }
    password::remaining_millis(deadline)?;
    Ok(stream)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn main_ipc_request(request: MainIpcRequest, ms_timeout: u64) -> ResultType<MainIpcResponse> {
    timeout(ms_timeout, async {
        let stream = connect(ms_timeout, "").await?;
        main_ipc_request_on_stream(stream, request, ms_timeout).await
    })
    .await?
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn main_ipc_request_on_stream(
    mut stream: ConnectionTmpl<ConnClient>,
    request: MainIpcRequest,
    ms_timeout: u64,
) -> ResultType<MainIpcResponse> {
    stream
        .send_main_request_timeout(&request, ms_timeout)
        .await?;
    stream
        .next_main_response_timeout(ms_timeout)
        .await?
        .ok_or_else(|| hbb_common::anyhow::anyhow!("main IPC returned a malformed response"))
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn main_ipc_request_on_stream_deadline(
    mut stream: ConnectionTmpl<ConnClient>,
    request: MainIpcRequest,
    deadline: tokio::time::Instant,
) -> ResultType<MainIpcResponse> {
    stream
        .send_main_request_timeout(&request, password::remaining_millis(deadline)?)
        .await?;
    stream
        .next_main_response_timeout(password::remaining_millis(deadline)?)
        .await?
        .ok_or_else(|| hbb_common::anyhow::anyhow!("main IPC returned a malformed response"))
}

#[cfg(target_os = "windows")]
async fn connect_windows_cm_main(ms_timeout: u64) -> ResultType<ConnectionTmpl<ConnClient>> {
    // The connection manager answers to the server that launched it, which need not be the
    // installed one.
    let owner = windows_ipc_owner("", ipc_auth::windows_cm_was_launched_by_service()?);
    let path = windows_pipe_path("", owner);
    let client = timeout(ms_timeout, connect_windows_named_pipe(&path)).await??;
    ipc_auth::authenticate_windows_cm_main_server(&client)?;
    Ok(ConnectionTmpl::new_main(client))
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) async fn validate_cm_connection_authority(
    id: i32,
    conn_type: CmAuthConnType,
    cm_auth_token: &str,
) -> ResultType<CmConnectionAuthority> {
    if id <= 0 {
        bail!("invalid cm connection id");
    }
    if cm_auth_token.is_empty() {
        bail!("missing cm authority token");
    }

    let request = MainIpcRequest::ValidateCmConnection {
        id,
        conn_type,
        cm_auth_token: cm_auth_token.to_owned(),
    };
    #[cfg(target_os = "linux")]
    let response = {
        let stream = connect(1_000, "").await?;
        ipc_auth::authenticate_linux_cm_owner_stream(&stream)?;
        main_ipc_request_on_stream(stream, request, 1_000).await?
    };
    #[cfg(target_os = "windows")]
    let response = {
        let stream = connect_windows_cm_main(1_000).await?;
        main_ipc_request_on_stream(stream, request, 1_000).await?
    };
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    let response = main_ipc_request(request, 1_000).await?;
    match response {
        MainIpcResponse::CmConnectionValidation(result) => Ok(result),
        _ => bail!("invalid cm authority validation response"),
    }
}

#[cfg(target_os = "linux")]
async fn validate_pulse_audio_start_authority(
    peer: &LinuxProcessIdentity,
    token: &str,
) -> ResultType<()> {
    if token.is_empty() {
        bail!("missing pulse audio capture authority token");
    }
    if peer.pid() == std::process::id() {
        if let Ok(current) = current_linux_process_identity() {
            if &current == peer
                && crate::audio_service::validate_pa_capture_authority(token, peer)
            {
                return Ok(());
            }
        }
        bail!("local pulse audio capture authority rejected");
    }

    let expected_owner = ipc_auth::linux_cm_owner_identity()?;
    if &expected_owner != peer {
        bail!("pulse audio capture owner is not the connection-manager launch parent");
    }
    let stream = connect_for_uid(1_000, peer.uid(), "").await?;
    ensure_linux_process_identity_matches(&stream, peer, "")?;
    match main_ipc_request_on_stream(
        stream,
        MainIpcRequest::ValidatePulseAudioStart {
            token: token.to_owned(),
        },
        1_000,
    )
    .await?
    {
        MainIpcResponse::PulseAudioStartValidation(true) => Ok(()),
        MainIpcResponse::PulseAudioStartValidation(false) => {
            bail!("pulse audio capture authority rejected")
        }
        _ => bail!("invalid pulse audio capture authority validation response"),
    }
}

#[cfg(target_os = "linux")]
fn validate_pulse_audio_requester<T>(stream: &ConnectionTmpl<T>) -> ResultType<LinuxProcessIdentity>
where
    T: AsyncRead + AsyncWrite + std::marker::Unpin + std::os::unix::io::AsRawFd,
{
    let peer = ipc_auth::linux_kernel_peer_process_identity(stream, "_pa")?;
    if peer.pid() == std::process::id() {
        if current_linux_process_identity()? != peer {
            bail!("local pulse audio capture requester changed");
        }
    } else if ipc_auth::linux_cm_owner_identity()? != peer {
        bail!("pulse audio capture owner is not the connection-manager launch parent");
    }
    Ok(peer)
}

#[cfg(target_os = "linux")]
async fn validate_pulse_audio_capture_request<T>(
    stream: &ConnectionTmpl<T>,
    token: &str,
) -> ResultType<LinuxProcessIdentity>
where
    T: AsyncRead + AsyncWrite + std::marker::Unpin + std::os::unix::io::AsRawFd,
{
    let peer = validate_pulse_audio_requester(stream)?;
    validate_pulse_audio_start_authority(&peer, token).await?;
    Ok(peer)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub async fn connect_for_uid(
    ms_timeout: u64,
    uid: u32,
    postfix: &str,
) -> ResultType<ConnectionTmpl<ConnClient>> {
    let path = Config::ipc_path_for_uid(uid, postfix);
    let connection = connect_with_path(ms_timeout, &path, postfix).await?;
    #[cfg(target_os = "linux")]
    if postfix.is_empty()
        && (connection.peer_uid() != Some(uid)
            || connection.peer_pid().map_or(true, |pid| pid == 0))
    {
        bail!("Linux main IPC server principal does not match endpoint uid {uid}");
    }
    Ok(connection)
}

#[cfg(target_os = "linux")]
#[path = "ipc/pulse_audio.rs"]
mod pulse_audio;
#[cfg(target_os = "linux")]
pub use self::pulse_audio::start_pa;
pub struct ConnectionTmpl<T> {
    inner: IpcFrameReader<T>,
    write_incomplete: bool,
}

pub type Connection = ConnectionTmpl<Conn>;

#[cfg(target_os = "linux")]
pub(crate) type WhiteboardConnection = ConnectionTmpl<tokio::net::UnixStream>;
#[cfg(not(any(target_os = "linux", target_os = "android", target_os = "ios")))]
pub(crate) type WhiteboardConnection = Connection;

impl<T> ConnectionTmpl<T>
where
    T: AsyncRead + AsyncWrite + std::marker::Unpin,
{
    pub fn new(conn: T) -> Self {
        Self {
            inner: IpcFrameReader::new(conn, BytesCodec::new()),
            write_incomplete: false,
        }
    }

    fn new_with_max_packet_length(conn: T, max_packet_length: usize) -> Self {
        let mut codec = BytesCodec::new();
        codec.set_max_packet_length(max_packet_length);
        Self {
            inner: IpcFrameReader::new(conn, codec),
            write_incomplete: false,
        }
    }

    pub(crate) fn new_protected_service(conn: T) -> Self {
        Self::new_with_max_packet_length(conn, SERVICE_IPC_MAX_FRAME_BYTES)
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn new_pulse_audio(conn: T) -> Self {
        Self::new_with_max_packet_length(conn, PULSE_AUDIO_IPC_MAX_FRAME_BYTES)
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(crate) fn new_whiteboard(conn: T) -> Self {
        Self::new_with_max_packet_length(conn, WHITEBOARD_IPC_MAX_FRAME_BYTES)
    }

    pub(crate) fn new_desktop_url(conn: T) -> Self {
        Self::new_with_max_packet_length(conn, DESKTOP_URL_IPC_MAX_FRAME_BYTES)
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(crate) fn new_main(conn: T) -> Self {
        Self::new_with_max_packet_length(conn, MAIN_IPC_MAX_FRAME_BYTES)
    }

    async fn send_json<S: serde::Serialize>(&mut self, value: &S) -> ResultType<()> {
        struct FrameWriter {
            bytes: Vec<u8>,
            limit: usize,
        }

        impl std::io::Write for FrameWriter {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                if bytes.len() > self.limit.saturating_sub(self.bytes.len()) {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "outbound IPC frame exceeds codec limit",
                    ));
                }
                let required = self.bytes.len() + bytes.len();
                if required > self.bytes.capacity() {
                    let capacity = self.bytes.capacity().saturating_mul(2).max(required).min(self.limit);
                    self.bytes.try_reserve_exact(capacity - self.bytes.len()).map_err(|_| {
                        std::io::Error::new(std::io::ErrorKind::Other, "IPC frame allocation failed")
                    })?;
                }
                self.bytes.extend_from_slice(bytes);
                Ok(bytes.len())
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        // Enforce the encoded-byte budget while serializing. Only a complete
        // accepted frame may enter the transport.
        let mut frame = FrameWriter {
            bytes: Vec::new(),
            limit: self.inner.decoder().max_packet_length(),
        };
        serde_json::to_writer(&mut frame, value)?;
        self.send_raw(bytes::Bytes::from(frame.bytes)).await
    }

    pub(crate) async fn send_json_timeout<S: serde::Serialize>(
        &mut self,
        value: &S,
        ms_timeout: u64,
    ) -> ResultType<()> {
        timeout(ms_timeout, self.send_json(value)).await??;
        Ok(())
    }

    async fn next_json<D: serde::de::DeserializeOwned>(&mut self) -> ResultType<Option<D>> {
        let Some(bytes) = self.inner.next().await else {
            bail!("reset by the peer");
        };
        let bytes = bytes?;
        let Ok(text) = std::str::from_utf8(&bytes) else {
            return Ok(None);
        };
        Ok(serde_json::from_str(text).ok())
    }

    async fn next_json_strict<D: serde::de::DeserializeOwned>(&mut self) -> ResultType<D> {
        let Some(bytes) = self.inner.next().await else {
            bail!("reset by the peer");
        };
        let bytes = bytes?;
        Ok(serde_json::from_slice(&bytes)?)
    }

    pub async fn send(&mut self, data: &Data) -> ResultType<()> {
        self.send_json(data).await
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    async fn send_main_request_timeout(
        &mut self,
        request: &MainIpcRequest,
        ms_timeout: u64,
    ) -> ResultType<()> {
        self.send_json_timeout(request, ms_timeout).await
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    async fn next_main_timeout(&mut self, ms_timeout: u64) -> ResultType<Option<MainIpcRequest>> {
        Ok(timeout(ms_timeout, self.next_json()).await??)
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    async fn next_main_response_timeout(
        &mut self,
        ms_timeout: u64,
    ) -> ResultType<Option<MainIpcResponse>> {
        let response: Option<MainIpcResponse> = timeout(ms_timeout, self.next_json()).await??;
        response.map(MainIpcResponse::validate).transpose()
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(crate) async fn send_service_request_timeout(
        &mut self,
        request: &ServiceIpcRequest,
        ms_timeout: u64,
    ) -> ResultType<()> {
        self.send_json_timeout(request, ms_timeout).await
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(crate) async fn next_service_request_timeout(
        &mut self,
        ms_timeout: u64,
    ) -> ResultType<Option<ServiceIpcRequest>> {
        Ok(timeout(ms_timeout, self.next_json()).await??)
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(crate) async fn send_service_response_timeout(
        &mut self,
        response: &ServiceIpcResponse,
        ms_timeout: u64,
    ) -> ResultType<()> {
        self.send_json_timeout(response, ms_timeout).await
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(crate) async fn next_service_response_timeout(
        &mut self,
        ms_timeout: u64,
    ) -> ResultType<Option<ServiceIpcResponse>> {
        Ok(timeout(ms_timeout, self.next_json()).await??)
    }
    #[cfg(target_os = "linux")]
    pub(crate) async fn send_pulse_audio_request_timeout(
        &mut self,
        request: &LinuxPulseAudioIpcRequest,
        ms_timeout: u64,
    ) -> ResultType<()> {
        self.send_json_timeout(request, ms_timeout).await
    }
    #[cfg(target_os = "linux")]
    pub(crate) async fn next_pulse_audio_request_timeout(
        &mut self,
        ms_timeout: u64,
    ) -> ResultType<Option<LinuxPulseAudioIpcRequest>> {
        Ok(timeout(ms_timeout, self.next_json()).await??)
    }
    #[cfg(target_os = "linux")]
    pub(crate) async fn send_pulse_audio_frame_timeout(
        &mut self,
        data: Bytes,
        ms_timeout: u64,
    ) -> ResultType<()> {
        if !data.is_empty() && data.len() != PULSE_AUDIO_IPC_AUDIO_FRAME_BYTES {
            bail!(
                "invalid outbound PulseAudio IPC frame length: frame={}, expected={}",
                data.len(),
                PULSE_AUDIO_IPC_AUDIO_FRAME_BYTES
            );
        }
        timeout(ms_timeout, self.send_raw(data)).await??;
        Ok(())
    }
    #[cfg(target_os = "linux")]
    pub(crate) async fn next_pulse_audio_frame_timeout(
        &mut self,
        ms_timeout: u64,
    ) -> ResultType<Option<bytes::BytesMut>> {
        let frame = match tokio::time::timeout(
            std::time::Duration::from_millis(ms_timeout),
            self.inner.next(),
        )
        .await
        {
            Err(_) => return Ok(None),
            Ok(Some(Ok(frame))) => frame,
            Ok(Some(Err(err))) => return Err(err.into()),
            Ok(None) => bail!("reset by the peer"),
        };
        if !frame.is_empty() && frame.len() != PULSE_AUDIO_IPC_AUDIO_FRAME_BYTES {
            bail!(
                "invalid inbound PulseAudio IPC frame length: frame={}, expected={}",
                frame.len(),
                PULSE_AUDIO_IPC_AUDIO_FRAME_BYTES
            );
        }
        Ok(Some(frame))
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(crate) async fn send_whiteboard_owner_handshake_timeout(
        &mut self,
        message: &WhiteboardOwnerHandshake,
        ms_timeout: u64,
    ) -> ResultType<()> {
        self.send_json_timeout(message, ms_timeout).await
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(crate) async fn next_whiteboard_owner_handshake_timeout(
        &mut self,
        ms_timeout: u64,
    ) -> ResultType<WhiteboardOwnerHandshake> {
        Ok(timeout(ms_timeout, self.next_json_strict()).await??)
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(crate) async fn send_whiteboard_helper_handshake_timeout(
        &mut self,
        message: &WhiteboardHelperHandshake,
        ms_timeout: u64,
    ) -> ResultType<()> {
        self.send_json_timeout(message, ms_timeout).await
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(crate) async fn next_whiteboard_helper_handshake_timeout(
        &mut self,
        ms_timeout: u64,
    ) -> ResultType<WhiteboardHelperHandshake> {
        Ok(timeout(ms_timeout, self.next_json_strict()).await??)
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(crate) async fn send_whiteboard_command_timeout(
        &mut self,
        command: &WhiteboardIpcCommand,
        ms_timeout: u64,
    ) -> ResultType<()> {
        self.send_json_timeout(command, ms_timeout).await
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(crate) async fn next_whiteboard_command_timeout(
        &mut self,
        ms_timeout: u64,
    ) -> ResultType<Option<WhiteboardIpcCommand>> {
        match tokio::time::timeout(
            std::time::Duration::from_millis(ms_timeout),
            self.next_json_strict(),
        )
        .await
        {
            Ok(result) => result.map(Some),
            Err(_) => Ok(None),
        }
    }
    pub(crate) async fn send_desktop_url_request_timeout(
        &mut self,
        request: &DesktopUrlIpcRequest,
        ms_timeout: u64,
    ) -> ResultType<()> {
        self.send_json_timeout(request, ms_timeout).await
    }
    pub(crate) async fn next_desktop_url_request_timeout(
        &mut self,
        ms_timeout: u64,
    ) -> ResultType<DesktopUrlIpcRequest> {
        Ok(timeout(ms_timeout, self.next_json_strict()).await??)
    }
    #[cfg(target_os = "windows")]
    pub(crate) async fn send_windows_service_sas_request_timeout(
        &mut self,
        request: &WindowsServiceSasIpcRequest,
        ms_timeout: u64,
    ) -> ResultType<()> {
        self.send_json_timeout(request, ms_timeout).await
    }
    #[cfg(target_os = "windows")]
    pub(crate) async fn next_windows_service_sas_request_timeout(
        &mut self,
        ms_timeout: u64,
    ) -> ResultType<Option<WindowsServiceSasIpcRequest>> {
        Ok(timeout(ms_timeout, self.next_json()).await??)
    }
    #[cfg(target_os = "windows")]
    pub(crate) async fn send_windows_service_sas_response_timeout(
        &mut self,
        response: &WindowsServiceSasIpcResponse,
        ms_timeout: u64,
    ) -> ResultType<()> {
        self.send_json_timeout(response, ms_timeout).await
    }
    #[cfg(target_os = "windows")]
    pub(crate) async fn next_windows_service_sas_response_timeout(
        &mut self,
        ms_timeout: u64,
    ) -> ResultType<Option<WindowsServiceSasIpcResponse>> {
        Ok(timeout(ms_timeout, self.next_json()).await??)
    }
    #[cfg(target_os = "windows")]
    async fn send_windows_service_credential_request_timeout(
        &mut self,
        request: &WindowsServiceCredentialRequest,
        ms_timeout: u64,
    ) -> ResultType<()> {
        self.send_json_timeout(request, ms_timeout).await
    }
    #[cfg(target_os = "windows")]
    async fn next_windows_service_credential_request_timeout(
        &mut self,
        ms_timeout: u64,
    ) -> ResultType<Option<WindowsServiceCredentialRequest>> {
        Ok(timeout(ms_timeout, self.next_json()).await??)
    }
    #[cfg(target_os = "windows")]
    async fn send_windows_service_credential_response_timeout(
        &mut self,
        response: &WindowsServiceCredentialResponse,
        ms_timeout: u64,
    ) -> ResultType<()> {
        self.send_json_timeout(response, ms_timeout).await
    }
    #[cfg(target_os = "windows")]
    async fn next_windows_service_credential_response_timeout(
        &mut self,
        ms_timeout: u64,
    ) -> ResultType<Option<WindowsServiceCredentialResponse>> {
        Ok(timeout(ms_timeout, self.next_json()).await??)
    }
    #[cfg(target_os = "windows")]
    async fn send_windows_service_control_request_timeout(
        &mut self,
        request: &WindowsServiceControlRequest,
        ms_timeout: u64,
    ) -> ResultType<()> {
        self.send_json_timeout(request, ms_timeout).await
    }
    #[cfg(target_os = "windows")]
    async fn next_windows_service_control_request_timeout(
        &mut self,
        ms_timeout: u64,
    ) -> ResultType<Option<WindowsServiceControlRequest>> {
        Ok(timeout(ms_timeout, self.next_json()).await??)
    }
    #[cfg(target_os = "windows")]
    async fn send_windows_service_control_response_timeout(
        &mut self,
        response: &WindowsServiceControlResponse,
        ms_timeout: u64,
    ) -> ResultType<()> {
        self.send_json_timeout(response, ms_timeout).await
    }
    #[cfg(target_os = "windows")]
    async fn next_windows_service_control_response_timeout(
        &mut self,
        ms_timeout: u64,
    ) -> ResultType<Option<WindowsServiceControlResponse>> {
        Ok(timeout(ms_timeout, self.next_json()).await??)
    }

    pub(crate) fn set_max_packet_length(&mut self, max_packet_length: usize) {
        self.inner
            .decoder_mut()
            .set_max_packet_length(max_packet_length);
    }

    pub async fn next_timeout(&mut self, ms_timeout: u64) -> ResultType<Option<Data>> {
        Ok(timeout(ms_timeout, self.next()).await??)
    }

    pub async fn next(&mut self) -> ResultType<Option<Data>> {
        self.next_json().await
    }

    pub async fn send_raw(&mut self, data: Bytes) -> ResultType<()> {
        use bytes::Buf;
        use tokio::io::AsyncWriteExt;

        if self.write_incomplete {
            bail!("previous IPC frame write did not complete");
        }
        let max_packet_length = self.inner.decoder().max_packet_length();
        if data.len() > max_packet_length {
            bail!(
                "outbound raw IPC frame exceeds codec limit: frame={}, limit={}",
                data.len(),
                max_packet_length
            );
        }
        let (header, width) = BytesCodec::encode_header(data.len())?;
        let mut frame = (&header[..width]).chain(data);
        // Cancellation or an I/O error discards this frame's remaining bytes.
        // No later frame may be appended unless this write and flush complete.
        self.write_incomplete = true;
        let writer = self.inner.get_mut();
        writer.write_all_buf(&mut frame).await?;
        writer.flush().await?;
        self.write_incomplete = false;
        Ok(())
    }

    pub async fn next_raw(&mut self) -> ResultType<bytes::BytesMut> {
        match self.inner.next().await {
            Some(result) => Ok(result?),
            None => bail!("reset by the peer"),
        }
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(crate) async fn wait_whiteboard_helper_eof(&mut self) -> ResultType<()> {
        match self.inner.next().await {
            None => Ok(()),
            Some(Err(err)) => Err(err.into()),
            Some(Ok(_)) => bail!("whiteboard helper sent unexpected bytes instead of retiring"),
        }
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn write_response_with_deadline<T, S>(
    stream: &mut ConnectionTmpl<T>,
    response: &S,
    context: &str,
) -> bool
where
    T: AsyncRead + AsyncWrite + std::marker::Unpin,
    S: serde::Serialize,
{
    match stream
        .send_json_timeout(response, MAIN_IPC_TRANSACTION_TIMEOUT_MS)
        .await
    {
        Ok(()) => true,
        Err(err) => {
            log::warn!("{context} response failed: {err}");
            false
        }
    }
}

#[cfg(target_os = "windows")]
async fn write_windows_service_credential_response_with_deadline(
    stream: &mut Connection,
    response: &WindowsServiceCredentialResponse,
    context: &str,
) -> bool {
    match stream
        .send_windows_service_credential_response_timeout(
            response,
            MAIN_IPC_TRANSACTION_TIMEOUT_MS,
        )
        .await
    {
        Ok(()) => true,
        Err(err) => {
            log::warn!("{context} response failed: {err}");
            false
        }
    }
}

#[cfg(target_os = "windows")]
async fn write_windows_service_control_response_with_deadline(
    stream: &mut Connection,
    response: &WindowsServiceControlResponse,
    context: &str,
) -> bool {
    match stream
        .send_windows_service_control_response_timeout(response, MAIN_IPC_TRANSACTION_TIMEOUT_MS)
        .await
    {
        Ok(()) => true,
        Err(err) => {
            log::warn!("{context} response failed: {err}");
            false
        }
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tokio::main(flavor = "current_thread")]
pub async fn get_config(name: &str) -> ResultType<Option<String>> {
    get_config_async(name, 1_000).await
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn get_config_async(name: &str, ms_timeout: u64) -> ResultType<Option<String>> {
    let Some(key) = main_config_key(name) else {
        return Ok(None);
    };
    match main_ipc_request(MainIpcRequest::Config(key), ms_timeout).await? {
        MainIpcResponse::Config {
            key: response_key,
            value,
        } if response_key == key => Ok(value),
        _ => bail!("invalid main IPC config response"),
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn main_config_key(name: &str) -> Option<MainConfigKey> {
    match name {
        "permanent-password-set" => Some(MainConfigKey::PermanentPasswordSet {}),
        "permanent-password-user-owned-writable" => {
            Some(MainConfigKey::UserOwnedPermanentPasswordWritable {})
        }
        "hide_cm" => Some(MainConfigKey::HideConnectionManager {}),
        "voice-call-input" => Some(MainConfigKey::VoiceCallInput {}),
        "direct-listener-bound" => Some(MainConfigKey::DirectListenerBound {}),
        _ => None,
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn connect_user_owned_password_main(
    ms_timeout: u64,
) -> ResultType<ConnectionTmpl<ConnClient>> {
    let connection = connect(ms_timeout, "").await?;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    ensure_user_owned_main_server_is_trusted(&connection)?;
    Ok(connection)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn connect_user_owned_password_stream(
    deadline: tokio::time::Instant,
) -> ResultType<ConnClient> {
    connect_sensitive_unix(deadline, password::USER_PASSWORD_IPC_POSTFIX).await
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn complete_main_password_mutation(
    operation_id: String,
    mutation: MainPasswordMutationRequest<'_>,
    ms_timeout: u64,
) -> ResultType<PasswordMutationOutcome> {
    let service_owned = mutation.is_service_owned();
    let value = mutation.value();
    let operation_uuid = hbb_common::uuid::Uuid::parse_str(&operation_id)
        .map_err(|err| hbb_common::anyhow::anyhow!("invalid password operation UUID: {err}"))?;
    let mut query_only = false;
    let mut recovery_required = service_owned;
    let recovery_deadline = tokio::time::Instant::now() + PASSWORD_MUTATION_RECOVERY_TIMEOUT;
    loop {
        #[cfg(target_os = "linux")]
        if service_owned && crate::platform::linux::service_owned_children_are_absent()? {
            // The supervisor counted every launch before fork and joined every child.
            // Persistence precedes this observation; a later launch bootstraps that state.
            return Ok(PasswordMutationOutcome::Applied);
        }
        if recovery_required && tokio::time::Instant::now() >= recovery_deadline {
            return Ok(PasswordMutationOutcome::Uncertain);
        }
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(ms_timeout);
        if query_only {
            let remaining = match password::remaining_millis(deadline) {
                Ok(remaining) => remaining,
                Err(err) if !recovery_required => return Err(err),
                Err(err) => {
                    log::warn!("Retrying admitted password mutation after status deadline: {err}");
                    hbb_common::sleep(0.1).await;
                    continue;
                }
            };
            let stream = if service_owned {
                #[cfg(target_os = "linux")]
                {
                    let stream = {
                        let _scope = UserMainIpcScope::new();
                        connect(remaining, "").await
                    };
                    match stream {
                        Ok(stream) => {
                            if let Err(err) = authenticate_linux_service_owned_main_server(&stream)
                            {
                                log::warn!(
                                    "Retrying admitted password mutation after child identity failure: {err}"
                                );
                                hbb_common::sleep(0.1).await;
                                continue;
                            }
                            if let Err(err) = password::remaining_millis(deadline) {
                                log::warn!(
                                    "Retrying admitted password mutation after child proof exceeded its deadline: {err}"
                                );
                                hbb_common::sleep(0.1).await;
                                continue;
                            }
                            stream
                        }
                        Err(err) => {
                            log::warn!(
                                "Retrying accepted password mutation after reconnect failure: {err}"
                            );
                            hbb_common::sleep(0.1).await;
                            continue;
                        }
                    }
                }
                #[cfg(not(target_os = "linux"))]
                {
                    bail!("service-owned main password mutation is unsupported on this platform");
                }
            } else {
                match connect_user_owned_password_main(remaining).await
                {
                    Ok(stream) => stream,
                    Err(err) if !recovery_required => return Err(err),
                    Err(err) => {
                        log::warn!(
                            "Retrying accepted password mutation after reconnect failure: {err}"
                        );
                        hbb_common::sleep(0.1).await;
                        continue;
                    }
                }
            };
            let response = main_ipc_request_on_stream_deadline(
                stream,
                MainIpcRequest::PasswordMutationStatus {
                    operation_id: operation_id.clone(),
                },
                deadline,
            )
            .await;
            let response = match response {
                Ok(MainIpcResponse::PasswordMutation(status)) => status,
                Ok(_) => {
                    log::warn!("Retrying password mutation after an invalid status response");
                    hbb_common::sleep(0.1).await;
                    continue;
                }
                Err(err) => {
                    log::warn!("Retrying password mutation until its final state is known: {err}");
                    hbb_common::sleep(0.1).await;
                    continue;
                }
            };
            match windows_credential_client_decision(response, recovery_required) {
                WindowsCredentialClientDecision::Continue => {
                    recovery_required = true;
                    query_only = matches!(
                        response,
                        PasswordMutationStatus::Prepared | PasswordMutationStatus::Pending
                    );
                }
                WindowsCredentialClientDecision::Applied => {
                    return Ok(PasswordMutationOutcome::Applied)
                }
                WindowsCredentialClientDecision::Rejected => {
                    return Ok(PasswordMutationOutcome::Denied)
                }
                WindowsCredentialClientDecision::InternalFailure => {
                    return Ok(PasswordMutationOutcome::Failed)
                }
                WindowsCredentialClientDecision::NotAdmitted => {
                    return Ok(if recovery_required {
                        PasswordMutationOutcome::Uncertain
                    } else {
                        PasswordMutationOutcome::Failed
                    });
                }
            }
            hbb_common::sleep(0.05).await;
            continue;
        }

        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let response: ResultType<PasswordMutationStatus> = if service_owned {
            #[cfg(target_os = "linux")]
            {
                let writer = match LinuxServiceOwnedPasswordReplicaWriter::connect(deadline).await {
                    Ok(writer) => writer,
                    Err(err) => {
                        log::warn!("Retrying admitted password mutation after child identity failure: {err}");
                        hbb_common::sleep(0.1).await;
                        continue;
                    }
                };
                let replica = match &mutation {
                    MainPasswordMutationRequest::ServiceOwnedRuntimePrs(replica) => *replica,
                    MainPasswordMutationRequest::UserOwned(_) => {
                        bail!("service-owned password mutation has no typed runtime PRS")
                    }
                };
                match writer.begin(operation_uuid, replica, deadline).await {
                    LinuxServiceOwnedPasswordReplicaAttempt::Status(status) => Ok(status),
                    LinuxServiceOwnedPasswordReplicaAttempt::NotSent(err) => Err(err),
                    LinuxServiceOwnedPasswordReplicaAttempt::Uncertain(err) => {
                        recovery_required = true;
                        Err(err)
                    }
                }
            }
            #[cfg(not(target_os = "linux"))]
            {
                bail!("service-owned main password mutation is unsupported on this platform");
            }
        } else {
            let mut stream = match connect_user_owned_password_stream(deadline).await {
                Ok(stream) => stream,
                Err(err) if !recovery_required => return Err(err),
                Err(err) => {
                    log::warn!(
                        "Retrying accepted password mutation after reconnect failure: {err}"
                    );
                    hbb_common::sleep(0.1).await;
                    continue;
                }
            };
            match password::send_request_unix(&mut stream, operation_uuid, value, None, deadline)
                .await
            {
                Ok(()) => {
                    match password::receive_status_unix(&mut stream, operation_uuid, deadline).await
                    {
                        Ok(status) => Ok(status),
                        Err(err) => {
                            recovery_required = true;
                            Err(err)
                        }
                    }
                }
                Err(password::UnixSensitivePasswordSendError::NotSent(err))
                    if !recovery_required =>
                {
                    return Err(err)
                }
                Err(password::UnixSensitivePasswordSendError::NotSent(err)) => Err(err),
                Err(password::UnixSensitivePasswordSendError::Uncertain(err)) => {
                    recovery_required = true;
                    Err(err)
                }
            }
        };
        #[cfg(target_os = "windows")]
        let response = match crate::platform::windows::transact_sensitive_password(
            password::USER_PASSWORD_IPC_POSTFIX,
            operation_uuid,
            value,
            std::time::Duration::from_millis(ms_timeout),
        )
        .await
        {
            crate::platform::windows::WindowsSensitivePasswordAttempt::Status(status) => Ok(status),
            crate::platform::windows::WindowsSensitivePasswordAttempt::NotSent(err)
                if !recovery_required =>
            {
                return Err(hbb_common::anyhow::anyhow!(err));
            }
            crate::platform::windows::WindowsSensitivePasswordAttempt::NotSent(err) => {
                Err(hbb_common::anyhow::anyhow!(err))
            }
            crate::platform::windows::WindowsSensitivePasswordAttempt::Uncertain(err) => {
                recovery_required = true;
                Err(hbb_common::anyhow::anyhow!(err))
            }
        };
        let response = match response {
            Ok(status) => status,
            Err(err) => {
                log::warn!("Retrying password mutation until its final state is known: {err}");
                hbb_common::sleep(0.1).await;
                continue;
            }
        };
        match windows_credential_client_decision(response, recovery_required) {
            WindowsCredentialClientDecision::Continue => {
                recovery_required = true;
                query_only = matches!(
                    response,
                    PasswordMutationStatus::Prepared | PasswordMutationStatus::Pending
                );
            }
            WindowsCredentialClientDecision::Applied => return Ok(PasswordMutationOutcome::Applied),
            WindowsCredentialClientDecision::Rejected => return Ok(PasswordMutationOutcome::Denied),
            WindowsCredentialClientDecision::InternalFailure => {
                return Ok(PasswordMutationOutcome::Failed)
            }
            WindowsCredentialClientDecision::NotAdmitted => {
                return Ok(if recovery_required {
                    PasswordMutationOutcome::Uncertain
                } else {
                    PasswordMutationOutcome::Failed
                });
            }
        }
        hbb_common::sleep(0.05).await;
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tokio::main(flavor = "current_thread")]
async fn user_owned_permanent_password_is_writable() -> ResultType<bool> {
    let ms_timeout = 1_000;
    let stream = connect_user_owned_password_main(ms_timeout).await?;
    match main_ipc_request_on_stream(
        stream,
        MainIpcRequest::Config(MainConfigKey::UserOwnedPermanentPasswordWritable {}),
        ms_timeout,
    )
    .await?
    {
        MainIpcResponse::Config {
            key: MainConfigKey::UserOwnedPermanentPasswordWritable {},
            value,
        } => Ok(value.as_deref().is_some_and(|value| value.trim() == "Y")),
        _ => bail!("invalid user-owned password capability response"),
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn set_voice_call_input_device_async(value: String) -> ResultType<()> {
    match main_ipc_request(MainIpcRequest::SetVoiceCallInput(value), 1_000).await? {
        MainIpcResponse::VoiceCallInputSet(IpcMutationResult::Applied) => Ok(()),
        MainIpcResponse::VoiceCallInputSet(IpcMutationResult::Rejected) => {
            bail!("voice-call input change was rejected by daemon")
        }
        MainIpcResponse::VoiceCallInputSet(IpcMutationResult::InternalFailure) => {
            bail!("voice-call input change failed internally")
        }
        _ => bail!("invalid voice-call input response"),
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tokio::main(flavor = "current_thread")]
pub async fn set_voice_call_input_device(value: String) -> ResultType<()> {
    set_voice_call_input_device_async(value).await
}

#[cfg(target_os = "macos")]
pub async fn refresh_macos_service_owned_permanent_password_snapshot(
    ms_timeout: u64,
) -> ResultType<bool> {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(ms_timeout);
    let receiver = MacosServiceOwnedCredentialReplicaReceiver::connect(deadline).await?;
    let admission = receiver.receive_and_admit(deadline).await?;
    admission.install()
}

#[cfg(target_os = "linux")]
pub async fn refresh_linux_service_owned_permanent_password_snapshot(
    ms_timeout: u64,
) -> ResultType<bool> {
    if !crate::common::is_service_owned_server_process() {
        bail!("Linux service credential snapshots require the exact service-owned server role");
    }
    if crate::platform::linux::service_child_is_unsupervised_recovery_fixture() {
        Config::set_permanent_password_prs_for_runtime("")?;
        return Ok(false);
    }
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(ms_timeout);
    let receiver = LinuxServiceOwnedCredentialReplicaReceiver::connect(deadline).await?;
    let admission = receiver.receive_and_admit(deadline).await?;
    admission.install()
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn is_permanent_password_set() -> bool {
    match get_config("permanent-password-set") {
        Ok(Some(v)) => {
            let v = v.trim();
            return v == "Y";
        }
        Ok(None) => {
            // No response/value (timeout).
        }
        Err(_) => {
            // Connection error.
        }
    }
    log::warn!("Failed to query permanent password state from daemon");
    false
}

/// T1 / BR-4 (verify-ground-truth): query the daemon (`--server`) for the REAL direct-listener
/// state over the main "" IPC channel. Used by the desktop GUI, which runs in a SEPARATE process
/// from the `--server` that binds :21118 (so reading its own `direct_service` atomic would always
/// yield false). A dead/wedged service (the "" channel is unreachable → `get_config` errors) and a
/// parked/rebinding listener (atomic false in the daemon) both correctly read as NOT bound, so the
/// desktop "Reachable on :21118" status can never over-claim.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn get_direct_listener_bound() -> bool {
    matches!(get_config("direct-listener-bound"), Ok(Some(v)) if v.trim() == "true")
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn can_set_user_owned_permanent_password() -> bool {
    matches!(user_owned_permanent_password_is_writable(), Ok(true))
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn set_user_owned_permanent_password(v: String) -> ResultType<()> {
    set_user_owned_permanent_password_sensitive(SensitivePassword::new(v))?.into_result()
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn set_user_owned_permanent_password_sensitive(
    v: SensitivePassword,
) -> ResultType<PasswordMutationOutcome> {
    validate_unattended_password_value(&v)?;
    if Config::is_disable_change_permanent_password() {
        return Ok(PasswordMutationOutcome::Denied);
    }
    set_user_owned_permanent_password_with_ack_sensitive(v)
}

#[cfg(target_os = "linux")]
pub fn can_request_service_owned_unattended_password_change() -> bool {
    crate::platform::is_installed()
}

#[cfg(target_os = "windows")]
pub fn can_request_service_owned_unattended_password_change() -> bool {
    crate::platform::is_installed()
}

#[cfg(target_os = "macos")]
pub fn can_request_service_owned_unattended_password_change() -> bool {
    crate::platform::is_installed()
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
pub fn can_request_service_owned_unattended_password_change() -> bool {
    false
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn can_set_permanent_password() -> bool {
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    if can_request_service_owned_unattended_password_change() {
        return true;
    }
    can_set_user_owned_permanent_password()
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn set_permanent_password(v: String) -> ResultType<()> {
    set_permanent_password_sensitive(SensitivePassword::new(v))?.into_result()
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn set_permanent_password_sensitive(
    v: SensitivePassword,
) -> ResultType<PasswordMutationOutcome> {
    validate_unattended_password_value(&v)?;
    if Config::is_disable_change_permanent_password() {
        return Ok(PasswordMutationOutcome::Denied);
    }
    if can_request_service_owned_unattended_password_change() {
        #[cfg(target_os = "windows")]
        return set_windows_service_owned_unattended_password(v);
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        return set_service_owned_unattended_password_sensitive(v);
    }
    if user_owned_permanent_password_is_writable()? {
        return set_user_owned_permanent_password_sensitive(v);
    }
    Ok(PasswordMutationOutcome::Denied)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tokio::main(flavor = "current_thread")]
async fn set_user_owned_permanent_password_with_ack_sensitive(
    v: SensitivePassword,
) -> ResultType<PasswordMutationOutcome> {
    set_user_owned_permanent_password_with_ack_async(v).await
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn set_user_owned_permanent_password_with_ack_async(
    v: MainPasswordMutationValue,
) -> ResultType<PasswordMutationOutcome> {
    validate_unattended_password_value(&v)?;
    let ms_timeout = 5_000;
    let operation_id = hbb_common::uuid::Uuid::new_v4().to_string();
    complete_main_password_mutation(
        operation_id,
        MainPasswordMutationRequest::UserOwned(&v),
        ms_timeout,
    )
    .await
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn set_service_owned_unattended_password(v: String) -> ResultType<()> {
    set_service_owned_unattended_password_sensitive(SensitivePassword::new(v))?.into_result()
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn set_service_owned_unattended_password_sensitive(
    v: SensitivePassword,
) -> ResultType<PasswordMutationOutcome> {
    validate_unattended_password_value(&v)?;
    set_service_owned_unattended_password_with_ack(v)
}

#[cfg(target_os = "windows")]
fn set_windows_service_owned_unattended_password(
    v: SensitivePassword,
) -> ResultType<PasswordMutationOutcome> {
    validate_unattended_password_value(&v)?;
    // The service independently authenticates the live pipe peer before it
    // reads the password body. Reject a copied/portable caller here as well:
    // otherwise a server-side pre-admission disconnect can become an
    // indeterminate buffered-pipe write and enter the admitted-operation
    // recovery loop even though this image can never be authorized.
    crate::platform::windows::require_current_exe_is_fixed_service_runtime()?;
    set_windows_service_owned_unattended_password_with_ack(v)
}

#[cfg(target_os = "macos")]
async fn macos_service_owned_password_authorization_right_ready(
    deadline: tokio::time::Instant,
) -> ResultType<bool> {
    let mut c = connect_service(password::remaining_millis(deadline)?).await?;
    c.send_service_request_timeout(
        &ServiceIpcRequest::EnsurePasswordRightReady {},
        password::remaining_millis(deadline)?,
    )
    .await?;
    match c
        .next_service_response_timeout(password::remaining_millis(deadline)?)
        .await?
    {
        Some(ServiceIpcResponse::PasswordRightReady { ready }) => Ok(ready),
        _ => Ok(false),
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::main(flavor = "current_thread")]
async fn set_service_owned_unattended_password_with_ack(
    v: SensitivePassword,
) -> ResultType<PasswordMutationOutcome> {
    let ms_timeout = 1_000;
    let operation_id = hbb_common::uuid::Uuid::new_v4();
    let mut recovery_required = false;
    let recovery_deadline = tokio::time::Instant::now() + PASSWORD_MUTATION_RECOVERY_TIMEOUT;
    loop {
        if recovery_required && tokio::time::Instant::now() >= recovery_deadline {
            return Ok(PasswordMutationOutcome::Uncertain);
        }
        #[cfg(target_os = "linux")]
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(ms_timeout);
        #[cfg(target_os = "macos")]
        let authorization = {
            let readiness_deadline =
                tokio::time::Instant::now() + std::time::Duration::from_millis(ms_timeout);
            match macos_service_owned_password_authorization_right_ready(readiness_deadline).await {
                Ok(true) => {}
                Ok(false) if !recovery_required => return Ok(PasswordMutationOutcome::Denied),
                Err(err) if !recovery_required => return Err(err),
                Ok(false) => {
                    log::warn!(
                        "Retrying accepted macOS password operation until its authorization service recovers"
                    );
                    hbb_common::sleep(0.1).await;
                    continue;
                }
                Err(err) => {
                    log::warn!(
                        "Retrying accepted macOS password operation after authorization readiness failure: {err}"
                    );
                    hbb_common::sleep(0.1).await;
                    continue;
                }
            }
            match tokio::task::spawn_blocking(|| {
                crate::platform::service_owned_unattended_password_authorization()
            })
            .await
            .map_err(|err| {
                hbb_common::anyhow::anyhow!("macOS administrator authorization task failed: {err}")
            })
            .and_then(|authorization| authorization)
            {
                Ok(authorization) => Some(authorization),
                Err(err) if !recovery_required => return Err(err),
                Err(err) => {
                    log::warn!(
                        "Retrying accepted macOS password operation after authorization failure: {err}"
                    );
                    hbb_common::sleep(0.1).await;
                    continue;
                }
            }
        };
        #[cfg(target_os = "macos")]
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(ms_timeout);
        #[cfg(target_os = "linux")]
        let authorization: Option<password::SensitiveAuthorization> = None;
        // The service replies when the change has taken effect. Giving up earlier would only
        // repeat the operation, and on macOS ask the administrator again.
        let status_deadline = recovery_deadline;

        let mut stream =
            match connect_sensitive_unix(deadline, password::SERVICE_PASSWORD_IPC_POSTFIX).await
            {
                Ok(connection) => connection,
                Err(err) if !recovery_required => return Err(err),
                Err(err) => {
                    log::warn!(
                        "Retrying service-owned password operation after reconnect failure: {err}"
                    );
                    hbb_common::sleep(0.1).await;
                    continue;
                }
            };
        let status: ResultType<PasswordMutationStatus> = match password::send_request_unix(
            &mut stream,
            operation_id,
            &v,
            authorization.as_ref(),
            deadline,
        )
        .await
        {
            Ok(()) => {
                match password::receive_status_unix(&mut stream, operation_id, status_deadline).await
                {
                    Ok(status) => Ok(status),
                    Err(err) => {
                        recovery_required = true;
                        Err(err)
                    }
                }
            }
            Err(password::UnixSensitivePasswordSendError::NotSent(err)) if !recovery_required => {
                return Err(err)
            }
            Err(password::UnixSensitivePasswordSendError::NotSent(err)) => Err(err),
            Err(password::UnixSensitivePasswordSendError::Uncertain(err)) => {
                recovery_required = true;
                Err(err)
            }
        };
        match status {
            Ok(status) => match windows_credential_client_decision(status, recovery_required) {
                WindowsCredentialClientDecision::Continue => recovery_required = true,
                WindowsCredentialClientDecision::Applied => {
                    return Ok(PasswordMutationOutcome::Applied)
                }
                WindowsCredentialClientDecision::Rejected => {
                    return Ok(PasswordMutationOutcome::Denied)
                }
                WindowsCredentialClientDecision::InternalFailure => {
                    return Ok(PasswordMutationOutcome::Failed)
                }
                WindowsCredentialClientDecision::NotAdmitted => {
                    return Ok(if recovery_required {
                        PasswordMutationOutcome::Uncertain
                    } else {
                        PasswordMutationOutcome::Failed
                    });
                }
            },
            Err(err) => log::warn!(
                "Retrying service-owned password operation until its final state is known: {err}"
            ),
        }
        hbb_common::sleep(0.1).await;
    }
}

#[cfg(target_os = "windows")]
#[tokio::main(flavor = "current_thread")]
async fn set_windows_service_owned_unattended_password_with_ack(
    value: SensitivePassword,
) -> ResultType<PasswordMutationOutcome> {
    let ms_timeout = 1_000;
    let operation_id = hbb_common::uuid::Uuid::new_v4();
    let mut recovery_required = false;
    let recovery_deadline = tokio::time::Instant::now() + PASSWORD_MUTATION_RECOVERY_TIMEOUT;
    loop {
        if recovery_required && tokio::time::Instant::now() >= recovery_deadline {
            return Ok(PasswordMutationOutcome::Uncertain);
        }
        let attempt = crate::platform::windows::transact_sensitive_password(
            password::SERVICE_PASSWORD_IPC_POSTFIX,
            operation_id,
            &value,
            std::time::Duration::from_millis(ms_timeout),
        )
        .await;
        match attempt {
            crate::platform::windows::WindowsSensitivePasswordAttempt::Status(status) => {
                match windows_credential_client_decision(status, recovery_required) {
                    WindowsCredentialClientDecision::Continue => recovery_required = true,
                    WindowsCredentialClientDecision::Applied => {
                        return Ok(PasswordMutationOutcome::Applied)
                    }
                    WindowsCredentialClientDecision::Rejected => {
                        return Ok(PasswordMutationOutcome::Denied)
                    }
                    WindowsCredentialClientDecision::InternalFailure => {
                        return Ok(PasswordMutationOutcome::Failed)
                    }
                    WindowsCredentialClientDecision::NotAdmitted => {
                        return Ok(if recovery_required {
                            PasswordMutationOutcome::Uncertain
                        } else {
                            PasswordMutationOutcome::Failed
                        });
                    }
                }
            }
            crate::platform::windows::WindowsSensitivePasswordAttempt::NotSent(err)
                if !recovery_required =>
            {
                return Err(hbb_common::anyhow::anyhow!(err));
            }
            crate::platform::windows::WindowsSensitivePasswordAttempt::NotSent(err) => {
                log::warn!(
                    "Retrying Windows service-owned password operation after pre-admission transport failure: {err}"
                );
            }
            crate::platform::windows::WindowsSensitivePasswordAttempt::Uncertain(err) => {
                recovery_required = true;
                log::warn!(
                    "Retrying Windows service-owned password operation until its final state is known: {err}"
                );
            }
        }
        hbb_common::sleep(0.1).await;
    }
}

#[cfg(target_os = "windows")]
pub fn set_service_owned_share_rdp(enable: bool) -> ResultType<()> {
    if !crate::platform::is_installed() {
        bail!("Changing RDP session sharing requires an installed service");
    }
    match WINDOWS_SHARE_RDP_CLIENT.get_or_init(WindowsShareRdpClientOwner::start) {
        Ok(client) => client.request(enable),
        Err(err) => bail!("Windows RDP-sharing client could not start: {err}"),
    }
}

#[cfg(target_os = "windows")]
async fn execute_windows_service_owned_share_rdp_change(enable: bool) -> ResultType<()> {
    let ms_timeout = 1_000;
    let mut c = connect_service(ms_timeout).await?;
    c.send_service_request_timeout(
        &ServiceIpcRequest::SetShareRdp { enabled: enable },
        ms_timeout,
    )
    .await?;
    match c.next_service_response_timeout(ms_timeout).await? {
        Some(ServiceIpcResponse::ShareRdpSet { accepted: true }) => Ok(()),
        Some(ServiceIpcResponse::ShareRdpSet { accepted: false }) | None => {
            bail!("RDP-sharing change was not accepted")
        }
        Some(other) => bail!("Unexpected RDP session-sharing response: {:?}", other),
    }
}

#[cfg(target_os = "windows")]
async fn run_windows_share_rdp_client(
    mut requests: mpsc::Receiver<WindowsShareRdpClientRequest>,
) {
    while let Some(request) = requests.recv().await {
        let result = execute_windows_service_owned_share_rdp_change(request.enabled)
            .await
            .map_err(|err| err.to_string());
        if request.completed.send(result).is_err() {
            log::warn!(
                "Windows RDP-sharing transaction completed after its caller stopped waiting"
            );
        }
    }
}

#[cfg(target_os = "windows")]
pub(crate) async fn request_windows_service_owned_sas() -> ResultType<()> {
    if !is_service_owned_server_process() || !crate::platform::is_root() {
        bail!("service-owned SAS requires the LocalSystem service-owned server role");
    }
    let mut stream = connect(
        WINDOWS_SERVICE_SAS_CLIENT_TIMEOUT_MS,
        WINDOWS_SERVICE_SAS_IPC_POSTFIX,
    )
    .await?;
    stream
        .send_windows_service_sas_request_timeout(
            &WindowsServiceSasIpcRequest::Dispatch {},
            WINDOWS_SERVICE_SAS_CLIENT_TIMEOUT_MS,
        )
        .await?;
    match stream
        .next_windows_service_sas_response_timeout(WINDOWS_SERVICE_SAS_CLIENT_TIMEOUT_MS)
        .await?
    {
        Some(WindowsServiceSasIpcResponse::DispatchAccepted { accepted: true }) => Ok(()),
        Some(WindowsServiceSasIpcResponse::DispatchAccepted { accepted: false }) => {
            bail!("Windows service rejected the service-owned SAS dispatch request")
        }
        None => bail!("Windows service returned a malformed service-owned SAS response"),
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub async fn get_main_status_snapshot(ms_timeout: u64) -> ResultType<MainStatusSnapshot> {
    match main_ipc_request(MainIpcRequest::StatusSnapshot, ms_timeout).await? {
        MainIpcResponse::StatusSnapshot(snapshot) => Ok(snapshot),
        _ => bail!("invalid main IPC status response"),
    }
}

#[cfg(target_os = "linux")]
pub async fn get_main_readiness_snapshot_for_process(
    expected_pid: u32,
    expected_start_time: &str,
    ms_timeout: u64,
) -> ResultType<MainReadinessSnapshot> {
    if expected_pid == 0 || ms_timeout == 0 {
        bail!("main IPC readiness identity and timeout must be nonzero");
    }
    let canonical_start_time = expected_start_time
        .parse::<u64>()
        .map_err(|_| anyhow::anyhow!("main IPC readiness start identity is invalid"))?;
    if canonical_start_time == 0 || canonical_start_time.to_string() != expected_start_time {
        bail!("main IPC readiness start identity is not canonical");
    }
    let deadline = tokio::time::Instant::now()
        .checked_add(std::time::Duration::from_millis(ms_timeout))
        .ok_or_else(|| anyhow::anyhow!("main IPC readiness deadline is invalid"))?;
    tokio::time::timeout_at(deadline, async {
        let mut stream = connect(password::remaining_millis(deadline)?, "").await?;
        let peer_pid = stream
            .peer_pid()
            .ok_or_else(|| anyhow::anyhow!("main IPC readiness peer pid is unavailable"))?;
        if peer_pid != expected_pid {
            bail!(
                "main IPC readiness peer pid mismatch: expected={expected_pid}, actual={peer_pid}"
            );
        }
        if linux_proc_start_time(peer_pid)? != expected_start_time {
            bail!("main IPC readiness peer identity changed before request");
        }
        stream
            .send_main_request_timeout(
                &MainIpcRequest::ReadinessSnapshot,
                password::remaining_millis(deadline)?,
            )
            .await?;
        let response = stream
            .next_main_response_timeout(password::remaining_millis(deadline)?)
            .await?
            .ok_or_else(|| anyhow::anyhow!("main IPC readiness returned a malformed response"))?;
        if linux_proc_start_time(peer_pid)? != expected_start_time {
            bail!("main IPC readiness peer identity changed after response");
        }
        match response {
            MainIpcResponse::ReadinessSnapshot(snapshot) => Ok(snapshot),
            _ => bail!("invalid main IPC readiness response"),
        }
    })
    .await
    .map_err(|_| anyhow::anyhow!("main IPC readiness transaction timed out"))?
}

#[cfg(target_os = "windows")]
pub async fn get_windows_cpu_usage(ms_timeout: u64) -> ResultType<Option<f64>> {
    let response = timeout(
        ms_timeout,
        main_ipc_request(MainIpcRequest::CpuUsage, ms_timeout),
    )
    .await
    .map_err(|_| {
        hbb_common::anyhow::anyhow!(
            "Windows CPU-usage main IPC transaction exceeded its {ms_timeout} ms deadline"
        )
    })??;
    match response {
        MainIpcResponse::CpuUsage(usage) => Ok(usage),
        _ => bail!("invalid main IPC CPU-usage response"),
    }
}

#[cfg(target_os = "windows")]
pub async fn get_controlled_session_count(ms_timeout: u64) -> ResultType<usize> {
    match main_ipc_request(MainIpcRequest::ControlledSessionCount, ms_timeout).await? {
        MainIpcResponse::ControlledSessionCount(count) => Ok(count),
        _ => bail!("invalid main IPC controlled-session response"),
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tokio::main(flavor = "current_thread")]
pub async fn get_options() -> ResultType<HashMap<String, String>> {
    let snapshot = get_main_status_snapshot(1000).await?;
    snapshot.options.into_map()
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tokio::main(flavor = "current_thread")]
pub async fn set_option(key: &str, value: &str) -> ResultType<String> {
    let requested = MainStatusOption::from_pair(key, value.to_owned())?;
    let requested_key = requested.key;
    match main_ipc_request(MainIpcRequest::SetOption(requested), 2_000).await {
        Ok(MainIpcResponse::OptionSet {
            result: IpcMutationResult::Applied,
            effective: Some(effective),
        }) => {
            let (effective_key, effective_value) = effective.into_pair()?;
            if effective_key != requested_key {
                bail!("Option write response did not match the requested key");
            }
            Ok(effective_value)
        }
        Ok(MainIpcResponse::OptionSet {
            result: IpcMutationResult::Applied,
            effective: None,
        }) => bail!("Option write response omitted receiver-derived state"),
        Ok(MainIpcResponse::OptionSet {
            result: IpcMutationResult::Rejected,
            ..
        }) => {
            bail!("Option write was rejected by daemon")
        }
        Ok(MainIpcResponse::OptionSet {
            result: IpcMutationResult::InternalFailure,
            ..
        }) => {
            bail!("Option write failed internally")
        }
        Ok(_) => bail!("Invalid option write response"),
        Err(err) => bail!("Option write requires daemon ACK: {err}"),
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) async fn set_user_incoming_recording(enabled: bool) -> crate::incoming_recording_status::RecordingSettingChange {
    use crate::incoming_recording_status::{RecordingSettingChange, RecordingSettingOutcome};
    let key = config::keys::OPTION_ALLOW_AUTO_RECORD_INCOMING;
    let request = match MainStatusOption::from_pair(key, if enabled { "Y" } else { "" }.to_owned()) {
        Ok(request) => request,
        Err(err) => {
            log::error!("Invalid incoming recording option: {err}");
            return RecordingSettingChange::without_confirmation(RecordingSettingOutcome::Failed);
        }
    };
    let stream = match connect(1000, "").await {
        Ok(stream) => stream,
        Err(err) => {
            log::warn!("Incoming recording owner is unavailable: {err}");
            return RecordingSettingChange::without_confirmation(RecordingSettingOutcome::Failed);
        }
    };
    let outcome = match main_ipc_request_on_stream(stream, MainIpcRequest::SetOption(request), 2000).await {
        Ok(MainIpcResponse::OptionSet { result: IpcMutationResult::Applied, effective: Some(effective) })
            if effective.key.as_str() == key => {
                return RecordingSettingChange { outcome: RecordingSettingOutcome::Applied,
                    enabled: Some(config::option2bool(key, &effective.value)) };
            }
        Ok(MainIpcResponse::OptionSet { result: IpcMutationResult::Rejected, .. }) => RecordingSettingOutcome::Denied,
        // A receiver worker can fail after persistence; its failure reply does
        // not establish that the value stayed unchanged.
        Ok(MainIpcResponse::OptionSet { result: IpcMutationResult::InternalFailure, .. }) => RecordingSettingOutcome::Uncertain,
        result => {
            log::warn!("Incoming recording change lacks confirmation: {result:?}");
            RecordingSettingOutcome::Uncertain
        }
    };
    RecordingSettingChange::without_confirmation(outcome)
}

#[tokio::main(flavor = "current_thread")]
pub async fn send_url_scheme(url: String) -> ResultType<()> {
    send_desktop_url_ipc_request(DesktopUrlIpcRequest::from_url(url)?).await
}

async fn send_desktop_url_ipc_request(request: DesktopUrlIpcRequest) -> ResultType<()> {
    connect(DESKTOP_URL_IPC_IO_TIMEOUT_MS, "_url")
        .await?
        .send_desktop_url_request_timeout(&request, DESKTOP_URL_IPC_IO_TIMEOUT_MS)
        .await?;
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
pub async fn close_all_instances() -> ResultType<bool> {
    match send_desktop_url_ipc_request(DesktopUrlIpcRequest::CloseAll {}).await {
        Ok(_) => Ok(true),
        Err(err) => Err(err),
    }
}

#[tokio::main(flavor = "current_thread")]
pub async fn activate_main_instance() -> ResultType<bool> {
    match send_desktop_url_ipc_request(DesktopUrlIpcRequest::Activate {}).await {
        Ok(_) => Ok(true),
        Err(err) => Err(err),
    }
}

#[cfg(target_os = "windows")]
async fn windows_service_control_request(
    expected_identity: WindowsProcessIdentityKey,
    request: WindowsServiceControlRequest,
    ms_timeout: u64,
) -> ResultType<WindowsServiceControlResponse> {
    let mut stream = connect(ms_timeout, WINDOWS_SERVICE_MAIN_CONTROL_IPC_POSTFIX).await?;
    ensure_windows_service_main_server_pid(&stream, expected_identity)?;
    stream
        .send_windows_service_control_request_timeout(&request, ms_timeout)
        .await?;
    stream
        .next_windows_service_control_response_timeout(ms_timeout)
        .await?
        .ok_or_else(|| {
            hbb_common::anyhow::anyhow!("Windows service-main IPC returned a malformed response")
        })
}

#[cfg(target_os = "windows")]
async fn windows_service_credential_request(
    expected_identity: WindowsProcessIdentityKey,
    request: WindowsServiceCredentialRequest,
    ms_timeout: u64,
) -> ResultType<WindowsCredentialReplicaState> {
    let mut stream = connect(ms_timeout, WINDOWS_SERVICE_CREDENTIAL_IPC_POSTFIX).await?;
    ensure_windows_service_main_server_pid(&stream, expected_identity)?;
    stream
        .send_windows_service_credential_request_timeout(&request, ms_timeout)
        .await?;
    match stream
        .next_windows_service_credential_response_timeout(ms_timeout)
        .await?
    {
        Some(WindowsServiceCredentialResponse::State(state)) => Ok(state),
        Some(WindowsServiceCredentialResponse::Rejected) => {
            bail!("Windows service-owned credential replica rejected the request")
        }
        None => bail!("Windows service-owned credential replica returned no response"),
    }
}

#[cfg(target_os = "windows")]
pub(crate) fn windows_credential_replica_tag(storage: &str, salt: &str) -> [u8; 32] {
    let mut state = hbb_common::sodiumoxide::crypto::hash::sha256::State::new();
    state.update(b"rustdesk.windows.credential-replica.v1\0");
    state.update(&(storage.len() as u64).to_be_bytes());
    state.update(storage.as_bytes());
    state.update(&(salt.len() as u64).to_be_bytes());
    state.update(salt.as_bytes());
    state.finalize().0
}

#[cfg(target_os = "windows")]
pub(crate) async fn quiesce_windows_service_owned_credential(
    expected_identity: WindowsProcessIdentityKey,
    transition_id: String,
    ms_timeout: u64,
) -> ResultType<WindowsCredentialReplicaState> {
    windows_service_credential_request(
        expected_identity,
        WindowsServiceCredentialRequest::QuiesceCredentialReplica { transition_id },
        ms_timeout,
    )
    .await
}

#[cfg(target_os = "windows")]
pub(crate) async fn apply_windows_service_owned_credential(
    expected_identity: WindowsProcessIdentityKey,
    transition_id: String,
    storage: String,
    salt: String,
    replica_tag: [u8; 32],
    ms_timeout: u64,
) -> ResultType<WindowsCredentialReplicaState> {
    windows_service_credential_request(
        expected_identity,
        WindowsServiceCredentialRequest::ApplyCredentialReplica {
            transition_id,
            storage,
            salt,
            replica_tag,
        },
        ms_timeout,
    )
    .await
}

#[cfg(target_os = "windows")]
pub(crate) async fn query_windows_service_owned_credential(
    expected_identity: WindowsProcessIdentityKey,
    ms_timeout: u64,
) -> ResultType<WindowsCredentialReplicaState> {
    windows_service_credential_request(
        expected_identity,
        WindowsServiceCredentialRequest::QueryCredentialReplica,
        ms_timeout,
    )
    .await
}

#[cfg(target_os = "windows")]
pub(crate) async fn resume_windows_service_owned_credential(
    expected_identity: WindowsProcessIdentityKey,
    transition_id: String,
    ms_timeout: u64,
) -> ResultType<WindowsCredentialReplicaState> {
    windows_service_credential_request(
        expected_identity,
        WindowsServiceCredentialRequest::ResumeCredentialReplica { transition_id },
        ms_timeout,
    )
    .await
}

#[cfg(target_os = "windows")]
pub async fn get_windows_service_owned_port_forward_session_count(
    expected_identity: WindowsProcessIdentityKey,
    ms_timeout: u64,
) -> ResultType<usize> {
    match windows_service_control_request(
        expected_identity,
        WindowsServiceControlRequest::PortForwardSessionCount,
        ms_timeout,
    )
    .await?
    {
        WindowsServiceControlResponse::PortForwardSessionCount(count) => Ok(count),
        _ => bail!("invalid Windows service-main port-forward response"),
    }
}

#[cfg(target_os = "windows")]
pub async fn close_windows_service_owned_main_server(
    expected_identity: WindowsProcessIdentityKey,
    ms_timeout: u64,
) -> ResultType<()> {
    match windows_service_control_request(
        expected_identity,
        WindowsServiceControlRequest::Shutdown,
        ms_timeout,
    )
    .await?
    {
        WindowsServiceControlResponse::ShutdownAccepted => Ok(()),
        _ => bail!("invalid Windows service-main shutdown response"),
    }
}

#[cfg(test)]
mod test {
    use super::*;

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn incoming_recording_status_uses_validated_main_frames() {
        use crate::incoming_recording_status::{FailureStage, IncomingRecordingStatus, RecordingFailure};
        let (sender, receiver) = tokio::net::UnixStream::pair().unwrap();
        let mut sender = ConnectionTmpl::new_main(sender);
        let mut receiver = ConnectionTmpl::new_main(receiver);
        let status = IncomingRecordingStatus {
            starting: 32, active: 31, finishing: 1,
            last_failure: Some(RecordingFailure { display: 3, camera: true, stage: FailureStage::Finish }),
        };
        for (value, expected) in [(None, false), (Some("Y"), true), (Some(""), false)] {
            let options = value.into_iter().map(|value| MainStatusOption {
                key: MainStatusOptionKey::AllowAutoRecordIncoming, value: value.to_owned(),
            }).collect();
            let response = MainIpcResponse::StatusSnapshot(MainStatusSnapshot {
                options: MainStatusOptions(options), file_transfer_enabled: None,
                incoming_recording: status,
            });
            let (sent, received) = tokio::join!(
                sender.send_json_timeout(&response, 1000), receiver.next_main_response_timeout(1000),
            );
            sent.unwrap();
            let MainIpcResponse::StatusSnapshot(snapshot) = received.unwrap().unwrap() else {
                panic!("expected recording status response");
            };
            assert_eq!(snapshot.incoming_recording, status);
            let setting = crate::ui_interface::recording_setting::user_setting(snapshot).unwrap();
            assert_eq!(setting.enabled, Some(expected));
            assert!(!setting.pending);

            let mut invalid = serde_json::to_value(&response).unwrap();
            invalid["c"]["incoming_recording"]["starting"] = 33.into();
            let (sent, received) = tokio::join!(
                sender.send_json_timeout(&invalid, 1000), receiver.next_main_response_timeout(1000),
            );
            sent.unwrap();
            assert_eq!(received.unwrap_err().to_string(), "Incoming recording status exceeds the writer limit");
            for field in ["unknown", "stage"] {
                let mut invalid = serde_json::to_value(&response).unwrap();
                invalid["c"]["incoming_recording"]["last_failure"][field] = "invalid".into();
                let (sent, received) = tokio::join!(
                    sender.send_json_timeout(&invalid, 1000), receiver.next_main_response_timeout(1000),
                );
                sent.unwrap();
                assert!(received.unwrap().is_none(), "invalid failure must not reach UI status");
            }
        }
    }

    fn windows_service_owned_password_admission_fixture() -> WindowsServiceOwnedPasswordAdmission {
        WindowsServiceOwnedPasswordAdmission {
            _requester: WindowsServiceOwnedPasswordRequester::Fixture,
        }
    }

    #[cfg(target_os = "windows")]
    mod windows_share_rdp_client_tests {
        use super::*;
        use hbb_common::tokio::sync::mpsc;
        use std::sync::Arc;

        fn owner_from<F>(worker: F) -> WindowsShareRdpClientOwner
        where
            F: FnOnce(
                    mpsc::Receiver<WindowsShareRdpClientRequest>,
                    std::sync::mpsc::SyncSender<std::result::Result<(), String>>,
                ) + Send
                + 'static,
        {
            WindowsShareRdpClientOwner::start_with_worker(worker)
                .unwrap_or_else(|err| panic!("test owner failed to start: {err}"))
        }

        fn error_text(result: ResultType<()>) -> String {
            match result {
                Ok(()) => panic!("operation unexpectedly succeeded"),
                Err(err) => err.to_string(),
            }
        }

        fn wait_until_worker_finishes(owner: &WindowsShareRdpClientOwner) {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
            loop {
                let finished = owner
                    .thread
                    .lock()
                    .unwrap()
                    .as_ref()
                    .map(|thread| thread.is_finished())
                    .unwrap_or(true);
                if finished {
                    return;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "Windows RDP-sharing test worker did not finish"
                );
                std::thread::yield_now();
            }
        }

        #[test]
        fn r_s11ir_startup_failure_and_panic_are_joined_before_return() {
            let finished = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let worker_finished = Arc::clone(&finished);
            let failed = WindowsShareRdpClientOwner::start_with_worker(
                move |_receiver, started| {
                    started
                        .send(Err("expected startup failure".to_owned()))
                        .unwrap();
                    worker_finished.store(true, std::sync::atomic::Ordering::SeqCst);
                },
            );
            let failure = match failed {
                Ok(_) => panic!("startup failure unexpectedly published an owner"),
                Err(err) => err,
            };
            assert_eq!(failure, "expected startup failure");
            assert!(finished.load(std::sync::atomic::Ordering::SeqCst));

            let panicked = WindowsShareRdpClientOwner::start_with_worker(
                move |_receiver, _started| panic!("expected startup panic"),
            );
            let failure = match panicked {
                Ok(_) => panic!("startup panic unexpectedly published an owner"),
                Err(err) => err,
            };
            assert_eq!(
                failure,
                "Windows RDP-sharing client panicked before startup completed"
            );
        }

        #[test]
        fn r_s11ir_queue_is_bounded_serial_and_results_are_exact() {
            let order = Arc::new(std::sync::Mutex::new(Vec::new()));
            let worker_order = Arc::clone(&order);
            let (first_entered, first_entry) = std::sync::mpsc::sync_channel(1);
            let (release_first, first_release) = std::sync::mpsc::sync_channel(1);
            let (worker_finished, worker_finality) = std::sync::mpsc::sync_channel(1);
            let owner = Arc::new(owner_from(move |mut receiver, started| {
                started.send(Ok(())).unwrap();
                for index in 0..3 {
                    let request = receiver.blocking_recv().unwrap();
                    worker_order.lock().unwrap().push(request.enabled);
                    if index == 0 {
                        first_entered.send(()).unwrap();
                        first_release.recv().unwrap();
                        request.completed.send(Ok(())).unwrap();
                    } else if index == 1 {
                        request
                            .completed
                            .send(Err("second transaction failed".to_owned()))
                            .unwrap();
                    } else {
                        request
                            .completed
                            .send(Err("third transaction failed".to_owned()))
                            .unwrap();
                    }
                }
                worker_finished.send(()).unwrap();
            }));

            let first_owner = Arc::clone(&owner);
            let first = std::thread::spawn(move || {
                first_owner
                    .request_with_timeout(true, std::time::Duration::from_secs(1))
                    .map_err(|err| err.to_string())
            });
            first_entry
                .recv_timeout(std::time::Duration::from_secs(1))
                .unwrap();

            let (queued_result, queued_completion) = std::sync::mpsc::sync_channel(1);
            match owner.requests.try_send(WindowsShareRdpClientRequest {
                enabled: false,
                completed: queued_result,
            }) {
                Ok(()) => {}
                Err(_) => panic!("second transaction did not occupy the one waiting slot"),
            }
            assert_eq!(
                error_text(owner.request_with_timeout(
                    true,
                    std::time::Duration::from_millis(50),
                )),
                "A Windows RDP-sharing change is already in progress"
            );

            release_first.send(()).unwrap();
            assert_eq!(first.join().unwrap(), Ok(()));
            assert_eq!(
                queued_completion
                    .recv_timeout(std::time::Duration::from_secs(1))
                    .unwrap(),
                Err("second transaction failed".to_owned())
            );
            assert_eq!(
                error_text(owner.request_with_timeout(
                    true,
                    std::time::Duration::from_secs(1),
                )),
                "Windows RDP-sharing change failed: third transaction failed"
            );
            worker_finality
                .recv_timeout(std::time::Duration::from_secs(1))
                .unwrap();
            assert_eq!(*order.lock().unwrap(), vec![true, false, true]);

            wait_until_worker_finishes(&owner);
            assert_eq!(
                error_text(owner.require_running()),
                "Windows RDP-sharing client worker stopped unexpectedly"
            );
            assert_eq!(
                error_text(owner.require_running()),
                "Windows RDP-sharing client worker was already reaped"
            );
        }

        #[test]
        fn r_s11ir_closed_admission_and_disconnected_completion_join_the_worker() {
            let finished = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let worker_finished = Arc::clone(&finished);
            let (receiver_dropped, receiver_finality) = std::sync::mpsc::sync_channel(1);
            let (release_worker, worker_release) = std::sync::mpsc::sync_channel(1);
            let owner = Arc::new(owner_from(move |receiver, started| {
                started.send(Ok(())).unwrap();
                drop(receiver);
                receiver_dropped.send(()).unwrap();
                worker_release.recv().unwrap();
                worker_finished.store(true, std::sync::atomic::Ordering::SeqCst);
            }));
            receiver_finality
                .recv_timeout(std::time::Duration::from_secs(1))
                .unwrap();

            let release_owner = Arc::clone(&owner);
            let releaser = std::thread::spawn(move || {
                let deadline =
                    std::time::Instant::now() + std::time::Duration::from_secs(2);
                loop {
                    if release_owner.thread.lock().unwrap().is_none() {
                        release_worker.send(()).unwrap();
                        return;
                    }
                    assert!(
                        std::time::Instant::now() < deadline,
                        "closed admission did not consume the unavailable worker"
                    );
                    std::thread::yield_now();
                }
            });
            assert_eq!(
                error_text(owner.request_with_timeout(
                    true,
                    std::time::Duration::from_secs(1),
                )),
                "Windows RDP-sharing client worker stopped before request admission"
            );
            releaser.join().unwrap();
            assert!(finished.load(std::sync::atomic::Ordering::SeqCst));
            assert!(owner.thread.lock().unwrap().is_none());

            let owner = owner_from(move |mut receiver, started| {
                started.send(Ok(())).unwrap();
                let _request = receiver.blocking_recv().unwrap();
                panic!("expected transaction panic");
            });
            assert_eq!(
                error_text(owner.request_with_timeout(
                    false,
                    std::time::Duration::from_secs(1),
                )),
                "Windows RDP-sharing client worker panicked without reporting a result"
            );
            assert!(owner.thread.lock().unwrap().is_none());
        }

        #[test]
        fn r_s11ir_timeout_preserves_admitted_work_and_the_serial_owner() {
            let first_completion_was_lost =
                Arc::new(std::sync::atomic::AtomicBool::new(false));
            let worker_lost_completion = Arc::clone(&first_completion_was_lost);
            let (first_entered, first_entry) = std::sync::mpsc::sync_channel(1);
            let (release_first, first_release) = std::sync::mpsc::sync_channel(1);
            let (worker_finished, worker_finality) = std::sync::mpsc::sync_channel(1);
            let owner = owner_from(move |mut receiver, started| {
                started.send(Ok(())).unwrap();
                let first = receiver.blocking_recv().unwrap();
                first_entered.send(()).unwrap();
                first_release.recv().unwrap();
                worker_lost_completion.store(
                    first.completed.send(Ok(())).is_err(),
                    std::sync::atomic::Ordering::SeqCst,
                );

                let second = receiver.blocking_recv().unwrap();
                assert!(!second.enabled);
                second.completed.send(Ok(())).unwrap();
                worker_finished.send(()).unwrap();
            });

            assert_eq!(
                error_text(owner.request_with_timeout(
                    true,
                    std::time::Duration::from_millis(20),
                )),
                "Windows RDP-sharing change did not reach a known result before the client deadline"
            );
            first_entry
                .recv_timeout(std::time::Duration::from_secs(1))
                .unwrap();
            release_first.send(()).unwrap();
            owner
                .request_with_timeout(false, std::time::Duration::from_secs(1))
                .unwrap();
            worker_finality
                .recv_timeout(std::time::Duration::from_secs(1))
                .unwrap();
            assert!(first_completion_was_lost.load(std::sync::atomic::Ordering::SeqCst));

            wait_until_worker_finishes(&owner);
            assert_eq!(
                error_text(owner.require_running()),
                "Windows RDP-sharing client worker stopped unexpectedly"
            );
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn r_s11e58_protected_service_ipc_returns_listener_failure_to_its_owner() {
        assert!(protected_service_ipc_result(None).is_ok());

        let failure = protected_service_ipc_result(Some(
            "protected service IPC listener ended unexpectedly".to_owned(),
        ))
        .unwrap_err();
        assert_eq!(
            failure.to_string(),
            "protected service IPC listener ended unexpectedly"
        );
    }

    #[test]
    fn windows_credential_ledger_replays_lost_ack_without_password_retention() {
        let mut ledger = WindowsCredentialOperationLedger::new(4);
        assert!(ledger.admit(
            windows_service_owned_password_admission_fixture(),
            "operation",
            "new-password",
            false,
        ));
        assert_eq!(
            ledger.status(
                &windows_service_owned_password_admission_fixture(),
                "operation",
                "new-password",
            ),
            Some(PasswordMutationStatus::Pending)
        );
        assert_eq!(
            ledger.status(
                &windows_service_owned_password_admission_fixture(),
                "operation",
                "different-password",
            ),
            Some(PasswordMutationStatus::Complete(
                IpcMutationResult::Rejected
            ))
        );
        ledger
            .complete("operation", IpcMutationResult::Applied)
            .unwrap();
        assert_eq!(
            ledger.status(
                &windows_service_owned_password_admission_fixture(),
                "operation",
                "new-password",
            ),
            Some(PasswordMutationStatus::Complete(IpcMutationResult::Applied))
        );
    }

    #[test]
    fn windows_credential_ledger_evicts_only_completed_replay_entries() {
        let mut ledger = WindowsCredentialOperationLedger::new(1);
        assert!(ledger.admit(
            windows_service_owned_password_admission_fixture(),
            "first",
            "one",
            false,
        ));
        ledger
            .complete("first", IpcMutationResult::Rejected)
            .unwrap();
        assert!(ledger.admit(
            windows_service_owned_password_admission_fixture(),
            "second",
            "two",
            false,
        ));
        assert_eq!(
            ledger.status(
                &windows_service_owned_password_admission_fixture(),
                "first",
                "one",
            ),
            None
        );
        assert_eq!(
            ledger.status(
                &windows_service_owned_password_admission_fixture(),
                "second",
                "two",
            ),
            Some(PasswordMutationStatus::Pending)
        );

        let mut active = WindowsCredentialOperationLedger::new(1);
        assert!(active.admit(
            windows_service_owned_password_admission_fixture(),
            "first",
            "one",
            false,
        ));
        assert!(!active.admit(
            windows_service_owned_password_admission_fixture(),
            "second",
            "two",
            false,
        ));

        let mut stopping = WindowsCredentialOperationLedger::new(2);
        stopping.begin_shutdown();
        assert!(stopping.is_shutting_down());
        assert!(!stopping.admit(
            windows_service_owned_password_admission_fixture(),
            "after-stop",
            "secret",
            false,
        ));
    }

    #[test]
    fn windows_credential_queue_saturation_never_contradicts_replay_state() {
        let mut ledger = WindowsCredentialOperationLedger::new(2);
        assert!(ledger.admit(
            windows_service_owned_password_admission_fixture(),
            "committed",
            "secret",
            false,
        ));
        ledger
            .complete("committed", IpcMutationResult::Applied)
            .unwrap();

        assert_eq!(
            windows_credential_queue_uncertainty_status(),
            PasswordMutationStatus::Pending
        );
        assert_eq!(
            ledger.status(
                &windows_service_owned_password_admission_fixture(),
                "committed",
                "secret",
            ),
            Some(PasswordMutationStatus::Complete(IpcMutationResult::Applied))
        );
        assert_eq!(
            windows_credential_queue_uncertainty_status(),
            PasswordMutationStatus::Pending
        );
    }

    #[test]
    fn windows_credential_shutdown_drain_replays_active_duplicate() {
        let mut ledger = WindowsCredentialOperationLedger::new(2);
        assert!(ledger.admit(
            windows_service_owned_password_admission_fixture(),
            "operation",
            "secret",
            false,
        ));
        ledger.begin_shutdown();

        assert_eq!(
            ledger.classify_during_shutdown(
                &windows_service_owned_password_admission_fixture(),
                "operation",
                "secret",
            ),
            PasswordMutationStatus::Pending
        );
    }

    #[test]
    fn windows_credential_shutdown_drain_replays_completed_duplicate() {
        let mut ledger = WindowsCredentialOperationLedger::new(2);
        assert!(ledger.admit(
            windows_service_owned_password_admission_fixture(),
            "operation",
            "secret",
            false,
        ));
        ledger
            .complete("operation", IpcMutationResult::Applied)
            .unwrap();
        ledger.begin_shutdown();

        assert_eq!(
            ledger.classify_during_shutdown(
                &windows_service_owned_password_admission_fixture(),
                "operation",
                "secret",
            ),
            PasswordMutationStatus::Complete(IpcMutationResult::Applied)
        );
    }

    #[test]
    fn windows_credential_shutdown_drain_rejects_only_unmatched_request() {
        let mut ledger = WindowsCredentialOperationLedger::new(2);
        ledger.begin_shutdown();

        assert_eq!(
            ledger.classify_during_shutdown(
                &windows_service_owned_password_admission_fixture(),
                "fresh-operation",
                "secret",
            ),
            PasswordMutationStatus::ShuttingDown
        );
    }

    #[test]
    fn windows_credential_closed_queue_is_nonterminal() {
        assert_eq!(
            windows_credential_queue_uncertainty_status(),
            PasswordMutationStatus::Pending
        );
    }

    #[test]
    fn windows_credential_lost_reply_stop_and_apply_remain_consistent() {
        let mut ledger = WindowsCredentialOperationLedger::new(2);
        assert!(ledger.admit(
            windows_service_owned_password_admission_fixture(),
            "operation",
            "secret",
            false,
        ));
        ledger.begin_shutdown();

        let drained = ledger.classify_during_shutdown(
            &windows_service_owned_password_admission_fixture(),
            "operation",
            "secret",
        );
        assert_eq!(drained, PasswordMutationStatus::Pending);
        assert_eq!(
            windows_credential_client_decision(drained, false),
            WindowsCredentialClientDecision::Continue
        );

        ledger
            .complete("operation", IpcMutationResult::Applied)
            .unwrap();
        let final_status = ledger.classify_during_shutdown(
            &windows_service_owned_password_admission_fixture(),
            "operation",
            "secret",
        );
        assert_eq!(
            windows_credential_client_decision(final_status, true),
            WindowsCredentialClientDecision::Applied
        );
    }

    #[test]
    fn windows_credential_client_only_retries_explicitly_unknown_recovery() {
        assert_eq!(
            windows_credential_client_decision(PasswordMutationStatus::ShuttingDown, false),
            WindowsCredentialClientDecision::NotAdmitted
        );
        assert_eq!(
            windows_credential_client_decision(PasswordMutationStatus::ShuttingDown, true),
            WindowsCredentialClientDecision::NotAdmitted
        );
        assert_eq!(
            windows_credential_client_decision(PasswordMutationStatus::Unknown, true),
            WindowsCredentialClientDecision::Continue
        );
        assert_eq!(
            windows_credential_client_decision(PasswordMutationStatus::Unknown, false),
            WindowsCredentialClientDecision::NotAdmitted
        );
    }

    #[test]
    fn windows_credential_operation_bound_failures_remain_terminal_during_recovery() {
        let mut first_service = WindowsCredentialOperationLedger::new(2);
        assert!(first_service.admit(
            windows_service_owned_password_admission_fixture(),
            "operation",
            "secret",
            false,
        ));
        first_service
            .complete("operation", IpcMutationResult::Applied)
            .unwrap();

        let mut transaction_busy_service = WindowsCredentialOperationLedger::new(2);
        assert!(!transaction_busy_service.admit(
            windows_service_owned_password_admission_fixture(),
            "operation",
            "secret",
            true,
        ));
        assert_eq!(
            windows_credential_client_decision(
                PasswordMutationStatus::Complete(IpcMutationResult::Rejected),
                true,
            ),
            WindowsCredentialClientDecision::Rejected
        );

        let mut capacity_full_service = WindowsCredentialOperationLedger::new(1);
        assert!(capacity_full_service.admit(
            windows_service_owned_password_admission_fixture(),
            "other-operation",
            "other-secret",
            false,
        ));
        assert!(!capacity_full_service.admit(
            windows_service_owned_password_admission_fixture(),
            "operation",
            "secret",
            false,
        ));
        assert_eq!(
            windows_credential_client_decision(
                PasswordMutationStatus::Complete(IpcMutationResult::Rejected),
                true,
            ),
            WindowsCredentialClientDecision::Rejected
        );

        let mut liveness_failure_service = WindowsCredentialOperationLedger::new(2);
        assert!(liveness_failure_service.admit(
            windows_service_owned_password_admission_fixture(),
            "operation",
            "secret",
            false,
        ));
        liveness_failure_service
            .complete("operation", IpcMutationResult::InternalFailure)
            .unwrap();
        let liveness_status = liveness_failure_service
            .status(
                &windows_service_owned_password_admission_fixture(),
                "operation",
                "secret",
            )
            .unwrap();
        assert_eq!(
            windows_credential_client_decision(
                PasswordMutationStatus::Complete(IpcMutationResult::Rejected),
                true,
            ),
            WindowsCredentialClientDecision::Rejected
        );
        assert_eq!(
            windows_credential_client_decision(liveness_status, true),
            WindowsCredentialClientDecision::InternalFailure
        );

        let mut reapplying_service = WindowsCredentialOperationLedger::new(2);
        assert!(reapplying_service.admit(
            windows_service_owned_password_admission_fixture(),
            "operation",
            "secret",
            false,
        ));
        reapplying_service
            .complete("operation", IpcMutationResult::Applied)
            .unwrap();
        assert_eq!(
            windows_credential_client_decision(
                reapplying_service
                    .status(
                        &windows_service_owned_password_admission_fixture(),
                        "operation",
                        "secret",
                    )
                    .unwrap(),
                true,
            ),
            WindowsCredentialClientDecision::Applied
        );
    }

    #[test]
    fn windows_credential_first_authoritative_failure_remains_terminal() {
        assert_eq!(
            windows_credential_client_decision(
                PasswordMutationStatus::Complete(IpcMutationResult::Rejected),
                false,
            ),
            WindowsCredentialClientDecision::Rejected
        );
        assert_eq!(
            windows_credential_client_decision(
                PasswordMutationStatus::Complete(IpcMutationResult::InternalFailure),
                false,
            ),
            WindowsCredentialClientDecision::InternalFailure
        );
    }

    #[test]
    fn windows_credential_sensitive_password_uses_tested_in_place_erasure() {
        let mut password = SensitivePassword::new("password-secret".to_owned());
        assert!(password.zeroize());
        assert!(password.as_str().as_bytes().iter().all(|byte| *byte == 0));
    }

    #[test]
    fn windows_credential_stop_before_apply_prevents_replica_admission() {
        let mut authority = WindowsCredentialStopApplyModel::new();
        assert!(!authority.request_stop());
        assert_eq!(
            authority.state(),
            WindowsCredentialStopApplyState::StopBeforeApply
        );
        assert!(!authority.admit_apply());
        assert!(!authority.stop_is_linearized());
        assert!(authority.complete_stop());
        assert!(authority.stop_is_linearized());
    }

    #[test]
    fn windows_credential_apply_before_stop_is_awaited_before_stop_linearizes() {
        let mut authority = WindowsCredentialStopApplyModel::new();
        assert!(authority.admit_apply());
        assert!(!authority.request_stop());
        assert_eq!(
            authority.state(),
            WindowsCredentialStopApplyState::StopPendingApply
        );
        assert!(!authority.complete_stop());
        assert!(!authority.stop_is_linearized());
        assert!(!authority.finish_apply());
        assert_eq!(
            authority.state(),
            WindowsCredentialStopApplyState::ReadyToStop
        );
        assert!(authority.complete_stop());
        assert!(authority.stop_is_linearized());
        assert!(!authority.admit_apply());
    }

    #[test]
    fn windows_credential_job_stop_retries_until_empty_and_aborts_on_lost_authority() {
        assert_eq!(
            windows_job_stop_decision(Some(2), Some(123)),
            WindowsJobStopDecision::Retry
        );
        assert_eq!(
            windows_job_stop_decision(Some(1), None),
            WindowsJobStopDecision::Retry
        );
        assert_eq!(
            windows_job_stop_decision(Some(0), None),
            WindowsJobStopDecision::Empty
        );
        assert_eq!(
            windows_job_stop_decision(None, Some(5)),
            WindowsJobStopDecision::Abort
        );
        assert_eq!(
            windows_job_stop_decision(None, Some(6)),
            WindowsJobStopDecision::Abort
        );
        assert_eq!(
            windows_job_stop_decision(None, None),
            WindowsJobStopDecision::Abort
        );
    }

    #[test]
    fn windows_credential_model_binds_to_exact_child_identity() {
        let model = WindowsCredentialTransactionModel::admitted(Some((7, 100)));
        assert!(model.exact_child_is_live(Some((7, 100))));
        assert!(!model.exact_child_is_live(Some((7, 101))));
        assert!(!model.exact_child_is_live(Some((8, 100))));
        assert!(!model.exact_child_is_live(None));
    }

    #[test]
    fn windows_credential_model_accepts_idempotent_quiesce_replay() {
        let mut model = WindowsCredentialTransactionModel::admitted(Some((7, 100)));
        model.note_quiesced().unwrap();
        model.note_quiesced().unwrap();
        let resolution = model
            .precommit_failure(true, IpcMutationResult::InternalFailure)
            .unwrap();
        assert_eq!(resolution.result, IpcMutationResult::InternalFailure);
        assert!(!resolution.retire_child);
    }

    #[test]
    fn windows_credential_model_precommit_death_requires_retirement() {
        let mut dead = WindowsCredentialTransactionModel::admitted(Some((7, 100)));
        dead.note_quiesced().unwrap();
        let resolution = dead
            .precommit_failure(false, IpcMutationResult::InternalFailure)
            .unwrap();
        assert!(resolution.retire_child);

        let mut resumed = WindowsCredentialTransactionModel::admitted(Some((7, 100)));
        resumed.note_quiesced().unwrap();
        let resolution = resumed
            .precommit_failure(true, IpcMutationResult::InternalFailure)
            .unwrap();
        assert!(!resolution.retire_child);
    }

    #[test]
    fn windows_credential_model_postcommit_death_stays_applied() {
        let mut model = WindowsCredentialTransactionModel::admitted(Some((7, 100)));
        model.note_quiesced().unwrap();
        model.note_committed().unwrap();
        let resolution = model.postcommit_complete(false).unwrap();
        assert_eq!(resolution.result, IpcMutationResult::Applied);
        assert!(resolution.retire_child);
        assert!(model
            .precommit_failure(false, IpcMutationResult::InternalFailure)
            .is_err());
        assert_eq!(
            model.postcommit_complete(false).unwrap().result,
            IpcMutationResult::Applied
        );
    }

    #[test]
    fn windows_credential_model_lost_apply_ack_resolves_as_applied() {
        let mut model = WindowsCredentialTransactionModel::admitted(Some((7, 100)));
        model.note_quiesced().unwrap();
        model.note_committed().unwrap();

        let resolution = model.postcommit_complete(true).unwrap();
        assert_eq!(resolution.result, IpcMutationResult::Applied);
        assert!(!resolution.retire_child);
        assert!(model
            .precommit_failure(false, IpcMutationResult::InternalFailure)
            .is_err());
    }

    #[test]
    fn windows_credential_model_stop_after_admission_finishes_commit_and_skips_replica() {
        let mut model = WindowsCredentialTransactionModel::admitted(Some((7, 100)));
        model.request_stop();
        model.note_quiesced().unwrap();
        model.note_committed().unwrap();
        assert!(model.should_skip_replica_apply());
        let resolution = model.postcommit_complete(false).unwrap();
        assert_eq!(resolution.result, IpcMutationResult::Applied);
        assert!(!resolution.retire_child);
    }

    #[test]
    fn cm_clipboard_authority_is_remote_only() {
        assert!(CmAuthConnType::Remote.allows_clipboard_authority());
        assert!(!CmAuthConnType::FileTransfer.allows_clipboard_authority());
        assert!(!CmAuthConnType::ViewCamera.allows_clipboard_authority());
        assert!(!CmAuthConnType::Terminal.allows_clipboard_authority());
        assert!(!CmAuthConnType::PortForward.allows_clipboard_authority());
    }

    #[test]
    fn cm_file_authority_is_file_transfer_only() {
        assert!(!CmAuthConnType::Remote.allows_file_authority());
        assert!(CmAuthConnType::FileTransfer.allows_file_authority());
        assert!(!CmAuthConnType::ViewCamera.allows_file_authority());
        assert!(!CmAuthConnType::Terminal.allows_file_authority());
        assert!(!CmAuthConnType::PortForward.allows_file_authority());
    }

    #[test]
    fn cm_read_block_serialization_keeps_authority_metadata_and_splits_payload() {
        let data = Data::CmFileResponse(CmFileResponse {
            conn_id: 7,
            cm_auth_token: "session-token".to_owned(),
            response: Box::new(CmFileResponseKind::ReadBlock {
                id: 3,
                generation: 11,
                file_num: 2,
                data: Bytes::from_static(b"block-payload"),
                compressed: true,
            }),
        });
        let encoded = serde_json::to_vec(&data).unwrap();
        assert!(!encoded
            .windows(b"block-payload".len())
            .any(|window| window == b"block-payload"));

        let decoded: Data = serde_json::from_slice(&encoded).unwrap();
        let Data::CmFileResponse(response) = decoded else {
            panic!("unexpected data variant");
        };
        assert_eq!(response.conn_id, 7);
        assert_eq!(response.cm_auth_token, "session-token");
        let CmFileResponseKind::ReadBlock {
            id,
            generation,
            file_num,
            data,
            compressed,
        } = *response.response
        else {
            panic!("unexpected CM file response");
        };
        assert_eq!((id, generation, file_num), (3, 11, 2));
        assert!(data.is_empty());
        assert!(compressed);
    }

    #[test]
    fn cm_operation_serialization_preserves_exact_descriptor() {
        let operation = CmFileOperation::Rename {
            path: "/source/name".to_owned(),
            new_name: "renamed".to_owned(),
        };
        let data = Data::CmFileResponse(CmFileResponse {
            conn_id: 7,
            cm_auth_token: "session-token".to_owned(),
            response: Box::new(CmFileResponseKind::Operation {
                request_id: 13,
                operation: operation.clone(),
                result: Ok(()),
            }),
        });

        let decoded: Data = serde_json::from_slice(&serde_json::to_vec(&data).unwrap()).unwrap();
        let Data::CmFileResponse(response) = decoded else {
            panic!("unexpected data variant");
        };
        let CmFileResponseKind::Operation {
            request_id,
            operation: decoded_operation,
            result,
        } = *response.response
        else {
            panic!("unexpected CM file response");
        };
        assert_eq!(request_id, 13);
        assert_eq!(decoded_operation, operation);
        assert_eq!(result, Ok(()));
    }

    fn macos_service_owned_launch_agent_test_plist(label: &str, args: &[&str]) -> plist::Value {
        let args_xml = args
            .iter()
            .map(|arg| format!("            <string>{arg}</string>\n"))
            .collect::<String>();
        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
    <dict>
        <key>Label</key>
        <string>{label}</string>
        <key>KeepAlive</key>
        <dict>
            <key>SuccessfulExit</key>
            <false />
            <key>AfterInitialDemand</key>
            <false />
        </dict>
        <key>RunAtLoad</key>
        <true />
        <key>ProgramArguments</key>
        <array>
{args_xml}        </array>
    </dict>
</plist>
"#
        );
        plist::Value::from_reader_xml(xml.as_bytes()).unwrap()
    }

    #[test]
    fn macos_launchctl_service_identity_accepts_exact_top_level_record() {
        let target = "gui/501/com.carriez.RustDesk_server";
        let path = "/Library/LaunchAgents/com.carriez.RustDesk_server.plist";
        let output = format!(
            r#"{target} = {{
    active count = 1
    path = "{path}";
    environment = {{
        pid = 7
        path = /tmp/untrusted.plist
    }}
    pid = 4242
}}
"#
        );

        assert_eq!(
            macos_launchctl_service_identity(output.as_bytes(), target),
            Some((4242, path))
        );
    }

    #[test]
    fn macos_launchctl_service_identity_rejects_nested_substitution() {
        let target = "gui/501/com.carriez.RustDesk_server";
        let path = "/Library/LaunchAgents/com.carriez.RustDesk_server.plist";
        let output = format!(
            r#"{target} = {{
    environment = {{
        pid = 4242
        path = {path}
    }}
    pid = 7
    path = /tmp/untrusted.plist
}}
"#
        );

        assert_ne!(
            macos_launchctl_service_identity(output.as_bytes(), target),
            Some((4242, path))
        );
    }

    #[test]
    fn macos_launchctl_service_identity_rejects_duplicate_top_level_authority() {
        let target = "gui/501/com.carriez.RustDesk_server";
        let path = "/Library/LaunchAgents/com.carriez.RustDesk_server.plist";
        for duplicate in ["pid = 4242".to_owned(), format!("path = {path}")] {
            let output = format!(
                r#"{target} = {{
    path = {path}
    pid = 4242
    {duplicate}
}}
"#
            );
            assert_eq!(
                macos_launchctl_service_identity(output.as_bytes(), target),
                None,
                "duplicate authority field was accepted: {duplicate}"
            );
        }
    }

    #[test]
    fn macos_launchctl_service_identity_rejects_wrong_target_or_trailing_record() {
        let target = "gui/501/com.carriez.RustDesk_server";
        let record = b"gui/502/com.carriez.RustDesk_server = {\npath = /Library/LaunchAgents/com.carriez.RustDesk_server.plist\npid = 4242\n}\n";
        assert_eq!(macos_launchctl_service_identity(record, target), None);

        let trailing = b"gui/501/com.carriez.RustDesk_server = {\npath = /Library/LaunchAgents/com.carriez.RustDesk_server.plist\npid = 4242\n}\nunrelated = {\n}\n";
        assert_eq!(macos_launchctl_service_identity(trailing, target), None);
    }

    #[test]
    fn macos_launchctl_service_identity_rejects_non_utf8_or_noncanonical_pid() {
        let target = "gui/501/com.carriez.RustDesk_server";
        assert_eq!(macos_launchctl_service_identity(&[0xff], target), None);

        let output = b"gui/501/com.carriez.RustDesk_server = {\npath = /Library/LaunchAgents/com.carriez.RustDesk_server.plist\npid = 04242\n}\n";
        assert_eq!(macos_launchctl_service_identity(output, target), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn macos_bounded_child_stdout_accepts_exact_output() {
        let mut command = std::process::Command::new("/usr/bin/printf");
        command.args(["%s", "exact-output"]);
        let output = run_macos_bounded_child_stdout(
            &mut command,
            std::time::Instant::now() + std::time::Duration::from_secs(1),
            b"exact-output".len(),
        )
        .unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, b"exact-output");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn macos_bounded_child_stdout_terminates_on_overflow() {
        let mut command = std::process::Command::new("/usr/bin/yes");
        let started = std::time::Instant::now();
        let error = run_macos_bounded_child_stdout(
            &mut command,
            started + std::time::Duration::from_secs(1),
            4 * 1024,
        )
        .unwrap_err();
        assert!(error.to_string().contains("stdout exceeded 4096 bytes"));
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn macos_bounded_child_stdout_terminates_on_deadline() {
        let mut command = std::process::Command::new("/bin/sleep");
        command.arg("5");
        let started = std::time::Instant::now();
        let error = run_macos_bounded_child_stdout(
            &mut command,
            started + std::time::Duration::from_millis(50),
            MACOS_LAUNCHCTL_STDOUT_MAX_BYTES,
        )
        .unwrap_err();
        assert!(error.to_string().contains("absolute deadline"));
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
    }

    #[test]
    fn macos_service_owned_launch_agent_plist_validation_accepts_expected_program_arguments() {
        let label = "com.carriez.RustDesk_server";
        let executable = "/Applications/RustDesk.app/Contents/MacOS/RustDesk";
        let value = macos_service_owned_launch_agent_test_plist(
            label,
            &[
                executable,
                "--server",
                crate::common::SERVICE_OWNED_SERVER_ARG,
            ],
        );

        assert!(
            macos_service_owned_server_launch_agent_plist_value_is_expected(
                &value, label, executable
            )
        );
    }

    #[test]
    fn macos_service_owned_launch_agent_plist_validation_rejects_missing_service_arg() {
        let label = "com.carriez.RustDesk_server";
        let executable = "/Applications/RustDesk.app/Contents/MacOS/RustDesk";
        let value = macos_service_owned_launch_agent_test_plist(label, &[executable, "--server"]);

        assert!(
            !macos_service_owned_server_launch_agent_plist_value_is_expected(
                &value, label, executable
            )
        );
    }

    #[test]
    fn macos_service_owned_launch_agent_plist_validation_rejects_extra_arg() {
        let label = "com.carriez.RustDesk_server";
        let executable = "/Applications/RustDesk.app/Contents/MacOS/RustDesk";
        let value = macos_service_owned_launch_agent_test_plist(
            label,
            &[
                executable,
                "--server",
                crate::common::SERVICE_OWNED_SERVER_ARG,
                "--unexpected",
            ],
        );

        assert!(
            !macos_service_owned_server_launch_agent_plist_value_is_expected(
                &value, label, executable
            )
        );
    }

    #[test]
    fn macos_service_owned_launch_agent_plist_validation_rejects_wrong_executable() {
        let label = "com.carriez.RustDesk_server";
        let executable = "/Applications/RustDesk.app/Contents/MacOS/RustDesk";
        let value = macos_service_owned_launch_agent_test_plist(
            label,
            &[
                "/tmp/RustDesk",
                "--server",
                crate::common::SERVICE_OWNED_SERVER_ARG,
            ],
        );

        assert!(
            !macos_service_owned_server_launch_agent_plist_value_is_expected(
                &value, label, executable
            )
        );
    }

    #[test]
    fn macos_service_owned_launch_agent_plist_validation_rejects_wrong_label() {
        let label = "com.carriez.RustDesk_server";
        let executable = "/Applications/RustDesk.app/Contents/MacOS/RustDesk";
        let value = macos_service_owned_launch_agent_test_plist(
            "com.attacker.RustDesk_server",
            &[
                executable,
                "--server",
                crate::common::SERVICE_OWNED_SERVER_ARG,
            ],
        );

        assert!(
            !macos_service_owned_server_launch_agent_plist_value_is_expected(
                &value, label, executable
            )
        );
    }

    #[test]
    fn macos_service_owned_launch_agent_plist_validation_rejects_run_at_load_false() {
        let label = "com.carriez.RustDesk_server";
        let executable = "/Applications/RustDesk.app/Contents/MacOS/RustDesk";
        let mut value = macos_service_owned_launch_agent_test_plist(
            label,
            &[
                executable,
                "--server",
                crate::common::SERVICE_OWNED_SERVER_ARG,
            ],
        );
        value
            .as_dictionary_mut()
            .unwrap()
            .insert("RunAtLoad".to_owned(), plist::Value::Boolean(false));

        assert!(
            !macos_service_owned_server_launch_agent_plist_value_is_expected(
                &value, label, executable
            )
        );
    }

    #[test]
    fn macos_service_owned_launch_agent_plist_validation_rejects_missing_keep_alive() {
        let label = "com.carriez.RustDesk_server";
        let executable = "/Applications/RustDesk.app/Contents/MacOS/RustDesk";
        let mut value = macos_service_owned_launch_agent_test_plist(
            label,
            &[
                executable,
                "--server",
                crate::common::SERVICE_OWNED_SERVER_ARG,
            ],
        );
        value.as_dictionary_mut().unwrap().remove("KeepAlive");

        assert!(
            !macos_service_owned_server_launch_agent_plist_value_is_expected(
                &value, label, executable
            )
        );
    }

    #[test]
    fn macos_service_owned_launch_agent_plist_validation_rejects_extra_keep_alive_key() {
        let label = "com.carriez.RustDesk_server";
        let executable = "/Applications/RustDesk.app/Contents/MacOS/RustDesk";
        let mut value = macos_service_owned_launch_agent_test_plist(
            label,
            &[
                executable,
                "--server",
                crate::common::SERVICE_OWNED_SERVER_ARG,
            ],
        );
        value
            .as_dictionary_mut()
            .unwrap()
            .get_mut("KeepAlive")
            .unwrap()
            .as_dictionary_mut()
            .unwrap()
            .insert("OtherCondition".to_owned(), plist::Value::Boolean(true));

        assert!(
            !macos_service_owned_server_launch_agent_plist_value_is_expected(
                &value, label, executable
            )
        );
    }

    #[test]
    fn macos_service_owned_server_live_argv_accepts_exact_service_owned_server() {
        let cmd = vec![
            "/Applications/RustDesk.app/Contents/MacOS/RustDesk".to_owned(),
            "--server".to_owned(),
            crate::common::SERVICE_OWNED_SERVER_ARG.to_owned(),
        ];

        assert!(macos_service_owned_server_live_argv_is_expected(&cmd));
    }

    #[test]
    fn macos_service_owned_server_live_argv_rejects_extra_arg() {
        let cmd = vec![
            "/Applications/RustDesk.app/Contents/MacOS/RustDesk".to_owned(),
            "--server".to_owned(),
            crate::common::SERVICE_OWNED_SERVER_ARG.to_owned(),
            "--tray".to_owned(),
        ];

        assert!(!macos_service_owned_server_live_argv_is_expected(&cmd));
    }

    #[test]
    fn macos_service_owned_server_live_argv_rejects_missing_service_arg() {
        let cmd = vec![
            "/Applications/RustDesk.app/Contents/MacOS/RustDesk".to_owned(),
            "--server".to_owned(),
        ];

        assert!(!macos_service_owned_server_live_argv_is_expected(&cmd));
    }

    #[test]
    fn macos_service_owned_server_live_argv_rejects_wrong_service_arg() {
        let cmd = vec![
            "/Applications/RustDesk.app/Contents/MacOS/RustDesk".to_owned(),
            "--server".to_owned(),
            "--tray".to_owned(),
        ];

        assert!(!macos_service_owned_server_live_argv_is_expected(&cmd));
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn main_protocol_rejects_global_data_frames() {
        let frame = serde_json::to_vec(&Data::Close).unwrap();
        assert!(serde_json::from_slice::<MainIpcRequest>(&frame).is_err());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn desktop_url_ipc_uses_closed_bounded_protocol() {
        let prefix = crate::get_uri_prefix();
        let url = format!("{prefix}connect/127.0.0.1:21118");
        let open = DesktopUrlIpcRequest::from_url(url.clone()).unwrap();
        assert_eq!(
            open,
            DesktopUrlIpcRequest::OpenUrl { url: url.clone() }
        );
        assert_eq!(
            DesktopUrlIpcRequest::from_url(prefix.clone()).unwrap(),
            DesktopUrlIpcRequest::Activate {}
        );
        assert_eq!(
            DesktopUrlIpcRequest::from_url(format!("{prefix}///")).unwrap(),
            DesktopUrlIpcRequest::Activate {}
        );
        let domain_url = format!("{prefix}file-transfer/example.com:21118");
        assert_eq!(
            DesktopUrlIpcRequest::from_url(domain_url.clone()).unwrap(),
            DesktopUrlIpcRequest::OpenUrl { url: domain_url }
        );
        assert!(DesktopUrlIpcRequest::from_url(String::new()).is_err());
        assert!(DesktopUrlIpcRequest::from_url("close".to_owned()).is_err());
        assert!(
            DesktopUrlIpcRequest::from_url("https://connect/127.0.0.1:21118".to_owned())
                .is_err()
        );
        assert!(
            DesktopUrlIpcRequest::from_url(format!("{prefix}connect/123456789")).is_err()
        );
        assert!(
            DesktopUrlIpcRequest::from_url(format!(
                "{prefix}connect/123456789@relay.example:21117"
            ))
            .is_err()
        );
        assert!(
            DesktopUrlIpcRequest::from_url(format!("{prefix}connect/example.com")).is_err()
        );
        assert!(
            DesktopUrlIpcRequest::from_url(format!(
                "{prefix}connect/127.0.0.1:21118?password=secret"
            ))
            .is_err()
        );
        assert!(
            DesktopUrlIpcRequest::from_url(format!(
                "{prefix}config/example.org:21118"
            ))
            .is_err()
        );
        assert!(
            DesktopUrlIpcRequest::from_url(format!(
                "{prefix}connect/{}",
                "a".repeat(DESKTOP_URL_IPC_MAX_ADDRESS_BYTES + 1)
            ))
            .is_err()
        );
        assert!(
            DesktopUrlIpcRequest::OpenUrl {
                url: prefix.clone()
            }
            .validate()
            .is_err()
        );

        let encoded = serde_json::to_vec(&open).unwrap();
        assert_eq!(
            encoded,
            format!(r#"{{"t":"OpenUrl","url":"{url}"}}"#).as_bytes()
        );
        assert_eq!(
            serde_json::from_slice::<DesktopUrlIpcRequest>(&encoded).unwrap(),
            open
        );
        assert!(
            serde_json::from_slice::<DesktopUrlIpcRequest>(
                br#"{"t":"OpenUrl","url":"rustdesk://connect/127.0.0.1","extra":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_slice::<DesktopUrlIpcRequest>(
                &serde_json::to_vec(&Data::Close).unwrap()
            )
            .is_err()
        );

        let (client_end, server_end) =
            tokio::io::duplex(DESKTOP_URL_IPC_MAX_FRAME_BYTES * 2);
        let mut client = ConnectionTmpl::new_desktop_url(client_end);
        let mut server = ConnectionTmpl::new_desktop_url(server_end);
        assert_eq!(
            client.inner.decoder().max_packet_length(),
            DESKTOP_URL_IPC_MAX_FRAME_BYTES
        );
        client
            .send_desktop_url_request_timeout(&open, DESKTOP_URL_IPC_IO_TIMEOUT_MS)
            .await
            .unwrap();
        assert_eq!(
            server
                .next_desktop_url_request_timeout(DESKTOP_URL_IPC_IO_TIMEOUT_MS)
                .await
                .unwrap()
                .validate()
                .unwrap(),
            open
        );

        let (bad_sender_end, bad_receiver_end) =
            tokio::io::duplex(DESKTOP_URL_IPC_MAX_FRAME_BYTES * 2);
        let mut bad_sender = ConnectionTmpl::new(bad_sender_end);
        let mut bad_receiver = ConnectionTmpl::new_desktop_url(bad_receiver_end);
        bad_sender.send(&Data::Close).await.unwrap();
        assert!(
            bad_receiver
                .next_desktop_url_request_timeout(DESKTOP_URL_IPC_IO_TIMEOUT_MS)
                .await
                .is_err()
        );

        let (oversize_sender_end, oversize_receiver_end) =
            tokio::io::duplex(DESKTOP_URL_IPC_MAX_FRAME_BYTES * 2);
        let mut oversize_sender = ConnectionTmpl::new(oversize_sender_end);
        let mut oversize_receiver =
            ConnectionTmpl::new_desktop_url(oversize_receiver_end);
        oversize_sender
            .send_raw(Bytes::from(vec![0; DESKTOP_URL_IPC_MAX_FRAME_BYTES + 1]))
            .await
            .unwrap();
        assert!(
            oversize_receiver
                .next_desktop_url_request_timeout(DESKTOP_URL_IPC_IO_TIMEOUT_MS)
                .await
                .is_err()
        );

        let (idle_end, idle_peer) = tokio::io::duplex(DESKTOP_URL_IPC_MAX_FRAME_BYTES);
        let mut idle = ConnectionTmpl::new_desktop_url(idle_end);
        assert!(idle.next_desktop_url_request_timeout(1).await.is_err());
        drop(idle_peer);
        assert!(
            idle.next_desktop_url_request_timeout(DESKTOP_URL_IPC_IO_TIMEOUT_MS)
                .await
                .is_err()
        );
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn an_installed_server_takes_settings_but_no_password_and_no_recording_policy() {
        let user_owned = MainIpcAuthority::UserOwned;
        let service_owned = MainIpcAuthority::ServiceOwned;

        assert!(user_owned.allows_main_channel_user_owned_password_write());
        assert!(!service_owned.allows_main_channel_user_owned_password_write());

        let recording = MainStatusOptionKey::AllowAutoRecordIncoming;
        assert!(user_owned.allows_main_channel_option_write(recording));
        assert!(!service_owned.allows_main_channel_option_write(recording));
        for key in [
            MainStatusOptionKey::AudioInput,
            MainStatusOptionKey::KeepAwakeDuringIncomingSessions,
            MainStatusOptionKey::AllowAutoDisconnect,
            MainStatusOptionKey::AutoDisconnectTimeout,
            MainStatusOptionKey::AllowRemoveWallpaper,
        ] {
            assert!(service_owned.allows_main_channel_option_write(key));
        }
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn main_config_keys_expose_typed_password_status_but_not_credential_storage() {
        assert!(main_config_key("id").is_none());
        assert_eq!(
            main_config_key("permanent-password-set"),
            Some(MainConfigKey::PermanentPasswordSet {})
        );
        assert!(main_config_key("local-permanent-password-set").is_none());
        assert!(main_config_key("permanent-password-is-preset").is_none());
        assert!(main_config_key("permanent-password-storage-and-salt").is_none());
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn service_channel_uses_closed_directional_protocol() {
        let request = serde_json::to_vec(&ServiceIpcRequest::LivenessProbe {}).unwrap();
        assert_eq!(request, br#"{"t":"LivenessProbe"}"#);
        assert_eq!(
            serde_json::from_slice::<ServiceIpcRequest>(&request).unwrap(),
            ServiceIpcRequest::LivenessProbe {}
        );
        assert!(serde_json::from_slice::<ServiceIpcResponse>(&request).is_err());
        assert!(
            serde_json::from_slice::<ServiceIpcRequest>(
                br#"{"t":"LivenessProbe","c":null}"#
            )
            .is_err()
        );

        let response = serde_json::to_vec(&ServiceIpcResponse::Liveness {}).unwrap();
        assert_eq!(response, br#"{"t":"Liveness"}"#);
        assert_eq!(
            serde_json::from_slice::<ServiceIpcResponse>(&response).unwrap(),
            ServiceIpcResponse::Liveness {}
        );
        assert!(serde_json::from_slice::<ServiceIpcRequest>(&response).is_err());
        assert!(
            serde_json::from_slice::<ServiceIpcResponse>(br#"{"t":"Liveness","c":null}"#)
                .is_err()
        );

        #[cfg(target_os = "macos")]
        {
            let readiness_request =
                serde_json::to_vec(&ServiceIpcRequest::EnsurePasswordRightReady {}).unwrap();
            assert_eq!(
                readiness_request,
                br#"{"t":"EnsurePasswordRightReady"}"#
            );
            assert_eq!(
                serde_json::from_slice::<ServiceIpcRequest>(&readiness_request).unwrap(),
                ServiceIpcRequest::EnsurePasswordRightReady {}
            );
            assert!(
                serde_json::from_slice::<ServiceIpcResponse>(&readiness_request).is_err()
            );
            assert!(serde_json::from_slice::<ServiceIpcRequest>(
                br#"{"t":"EnsurePasswordRightReady","c":null}"#
            )
            .is_err());

            let readiness_response = serde_json::to_vec(
                &ServiceIpcResponse::PasswordRightReady { ready: true },
            )
            .unwrap();
            assert_eq!(
                readiness_response,
                br#"{"t":"PasswordRightReady","ready":true}"#
            );
            assert_eq!(
                serde_json::from_slice::<ServiceIpcResponse>(&readiness_response).unwrap(),
                ServiceIpcResponse::PasswordRightReady { ready: true }
            );
            assert!(
                serde_json::from_slice::<ServiceIpcRequest>(&readiness_response).is_err()
            );
            assert!(serde_json::from_slice::<ServiceIpcResponse>(
                br#"{"t":"PasswordRightReady","ready":true,"c":null}"#
            )
            .is_err());
        }

        #[cfg(target_os = "windows")]
        {
            let share_rdp_request =
                serde_json::to_vec(&ServiceIpcRequest::SetShareRdp { enabled: true }).unwrap();
            assert_eq!(
                share_rdp_request,
                br#"{"t":"SetShareRdp","enabled":true}"#
            );
            assert_eq!(
                serde_json::from_slice::<ServiceIpcRequest>(&share_rdp_request).unwrap(),
                ServiceIpcRequest::SetShareRdp { enabled: true }
            );
            assert!(
                serde_json::from_slice::<ServiceIpcResponse>(&share_rdp_request).is_err()
            );
            assert!(serde_json::from_slice::<ServiceIpcRequest>(
                br#"{"t":"SetShareRdp","enabled":true,"c":null}"#
            )
            .is_err());

            let share_rdp_response =
                serde_json::to_vec(&ServiceIpcResponse::ShareRdpSet { accepted: true }).unwrap();
            assert_eq!(
                share_rdp_response,
                br#"{"t":"ShareRdpSet","accepted":true}"#
            );
            assert_eq!(
                serde_json::from_slice::<ServiceIpcResponse>(&share_rdp_response).unwrap(),
                ServiceIpcResponse::ShareRdpSet { accepted: true }
            );
            assert!(
                serde_json::from_slice::<ServiceIpcRequest>(&share_rdp_response).is_err()
            );
            assert!(serde_json::from_slice::<ServiceIpcResponse>(
                br#"{"t":"ShareRdpSet","accepted":true,"c":null}"#
            )
            .is_err());
        }

        let cross_purpose = serde_json::to_vec(&Data::Close).unwrap();
        assert!(serde_json::from_slice::<ServiceIpcRequest>(&cross_purpose).is_err());
        assert!(serde_json::from_slice::<ServiceIpcResponse>(&cross_purpose).is_err());

        let retired_credential_request = br#"{"t":"PermanentPasswordSnapshot"}"#;
        assert!(
            serde_json::from_slice::<ServiceIpcRequest>(retired_credential_request).is_err()
        );
        assert!(
            serde_json::from_slice::<ServiceIpcResponse>(retired_credential_request).is_err()
        );
    }

    #[test]
    fn windows_service_sas_channel_uses_closed_directional_protocol() {
        let request = serde_json::to_vec(&WindowsServiceSasIpcRequest::Dispatch {}).unwrap();
        assert_eq!(request, br#"{"t":"Dispatch"}"#);
        assert_eq!(
            serde_json::from_slice::<WindowsServiceSasIpcRequest>(&request).unwrap(),
            WindowsServiceSasIpcRequest::Dispatch {}
        );
        assert!(serde_json::from_slice::<WindowsServiceSasIpcResponse>(&request).is_err());
        assert!(
            serde_json::from_slice::<WindowsServiceSasIpcRequest>(
                br#"{"t":"Dispatch","c":null}"#
            )
            .is_err()
        );

        let response =
            serde_json::to_vec(&WindowsServiceSasIpcResponse::DispatchAccepted { accepted: true })
                .unwrap();
        assert_eq!(response, br#"{"t":"DispatchAccepted","accepted":true}"#);
        assert_eq!(
            serde_json::from_slice::<WindowsServiceSasIpcResponse>(&response).unwrap(),
            WindowsServiceSasIpcResponse::DispatchAccepted { accepted: true }
        );
        assert!(serde_json::from_slice::<WindowsServiceSasIpcRequest>(&response).is_err());
        assert!(serde_json::from_slice::<WindowsServiceSasIpcResponse>(
            br#"{"t":"DispatchAccepted","accepted":true,"c":null}"#
        )
        .is_err());

        let cross_purpose = serde_json::to_vec(&Data::Close).unwrap();
        assert!(serde_json::from_slice::<WindowsServiceSasIpcRequest>(&cross_purpose).is_err());
        assert!(serde_json::from_slice::<WindowsServiceSasIpcResponse>(&cross_purpose).is_err());
    }

    #[test]
    fn windows_service_credential_and_control_channels_use_closed_directional_protocols() {
        let credential_request = serde_json::to_vec(
            &WindowsServiceCredentialRequest::QuiesceCredentialReplica {
                transition_id: "transition".to_owned(),
            },
        )
        .unwrap();
        assert_eq!(
            credential_request,
            br#"{"t":"QuiesceCredentialReplica","c":{"transition_id":"transition"}}"#
        );
        assert_eq!(
            serde_json::from_slice::<WindowsServiceCredentialRequest>(&credential_request)
                .unwrap(),
            WindowsServiceCredentialRequest::QuiesceCredentialReplica {
                transition_id: "transition".to_owned(),
            }
        );
        assert!(
            serde_json::from_slice::<WindowsServiceControlRequest>(&credential_request).is_err()
        );
        assert!(
            serde_json::from_slice::<WindowsServiceCredentialRequest>(
                br#"{"t":"QuiesceCredentialReplica","c":{"transition_id":"transition"},"extra":true}"#
            )
            .is_err()
        );

        let control_request =
            serde_json::to_vec(&WindowsServiceControlRequest::Shutdown).unwrap();
        assert_eq!(control_request, br#"{"t":"Shutdown"}"#);
        assert_eq!(
            serde_json::from_slice::<WindowsServiceControlRequest>(&control_request).unwrap(),
            WindowsServiceControlRequest::Shutdown
        );
        assert!(
            serde_json::from_slice::<WindowsServiceCredentialRequest>(&control_request).is_err()
        );
        assert_eq!(
            serde_json::from_slice::<WindowsServiceControlRequest>(
                br#"{"t":"Shutdown","c":null}"#
            )
            .unwrap(),
            WindowsServiceControlRequest::Shutdown
        );
        assert!(serde_json::from_slice::<WindowsServiceControlRequest>(
            br#"{"t":"Shutdown","extra":true}"#
        )
        .is_err());

        let credential_response =
            serde_json::to_vec(&WindowsServiceCredentialResponse::Rejected).unwrap();
        assert_eq!(credential_response, br#"{"t":"Rejected"}"#);
        assert_eq!(
            serde_json::from_slice::<WindowsServiceCredentialResponse>(&credential_response)
                .unwrap(),
            WindowsServiceCredentialResponse::Rejected
        );
        assert!(
            serde_json::from_slice::<WindowsServiceCredentialRequest>(&credential_response)
                .is_err()
        );
        assert!(
            serde_json::from_slice::<WindowsServiceControlResponse>(&credential_response).is_err()
        );
        let state_with_unknown_field = serde_json::json!({
            "t": "State",
            "c": {
                "transition_id": null,
                "replica_tag": vec![0; 32],
                "quiesced": false,
                "extra": true,
            },
        });
        assert!(serde_json::from_value::<WindowsServiceCredentialResponse>(
            state_with_unknown_field
        )
        .is_err());

        let control_response =
            serde_json::to_vec(&WindowsServiceControlResponse::ShutdownAccepted).unwrap();
        assert_eq!(control_response, br#"{"t":"ShutdownAccepted"}"#);
        assert_eq!(
            serde_json::from_slice::<WindowsServiceControlResponse>(&control_response).unwrap(),
            WindowsServiceControlResponse::ShutdownAccepted
        );
        assert!(
            serde_json::from_slice::<WindowsServiceControlRequest>(&control_response).is_err()
        );
        assert!(
            serde_json::from_slice::<WindowsServiceCredentialResponse>(&control_response).is_err()
        );

        let cross_purpose = serde_json::to_vec(&Data::Close).unwrap();
        assert!(
            serde_json::from_slice::<WindowsServiceCredentialRequest>(&cross_purpose).is_err()
        );
        assert!(
            serde_json::from_slice::<WindowsServiceCredentialResponse>(&cross_purpose).is_err()
        );
        assert!(serde_json::from_slice::<WindowsServiceControlRequest>(&cross_purpose).is_err());
        assert!(serde_json::from_slice::<WindowsServiceControlResponse>(&cross_purpose).is_err());
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[tokio::test(flavor = "current_thread")]
    async fn whiteboard_channel_uses_closed_directional_bounded_protocols() {
        let owner_proof = WhiteboardOwnerHandshake::ServerProof {
            proof: "owner-proof".to_owned(),
        };
        let encoded_owner = serde_json::to_vec(&owner_proof).unwrap();
        assert_eq!(
            encoded_owner,
            br#"{"t":"ServerProof","proof":"owner-proof"}"#
        );
        assert_eq!(
            serde_json::from_slice::<WhiteboardOwnerHandshake>(&encoded_owner).unwrap(),
            owner_proof
        );
        assert!(
            serde_json::from_slice::<WhiteboardHelperHandshake>(&encoded_owner).is_err()
        );
        assert!(
            serde_json::from_slice::<WhiteboardOwnerHandshake>(
                br#"{"t":"ServerProof","proof":"owner-proof","extra":true}"#
            )
            .is_err()
        );

        let helper_challenge = WhiteboardHelperHandshake::ServerChallenge {
            challenge: "helper-challenge".to_owned(),
        };
        let encoded_helper = serde_json::to_vec(&helper_challenge).unwrap();
        assert_eq!(
            encoded_helper,
            br#"{"t":"ServerChallenge","challenge":"helper-challenge"}"#
        );
        assert_eq!(
            serde_json::from_slice::<WhiteboardHelperHandshake>(&encoded_helper).unwrap(),
            helper_challenge
        );
        assert!(
            serde_json::from_slice::<WhiteboardOwnerHandshake>(&encoded_helper).is_err()
        );

        let command = WhiteboardIpcCommand::Bind {
            conn_id: 7,
            token: "token".to_owned(),
        };
        let encoded_command = serde_json::to_vec(&command).unwrap();
        assert_eq!(
            encoded_command,
            br#"{"t":"Bind","conn_id":7,"token":"token"}"#
        );
        assert!(
            serde_json::from_slice::<WhiteboardOwnerHandshake>(&encoded_command).is_err()
        );
        assert!(
            serde_json::from_slice::<WhiteboardHelperHandshake>(&encoded_command).is_err()
        );
        assert!(
            serde_json::from_slice::<WhiteboardIpcCommand>(
                br#"{"t":"Bind","conn_id":7,"token":"token","extra":true}"#
            )
            .is_err()
        );
        let cross_purpose = serde_json::to_vec(&Data::Close).unwrap();
        assert!(
            serde_json::from_slice::<WhiteboardOwnerHandshake>(&cross_purpose).is_err()
        );
        assert!(
            serde_json::from_slice::<WhiteboardHelperHandshake>(&cross_purpose).is_err()
        );
        assert!(serde_json::from_slice::<WhiteboardIpcCommand>(&cross_purpose).is_err());

        let (owner_end, helper_end) = tokio::io::duplex(WHITEBOARD_IPC_MAX_FRAME_BYTES * 2);
        let mut owner = ConnectionTmpl::new_whiteboard(owner_end);
        let mut helper = ConnectionTmpl::new_whiteboard(helper_end);
        assert_eq!(
            owner.inner.decoder().max_packet_length(),
            WHITEBOARD_IPC_MAX_FRAME_BYTES
        );
        helper
            .send_whiteboard_helper_handshake_timeout(
                &helper_challenge,
                WHITEBOARD_IPC_IO_TIMEOUT_MS,
            )
            .await
            .unwrap();
        assert_eq!(
            owner
                .next_whiteboard_helper_handshake_timeout(WHITEBOARD_IPC_IO_TIMEOUT_MS)
                .await
                .unwrap(),
            helper_challenge
        );
        owner
            .send_whiteboard_owner_handshake_timeout(
                &owner_proof,
                WHITEBOARD_IPC_IO_TIMEOUT_MS,
            )
            .await
            .unwrap();
        assert_eq!(
            helper
                .next_whiteboard_owner_handshake_timeout(WHITEBOARD_IPC_IO_TIMEOUT_MS)
                .await
                .unwrap(),
            owner_proof
        );
        owner
            .send_whiteboard_command_timeout(&command, WHITEBOARD_IPC_IO_TIMEOUT_MS)
            .await
            .unwrap();
        match helper
            .next_whiteboard_command_timeout(WHITEBOARD_IPC_IO_TIMEOUT_MS)
            .await
            .unwrap()
            .unwrap()
        {
            WhiteboardIpcCommand::Bind { conn_id, token } => {
                assert_eq!(conn_id, 7);
                assert_eq!(token, "token");
            }
            _ => panic!("unexpected whiteboard command"),
        }

        let cursor_command = WhiteboardIpcCommand::Cursor {
            conn_id: 7,
            token: "token".to_owned(),
            cursor: crate::whiteboard::Cursor {
                x: 1.0,
                y: 2.0,
                argb: 3,
                btns: 0,
                text: "owner".to_owned(),
            },
        };
        let encoded_cursor = serde_json::to_vec(&cursor_command).unwrap();
        match serde_json::from_slice::<WhiteboardIpcCommand>(&encoded_cursor).unwrap() {
            WhiteboardIpcCommand::Cursor {
                conn_id,
                token,
                cursor,
            } => {
                assert_eq!(conn_id, 7);
                assert_eq!(token, "token");
                assert_eq!(cursor.text, "owner");
            }
            _ => panic!("unexpected whiteboard cursor command"),
        }
        assert!(serde_json::from_slice::<WhiteboardIpcCommand>(
            br#"{"t":"Event","conn_id":7,"token":"token","event":{"t":"Clear"}}"#,
        )
        .is_err());

        assert!(helper
            .next_whiteboard_command_timeout(1)
            .await
            .unwrap()
            .is_none());
        owner.send(&Data::Close).await.unwrap();
        assert!(
            helper
                .next_whiteboard_command_timeout(WHITEBOARD_IPC_IO_TIMEOUT_MS)
                .await
                .is_err()
        );

        let (oversize_end, _oversize_peer) =
            tokio::io::duplex(WHITEBOARD_IPC_MAX_FRAME_BYTES * 2);
        let mut oversize = ConnectionTmpl::new_whiteboard(oversize_end);
        let oversize_command = WhiteboardIpcCommand::Cursor {
            conn_id: 7,
            token: "token".to_owned(),
            cursor: crate::whiteboard::Cursor {
                x: 0.0,
                y: 0.0,
                argb: 0,
                btns: 0,
                text: "x".repeat(WHITEBOARD_IPC_MAX_FRAME_BYTES),
            },
        };
        assert!(
            oversize
                .send_whiteboard_command_timeout(
                    &oversize_command,
                    WHITEBOARD_IPC_IO_TIMEOUT_MS,
                )
                .await
                .is_err()
        );

        let (reset_end, reset_peer) = tokio::io::duplex(WHITEBOARD_IPC_MAX_FRAME_BYTES);
        let mut reset = ConnectionTmpl::new_whiteboard(reset_end);
        drop(reset_peer);
        assert!(
            reset
                .next_whiteboard_command_timeout(WHITEBOARD_IPC_IO_TIMEOUT_MS)
                .await
                .is_err()
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn pa_capture_peer_fixture() {
        let Ok(socket_path) = std::env::var("RUSTDESK_PA_PEER_SOCKET_FOR_TEST") else {
            return;
        };
        let mut socket = std::os::unix::net::UnixStream::connect(socket_path).unwrap();
        let mut byte = [0u8; 1];
        assert_eq!(std::io::Read::read(&mut socket, &mut byte).unwrap(), 0);
    }

    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "current_thread")]
    async fn r_s11iu_pa_capture_peer_comes_from_the_kernel_socket() {
        use std::os::unix::fs::DirBuilderExt;

        let owner = current_linux_process_identity().unwrap();
        let (local_socket, _other_end) = tokio::net::UnixStream::pair().unwrap();
        let local = ConnectionTmpl::new_pulse_audio(local_socket);
        assert_eq!(ipc_auth::linux_kernel_peer_process_identity(&local, "_pa").unwrap(), owner);

        let directory = std::env::temp_dir().join(format!(
            "rustdesk-pa-peer-{}-{:016x}",
            std::process::id(),
            hbb_common::rand::random::<u64>()
        ));
        let mut builder = std::fs::DirBuilder::new();
        builder.mode(0o700).create(&directory).unwrap();
        let socket_path = directory.join("pa.sock");
        let listener = tokio::net::UnixListener::bind(&socket_path).unwrap();
        let mut child = tokio::process::Command::new(std::env::current_exe().unwrap());
        child
            .arg("--exact")
            .arg("ipc::test::pa_capture_peer_fixture")
            .env("RUSTDESK_PA_PEER_SOCKET_FOR_TEST", &socket_path)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        let mut child = child.spawn().unwrap();
        let (socket, _) = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            listener.accept(),
        )
        .await
        .unwrap()
        .unwrap();
        let peer = ConnectionTmpl::new_pulse_audio(socket);
        let observed = ipc_auth::linux_kernel_peer_process_identity(&peer, "_pa").unwrap();
        assert_eq!(observed.pid(), child.id().unwrap());
        assert_eq!(observed.uid(), owner.uid());
        assert_ne!(observed, owner);
        drop(peer);
        assert!(tokio::time::timeout(std::time::Duration::from_secs(5), child.wait())
            .await
            .unwrap()
            .unwrap()
            .success());
        drop(listener);
        std::fs::remove_file(socket_path).unwrap();
        std::fs::remove_dir(directory).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "current_thread")]
    async fn linux_pulse_audio_channel_uses_closed_bounded_protocol() {
        let request = LinuxPulseAudioIpcRequest::StartCapture {
            token: "token".to_owned(),
            source: "monitor".to_owned(),
        };
        let encoded = serde_json::to_vec(&request).unwrap();
        assert_eq!(
            encoded,
            br#"{"t":"StartCapture","token":"token","source":"monitor"}"#
        );
        assert_eq!(
            serde_json::from_slice::<LinuxPulseAudioIpcRequest>(&encoded).unwrap(),
            request
        );
        assert!(
            serde_json::from_slice::<LinuxPulseAudioIpcRequest>(
                br#"{"t":"StartCapture","owner":{"pid":7,"uid":1000,"start_time":"42"},"token":"token","source":"monitor"}"#
            )
            .is_err()
        );
        let cross_purpose = serde_json::to_vec(&Data::Close).unwrap();
        assert!(
            serde_json::from_slice::<LinuxPulseAudioIpcRequest>(&cross_purpose).is_err()
        );
        assert_eq!(
            PULSE_AUDIO_IPC_AUDIO_FRAME_BYTES,
            crate::audio_service::AUDIO_DATA_SIZE_U8
        );

        let (client_end, server_end) =
            tokio::io::duplex(PULSE_AUDIO_IPC_MAX_FRAME_BYTES * 2);
        let mut client = ConnectionTmpl::new_pulse_audio(client_end);
        let mut server = ConnectionTmpl::new_pulse_audio(server_end);
        assert_eq!(
            client.inner.decoder().max_packet_length(),
            PULSE_AUDIO_IPC_MAX_FRAME_BYTES
        );
        client
            .send_pulse_audio_request_timeout(&request, PULSE_AUDIO_IPC_IO_TIMEOUT_MS)
            .await
            .unwrap();
        assert_eq!(
            server
                .next_pulse_audio_request_timeout(PULSE_AUDIO_IPC_IO_TIMEOUT_MS)
                .await
                .unwrap(),
            Some(request)
        );

        let audio = Bytes::from(vec![1; PULSE_AUDIO_IPC_AUDIO_FRAME_BYTES]);
        server
            .send_pulse_audio_frame_timeout(audio.clone(), PULSE_AUDIO_IPC_IO_TIMEOUT_MS)
            .await
            .unwrap();
        let received = client
            .next_pulse_audio_frame_timeout(PULSE_AUDIO_IPC_IO_TIMEOUT_MS)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(received.as_ref(), audio.as_ref());
        server
            .send_pulse_audio_frame_timeout(Bytes::new(), PULSE_AUDIO_IPC_IO_TIMEOUT_MS)
            .await
            .unwrap();
        assert!(
            client
                .next_pulse_audio_frame_timeout(PULSE_AUDIO_IPC_IO_TIMEOUT_MS)
                .await
                .unwrap()
                .unwrap()
                .is_empty()
        );
        assert!(
            server
                .send_pulse_audio_frame_timeout(
                    Bytes::from(vec![1; PULSE_AUDIO_IPC_AUDIO_FRAME_BYTES - 1]),
                    PULSE_AUDIO_IPC_IO_TIMEOUT_MS,
                )
                .await
                .is_err()
        );
        assert!(
            server
                .send_pulse_audio_frame_timeout(
                    Bytes::from(vec![1; PULSE_AUDIO_IPC_MAX_FRAME_BYTES + 1]),
                    PULSE_AUDIO_IPC_IO_TIMEOUT_MS,
                )
                .await
                .is_err()
        );

        let (bad_sender_end, bad_receiver_end) =
            tokio::io::duplex(PULSE_AUDIO_IPC_MAX_FRAME_BYTES);
        let mut bad_sender = ConnectionTmpl::new(bad_sender_end);
        let mut bad_receiver = ConnectionTmpl::new_pulse_audio(bad_receiver_end);
        bad_sender
            .send_raw(Bytes::from(vec![
                1;
                PULSE_AUDIO_IPC_AUDIO_FRAME_BYTES - 1
            ]))
            .await
            .unwrap();
        assert!(
            bad_receiver
                .next_pulse_audio_frame_timeout(PULSE_AUDIO_IPC_IO_TIMEOUT_MS)
                .await
                .is_err()
        );

        let (idle_end, idle_peer) = tokio::io::duplex(PULSE_AUDIO_IPC_MAX_FRAME_BYTES);
        let mut idle = ConnectionTmpl::new_pulse_audio(idle_end);
        assert_eq!(
            idle.next_pulse_audio_frame_timeout(1).await.unwrap(),
            None
        );
        drop(idle_peer);
        assert!(
            idle.next_pulse_audio_frame_timeout(PULSE_AUDIO_IPC_IO_TIMEOUT_MS)
                .await
                .is_err()
        );
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn privileged_and_main_connections_use_bounded_frame_codecs() {
        let (service_end, _peer_end) = tokio::io::duplex(SERVICE_IPC_MAX_FRAME_BYTES * 2);
        let service = ConnectionTmpl::new_protected_service(service_end);
        assert_eq!(
            service.inner.decoder().max_packet_length(),
            SERVICE_IPC_MAX_FRAME_BYTES
        );

        let (main_end, _peer_end) = tokio::io::duplex(MAIN_IPC_MAX_FRAME_BYTES * 2);
        let main = ConnectionTmpl::new_main(main_end);
        assert_eq!(
            main.inner.decoder().max_packet_length(),
            MAIN_IPC_MAX_FRAME_BYTES
        );

        let (generic_end, _peer_end) = tokio::io::duplex(SERVICE_IPC_MAX_FRAME_BYTES * 2);
        let generic = ConnectionTmpl::new(generic_end);
        assert_eq!(generic.inner.decoder().max_packet_length(), usize::MAX);
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn main_status_options_are_explicitly_allowlisted_and_bounded() {
        use hbb_common::config::keys;

        let options = MainStatusOptions::from_map(HashMap::from([
            (keys::OPTION_ENABLE_KEYBOARD.to_owned(), "Y".to_owned()),
            ("audio-input".to_owned(), "default".to_owned()),
        ]))
        .unwrap()
        .into_map()
        .unwrap();
        assert_eq!(options.get(keys::OPTION_ENABLE_KEYBOARD).unwrap(), "Y");
        assert_eq!(options.get("audio-input").unwrap(), "default");

        assert!(MainStatusOptions::from_map(HashMap::from([(
            keys::OPTION_KEY.to_owned(),
            "secret".to_owned(),
        )]))
        .is_err());
        assert!(MainStatusOptions::from_map(HashMap::from([(
            keys::OPTION_PROXY_PASSWORD.to_owned(),
            "secret".to_owned(),
        )]))
        .is_err());
        assert!(MainStatusOptions::from_map(HashMap::from([(
            keys::OPTION_API_SERVER.to_owned(),
            "retired".to_owned(),
        )]))
        .is_err());
        assert!(MainStatusOptions::from_map(HashMap::from([(
            "future-credential".to_owned(),
            "secret".to_owned(),
        )]))
        .is_err());
        assert!(MainStatusOptions::from_map(HashMap::from([(
            keys::OPTION_ENABLE_KEYBOARD.to_owned(),
            "x".repeat(MAIN_IPC_MAX_OPTION_VALUE_BYTES + 1),
        )]))
        .is_err());
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn main_status_options_reject_duplicate_typed_keys() {
        let options = MainStatusOptions(vec![
            MainStatusOption {
                key: MainStatusOptionKey::EnableKeyboard,
                value: "Y".to_owned(),
            },
            MainStatusOption {
                key: MainStatusOptionKey::EnableKeyboard,
                value: "N".to_owned(),
            },
        ]);
        assert!(options.into_map().is_err());
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn main_option_mutation_is_single_key_and_receiver_effective() {
        let request = MainIpcRequest::SetOption(
            MainStatusOption::from_pair("audio-input", "microphone".to_owned()).unwrap(),
        );
        let request_json = serde_json::to_string(&request).unwrap();
        assert_eq!(
            request_json,
            r#"{"t":"SetOption","c":{"key":"AudioInput","value":"microphone"}}"#
        );

        let response = MainIpcResponse::OptionSet {
            result: IpcMutationResult::Applied,
            effective: Some(
                MainStatusOption::from_pair("audio-input", "receiver-device".to_owned()).unwrap(),
            ),
        };
        let response_json = serde_json::to_string(&response).unwrap();
        let response: MainIpcResponse = serde_json::from_str(&response_json).unwrap();
        match response {
            MainIpcResponse::OptionSet {
                result: IpcMutationResult::Applied,
                effective: Some(effective),
            } => {
                let (key, value) = effective.into_pair().unwrap();
                assert_eq!(key, MainStatusOptionKey::AudioInput);
                assert_eq!(value, "receiver-device");
            }
            _ => panic!("unexpected option mutation response"),
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "current_thread")]
    async fn ordinary_option_ack_waits_for_persistence() {
        use std::os::unix::fs::PermissionsExt;
        const ROOT_ENV: &str = "RUSTDESK_OPTION_ACK_TEST_ROOT";
        let Some(root) = std::env::var_os(ROOT_ENV) else {
            let root = std::env::temp_dir().join(format!("option-ack-{}", hbb_common::uuid::Uuid::new_v4()));
            std::fs::create_dir(&root).unwrap();
            let output = tokio::process::Command::new(std::env::current_exe().unwrap())
                .args(["ipc::test::ordinary_option_ack_waits_for_persistence", "--exact", "--color", "never", "--test-threads=1", "--nocapture"])
                .env(ROOT_ENV, &root)
                .env("XDG_CONFIG_HOME", &root)
                .output().await.unwrap();
            std::fs::remove_dir_all(&root).unwrap();
            assert!(output.stdout.len() + output.stderr.len() <= 16384);
            for line in String::from_utf8(output.stdout).unwrap().lines() {
                if let Some(start) = line.find("OPTION_ACK_") {
                    println!("{}", &line[start..]);
                }
            }
            assert!(output.status.success(), "option acknowledgement worker failed: {}", String::from_utf8_lossy(&output.stderr));
            return;
        };
        let root = std::path::PathBuf::from(root);
        assert_ne!(unsafe { libc::geteuid() }, 0);
        assert_eq!(MainIpcAuthority::for_current_process(), MainIpcAuthority::UserOwned);
        let file = config::Config2::file();
        assert!(file.starts_with(&root));
        Config::set_option("enable-abr".into(), "N".into()).unwrap();
        let original = std::fs::read(&file).unwrap();
        let parent = file.parent().unwrap();
        let socket_path = root.join("request.sock").to_str().unwrap().to_owned();
        let mut incoming = Endpoint::new(socket_path.clone()).incoming().unwrap();

        fn frame(payload: Vec<u8>) -> Bytes {
            let mut frame = bytes::BytesMut::new();
            hbb_common::tokio_util::codec::Encoder::encode(
                &mut BytesCodec::new(), Bytes::from(payload), &mut frame,
            ).unwrap();
            frame.freeze()
        }

        async fn transact(
            incoming: &mut Incoming,
            socket_path: &str,
            frame: Bytes,
        ) -> Option<MainIpcResponse> {
            use hbb_common::tokio::io::AsyncWriteExt;
            timeout(5_000, async {
                let (accepted, client) = tokio::join!(
                    incoming.next(), Endpoint::connect(socket_path.to_owned()),
                );
                let stream = Connection::new_main(accepted.unwrap().unwrap());
                assert_eq!(stream.peer_uid(), Some(unsafe { libc::geteuid() }));
                let permit = try_acquire_main_ipc_transaction_slot(&stream).unwrap();
                let mut client = ConnectionTmpl::new_main(client.unwrap());
                let (_, response) = tokio::join!(
                    handle_main_ipc_transaction(stream, permit),
                    async {
                        client.inner.get_mut().write_all(&frame).await.unwrap();
                        client.inner.next().await.transpose().unwrap()
                    },
                );
                response.map(|bytes| serde_json::from_slice(&bytes).unwrap())
            }).await.unwrap()
        }

        let request = |value: &str| frame(serde_json::to_vec(&MainIpcRequest::SetOption(
            MainStatusOption::from_pair("enable-abr", value.into()).unwrap()
        )).unwrap());
        std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o500)).unwrap();
        let refused = transact(&mut incoming, &socket_path, request("Y")).await;
        let failure_reported = matches!(refused, Some(MainIpcResponse::OptionSet {
            result: IpcMutationResult::InternalFailure, effective: None,
        }));
        let memory_preserved = Config::get_option("enable-abr") == "N";
        let file_preserved = std::fs::read(&file).unwrap() == original;
        std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700)).unwrap();

        let mut oversized_header = frame(vec![b' '; MAIN_IPC_MAX_FRAME_BYTES + 1]);
        oversized_header.truncate(3);
        let mut rejected = 0;
        let mut preserved = 0;
        for (name, frame) in [
            ("extra_envelope", frame(br#"{"t":"SetOption","c":{"key":"EnableAbr","value":"Y"},"future":true}"#.to_vec())),
            ("extra_option", frame(br#"{"t":"SetOption","c":{"key":"EnableAbr","value":"Y","future":true}}"#.to_vec())),
            ("unknown_key", frame(br#"{"t":"SetOption","c":{"key":"PermanentPassword","value":"unused"}}"#.to_vec())),
            ("retired_config", frame(br#"{"t":"SyncConfig","c":[{},{}]}"#.to_vec())),
            ("retired_password", frame(br#"{"t":"SetPermanentPassword","c":"unused"}"#.to_vec())),
            ("duplicate_value", frame(br#"{"t":"SetOption","c":{"key":"EnableAbr","value":"N","value":"Y"}}"#.to_vec())),
            ("trailing_json", frame(br#"{"t":"SetOption","c":{"key":"EnableAbr","value":"Y"}}{}"#.to_vec())),
            ("invalid_utf8", frame(vec![0xff])),
            ("oversized_header", oversized_header),
        ] {
            let before = Config::get_options();
            let before_file = std::fs::read(&file).unwrap();
            let response = transact(&mut incoming, &socket_path, frame).await;
            let closed = response.is_none();
            let unchanged = Config::get_options() == before
                && std::fs::read(&file).unwrap() == before_file;
            rejected += usize::from(closed);
            preserved += usize::from(unchanged);
            println!("OPTION_ACK_FRAME_CASE=observed name={name} rejected={closed} preserved={unchanged}");
            let reset = transact(&mut incoming, &socket_path, request("N")).await;
            assert!(matches!(reset, Some(MainIpcResponse::OptionSet {
                result: IpcMutationResult::Applied, effective: Some(value),
            }) if value.key == MainStatusOptionKey::EnableAbr && value.value == "N"));
        }
        let before = Config::get_options();
        let before_file = std::fs::read(&file).unwrap();
        let oversized_value = frame(serde_json::to_vec(&MainIpcRequest::SetOption(
            MainStatusOption {
                key: MainStatusOptionKey::EnableAbr,
                value: "x".repeat(MAIN_IPC_MAX_OPTION_VALUE_BYTES + 1),
            },
        )).unwrap());
        let response = transact(&mut incoming, &socket_path, oversized_value).await;
        let value_rejected = matches!(response, Some(MainIpcResponse::OptionSet {
            result: IpcMutationResult::Rejected, effective: None,
        }));
        let value_preserved = Config::get_options() == before
            && std::fs::read(&file).unwrap() == before_file;
        rejected += usize::from(value_rejected);
        preserved += usize::from(value_preserved);
        println!("OPTION_ACK_FRAME_CASE=observed name=oversized_value rejected={value_rejected} preserved={value_preserved}");

        let applied = transact(&mut incoming, &socket_path, request("Y")).await;
        let retry_applied = matches!(applied, Some(MainIpcResponse::OptionSet {
            result: IpcMutationResult::Applied, effective: Some(value),
        }) if value.key == MainStatusOptionKey::EnableAbr && value.value == "Y");
        let stored: config::Config2 = config::load_path(file);
        let retry_persisted = stored.options.get("enable-abr").map(String::as_str) == Some("Y");
        drop(incoming);
        println!("OPTION_ACK_NATIVE=observed failure_reported={failure_reported} memory_preserved={memory_preserved} file_preserved={file_preserved} retry_applied={retry_applied} retry_persisted={retry_persisted} peer=unix");
        println!("OPTION_ACK_FRAMED=observed cases=10 rejected={rejected} preserved={preserved} peer=unix transaction=production");
        assert!(failure_reported && memory_preserved && file_preserved && retry_applied && retry_persisted);
        assert_eq!((rejected, preserved), (10, 10));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn outbound_frames_are_rejected_before_exceeding_the_active_codec_limit() {
        let (json_end, _peer_end) = tokio::io::duplex(64);
        let mut json = ConnectionTmpl::new_with_max_packet_length(json_end, 16);
        assert!(json.send_json(&"x".repeat(32)).await.is_err());

        let (raw_end, _peer_end) = tokio::io::duplex(64);
        let mut raw = ConnectionTmpl::new_with_max_packet_length(raw_end, 16);
        assert!(raw.send_raw(Bytes::from(vec![0; 17])).await.is_err());
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn password_mutation_ledger_is_idempotent_value_bound_and_shutdown_aware() {
        let coordinator = PasswordMutationCoordinator::new();
        let operation_id = hbb_common::uuid::Uuid::new_v4().to_string();
        let kind = PasswordMutationKind::UserOwned;

        let first = coordinator.prepare(&operation_id, kind, "first");
        assert_eq!(first.status, PasswordMutationStatus::Prepared);
        assert!(first.owns_preparation);
        let retry = coordinator.prepare(&operation_id, kind, "first");
        assert_eq!(retry.status, PasswordMutationStatus::Prepared);
        assert!(!retry.owns_preparation);
        let mismatch = coordinator.prepare(&operation_id, kind, "second");
        assert_eq!(
            mismatch.status,
            PasswordMutationStatus::Complete(IpcMutationResult::Rejected)
        );
        assert!(!mismatch.owns_preparation);
        let kind_mismatch =
            coordinator.prepare(&operation_id, PasswordMutationKind::ServiceOwned, "first");
        assert_eq!(
            kind_mismatch.status,
            PasswordMutationStatus::Complete(IpcMutationResult::Rejected)
        );
        assert!(coordinator.acknowledge(&operation_id, kind, "first"));
        assert_eq!(
            coordinator.status(&operation_id, kind),
            PasswordMutationStatus::Pending
        );
        coordinator.complete(&operation_id, kind, IpcMutationResult::Applied);
        coordinator.begin_shutdown();
        assert_eq!(
            coordinator.status(&operation_id, kind),
            PasswordMutationStatus::Complete(IpcMutationResult::Applied)
        );
        let after_shutdown =
            coordinator.prepare(&hbb_common::uuid::Uuid::new_v4().to_string(), kind, "new");
        assert_eq!(after_shutdown.status, PasswordMutationStatus::ShuttingDown);
        assert!(!after_shutdown.owns_preparation);
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn password_mutation_replay_secrets_are_keyed_and_erased_on_clear() {
        let coordinator = PasswordMutationCoordinator::new();
        let operation_id = hbb_common::uuid::Uuid::new_v4().to_string();
        let kind = PasswordMutationKind::UserOwned;
        assert!(
            coordinator
                .prepare(&operation_id, kind, "secret")
                .owns_preparation
        );
        assert!(coordinator.acknowledge(&operation_id, kind, "secret"));
        coordinator.complete(&operation_id, kind, IpcMutationResult::Applied);

        {
            let ledger = coordinator.ledger.lock().unwrap();
            let entry = ledger.entries.get(&operation_id).unwrap();
            let raw = hbb_common::sodiumoxide::crypto::hash::sha256::hash(b"secret");
            assert_ne!(entry.fingerprint.0.as_ref(), raw.0.as_slice());
            assert!(ledger.fingerprint_key.0.iter().any(|byte| *byte != 0));
        }

        coordinator.begin_shutdown();
        coordinator.clear_after_transactions_drain();
        let ledger = coordinator.ledger.lock().unwrap();
        assert!(ledger.entries.is_empty());
        assert!(ledger.fingerprint_key.0.iter().all(|byte| *byte == 0));
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn unattended_password_length_is_rejected_before_transport() {
        let maximum = SensitivePassword::new("x".repeat(UNATTENDED_PASSWORD_MAX_BYTES));
        assert!(validate_unattended_password_value(&maximum).is_ok());
        let oversized = SensitivePassword::new("x".repeat(UNATTENDED_PASSWORD_MAX_BYTES + 1));
        assert!(validate_unattended_password_value(&oversized).is_err());
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn password_mutation_prepared_is_irrevocable_and_retry_cannot_release_owner() {
        let coordinator = PasswordMutationCoordinator::new();
        let operation_id = hbb_common::uuid::Uuid::new_v4().to_string();
        let kind = PasswordMutationKind::UserOwned;

        let owner = coordinator.prepare(&operation_id, kind, "value");
        assert_eq!(owner.status, PasswordMutationStatus::Prepared);
        assert!(owner.owns_preparation);

        let retry = coordinator.prepare(&operation_id, kind, "value");
        assert_eq!(retry.status, PasswordMutationStatus::Prepared);
        assert!(!retry.owns_preparation);
        assert!(coordinator.acknowledge(&operation_id, kind, "value"));
        coordinator.complete(&operation_id, kind, IpcMutationResult::Applied);

        assert_eq!(
            coordinator.status(&operation_id, kind),
            PasswordMutationStatus::Complete(IpcMutationResult::Applied)
        );
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn password_mutation_admission_failure_is_terminal() {
        let coordinator = PasswordMutationCoordinator::new();
        let operation_id = hbb_common::uuid::Uuid::new_v4().to_string();
        let kind = PasswordMutationKind::ServiceOwned;

        let owner = coordinator.prepare(&operation_id, kind, "value");
        assert!(owner.owns_preparation);
        assert!(coordinator.fail_admitted(&operation_id, kind, "value"));
        assert_eq!(
            coordinator.status(&operation_id, kind),
            PasswordMutationStatus::Complete(IpcMutationResult::InternalFailure)
        );
        assert!(!coordinator.fail_admitted(&operation_id, kind, "value"));
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn password_mutation_capacity_never_evicts_live_operations() {
        let coordinator = PasswordMutationCoordinator::new();
        for index in 0..PASSWORD_MUTATION_RESULT_BUDGET {
            let operation_id = hbb_common::uuid::Uuid::from_u128(index as u128 + 1).to_string();
            let preparation =
                coordinator.prepare(&operation_id, PasswordMutationKind::UserOwned, "value");
            assert!(preparation.owns_preparation);
        }
        let overflow = coordinator.prepare(
            &hbb_common::uuid::Uuid::from_u128(10_000).to_string(),
            PasswordMutationKind::UserOwned,
            "value",
        );
        assert_eq!(
            overflow.status,
            PasswordMutationStatus::Complete(IpcMutationResult::Rejected)
        );
        assert!(!overflow.owns_preparation);
        assert_eq!(
            coordinator
                .ledger
                .lock()
                .unwrap()
                .entries
                .values()
                .filter(|entry| entry.state == PasswordMutationState::Prepared)
                .count(),
            PASSWORD_MUTATION_RESULT_BUDGET
        );
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn password_mutation_completed_results_are_value_bound_until_bounded_eviction() {
        let coordinator = PasswordMutationCoordinator::new();
        let first_id = hbb_common::uuid::Uuid::from_u128(1).to_string();
        let last_id =
            hbb_common::uuid::Uuid::from_u128(PASSWORD_MUTATION_RESULT_BUDGET as u128).to_string();
        for index in 0..PASSWORD_MUTATION_RESULT_BUDGET {
            let operation_id = hbb_common::uuid::Uuid::from_u128(index as u128 + 1).to_string();
            assert!(
                coordinator
                    .prepare(&operation_id, PasswordMutationKind::UserOwned, "value")
                    .owns_preparation
            );
            assert!(coordinator.acknowledge(
                &operation_id,
                PasswordMutationKind::UserOwned,
                "value"
            ));
            coordinator.complete(
                &operation_id,
                PasswordMutationKind::UserOwned,
                IpcMutationResult::Applied,
            );
            if index == 0 {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
        assert_eq!(
            coordinator.status(&first_id, PasswordMutationKind::UserOwned),
            PasswordMutationStatus::Complete(IpcMutationResult::Applied)
        );
        let changed_value = coordinator.prepare(
            &first_id,
            PasswordMutationKind::UserOwned,
            "different-value",
        );
        assert_eq!(
            changed_value.status,
            PasswordMutationStatus::Complete(IpcMutationResult::Rejected)
        );
        assert!(!changed_value.owns_preparation);
        let replacement_id = hbb_common::uuid::Uuid::from_u128(10_000).to_string();
        let replacement =
            coordinator.prepare(&replacement_id, PasswordMutationKind::UserOwned, "value");
        assert_eq!(replacement.status, PasswordMutationStatus::Prepared);
        assert!(replacement.owns_preparation);
        assert_eq!(
            coordinator.status(&first_id, PasswordMutationKind::UserOwned),
            PasswordMutationStatus::Unknown
        );
        assert_eq!(
            coordinator.status(&last_id, PasswordMutationKind::UserOwned),
            PasswordMutationStatus::Complete(IpcMutationResult::Applied)
        );
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn password_mutation_completion_owner_prevents_orphaned_pending_state() {
        let coordinator = Arc::new(PasswordMutationCoordinator::new());
        let operation_id = hbb_common::uuid::Uuid::new_v4().to_string();
        let kind = PasswordMutationKind::ServiceOwned;
        assert!(
            coordinator
                .prepare(&operation_id, kind, "value")
                .owns_preparation
        );
        assert!(coordinator.acknowledge(&operation_id, kind, "value"));
        drop(PasswordMutationCompletion {
            coordinator: Arc::clone(&coordinator),
            operation_id: operation_id.clone(),
            kind,
            result: IpcMutationResult::InternalFailure,
        });
        assert_eq!(
            coordinator.status(&operation_id, kind),
            PasswordMutationStatus::Complete(IpcMutationResult::InternalFailure)
        );
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[tokio::test(flavor = "current_thread")]
    async fn password_mutation_shutdown_drain_waits_for_terminal_result() {
        let coordinator = Arc::new(PasswordMutationCoordinator::new());
        let operation_id = hbb_common::uuid::Uuid::new_v4().to_string();
        let kind = PasswordMutationKind::ServiceOwned;
        assert!(
            coordinator
                .prepare(&operation_id, kind, "value")
                .owns_preparation
        );
        assert!(coordinator.acknowledge(&operation_id, kind, "value"));
        coordinator.begin_shutdown();

        let drain_coordinator = Arc::clone(&coordinator);
        let drain = tokio::spawn(async move { drain_coordinator.drain().await });
        tokio::task::yield_now().await;
        assert!(!drain.is_finished());

        coordinator.complete(&operation_id, kind, IpcMutationResult::Applied);
        drain.await.unwrap();
    }

    #[cfg(target_os = "linux")]
    fn linux_password_admission_for_test(
        caller: &LinuxPasswordCaller,
    ) -> LinuxServiceOwnedPasswordAdmission {
        LinuxServiceOwnedPasswordAdmission {
            requester: PeerProcessIdentity::for_test(
                caller.pid,
                caller.uid,
                caller.start_time.clone(),
                vec!["rustdesk".to_owned()],
            ),
        }
    }

    #[cfg(target_os = "linux")]
    fn admit_linux_password_for_test(
        coordinator: &LinuxPasswordAdmissionCoordinator,
        admission: &LinuxServiceOwnedPasswordAdmission,
        operation_id: &str,
        value: &str,
    ) -> bool {
        let lookup = hbb_common::platform::linux::LoginctlLookup::new(
            std::time::Instant::now() + std::time::Duration::from_secs(1),
            &|| false,
        );
        coordinator
            .admit_authorized(admission, operation_id, value, &lookup)
            .unwrap()
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_password_admission_shutdown_refuses_outstanding_authorization() {
        let coordinator = LinuxPasswordAdmissionCoordinator::new();
        let operation_id = hbb_common::uuid::Uuid::new_v4().to_string();
        let caller = LinuxPasswordCaller {
            pid: 100,
            uid: 1000,
            start_time: "10".to_owned(),
        };
        assert_eq!(
            coordinator.begin(&operation_id, PasswordMutationKind::ServiceOwned, "secret", &caller),
            LinuxPasswordAdmissionDecision::Authorize,
        );
        coordinator.begin_shutdown();
        let admission = linux_password_admission_for_test(&caller);
        assert!(!admit_linux_password_for_test(&coordinator, &admission, &operation_id, "secret"));
        assert!(coordinator.cancel_authorization(&operation_id, "secret", &caller));
        coordinator.clear_after_transactions_drain();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_password_admission_rechecks_lookup_deadline_after_waiting_for_lock() {
        let coordinator = Arc::new(LinuxPasswordAdmissionCoordinator::new());
        let operation_id = hbb_common::uuid::Uuid::new_v4().to_string();
        let caller = LinuxPasswordCaller {
            pid: 100,
            uid: 1000,
            start_time: "10".to_owned(),
        };
        assert_eq!(
            coordinator.begin(&operation_id, PasswordMutationKind::ServiceOwned, "secret", &caller),
            LinuxPasswordAdmissionDecision::Authorize,
        );
        let owner = Arc::clone(&coordinator);
        let worker_id = operation_id.clone();
        let admission = linux_password_admission_for_test(&caller);
        let (ready, started) = std::sync::mpsc::channel();
        let result = std::thread::scope(|scope| {
            let locked = coordinator.ledger.lock().unwrap();
            let worker = scope.spawn(move || {
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
                let lookup = hbb_common::platform::linux::LoginctlLookup::new(deadline, &|| false);
                lookup.check_pending().unwrap();
                ready.send(deadline).unwrap();
                owner.admit_authorized(&admission, &worker_id, "secret", &lookup)
            });
            let deadline = started.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
            std::thread::sleep(deadline.saturating_duration_since(std::time::Instant::now()));
            drop(locked);
            worker.join().unwrap()
        });
        assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::TimedOut);
        assert!(coordinator.cancel_authorization(&operation_id, "secret", &caller));
        coordinator.clear_after_transactions_drain();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_admitted_replay_after_lost_response_uses_terminal_result() {
        let coordinator = LinuxPasswordAdmissionCoordinator::new();
        let operation_id = hbb_common::uuid::Uuid::new_v4().to_string();
        let caller = LinuxPasswordCaller {
            pid: 100,
            uid: 1000,
            start_time: "10".to_owned(),
        };
        assert_eq!(
            coordinator.begin(
                &operation_id,
                PasswordMutationKind::ServiceOwned,
                "new-password",
                &caller,
            ),
            LinuxPasswordAdmissionDecision::Authorize
        );
        let admission = linux_password_admission_for_test(&caller);
        assert!(admit_linux_password_for_test(&coordinator, &admission, &operation_id, "new-password"));
        assert!(coordinator.complete(&operation_id, &caller, IpcMutationResult::Applied));
        assert_eq!(
            coordinator.begin(
                &operation_id,
                PasswordMutationKind::ServiceOwned,
                "new-password",
                &caller,
            ),
            LinuxPasswordAdmissionDecision::Complete(IpcMutationResult::Applied)
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_password_admission_denials_do_not_consume_replay_capacity() {
        let coordinator = LinuxPasswordAdmissionCoordinator::new();
        let caller = LinuxPasswordCaller {
            pid: 100,
            uid: 1000,
            start_time: "10".to_owned(),
        };
        for index in 0..=PASSWORD_MUTATION_RESULT_BUDGET {
            let operation_id = hbb_common::uuid::Uuid::from_u128(index as u128 + 1).to_string();
            assert_eq!(
                coordinator.begin(
                    &operation_id,
                    PasswordMutationKind::ServiceOwned,
                    "secret",
                    &caller,
                ),
                LinuxPasswordAdmissionDecision::Authorize
            );
            assert!(coordinator.cancel_authorization(&operation_id, "secret", &caller));
        }
        assert!(coordinator.ledger.lock().unwrap().entries.is_empty());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_password_admission_evicts_only_completed_replay_entries() {
        let coordinator = LinuxPasswordAdmissionCoordinator::new();
        let caller = LinuxPasswordCaller {
            pid: 100,
            uid: 1000,
            start_time: "10".to_owned(),
        };
        let first_id = hbb_common::uuid::Uuid::from_u128(1).to_string();
        for index in 0..PASSWORD_MUTATION_RESULT_BUDGET {
            let operation_id = hbb_common::uuid::Uuid::from_u128(index as u128 + 1).to_string();
            assert_eq!(
                coordinator.begin(
                    &operation_id,
                    PasswordMutationKind::ServiceOwned,
                    "secret",
                    &caller,
                ),
                LinuxPasswordAdmissionDecision::Authorize
            );
            let admission = linux_password_admission_for_test(&caller);
            assert!(admit_linux_password_for_test(&coordinator, &admission, &operation_id, "secret"));
            assert!(coordinator.complete(&operation_id, &caller, IpcMutationResult::Applied));
            if index == 0 {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }

        let replacement_id = hbb_common::uuid::Uuid::from_u128(10_000).to_string();
        assert_eq!(
            coordinator.begin(
                &replacement_id,
                PasswordMutationKind::ServiceOwned,
                "secret",
                &caller,
            ),
            LinuxPasswordAdmissionDecision::Authorize
        );
        assert!(!coordinator
            .ledger
            .lock()
            .unwrap()
            .entries
            .contains_key(&first_id));

        let live = LinuxPasswordAdmissionCoordinator::new();
        for index in 0..PASSWORD_MUTATION_RESULT_BUDGET {
            let operation_id = hbb_common::uuid::Uuid::from_u128(index as u128 + 1).to_string();
            assert_eq!(
                live.begin(
                    &operation_id,
                    PasswordMutationKind::ServiceOwned,
                    "secret",
                    &caller,
                ),
                LinuxPasswordAdmissionDecision::Authorize
            );
        }
        assert_eq!(
            live.begin(
                &hbb_common::uuid::Uuid::from_u128(10_000).to_string(),
                PasswordMutationKind::ServiceOwned,
                "secret",
                &caller,
            ),
            LinuxPasswordAdmissionDecision::Rejected
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_password_commit_has_one_owner_and_one_recovery_claimant() {
        let coordinator = LinuxPasswordAdmissionCoordinator::new();
        let operation_id = hbb_common::uuid::Uuid::new_v4().to_string();
        let caller = LinuxPasswordCaller {
            pid: 100,
            uid: 1000,
            start_time: "10".to_owned(),
        };
        assert_eq!(
            coordinator.begin(
                &operation_id,
                PasswordMutationKind::ServiceOwned,
                "secret",
                &caller,
            ),
            LinuxPasswordAdmissionDecision::Authorize
        );
        let admission = linux_password_admission_for_test(&caller);
        assert!(admit_linux_password_for_test(&coordinator, &admission, &operation_id, "secret"));
        assert_eq!(
            coordinator.begin(
                &operation_id,
                PasswordMutationKind::ServiceOwned,
                "secret",
                &caller,
            ),
            LinuxPasswordAdmissionDecision::Wait
        );
        assert!(coordinator.release_failed_commit(&operation_id, &caller));
        assert_eq!(
            coordinator.begin(
                &operation_id,
                PasswordMutationKind::ServiceOwned,
                "secret",
                &caller,
            ),
            LinuxPasswordAdmissionDecision::Recover
        );
        assert_eq!(
            coordinator.begin(
                &operation_id,
                PasswordMutationKind::ServiceOwned,
                "secret",
                &caller,
            ),
            LinuxPasswordAdmissionDecision::Wait
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_admitted_unresolved_replay_recovers_without_new_authorization() {
        let coordinator = LinuxPasswordAdmissionCoordinator::new();
        let operation_id = hbb_common::uuid::Uuid::new_v4().to_string();
        let caller = LinuxPasswordCaller {
            pid: 101,
            uid: 1000,
            start_time: "11".to_owned(),
        };
        assert_eq!(
            coordinator.begin(
                &operation_id,
                PasswordMutationKind::ServiceOwned,
                "new-password",
                &caller,
            ),
            LinuxPasswordAdmissionDecision::Authorize
        );
        let admission = linux_password_admission_for_test(&caller);
        assert!(admit_linux_password_for_test(&coordinator, &admission, &operation_id, "new-password"));
        assert!(coordinator.release_failed_commit(&operation_id, &caller));
        assert_eq!(
            coordinator.begin(
                &operation_id,
                PasswordMutationKind::ServiceOwned,
                "new-password",
                &caller,
            ),
            LinuxPasswordAdmissionDecision::Recover
        );
        assert!(coordinator.complete(&operation_id, &caller, IpcMutationResult::Applied));
        assert_eq!(
            coordinator.begin(
                &operation_id,
                PasswordMutationKind::ServiceOwned,
                "new-password",
                &caller,
            ),
            LinuxPasswordAdmissionDecision::Complete(IpcMutationResult::Applied)
        );

        let mismatched_caller = LinuxPasswordCaller {
            pid: 102,
            ..caller.clone()
        };
        assert_eq!(
            coordinator.begin(
                &operation_id,
                PasswordMutationKind::ServiceOwned,
                "new-password",
                &mismatched_caller,
            ),
            LinuxPasswordAdmissionDecision::Rejected
        );
        assert_eq!(
            coordinator.begin(
                &operation_id,
                PasswordMutationKind::ServiceOwned,
                "different-password",
                &caller,
            ),
            LinuxPasswordAdmissionDecision::Rejected
        );
    }

    #[test]
    fn cm_connection_codec_switches_between_aggregate_and_block_limits() {
        assert!(CM_FILE_BLOCK_MAX_FRAME_BYTES < CM_IPC_MAX_FRAME_BYTES);
        let (cm_end, _peer_end) = tokio::io::duplex(CM_FILE_BLOCK_MAX_FRAME_BYTES * 2);
        let mut cm = ConnectionTmpl::new(cm_end);

        cm.set_max_packet_length(CM_IPC_MAX_FRAME_BYTES);
        assert_eq!(cm.inner.decoder().max_packet_length(), CM_IPC_MAX_FRAME_BYTES);
        cm.set_max_packet_length(CM_FILE_BLOCK_MAX_FRAME_BYTES);
        assert_eq!(
            cm.inner.decoder().max_packet_length(),
            CM_FILE_BLOCK_MAX_FRAME_BYTES
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn service_owned_password_value_limit_is_common() {
        assert!(service_owned_password_value_is_valid(
            "test",
            &"a".repeat(UNATTENDED_PASSWORD_MAX_BYTES)
        ));
        assert!(!service_owned_password_value_is_valid(
            "test",
            &"a".repeat(UNATTENDED_PASSWORD_MAX_BYTES + 1)
        ));
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn r_s11e95_cm_endpoint_proof_is_launch_token_and_role_bound() {
        let challenge = crate::encode64([7u8; 32]);
        let other_challenge = crate::encode64([8u8; 32]);
        let launch_token = crate::encode64([9u8; 32]);
        let other_launch_token = crate::encode64([10u8; 32]);
        let role = "--cm";
        let proof = cm_endpoint_proof_for_challenge(&challenge, &launch_token, role).unwrap();
        let server_proof = cm_server_proof_for_challenge(&challenge, &launch_token, role).unwrap();

        assert!(verify_cm_endpoint_proof(&challenge, &proof, &launch_token, role).is_ok());
        assert!(verify_cm_endpoint_proof(&other_challenge, &proof, &launch_token, role).is_err());
        assert!(verify_cm_endpoint_proof(&challenge, &proof, &other_launch_token, role).is_err());
        assert!(verify_cm_endpoint_proof(&challenge, &proof, &launch_token, "--cm-no-ui").is_err());
        assert!(verify_cm_server_proof(&challenge, &server_proof, &launch_token, role).is_ok());
        assert!(
            verify_cm_server_proof(&other_challenge, &server_proof, &launch_token, role).is_err()
        );
        assert!(verify_cm_server_proof(&challenge, &proof, &launch_token, role).is_err());
        assert!(verify_cm_endpoint_proof(&challenge, &server_proof, &launch_token, role).is_err());
        assert!(cm_endpoint_proof_for_challenge("", &launch_token, role).is_err());
        assert!(cm_endpoint_proof_for_challenge(&challenge, "", role).is_err());
        assert!(cm_endpoint_proof_for_challenge(&challenge, &launch_token, "--server").is_err());
        assert!(cm_server_proof_for_challenge("", &launch_token, role).is_err());
        assert!(cm_server_proof_for_challenge(&challenge, "", role).is_err());
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn r_s11e96_whiteboard_endpoint_proof_is_launch_token_and_role_bound() {
        let challenge = crate::encode64([11u8; 32]);
        let other_challenge = crate::encode64([12u8; 32]);
        let launch_token = crate::encode64([13u8; 32]);
        let other_launch_token = crate::encode64([14u8; 32]);
        let role = WHITEBOARD_PROCESS_ROLE;
        let endpoint_proof =
            whiteboard_endpoint_proof_for_challenge(&challenge, &launch_token, role).unwrap();
        let server_proof =
            whiteboard_server_proof_for_challenge(&challenge, &launch_token, role).unwrap();
        let endpoint = whiteboard_endpoint_postfix(&launch_token).unwrap();
        let other_endpoint = whiteboard_endpoint_postfix(&other_launch_token).unwrap();

        assert!(endpoint.starts_with("_whiteboard_"));
        assert_ne!(endpoint, other_endpoint);
        assert!(
            verify_whiteboard_endpoint_proof(&challenge, &endpoint_proof, &launch_token, role)
                .is_ok()
        );
        assert!(verify_whiteboard_endpoint_proof(
            &other_challenge,
            &endpoint_proof,
            &launch_token,
            role,
        )
        .is_err());
        assert!(verify_whiteboard_endpoint_proof(
            &challenge,
            &endpoint_proof,
            &other_launch_token,
            role,
        )
        .is_err());
        assert!(verify_whiteboard_endpoint_proof(
            &challenge,
            &endpoint_proof,
            &launch_token,
            "--server",
        )
        .is_err());
        assert!(
            verify_whiteboard_server_proof(&challenge, &server_proof, &launch_token, role).is_ok()
        );
        assert!(verify_whiteboard_server_proof(
            &other_challenge,
            &server_proof,
            &launch_token,
            role,
        )
        .is_err());
        assert!(
            verify_whiteboard_server_proof(&challenge, &endpoint_proof, &launch_token, role,)
                .is_err()
        );
        assert!(
            verify_whiteboard_endpoint_proof(&challenge, &server_proof, &launch_token, role,)
                .is_err()
        );
        assert!(whiteboard_endpoint_proof_for_challenge("", &launch_token, role).is_err());
        assert!(whiteboard_endpoint_proof_for_challenge(&challenge, "", role).is_err());
        assert!(
            whiteboard_endpoint_proof_for_challenge(&challenge, &launch_token, "--server",)
                .is_err()
        );
        assert!(whiteboard_server_proof_for_challenge("", &launch_token, role).is_err());
        assert!(whiteboard_server_proof_for_challenge(&challenge, "", role).is_err());
        assert!(whiteboard_endpoint_postfix("").is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_proc_stat_start_time_parses_comm_with_spaces() {
        let stat =
            "123 (name with spaces) S 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 424242 20 21";
        assert_eq!(
            linux_proc_stat_start_time(123, stat.as_bytes()).unwrap(),
            "424242".to_owned()
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_proc_stat_start_time_rejects_missing_start_time() {
        let stat = "123 (rustdesk) S 1 2 3";
        assert!(linux_proc_stat_start_time(123, stat.as_bytes()).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_pkcheck_child_excludes_inherited_environment() {
        const ROLE: &str = "RUSTDESK_TEST_PKCHECK_ENVIRONMENT_ROLE";
        const HOSTILE_BUS: &str = "unix:path=/tmp/rustdesk-hostile-system-bus";
        const TEST_FILTER: &str = "linux_pkcheck_child_excludes_inherited_environment";

        match std::env::var(ROLE).as_deref() {
            Ok("launcher") => {
                assert_eq!(
                    std::env::var("DBUS_SYSTEM_BUS_ADDRESS").as_deref(),
                    Ok(HOSTILE_BUS)
                );
                let mut worker = std::process::Command::new(std::env::current_exe().unwrap());
                configure_linux_pkcheck_environment(&mut worker);
                let status = worker
                    .env(ROLE, "worker")
                    .arg(TEST_FILTER)
                    .arg("--nocapture")
                    .status()
                    .unwrap();
                assert!(status.success());
            }
            Ok("worker") => {
                assert!(std::env::var_os("DBUS_SYSTEM_BUS_ADDRESS").is_none());
                let unexpected: Vec<_> = std::env::vars_os()
                    .filter(|(key, _)| key != std::ffi::OsStr::new(ROLE))
                    .collect();
                assert!(
                    unexpected.is_empty(),
                    "unexpected environment: {unexpected:?}"
                );
            }
            _ => {
                let status = std::process::Command::new(std::env::current_exe().unwrap())
                    .env(ROLE, "launcher")
                    .env("DBUS_SYSTEM_BUS_ADDRESS", HOSTILE_BUS)
                    .arg(TEST_FILTER)
                    .arg("--nocapture")
                    .status()
                    .unwrap();
                assert!(status.success());
            }
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_authority_command_path_rejects_relative_and_parent_paths() {
        assert!(linux_trusted_authority_command_path(Path::new("pkcheck")).is_none());
        assert!(
            linux_trusted_authority_command_path(Path::new("/usr/bin/../bin/pkcheck")).is_none()
        );
    }

    #[test]
    fn windows_failing_pipe_listener_backs_off_to_one_attempt_a_minute() {
        let pauses: Vec<_> = (1..=12)
            .map(|failures| windows_ipc_accept_pause(failures).as_millis())
            .collect();
        assert_eq!(&pauses[..4], &[100, 200, 400, 800]);
        assert_eq!(&pauses[9..], &[51_200, 60_000, 60_000]);
        assert_eq!(
            windows_ipc_accept_pause(u32::MAX),
            WINDOWS_IPC_LONGEST_PAUSE
        );
    }

    #[test]
    fn windows_service_endpoints_use_names_only_administrators_can_create() {
        for postfix in [
            crate::POSTFIX_SERVICE,
            password::SERVICE_PASSWORD_IPC_POSTFIX,
            WINDOWS_SERVICE_CREDENTIAL_IPC_POSTFIX,
            WINDOWS_SERVICE_MAIN_CONTROL_IPC_POSTFIX,
            WINDOWS_SERVICE_SAS_IPC_POSTFIX,
        ] {
            // Which server answers the main endpoint must not matter to these.
            for main_is_service_owned in [false, true] {
                assert_eq!(
                    windows_ipc_owner(postfix, main_is_service_owned),
                    WindowsIpcOwner::Service,
                    "{postfix}"
                );
            }
        }
        for postfix in [password::USER_PASSWORD_IPC_POSTFIX, "_cm", "_url"] {
            assert_eq!(windows_ipc_owner(postfix, true), WindowsIpcOwner::User);
        }
        assert_eq!(windows_ipc_owner("", true), WindowsIpcOwner::Service);
        assert_eq!(windows_ipc_owner("", false), WindowsIpcOwner::User);

        let path = windows_service_pipe_path("RustDesk", crate::POSTFIX_SERVICE);
        assert_eq!(
            path,
            "\\\\.\\pipe\\ProtectedPrefix\\Administrators\\RustDesk\\query_service"
        );
        // CreateNamedPipe limits a name to 256 characters.
        assert!(path.len() < 256);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn test_service_ipc_path_is_shared_across_uids() {
        assert_eq!(
            Config::ipc_path_for_uid(0, crate::POSTFIX_SERVICE),
            Config::ipc_path_for_uid(501, crate::POSTFIX_SERVICE)
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn test_ipc_path_differs_by_uid_for_cm() {
        let effective_uid = unsafe { hbb_common::libc::geteuid() as u32 };
        let other_uid = effective_uid.saturating_add(1);
        let postfix = "_cm";

        // Default connect path targets the current effective uid.
        assert_eq!(
            Config::ipc_path(postfix),
            Config::ipc_path_for_uid(effective_uid, postfix)
        );
        // A different uid yields a different socket path - this is the root cause of the
        // cross-user regression when root spawns a user process but still connects as uid 0.
        assert_ne!(
            Config::ipc_path(postfix),
            Config::ipc_path_for_uid(other_uid, postfix)
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn test_select_server_uid_uses_active_uid_when_no_server_found() {
        assert_eq!(
            select_server_uid_for_user_main_ipc(&[], Some(501), false).unwrap(),
            501
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn test_select_server_uid_uses_single_server_uid() {
        assert_eq!(
            select_server_uid_for_user_main_ipc(&[501], None, false).unwrap(),
            501
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn test_select_server_uid_prefers_active_uid_with_multiple_servers() {
        assert_eq!(
            select_server_uid_for_user_main_ipc(&[0, 501], Some(501), false).unwrap(),
            501
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn test_select_server_uid_prefers_root_on_wayland_login_screen() {
        assert_eq!(
            select_server_uid_for_user_main_ipc(&[0, 501], Some(501), true).unwrap(),
            0
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn test_select_server_uid_fails_when_multiple_servers_are_ambiguous() {
        assert!(select_server_uid_for_user_main_ipc(&[501, 502], None, false).is_err());
    }
}
