use std::{
    future::Future,
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant},
};

use crate::{
    client::{
        needs_user,
        network_return::{Keeper, Next},
        Client, Interface, PortForwardTarget, CLOSED_BY_HOST,
    },
    common::moving_kind,
};
#[cfg(windows)]
use std::process::Command;

use hbb_common::{
    anyhow::anyhow,
    bail,
    config::{MAX_OWNED_PORT_FORWARD_MAPPINGS, READ_TIMEOUT},
    futures::{FutureExt, SinkExt, StreamExt},
    log,
    message_proto::*,
    protobuf::Message as _,
    rendezvous_proto::ConnType,
    tcp::{self, moving::TUNNEL_MESSAGE},
    timeout,
    tokio::{
        self,
        net::TcpStream,
        sync::{mpsc, OwnedSemaphorePermit, Semaphore},
        task::JoinSet,
    },
    tokio_util::codec::{BytesCodec, Framed},
    tokio_util::sync::CancellationToken,
    ResultType, Stream,
};

const MAX_PORT_FORWARD_CONNECTIONS_PER_MAPPING: usize = 32;
const MAX_PORT_FORWARD_CONNECTIONS_PROCESS: usize = 128;
const PORT_FORWARD_OWNER_REAPER_CAPACITY: usize = MAX_OWNED_PORT_FORWARD_MAPPINGS;

enum PortForwardOwnerJoinRequest {
    OneOff {
        thread: std::thread::JoinHandle<ResultType<()>>,
        completed: tokio::sync::oneshot::Sender<ResultType<()>>,
    },
    Supervisor {
        thread: std::thread::JoinHandle<()>,
        completed: Option<tokio::sync::oneshot::Sender<Result<(), String>>>,
    },
}

struct AdmittedPortForwardOwnerJoin {
    request: PortForwardOwnerJoinRequest,
    permit: OwnedSemaphorePermit,
}

pub(crate) struct PortForwardMappingPermit {
    _permit: OwnedSemaphorePermit,
}

impl PortForwardMappingPermit {
    pub(crate) fn try_acquire() -> Result<Self, String> {
        match PROCESS_PORT_FORWARD_MAPPING_ADMISSION
            .clone()
            .try_acquire_owned()
        {
            Ok(permit) => Ok(Self { _permit: permit }),
            Err(tokio::sync::TryAcquireError::NoPermits) => Err(format!(
                "Port-forward mapping limit ({MAX_OWNED_PORT_FORWARD_MAPPINGS}) reached"
            )),
            Err(tokio::sync::TryAcquireError::Closed) => {
                Err("Port-forward mapping admission is closed".to_owned())
            }
        }
    }
}

lazy_static::lazy_static! {
    static ref PROCESS_PORT_FORWARD_ADMISSION: Arc<Semaphore> =
        Arc::new(Semaphore::new(MAX_PORT_FORWARD_CONNECTIONS_PROCESS));
    static ref PROCESS_PORT_FORWARD_MAPPING_ADMISSION: Arc<Semaphore> =
        Arc::new(Semaphore::new(MAX_OWNED_PORT_FORWARD_MAPPINGS));
    static ref PORT_FORWARD_OWNER_REAPER_ADMISSION: Arc<Semaphore> =
        Arc::new(Semaphore::new(PORT_FORWARD_OWNER_REAPER_CAPACITY));
    static ref PORT_FORWARD_OWNER_REAPER: std::sync::mpsc::SyncSender<AdmittedPortForwardOwnerJoin> = {
        let (sender, receiver) =
            std::sync::mpsc::sync_channel(PORT_FORWARD_OWNER_REAPER_CAPACITY);
        if std::thread::Builder::new()
            .name("rustdesk-port-forward-owner-reaper".to_owned())
            .spawn(move || run_port_forward_owner_reaper(receiver))
            .is_err()
        {
            std::process::abort();
        }
        sender
    };
}

fn run_port_forward_owner_reaper(receiver: std::sync::mpsc::Receiver<AdmittedPortForwardOwnerJoin>) {
    const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(50);
    let mut pending =
        Vec::<AdmittedPortForwardOwnerJoin>::with_capacity(PORT_FORWARD_OWNER_REAPER_CAPACITY);
    let mut input_open = true;
    loop {
        let mut index = 0;
        while index < pending.len() {
            let finished = match &pending[index].request {
                PortForwardOwnerJoinRequest::OneOff { thread, .. } => thread.is_finished(),
                PortForwardOwnerJoinRequest::Supervisor { thread, .. } => thread.is_finished(),
            };
            if !finished {
                index += 1;
                continue;
            }
            let AdmittedPortForwardOwnerJoin { request, permit } = pending.swap_remove(index);
            match request {
                PortForwardOwnerJoinRequest::OneOff { thread, completed } => {
                    let result = thread
                        .join()
                        .map_err(|_| anyhow!("Port-forward owner thread panicked"))
                        .and_then(|result| result);
                    // Completion also publishes recovered capacity to the waiting caller.
                    drop(permit);
                    let _ = completed.send(result);
                }
                PortForwardOwnerJoinRequest::Supervisor { thread, completed } => {
                    let result = thread
                        .join()
                        .map_err(|_| "Port-forward owner thread panicked".to_owned());
                    drop(permit);
                    if let Some(completed) = completed {
                        let _ = completed.send(result);
                    } else if let Err(err) = result {
                        log::error!("{}", err);
                    }
                }
            }
        }
        if !input_open {
            if pending.is_empty() {
                return;
            }
            std::thread::sleep(POLL_INTERVAL);
            continue;
        }
        let next = if pending.is_empty() {
            receiver
                .recv()
                .map_err(|_| std::sync::mpsc::RecvTimeoutError::Disconnected)
        } else {
            receiver.recv_timeout(POLL_INTERVAL)
        };
        match next {
            Ok(request) => pending.push(request),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => input_open = false,
        }
    }
}

fn handoff_port_forward_owner(request: PortForwardOwnerJoinRequest) {
    // One permit covers queueing, pending ownership and the exact native join.
    let permit = match PORT_FORWARD_OWNER_REAPER_ADMISSION
        .clone()
        .try_acquire_owned()
    {
        Ok(permit) => permit,
        Err(_) => std::process::abort(),
    };
    let request = AdmittedPortForwardOwnerJoin { request, permit };
    if let Err(_owned_request) = PORT_FORWARD_OWNER_REAPER.try_send(request) {
        std::process::abort();
    }
}

pub(crate) fn ensure_port_forward_owner_reaper() {
    lazy_static::initialize(&PORT_FORWARD_OWNER_REAPER);
}

pub(crate) async fn join_port_forward_supervisor_off_runtime(
    thread: std::thread::JoinHandle<()>,
) -> Result<(), String> {
    let (completed, result) = tokio::sync::oneshot::channel();
    handoff_port_forward_owner(PortForwardOwnerJoinRequest::Supervisor {
        thread,
        completed: Some(completed),
    });
    result
        .await
        .map_err(|_| "Port-forward owner reaper dropped its result".to_owned())?
}

pub(crate) fn reap_port_forward_supervisor(thread: std::thread::JoinHandle<()>) {
    handoff_port_forward_owner(PortForwardOwnerJoinRequest::Supervisor {
        thread,
        completed: None,
    });
}

#[derive(Clone)]
pub(crate) struct PortForwardControl {
    close: CancellationToken,
    launch_rdp: mpsc::Sender<()>,
}

pub(crate) struct PortForwardControlReceiver {
    close: CancellationToken,
    launch_rdp: mpsc::Receiver<()>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RdpLaunchRequest {
    Queued,
    Coalesced,
}

pub(crate) fn port_forward_control() -> (PortForwardControl, PortForwardControlReceiver) {
    let close = CancellationToken::new();
    let (launch_rdp, receiver) = mpsc::channel(1);
    (
        PortForwardControl {
            close: close.clone(),
            launch_rdp,
        },
        PortForwardControlReceiver {
            close,
            launch_rdp: receiver,
        },
    )
}

impl PortForwardControl {
    pub(crate) fn close(&self) {
        self.close.cancel();
    }

    pub(crate) fn launch_rdp(&self) -> Result<RdpLaunchRequest, String> {
        match self.launch_rdp.try_send(()) {
            Ok(()) => Ok(RdpLaunchRequest::Queued),
            Err(mpsc::error::TrySendError::Full(())) => Ok(RdpLaunchRequest::Coalesced),
            Err(mpsc::error::TrySendError::Closed(())) => {
                Err("Port-forward mapping is closed".to_owned())
            }
        }
    }
}

impl PortForwardControlReceiver {
    #[cfg(test)]
    pub(crate) async fn wait_closed(mut self) {
        loop {
            tokio::select! {
                _ = self.close.cancelled() => return,
                launch = self.launch_rdp.recv() => {
                    if launch.is_none() {
                        return;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
struct TestMappingAdmission {
    semaphore: Arc<Semaphore>,
}

#[cfg(test)]
impl TestMappingAdmission {
    fn new(limit: usize) -> Self {
        Self {
            semaphore: Arc::new(Semaphore::new(limit)),
        }
    }

    fn try_acquire(&self) -> Option<OwnedSemaphorePermit> {
        self.semaphore.clone().try_acquire_owned().ok()
    }
}

fn rdp_endpoint_arg(port: u16) -> String {
    format!("/v:localhost:{}", port)
}

fn rdp_launch_args(port: u16, keeps_nothing: bool) -> Vec<String> {
    let mut args = vec![rdp_endpoint_arg(port), "/prompt".to_owned()];
    if keeps_nothing {
        // Otherwise Windows keeps pieces of the picture of the other computer in the account.
        args.push("/public".to_owned());
    }
    args
}

#[cfg(windows)]
fn run_rdp(port: u16) -> ResultType<()> {
    let mstsc = crate::platform::windows::trusted_system_tool_path("mstsc.exe")?;
    Command::new(&mstsc).args(rdp_launch_args(port, hbb_common::config::keeps_nothing())).spawn()?;
    Ok(())
}

#[cfg(not(windows))]
fn run_rdp(port: u16) -> ResultType<()> {
    log::info!(
        "RDP helper launch is Windows-only; connect a local RDP client to 127.0.0.1:{}",
        port
    );
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TunnelPhase {
    ConnectAndKey,
    Login,
    Relay,
}

struct TunnelAdmission {
    mapping: Arc<Semaphore>,
    process: Arc<Semaphore>,
}

struct TunnelPermits {
    _mapping: OwnedSemaphorePermit,
    _process: OwnedSemaphorePermit,
}

impl TunnelAdmission {
    fn new() -> Self {
        Self {
            mapping: Arc::new(Semaphore::new(MAX_PORT_FORWARD_CONNECTIONS_PER_MAPPING)),
            process: PROCESS_PORT_FORWARD_ADMISSION.clone(),
        }
    }

    fn try_admit(&self) -> Option<TunnelPermits> {
        let mapping = match self.mapping.clone().try_acquire_owned() {
            Ok(permit) => permit,
            Err(tokio::sync::TryAcquireError::NoPermits) => return None,
            Err(tokio::sync::TryAcquireError::Closed) => {
                log::error!("port-forward mapping admission semaphore is closed");
                return None;
            }
        };
        let process = match self.process.clone().try_acquire_owned() {
            Ok(permit) => permit,
            Err(tokio::sync::TryAcquireError::NoPermits) => return None,
            Err(tokio::sync::TryAcquireError::Closed) => {
                log::error!("process port-forward admission semaphore is closed");
                return None;
            }
        };
        Some(TunnelPermits {
            _mapping: mapping,
            _process: process,
        })
    }

    #[cfg(test)]
    fn for_test(mapping_limit: usize, process: Arc<Semaphore>) -> Self {
        Self {
            mapping: Arc::new(Semaphore::new(mapping_limit)),
            process,
        }
    }
}

async fn cancellable_phase<T, F>(
    cancellation: &CancellationToken,
    phase: TunnelPhase,
    future: F,
) -> ResultType<Option<T>>
where
    F: Future<Output = ResultType<T>>,
{
    tokio::select! {
        biased;
        _ = cancellation.cancelled() => {
            log::debug!("port-forward task cancelled during {:?}", phase);
            Ok(None)
        }
        result = future => result.map(Some),
    }
}

type ConnectionTaskResult = (SocketAddr, ResultType<()>);

async fn drain_join_set<T: 'static, F>(tasks: &mut JoinSet<T>, mut on_join: F)
where
    F: FnMut(Result<T, tokio::task::JoinError>),
{
    while let Some(completed) = tasks.join_next().await {
        on_join(completed);
    }
}

fn reap_ready_tasks<T: 'static, F>(tasks: &mut JoinSet<T>, mut on_join: F) -> usize
where
    F: FnMut(Result<T, tokio::task::JoinError>),
{
    let mut reaped = 0;
    while let Some(completed) = tasks.try_join_next() {
        on_join(completed);
        reaped += 1;
    }
    reaped
}

async fn relay_after_authorization<S, Setup, Relay, RelayFuture>(
    setup: Setup,
    relay: Relay,
) -> ResultType<()>
where
    Setup: Future<Output = ResultType<Option<S>>>,
    Relay: FnOnce(S) -> RelayFuture,
    RelayFuture: Future<Output = ResultType<()>>,
{
    let Some(stream) = setup.await? else {
        return Ok(());
    };
    relay(stream).await
}

/// The session of a connection could not go on after the network was away.
#[derive(Debug)]
struct SessionLost(String);

impl std::fmt::Display for SessionLost {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for SessionLost {}

/// The window asks for the password already.
#[derive(Debug)]
struct PasswordAsked(String);

impl std::fmt::Display for PasswordAsked {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for PasswordAsked {}

const AWAY_FOR_TOO_LONG: &str = "The connections in the tunnel have ended, because the remote computer was away for too long or has restarted. New ones work as soon as it answers.";
/// All connections of a tunnel lose their sessions for the same reason and at about the same time.
const TELL_AGAIN_AFTER: Duration = Duration::from_secs(60);

/// `told` is when the person was told of a lost session the last time.
fn report_connection_result(
    interface: &impl Interface,
    told: &mut Option<Instant>,
    result: Result<ConnectionTaskResult, tokio::task::JoinError>,
) {
    match result {
        Ok((addr, Ok(()))) => log::info!("connection from {:?} closed", addr),
        Ok((addr, Err(err))) => {
            log::warn!("port-forward connection from {:?} failed: {}", addr, err);
            if err.is::<PasswordAsked>() {
                return;
            }
            if needs_user(&err) {
                // The tunnel stays open. Its next connection works when the user has tried again or changed the settings.
                interface.msgbox("proxy-needs-user", "Proxy", &err.to_string(), "");
                return;
            }
            if err.is::<SessionLost>() {
                if told.map_or(false, |at| at.elapsed() < TELL_AGAIN_AFTER) {
                    return;
                }
                *told = Some(Instant::now());
            }
            interface.msgbox("error", "Error", &err.to_string(), "");
        }
        Err(err) => {
            log::error!("port-forward connection task failed: {}", err);
            interface.msgbox(
                "error",
                "Error",
                &format!("Port-forward connection task failed: {err}"),
                "",
            );
        }
    }
}

// R-F1/R-D6/R-S5/PF-1..PF-5: one mapping owns its exclusive listener, immutable
// target, cancellation domain, and every setup/relay task. Local application bytes are not read
// until PeerInfo authorizes the connection; mapping shutdown cancels and joins all accepted work.
pub(crate) async fn listen_one_off(
    id: String,
    port: i32,
    interface: impl Interface,
    control: PortForwardControlReceiver,
    remote_host: String,
    remote_port: i32,
) -> ResultType<()> {
    if !(1..=u16::MAX as i32).contains(&port) {
        bail!("Invalid local port-forward port");
    }
    ensure_port_forward_owner_reaper();
    let mapping_permit = PortForwardMappingPermit::try_acquire().map_err(|err| anyhow!(err))?;
    let thread = std::thread::Builder::new()
        .name("rustdesk-port-forward-one-off".to_owned())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|err| anyhow!("Failed to create port-forward runtime: {err}"))?;
            runtime.block_on(async move {
                let listener =
                    PreparedPortForwardListener::bind(port, remote_host, remote_port).await?;
                listen_admitted(id, interface, control, listener, &mapping_permit).await
            })
        })
        .map_err(|err| anyhow!("Failed to start port-forward owner thread: {err}"))?;
    join_one_off_owner_off_runtime(thread).await
}

async fn join_one_off_owner_off_runtime(
    thread: std::thread::JoinHandle<ResultType<()>>,
) -> ResultType<()> {
    let (completed, result) = tokio::sync::oneshot::channel();
    handoff_port_forward_owner(PortForwardOwnerJoinRequest::OneOff { thread, completed });
    result
        .await
        .map_err(|_| anyhow!("Port-forward owner reaper dropped its result"))?
}

pub(crate) struct PreparedPortForwardListener {
    listener: tokio::net::TcpListener,
    target: PortForwardTarget,
    addr: SocketAddr,
    is_rdp: bool,
}

impl PreparedPortForwardListener {
    pub(crate) async fn bind(port: i32, remote_host: String, remote_port: i32) -> ResultType<Self> {
        let target = PortForwardTarget::new(remote_host, remote_port)?;
        let listener = tcp::new_exclusive_listener(format!("127.0.0.1:{}", port)).await?;
        let addr = listener.local_addr()?;
        log::info!("listening on port {:?}", addr);
        if port == 0 {
            run_rdp(addr.port())?;
        }
        Ok(Self {
            listener,
            target,
            addr,
            is_rdp: port == 0,
        })
    }
}

/// So many failures of accept() without a connection in between, within some seconds, come from the listener itself.
/// The owner has to hear of it, because the tunnel looks open while no program can connect.
const MAX_LISTENER_FAILURES: u32 = 100_000;

fn listener_has_failed(err: &std::io::Error, failures: &mut u32) -> bool {
    // A lack of descriptors or memory passes, however long it takes.
    if crate::server::accept_error_is_exhaustion(err) {
        return false;
    }
    *failures = failures.saturating_add(1);
    *failures >= MAX_LISTENER_FAILURES
}

pub(crate) async fn listen_admitted(
    id: String,
    interface: impl Interface,
    control: PortForwardControlReceiver,
    listener: PreparedPortForwardListener,
    _mapping_permit: &PortForwardMappingPermit,
) -> ResultType<()> {
    let PreparedPortForwardListener {
        listener,
        target,
        addr,
        is_rdp,
    } = listener;
    let cancellation = CancellationToken::new();
    let admission = TunnelAdmission::new();
    let mut tasks = JoinSet::<ConnectionTaskResult>::new();
    let mut control = control;
    let mut told = None;
    let mut accept_failures = 0u32;
    let mut listener_failures = 0u32;
    let listener_result = loop {
        if control.close.is_cancelled() {
            break Ok(());
        }
        match control.launch_rdp.try_recv() {
            Ok(()) => {
                if let Err(err) = run_rdp(addr.port()) {
                    log::error!("failed to launch RDP client: {}", err);
                    interface.msgbox("error", "Error", &err.to_string(), "");
                }
            }
            Err(mpsc::error::TryRecvError::Disconnected) => break Ok(()),
            Err(mpsc::error::TryRecvError::Empty) => {}
        }
        reap_ready_tasks(&mut tasks, |completed| {
            report_connection_result(&interface, &mut told, completed)
        });
        tokio::select! {
            biased;
            _ = control.close.cancelled() => break Ok(()),
            launch = control.launch_rdp.recv() => {
                let Some(()) = launch else {
                    break Ok(());
                };
                if let Err(err) = run_rdp(addr.port()) {
                    log::error!("failed to launch RDP client: {}", err);
                    interface.msgbox("error", "Error", &err.to_string(), "");
                }
            }
            completed = tasks.join_next(), if !tasks.is_empty() => {
                if let Some(completed) = completed {
                    report_connection_result(&interface, &mut told, completed);
                }
            }
            accepted = listener.accept() => {
                let (forward, peer_addr) = match accepted {
                    Ok(accepted) => accepted,
                    // A program that resets its connection early causes one on Windows. The others go on.
                    Err(err) => {
                        if listener_has_failed(&err, &mut listener_failures) {
                            break Err(anyhow!("port-forward listener accept failed: {err}"));
                        }
                        let pause = crate::direct_service::pause_after_accept_error(&err, &mut accept_failures);
                        if accept_failures.is_power_of_two() {
                            log::warn!("a connection to the tunnel at {addr} was not accepted ({accept_failures} in a row): {err}");
                        }
                        if let Some(pause) = pause {
                            tokio::select! {
                                biased;
                                _ = control.close.cancelled() => break Ok(()),
                                _ = tokio::time::sleep(pause) => {}
                            }
                        }
                        continue;
                    }
                };
                accept_failures = 0;
                listener_failures = 0;
                let Some(permits) = admission.try_admit() else {
                    log::warn!(
                        "rejecting local port-forward connection from {:?}: active connection limit reached",
                        peer_addr
                    );
                    drop(forward);
                    continue;
                };
                log::info!("new connection from {:?}", peer_addr);
                let id = id.clone();
                let target = target.clone();
                let interface = interface.clone();
                let task_cancellation = cancellation.clone();
                tasks.spawn(async move {
                    let _permits = permits;
                    let result = serve_connection(
                        id,
                        target,
                        is_rdp,
                        interface,
                        forward,
                        task_cancellation,
                    )
                    .await;
                    (peer_addr, result)
                });
            }
        }
    };

    cancellation.cancel();
    drop(listener);
    drain_join_set(&mut tasks, |completed| {
        report_connection_result(&interface, &mut told, completed)
    })
    .await;
    listener_result
}

async fn serve_connection(
    id: String,
    target: PortForwardTarget,
    is_rdp: bool,
    interface: impl Interface,
    forward: TcpStream,
    cancellation: CancellationToken,
) -> ResultType<()> {
    let setup_interface = interface.clone();
    let relay_interface = interface.clone();
    let setup_cancellation = cancellation.clone();
    let setup = async move {
        let result = connect_and_login(
            &id,
            setup_interface.clone(),
            target,
            is_rdp,
            &setup_cancellation,
        )
        .await;
        match result {
            // It has a message of its own.
            Err(err) if needs_user(&err) => Err(err),
            Err(err) if setup_interface.on_unowned_establish_connection_error(&err) => {
                Err(PasswordAsked(err.to_string()).into())
            }
            result => result,
        }
    };
    relay_after_authorization(setup, |stream| async move {
        // Creating the framed local reader only after PeerInfo is the PF-5 admission boundary. Before
        // this point the OS socket receive buffer is the only bounded buffering for local application data.
        let forward = Framed::new(forward, BytesCodec::new());
        run_forward(forward, stream, relay_interface, &cancellation).await
    })
    .await
}

async fn connect_and_login(
    id: &str,
    interface: impl Interface,
    target: PortForwardTarget,
    is_rdp: bool,
    cancellation: &CancellationToken,
) -> ResultType<Option<Stream>> {
    let conn_type = if is_rdp {
        ConnType::RDP
    } else {
        ConnType::PORT_FORWARD
    };
    let Some((mut stream, _stream_type)) = cancellable_phase(
        cancellation,
        TunnelPhase::ConnectAndKey,
        Client::start_port_forward(id, conn_type, target, interface.clone()),
    )
    .await?
    else {
        return Ok(None);
    };
    // R-S5 note / R-S13 (§4.4): the fork's direct-IP initiator MUST tunnel only over a PAKE-keyed
    // stream. `Client::start`/`_start` already key and assert is_secured, but assert AGAIN here —
    // before a single tunnelled byte, at the exact choke where the raw relay begins — and abort
    // fail-closed otherwise. A forward that rode an unkeyed stream would put the RDP/port-forward
    // payload on the wire in plaintext, exactly the leak R-A9 forbids.
    if !stream.is_secured() {
        bail!("R-S5/R-S13: refusing to port-forward over an unkeyed stream (fail-closed)");
    }

    let login = async move {
        let mut received = false;
        loop {
            match timeout(READ_TIMEOUT, stream.next()).await {
                Err(_) => {
                    bail!("Timeout");
                }
                Ok(Some(Ok(bytes))) => {
                    if !received {
                        received = true;
                    }
                    let msg_in = Message::parse_from_bytes(&bytes)?;
                    match msg_in.union {
                        Some(message::Union::LoginResponse(lr)) => match lr.union {
                            Some(login_response::Union::Error(err)) => {
                                if !interface.handle_login_error(&err) {
                                    return Ok((false, stream));
                                }
                            }
                            Some(login_response::Union::PeerInfo(pi)) => {
                                if lr.can_move {
                                    stream.tcp().move_as_viewer(moving_kind::TUNNEL)?;
                                }
                                interface.handle_peer_info(pi);
                                return Ok((true, stream));
                            }
                            _ => {}
                        },
                        // R-F1/R-S5/R-A9: do NOT reply to a latency-probe TestDelay in port-forward
                        // mode. The box switches to the raw tunnel relay the instant it authorizes
                        // (connection.rs breaks to try_port_forward_loop), so a TestDelay reply sent
                        // afterwards would be relayed as DATA into the forwarded (RDP) stream and
                        // corrupt it. The port-forward viewer commits to the tunnel and silently drops
                        // TestDelay (a port forward has no video QoS to tune). The frame is still
                        // consumed here (read + dropped), so it never leaks into run_forward either.
                        Some(message::Union::TestDelay(_t)) => {}
                        _ => {}
                    }
                }
                Ok(Some(Err(err))) => {
                    bail!("Connection closed: {}", err);
                }
                _ => {
                    bail!("Reset by the peer");
                }
            }
        }
    };
    match cancellable_phase(cancellation, TunnelPhase::Login, login).await? {
        Some((true, stream)) => Ok(Some(stream)),
        Some((false, _)) | None => Ok(None),
    }
}

// The raw relay: shuttle bytes between the LOCAL socket (`forward`, plaintext to the operator's RDP /
// port-forward client) and the KEYED session `stream`. `send_bytes` SEALS on the keyed stream, so the
// wire bytes are ciphertext (R-A9); `stream.next()` yields already-DECRYPTED frames. No `set_raw` —
// the secretbox rides the whole tunnel end-to-end.
pub(crate) async fn run_forward(
    forward: Framed<TcpStream, BytesCodec>,
    stream: Stream,
    interface: impl Interface,
    cancellation: &CancellationToken,
) -> ResultType<()> {
    log::info!("new port forwarding connection started");
    let program = hbb_common::tcp::ProgramEnd::of(forward.get_ref())?;
    let (writer, mut reader) = forward.split();
    let mut local_writer = Some(writer);
    let mut local_read_closed = false;
    let pending_write = None;
    tokio::pin!(pending_write);
    let mut stream = stream;
    let mut keeper = Keeper::new(ConnType::PORT_FORWARD);
    let signals = stream.signals();
    stream.tcp().expect_at_most(TUNNEL_MESSAGE);
    let relay = async {
        loop {
            // Read EOF retires the relay only after its admitted local write completes, and after the host has all
            // that the program had sent, however slow the network is, or away.
            let is_ending = local_read_closed && local_writer.is_some();
            if is_ending {
                stream.tcp().say_end();
                if signals.is_delivered() && !stream.is_lost() {
                    program.is_whole();
                    return stream.flush_writer().await;
                }
            }
            let takes_message = local_writer.is_some();
            let last = stream.remote_addr();
            let find = || Client::find_again(interface.clone(), last).boxed();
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
                _ = signals.moved() => {}
                _ = signals.delivered(), if is_ending && !signals.is_delivered() => {}
                // The program waits while the session keeps enough of it for the next connection.
                res = async {
                    signals.room().await;
                    reader.next().await
                }, if !local_read_closed => {
                    match res {
                        Some(Ok(bytes)) => stream.send_bytes(bytes.into()).await?,
                        Some(Err(err)) => return Err(anyhow!("local tunnel read failed: {err}")),
                        None => local_read_closed = true,
                    }
                },
                next = keeper.next(&mut stream, takes_message, find) => {
                    let res = match next {
                        Next::Read(res) => res,
                        Next::LogIn => return Err(SessionLost(AWAY_FOR_TOO_LONG.to_owned()).into()),
                        Next::Ended => return Err(SessionLost(CLOSED_BY_HOST.to_owned()).into()),
                        Next::Failed(err) if needs_user(&err) => return Err(err),
                        Next::Failed(err) => return Err(SessionLost(err.to_string()).into()),
                    };
                    match res {
                        Some(Ok(bytes)) => {
                            let Some(mut writer) = local_writer.take() else {
                                bail!("Local tunnel writer is unavailable");
                            };
                            // One owned write bounds incoming retention without stalling reads
                            // from the local application in the opposite direction.
                            pending_write.set(Some(async move {
                                writer.send(bytes).await
                                    .map_err(|err| anyhow!("local tunnel write failed: {err}"))?;
                                Ok::<_, hbb_common::anyhow::Error>(writer)
                            }));
                        }
                        Some(Err(err)) => return Err(anyhow!("remote tunnel read failed: {err}")),
                        None => {
                            program.is_whole();
                            return Ok(());
                        }
                    }
                }
            }
        }
    };
    let result = cancellable_phase(cancellation, TunnelPhase::Relay, relay).await;
    // Otherwise the host waits for this viewer to come back, and keeps its program waiting.
    if let Err(error) = stream.flush_writer().await {
        log::debug!("The host does not learn that a tunnel is closed: {error}");
    }
    result.map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    #[test]
    fn rdp_launch_only_passes_endpoint_and_prompt() {
        assert_eq!(
            rdp_launch_args(3389, false),
            ["/v:localhost:3389".to_owned(), "/prompt".to_owned()]
        );
        assert_eq!(rdp_launch_args(3389, true)[2..], ["/public"]);
    }

    async fn assert_phase_cancellation(phase: TunnelPhase) {
        let cancellation = CancellationToken::new();
        let task_cancellation = cancellation.clone();
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            cancellable_phase(&task_cancellation, phase, async move {
                entered_tx
                    .send(())
                    .expect("phase-entry observer must remain alive");
                std::future::pending::<ResultType<()>>().await
            })
            .await
        });
        entered_rx.await.expect("phase must start");
        cancellation.cancel();
        assert!(task
            .await
            .expect("phase task must join")
            .expect("cancellation is not an error")
            .is_none());
    }

    #[tokio::test]
    async fn cancellation_covers_connect_keying_login_and_relay() {
        assert_phase_cancellation(TunnelPhase::ConnectAndKey).await;
        assert_phase_cancellation(TunnelPhase::Login).await;
        assert_phase_cancellation(TunnelPhase::Relay).await;
    }

    /// The question for the password was closed at once by a message with the same text and no field, and the answer
    /// waited for ever for the thread of the tunnel.
    #[cfg(all(feature = "flutter", target_os = "linux"))]
    #[test]
    fn a_tunnel_without_a_password_only_asks_for_it_and_goes_on_with_the_answer() {
        use crate::{ui_session_interface::Session, viewer_pipeline_smoke_tests::ViewerPipelineUi};
        use std::{io::Read, net::TcpStream, time::Instant};
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let session = Session::<ViewerPipelineUi>::default();
        {
            let mut lc = session.lc.write().unwrap();
            lc.initialize("127.0.0.1:1".to_owned(), ConnType::PORT_FORWARD, None);
            lc.add_port_forward(&(port.into(), "localhost".to_owned(), 80)).unwrap();
        }
        assert!(session.start_io_thread().unwrap());
        // The tunnel closes the connection of a program that it cannot serve.
        let use_it = || {
            let begun = Instant::now();
            let mut program = loop {
                match TcpStream::connect(("127.0.0.1", port)) {
                    Ok(program) => break program,
                    Err(error) => assert!(begun.elapsed() < Duration::from_secs(5), "{error}"),
                }
                std::thread::sleep(Duration::from_millis(10));
            };
            program.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
            let _ = program.read(&mut [0; 1]);
            std::thread::sleep(Duration::from_millis(100));
        };
        use_it();
        let shown = session.ui_handler.message_box().expect("a question");
        assert!(shown.contains("Enter the password"), "{shown}");
        assert_eq!(session.ui_handler.message_boxes(), 1);

        let round = session.require_credential_replacement().expect("it is still open");
        let (answered, answer) = std::sync::mpsc::channel();
        let asked = session.clone();
        std::thread::spawn(move || {
            let entered = |round| asked.set_connect_password_and_reconnect(round, "secret".to_owned(), false);
            answered.send((entered(round), entered(round))).unwrap();
        });
        let answer = answer.recv_timeout(Duration::from_secs(5)).expect("the window does not freeze");
        assert_eq!(answer, (true, false), "a question has one answer");
        // The same tunnel tries it: nobody is at that address, but the password is not missing any more.
        use_it();
        let shown = session.ui_handler.message_box().expect("another message");
        assert!(!shown.contains("Enter the password"), "{shown}");
        assert!(session.close_and_join());
    }

    #[cfg(all(feature = "flutter", target_os = "linux"))]
    #[tokio::test]
    async fn a_failed_accept_does_not_end_the_tunnel() {
        use crate::{ui_session_interface::Session, viewer_pipeline_smoke_tests::ViewerPipelineUi};
        use hbb_common::{libc, tokio::io::AsyncReadExt};

        let session = Session::<ViewerPipelineUi>::default();
        session.lc.write().unwrap().initialize("127.0.0.1:1".to_owned(), ConnType::PORT_FORWARD, None);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let target = PortForwardTarget::new("localhost".to_owned(), 80).unwrap();
        let listener = PreparedPortForwardListener { listener, target, addr, is_rdp: false };
        let mut program = TcpStream::connect(addr).await.unwrap();
        let (control, receiver) = port_forward_control();
        let permit = PortForwardMappingPermit::try_acquire().unwrap();

        // As long as this process gets no descriptor, each accept() fails.
        let mut limits = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limits) }, 0);
        let none = libc::rlimit { rlim_cur: 0, ..limits };
        assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &none) }, 0);
        let tunnel = tokio::spawn(async move {
            listen_admitted("127.0.0.1:1".to_owned(), session, receiver, listener, &permit).await
        });
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limits) }, 0);
        assert!(!tunnel.is_finished(), "{:?}", tunnel.await);

        // The tunnel takes the connection now, and closes it because it has no password.
        let end = tokio::time::timeout(Duration::from_secs(20), program.read(&mut [0; 1])).await;
        assert!(matches!(end, Ok(Ok(0) | Err(_))), "{end:?}");
        control.close();
        tokio::time::timeout(Duration::from_secs(5), tunnel).await.unwrap().unwrap().unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_lack_of_resources_never_ends_a_tunnel() {
        use hbb_common::libc;

        let mut failures = 0;
        let mut ends = |code| listener_has_failed(&std::io::Error::from_raw_os_error(code), &mut failures);
        for _ in 1..MAX_LISTENER_FAILURES {
            assert!(!ends(libc::ECONNABORTED));
        }
        for code in [libc::EMFILE, libc::ENFILE, libc::ENOBUFS, libc::ENOMEM] {
            assert!(!ends(code));
        }
        assert!(ends(libc::ECONNABORTED));
    }

    #[cfg(all(feature = "flutter", target_os = "linux"))]
    #[tokio::test]
    async fn a_listener_that_fails_for_good_ends_the_tunnel_with_the_error() {
        use crate::{ui_session_interface::Session, viewer_pipeline_smoke_tests::ViewerPipelineUi};
        use std::os::fd::{FromRawFd, IntoRawFd};

        // Nobody has called listen() for this socket, so each accept() fails.
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        socket.bind(([127, 0, 0, 1], 0).into()).unwrap();
        let socket = unsafe { std::net::TcpListener::from_raw_fd(socket.into_raw_fd()) };
        let addr = socket.local_addr().unwrap();
        let listener = tokio::net::TcpListener::from_std(socket).unwrap();
        let target = PortForwardTarget::new("localhost".to_owned(), 80).unwrap();
        let listener = PreparedPortForwardListener { listener, target, addr, is_rdp: false };
        let (_control, receiver) = port_forward_control();
        let permit = PortForwardMappingPermit::try_acquire().unwrap();
        let session = Session::<ViewerPipelineUi>::default();
        let tunnel = listen_admitted(String::new(), session, receiver, listener, &permit);
        let error = tokio::time::timeout(Duration::from_secs(60), tunnel).await.unwrap().unwrap_err();
        assert!(error.to_string().contains("accept failed"), "{error}");
    }

    #[tokio::test]
    async fn control_eof_and_close_are_terminal_and_rdp_launch_coalesces() {
        let (control, mut receiver) = port_forward_control();
        assert_eq!(control.launch_rdp().unwrap(), RdpLaunchRequest::Queued);
        assert_eq!(control.launch_rdp().unwrap(), RdpLaunchRequest::Coalesced);
        assert_eq!(receiver.launch_rdp.recv().await, Some(()));
        control.close();
        receiver.close.cancelled().await;

        let (control, mut receiver) = port_forward_control();
        drop(control);
        assert_eq!(receiver.launch_rdp.recv().await, None);
    }

    #[tokio::test]
    async fn mapping_shutdown_drains_every_owned_task() {
        let cancellation = CancellationToken::new();
        let completed = Arc::new(AtomicUsize::new(0));
        let mut tasks = JoinSet::new();
        for _ in 0..4 {
            let task_cancellation = cancellation.clone();
            let completed = completed.clone();
            tasks.spawn(async move {
                task_cancellation.cancelled().await;
                completed.fetch_add(1, Ordering::SeqCst);
            });
        }
        cancellation.cancel();
        let joined = Arc::new(AtomicUsize::new(0));
        let joined_from_callback = joined.clone();
        drain_join_set(&mut tasks, move |result| {
            result.expect("owned task must join cleanly");
            joined_from_callback.fetch_add(1, Ordering::SeqCst);
        })
        .await;
        assert_eq!(completed.load(Ordering::SeqCst), 4);
        assert_eq!(joined.load(Ordering::SeqCst), 4);
        assert!(tasks.is_empty());
    }

    #[tokio::test]
    async fn a_tunnel_that_still_runs_keeps_no_other_from_ending() {
        use std::thread::spawn;
        let (release, released) = std::sync::mpsc::channel::<()>();
        let mut running = Box::pin(join_port_forward_supervisor_off_runtime(spawn(move || {
            let _ = released.recv();
        })));
        assert!(hbb_common::futures::poll!(&mut running).is_pending());
        let end = |owner| async move {
            let end = join_one_off_owner_off_runtime(owner);
            let end = tokio::time::timeout(std::time::Duration::from_secs(5), end).await;
            end.expect("it waits for the other one").map_err(|error| error.to_string())
        };
        assert_eq!(end(spawn(|| Ok(()))).await, Ok(()));
        assert_eq!(end(spawn(|| Err(anyhow!("refused")))).await, Err("refused".to_owned()));
        let panicked = end(spawn(|| panic!("on purpose"))).await;
        assert_eq!(panicked, Err("Port-forward owner thread panicked".to_owned()));
        assert!(hbb_common::futures::poll!(&mut running).is_pending());
        drop(release);
        running.await.unwrap();
    }

    #[test]
    fn cancellation_reaper_handoff_returns_before_owner_exit() {
        let (release, wait_for_release) = std::sync::mpsc::sync_channel(1);
        let (owner_exited, exit_observer) = std::sync::mpsc::sync_channel(1);
        let owner = std::thread::Builder::new()
            .name("port-forward-cancellation-reaper-test".to_owned())
            .spawn(move || {
                wait_for_release.recv().expect("release signal");
                owner_exited.send(()).expect("exit observer");
            })
            .expect("test owner thread");
        let (returned, return_observer) = std::sync::mpsc::sync_channel(1);
        let handoff = std::thread::Builder::new()
            .name("port-forward-cancellation-handoff-test".to_owned())
            .spawn(move || {
                reap_port_forward_supervisor(owner);
                returned.send(()).expect("handoff observer");
            })
            .expect("test handoff thread");

        let returned_before_release = return_observer
            .recv_timeout(std::time::Duration::from_secs(5))
            .is_ok();
        release.send(()).expect("owner release");
        exit_observer
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("owner exit");
        handoff.join().expect("handoff thread");
        assert!(returned_before_release);
    }

    #[test]
    fn mapping_admission_rejects_literal_33rd_and_recovers() {
        let admission = TestMappingAdmission::new(32);
        let mut permits = Vec::new();
        for _ in 0..32 {
            permits.push(admission.try_acquire().expect("mapping within limit"));
        }
        assert!(
            admission.try_acquire().is_none(),
            "33rd mapping must reject"
        );
        drop(permits.pop());
        assert!(
            admission.try_acquire().is_some(),
            "released mapping permit must recover"
        );
    }

    #[tokio::test]
    async fn local_relay_is_not_entered_before_authorization() {
        let (setup_entered_tx, setup_entered_rx) = tokio::sync::oneshot::channel();
        let (authorize_tx, authorize_rx) = tokio::sync::oneshot::channel();
        let relay_entered = Arc::new(AtomicBool::new(false));
        let relay_observer = relay_entered.clone();
        let task = tokio::spawn(async move {
            relay_after_authorization(
                async move {
                    setup_entered_tx
                        .send(())
                        .expect("setup-entry observer must remain alive");
                    authorize_rx
                        .await
                        .expect("authorization result must arrive");
                    Ok(Some(()))
                },
                move |_| async move {
                    relay_observer.store(true, Ordering::SeqCst);
                    Ok(())
                },
            )
            .await
        });
        setup_entered_rx.await.expect("setup must start");
        assert!(!relay_entered.load(Ordering::SeqCst));
        authorize_tx.send(()).expect("setup must remain pending");
        task.await
            .expect("pipeline task must join")
            .expect("pipeline must complete");
        assert!(relay_entered.load(Ordering::SeqCst));
    }

    #[test]
    fn connection_admission_enforces_literal_32_and_128_boundaries_and_recovers() {
        let process = Arc::new(Semaphore::new(128));
        let first = TunnelAdmission::for_test(32, process.clone());
        let mut first_permits = Vec::new();
        for _ in 0..32 {
            first_permits.push(first.try_admit().expect("permit within mapping limit"));
        }
        assert!(
            first.try_admit().is_none(),
            "33rd mapping connection must reject"
        );

        let mut aggregate_permits = Vec::new();
        for _ in 0..3 {
            let admission = TunnelAdmission::for_test(32, process.clone());
            for _ in 0..32 {
                aggregate_permits.push(
                    admission
                        .try_admit()
                        .expect("permit within process aggregate limit"),
                );
            }
        }
        let over_process = TunnelAdmission::for_test(32, process);
        assert!(
            over_process.try_admit().is_none(),
            "129th process connection must reject"
        );

        drop(first_permits.pop());
        assert!(
            over_process.try_admit().is_some(),
            "released mapping and process permits must recover"
        );
    }

    #[tokio::test]
    async fn sustained_ready_completion_reaping_keeps_join_set_bounded() {
        const BATCH: usize = 32;
        const ROUNDS: usize = 256;
        let mut tasks = JoinSet::<ConnectionTaskResult>::new();
        let mut maximum_owned = 0;

        for round in 0..ROUNDS {
            for offset in 0..BATCH {
                tasks.spawn(async move {
                    (
                        format!("127.0.0.1:{}", 20000 + ((round + offset) % 1000))
                            .parse::<SocketAddr>()
                            .expect("test socket address"),
                        Ok(()),
                    )
                });
            }
            maximum_owned = maximum_owned.max(tasks.len());
            while !tasks.is_empty() {
                tokio::task::yield_now().await;
                reap_ready_tasks(&mut tasks, |result| {
                    let (_, task_result) = result.expect("ready task must join");
                    task_result.expect("ready task must complete successfully");
                });
            }
        }
        assert_eq!(maximum_owned, BATCH);
    }
}
