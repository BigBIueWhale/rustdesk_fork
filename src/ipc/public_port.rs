//! The public port that an administrator has chosen (R-F4).
//!
//! The service stores the number and opens the port. Who may change it is for the system to say:
//! polkit on Linux, a token with administrator rights on Windows, and root on macOS. A server that
//! runs without a service belongs to the user who started it, and so does its port.

use super::{Connection, ServiceIpcRequest, ServiceIpcResponse, SERVICE_IPC_REQUEST_TIMEOUT_MS};
use crate::public_port_change::PublicPortChange;
use hbb_common::{
    bail,
    config::{keys::OPTION_PUBLIC_PORT, Config},
    log,
    tokio::{
        self,
        sync::{watch, Mutex},
    },
    ResultType,
};
use serde_derive::{Deserialize, Serialize};
use std::{sync::OnceLock, time::Duration};

/// Somebody may have to type the password of an administrator first, and then the port has to open.
const ANSWER_LIMIT_MS: u64 = 150_000;
/// The service tries a port again every five seconds.
const OPEN_LIMIT: Duration = Duration::from_secs(7);

/// How it is with the public port. Whoever opens it in this process says so.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Report {
    pub wanted: u16,
    /// What became of the wanted port, or nothing if nobody has tried yet.
    pub outcome: Option<PublicPortChange>,
    /// The port that is open. It can be the former one.
    pub open: Option<u16>,
}

fn reports() -> &'static watch::Sender<Report> {
    static REPORTS: OnceLock<watch::Sender<Report>> = OnceLock::new();
    REPORTS.get_or_init(|| watch::channel(Report::default()).0)
}

pub(crate) fn note(report: Report) {
    reports().send_if_modified(|last| std::mem::replace(last, report) != report);
}

/// What this process knows about its port. The number that is stored is right in any case.
fn report() -> Report {
    let last = *reports().borrow();
    let wanted = Config::public_port();
    Report {
        wanted,
        outcome: last.outcome.filter(|_| last.wanted == wanted),
        open: last.open,
    }
}

/// Stores the port and waits until it is open, or until it is clear why it is not.
async fn store(port: u16) -> PublicPortChange {
    /// One change after the other: the last one stored is the last one opened.
    static CHANGE: Mutex<()> = Mutex::const_new(());
    let _turn = CHANGE.lock().await;
    match tokio::task::spawn_blocking(move || Config::set_public_port(port)).await {
        Ok(Ok(())) => {}
        failed => {
            log::error!("The public port {port} could not be stored: {failed:?}");
            return PublicPortChange::Failed;
        }
    }
    outcome_of(port).await
}

async fn outcome_of(port: u16) -> PublicPortChange {
    let mut reports = reports().subscribe();
    let tried = reports.wait_for(|last| last.wanted == port && last.outcome.is_some());
    let outcome = match tokio::time::timeout(OPEN_LIMIT, tried).await {
        Ok(Ok(last)) => last.outcome,
        _ => None,
    };
    outcome.unwrap_or(PublicPortChange::Saved)
}

/// In the service: the answer to a request about the port, or `None` if it is about something else.
pub(crate) async fn answer(
    stream: &Connection,
    request: &ServiceIpcRequest,
) -> Option<ServiceIpcResponse> {
    match *request {
        ServiceIpcRequest::PublicPort {} => Some(ServiceIpcResponse::PublicPort(report())),
        ServiceIpcRequest::SetPublicPort { port } => {
            let outcome = match may_change(stream).await {
                Ok(true) if port != 0 => store(port).await,
                Ok(_) => PublicPortChange::Denied,
                Err(err) => {
                    log::warn!("Rejected a change of the public port: {err}");
                    PublicPortChange::Denied
                }
            };
            Some(ServiceIpcResponse::PublicPortSet { outcome })
        }
        _ => None,
    }
}

#[cfg(target_os = "linux")]
async fn may_change(stream: &Connection) -> ResultType<bool> {
    use super::{ipc_auth::authenticate_linux_service_requester, LinuxServiceAction};
    use hbb_common::platform::linux::LoginctlLookup;
    use std::{
        os::fd::{AsRawFd as _, BorrowedFd},
        time::Instant,
    };

    // The socket keeps saying who is at the other end while this waits for somebody's password.
    let peer = unsafe { BorrowedFd::borrow_raw(stream.inner.get_ref().as_raw_fd()) };
    let peer = peer.try_clone_to_owned()?;
    tokio::task::spawn_blocking(move || {
        let shutdown = crate::server::shutdown_token();
        let cancelled = || shutdown.is_cancelled();
        let sender = || -> ResultType<super::PeerProcessIdentity> {
            let limit = Duration::from_millis(SERVICE_IPC_REQUEST_TIMEOUT_MS);
            let mut lookup = LoginctlLookup::new(Instant::now() + limit, &cancelled);
            lookup.check_pending()?;
            let sender = authenticate_linux_service_requester(&peer, &mut lookup)?;
            lookup.check_pending()?;
            Ok(sender)
        };
        let asking = sender()?;
        let action = LinuxServiceAction::SetPublicPort;
        Ok(super::linux_pkcheck_authorizes_service_action(&asking, action, &cancelled)
            && sender()? == asking)
    })
    .await?
}

#[cfg(target_os = "macos")]
async fn may_change(stream: &Connection) -> ResultType<bool> {
    Ok(stream.peer_uid() == Some(0))
}

#[cfg(target_os = "windows")]
async fn may_change(stream: &Connection) -> ResultType<bool> {
    super::ipc_auth::windows_ipc_client_is_administrator(stream)
}

/// Asks the service about the port, or this user's own server.
pub fn current() -> ResultType<Report> {
    if !crate::platform::is_installed() {
        return own_server();
    }
    match ask_service(ServiceIpcRequest::PublicPort {}, SERVICE_IPC_REQUEST_TIMEOUT_MS)? {
        ServiceIpcResponse::PublicPort(report) => Ok(report),
        other => bail!("The service gave another answer: {other:?}"),
    }
}

/// Changes the port and returns once the change has taken effect.
pub fn change(port: u16) -> ResultType<PublicPortChange> {
    if crate::platform::is_installed() {
        return match ask_service(ServiceIpcRequest::SetPublicPort { port }, ANSWER_LIMIT_MS)? {
            ServiceIpcResponse::PublicPortSet { outcome } => Ok(outcome),
            other => bail!("The service gave another answer: {other:?}"),
        };
    }
    super::set_option(OPTION_PUBLIC_PORT, &port.to_string())?;
    let began = std::time::Instant::now();
    loop {
        match own_server()? {
            Report {
                wanted,
                outcome: Some(outcome),
                ..
            } if wanted == port => return Ok(outcome),
            _ if began.elapsed() > OPEN_LIMIT => return Ok(PublicPortChange::Saved),
            _ => std::thread::sleep(Duration::from_millis(100)),
        }
    }
}

#[tokio::main(flavor = "current_thread")]
async fn ask_service(request: ServiceIpcRequest, limit_ms: u64) -> ResultType<ServiceIpcResponse> {
    let mut stream = super::connect_service(SERVICE_IPC_REQUEST_TIMEOUT_MS).await?;
    stream
        .send_service_request_timeout(&request, SERVICE_IPC_REQUEST_TIMEOUT_MS)
        .await?;
    match stream.next_service_response_timeout(limit_ms).await? {
        Some(response) => Ok(response),
        None => bail!("The service gave no answer"),
    }
}

/// What a server says about its port through the main channel.
pub(super) fn state_of_this_server() -> String {
    serde_json::to_string(&report()).unwrap_or_default()
}

fn own_server() -> ResultType<Report> {
    match super::get_config(super::PUBLIC_PORT_CONFIG_NAME)? {
        Some(state) => Ok(serde_json::from_str(&state)?),
        None => bail!("The server does not say which port it has"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_change_is_reported_when_the_port_has_been_tried() {
        let said = |wanted, outcome| {
            note(Report {
                wanted,
                outcome,
                open: Some(21),
            })
        };
        said(22, Some(PublicPortChange::Open));
        let told = tokio::spawn(outcome_of(23));
        tokio::time::sleep(Duration::from_millis(50)).await;
        // Neither another port nor one that nobody has tried is an answer.
        said(24, Some(PublicPortChange::Open));
        said(23, None);
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!told.is_finished());
        said(23, Some(PublicPortChange::Taken));
        assert_eq!(told.await.unwrap(), PublicPortChange::Taken);
    }

    #[test]
    fn the_messages_are_closed() {
        for (request, frame) in [
            (ServiceIpcRequest::PublicPort {}, r#"{"t":"PublicPort"}"#),
            (
                ServiceIpcRequest::SetPublicPort { port: 443 },
                r#"{"t":"SetPublicPort","port":443}"#,
            ),
        ] {
            assert_eq!(serde_json::to_string(&request).unwrap(), frame);
            assert_eq!(serde_json::from_str::<ServiceIpcRequest>(frame).unwrap(), request);
        }
        for frame in [
            r#"{"t":"SetPublicPort"}"#,
            r#"{"t":"SetPublicPort","port":65536}"#,
            r#"{"t":"SetPublicPort","port":"443"}"#,
            r#"{"t":"SetPublicPort","port":443,"force":true}"#,
        ] {
            assert!(serde_json::from_str::<ServiceIpcRequest>(frame).is_err(), "{frame}");
        }
    }
}
