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

#[cfg(target_os = "macos")]
use hbb_common::{
    config::Config,
    log,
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
    End,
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
        Renewal::Failed | Renewal::NotEntitled => (LeaseChange::End, RENEW_INTERVAL),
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

#[cfg(target_os = "macos")]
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
        self.end_lease();
    }

    /// Make one renewal attempt and return how long to wait before the next.
    async fn renew(&mut self) -> Duration {
        let requested_at = Instant::now();
        let renewal = request_replica().await;
        let (change, renew_after) = settle(renewal, requested_at, self.lease_end, Instant::now());
        match change {
            LeaseChange::ExtendTo(end) => {
                self.lease_end = end;
                Config::set_runtime_permanent_password_lease_end(end);
            }
            LeaseChange::Keep => {}
            LeaseChange::End => self.end_lease(),
        }
        renew_after
    }

    fn end_lease(&mut self) {
        self.lease_end = Instant::now();
        Config::set_runtime_permanent_password_lease_end(self.lease_end);
        // The ended lease already withholds the replica. This removes it from memory and retires
        // the generation of any handshake that used it.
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
    // The root service applies the same rule to this process's socket. Asking here first lets a
    // server whose user left the console close its listener within one interval instead of one
    // lease, and keeps background sessions out of the service's credential budget.
    let uid = unsafe { hbb_common::libc::geteuid() };
    if !super::uid_policy::is_allowed_service_peer_uid(uid, super::ipc_auth::active_uid()) {
        return Renewal::NotEntitled;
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
            (LeaseChange::End, RENEW_INTERVAL)
        );
    }

    #[test]
    fn leaving_the_console_ends_a_live_lease() {
        let requested = Instant::now();
        let end = requested + REPLICA_LEASE;
        assert_eq!(
            settle(Renewal::NotEntitled, requested, end, requested).0,
            LeaseChange::End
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
