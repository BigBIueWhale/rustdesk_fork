//! A session ends when this host withdraws what admitted it, whatever its peer does.

use super::*;
use hbb_common::{config::PermanentPasswordInForce, tokio::sync::watch};

/// How long the peer gets to read why its session ended. The session can do nothing by then.
const FAREWELL_TIMEOUT: Duration = Duration::from_secs(1);

/// The viewer shows this text. "not allowed" keeps it from reconnecting with the former password
/// (`client::check_if_retry`).
pub(super) const PASSWORD_CHANGED: &str = "The password of the remote computer was changed. \
     Connecting with the former password is not allowed.";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum HostEnd {
    /// The password that the session authenticated with is no longer in force.
    PasswordChanged,
}

/// Tells a session that it has to end.
pub(super) struct HostEndWatch {
    /// What the session authenticated with, or `None` if that was replaced before the session began.
    credential: Option<PermanentPasswordInForce>,
    in_force: watch::Receiver<PermanentPasswordInForce>,
}

impl HostEndWatch {
    pub(super) fn new(credential_generation: u64) -> Self {
        // Subscribe first, so that no change can fall between the two reads.
        let in_force = Config::watch_permanent_password_in_force();
        Self {
            credential: Config::permanent_password_in_force_at(credential_generation),
            in_force,
        }
    }

    pub(super) fn due(&self) -> Option<HostEnd> {
        self.password_changed().then_some(HostEnd::PasswordChanged)
    }

    /// Returns once `due` does.
    pub(super) async fn wait(&mut self) {
        while self.due().is_none() {
            // The timeout is for Windows, where the end of a transition is not published.
            let _ = time::timeout(Duration::from_secs(1), self.in_force.changed()).await;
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
        match end {
            HostEnd::PasswordChanged => {
                self.on_close("password changed", true).await;
                if self.authorized {
                    self.send_close_reason_no_retry(PASSWORD_CHANGED).await;
                } else {
                    self.send_login_error(PASSWORD_CHANGED).await;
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
