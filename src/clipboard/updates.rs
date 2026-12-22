//! What waits to be put on the native clipboard. One thread does it, because the desktop may be slow.
//! Only the newest copy waits, and one that is no longer the newest is not set any more.

use super::ClipboardUpdateRequest;
use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicU64, Ordering},
        Condvar, Mutex, MutexGuard,
    },
};

pub(super) struct Updates {
    waiting: Mutex<VecDeque<(u64, ClipboardUpdateRequest)>>,
    changed: Condvar,
    /// The number of the newest copy.
    newest: AtomicU64,
}

impl Updates {
    pub(super) const fn new() -> Self {
        Self {
            waiting: Mutex::new(VecDeque::new()),
            changed: Condvar::new(),
            newest: AtomicU64::new(0),
        }
    }

    fn waiting(&self) -> MutexGuard<'_, VecDeque<(u64, ClipboardUpdateRequest)>> {
        self.waiting.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(super) fn add(&self, request: ClipboardUpdateRequest) {
        let mut waiting = self.waiting();
        if request.is_copy() {
            self.replace_copy(&mut waiting);
        } else if waiting.iter().any(|(_, other)| request.is_same_removal(other)) {
            return;
        }
        waiting.push_back((self.newest.load(Ordering::Relaxed), request));
        self.changed.notify_one();
    }

    /// Something else was copied, which does not come this way or not yet.
    pub(super) fn drop_copies(&self) {
        self.replace_copy(&mut self.waiting());
    }

    fn replace_copy(&self, waiting: &mut VecDeque<(u64, ClipboardUpdateRequest)>) {
        waiting.retain_mut(|(_, request)| {
            if request.is_copy() {
                request.replaced();
            }
            !request.is_copy()
        });
        self.newest.fetch_add(1, Ordering::Relaxed);
    }

    /// The next request and the number of its copy.
    pub(super) fn next(&self) -> (u64, ClipboardUpdateRequest) {
        let mut waiting = self.waiting();
        loop {
            if let Some(next) = waiting.pop_front() {
                return next;
            }
            waiting = self.changed.wait(waiting).unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }

    pub(super) fn is_newest(&self, copy: u64) -> bool {
        self.newest.load(Ordering::Relaxed) == copy
    }

    #[cfg(test)]
    pub(super) fn newest(&self) -> u64 {
        self.newest.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.waiting().is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn screenshot() -> (ClipboardUpdateRequest, mpsc::Receiver<Result<(), String>>) {
        let (completion, result) = mpsc::sync_channel(1);
        let png = bytes::Bytes::from_static(b"png");
        (ClipboardUpdateRequest::SetScreenshot { png, completion }, result)
    }

    fn barrier() -> ClipboardUpdateRequest {
        ClipboardUpdateRequest::Barrier(mpsc::sync_channel(1).0)
    }

    #[test]
    fn the_last_of_many_quick_copies_is_set() {
        let updates = Updates::new();
        let (first, first_result) = screenshot();
        updates.add(first);
        let (being_set, _first) = updates.next();
        assert!(updates.is_newest(being_set));

        // While the first one is being set, two more come.
        let (second, second_result) = screenshot();
        let (third, third_result) = screenshot();
        updates.add(second);
        updates.add(barrier());
        updates.add(third);
        assert!(!updates.is_newest(being_set));
        // Whoever waits for the second one does not wait any longer.
        assert_eq!(second_result.try_recv(), Ok(Ok(())));
        assert!(matches!(updates.next(), (_, ClipboardUpdateRequest::Barrier(_))));
        let (copy, request) = updates.next();
        assert!(updates.is_newest(copy));
        let ClipboardUpdateRequest::SetScreenshot { completion, .. } = request else {
            panic!("another request");
        };
        completion.send(Ok(())).unwrap();
        assert_eq!(third_result.try_recv(), Ok(Ok(())));
        assert!(first_result.try_recv().is_err() && updates.is_empty());
    }

    #[test]
    fn files_that_were_copied_later_stop_a_clip() {
        let updates = Updates::new();
        updates.add(screenshot().0);
        let (being_set, _request) = updates.next();
        updates.add(screenshot().0);
        updates.drop_copies();
        assert!(updates.is_empty() && !updates.is_newest(being_set));
    }
}
