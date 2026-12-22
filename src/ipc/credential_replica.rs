//! Lifetime of the macOS service-owned credential replica.
//!
//! The root service owns the unattended credential. The LaunchAgent server authenticates viewers
//! with a replica that `_service_credential` releases for one proved request at a time. Exactly one
//! task requests it, on a timer, so no network peer can cause, delay or multiply that privileged
//! exchange. Everything else reads the replica from memory.
//!
//! A replica is a lease. It may authenticate until `REPLICA_LEASE` after the moment it was
//! requested, which carries the server over a failed renewal. `Config` enforces the end of the
//! lease wherever a credential is read or an authorization is committed, so it does not depend on
//! this task being scheduled in time. The root service reports a password change as applied one
//! lease after storing it. Both processes read the same monotonic clock, so at that point
//! - every replica of the former password has ended, because it was requested before the change;
//! - a replica that is still live was requested after the change and is the new password.
//!
//! Sessions that are already open need the replica only to learn of a change. A server whose user
//! left the console will not learn of one, so it revokes the lease, which ends them at once. A silent
//! root service may return with the same password, so its lease just runs out, and the sessions
//! decide how long they wait (`server::connection::host_end`).

#[cfg(any(target_os = "macos", test))]
use hbb_common::{config::Config, log};
#[cfg(target_os = "macos")]
use hbb_common::{
    tokio::{self, task::JoinHandle},
    tokio_util::sync::CancellationToken,
};
#[cfg(target_os = "macos")]
use std::sync::Mutex;
use std::time::{Duration, Instant};

const REPLICA_LEASE: Duration = Duration::from_secs(5);
const RENEW_INTERVAL: Duration = Duration::from_secs(1);
const RETRY_INTERVAL: Duration = Duration::from_millis(250);
const RENEW_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Renewal {
    Installed,
    /// Another user owns the console, so the root service would refuse this process.
    NotEntitled,
    Failed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LeaseChange {
    ExtendTo(Instant),
    Keep,
    /// The lease has run out. Only the replica is left to erase.
    RanOut,
    Revoke,
}

/// What one renewal attempt means for the lease that ends at `lease_end`, and how long to wait
/// before the next attempt.
fn settle(
    renewal: Renewal,
    requested_at: Instant,
    lease_end: Instant,
    now: Instant,
) -> (LeaseChange, Duration) {
    match renewal {
        Renewal::Installed => (
            LeaseChange::ExtendTo(requested_at + REPLICA_LEASE),
            RENEW_INTERVAL,
        ),
        Renewal::Failed if now < lease_end => (LeaseChange::Keep, RETRY_INTERVAL),
        Renewal::Failed => (LeaseChange::RanOut, RENEW_INTERVAL),
        Renewal::NotEntitled => (LeaseChange::Revoke, RENEW_INTERVAL),
    }
}

/// Why a server of `uid` does not ask for a replica, if it does not. The root service applies the
/// same rule to its socket. An unreadable console says nothing about who owns it.
fn refusal(uid: u32, console_owner: Option<u32>) -> Option<Renewal> {
    if super::uid_policy::is_allowed_service_peer_uid(uid, console_owner) {
        None
    } else if console_owner.is_some() {
        Some(Renewal::NotEntitled)
    } else {
        Some(Renewal::Failed)
    }
}

/// If this process is the service-owned server, request the first replica and then start the only
/// task that renews it.
#[cfg(target_os = "macos")]
pub(crate) async fn start_macos_credential_replica_owner(
    cancellation: CancellationToken,
) -> Option<JoinHandle<()>> {
    if !crate::common::is_service_owned_server_process() {
        return None;
    }
    let mut owner = CredentialReplicaOwner {
        lease_end: Instant::now(),
    };
    let renew_after = owner.renew().await;
    Some(tokio::spawn(owner.run(renew_after, cancellation)))
}

#[cfg(any(target_os = "macos", test))]
struct CredentialReplicaOwner {
    lease_end: Instant,
}

#[cfg(target_os = "macos")]
impl CredentialReplicaOwner {
    async fn run(mut self, mut renew_after: Duration, cancellation: CancellationToken) {
        loop {
            tokio::select! {
                biased;
                _ = cancellation.cancelled() => break,
                _ = tokio::time::sleep(renew_after) => {}
            }
            // Not cancelled in flight: abandoning a Security.framework proof is process-fatal, and
            // the exchange has its own deadline.
            renew_after = self.renew().await;
        }
        self.lease_end = Instant::now();
        Config::set_runtime_permanent_password_lease_end(self.lease_end);
        self.erase();
    }

    /// Make one renewal attempt and return how long to wait before the next.
    async fn renew(&mut self) -> Duration {
        let requested_at = Instant::now();
        let renewal = request_replica().await;
        let (change, renew_after) = settle(renewal, requested_at, self.lease_end, Instant::now());
        self.apply(change);
        renew_after
    }
}

#[cfg(any(target_os = "macos", test))]
impl CredentialReplicaOwner {
    fn apply(&mut self, change: LeaseChange) {
        match change {
            LeaseChange::ExtendTo(end) => {
                self.lease_end = end;
                Config::set_runtime_permanent_password_lease_end(end);
            }
            LeaseChange::Keep => {}
            // The end stays where it is: sessions count from it.
            LeaseChange::RanOut => self.erase(),
            LeaseChange::Revoke => {
                self.lease_end = Instant::now();
                Config::revoke_runtime_permanent_password_lease();
                self.erase();
            }
        }
    }

    /// The ended lease already withholds the replica. This removes it from memory and retires the
    /// generation of any handshake that used it.
    fn erase(&self) {
        match Config::set_permanent_password_prs_for_runtime("") {
            Ok(true) => log::warn!("macOS service-owned credential replica was withdrawn"),
            Ok(false) => {}
            Err(err) => {
                log::error!("macOS service-owned credential replica was not erased: {err}")
            }
        }
    }
}

#[cfg(target_os = "macos")]
async fn request_replica() -> Renewal {
    // Asking here first lets a server whose user left the console close its listener within one
    // interval instead of one lease, and keeps background sessions out of the service's credential
    // budget.
    let uid = unsafe { hbb_common::libc::geteuid() };
    if let Some(refusal) = refusal(uid, super::ipc_auth::active_uid()) {
        return refusal;
    }
    let timeout_ms = RENEW_TIMEOUT.as_millis() as u64;
    match super::refresh_macos_service_owned_permanent_password_snapshot(timeout_ms).await {
        Ok(_) => Renewal::Installed,
        Err(err) => {
            log::debug!("macOS service-owned credential replica was not renewed: {err}");
            Renewal::Failed
        }
    }
}

/// When the root service last stored a new credential.
#[cfg(target_os = "macos")]
static COMMITTED_AT: Mutex<Option<Instant>> = Mutex::new(None);

/// Record a stored credential. Called before the change can be observed as complete.
#[cfg(target_os = "macos")]
pub(super) fn note_credential_commit() {
    *COMMITTED_AT.lock().unwrap() = Some(Instant::now());
}

/// When a credential stored at `committed_at` may be reported as applied.
fn applied_at(committed_at: Instant) -> Instant {
    committed_at + REPLICA_LEASE
}

/// Wait until no replica of a replaced credential can authenticate.
#[cfg(target_os = "macos")]
pub(super) async fn superseded_replicas_expired() {
    let committed_at = *COMMITTED_AT.lock().unwrap();
    if let Some(committed_at) = committed_at {
        tokio::time::sleep_until(applied_at(committed_at).into()).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOMENT: Duration = Duration::from_millis(1);

    #[test]
    fn a_failed_renewal_keeps_the_replica_until_its_lease_ends() {
        let requested = Instant::now();
        let end = requested + REPLICA_LEASE;
        // The lease runs from the request, not from the reply.
        assert_eq!(
            settle(
                Renewal::Installed,
                requested,
                requested,
                requested + RENEW_TIMEOUT
            ),
            (LeaseChange::ExtendTo(end), RENEW_INTERVAL)
        );
        let last = end - MOMENT;
        assert_eq!(
            settle(Renewal::Failed, last, end, last),
            (LeaseChange::Keep, RETRY_INTERVAL)
        );
        assert_eq!(
            settle(Renewal::Failed, last, end, end),
            (LeaseChange::RanOut, RENEW_INTERVAL)
        );
    }

    #[test]
    fn only_a_known_other_console_owner_costs_the_entitlement() {
        let (user, other, login_window) = (501, 502, 0);
        assert_eq!(refusal(user, Some(user)), None);
        assert_eq!(refusal(user, Some(other)), Some(Renewal::NotEntitled));
        assert_eq!(
            refusal(user, Some(login_window)),
            Some(Renewal::NotEntitled)
        );
        assert_eq!(refusal(user, None), Some(Renewal::Failed));
        // The agent of the login window runs as root.
        assert_eq!(refusal(0, Some(other)), None);
    }

    /// The state that sessions see, through the owner that macOS runs.
    #[test]
    fn a_user_switch_is_told_from_a_silent_service() {
        use hbb_common::config::PermanentPasswordInForce::{self, *};

        let state = Config::watch_permanent_password_state();
        let seen = |now| -> PermanentPasswordInForce { state.borrow().at(now) };
        let install = |owner: &mut CredentialReplicaOwner, byte: u8| {
            use hbb_common::sodiumoxide::base64;
            let prs = base64::encode([byte; 32], base64::Variant::Original);
            Config::set_permanent_password_prs_for_runtime(&prs).unwrap();
            let now = Instant::now();
            owner.apply(settle(Renewal::Installed, now, now, now).0);
        };
        let mut owner = CredentialReplicaOwner {
            lease_end: Instant::now(),
        };
        install(&mut owner, 1);
        let password = seen(Instant::now());
        assert!(matches!(password, Set(_)));

        // The service is silent. However often the server asks, the silence began with the end of
        // the lease.
        let end = owner.lease_end;
        for later in 1..4 {
            let now = end + RENEW_INTERVAL * later;
            assert!(seen(now) == OwnerSilent(end));
            owner.apply(settle(Renewal::Failed, now, owner.lease_end, now).0);
            assert!(seen(now) == OwnerSilent(end));
        }
        install(&mut owner, 1);
        assert!(seen(Instant::now()) == password);

        // Another user takes the console. A failure after that does not make it a silence.
        let now = Instant::now();
        let switched = refusal(501, Some(502)).unwrap();
        owner.apply(settle(switched, now, owner.lease_end, now).0);
        assert!(seen(now) == NotEntitled);
        let now = Instant::now();
        owner.apply(settle(Renewal::Failed, now, owner.lease_end, now).0);
        assert!(seen(now) == NotEntitled);

        // The user is back.
        install(&mut owner, 1);
        assert!(seen(Instant::now()) == password);

        // Leave this process with a lease that no other test outlives, and without a password.
        Config::set_permanent_password_prs_for_runtime("").unwrap();
        Config::set_runtime_permanent_password_lease_end(
            Instant::now() + Duration::from_secs(24 * 60 * 60),
        );
    }

    #[test]
    fn one_renewal_that_times_out_does_not_end_the_lease() {
        // Longest gap between the request that succeeded and the end of the second one after it.
        let first = RENEW_TIMEOUT + RENEW_INTERVAL;
        let failed = RENEW_TIMEOUT + RETRY_INTERVAL;
        assert!(first + failed + RENEW_TIMEOUT < REPLICA_LEASE);
    }

    #[test]
    fn a_change_is_reported_when_only_replicas_requested_after_it_are_live() {
        let committed = Instant::now();
        let live_at_report = |requested| {
            let (change, _) = settle(Renewal::Installed, requested, requested, requested);
            matches!(change, LeaseChange::ExtendTo(end) if applied_at(committed) < end)
        };
        assert!(!live_at_report(committed));
        assert!(live_at_report(committed + MOMENT));
    }
}
