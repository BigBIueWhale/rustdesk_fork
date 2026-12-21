//! Lifetime of the macOS service-owned credential replica.
//!
//! The root service owns the unattended credential. The LaunchAgent server authenticates viewers
//! with a replica that `_service_credential` releases for one proved request at a time. Exactly one
//! task requests it, on a timer, so no network peer can cause, delay or multiply that privileged
//! exchange. Everything else reads the replica from memory.
//!
//! A replica is a lease. It may authenticate until `REPLICA_LEASE` after the moment it was
//! requested, which carries the server over a failed renewal. After that it is withdrawn and the
//! listener closes. The root service reports a password change as applied one lease after storing
//! it. Both processes read the same monotonic clock, so at that point
//! - every replica of the former password has expired, because it was requested before the change;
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

#[derive(Debug, Eq, PartialEq)]
struct NextStep {
    withdraw: bool,
    renew_after: Duration,
}

struct ReplicaLease {
    expires_at: Option<Instant>,
}

impl ReplicaLease {
    const fn none() -> Self {
        Self { expires_at: None }
    }

    fn is_live(&self, now: Instant) -> bool {
        self.expires_at.is_some_and(|expires_at| now < expires_at)
    }

    fn settle(&mut self, renewal: Renewal, requested_at: Instant, now: Instant) -> NextStep {
        match renewal {
            Renewal::Installed => self.expires_at = Some(requested_at + REPLICA_LEASE),
            Renewal::NotEntitled => self.expires_at = None,
            Renewal::Failed if self.is_live(now) => {
                return NextStep {
                    withdraw: false,
                    renew_after: RETRY_INTERVAL,
                }
            }
            Renewal::Failed => self.expires_at = None,
        }
        NextStep {
            withdraw: self.expires_at.is_none(),
            renew_after: RENEW_INTERVAL,
        }
    }
}

/// Never held across a `Config` call: key installation reads it under the generation lock.
#[cfg(target_os = "macos")]
static LEASE: Mutex<ReplicaLease> = Mutex::new(ReplicaLease::none());

#[cfg(target_os = "macos")]
pub(crate) fn macos_credential_replica_is_live() -> bool {
    LEASE.lock().unwrap().is_live(Instant::now())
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
    let renew_after = renew_lease().await;
    Some(tokio::spawn(own_credential_replica(
        renew_after,
        cancellation,
    )))
}

#[cfg(target_os = "macos")]
async fn own_credential_replica(mut renew_after: Duration, cancellation: CancellationToken) {
    loop {
        tokio::select! {
            biased;
            _ = cancellation.cancelled() => break,
            _ = tokio::time::sleep(renew_after) => {}
        }
        // Not cancelled in flight: abandoning a Security.framework proof is process-fatal, and the
        // exchange has its own deadline.
        renew_after = renew_lease().await;
    }
    *LEASE.lock().unwrap() = ReplicaLease::none();
    withdraw_credential_replica();
}

/// Make one renewal attempt and return how long to wait before the next.
#[cfg(target_os = "macos")]
async fn renew_lease() -> Duration {
    let requested_at = Instant::now();
    let renewal = renew_credential_replica().await;
    let next = LEASE
        .lock()
        .unwrap()
        .settle(renewal, requested_at, Instant::now());
    if next.withdraw {
        withdraw_credential_replica();
    }
    next.renew_after
}

#[cfg(target_os = "macos")]
async fn renew_credential_replica() -> Renewal {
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

#[cfg(target_os = "macos")]
fn withdraw_credential_replica() {
    match Config::set_permanent_password_prs_for_runtime("") {
        Ok(true) => log::warn!("macOS service-owned credential replica was withdrawn"),
        Ok(false) => {}
        Err(err) => log::error!("macOS service-owned credential replica was not withdrawn: {err}"),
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

/// Wait until no replica of a replaced credential can authenticate.
#[cfg(target_os = "macos")]
pub(super) async fn superseded_replicas_expired() {
    let committed_at = *COMMITTED_AT.lock().unwrap();
    if let Some(committed_at) = committed_at {
        tokio::time::sleep_until((committed_at + REPLICA_LEASE).into()).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_renewal_keeps_the_replica_until_its_lease_ends() {
        let requested = Instant::now();
        let mut lease = ReplicaLease::none();
        assert!(!lease.is_live(requested));

        let installed = lease.settle(Renewal::Installed, requested, requested + RENEW_TIMEOUT);
        assert_eq!(installed.renew_after, RENEW_INTERVAL);
        assert!(!installed.withdraw);

        // The lease runs from the request, not from the reply, and a failure never extends it.
        let last = requested + REPLICA_LEASE - Duration::from_millis(1);
        let failed = lease.settle(Renewal::Failed, last, last);
        assert_eq!(failed.renew_after, RETRY_INTERVAL);
        assert!(!failed.withdraw && lease.is_live(last));
        assert!(!lease.is_live(requested + REPLICA_LEASE));

        let expired = requested + REPLICA_LEASE;
        assert!(lease.settle(Renewal::Failed, last, expired).withdraw);
        assert!(!lease.is_live(last), "an ended lease is not revived");

        let again = lease.settle(Renewal::Installed, expired, expired);
        assert!(!again.withdraw && lease.is_live(expired));
    }

    #[test]
    fn leaving_the_console_withdraws_the_replica_at_once() {
        let requested = Instant::now();
        let mut lease = ReplicaLease::none();
        lease.settle(Renewal::Installed, requested, requested);
        assert!(
            lease
                .settle(Renewal::NotEntitled, requested, requested)
                .withdraw
        );
        assert!(!lease.is_live(requested));
    }

    #[test]
    fn one_renewal_that_times_out_does_not_end_the_lease() {
        // Longest gap between the request that succeeded and the end of the second one after it.
        let first = RENEW_TIMEOUT + RENEW_INTERVAL;
        let failed = RENEW_TIMEOUT + RETRY_INTERVAL;
        assert!(first + failed + RENEW_TIMEOUT < REPLICA_LEASE);
    }
}
