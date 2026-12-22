//! Keeps the terminal output small that is on its way between a program on the host and a window of the viewer.
//!
//! The viewer reports how much its windows have dealt with. While too much is still on its way, the host takes no more
//! from its programs, and they wait in their next write. So no text is lost, the memory of both sides stays small, and
//! the end of a long output, or of the program that made it, shows without delay.

#[cfg(not(any(target_os = "android", target_os = "ios")))]
use std::sync::atomic::AtomicBool;
use std::sync::atomic::{AtomicU64, Ordering};

/// What a message costs beside its text, because many short ones are a burden too.
const MESSAGE_COST: u64 = 1024;

/// How much a host has on its way before it waits. Its queue to the network takes 256 messages, and one look at the
/// programs adds 64 at most.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
const HOST_WINDOW: u64 = 128 * 1024;

/// The viewer reports in steps of this size.
const REPORT_STEP: u64 = 32 * 1024;

/// How much may wait in the viewer before it stops reading from the network. A host that heeds the reports never gets
/// near. One of an older version does not know them, and a hostile one ignores them.
const VIEWER_LIMIT: u64 = 32 * 1024 * 1024;

/// What a message with this much text costs. Both sides count the same.
pub(crate) fn output_cost(text_bytes: usize) -> u64 {
    text_bytes as u64 + MESSAGE_COST
}

/// The viewer's side of one connection.
#[derive(Default)]
pub(crate) struct ShownOutput {
    handed_over: AtomicU64,
    shown: AtomicU64,
    reported: AtomicU64,
    progress: hbb_common::tokio::sync::Notify,
}

impl ShownOutput {
    /// Starts to count for a new connection.
    pub(crate) fn restart(&self) {
        for counter in [&self.handed_over, &self.shown, &self.reported] {
            counter.store(0, Ordering::Release);
        }
    }

    pub(crate) fn hand_over(&self, cost: u64) {
        self.handed_over.fetch_add(cost, Ordering::AcqRel);
    }

    /// The window has written or given up output of this cost.
    pub(crate) fn mark_shown(&self, cost: u64) {
        self.shown.fetch_add(cost, Ordering::AcqRel);
        self.progress.notify_one();
    }

    pub(crate) async fn progressed(&self) {
        self.progress.notified().await
    }

    fn total(&self) -> u64 {
        // A window can still deal with output of the previous connection.
        self.shown.load(Ordering::Acquire).min(self.handed_over.load(Ordering::Acquire))
    }

    pub(crate) fn may_read(&self) -> bool {
        self.handed_over.load(Ordering::Acquire).saturating_sub(self.total()) < VIEWER_LIMIT
    }

    /// The total to report to the host, if it has grown enough since the last time.
    pub(crate) fn take_report(&self) -> Option<u64> {
        let total = self.total();
        if total.saturating_sub(self.reported.load(Ordering::Acquire)) < REPORT_STEP {
            return None;
        }
        self.reported.store(total, Ordering::Release);
        Some(total)
    }
}

/// The host's side of one connection.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Default)]
pub(crate) struct OutputWindow {
    viewer_reports: AtomicBool,
    sent: AtomicU64,
    shown: AtomicU64,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl OutputWindow {
    pub(crate) fn expect_reports(&self) {
        self.viewer_reports.store(true, Ordering::Release);
    }

    pub(crate) fn mark_sent(&self, cost: u64) {
        self.sent.fetch_add(cost, Ordering::AcqRel);
    }

    pub(crate) fn mark_shown(&self, total: u64) {
        self.shown.fetch_max(total.min(self.sent.load(Ordering::Acquire)), Ordering::AcqRel);
    }

    pub(crate) fn is_full(&self) -> bool {
        self.viewer_reports.load(Ordering::Acquire)
            && self.sent.load(Ordering::Acquire).saturating_sub(self.shown.load(Ordering::Acquire))
                >= HOST_WINDOW
    }
}

#[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
mod tests {
    use super::*;

    /// A host that waits for the reports, and a window that is slower than the program.
    #[test]
    fn everything_arrives_and_little_is_on_its_way() {
        let (host, viewer) = (OutputWindow::default(), ShownOutput::default());
        host.expect_reports();
        let cost = output_cost(4096);
        let (mut sent, mut shown) = (0u64, 0u64);
        while shown < 10_000 {
            while !host.is_full() {
                host.mark_sent(cost);
                viewer.hand_over(cost);
                sent += 1;
            }
            assert!(viewer.may_read());
            assert!(sent - shown <= 256, "the queue of the connection takes no more");
            viewer.mark_shown(cost);
            shown += 1;
            if let Some(total) = viewer.take_report() {
                host.mark_shown(total);
            }
        }
    }

    #[test]
    fn a_host_that_ignores_the_reports_is_not_read_any_more() {
        let viewer = ShownOutput::default();
        let mut waiting = 0;
        while viewer.may_read() {
            viewer.hand_over(output_cost(1024 * 1024));
            waiting += 1024 * 1024;
        }
        assert!(waiting <= VIEWER_LIMIT + 1024 * 1024);
        viewer.mark_shown(output_cost(1024 * 1024));
        assert!(viewer.may_read());

        // Output of the last connection that is shown only now does not count for the next one.
        viewer.restart();
        viewer.mark_shown(waiting);
        assert_eq!(viewer.take_report(), None);
        assert!(viewer.may_read());
    }
}
