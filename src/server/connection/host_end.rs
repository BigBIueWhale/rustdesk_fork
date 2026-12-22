//! A session ends when this host withdraws what admitted it, whatever its peer does.

use super::*;
use hbb_common::{
    config::{PermanentPasswordInForce, PermanentPasswordState},
    tokio::sync::watch,
};
use std::time::Instant as StdInstant;

/// How long the peer gets to read why its session ended. The session can do nothing by then.
const FAREWELL_TIMEOUT: Duration = Duration::from_secs(1);

/// A session answers a request as soon as it has finished what it is doing.
const STOP_TIMEOUT: Duration = Duration::from_secs(5);

/// How long a session outlives the lease of a credential whose owner is silent. launchd restarts the
/// root service of macOS within seconds, and the clock does not run while the Mac sleeps.
pub(super) const OWNER_SILENCE_LIMIT: Duration = Duration::from_secs(60);

/// The viewer shows this text. "not allowed" keeps it from reconnecting with the former password
/// (`client::check_if_retry`).
pub(super) const PASSWORD_CHANGED: &str = "The password of the remote computer was changed. \
     Connecting with the former password is not allowed.";
pub(super) const PASSWORD_CHANGED_DURING_LOGIN: &str =
    "Permanent password changed during authorization";
pub(super) const PRIVACY_MODE_IS_ON: &str = "Someone turns on privacy mode, exit";
/// After these two the viewer may reconnect by itself: its password may still be the right one.
pub(super) const USER_SWITCHED: &str = "The remote computer switched to another user.";
pub(super) const PASSWORD_UNCONFIRMED: &str =
    "The remote computer could not confirm that its password is still the same.";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum HostEnd {
    /// The password that the session authenticated with is no longer in force.
    PasswordChanged,
    /// This process no longer serves the user at the console, so it cannot learn of a new password.
    UserSwitched,
    /// The owner of the password has been silent for too long to assume that it is still the same.
    PasswordUnconfirmed,
    /// Another viewer turned on privacy mode, and this session sees the screen.
    PrivacyMode,
    /// The peer is silent, and its viewer has connected again.
    TakenOver,
}

/// Lets another session end this one, and learn when it has stopped.
pub(super) type HostEndRequest = watch::Sender<Option<HostEnd>>;
pub(super) type HostEndRequests = watch::Receiver<Option<HostEnd>>;

/// Tells a session that it has to end.
pub(super) struct HostEndWatch {
    /// What the session authenticated with, or `None` if that was replaced before the session began.
    credential: Option<PermanentPasswordInForce>,
    password: watch::Receiver<PermanentPasswordState>,
    /// Held from the session's admission until it has stopped, which `HostEndRequest::closed`
    /// reports.
    requested: Option<HostEndRequests>,
}

impl HostEndWatch {
    pub(super) fn new(credential_generation: u64) -> Self {
        // Subscribe first, so that no change can fall between the two reads.
        let password = Config::watch_permanent_password_state();
        Self {
            credential: Config::permanent_password_in_force_at(credential_generation),
            password,
            requested: None,
        }
    }

    pub(super) fn follow(&mut self, requests: Option<HostEndRequests>) {
        self.requested = requests;
    }

    pub(super) fn due(&self) -> Option<HostEnd> {
        self.due_at(StdInstant::now())
    }

    pub(super) fn due_at(&self, now: StdInstant) -> Option<HostEnd> {
        self.password_end(now).or_else(|| {
            self.requested
                .as_ref()
                .and_then(|requested| *requested.borrow())
        })
    }

    /// The session takes no more input from its peer and sends it nothing from its queues.
    pub(super) fn stopped(&mut self) {
        self.requested = None;
    }

    /// Returns once `due` does.
    pub(super) async fn wait(&mut self) {
        while self.due().is_none() {
            let Self {
                password,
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
                _ = password.changed() => {}
                // Neither the end of a silence nor the end of a transition on Windows is published.
                _ = time::sleep(Duration::from_secs(1)) => {}
            }
        }
    }

    /// What the session authenticated with.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(super) fn credential(&self) -> Option<PermanentPasswordInForce> {
        self.credential
    }

    fn password_end(&self, now: StdInstant) -> Option<HostEnd> {
        match settled_password(&self.password, now)? {
            PermanentPasswordInForce::NotEntitled => Some(HostEnd::UserSwitched),
            PermanentPasswordInForce::OwnerSilent(since) => {
                (now >= since + OWNER_SILENCE_LIMIT).then_some(HostEnd::PasswordUnconfirmed)
            }
            in_force => (self.credential != Some(in_force)).then_some(HostEnd::PasswordChanged),
        }
    }
}

/// What is in force, or `None` while Windows stores a change. It empties the replica meanwhile, and
/// restores it if that fails.
pub(in crate::server) fn settled_password(
    password: &watch::Receiver<PermanentPasswordState>,
    now: StdInstant,
) -> Option<PermanentPasswordInForce> {
    // The borrow holds back the next change, so the state that explains an empty credential cannot
    // end between the two reads.
    let password = password.borrow();
    match password.at(now) {
        #[cfg(any(target_os = "windows", test))]
        PermanentPasswordInForce::Empty
            if super::super::windows_credential_authentication_is_quiesced() =>
        {
            None
        }
        in_force => Some(in_force),
    }
}

impl HostEnd {
    /// The reason for the log and for a peer that is still logging in.
    fn reason(self) -> &'static str {
        match self {
            Self::PasswordChanged => PASSWORD_CHANGED_DURING_LOGIN,
            Self::UserSwitched => USER_SWITCHED,
            Self::PasswordUnconfirmed => PASSWORD_UNCONFIRMED,
            Self::PrivacyMode => PRIVACY_MODE_IS_ON,
            Self::TakenOver => "The viewer has connected again",
        }
    }

    /// Whether to lock the screen for a peer that wants that at the end of its session.
    fn may_lock_screen(self) -> bool {
        match self {
            Self::PasswordChanged | Self::PasswordUnconfirmed => true,
            // The screen is now the other user's, or the other viewer's, or this viewer keeps it.
            Self::UserSwitched | Self::PrivacyMode | Self::TakenOver => false,
        }
    }
}

impl Connection {
    /// Takes the session's authority away, without waiting for its peer.
    pub(super) async fn end(&mut self, end: HostEnd) {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        drop(self.terminal_service_lease.take());
        self.on_close(end.reason(), end.may_lock_screen()).await;
    }

    /// Tells the peer why its session has ended. A peer that does not read this delays only its own
    /// socket.
    pub(super) async fn explain_end(&mut self, end: HostEnd) {
        match end {
            // The peer does not answer, and its viewer waits for this place.
            HostEnd::TakenOver => return,
            _ if !self.authorized => self.send_login_error(end.reason()).await,
            HostEnd::PasswordChanged => self.send_close_reason_no_retry(PASSWORD_CHANGED).await,
            HostEnd::UserSwitched | HostEnd::PasswordUnconfirmed => {
                self.send_close_reason_no_retry(end.reason()).await
            }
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
        self.let_peer_leave().await;
    }

    /// Closing a socket with unread input resets it, and the peer could lose the last message.
    pub(super) async fn let_peer_leave(&mut self) {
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
