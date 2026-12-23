#[cfg(not(any(target_os = "android", target_os = "ios")))]
use crate::clipboard::clipboard_listener;
use crate::clipboard::wire;
#[cfg(not(target_os = "linux"))]
use crate::sound_device::{Advice, DeviceWatch};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use crate::ui_session_interface::{RdpLaunchCommand, SavedPortForwardRequest};
use async_trait::async_trait;
#[cfg(target_os = "windows")]
use clipboard::ContextSend;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use clipboard_master::CallbackResult;
#[cfg(not(target_os = "linux"))]
use cpal::{
    traits::{DeviceTrait, HostTrait, StreamTrait},
    Device, Host, StreamConfig,
};
use magnum_opus::{Channels::*, Decoder as AudioDecoder};
#[cfg(not(target_os = "linux"))]
use ringbuf::{ring_buffer::RbBase, Rb};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    ffi::c_void,
    net::SocketAddr,
    ops::Deref,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc, Arc, Condvar, Mutex, RwLock,
    },
};
use uuid::Uuid;

use crate::{
    common::input::{MOUSE_BUTTON_LEFT, MOUSE_BUTTON_RIGHT, MOUSE_TYPE_DOWN, MOUSE_TYPE_UP},
    ui_interface::{get_builtin_option, use_texture_render},
    ui_session_interface::{InvokeUiSession, Session},
};
#[cfg(feature = "unix-file-copy-paste")]
use crate::{clipboard::check_clipboard_files, clipboard_file::unix_file_clip};
pub use file_trait::FileManager;
// `anyhow!` now survives only in the non-linux cpal audio path (the rendezvous health-check,
// its sole linux user, was removed) — keep the macro import there, cfg-gated.
#[cfg(not(target_os = "linux"))]
use hbb_common::anyhow::anyhow;
#[cfg(windows)]
use hbb_common::tokio::sync::OnceCell;
use hbb_common::{
    allow_err,
    anyhow::Context as _,
    bail,
    config::{
        self, keys, Config, LocalConfig, PeerConfig, PeerInfoSerde, Resolution, CONNECT_TIMEOUT,
        READ_TIMEOUT,
    },
    fs::JobType,
    get_version_number, log,
    message_proto::{option_message::BoolOption, *},
    protobuf::{EnumOrUnknown, Message as _, MessageField},
    rand,
    rendezvous_proto::*,
    sha2::{Digest, Sha256},
    socket_client::connect_tcp_local,
    timeout,
    tokio::{
        sync::mpsc::{unbounded_channel, UnboundedReceiver},
        time::Duration,
    },
    ResultType, Stream, VIDEO_FRAME_RECEIPT_VERSION,
};
pub use helper::*;
use scrap::{
    codec::Decoder,
    CodecFormat, ImageFormat, ImageRgb, ImageTexture,
};

#[cfg(not(target_os = "ios"))]
use crate::clipboard::CLIPBOARD_INTERVAL;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use crate::clipboard::{check_clipboard, ClipboardSide};
#[cfg(not(feature = "flutter"))]
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use crate::ui_session_interface::SessionPermissionConfig;

pub use super::lang::*;

pub mod file_trait;
pub mod helper;
pub mod io_loop;
pub mod recording;
pub mod screenshot;
pub(crate) mod network_return;
pub(crate) mod wake;
mod silence;
pub(crate) use silence::is_new_input;
#[cfg(test)]
mod video_handler_tests;

mod audio_mailbox;
#[cfg(all(test, target_os = "linux"))]
mod audio_playback_tests;
#[cfg(any(not(target_os = "linux"), test))]
mod audio_buffer;
#[cfg(not(target_os = "linux"))]
use audio_buffer::AudioBuffer;
#[cfg(any(not(target_os = "linux"), test))]
pub use audio_buffer::AUDIO_BUFFER_MS;
pub use audio_mailbox::{AUDIO_FRAME_QUEUE_CAPACITY, MAX_AUDIO_FRAME_QUEUE_AGE};
pub(crate) use audio_mailbox::{
    native_opus_format_admission, native_opus_format_key, native_opus_format_within_limit,
    native_opus_packet_within_limit, AudioFormatAdmission, AudioFrameAdmission,
    NativeOpusFormatAdmission, MAX_NATIVE_OPUS_PACKET_BYTES,
};
use audio_mailbox::{audio_mailbox, AudioMailboxItem, AudioMailboxSender};

pub const MILLI1: Duration = Duration::from_millis(1);
pub const SEC30: Duration = Duration::from_secs(30);
pub const VIDEO_FRAME_QUEUE_CAPACITY: usize = 8;
pub const MAX_VIDEO_FRAME_QUEUE_AGE: Duration = Duration::from_secs(1);
pub(crate) const MAX_PEER_VIDEO_DISPLAYS: usize = 16;

#[cfg(target_os = "linux")]
pub const LOGIN_MSG_DESKTOP_NOT_INITED: &str = "Desktop env is not inited";
pub const LOGIN_MSG_DESKTOP_SESSION_NOT_READY: &str = "Desktop session not ready";
pub const LOGIN_MSG_DESKTOP_XSESSION_FAILED: &str = "Desktop xsession failed";
pub const LOGIN_MSG_DESKTOP_SESSION_ANOTHER_USER: &str = "Desktop session another user login";
pub const LOGIN_MSG_DESKTOP_XORG_NOT_FOUND: &str = "Desktop xorg not found";
// ls /usr/share/xsessions/
pub const LOGIN_MSG_DESKTOP_NO_DESKTOP: &str = "Desktop none";
pub const LOGIN_MSG_DESKTOP_SESSION_NOT_READY_PASSWORD_EMPTY: &str =
    "Desktop session not ready, password empty";
pub const LOGIN_MSG_DESKTOP_SESSION_NOT_READY_PASSWORD_WRONG: &str =
    "Desktop session not ready, password wrong";
pub const LOGIN_MSG_PASSWORD_WRONG: &str = "Wrong Password";
pub const LOGIN_MSG_OFFLINE: &str = "Offline";
pub(crate) const LOGIN_MSG_OTHER_VIDEO_PROTOCOL: &str =
    "Incompatible remote video protocol. Upgrade both RustDesk peers.";
pub const LOGIN_SCREEN_WAYLAND: &str = "Wayland login screen is not supported";
pub const SCRAP_X11_REQUIRED: &str = "x11 expected";
pub const SCRAP_X11_REF_URL: &str = "";


#[cfg(feature = "flutter")]
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) struct ClientClipboardContext;

#[cfg(not(feature = "flutter"))]
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) struct ClientClipboardContext {
    pub cfg: SessionPermissionConfig,
    pub tx: ViewerCommandSender,
}

/// Client of the remote desktop.
pub struct Client;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ViewerKeyingError {
    MissingCredential,
    UndecryptableCredential,
    CredentialDerivation,
    UnsupportedTransport,
    Handshake(hbb_common::cpace::HandshakeError),
}

const WRONG: ViewerKeyingError =
    ViewerKeyingError::Handshake(hbb_common::cpace::HandshakeError::Confirmation);

impl ViewerKeyingError {
    fn requests_credential_entry(self) -> bool {
        matches!(
            self,
            Self::MissingCredential
                | Self::UndecryptableCredential
                | Self::Handshake(hbb_common::cpace::HandshakeError::Confirmation)
                | Self::Handshake(
                    hbb_common::cpace::HandshakeError::PeerConfirmationUnavailable
                )
        )
    }
}

impl std::fmt::Display for ViewerKeyingError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The owner reads these texts in the connection window.
        let message = match self {
            Self::MissingCredential => "Enter the password of the remote computer.",
            Self::UndecryptableCredential => "The saved password cannot be decrypted on this computer, for example because its files came from another one. Please enter the password again.",
            Self::CredentialDerivation => "This password could not be processed. Please try again.",
            Self::UnsupportedTransport => "Only direct connections are possible.",
            Self::Handshake(hbb_common::cpace::HandshakeError::Confirmation) => {
                "Wrong password. If it was changed on the remote computer, enter the new one."
            }
            Self::Handshake(hbb_common::cpace::HandshakeError::PeerConfirmationUnavailable) => {
                "The remote computer ended the connection. The password may be wrong or may have been changed."
            }
            Self::Handshake(hbb_common::cpace::HandshakeError::Protocol) => {
                "The remote computer gave an unexpected answer. It may run a different version of RustDesk."
            }
            Self::Handshake(hbb_common::cpace::HandshakeError::Pake) => {
                "The secure connection could not be established. Please try again."
            }
            // The viewer tries again by itself after this. A weak link can cause it, and a
            // flood of strangers at the other computer.
            Self::Handshake(hbb_common::cpace::HandshakeError::Io) => {
                "The connection was lost while it was being established. Please try again."
            }
            // The viewer tries again by itself here too.
            Self::Handshake(hbb_common::cpace::HandshakeError::Paused(seconds)) => {
                let wait = match seconds {
                    0..=90 => format!("{seconds} seconds"),
                    _ => format!("{} minutes", seconds / 60 + 1),
                };
                return write!(
                    formatter,
                    "Too many wrong passwords were entered on this device or in its network. The remote computer accepts the next one in {wait}."
                );
            }
        };
        formatter.write_str(message)
    }
}

impl std::error::Error for ViewerKeyingError {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ConnectionErrorPresentation {
    CredentialPrompt,
    DirectUnreachable,
    Error,
}

/// No TCP connection to the address could be opened. The cause is below it.
#[derive(Debug)]
struct Unreachable;

impl std::fmt::Display for Unreachable {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Failed to connect")
    }
}

fn classify_connection_error(error: &hbb_common::anyhow::Error) -> ConnectionErrorPresentation {
    if let Some(keying_error) = error.downcast_ref::<ViewerKeyingError>() {
        return if keying_error.requests_credential_entry() {
            ConnectionErrorPresentation::CredentialPrompt
        } else {
            ConnectionErrorPresentation::Error
        };
    }

    if error.is::<Unreachable>() {
        ConnectionErrorPresentation::DirectUnreachable
    } else {
        ConnectionErrorPresentation::Error
    }
}

#[cfg(not(target_os = "ios"))]
struct ClipboardState {
    #[cfg(all(feature = "flutter", not(target_os = "android")))]
    is_text_required: bool,
    #[cfg(all(feature = "flutter", feature = "unix-file-copy-paste"))]
    is_file_required: bool,
    leases: ClipboardLeaseSet,
    worker: Option<ClientClipboardWorker>,
    worker_transition: bool,
    pending_start: Option<ClientClipboardStartContext>,
}

#[cfg(not(target_os = "ios"))]
#[derive(Debug, Default)]
struct ClipboardLeaseSet {
    next: u64,
    active: HashSet<u64>,
}

#[cfg(not(target_os = "ios"))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ClipboardLeaseRelease {
    Missing,
    Remaining,
    Last,
}

#[cfg(not(target_os = "ios"))]
impl ClipboardLeaseSet {
    fn acquire(&mut self) -> Option<u64> {
        let next = self.next.checked_add(1)?;
        self.next = next;
        if !self.active.insert(next) {
            return None;
        }
        Some(next)
    }

    fn contains(&self, lease: u64) -> bool {
        self.active.contains(&lease)
    }

    fn release(&mut self, lease: u64) -> ClipboardLeaseRelease {
        if !self.active.remove(&lease) {
            ClipboardLeaseRelease::Missing
        } else if self.active.is_empty() {
            ClipboardLeaseRelease::Last
        } else {
            ClipboardLeaseRelease::Remaining
        }
    }

    fn is_empty(&self) -> bool {
        self.active.is_empty()
    }
}

#[cfg(not(target_os = "ios"))]
struct ClientClipboardWorker {
    stop_requested: Arc<AtomicBool>,
    thread: std::thread::JoinHandle<()>,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
type ClientClipboardStartContext = Option<ClientClipboardContext>;

#[cfg(target_os = "android")]
type ClientClipboardStartContext = ();

#[cfg(not(target_os = "ios"))]
pub(crate) struct ClientClipboardSession {
    lease: Option<u64>,
}

#[cfg(not(target_os = "ios"))]
impl ClientClipboardSession {
    fn id(&self) -> Option<u64> {
        self.lease
    }
}

#[cfg(not(target_os = "ios"))]
impl Drop for ClientClipboardSession {
    fn drop(&mut self) {
        if let Some(lease) = self.lease.take() {
            Client::release_clipboard_session(lease);
        }
    }
}

#[cfg(not(target_os = "linux"))]
lazy_static::lazy_static! {
    static ref AUDIO_HOST: Host = cpal::default_host();
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
lazy_static::lazy_static! {
    static ref ENIGO: Arc<Mutex<enigo::Enigo>> = Arc::new(Mutex::new(enigo::Enigo::new()));
}

#[cfg(not(target_os = "ios"))]
lazy_static::lazy_static! {
    static ref CLIPBOARD_STATE: Arc<Mutex<ClipboardState>> = Arc::new(Mutex::new(ClipboardState::new()));
}

#[cfg(any(windows, test))]
fn windows_viewer_cpu_usage_seed_required(conn_type: ConnType) -> bool {
    matches!(conn_type, ConnType::DEFAULT_CONN | ConnType::VIEW_CAMERA)
}

#[cfg(windows)]
const WINDOWS_VIEWER_CPU_USAGE_SEED_TIMEOUT_MS: u64 = 50;

#[cfg(windows)]
async fn sync_windows_viewer_cpu_usage_once() {
    static CPU_USAGE_SEEDED: OnceCell<()> = OnceCell::const_new();

    CPU_USAGE_SEEDED
        .get_or_init(|| async {
            let start = std::time::Instant::now();
            match crate::ipc::get_windows_cpu_usage(WINDOWS_VIEWER_CPU_USAGE_SEED_TIMEOUT_MS).await
            {
                Ok(cpu_usage) => hbb_common::platform::windows::sync_cpu_usage(cpu_usage),
                Err(err) => {
                    log::warn!("Unable to seed Windows viewer CPU usage from main IPC: {err}")
                }
            }
            log::info!(
                "{:?} used to seed Windows viewer CPU usage",
                start.elapsed()
            );
        })
        .await;
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn keyboard_state() -> ResultType<enigo::KeyboardState> {
    use enigo::KeyboardControllable;
    ENIGO.lock().unwrap().keyboard_state()
        .map_err(|err| hbb_common::anyhow::anyhow!("Could not collect viewer keyboard state: {err}"))
}

impl Client {
    const CLIENT_CLIPBOARD_NAME: &'static str = "client-clipboard";

    async fn start_with_port_forward_target(
        peer: &str,
        conn_type: ConnType,
        port_forward_target: Option<&PortForwardTarget>,
        interface: impl Interface,
    ) -> ResultType<(Stream, &'static str)> {
        let is_port_forward = matches!(conn_type, ConnType::PORT_FORWARD | ConnType::RDP);
        if is_port_forward != port_forward_target.is_some() {
            bail!("port-forward and RDP connections require an explicit immutable target");
        }
        if interface.get_lch().read().unwrap().conn_type != conn_type {
            bail!("connection type does not match the login configuration");
        }
        debug_assert!(peer == interface.get_id());
        let connection_attempt = Self::_start(peer, interface.clone(), None);
        #[cfg(windows)]
        let connection_result = if windows_viewer_cpu_usage_seed_required(conn_type) {
            let ((), connection_result) =
                hbb_common::tokio::join!(sync_windows_viewer_cpu_usage_once(), connection_attempt);
            connection_result
        } else {
            connection_attempt.await
        };
        #[cfg(not(windows))]
        let connection_result = connection_attempt.await;
        match connection_result {
            Err(err) => Err(err),
            Ok((mut stream, stream_type)) => {
                // R-A1 (initiator analog): `_start` must already have keyed the direct TCP stream.
                // This handoff assert keeps the message loop from becoming a fallback keying site again.
                if !stream.is_secured() {
                    bail!(
                        "R-A1: refusing to proceed on an unkeyed stream (initiator, fail-closed)"
                    );
                }
                // R-T15c: CPace has authenticated the password (the keying choke-point above), so the
                // legacy server `Hash` challenge that used to REACTIVELY trigger the viewer's login
                // (handle_hash) is gone. Send the login PROACTIVELY now that the stream is keyed, with
                // no password field (no salted-hash second credential). The `probe_client login` smoke
                // mode proves the server authorizes this keyed empty-pw login.
                send_login(interface.get_lch(), port_forward_target, &mut stream).await?;
                Ok((stream, stream_type))
            }
        }
    }

    /// Start a new non-tunnel connection.
    pub async fn start(
        peer: &str,
        conn_type: ConnType,
        interface: impl Interface,
    ) -> ResultType<(Stream, &'static str)> {
        Self::start_with_port_forward_target(peer, conn_type, None, interface).await
    }

    /// Start a port-forward or RDP connection with a connection-owned login target.
    pub async fn start_port_forward(
        peer: &str,
        conn_type: ConnType,
        target: PortForwardTarget,
        interface: impl Interface,
    ) -> ResultType<(Stream, &'static str)> {
        Self::start_with_port_forward_target(peer, conn_type, Some(&target), interface).await
    }

    /// Start a new connection.
    ///
    /// `again` is where the computer was, if the network is away and the connection has to begin as soon
    /// as it is back.
    async fn _start(
        peer: &str,
        interface: impl Interface,
        again: Option<Option<SocketAddr>>,
    ) -> ResultType<(Stream, &'static str)> {
        if config::is_incoming_only() {
            return Err(NotPossible("Incoming only mode".to_owned()).into());
        }
        // Validate the direct-only target before doing the memory-hard credential work, but do not
        // acquire a socket yet. The responder starts its unauthenticated first-frame deadline when
        // accept(2) completes, so every local prerequisite for CPace step 1 must be ready first.
        if !hbb_common::is_direct_address(peer) {
            let reason =
                format!("'{peer}' is not an address. Use an IPv4 or IPv6 address or a host name, with or without a port");
            return Err(NotPossible(reason).into());
        }
        interface.get_lch().write().unwrap().retry_unread_settings();

        // R-S13 / R-P14 (initiator): completely prepare the single CPace credential BEFORE TCP
        // connect. Fresh plaintext requires the fixed 64-MiB Argon2id derivation, which may take
        // longer than the responder's five-second unauthenticated first-frame deadline on a phone
        // or software-emulated target. Connecting first would spend that peer-owned deadline on
        // local work and make a correct password fail as a transport timeout. Missing or invalid
        // local credential material likewise fails without creating a peer socket.
        let (credential, credential_is_derived, onboarding) = {
            // Computed before the lch lock (no re-entrancy): the connect-time password the operator
            // supplied this session (URI/dialog/card).
            let connect_pw = interface.get_connect_password();
            let lch = interface.get_lch();
            let g = lch.read().unwrap();
            // R-S9/R-P1/R-S16: the credential for the balanced PAKE, from PRE-keying sources only.
            // A PRS already authenticated in this live session and the persisted per-peer twin
            // (`config.password_prs`) are DERIVED Argon2id PRSs, never plaintext, so either is fed
            // to the PAKE VERBATIM. A freshly-TYPED connect password is the pre-derivation plaintext,
            // prepared before TCP connect. Precedence
            // (load-bearing, R-S9 re-provision): a non-empty `connect_password` — set ONLY by a
            // deliberate re-entry / first-connect onboarding, and empty on an ordinary saved-peer
            // reconnect — takes precedence over the stored twin, so a box password change (which
            // INVALIDATES the cached derived PRS) can be recovered by re-typing the password;
            // otherwise the stale twin would shadow the re-entry in an endless prompt loop. Empty
            // everywhere fails closed before socket acquisition (R-S9).
            let from_session_prs = String::from_utf8(g.password_prs.clone()).unwrap_or_default();
            let from_stored_prs =
                String::from_utf8(g.config.password_prs.clone()).unwrap_or_default();
            if !connect_pw.is_empty() {
                (connect_pw, false, true) // re-entry / onboarding: plaintext to derive + stage
            } else if !from_session_prs.is_empty() {
                // A keyed attempt may disconnect before PeerInfo persists the remember candidate.
                // Its exact session still owns the authenticated derived PRS for reconnect.
                (from_session_prs, true, false)
            } else if !from_stored_prs.is_empty() {
                (from_stored_prs, true, false) // persisted derived PRS: used verbatim
            } else if g.config.has_undecryptable_credential() {
                return Err(ViewerKeyingError::UndecryptableCredential.into());
            } else {
                (String::new(), false, false)
            }
        };
        let mut derived_prs =
            Self::prepare_initiator_credential(&credential, credential_is_derived)?;

        let lch = interface.get_lch();
        let (id, refused_prs) = {
            let lch = lch.read().unwrap();
            (lch.id.clone(), lch.refused_prs.clone())
        };
        if derived_prs == refused_prs {
            // Another window may have saved the right one since.
            let saved = PeerConfig::load(&id).map(|config| config.password_prs);
            derived_prs = String::from_utf8(saved.unwrap_or_default()).unwrap_or_default();
            if derived_prs.is_empty() || derived_prs == refused_prs {
                return Err(WRONG.into());
            }
        }

        let ticket = LocalConfig::get_ticket(&id);
        let is_proved = lch.read().unwrap().proved_prs == derived_prs;
        let provers = network_return::Provers::of(peer, &derived_prs);
        let prs = &derived_prs;
        let session = &lch;
        let key = |mut stream| async move {
            let keyed = Self::key_initiator(prs, ticket, session, &mut stream).await;
            (stream, keyed)
        };
        let keyed = match again {
            Some(last) => network_return::find(peer, prs, last, key).await,
            None => {
                let connect = || async { connect_tcp_local(peer, None, CONNECT_TIMEOUT).await.context(Unreachable) };
                if is_proved {
                    provers.connect(connect, key).await?
                } else {
                    let (stream, keyed) = key(connect().await?).await;
                    keyed.map(|ticket| (stream, ticket))
                }
            }
        };
        if matches!(keyed, Err(WRONG)) {
            lch.write().unwrap().refused_prs = derived_prs.clone();
        }
        let (stream, ticket) = keyed?;
        provers.was_right();
        {
            let mut lch = lch.write().unwrap();
            lch.proved_prs = derived_prs.clone();
            lch.provers = Some(provers);
        }
        if let Some(next) = ticket {
            if let Err(error) = LocalConfig::set_ticket(&id, Some(next)) {
                log::warn!("The next connection will be one of a stranger until it is keyed: {error}");
            }
        }
        if onboarding {
            // R-S9/R-P1/R-S16: stage the DERIVED Argon2id PRS (never the plaintext) so the peer-info
            // save path persists the memory-hard viewer twin — and a fresh re-entry OVERWRITES a stale
            // stored twin here. The NEXT connect then keys from the stored derived PRS verbatim.
            let lch = interface.get_lch();
            let mut lch = lch.write().unwrap();
            lch.password_prs = derived_prs.into_bytes();
            // A dialog-entered password is an override for one successful onboarding attempt, not
            // a permanent source that should force Argon2id again on every reconnect. The staged
            // derived PRS above is the session's remember candidate and the persisted viewer twin.
            lch.connect_password.clear();
        }
        if !stream.is_secured() {
            bail!("R-A1: _start produced an unkeyed direct stream (initiator, fail-closed)");
        }
        Ok((stream, "TCP"))
    }

    /// Looks for the computer of a session whose network is away, for as long as it takes. It was at
    /// `last`. Returns a connection on which the password is proved, and nothing else has happened.
    pub(crate) async fn find_again(
        interface: impl Interface,
        last: Option<SocketAddr>,
    ) -> ResultType<Stream> {
        let id = interface.get_id();
        let (stream, _) = Self::_start(&id, interface, Some(last)).await?;
        Ok(stream)
    }

    /// Logs in as soon as the computer can be reached again.
    pub(crate) async fn start_again(
        interface: impl Interface,
        last: Option<SocketAddr>,
    ) -> ResultType<(Stream, &'static str)> {
        let mut stream = Self::find_again(interface.clone(), last).await?;
        send_login(interface.get_lch(), None, &mut stream).await?;
        Ok((stream, "TCP"))
    }

    /// Prepare the exact CPace PRS before a peer socket exists. `credential` is either a freshly
    /// typed plaintext password (`credential_is_derived == false`) or the stored, already-derived
    /// Argon2id PRS (`true`). The latter is used verbatim; re-deriving it would silently break every
    /// remembered reconnect.
    fn prepare_initiator_credential(
        credential: &str,
        credential_is_derived: bool,
    ) -> Result<String, ViewerKeyingError> {
        // R-S9: an empty credential has no shared secret — fail closed before dialing.
        if credential.is_empty() {
            return Err(ViewerKeyingError::MissingCredential);
        }
        // R-S9/R-P1: a stored viewer twin is ALREADY the derived Argon2id PRS — feed it to the PAKE
        // VERBATIM (exactly as the responder uses its at-rest PRS, server.rs), never re-derive. Only a
        // freshly-typed plaintext credential (re-entry / onboarding) is run through derive_cpace_prs:
        // base64(Argon2id(NFC(password), fixed salt)). Double-deriving an already-derived PRS would
        // silently fail CPace key-confirmation on every reconnect.
        if credential_is_derived {
            Ok(credential.to_string())
        } else {
            hbb_common::config::derive_cpace_prs(credential)
                .ok_or(ViewerKeyingError::CredentialDerivation)
        }
    }

    /// R-S13 / R-P14 — run the sole CPace handshake immediately after direct TCP connect and before
    /// any application message. All memory-hard credential preparation has already completed, so
    /// the responder's first-frame deadline measures transport/peer progress rather than local
    /// Argon2id work.
    ///
    /// `ticket` is what this returned after an earlier connection to the same computer.
    async fn key_initiator(
        prs: &str,
        ticket: Option<hbb_common::cpace::Ticket>,
        session: &RwLock<LoginConfigHandler>,
        conn: &mut Stream,
    ) -> Result<Option<hbb_common::cpace::Ticket>, ViewerKeyingError> {
        if prs.is_empty() {
            return Err(ViewerKeyingError::MissingCredential);
        }
        let Some(fs) = conn.as_framed_tcp_mut() else {
            return Err(ViewerKeyingError::UnsupportedTransport);
        };
        let may_prove = LostProofs::turn(|now| session.write().unwrap().lost_proofs.may_go(now));
        let (keys, next_ticket) = hbb_common::cpace::run_viewer(fs, prs, ticket, may_prove)
            .await
            .map_err(ViewerKeyingError::Handshake)?;
        let now = std::time::Instant::now();
        session.write().unwrap().lost_proofs.one_was_right(now);
        conn.set_session_keys(keys);
        Ok(next_ticket)
    }

    #[inline]
    #[cfg(feature = "flutter")]
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub fn set_is_text_clipboard_required(b: bool) {
        CLIPBOARD_STATE.lock().unwrap().is_text_required = b;
    }

    #[inline]
    #[cfg(all(feature = "flutter", feature = "unix-file-copy-paste"))]
    pub fn set_is_file_clipboard_required(b: bool) {
        CLIPBOARD_STATE.lock().unwrap().is_file_required = b;
    }

    #[cfg(not(target_os = "ios"))]
    pub(crate) fn acquire_clipboard_session() -> ClientClipboardSession {
        let mut state = CLIPBOARD_STATE.lock().unwrap();
        #[cfg(target_os = "windows")]
        let was_empty = state.leases.is_empty();
        let Some(lease) = state.leases.acquire() else {
            log::error!("client clipboard lease identity exhausted");
            std::process::abort();
        };
        #[cfg(target_os = "windows")]
        if was_empty {
            ContextSend::enable(true);
        }
        ClientClipboardSession { lease: Some(lease) }
    }

    #[cfg(not(target_os = "ios"))]
    fn try_start_clipboard(
        session: &ClientClipboardSession,
        context: ClientClipboardStartContext,
    ) -> Option<UnboundedReceiver<()>> {
        let Some(lease) = session.id() else {
            log::warn!("refusing to start clipboard work for a retired viewer round");
            return None;
        };

        let (started, retired_worker) = {
            let mut state = CLIPBOARD_STATE.lock().unwrap();
            if !state.leases.contains(lease) {
                log::warn!("refusing to start clipboard work for an inactive viewer round");
                return None;
            }
            state.pending_start = Some(context);
            if state.worker_transition {
                return None;
            }
            if state
                .worker
                .as_ref()
                .map(|worker| worker.thread.is_finished())
                .unwrap_or(false)
            {
                let worker = Self::retire_client_clipboard_worker_locked(&mut state);
                (None, worker)
            } else if state.worker.is_none() {
                (
                    Self::start_client_clipboard_worker_locked(&mut state, true),
                    None,
                )
            } else {
                (None, None)
            }
        };

        if let Some(worker) = retired_worker {
            handoff_client_clipboard_worker(worker);
        }
        started
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn start_client_clipboard_worker_locked(
        state: &mut ClipboardState,
        report_started: bool,
    ) -> Option<UnboundedReceiver<()>> {
        let context = state.pending_start.take()?;
        #[cfg(feature = "flutter")]
        let _ = context;
        let (tx_started, rx_started) = if report_started {
            let (sender, receiver) = unbounded_channel();
            (Some(sender), Some(receiver))
        } else {
            (None, None)
        };
        let stop_requested = Arc::new(AtomicBool::new(false));
        let worker_stop_requested = Arc::clone(&stop_requested);
        log::info!("Start client clipboard loop");
        let thread = match std::thread::Builder::new()
            .name("rustdesk-viewer-clipboard".to_owned())
            .spawn(move || {
                let mut handler = ClientClipboardHandler {
                    ctx: None,
                    is_announced: false,
                    #[cfg(not(feature = "flutter"))]
                    client_clip_ctx: context,
                };
                let is_over = || worker_stop_requested.load(Ordering::Acquire);
                let mut tx_started = tx_started;
                const PAUSE: Duration = Duration::from_secs(3);
                let mut pause = PAUSE;
                let mut is_late = false;
                // The desktop is asked here, so that no session waits for one that hangs. It may answer later, and a listener that
                // has failed gets a successor.
                'sessions: while !is_over() {
                    match clipboard_listener::subscribe(Self::CLIENT_CLIPBOARD_NAME.to_owned()) {
                        Ok((_subscription, rx_cb_result)) => {
                            if let Some(tx_started) = tx_started.take() {
                                if tx_started.send(()).is_err() {
                                    log::debug!("client clipboard start observer retired before notification");
                                }
                            }
                            if is_late {
                                // Nobody has told of what was copied until now.
                                handler.check_clipboard();
                            }
                            let begin = std::time::Instant::now();
                            loop {
                                let result = rx_cb_result.recv_timeout(Duration::from_millis(CLIPBOARD_INTERVAL));
                                if is_over() {
                                    break 'sessions;
                                }
                                match result {
                                    Some(CallbackResult::Next) => handler.check_clipboard(),
                                    Some(CallbackResult::Stop) => {
                                        log::debug!("Clipboard listener stopped");
                                        break 'sessions;
                                    }
                                    Some(CallbackResult::StopWithError(err)) => {
                                        log::error!("Clipboard listener stopped with error: {}", err);
                                        break;
                                    }
                                    None => {}
                                }
                            }
                            // Its connection to the desktop may have ended as well.
                            handler.ctx = None;
                            if begin.elapsed() > Duration::from_secs(60) {
                                pause = PAUSE;
                            }
                        }
                        Err(e) => log::error!("Failed to subscribe clipboard listener: {e}"),
                    }
                    is_late = true;
                    log::info!("Nobody tells of copies here. The next try is in {pause:?}");
                    let end = std::time::Instant::now() + pause;
                    while std::time::Instant::now() < end && !is_over() {
                        std::thread::sleep(Duration::from_millis(CLIPBOARD_INTERVAL));
                    }
                    pause = (pause * 2).min(Duration::from_secs(60));
                }
                log::info!("Stop client clipboard loop");
            }) {
            Ok(thread) => thread,
            Err(err) => {
                log::error!("Failed to start client clipboard worker: {err}");
                return None;
            }
        };
        state.worker = Some(ClientClipboardWorker {
            stop_requested,
            thread,
        });
        rx_started
    }

    #[cfg(target_os = "android")]
    fn start_client_clipboard_worker_locked(
        state: &mut ClipboardState,
        _report_started: bool,
    ) -> Option<UnboundedReceiver<()>> {
        state.pending_start.take()?;
        let stop_requested = Arc::new(AtomicBool::new(false));
        let worker_stop_requested = Arc::clone(&stop_requested);
        log::info!("Start client clipboard loop");
        let thread = match std::thread::Builder::new()
            .name("rustdesk-viewer-clipboard".to_owned())
            .spawn(move || {
                while !worker_stop_requested.load(Ordering::Acquire) {
                    crate::clipboard::android_viewer::poll();
                    std::thread::sleep(Duration::from_millis(CLIPBOARD_INTERVAL));
                }
                log::info!("Stop client clipboard loop");
            }) {
            Ok(thread) => thread,
            Err(err) => {
                log::error!("Failed to start client clipboard worker: {err}");
                return None;
            }
        };
        state.worker = Some(ClientClipboardWorker {
            stop_requested,
            thread,
        });
        None
    }

    #[cfg(not(target_os = "ios"))]
    fn retire_client_clipboard_worker_locked(
        state: &mut ClipboardState,
    ) -> Option<ClientClipboardWorker> {
        let worker = state.worker.take()?;
        worker.stop_requested.store(true, Ordering::Release);
        state.worker_transition = true;
        Some(worker)
    }

    #[cfg(not(target_os = "ios"))]
    fn release_clipboard_session(lease: u64) {
        #[cfg(target_os = "android")]
        crate::clipboard::android_viewer::sessions_changed();
        let retired_worker = {
            let mut state = CLIPBOARD_STATE.lock().unwrap();
            match state.leases.release(lease) {
                ClipboardLeaseRelease::Missing => {
                    log::warn!("ignored stale client clipboard lease release");
                    return;
                }
                ClipboardLeaseRelease::Remaining => return,
                ClipboardLeaseRelease::Last => {}
            }
            state.pending_start = None;
            if state.worker_transition {
                return;
            }
            match Self::retire_client_clipboard_worker_locked(&mut state) {
                Some(worker) => Some(worker),
                None => {
                    Self::finish_client_clipboard_runtime_locked(&mut state);
                    None
                }
            }
        };

        if let Some(worker) = retired_worker {
            handoff_client_clipboard_worker(worker);
        }
    }

    #[cfg(not(target_os = "ios"))]
    fn finish_client_clipboard_worker_transition() {
        let mut state = CLIPBOARD_STATE.lock().unwrap();
        if !state.worker_transition {
            log::error!("client clipboard worker completed outside an owned transition");
            std::process::abort();
        }
        state.worker_transition = false;
        if state.leases.is_empty() {
            state.pending_start = None;
            Self::finish_client_clipboard_runtime_locked(&mut state);
        } else if state.pending_start.is_some() {
            let _ = Self::start_client_clipboard_worker_locked(&mut state, false);
        }
    }

    #[cfg(not(target_os = "ios"))]
    fn finish_client_clipboard_runtime_locked(_state: &mut ClipboardState) {
        #[cfg(target_os = "windows")]
        ContextSend::enable(false);
        #[cfg(all(feature = "unix-file-copy-paste", target_os = "linux"))]
        clipboard::platform::unix::fuse::uninit_fuse_context(true);
    }
}

#[cfg(not(target_os = "ios"))]
impl ClipboardState {
    fn new() -> Self {
        Self {
            #[cfg(all(feature = "flutter", not(target_os = "android")))]
            is_text_required: true,
            #[cfg(all(feature = "flutter", feature = "unix-file-copy-paste"))]
            is_file_required: true,
            leases: ClipboardLeaseSet::default(),
            worker: None,
            worker_transition: false,
            pending_start: None,
        }
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
struct ClientClipboardHandler {
    ctx: Option<crate::clipboard::ClipboardContext>,
    /// The peers were told of a copy, and not yet what came of it.
    is_announced: bool,
    #[cfg(not(feature = "flutter"))]
    client_clip_ctx: Option<ClientClipboardContext>,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl ClientClipboardHandler {
    fn is_text_required(&self) -> bool {
        #[cfg(feature = "flutter")]
        {
            CLIPBOARD_STATE.lock().unwrap().is_text_required
        }
        #[cfg(not(feature = "flutter"))]
        {
            self.client_clip_ctx
                .as_ref()
                .map(|ctx| ctx.cfg.is_text_clipboard_required())
                .unwrap_or(false)
        }
    }

    #[cfg(feature = "unix-file-copy-paste")]
    fn is_file_required(&self) -> bool {
        #[cfg(feature = "flutter")]
        {
            CLIPBOARD_STATE.lock().unwrap().is_file_required
        }
        #[cfg(not(feature = "flutter"))]
        {
            self.client_clip_ctx
                .as_ref()
                .map(|ctx| ctx.cfg.is_file_clipboard_required())
                .unwrap_or(false)
        }
    }

    /// Something was copied. The peers hear of that at once, because it can take seconds to read it, and the
    /// user may press the keys for pasting before. What a peer has copied and we have put here is no news.
    fn check_clipboard(&mut self) {
        let changes = clipboard_listener::changes();
        if !crate::clipboard::is_set_by_us(&mut self.ctx) {
            self.tell_all(clipboard_news::Kind::Copied, true);
            self.is_announced = true;
        }
        let announced_files = self.send_clipboard();
        // If it has changed again, a paste goes on waiting for what comes now. That can also be a clip that
        // we have put here ourselves, and then the announcement before it still needs an answer.
        if self.is_announced && clipboard_listener::changes() == changes {
            self.tell_all(clipboard_news::Kind::Nothing, !announced_files);
            self.is_announced = false;
        }
    }

    /// Returns whether files were announced. Whoever may have them waits for them now.
    fn send_clipboard(&mut self) -> bool {
        #[cfg(feature = "unix-file-copy-paste")]
        if let Some(urls) = check_clipboard_files(&mut self.ctx, ClipboardSide::Client, false) {
            if !urls.is_empty() {
                if crate::clipboard::is_file_url_set_by_rustdesk(&urls) {
                    return false;
                }
                if self.is_file_required() {
                    crate::clipboard::found_copy(None);
                    match clipboard::platform::unix::serv_files::list_local_files(&urls) {
                        Ok(files) => clipboard::announce_files_to_viewers(
                            files,
                            unix_file_clip::get_format_list(),
                        ),
                        Err(e) => {
                            log::error!("Failed to list clipboard files: {}", e);
                            clipboard::tell_unreadable_copy(true, &e);
                            return false;
                        }
                    }
                    return true;
                }
            }
        }

        if let Some(msg) = check_clipboard(&mut self.ctx, ClipboardSide::Client, false) {
            if self.is_text_required() {
                self.send_msg(msg);
            }
        }
        false
    }

    /// Tells the peers about a copy, also those that may have files if `file_peers` is set.
    fn tell_all(&self, kind: clipboard_news::Kind, file_peers: bool) {
        #[cfg(feature = "flutter")]
        crate::flutter::tell_about_copy(kind, file_peers);
        #[cfg(not(feature = "flutter"))]
        if let Some(ctx) = &self.client_clip_ctx {
            if ctx.cfg.waits_for_copy(file_peers) {
                if let Err(err) = ctx.tx.send(Data::Message(wire::news(kind))) {
                    log::debug!("clipboard news outlived its viewer round: {err}");
                }
            }
        }
    }

    #[inline]
    #[cfg(feature = "flutter")]
    fn send_msg(&self, msg: Message) {
        crate::flutter::send_clipboard_msg(msg, false);
    }

    #[cfg(not(feature = "flutter"))]
    fn send_msg(&self, msg: Message) {
        if let Some(ctx) = &self.client_clip_ctx {
            let pi = ctx.cfg.lc.read().unwrap().peer_info.clone();
            if let Some(pi) = pi.as_ref() {
                if let Some(message::Union::MultiClipboards(multi_clipboards)) = &msg.union {
                    if let Some(msg_out) = crate::clipboard::get_msg_if_not_support_multi_clip(
                        &pi.version,
                        &pi.platform,
                        multi_clipboards,
                    ) {
                        if let Err(err) = ctx.tx.send(Data::Message(msg_out)) {
                            log::debug!("clipboard update outlived its viewer round: {err}");
                        }
                        return;
                    }
                }
            }
            if let Err(err) = ctx.tx.send(Data::Message(msg)) {
                log::debug!("clipboard update outlived its viewer round: {err}");
            }
        }
    }
}


#[inline]
pub(crate) fn native_video_format_locally_unsupported(
    mark_unsupported: &[CodecFormat],
    format: CodecFormat,
) -> bool {
    format == CodecFormat::AV1 || mark_unsupported.contains(&format)
}

/// Audio handler for the [`Client`].
#[derive(Default)]
pub struct AudioHandler {
    audio_decoder: Option<(AudioDecoder, Vec<f32>)>,
    audio_format: Option<(u32, u32)>,
    /// The packets of the peer cannot be decoded, so there is no sound any more.
    audio_failed: bool,
    #[cfg(target_os = "linux")]
    simple: Option<psimple::Simple>,
    #[cfg(target_os = "linux")]
    output_closed: Option<std::time::Instant>,
    #[cfg(not(target_os = "linux"))]
    device: DeviceWatch,
    /// Whether the device has begun to ask for samples.
    #[cfg(not(target_os = "linux"))]
    output_ready: Arc<AtomicBool>,
    /// What the log said last about an output that does not open.
    output_error: String,
    #[cfg(not(target_os = "linux"))]
    audio_buffer: Option<AudioBuffer>,
    sample_rate: (u32, u32),
    #[cfg(not(target_os = "linux"))]
    audio_stream: Option<Box<dyn StreamTrait>>,
    channels: u16,
    #[cfg(not(target_os = "linux"))]
    device_channel: u16,
}

impl AudioHandler {
    /// How long a sound server that went away has to come back.
    #[cfg(target_os = "linux")]
    const OUTPUT_PAUSE: Duration = Duration::from_secs(2);

    fn fail_audio(&mut self) {
        self.audio_failed = true;
        self.audio_decoder = None;
        self.close_output();
    }

    fn close_output(&mut self) {
        #[cfg(target_os = "linux")]
        {
            self.simple = None;
            self.output_closed = Some(std::time::Instant::now());
        }
        #[cfg(not(target_os = "linux"))]
        {
            self.audio_stream = None;
            self.audio_buffer = None;
            self.device.uses_none();
        }
    }

    fn open_output(&mut self) {
        let Some((sample_rate, channels)) = self.audio_format else {
            return;
        };
        self.close_output();
        match self.start_audio(AudioFormat {
            sample_rate,
            channels,
            ..Default::default()
        }) {
            Ok(()) => self.output_error.clear(),
            Err(err) => {
                self.close_output();
                let err = err.to_string();
                if self.output_error != err {
                    log::error!("Failed to start audio playback: {err}");
                    self.output_error = err;
                }
            }
        }
    }

    /// The device of the computer can go away and come back, or another one can take its place.
    fn look_after_output(&mut self) {
        #[cfg(target_os = "linux")]
        if self.output_closed.map_or(false, |closed| closed.elapsed() >= Self::OUTPUT_PAUSE) {
            self.open_output();
        }
        #[cfg(not(target_os = "linux"))]
        if self.device.is_due(std::time::Instant::now()) {
            let present = AUDIO_HOST
                .default_output_device()
                .and_then(|device| device.name().ok());
            match self.device.advice(present.as_deref()) {
                Advice::Keep => {}
                Advice::Close => self.close_output(),
                Advice::Open => self.open_output(),
            }
        }
    }

    #[cfg(target_os = "linux")]
    fn start_audio(&mut self, format0: AudioFormat) -> ResultType<()> {
        use psimple::Simple;
        use pulse::sample::{Format, Spec};
        use pulse::stream::Direction;

        let spec = Spec {
            format: Format::F32le,
            channels: format0.channels as _,
            rate: format0.sample_rate as _,
        };
        if !spec.is_valid() {
            bail!("Invalid audio format");
        }

        self.simple = Some(Simple::new(
            None,                   // Use the default server
            &crate::get_app_name(), // Our application’s name
            Direction::Playback,    // We want a playback stream
            None,                   // Use the default device
            "playback",             // Description of our stream
            &spec,                  // Our sample format
            None,                   // Use default channel map
            None,                   // Use default buffering attributes
        )?);
        self.output_closed = None;
        self.sample_rate = (format0.sample_rate, format0.sample_rate);
        Ok(())
    }

    /// Start the audio playback.
    #[cfg(not(target_os = "linux"))]
    fn start_audio(&mut self, format0: AudioFormat) -> ResultType<()> {
        let device = AUDIO_HOST
            .default_output_device()
            .ok_or_else(|| anyhow!("Failed to get default output device"))?;
        log::info!(
            "Using default output device: \"{}\"",
            device.name().unwrap_or("".to_owned())
        );
        let config = device.default_output_config().map_err(|e| anyhow!(e))?;
        let sample_format = config.sample_format();
        log::info!("Default output format: {:?}", config);
        log::info!(
            "Remote input format: sample_rate={}, channels={}",
            format0.sample_rate,
            format0.channels
        );
        #[allow(unused_mut)]
        let mut config: StreamConfig = config.into();
        #[cfg(not(target_os = "ios"))]
        {
            // this makes ios audio output not work
            config.buffer_size = cpal::BufferSize::Fixed(64);
        }

        self.sample_rate = (format0.sample_rate, config.sample_rate.0);
        let mut build_output_stream = |config: StreamConfig| match sample_format {
            cpal::SampleFormat::I8 => self.build_output_stream::<i8>(&config, &device),
            cpal::SampleFormat::I16 => self.build_output_stream::<i16>(&config, &device),
            cpal::SampleFormat::I32 => self.build_output_stream::<i32>(&config, &device),
            cpal::SampleFormat::I64 => self.build_output_stream::<i64>(&config, &device),
            cpal::SampleFormat::U8 => self.build_output_stream::<u8>(&config, &device),
            cpal::SampleFormat::U16 => self.build_output_stream::<u16>(&config, &device),
            cpal::SampleFormat::U32 => self.build_output_stream::<u32>(&config, &device),
            cpal::SampleFormat::U64 => self.build_output_stream::<u64>(&config, &device),
            cpal::SampleFormat::F32 => self.build_output_stream::<f32>(&config, &device),
            cpal::SampleFormat::F64 => self.build_output_stream::<f64>(&config, &device),
            f => bail!("unsupported audio format: {:?}", f),
        };
        if config.channels > format0.channels as _ {
            let no_rechannel_config = StreamConfig {
                channels: format0.channels as _,
                ..config.clone()
            };
            if let Err(_) = build_output_stream(no_rechannel_config) {
                build_output_stream(config)?;
            }
        } else {
            build_output_stream(config)?;
        }

        Ok(())
    }

    /// Handle audio format and create an audio decoder.
    pub fn handle_format(&mut self, f: AudioFormat) {
        if self.audio_failed {
            log::warn!(
                "dropping peer Opus format after audio failure; playback is closed"
            );
            return;
        }
        if !native_opus_format_within_limit(f.sample_rate, f.channels) {
            log::warn!(
                "dropping unsupported Opus format before native decode setup: sample_rate={}, channels={}",
                f.sample_rate,
                f.channels
            );
            return;
        }
        match native_opus_format_admission(self.audio_format, f.sample_rate, f.channels) {
            NativeOpusFormatAdmission::AcceptFirst => {}
            NativeOpusFormatAdmission::Duplicate => {
                log::debug!("dropping repeated peer Opus format without recreating native decoder");
                return;
            }
            NativeOpusFormatAdmission::Changed => {
                log::warn!(
                    "dropping peer Opus format change after decoder setup: sample_rate={}, channels={}",
                    f.sample_rate,
                    f.channels
                );
                return;
            }
        }
        self.audio_format = Some(native_opus_format_key(f.sample_rate, f.channels));
        let samples = f.sample_rate as usize * f.channels as usize;
        let mut buffer = Vec::new();
        if let Err(err) = buffer.try_reserve_exact(samples) {
            log::error!("Failed to reserve audio decoder PCM storage: {err}");
            self.fail_audio();
            return;
        }
        buffer.resize(samples, 0.);
        match AudioDecoder::new(f.sample_rate, if f.channels > 1 { Stereo } else { Mono }) {
            Ok(d) => {
                self.audio_decoder = Some((d, buffer));
                self.channels = f.channels as _;
                self.open_output();
            }
            Err(err) => {
                self.fail_audio();
                log::error!("Failed to create audio decoder: {}", err);
            }
        }
    }

    /// Handle audio frame and play it.
    #[inline]
    pub fn handle_frame(&mut self, frame: AudioFrame) {
        if self.audio_failed {
            return;
        }
        if !native_opus_packet_within_limit(frame.data.len()) {
            log::warn!(
                "dropping oversized Opus packet before native decode: {} > {}",
                frame.data.len(),
                MAX_NATIVE_OPUS_PACKET_BYTES
            );
            return;
        }
        self.look_after_output();
        #[cfg(not(target_os = "linux"))]
        if self.audio_stream.is_none() || !self.output_ready.load(Ordering::Acquire) {
            return;
        }
        #[cfg(target_os = "linux")]
        if self.simple.is_none() {
            log::debug!("PulseAudio simple binding does not exists");
            return;
        }
        if let Some((d, buffer)) = self.audio_decoder.as_mut() {
            match d.decode_float(&frame.data, buffer, false) {
                Ok(n) => {
                    let channels = self.channels;
                    let n = n * (channels as usize);
                    #[cfg(not(target_os = "linux"))]
                    {
                        let sample_rate0 = self.sample_rate.0;
                        let sample_rate = self.sample_rate.1;
                        let mut buffer = buffer[0..n].to_owned();
                        if sample_rate != sample_rate0 {
                            buffer = crate::audio_resample(
                                &buffer[0..n],
                                sample_rate0,
                                sample_rate,
                                channels,
                            );
                        }
                        if self.channels != self.device_channel {
                            buffer = crate::audio_rechannel(
                                buffer,
                                sample_rate,
                                sample_rate,
                                self.channels,
                                self.device_channel,
                            );
                        }
                        if let Some(audio_buffer) = self.audio_buffer.as_mut() {
                            audio_buffer.append_pcm(&buffer);
                        }
                    }
                    #[cfg(target_os = "linux")]
                    {
                        let data_u8 = unsafe {
                            std::slice::from_raw_parts::<u8>(buffer.as_ptr() as _, n * 4)
                        };
                        if let Some(simple) = self.simple.as_mut() {
                            if let Err(err) = simple.write(data_u8) {
                                log::warn!("PulseAudio playback failed: {err}");
                                self.close_output();
                            }
                        }
                    }
                }
                Err(err) => {
                    log::warn!(
                        "native Opus decode failed; refusing further audio decoder recreation: {err}"
                    );
                    self.fail_audio();
                }
            }
        }
    }

    /// Build audio output stream for current device.
    #[cfg(not(target_os = "linux"))]
    fn build_output_stream<T: cpal::Sample + cpal::SizedSample + cpal::FromSample<f32>>(
        &mut self,
        config: &StreamConfig,
        device: &Device,
    ) -> ResultType<()> {
        let ended = self.device.uses(device.name().unwrap_or_default());
        let err_fn = move |err| {
            ended.store(true, Ordering::Release);
            log::warn!("Audio output ended: {err}");
        };
        let buffer = AudioBuffer::new(config.sample_rate.0 as _, config.channels as _)?;
        let audio_buffer = Arc::clone(&buffer.samples);
        self.output_ready = Default::default();
        let ready = Arc::clone(&self.output_ready);
        let timeout = None;
        let stream = device.build_output_stream(
            config,
            move |data: &mut [T], _info: &cpal::OutputCallbackInfo| {
                ready.store(true, Ordering::Release);
                audio_buffer::fill_output(&audio_buffer, data, T::from_sample);
            },
            err_fn,
            timeout,
        )?;
        stream.play()?;
        self.device_channel = config.channels;
        self.audio_buffer = Some(buffer);
        self.audio_stream = Some(Box::new(stream));
        Ok(())
    }
}

/// Video handler for the [`Client`].
pub struct VideoHandler {
    decoder: Decoder,
    pub rgb: ImageRgb,
    pub texture: ImageTexture,
    _display: usize, // useful for debug
}

impl VideoHandler {
    /// Create a new video handler.
    pub fn new(format: CodecFormat, _display: usize) -> Self {
        log::info!("new video handler for display #{_display}, format: {format:?}");
        let rgba_format =
            if cfg!(feature = "flutter") && (cfg!(windows) || cfg!(target_os = "linux")) {
                ImageFormat::ABGR
            } else {
                ImageFormat::ARGB
            };
        VideoHandler {
            decoder: Decoder::new(format, None),
            rgb: ImageRgb::new(rgba_format, crate::get_dst_align_rgba()),
            texture: Default::default(),
            _display,
        }
    }

    /// Handle a new video frame.
    #[inline]
    pub fn handle_frame(
        &mut self,
        vf: &VideoFrame,
        pixelbuffer: &mut bool,
        chroma: &mut Option<Chroma>,
    ) -> ResultType<bool> {
        let format = CodecFormat::from(vf);
        if format != self.decoder.format() {
            self.reset(Some(format));
        }
        match &vf.union {
            Some(frame) => {
                self.decoder.handle_video_frame(
                    frame,
                    &mut self.rgb,
                    &mut self.texture,
                    pixelbuffer,
                    chroma,
                )
            }
            _ => Ok(false),
        }
    }

    /// Reset the decoder, change format if it is Some
    pub fn reset(&mut self, format: Option<CodecFormat>) {
        log::info!(
            "reset video handler for display #{}, format: {format:?}",
            self._display
        );
        #[cfg(target_os = "macos")]
        self.rgb.set_align(crate::get_dst_align_rgba());
        let format = format.unwrap_or(self.decoder.format());
        self.decoder = Decoder::new(format, None);
        // The next picture makes it anew. The display may have been left for good.
        self.rgb.clear();
    }

}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ConnToken {
    session_id: std::num::NonZeroU64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortForwardTarget {
    host: String,
    port: i32,
}

const MAX_PORT_FORWARD_HOST_BYTES: usize = 253;

impl PortForwardTarget {
    pub fn new(host: String, port: i32) -> ResultType<Self> {
        if host.is_empty()
            || host.len() > MAX_PORT_FORWARD_HOST_BYTES
            || host.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            bail!("port-forward target host is empty or invalid");
        }
        let Some(host) = Self::normalize_host(&host) else {
            bail!("port-forward target host is empty or invalid");
        };
        if !(1..=u16::MAX as i32).contains(&port) {
            bail!("port-forward target port is outside 1..=65535");
        }
        Ok(Self { host, port })
    }

    fn normalize_host(host: &str) -> Option<String> {
        if host.contains(':') || host.starts_with('[') || host.ends_with(']') {
            let Some(ipv6) = host
                .strip_prefix('[')
                .and_then(|host| host.strip_suffix(']'))
            else {
                return None;
            };
            return ipv6
                .parse::<std::net::Ipv6Addr>()
                .ok()
                .map(|address| format!("[{address}]"));
        }
        if let Ok(address) = host.parse::<std::net::Ipv4Addr>() {
            return Some(address.to_string());
        }
        let dns = host.strip_suffix('.').unwrap_or(host);
        let valid = !dns.is_empty()
            && dns.split('.').all(|label| {
                !label.is_empty()
                    && label.len() <= 63
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            });
        valid.then(|| dns.to_ascii_lowercase())
    }

    fn to_message(&self) -> PortForward {
        PortForward {
            host: self.host.clone(),
            port: self.port,
            ..Default::default()
        }
    }
}

pub(crate) enum ViewModeChange {
    ViewOnly(bool),
    ShowMyCursor(bool),
}

/// The proofs of the password that led to no connection.
///
/// Each of them lets the other side try one password. A false computer that says nothing afterwards, or
/// asks to come back later, would be asked again by a forgotten window all day. So a window has a store of
/// proofs that fills up again. The false computer gets some 2,900 in a day, as many guesses as a host
/// allows to one address (R-S10).
///
/// Somebody on the line can let the right computer answer now and then, and be the false one in between.
/// So a right proof gives back only itself, and fills the store once in a while. He gets some 5,800 then.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct LostProofs {
    /// When the store is full again.
    full: Option<std::time::Instant>,
    /// When a right proof has filled it.
    filled: Option<std::time::Instant>,
}

impl LostProofs {
    pub(crate) const NONE: Self = Self {
        full: None,
        filled: None,
    };
    /// On a train the network goes away in the middle of the exchange, again and again.
    const STORE: u32 = 20;
    const ONE_MORE_AFTER: Duration = Duration::from_secs(30);
    const FILLED_AGAIN_AFTER: Duration = Duration::from_secs(600);
    /// The connections of a tunnel, a hundred perhaps, open together or return together. While their proofs
    /// are under way, the others wait for so long. A host waits longer.
    const PATIENCE: Duration = Duration::from_secs(3);

    /// Whether a proof may go out now. It counts as lost from then on, so those that are under way at the
    /// same time and those that nobody waits for any more count too.
    fn may_go(&mut self, now: std::time::Instant) -> bool {
        let full = self.full.map_or(now, |full| full.max(now)) + Self::ONE_MORE_AFTER;
        let may_go = full - now <= Self::ONE_MORE_AFTER * Self::STORE;
        if may_go {
            self.full = Some(full);
        }
        may_go
    }

    /// Waits until a proof may go out, or returns false if that takes too long.
    async fn turn(mut may_go: impl FnMut(std::time::Instant) -> bool) -> bool {
        let began = std::time::Instant::now();
        loop {
            let now = std::time::Instant::now();
            if may_go(now) {
                return true;
            }
            if now - began >= Self::PATIENCE {
                return false;
            }
            // Those under way come back after a round trip.
            hbb_common::tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    fn one_was_right(&mut self, now: std::time::Instant) {
        let is_due = |filled| now.duration_since(filled) >= Self::FILLED_AGAIN_AFTER;
        if self.filled.map_or(true, is_due) {
            *self = Self {
                full: None,
                filled: Some(now),
            };
        } else {
            self.full = self.full.and_then(|full| full.checked_sub(Self::ONE_MORE_AFTER));
        }
    }
}

/// Login config handler for [`Client`].
#[derive(Default)]
pub struct LoginConfigHandler {
    id: String,
    pub conn_type: ConnType,
    // R-S16 (viewer twin) / R-S9 / R-P1: the DERIVED Argon2id CPace PRS (base64) — the memory-hard
    // hash the balanced PAKE keys from, NEVER the plaintext password (a config read yields the hash,
    // not the reusable password — Appendix C #14). Staged
    // here by the pre-connect preparation/keying path (`_start` stages it only after successful
    // onboarding) and by `handle_login_from_ui` (which derives before staging); persisted to
    // `PeerConfig.password_prs` when `remember`, and read back VERBATIM by the initiator at the next
    // connect (fed to the PAKE without re-derivation, Stage A2). Kept separate from `config` because
    // the save path reloads `config` from disk first.
    password_prs: Vec<u8>,
    // R-S13/A3 (prompt-before-keying): the connect-time plaintext password entered into the
    // pre-keying password dialog (the bare-ID flow has no remembered PRS). Lives here, not on
    // `Session.password` (not interior-mutable), because the lch is `Arc<RwLock>` — so the
    // dialog's submit can set it and `reconnect`, and `get_connect_password` reads it for
    // pre-connect PRS preparation. Never persisted directly; a successful onboarding stages its
    // derived PRS and clears this one-attempt override (A2).
    pub connect_password: String,
    /// What the computer has said is not its password (derived, like `password_prs`). This session
    /// does not send it again before somebody enters one: a forgotten tunnel would use up the tries
    /// of its address. The saved one stays on the disk, because anybody on the way can forge such an
    /// answer, and a good password may be stored nowhere else.
    pub(crate) refused_prs: String,
    /// The one with which this session has reached the computer.
    proved_prs: String,
    /// What the computer has answered to it.
    provers: Option<Arc<network_return::Provers>>,
    pub(crate) lost_proofs: LostProofs,
    pub remember: bool,
    config: PeerConfig,
    /// Why the saved settings of this host could not be read. The session then starts with the
    /// protective ones, the user changes them as usual, and nothing is saved over the file.
    unread_settings: Option<config::HostSettingsError>,
    // The numbers of the jobs that the user has cancelled in this window. No other job here gets them.
    cancelled_transfers: std::collections::HashSet<i32>,
    is_settings_notice_shown: bool,
    /// The host confirmed privacy mode on this connection and has not ended it since. This is what the
    /// session shows; the saved choice only says what to ask for.
    is_privacy_mode_on: bool,
    /// The host said that privacy mode ended without a request from here. The session then stops
    /// asking for it, also after a reconnect. The saved choice stays (R-S15).
    privacy_mode_ended_by_host: bool,
    pub(crate) view_mode_revision: u64,
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    clipboard_permission_revision: crate::clipboard::ViewerClipboardPermissionRevision,
    pub version: i64,
    features: Option<Features>,
    pub session_id: u64, // used for local <-> server communication
    pub supported_encoding: SupportedEncoding,
    pub custom_fps: Arc<Mutex<Option<usize>>>,
    pub last_auto_fps: Option<usize>,
    pub mark_unsupported: Vec<CodecFormat>,
    pub selected_windows_session_id: Option<u32>,
    pub peer_info: Option<PeerInfo>,
    pub record_state: recording::RecordingStatus,
    pub record_permission: bool,
}

impl Deref for LoginConfigHandler {
    type Target = PeerConfig;

    fn deref(&self) -> &Self::Target {
        &self.config
    }
}

impl LoginConfigHandler {
    #[cfg(test)]
    pub(crate) fn set_keyboard_fixture(&mut self, mode: &str, swap: bool) {
        self.config.keyboard_mode = mode.to_owned();
        self.config.allow_swap_key.v = swap;
        self.config.info.platform = "Linux".to_owned();
        self.version = hbb_common::get_version_number("1.4.7");
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(crate) fn clipboard_write_owner(&self) -> crate::clipboard::ClipboardWriteOwner {
        crate::clipboard::ClipboardWriteOwner::viewer(&self.clipboard_permission_revision)
    }

    /// Whether clipboard text may cross this session, in either direction. Only a remote-control
    /// session shares the clipboard, and view-only mode shares nothing.
    pub(crate) fn text_clipboard_allowed(&self) -> bool {
        self.conn_type == ConnType::DEFAULT_CONN
            && !self.config.view_only.v
            && !self.config.disable_clipboard.v
    }

    /// Whether copied files may cross this session, in either direction.
    #[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
    pub(crate) fn file_clipboard_allowed(&self) -> bool {
        self.conn_type == ConnType::DEFAULT_CONN
            && !self.config.view_only.v
            && self.config.enable_file_copy_paste.v
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(crate) fn queue_peer_clipboard(
        &self,
        writer: &crate::clipboard::ClipboardWriter,
        clipboards: Vec<Clipboard>,
    ) {
        if self.text_clipboard_allowed() {
            if let Some(permission) = self.clipboard_permission_revision.capture() {
                writer.update_viewer(clipboards, permission);
            }
        }
    }

    /// Initialize the login config handler.
    ///
    /// # Arguments
    ///
    /// * `id` - id of peer
    /// * `conn_type` - Connection type enum.
    pub fn initialize(
        &mut self,
        id: String,
        conn_type: ConnType,
        conn_token: Option<String>,
    ) {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        self.clipboard_permission_revision.advance();
        self.id = id;
        self.conn_type = conn_type;
        self.unread_settings = None;
        self.is_settings_notice_shown = false;
        self.remember = false;
        self.load_saved_config();

        let conn_token = conn_token.and_then(|value| match serde_json::from_str::<ConnToken>(&value) {
            Ok(token) => Some(token),
            Err(_) => {
                log::warn!("Ignoring invalid connection correlation token");
                None
            }
        });
        let mut sid = 0;
        if let Some(token) = conn_token {
            sid = token.session_id.get();
        }
        if sid == 0 {
            sid = rand::random();
            if sid == 0 {
                // you won the lottery
                sid = 1;
            }
        }
        self.session_id = sid;
        self.supported_encoding = Default::default();
        self.selected_windows_session_id = None;
        self.is_privacy_mode_on = false;
        self.privacy_mode_ended_by_host = false;
        self.record_state = recording::RecordingStatus::Stopped;
        self.record_permission = true;
    }

    // R-S18 / Appendix C #22: `should_auto_login` is removed. It returned the PERSISTED os-password
    // (deleted now) to auto-type into the remote OS on connect — a stored second OS credential. The
    // manual input_os_password path (operator types a fresh password) is unaffected.

    fn load_saved_config(&mut self) {
        debug_assert!(self.id.len() > 0);
        match PeerConfig::load(&self.id) {
            Ok(config) => {
                // A credential that cannot be decrypted shows that the user wanted it remembered.
                self.remember |=
                    !config.password_prs.is_empty() || config.has_undecryptable_credential();
                self.config = config;
                self.unread_settings = None;
            }
            Err(err) => {
                log::error!("{err}");
                // On a reconnect the user may already have changed the protective settings.
                if self.unread_settings.is_none() {
                    self.config = PeerConfig::protective();
                }
                self.unread_settings = Some(err);
            }
        }
    }

    /// The user may have repaired the file since the last connection attempt.
    fn retry_unread_settings(&mut self) {
        if self.unread_settings.is_some() {
            self.load_saved_config();
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            self.clipboard_permission_revision.advance();
        }
    }

    pub(crate) fn has_settings_notice(&self) -> bool {
        self.unread_settings.is_some() && !self.is_settings_notice_shown
    }

    /// Tells the user once that this session runs without its saved settings.
    pub(crate) fn take_settings_notice(&mut self) -> Option<String> {
        if !self.has_settings_notice() {
            return None;
        }
        self.is_settings_notice_shown = true;
        let start = if self.conn_type == ConnType::DEFAULT_CONN {
            "You may have chosen view-only or no clipboard for this host, so this session started \
             that way. You can change it now. "
        } else {
            ""
        };
        self.unread_settings.as_ref().map(|err| {
            format!("{err} {start}What you change in this session, and a password you enter, is not saved.")
        })
    }

    /// The file to change, or `None` in a session that runs without its saved settings.
    fn saved_config_for_write(&self) -> ResultType<Option<PeerConfig>> {
        match PeerConfig::load_for_write(&self.id) {
            Ok(saved) => Ok(Some(saved)),
            Err(_) if self.unread_settings.is_some() => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// Saves a change and then applies it to the session. If it cannot be saved, nothing changes.
    fn save_change(&mut self, change: impl Fn(&mut PeerConfig)) -> ResultType<()> {
        if let Some(mut saved) = self.saved_config_for_write()? {
            change(&mut saved);
            saved.store(&self.id)?;
        }
        change(&mut self.config);
        Ok(())
    }

    /// Changes the settings of this host in this session and then in its file. An error means that
    /// the file has the old settings. The session keeps the change, because it may be the one that
    /// protects the user.
    pub(crate) fn update_config(&mut self, change: impl Fn(&mut PeerConfig)) -> ResultType<()> {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let was_clipboard_disabled = self.config.disable_clipboard.v;
        change(&mut self.config);
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        if self.config.disable_clipboard.v != was_clipboard_disabled {
            self.clipboard_permission_revision.advance();
        }
        if let Some(mut saved) = self.saved_config_for_write()? {
            change(&mut saved);
            saved.store(&self.id)?;
        }
        Ok(())
    }

    /// How to wake this computer once it sleeps.
    pub(crate) fn remember_network_cards(&mut self, named: &NetworkCards) {
        let cards = hbb_common::wake::remember(&self.config.network_cards, named);
        if cards != self.config.network_cards {
            self.update_config_or_log(|config| config.network_cards = cards.clone());
        }
    }

    fn update_config_or_log(&mut self, change: impl Fn(&mut PeerConfig)) {
        if let Err(err) = self.update_config(change) {
            log::error!("A setting of this host was not saved: {err}");
        }
    }

    pub fn save_transfer(&mut self, mut transfer: hbb_common::config::TransferSerde) -> ResultType<()> {
        // A connection that has not noticed the cancellation saves its jobs when it ends.
        Self::without_transfers(&mut transfer, |id| self.cancelled_transfers.contains(&id));
        match PeerConfig::set_transfer(&self.id, &transfer) {
            Err(err) if self.unread_settings.is_none() => return Err(err),
            _ => self.config.transfer = transfer,
        }
        Ok(())
    }

    pub fn saved_transfers(&self) -> ResultType<hbb_common::config::TransferSerde> {
        Ok(PeerConfig::load(&self.id)?.transfer)
    }

    /// Forgets a transfer that the user cancels, whether there is a connection or not.
    pub fn forget_transfer(&mut self, id: i32) -> ResultType<()> {
        self.cancelled_transfers.insert(id);
        let forget = |transfer: &mut hbb_common::config::TransferSerde| Self::without_transfers(transfer, |job| job == id);
        match PeerConfig::change_transfer(&self.id, forget) {
            Ok(transfer) => self.config.transfer = transfer,
            Err(err) if self.unread_settings.is_none() => return Err(err),
            Err(_) => forget(&mut self.config.transfer),
        }
        Ok(())
    }

    fn without_transfers(transfer: &mut hbb_common::config::TransferSerde, is_gone: impl Fn(i32) -> bool) {
        for jobs in [&mut transfer.read_jobs, &mut transfer.write_jobs] {
            jobs.retain(|job| serde_json::from_str::<hbb_common::fs::TransferJobMeta>(job).map_or(true, |job| !is_gone(job.id)));
        }
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub fn add_port_forward(&mut self, mapping: &(i32, String, i32)) -> ResultType<()> {
        match PeerConfig::add_port_forward(&self.id, mapping) {
            Ok((mappings, _)) => self.config.port_forwards = mappings,
            Err(err) if self.unread_settings.is_none() => return Err(err),
            Err(_) => {
                self.config.insert_port_forward(mapping)?;
            }
        }
        Ok(())
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub fn remove_port_forward(&mut self, port: i32) -> ResultType<()> {
        match PeerConfig::remove_port_forward(&self.id, port) {
            Ok(mappings) => self.config.port_forwards = mappings,
            Err(err) if self.unread_settings.is_none() => return Err(err),
            Err(_) => self.config.port_forwards.retain(|entry| entry.0 != port),
        }
        Ok(())
    }

    /// Set an option for handler's [`PeerConfig`].
    ///
    /// # Arguments
    ///
    /// * `k` - key of option
    /// * `v` - value of option
    pub fn set_option(&mut self, k: String, v: String) {
        if v == self.get_option(&k) {
            return;
        }
        self.update_config_or_log(|config| {
            config.options.insert(k.clone(), v.clone());
        });
    }

    //to-do: too many dup code below.

    /// Save view style to the current config.
    ///
    /// # Arguments
    ///
    /// * `value` - The view style to be saved.
    pub fn save_view_style(&mut self, value: &str) -> ResultType<()> {
        if !matches!(value, "original" | "adaptive" | "custom") {
            bail!("Invalid view style");
        }
        self.save_change(|config| config.view_style = value.to_owned())
    }

    /// Save keyboard mode to the current config.
    ///
    /// # Arguments
    ///
    /// * `value` - The supported keyboard mode to be saved.
    pub fn save_keyboard_mode(&mut self, value: String) -> ResultType<String> {
        let Ok(mode) = value.parse::<KeyboardMode>() else {
            bail!("Invalid keyboard mode");
        };
        if !crate::common::is_keyboard_mode_supported(&mode, self.version, &self.config.info.platform) {
            bail!("Keyboard mode is unsupported by the peer");
        }
        self.save_change(|config| config.keyboard_mode.clone_from(&value))?;
        Ok(value)
    }

    pub fn reverse_mouse_wheel(&self) -> ResultType<bool> {
        match self.config.reverse_mouse_wheel.as_str() {
            "Y" => Ok(true),
            "N" | "" => Ok(false),
            _ => bail!("Invalid reverse mouse wheel preference"),
        }
    }

    pub fn save_reverse_mouse_wheel(&mut self, value: bool) -> ResultType<()> {
        self.save_change(|config| {
            config.reverse_mouse_wheel = if value { "Y" } else { "N" }.into();
        })
    }

    /// Save "displays_as_individual_windows" ("", "Y") to the current config.
    ///
    /// # Arguments
    ///
    /// * `value` - The "displays_as_individual_windows" value ("", "Y").
    pub fn save_displays_as_individual_windows(&mut self, value: String) {
        self.update_config_or_log(|config| {
            config.displays_as_individual_windows.clone_from(&value);
        });
    }

    /// Save "use_all_my_displays_for_the_remote_session" ("", "Y") to the current config.
    ///
    /// # Arguments
    ///
    /// * `value` - The "use_all_my_displays_for_the_remote_session" value ("", "Y").
    pub fn save_use_all_my_displays_for_the_remote_session(&mut self, value: String) {
        self.update_config_or_log(|config| {
            config.use_all_my_displays_for_the_remote_session.clone_from(&value);
        });
    }

    pub fn scroll_style(&self) -> ResultType<String> {
        if !matches!(self.config.scroll_style.as_str(), "scrollauto" | "scrollbar" | "scrolledge") {
            bail!("Invalid scroll style");
        }
        Ok(self.config.scroll_style.clone())
    }

    pub fn save_scroll_style(&mut self, value: &str) -> ResultType<()> {
        if !matches!(value, "scrollauto" | "scrollbar" | "scrolledge") {
            bail!("Invalid scroll style");
        }
        self.save_change(|config| config.scroll_style = value.to_owned())
    }

    pub fn edge_scroll_edge_thickness(&self) -> ResultType<i32> {
        let value = self.config.edge_scroll_edge_thickness;
        if !(20..=150).contains(&value) {
            bail!("Edge scroll thickness must be in 20..=150 pixels");
        }
        Ok(value)
    }

    pub fn save_edge_scroll_edge_thickness(&mut self, value: i32) -> ResultType<()> {
        if !(20..=150).contains(&value) {
            bail!("Edge scroll thickness must be in 20..=150 pixels");
        }
        self.save_change(|config| config.edge_scroll_edge_thickness = value)
    }

    pub fn custom_scale_percent(&self) -> ResultType<i32> {
        let Some(value) = self.config.ui_flutter.get("custom_scale_percent") else {
            return Ok(100);
        };
        let percent = value.parse::<i32>()?;
        if !(5..=1000).contains(&percent) {
            bail!("Custom scale must be in 5..=1000 percent");
        }
        Ok(percent)
    }

    /// Commit the percentage and its Custom view selection together.
    pub fn save_custom_scale_percent(&mut self, percent: i32) -> ResultType<()> {
        if !(5..=1000).contains(&percent) {
            bail!("Custom scale must be in 5..=1000 percent");
        }
        self.save_change(|config| {
            config
                .ui_flutter
                .insert("custom_scale_percent".to_owned(), percent.to_string());
            config.view_style = "custom".to_owned();
        })
    }

    fn validate_saved_canvas(value: &str) -> ResultType<()> {
        if value.is_empty() {
            return Ok(());
        }
        if value.len() > 1024 {
            bail!("Saved canvas exceeds its size limit");
        }
        let parsed: serde_json::Value = serde_json::from_str(value)?;
        let Some(fields) = parsed.as_object() else {
            bail!("Saved canvas must be an object");
        };
        if fields.len() != 6 {
            bail!("Saved canvas has invalid fields");
        }
        for key in ["xCursor", "yCursor", "xCanvas", "yCanvas", "scale"] {
            let Some(number) = fields.get(key).and_then(|v| v.as_f64()) else {
                bail!("Saved canvas has an invalid coordinate or scale");
            };
            if !number.is_finite() || (key == "scale" && number <= 0.0) {
                bail!("Saved canvas has an invalid coordinate or scale");
            }
        }
        let Some(display) = fields.get("currentDisplay").and_then(|v| v.as_i64()) else {
            bail!("Saved canvas has an invalid display");
        };
        if !(-1..=i32::MAX as i64).contains(&display) {
            bail!("Saved canvas has an invalid display");
        }
        Ok(())
    }

    pub fn saved_canvas(&self) -> ResultType<String> {
        let value = self.config.ui_flutter.get("canvas").map(String::as_str).unwrap_or_default();
        Self::validate_saved_canvas(value)?;
        Ok(value.to_owned())
    }

    pub fn save_saved_canvas(&mut self, value: &str) -> ResultType<()> {
        Self::validate_saved_canvas(value)?;
        self.save_change(|config| {
            if value.is_empty() {
                config.ui_flutter.remove("canvas");
            } else {
                config
                    .ui_flutter
                    .insert("canvas".to_owned(), value.to_owned());
            }
        })
    }

    /// Toggle an option in the handler.
    ///
    /// # Arguments
    ///
    /// * `name` - The name of the option to toggle.
    ///
    // It's Ok to check the option empty in this function.
    // `toggle_option()` is only called in a session.
    // Custom client advanced settings will not effect this function.
    pub fn toggle_option(&mut self, name: String) -> (Option<Message>, ResultType<()>) {
        if matches!(name.as_str(), "view-only" | "show-my-cursor") {
            log::error!("View mode requires a checked operation");
            return (None, Ok(()));
        }
        let mut option = OptionMessage::default();
        let mut saved = Ok(());
        let mut toggle = |field: fn(&mut PeerConfig) -> &mut bool| -> EnumOrUnknown<BoolOption> {
            let enabled = !*field(&mut self.config);
            saved = self.update_config(|config| *field(config) = enabled);
            if enabled {
                BoolOption::Yes.into()
            } else {
                BoolOption::No.into()
            }
        };
        match name.as_str() {
            "show-remote-cursor" => {
                option.show_remote_cursor = toggle(|config| &mut config.show_remote_cursor.v);
            }
            "follow-remote-cursor" => {
                option.follow_remote_cursor = toggle(|config| &mut config.follow_remote_cursor.v);
            }
            "follow-remote-window" => {
                option.follow_remote_window = toggle(|config| &mut config.follow_remote_window.v);
            }
            "disable-clipboard" => {
                option.disable_clipboard = toggle(|config| &mut config.disable_clipboard.v);
            }
            "lock-after-session-end" => {
                option.lock_after_session_end =
                    toggle(|config| &mut config.lock_after_session_end.v);
            }
            keys::OPTION_TERMINAL_PERSISTENT => {
                option.terminal_persistent = toggle(|config| &mut config.terminal_persistent.v);
            }
            "enable-file-copy-paste" => {
                option.enable_file_transfer = toggle(|config| &mut config.enable_file_copy_paste.v);
            }
            "show-quality-monitor" => {
                toggle(|config| &mut config.show_quality_monitor.v);
            }
            "allow_swap_key" => {
                toggle(|config| &mut config.allow_swap_key.v);
            }
            "privacy-mode" => {
                // try toggle privacy mode
                option.privacy_mode = (if self.is_privacy_mode_on {
                    BoolOption::No
                } else {
                    BoolOption::Yes
                })
                .into();
            }
            "block-input" => option.block_input = BoolOption::Yes.into(),
            "unblock-input" => option.block_input = BoolOption::No.into(),
            _ => {
                let is_set = !self.get_option(&name).is_empty();
                let saved = self.update_config(|config| {
                    if is_set {
                        config.options.remove(&name);
                    } else {
                        config.options.insert(name.clone(), "Y".to_owned());
                    }
                });
                return (None, saved);
            }
        }

        #[cfg(feature = "unix-file-copy-paste")]
        if option.enable_file_transfer.enum_value() == Ok(BoolOption::No) {
            crate::clipboard::try_empty_clipboard_files(crate::clipboard::ClipboardSide::Client, 0);
        }

        let mut misc = Misc::new();
        misc.set_option(option);
        let mut msg_out = Message::new();
        msg_out.set_misc(misc);
        (Some(msg_out), saved)
    }

    pub(crate) fn save_view_mode(
        &mut self,
        change: ViewModeChange,
        sender: &ViewerCommandSender,
    ) -> ResultType<()> {
        if self.conn_type != ConnType::DEFAULT_CONN {
            bail!("View mode requires a remote-control session");
        }
        let revision = self.view_mode_revision.checked_add(1)
            .ok_or_else(|| hbb_common::anyhow::anyhow!("View mode revision exhausted"))?;
        let saved = self.saved_config_for_write()?;
        let has_file = saved.is_some();
        let mut config = saved.unwrap_or_else(|| self.config.clone());
        config.view_only.v = self.config.view_only.v;
        config.show_my_cursor.v = self.config.view_only.v && self.config.show_my_cursor.v;
        match change {
            ViewModeChange::ViewOnly(enabled) => {
                config.view_only.v = enabled;
                if !enabled { config.show_my_cursor.v = false; }
            }
            ViewModeChange::ShowMyCursor(enabled) => {
                config.show_my_cursor.v = enabled;
                if enabled { config.view_only.v = true; }
            }
        }
        let view_only = config.view_only.v;
        let f = |b| if b { BoolOption::Yes.into() } else { BoolOption::No.into() };
        let mut misc = Misc::new();
        misc.set_option(OptionMessage {
            disable_keyboard: f(view_only),
            disable_clipboard: f(view_only || self.config.disable_clipboard.v),
            show_remote_cursor: f(view_only || self.config.show_remote_cursor.v),
            enable_file_transfer: f(!view_only && self.config.enable_file_copy_paste.v),
            lock_after_session_end: f(!view_only && self.config.lock_after_session_end.v),
            show_my_cursor: f(config.show_my_cursor.v),
            ..Default::default()
        });
        let mut message = Message::new();
        message.set_misc(misc);
        sender.send_view_mode_with_commit(message, || {
            if has_file {
                config.store(&self.id)?;
            }
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            if self.config.view_only.v != view_only {
                self.clipboard_permission_revision.advance();
            }
            self.config.view_only = config.view_only;
            self.config.show_my_cursor = config.show_my_cursor;
            self.view_mode_revision = revision;
            Ok(())
        })?;
        #[cfg(feature = "unix-file-copy-paste")]
        if view_only {
            crate::clipboard::try_empty_clipboard_files(crate::clipboard::ClipboardSide::Client, 0);
        }
        Ok(())
    }

    pub fn save_audio_muted(&mut self, muted: bool) -> ResultType<Message> {
        if self.conn_type != ConnType::DEFAULT_CONN {
            bail!("Audio mute requires a remote-control session");
        }
        self.save_change(|config| config.disable_audio.v = muted)?;
        let mut misc = Misc::new();
        misc.set_option(OptionMessage {
            disable_audio: (if muted { BoolOption::Yes } else { BoolOption::No }).into(),
            ..Default::default()
        });
        let mut message = Message::new();
        message.set_misc(misc);
        Ok(message)
    }

    /// Get [`PeerConfig`] of the current [`LoginConfigHandler`].
    ///
    /// # Arguments
    #[cfg(test)]
    pub fn get_config(&mut self) -> &mut PeerConfig {
        &mut self.config
    }

    /// Get [`OptionMessage`] of the current [`LoginConfigHandler`].
    /// Return `None` if there's no option, for example, when the session is only for file transfer.
    ///
    /// # Arguments
    ///
    /// * `ignore_default` - If `true`, ignore the default value of the option.
    fn get_option_message(&self, ignore_default: bool) -> Option<OptionMessage> {
        if self.conn_type.eq(&ConnType::PORT_FORWARD)
            || self.conn_type.eq(&ConnType::RDP)
            || self.conn_type.eq(&ConnType::FILE_TRANSFER)
        {
            return None;
        }
        let mut msg = OptionMessage::new();
        if self.conn_type.eq(&ConnType::TERMINAL) {
            if self.get_toggle_option(keys::OPTION_TERMINAL_PERSISTENT) {
                msg.terminal_persistent = BoolOption::Yes.into();
                return Some(msg);
            } else {
                return None;
            }
        }
        let q = self.image_quality.clone();
        if let Some(q) = self.get_image_quality_enum(&q, ignore_default) {
            msg.image_quality = q.into();
        } else if q == "custom" {
            let quality = self.custom_image_quality.first().copied().unwrap_or(50);
            msg.custom_image_quality = quality << 8;
            if let Some(custom_fps) = self.options.get("custom-fps") {
                let custom_fps = custom_fps.parse().unwrap_or(30);
                msg.custom_fps = custom_fps;
                *self.custom_fps.lock().unwrap() = Some(custom_fps as _);
            }
        }
        let view_only = self.get_toggle_option("view-only");
        if view_only {
            msg.disable_keyboard = BoolOption::Yes.into();
        }
        if view_only || self.get_toggle_option("show-remote-cursor") {
            msg.show_remote_cursor = BoolOption::Yes.into();
        }
        if view_only && self.get_toggle_option("show-my-cursor") {
            msg.show_my_cursor = BoolOption::Yes.into();
        }
        if self.get_toggle_option("follow-remote-cursor") {
            msg.follow_remote_cursor = BoolOption::Yes.into();
        }
        if self.get_toggle_option("follow-remote-window") {
            msg.follow_remote_window = BoolOption::Yes.into();
        }
        if !view_only && self.get_toggle_option("lock-after-session-end") {
            msg.lock_after_session_end = BoolOption::Yes.into();
        }
        if self.get_toggle_option("disable-audio") {
            msg.disable_audio = BoolOption::Yes.into();
        }
        if !view_only && self.get_toggle_option(keys::OPTION_ENABLE_FILE_COPY_PASTE) {
            msg.enable_file_transfer = BoolOption::Yes.into();
        }
        if view_only || self.get_toggle_option("disable-clipboard") {
            msg.disable_clipboard = BoolOption::Yes.into();
        }
        msg.supported_decoding = MessageField::some(self.get_supported_decoding());
        Some(msg)
    }

    pub fn get_supported_decoding(&self) -> SupportedDecoding {
        Decoder::supported_decodings(
            Some(&self.id),
            use_texture_render(),
            None,
            &self.mark_unsupported,
        )
    }

    /// Parse the image quality option.
    /// Return [`ImageQuality`] if the option is valid, otherwise return `None`.
    ///
    /// # Arguments
    ///
    /// * `q` - The image quality option.
    /// * `ignore_default` - Ignore the default value.
    fn get_image_quality_enum(&self, q: &str, ignore_default: bool) -> Option<ImageQuality> {
        if q == "low" {
            Some(ImageQuality::Low)
        } else if q == "best" {
            Some(ImageQuality::Best)
        } else if q == "balanced" {
            if ignore_default {
                None
            } else {
                Some(ImageQuality::Balanced)
            }
        } else {
            None
        }
    }

    /// Get the status of a toggle option.
    ///
    /// # Arguments
    ///
    /// * `name` - The name of the toggle option.
    ///
    // It's Ok to check the option empty in this function.
    // `get_toggle_option()` is only called in a session.
    // Custom client advanced settings will not effect this function.
    pub fn get_toggle_option(&self, name: &str) -> bool {
        if name == "show-remote-cursor" {
            self.config.show_remote_cursor.v
        } else if name == "lock-after-session-end" {
            self.config.lock_after_session_end.v
        } else if name == keys::OPTION_TERMINAL_PERSISTENT {
            self.config.terminal_persistent.v
        } else if name == "privacy-mode" {
            self.is_privacy_mode_on
        } else if name == keys::OPTION_ENABLE_FILE_COPY_PASTE {
            self.config.enable_file_copy_paste.v
        } else if name == "disable-audio" {
            self.config.disable_audio.v
        } else if name == "disable-clipboard" {
            self.config.disable_clipboard.v
        } else if name == "show-quality-monitor" {
            self.config.show_quality_monitor.v
        } else if name == "allow_swap_key" {
            self.config.allow_swap_key.v
        } else if name == "view-only" {
            self.config.view_only.v
        } else if name == "show-my-cursor" {
            self.config.show_my_cursor.v
        } else if name == "follow-remote-cursor" {
            self.config.follow_remote_cursor.v
        } else if name == "follow-remote-window" {
            self.config.follow_remote_window.v
        } else {
            !self.get_option(name).is_empty()
        }
    }

    /// Whether a new connection asks for privacy mode without a click.
    fn asks_for_privacy_mode(&self) -> bool {
        self.config.privacy_mode.v && !self.privacy_mode_ended_by_host
    }

    /// Whether the peer takes and sends the list of the files of a transfer in pieces.
    pub fn takes_file_lists_in_pieces(&self) -> bool {
        self.features.as_ref().map_or(false, |features| features.file_list_pieces)
    }

    pub fn is_privacy_mode_supported(&self) -> bool {
        if let Some(features) = &self.features {
            features.privacy_mode
        } else {
            false
        }
    }

    /// Create a [`Message`] for refreshing video.
    pub fn refresh() -> Message {
        let mut misc = Misc::new();
        misc.set_refresh_video(true);
        let mut msg_out = Message::new();
        msg_out.set_misc(misc);
        msg_out
    }

    /// Create a [`Message`] for refreshing video.
    pub fn refresh_display(display: usize) -> Message {
        let mut misc = Misc::new();
        misc.set_refresh_video_display(display as _);
        let mut msg_out = Message::new();
        msg_out.set_misc(misc);
        msg_out
    }

    /// Asks for a key frame, which costs the other viewers less than `refresh_display`.
    pub fn needs_key_frame(display: usize) -> Message {
        let mut misc = Misc::new();
        misc.set_needs_key_frame(display as _);
        let mut msg_out = Message::new();
        msg_out.set_misc(misc);
        msg_out
    }

    /// Create a [`Message`] for saving custom image quality.
    ///
    /// # Arguments
    ///
    /// * `image_quality` - The custom quality, in the protocol range 10..=4095.
    pub fn save_custom_image_quality(&mut self, image_quality: i32) -> ResultType<Message> {
        if !(10..=4095).contains(&image_quality) {
            bail!("Custom image quality must be in 10..=4095");
        }
        let mut misc = Misc::new();
        misc.set_option(OptionMessage {
            custom_image_quality: image_quality << 8,
            ..Default::default()
        });
        let mut msg_out = Message::new();
        msg_out.set_misc(misc);
        self.save_change(|config| {
            config.image_quality = "custom".to_owned();
            config.custom_image_quality = vec![image_quality as _];
        })?;
        Ok(msg_out)
    }

    /// Commit a named preset and build its single quality/automatic-FPS request.
    pub fn save_image_quality_preset(&mut self, value: &str) -> ResultType<Message> {
        let Some(quality) = self.get_image_quality_enum(value, false) else {
            bail!("Invalid image quality preset");
        };
        let reset_fps = self.last_auto_fps.unwrap_or(usize::MAX) >= 30;
        let mut misc = Misc::new();
        misc.set_option(OptionMessage {
            image_quality: quality.into(),
            custom_fps: if reset_fps { 30 } else { 0 },
            ..Default::default()
        });
        let mut message = Message::new();
        message.set_misc(misc);
        self.save_change(|config| config.image_quality = value.to_owned())?;
        if reset_fps {
            *self.custom_fps.lock().unwrap() = Some(30);
        }
        Ok(message)
    }

    pub fn save_trackpad_speed(&mut self, speed: i32) -> ResultType<i32> {
        if !(10..=1000).contains(&speed) {
            bail!("Trackpad speed must be in 10..=1000");
        }
        self.save_change(|config| config.trackpad_speed = speed)?;
        Ok(speed)
    }

    /// Create a [`Message`] for saving custom fps.
    ///
    /// # Arguments
    ///
    /// * `fps` - The given fps.
    /// * `save_config` - Save the config.
    pub fn set_custom_fps(&mut self, fps: i32, save_config: bool) -> ResultType<Message> {
        if !(5..=120).contains(&fps) {
            bail!("Custom FPS must be in 5..=120");
        }
        let mut misc = Misc::new();
        misc.set_option(OptionMessage {
            custom_fps: fps,
            ..Default::default()
        });
        let mut msg_out = Message::new();
        msg_out.set_misc(misc);
        if save_config {
            self.save_change(|config| {
                config
                    .options
                    .insert("custom-fps".to_owned(), fps.to_string());
            })?;
        }
        *self.custom_fps.lock().unwrap() = Some(fps as _);
        Ok(msg_out)
    }

    pub fn get_option(&self, k: &str) -> String {
        if let Some(v) = self.config.options.get(k) {
            v.clone()
        } else {
            "".to_owned()
        }
    }

    #[inline]
    pub fn get_custom_resolution(&self, display: i32) -> Option<(i32, i32)> {
        self.config
            .custom_resolutions
            .get(&display.to_string())
            .map(|r| (r.w, r.h))
    }

    #[inline]
    pub fn set_custom_resolution(&mut self, display: i32, wh: Option<(i32, i32)>) {
        let display = display.to_string();
        self.update_config_or_log(|config| match wh {
            Some((w, h)) => {
                config
                    .custom_resolutions
                    .insert(display.clone(), Resolution { w, h });
            }
            None => {
                config.custom_resolutions.remove(&display);
            }
        });
    }

    /// Get user name.
    /// Return the name of the given peer. If the peer has no name, return the name in the config.
    ///
    /// # Arguments
    ///
    /// * `pi` - peer info.
    pub fn get_username(&self, pi: &PeerInfo) -> String {
        return if pi.username.is_empty() {
            self.info.username.clone()
        } else {
            pi.username.clone()
        };
    }

    /// Handle peer info.
    ///
    /// # Arguments
    ///
    /// * `username` - The name of the peer.
    /// * `pi` - The peer info.
    pub fn handle_peer_info(&mut self, pi: &PeerInfo) {
        if !pi.version.is_empty() {
            self.version = hbb_common::get_version_number(&pi.version);
        }
        self.features = pi.features.clone().into_option();
        // R-S15: bound the peer-supplied identity strings before they reach the on-disk PeerConfig
        // (a keyed-but-hostile peer must not inject unbounded/control-char strings, Appendix C #19).
        let serde = PeerInfoSerde {
            username: hbb_common::config::bound_peer_config_string(&pi.username),
            hostname: hbb_common::config::bound_peer_config_string(&pi.hostname),
            platform: hbb_common::config::bound_peer_config_string(&pi.platform),
        };
        let remember = self.remember;
        let password_prs = self.password_prs.clone();
        // no matter if change, for update file time
        self.update_config_or_log(|config| {
            config.info = serde.clone();
            if !remember {
                config.forget_credential();
            } else if !password_prs.is_empty() {
                config.password_prs.clone_from(&password_prs);
            }
        });
        self.supported_encoding = pi.encoding.clone().unwrap_or_default();
        log::info!(
            "peer info supported_encoding: {}",
            crate::peer_text::supported_encoding_for_log(&self.supported_encoding)
        );
    }

    pub fn get_remote_dir(&self) -> String {
        serde_json::from_str::<HashMap<String, String>>(&self.get_option("remote_dir"))
            .unwrap_or_default()
            .remove(&self.info.username)
            .unwrap_or_default()
    }

    pub fn get_all_remote_dir(&self, path: String) -> String {
        let d = self.get_option("remote_dir");
        let user = self.info.username.clone();
        let mut x = serde_json::from_str::<HashMap<String, String>>(&d).unwrap_or_default();
        if path.is_empty() {
            x.remove(&user);
        } else {
            x.insert(user, path);
        }
        serde_json::to_string::<HashMap<String, String>>(&x).unwrap_or_default()
    }

    /// Create a [`Message`] for login.
    fn create_login_msg(
        &self,
        port_forward_target: Option<&PortForwardTarget>,
    ) -> ResultType<Message> {
        // R-S18 / R-T15c: CPace at keying is the SOLE authenticator. LoginRequest is only
        // post-key session metadata; it carries no salted-hash password, peer OS credential,
        // or stable HWID field.
        #[cfg(any(target_os = "android", target_os = "ios"))]
        let my_id = Config::get_id_or(crate::DEVICE_ID.lock().unwrap().clone());
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let my_id = Config::get_id();
        let pure_id = self.id.clone();
        let mut display_name = get_builtin_option(keys::OPTION_DISPLAY_NAME)
            .trim()
            .to_owned();
        if display_name.is_empty() {
            display_name = crate::username();
        }
        let display_name = display_name
            .split_whitespace()
            .map(|word| {
                word.chars()
                    .enumerate()
                    .map(|(i, c)| {
                        if i == 0 {
                            c.to_uppercase().to_string()
                        } else {
                            c.to_string()
                        }
                    })
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join(" ");
        #[cfg(not(target_os = "android"))]
        let my_platform = hbb_common::whoami::platform().to_string();
        #[cfg(target_os = "android")]
        let my_platform = "Android".into();
        let shows_pictures =
            matches!(self.conn_type, ConnType::DEFAULT_CONN | ConnType::VIEW_CAMERA);
        let mut lr = LoginRequest {
            can_move: true,
            video_ack_required: shows_pictures,
            username: pure_id,
            my_id,
            my_name: display_name,
            my_platform,
            option: self.get_option_message(true).into(),
            session_id: self.session_id,
            version: crate::VERSION.to_string(),
            // R-S18 / Appendix C #22: the viewer NO LONGER sends os_login (peer-supplied
            // OS credentials) or hwid (a stable device fingerprint). Upstream auto-sent
            // BOTH on every connect, so a malicious or substituted peer (a different box
            // answering at the same address) harvested the operator's stored OS
            // creds + fingerprint with no interaction — a client-side leak the
            // responder-only audit could not see. The responder already ignored os_login
            // (0685c28, R-X14); the authored UI/FFI senders and persisted OS-credential options
            // are gone; and the OSLogin field (12) + hwid (14) are now DELETED from LoginRequest
            // (message.proto) entirely, so neither can be encoded on the wire. R-S18's symmetric
            // removal is complete.
            video_frame_receipt_version: if shows_pictures {
                VIDEO_FRAME_RECEIPT_VERSION
            } else {
                0
            },
            clipboard_parts_version: wire::CLIPBOARD_PARTS_VERSION,
            ..Default::default()
        };
        match self.conn_type {
            ConnType::FILE_TRANSFER => lr.set_file_transfer(FileTransfer {
                dir: self.get_remote_dir(),
                show_hidden: !self.get_option("remote_show_hidden").is_empty(),
                as_administrator: self.wants_administrator(),
                ..Default::default()
            }),
            ConnType::VIEW_CAMERA => lr.set_view_camera(Default::default()),
            ConnType::PORT_FORWARD | ConnType::RDP => {
                let Some(target) = port_forward_target else {
                    bail!("port-forward login is missing its immutable target");
                };
                lr.set_port_forward(target.to_message());
            }
            ConnType::TERMINAL => {
                let mut terminal = Terminal::new();
                terminal.service_id = self.get_option(self.get_key_terminal_service_id());
                terminal.as_administrator = self.wants_administrator();
                lr.set_terminal(terminal);
            }
            _ => {}
        }

        let mut msg_out = Message::new();
        msg_out.set_login_request(lr);
        Ok(msg_out)
    }

    pub fn update_supported_decodings(&self) -> Message {
        let decoding = Decoder::supported_decodings(
            Some(&self.id),
            use_texture_render(),
            None,
            &self.mark_unsupported,
        );
        let mut misc = Misc::new();
        misc.set_option(OptionMessage {
            supported_decoding: hbb_common::protobuf::MessageField::some(decoding),
            ..Default::default()
        });
        let mut msg_out = Message::new();
        msg_out.set_misc(misc);
        msg_out
    }

    pub fn get_conn_token(&self) -> Option<String> {
        let session_id = std::num::NonZeroU64::new(self.session_id)?;
        serde_json::to_string(&ConnToken { session_id }).ok()
    }

    pub fn get_id(&self) -> &str {
        &self.id
    }

    /// Terminals with administrator rights are others than those without.
    pub fn get_key_terminal_service_id(&self) -> &'static str {
        if self.wants_administrator() {
            "terminal-service-id-administrator"
        } else {
            "terminal-service-id"
        }
    }

    /// Whether the owner has chosen the administrator rights of a Windows computer for its files, or for its
    /// terminal. No password goes there for that.
    pub fn wants_administrator(&self) -> bool {
        let option = match self.conn_type {
            ConnType::FILE_TRANSFER => "files-as-administrator",
            ConnType::TERMINAL => "terminal-as-administrator",
            _ => return false,
        };
        self.get_option(option) == "Y"
    }

    /// Why this session has only ordinary rights, if it has asked for others.
    pub fn missing_administrator_rights(&self, pi: &PeerInfo) -> Option<String> {
        if !self.wants_administrator() || pi.features.is_administrator {
            return None;
        }
        let reason = match pi.features.no_administrator.as_str() {
            "" => "The RustDesk there is too old for that.".to_owned(),
            reason => config::bound_peer_config_string(reason),
        };
        Some(format!("This session has ordinary rights. {reason}"))
    }
}


pub(crate) enum VideoControl {
    /// Decode from the next key frame on.
    Reset,
    /// The same, and nobody waits for that frame.
    Release,
    RecordScreen(Option<recording::RecordingWriter>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum VideoFrameAdmission {
    Queued,
    AwaitingKeyframe,
    RefreshRequired,
    Closed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum VideoControlAdmission {
    Accepted,
    RefreshRequired,
    Closed,
}

struct QueuedVideoFrame {
    generation: u64,
    received_at: std::time::Instant,
    admitted_at: std::time::Instant,
    is_keyframe: bool,
    frame: VideoFrame,
}

enum VideoWork {
    Frame(QueuedVideoFrame),
    Control(VideoControl),
}

struct VideoMailboxState {
    work: VecDeque<VideoWork>,
    frame_count: usize,
    generation: u64,
    awaiting_keyframe: bool,
    refresh_requested: bool,
    closed: bool,
    /// The decoder has nothing to do, so it takes the next frame at once.
    decoder_is_idle: bool,
    /// When it took the last one.
    last_taken: Option<std::time::Instant>,
    /// Whoever tells the host how far the decoder is.
    progress: Option<Arc<hbb_common::tokio::sync::Notify>>,
}

impl Default for VideoMailboxState {
    fn default() -> Self {
        Self {
            work: VecDeque::new(),
            frame_count: 0,
            generation: 0,
            awaiting_keyframe: true,
            refresh_requested: false,
            closed: false,
            decoder_is_idle: false,
            last_taken: None,
            progress: None,
        }
    }
}

/// The size of a frame before it is decoded.
fn encoded_len(frame: &VideoFrame) -> usize {
    use hbb_common::message_proto::video_frame::Union::*;
    match &frame.union {
        Some(Vp8s(f) | Vp9s(f) | Av1s(f) | H264s(f) | H265s(f)) => f.frames.iter().map(|f| f.data.len()).sum(),
        _ => 0,
    }
}

impl VideoMailboxState {
    fn queued_bytes(&self) -> usize {
        self.work
            .iter()
            .map(|work| match work {
                VideoWork::Frame(queued) => encoded_len(&queued.frame),
                VideoWork::Control(_) => 0,
            })
            .sum()
    }

    fn clear_frames(&mut self) {
        self.work
            .retain(|work| matches!(work, VideoWork::Control(_)));
        self.frame_count = 0;
        self.tell_progress();
    }

    fn tell_progress(&self) {
        if let Some(progress) = &self.progress {
            progress.notify_one();
        }
    }

    fn advance_generation(&mut self) -> bool {
        let Some(generation) = self.generation.checked_add(1) else {
            log::error!("viewer video mailbox generation exhausted");
            self.closed = true;
            self.work.clear();
            self.frame_count = 0;
            return false;
        };
        self.generation = generation;
        true
    }

    fn invalidate_frames(&mut self) -> bool {
        if !self.advance_generation() {
            return false;
        }
        self.clear_frames();
        self.awaiting_keyframe = true;
        self.refresh_requested = true;
        true
    }
}

struct VideoMailboxShared {
    state: Mutex<VideoMailboxState>,
    ready: Condvar,
}

impl VideoMailboxShared {
    fn close(&self) {
        let mut state = self.state.lock().unwrap();
        state.closed = true;
        state.work.clear();
        state.frame_count = 0;
        drop(state);
        self.ready.notify_all();
    }
}

pub(crate) struct VideoMailboxSender {
    shared: Arc<VideoMailboxShared>,
}

pub(crate) struct VideoMailboxReceiver {
    shared: Arc<VideoMailboxShared>,
}

enum VideoMailboxItem {
    Frame(QueuedVideoFrame),
    Control(VideoControl),
    RefreshRequired,
}

fn video_frame_is_fresh(received_at: std::time::Instant, now: std::time::Instant) -> bool {
    now.checked_duration_since(received_at).unwrap_or_default() <= MAX_VIDEO_FRAME_QUEUE_AGE
}

pub(crate) fn video_mailbox() -> (VideoMailboxSender, VideoMailboxReceiver) {
    let shared = Arc::new(VideoMailboxShared {
        state: Mutex::new(VideoMailboxState::default()),
        ready: Condvar::new(),
    });
    (
        VideoMailboxSender {
            shared: Arc::clone(&shared),
        },
        VideoMailboxReceiver { shared },
    )
}

impl VideoMailboxSender {
    fn admit_received_frame(
        &self,
        frame: VideoFrame,
        is_keyframe: bool,
        received_at: std::time::Instant,
    ) -> VideoFrameAdmission {
        let admitted_at = std::time::Instant::now();
        let mut state = self.shared.state.lock().unwrap();
        if state.closed {
            return VideoFrameAdmission::Closed;
        }

        if is_keyframe {
            if !state.advance_generation() {
                drop(state);
                self.shared.ready.notify_all();
                return VideoFrameAdmission::Closed;
            }
            state.clear_frames();
            state.awaiting_keyframe = false;
            state.refresh_requested = false;
            let generation = state.generation;
            state.work.push_back(VideoWork::Frame(QueuedVideoFrame {
                generation,
                received_at,
                admitted_at,
                is_keyframe: true,
                frame,
            }));
            state.frame_count = 1;
            drop(state);
            self.shared.ready.notify_one();
            return VideoFrameAdmission::Queued;
        }

        if state.awaiting_keyframe {
            if state.refresh_requested {
                return VideoFrameAdmission::AwaitingKeyframe;
            }
            state.refresh_requested = true;
            return VideoFrameAdmission::RefreshRequired;
        }

        if state.frame_count >= VIDEO_FRAME_QUEUE_CAPACITY
            || state.queued_bytes() + encoded_len(&frame) > scrap::codec::MAX_NATIVE_VIDEO_BATCH_BYTES
        {
            let open = state.invalidate_frames();
            drop(state);
            if !open {
                self.shared.ready.notify_all();
                return VideoFrameAdmission::Closed;
            }
            return VideoFrameAdmission::RefreshRequired;
        }

        let generation = state.generation;
        state.work.push_back(VideoWork::Frame(QueuedVideoFrame {
            generation,
            received_at,
            admitted_at,
            is_keyframe: false,
            frame,
        }));
        state.frame_count += 1;
        drop(state);
        self.shared.ready.notify_one();
        VideoFrameAdmission::Queued
    }

    pub(crate) fn begin_refresh(&self) -> bool {
        self.begin_anew(VideoControl::Reset)
    }

    /// Nobody watches this display any more.
    pub(crate) fn release(&self) -> bool {
        self.begin_anew(VideoControl::Release)
    }

    fn begin_anew(&self, control: VideoControl) -> bool {
        let mut state = self.shared.state.lock().unwrap();
        if state.closed {
            return false;
        }
        let open = if state.awaiting_keyframe {
            state.clear_frames();
            state.refresh_requested = true;
            true
        } else {
            state.invalidate_frames()
        };
        if open {
            state.work.retain(|work| match work {
                VideoWork::Control(VideoControl::Reset) => false,
                VideoWork::Control(VideoControl::Release) => matches!(control, VideoControl::Reset),
                _ => true,
            });
            state.work.push_back(VideoWork::Control(control));
        }
        drop(state);
        if open {
            self.shared.ready.notify_one();
        } else {
            self.shared.ready.notify_all();
        }
        open
    }

    pub(crate) fn admit_control(&self, control: VideoControl) -> VideoControlAdmission {
        let mut state = self.shared.state.lock().unwrap();
        if state.closed {
            return VideoControlAdmission::Closed;
        }

        let refresh_required = match &control {
            VideoControl::Reset | VideoControl::Release => {
                let refresh_required = !state.refresh_requested;
                if !state.invalidate_frames() {
                    drop(state);
                    self.shared.ready.notify_all();
                    return VideoControlAdmission::Closed;
                }
                refresh_required
            }
            VideoControl::RecordScreen(_) => false,
        };
        state.work.retain(|work| {
            !matches!(
                (&control, work),
                (VideoControl::Reset, VideoWork::Control(VideoControl::Reset))
                    | (
                        VideoControl::RecordScreen(_),
                        VideoWork::Control(VideoControl::RecordScreen(_))
                    )
            )
        });
        state.work.push_back(VideoWork::Control(control));
        drop(state);
        self.shared.ready.notify_one();
        if refresh_required {
            VideoControlAdmission::RefreshRequired
        } else {
            VideoControlAdmission::Accepted
        }
    }

    pub(crate) fn pending_frames(&self) -> Option<usize> {
        let state = self.shared.state.lock().unwrap();
        (!state.closed).then_some(state.frame_count)
    }

    /// Notifies `progress` whenever a frame does not wait here any longer.
    pub(crate) fn tell_progress_to(&self, progress: Arc<hbb_common::tokio::sync::Notify>) {
        self.shared.state.lock().unwrap().progress = Some(progress);
    }

    /// Whether the decoder would take a frame that arrives now at once.
    fn takes_at_once(&self) -> bool {
        let state = self.shared.state.lock().unwrap();
        state.decoder_is_idle && state.work.is_empty()
    }

    /// How long frames have been waiting here without the decoder taking one.
    fn stuck_for(&self, now: std::time::Instant) -> Duration {
        let state = self.shared.state.lock().unwrap();
        let oldest = state.work.iter().find_map(|work| match work {
            VideoWork::Frame(queued) => Some(queued.admitted_at),
            VideoWork::Control(_) => None,
        });
        // A viewer that slept has waited as well, but takes the frame at once.
        oldest.max(state.last_taken).filter(|_| oldest.is_some()).map_or(Duration::ZERO, |since| {
            now.saturating_duration_since(since)
        })
    }

    /// Whatever comes now cannot be decoded, until a key frame does.
    fn awaits_key_frame(&self) -> bool { self.shared.state.lock().unwrap().awaiting_keyframe }

    /// The host's number of the oldest frame that the decoder has not taken yet.
    fn oldest_waiting(&self) -> Option<u64> {
        let state = self.shared.state.lock().unwrap();
        if state.decoder_is_idle && state.frame_count == 1 {
            return None;
        }
        state.work.iter().find_map(|work| match work {
            VideoWork::Frame(queued) => Some(queued.frame.generation),
            VideoWork::Control(_) => None,
        })
    }

    pub(crate) fn close(&self) {
        self.shared.close();
    }
}

impl Drop for VideoMailboxSender {
    fn drop(&mut self) {
        self.shared.close();
    }
}

impl VideoMailboxReceiver {
    fn recv(&self) -> Option<VideoMailboxItem> {
        loop {
            let mut state = self.shared.state.lock().unwrap();
            while state.work.is_empty() && !state.closed {
                state.decoder_is_idle = true;
                state = self.shared.ready.wait(state).unwrap();
            }
            let was_idle = std::mem::take(&mut state.decoder_is_idle);
            if state.closed {
                return None;
            }
            let Some(work) = state.work.pop_front() else {
                continue;
            };
            match work {
                VideoWork::Control(control) => return Some(VideoMailboxItem::Control(control)),
                VideoWork::Frame(frame) => {
                    let Some(frame_count) = state.frame_count.checked_sub(1) else {
                        log::error!("viewer video mailbox frame count invariant failed");
                        drop(state);
                        self.shared.close();
                        return None;
                    };
                    state.frame_count = frame_count;
                    state.last_taken = Some(std::time::Instant::now());
                    if !was_idle {
                        state.tell_progress();
                    }
                    if state.awaiting_keyframe || frame.generation != state.generation {
                        continue;
                    }
                    if !video_frame_is_fresh(frame.received_at, std::time::Instant::now()) {
                        let open = state.invalidate_frames();
                        drop(state);
                        if !open {
                            self.shared.ready.notify_all();
                            return None;
                        }
                        return Some(VideoMailboxItem::RefreshRequired);
                    }
                    return Some(VideoMailboxItem::Frame(frame));
                }
            }
        }
    }

    /// Waits until the window has taken the picture, as `is_taken` tells. A window that is hidden never does, so this returns
    /// false after a while. Whoever ends the session, or wants something else from the decoder, does not wait for that.
    fn wait_for_window(&self, is_taken: impl Fn() -> bool) -> bool {
        const LONGEST: Duration = Duration::from_millis(500);
        const LOOK_EVERY: Duration = Duration::from_millis(4);
        let begun = std::time::Instant::now();
        while !is_taken() {
            if begun.elapsed() > LONGEST {
                return false;
            }
            let state = self.shared.state.lock().unwrap();
            if state.closed || state.work.iter().any(|work| matches!(work, VideoWork::Control(_))) {
                return true;
            }
            drop(self.shared.ready.wait_timeout(state, LOOK_EVERY));
        }
        true
    }

    fn generation_is_current(&self, generation: u64) -> bool {
        let state = self.shared.state.lock().unwrap();
        !state.closed && !state.awaiting_keyframe && state.generation == generation
    }

    fn invalidate_generation(&self, generation: u64) -> bool {
        let mut state = self.shared.state.lock().unwrap();
        if state.closed || state.awaiting_keyframe || state.generation != generation {
            return false;
        }
        let open = state.invalidate_frames();
        drop(state);
        if !open {
            self.shared.ready.notify_all();
        }
        open
    }
}

impl Drop for VideoMailboxReceiver {
    fn drop(&mut self) {
        self.shared.close();
    }
}

const MEDIA_WORKER_REAPER_THREADS: usize = 4;
const MEDIA_WORKER_REAPER_CAPACITY: usize = 256;

struct MediaWorkerJoinRequest {
    workers: Vec<(&'static str, std::thread::JoinHandle<()>)>,
    completed: Option<hbb_common::tokio::sync::oneshot::Sender<()>>,
    on_complete: Option<MediaWorkerCompletion>,
}

enum MediaWorkerCompletion {
    ClientClipboard,
}

lazy_static::lazy_static! {
    static ref MEDIA_WORKER_REAPER: mpsc::SyncSender<MediaWorkerJoinRequest> = {
        let (sender, receiver) = mpsc::sync_channel(MEDIA_WORKER_REAPER_CAPACITY);
        let receiver = Arc::new(Mutex::new(receiver));
        for index in 0..MEDIA_WORKER_REAPER_THREADS {
            let receiver = Arc::clone(&receiver);
            if std::thread::Builder::new()
                .name(format!("rustdesk-media-worker-reaper-{index}"))
                .spawn(move || run_media_worker_reaper(receiver))
                .is_err()
            {
                std::process::abort();
            }
        }
        sender
    };
}

fn run_media_worker_reaper(receiver: Arc<Mutex<mpsc::Receiver<MediaWorkerJoinRequest>>>) {
    loop {
        let request = {
            let receiver = match receiver.lock() {
                Ok(receiver) => receiver,
                Err(_) => {
                    log::error!("media worker reaper queue lock was poisoned");
                    std::process::abort();
                }
            };
            receiver.recv()
        };
        let Ok(request) = request else {
            return;
        };
        for (role, worker) in request.workers {
            if worker.join().is_err() {
                log::error!("{role} worker terminated by panic");
            }
        }
        match request.on_complete {
            Some(MediaWorkerCompletion::ClientClipboard) => {
                #[cfg(not(target_os = "ios"))]
                Client::finish_client_clipboard_worker_transition();
                #[cfg(target_os = "ios")]
                {
                    log::error!("client clipboard completion is unavailable on iOS");
                    std::process::abort();
                }
            }
            None => {}
        }
        if let Some(completed) = request.completed {
            let _ = completed.send(());
        }
    }
}

fn handoff_media_workers(request: MediaWorkerJoinRequest) {
    if MEDIA_WORKER_REAPER.try_send(request).is_err() {
        log::error!("media worker reaper queue exhausted");
        std::process::abort();
    }
}

pub(crate) async fn join_media_workers_off_runtime(
    workers: Vec<(&'static str, std::thread::JoinHandle<()>)>,
) {
    if workers.is_empty() {
        return;
    }
    let (completed, result) = hbb_common::tokio::sync::oneshot::channel();
    handoff_media_workers(MediaWorkerJoinRequest {
        workers,
        completed: Some(completed),
        on_complete: None,
    });
    if result.await.is_err() {
        log::error!("media worker reaper dropped completion authority");
        std::process::abort();
    }
}

pub(crate) fn reap_media_worker(role: &'static str, worker: std::thread::JoinHandle<()>) {
    handoff_media_workers(MediaWorkerJoinRequest {
        workers: vec![(role, worker)],
        completed: None,
        on_complete: None,
    });
}

#[cfg(not(target_os = "ios"))]
fn handoff_client_clipboard_worker(worker: ClientClipboardWorker) {
    handoff_media_workers(MediaWorkerJoinRequest {
        workers: vec![("client clipboard", worker.thread)],
        completed: None,
        on_complete: Some(MediaWorkerCompletion::ClientClipboard),
    });
}

/// How long the end of a session waits for the thread that plays its sound.
const SOUND_END_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(1);

/// How many threads may hang with the sound server after their sessions. Later sessions have no
/// sound then.
const MOST_HANGING_SOUND_THREADS: usize = 8;

/// How many hang now. Whoever changes the state of a `SoundThread` holds this.
static HANGING_SOUND_THREADS: Mutex<usize> = Mutex::new(0);

#[derive(Default)]
struct SoundThread {
    has_ended: AtomicBool,
    is_left: AtomicBool,
}

impl SoundThread {
    fn end(&self) {
        let mut hanging = HANGING_SOUND_THREADS.lock().unwrap();
        self.has_ended.store(true, Ordering::Relaxed);
        *hanging -= usize::from(self.is_left.load(Ordering::Relaxed));
    }

    fn leave(&self) {
        let mut hanging = HANGING_SOUND_THREADS.lock().unwrap();
        if !self.has_ended.load(Ordering::Relaxed) && !self.is_left.swap(true, Ordering::Relaxed) {
            *hanging += 1;
        }
    }
}

/// Owns the thread that plays the sound of a session. It ends soon after its owner. If the sound
/// server hangs, the thread hangs with it, and nobody waits for that.
pub struct OwnedMediaThread {
    sender: Option<AudioMailboxSender>,
    thread: Arc<SoundThread>,
    ended: hbb_common::tokio::sync::oneshot::Receiver<()>,
}

impl OwnedMediaThread {
    fn start(sender: AudioMailboxSender, play: impl FnOnce() + Send + 'static) -> Self {
        struct End(Arc<SoundThread>, #[allow(dead_code)] hbb_common::tokio::sync::oneshot::Sender<()>);
        impl Drop for End {
            fn drop(&mut self) {
                self.0.end();
            }
        }
        let (running, ended) = hbb_common::tokio::sync::oneshot::channel();
        let thread = Arc::<SoundThread>::default();
        let end = End(thread.clone(), running);
        if *HANGING_SOUND_THREADS.lock().unwrap() < MOST_HANGING_SOUND_THREADS {
            let started = std::thread::Builder::new()
                .name("audio decoder".to_owned())
                .spawn(move || {
                    let _end = end;
                    play();
                });
            if let Err(error) = started {
                log::error!("This session has no sound: {error}");
            }
        } else {
            log::error!("This session has no sound, because the sound server does not answer");
        }
        Self {
            sender: Some(sender),
            thread,
            ended,
        }
    }

    pub(crate) fn admit_format(&self, format: AudioFormat) -> AudioFormatAdmission {
        match self.sender.as_ref() {
            Some(sender) => sender.admit_format(format),
            None => AudioFormatAdmission::Closed,
        }
    }

    pub(crate) fn admit_frame(&self, frame: AudioFrame) -> AudioFrameAdmission {
        match self.sender.as_ref() {
            Some(sender) => sender.admit_frame(frame),
            None => AudioFrameAdmission::Closed,
        }
    }

    /// Ends the sound. Returns when the thread has ended, or after a short time.
    pub(crate) async fn stop(&mut self) {
        if self.sender.take().is_none() {
            return;
        }
        if hbb_common::tokio::time::timeout(SOUND_END_TIMEOUT, &mut self.ended)
            .await
            .is_err()
        {
            log::warn!("The sound of a session has not ended yet, because the sound server does not answer");
        }
        self.thread.leave();
    }
}

impl Drop for OwnedMediaThread {
    fn drop(&mut self) {
        drop(self.sender.take());
        self.thread.leave();
    }
}

/// Owns one video mailbox and the only join authority for its decoder worker.
/// Closing the mailbox rejects new work, releases pending frames and controls,
/// and wakes the exact worker before its join is handed off.
pub(crate) struct OwnedVideoThread {
    role: &'static str,
    mailbox: Option<VideoMailboxSender>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl OwnedVideoThread {
    pub(crate) fn new(
        role: &'static str,
        mailbox: VideoMailboxSender,
        thread: std::thread::JoinHandle<()>,
    ) -> Self {
        lazy_static::initialize(&MEDIA_WORKER_REAPER);
        Self {
            role,
            mailbox: Some(mailbox),
            thread: Some(thread),
        }
    }

    pub(crate) fn admit_received_frame(
        &self,
        frame: VideoFrame,
        is_keyframe: bool,
        received_at: std::time::Instant,
    ) -> VideoFrameAdmission {
        match self.mailbox.as_ref() {
            Some(mailbox) => {
                mailbox.admit_received_frame(frame, is_keyframe, received_at)
            }
            None => VideoFrameAdmission::Closed,
        }
    }

    pub(crate) fn begin_refresh(&self) -> bool {
        self.mailbox
            .as_ref()
            .map_or(false, VideoMailboxSender::begin_refresh)
    }

    pub(crate) fn release(&self) -> bool {
        self.mailbox.as_ref().map_or(false, VideoMailboxSender::release)
    }

    pub(crate) fn admit_control(&self, control: VideoControl) -> VideoControlAdmission {
        match self.mailbox.as_ref() {
            Some(mailbox) => mailbox.admit_control(control),
            None => VideoControlAdmission::Closed,
        }
    }

    pub(crate) fn pending_frames(&self) -> Option<usize> {
        self.mailbox
            .as_ref()
            .and_then(VideoMailboxSender::pending_frames)
    }

    pub(crate) fn takes_at_once(&self) -> bool {
        self.mailbox.as_ref().map_or(false, VideoMailboxSender::takes_at_once)
    }

    pub(crate) fn awaits_key_frame(&self) -> bool {
        self.mailbox.as_ref().map_or(true, VideoMailboxSender::awaits_key_frame)
    }

    pub(crate) fn oldest_waiting(&self) -> Option<u64> {
        self.mailbox.as_ref().and_then(VideoMailboxSender::oldest_waiting)
    }

    pub(crate) fn stuck_for(&self, now: std::time::Instant) -> Duration {
        self.mailbox.as_ref().map_or(Duration::ZERO, |mailbox| mailbox.stuck_for(now))
    }

    /// Lets go of a worker that hangs. Whoever waited for its end would hang as well.
    pub(crate) fn abandon(mut self) {
        if let Some((role, _)) = self.close() {
            log::error!("A {role} hangs, and is left alone");
        }
    }

    pub(crate) fn close(&mut self) -> Option<(&'static str, std::thread::JoinHandle<()>)> {
        if let Some(mailbox) = self.mailbox.take() {
            mailbox.close();
        }
        self.thread.take().map(|thread| (self.role, thread))
    }
}

impl Drop for OwnedVideoThread {
    fn drop(&mut self) {
        if let Some((role, worker)) = self.close() {
            reap_media_worker(role, worker);
        }
    }
}

/// Displays begin one after the other. When all of them are chosen at once and there is memory for one, each would take a part
/// of it, and none would be shown.
struct Beginning;

static BEGINS: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

impl Beginning {
    /// `None` if another one does not come to its end. A decoder that hangs must not hold up all displays.
    fn wait() -> Option<Self> {
        const LONGEST: Duration = Duration::from_millis(500);
        let begins = BEGINS.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let (mut begins, _) = BEGINS.1.wait_timeout_while(begins, LONGEST, |begins| *begins).unwrap_or_else(|poisoned| poisoned.into_inner());
        if std::mem::replace(&mut *begins, true) {
            return None;
        }
        Some(Self)
    }
}

impl Drop for Beginning {
    fn drop(&mut self) {
        *BEGINS.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = false;
        BEGINS.1.notify_one();
    }
}

/// The title of a message about a display without a picture. It becomes a line on the display (`MessageBox.display`).
pub(crate) const NO_PICTURE: &str = "No picture";

/// What the thread of a decoder knows of the picture of its display, for the loop of the session.
#[derive(Default)]
pub(crate) struct PictureState {
    /// The display is worth another try when so many bytes are free. Zero: it needs none.
    /// The viewer's loop then asks for a new frame.
    pub(crate) needs: AtomicUsize,
    /// The last frame that came was shown. On a screen that rests this stays true.
    pub(crate) is_fresh: AtomicBool,
    /// When the last one that was shown had been received. What is said of the display later is newer.
    pub(crate) last_shown: Mutex<Option<std::time::Instant>>,
    /// Why this computer cannot show any.
    pub(crate) reason: Mutex<Option<String>>,
}

impl PictureState {
    /// Says that a picture of this size cannot be shown, if that is what `error` means, and frees what it had taken.
    /// The next one would fail in the same way, so the caller does not ask for it.
    fn explain(&self, display: usize, error: &hbb_common::anyhow::Error, handler: &mut VideoHandler) -> bool {
        let display = display + 1;
        let (text, missing) = match error.downcast_ref::<scrap::Error>() {
            // The host sends a key frame by itself when the resolution changes.
            Some(scrap::Error::FrameTooLarge) => {
                (format!("The resolution of display {{{display}}} is too high to be shown. Choose a lower one."), None)
            }
            Some(scrap::Error::NoMemory { missing }) => {
                (format!("There is not enough memory to show display {{{display}}}. Show fewer displays, or choose a lower resolution."), Some(*missing))
            }
            _ => return false,
        };
        log::warn!("{text} {error} {}", if missing.is_some() { scrap::picture_memory::describe() } else { String::new() });
        handler.reset(None);
        // The next display that begins looks at what the system says is free.
        hbb_common::give_back::give_back_to_the_system();
        self.is_fresh.store(false, Ordering::Relaxed);
        *self.reason.lock().unwrap() = Some(text);
        self.needs.store(missing.map_or(0, scrap::picture_memory::need_of), Ordering::Relaxed);
        true
    }

    /// The decoder begins anew. That is no picture yet, so what is known of the last try stays.
    fn begins_anew(&self) { self.is_fresh.store(false, Ordering::Relaxed); }

    /// Returns whether there was none before.
    fn is_shown(&self, received_at: std::time::Instant) -> bool {
        self.needs.store(0, Ordering::Relaxed);
        *self.reason.lock().unwrap() = None;
        *self.last_shown.lock().unwrap() = Some(received_at);
        !self.is_fresh.swap(true, Ordering::Relaxed)
    }

    /// Another picture of this kind would not help.
    fn lacks_codec(&self) {
        const TEXT: &str = "The remote computer is not sending video in a format that this device can decode.";
        self.begins_anew();
        *self.reason.lock().unwrap() = Some(TEXT.to_owned());
    }

    /// Nobody watches the display any more.
    fn is_released(&self) {
        self.begins_anew();
        self.needs.store(0, Ordering::Relaxed);
        *self.reason.lock().unwrap() = None;
    }
}

/// Start video thread.
///
/// # Arguments
///
/// * `waits_for_window` - Whether the decoder waits until a window has taken the last picture. For a host that knows how far the
///   decoder is.
/// * `video_callback` - The callback for video frame. Being called when a video frame is ready. It fails if there is no
///   memory to show it.
pub(crate) fn start_video_thread<F, T>(
    session: Session<T>,
    display: usize,
    video_receiver: VideoMailboxReceiver,
    fps: Arc<RwLock<Option<usize>>>,
    chroma: Arc<RwLock<Option<Chroma>>>,
    picture: Arc<PictureState>,
    waits_for_window: bool,
    video_callback: F,
) -> std::thread::JoinHandle<()>
where
    F: 'static + FnMut(usize, &mut scrap::ImageRgb, *mut c_void, bool) -> scrap::Result<()> + Send,
    T: InvokeUiSession,
{
    let mut video_callback = video_callback;
    let mut last_chroma = None;

    std::thread::spawn(move || {
        let mut video_handler = None;
        let mut recording: Option<recording::RecordingWriter> = None;
        let mut decode_rate = DecodeRate::default();
        let mut decoder_generation = None;
        let mut independent_stage_reported = false;
        let mut window_takes_pictures = true;
        loop {
            if let Some(data) = video_receiver.recv() {
                match data {
                    VideoMailboxItem::RefreshRequired => {
                        decoder_generation = None;
                        if let Err(err) = session.request_key_frame(display) {
                            log::error!(
                                "failed to admit decoder recovery for display {display}: {err}"
                            );
                            break;
                        }
                    }
                    VideoMailboxItem::Frame(queued) => {
                        let dequeued_at = std::time::Instant::now();
                        if queued.is_keyframe {
                            decoder_generation = Some(queued.generation);
                        } else if decoder_generation != Some(queued.generation) {
                            if video_receiver.invalidate_generation(queued.generation) {
                                if let Err(err) = session.request_key_frame(display) {
                                    log::error!(
                                        "failed to admit decoder generation recovery for display {display}: {err}"
                                    );
                                    break;
                                }
                            }
                            decoder_generation = None;
                            continue;
                        }
                        let generation = queued.generation;
                        let received_at = queued.received_at;
                        let admitted_at = queued.admitted_at;
                        let is_keyframe = queued.is_keyframe;
                        let wire_generation = queued.frame.generation;
                        let vf = queued.frame;
                        let display = vf.display as usize;
                        let start = std::time::Instant::now();
                        let format = CodecFormat::from(&vf);
                        let locally_unsupported = {
                            let lc = session.lc.read().unwrap();
                            native_video_format_locally_unsupported(&lc.mark_unsupported, format)
                        };
                        if locally_unsupported {
                            log::warn!(
                                "dropping peer {format:?} video frame; local decoder is marked unsupported"
                            );
                            picture.lacks_codec();
                            continue;
                        }
                        if video_handler.is_none() {
                            video_handler = Some(VideoHandler::new(format, display));
                        }
                        if let Some(handler) = video_handler.as_mut() {
                            let mut pixelbuffer = true;
                            let mut tmp_chroma = None;
                            let format_changed = handler.decoder.format() != format;
                            let begins = if picture.is_fresh.load(Ordering::Relaxed) { None } else { Beginning::wait() };
                            let decoded = handler.handle_frame(&vf, &mut pixelbuffer, &mut tmp_chroma);
                            if !video_receiver.generation_is_current(generation) {
                                handler.reset(None);
                                decoder_generation = None;
                                picture.begins_anew();
                                continue;
                            }
                            match decoded {
                                Ok(rendered) => {
                                    let decoded_at = std::time::Instant::now();
                                    if !video_receiver.generation_is_current(generation) {
                                        continue;
                                    }
                                    if let (Some(writer), Some(frame)) = (recording.as_mut(), &vf.union) {
                                        let (width, height) = if pixelbuffer {
                                            (handler.rgb.w, handler.rgb.h)
                                        } else {
                                            (handler.texture.w, handler.texture.h)
                                        };
                                        if width > 0 && height > 0 && !writer.write(frame, width, height) {
                                            drop(recording.take());
                                        }
                                    }
                                    if rendered {
                                        if is_keyframe && !independent_stage_reported {
                                            independent_stage_reported = true;
                                            let wall_ms = std::time::SystemTime::now()
                                                .duration_since(std::time::UNIX_EPOCH)
                                                .unwrap_or_default()
                                                .as_millis();
                                            let receive_to_admit_us = admitted_at
                                                .checked_duration_since(received_at)
                                                .unwrap_or_default()
                                                .as_micros();
                                            let admit_to_dequeue_us = dequeued_at
                                                .checked_duration_since(admitted_at)
                                                .unwrap_or_default()
                                                .as_micros();
                                            let decode_us = decoded_at
                                                .checked_duration_since(start)
                                                .unwrap_or_default()
                                                .as_micros();
                                            log::info!(
                                                "RUSTDESK_PRESENTATION_STAGE stage=viewer-independent-decoded display={display} wire_generation={wire_generation} mailbox_generation={generation} wall_ms={wall_ms} receive_to_admit_us={receive_to_admit_us} admit_to_dequeue_us={admit_to_dequeue_us} decode_us={decode_us}"
                                            );
                                        }
                                        let window_draws = || !session.ui_handler.picture_waits(display);
                                        window_takes_pictures |= window_draws();
                                        if let Err(error) = video_callback(
                                            display,
                                            &mut handler.rgb,
                                            handler.texture.texture,
                                            pixelbuffer,
                                        ) {
                                            picture.explain(display, &error.into(), handler);
                                            video_receiver.invalidate_generation(generation);
                                            decoder_generation = None;
                                            continue;
                                        }
                                        if picture.is_shown(received_at) {
                                            session.ui_handler.picture_note(display, None);
                                        }
                                        drop(begins);

                                        // chroma
                                        if tmp_chroma.is_some() && last_chroma != tmp_chroma {
                                            last_chroma = tmp_chroma;
                                            *chroma.write().unwrap() = tmp_chroma;
                                        }

                                        // fps calculation
                                        let decoded_in = start.elapsed();
                                        if format_changed {
                                            decode_rate = DecodeRate::default();
                                        }
                                        if let Some(rate) =
                                            decode_rate.add(decoded_in, std::time::Instant::now())
                                        {
                                            *fps.write().unwrap() = Some(rate);
                                        }

                                        // Decoding what no window would show only takes the time that a slow computer
                                        // needs for drawing.
                                        if waits_for_window && window_takes_pictures {
                                            window_takes_pictures = video_receiver.wait_for_window(window_draws);
                                        }
                                    }
                                }
                                Err(e) => {
                                    log::error!("handle video frame error, {}", e);
                                    picture.begins_anew();
                                    if picture.explain(display, &e, handler) {
                                        video_receiver.invalidate_generation(generation);
                                    } else if video_receiver.invalidate_generation(generation) {
                                        if let Err(err) = session.request_key_frame(display) {
                                            log::error!(
                                                "failed to admit decoder-error recovery for display {display}: {err}"
                                            );
                                            break;
                                        }
                                    }
                                    decoder_generation = None;
                                }
                            }
                        }

                        // check invalid decoders
                        let mut should_update_supported = false;
                        if let Some(handler) = video_handler.as_mut() {
                            if !handler.decoder.valid() {
                                let mut lc = session.lc.write().unwrap();
                                let format = handler.decoder.format();
                                if !lc.mark_unsupported.contains(&format) {
                                    lc.mark_unsupported.push(format);
                                    should_update_supported = true;
                                    log::info!("mark {format:?} decoder as unsupported, all unsupported:{:?}", lc.mark_unsupported);
                                }
                            }
                        }
                        if should_update_supported {
                            session.send(Data::Message(
                                session.lc.read().unwrap().update_supported_decodings(),
                            ));
                        }
                    }
                    VideoMailboxItem::Control(control @ (VideoControl::Reset | VideoControl::Release)) => {
                        decoder_generation = None;
                        picture.begins_anew();
                        if let Some(handler) = video_handler.as_mut() {
                            handler.reset(None);
                        }
                        if matches!(control, VideoControl::Release) {
                            picture.is_released();
                            hbb_common::give_back::give_back_to_the_system();
                        }
                    }
                    VideoMailboxItem::Control(VideoControl::RecordScreen(next)) => {
                        drop(recording.take());
                        recording = next;
                    }
                }
            } else {
                break;
            }
        }
        drop(video_handler.take());
        hbb_common::give_back::give_back_to_the_system();
        log::info!("Video decoder loop exits");
    })
}

/// Start the thread that plays the sound of one session.
pub fn start_audio_thread() -> OwnedMediaThread {
    let (audio_sender, audio_receiver) = audio_mailbox();
    OwnedMediaThread::start(audio_sender, move || {
        let mut audio_handler = AudioHandler::default();
        while let Some(data) = audio_receiver.recv() {
            match data {
                AudioMailboxItem::Frame(frame) => {
                    audio_handler.handle_frame(frame);
                }
                AudioMailboxItem::Format(format) => {
                    log::debug!(
                        "received audio format, sample rate={}",
                        format.sample_rate
                    );
                    audio_handler.handle_format(format);
                }
            }
            if audio_handler.audio_failed {
                break;
            }
        }
        log::info!("Audio decoder loop exits");
    })
}

/// How many frames per second the decoder could do, measured over the last few frames.
#[derive(Default)]
struct DecodeRate {
    skipped: usize,
    frames: usize,
    busy: Duration,
    since: Option<std::time::Instant>,
}

impl DecodeRate {
    /// The first frames of a decoder are slow, which says nothing about the next ones.
    const SKIPPED_FRAMES: usize = 3;
    const FRAMES: usize = 10;
    /// The host may be sending only one frame per second because an earlier rate was low. The rate
    /// must then not wait for many frames before it can rise again.
    const LONGEST: Duration = Duration::from_secs(1);

    /// Returns a new rate when there is one.
    fn add(&mut self, decoded_in: Duration, now: std::time::Instant) -> Option<usize> {
        if self.skipped < Self::SKIPPED_FRAMES {
            self.skipped += 1;
            self.since = Some(now);
            return None;
        }
        self.frames += 1;
        self.busy += decoded_in;
        let elapsed = now.saturating_duration_since(*self.since.get_or_insert(now));
        if self.frames < Self::FRAMES && elapsed < Self::LONGEST {
            return None;
        }
        let rate = self.frames as f64 / self.busy.as_secs_f64().max(0.001);
        self.frames = 0;
        self.busy = Duration::ZERO;
        self.since = Some(now);
        Some(rate as usize)
    }
}

/// Handle latency test.
///
/// # Arguments
///
/// * `t` - The latency test message.
/// * `peer` - The peer.
pub async fn handle_test_delay(t: TestDelay, peer: &mut Stream) {
    if !t.from_client {
        let mut msg_out = Message::new();
        msg_out.set_test_delay(t);
        allow_err!(peer.send(&msg_out).await);
    }
}

/// Whether is track pad scrolling.
#[inline]
#[cfg(all(target_os = "macos", not(feature = "flutter")))]
fn check_scroll_on_mac(mask: i32, x: i32, y: i32) -> bool {
    // flutter version we set mask type bit to 4 when track pad scrolling.
    if mask & 7 == crate::input::MOUSE_TYPE_TRACKPAD {
        return true;
    }
    if mask & 3 != crate::input::MOUSE_TYPE_WHEEL {
        return false;
    }
    let btn = mask >> 3;
    if y == -1 {
        btn != 0xff88 && btn != -0x780000
    } else if y == 1 {
        btn != 0x78 && btn != 0x780000
    } else if x != 0 {
        // No mouse support horizontal scrolling.
        true
    } else {
        false
    }
}

/// Send mouse data.
///
/// # Arguments
///
/// * `mask` - Mouse event.
///     * mask = buttons << 3 | type
///     * type, 1: down, 2: up, 3: wheel, 4: trackpad
///     * buttons, 1: left, 2: right, 4: middle
/// * `x` - X coordinate.
/// * `y` - Y coordinate.
/// * `alt` - Whether the alt key is pressed.
/// * `ctrl` - Whether the ctrl key is pressed.
/// * `shift` - Whether the shift key is pressed.
/// * `command` - Whether the command key is pressed.
/// * `interface` - The interface for sending data.
#[inline]
pub fn send_mouse(
    mask: i32,
    x: i32,
    y: i32,
    alt: bool,
    ctrl: bool,
    shift: bool,
    command: bool,
    interface: &impl Interface,
) {
    interface.send(Data::Message(new_mouse_message(
        mask, x, y, alt, ctrl, shift, command, interface,
    )));
}

fn new_mouse_message(
    mask: i32,
    x: i32,
    y: i32,
    alt: bool,
    ctrl: bool,
    shift: bool,
    command: bool,
    interface: &impl Interface,
) -> Message {
    let mut mouse_event = MouseEvent {
        mask,
        x,
        y,
        ..Default::default()
    };
    if alt {
        mouse_event.modifiers.push(ControlKey::Alt.into());
    }
    if shift {
        mouse_event.modifiers.push(ControlKey::Shift.into());
    }
    if ctrl {
        mouse_event.modifiers.push(ControlKey::Control.into());
    }
    if command {
        mouse_event.modifiers.push(ControlKey::Meta.into());
    }
    #[cfg(all(target_os = "macos", not(feature = "flutter")))]
    if check_scroll_on_mac(mask, x, y) {
        let factor = 3;
        mouse_event.mask = crate::input::MOUSE_TYPE_TRACKPAD;
        mouse_event.x *= factor;
        mouse_event.y *= factor;
    }
    interface.swap_modifier_mouse(&mut mouse_event);
    let mut msg_out = Message::new();
    msg_out.set_mouse_event(mouse_event);
    msg_out
}

#[inline]
pub fn send_pointer_device_event(
    mut evt: PointerDeviceEvent,
    alt: bool,
    ctrl: bool,
    shift: bool,
    command: bool,
    interface: &impl Interface,
) {
    let mut msg_out = Message::new();
    if alt {
        evt.modifiers.push(ControlKey::Alt.into());
    }
    if shift {
        evt.modifiers.push(ControlKey::Shift.into());
    }
    if ctrl {
        evt.modifiers.push(ControlKey::Control.into());
    }
    if command {
        evt.modifiers.push(ControlKey::Meta.into());
    }
    msg_out.set_pointer_device_event(evt);
    interface.send(Data::Message(msg_out));
}

fn send_os_password_input(sender: &ViewerCommandSender, message: Message) -> bool {
    if sender.send(Data::Message(message)).is_ok() {
        true
    } else {
        log::debug!("stopped OS-password input because its connection round retired");
        false
    }
}

struct OsPasswordActivationSequence {
    release_left: Message,
    origin: Message,
    diagonal: Message,
    click_down: Message,
    click_up: Message,
}

pub(crate) struct InputOsPasswordSequence {
    activation: Option<OsPasswordActivationSequence>,
    password: Option<(Message, Message)>,
}

/// Prepare every message synchronously while the admitting Remote is current. The delayed task
/// receives no Session clone or other capability that can resolve a replacement round's sender.
pub(crate) fn prepare_input_os_password_sequence(
    p: String,
    activate: bool,
    interface: &impl Interface,
) -> InputOsPasswordSequence {
    let input_password = !p.is_empty();
    let activation = activate.then(|| {
        let left_down = MOUSE_BUTTON_LEFT << 3 | MOUSE_TYPE_DOWN;
        let left_up = MOUSE_BUTTON_LEFT << 3 | MOUSE_TYPE_UP;
        let right_down = MOUSE_BUTTON_RIGHT << 3 | MOUSE_TYPE_DOWN;
        let right_up = MOUSE_BUTTON_RIGHT << 3 | MOUSE_TYPE_UP;
        let (click_down, click_up) = if input_password {
            (left_down, left_up)
        } else {
            (right_down, right_up)
        };
        OsPasswordActivationSequence {
            release_left: new_mouse_message(left_up, 0, 0, false, false, false, false, interface),
            origin: new_mouse_message(0, 0, 0, false, false, false, false, interface),
            diagonal: new_mouse_message(0, 3, 3, false, false, false, false, interface),
            click_down: new_mouse_message(click_down, 0, 0, false, false, false, false, interface),
            click_up: new_mouse_message(click_up, 0, 0, false, false, false, false, interface),
        }
    });
    let password = input_password.then(|| {
        let mut key_event = KeyEvent::new();
        key_event.mode = KeyboardMode::Legacy.into();
        key_event.press = true;
        key_event.set_seq(p);
        let mut password = Message::new();
        password.set_key_event(key_event.clone());
        key_event.set_control_key(ControlKey::Return);
        let mut enter = Message::new();
        enter.set_key_event(key_event);
        (password, enter)
    });
    InputOsPasswordSequence {
        activation,
        password,
    }
}

/// Activate the remote OS through one exact outgoing connection round.
async fn activate_os(sequence: OsPasswordActivationSequence, sender: &ViewerCommandSender) -> bool {
    if !send_os_password_input(sender, sequence.release_left) {
        return false;
    }
    hbb_common::tokio::time::sleep(Duration::from_millis(50)).await;
    if !send_os_password_input(sender, sequence.origin) {
        return false;
    }
    hbb_common::tokio::time::sleep(Duration::from_millis(50)).await;
    if !send_os_password_input(sender, sequence.diagonal) {
        return false;
    }
    hbb_common::tokio::time::sleep(Duration::from_millis(50)).await;
    if !send_os_password_input(sender, sequence.click_down) {
        return false;
    }
    send_os_password_input(sender, sequence.click_up)
}

/// Run one OS-password input sequence against the sender captured from the exact
/// outgoing connection round that admitted it.
pub(crate) async fn run_input_os_password_sequence(
    sequence: InputOsPasswordSequence,
    sender: ViewerCommandSender,
) {
    if let Some(activation) = sequence.activation {
        // Click event is used to bring up the password input box.
        if !activate_os(activation, &sender).await {
            return;
        }
        hbb_common::tokio::time::sleep(Duration::from_millis(1200)).await;
    }
    let Some((password, enter)) = sequence.password else {
        return;
    };
    if !send_os_password_input(&sender, password) {
        return;
    }
    if !send_os_password_input(&sender, enter) {
        return;
    }
}

#[derive(Copy, Clone)]
struct LoginErrorMsgBox {
    msgtype: &'static str,
    title: &'static str,
    text: &'static str,
    link: &'static str,
    try_again: bool,
}

lazy_static::lazy_static! {
    static ref LOGIN_ERROR_MAP: Arc<HashMap<&'static str, LoginErrorMsgBox>> = {
        let map = HashMap::from([(LOGIN_SCREEN_WAYLAND, LoginErrorMsgBox{
            msgtype: "error",
            title: "Login Error",
            text: "Login screen using Wayland is not supported",
            link: "",
            try_again: true,
        }), (LOGIN_MSG_DESKTOP_SESSION_NOT_READY, LoginErrorMsgBox{
            msgtype: "session-login",
            title: "",
            text: "",
            link: "",
            try_again: true,
        }), (LOGIN_MSG_DESKTOP_XSESSION_FAILED, LoginErrorMsgBox{
            msgtype: "session-re-login",
            title: "",
            text: "",
            link: "",
            try_again: true,
        }), (LOGIN_MSG_DESKTOP_SESSION_ANOTHER_USER, LoginErrorMsgBox{
            msgtype: "info-nocancel",
            title: "another_user_login_title_tip",
            text: "another_user_login_text_tip",
            link: "",
            try_again: false,
        }), (LOGIN_MSG_DESKTOP_XORG_NOT_FOUND, LoginErrorMsgBox{
            msgtype: "info-nocancel",
            title: "xorg_not_found_title_tip",
            text: "xorg_not_found_text_tip",
            link: "",
            try_again: true,
        }), (LOGIN_MSG_DESKTOP_NO_DESKTOP, LoginErrorMsgBox{
            msgtype: "info-nocancel",
            title: "no_desktop_title_tip",
            text: "no_desktop_text_tip",
            link: "",
            try_again: true,
        }), (LOGIN_MSG_DESKTOP_SESSION_NOT_READY_PASSWORD_EMPTY, LoginErrorMsgBox{
            msgtype: "session-login-password",
            title: "",
            text: "",
            link: "",
            try_again: true,
        }), (LOGIN_MSG_DESKTOP_SESSION_NOT_READY_PASSWORD_WRONG, LoginErrorMsgBox{
            msgtype: "session-login-re-password",
            title: "",
            text: "",
            link: "",
            try_again: true,
        })]);
        Arc::new(map)
    };
}

/// Handle login error.
/// Return true if the password is wrong, return false if there's an actual error.
pub fn handle_login_error(err: &str, interface: &impl Interface) -> bool {
    // R-A1/R-S18: CPace at keying is the SOLE authenticator, so the responder never sends a
    // password-empty/password-wrong/2FA login-error to re-prompt over an already-keyed stream
    // (the `input-password`/`re-input-password`/`input-2fa` re-prompt dialogs and the 2FA cluster
    // are excised). A pre-keying credential/pin problem surfaces earlier via
    // on_establish_connection_error (`connect-password-prompt` / `host-*-prompt`), not here.
    if LOGIN_ERROR_MAP.contains_key(err) {
        if let Some(msgbox_info) = LOGIN_ERROR_MAP.get(err) {
            interface.msgbox(
                msgbox_info.msgtype,
                msgbox_info.title,
                msgbox_info.text,
                msgbox_info.link,
            );
            msgbox_info.try_again
        } else {
            // unreachable!
            false
        }
    } else if err.starts_with("No permission of") {
        // R-G6: the login was right, but the peer does not offer this kind of session, for example
        // because a stock peer has it switched off. The title says so instead of "Login Error", and
        // the body is the reason that the peer gave.
        interface.msgbox("error", "Not available on the remote device", err, "");
        false
    } else {
        if err.contains(SCRAP_X11_REQUIRED) {
            interface.msgbox("error", "Login Error", err, SCRAP_X11_REF_URL);
        } else {
            interface.msgbox("error", "Login Error", err, "");
        }
        false
    }
}

/// Send login message to peer.
///
/// # Arguments
///
/// * `lc` - Login config.
/// * `peer` - [`Stream`] for communicating with peer.
async fn send_login(
    lc: Arc<RwLock<LoginConfigHandler>>,
    port_forward_target: Option<&PortForwardTarget>,
    peer: &mut Stream,
) -> ResultType<()> {
    let msg_out = lc.read().unwrap().create_login_msg(port_forward_target)?;
    peer.send(&msg_out).await
}

/// Handle login request made from ui.
///
/// # Arguments
///
/// * `lc` - Login config.
/// * `password` - Password.
/// * `remember` - Whether to remember password.
/// * `peer` - [`Stream`] for communicating with peer.
pub async fn handle_login_from_ui(
    lc: Arc<RwLock<LoginConfigHandler>>,
    password: String,
    remember: bool,
    peer: &mut Stream,
) {
    // R-T15c: CPace (at keying) is the SOLE authenticator -- no salted-hash is computed or sent. A
    // non-empty UI password is captured as the R-S16 viewer twin and `remember` recorded; the login
    // itself carries no wire password, since the keyed session is already authenticated -- mirroring
    // the proactive login in Client::start. The peer-info save path persists only the derived PRS.
    if !password.is_empty() {
        // R-S9/R-P1: stage the DERIVED Argon2id PRS (over the password alone, fixed salt), NEVER the
        // plaintext, so the persisted twin is the memory-hard hash, not the reusable password
        // (Appendix C #14). Mirrors key_initiator's connect-time derivation. If derivation fails
        // (a password empty after NFC normalization), stage NOTHING rather than fall back to plaintext
        // (fail-closed) -- the credential is simply not remembered and the next connect prompts for it.
        let prs = hbb_common::config::derive_cpace_prs(&password).unwrap_or_default();
        let mut w = lc.write().unwrap();
        w.password_prs = prs.into_bytes();
        w.remember = remember;
    }
    if let Err(err) = send_login(lc.clone(), None, peer).await {
        log::error!("failed to send login message: {}", err);
    }
}

/// Interface for client to send data and commands.
#[async_trait]
pub trait Interface: Send + Sync + Clone + 'static + Sized {
    /// Send message data to remote peer.
    fn send(&self, data: Data);
    /// Admit one command to the exact current viewer round and expose rejection to callers whose
    /// own operation would otherwise wait for a peer response that can never arrive.
    fn try_send(&self, data: Data) -> ResultType<()>;
    /// Revoke generic reconnect authority before publishing a credential-replacement prompt.
    /// Implementations without reconnectable UI state must still make that absence explicit.
    fn require_credential_replacement(&self) -> Option<u64>;
    fn msgbox(&self, msgtype: &str, title: &str, text: &str, link: &str);
    /// The connection ended or did not begin. If that `passes`, the window tries again by itself.
    fn connection_error(&self, text: &str, passes: bool) {
        let _ = passes;
        self.msgbox("error", "Connection Error", text, "");
    }
    fn connect_password_prompt(&self, text: &str, prompt_round: u64) {
        let _ = prompt_round;
        self.msgbox("connect-password-prompt", "Password Required", text, "");
    }
    fn handle_login_error(&self, err: &str) -> bool;
    fn handle_peer_info(&self, pi: PeerInfo);
    fn set_multiple_windows_session(&self, sessions: Vec<WindowsSession>);
    fn on_error(&self, err: &str) {
        self.msgbox("error", "Error", err, "");
    }
    async fn handle_login_from_ui(&self, password: String, remember: bool, peer: &mut Stream);
    async fn handle_test_delay(&self, t: TestDelay, peer: &mut Stream);

    fn get_lch(&self) -> Arc<RwLock<LoginConfigHandler>>;

    fn get_id(&self) -> String {
        self.get_lch().read().unwrap().id.clone()
    }

    /// R-S16: the connect-time password the operator supplied (a URI `--password`, an
    /// address-book / saved-peer card, the pre-keying connect dialog) — a SOURCE of the CPace
    /// PRS for a peer not yet remembered, available BEFORE keying. Reads the lch's
    /// `connect_password` (set by the pre-keying dialog before a reconnect); the GUI `Session`
    /// also folds in its construction-time `password` field. (The post-`Hash` prompt is too
    /// late to feed the handshake, so this is how a first connect provides the PRS.)
    fn get_connect_password(&self) -> String {
        self.get_lch().read().unwrap().connect_password.clone()
    }

    fn swap_modifier_mouse(&self, _msg: &mut hbb_common::protos::message::MouseEvent) {}

    fn on_establish_connection_error(
        &self,
        error: &hbb_common::anyhow::Error,
        credential_prompt_round: Option<u64>,
    ) {
        let text = error.to_string();
        let passes = connection_error_passes(error);
        let presentation = classify_connection_error(error);
        // R-S13/A3 / R-P14c: absent local credential material, a typed CPace
        // key-confirmation mismatch, or the exact initiator WAIT_4 ambiguity authorizes deliberate
        // credential replacement. Earlier I/O, derivation, protocol, and PAKE-processing failures
        // close the exact attempt without turning attacker-controlled failure text into a password
        // prompt. The reconnect feeds the replacement credential through `get_connect_password` ->
        // `key_initiator`; it does not delete a remembered credential or retry automatically.
        if cfg!(feature = "flutter")
            && presentation == ConnectionErrorPresentation::CredentialPrompt
        {
            if let Some(prompt_round) = credential_prompt_round {
                self.connect_password_prompt(&text, prompt_round);
            } else {
                log::error!(
                    "credential replacement was requested without exact prompt authority"
                );
                self.connection_error(&text, false);
            }
            return;
        }
        // R-G6/R-SV4: a direct connection that fails is TERMINAL — there is no relay to
        // fall back to (the rendezvous/relay path is excised, R-SV4/R-D4). The inherited
        // relay-hint advice (the "/r" suffix, the "Always connect via relay" peer option)
        // is removed as dead and misdirecting: an unreachable peer means the address is
        // wrong or :21118 is not port-forwarded, never "retry via relay".
        let errno = errno::errno().0;
        log::error!("Connection closed: {error:?} ({errno})");
        // R-G6: a direct connect that fails is TERMINAL (no relay fallback). If the host was simply
        // unreachable, replace the raw "Failed to connect …" with the actionable guidance the spec
        // mandates — check the address and that the port is open/forwarded — instead of a bare error.
        if presentation == ConnectionErrorPresentation::DirectUnreachable {
            self.connection_error("direct_unreachable_tip", passes);
        } else {
            self.connection_error(&text, passes);
        }
    }

    /// Establishment paths without a connection-round owner must revoke reconnect authority
    /// before the shared presentation code publishes a credential prompt. Round-owned viewer
    /// paths perform the same transition atomically with their exact-round admission instead.
    ///
    /// Returns whether the window asks for the password now. Another message would close that question.
    fn on_unowned_establish_connection_error(&self, error: &hbb_common::anyhow::Error) -> bool {
        let credential_prompt_round =
            (classify_connection_error(error) == ConnectionErrorPresentation::CredentialPrompt)
                .then(|| self.require_credential_replacement())
                .flatten();
        self.on_establish_connection_error(error, credential_prompt_round);
        cfg!(feature = "flutter") && credential_prompt_round.is_some()
    }
}

/// Data used by the client interface.
const DISPLAY_SELECTION_MAX_REFRESH_TARGETS: usize = MAX_PEER_VIDEO_DISPLAYS;
const DISPLAY_SELECTION_MAX_DIMENSION: i32 = 16_384;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum DisplaySelectionRefresh {
    All,
    Displays(Box<[usize]>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct DisplaySelectionSwitch {
    display: i32,
    width: i32,
    height: i32,
}

impl DisplaySelectionSwitch {
    pub(crate) fn new(display: i32, width: i32, height: i32) -> Self {
        Self {
            display,
            width,
            height,
        }
    }

    pub(crate) fn display(self) -> i32 {
        self.display
    }
}

#[derive(Clone)]
pub struct DisplaySelectionCommand {
    switch_display: Option<DisplaySelectionSwitch>,
    capture_set: Box<[i32]>,
    refresh: Option<DisplaySelectionRefresh>,
}

impl DisplaySelectionCommand {
    pub(crate) fn selection(
        switch_display: Option<DisplaySelectionSwitch>,
        capture_set: Vec<i32>,
        refresh: DisplaySelectionRefresh,
    ) -> ResultType<Self> {
        Self::validated(switch_display, capture_set, Some(refresh))
    }

    /// One display instead of all others, in the resolution that it has.
    fn only(display: i32) -> ResultType<Self> {
        let refresh = DisplaySelectionRefresh::Displays([usize::try_from(display)?].into());
        Self::selection(Some(DisplaySelectionSwitch::new(display, 0, 0)), vec![display], refresh)
    }

    pub(crate) fn capture_set(capture_set: Vec<i32>) -> ResultType<Self> {
        Self::validated(None, capture_set, None)
    }

    fn validated(
        switch_display: Option<DisplaySelectionSwitch>,
        capture_set: Vec<i32>,
        refresh: Option<DisplaySelectionRefresh>,
    ) -> ResultType<Self> {
        if capture_set.is_empty() {
            bail!("display selection capture set is empty");
        }
        if capture_set.len() > MAX_PEER_VIDEO_DISPLAYS {
            bail!("display selection capture set exceeds the peer display cap");
        }
        let mut capture_seen = HashSet::with_capacity(capture_set.len());
        for display in &capture_set {
            let display_index = usize::try_from(*display).map_err(|_| {
                hbb_common::anyhow::anyhow!("display selection capture index is negative")
            })?;
            if display_index >= MAX_PEER_VIDEO_DISPLAYS {
                bail!("display selection capture index exceeds the peer display cap");
            }
            if !capture_seen.insert(display_index) {
                bail!("display selection capture set contains a duplicate");
            }
        }

        if let Some(switch) = switch_display.as_ref() {
            let display_index = usize::try_from(switch.display).map_err(|_| {
                hbb_common::anyhow::anyhow!("display selection switch index is negative")
            })?;
            if display_index >= MAX_PEER_VIDEO_DISPLAYS {
                bail!("display selection switch index exceeds the peer display cap");
            }
            if !capture_seen.contains(&display_index) {
                bail!("display selection switch index is absent from its capture set");
            }
            if switch.width < 0
                || switch.height < 0
                || switch.width > DISPLAY_SELECTION_MAX_DIMENSION
                || switch.height > DISPLAY_SELECTION_MAX_DIMENSION
                || (switch.width == 0) != (switch.height == 0)
            {
                bail!("display selection switch resolution is invalid");
            }
        }

        let refresh = match refresh {
            Some(DisplaySelectionRefresh::All) => Some(DisplaySelectionRefresh::All),
            Some(DisplaySelectionRefresh::Displays(displays)) => {
                if displays.is_empty() {
                    bail!("display selection exact refresh set is empty");
                }
                if displays.len() > DISPLAY_SELECTION_MAX_REFRESH_TARGETS {
                    bail!("display selection has too many refresh targets");
                }
                let mut refresh_seen = HashSet::with_capacity(displays.len());
                for display in displays.iter() {
                    if *display >= MAX_PEER_VIDEO_DISPLAYS {
                        bail!("display selection refresh index exceeds the peer display cap");
                    }
                    if !capture_seen.contains(display) {
                        bail!("display selection refresh index is absent from its capture set");
                    }
                    if !refresh_seen.insert(*display) {
                        bail!("display selection refresh set contains a duplicate");
                    }
                }
                Some(DisplaySelectionRefresh::Displays(displays))
            }
            None => None,
        };

        Ok(Self {
            switch_display,
            capture_set: capture_set.into_boxed_slice(),
            refresh,
        })
    }

    fn switch_message(switch: DisplaySelectionSwitch) -> Message {
        let mut misc = Misc::new();
        misc.set_switch_display(SwitchDisplay {
            display: switch.display,
            width: switch.width,
            height: switch.height,
            ..Default::default()
        });
        let mut message = Message::new();
        message.set_misc(misc);
        message
    }

    fn capture_message(capture_set: &[i32]) -> Message {
        Self::displays_message(CaptureDisplays { set: capture_set.to_vec(), ..Default::default() })
    }

    /// The host sends no pictures of these displays any more. An empty set would not say that. A host up to 1.4.7-hardened.6 leaves
    /// out all others instead, so it goes on sending these.
    pub(crate) fn no_capture_message(displays: &[i32]) -> Message {
        Self::displays_message(CaptureDisplays { sub: displays.to_vec(), ..Default::default() })
    }

    fn displays_message(displays: CaptureDisplays) -> Message {
        let mut misc = Misc::new();
        misc.set_capture_displays(displays);
        let mut message = Message::new();
        message.set_misc(misc);
        message
    }

    fn payload_bytes(&self) -> Option<usize> {
        let capture_storage = self
            .capture_set
            .len()
            .checked_mul(std::mem::size_of::<i32>())?;
        let refresh_storage = match self.refresh.as_ref() {
            Some(DisplaySelectionRefresh::Displays(displays)) => {
                displays.len().checked_mul(std::mem::size_of::<usize>())?
            }
            Some(DisplaySelectionRefresh::All) | None => 0,
        };
        let mut total = capture_storage.checked_add(refresh_storage)?;
        if let Some(switch) = self.switch_display.as_ref() {
            total = total
                .checked_add(usize::try_from(Self::switch_message(*switch).compute_size()).ok()?)?;
        }
        total = total.checked_add(
            usize::try_from(Self::capture_message(&self.capture_set).compute_size()).ok()?,
        )?;
        match self.refresh.as_ref() {
            Some(DisplaySelectionRefresh::All) => total
                .checked_add(usize::try_from(LoginConfigHandler::refresh().compute_size()).ok()?),
            Some(DisplaySelectionRefresh::Displays(displays)) => {
                displays.iter().try_fold(total, |total, display| {
                    total.checked_add(
                        usize::try_from(
                            LoginConfigHandler::refresh_display(*display).compute_size(),
                        )
                        .ok()?,
                    )
                })
            }
            None => Some(total),
        }
    }

    pub(crate) fn into_parts(
        self,
    ) -> (
        Option<DisplaySelectionSwitch>,
        Box<[i32]>,
        Option<DisplaySelectionRefresh>,
    ) {
        (self.switch_display, self.capture_set, self.refresh)
    }
}

pub enum Data {
    Close,
    Login((String, bool)),
    InputOsPassword {
        password: String,
        activate: bool,
    },
    Message(Message),
    FileMessage(Message),
    SendFiles((i32, JobType, String, String, i32, bool, bool)),
    RemoveDirAll((i32, String, bool, bool)),
    ConfirmDeleteFiles((i32, i32)),
    SetNoConfirm(i32),
    RemoveDir((i32, String)),
    RemoveFile((i32, String, i32, bool)),
    CreateDir((i32, String, bool)),
    CancelJob(i32),
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    SavedPortForward(SavedPortForwardRequest),
    #[cfg(all(target_os = "windows", not(feature = "flutter")))]
    ToggleClipboardFile,
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    RequestRdpLaunch(RdpLaunchCommand),
    SetConfirmOverrideFile((i32, i32, bool, bool, bool)),
    AddJob((i32, JobType, String, String, i32, bool, bool)),
    ResumeJob((i32, bool)),
    RecordScreen(bool),
    // R-S18 / R-X9: ElevateDirect (peer-triggered UAC) + ElevateWithLogon (peer OS creds -> CreateProcessWithLogonW) excised.
    NewVoiceCall,
    CloseVoiceCall,
    ResetDecoder(Option<usize>),
    DisplaySelection(DisplaySelectionCommand),
    /// Nobody sees the pictures now, or somebody does again (`Session::pictures_unseen`).
    PicturesSeen,
    KeyboardInput(KeyboardInputCommand),
    /// The clip in `ViewerCommandControl` is ready.
    LargeClip,
    /// The user is in this session, so the peer should have what was copied on another one.
    OfferClip,
    RenameFile((i32, String, String, bool)),
    TakeScreenshot((i32, String)),
}

#[derive(Clone)]
pub struct KeyboardInputCommand {
    events: Box<[KeyEvent]>,
}

impl KeyboardInputCommand {
    /// While the computer `is_away`, only the keys that were let go are sent.
    pub(crate) async fn send_to_peer(self, peer: &mut Stream, is_away: bool) -> ResultType<()> {
        for event in self.events.into_vec() {
            let mut message = Message::new();
            message.set_key_event(event);
            if !is_away || !silence::is_new_input(&message) {
                peer.send(&message).await?;
            }
        }
        Ok(())
    }

    pub(crate) fn new(events: Vec<KeyEvent>) -> ResultType<Self> {
        if events.is_empty() || events.len() > 128 {
            bail!("Invalid keyboard command event count");
        }
        Ok(Self { events: events.into_boxed_slice() })
    }

    pub(crate) fn into_events(self) -> Vec<KeyEvent> {
        self.events.into_vec()
    }

    fn payload_bytes(&self) -> Option<usize> {
        self.events.iter().try_fold(0usize, |bytes, event| {
            bytes.checked_add(usize::try_from(event.compute_size()).ok()?)
                ?.checked_add(std::mem::size_of::<KeyEvent>())
        })
    }
}

// One outgoing connection round owns this local command plane. A command is admitted only while
// that exact receiver is live and while both its shared count and dynamic-payload budgets have
// room. Overflow is terminal for the round: discarding one ordered input/file/control command and
// continuing could strand remote input state or corrupt a multi-step operation. Clean close uses
// the same out-of-band terminal plane, so it cannot wait behind a full command queue.
const VIEWER_COMMAND_QUEUE_CAPACITY: usize = 256;
/// A larger clip has its own place beside the queue, whose limits it could exceed.
const LARGE_CLIP_BYTES: usize = 1024 * 1024;
const VIEWER_COMMAND_MAX_PAYLOAD_BYTES: usize =
    hbb_common::cpace::MAX_SESSION_PACKET - hbb_common::sodiumoxide::crypto::secretbox::MACBYTES;
const VIEWER_COMMAND_QUEUE_MAX_BYTES: usize = hbb_common::cpace::MAX_SESSION_PACKET * 2
    + std::mem::size_of::<Data>() * VIEWER_COMMAND_QUEUE_CAPACITY;

#[derive(Clone, Copy)]
struct ViewerCommandLimits {
    capacity: usize,
    max_payload_bytes: usize,
    max_queued_bytes: usize,
}

/// One for each file or folder the user selected. They wait here only until the session has read them.
const MAX_QUEUED_TRANSFERS: usize = 65_536;
const VIEWER_COMMAND_LIMITS: ViewerCommandLimits = ViewerCommandLimits {
    capacity: VIEWER_COMMAND_QUEUE_CAPACITY,
    max_payload_bytes: VIEWER_COMMAND_MAX_PAYLOAD_BYTES,
    max_queued_bytes: VIEWER_COMMAND_QUEUE_MAX_BYTES,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ViewerCommandFailure {
    CommandTooLarge {
        payload_bytes: usize,
        limit: usize,
    },
    CommandCapacity {
        queued: usize,
        limit: usize,
    },
    ByteCapacity {
        queued_bytes: usize,
        command_bytes: usize,
        limit: usize,
    },
    AccountingOverflow,
    ProducersGone,
}

impl std::fmt::Display for ViewerCommandFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::CommandTooLarge {
                payload_bytes,
                limit,
            } => write!(
                f,
                "viewer command payload is too large ({payload_bytes} bytes; limit {limit})"
            ),
            Self::CommandCapacity { queued, limit } => write!(
                f,
                "viewer command count capacity reached ({queued} queued; limit {limit})"
            ),
            Self::ByteCapacity {
                queued_bytes,
                command_bytes,
                limit,
            } => write!(
                f,
                "viewer command byte capacity reached ({queued_bytes} queued + {command_bytes} command bytes; limit {limit})"
            ),
            Self::AccountingOverflow => {
                write!(f, "viewer command size accounting overflowed")
            }
            Self::ProducersGone => write!(f, "all viewer command producers retired"),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ViewerCommandAdmissionError {
    Failed(ViewerCommandFailure),
    Closed,
    ReceiverGone,
}

impl std::fmt::Display for ViewerCommandAdmissionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Failed(err) => write!(f, "{err}"),
            Self::Closed => write!(f, "viewer command round is closed"),
            Self::ReceiverGone => write!(f, "viewer command receiver is gone"),
        }
    }
}

struct QueuedViewerCommand {
    data: Data,
    _bytes: hbb_common::tokio::sync::OwnedSemaphorePermit,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ViewerCommandTerminal {
    Open,
    Close,
    Failed(ViewerCommandFailure),
    ReceiverGone,
}

struct ViewerCommandControl {
    /// The newest clip that is too large for the queue, whose overflow ends the session.
    large_clip: Mutex<Option<Message>>,
    keyboard_round: uuid::Uuid,
    restart_requested: AtomicBool,
    /// Nobody empties the queue while the viewer looks for the host, perhaps for hours.
    is_connecting: AtomicBool,
    terminal: Mutex<ViewerCommandTerminal>,
    changed: hbb_common::tokio::sync::watch::Sender<ViewerCommandTerminal>,
}

#[derive(Clone)]
pub(crate) struct ViewerCommandSender {
    commands: hbb_common::tokio::sync::mpsc::Sender<QueuedViewerCommand>,
    transfers: hbb_common::tokio::sync::mpsc::Sender<Data>,
    bytes: Arc<hbb_common::tokio::sync::Semaphore>,
    control: Arc<ViewerCommandControl>,
    limits: ViewerCommandLimits,
}

pub(crate) struct ViewerCommandReceiver {
    commands: hbb_common::tokio::sync::mpsc::Receiver<QueuedViewerCommand>,
    transfers: hbb_common::tokio::sync::mpsc::Receiver<Data>,
    control: Arc<ViewerCommandControl>,
    changed: hbb_common::tokio::sync::watch::Receiver<ViewerCommandTerminal>,
    terminal_delivered: bool,
}

pub(crate) fn viewer_command_channel() -> (ViewerCommandSender, ViewerCommandReceiver) {
    viewer_command_channel_with_limits(VIEWER_COMMAND_LIMITS)
}

fn viewer_command_channel_with_limits(
    limits: ViewerCommandLimits,
) -> (ViewerCommandSender, ViewerCommandReceiver) {
    let (commands, receiver) = hbb_common::tokio::sync::mpsc::channel(limits.capacity);
    let (transfers, transfer_receiver) =
        hbb_common::tokio::sync::mpsc::channel(MAX_QUEUED_TRANSFERS);
    let (changed, changed_receiver) =
        hbb_common::tokio::sync::watch::channel(ViewerCommandTerminal::Open);
    let control = Arc::new(ViewerCommandControl {
        large_clip: Mutex::new(None),
        keyboard_round: uuid::Uuid::new_v4(),
        restart_requested: AtomicBool::new(false),
        is_connecting: AtomicBool::new(false),
        terminal: Mutex::new(ViewerCommandTerminal::Open),
        changed,
    });
    (
        ViewerCommandSender {
            commands,
            transfers,
            bytes: Arc::new(hbb_common::tokio::sync::Semaphore::new(
                limits.max_queued_bytes,
            )),
            control: Arc::clone(&control),
            limits,
        },
        ViewerCommandReceiver {
            commands: receiver,
            transfers: transfer_receiver,
            control,
            changed: changed_receiver,
            terminal_delivered: false,
        },
    )
}

fn checked_string_bytes(values: &[&str]) -> Option<usize> {
    values
        .iter()
        .try_fold(0usize, |total, value| total.checked_add(value.len()))
}

impl Data {
    fn is_input(&self) -> bool {
        match self {
            Self::KeyboardInput(_) => true,
            Self::Message(message) => silence::is_input(message),
            _ => false,
        }
    }

    fn viewer_command_payload_bytes(&self) -> Option<usize> {
        match self {
            Self::Close
            | Self::ConfirmDeleteFiles(_)
            | Self::SetNoConfirm(_)
            | Self::CancelJob(_)
            | Self::SetConfirmOverrideFile(_)
            | Self::ResumeJob(_)
            | Self::RecordScreen(_)
            | Self::NewVoiceCall
            | Self::CloseVoiceCall
            | Self::LargeClip
            | Self::OfferClip
            | Self::PicturesSeen
            | Self::ResetDecoder(_) => Some(0),
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            Self::RequestRdpLaunch(_) => Some(0),
            #[cfg(all(target_os = "windows", not(feature = "flutter")))]
            Self::ToggleClipboardFile => Some(0),
            Self::Login((password, _)) => checked_string_bytes(&[password]),
            Self::InputOsPassword { password, .. } => checked_string_bytes(&[password]),
            Self::Message(message) | Self::FileMessage(message) => {
                usize::try_from(message.compute_size()).ok()
            }
            Self::DisplaySelection(command) => command.payload_bytes(),
            Self::KeyboardInput(command) => command.payload_bytes(),
            Self::SendFiles((_, _, path, to, _, _, _))
            | Self::AddJob((_, _, path, to, _, _, _)) => checked_string_bytes(&[path, to]),
            Self::RemoveDirAll((_, path, _, _))
            | Self::RemoveDir((_, path))
            | Self::RemoveFile((_, path, _, _))
            | Self::CreateDir((_, path, _))
            | Self::TakeScreenshot((_, path)) => checked_string_bytes(&[path]),
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            Self::SavedPortForward(request) => Some(request.payload_bytes()),
            Self::RenameFile((_, path, new_name, _)) => checked_string_bytes(&[path, new_name]),
        }
    }
}

impl ViewerCommandSender {
    pub(crate) fn keyboard_round(&self) -> uuid::Uuid {
        self.control.keyboard_round
    }

    fn set_terminal_locked(
        &self,
        terminal: &mut ViewerCommandTerminal,
        next: ViewerCommandTerminal,
    ) {
        *terminal = next;
        self.control.changed.send_replace(next);
    }

    fn existing_terminal_error(terminal: ViewerCommandTerminal) -> ViewerCommandAdmissionError {
        match terminal {
            ViewerCommandTerminal::ReceiverGone => ViewerCommandAdmissionError::ReceiverGone,
            ViewerCommandTerminal::Open => unreachable!("open is not a terminal state"),
            ViewerCommandTerminal::Close | ViewerCommandTerminal::Failed(_) => {
                ViewerCommandAdmissionError::Closed
            }
        }
    }

    pub(crate) fn send(&self, data: Data) -> Result<(), ViewerCommandAdmissionError> {
        let data = match data {
            Data::Message(clip)
                if wire::is_clip(&clip) && clip.compute_size() > LARGE_CLIP_BYTES as u64 =>
            {
                return self.send_with_commit(Data::LargeClip, || {
                    *self.control.large_clip.lock().unwrap() = Some(clip);
                    true
                });
            }
            data => data,
        };
        self.send_with_commit(data, || true)
    }

    pub(crate) fn request_remote_restart(&self) -> Result<(), ViewerCommandAdmissionError> {
        let mut misc = Misc::new();
        misc.set_restart_remote_device(true);
        let mut message = Message::new();
        message.set_misc(misc);
        self.send_with_commit(Data::Message(message), || {
            self.control.restart_requested.store(true, Ordering::Release);
            true
        })
    }

    pub(crate) fn restart_requested(&self) -> bool {
        self.control.restart_requested.load(Ordering::Acquire)
    }

    pub(crate) fn send_display_selection_with_commit<F>(
        &self,
        command: DisplaySelectionCommand,
        commit: F,
    ) -> Result<(), ViewerCommandAdmissionError>
    where
        F: FnOnce(),
    {
        self.send_with_commit(Data::DisplaySelection(command), || { commit(); true })
    }

    pub(crate) fn same_round(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.control, &other.control)
    }

    pub(crate) fn is_open(&self) -> bool {
        *self.control.terminal.lock().unwrap() == ViewerCommandTerminal::Open
    }

    pub(crate) fn send_keyboard_with_commit<F>(
        &self,
        command: KeyboardInputCommand,
        commit: F,
    ) -> Result<(), ViewerCommandAdmissionError>
    where
        F: FnOnce(),
    {
        self.send_with_commit(Data::KeyboardInput(command), || { commit(); true })
    }

    pub(crate) fn send_view_mode_with_commit<F>(&self, message: Message, commit: F) -> ResultType<()>
    where
        F: FnOnce() -> ResultType<()>,
    {
        let mut saved = Ok(());
        self.send_with_commit(Data::Message(message), || {
            saved = commit();
            saved.is_ok()
        }).map_err(|error| hbb_common::anyhow::anyhow!(error.to_string()))?;
        saved
    }

    fn send_with_commit<F>(&self, data: Data, commit: F) -> Result<(), ViewerCommandAdmissionError>
    where
        F: FnOnce() -> bool,
    {
        if matches!(&data, Data::Close) {
            return self.close();
        }

        let mut terminal = self.control.terminal.lock().unwrap();
        if *terminal != ViewerCommandTerminal::Open {
            return Err(Self::existing_terminal_error(*terminal));
        }
        // On the new connection this would go into something else, and it would soon fill the queue.
        if self.control.is_connecting.load(Ordering::Acquire) && data.is_input() {
            return Ok(());
        }

        let payload_bytes = data.viewer_command_payload_bytes();
        let accounted_bytes =
            payload_bytes.and_then(|bytes| std::mem::size_of::<Data>().checked_add(bytes));
        let failure = match (payload_bytes, accounted_bytes) {
            (Some(payload_bytes), Some(_)) if payload_bytes > self.limits.max_payload_bytes => {
                Some(ViewerCommandFailure::CommandTooLarge {
                    payload_bytes,
                    limit: self.limits.max_payload_bytes,
                })
            }
            (Some(_), Some(_)) => None,
            _ => Some(ViewerCommandFailure::AccountingOverflow),
        };
        if let Some(failure) = failure {
            self.set_terminal_locked(&mut terminal, ViewerCommandTerminal::Failed(failure));
            return Err(ViewerCommandAdmissionError::Failed(failure));
        }

        if matches!(&data, Data::SendFiles(_) | Data::AddJob(_) | Data::ResumeJob(_)) {
            use hbb_common::tokio::sync::mpsc::error::TrySendError;

            let permit = match self.transfers.try_reserve() {
                Ok(permit) => permit,
                // This item fails. The session and the other transfers go on.
                Err(TrySendError::Full(())) => {
                    return Err(ViewerCommandAdmissionError::Failed(
                        ViewerCommandFailure::CommandCapacity {
                            queued: MAX_QUEUED_TRANSFERS,
                            limit: MAX_QUEUED_TRANSFERS,
                        },
                    ));
                }
                Err(TrySendError::Closed(())) => {
                    self.set_terminal_locked(&mut terminal, ViewerCommandTerminal::ReceiverGone);
                    return Err(ViewerCommandAdmissionError::ReceiverGone);
                }
            };
            if commit() {
                permit.send(data);
            }
            return Ok(());
        }

        let command_permit = match self.commands.try_reserve() {
            Ok(permit) => permit,
            Err(hbb_common::tokio::sync::mpsc::error::TrySendError::Full(())) => {
                let failure = ViewerCommandFailure::CommandCapacity {
                    queued: self.limits.capacity,
                    limit: self.limits.capacity,
                };
                self.set_terminal_locked(&mut terminal, ViewerCommandTerminal::Failed(failure));
                return Err(ViewerCommandAdmissionError::Failed(failure));
            }
            Err(hbb_common::tokio::sync::mpsc::error::TrySendError::Closed(())) => {
                self.set_terminal_locked(&mut terminal, ViewerCommandTerminal::ReceiverGone);
                return Err(ViewerCommandAdmissionError::ReceiverGone);
            }
        };

        let accounted_bytes = match accounted_bytes {
            Some(accounted_bytes) => accounted_bytes,
            None => {
                let failure = ViewerCommandFailure::AccountingOverflow;
                self.set_terminal_locked(&mut terminal, ViewerCommandTerminal::Failed(failure));
                return Err(ViewerCommandAdmissionError::Failed(failure));
            }
        };
        let permit_count = match u32::try_from(accounted_bytes) {
            Ok(count) => count,
            Err(_) => {
                let failure = ViewerCommandFailure::AccountingOverflow;
                self.set_terminal_locked(&mut terminal, ViewerCommandTerminal::Failed(failure));
                return Err(ViewerCommandAdmissionError::Failed(failure));
            }
        };
        let bytes = match Arc::clone(&self.bytes).try_acquire_many_owned(permit_count) {
            Ok(permit) => permit,
            Err(_) => {
                drop(command_permit);
                let failure = ViewerCommandFailure::ByteCapacity {
                    queued_bytes: self
                        .limits
                        .max_queued_bytes
                        .saturating_sub(self.bytes.available_permits()),
                    command_bytes: accounted_bytes,
                    limit: self.limits.max_queued_bytes,
                };
                self.set_terminal_locked(&mut terminal, ViewerCommandTerminal::Failed(failure));
                return Err(ViewerCommandAdmissionError::Failed(failure));
            }
        };

        // Reserve the exact round's slot and bytes before committing local state.
        // A declined commit releases both reservations without publishing a command.
        if !commit() { return Ok(()); }
        command_permit.send(QueuedViewerCommand {
            data,
            _bytes: bytes,
        });
        Ok(())
    }

    pub(crate) fn close(&self) -> Result<(), ViewerCommandAdmissionError> {
        let mut terminal = self.control.terminal.lock().unwrap();
        match *terminal {
            ViewerCommandTerminal::Open => {
                self.set_terminal_locked(&mut terminal, ViewerCommandTerminal::Close);
                Ok(())
            }
            ViewerCommandTerminal::Close => Ok(()),
            other => Err(Self::existing_terminal_error(other)),
        }
    }
}

impl ViewerCommandReceiver {
    pub(crate) fn set_connecting(&self, is_connecting: bool) {
        self.control
            .is_connecting
            .store(is_connecting, Ordering::Release);
    }

    pub(crate) fn take_large_clip(&self) -> Option<Message> {
        self.control.large_clip.lock().unwrap().take()
    }

    fn mark_producers_gone(&self) {
        let mut terminal = self.control.terminal.lock().unwrap();
        if *terminal == ViewerCommandTerminal::Open {
            *terminal = ViewerCommandTerminal::Failed(ViewerCommandFailure::ProducersGone);
            self.control.changed.send_replace(*terminal);
        }
    }

    fn terminal_event(&mut self) -> Option<Option<Result<Data, ViewerCommandFailure>>> {
        let terminal = *self.control.terminal.lock().unwrap();
        if terminal == ViewerCommandTerminal::Open {
            return None;
        }
        if self.terminal_delivered {
            return Some(None);
        }
        self.terminal_delivered = true;
        self.commands.close();
        while self.commands.try_recv().is_ok() {}
        let event = match terminal {
            ViewerCommandTerminal::Close => Some(Ok(Data::Close)),
            ViewerCommandTerminal::Failed(failure) => Some(Err(failure)),
            ViewerCommandTerminal::Open | ViewerCommandTerminal::ReceiverGone => None,
        };
        Some(event)
    }

    pub(crate) async fn recv(&mut self) -> Option<Result<Data, ViewerCommandFailure>> {
        loop {
            if let Some(event) = self.terminal_event() {
                return event;
            }

            hbb_common::tokio::select! {
                biased;
                _ = self.changed.changed() => {}
                // First, so that a transfer is known when the command to cancel it arrives.
                Some(transfer) = self.transfers.recv() => return Some(Ok(transfer)),
                command = self.commands.recv() => match command {
                    Some(command) => return Some(Ok(command.data)),
                    None => self.mark_producers_gone(),
                }
            }
        }
    }

    #[cfg(test)]
    fn try_recv(&mut self) -> Option<Result<Data, ViewerCommandFailure>> {
        if let Some(event) = self.terminal_event() {
            return event;
        }
        match self.commands.try_recv() {
            Ok(command) => Some(Ok(command.data)),
            Err(hbb_common::tokio::sync::mpsc::error::TryRecvError::Empty) => None,
            Err(hbb_common::tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                self.mark_producers_gone();
                self.terminal_event().flatten()
            }
        }
    }
}

impl Drop for ViewerCommandReceiver {
    fn drop(&mut self) {
        let mut terminal = self.control.terminal.lock().unwrap();
        *terminal = ViewerCommandTerminal::ReceiverGone;
        self.control.changed.send_replace(*terminal);
        self.commands.close();
    }
}

/// Keycode for key events.
#[derive(Clone, Debug)]
pub enum Key {
    ControlKey(ControlKey),
    Chr(u32),
    _Raw(u32),
}

lazy_static::lazy_static! {
    pub static ref KEY_MAP: HashMap<&'static str, Key> =
    [
        ("VK_A", Key::Chr('a' as _)),
        ("VK_B", Key::Chr('b' as _)),
        ("VK_C", Key::Chr('c' as _)),
        ("VK_D", Key::Chr('d' as _)),
        ("VK_E", Key::Chr('e' as _)),
        ("VK_F", Key::Chr('f' as _)),
        ("VK_G", Key::Chr('g' as _)),
        ("VK_H", Key::Chr('h' as _)),
        ("VK_I", Key::Chr('i' as _)),
        ("VK_J", Key::Chr('j' as _)),
        ("VK_K", Key::Chr('k' as _)),
        ("VK_L", Key::Chr('l' as _)),
        ("VK_M", Key::Chr('m' as _)),
        ("VK_N", Key::Chr('n' as _)),
        ("VK_O", Key::Chr('o' as _)),
        ("VK_P", Key::Chr('p' as _)),
        ("VK_Q", Key::Chr('q' as _)),
        ("VK_R", Key::Chr('r' as _)),
        ("VK_S", Key::Chr('s' as _)),
        ("VK_T", Key::Chr('t' as _)),
        ("VK_U", Key::Chr('u' as _)),
        ("VK_V", Key::Chr('v' as _)),
        ("VK_W", Key::Chr('w' as _)),
        ("VK_X", Key::Chr('x' as _)),
        ("VK_Y", Key::Chr('y' as _)),
        ("VK_Z", Key::Chr('z' as _)),
        ("VK_0", Key::Chr('0' as _)),
        ("VK_1", Key::Chr('1' as _)),
        ("VK_2", Key::Chr('2' as _)),
        ("VK_3", Key::Chr('3' as _)),
        ("VK_4", Key::Chr('4' as _)),
        ("VK_5", Key::Chr('5' as _)),
        ("VK_6", Key::Chr('6' as _)),
        ("VK_7", Key::Chr('7' as _)),
        ("VK_8", Key::Chr('8' as _)),
        ("VK_9", Key::Chr('9' as _)),
        ("VK_COMMA", Key::Chr(',' as _)),
        ("VK_SLASH", Key::Chr('/' as _)),
        ("VK_SEMICOLON", Key::Chr(';' as _)),
        ("VK_QUOTE", Key::Chr('\'' as _)),
        ("VK_LBRACKET", Key::Chr('[' as _)),
        ("VK_RBRACKET", Key::Chr(']' as _)),
        ("VK_BACKSLASH", Key::Chr('\\' as _)),
        ("VK_MINUS", Key::Chr('-' as _)),
        ("VK_PLUS", Key::Chr('=' as _)), // it is =, but sciter return VK_PLUS
        ("VK_DIVIDE", Key::ControlKey(ControlKey::Divide)), // numpad
        ("VK_MULTIPLY", Key::ControlKey(ControlKey::Multiply)), // numpad
        ("VK_SUBTRACT", Key::ControlKey(ControlKey::Subtract)), // numpad
        ("VK_ADD", Key::ControlKey(ControlKey::Add)), // numpad
        ("VK_DECIMAL", Key::ControlKey(ControlKey::Decimal)), // numpad
        ("VK_F1", Key::ControlKey(ControlKey::F1)),
        ("VK_F2", Key::ControlKey(ControlKey::F2)),
        ("VK_F3", Key::ControlKey(ControlKey::F3)),
        ("VK_F4", Key::ControlKey(ControlKey::F4)),
        ("VK_F5", Key::ControlKey(ControlKey::F5)),
        ("VK_F6", Key::ControlKey(ControlKey::F6)),
        ("VK_F7", Key::ControlKey(ControlKey::F7)),
        ("VK_F8", Key::ControlKey(ControlKey::F8)),
        ("VK_F9", Key::ControlKey(ControlKey::F9)),
        ("VK_F10", Key::ControlKey(ControlKey::F10)),
        ("VK_F11", Key::ControlKey(ControlKey::F11)),
        ("VK_F12", Key::ControlKey(ControlKey::F12)),
        ("VK_ENTER", Key::ControlKey(ControlKey::Return)),
        ("VK_CANCEL", Key::ControlKey(ControlKey::Cancel)),
        ("VK_BACK", Key::ControlKey(ControlKey::Backspace)),
        ("VK_TAB", Key::ControlKey(ControlKey::Tab)),
        ("VK_CLEAR", Key::ControlKey(ControlKey::Clear)),
        ("VK_RETURN", Key::ControlKey(ControlKey::Return)),
        ("VK_SHIFT", Key::ControlKey(ControlKey::Shift)),
        ("VK_CONTROL", Key::ControlKey(ControlKey::Control)),
        ("VK_MENU", Key::ControlKey(ControlKey::Alt)),
        ("VK_PAUSE", Key::ControlKey(ControlKey::Pause)),
        ("VK_CAPITAL", Key::ControlKey(ControlKey::CapsLock)),
        ("VK_KANA", Key::ControlKey(ControlKey::Kana)),
        ("VK_HANGUL", Key::ControlKey(ControlKey::Hangul)),
        ("VK_JUNJA", Key::ControlKey(ControlKey::Junja)),
        ("VK_FINAL", Key::ControlKey(ControlKey::Final)),
        ("VK_HANJA", Key::ControlKey(ControlKey::Hanja)),
        ("VK_KANJI", Key::ControlKey(ControlKey::Kanji)),
        ("VK_ESCAPE", Key::ControlKey(ControlKey::Escape)),
        ("VK_CONVERT", Key::ControlKey(ControlKey::Convert)),
        ("VK_SPACE", Key::ControlKey(ControlKey::Space)),
        ("VK_PRIOR", Key::ControlKey(ControlKey::PageUp)),
        ("VK_NEXT", Key::ControlKey(ControlKey::PageDown)),
        ("VK_END", Key::ControlKey(ControlKey::End)),
        ("VK_HOME", Key::ControlKey(ControlKey::Home)),
        ("VK_LEFT", Key::ControlKey(ControlKey::LeftArrow)),
        ("VK_UP", Key::ControlKey(ControlKey::UpArrow)),
        ("VK_RIGHT", Key::ControlKey(ControlKey::RightArrow)),
        ("VK_DOWN", Key::ControlKey(ControlKey::DownArrow)),
        ("VK_SELECT", Key::ControlKey(ControlKey::Select)),
        ("VK_PRINT", Key::ControlKey(ControlKey::Print)),
        ("VK_EXECUTE", Key::ControlKey(ControlKey::Execute)),
        ("VK_SNAPSHOT", Key::ControlKey(ControlKey::Snapshot)),
        ("VK_SCROLL", Key::ControlKey(ControlKey::Scroll)),
        ("VK_INSERT", Key::ControlKey(ControlKey::Insert)),
        ("VK_DELETE", Key::ControlKey(ControlKey::Delete)),
        ("VK_HELP", Key::ControlKey(ControlKey::Help)),
        ("VK_SLEEP", Key::ControlKey(ControlKey::Sleep)),
        ("VK_SEPARATOR", Key::ControlKey(ControlKey::Separator)),
        ("VK_NUMPAD0", Key::ControlKey(ControlKey::Numpad0)),
        ("VK_NUMPAD1", Key::ControlKey(ControlKey::Numpad1)),
        ("VK_NUMPAD2", Key::ControlKey(ControlKey::Numpad2)),
        ("VK_NUMPAD3", Key::ControlKey(ControlKey::Numpad3)),
        ("VK_NUMPAD4", Key::ControlKey(ControlKey::Numpad4)),
        ("VK_NUMPAD5", Key::ControlKey(ControlKey::Numpad5)),
        ("VK_NUMPAD6", Key::ControlKey(ControlKey::Numpad6)),
        ("VK_NUMPAD7", Key::ControlKey(ControlKey::Numpad7)),
        ("VK_NUMPAD8", Key::ControlKey(ControlKey::Numpad8)),
        ("VK_NUMPAD9", Key::ControlKey(ControlKey::Numpad9)),
        ("Apps", Key::ControlKey(ControlKey::Apps)),
        ("Meta", Key::ControlKey(ControlKey::Meta)),
        ("RAlt", Key::ControlKey(ControlKey::RAlt)),
        ("RWin", Key::ControlKey(ControlKey::RWin)),
        ("RControl", Key::ControlKey(ControlKey::RControl)),
        ("RShift", Key::ControlKey(ControlKey::RShift)),
        ("CTRL_ALT_DEL", Key::ControlKey(ControlKey::CtrlAltDel)),
        ("LOCK_SCREEN", Key::ControlKey(ControlKey::LockScreen)),
    ].iter().cloned().collect();
}

/// Why a session with a computer without any display shows nothing.
pub const NO_SCREEN: &str = "The other computer has no screen, so there is no picture. Files and the terminal work. A monitor or a dummy plug at its graphics card gives it a screen.";

/// Reasons of a host to end a session that do not pass by themselves. The host uses these constants.
pub const CLOSED_BY_HOST: &str = "Closed manually by the peer";
pub const CLOSED_FOR_INACTIVITY: &str = "Connection failed due to inactivity";
pub const CAMERA_FAILED: &str = "Camera capture failed";
pub const TERMINAL_REVOKED: &str = "Terminal authority is no longer valid";
pub const PASSWORD_CHANGED: &str = "The password of the remote computer was changed. \
     Connecting with the former password is not allowed.";

/// Whether the viewer tries again by itself after a host has ended the session for `reason`.
pub fn host_reason_passes(reason: &str) -> bool {
    ![
        CLOSED_BY_HOST,
        CLOSED_FOR_INACTIVITY,
        CAMERA_FAILED,
        TERMINAL_REVOKED,
        PASSWORD_CHANGED,
    ]
    .contains(&reason)
}

/// Whether it tries again after a connection could not begin or broke. Only what this computer or the
/// other one would do in the same way next time does not pass.
fn connection_error_passes(error: &hbb_common::anyhow::Error) -> bool {
    use hbb_common::cpace::HandshakeError;
    match error.downcast_ref::<ViewerKeyingError>() {
        Some(ViewerKeyingError::Handshake(HandshakeError::Io | HandshakeError::Paused(_))) => true,
        Some(_) => false,
        None => !error.is::<NotPossible>(),
    }
}

/// A connection that this program never makes.
#[derive(Debug)]
struct NotPossible(String);

impl std::fmt::Display for NotPossible {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for NotPossible {}

// R-D4/R-SV/§8: the rendezvous HEALTH-CHECK heartbeat (`hc_connection`/`hc_connection_` —
// a kept-alive TCP connection to the rendezvous server, secured with the legacy single-key
// `secure_tcp` and fed periodic `HealthCheck` messages) is REMOVED. The direct-IP fork has no
// rendezvous server to keep a connection alive to; the local resolver and its compatibility state
// are also absent after R-SV6b — gone, not merely disabled.

#[cfg(test)]
mod tests {
    // R-T15c: the viewer-persistence DECISIONS in `handle_peer_info` are plain config-layer Rust (no
    // GUI), so they unit-test headlessly -- isolating PeerConfig via XDG_CONFIG_HOME. These pin the
    // PRS-persistence behaviour the legacy-`Hash`-challenge collapse depends on (the same assurance
    // layer the landed viewer-CPace keying accepted). Run with --test-threads=1 (the verify.sh gate).
    use super::*;
    use hbb_common::tokio;
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Once,
    };

    static INIT: Once = Once::new();

    // Redirect PeerConfig::{store,load} to a per-process temp dir: directories_next::ProjectDirs honours
    // XDG_CONFIG_HOME on Linux, and config::patch() is a no-op for a non-"/root" path. Each test uses a
    // unique peer id, so the single shared dir never collides.
    fn isolate() {
        INIT.call_once(|| {
            let dir = std::env::temp_dir().join(format!("rd-client-test-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::env::set_var("XDG_CONFIG_HOME", &dir);
        });
    }

    fn handler(id: &str) -> LoginConfigHandler {
        let mut h = LoginConfigHandler::default();
        h.id = id.to_string();
        h.remember = true;
        h
    }

    #[test]
    fn r_s11hj_viewer_reconnect_preserves_remembered_prs() {
        isolate();
        assert!(!hbb_common::at_rest_storage_key().unwrap().is_empty());
        let id = "r-s11hj-viewer-reconnect";
        let mut config = PeerConfig::default();
        config.password_prs = b"stored-prs".to_vec();
        config.store(id).unwrap();

        let mut h = LoginConfigHandler::default();
        assert_eq!(PeerConfig::load(id).unwrap().password_prs, config.password_prs);
        h.initialize(id.to_owned(), ConnType::DEFAULT_CONN, None);
        assert!(h.remember, "a remembered CPace credential must retain the preference");
        h.handle_peer_info(&PeerInfo::new());
        assert_eq!(PeerConfig::load(id).unwrap().password_prs, b"stored-prs");
    }

    #[test]
    fn r_s11hj_viewer_forget_retires_prs_without_legacy_hash() {
        isolate();
        assert!(!hbb_common::at_rest_storage_key().unwrap().is_empty());
        let id = "r-s11hj-viewer-forget";
        let mut config = PeerConfig::default();
        config.password_prs = b"stored-prs".to_vec();
        config.store(id).unwrap();

        let mut h = handler(id);
        h.remember = false;
        let stored = PeerConfig::load(id).unwrap();
        assert_eq!(stored.password_prs, config.password_prs);
        h.handle_peer_info(&PeerInfo::new());
        let saved = PeerConfig::load(id).unwrap();
        assert!(saved.password_prs.is_empty(), "forget must retire the actual CPace credential");
    }

    #[test]
    fn r_s11hj_viewer_remember_persists_fresh_prs() {
        isolate();
        assert!(!hbb_common::at_rest_storage_key().unwrap().is_empty());
        let id = "r-s11hj-viewer-remember";
        let mut h = handler(id);
        h.password_prs = b"new-derived-prs".to_vec();
        h.handle_peer_info(&PeerInfo::new());
        let saved = PeerConfig::load(id).unwrap();
        assert_eq!(saved.password_prs, b"new-derived-prs");
    }

    #[test]
    fn r_s11hj_viewer_token_contains_only_session_correlation() {
        isolate();
        let mut h = LoginConfigHandler::default();
        assert!(h.get_conn_token().is_none());
        h.initialize("r-s11hj-viewer-token".to_owned(), ConnType::DEFAULT_CONN, None);
        h.password_prs = b"session-private-prs".to_vec();
        h.connect_password = "session-private-plaintext".to_owned();
        let token = h.get_conn_token().expect("an initialized session owns a correlation token");
        let value: serde_json::Value = serde_json::from_str(&token).unwrap();
        let fields = value.as_object().unwrap();
        assert_eq!(fields.len(), 1);
        assert_eq!(fields["session_id"].as_u64(), Some(h.session_id));

        let mut replacement = LoginConfigHandler::default();
        replacement.initialize(
            "r-s11hj-viewer-token-target".to_owned(),
            ConnType::FILE_TRANSFER,
            Some(token),
        );
        assert_eq!(replacement.session_id, h.session_id);
        assert!(replacement.password_prs.is_empty());
        assert!(replacement.connect_password.is_empty());
    }

    #[test]
    fn r_s11hj_viewer_token_refuses_retired_account_payload() {
        for payload in [
            r#"{"session_id":41,"password":[65],"password_source":{"PersonalAb":[65]}}"#,
            r#"{"session_id":41,"password":[65]}"#,
            r#"{"session_id":41,"password_source":{"SharedAb":"private"}}"#,
            r#"{"session_id":41,"password_prs":"private"}"#,
        ] {
            assert!(serde_json::from_str::<ConnToken>(payload).is_err());
        }
    }

    #[test]
    fn r_s11hj_viewer_token_requires_one_nonzero_session_id() {
        assert!(serde_json::from_str::<ConnToken>(r#"{"session_id":41}"#).is_ok());
        for payload in [
            "{}",
            r#"{"session_id":0}"#,
            r#"{"session_id":-1}"#,
            r#"{"session_id":"41"}"#,
            r#"{"session_id":41,"session_id":42}"#,
            r#"{"session_id":18446744073709551616}"#,
            r#"{"session_id":41} {}"#,
        ] {
            assert!(serde_json::from_str::<ConnToken>(payload).is_err());
        }
    }

    #[test]
    fn r_s11hj_viewer_empty_state_stays_unremembered() {
        isolate();
        let id = "r-s11hj-viewer-empty";
        let mut h = LoginConfigHandler::default();
        h.initialize(id.to_owned(), ConnType::DEFAULT_CONN, None);
        assert!(!h.remember);
        h.handle_peer_info(&PeerInfo::new());
        let saved = PeerConfig::load(id).unwrap();
        assert!(saved.password_prs.is_empty());
    }

    fn viewer_command_test_limits(
        capacity: usize,
        max_payload_bytes: usize,
        max_queued_bytes: usize,
    ) -> ViewerCommandLimits {
        ViewerCommandLimits {
            capacity,
            max_payload_bytes,
            max_queued_bytes,
        }
    }

    #[test]
    fn r_p14c_viewer_credential_prompt_requires_typed_credential_failure() {
        fn erase_type(error: ViewerKeyingError) -> ResultType<()> {
            Err(error)?
        }

        for (error, expected) in [
            (
                ViewerKeyingError::MissingCredential,
                ConnectionErrorPresentation::CredentialPrompt,
            ),
            (
                ViewerKeyingError::UndecryptableCredential,
                ConnectionErrorPresentation::CredentialPrompt,
            ),
            (
                ViewerKeyingError::CredentialDerivation,
                ConnectionErrorPresentation::Error,
            ),
            (
                ViewerKeyingError::Handshake(
                    hbb_common::cpace::HandshakeError::Confirmation,
                ),
                ConnectionErrorPresentation::CredentialPrompt,
            ),
            (
                ViewerKeyingError::Handshake(
                    hbb_common::cpace::HandshakeError::PeerConfirmationUnavailable,
                ),
                ConnectionErrorPresentation::CredentialPrompt,
            ),
            (
                ViewerKeyingError::Handshake(hbb_common::cpace::HandshakeError::Protocol),
                ConnectionErrorPresentation::Error,
            ),
            (
                ViewerKeyingError::Handshake(hbb_common::cpace::HandshakeError::Pake),
                ConnectionErrorPresentation::Error,
            ),
            (
                ViewerKeyingError::Handshake(hbb_common::cpace::HandshakeError::Io),
                ConnectionErrorPresentation::Error,
            ),
            (
                ViewerKeyingError::Handshake(hbb_common::cpace::HandshakeError::Paused(30)),
                ConnectionErrorPresentation::Error,
            ),
            (
                ViewerKeyingError::UnsupportedTransport,
                ConnectionErrorPresentation::Error,
            ),
        ] {
            let erased = erase_type(error).expect_err("the keying failure must remain terminal");
            assert_eq!(classify_connection_error(&erased), expected, "{error:?}");
            if expected == ConnectionErrorPresentation::Error {
                use hbb_common::cpace::HandshakeError;
                let passes = matches!(
                    error,
                    ViewerKeyingError::Handshake(HandshakeError::Io | HandshakeError::Paused(_))
                );
                assert_eq!(connection_error_passes(&erased), passes, "{error:?}");
            }
        }

        let attacker_text = hbb_common::anyhow::anyhow!(
            "CPace handshake failed and (R-S9) appeared in peer-controlled text"
        );
        assert_eq!(
            classify_connection_error(&attacker_text),
            ConnectionErrorPresentation::Error,
            "error text must not authorize credential collection"
        );

        let connect_timeout = hbb_common::anyhow::anyhow!("timed out").context(Unreachable);
        assert_eq!(
            classify_connection_error(&connect_timeout),
            ConnectionErrorPresentation::DirectUnreachable
        );
    }

    #[test]
    fn r_p14_viewer_credential_is_fully_prepared_before_socket_keying() {
        let derived = Client::prepare_initiator_credential("RuntimePeer1x", false)
            .expect("a nonempty plaintext credential must derive");
        assert!(!derived.is_empty());
        assert_eq!(
            Client::prepare_initiator_credential(&derived, true)
                .expect("a stored derived credential must be admitted verbatim"),
            derived
        );
        assert_eq!(
            Client::prepare_initiator_credential("", false),
            Err(ViewerKeyingError::MissingCredential)
        );
        assert_eq!(
            Client::prepare_initiator_credential("", true),
            Err(ViewerKeyingError::MissingCredential)
        );
    }

    #[test]
    fn r_s11go_display_selection_command_is_shape_and_byte_bounded() {
        assert!(DisplaySelectionCommand::capture_set(Vec::new()).is_err());
        assert!(DisplaySelectionCommand::capture_set(vec![0, 0]).is_err());
        assert!(DisplaySelectionCommand::capture_set(vec![-1]).is_err());
        assert!(
            DisplaySelectionCommand::capture_set(vec![MAX_PEER_VIDEO_DISPLAYS as i32]).is_err()
        );
        assert!(DisplaySelectionCommand::selection(
            None,
            vec![0],
            DisplaySelectionRefresh::Displays(Vec::new().into_boxed_slice()),
        )
        .is_err());
        assert!(DisplaySelectionCommand::selection(
            None,
            vec![0],
            DisplaySelectionRefresh::Displays(vec![0, 0].into_boxed_slice()),
        )
        .is_err());
        assert!(DisplaySelectionCommand::selection(
            Some(DisplaySelectionSwitch::new(1, 0, 0)),
            vec![0],
            DisplaySelectionRefresh::Displays(vec![0].into_boxed_slice()),
        )
        .is_err());

        let switch = DisplaySelectionSwitch::new(1, 1920, 1080);
        let capture_set = vec![0, 1];
        let refresh_displays = vec![0, 1];
        let expected_bytes = capture_set.len() * std::mem::size_of::<i32>()
            + refresh_displays.len() * std::mem::size_of::<usize>()
            + DisplaySelectionCommand::switch_message(switch).compute_size() as usize
            + DisplaySelectionCommand::capture_message(&capture_set).compute_size() as usize
            + refresh_displays
                .iter()
                .map(|display| {
                    LoginConfigHandler::refresh_display(*display).compute_size() as usize
                })
                .sum::<usize>();
        let command = DisplaySelectionCommand::selection(
            Some(switch),
            capture_set,
            DisplaySelectionRefresh::Displays(refresh_displays.into_boxed_slice()),
        )
        .expect("the bounded display-selection shape is valid");
        assert_eq!(
            Data::DisplaySelection(command.clone()).viewer_command_payload_bytes(),
            Some(expected_bytes)
        );
        let (switch, capture_set, refresh) = command.into_parts();
        assert_eq!(switch.map(DisplaySelectionSwitch::display), Some(1));
        assert_eq!(&*capture_set, &[0, 1]);
        assert!(matches!(
            refresh,
            Some(DisplaySelectionRefresh::Displays(displays)) if &*displays == [0, 1]
        ));
        assert!(
            DisplaySelectionCommand::selection(None, vec![0], DisplaySelectionRefresh::All,)
                .is_ok()
        );
    }

    #[test]
    fn view_mode_failed_save_releases_command_reservations() {
        let (sender, mut receiver) = viewer_command_channel();
        let capacity = sender.commands.capacity();
        let bytes = sender.bytes.available_permits();
        let error = sender.send_view_mode_with_commit(Message::new(), || {
            assert_eq!(sender.commands.capacity(), capacity - 1);
            assert!(sender.bytes.available_permits() < bytes);
            assert!(receiver.commands.try_recv().is_err());
            bail!("preference write denied")
        }).unwrap_err();
        assert_eq!(error.to_string(), "preference write denied");
        assert_eq!(sender.commands.capacity(), capacity);
        assert_eq!(sender.bytes.available_permits(), bytes);
        assert!(receiver.commands.try_recv().is_err());
        sender.send_view_mode_with_commit(Message::new(), || Ok(())).unwrap();
        assert!(matches!(receiver.commands.try_recv().unwrap().data, Data::Message(_)));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn input_does_not_fill_the_queue_while_the_viewer_looks_for_the_host() {
        let (sender, mut receiver) = viewer_command_channel();
        let key = || KeyboardInputCommand::new(vec![KeyEvent::new()]).unwrap();
        receiver.set_connecting(true);
        for _ in 0..VIEWER_COMMAND_QUEUE_CAPACITY * 2 {
            let mut pointer = Message::new();
            pointer.set_mouse_event(MouseEvent::new());
            sender.send(Data::Message(pointer)).unwrap();
            // A key that has not been sent must not count as held.
            sender
                .send_keyboard_with_commit(key(), || panic!("it was dropped"))
                .unwrap();
        }
        sender.send(Data::OfferClip).unwrap();
        receiver.set_connecting(false);
        sender.send(Data::KeyboardInput(key())).unwrap();
        assert!(matches!(receiver.recv().await, Some(Ok(Data::OfferClip))));
        assert!(matches!(receiver.recv().await, Some(Ok(Data::KeyboardInput(_)))));
    }

    #[test]
    fn view_mode_closed_round_does_not_save() {
        let (sender, _receiver) = viewer_command_channel();
        sender.close().unwrap();
        let mut saved = false;
        assert!(sender.send_view_mode_with_commit(Message::new(), || {
            saved = true;
            Ok(())
        }).is_err());
        assert!(!saved);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn r_s11go_display_selection_commit_precedes_network_visibility() {
        let (sender, mut receiver) = viewer_command_channel();
        let command = DisplaySelectionCommand::selection(
            Some(DisplaySelectionSwitch::new(0, 0, 0)),
            vec![0],
            DisplaySelectionRefresh::Displays(vec![0].into_boxed_slice()),
        )
        .expect("the exact display-selection command is valid");
        let committed = std::cell::Cell::new(false);

        sender
            .send_display_selection_with_commit(command, || {
                assert!(matches!(
                    receiver.commands.try_recv(),
                    Err(hbb_common::tokio::sync::mpsc::error::TryRecvError::Empty)
                ));
                committed.set(true);
            })
            .expect("the exact round reserves, commits, and publishes the command");

        assert!(committed.get());
        assert!(matches!(
            receiver.recv().await,
            Some(Ok(Data::DisplaySelection(_)))
        ));
    }

    #[test]
    fn r_s11go_display_selection_refusal_does_not_commit_local_ownership() {
        let command = || {
            DisplaySelectionCommand::selection(
                Some(DisplaySelectionSwitch::new(0, 0, 0)),
                vec![0],
                DisplaySelectionRefresh::Displays(vec![0].into_boxed_slice()),
            )
            .expect("the exact display-selection command is valid")
        };

        let (count_sender, _count_receiver) =
            viewer_command_channel_with_limits(ViewerCommandLimits {
                capacity: 1,
                max_payload_bytes: VIEWER_COMMAND_MAX_PAYLOAD_BYTES,
                max_queued_bytes: VIEWER_COMMAND_QUEUE_MAX_BYTES,
            });
        count_sender
            .send(Data::RecordScreen(false))
            .expect("the first command fills the exact count slot");
        let count_committed = std::cell::Cell::new(false);
        assert!(matches!(
            count_sender
                .send_display_selection_with_commit(command(), || { count_committed.set(true) }),
            Err(ViewerCommandAdmissionError::Failed(
                ViewerCommandFailure::CommandCapacity { .. }
            ))
        ));
        assert!(!count_committed.get());

        let (byte_sender, _byte_receiver) =
            viewer_command_channel_with_limits(ViewerCommandLimits {
                capacity: 1,
                max_payload_bytes: VIEWER_COMMAND_MAX_PAYLOAD_BYTES,
                max_queued_bytes: 0,
            });
        let byte_committed = std::cell::Cell::new(false);
        assert!(matches!(
            byte_sender
                .send_display_selection_with_commit(command(), || { byte_committed.set(true) }),
            Err(ViewerCommandAdmissionError::Failed(
                ViewerCommandFailure::ByteCapacity { .. }
            ))
        ));
        assert!(!byte_committed.get());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn viewer_command_mailbox_preserves_fifo_and_recovers_capacity() {
        let base = std::mem::size_of::<Data>();
        let (sender, mut receiver) =
            viewer_command_channel_with_limits(viewer_command_test_limits(2, 32, base * 2 + 32));
        sender.send(Data::CancelJob(11)).unwrap();
        sender.send(Data::CancelJob(12)).unwrap();

        assert!(matches!(
            receiver.recv().await,
            Some(Ok(Data::CancelJob(11)))
        ));
        sender.send(Data::CancelJob(13)).unwrap();
        assert!(matches!(
            receiver.recv().await,
            Some(Ok(Data::CancelJob(12)))
        ));
        assert!(matches!(
            receiver.recv().await,
            Some(Ok(Data::CancelJob(13)))
        ));
    }

    /// A clip larger than a message may be ended the session here.
    #[tokio::test(flavor = "current_thread")]
    async fn viewer_clip_of_any_size_waits_until_a_newer_one_replaces_it() {
        let clip = |bytes| {
            let mut message = Message::new();
            message.set_multi_clipboards(MultiClipboards {
                clipboards: vec![Clipboard {
                    content: vec![0; bytes].into(),
                    ..Default::default()
                }],
                ..Default::default()
            });
            message
        };
        let (sender, mut receiver) = viewer_command_channel();
        let new = clip(100 * 1024 * 1024);
        sender.send(Data::Message(clip(40 * 1024 * 1024))).unwrap();
        sender.send(Data::Message(new.clone())).unwrap();
        sender.send(Data::Message(clip(10))).unwrap();
        assert!(matches!(receiver.recv().await, Some(Ok(Data::LargeClip))));
        assert!(receiver.take_large_clip() == Some(new));
        assert!(matches!(receiver.recv().await, Some(Ok(Data::LargeClip))));
        assert!(receiver.take_large_clip().is_none());
        // A small one keeps its place among the input.
        assert!(matches!(receiver.recv().await, Some(Ok(Data::Message(_)))));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn viewer_command_message_bytes_are_bounded_and_released_after_receive() {
        let mut key_event = KeyEvent::new();
        key_event.set_seq("bounded-message".repeat(64));
        let mut message = Message::new();
        message.set_key_event(key_event);
        let payload_bytes = usize::try_from(message.compute_size()).unwrap();
        let command_bytes = std::mem::size_of::<Data>() + payload_bytes;
        let (sender, mut receiver) = viewer_command_channel_with_limits(
            viewer_command_test_limits(1, payload_bytes, command_bytes),
        );

        sender.send(Data::Message(message.clone())).unwrap();
        assert!(matches!(receiver.recv().await, Some(Ok(Data::Message(_)))));
        sender.send(Data::Message(message)).unwrap();
        assert!(matches!(receiver.recv().await, Some(Ok(Data::Message(_)))));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn viewer_command_count_overload_retires_the_entire_round() {
        let base = std::mem::size_of::<Data>();
        let (sender, mut receiver) =
            viewer_command_channel_with_limits(viewer_command_test_limits(2, 32, base * 2 + 32));
        sender.send(Data::CancelJob(1)).unwrap();
        sender.send(Data::CancelJob(2)).unwrap();
        assert_eq!(
            sender.send(Data::CancelJob(3)),
            Err(ViewerCommandAdmissionError::Failed(
                ViewerCommandFailure::CommandCapacity {
                    queued: 2,
                    limit: 2,
                }
            ))
        );
        assert!(matches!(
            receiver.recv().await,
            Some(Err(ViewerCommandFailure::CommandCapacity {
                queued: 2,
                limit: 2
            }))
        ));
        assert!(receiver.recv().await.is_none());
        assert_eq!(
            sender.send(Data::CancelJob(4)),
            Err(ViewerCommandAdmissionError::Closed)
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn viewer_command_byte_overload_is_terminal_and_visible() {
        let base = std::mem::size_of::<Data>();
        let limit = base + 3;
        let (sender, mut receiver) =
            viewer_command_channel_with_limits(viewer_command_test_limits(4, 32, limit));
        sender.send(Data::Login(("ab".to_owned(), false))).unwrap();
        assert!(matches!(
            sender.send(Data::Login(("cd".to_owned(), false))),
            Err(ViewerCommandAdmissionError::Failed(
                ViewerCommandFailure::ByteCapacity {
                    queued_bytes,
                    command_bytes,
                    limit: failed_limit,
                }
            )) if queued_bytes == base + 2 && command_bytes == base + 2 && failed_limit == limit
        ));
        assert!(matches!(
            receiver.recv().await,
            Some(Err(ViewerCommandFailure::ByteCapacity { limit: failed_limit, .. }))
                if failed_limit == limit
        ));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn viewer_command_payload_limit_accepts_exact_and_rejects_plus_one() {
        let base = std::mem::size_of::<Data>();
        let (sender, mut receiver) =
            viewer_command_channel_with_limits(viewer_command_test_limits(2, 3, base * 2 + 16));
        sender.send(Data::Login(("abc".to_owned(), false))).unwrap();
        assert!(
            matches!(receiver.recv().await, Some(Ok(Data::Login((value, false)))) if value == "abc")
        );

        assert_eq!(
            sender.send(Data::Login(("abcd".to_owned(), false))),
            Err(ViewerCommandAdmissionError::Failed(
                ViewerCommandFailure::CommandTooLarge {
                    payload_bytes: 4,
                    limit: 3,
                }
            ))
        );
        assert!(matches!(
            receiver.recv().await,
            Some(Err(ViewerCommandFailure::CommandTooLarge {
                payload_bytes: 4,
                limit: 3
            }))
        ));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn viewer_command_close_supersedes_a_full_queue() {
        let base = std::mem::size_of::<Data>();
        let (sender, mut receiver) =
            viewer_command_channel_with_limits(viewer_command_test_limits(1, 32, base + 32));
        sender.send(Data::CancelJob(1)).unwrap();
        sender.send(Data::Close).unwrap();

        assert!(matches!(receiver.recv().await, Some(Ok(Data::Close))));
        assert!(receiver.recv().await.is_none());
        assert_eq!(
            sender.send(Data::CancelJob(2)),
            Err(ViewerCommandAdmissionError::Closed)
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn viewer_command_clones_share_one_count_and_byte_budget() {
        let base = std::mem::size_of::<Data>();
        let (sender, mut receiver) =
            viewer_command_channel_with_limits(viewer_command_test_limits(2, 32, base * 2 + 4));
        let clone = sender.clone();
        sender.send(Data::Login(("a".to_owned(), false))).unwrap();
        clone.send(Data::Login(("b".to_owned(), false))).unwrap();
        assert!(matches!(
            clone.send(Data::CancelJob(3)),
            Err(ViewerCommandAdmissionError::Failed(
                ViewerCommandFailure::CommandCapacity { .. }
            ))
        ));
        assert!(matches!(
            receiver.recv().await,
            Some(Err(ViewerCommandFailure::CommandCapacity { .. }))
        ));

        let (sender, mut receiver) =
            viewer_command_channel_with_limits(viewer_command_test_limits(3, 32, base * 2 + 2));
        let clone = sender.clone();
        sender.send(Data::Login(("a".to_owned(), false))).unwrap();
        clone.send(Data::Login(("b".to_owned(), false))).unwrap();
        assert!(matches!(
            clone.send(Data::CancelJob(3)),
            Err(ViewerCommandAdmissionError::Failed(
                ViewerCommandFailure::ByteCapacity { .. }
            ))
        ));
        assert!(matches!(
            receiver.recv().await,
            Some(Err(ViewerCommandFailure::ByteCapacity { .. }))
        ));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn viewer_command_receiver_and_producer_loss_are_explicit() {
        let (sender, receiver) = viewer_command_channel();
        drop(receiver);
        assert_eq!(
            sender.send(Data::CancelJob(1)),
            Err(ViewerCommandAdmissionError::ReceiverGone)
        );

        let (sender, mut receiver) = viewer_command_channel();
        drop(sender);
        assert!(matches!(
            receiver.recv().await,
            Some(Err(ViewerCommandFailure::ProducersGone))
        ));
        assert!(receiver.recv().await.is_none());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_full_transfer_queue_fails_the_item_and_not_the_session() {
        let (sender, mut receiver) = viewer_command_channel();
        for id in 0..MAX_QUEUED_TRANSFERS as i32 {
            sender.send(Data::ResumeJob((id, true))).unwrap();
        }
        assert!(sender.send(Data::ResumeJob((-1, true))).is_err());
        sender.send(Data::CancelJob(7)).unwrap();
        for id in 0..MAX_QUEUED_TRANSFERS as i32 {
            assert!(
                matches!(receiver.recv().await, Some(Ok(Data::ResumeJob((next, true)))) if next == id)
            );
        }
        assert!(matches!(
            receiver.recv().await,
            Some(Ok(Data::CancelJob(7)))
        ));
    }

    #[test]
    fn viewer_command_plane_has_no_unbounded_data_channel() {
        let old_sender = concat!("Unbounded", "Sender<Data>");
        let old_receiver = concat!("Unbounded", "Receiver<Data>");
        let old_factory = concat!("unbounded_channel::<", "Data>");
        for (path, source) in [
            ("src/client.rs", include_str!("client.rs")),
            ("src/client/io_loop.rs", include_str!("client/io_loop.rs")),
            (
                "src/ui_session_interface.rs",
                include_str!("ui_session_interface.rs"),
            ),
            ("src/cli.rs", include_str!("cli.rs")),
        ] {
            assert!(!source.contains(old_sender), "{path} restored {old_sender}");
            assert!(
                !source.contains(old_receiver),
                "{path} restored {old_receiver}"
            );
            assert!(
                !source.contains(old_factory),
                "{path} restored {old_factory}"
            );
        }
    }

    #[test]
    fn direct_only_custom_quality_is_not_relay_capped_before_login() {
        isolate();
        let id = "r-sv4a-direct-custom-quality";
        let mut config = PeerConfig::default();
        config.image_quality = "custom".to_owned();
        config.custom_image_quality = vec![180];
        config
            .options
            .insert("custom-fps".to_owned(), "90".to_owned());
        config.store(id).unwrap();

        let mut h = handler(id);
        h.config = config;
        let options = h
            .get_option_message(false)
            .expect("a remote-control session must produce its option message");

        assert_eq!(options.custom_image_quality, 180 << 8);
        assert_eq!(options.custom_fps, 90);
    }

    #[test]
    fn login_identity_does_not_parse_cross_server_grammar() {
        isolate();
        let address = "12345@legacy.example?key=attacker";
        let mut handler = LoginConfigHandler::default();
        handler.initialize(address.to_owned(), ConnType::DEFAULT_CONN, None);

        assert_eq!(handler.id, address);
        let message = handler.create_login_msg(None).unwrap();
        let login = match message.union {
            Some(message::Union::LoginRequest(login)) => login,
            _ => panic!("expected login request"),
        };
        assert_eq!(login.username, address);
    }

    #[test]
    fn r_s11fk_login_negotiates_exact_receipts_only_for_video_sessions() {
        isolate();
        for (conn_type, expected) in [
            (ConnType::DEFAULT_CONN, VIDEO_FRAME_RECEIPT_VERSION),
            (ConnType::VIEW_CAMERA, VIDEO_FRAME_RECEIPT_VERSION),
            (ConnType::FILE_TRANSFER, 0),
            (ConnType::TERMINAL, 0),
        ] {
            let mut handler = LoginConfigHandler::default();
            handler.initialize("127.0.0.1".to_owned(), conn_type, None);
            let message = handler.create_login_msg(None).unwrap();
            let Some(message::Union::LoginRequest(login)) = message.union else {
                panic!("login builder must produce a LoginRequest");
            };
            assert_eq!(login.video_frame_receipt_version, expected);
        }
    }

    #[test]
    fn administrator_rights_are_asked_for_where_the_owner_has_chosen_them() {
        isolate();
        let asks = |conn_type, option: Option<&str>| {
            let mut handler = LoginConfigHandler::default();
            handler.initialize("192.0.2.61".to_owned(), conn_type, None);
            handler.config.options.insert("terminal-service-id".to_owned(), "ordinary".to_owned());
            if let Some(option) = option {
                handler.config.options.insert(option.to_owned(), "Y".to_owned());
            }
            match handler.create_login_msg(None).unwrap().union {
                Some(message::Union::LoginRequest(login)) => match login.union {
                    Some(login_request::Union::FileTransfer(files)) => files.as_administrator,
                    Some(login_request::Union::Terminal(terminal)) => {
                        // The computer refuses a terminal that was begun with other rights.
                        assert_eq!(terminal.service_id == "ordinary", !terminal.as_administrator);
                        terminal.as_administrator
                    }
                    other => panic!("{other:?}"),
                },
                other => panic!("{other:?}"),
            }
        };
        const FILES: &str = "files-as-administrator";
        const TERMINAL: &str = "terminal-as-administrator";
        assert!(asks(ConnType::FILE_TRANSFER, Some(FILES)) && asks(ConnType::TERMINAL, Some(TERMINAL)));
        for option in [None, Some(TERMINAL)] {
            assert!(!asks(ConnType::FILE_TRANSFER, option));
        }
        for option in [None, Some(FILES)] {
            assert!(!asks(ConnType::TERMINAL, option));
        }
    }

    #[test]
    fn windows_cpu_usage_seed_policy_is_video_only() {
        for (conn_type, expected) in [
            (ConnType::DEFAULT_CONN, true),
            (ConnType::VIEW_CAMERA, true),
            (ConnType::FILE_TRANSFER, false),
            (ConnType::TERMINAL, false),
            (ConnType::PORT_FORWARD, false),
            (ConnType::RDP, false),
        ] {
            assert_eq!(
                windows_viewer_cpu_usage_seed_required(conn_type),
                expected,
                "unexpected Windows CPU-usage seed policy for {conn_type:?}"
            );
        }
    }

    #[test]
    fn a_saved_computer_is_found_however_its_address_is_written() {
        isolate();
        // Nothing is saved, so the address gets its usual form.
        assert_eq!(PeerConfig::id_of("[2001:DB8::51]:21118"), "2001:db8::51");
        // This is how an earlier version saved it.
        let saved = "192.0.2.51:21118";
        PeerConfig::default().store(saved).unwrap();
        for address in ["192.0.2.51", saved, "::ffff:192.0.2.51"] {
            assert_eq!(PeerConfig::id_of(address), saved);
        }
        assert_eq!(PeerConfig::id_of("192.0.2.51:443"), "192.0.2.51:443");
        // Whoever has saved both keeps both.
        PeerConfig::default().store("192.0.2.51").unwrap();
        for id in ["192.0.2.51", saved] {
            assert_eq!(PeerConfig::id_of(id), id);
        }
        assert_eq!(PeerConfig::id_of("no address"), "no address");
    }

    #[test]
    fn a_silent_computer_gets_no_more_proofs_than_a_host_allows_guesses() {
        let start = std::time::Instant::now();
        let second = Duration::from_secs(1);
        let mut lost = LostProofs::default();
        // A train, where one after the other is lost. The window does not stand still.
        assert!((0..LostProofs::STORE).all(|number| lost.may_go(start + second * number)));
        // Two attempts side by side in each second, all day.
        let mut lost = LostProofs::default();
        let day = (0..24 * 3600).flat_map(|number| [start + second * number; 2]);
        let proofs = day.filter(|now| lost.may_go(*now)).count();
        assert!((2890..=2910).contains(&proofs), "{proofs}");

    }

    #[test]
    fn a_false_computer_that_lets_the_right_one_answer_now_and_then_gains_little() {
        let start = std::time::Instant::now();
        let mut lost = LostProofs::default();
        let mut proofs = 0;
        // Every 15 seconds one exchange goes through. Then the false one takes what it can get, but leaves
        // one proof for the next exchange, because an empty store would end this.
        for cycle in 0..24 * 3600 / 15 {
            let begin = start + Duration::from_secs(15) * cycle;
            if lost.may_go(begin) {
                lost.one_was_right(begin);
            }
            for moment in 1..100 {
                let now = begin + Duration::from_millis(150) * moment;
                let mut then = lost;
                if then.may_go(now) && then.may_go(now) {
                    proofs += usize::from(lost.may_go(now));
                }
            }
        }
        assert!((2_800..=5_900).contains(&proofs), "{proofs}");
    }

    #[test]
    fn a_right_proof_costs_nothing_however_often_the_line_goes_away() {
        let start = std::time::Instant::now();
        let mut lost = LostProofs::default();
        // A train for ten hours: in each minute the line goes away once, and one exchange gets lost.
        for minute in 0..600 {
            let now = start + Duration::from_secs(60) * minute;
            assert!(lost.may_go(now), "the lost one, minute {minute}");
            assert!(lost.may_go(now), "the right one, minute {minute}");
            lost.one_was_right(now);
        }
    }

    /// As when a browser loads a page through a tunnel, or when the network is back.
    #[tokio::test]
    async fn the_connections_of_a_tunnel_wait_for_each_other_and_none_fails() {
        let lost = Mutex::new(LostProofs::default());
        let most = std::sync::atomic::AtomicUsize::new(0);
        let under_way = std::sync::atomic::AtomicUsize::new(0);
        // Not only the first time: the store was filled a moment ago.
        for _ in 0..3 {
            let began = std::time::Instant::now();
            let connections = (0..128).map(|_| async {
                use std::sync::atomic::Ordering::Relaxed;
                assert!(LostProofs::turn(|now| lost.lock().unwrap().may_go(now)).await);
                most.fetch_max(under_way.fetch_add(1, Relaxed) + 1, Relaxed);
                tokio::time::sleep(Duration::from_millis(100)).await;
                under_way.fetch_sub(1, Relaxed);
                lost.lock().unwrap().one_was_right(std::time::Instant::now());
            });
            hbb_common::futures::future::join_all(connections).await;
            let took = began.elapsed();
            assert!(took < Duration::from_millis(1500), "{took:?}");
        }
        assert!(most.into_inner() <= 2 * LostProofs::STORE as usize);
        // When the others are lost, it does not wait for ever.
        while lost.lock().unwrap().may_go(std::time::Instant::now()) {}
        let began = std::time::Instant::now();
        assert!(!LostProofs::turn(|now| lost.lock().unwrap().may_go(now)).await);
        assert!(began.elapsed() < LostProofs::PATIENCE * 2);
    }

    #[test]
    fn the_viewer_tries_again_after_what_passes() {
        use std::io::{Error, ErrorKind};
        let lost = Error::new(ErrorKind::ConnectionReset, "Failed handshake (os error 104)");
        let name = Error::new(ErrorKind::Other, "failed to lookup address information");
        let refused = Error::from(ErrorKind::ConnectionRefused);
        for error in [
            lost.into(),
            hbb_common::anyhow::Error::from(name).context(Unreachable),
            hbb_common::anyhow::Error::from(refused).context(Unreachable),
            hbb_common::anyhow::anyhow!("The writer has ended"),
        ] {
            assert!(connection_error_passes(&error), "{error:?}");
        }
        let never = NotPossible("This is no address".to_owned()).into();
        assert!(!connection_error_passes(&never));
        assert!(host_reason_passes("The server restarts. The handshake failed manually."));
        assert!(!host_reason_passes(CLOSED_BY_HOST));
    }

    #[test]
    fn privacy_mode_switch_shows_the_host_and_not_the_saved_choice() {
        isolate();
        let mut h = handler("r-s15-privacy-mode-switch");
        h.update_config(|config| config.privacy_mode.v = true).unwrap();
        let toggles_to = |h: &mut LoginConfigHandler| {
            let msg = h.toggle_option("privacy-mode".to_owned()).0.unwrap();
            msg.misc().option().privacy_mode.enum_value().unwrap()
        };

        // Before the host has answered, the saved choice is asked for and not shown.
        assert!(h.asks_for_privacy_mode());
        assert!(!h.get_toggle_option("privacy-mode"));
        assert_eq!(toggles_to(&mut h), BoolOption::Yes);

        h.is_privacy_mode_on = true;
        assert!(h.get_toggle_option("privacy-mode"));
        assert_eq!(toggles_to(&mut h), BoolOption::No);

        h.is_privacy_mode_on = false;
        h.privacy_mode_ended_by_host = true;
        assert!(!h.asks_for_privacy_mode());
        assert!(!h.get_toggle_option("privacy-mode"));
        assert!(h.config.privacy_mode.v, "the saved choice must stay");
    }

    fn saved_file(id: &str) -> std::path::PathBuf {
        Config::path("peers").join(format!("{id}.toml"))
    }

    #[test]
    fn unreadable_settings_give_a_careful_session_that_works() {
        isolate();
        let id = "unreadable-settings";
        let mut config = PeerConfig::load(id).unwrap();
        config.view_only.v = true;
        config.store(id).unwrap();
        let healthy = std::fs::read(saved_file(id)).unwrap();
        std::fs::write(saved_file(id), "view_only = ").unwrap();

        let mut h = LoginConfigHandler::default();
        h.initialize(id.to_owned(), ConnType::DEFAULT_CONN, None);
        assert!(h.view_only.v && h.disable_clipboard.v && !h.enable_file_copy_paste.v);
        let notice = h.take_settings_notice().unwrap();
        assert!(notice.contains(saved_file(id).to_str().unwrap()), "{notice}");
        assert!(h.take_settings_notice().is_none(), "the user is told once");

        // Everything can be changed for the session, and the file stays as it is.
        let (sender, mut receiver) = viewer_command_channel();
        h.save_view_mode(ViewModeChange::ViewOnly(false), &sender).unwrap();
        assert!(receiver.commands.try_recv().is_ok());
        h.save_view_style("adaptive").unwrap();
        let (message, saved) = h.toggle_option("disable-clipboard".to_owned());
        saved.unwrap();
        assert!(message.is_some());
        h.handle_peer_info(&PeerInfo::new());
        assert_eq!(std::fs::read(saved_file(id)).unwrap(), b"view_only = ");

        // A reconnect keeps those changes until the file can be read again.
        h.retry_unread_settings();
        assert!(!h.view_only.v && !h.disable_clipboard.v && h.view_style == "adaptive");
        std::fs::write(saved_file(id), &healthy).unwrap();
        h.retry_unread_settings();
        assert!(h.view_only.v && h.take_settings_notice().is_none());
    }

    #[test]
    fn a_change_reaches_the_session_even_if_it_cannot_be_saved() {
        isolate();
        let id = "unsaved-change";
        let mut h = handler(id);
        h.config.view_only.v = true;
        h.config.store(id).unwrap();

        // Another window of the same host left view-only. A toggle here must not import that.
        PeerConfig::load_for_write(id)
            .and_then(|mut config| {
                config.view_only.v = false;
                config.store(id)
            })
            .unwrap();
        let (message, saved) = h.toggle_option("disable-clipboard".to_owned());
        saved.unwrap();
        let option = message.unwrap().misc().option().clone();
        assert_eq!(option.disable_clipboard.enum_value(), Ok(BoolOption::Yes));
        let file = PeerConfig::load(id).unwrap();
        assert!(h.config.view_only.v && !file.view_only.v && file.disable_clipboard.v);

        std::fs::write(saved_file(id), "damaged").unwrap();
        let (message, saved) = h.toggle_option("lock-after-session-end".to_owned());
        assert!(saved.is_err() && message.is_some());
        assert!(h.config.lock_after_session_end.v);
        assert_eq!(std::fs::read(saved_file(id)).unwrap(), b"damaged");
    }

    #[test]
    fn peer_info_does_not_choose_saved_keyboard_mode() {
        isolate();
        let id = "r-s15-keyboard-mode-empty";
        let mut h = handler(id);
        let mut pi = PeerInfo::new();
        pi.version = "1.2.0".to_owned();
        pi.platform = hbb_common::whoami::Platform::Windows.to_string();
        h.handle_peer_info(&pi);
        assert!(
            PeerConfig::load(id).unwrap().keyboard_mode.is_empty(),
            "peer metadata may influence runtime compatibility, not persisted keyboard_mode"
        );
    }

    #[test]
    fn peer_info_does_not_rewrite_saved_keyboard_mode() {
        isolate();
        let id = "r-s15-keyboard-mode-existing";
        let mut pre = PeerConfig::default();
        pre.keyboard_mode = KeyboardMode::Translate.to_string();
        pre.store(id).unwrap();
        let mut h = handler(id);
        let mut pi = PeerInfo::new();
        pi.version = "1.1.0".to_owned();
        pi.platform = hbb_common::whoami::Platform::Android.to_string();
        h.handle_peer_info(&pi);
        assert_eq!(
            PeerConfig::load(id).unwrap().keyboard_mode,
            KeyboardMode::Translate.to_string(),
            "peer metadata must not rewrite the operator-owned keyboard_mode preference"
        );
    }

    #[test]
    fn native_opus_packet_limit_is_bounded() {
        assert!(native_opus_packet_within_limit(
            MAX_NATIVE_OPUS_PACKET_BYTES
        ));
        assert!(!native_opus_packet_within_limit(
            MAX_NATIVE_OPUS_PACKET_BYTES + 1
        ));
    }

    #[test]
    fn native_opus_format_limit_is_bounded() {
        assert!(native_opus_format_within_limit(48000, 2));
        assert!(native_opus_format_within_limit(8000, 1));
        assert!(!native_opus_format_within_limit(96000, 2));
        assert!(!native_opus_format_within_limit(48000, 0));
        assert!(!native_opus_format_within_limit(48000, 3));
    }

    #[test]
    fn native_opus_format_admission_pins_first_format() {
        assert_eq!(
            native_opus_format_admission(None, 48000, 2),
            NativeOpusFormatAdmission::AcceptFirst
        );
        assert_eq!(
            native_opus_format_admission(Some(native_opus_format_key(48000, 2)), 48000, 2),
            NativeOpusFormatAdmission::Duplicate
        );
        assert_eq!(
            native_opus_format_admission(Some(native_opus_format_key(48000, 2)), 24000, 1),
            NativeOpusFormatAdmission::Changed
        );
    }

    #[test]
    fn native_video_unsupported_guard_blocks_marked_format() {
        let unsupported = vec![CodecFormat::VP8];

        assert!(native_video_format_locally_unsupported(
            &unsupported,
            CodecFormat::VP8
        ));
        assert!(native_video_format_locally_unsupported(
            &[],
            CodecFormat::AV1
        ));
        assert!(!native_video_format_locally_unsupported(
            &unsupported,
            CodecFormat::VP9
        ));
    }


    fn video_frame(display: i32) -> VideoFrame {
        let mut frame = VideoFrame::new();
        frame.display = display;
        frame
    }

    fn admit_video_frame(
        sender: &VideoMailboxSender,
        frame: VideoFrame,
        is_keyframe: bool,
    ) -> VideoFrameAdmission {
        sender.admit_received_frame(frame, is_keyframe, std::time::Instant::now())
    }

    fn queued_video_frame(item: VideoMailboxItem) -> QueuedVideoFrame {
        match item {
            VideoMailboxItem::Frame(frame) => frame,
            VideoMailboxItem::Control(_) => panic!("expected a queued video frame, got control"),
            VideoMailboxItem::RefreshRequired => {
                panic!("expected a queued video frame, got refresh")
            }
        }
    }

    #[test]
    fn r_s11ev_video_mailbox_requires_a_keyframe_before_deltas() {
        let (sender, _receiver) = video_mailbox();

        assert_eq!(
            admit_video_frame(&sender, video_frame(1), false),
            VideoFrameAdmission::RefreshRequired
        );
        assert_eq!(
            admit_video_frame(&sender, video_frame(2), false),
            VideoFrameAdmission::AwaitingKeyframe
        );
        assert_eq!(sender.pending_frames(), Some(0));
    }

    #[test]
    fn r_s11ev_video_mailbox_overflow_discards_the_gop_and_recovers_in_order() {
        let (sender, receiver) = video_mailbox();
        assert_eq!(
            admit_video_frame(&sender, video_frame(10), true),
            VideoFrameAdmission::Queued
        );
        for display in 11..(10 + VIDEO_FRAME_QUEUE_CAPACITY as i32) {
            assert_eq!(
                admit_video_frame(&sender, video_frame(display), false),
                VideoFrameAdmission::Queued
            );
        }
        assert_eq!(sender.pending_frames(), Some(VIDEO_FRAME_QUEUE_CAPACITY));

        assert_eq!(
            admit_video_frame(&sender, video_frame(99), false),
            VideoFrameAdmission::RefreshRequired
        );
        assert_eq!(sender.pending_frames(), Some(0));
        assert_eq!(
            admit_video_frame(&sender, video_frame(100), false),
            VideoFrameAdmission::AwaitingKeyframe
        );
        assert_eq!(
            admit_video_frame(&sender, video_frame(200), true),
            VideoFrameAdmission::Queued
        );
        assert_eq!(sender.pending_frames(), Some(1));

        let recovered = queued_video_frame(
            receiver
                .recv()
                .expect("the replacement keyframe must remain reachable"),
        );
        assert!(recovered.is_keyframe);
        assert_eq!(recovered.frame.display, 200);
        assert!(receiver.generation_is_current(recovered.generation));
    }

    #[test]
    fn r_s11ev_keyframe_supersession_preserves_control_order() {
        let (sender, receiver) = video_mailbox();
        assert_eq!(
            admit_video_frame(&sender, video_frame(1), true),
            VideoFrameAdmission::Queued
        );
        assert_eq!(
            admit_video_frame(&sender, video_frame(2), false),
            VideoFrameAdmission::Queued
        );
        assert_eq!(
            sender.admit_control(VideoControl::Reset),
            VideoControlAdmission::RefreshRequired
        );
        assert_eq!(
            admit_video_frame(&sender, video_frame(3), false),
            VideoFrameAdmission::AwaitingKeyframe
        );
        assert_eq!(
            admit_video_frame(&sender, video_frame(4), true),
            VideoFrameAdmission::Queued
        );

        assert!(matches!(
            receiver.recv(),
            Some(VideoMailboxItem::Control(VideoControl::Reset))
        ));
        let current = queued_video_frame(
            receiver
                .recv()
                .expect("the superseding keyframe must follow the retained control"),
        );
        assert!(current.is_keyframe);
        assert_eq!(current.frame.display, 4);
        assert_eq!(sender.pending_frames(), Some(0));
    }

    #[test]
    fn r_s11ev_superseded_generation_is_rejected_before_publication() {
        let (sender, receiver) = video_mailbox();
        assert_eq!(
            admit_video_frame(&sender, video_frame(1), true),
            VideoFrameAdmission::Queued
        );
        let old = queued_video_frame(
            receiver
                .recv()
                .expect("the first generation must be available"),
        );
        assert!(receiver.generation_is_current(old.generation));

        assert_eq!(
            admit_video_frame(&sender, video_frame(2), true),
            VideoFrameAdmission::Queued
        );
        assert!(
            !receiver.generation_is_current(old.generation),
            "the publication check must reject a generation already superseded by admission"
        );
        let replacement = queued_video_frame(
            receiver
                .recv()
                .expect("the replacement generation must be available"),
        );
        assert_ne!(old.generation, replacement.generation);
        assert!(receiver.generation_is_current(replacement.generation));
    }

    #[test]
    fn r_s11ev_equal_rate_recovery_leaves_no_unreachable_frame_backlog() {
        let (sender, receiver) = video_mailbox();
        assert_eq!(
            admit_video_frame(&sender, video_frame(0), true),
            VideoFrameAdmission::Queued
        );
        for display in 1..VIDEO_FRAME_QUEUE_CAPACITY as i32 {
            assert_eq!(
                admit_video_frame(&sender, video_frame(display), false),
                VideoFrameAdmission::Queued
            );
        }

        for expected in 0..64 {
            let queued = queued_video_frame(
                receiver
                    .recv()
                    .expect("every retained frame must be directly reachable"),
            );
            assert_eq!(queued.frame.display, expected);
            assert_eq!(
                admit_video_frame(
                    &sender,
                    video_frame(expected + VIDEO_FRAME_QUEUE_CAPACITY as i32),
                    false,
                ),
                VideoFrameAdmission::Queued
            );
            assert_eq!(sender.pending_frames(), Some(VIDEO_FRAME_QUEUE_CAPACITY));
        }

        for expected in 64..(64 + VIDEO_FRAME_QUEUE_CAPACITY as i32) {
            let queued = queued_video_frame(
                receiver
                    .recv()
                    .expect("the final retained frame must remain directly reachable"),
            );
            assert_eq!(queued.frame.display, expected);
        }
        assert_eq!(sender.pending_frames(), Some(0));
    }

    #[test]
    fn r_s11ev_receive_timestamp_survives_owned_admission() {
        let (sender, receiver) = video_mailbox();
        let worker = std::thread::spawn(|| {});
        let mut owned = OwnedVideoThread::new("receive-time-test", sender, worker);
        let received_at = std::time::Instant::now()
            .checked_sub(MAX_VIDEO_FRAME_QUEUE_AGE + Duration::from_millis(1))
            .expect("test instant");
        assert_eq!(
            owned.admit_received_frame(video_frame(1), true, received_at),
            VideoFrameAdmission::Queued
        );

        assert!(matches!(
            receiver.recv(),
            Some(VideoMailboxItem::RefreshRequired)
        ));
        assert_eq!(owned.pending_frames(), Some(0));
        assert_eq!(
            owned.admit_received_frame(
                video_frame(2),
                false,
                std::time::Instant::now(),
            ),
            VideoFrameAdmission::AwaitingKeyframe
        );
        let (_, worker) = owned.close().expect("owned worker");
        worker.join().expect("worker completion");
    }

    #[test]
    fn r_s11ev_a_frame_may_wait_one_second_for_the_decoder() {
        let received_at = std::time::Instant::now();
        assert!(video_frame_is_fresh(
            received_at,
            received_at + MAX_VIDEO_FRAME_QUEUE_AGE
        ));
        assert!(!video_frame_is_fresh(
            received_at,
            received_at + MAX_VIDEO_FRAME_QUEUE_AGE + Duration::from_nanos(1)
        ));
    }

    #[test]
    fn a_low_decode_rate_rises_again_within_a_second() {
        let start = std::time::Instant::now();
        let mut rate = DecodeRate::default();
        for _ in 0..3 {
            assert_eq!(rate.add(Duration::from_secs(5), start), None);
        }
        // 30 frames per second, of which one takes very long.
        let mut now = start;
        for index in 1..=10 {
            let decoded_in = Duration::from_millis(if index == 1 { 910 } else { 10 });
            now += Duration::from_millis(33);
            let expected = (index == 10).then_some(10);
            assert_eq!(rate.add(decoded_in, now), expected);
        }
        // The host now sends one frame per second, and each one is decoded quickly.
        now += Duration::from_secs(1);
        assert_eq!(rate.add(Duration::from_millis(10), now), Some(100));
        // A decoder that needs longer than a second for each frame.
        now += Duration::from_millis(1500);
        assert_eq!(rate.add(Duration::from_millis(1500), now), Some(0));
    }

    fn recording_control(start: bool) -> VideoControl {
        let writer = start.then(|| {
            let attempt = recording::RecordingAttempt::new(scrap::record::RecorderContext {
                server: false, id: "mailbox-test".to_owned(), dir: String::new(),
                display_idx: 0, camera: false,
            }, Arc::new(hbb_common::tokio::sync::Notify::new()));
            let writer = attempt.writer(0).expect("recording control reservation");
            attempt.stop();
            writer
        });
        VideoControl::RecordScreen(writer)
    }

    #[test]
    fn r_s11ev_explicit_refresh_clears_frames_but_preserves_controls() {
        let (sender, receiver) = video_mailbox();
        assert_eq!(
            admit_video_frame(&sender, video_frame(1), true),
            VideoFrameAdmission::Queued
        );
        assert_eq!(
            sender.admit_control(recording_control(true)),
            VideoControlAdmission::Accepted
        );
        assert_eq!(
            admit_video_frame(&sender, video_frame(2), false),
            VideoFrameAdmission::Queued
        );

        assert!(sender.begin_refresh());
        assert_eq!(sender.pending_frames(), Some(0));
        assert_eq!(
            admit_video_frame(&sender, video_frame(3), false),
            VideoFrameAdmission::AwaitingKeyframe
        );
        assert_eq!(
            admit_video_frame(&sender, video_frame(4), true),
            VideoFrameAdmission::Queued
        );
        assert!(matches!(
            receiver.recv(),
            Some(VideoMailboxItem::Control(VideoControl::RecordScreen(Some(_))))
        ));
        assert!(matches!(
            receiver.recv(),
            Some(VideoMailboxItem::Control(VideoControl::Reset))
        ));
        let recovered = queued_video_frame(
            receiver
                .recv()
                .expect("the post-refresh keyframe must follow the decoder reset"),
        );
        assert!(recovered.is_keyframe);
        assert_eq!(recovered.frame.display, 4);
    }

    #[test]
    fn r_s11ev_repeated_explicit_refresh_coalesces_the_decoder_reset_barrier() {
        let (sender, receiver) = video_mailbox();
        assert_eq!(
            admit_video_frame(&sender, video_frame(1), true),
            VideoFrameAdmission::Queued
        );

        assert!(sender.begin_refresh());
        assert!(sender.begin_refresh());
        {
            let state = sender.shared.state.lock().unwrap();
            assert_eq!(state.work.len(), 1);
            assert!(matches!(
                state.work.front(),
                Some(VideoWork::Control(VideoControl::Reset))
            ));
            assert_eq!(state.frame_count, 0);
            assert!(state.awaiting_keyframe);
        }
        assert!(matches!(
            receiver.recv(),
            Some(VideoMailboxItem::Control(VideoControl::Reset))
        ));
    }

    #[test]
    fn r_s11fn_repeated_decoder_resets_coalesce_without_dropping_the_barrier() {
        let (sender, receiver) = video_mailbox();
        assert_eq!(
            admit_video_frame(&sender, video_frame(1), true),
            VideoFrameAdmission::Queued
        );
        for index in 0..64 {
            let expected = if index == 0 {
                VideoControlAdmission::RefreshRequired
            } else {
                VideoControlAdmission::Accepted
            };
            assert_eq!(sender.admit_control(VideoControl::Reset), expected);
            let state = sender.shared.state.lock().unwrap();
            assert_eq!(state.work.len(), 1);
            assert_eq!(state.frame_count, 0);
        }
        assert_eq!(sender.pending_frames(), Some(0));
        assert_eq!(
            admit_video_frame(&sender, video_frame(2), false),
            VideoFrameAdmission::AwaitingKeyframe
        );
        assert_eq!(
            admit_video_frame(&sender, video_frame(3), true),
            VideoFrameAdmission::Queued
        );

        assert!(matches!(
            receiver.recv(),
            Some(VideoMailboxItem::Control(VideoControl::Reset))
        ));
        let recovered = queued_video_frame(
            receiver
                .recv()
                .expect("the post-reset keyframe must remain reachable"),
        );
        assert!(recovered.is_keyframe);
        assert_eq!(recovered.frame.display, 3);
    }

    #[test]
    fn r_s11fn_recording_control_is_latest_wins_at_its_exact_queue_position() {
        let (sender, receiver) = video_mailbox();
        assert_eq!(
            admit_video_frame(&sender, video_frame(1), true),
            VideoFrameAdmission::Queued
        );
        assert_eq!(
            sender.admit_control(recording_control(true)),
            VideoControlAdmission::Accepted
        );
        assert_eq!(
            admit_video_frame(&sender, video_frame(2), false),
            VideoFrameAdmission::Queued
        );
        for index in 0..64 {
            assert_eq!(
                sender.admit_control(recording_control(index % 2 == 0)),
                VideoControlAdmission::Accepted
            );
        }
        {
            let state = sender.shared.state.lock().unwrap();
            assert_eq!(state.work.len(), 3);
            assert_eq!(state.frame_count, 2);
        }

        assert_eq!(
            queued_video_frame(receiver.recv().expect("first frame"))
                .frame
                .display,
            1
        );
        assert_eq!(
            queued_video_frame(receiver.recv().expect("second frame"))
                .frame
                .display,
            2
        );
        assert!(matches!(
            receiver.recv(),
            Some(VideoMailboxItem::Control(VideoControl::RecordScreen(None)))
        ));
    }

    #[test]
    fn r_s11fn_mixed_controls_retain_exactly_two_semantic_items() {
        let (sender, receiver) = video_mailbox();
        for index in 0..64 {
            let reset_admission = if index == 0 {
                VideoControlAdmission::RefreshRequired
            } else {
                VideoControlAdmission::Accepted
            };
            assert_eq!(sender.admit_control(VideoControl::Reset), reset_admission);
            assert_eq!(
                sender.admit_control(recording_control(index % 2 == 0)),
                VideoControlAdmission::Accepted
            );
            let state = sender.shared.state.lock().unwrap();
            assert_eq!(state.work.len(), 2);
            assert_eq!(state.frame_count, 0);
        }
        assert_eq!(
            admit_video_frame(&sender, video_frame(7), true),
            VideoFrameAdmission::Queued
        );

        assert!(matches!(
            receiver.recv(),
            Some(VideoMailboxItem::Control(VideoControl::Reset))
        ));
        assert!(matches!(
            receiver.recv(),
            Some(VideoMailboxItem::Control(VideoControl::RecordScreen(None)))
        ));
        let recovered = queued_video_frame(
            receiver
                .recv()
                .expect("the independent frame must follow both semantic controls"),
        );
        assert!(recovered.is_keyframe);
        assert_eq!(recovered.frame.display, 7);
    }

    #[test]
    fn r_s11ev_close_releases_pending_work_and_wakes_the_worker() {
        let (sender, receiver) = video_mailbox();
        let (started_sender, started_receiver) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            started_sender.send(()).expect("start notification");
            receiver.recv()
        });
        started_receiver.recv().expect("worker start");

        sender.close();
        assert!(worker.join().expect("worker completion").is_none());
        assert_eq!(
            admit_video_frame(&sender, video_frame(1), true),
            VideoFrameAdmission::Closed
        );
        assert_eq!(
            sender.admit_control(VideoControl::Reset),
            VideoControlAdmission::Closed
        );
    }

    #[test]
    fn r_s11ev_sender_drop_wakes_a_waiting_receiver() {
        let (sender, receiver) = video_mailbox();
        let (started_sender, started_receiver) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            started_sender.send(()).expect("start notification");
            receiver.recv()
        });
        started_receiver.recv().expect("worker start");

        drop(sender);
        assert!(worker.join().expect("worker completion").is_none());
    }

    #[test]
    fn r_s11ev_receiver_drop_rejects_new_work() {
        let (sender, receiver) = video_mailbox();
        drop(receiver);

        assert_eq!(
            admit_video_frame(&sender, video_frame(1), true),
            VideoFrameAdmission::Closed
        );
        assert_eq!(
            sender.admit_control(VideoControl::Reset),
            VideoControlAdmission::Closed
        );
    }

    #[test]
    fn r_s11fo_closed_decoder_endpoint_is_not_an_empty_live_mailbox() {
        let (sender, receiver) = video_mailbox();
        assert_eq!(sender.pending_frames(), Some(0));
        assert_eq!(
            admit_video_frame(&sender, video_frame(1), true),
            VideoFrameAdmission::Queued
        );
        assert_eq!(sender.pending_frames(), Some(1));

        drop(receiver);

        assert_eq!(sender.pending_frames(), None);
        assert!(!sender.begin_refresh());
        assert_eq!(
            admit_video_frame(&sender, video_frame(2), true),
            VideoFrameAdmission::Closed
        );

        let worker = std::thread::spawn(|| {});
        let mut owned = OwnedVideoThread::new("closed-decoder-test", sender, worker);
        assert_eq!(owned.pending_frames(), None);
        assert!(!owned.begin_refresh());
        assert_eq!(
            owned.admit_received_frame(
                video_frame(3),
                true,
                std::time::Instant::now(),
            ),
            VideoFrameAdmission::Closed
        );
        let (_, worker) = owned.close().unwrap();
        worker.join().unwrap();

        struct WorkerUnwindSignal(mpsc::Sender<()>);

        impl Drop for WorkerUnwindSignal {
            fn drop(&mut self) {
                let _ = self.0.send(());
            }
        }

        let (panic_sender, panic_receiver) = video_mailbox();
        let (unwind_sender, unwind_receiver) = mpsc::channel();
        let panicked_worker = std::thread::spawn(move || {
            let _unwind_signal = WorkerUnwindSignal(unwind_sender);
            let _receiver = panic_receiver;
            panic!("deliberate decoder-worker unwind");
        });
        let mut panic_owned =
            OwnedVideoThread::new("panicked-decoder-test", panic_sender, panicked_worker);

        unwind_receiver.recv().expect("decoder worker unwound");
        assert_eq!(panic_owned.pending_frames(), None);
        assert!(!panic_owned.begin_refresh());
        assert_eq!(
            panic_owned.admit_received_frame(
                video_frame(4),
                true,
                std::time::Instant::now(),
            ),
            VideoFrameAdmission::Closed
        );
        let (_, panicked_worker) = panic_owned.close().unwrap();
        assert!(panicked_worker.join().is_err());
    }

    #[test]
    fn r_s11ev_generation_exhaustion_fails_closed() {
        let (sender, receiver) = video_mailbox();
        {
            let mut state = sender.shared.state.lock().unwrap();
            state.generation = u64::MAX;
            state.awaiting_keyframe = false;
        }
        assert_eq!(
            admit_video_frame(&sender, video_frame(1), true),
            VideoFrameAdmission::Closed
        );
        assert!(receiver.recv().is_none());
    }

    #[cfg(not(target_os = "ios"))]
    #[test]
    fn clipboard_leases_track_exact_network_rounds_without_stale_stop() {
        let mut leases = ClipboardLeaseSet::default();
        let first = leases.acquire().expect("first clipboard lease");
        let second = leases.acquire().expect("second clipboard lease");

        assert_eq!(
            leases.release(first),
            ClipboardLeaseRelease::Remaining,
            "one finished round must not stop another round's shared clipboard worker"
        );
        assert_eq!(
            leases.release(first),
            ClipboardLeaseRelease::Missing,
            "a stale duplicate release must not select a remaining round"
        );
        assert!(leases.contains(second));
        assert_eq!(
            leases.release(second),
            ClipboardLeaseRelease::Last,
            "the exact last active network round owns worker retirement"
        );

        let replacement = leases.acquire().expect("replacement clipboard lease");
        assert_ne!(replacement, second);
        assert_eq!(
            leases.release(second),
            ClipboardLeaseRelease::Missing,
            "an old round cannot retire a replacement after identity rotation"
        );
        assert!(leases.contains(replacement));
        assert_eq!(leases.release(replacement), ClipboardLeaseRelease::Last);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_hanging_sound_server_does_not_hold_up_the_end_of_a_session() {
        fn hanging() -> (OwnedMediaThread, mpsc::Sender<()>) {
            let (sender, receiver) = audio_mailbox();
            let (release, released) = mpsc::channel();
            let sound = OwnedMediaThread::start(sender, move || {
                while receiver.recv().is_some() {}
                let _ = released.recv();
            });
            (sound, release)
        }
        let hang = || *HANGING_SOUND_THREADS.lock().unwrap();

        // Usually the end waits for the thread, and then nothing is left.
        let (mut sound, release) = hanging();
        drop(release);
        sound.stop().await;
        drop(sound);
        assert_eq!(hang(), 0);

        let started = std::time::Instant::now();
        let (mut sound, first) = hanging();
        sound.stop().await;
        assert!(started.elapsed() < SOUND_END_TIMEOUT * 3);
        drop(sound);
        assert_eq!(hang(), 1);
        let others: Vec<_> = (1..MOST_HANGING_SOUND_THREADS).map(|_| hanging().1).collect();
        assert_eq!(hang(), MOST_HANGING_SOUND_THREADS);

        // Now a session has no sound, but it begins and ends.
        let (sender, receiver) = audio_mailbox();
        let mut silent = OwnedMediaThread::start(sender, move || drop(receiver));
        silent.stop().await;
        assert_eq!(hang(), MOST_HANGING_SOUND_THREADS);

        drop((first, others));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while hang() > 0 {
            assert!(std::time::Instant::now() < deadline, "the threads end once the server answers");
            hbb_common::tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    }

    fn login_port_forward_target(message: Message) -> (String, i32) {
        let login = match message.union {
            Some(message::Union::LoginRequest(login)) => login,
            _ => panic!("expected login request"),
        };
        match login.union {
            Some(login_request::Union::PortForward(target)) => (target.host, target.port),
            _ => panic!("expected port-forward login target"),
        }
    }

    #[test]
    fn concurrent_port_forward_targets_are_connection_owned() {
        let mut handler = handler("127.0.0.1");
        handler.conn_type = ConnType::PORT_FORWARD;
        let first = PortForwardTarget::new("database.internal".to_owned(), 5432).unwrap();
        let second = PortForwardTarget::new("cache.internal".to_owned(), 6379).unwrap();

        let first_login = handler.create_login_msg(Some(&first)).unwrap();
        let second_login = handler.create_login_msg(Some(&second)).unwrap();

        assert_eq!(
            login_port_forward_target(first_login),
            ("database.internal".to_owned(), 5432)
        );
        assert_eq!(
            login_port_forward_target(second_login),
            ("cache.internal".to_owned(), 6379)
        );
    }

    #[test]
    fn port_forward_target_validation_fails_closed() {
        assert!(PortForwardTarget::new(String::new(), 22).is_err());
        assert!(PortForwardTarget::new("localhost".to_owned(), 0).is_err());
        assert!(PortForwardTarget::new("localhost".to_owned(), 65536).is_err());
        assert!(PortForwardTarget::new("host name".to_owned(), 22).is_err());
        assert!(PortForwardTarget::new("host\tname".to_owned(), 22).is_err());
        assert!(PortForwardTarget::new("host\0name".to_owned(), 22).is_err());
        assert!(PortForwardTarget::new("2001:db8::1".to_owned(), 22).is_err());

        let max_dns = format!(
            "{}.{}.{}.{}",
            "a".repeat(63),
            "b".repeat(63),
            "c".repeat(63),
            "d".repeat(61)
        );
        assert_eq!(max_dns.len(), MAX_PORT_FORWARD_HOST_BYTES);
        assert!(PortForwardTarget::new(max_dns.clone(), 22).is_ok());
        assert!(PortForwardTarget::new(format!("x{max_dns}"), 22).is_err());

        let ipv6 = PortForwardTarget::new("[2001:0DB8:0:0::1]".to_owned(), 3389).unwrap();
        let ipv6_message = ipv6.to_message();
        assert_eq!(ipv6_message.host, "[2001:db8::1]");
        assert_eq!(
            format!("{}:{}", ipv6_message.host, ipv6_message.port),
            "[2001:db8::1]:3389"
        );
        assert_eq!(
            PortForwardTarget::new("Example.COM.".to_owned(), 443)
                .unwrap()
                .to_message()
                .host,
            "example.com"
        );

        let mut handler = handler("127.0.0.1");
        handler.conn_type = ConnType::RDP;
        assert!(handler.create_login_msg(None).is_err());
    }
}
