//! What a session that carries files has to tell its connection manager.
//!
//! The manager takes one message after the other. While it saves files it takes none, and a slow drive needs minutes for
//! what the network brings in seconds. The session does not wait for it: it still answers its viewer, survives an outage,
//! and hears when the viewer cancels.

use crate::ipc::{CmFileListPiece, CmReceiveFile, Data, FS};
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
    /// Each with about what it needs in memory.
    waiting: VecDeque<(Data, usize)>,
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

/// Everything in it that a viewer can make long.
fn content(fs: &FS) -> usize {
    let list = |files: &[CmReceiveFile], piece: &Option<CmFileListPiece>| {
        let files: usize = files.iter().map(|file| std::mem::size_of_val(file) + file.name.len()).sum();
        let piece = piece.as_ref().map_or(0, |piece| {
            let names = piece.windows_names.iter().flat_map(|names| names.names.iter().chain(&names.stored));
            let changed = piece.windows_names.iter().flat_map(|names| &names.changed_names).chain(&piece.changed_names);
            let texts = piece.empty_dirs.iter().chain(names).chain(changed.flat_map(|(_, name, stored)| [name, stored]));
            texts.map(|text| std::mem::size_of_val(text) + text.len()).sum()
        });
        files + piece
    };
    match fs {
        FS::WriteBlock { data, .. } | FS::WriteBundle { data, .. } => data.len(),
        FS::NewWrite { path, files, piece, .. } => path.len() + list(files, piece),
        FS::WriteList { files, piece, .. } => list(files, piece),
        FS::ReadEmptyDirs { dir: path, .. }
        | FS::ReadDir { dir: path, .. }
        | FS::RemoveDir { path, .. }
        | FS::RemoveFile { path, .. }
        | FS::CreateDir { path, .. }
        | FS::ReadAllFiles { path, .. }
        | FS::WriteError { err: path, .. }
        | FS::SkipWrite { reason: path, .. } => path.len(),
        FS::ReadFile { path, pieces, .. } => {
            path.len() + pieces.as_ref().map_or(0, |pieces| pieces.start_at.len())
        }
        FS::Rename { path, new_name, .. } => path.len() + new_name.len(),
        FS::WriteAhead { files, .. } => files.len() * std::mem::size_of::<(i32, u64, u64)>(),
        FS::ReadAheadAnswers { files, answers, .. } => (files.len() + answers.len()) * std::mem::size_of::<i32>(),
        FS::WriteTick
        | FS::CancelWrite { .. }
        | FS::WriteDone { .. }
        | FS::CheckDigest { .. }
        | FS::SendConfirm { .. }
        | FS::CancelRead { .. }
        | FS::ReadTaken { .. }
        | FS::SendConfirmForRead { .. } => 0,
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
        let bytes = cost(&data);
        self.bytes += bytes;
        self.waiting.push_back((data, bytes));
    }

    /// Waits until the manager takes a message, and gives it the first one. Returns false if there is no manager any more.
    /// It can be cancelled at any time.
    pub(super) async fn pass_on(&mut self, manager: &Sender<Data>) -> bool {
        let Ok(place) = manager.reserve().await else {
            return false;
        };
        if let Some((data, bytes)) = self.waiting.pop_front() {
            self.bytes -= bytes;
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
        self.waiting.retain(|(data, _)| !is_of_job(data, id, generation));
        self.bytes = self.waiting.iter().map(|(_, bytes)| bytes).sum();
    }
}

#[cfg(test)]
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod tests {
    use super::*;
    use hbb_common::tokio;

    fn block(id: i32, generation: u64, file_num: i32) -> Data {
        let fs = FS::WriteBlock { id, file_num, conn_id: 1, data: vec![0; 1 << 20].into(), compressed: false, generation };
        Data::AuthorizedFS { cm_auth_token: String::new(), fs }
    }

    fn cancel(id: i32, generation: u64) -> Data {
        Data::AuthorizedFS { cm_auth_token: String::new(), fs: FS::CancelWrite { id, conn_id: 1, generation } }
    }

    #[tokio::test]
    async fn a_cancelled_job_makes_room_and_the_others_keep_their_order() {
        let mut outbox = CmOutbox::default();
        let mut blocks = 0;
        while !outbox.is_full() {
            assert_eq!(outbox.has_enough(), blocks >= 4, "{blocks}");
            outbox.push(block(blocks % 2, 1, blocks));
            blocks += 1;
        }
        // Not without a limit, and more than a viewer has on the way that waits for confirmations.
        assert_eq!(blocks, 14);
        // The same job, begun once more.
        outbox.push(block(0, 2, 100));
        outbox.forget_job(0, 1);
        outbox.push(cancel(0, 1));
        assert!(outbox.has_enough() && !outbox.is_full());

        let (manager, mut taken) = tokio::sync::mpsc::channel(1);
        let mut order = Vec::new();
        while !outbox.is_empty() {
            assert!(outbox.pass_on(&manager).await);
            order.push(match taken.recv().await {
                Some(Data::AuthorizedFS { fs: FS::WriteBlock { file_num, .. }, .. }) => file_num,
                _ => -1,
            });
        }
        assert_eq!(order, [1, 3, 5, 7, 9, 11, 13, 100, -1]);
        assert_eq!(outbox.bytes, 0);

        // Nobody fills the memory with long paths.
        let path = "x".repeat(1 << 20);
        for _ in 0..4 {
            let fs = FS::CreateDir { path: path.clone(), id: 1, request_id: 1 };
            outbox.push(Data::AuthorizedFS { cm_auth_token: String::new(), fs });
        }
        assert!(outbox.has_enough());
        outbox = CmOutbox::default();

        // A message stays until there is a place for it.
        outbox.push(block(0, 2, 7));
        manager.send(cancel(0, 1)).await.unwrap();
        let limit = std::time::Duration::from_millis(20);
        assert!(tokio::time::timeout(limit, outbox.pass_on(&manager)).await.is_err());
        assert!(!outbox.is_empty());
        drop(taken);
        assert!(!outbox.pass_on(&manager).await);
    }
}
