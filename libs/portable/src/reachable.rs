//! Whether somebody can connect to this computer.

use super::viewer::GREETING;
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, TcpStream},
    thread::sleep,
    time::{Duration, Instant},
};
use windows::{
    core::{w, PCWSTR},
    Win32::System::Services::*,
};

pub(crate) const RUSTDESK_SERVICE: PCWSTR = w!("RustDesk");

/// The service has to run, and if a port is given, somebody has to answer there.
pub(crate) fn wait_until_reachable(port: Option<u16>, patience: Duration) -> Result<(), String> {
    let deadline = Instant::now() + patience;
    loop {
        let runs = service_state(RUSTDESK_SERVICE) == Some(SERVICE_RUNNING);
        if runs && port.map_or(true, |port| answers_within(port, Duration::ZERO)) {
            return Ok(());
        }
        if Instant::now() > deadline {
            return Err(if runs { "nobody can connect to it" } else { "its service does not run" }.to_owned());
        }
        sleep(Duration::from_secs(1));
    }
}

/// Somebody answers a viewer at the port. A connection alone says nothing: the service of the new release holds the port,
/// and Windows accepts connections for it even while the server process crashes at every start.
pub(crate) fn answers_within(port: u16, patience: Duration) -> bool {
    let greet = || {
        let mut viewer = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), Duration::from_secs(2))?;
        // Strangers may keep it busy.
        viewer.set_read_timeout(Some(Duration::from_secs(15)))?;
        viewer.write_all(&GREETING)?;
        viewer.read_exact(&mut [0])
    };
    let deadline = Instant::now() + patience;
    loop {
        if greet().is_ok() {
            return true;
        }
        if Instant::now() > deadline {
            return false;
        }
        sleep(Duration::from_millis(500));
    }
}

pub(crate) struct Service(pub(crate) SC_HANDLE);

impl Drop for Service {
    fn drop(&mut self) {
        unsafe { CloseServiceHandle(self.0) }.ok();
    }
}

pub(crate) fn manager() -> Result<Service, String> {
    unsafe { OpenSCManagerW(None, None, SC_MANAGER_ALL_ACCESS) }
        .map(Service)
        .map_err(|err| format!("the service manager of Windows does not answer: {err}"))
}

pub(crate) fn open_service(name: PCWSTR) -> Option<Service> {
    unsafe { OpenServiceW(manager().ok()?.0, name, SERVICE_ALL_ACCESS) }.map(Service).ok()
}

/// Nothing if there is no such service.
pub(crate) fn service_state(name: PCWSTR) -> Option<SERVICE_STATUS_CURRENT_STATE> {
    // Not even an administrator has all rights to every service of Windows.
    let service = unsafe { OpenServiceW(manager().ok()?.0, name, SERVICE_QUERY_STATUS) }.map(Service).ok()?;
    let mut status = SERVICE_STATUS::default();
    unsafe { QueryServiceStatus(service.0, &mut status) }.ok()?;
    Some(status.dwCurrentState)
}
