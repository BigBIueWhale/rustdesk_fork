//! Bounds a peer's pointer coordinates before they reach the phone's input service.

/// The touch event whose coordinates are a movement instead of a position (`InputService.kt`).
const TOUCH_PAN_UPDATE: i32 = 5;

/// The coordinates to inject: a position on the screen, or a movement no larger than the screen.
///
/// `screen` is the size that viewers see. While it is unknown the largest possible size applies, so
/// the input service can always scale the result without an overflow.
pub(crate) fn admit_pointer_coordinates(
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
    use super::admit_pointer_coordinates;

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
    fn a_movement_keeps_its_direction_and_is_at_most_the_screen() {
        let admit = |x, y| admit_pointer_coordinates(true, 5, (x, y), SCREEN);
        assert_eq!(admit(-12, 34), (-12, 34));
        assert_eq!(admit(i32::MIN, i32::MAX), (-1080, 2400));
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
