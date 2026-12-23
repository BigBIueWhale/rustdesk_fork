//! A file session with the administrator rights of the logged-on user of Windows.
//!
//! A process of its own reads and writes the files, and ends with the session. The connection manager shows the
//! session but never gets these rights, because the programs of the user can reach into it.

use super::*;
use crate::ui_cm_interface::{CmConnectionTerminal, CmEgressSender};

pub(super) struct AdministratorFiles {
    pub(super) commands: mpsc::Sender<ipc::Data>,
    terminal: Option<oneshot::Sender<CmConnectionTerminal>>,
    _owner: oneshot::Sender<()>,
}

impl Drop for AdministratorFiles {
    fn drop(&mut self) {
        if let Some(terminal) = self.terminal.take() {
            if terminal.send(CmConnectionTerminal::Close).is_err() {
                log::debug!("the process for the files has ended before its session");
            }
        }
    }
}

impl AdministratorFiles {
    pub(super) fn serve<C>(
        process: C,
        conn_id: i32,
        cm_auth_token: String,
        answers: CmEgressSender,
    ) -> Self
    where
        C: CmSource + Send + 'static,
        C::Stream: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send,
    {
        let (commands, rx_commands) = mpsc::channel(CM_COMMAND_QUEUE_CAPACITY);
        let (terminal, rx_terminal) = oneshot::channel();
        let (owner, owner_closed) = oneshot::channel();
        let (bootstrap_complete, bootstrap_completed) = oneshot::channel();
        tokio::spawn(async move {
            let failure = answers.clone();
            let bridge = start_ipc(
                process,
                rx_commands,
                rx_terminal,
                answers,
                #[cfg(target_os = "linux")]
                None,
                conn_id,
                cm_auth_token,
                bootstrap_complete,
                WithoutCm::Ends,
                false,
            );
            let end = Connection::run_cm_ipc_until_owner_closed(owner_closed, bootstrap_completed, bridge);
            if let Some(Err(err)) = end.await {
                log::warn!("#{conn_id}: the process for the files is lost: {err}");
                if failure.send(Data::CmErr(err.to_string())).is_err() {
                    log::debug!("#{conn_id}: the session has ended too");
                }
            }
        });
        Self { commands, terminal: Some(terminal), _owner: owner }
    }

    #[cfg(test)]
    pub(super) fn with_commands(commands: mpsc::Sender<ipc::Data>) -> Self {
        Self { commands, terminal: None, _owner: oneshot::channel().0 }
    }
}

#[cfg(windows)]
pub(super) struct AdministratorProcess {
    process: Arc<CmProcessGeneration<PlatformCmProcess>>,
    /// Whether the session has spoken with it.
    is_reached: bool,
}

#[cfg(windows)]
impl AdministratorProcess {
    /// Fails with what the viewer has to know.
    pub(super) fn start() -> Result<Self, String> {
        use crate::platform::{check_administrator_rights, get_current_process_session_id, SessionRights};
        let session_id = get_current_process_session_id().ok_or("Windows does not name the session there.")?;
        check_administrator_rights(session_id)?;
        let role = crate::common::ADMINISTRATOR_FILES_ARG;
        let process =
            crate::platform::run_connection_manager_user_helper(role, SessionRights::Administrator)
                .map_err(|err| err.to_string())?;
        let process = Arc::new(CmProcessGeneration {
            role,
            identity: process.identity(),
            process: StdMutex::new(process),
            silent_since: StdMutex::new(None),
        });
        Ok(Self { process, is_reached: false })
    }
}

#[cfg(windows)]
impl CmSource for AdministratorProcess {
    type Stream = parity_tokio_ipc::ConnectionClient;

    async fn open(&mut self, rx_to_cm: &mut CmBacklog) -> ResultType<OpenCm> {
        let begin = Instant::now();
        let endpoint = self.process.process.lock().unwrap().endpoint().to_owned();
        loop {
            let connected =
                crate::ipc::connect_authenticated_windows_cm(1000, &endpoint, self.process.role, self.process.identity);
            let err = match connected.await {
                Ok(stream) => {
                    self.is_reached = true;
                    return Ok(OpenCm { stream, process: Arc::downgrade(&self.process) });
                }
                Err(err) => err,
            };
            let has_ended = self.process.process.lock().unwrap().try_reap_exited()?;
            if has_ended || rx_to_cm.is_closed() || begin.elapsed() > self.patience() {
                return Err(err);
            }
            rx_to_cm.sleep(0.2).await;
        }
    }
}

/// It ends by itself after the session, as soon as its files are in order. A slow drive can need minutes for the last ones,
/// and whoever ends it before that leaves them without their names. One whose drive hangs does not keep its rights for good.
#[cfg(windows)]
impl Drop for AdministratorProcess {
    fn drop(&mut self) {
        const PATIENCE: Duration = Duration::from_secs(5 * 60);
        // Without a session it has no files, and it ends here.
        let is_silent = self.process.silent_since.lock().unwrap().is_some();
        if !self.is_reached || is_silent { return; }
        let process = self.process.clone();
        std::thread::spawn(move || {
            let begin = Instant::now();
            while begin.elapsed() < PATIENCE {
                match process.process.lock().unwrap().try_reap_exited() {
                    Ok(false) => {}
                    _ => return,
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            log::warn!("The process {:?} for the files of a session is ended", process.identity);
        });
    }
}
