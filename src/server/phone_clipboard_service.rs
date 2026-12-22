//! Sends what was copied on this phone to the viewers that control it.

use super::*;
pub use crate::clipboard::CLIPBOARD_NAME as NAME;
use crate::clipboard::{android_clip_message, android_host, CLIPBOARD_INTERVAL};
use std::{sync::mpsc::RecvTimeoutError, time::Duration};

pub fn new(name: String) -> GenericService {
    let svc = EmptyExtraFieldService::new(name, false);
    GenericService::run(&svc.clone(), run);
    svc.sp
}

fn run(sp: EmptyExtraFieldService) -> ResultType<()> {
    let clips = android_host::listen();
    while sp.ok() {
        match clips.recv_timeout(Duration::from_millis(CLIPBOARD_INTERVAL)) {
            Ok(clips) => {
                if let Some(message) = android_clip_message(clips) {
                    sp.send(message);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => bail!("another service listens for clips"),
        }
    }
    Ok(())
}
