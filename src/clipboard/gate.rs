//! Whether the newest copy of a viewer has reached the clipboard of this computer. Until then a paste
//! would bring the previous one.

use std::{
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};

/// A copy that is not heard of for this long does not come any more.
const SILENCE: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Waits {
    No,
    Yes,
    TooLong,
}

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    /// The clipboard has it, or nothing was copied.
    Settled,
    /// The viewer reads what was copied. It may find nothing that it can send.
    Announced,
    OnItsWay,
}

struct State {
    /// Another copy has another number.
    copy: u64,
    stage: Stage,
    heard: Instant,
}

/// Shared by a connection and the thread that carries out its input.
#[derive(Clone)]
pub(crate) struct Gate(Arc<Mutex<State>>);

impl Default for Gate {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(State {
            copy: 0,
            stage: Stage::Settled,
            heard: Instant::now(),
        })))
    }
}

impl Gate {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn begin(&self, stage: Stage) {
        let mut state = self.state();
        *state = State { copy: state.copy + 1, stage, heard: Instant::now() };
    }

    /// Something was copied, and nobody knows yet what.
    pub(super) fn announced(&self) {
        self.begin(Stage::Announced);
    }

    /// What was announced has nothing to send.
    pub(super) fn nothing(&self) {
        let mut state = self.state();
        if state.stage == Stage::Announced {
            state.stage = Stage::Settled;
        }
    }

    pub(super) fn on_its_way(&self) {
        self.begin(Stage::OnItsWay);
    }

    pub(super) fn heard(&self) {
        self.state().heard = Instant::now();
    }

    /// The copy does not come any more, or does not come this way.
    pub(crate) fn given_up(&self) {
        self.state().stage = Stage::Settled;
    }

    /// Call this when the copy was handed to the thread that sets the clipboard.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(crate) fn settle_when_set(&self) {
        let gate = self.clone();
        let copy = {
            let mut state = self.state();
            state.heard = Instant::now();
            state.copy
        };
        super::after_clipboard_updates(move || {
            let mut state = gate.state();
            if state.copy == copy {
                state.stage = Stage::Settled;
            }
        });
    }

    pub(crate) fn waits(&self, now: Instant) -> Waits {
        let state = self.state();
        if state.stage == Stage::Settled {
            Waits::No
        } else if now < state.heard + SILENCE {
            Waits::Yes
        } else {
            Waits::TooLong
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_paste_waits_for_the_newest_copy_only() {
        let gate = Gate::default();
        let waits = || gate.waits(Instant::now());
        assert_eq!(waits(), Waits::No);
        gate.announced();
        assert_eq!(waits(), Waits::Yes);
        assert_eq!(gate.waits(Instant::now() + SILENCE), Waits::TooLong);
        gate.nothing();
        assert_eq!(waits(), Waits::No);

        // Once the clip has begun, the end of the reading changes nothing.
        gate.announced();
        gate.on_its_way();
        gate.nothing();
        assert_eq!(waits(), Waits::Yes);
        gate.given_up();
        assert_eq!(waits(), Waits::No);

        // The clipboard gets an older copy while a newer one is on its way.
        gate.on_its_way();
        gate.settle_when_set();
        gate.on_its_way();
        let (done, wait) = std::sync::mpsc::channel();
        crate::clipboard::after_clipboard_updates(move || done.send(()).unwrap());
        wait.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(waits(), Waits::Yes);
        gate.settle_when_set();
        let (done, wait) = std::sync::mpsc::channel();
        crate::clipboard::after_clipboard_updates(move || done.send(()).unwrap());
        wait.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(waits(), Waits::No);
    }
}
