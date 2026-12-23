//! A piece of a file that is pasted on Windows. The other computer says how long its answer is, and the program that
//! pastes how much room there is, so nothing is copied before both have been compared.

use crate::MAX_FILE_CONTENTS_BYTES;
use std::{ffi::c_void, time::{Duration, Instant}};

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

/// The connections from which another piece of an answer has come since the program that waits for it looked last.
static COMING: std::sync::Mutex<std::collections::BTreeSet<i32>> = std::sync::Mutex::new(std::collections::BTreeSet::new());

pub(crate) fn answer_is_coming(conn_id: i32) {
    COMING.lock().unwrap().insert(conn_id);
}

/// Whether whoever waits for this connection may wait as long again. On a slow line a large answer takes longer than a program
/// waits for one that does not come.
#[no_mangle]
pub(crate) extern "C" fn cliprdr_answer_is_coming(conn_id: u32) -> i32 {
    crate::unread_files::paste_is_waiting(conn_id as i32);
    COMING.lock().unwrap().remove(&(conn_id as i32)).into()
}

/// Each answer renews the wait for the next one, so a computer that sends a few bytes each time could hold the program that pastes
/// for ever. After ten minutes it has to have sent four kilobytes a second, and the slowest line does more.
fn holds_the_program(done: u32, time: Duration) -> bool {
    time > Duration::from_secs(600) && u64::from(done) < 4_096 * time.as_secs()
}

type ReadPiece = unsafe extern "C" fn(paste: *mut c_void, offset: u64, length: u32, room: *mut u8, taken: *mut u32) -> i32;

/// Fills `room` from `offset` on, or with what is left of the file, in pieces that the other computer serves. It
/// refuses longer ones, and a program can ask for any length at once. False: a piece did not come.
///
/// # Safety
/// `room` has `space` bytes, `taken` is valid, and `read_piece` takes `paste` and writes only the piece.
#[no_mangle]
pub(crate) unsafe extern "C" fn cliprdr_read_pieces(
    paste: *mut c_void, read_piece: ReadPiece, offset: u64, rest_of_file: u64, room: *mut u8, space: u32, taken: *mut u32,
) -> i32 {
    let begun = Instant::now();
    let wanted = rest_of_file.min(space.into()) as u32;
    let mut done = 0;
    while done < wanted {
        let length = (wanted - done).min(MAX_FILE_CONTENTS_BYTES as u32);
        let mut read = 0;
        if read_piece(paste, offset + u64::from(done), length, room.add(done as usize), &mut read) == 0 || read > length {
            return 0;
        }
        if read == 0 {
            // The file has become shorter.
            break;
        }
        if holds_the_program(done, begun.elapsed()) {
            return 0;
        }
        done += read;
    }
    *taken = done;
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The other computer: a file, how much of it one answer has, and after how many answers it is silent.
    struct Host {
        file: Vec<u8>,
        answer: usize,
        answers: usize,
        asked: Vec<(u64, u32)>,
    }

    unsafe extern "C" fn read_piece(paste: *mut c_void, offset: u64, length: u32, room: *mut u8, taken: *mut u32) -> i32 {
        let host = &mut *paste.cast::<Host>();
        host.asked.push((offset, length));
        if length as usize > MAX_FILE_CONTENTS_BYTES || host.asked.len() > host.answers {
            return 0;
        }
        let rest = &host.file[host.file.len().min(offset as usize)..];
        let answer = &rest[..rest.len().min(length as usize).min(host.answer)];
        *taken = answer.len() as u32;
        cliprdr_take_range(answer.as_ptr(), *taken, room, length, u64::MAX)
    }

    fn read(host: &mut Host, offset: u64, size: u64, space: usize) -> Option<Vec<u8>> {
        // One byte more, which must stay as it is.
        let (mut room, mut taken) = (vec![0xee; space + 1], 0);
        let paste = (host as *mut Host).cast();
        let done = unsafe {
            cliprdr_read_pieces(paste, read_piece, offset, size - offset, room.as_mut_ptr(), space as u32, &mut taken)
        };
        assert!(room[taken as usize..].iter().all(|byte| *byte == 0xee));
        room.truncate(taken as usize);
        (done != 0).then_some(room)
    }

    #[test]
    fn a_program_can_read_any_length_at_once() {
        const PIECE: usize = MAX_FILE_CONTENTS_BYTES;
        let file: Vec<u8> = (0..2 * PIECE + 1000).map(|at| (at % 251) as u8).collect();
        let size = file.len() as u64;
        let mut host = Host { file, answer: usize::MAX, answers: usize::MAX, asked: vec![] };
        for (offset, space, pieces) in [
            (0, 1, 1), (0, PIECE, 1), (0, PIECE + 1, 2), (0, 2 * PIECE + 1000, 3), (5, 3 * PIECE, 3), (size - 7, 100, 1), (size, 100, 0),
        ] {
            let expected = host.file[offset as usize..].iter().take(space).copied().collect::<Vec<_>>();
            assert!(read(&mut host, offset, size, space).unwrap() == expected, "{offset} {space}");
            assert_eq!(std::mem::take(&mut host.asked).len(), pieces, "{offset} {space}");
        }
        // An answer with less than it could have is not the end.
        host.answer = PIECE / 2;
        assert!(read(&mut host, 0, size, 2 * PIECE).unwrap() == host.file[..2 * PIECE]);
        // The file was longer when it was copied.
        host.file.truncate(PIECE + 3);
        assert!(read(&mut host, 0, size, 2 * PIECE).unwrap() == host.file);
    }

    #[test]
    fn a_computer_that_sends_a_few_bytes_each_time_does_not_hold_the_program() {
        let minutes = |minutes: u64| Duration::from_secs(minutes * 60);
        for (done, time, holds) in [
            (0, minutes(9), false),
            // One byte with each of its answers.
            (500, minutes(11), true),
            // 8 MiB in twenty minutes are slow and honest, and so are 4 GB in a day.
            (8 << 20, minutes(20), false),
            (u32::MAX, minutes(24 * 60), false),
            (8 << 20, minutes(60), true),
        ] {
            assert_eq!(holds_the_program(done, time), holds, "{done} bytes in {time:?}");
        }
    }

    #[test]
    fn a_piece_that_does_not_come_ends_the_read() {
        let file = vec![7; 2 * MAX_FILE_CONTENTS_BYTES];
        for answers in [0, 1] {
            let mut host = Host { file: file.clone(), answer: usize::MAX, answers, asked: vec![] };
            let mut taken = 99;
            let mut room = vec![0; file.len()];
            let done = unsafe {
                cliprdr_read_pieces((&mut host as *mut Host).cast(), read_piece, 0, file.len() as u64, room.as_mut_ptr(),
                    file.len() as u32, &mut taken)
            };
            assert_eq!((done, taken, host.asked.len()), (0, 99, answers + 1));
        }
    }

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
    #[test]
    fn a_piece_renews_the_wait_for_its_connection_once() {
        super::answer_is_coming(-7);
        assert_eq!(super::cliprdr_answer_is_coming(8), 0);
        assert_eq!([(); 2].map(|_| super::cliprdr_answer_is_coming(-7i32 as u32)), [1, 0]);
    }
}
