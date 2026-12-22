//! The public port that an administrator has chosen (R-F4).
//!
//! The service opens the port and stores the number (`direct_service::door`). Who may change it is for
//! the system to say: polkit on Linux, a token with administrator rights on Windows, and root on macOS.
//! A server that runs without a service belongs to the user who started it, and so does its port.

use super::{
    Connection, MainIpcRequest, MainIpcResponse, ServiceIpcRequest, ServiceIpcResponse,
    SERVICE_IPC_REQUEST_TIMEOUT_MS,
};
use crate::{direct_service::door, public_port_change::PublicPortChange};
use hbb_common::{bail, config::Config, log, tokio, ResultType};
use serde_derive::{Deserialize, Serialize};
use std::time::Duration;

/// Somebody may have to type the password of an administrator first, and then the port has to open.
const ANSWER_LIMIT_MS: u64 = 150_000;
const OWN_SERVER_LIMIT_MS: u64 = 30_000;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Report {
    /// See `Config::public_ports`.
    pub ports: Vec<u16>,
    /// Those that are open, if this process holds them.
    pub open: Option<Vec<u16>>,
}

fn report() -> Report {
    Report {
        ports: Config::public_ports(),
        open: door::open_here(),
    }
}

/// In the service: the answer to a request about the port, or `None` if it is about something else.
pub(crate) async fn answer(
    stream: &Connection,
    request: &ServiceIpcRequest,
) -> Option<ServiceIpcResponse> {
    match *request {
        ServiceIpcRequest::PublicPort {} => Some(ServiceIpcResponse::PublicPort(report())),
        ServiceIpcRequest::SetPublicPort { port } => {
            let outcome = match may_change(stream, port).await {
                Ok(true) if port != 0 => change_here(port).await,
                Ok(_) => PublicPortChange::Denied,
                Err(err) => {
                    log::warn!("Rejected a change of the public port: {err}");
                    PublicPortChange::Denied
                }
            };
            Some(ServiceIpcResponse::PublicPortSet { outcome })
        }
        // The server says this. Any other program of its user could, too, and all it would get is that
        // the former port closes. It can just as well end the server again and again.
        #[cfg(not(target_os = "windows"))]
        ServiceIpcRequest::LoginOnPublicPort { port } => {
            match tokio::task::spawn_blocking(move || Config::confirm_public_port(port)).await {
                Ok(Ok(())) => {}
                failed => log::error!("The former public port stays open: {failed:?}"),
            }
            Some(ServiceIpcResponse::Liveness {})
        }
        _ => None,
    }
}

#[cfg(not(target_os = "macos"))]
use door::ask_for as change_here;

/// The server of the user opens the port here, and asks for it every few seconds.
#[cfg(target_os = "macos")]
async fn change_here(port: u16) -> PublicPortChange {
    let ports = Config::public_ports();
    if !ports.contains(&port) {
        if let Err(err) = hbb_common::public_port::bind(port, |_| Ok(())) {
            log::warn!("The public port stays as it is, because {port} does not open: {err}");
            return match err.kind() {
                std::io::ErrorKind::AddrInUse => PublicPortChange::Taken,
                _ => PublicPortChange::Refused,
            };
        }
    }
    let has_password = Config::has_permanent_password();
    match Config::set_public_ports(&door::after_change(&ports, port, has_password)) {
        Ok(()) if has_password => PublicPortChange::Saved,
        Ok(()) => PublicPortChange::NoPassword,
        Err(err) => {
            log::error!("The public port {port} could not be stored: {err}");
            PublicPortChange::Failed
        }
    }
}

#[cfg(target_os = "linux")]
async fn may_change(stream: &Connection, port: u16) -> ResultType<bool> {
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
        let action = LinuxServiceAction::SetPublicPort { port };
        Ok(super::linux_pkcheck_authorizes_service_action(&asking, action, &cancelled)
            && sender()? == asking)
    })
    .await?
}

#[cfg(target_os = "macos")]
async fn may_change(stream: &Connection, _port: u16) -> ResultType<bool> {
    Ok(stream.peer_uid() == Some(0))
}

#[cfg(target_os = "windows")]
async fn may_change(stream: &Connection, _port: u16) -> ResultType<bool> {
    super::ipc_auth::windows_ipc_client_is_administrator(stream)
}

/// What this user's own server says about its port. After an update, a window that is still open is not
/// the installed program any more, and the service refuses it. The server belongs to the service then
/// and says nothing.
fn own_server() -> ResultType<Report> {
    match super::get_config(super::PUBLIC_PORT_CONFIG_NAME)? {
        Some(state) => Ok(serde_json::from_str(&state)?),
        None => bail!("The service answers only the installed program"),
    }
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
    if !crate::platform::is_installed() {
        own_server()?;
        return change_own_server(port);
    }
    match ask_service(ServiceIpcRequest::SetPublicPort { port }, ANSWER_LIMIT_MS)? {
        ServiceIpcResponse::PublicPortSet { outcome } => Ok(outcome),
        other => bail!("The service gave another answer: {other:?}"),
    }
}

#[tokio::main(flavor = "current_thread")]
async fn change_own_server(port: u16) -> ResultType<PublicPortChange> {
    let request = MainIpcRequest::SetPublicPort { port };
    match super::main_ipc_request(request, OWN_SERVER_LIMIT_MS).await? {
        MainIpcResponse::PublicPortSet { outcome } => Ok(outcome),
        _ => bail!("The server gave another answer"),
    }
}

/// In the server of a service: somebody has proved the password on `port`.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn note_login(port: u16) -> ResultType<()> {
    let tell = || {
        let request = ServiceIpcRequest::LoginOnPublicPort { port };
        ask_service(request, SERVICE_IPC_REQUEST_TIMEOUT_MS).map(drop)
    };
    // The service turns some away when many ask at once.
    for _ in 0..3 {
        if tell().is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    tell()
}

#[tokio::main(flavor = "current_thread")]
async fn ask_service(request: ServiceIpcRequest, limit_ms: u64) -> ResultType<ServiceIpcResponse> {
    ask(request, limit_ms).await
}

pub(super) async fn ask(request: ServiceIpcRequest, limit_ms: u64) -> ResultType<ServiceIpcResponse> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_messages_are_closed() {
        for (request, frame) in [
            (ServiceIpcRequest::PublicPort {}, r#"{"t":"PublicPort"}"#),
            (
                ServiceIpcRequest::SetPublicPort { port: 443 },
                r#"{"t":"SetPublicPort","port":443}"#,
            ),
            #[cfg(not(target_os = "windows"))]
            (
                ServiceIpcRequest::LoginOnPublicPort { port: 443 },
                r#"{"t":"LoginOnPublicPort","port":443}"#,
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
