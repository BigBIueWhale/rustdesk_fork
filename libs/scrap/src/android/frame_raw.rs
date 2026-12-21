use std::ops::Not;
use std::time::{Duration, Instant};

pub(crate) struct FrameRaw {
    name: &'static str,
    data: Vec<u8>,
    last_update: Instant,
    timeout: Duration,
    enable: bool,
}

impl FrameRaw {
    pub(crate) fn new(name: &'static str, timeout: Duration) -> Self {
        Self {
            name,
            data: Vec::new(),
            last_update: Instant::now(),
            timeout,
            enable: false,
        }
    }

    pub(crate) fn set_enable(&mut self, value: bool) {
        self.enable = value;
        self.data.clear();
    }

    pub(crate) fn update_from_jni_buffer(&mut self, data: *mut u8, len: usize, max_len: usize) {
        if self.enable.not() {
            return;
        }
        if data.is_null() || len == 0 {
            log::warn!("dropping empty Android {} raw buffer", self.name);
            return;
        }
        if len > max_len {
            log::warn!(
                "dropping oversized Android {} raw buffer before Rust-owned copy: {} > {}",
                self.name,
                len,
                max_len
            );
            return;
        }
        if let Err(err) = self.data.try_reserve_exact(len.saturating_sub(self.data.len())) {
            log::warn!("dropping Android {} raw buffer: {err}", self.name);
            return;
        }
        let slice = unsafe { std::slice::from_raw_parts(data, len) };
        self.data.clear();
        self.data.extend_from_slice(slice);
        self.last_update = Instant::now();
    }

    pub(crate) fn take(&mut self, dst: &mut Vec<u8>, last: &mut Vec<u8>) -> Option<()> {
        if self.enable.not() {
            return None;
        }
        if self.data.is_empty() {
            None
        } else {
            if self.last_update.elapsed() > self.timeout {
                log::trace!("Failed to take {} raw,timeout!", self.name);
                self.release();
                return None;
            }
            if last.len() == self.data.len()
                && crate::would_block_if_equal(last, &self.data).is_err()
            {
                self.release();
                return None;
            }
            std::mem::swap(dst, &mut self.data);
            self.release();
            Some(())
        }
    }

    fn release(&mut self) {
        self.data.clear();
    }
}
