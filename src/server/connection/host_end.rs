//! A session ends when this host withdraws what admitted it, whatever its peer does.

use super::*;
use hbb_common::{config::PermanentPasswordInForce, tokio::sync::watch};

/// How long the peer gets to read why its session ended. The session can do nothing by then.
const FAREWELL_TIMEOUT: Duration = Duration::from_secs(1);

/// A session answers a request as soon as it has finished what it is doing.
const STOP_TIMEOUT: Duration = Duration::from_secs(5);

/// The viewer shows this text. "not allowed" keeps it from reconnecting with the former password
/// (`client::check_if_retry`).
pub(super) const PASSWORD_CHANGED: &str = "The password of the remote computer was changed. \
     Connecting with the former password is not allowed.";
pub(super) const PASSWORD_CHANGED_DURING_LOGIN: &str =
    "Permanent password changed during authorization";
pub(super) const PRIVACY_MODE_IS_ON: &str = "Someone turns on privacy mode, exit";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum HostEnd {
    /// The password that the session authenticated with is no longer in force.
    PasswordChanged,
    /// Another viewer turned on privacy mode, and this session sees the screen.
    PrivacyMode,
}

/// Lets another session end this one, and learn when it has stopped.
pub(super) type HostEndRequest = watch::Sender<Option<HostEnd>>;

/// Tells a session that it has to end.
pub(super) struct HostEndWatch {
    /// What the session authenticated with, or `None` if that was replaced before the session began.
    credential: Option<PermanentPasswordInForce>,
    in_force: watch::Receiver<PermanentPasswordInForce>,
    request: HostEndRequest,
    /// Given up when the session has stopped, which `HostEndRequest::closed` reports.
    requested: Option<watch::Receiver<Option<HostEnd>>>,
}

impl HostEndWatch {
    pub(super) fn new(credential_generation: u64) -> Self {
        // Subscribe first, so that no change can fall between the two reads.
        let in_force = Config::watch_permanent_password_in_force();
        let (request, requested) = watch::channel(None);
        Self {
            credential: Config::permanent_password_in_force_at(credential_generation),
            in_force,
            request,
            requested: Some(requested),
        }
    }

    pub(super) fn request(&self) -> HostEndRequest {
        self.request.clone()
    }

    pub(super) fn due(&self) -> Option<HostEnd> {
        if self.password_changed() {
            return Some(HostEnd::PasswordChanged);
        }
        self.requested
            .as_ref()
            .and_then(|requested| *requested.borrow())
    }

    /// The session takes no more input from its peer and sends it nothing from its queues.
    pub(super) fn stopped(&mut self) {
        self.requested = None;
    }

    /// Returns once `due` does.
    pub(super) async fn wait(&mut self) {
        while self.due().is_none() {
            let Self {
                in_force,
                requested,
                ..
            } = &mut *self;
            let requested = async {
                match requested {
                    Some(requested) => requested.changed().await.is_ok(),
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                _ = requested => {}
                _ = in_force.changed() => {}
                // On Windows, the end of a transition is not published.
                _ = time::sleep(Duration::from_secs(1)) => {}
            }
        }
    }

    fn password_changed(&self) -> bool {
        // The borrow holds back the next change, so the state that explains an empty credential
        // cannot end between the two reads.
        match *self.in_force.borrow() {
            // The service that owns the credential is silent. Nobody has replaced it.
            PermanentPasswordInForce::LeaseEnded => false,
            // Windows empties the replica while a change is stored and restores it if that fails.
            #[cfg(any(target_os = "windows", test))]
            PermanentPasswordInForce::Empty
                if super::super::windows_credential_authentication_is_quiesced() =>
            {
                false
            }
            in_force => self.credential != Some(in_force),
        }
    }
}

impl Connection {
    /// Ends the session. Its authority goes first, so a peer that does not read its last message
    /// delays only its own socket.
    pub(super) async fn end(&mut self, end: HostEnd) {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        drop(self.terminal_service_lease.take());
        let (reason, login_error, lock_screen) = match end {
            HostEnd::PasswordChanged => ("password changed", PASSWORD_CHANGED_DURING_LOGIN, true),
            // Locking the screen would lock out the viewer that turned privacy mode on.
            HostEnd::PrivacyMode => ("privacy mode of another viewer", PRIVACY_MODE_IS_ON, false),
        };
        self.on_close(reason, lock_screen).await;
        match end {
            _ if !self.authorized => self.send_login_error(login_error).await,
            HostEnd::PasswordChanged => self.send_close_reason_no_retry(PASSWORD_CHANGED).await,
            HostEnd::PrivacyMode => {
                self.send(crate::common::make_privacy_mode_msg(
                    back_notification::PrivacyModeState::PrvOnByOther,
                    String::new(),
                ))
                .await;
                if let Err(error) = self.stream.flush_writer().await {
                    log::warn!("#{}: failed to flush the reason: {error}", self.inner.id());
                }
            }
        }
        // Closing a socket with unread input resets it, and the peer could lose the message.
        let _ = time::timeout(FAREWELL_TIMEOUT, async {
            while let Some(Ok(_)) = self.stream.next().await {}
        })
        .await;
    }
}

/// Ends every other session that sees the screen, and returns whether all of them have stopped. The
/// caller has turned privacy mode on and not yet reported it. A session that is still logging in is
/// in the registry already, or looks at privacy mode after it has entered it
/// (`Connection::check_privacy_mode_on`), so none slips through.
pub(super) async fn end_other_screen_viewers(viewer: i32) -> bool {
    let others: Vec<HostEndRequest> = AUTHED_CONNS
        .lock()
        .unwrap()
        .iter()
        .filter(|conn| conn.conn_id != viewer && conn.conn_type.sees_screen())
        .map(|conn| conn.host_end.clone())
        .collect();
    for other in &others {
        other.send_replace(Some(HostEnd::PrivacyMode));
    }
    let stopped = async {
        for other in &others {
            other.closed().await;
        }
    };
    time::timeout(STOP_TIMEOUT, stopped).await.is_ok()
}
