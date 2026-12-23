//! Messages for downloads whose drive is still at work.
//!
//! A slow drive needs seconds for what the network brings in a moment. This window does not wait for it: it still answers
//! the host, lets the user cancel, and goes on with the other downloads.

use hbb_common::{
    message_proto::{file_response::Union, message, Message},
    tcp::moving,
};
use std::collections::VecDeque;

/// With more than this, the host does not learn any more what has arrived. Then it sends no further files, but still what
/// cannot wait.
const ENOUGH: usize = if cfg!(any(target_os = "android", target_os = "ios")) { 1 << 20 } else { 4 << 20 };
/// A host that waits for confirmations does not come to this. An older one does, and is not read any more until the drive
/// has done something.
const MOST: usize = ENOUGH + moving::MOST_UNCONFIRMED + (2 << 20);

struct Waiting {
    job: i32,
    bytes: usize,
    message: Message,
}

#[derive(Default)]
pub(super) struct FilesIn {
    waiting: VecDeque<Waiting>,
    bytes: usize,
}

/// The transfer that a message is about, and how many files come with it.
fn files_of(message: &Message) -> Option<(i32, usize)> {
    let Some(message::Union::FileResponse(response)) = &message.union else {
        return None;
    };
    match response.union.as_ref()? {
        Union::Bundle(bundle) => Some((bundle.id, bundle.files.len())),
        Union::Block(block) => Some((block.id, 1)),
        Union::Digest(digest) if !digest.is_upload => Some((digest.id, 1)),
        Union::Done(done) => Some((done.id, 1)),
        Union::Error(error) => Some((error.id, 1)),
        Union::Dir(list) => Some((list.id, 1)),
        // The job only looks at these, so they wait for nothing but the messages before them.
        Union::Ahead(ahead) => Some((ahead.id, 0)),
        _ => None,
    }
}

impl FilesIn {
    /// Returns the message if its job can take it now. `has_room` tells that for a job and a number of files.
    pub(super) fn admit(&mut self, message: Message, has_room: impl FnOnce(i32, usize) -> bool) -> Option<Message> {
        let Some((job, files)) = files_of(&message) else {
            return Some(message);
        };
        let is_behind = self.waiting.iter().any(|waiting| waiting.job == job);
        if !is_behind && (files == 0 || has_room(job, files)) {
            return Some(message);
        }
        let bytes = cost(&message);
        self.bytes += bytes;
        self.waiting.push_back(Waiting { job, bytes, message });
        None
    }

    /// The job could not finish with this message, and gets it once more before all others.
    pub(super) fn put_back(&mut self, job: i32, message: Message) {
        let bytes = cost(&message);
        self.bytes += bytes;
        self.waiting.push_front(Waiting { job, bytes, message });
    }

    /// The next message whose job can take it.
    pub(super) fn next(&mut self, mut has_room: impl FnMut(i32, usize) -> bool) -> Option<Message> {
        let mut looked_at = Vec::new();
        let ready = self.waiting.iter().position(|waiting| {
            // The messages of one job keep their order.
            if looked_at.contains(&waiting.job) {
                return false;
            }
            looked_at.push(waiting.job);
            let files = files_of(&waiting.message).map_or(0, |(_, files)| files);
            files == 0 || has_room(waiting.job, files)
        })?;
        let ready = self.waiting.remove(ready)?;
        self.bytes -= ready.bytes;
        Some(ready.message)
    }

    pub(super) fn forget_job(&mut self, job: i32) {
        self.waiting.retain(|waiting| waiting.job != job);
        self.bytes = self.waiting.iter().map(|waiting| waiting.bytes).sum();
    }

    pub(super) fn has_enough(&self) -> bool {
        self.bytes >= ENOUGH
    }

    pub(super) fn is_full(&self) -> bool {
        self.bytes >= MOST
    }
}

fn cost(message: &Message) -> usize {
    use hbb_common::protobuf::Message as _;
    message.compute_size() as usize + 1024
}

#[cfg(test)]
mod tests {
    use super::*;
    use hbb_common::message_proto::{FileResponse, FileTransferAhead, FileTransferBlock, FileTransferDone};

    fn message(union: Union) -> Message {
        let mut message = Message::new();
        message.set_file_response(FileResponse { union: Some(union), ..Default::default() });
        message
    }

    fn block(id: i32, file_num: i32) -> Message {
        message(Union::Block(FileTransferBlock { id, file_num, data: vec![0; 1 << 20].into(), ..Default::default() }))
    }

    /// The job and the file of a block.
    fn shown(message: Option<Message>) -> (i32, i32) {
        match message.map(|mut message| message.take_file_response().union) {
            Some(Some(Union::Block(block))) => (block.id, block.file_num),
            Some(Some(Union::Ahead(ahead))) => (ahead.id, -1),
            Some(Some(Union::Done(done))) => (done.id, -2),
            None => (0, 0),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn only_the_messages_of_a_busy_job_wait_and_they_keep_their_order() {
        let mut files = FilesIn::default();
        let is_free = |job: i32, _: usize| job != 1;
        assert!(files.admit(block(1, 0), is_free).is_none());
        assert_eq!(shown(files.admit(block(2, 0), is_free)), (2, 0));
        // What only looks at files does not wait for the drive, but for what came before.
        let ahead = |id| message(Union::Ahead(FileTransferAhead { id, ..Default::default() }));
        assert!(files.admit(ahead(1), is_free).is_none());
        assert_eq!(shown(files.admit(ahead(3), |_, _| false)), (3, -1));
        assert!(files.admit(block(1, 1), is_free).is_none());
        // Everything else is no concern of this.
        assert!(files.admit(Message::new(), |_, _| false).is_some());
        assert!(files.next(is_free).is_none());
        assert_eq!(shown(files.next(|_, _| true)), (1, 0));
        assert_eq!(shown(files.next(is_free)), (1, -1));
        assert!(files.next(is_free).is_none());
        // Even if the job is free again, nothing overtakes.
        assert!(files.admit(block(1, 2), |_, _| true).is_none());
        let done = message(Union::Done(FileTransferDone { id: 1, ..Default::default() }));
        files.put_back(1, done);
        let order: Vec<_> = std::iter::from_fn(|| files.next(|_, _| true)).map(|message| shown(Some(message))).collect();
        assert_eq!(order, [(1, -2), (1, 1), (1, 2)]);
        assert_eq!(files.bytes, 0);
    }

    #[test]
    fn there_is_a_limit_and_a_cancelled_job_makes_room() {
        let mut files = FilesIn::default();
        let mut blocks = 0;
        while !files.is_full() {
            assert_eq!(files.has_enough(), blocks >= 4, "{blocks}");
            assert!(files.admit(block(blocks % 2, blocks), |_, _| false).is_none());
            blocks += 1;
        }
        assert_eq!(blocks, 14);
        files.forget_job(0);
        assert!(files.has_enough() && !files.is_full());
        assert_eq!(shown(files.next(|_, _| true)), (1, 1));
        files.forget_job(1);
        assert_eq!((files.bytes, files.waiting.len()), (0, 0));
    }
}
