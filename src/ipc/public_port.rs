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
use std::{sync::OnceLock, time::Duration};

/// Somebody may have to type the password of an administrator first, and then the port has to open.
const ANSWER_LIMIT_MS: u64 = 150_000;
/// The service tries a port again every five seconds.
const OPEN_LIMIT: Duration = Duration::from_secs(7);

/// What this process last did with the public port: the number that it tried, and the outcome.
type Attempt = Option<(u16, PublicPortChange)>;

fn attempts() -> &'static watch::Sender<Attempt> {
    static ATTEMPTS: OnceLock<watch::Sender<Attempt>> = OnceLock::new();
    ATTEMPTS.get_or_init(|| watch::channel(None).0)
}

/// Whoever opens the public port in this process says here what became of it.
pub(crate) fn note_attempt(port: u16, outcome: PublicPortChange) {
    attempts().send_if_modified(|last| last.replace((port, outcome)) != Some((port, outcome)));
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
    let mut attempts = attempts().subscribe();
    let tried = attempts.wait_for(|last| matches!(last, Some((tried, _)) if *tried == port));
    match tokio::time::timeout(OPEN_LIMIT, tried).await {
        Ok(Ok(last)) => last.map_or(PublicPortChange::Closed, |(_, outcome)| outcome),
        _ => PublicPortChange::Closed,
    }
}

/// In the service: the answer to a request about the port, or `None` if it is about something else.
pub(crate) async fn answer(
    stream: &Connection,
    request: &ServiceIpcRequest,
) -> Option<ServiceIpcResponse> {
    match *request {
        ServiceIpcRequest::PublicPort {} => Some(ServiceIpcResponse::PublicPort {
            port: Config::public_port(),
        }),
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

/// Asks the service for the port, or this user's own server.
pub fn current() -> ResultType<u16> {
    if crate::platform::is_installed() {
        return match ask_service(ServiceIpcRequest::PublicPort {}, SERVICE_IPC_REQUEST_TIMEOUT_MS)? {
            ServiceIpcResponse::PublicPort { port } => Ok(port),
            other => bail!("The service gave another answer: {other:?}"),
        };
    }
    Ok(own_server()?.0)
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
            (tried, Some(outcome)) if tried == port => return Ok(outcome),
            _ if began.elapsed() > OPEN_LIMIT => return Ok(PublicPortChange::Closed),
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

/// What a server says about its port through the main channel: the number, and what became of it.
pub(super) fn state_of_this_server() -> String {
    let port = Config::public_port();
    let outcome = match *attempts().borrow() {
        Some((tried, outcome)) if tried == port => Some(outcome),
        _ => None,
    };
    serde_json::json!((port, outcome)).to_string()
}

fn own_server() -> ResultType<(u16, Option<PublicPortChange>)> {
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
        let port = 45_678;
        let opened = tokio::spawn(async move {
            // What was said about another port is no answer.
            note_attempt(port - 1, PublicPortChange::Open);
            tokio::time::sleep(Duration::from_millis(50)).await;
            note_attempt(port, PublicPortChange::Taken);
        });
        let mut attempts = attempts().subscribe();
        let last = attempts
            .wait_for(|last| matches!(last, Some((tried, _)) if *tried == port))
            .await
            .unwrap()
            .clone();
        assert_eq!(last, Some((port, PublicPortChange::Taken)));
        opened.await.unwrap();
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
