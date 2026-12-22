//! A piece of a file that is pasted on Windows. The other computer says how long its answer is, and the program that
//! pastes how much room there is, so nothing is copied before both have been compared.

/// Copies an answer to `room`. False: it is longer than what was asked for or than the rest of the file, or it is missing.
///
/// # Safety
/// `answer` is null or has `length` bytes, and `room` has `space` bytes.
#[no_mangle]
pub(crate) unsafe extern "C" fn cliprdr_take_range(
    answer: *const u8, length: u32, room: *mut u8, space: u32, rest_of_file: u64,
) -> i32 {
    if length > space || u64::from(length) > rest_of_file || length > 0 && (answer.is_null() || room.is_null()) {
        return 0;
    }
    if length > 0 {
        std::ptr::copy_nonoverlapping(answer, room, length as usize);
    }
    1
}

#[cfg(test)]
mod tests {
    use super::cliprdr_take_range;

    /// What the program that pastes finds in its 64 bytes, of which it has offered `space`.
    fn paste(length: u32, space: u32, rest_of_file: u64) -> Option<[u8; 64]> {
        let (answer, mut room) = ([7; 64], [0; 64]);
        let taken = unsafe { cliprdr_take_range(answer.as_ptr(), length, room.as_mut_ptr(), space, rest_of_file) };
        assert!(taken != 0 || room == [0; 64], "a refused answer was copied");
        (taken != 0).then_some(room)
    }

    #[test]
    fn a_fitting_answer_is_copied_and_nothing_beside_it() {
        for (length, space, rest_of_file) in [(8, 8, 30), (3, 8, 30), (0, 8, 30), (8, 8, 8), (64, 64, u64::MAX), (0, 0, 0)] {
            let room = paste(length, space, rest_of_file).unwrap();
            assert!(room.iter().enumerate().all(|(at, byte)| *byte == if at < length as usize { 7 } else { 0 }));
        }
    }

    #[test]
    fn an_answer_of_another_length_is_refused() {
        // Longer than the room, longer than the file, and so long that a sum of both would begin at zero again.
        for (length, space, rest_of_file) in [(16, 8, 32), (9, 8, 9), (8, 16, 4), (1, 8, 0), (u32::MAX, 8, u64::MAX)] {
            assert_eq!(paste(length, space, rest_of_file), None, "{length} {space} {rest_of_file}");
        }
    }

    #[test]
    fn an_answer_without_data_is_only_good_for_an_empty_piece() {
        let mut room = [0; 8];
        for (length, taken) in [(0, 1), (4, 0)] {
            assert_eq!(unsafe { cliprdr_take_range(std::ptr::null(), length, room.as_mut_ptr(), 8, 32) }, taken);
        }
        assert_eq!(room, [0; 8]);
    }
}
