//! What waits to be put on the native clipboard. One thread does it, because the desktop may be slow.
//! Only the newest copy waits, and one that is no longer the newest is not set any more.
//!
//! A clipboard that cannot be opened, as on a locked Windows, or while another program holds it, is tried again
//! later. Without that the copy would be lost, and on a computer that nobody sits at that is the usual state.

use super::ClipboardUpdateRequest;
use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicU64, Ordering},
        Condvar, Mutex, MutexGuard,
    },
    time::{Duration, Instant},
};

struct Queue {
    waiting: VecDeque<(u64, ClipboardUpdateRequest)>,
    /// A copy that could not be put on the clipboard, and when it is tried again.
    later: Option<(Instant, u64, ClipboardUpdateRequest)>,
}

pub(super) struct Updates {
    queue: Mutex<Queue>,
    changed: Condvar,
    /// The number of the newest copy.
    newest: AtomicU64,
}

impl Updates {
    pub(super) const fn new() -> Self {
        Self {
            queue: Mutex::new(Queue { waiting: VecDeque::new(), later: None }),
            changed: Condvar::new(),
            newest: AtomicU64::new(0),
        }
    }

    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(super) fn add(&self, request: ClipboardUpdateRequest) {
        let mut queue = self.queue();
        if request.is_copy() {
            self.replace_copy(&mut queue);
        } else if queue.waiting.iter().any(|(_, other)| request.is_same_removal(other)) {
            return;
        }
        queue.waiting.push_back((self.newest.load(Ordering::Relaxed), request));
        self.changed.notify_one();
    }

    /// Something else was copied, which does not come this way or not yet.
    pub(super) fn drop_copies(&self) {
        self.replace_copy(&mut self.queue());
    }

    fn replace_copy(&self, queue: &mut Queue) {
        queue.waiting.retain_mut(|(_, request)| {
            if request.is_copy() {
                request.replaced();
            }
            !request.is_copy()
        });
        if let Some((_, _, request)) = queue.later.take() {
            request.replaced();
        }
        self.newest.fetch_add(1, Ordering::Relaxed);
    }

    /// The copy `copy` comes again in `after`, unless a newer one has taken its place by then. Meanwhile
    /// everything else goes on.
    pub(super) fn again(&self, copy: u64, request: ClipboardUpdateRequest, after: Duration) {
        let mut queue = self.queue();
        if self.is_newest(copy) {
            queue.later = Some((Instant::now() + after, copy, request));
            self.changed.notify_one();
        }
    }

    /// The next request and the number of its copy.
    pub(super) fn next(&self) -> (u64, ClipboardUpdateRequest) {
        let mut queue = self.queue();
        loop {
            if let Some(next) = queue.waiting.pop_front() {
                return next;
            }
            let due = queue.later.as_ref().map(|(due, ..)| due.saturating_duration_since(Instant::now()));
            queue = match due {
                Some(Duration::ZERO) => {
                    if let Some((_, copy, request)) = queue.later.take() {
                        return (copy, request);
                    }
                    queue
                }
                Some(wait) => self.changed.wait_timeout(queue, wait).unwrap_or_else(|poisoned| poisoned.into_inner()).0,
                None => self.changed.wait(queue).unwrap_or_else(|poisoned| poisoned.into_inner()),
            };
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
        let queue = self.queue();
        queue.waiting.is_empty() && queue.later.is_none()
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
        ClipboardUpdateRequest::Then(Box::new(|| {}))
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
        assert!(matches!(updates.next(), (_, ClipboardUpdateRequest::Then(_))));
        let (copy, request) = updates.next();
        assert!(updates.is_newest(copy));
        let ClipboardUpdateRequest::SetScreenshot { completion, .. } = request else {
            panic!("another request");
        };
        completion.send(Ok(())).unwrap();
        assert_eq!(third_result.try_recv(), Ok(Ok(())));
        assert!(first_result.try_recv().is_err() && updates.is_empty());
    }

    /// A locked Windows lets nobody at its clipboard. The copy waits, holds up nothing else and makes way for a
    /// newer one.
    #[test]
    fn a_copy_that_could_not_be_set_comes_again_until_a_newer_one() {
        let updates = Updates::new();
        let (first, first_result) = screenshot();
        updates.add(first);
        let (copy, request) = updates.next();
        let pause = Duration::from_millis(40);
        let begun = Instant::now();
        updates.again(copy, request, pause);
        // What comes meanwhile is done at once.
        updates.add(barrier());
        assert!(matches!(updates.next(), (_, ClipboardUpdateRequest::Then(_))) && !updates.is_empty());
        let (again, request) = updates.next();
        assert!(again == copy && updates.is_newest(again) && begun.elapsed() >= pause);
        // A newer copy ends the wait for the older one.
        updates.again(again, request, Duration::from_secs(600));
        updates.add(screenshot().0);
        assert_eq!(first_result.try_recv(), Ok(Ok(())));
        let (newer, request) = updates.next();
        assert!(newer != copy && updates.is_newest(newer) && updates.is_empty());
        // One that is not the newest any more is not kept.
        updates.again(copy, request, Duration::ZERO);
        assert!(updates.is_empty());
        // Files that arrive some other way are newer too.
        updates.add(screenshot().0);
        let (copy, request) = updates.next();
        updates.again(copy, request, Duration::from_secs(600));
        updates.drop_copies();
        assert!(updates.is_empty());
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
