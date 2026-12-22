//! Whether the remote computer still answers, and what the viewer does with input while it does not.

use hbb_common::message_proto::{message::Union, terminal_action, touch_event, Message, TouchEvent};
use std::time::{Duration, SystemTime};

/// The remote computer asks for an answer every second, so something always arrives.
pub(super) const PERIOD: Duration = Duration::from_millis(250);
const PERIODS_PER_SECOND: u32 = 4;
/// After so many without a single byte it does not answer. A long picture on a slow network still
/// brings bytes.
const SILENT_PERIODS: u32 = 3 * PERIODS_PER_SECOND;
/// If so much more time has passed on the clock between two periods, this computer has slept. Then the
/// connection may be long gone, and one second is enough to find out.
const SLEPT: Duration = Duration::from_secs(2);

pub(super) struct Silence {
    limit: u32,
    clock: SystemTime,
    reads: u64,
    /// Counted and not measured, so that a viewer which was busy itself does not blame the network:
    /// between two periods it has looked for messages.
    unheard: u32,
    /// The periods since the last sign, once there are too many.
    away: Option<u32>,
}

impl Default for Silence {
    fn default() -> Self {
        Self::after(PERIOD * SILENT_PERIODS)
    }
}

impl Silence {
    pub(super) fn after(limit: Duration) -> Self {
        Self {
            limit: (limit.as_millis() / PERIOD.as_millis()) as u32,
            clock: SystemTime::now(),
            reads: 0,
            unheard: 0,
            away: None,
        }
    }

    /// Whether nothing at all has arrived for so long, also if the computer was away before.
    pub(super) fn hears_nothing(&self) -> bool {
        self.unheard >= self.limit
    }

    /// Once in each period. `reads` changes with everything that arrives (`Stream::reads`), and is
    /// `None` while the viewer does not read. Returns the seconds that the window shows, if they
    /// have changed.
    pub(super) fn tick(&mut self, reads: Option<u64>) -> Option<u32> {
        let clock = SystemTime::now();
        let passed = clock.duration_since(self.clock).unwrap_or_default();
        self.clock = clock;
        if passed > SLEPT {
            self.unheard = self.unheard.max(self.limit.saturating_sub(PERIODS_PER_SECOND));
        }
        match reads {
            Some(reads) if reads == self.reads => self.unheard += 1,
            reads => {
                self.reads = reads.unwrap_or(self.reads);
                self.unheard = 0;
            }
        }
        let away = match self.away {
            Some(periods) => periods + 1,
            None if self.hears_nothing() => self.unheard,
            None => return None,
        };
        self.away = Some(away);
        (away % PERIODS_PER_SECOND == 0).then_some(away / PERIODS_PER_SECOND)
    }

    pub(super) fn is_away(&self) -> bool {
        self.away.is_some()
    }

    /// The computer has asked for an answer. It carries out input again from this answer on. Returns
    /// whether it had been away.
    pub(super) fn is_back(&mut self) -> bool {
        self.unheard = 0;
        self.away.take().is_some()
    }
}

/// Whether the message does something new on the remote computer. While that does not answer, the
/// window says that nothing is sent, and this is dropped: later it would go into something else.
/// Letting go of a key or a button is still sent.
pub(crate) fn is_new_input(message: &Message) -> bool {
    match &message.union {
        Some(Union::KeyEvent(key)) => key.down || key.press,
        Some(Union::MouseEvent(mouse)) => {
            mouse.mask & crate::input::MOUSE_TYPE_MASK != crate::input::MOUSE_TYPE_UP
        }
        Some(Union::PointerDeviceEvent(event)) => !matches!(
            event.touch_event(),
            TouchEvent { union: Some(touch_event::Union::PanEnd(_)), .. }
        ),
        Some(Union::TerminalAction(action)) => {
            matches!(action.union, Some(terminal_action::Union::Data(_)))
        }
        _ => false,
    }
}

/// Keys, the pointer, and what is typed into a terminal.
pub(crate) fn is_input(message: &Message) -> bool {
    let is_key_or_pointer = matches!(
        &message.union,
        Some(Union::KeyEvent(_) | Union::MouseEvent(_) | Union::PointerDeviceEvent(_))
    );
    is_key_or_pointer || is_new_input(message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hbb_common::message_proto::{KeyEvent, MouseEvent, TerminalAction};

    #[test]
    fn only_a_network_without_a_byte_is_away_until_the_computer_asks_again() {
        let mut silence = Silence::default();
        let mut tick = |silence: &mut Silence, reads, periods: u32| {
            (0..periods).filter_map(|_| silence.tick(reads)).collect::<Vec<_>>()
        };
        // A picture that takes minutes, and a terminal window that is behind.
        for reads in 1..1_000 {
            assert!(tick(&mut silence, Some(reads), SILENT_PERIODS).is_empty());
        }
        assert!(tick(&mut silence, None, 1_000).is_empty());
        assert!(!silence.is_away() && !silence.is_back());

        assert_eq!(tick(&mut silence, Some(1_000), 21), [3, 4, 5]);
        // Bytes come first. Only then does the computer take input again.
        assert_eq!(tick(&mut silence, Some(1_001), 4), [6]);
        assert!(silence.is_away() && silence.is_back());
        assert!(tick(&mut silence, Some(1_001), SILENT_PERIODS - 1).is_empty());
        assert_eq!(tick(&mut silence, Some(1_001), 1), [3]);
    }

    #[test]
    fn letting_go_is_no_new_input() {
        let message = |union| Message { union: Some(union), ..Default::default() };
        let key = |down, press| {
            message(Union::KeyEvent(KeyEvent { down, press, ..Default::default() }))
        };
        let mouse = |mask| message(Union::MouseEvent(MouseEvent { mask, ..Default::default() }));
        assert!(is_new_input(&key(true, false)) && is_new_input(&key(false, true)));
        assert!(!is_new_input(&key(false, false)));
        assert!(is_new_input(&mouse(0)) && is_new_input(&mouse(1 | 1 << 3)));
        assert!(!is_new_input(&mouse(2 | 1 << 3)));
        let mut typed = TerminalAction::new();
        typed.set_data(Default::default());
        assert!(is_new_input(&message(Union::TerminalAction(typed))));
        let mut resized = TerminalAction::new();
        resized.set_resize(Default::default());
        assert!(!is_new_input(&message(Union::TerminalAction(resized))));
    }
}
