//! What the drive does for a receiving job.
//!
//! A slow drive needs seconds for a piece of a file, and some more when files get their names. This runs beside the job, so
//! whoever has the job can do something else meanwhile. What comes for the job itself has to wait, see
//! `TransferJob::has_room`.

use super::receive::{Group, Saved};
use std::{
    future::Future,
    io,
    pin::Pin,
    sync::{atomic::{AtomicBool, Ordering}, Arc},
    task::{Context, Poll},
    time::{Duration, Instant},
};
use tokio::task::{JoinError, JoinHandle};

#[derive(Debug)]
pub(super) enum Done {
    /// These files have their names, and it took so long.
    Files(Vec<Saved>, Duration),
    /// A piece of the current file.
    Piece(io::Result<()>),
}

#[derive(Debug)]
pub(super) struct Saving {
    /// The number and the name of the first file that gets its name.
    first: Option<(i32, String)>,
    task: JoinHandle<Done>,
    /// Whether anybody hears of a file that gets another name because its own is taken.
    keeps_both: Arc<AtomicBool>,
    #[cfg(all(test, target_os = "linux"))]
    pub(super) began: u64,
}

impl Saving {
    pub(super) fn files(group: Group) -> Self {
        let (first, keeps_both) = (group.first(), Arc::new(AtomicBool::new(true)));
        let flag = keeps_both.clone();
        #[cfg(all(test, target_os = "linux"))]
        let began = super::power_cut::now();
        let task = tokio::task::spawn_blocking(move || {
            let started = Instant::now();
            Done::Files(group.save(&flag), started.elapsed())
        });
        Self {
            first,
            task,
            keeps_both,
            #[cfg(all(test, target_os = "linux"))]
            began,
        }
    }

    pub(super) fn piece(write_on: impl FnOnce() -> io::Result<()> + Send + 'static) -> Self {
        #[cfg(all(test, target_os = "linux"))]
        let began = super::power_cut::now();
        Self {
            first: None,
            task: tokio::task::spawn_blocking(move || Done::Piece(write_on())),
            keeps_both: Arc::default(),
            #[cfg(all(test, target_os = "linux"))]
            began,
        }
    }

    pub(super) fn first(&self) -> Option<&(i32, String)> { self.first.as_ref() }

    pub(super) fn poll(&mut self, context: &mut Context) -> Poll<Result<Done, JoinError>> {
        Pin::new(&mut self.task).poll(context)
    }
}

impl Drop for Saving {
    fn drop(&mut self) {
        // The connection is lost or the job was cancelled. The files are still saved, see `Group`.
        self.keeps_both.store(false, Ordering::Relaxed);
    }
}
