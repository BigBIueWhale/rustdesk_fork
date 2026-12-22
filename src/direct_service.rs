#[cfg(not(any(target_os = "android", target_os = "ios")))]
use hbb_common::anyhow::anyhow;
use hbb_common::{
    config::{self, Config, PermanentPasswordPrsRead},
    futures::FutureExt,
    log, public_port, sleep, tokio, ResultType,
};
pub mod guesses;
#[cfg(any(windows, target_os = "linux", test))]
pub(crate) mod door;
mod prekey_admission;
pub use prekey_admission::{Room, Stranger, Strangers};
#[cfg(unix)]
mod resource_limits;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

#[cfg(target_os = "android")]
use crate::android_listener_lifecycle::AndroidListenerLifecycle;
#[cfg(not(target_os = "android"))]
use crate::server::check_zombie;
use crate::server::{new as new_server, ServerPtr};

// R-D4 (Stage 2): the rendezvous-mediator PROTOCOL is removed from the tree. The
// registration loop, `register_pk`, the relay / punch-hole / intranet handlers, the
// UDP/KCP path (`start_ipv6`/`udp_nat_listen` + the `kcp_stream` accept), the `Sink`,
// `start_all` itself, and `CheckIfResendPk`'s resend logic are gone — they were
// reachable only from the bypassed `start_all` (R-D4 Stage 1). This makes `register_pk`,
// `request_relay`, the relay-punch protocol and the KCP accept SYMBOL-ABSENT (R-SV10),
// not merely unreachable.
//
// What remains here is the direct-only service path — `start_direct_only` ->
// `direct_server`, the single, PAKE-gated TCP listener (R-F4) — plus the R-A4
// startup self-check. The inherited no-op SHELLS are all REMOVED:
// `RendezvousMediator::restart()` + its callers, `CheckIfResendPk`, and the deploy shell
// (NEEDS_DEPLOY + reset_needs_deploy_notification + the `Data::Deployed` IPC arm/sender, R-SV6(c)).
// And this file is now RENAMED from the misleading inherited name to `direct_service` (R-D4 Stage 3):
// it is honestly the direct-only service module, so the old mediator module name is grep-absent
// (R-SV10). Nothing of the mediator survives in name or symbol — only the direct listener remains.

/// The port that this process opens, if it opens one itself. On macOS it is for the service to say,
/// which this process of the user has to ask first.
fn port_to_open() -> Option<u16> {
    #[cfg(target_os = "macos")]
    if crate::common::is_service_owned_server_process() {
        return *PORT_FROM_SERVICE.lock().unwrap();
    }
    Some(Config::public_port())
}

#[cfg(target_os = "macos")]
static PORT_FROM_SERVICE: Mutex<Option<u16>> = Mutex::new(None);

/// Asks the service again and again, because an administrator can change the port at any time.
#[cfg(target_os = "macos")]
async fn ask_service_for_port() {
    loop {
        match tokio::task::spawn_blocking(crate::ipc::public_port::current).await {
            Ok(Ok(report)) => *PORT_FROM_SERVICE.lock().unwrap() = Some(report.wanted),
            failed => log::warn!("The service does not say which port to open: {failed:?}"),
        }
        sleep(5.).await;
    }
}

#[cfg(target_os = "android")]
struct AndroidListenerWorker {
    generation: u64,
    join: std::thread::JoinHandle<()>,
    cancellation: hbb_common::tokio_util::sync::CancellationToken,
}

#[cfg(target_os = "android")]
struct AndroidListenerOwner {
    lifecycle: AndroidListenerLifecycle,
    worker: Option<AndroidListenerWorker>,
}

#[cfg(target_os = "android")]
static ANDROID_LISTENER_OWNER: Mutex<AndroidListenerOwner> = Mutex::new(AndroidListenerOwner {
    lifecycle: AndroidListenerLifecycle::new(),
    worker: None,
});

/// R-D7a / R-S9 / R-G1 (verify-ground-truth): the REAL, live state of the direct listener —
/// `true` iff `direct_server` currently holds a bound `TcpListener` on the public port. It is
/// the single source of truth the UI reads for "reachable on :21118" (via the FFI
/// `main_get_common("direct-listener-bound")`, on Android "direct-listener-state"), NOT a Dart-side
/// optimistic flag: on Android
/// `serverModel.isStart` observes MainService lifecycle callbacks rather than the socket owner, so
/// after a boot listener-only start (BR-17) it can be `false` while the listener is UP. It is
/// published by an RAII `ListenerBoundGuard` (below) stored INSIDE the bound
/// listener's `Option`, so it is tied to the listener's LIFETIME and cleared on EVERY teardown path
/// — see that guard's doc. Reflects reachability within the accept-loop poll (~1s).
static DIRECT_LISTENER_BOUND: AtomicBool = AtomicBool::new(false);

/// R-D7a / R-G1: read the live direct-listener-bound signal above — the true socket state the UI
/// surfaces as "reachable on :21118". Compiles on every target (the FFI key handler is not
/// Android-gated); on the desktop `--service` it mirrors the process/unit-lifetime listener.
pub fn is_direct_listener_bound() -> bool {
    DIRECT_LISTENER_BOUND.load(Ordering::SeqCst)
}

/// Why the accept loop holds no open port: a code for the status text of the UI, and after
/// `bind-failed:` the error of the system.
static LISTENER_CLOSED_BECAUSE: Mutex<String> = Mutex::new(String::new());

fn note_listener_closed(because: &str) {
    because.clone_into(&mut *LISTENER_CLOSED_BECAUSE.lock().unwrap());
}

/// What the desktop shows about the port: "true" while it is open, "port-in-use" if another program
/// has it, and otherwise "false".
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn desktop_listener_state() -> &'static str {
    if is_direct_listener_bound() {
        "true"
    } else if *LISTENER_CLOSED_BECAUSE.lock().unwrap() == "port-in-use" {
        "port-in-use"
    } else {
        "false"
    }
}

/// What the UI says about the port. Unlike the status of `MainService` it also covers a listener
/// that a stopped service left behind.
#[cfg(target_os = "android")]
pub fn android_listener_ui_state() -> String {
    let owner = ANDROID_LISTENER_OWNER.lock().unwrap();
    let closed_because = LISTENER_CLOSED_BECAUSE.lock().unwrap();
    owner
        .lifecycle
        .ui_state(is_direct_listener_bound(), &closed_because)
}

/// R-G1 (verify-ground-truth, R2-1 fix): RAII guard that ties `DIRECT_LISTENER_BOUND` to the bound
/// listener's LIFETIME. `new()` (called only after the port was opened) publishes `true`;
/// its `Drop` publishes `false`. It is held INSIDE the `Option<(TcpListener, ListenerBoundGuard)>`
/// in `direct_server`, so the flag is cleared on EVERY teardown — the graceful common tail (R-T9
/// shutdown, R-D7a Android service-stop), the `listener = None` replacements (R-T13 rebuild, the
/// R-S9 no-password park), and an unexpected cancellation or unwind. Android's normal stop path
/// does not rely on dropping this future: it closes listener admission, cancels and joins every
/// accepted connection task, and then returns. Because only a thread that binds
/// constructs a guard, and port exclusivity means at most one thread holds the bound listener at a
/// time, a superseded never-bound Android thread cannot clear the live one (this subsumes the old
/// per-thread `i_am_bound` gate).
struct ListenerBoundGuard;
impl ListenerBoundGuard {
    fn new() -> Self {
        DIRECT_LISTENER_BOUND.store(true, Ordering::SeqCst);
        ListenerBoundGuard
    }
}
impl Drop for ListenerBoundGuard {
    fn drop(&mut self) {
        DIRECT_LISTENER_BOUND.store(false, Ordering::SeqCst);
    }
}

/// R-D7a: the Android controlled-side server is OWNED by the mandatory `MainService` foreground
/// service and shares its lifetime — there is no headless `--service` on Android (a Flutter
/// `cdylib`). `ANDROID_LISTENER_OWNER` serializes generation begin, exact-generation stop, native
/// worker ownership, and exact-generation activation/network rebuild. A callback queued by an obsolete service
/// therefore cannot advance the rebuild epoch after a replacement service owns the listener. The
/// accept loop and keep-alive compare the generation they were STARTED UNDER against the current
/// active ownership snapshot. Deactivation first means "stop requested"; it does not become
/// inactive until the exact worker has returned from `start_server` after its Tokio runtime was
/// destroyed. A reservation is refused while any generation remains reserved, starting, active,
/// stopping, or terminal-but-unreconciled, and
/// an admitted rebuild advances only the current active generation's epoch and rebinds the same
/// port.
///   - `MainService` startup -> exact-object-authorized JNI `startServer` calls
///     `android_begin_generation()` while binding the callback/raw/screen owner and leaves that
///     generation RESERVED, not active. After Kotlin commits screen/status/voice ownership and
///     opens controlled-callback admission, exact-object JNI `activateServer` performs the
///     RESERVED -> STARTING transition, transfers the spawned thread handle into the native owner,
///     then releases that worker into ACTIVE and hands the value by value into the server thread
///     (through `start_server` -> `start_direct_only` -> `direct_server`). The accept loop +
///     keep-alive therefore run under EXACTLY that active generation and cannot accept before
///     callback admission — never a late lifecycle-state read inside the thread. That distinction
///     is load-bearing (N1/F1): a late load could read a generation a concurrent `deactivateServer`/
///     `startServer` had already superseded (or the post-stop value itself), letting a stopped
///     service's thread believe it was current and keep the listener bound ("Stop doesn't stop").
///     No later begin can change the generation until its exact stop, runtime exit, and terminal
///     reconciliation complete; the retained completed thread handle is reaped before replacement.
///   - `MainService.onDestroy` -> exact-object JNI `deactivateServer` calls
///     `android_request_stop()` with the exact generation it owns. A delayed obsolete Service
///     cannot supersede a replacement generation. The worker's terminal guard publishes a
///     generation-bound callback only after the runtime has gone away; that callback completes
///     Kotlin/native retirement without blocking Android's main thread.
///     `direct_server` observes deactivation or exact-token cancellation, closes its `TcpListener`,
///     cancels every generation-owned accepted task, and joins the complete set. Only after that
///     drain does `start_direct_only` return and let the JNI thread's `#[tokio::main]` runtime unwind.
///     No config write — the stop is the OS foreground-service lifecycle, not an option (the dead
///     `stop-service` writes are deleted; the key is pinned `N`).
/// Desktop/iOS never touch this: their listener lifetime is the process / `systemd`-unit lifetime
/// (R-X9), so the whole mechanism is `#[cfg(target_os = "android")]`.
/// R-D7a: reserve a fresh inactive Android server generation at service start (JNI `startServer`);
/// JNI `activateServer` later activates and hands that exact value to the spawned accept loop +
/// keep-alive only after the Android-side startup transaction commits.
#[cfg(target_os = "android")]
pub fn android_begin_generation() -> u64 {
    let mut owner = ANDROID_LISTENER_OWNER.lock().unwrap();
    if let Some(worker) = owner.worker.as_ref() {
        if !worker.join.is_finished() {
            log::error!(
                "R-S11hq: refusing Android listener replacement while generation {} worker has not exited",
                worker.generation
            );
            return 0;
        }
        if let Some(worker) = owner.worker.take() {
            if worker.join.join().is_err() {
                log::warn!(
                    "R-S11hq: reaped panicked Android listener worker generation {}",
                    worker.generation
                );
            }
        }
    }
    match owner.lifecycle.begin_generation() {
        Some(generation) => generation,
        None => {
            log::error!("R-D7a: Android server generation reservation refused or exhausted");
            0
        }
    }
}

/// A worker reports its end shortly before its thread is gone, and `android_begin_generation` refuses
/// to replace a running thread. This waits for that thread, which only has to return. The caller must
/// not hold the lock of the callback owner, because the report itself still needs it.
#[cfg(target_os = "android")]
pub fn android_wait_for_ended_worker() {
    fn thread_is_returning() -> bool {
        let owner = ANDROID_LISTENER_OWNER.lock().unwrap();
        let running = match owner.worker.as_ref() {
            Some(worker) => !worker.join.is_finished(),
            None => false,
        };
        running && owner.lifecycle.is_inactive()
    }
    for _ in 0..1000 {
        if !thread_is_returning() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    log::error!("R-S11hq: the thread of an ended Android listener worker does not return");
}

/// R-S11hq: claim startup for one exact reserved Android listener generation after the Java-side
/// transaction has committed. The worker does not become ACTIVE until its OS-thread handle is
/// retained. A duplicate, stale, already-active, or never-reserved request fails closed.
#[cfg(target_os = "android")]
pub fn android_activate_generation(expected_generation: u64) -> bool {
    let mut owner = ANDROID_LISTENER_OWNER.lock().unwrap();
    if owner.lifecycle.activate_generation(expected_generation) {
        log::info!(
            "R-S11hq: claimed startup for reserved Android listener generation {expected_generation}"
        );
        true
    } else {
        log::warn!(
            "R-S11hq: rejected stale or non-reserved Android activation generation {expected_generation}; current generation is {}",
            owner.lifecycle.generation()
        );
        false
    }
}

/// Transfer the exact native thread handle into the listener owner before allowing the thread to
/// enter `start_server`. A successfully registered worker is therefore never detached: its handle
/// remains generation-bound until a later begin reaps the completed thread. `activateServer`
/// releases the worker's start gate only after this transfer succeeds.
#[cfg(target_os = "android")]
pub fn android_register_worker(
    expected_generation: u64,
    worker: std::thread::JoinHandle<()>,
    cancellation: hbb_common::tokio_util::sync::CancellationToken,
) -> Result<(), std::thread::JoinHandle<()>> {
    let mut owner = ANDROID_LISTENER_OWNER.lock().unwrap();
    if owner.worker.is_some() || !owner.lifecycle.register_worker(expected_generation) {
        log::error!(
            "R-S11hq: refused unowned Android listener worker generation {expected_generation}"
        );
        return Err(worker);
    }
    owner.worker = Some(AndroidListenerWorker {
        generation: expected_generation,
        join: worker,
        cancellation,
    });
    Ok(())
}

/// Roll back STARTING when the OS thread could not be created. No worker or runtime exists on
/// this path, so the exact generation is immediately inactive.
#[cfg(target_os = "android")]
pub fn android_note_worker_start_failed(expected_generation: u64) -> bool {
    let mut owner = ANDROID_LISTENER_OWNER.lock().unwrap();
    if owner.worker.is_none() && owner.lifecycle.worker_start_failed(expected_generation) {
        log::warn!(
            "R-S11hq: Android listener worker generation {expected_generation} failed before start"
        );
        true
    } else {
        false
    }
}

/// R-D7a: deactivate the exact owned Android server generation (JNI `deactivateServer` on
/// `MainService.onDestroy`). The graceful teardown twin of process-death fd close: the running
/// accept loop + keep-alive observe STOP_REQUESTED and unwind, closing the listening socket. This
/// operation acknowledges only the exact stop request; it deliberately does not claim the worker
/// or runtime is already inactive. A not-yet-activated reservation has no worker and can retire
/// immediately. Stop does not allocate a generation ID; only a successful begin does.
#[cfg(target_os = "android")]
pub fn android_request_stop(expected_generation: u64) -> bool {
    let mut owner = ANDROID_LISTENER_OWNER.lock().unwrap();
    if owner.lifecycle.stop_generation(expected_generation) {
        if let Some(worker) = owner
            .worker
            .as_ref()
            .filter(|worker| worker.generation == expected_generation)
        {
            worker.cancellation.cancel();
        }
        log::info!(
            "R-D7a: Android listener stop requested for owned generation {expected_generation}"
        );
        true
    } else {
        log::warn!(
            "R-D7a: rejected stale Android listener-stop generation {expected_generation}; current generation is {}",
            owner.lifecycle.generation()
        );
        false
    }
}

/// Exact-generation health used by MainService idempotency. Reserved, starting, stopping, and
/// exited-but-unreconciled generations are not active and therefore must be retired/retried.
#[cfg(target_os = "android")]
pub fn android_generation_is_active(expected_generation: u64) -> bool {
    ANDROID_LISTENER_OWNER
        .lock()
        .unwrap()
        .lifecycle
        .snapshot(expected_generation)
        .is_some()
}

/// Confirm that the exact worker passed its terminal guard. `start_server` is a synchronous
/// `#[tokio::main]` entry, so reaching that guard proves its runtime has already been destroyed;
/// async tasks have been dropped and Tokio has waited for any running `spawn_blocking` work. The
/// retained OS-thread handle is reaped before a later generation can begin.
#[cfg(target_os = "android")]
pub fn android_generation_is_inactive(expected_generation: u64) -> bool {
    let mut owner = ANDROID_LISTENER_OWNER.lock().unwrap();
    if owner
        .worker
        .as_ref()
        .is_some_and(|worker| worker.generation != expected_generation)
    {
        return false;
    }
    owner
        .lifecycle
        .confirm_worker_converged(expected_generation)
}

/// RAII worker-exit convergence. This is intentionally distinct from explicit-stop logging: it runs
/// when the JNI-owned server thread returns or unwinds and makes committed-generation health false.
#[cfg(target_os = "android")]
pub fn android_note_worker_exit(expected_generation: u64) -> bool {
    let mut owner = ANDROID_LISTENER_OWNER.lock().unwrap();
    if owner.lifecycle.note_worker_exit(expected_generation) {
        log::warn!(
            "R-S11hq: Android direct-server runtime exited for generation {expected_generation}"
        );
        true
    } else {
        false
    }
}

/// R-T13/R-D7a: request a listener rebuild only for the exact current service generation.
/// Generation validation and epoch advancement occur under the same lock as begin/stop, so a stale
/// callback cannot pass validation and then advance the replacement generation's rebuild epoch.
#[cfg(target_os = "android")]
pub fn android_request_listener_rebuild(expected_generation: u64, reason: &str) -> bool {
    let mut owner = ANDROID_LISTENER_OWNER.lock().unwrap();
    match owner.lifecycle.request_rebuild(expected_generation) {
        Some(epoch) => {
            log::info!(
                "R-T13: direct listener rebuild requested by exact Android service generation {expected_generation} ({reason}); epoch={epoch}"
            );
            true
        }
        None => {
            log::warn!(
                "R-T13: rejected stale or exhausted Android listener rebuild generation {expected_generation}; current generation is {}",
                owner.lifecycle.generation()
            );
            false
        }
    }
}

/// Return the rebuild epoch only while `expected_generation` is still the exact current Android
/// service generation. The one snapshot prevents a stop/restart from interleaving between a
/// generation check and an independently loaded rebuild counter.
#[cfg(target_os = "android")]
fn android_listener_lifecycle_snapshot(expected_generation: u64) -> Option<u64> {
    ANDROID_LISTENER_OWNER
        .lock()
        .unwrap()
        .lifecycle
        .snapshot(expected_generation)
}

/// R-A4 startup self-check: refuse to listen unless the controlled-side runtime
/// invariants hold. Defense-in-depth over the R-S16 funnel — confirm the policy
/// reads back pinned (verification-method/approve-mode) through Config::get_option
/// and that the empty BUILTIN/HARD override funnels carry no managed value. A
/// violation returns an error before admission: the desktop entry turns it into a
/// nonzero process outcome before starting local IPC, while Android/iOS share the
/// interactive app process and surface the reason without exiting. The permanent-password
/// credential is deliberately NOT checked here (finding D): an empty password fails
/// closed at RUNTIME via the `direct_server` park (nothing bound) + the per-connection
/// R-S9 bail (server.rs), so the old startup exit for that case — redundant with the
/// park and fatal to the shared-process Android app — is gone.
// R-A4 is UNCONDITIONAL (R-R2b): every shipped binary refuses to listen unless the
// pinned policy verifies — never behind a feature flag.
pub(crate) fn assert_startup_invariants() -> Result<(), String> {
    let mut ok = true;
    if Config::get_option(hbb_common::config::keys::OPTION_VERIFICATION_METHOD)
        != "use-permanent-password"
    {
        log::error!("R-A4: verification-method is not pinned to use-permanent-password");
        ok = false;
    }
    if Config::get_option(hbb_common::config::keys::OPTION_APPROVE_MODE) != "password" {
        log::error!("R-A4: approve-mode is not pinned to password");
        ok = false;
    }
    // NOTE (finding D): the empty-permanent-password branch was REMOVED here. An empty
    // permanent password already fails closed at RUNTIME without a startup exit — the
    // `direct_server` accept loop PARKS (binds no listener) while the PRS is empty
    // (the R-S9 park below) and every connection is refused per-connection (server.rs,
    // R-S9 bail). The startup exit was BOTH redundant with that park AND fatal on
    // Android, where the Rust core shares the interactive app process:
    // std::process::exit(1) crashed the whole app when "Start service" was tapped before
    // a password was set. Routing the empty-password case through the park keeps it
    // fail-closed on every platform, and a desktop --service that starts before
    // `rustdesk --password` provisioning now PARKS rather than crash-loops under systemd.
    // R-A4 / R-S16(d)(iv)(v): the second/third config funnels MUST carry no managed
    // override — BUILTIN_SETTINGS (get_builtin_option) and HARD_SETTINGS (including
    // conn-type) MUST be empty, or a signed-custom value could shadow the pinned policy
    // outside the get_option funnel the PINNED_SETTINGS table covers.
    if !hbb_common::config::HARD_SETTINGS.read().unwrap().is_empty() {
        log::error!(
            "R-A4/R-S16(d)(v): HARD_SETTINGS carries a managed override — refusing to listen"
        );
        ok = false;
    }
    if !hbb_common::config::BUILTIN_SETTINGS
        .read()
        .unwrap()
        .is_empty()
    {
        log::error!(
            "R-A4/R-S16(d)(iv): BUILTIN_SETTINGS carries a managed override — refusing to listen"
        );
        ok = false;
    }
    if !ok {
        let reason =
            "server startup security invariants violated (misconfiguration) — refusing to start"
                .to_string();
        log::error!("R-A4: {reason}");
        return Err(reason);
    }
    Ok(())
}

/// R-D4 / §17 / §18: the direct-only service entry — the minimal KEEP path lifted out of
/// the inherited `start_all`, whose register/STUN/KCP/LAN protocol is now REMOVED from
/// the tree (R-D4 Stage 2, above), not merely bypassed.
///
/// The fork ships NO rendezvous mediator: no registration loop / `register_pk` /
/// heartbeat, no STUN/NAT probe, no LAN discovery, no remote sysinfo POST
/// (R-SV6(b)), no `test_rendezvous_server` probe. The box is reachable ONLY by a
/// deliberate, PAKE-gated direct connection on the one TCP port (R-F4), so this entry just stands up
/// the genuinely-shared startup and the listener:
///   - `assert_startup_invariants()` — the R-A4 policy/pin self-check (refuse to listen);
///   - the zombie reaper + the `Server`;
///   - `spawn(direct_server)` — binds the listener;
///   - on Linux, the seat0/greeter capture-session discovery R-S14/R-X14 needs.
///
/// AV1 is wire-only and libaom is absent, so this service entry stands up no benchmark,
/// encoder, or decoder for it at startup; VP9 is the software-video default.
#[cfg(all(not(any(target_os = "android", target_os = "ios")), unix))]
pub(crate) struct ControlledServerShutdownSignals {
    sigterm: tokio::signal::unix::Signal,
    sigint: tokio::signal::unix::Signal,
}

#[cfg(all(not(any(target_os = "android", target_os = "ios")), windows))]
pub(crate) struct ControlledServerShutdownSignals {
    ctrl_c: tokio::signal::windows::CtrlC,
}

#[cfg(all(
    not(any(target_os = "android", target_os = "ios")),
    not(any(unix, windows))
))]
pub(crate) struct ControlledServerShutdownSignals;

/// Install the controlled-side process signal receivers before main, service-control, or public
/// listener admission begins. Tokio keeps a registered Unix signal disposition for process life,
/// so registration failure cannot be downgraded to a detached task diagnostic.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn install_controlled_server_shutdown_signals(
) -> ResultType<ControlledServerShutdownSignals> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};

        let sigterm = signal(SignalKind::terminate())
            .map_err(|err| anyhow!("Failed to install controlled-server SIGTERM receiver: {err}"))?;
        let sigint = signal(SignalKind::interrupt())
            .map_err(|err| anyhow!("Failed to install controlled-server SIGINT receiver: {err}"))?;
        return Ok(ControlledServerShutdownSignals { sigterm, sigint });
    }
    #[cfg(windows)]
    {
        let ctrl_c = tokio::signal::windows::ctrl_c()
            .map_err(|err| anyhow!("Failed to install controlled-server Ctrl-C receiver: {err}"))?;
        return Ok(ControlledServerShutdownSignals { ctrl_c });
    }
    #[cfg(not(any(unix, windows)))]
    Err(anyhow!(
        "Controlled-server shutdown signals are unsupported on this desktop target"
    ))
}

#[cfg(all(not(any(target_os = "android", target_os = "ios")), unix))]
impl ControlledServerShutdownSignals {
    async fn recv(&mut self) -> ResultType<&'static str> {
        let (name, received) = tokio::select! {
            received = self.sigterm.recv() => ("SIGTERM", received),
            received = self.sigint.recv() => ("SIGINT", received),
        };
        if received.is_some() {
            Ok(name)
        } else {
            Err(anyhow!("Controlled-server {name} receiver ended unexpectedly"))
        }
    }
}

#[cfg(all(not(any(target_os = "android", target_os = "ios")), windows))]
impl ControlledServerShutdownSignals {
    async fn recv(&mut self) -> ResultType<&'static str> {
        if self.ctrl_c.recv().await.is_some() {
            Ok("Ctrl-C")
        } else {
            Err(anyhow!(
                "Controlled-server Ctrl-C receiver ended unexpectedly"
            ))
        }
    }
}

#[cfg(all(
    not(any(target_os = "android", target_os = "ios")),
    not(any(unix, windows))
))]
impl ControlledServerShutdownSignals {
    async fn recv(&mut self) -> ResultType<&'static str> {
        Err(anyhow!(
            "Controlled-server shutdown signals are unsupported on this desktop target"
        ))
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn wait_for_direct_listener_task(
    task: &mut Option<tokio::task::JoinHandle<()>>,
) -> Result<(), tokio::task::JoinError> {
    match task.as_mut() {
        Some(task) => task.await,
        None => std::future::pending().await,
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
enum ControlledServerLifecycleEvent {
    ShutdownRequested,
    Signal(ResultType<&'static str>),
    DirectListener(Result<(), tokio::task::JoinError>),
    DesktopIpc(Result<(), String>),
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
enum ControlledServerStartupEvent {
    ShutdownRequested,
    Signal(ResultType<&'static str>),
    DesktopIpcReady(Result<crate::whiteboard::WhiteboardClientController, String>),
    DesktopIpc(Result<(), String>),
}

/// Complete the one desktop ownership chain. Cancellation first stops admission; the exact public
/// listener task and native IPC worker are then observed and joined before the sole process
/// finalizer runs. Native thread joining is delegated to Tokio's blocking pool.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn finish_owned_controlled_server_lifecycle(
    mut direct_listener: Option<tokio::task::JoinHandle<()>>,
    direct_listener_outcome: Option<Result<(), tokio::task::JoinError>>,
    mut ipc_worker: Option<crate::ipc::DesktopIpcWorker>,
    ipc_outcome: Option<Result<(), String>>,
    mut whiteboard: Option<crate::whiteboard::WhiteboardClientController>,
) -> ! {
    end_after_a_while();
    if let Some(owner) = whiteboard.as_mut() { owner.begin_shutdown(); }
    let listener_drain = async {
        match direct_listener_outcome {
            Some(outcome) => Some(outcome),
            None => match direct_listener.take() {
                Some(task) => Some(task.await),
                None => None,
            },
        }
    };
    let direct_listener_outcome = match ipc_worker.as_mut() {
        Some(worker) => worker.drive_whiteboard_until(listener_drain).await,
        None => listener_drain.await,
    };
    if let Some(Err(err)) = direct_listener_outcome {
        log::error!("Controlled-server direct listener task failed during shutdown: {err}");
        crate::server::request_graceful_shutdown_after_listener_failure();
    }

    if let Some(worker) = ipc_worker.as_mut() {
        let ipc_outcome = match ipc_outcome {
            Some(outcome) => outcome,
            None => worker.wait_for_completion().await,
        };
        if let Err(err) = ipc_outcome {
            log::error!("Controlled-server IPC worker failed: {err}");
            crate::server::request_graceful_shutdown_after_listener_failure();
        }
    }
    if let Some(worker) = ipc_worker {
        if let Err(err) = worker.join().await {
            log::error!("Controlled-server IPC worker join failed: {err}");
            crate::server::request_graceful_shutdown_after_listener_failure();
        }
    }

    crate::server::finish_graceful_shutdown().await
}

/// The port is closed from now on. What has to finish first can hang, and nobody else may be there to
/// end this process, so that the next one can start.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn end_after_a_while() {
    const LIMIT: std::time::Duration = std::time::Duration::from_secs(30);
    let started = std::thread::Builder::new()
        .name("rustdesk-end".to_owned())
        .spawn(|| {
            std::thread::sleep(LIMIT);
            log::error!("The server does not come to its end within {LIMIT:?}, so it stops here");
            std::process::abort();
        });
    if let Err(err) = started {
        log::error!("Nothing limits the time that the server takes to end: {err}");
    }
}

/// Own the complete desktop controlled-side lifetime. Readiness is observed before the public
/// listener may start. Normal signal/service cancellation and every unexpected listener/worker
/// completion converge on exact task/thread join before the one finalizer.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn own_controlled_server_lifecycle(
    server: Option<ServerPtr>,
    mut ipc_worker: crate::ipc::DesktopIpcWorker,
    mut signals: ControlledServerShutdownSignals,
) -> ! {
    let shutdown = crate::server::shutdown_token();
    let (ipc_readiness, ipc_completion) = ipc_worker.startup_receivers();
    let startup_event = tokio::select! {
        biased;
        _ = shutdown.cancelled() => ControlledServerStartupEvent::ShutdownRequested,
        signal = signals.recv() => ControlledServerStartupEvent::Signal(signal),
        readiness = ipc_readiness => {
            ControlledServerStartupEvent::DesktopIpcReady(readiness.unwrap_or_else(|_| {
                Err("desktop IPC worker ended before reporting readiness".to_owned())
            }))
        }
        outcome = ipc_completion => {
            ControlledServerStartupEvent::DesktopIpc(outcome.unwrap_or_else(|_| {
                Err("desktop IPC worker ended without reporting an outcome".to_owned())
            }))
        }
    };

    let mut whiteboard = match startup_event {
        ControlledServerStartupEvent::DesktopIpcReady(Ok(controller)) => controller,
        ControlledServerStartupEvent::ShutdownRequested => {
            finish_owned_controlled_server_lifecycle(None, None, Some(ipc_worker), None, None).await
        }
        ControlledServerStartupEvent::Signal(Ok(name)) => {
            log::info!("R-T9: {name} received during controlled-server startup");
            crate::server::request_graceful_shutdown();
            finish_owned_controlled_server_lifecycle(None, None, Some(ipc_worker), None, None).await
        }
        ControlledServerStartupEvent::Signal(Err(err)) => {
            log::error!("Controlled-server shutdown receiver failed during startup: {err}");
            crate::server::request_graceful_shutdown_after_listener_failure();
            finish_owned_controlled_server_lifecycle(None, None, Some(ipc_worker), None, None).await
        }
        ControlledServerStartupEvent::DesktopIpcReady(Err(err)) => {
            log::error!("Controlled-server IPC readiness failed: {err}");
            crate::server::request_graceful_shutdown_after_listener_failure();
            finish_owned_controlled_server_lifecycle(None, None, Some(ipc_worker), None, None).await
        }
        ControlledServerStartupEvent::DesktopIpc(outcome) => {
            match &outcome {
                Ok(()) => log::error!("Controlled-server IPC worker returned before readiness"),
                Err(err) => {
                    log::error!("Controlled-server IPC worker failed before readiness: {err}")
                }
            }
            crate::server::request_graceful_shutdown_after_listener_failure();
            finish_owned_controlled_server_lifecycle(None, None, Some(ipc_worker), Some(outcome), None)
                .await
        }
    };
    let mut direct_listener = server.map(|server| {
        let listener_cancellation = shutdown.clone();
        tokio::spawn(async move {
            // The listener is bound only while this owner keeps the credential replica live, and
            // the owner stops with the listener.
            #[cfg(target_os = "macos")]
            let credential_replica =
                crate::ipc::start_macos_credential_replica_owner(listener_cancellation.clone())
                    .await;
            direct_server(server, None, listener_cancellation).await;
            #[cfg(target_os = "macos")]
            if let Some(owner) = credential_replica {
                if let Err(err) = owner.await {
                    log::error!("macOS credential replica owner failed: {err}");
                }
            }
        })
    });
    // It is ok to run xdesktop manager when the headless function is not allowed.
    #[cfg(target_os = "linux")]
    if direct_listener.is_some() && crate::is_server() {
        crate::platform::linux_desktop_manager::start_xdesktop();
    }

    let event = tokio::select! {
        biased;
        _ = shutdown.cancelled() => ControlledServerLifecycleEvent::ShutdownRequested,
        signal = signals.recv() => ControlledServerLifecycleEvent::Signal(signal),
        outcome = wait_for_direct_listener_task(&mut direct_listener) => {
            ControlledServerLifecycleEvent::DirectListener(outcome)
        }
        outcome = ipc_worker.wait_for_completion() => {
            ControlledServerLifecycleEvent::DesktopIpc(outcome)
        }
    };

    let mut direct_listener_outcome = None;
    let mut ipc_outcome = None;
    match event {
        ControlledServerLifecycleEvent::ShutdownRequested => {}
        ControlledServerLifecycleEvent::Signal(Ok(name)) => {
            log::info!("R-T9: {name} received");
            crate::server::request_graceful_shutdown();
        }
        ControlledServerLifecycleEvent::Signal(Err(err)) => {
            log::error!("Controlled-server shutdown receiver failed: {err}");
            crate::server::request_graceful_shutdown_after_listener_failure();
        }
        ControlledServerLifecycleEvent::DirectListener(outcome) => {
            direct_listener_outcome = Some(outcome);
            log::error!("Controlled-server direct listener completed without a shutdown request");
            crate::server::request_graceful_shutdown_after_listener_failure();
        }
        ControlledServerLifecycleEvent::DesktopIpc(outcome) => {
            ipc_outcome = Some(outcome);
            log::error!("Controlled-server IPC worker completed without a shutdown request");
            crate::server::request_graceful_shutdown_after_listener_failure();
        }
    }
    finish_owned_controlled_server_lifecycle(
        direct_listener,
        direct_listener_outcome,
        Some(ipc_worker),
        ipc_outcome,
        Some(whiteboard),
    )
    .await
}

/// Android/iOS receive the exact mobile listener-generation input. Desktop receives an already
/// installed signal owner, so listener/IPC admission cannot race fallible signal registration.
pub async fn start_direct_only(
    #[cfg(any(target_os = "android", target_os = "ios"))] android_generation: Option<u64>,
    #[cfg(target_os = "android")]
    listener_cancellation: hbb_common::tokio_util::sync::CancellationToken,
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    shutdown_signals: ControlledServerShutdownSignals,
) {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    if let Err(_reason) = assert_startup_invariants() {
        // Reached ONLY on Android/iOS — the desktop --service checks this before entering
        // start_direct_only. The Rust core shares the interactive app process here, so we
        // must not exit (finding D): surface the failure to the Dart UI (best-effort
        // msgbox on the main event channel) and refuse to bind — fail closed, no listener.
        #[cfg(any(target_os = "android", target_os = "ios"))]
        {
            let _ = crate::flutter::push_global_event(
                crate::flutter::APP_TYPE_MAIN,
                serde_json::json!({
                    "name": "msgbox",
                    "type": "custom-error",
                    "title": "Start service",
                    "text": _reason,
                })
                .to_string(),
            );
        }
        return;
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let server = if config::is_outgoing_only() {
            // Without a listener nothing else says that this runtime turns.
            #[cfg(windows)]
            tokio::spawn(async {
                loop {
                    crate::platform::windows::note_network_turn(true);
                    sleep(1.).await;
                }
            });
            None
        } else {
            #[cfg(not(target_os = "android"))]
            check_zombie();
            Some(new_server())
        };
        let ipc_worker = match crate::ipc::spawn_desktop_ipc_worker() {
            Ok(worker) => worker,
            Err(err) => {
                log::error!("Controlled-server IPC worker spawn failed: {err}");
                crate::server::request_graceful_shutdown_after_listener_failure();
                finish_owned_controlled_server_lifecycle(None, None, None, None, None).await
            }
        };
        own_controlled_server_lifecycle(server, ipc_worker, shutdown_signals).await;
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        if config::is_outgoing_only() {
            #[cfg(any(target_os = "android", target_os = "ios"))]
            loop {
                sleep(1.).await;
            }
        }
        // R-D7a: check_zombie reaps `--cm` child processes, a desktop `--service` concern; the Android
        // cdylib spawns none (its connection-manager is in-process), so on Android it would be a no-op
        // reaper thread that outlives each service-owned run — skip it so no idle thread leaks per
        // MainService start/stop cycle. The direct listener's own teardown is the generation edge above.
        #[cfg(not(target_os = "android"))]
        check_zombie();
        #[cfg(target_os = "android")]
        let Some(my_generation) = android_generation.and_then(std::num::NonZeroU64::new) else {
            log::error!(
                "R-D7a: start_direct_only reached on Android with no service generation — fail closed (no listener)"
            );
            return;
        };
        let server = new_server(
            #[cfg(target_os = "android")]
            my_generation,
        );
        let server_cloned = server.clone();
        #[cfg(target_os = "android")]
        let direct_listener_cancellation = listener_cancellation.clone();
        #[cfg(target_os = "ios")]
        let direct_listener_cancellation = crate::server::shutdown_token();
        let direct_listener = tokio::spawn(async move {
            direct_server(
                server_cloned,
                android_generation,
                direct_listener_cancellation,
            )
            .await;
        });
        // It is ok to run xdesktop manager when the headless function is not allowed.
        #[cfg(target_os = "linux")]
        if crate::is_server() {
            crate::platform::linux_desktop_manager::start_xdesktop();
        }
        #[cfg(target_os = "ios")]
        let _direct_listener = direct_listener;
        #[cfg(target_os = "android")]
        let mut direct_listener = direct_listener;
        #[cfg(target_os = "ios")]
        loop {
            sleep(3600.).await;
        }
        // Android (R-D7a/R-S11hq): the listener and every connection it accepts are owned by the
        // exact `MainService` generation. `deactivateServer` cancels the token retained beside the
        // exact native worker handle. The listener then closes admission, asks every admitted task
        // to finish through its normal cleanup path, and drains the complete task set before this
        // function returns. Runtime destruction is only the final postcondition, never the cleanup
        // mechanism. Process death remains the OS backstop; START_NOT_STICKY prevents a stopped
        // service from being silently rebound.
        #[cfg(target_os = "android")]
        {
            // R-D7a (N1/F1 fix): compare against the generation CAPTURED at service start and passed
            // in by value — NOT a late lifecycle-state read, which could adopt the newer generation
            // from a concurrent `deactivateServer`/`startServer` and so keep this service's
            // thread alive. On the legitimate Android path this is always `Some`
            // (the JNI `startServer` supplies it); a `None` here means a misrouted start — fail closed.
            loop {
                tokio::select! {
                    biased;
                    outcome = &mut direct_listener => {
                        if android_listener_lifecycle_snapshot(my_generation.get()).is_none() {
                            match outcome {
                                Ok(()) => log::info!(
                                    "R-D7a: Android direct-listener task returned after exact generation deactivation"
                                ),
                                Err(error) => log::warn!(
                                    "R-D7a: Android direct-listener task failed after exact generation deactivation: {error}"
                                ),
                            }
                        } else {
                            match outcome {
                                Ok(()) => log::error!(
                                    "R-S11hq: Android direct-listener task returned while its service worker was active"
                                ),
                                Err(error) => log::error!(
                                    "R-S11hq: Android direct-listener task failed while its service worker was active: {error}"
                                ),
                            }
                        }
                        return;
                    }
                    _ = listener_cancellation.cancelled() => {
                        match (&mut direct_listener).await {
                            Ok(()) => log::info!(
                                "R-S11hq: Android listener and accepted connections converged after exact generation cancellation"
                            ),
                            Err(error) => log::error!(
                                "R-S11hq: Android listener owner failed while converging exact generation cancellation: {error}"
                            ),
                        }
                        return;
                    }
                    _ = sleep(1.) => {
                        if android_listener_lifecycle_snapshot(my_generation.get()).is_none() {
                            log::warn!(
                                "R-S11hq: Android listener lifecycle closed without its cancellation edge; converging the exact generation"
                            );
                            listener_cancellation.cancel();
                        }
                    }
                }
            }
        }
    }
}

type DirectConnectionTaskResult = ResultType<()>;

fn report_direct_connection_task(
    completed: Result<DirectConnectionTaskResult, tokio::task::JoinError>,
) {
    match completed {
        // Strangers cause these at will, and the log is a file. `note_security_event` counts them.
        Ok(_ended) => {}
        Err(error) => log::error!("owned direct-connection task failed: {error}"),
    }
}

fn reap_ready_direct_connection_tasks(
    tasks: &mut tokio::task::JoinSet<DirectConnectionTaskResult>,
) -> usize {
    let mut reaped = 0;
    while let Some(completed) = tasks.try_join_next() {
        report_direct_connection_task(completed);
        reaped += 1;
    }
    reaped
}

async fn drain_direct_connection_tasks(
    tasks: &mut tokio::task::JoinSet<DirectConnectionTaskResult>,
) -> usize {
    let mut drained = 0;
    while let Some(completed) = tasks.join_next().await {
        report_direct_connection_task(completed);
        drained += 1;
    }
    drained
}

/// The room for strangers that the file descriptors of this process allow.
fn room_for_strangers() -> Room {
    #[cfg(unix)]
    let descriptors = resource_limits::raise_descriptor_limit().unwrap_or_else(|err| {
        log::warn!("The limit of file descriptors is unknown: {err}");
        1024
    });
    // Windows has no such limit.
    #[cfg(not(unix))]
    let descriptors = usize::MAX;
    let room = Room::within(descriptors);
    log::info!("Room for connections before the password: {room:?}");
    room
}

/// Gives a just accepted connection its place before a task is spent on it.
fn admit_connection(
    strangers: &std::sync::Arc<Strangers>,
    stream: &tokio::net::TcpStream,
    source: std::net::IpAddr,
) -> Stranger {
    // Until it has proved the password, a connection ends with a reset. The kernel would otherwise
    // keep what is left of each one for up to minutes.
    stream.set_linger(Some(std::time::Duration::ZERO)).ok();
    strangers.admit(source)
}

/// Set up the socket of a connection that has proved the password.
pub fn set_up_session_socket(stream: &tokio::net::TcpStream, source: std::net::IpAddr) {
    stream.set_linger(None).ok();
    if let Err(e) = stream.set_nodelay(true) {
        crate::server::note_accept_setup_error(
            crate::server::AcceptSetupEvent::NodelayFailed,
            source,
            &e,
        );
    }
    // R-T10 (§20): enable TCP keepalive — the kernel-level backstop the NAT'd-client reality
    // demands. UDP is off precisely BECAUSE the client is behind NAT (R-S13(d)), so
    // idle/rebinding/sleeping NAT mappings that vanish WITHOUT a FIN/RST are the
    // common case; without keepalive a dead peer would hold an fd + task + capture
    // subscription + CM IPC until the ~30 s app deadline (test_delay_timer), and any
    // future read path that failed to arm that timer would hang forever. The app
    // 30 s deadline stays the portable PRIMARY guarantee; this is the kernel backstop.
    // OS-aware (the knobs differ): with_time → TCP_KEEPIDLE (Linux/Android) /
    // TCP_KEEPALIVE (macOS) / keepalivetime (Windows); with_interval → TCP_KEEPINTVL;
    // with_retries → TCP_KEEPCNT, COMPILED OUT on Windows (SIO_KEEPALIVE_VALS has no
    // retry field — the probe count is OS-chosen there).
    let keepalive = socket2::TcpKeepalive::new()
        .with_time(std::time::Duration::from_secs(30))
        .with_interval(std::time::Duration::from_secs(10));
    #[cfg(not(target_os = "windows"))]
    let keepalive = keepalive.with_retries(3);
    if let Err(e) = socket2::SockRef::from(stream).set_tcp_keepalive(&keepalive) {
        crate::server::note_accept_setup_error(
            crate::server::AcceptSetupEvent::KeepaliveFailed,
            source,
            &e,
        );
    }
}

/// How long to stop accepting after accept() failed (R-T12).
///
/// A lack of resources waits, 50 ms doubling to 800 ms, because the listener stays readable until
/// something is freed. Every other error used up one pending connection that its peer had already
/// ended. Peers cause those at will, so waiting for them would let strangers keep the owner out. Only
/// a thousand of them without a connection in between show a listener that fails for good.
pub(crate) fn pause_after_accept_error(
    err: &std::io::Error,
    streak: &mut u32,
) -> Option<std::time::Duration> {
    let failed_before = *streak;
    *streak = failed_before.saturating_add(1);
    let doublings = if crate::server::accept_error_is_exhaustion(err) {
        failed_before.min(4)
    } else if *streak % 1000 == 0 {
        0
    } else {
        return None;
    };
    Some(std::time::Duration::from_millis(50 << doublings))
}

/// The native Windows full-peer presentation transaction runs the REAL Flutter viewer/server stack in
/// a disposable zero-interface VM. Its non-default probe build is compile-confined to loopback, so
/// the runtime evidence can never create a wildcard bind. Release-artifact compilation never enables
/// this feature.
#[cfg(all(windows, feature = "windows-full-peer-presentation-probe"))]
pub(crate) fn bind_public_port(
    port: u16,
    prepare: impl Fn(&tokio::net::TcpSocket) -> std::io::Result<()>,
) -> std::io::Result<std::net::TcpListener> {
    hbb_common::tcp::bind_listener((std::net::Ipv4Addr::LOCALHOST, port).into(), prepare)
}
#[cfg(not(all(windows, feature = "windows-full-peer-presentation-probe")))]
pub(crate) use public_port::bind as bind_public_port;

pub(crate) fn open_public_port(port: u16) -> std::io::Result<std::net::TcpListener> {
    public_port::listen(bind_public_port(port, |_| Ok(()))?)
}

/// Whether the service holds the public port and this process gets it, or its connections, from there.
fn gets_port_from_service() -> bool {
    cfg!(any(windows, target_os = "linux")) && crate::common::is_service_owned_server_process()
}

/// Where the connections of the public port come from.
enum PublicPort {
    Listener(tokio::net::TcpListener),
    /// The service accepts them.
    #[cfg(target_os = "linux")]
    Service(crate::platform::linux::Passed),
}

impl PublicPort {
    /// Opens `port`, or takes the one that the service holds.
    async fn open(port: u16) -> ResultType<Self> {
        #[cfg(target_os = "linux")]
        if crate::common::is_service_owned_server_process() {
            return Ok(Self::Service(crate::platform::linux::Passed::open().await?));
        }
        #[cfg(windows)]
        if crate::common::is_service_owned_server_process() {
            let listener = crate::platform::windows::take_public_port().await?;
            return Ok(Self::Listener(listener));
        }
        let listener = open_public_port(port)?;
        Ok(Self::Listener(tokio::net::TcpListener::from_std(listener)?))
    }

    /// The port that this process has opened itself.
    fn own_address(&self) -> Option<std::net::SocketAddr> {
        match self {
            Self::Listener(listener) if !gets_port_from_service() => listener.local_addr().ok(),
            _ => None,
        }
    }

    /// Whether this process has to open its port anew, because it serves only one family although the
    /// system has both. A service looks after its port itself.
    fn serves_too_little(&self) -> bool {
        self.own_address()
            .is_some_and(|address| !public_port::is_right(address, address.port()))
    }

    async fn accept(&self) -> std::io::Result<(tokio::net::TcpStream, std::net::SocketAddr)> {
        match self {
            Self::Listener(listener) => listener.accept().await,
            #[cfg(target_os = "linux")]
            Self::Service(passed) => passed.accept().await,
        }
    }
}

/// Serves `accepted` and what else waits in the kernel's queue. When that queue is full, the kernel
/// drops new connections, the owner's too, so it is emptied before the loop looks at anything else.
fn take_connections(
    listener: &PublicPort,
    accepted: (tokio::net::TcpStream, std::net::SocketAddr),
    strangers: &std::sync::Arc<Strangers>,
    mut serve: impl FnMut(tokio::net::TcpStream, std::net::SocketAddr, Stranger),
) {
    let waiting = std::iter::from_fn(|| listener.accept().now_or_never()?.ok());
    for (stream, addr) in std::iter::once(accepted).chain(waiting.take(64)) {
        let addr = public_port::origin(addr);
        let stranger = admit_connection(strangers, &stream, addr.ip());
        serve(stream, addr, stranger);
    }
}

fn is_port_in_use(err: &hbb_common::anyhow::Error) -> bool {
    err.downcast_ref::<std::io::Error>()
        .is_some_and(|err| err.kind() == std::io::ErrorKind::AddrInUse)
}

/// Says what became of the port `wanted` that this process has tried to open, and which one is open.
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(unused_variables))]
fn note_public_port(wanted: u16, err: Option<&hbb_common::anyhow::Error>, open: Option<u16>) {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        use crate::public_port_change::PublicPortChange;
        let outcome = Some(match err {
            None => PublicPortChange::Open,
            Some(err) if is_port_in_use(err) => PublicPortChange::Taken,
            Some(_) => PublicPortChange::Refused,
        });
        crate::ipc::public_port::note(crate::ipc::public_port::Report {
            wanted,
            outcome,
            open,
        });
    }
}

/// How often a server without a password reads the files again. They may only not have been
/// readable for a moment when it started.
const PASSWORD_SEARCH_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60);

/// How often a server without a service looks whether its port is still the right one.
const PORT_LOOK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60);

#[cfg_attr(not(target_os = "android"), allow(unused_variables))]
async fn direct_server(
    server: ServerPtr,
    android_generation: Option<u64>,
    connection_cancellation: hbb_common::tokio_util::sync::CancellationToken,
) {
    let mut listener: Option<(PublicPort, ListenerBoundGuard)> = None;
    let mut port = 0;
    note_listener_closed("opening");
    // R-D7a (Android, N1/F1 fix): the service-owned-listener generation this accept task runs
    // under is PASSED IN BY VALUE from the JNI `startServer` entry (android_begin_generation's
    // return, via start_server -> start_direct_only), NOT re-loaded from the global here. A late
    // `load()` could adopt a generation a concurrent stop/re-start already superseded — the N1/F1
    // orphaned-listener race — so a "stopped" service's accept task could keep the socket bound.
    // Using the captured value, `MainService.onDestroy` -> `deactivateServer` deactivates this exact
    // generation, so the loop-top snapshot below fails, drops the `listener` local, and stops
    // accepting. Desktop/iOS: absent — the listener lifetime is the process/unit lifetime (R-X9).
    #[cfg(target_os = "android")]
    let my_generation = match android_generation {
        Some(g) => g,
        None => {
            log::error!(
                "R-D7a: direct_server started on Android with no service generation — fail closed (not binding)"
            );
            return;
        }
    };
    #[cfg(target_os = "android")]
    let mut seen_rebuild_epoch = match android_listener_lifecycle_snapshot(my_generation) {
        Some(epoch) => epoch,
        None => {
            log::error!(
                "R-D7a: direct_server generation was inactive or superseded before listener startup — fail closed (not binding)"
            );
            return;
        }
    };
    // R-T12: the consecutive resource-exhaustion streak, driving the escalating bounded back-off in
    // the error arm below; reset on any successful accept or the benign 1s poll-timeout.
    let mut accept_err_streak: u32 = 0;
    let strangers = Strangers::new(room_for_strangers());
    #[cfg(target_os = "macos")]
    let asks = tokio::spawn(ask_service_for_port());
    let turns = tokio::spawn({
        let strangers = std::sync::Arc::clone(&strangers);
        async move { strangers.grant_turns().await }
    });
    // The consecutive bind()-error streak, driving the escalating bounded back-off in the bind arm
    // below before RE-attempting the bind. The streak resets on a successful bind.
    let mut bind_err_streak: u32 = 0;
    // R-S9 fail-closed park: true while the listener is parked because no permanent password is
    // set, so the loud "PARKED" diagnostic below is logged once per entry into that state rather
    // than on every 1s poll. Reset the moment a usable password is present.
    let mut parked_no_password = false;
    let mut next_password_search = tokio::time::Instant::now() + PASSWORD_SEARCH_INTERVAL;
    let mut next_look_at_port = tokio::time::Instant::now() + PORT_LOOK_INTERVAL;
    // The port that did not open, and when it is tried again.
    let mut refused_port: Option<(u16, tokio::time::Instant)> = None;
    let mut connection_tasks = tokio::task::JoinSet::<DirectConnectionTaskResult>::new();
    'admission: loop {
        #[cfg(windows)]
        crate::platform::windows::note_network_turn(listener.is_some());
        reap_ready_direct_connection_tasks(&mut connection_tasks);
        // R-T9 (§20): on graceful shutdown, leave admission. The common tail drops the listener,
        // cancels every task admitted by this owner, and joins the complete set before returning to
        // the retained desktop/Android lifecycle owner.
        if connection_cancellation.is_cancelled() || crate::server::is_shutting_down() {
            log::info!("R-T9: shutdown — direct_server stops accepting");
            break 'admission;
        }
        // R-D7a (Android): the foreground service that owns this listener was destroyed
        // (MainService.onDestroy -> deactivateServer -> exact stop convergence deactivated it).
        // Leave admission so the common close/cancel/drain tail runs. No config write — symmetric
        // with the desktop R-T9 edge above; a "service stopped, listener still bound" half-state is
        // unrepresentable. (Desktop/iOS never take this branch.)
        #[cfg(target_os = "android")]
        {
            let rebuild_epoch = match android_listener_lifecycle_snapshot(my_generation) {
                Some(epoch) => epoch,
                None => {
                    log::info!(
                        "R-D7a: Android service stopped — direct_server drops the listener and stops accepting"
                    );
                    break 'admission;
                }
            };
            if rebuild_epoch != seen_rebuild_epoch {
                seen_rebuild_epoch = rebuild_epoch;
                if listener.is_some() {
                    // R-T13: an exact-generation network-change rebuild drops the existing listener
                    // so the next iteration re-enters the audited bind path.
                    log::info!(
                        "R-T13: rebuilding direct listener after exact-generation Android network change"
                    );
                    // R-G1: dropping the listener tuple publishes false; the next successful bind
                    // constructs a fresh guard and publishes true.
                    listener = None;
                    continue;
                }
            }
        }
        // R-S9 fail-closed: the "listen IFF a permanent password is set"
        // invariant is enforced at RUNTIME here — this park is now the PRIMARY guard for
        // the empty-password case (the startup exit that used to also cover it was removed
        // from assert_startup_invariants — finding D — because it crashed the shared-process
        // Android app and was redundant with this park). Two entry paths, both fail closed:
        //   - fresh start with no password provisioned: `listener` is already None, so
        //     NOTHING is ever bound; log the parked state once and keep polling;
        //   - password CLEARED at runtime (set_permanent_password("") from the UI) while
        //     listening: drop the listener so no bound-but-dead socket lingers.
        // Either way the bind block below stays skipped until a password is set, when it
        // re-binds. The per-connection gate (server.rs,
        // R-S9) already refuses every connection in this window, so no listener is ever an
        // access path without a password — the socket simply tracks the credential. This loop runs
        // once per accepted connection, so the status is read from memory (server.rs).
        let prs_status = crate::server::effective_permanent_password_prs_status().await;
        if !prs_status.is_available() {
            if listener.is_some() {
                match prs_status {
                    PermanentPasswordPrsRead::UndecryptableStorage => log::error!(
                        "R-S9: stored permanent password PRS cannot be decrypted - dropping the direct listener until the password is provisioned again"
                    ),
                    PermanentPasswordPrsRead::Empty => log::warn!(
                        "R-S9: permanent password cleared at runtime - dropping the direct listener until one is set again"
                    ),
                    PermanentPasswordPrsRead::Available(_) => {}
                }
                // R-G1: dropping the listener tuple runs its ListenerBoundGuard Drop -> false.
                listener = None;
            } else if !parked_no_password {
                // Log ONCE per entry so a --service / Android app started before password
                // provisioning is diagnosable rather than silently non-listening.
                match prs_status {
                    PermanentPasswordPrsRead::UndecryptableStorage => log::error!(
                        "R-S9: stored permanent password PRS cannot be decrypted - the direct listener is PARKED (nothing bound, all connections refused) until the password is provisioned again"
                    ),
                    PermanentPasswordPrsRead::Empty => log::warn!(
                        "R-S9: no permanent password set - the direct listener is PARKED (nothing bound, all connections refused) until one is provisioned"
                    ),
                    PermanentPasswordPrsRead::Available(_) => {}
                }
            }
            parked_no_password = true;
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            if !gets_port_from_service() {
                crate::ipc::public_port::note(crate::ipc::public_port::Report {
                    wanted: port_to_open().unwrap_or_default(),
                    outcome: Some(crate::public_port_change::PublicPortChange::NoPassword),
                    open: None,
                });
            }
            // The child of a service gets its password from there and never uses one of its own.
            if tokio::time::Instant::now() >= next_password_search
                && !crate::common::is_service_owned_server_process()
            {
                tokio::task::spawn_blocking(Config::find_missing_password).await.ok();
                next_password_search = tokio::time::Instant::now() + PASSWORD_SEARCH_INTERVAL;
            }
            note_listener_closed(match prs_status {
                PermanentPasswordPrsRead::UndecryptableStorage => "password-unreadable",
                _ => "no-password",
            });
            tokio::select! {
                biased;
                _ = connection_cancellation.cancelled() => break 'admission,
                completed = connection_tasks.join_next(), if !connection_tasks.is_empty() => {
                    if let Some(completed) = completed {
                        report_direct_connection_task(completed);
                    }
                }
                _ = sleep(1.) => {}
            }
            continue;
        }
        parked_no_password = false;
        // R-D4 / R-F4 / R-X9: the direct listener is UNCONDITIONAL — it is the box's only
        // inbound path (§17), so it has no enable-toggle at all. Upstream's `direct-server`
        // option (which gated the listener) was REMOVED from the tree entirely (R-G4 / R-SV1),
        // and the stop-service runtime toggle that could suppress it is now excised too (R-X9):
        // the listener reads no option to decide whether to start — it always starts. An
        // administrator chooses the port (R-F4).
        if tokio::time::Instant::now() >= next_look_at_port {
            next_look_at_port = tokio::time::Instant::now() + PORT_LOOK_INTERVAL;
            if listener.as_ref().is_some_and(|(port, _)| port.serves_too_little()) {
                log::info!("The public port is opened anew, for IPv4 and IPv6");
                listener = None;
            }
        }
        #[cfg(windows)]
        if listener.is_some() && crate::platform::windows::has_another_public_port() {
            log::info!("The service has opened another public port");
            listener = None;
        }
        // Another number was chosen. The former port stays open until the new one is, so that a wrong
        // number locks nobody out.
        let own_port = listener
            .as_ref()
            .and_then(|(port, _)| port.own_address())
            .map(|address| address.port());
        let wanted = port_to_open().filter(|_| own_port.is_some());
        let has_to_wait = |wanted| {
            let now = tokio::time::Instant::now();
            refused_port.is_some_and(|(port, until)| port == wanted && now < until)
        };
        if wanted.is_some() && wanted == own_port {
            note_public_port(port, None, own_port);
        } else if let Some(wanted) = wanted.filter(|wanted| !has_to_wait(*wanted)) {
            match PublicPort::open(wanted).await {
                Ok(opened) => {
                    log::info!("The public port is {wanted} now");
                    // The guard stays: something was open all the time.
                    if let Some((current, _)) = listener.as_mut() {
                        *current = opened;
                    }
                    port = wanted;
                    note_public_port(wanted, None, Some(wanted));
                }
                Err(err) => {
                    log::error!("Port {port} stays open, because port {wanted} does not open: {err}");
                    let pause = std::time::Duration::from_secs(5);
                    refused_port = Some((wanted, tokio::time::Instant::now() + pause));
                    note_public_port(wanted, Some(&err), Some(port));
                }
            }
        }
        if listener.is_none() {
            let Some(wanted) = port_to_open() else {
                sleep(1.).await;
                continue;
            };
            port = wanted;
            let bind_result = PublicPort::open(port).await;
            match bind_result {
                Ok(l) => {
                    bind_err_streak = 0; // a successful bind resets the retry back-off
                    note_listener_closed("opening");
                    // R-G1 (verify-ground-truth): the listener is bound — store it WITH a fresh
                    // ListenerBoundGuard, whose `new()` publishes DIRECT_LISTENER_BOUND = true. The
                    // guard now lives inside `listener`, so it is dropped (publishing false) on every
                    // teardown path, including an unexpected task cancellation (R2-1 fix).
                    listener = Some((l, ListenerBoundGuard::new()));
                    if gets_port_from_service() {
                        log::info!("Direct server listening on: the port of the service");
                    } else {
                        log::info!("Direct server listening on: port {port}");
                        note_public_port(port, None, Some(port));
                    }
                }
                Err(err) => {
                    // A bind failure (e.g. a transient EADDRINUSE while a
                    // just-exited --server's socket lingers in TIME_WAIT on a fast restart) is
                    // retried — it is not terminal. The listener
                    // always binds the same port again: back off a bounded, escalating
                    // amount (100ms·2^streak, capped at 5s), then fall back to the top of the accept loop —
                    // `listener` is still None, so the next iteration re-enters this bind path, while the
                    // loop top honors shutdown (R-T9), the Android rebuild epoch (R-T13), and the runtime
                    // password check (R-S9).
                    if !gets_port_from_service() {
                        note_public_port(port, Some(&err), None);
                    }
                    if is_port_in_use(&err) {
                        note_listener_closed("port-in-use");
                    } else {
                        note_listener_closed(&format!("bind-failed:{err}"));
                    }
                    bind_err_streak = bind_err_streak.saturating_add(1);
                    let backoff_ms = (100u64 << bind_err_streak.min(6)).min(5000);
                    log::error!(
                        "Failed to bind direct server on port {}: {} — retrying in {}ms",
                        port,
                        err,
                        backoff_ms
                    );
                    tokio::select! {
                        biased;
                        _ = connection_cancellation.cancelled() => break 'admission,
                        completed = connection_tasks.join_next(), if !connection_tasks.is_empty() => {
                            if let Some(completed) = completed {
                                report_direct_connection_task(completed);
                            }
                        }
                        _ = sleep(backoff_ms as f32 / 1000.0) => {}
                    }
                    continue;
                }
            }
        }
        if let Some((l, _)) = listener.as_mut() {
            // The loop reaps finished connections at its top, at least once a second.
            let accepted = tokio::select! {
                biased;
                _ = connection_cancellation.cancelled() => break 'admission,
                accepted = hbb_common::timeout(1000, l.accept()) => accepted,
            };
            match accepted {
                Ok(Ok(accepted)) => {
                    accept_err_streak = 0; // R-T12: a successful accept resets the error back-off
                    take_connections(l, accepted, &strangers, |stream, addr, stranger| {
                        let connection = crate::server::create_tcp_connection(
                            server.clone(),
                            stream,
                            addr,
                            stranger,
                            android_generation,
                            connection_cancellation.clone(),
                        );
                        connection_tasks.spawn(connection);
                    });
                }
                Ok(Err(e)) => {
                    crate::server::note_accept_error(port as u16, &e);
                    if let Some(pause) = pause_after_accept_error(&e, &mut accept_err_streak) {
                        tokio::select! {
                            biased;
                            _ = connection_cancellation.cancelled() => break 'admission,
                            completed = connection_tasks.join_next(), if !connection_tasks.is_empty() => {
                                if let Some(completed) = completed {
                                    report_direct_connection_task(completed);
                                }
                            }
                            _ = tokio::time::sleep(pause) => {}
                        }
                    }
                }
                Err(_) => {
                    // The 1s poll timeout — normal idle; loop to re-check disabled/port.
                    accept_err_streak = 0; // R-T12: idle, not erroring — reset the back-off
                }
            }
        } else {
            tokio::select! {
                biased;
                _ = connection_cancellation.cancelled() => break 'admission,
                completed = connection_tasks.join_next(), if !connection_tasks.is_empty() => {
                    if let Some(completed) = completed {
                        report_direct_connection_task(completed);
                    }
                }
                _ = sleep(1.) => {}
            }
        }
    }

    // Admission closes before cancellation reaches any connection. `JoinSet` is not used as an
    // abort-on-drop shortcut: every admitted task owns the scoped token, follows its normal
    // pre-key or authenticated-session teardown, and is joined before this listener generation
    // can report completion.
    drop(listener);
    connection_cancellation.cancel();
    turns.abort();
    #[cfg(target_os = "macos")]
    asks.abort();
    let drained = drain_direct_connection_tasks(&mut connection_tasks).await;
    log::info!("direct listener drained {drained} accepted connection task(s)");
}

#[cfg(test)]
mod accept_policy_tests {
    use super::*;
    use std::time::Duration;

    #[cfg(unix)]
    #[test]
    fn only_exhaustion_and_a_dead_listener_stop_the_accept_loop() {
        use hbb_common::libc;

        let pause = |code, streak: &mut u32| {
            pause_after_accept_error(&std::io::Error::from_raw_os_error(code), streak)
        };
        let mut streak = 0;
        // A peer that resets before the accept costs nobody else any time.
        for _ in 0..999 {
            assert_eq!(pause(libc::ECONNABORTED, &mut streak), None);
        }
        // Without a single connection in between, the listener itself has failed.
        assert!(pause(libc::EBADF, &mut streak).is_some());

        streak = 0;
        let exhaustion = [libc::EMFILE, libc::ENFILE, libc::ENOBUFS, libc::ENOMEM];
        for (code, expected) in exhaustion.into_iter().cycle().zip([50, 100, 200, 400, 800, 800]) {
            let expected = Duration::from_millis(expected);
            assert_eq!(pause(code, &mut streak), Some(expected));
        }
    }
}

#[cfg(test)]
mod direct_connection_task_tests {
    use super::{drain_direct_connection_tasks, DirectConnectionTaskResult};
    use hbb_common::{tokio, tokio_util::sync::CancellationToken};
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    #[tokio::test]
    async fn parent_cancellation_converges_every_owned_child_before_listener_completion() {
        let listener_cancellation = CancellationToken::new();
        let isolated_child = listener_cancellation.child_token();
        isolated_child.cancel();
        assert!(!listener_cancellation.is_cancelled());

        let completed = Arc::new(AtomicUsize::new(0));
        let mut tasks = tokio::task::JoinSet::<DirectConnectionTaskResult>::new();

        for _ in 0..2 {
            let task_cancellation = listener_cancellation.child_token();
            let task_completed = Arc::clone(&completed);
            tasks.spawn(async move {
                task_cancellation.cancelled().await;
                task_completed.fetch_add(1, Ordering::AcqRel);
                Ok(())
            });
        }

        listener_cancellation.cancel();
        assert_eq!(drain_direct_connection_tasks(&mut tasks).await, 2);
        assert!(tasks.is_empty());
        assert_eq!(completed.load(Ordering::Acquire), 2);
    }
}

// R-D4: the `CheckIfResendPk` no-op RAII shell (the original resent `register_pk` on a post-config-
// sync pk change — moot with no registration) is REMOVED with the mediator-shell sweep.
