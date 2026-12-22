//! What a session that carries files has to tell its connection manager.
//!
//! The manager takes one message after the other. While it saves files it takes none, and a slow drive needs minutes for
//! what the network brings in seconds. The session does not wait for it: it still answers its viewer, survives an outage,
//! and hears when the viewer cancels.

use crate::ipc::{Data, FS};
use hbb_common::{tcp::moving, tokio::sync::mpsc::Sender};
use std::collections::VecDeque;

/// With more than this, the viewer does not learn any more what has arrived. Then it sends no further files, but still
/// what cannot wait.
const ENOUGH: usize = if cfg!(any(target_os = "android", target_os = "ios")) { 1 << 20 } else { 4 << 20 };
/// A viewer that waits for confirmations does not come to this. An older one does, and is not read any more until the
/// manager has taken something.
const MOST: usize = ENOUGH + moving::MOST_UNCONFIRMED + (2 << 20);

#[derive(Default)]
pub(super) struct CmOutbox {
    waiting: VecDeque<Data>,
    bytes: usize,
}

/// About what a message needs in memory.
fn cost(data: &Data) -> usize {
    let content = match data {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        Data::AuthorizedFS { fs, .. } => content(fs),
        #[cfg(any(target_os = "android", target_os = "ios"))]
        Data::FS(fs) => content(fs),
        Data::ChatMessage { text } => text.len(),
        Data::FileTransferLog((_, log)) => log.len(),
        _ => 0,
    };
    content + 1024
}

fn content(fs: &FS) -> usize {
    match fs {
        FS::WriteBlock { data, .. } | FS::WriteBundle { data, .. } => data.len(),
        FS::NewWrite { files, .. } | FS::WriteList { files, .. } => {
            files.iter().map(|file| std::mem::size_of_val(file) + file.name.len()).sum()
        }
        _ => 0,
    }
}

/// Whether it is about a file of this write job.
fn is_of_job(data: &Data, job: i32, job_generation: u64) -> bool {
    let fs = match data {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        Data::AuthorizedFS { fs, .. } => fs,
        #[cfg(any(target_os = "android", target_os = "ios"))]
        Data::FS(fs) => fs,
        _ => return false,
    };
    match fs {
        FS::WriteBlock { id, generation, .. }
        | FS::WriteBundle { id, generation, .. }
        | FS::WriteAhead { id, generation, .. }
        | FS::WriteList { id, generation, .. }
        | FS::WriteDone { id, generation, .. }
        | FS::SkipWrite { id, generation, .. }
        | FS::CheckDigest { id, generation, .. } => (*id, *generation) == (job, job_generation),
        _ => false,
    }
}

impl CmOutbox {
    pub(super) fn push(&mut self, data: Data) {
        self.bytes += cost(&data);
        self.waiting.push_back(data);
    }

    /// Waits until the manager takes a message, and gives it the first one. Returns false if there is no manager any more.
    /// It can be cancelled at any time.
    pub(super) async fn pass_on(&mut self, manager: &Sender<Data>) -> bool {
        let Ok(place) = manager.reserve().await else {
            return false;
        };
        if let Some(data) = self.waiting.pop_front() {
            self.bytes -= cost(&data);
            place.send(data);
        }
        true
    }

    pub(super) fn is_empty(&self) -> bool {
        self.waiting.is_empty()
    }

    pub(super) fn has_enough(&self) -> bool {
        self.bytes >= ENOUGH
    }

    pub(super) fn is_full(&self) -> bool {
        self.bytes >= MOST
    }

    /// Nobody wants the files of this job any more. The manager gets its cancellation instead.
    pub(super) fn forget_job(&mut self, id: i32, generation: u64) {
        self.waiting.retain(|data| !is_of_job(data, id, generation));
        self.bytes = self.waiting.iter().map(cost).sum();
    }
}
