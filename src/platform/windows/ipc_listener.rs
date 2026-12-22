//! The accept side of the local IPC pipes.
//!
//! A service-owned pipe name lives under `ProtectedPrefix\Administrators`, where only
//! administrators and LocalSystem may create names, so no user can take one before the service
//! does. The name is then kept for the life of the process: a listener is never dropped and bound
//! again, because a pipe name survives for as long as any client holds its end open, and one such
//! client would be enough to make the second bind fail.
//!
//! Who may connect follows the logged-on user instead: the ACL of the live pipe is updated in
//! place when that changes, including when somebody logs on to a session that already existed.

use super::{
    windows_sensitive_pipe_kernel_sddl, windows_sensitive_security_descriptor_sddl, ResultType,
    WindowsSensitiveSecurityDescriptor,
};
use crate::ipc;
use hbb_common::{
    anyhow::anyhow,
    bail, log,
    tokio::{
        self,
        net::windows::named_pipe::{NamedPipeServer, ServerOptions},
    },
};
use std::{io, os::windows::io::AsRawHandle, ptr::null_mut, time::Duration};
use windows::{
    core::{BOOL, PCWSTR},
    Win32::{
        Foundation::HANDLE,
        Security::{
            Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
                SetSecurityInfo, SE_KERNEL_OBJECT,
            },
            GetSecurityDescriptorDacl, IsWellKnownSid, WinBuiltinAdministratorsSid,
            WinLocalSystemSid, ACL, DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
            PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES,
        },
        System::SystemServices::SECURITY_DESCRIPTOR_REVISION,
    },
};

const PIPE_BUFFER_BYTES: u32 = 65536;
const PRINCIPAL_POLL: Duration = Duration::from_secs(1);

pub(crate) struct WindowsIpcListener {
    postfix: String,
    path: String,
    service_owned: bool,
    sddl: String,
    pipe: NamedPipeServer,
    next_principal_check: tokio::time::Instant,
    failed_accepts: u32,
    accept_after: Option<tokio::time::Instant>,
}

impl WindowsIpcListener {
    pub(crate) fn bind(postfix: &str) -> ResultType<Self> {
        let (path, owner) = ipc::windows_server_pipe(postfix);
        let service_owned = owner == ipc::WindowsIpcOwner::Service;
        let sddl = ipc::windows_ipc_listener_sddl(postfix)?;
        // In the shared namespace, insisting on the first instance is what refuses a squatter. In
        // the protected one there is none, and a client left over from an earlier service process
        // may still be keeping the name alive, so this process joins it and corrects its ACL.
        let pipe = create_instance(&path, &sddl, !service_owned, service_owned)
            .map_err(|err| anyhow!("Could not create IPC pipe '{path}': {err}"))?;
        if service_owned {
            require_privileged_owner(&pipe)?;
            set_dacl(&pipe, &sddl)?;
        }
        Ok(Self {
            postfix: postfix.to_owned(),
            path,
            service_owned,
            sddl,
            pipe,
            next_principal_check: tokio::time::Instant::now() + PRINCIPAL_POLL,
            failed_accepts: 0,
            accept_after: None,
        })
    }

    /// Accepts the next client. While accepting keeps failing, the pauses between attempts grow,
    /// which also bounds what callers log.
    pub(crate) async fn next(&mut self) -> io::Result<NamedPipeServer> {
        if let Some(accept_after) = self.accept_after {
            tokio::time::sleep_until(accept_after).await;
        }
        let accepted = self.accept().await;
        if accepted.is_ok() {
            self.failed_accepts = 0;
            self.accept_after = None;
        } else {
            self.failed_accepts = self.failed_accepts.saturating_add(1);
            self.accept_after = Some(
                tokio::time::Instant::now() + ipc::windows_ipc_accept_pause(self.failed_accepts),
            );
        }
        accepted
    }

    async fn accept(&mut self) -> io::Result<NamedPipeServer> {
        if self.service_owned && ipc::windows_ipc_admits_logged_on_user(&self.postfix) {
            loop {
                tokio::select! {
                    connected = self.pipe.connect() => {
                        connected?;
                        break;
                    }
                    _ = tokio::time::sleep_until(self.next_principal_check) => {
                        self.next_principal_check = tokio::time::Instant::now() + PRINCIPAL_POLL;
                        self.follow_principal();
                    }
                }
            }
        } else {
            self.pipe.connect().await?;
        }
        // The next instance exists before the connected one is handed out, so the name is held
        // without a gap.
        let next = create_instance(&self.path, &self.sddl, false, self.service_owned)?;
        Ok(std::mem::replace(&mut self.pipe, next))
    }

    fn follow_principal(&mut self) {
        let current = match ipc::windows_ipc_listener_sddl(&self.postfix) {
            Ok(sddl) => sddl,
            Err(err) => {
                log::trace!("Could not determine who may use ipc{}: {err}", self.postfix);
                return;
            }
        };
        if current == self.sddl {
            return;
        }
        match set_dacl(&self.pipe, &current) {
            Ok(()) => {
                log::info!(
                    "Access to ipc{} now follows the current logon",
                    self.postfix
                );
                self.sddl = current;
            }
            // Accept-time authorization still applies. Trying again soon would only repeat this.
            Err(err) => {
                log::warn!("Could not update access to ipc{}: {err}", self.postfix);
                self.next_principal_check =
                    tokio::time::Instant::now() + ipc::WINDOWS_IPC_LONGEST_PAUSE;
            }
        }
    }
}

fn parse_descriptor(sddl: &str) -> ResultType<WindowsSensitiveSecurityDescriptor> {
    let sddl = super::wide_string(sddl);
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(sddl.as_ptr()),
            SECURITY_DESCRIPTOR_REVISION,
            &mut descriptor,
            None,
        )
        .map_err(|err| anyhow!("Could not build the IPC pipe ACL: {err}"))?;
    }
    Ok(WindowsSensitiveSecurityDescriptor(descriptor))
}

fn create_instance(
    path: &str,
    sddl: &str,
    first: bool,
    write_dac: bool,
) -> io::Result<NamedPipeServer> {
    let descriptor =
        parse_descriptor(sddl).map_err(|err| io::Error::new(io::ErrorKind::Other, err))?;
    let mut attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0 .0,
        bInheritHandle: false.into(),
    };
    unsafe {
        ServerOptions::new()
            .first_pipe_instance(first)
            .write_dac(write_dac)
            .in_buffer_size(PIPE_BUFFER_BYTES)
            .out_buffer_size(PIPE_BUFFER_BYTES)
            .create_with_security_attributes_raw(
                path,
                (&mut attributes as *mut SECURITY_ATTRIBUTES).cast(),
            )
    }
}

fn pipe_handle(pipe: &NamedPipeServer) -> HANDLE {
    HANDLE(pipe.as_raw_handle())
}

/// The entries of an SDDL ACL, without the flags in front of them, which mean nothing on a pipe.
fn entries(sddl: &str) -> &str {
    sddl.find('(').map_or("", |start| &sddl[start..])
}

fn set_dacl(pipe: &NamedPipeServer, sddl: &str) -> ResultType<()> {
    let descriptor = parse_descriptor(sddl)?;
    let expected = windows_sensitive_security_descriptor_sddl(descriptor.0)?;
    let handle = pipe_handle(pipe);
    if entries(&windows_sensitive_pipe_kernel_sddl(handle)?) == entries(&expected) {
        return Ok(());
    }
    let mut present = BOOL::default();
    let mut defaulted = BOOL::default();
    let mut dacl: *mut ACL = null_mut();
    unsafe {
        GetSecurityDescriptorDacl(descriptor.0, &mut present, &mut dacl, &mut defaulted)
            .map_err(|err| anyhow!("Could not read the intended IPC pipe ACL: {err}"))?;
        if !present.as_bool() || dacl.is_null() {
            bail!("The intended IPC pipe ACL is empty, which would admit everyone");
        }
        SetSecurityInfo(
            handle,
            SE_KERNEL_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(dacl as *const ACL),
            None,
        )
        .ok()
        .map_err(|err| anyhow!("Could not set the IPC pipe ACL: {err}"))?;
    }
    if entries(&windows_sensitive_pipe_kernel_sddl(handle)?) != entries(&expected) {
        bail!("The IPC pipe ACL did not take effect");
    }
    Ok(())
}

/// Joining a name somebody else created would let them choose who may connect, so the owner is
/// checked even though only administrators can create names in the protected namespace.
fn require_privileged_owner(pipe: &NamedPipeServer) -> ResultType<()> {
    let mut owner = PSID::default();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    unsafe {
        GetSecurityInfo(
            pipe_handle(pipe),
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            None,
            None,
            Some(&mut descriptor),
        )
        .ok()
        .map_err(|err| anyhow!("Could not read the owner of an IPC pipe: {err}"))?;
        let _descriptor = WindowsSensitiveSecurityDescriptor(descriptor);
        if owner.is_invalid()
            || !(IsWellKnownSid(owner, WinLocalSystemSid).as_bool()
                || IsWellKnownSid(owner, WinBuiltinAdministratorsSid).as_bool())
        {
            bail!("A service IPC pipe name is held by an unprivileged owner");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hbb_common::tokio::io::{AsyncReadExt, AsyncWriteExt};
    use std::{
        fs::OpenOptions,
        io::Write,
        sync::{
            atomic::{AtomicBool, Ordering},
            mpsc, Arc, Mutex,
        },
        thread,
        time::Instant,
    };
    use windows::Win32::System::Threading::{
        GetCurrentThreadId, OpenThread, ResumeThread, SuspendThread, THREAD_SUSPEND_RESUME,
    };

    /// Takes the processor away from the threads that read and write, one after the other, as a busy computer does. The
    /// fault needs a client that leaves, and a thread that hears of it, between two calls of Windows. Without this it was
    /// never seen, not in 270,000 visits.
    fn interrupt(threads: Vec<u32>, end: Instant) {
        let threads: Vec<_> = threads
            .into_iter()
            .map(|id| unsafe { OpenThread(THREAD_SUSPEND_RESUME, false, id) }.unwrap())
            .collect();
        for thread in threads.iter().cycle() {
            if Instant::now() >= end {
                return;
            }
            // Nothing in between may wait for a lock, because the thread may hold it.
            unsafe { SuspendThread(*thread) };
            let enough = Instant::now() + Duration::from_micros(50);
            while Instant::now() < enough {
                std::hint::spin_loop();
            }
            unsafe { ResumeThread(*thread) };
        }
    }

    /// A client that is gone in the moment in which the server reads from it or writes to it.
    async fn visit(server_reads: bool) {
        let path = format!(r"\\.\pipe\rustdesk-test-{}", hbb_common::uuid::Uuid::new_v4());
        let mut server = ServerOptions::new()
            .first_pipe_instance(true)
            .create(&path)
            .unwrap();
        let now = Arc::new(AtomicBool::new(server_reads));
        let leaves = now.clone();
        let client = thread::spawn(move || {
            let mut client = OpenOptions::new().read(true).write(true).open(path).unwrap();
            if server_reads {
                let _ = client.write_all(&[1]);
            }
            while !leaves.load(Ordering::Acquire) {
                std::hint::spin_loop();
            }
        });
        // It may have left already.
        let _ = server.connect().await;
        now.store(true, Ordering::Release);
        if server_reads {
            while matches!(server.read(&mut [0; 16]).await, Ok(1..)) {}
        } else {
            // More than the pipe holds, so that Windows accepts the write and ends it later.
            while server.write_all(&[0; 100_000]).await.is_ok() {}
        }
        drop(server);
        client.join().unwrap();
    }

    /// Any program that may open one of our pipes could once end the service this way (libs/mio/UPSTREAM.md).
    #[test]
    fn windows_service_pipe_survives_clients_that_leave_at_once() {
        let (done, is_done) = mpsc::channel();
        // Its own thread, because a runtime whose pipes have stopped never returns.
        thread::spawn(move || {
            let threads = Arc::new(Mutex::new(Vec::new()));
            let started = threads.clone();
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(4)
                .on_thread_start(move || started.lock().unwrap().push(unsafe { GetCurrentThreadId() }))
                .enable_all()
                .build()
                .unwrap();
            let visits = runtime.block_on(async {
                let end = Instant::now() + Duration::from_secs(10);
                while threads.lock().unwrap().len() < 4 {
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
                let threads = threads.lock().unwrap().clone();
                thread::spawn(move || interrupt(threads, end));
                let visitors: Vec<_> = (0..8)
                    .map(|number| {
                        tokio::spawn(async move {
                            let mut visits = 0;
                            while Instant::now() < end {
                                visit(number % 2 == 0).await;
                                visits += 1;
                            }
                            visits
                        })
                    })
                    .collect();
                let mut all = 0;
                for visitor in visitors {
                    all += visitor.await.unwrap();
                }
                all
            });
            done.send(visits).unwrap();
        });
        let visits: u32 = is_done
            .recv_timeout(Duration::from_secs(60))
            .expect("the pipes have stopped");
        println!("PIPE_VISITS={visits}");
        assert!(visits >= 8);
    }
}
