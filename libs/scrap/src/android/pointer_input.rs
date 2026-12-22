//! Bounds a peer's pointer coordinates before they reach the phone's input service.

/// The touch event whose coordinates are a movement instead of a position (`InputService.kt`).
const TOUCH_PAN_UPDATE: i32 = 5;
/// The bits of a mouse mask that hold the kind of event, and the kind that names a position
/// (`src/common.rs`).
const MOUSE_KIND_MASK: i32 = 0x7;
const MOUSE_MOVE: i32 = 0;
const MOUSE_WHEEL: i32 = 3;

/// What an event is for `rustPointerInput` in Kotlin, and its mask. The coordinates of a wheel are the steps
/// that it turned. Because the position of the pointer takes their place, they go into the mask: those to
/// the side into the upper half, the others into the lower one.
pub(crate) fn kind_and_mask(is_touch: bool, mask: i32, (x, y): (i32, i32)) -> (i32, i32) {
    let half = |steps: i32| steps.clamp(i16::MIN.into(), i16::MAX.into());
    if is_touch {
        (0, mask)
    } else if mask & MOUSE_KIND_MASK == MOUSE_WHEEL {
        (2, half(x) << 16 | half(y) & 0xffff)
    } else {
        (1, mask)
    }
}

/// Where one peer has put its pointer.
///
/// Viewers send a position only with a movement or a touch. A button or wheel event acts where the
/// pointer is, and the phone may have dropped the movement that brought it there. So the newest
/// position is kept here, whether or not it was injected, and goes along with every event.
#[derive(Default)]
pub struct PeerPointer {
    position: (i32, i32),
}

impl PeerPointer {
    /// The coordinates to inject for an event of this peer.
    pub(crate) fn admit(
        &mut self,
        is_touch: bool,
        mask: i32,
        coordinates: (i32, i32),
        screen: Option<(u16, u16)>,
    ) -> (i32, i32) {
        if is_touch && mask == TOUCH_PAN_UPDATE {
            return admit_pointer_coordinates(true, mask, coordinates, screen);
        }
        if is_touch || mask & MOUSE_KIND_MASK == MOUSE_MOVE {
            self.position = coordinates;
        }
        admit_pointer_coordinates(is_touch, mask, self.position, screen)
    }
}

/// The coordinates to inject: a position on the screen, or a movement no larger than the screen.
///
/// `screen` is the size that viewers see. While it is unknown the largest possible size applies, so
/// the input service can always scale the result without an overflow.
fn admit_pointer_coordinates(
    is_touch: bool,
    mask: i32,
    (x, y): (i32, i32),
    screen: Option<(u16, u16)>,
) -> (i32, i32) {
    let (width, height) = screen.unwrap_or((u16::MAX, u16::MAX));
    let is_movement = is_touch && mask == TOUCH_PAN_UPDATE;
    let admit = |value: i32, size: u16| {
        let size = i32::from(size);
        if is_movement {
            value.clamp(-size, size)
        } else {
            value.clamp(0, (size - 1).max(0))
        }
    };
    (admit(x, width), admit(y, height))
}

#[cfg(test)]
mod tests {
    use super::{admit_pointer_coordinates, kind_and_mask, PeerPointer};

    const SCREEN: Option<(u16, u16)> = Some((1080, 2400));
    const EXTREMES: [i32; 5] = [i32::MIN, -1, 0, 1, i32::MAX];

    #[test]
    fn a_position_stays_on_the_screen() {
        // Mouse masks: move, wheel up, left down. Touch masks: pan start and pan end.
        for (is_touch, mask) in [(false, 0), (false, 963), (false, 9), (true, 4), (true, 6)] {
            let admit = |x, y| admit_pointer_coordinates(is_touch, mask, (x, y), SCREEN);
            assert_eq!(admit(500, 600), (500, 600));
            assert_eq!(admit(1079, 2399), (1079, 2399));
            assert_eq!(admit(1080, 2400), (1079, 2399));
            assert_eq!(admit(i32::MAX, i32::MAX), (1079, 2399));
            assert_eq!(admit(-1, i32::MIN), (0, 0));
        }
        // A mouse event is never a movement, whatever its mask.
        assert_eq!(admit_pointer_coordinates(false, 5, (-7, 7), SCREEN), (0, 7));
    }

    #[test]
    fn a_wheel_brings_its_steps() {
        // As `mask shr 16` and `mask.toShort()` in Kotlin.
        let steps = |x, y| match kind_and_mask(false, 3, (x, y)) {
            (2, mask) => (mask >> 16, i32::from(mask as i16)),
            other => panic!("{other:?}"),
        };
        for x in [-64, -1, 0, 1, 64] {
            for y in [-64, -1, 0, 1, 64] {
                assert_eq!(steps(x, y), (x, y));
            }
        }
        assert_eq!(steps(i32::MIN, i32::MAX), (-32768, 32767));
        for mask in [0, 8, 9, 10, 18, 33, 34, 66] {
            assert_eq!(kind_and_mask(false, mask, (7, 8)), (1, mask));
        }
        assert_eq!(kind_and_mask(true, 3, (7, 8)), (0, 3));
    }

    #[test]
    fn a_movement_keeps_its_direction_and_is_at_most_the_screen() {
        let admit = |x, y| admit_pointer_coordinates(true, 5, (x, y), SCREEN);
        assert_eq!(admit(-12, 34), (-12, 34));
        assert_eq!(admit(i32::MIN, i32::MAX), (-1080, 2400));
    }

    #[test]
    fn a_button_acts_at_the_newest_position() {
        let mut pointer = PeerPointer::default();
        assert_eq!(pointer.admit(false, 0, (100, 200), SCREEN), (100, 200));
        // Left down and up, right up, back, wheel button and wheel. Viewers send zeros with a button
        // and distances with a wheel.
        for mask in [9, 10, 18, 66, 33, 34] {
            assert_eq!(pointer.admit(false, mask, (0, 0), SCREEN), (100, 200));
        }
        for mask in [3, 4, 5] {
            assert_eq!(pointer.admit(false, mask, (-3, 7), SCREEN), (100, 200));
        }
        // The caller may drop this movement. The press after it still belongs to the new place.
        let _dropped = pointer.admit(false, 0, (300, 400), SCREEN);
        assert_eq!(pointer.admit(false, 9, (0, 0), SCREEN), (300, 400));
        // A movement with the left button held is a movement.
        assert_eq!(pointer.admit(false, 8, (310, 410), SCREEN), (310, 410));
        assert_eq!(pointer.admit(false, 10, (0, 0), SCREEN), (310, 410));
    }

    #[test]
    fn a_touch_leaves_the_pointer_where_it_began_or_ended() {
        let mut pointer = PeerPointer::default();
        assert_eq!(pointer.admit(true, 4, (50, 60), SCREEN), (50, 60));
        assert_eq!(pointer.admit(true, 5, (-7, 8), SCREEN), (-7, 8));
        assert_eq!(pointer.admit(false, 9, (0, 0), SCREEN), (50, 60));
        assert_eq!(pointer.admit(true, 6, (70, 80), SCREEN), (70, 80));
        assert_eq!(pointer.admit(false, 9, (0, 0), SCREEN), (70, 80));
    }

    #[test]
    fn a_kept_position_is_clamped_to_the_screen_of_the_event() {
        let mut pointer = PeerPointer::default();
        assert_eq!(
            pointer.admit(false, 0, (i32::MAX, 2399), SCREEN),
            (1079, 2399)
        );
        // The phone was turned before the press.
        assert_eq!(
            pointer.admit(false, 9, (0, 0), Some((2400, 1080))),
            (2399, 1079)
        );
    }

    #[test]
    fn every_result_can_be_scaled_and_added_to_a_position() {
        for screen in [None, SCREEN, Some((1, 1)), Some((u16::MAX, u16::MAX))] {
            for (is_touch, mask) in [(false, 0), (true, 4), (true, 5), (true, 6)] {
                for x in EXTREMES {
                    for y in EXTREMES {
                        let (x, y) = admit_pointer_coordinates(is_touch, mask, (x, y), screen);
                        for value in [x, y] {
                            // The service doubles a value at most, and its own position is a
                            // doubled value too.
                            let scaled = value.checked_mul(2).unwrap();
                            assert!((i32::from(u16::MAX) * 2).checked_sub(scaled).is_some());
                        }
                    }
                }
            }
        }
    }
}
