//! One budget for the memory that the pictures of all sessions and windows take together: in the decoders, on the way to the
//! windows, and there. A host chooses how large its pictures are and how many displays it has, so without a limit it could take
//! all memory of the viewer's computer.

use crate::{Error, Result};
use hbb_common::sysinfo::System;
use std::{
    convert::TryFrom,
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
};

static TAKEN: AtomicUsize = AtomicUsize::new(0);

lazy_static::lazy_static! {
    /// Two fifths of the memory of this computer. A 4K display takes about 200 MiB, and 330 where Dart draws it.
    static ref LIMIT: usize = {
        let mut system = System::new();
        system.refresh_memory();
        let memory = match usize::try_from(system.total_memory()) {
            Ok(memory) if memory > 0 => memory,
            _ => 4 << 30,
        };
        memory / 5 * 2
    };
}

/// How many bytes are left.
pub fn room() -> usize {
    LIMIT.saturating_sub(TAKEN.load(Relaxed))
}

/// A part of the budget. It is given back when this is dropped.
#[derive(Debug, Default)]
pub struct Held(usize);

impl Held {
    /// Holds `bytes` from now on, instead of what it held before. If there is no room for them, nothing changes.
    pub fn resize(&mut self, bytes: usize) -> Result<()> {
        let mut missing = 0;
        let taken = TAKEN.fetch_update(Relaxed, Relaxed, |taken| {
            let others = taken - self.0;
            missing = others.saturating_add(bytes).saturating_sub(*LIMIT);
            (missing == 0).then(|| others + bytes)
        });
        if taken.is_err() {
            return Err(Error::NoMemory { missing });
        }
        self.0 = bytes;
        Ok(())
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        TAKEN.fetch_sub(self.0, Relaxed);
    }
}
