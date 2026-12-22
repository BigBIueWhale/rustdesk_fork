//! Pictures that Dart reads where they are.
//!
//! As a Dart list, each picture would stay in memory until Dart cleans up: 33 MB for a 4K display, 30 times a second. Nobody
//! can say when that is, and beside native textures it may never come. So Dart gets the address, and says when it has done with
//! the bytes. If its window ends before, the finalizer of the list says so. Numbers stand for the pictures, because an address
//! can come again, and the finalizer comes after the one who has released the picture already.

use hbb_common::libc::c_void;
use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    },
};

static TAKEN: Mutex<BTreeMap<usize, Box<[u8]>>> = Mutex::new(BTreeMap::new());

/// Keeps the picture until its number is released. Zero stands for none.
pub fn keep(frame: Vec<u8>) -> usize {
    static LAST: AtomicUsize = AtomicUsize::new(0);
    let number = LAST.fetch_add(1, Ordering::Relaxed) + 1;
    TAKEN.lock().unwrap().insert(number, frame.into_boxed_slice());
    number
}

/// Where the picture is, until it is released.
pub fn address(number: usize) -> usize {
    TAKEN.lock().unwrap().get(&number).map_or(0, |frame| frame.as_ptr() as usize)
}

pub fn length(number: usize) -> usize {
    TAKEN.lock().unwrap().get(&number).map_or(0, |frame| frame.len())
}

/// Frees the picture. The second time does nothing.
pub extern "C" fn release(number: *mut c_void) {
    // Freed outside of the lock.
    let frame = TAKEN.lock().ok().and_then(|mut taken| taken.remove(&(number as usize)));
    drop(frame);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_stays_until_it_is_released_and_no_other_goes_with_it() {
        let (first, second) = (keep(vec![1; 5]), keep(vec![2; 6]));
        assert!(first != 0 && first != second);
        assert_eq!((length(first), length(second)), (5, 6));
        let shown = unsafe { std::slice::from_raw_parts(address(first) as *const u8, length(first)) };
        assert_eq!(shown, [1; 5]);
        release(first as _);
        assert_eq!((address(first), length(first)), (0, 0));
        // The finalizer comes later, when the memory may belong to another picture.
        let third = keep(vec![3; 5]);
        release(first as _);
        release(std::ptr::null_mut());
        assert_eq!((length(second), length(third)), (6, 5));
        release(second as _);
        release(third as _);
    }
}
