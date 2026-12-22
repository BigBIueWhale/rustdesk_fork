//! Keeps the public port for administrators, also while the service does not run.
//!
//! The service holds the port only while it runs. Before it starts after boot, and while Windows
//! starts it again after a crash, any program could take the port and keep the owner out. Windows
//! itself can give it away too, in the ranges that it hands to Hyper-V. A persistent reservation
//! stops both: only a socket that names its token may have the port then, and only administrators
//! can learn that.
//!
//! It goes when somebody stops the service, so that nothing stays behind when it is removed. It
//! stays when the computer shuts down.

use crate::direct_service::{door, public_address};
use hbb_common::{log, tcp::bind_listener};
use std::{io, net::TcpListener, os::windows::io::AsRawSocket};
use windows::Win32::{
    NetworkManagement::IpHelper::{
        CreatePersistentTcpPortReservation, DeletePersistentTcpPortReservation,
        LookupPersistentTcpPortReservation,
    },
    Networking::WinSock::{WSAIoctl, SIO_ASSOCIATE_PORT_RESERVATION, SOCKET},
};

fn port_in_network_order() -> u16 {
    public_address().port().to_be()
}

fn reserve() -> io::Result<u64> {
    let mut token = 0;
    let created = unsafe { CreatePersistentTcpPortReservation(port_in_network_order(), 1, &mut token) };
    if created == 0 {
        return Ok(token);
    }
    // The reservation of the last start. The token can change with every start of Windows.
    let found = unsafe { LookupPersistentTcpPortReservation(port_in_network_order(), 1, &mut token) };
    if found == 0 {
        return Ok(token);
    }
    Err(io::Error::from_raw_os_error(created as i32))
}

pub(super) fn release() {
    let deleted = unsafe { DeletePersistentTcpPortReservation(port_in_network_order(), 1) };
    if deleted != 0 {
        log::info!(
            "The public port was not reserved: {}",
            io::Error::from_raw_os_error(deleted as i32)
        );
    }
}

fn open_reserved(token: u64) -> io::Result<TcpListener> {
    let wanted = public_address();
    // Windows gives the socket a port of the reservation, which has only this one.
    let bound = bind_listener((wanted.ip(), 0).into(), |socket| {
        let mut returned = 0;
        let associated = unsafe {
            WSAIoctl(
                SOCKET(socket.as_raw_socket() as usize),
                SIO_ASSOCIATE_PORT_RESERVATION,
                Some((&token as *const u64).cast()),
                std::mem::size_of::<u64>() as u32,
                None,
                0,
                &mut returned,
                None,
                None,
            )
        };
        if associated == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    })?;
    let port = bound.local_addr()?.port();
    if port != wanted.port() {
        return Err(io::Error::new(
            io::ErrorKind::Other,
            format!("Windows gave port {port} instead of the reserved one"),
        ));
    }
    door::listen(bound)
}

/// Opens the public port, and reserves it if Windows allows that.
pub(super) fn open_public_port() -> io::Result<TcpListener> {
    let token = match reserve() {
        Ok(token) => token,
        Err(err) => {
            log::warn!("Windows does not reserve the public port: {err}");
            return door::open_public_port();
        }
    };
    open_reserved(token).or_else(|err| {
        // Another program still has the port from before. It does not get it again.
        if err.kind() == io::ErrorKind::AddrInUse {
            return Err(err);
        }
        // A reservation that does not serve us must not keep us out.
        log::error!("The reserved public port cannot be used: {err}");
        release();
        door::open_public_port()
    })
}
