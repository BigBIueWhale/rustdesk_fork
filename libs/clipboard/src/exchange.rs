//! What one file-clipboard connection may ask of this computer, and what it may answer.
//!
//! Every connection's route owns one exchange, so all of it ends with the route. A peer reads only
//! files this computer announced to that connection, and answers only what this computer asked of
//! that connection. A message outside those two rules has no effect.

use crate::{ClipboardFile, CliprdrError};
use crate::RESPONSE_FAIL;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

/// The files behind an announcement. On Windows the C code holds them, one list per connection.
#[cfg(feature = "unix-file-copy-paste")]
pub(crate) type AnnouncedFiles = crate::platform::unix::serv_files::SharedFileList;
#[cfg(not(feature = "unix-file-copy-paste"))]
pub(crate) type AnnouncedFiles = ();

pub(crate) const FILE_GROUP_DESCRIPTOR_FORMAT: &str = "FileGroupDescriptorW";
pub(crate) const FILE_CONTENTS_FORMAT: &str = "FileContents";
/// The list of the descriptors, and after it the paths that have no room in them. Only RustDesk knows it: whoever
/// has copied something offers it beside the usual list, and Linux and macOS ask for it. The Explorer of Windows
/// cannot paste such paths.
pub(crate) const LONG_PATHS_FORMAT: &str = "RustDeskFilePaths";
/// Windows gives no format an ID of more than 16 bits.
pub(crate) const LONG_PATHS_FORMAT_ID: i32 = 0x1_5244;

const RESPONSE_OK: i32 = 1;
const FILE_CONTENTS_SIZE: i32 = 1;
const FILE_CONTENTS_SIZE_BYTES: usize = std::mem::size_of::<u64>();

/// Whoever asks for the list of the same copy again gets the same one while the last question or piece is not older than this:
/// a paste may go on, a tool may have asked in between, or an answer may come late. After that the copied folders are looked into
/// anew, because the clipboard holds only where they are.
pub(crate) const SAME_LIST_FOR: Duration = Duration::from_secs(120);

/// The longest any local paste waits for its answer.
const RESPONSE_DEADLINE: Duration = Duration::from_secs(30);
/// An answer that comes in pieces may take longer, but not for ever: it holds up the program that pastes, and what waits behind it.
const LONGEST_ANSWER: Duration = Duration::from_secs(600);
/// How long the late answer to an abandoned file list request is still expected.
const LATE_ANSWER_WINDOW: Duration = Duration::from_secs(30);
/// Local pastes read one block at a time, so more than this only accumulates after timeouts.
const MAX_OUTSTANDING_REQUESTS: usize = 64;

struct Announcement {
    descriptor_format_id: i32,
    files: AnnouncedFiles,
}

struct ListRequest {
    asked: Instant,
    deadline: Instant,
    /// Which of the peer's announcements it asks for.
    announcement: u64,
}

struct ContentsRequest {
    stream_id: i32,
    max_bytes: usize,
    exact: bool,
    asked: Instant,
    deadline: Instant,
}

#[derive(Default)]
pub(crate) struct FileClipboardExchange {
    /// The files this connection was last told about.
    announced: Option<Announcement>,
    /// The announced list this connection was last sent. Content requests carry only an index into
    /// it, so it outlives a newer announcement until the peer asks for that one.
    served: Option<AnnouncedFiles>,
    /// In the order sent. A list answer carries no identity, but answers come in order, so an
    /// abandoned request stays here for a while to take its own late answer.
    list_requests: VecDeque<ListRequest>,
    /// Counts what the peer announced.
    peer_announcements: u64,
    /// An abandoned request took an answer while a live one was waiting. A peer may never answer a
    /// request, so if the live one then runs out too, the answer was most likely its own.
    list_answer_in_doubt: bool,
    contents_requests: VecDeque<ContentsRequest>,
}

pub(crate) fn descriptor_format_id(format_list: &[(i32, String)]) -> Option<i32> {
    format_list
        .iter()
        .find(|(_, name)| name == FILE_GROUP_DESCRIPTOR_FORMAT)
        .map(|(id, _)| *id)
}

pub fn long_paths_format() -> (i32, String) { (LONG_PATHS_FORMAT_ID, LONG_PATHS_FORMAT.to_owned()) }

/// Which list to ask for, if the paste here can have paths of any length.
pub fn best_list_format_id(format_list: &[(i32, String)]) -> Option<i32> {
    let has_long_paths = format_list.contains(&long_paths_format());
    descriptor_format_id(format_list).map(|usual| if has_long_paths { LONG_PATHS_FORMAT_ID } else { usual })
}

/// What stands after the descriptors: how many paths, and each with the index of its file and its length.
pub(crate) fn write_long_paths<'a>(
    list: &mut Vec<u8>,
    paths: impl ExactSizeIterator<Item = (usize, &'a [u16])> + Clone,
) {
    if paths.len() == 0 { return; }
    // Growing by itself, it would take twice the memory, and the queue to the connection counts that.
    list.reserve_exact(4 + paths.clone().map(|(_, path)| 8 + 2 * path.len()).sum::<usize>());
    list.extend((paths.len() as u32).to_le_bytes());
    for (index, path) in paths {
        list.extend((index as u32).to_le_bytes());
        list.extend((path.len() as u32).to_le_bytes());
        list.extend(path.iter().flat_map(|unit| unit.to_le_bytes()));
    }
}

fn refused(description: &str) -> CliprdrError {
    CliprdrError::InvalidRequest {
        description: description.to_owned(),
    }
}

fn push_bounded<T>(queue: &mut VecDeque<T>, value: T) {
    if queue.len() == MAX_OUTSTANDING_REQUESTS {
        queue.pop_front();
    }
    queue.push_back(value);
}

impl FileClipboardExchange {
    pub(crate) fn announce(&mut self, descriptor_format_id: i32, files: AnnouncedFiles) {
        self.announced = Some(Announcement {
            descriptor_format_id,
            files,
        });
    }

    /// The format that the C code knows the announced list by.
    #[cfg(target_os = "windows")]
    pub(crate) fn announced_format_id(&self) -> Option<i32> {
        self.announced.as_ref().map(|announced| announced.descriptor_format_id)
    }

    /// The announced list is being sent, so from now on the peer may read the files in it.
    pub(crate) fn serve(&mut self) -> Option<AnnouncedFiles> {
        self.served = self
            .announced
            .as_ref()
            .map(|announced| announced.files.clone());
        self.served.clone()
    }

    #[cfg(feature = "unix-file-copy-paste")]
    pub(crate) fn announced_files(&self) -> Option<AnnouncedFiles> {
        self.announced.as_ref().map(|announced| announced.files.clone())
    }

    /// `former` was made anew, unless something else has been copied since.
    #[cfg(feature = "unix-file-copy-paste")]
    pub(crate) fn renew(&mut self, former: &AnnouncedFiles, files: AnnouncedFiles) {
        if let Some(announced) = self.announced.as_mut().filter(|now| std::sync::Arc::ptr_eq(&now.files, former)) {
            announced.files = files;
        }
    }

    /// The local clipboard moved on to something else than files.
    #[cfg(not(feature = "unix-file-copy-paste"))]
    pub(crate) fn retire_announcement(&mut self) {
        self.announced = None;
        self.served = None;
    }

    /// Ends the exchange while its connection continues. The peer must ask again for what is on the
    /// clipboard. Returns whether a local paste was waiting.
    pub(crate) fn retire(&mut self) -> bool {
        let now = Instant::now();
        let waiting = self.list_request_is_live(now)
            || self
                .contents_requests
                .iter()
                .any(|request| request.deadline > now);
        self.served = None;
        for request in &mut self.list_requests {
            request.deadline = now.min(request.deadline);
        }
        // A request cut short here says nothing about whose answer was taken.
        self.list_answer_in_doubt = false;
        self.contents_requests.clear();
        waiting
    }

    /// A recorded list request is being dropped instead of sent, so nothing will answer it. The
    /// entries differ only in their deadlines, so the newest can stand for it.
    pub(crate) fn forget_unsent_list_request(&mut self) {
        self.list_requests.pop_back();
    }

    fn list_request_is_live(&self, now: Instant) -> bool {
        self.list_requests
            .iter()
            .any(|request| request.deadline > now)
    }

    /// Drops the list requests that no answer is expected for any more.
    fn expire_list_requests(&mut self, now: Instant) {
        self.list_requests
            .retain(|request| request.deadline + LATE_ANSWER_WINDOW > now);
        if self.list_answer_in_doubt && !self.list_request_is_live(now) {
            self.list_requests.clear();
            self.list_answer_in_doubt = false;
        }
    }

    /// Records what this computer is about to send, before the peer can answer it.
    pub(crate) fn record_local(&mut self, message: &ClipboardFile) {
        match message {
            // Unix announcements carry the files themselves and go through `announce`.
            #[cfg(not(feature = "unix-file-copy-paste"))]
            ClipboardFile::FormatList { format_list } => match descriptor_format_id(format_list) {
                Some(descriptor_format_id) => self.announce(descriptor_format_id, ()),
                None => self.retire_announcement(),
            },
            // The C code answers through here, and with success only once its list is complete. Others say themselves which list
            // they send.
            #[cfg(not(feature = "unix-file-copy-paste"))]
            ClipboardFile::FormatDataResponse {
                msg_flags: RESPONSE_OK,
                ..
            } => {
                self.serve();
            }
            ClipboardFile::FormatDataRequest { .. } => {
                let now = Instant::now();
                self.expire_list_requests(now);
                push_bounded(
                    &mut self.list_requests,
                    ListRequest {
                        asked: now,
                        deadline: now + RESPONSE_DEADLINE,
                        announcement: self.peer_announcements,
                    },
                );
            }
            ClipboardFile::FileContentsRequest {
                stream_id,
                dw_flags,
                cb_requested,
                ..
            } => {
                let exact = *dw_flags == FILE_CONTENTS_SIZE;
                push_bounded(
                    &mut self.contents_requests,
                    ContentsRequest {
                        stream_id: *stream_id,
                        max_bytes: if exact {
                            FILE_CONTENTS_SIZE_BYTES
                        } else {
                            usize::try_from(*cb_requested).unwrap_or(0)
                        },
                        exact,
                        asked: Instant::now(),
                        deadline: Instant::now() + RESPONSE_DEADLINE,
                    },
                );
            }
            _ => {}
        }
    }

    /// A piece of an answer has come, so nobody has to give up waiting for it. A large one takes longer than the deadline on a slow
    /// line.
    pub(crate) fn answer_is_coming(&mut self) { self.answer_comes_at(Instant::now()) }

    fn answer_comes_at(&mut self, now: Instant) {
        let requests = self.contents_requests.iter_mut().map(|request| (request.asked, &mut request.deadline))
            .chain(self.list_requests.iter_mut().map(|request| (request.asked, &mut request.deadline)));
        for (asked, deadline) in requests.filter(|(_, deadline)| **deadline > now) {
            *deadline = (now + RESPONSE_DEADLINE).min(asked + LONGEST_ANSWER).max(*deadline);
        }
    }

    /// Admits one message from the peer, consuming the request it answers.
    pub(crate) fn admit(&mut self, message: &ClipboardFile) -> Result<(), CliprdrError> {
        match message {
            ClipboardFile::FormatList { .. } => {
                self.peer_announcements += 1;
                Ok(())
            }
            ClipboardFile::MonitorReady
            | ClipboardFile::FormatListResponse { .. }
            | ClipboardFile::TryEmpty => Ok(()),
            ClipboardFile::FormatDataRequest {
                requested_format_id,
            } => {
                // Whatever this fetch returns replaces the previous list, even if it fails.
                self.served = None;
                self.announced
                    .as_ref()
                    .filter(|announced| {
                        [announced.descriptor_format_id, LONG_PATHS_FORMAT_ID].contains(requested_format_id)
                    })
                    .map(|_| ())
                    .ok_or_else(|| refused("no such file list was announced to this connection"))
            }
            ClipboardFile::FileContentsRequest { .. } => self
                .served
                .as_ref()
                .map(|_| ())
                .ok_or_else(|| refused("this connection was not sent an announced file list")),
            ClipboardFile::FormatDataResponse { .. } => {
                let now = Instant::now();
                self.expire_list_requests(now);
                let Some(answered) = self.list_requests.pop_front() else {
                    return Err(refused("no file list was requested from this connection"));
                };
                let mut is_wanted = answered.deadline > now;
                if !is_wanted {
                    // The user pasted the same files again, so this is the list for that paste too.
                    // The answer to the second request is then the one that nobody waits for.
                    if let Some(repeated) = self.list_requests.iter_mut().find(|request| {
                        request.deadline > now && request.announcement == answered.announcement
                    }) {
                        repeated.deadline = now;
                        is_wanted = true;
                    }
                }
                self.list_answer_in_doubt = !is_wanted && self.list_request_is_live(now);
                if is_wanted {
                    Ok(())
                } else {
                    Err(refused("the file list answers an abandoned request"))
                }
            }
            ClipboardFile::FileContentsResponse {
                msg_flags,
                stream_id,
                requested_data,
            } => {
                let now = Instant::now();
                self.contents_requests
                    .retain(|request| request.deadline > now);
                let request = self
                    .contents_requests
                    .iter()
                    .position(|request| request.stream_id == *stream_id)
                    .and_then(|index| self.contents_requests.remove(index))
                    .ok_or_else(|| refused("no such file contents were requested"))?;
                let length = requested_data.len();
                // The native side reads only the low half of the flags, so nothing but an exact
                // failure is exempt.
                if *msg_flags != RESPONSE_FAIL
                    && (length > request.max_bytes
                        || (request.exact && length != request.max_bytes))
                {
                    return Err(refused("the file contents do not match the requested size"));
                }
                Ok(())
            }
            ClipboardFile::NotifyCallback { .. } | ClipboardFile::Files { .. } => {
                Err(refused("local file-clipboard message received from a peer"))
            }
        }
    }

    #[cfg(feature = "unix-file-copy-paste")]
    pub(crate) fn served_files(&self) -> Option<AnnouncedFiles> {
        self.served.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contents_request(stream_id: i32, dw_flags: i32, cb_requested: i32) -> ClipboardFile {
        ClipboardFile::FileContentsRequest {
            stream_id,
            list_index: 0,
            dw_flags,
            n_position_low: 0,
            n_position_high: 0,
            cb_requested,
            have_clip_data_id: false,
            clip_data_id: 0,
        }
    }

    fn contents(stream_id: i32, length: usize) -> ClipboardFile {
        ClipboardFile::FileContentsResponse {
            msg_flags: RESPONSE_OK,
            stream_id,
            requested_data: vec![0; length],
        }
    }

    const LIST: ClipboardFile = ClipboardFile::FormatDataResponse {
        msg_flags: RESPONSE_OK,
        format_data: Vec::new(),
    };

    #[test]
    fn unsolicited_answers_are_refused_and_each_request_admits_one() {
        let mut exchange = FileClipboardExchange::default();
        assert!(exchange.admit(&LIST).is_err());
        assert!(exchange.admit(&contents(5, 1)).is_err());

        exchange.record_local(&ClipboardFile::FormatDataRequest {
            requested_format_id: 1,
        });
        assert!(exchange.admit(&LIST).is_ok());
        assert!(exchange.admit(&LIST).is_err());

        exchange.record_local(&contents_request(5, 2, 4));
        assert!(exchange.admit(&contents(6, 4)).is_err());
        assert!(exchange.admit(&contents(5, 4)).is_ok());
        assert!(exchange.admit(&contents(5, 4)).is_err());
    }

    #[test]
    fn contents_must_fit_the_request_they_answer() {
        let mut exchange = FileClipboardExchange::default();
        exchange.record_local(&contents_request(1, 2, 4));
        assert!(exchange.admit(&contents(1, 5)).is_err());
        assert!(
            exchange.admit(&contents(1, 4)).is_err(),
            "a refused answer is spent"
        );

        // 0x10001 is success to the native side, which keeps the low 16 bits.
        for msg_flags in [0, RESPONSE_OK, 0x10001, 0x10002, -1] {
            exchange.record_local(&contents_request(4, 2, 4));
            assert!(
                exchange
                    .admit(&ClipboardFile::FileContentsResponse {
                        msg_flags,
                        stream_id: 4,
                        requested_data: vec![0; 5],
                    })
                    .is_err(),
                "{msg_flags:#x}"
            );
        }

        for (length, admitted) in [(1, false), (8, true), (9, false)] {
            exchange.record_local(&contents_request(2, FILE_CONTENTS_SIZE, 8));
            assert_eq!(exchange.admit(&contents(2, length)).is_ok(), admitted);
        }
        exchange.record_local(&contents_request(3, 2, 4));
        assert!(exchange
            .admit(&ClipboardFile::FileContentsResponse {
                msg_flags: RESPONSE_FAIL,
                stream_id: 3,
                requested_data: Vec::new(),
            })
            .is_ok());
    }

    #[test]
    fn requests_need_an_announcement_to_this_connection() {
        let mut exchange = FileClipboardExchange::default();
        for requested_format_id in [13, 49334] {
            assert!(exchange
                .admit(&ClipboardFile::FormatDataRequest {
                    requested_format_id
                })
                .is_err());
        }
        assert!(exchange.admit(&contents_request(1, 2, 4)).is_err());
    }

    #[test]
    fn retirement_spends_outstanding_requests() {
        let mut exchange = FileClipboardExchange::default();
        assert!(!exchange.retire());
        exchange.record_local(&contents_request(1, 2, 4));
        assert!(exchange.retire());
        assert!(exchange.admit(&contents(1, 4)).is_err());
    }

    const REQUEST: ClipboardFile = ClipboardFile::FormatDataRequest {
        requested_format_id: 1,
    };

    #[test]
    fn a_late_list_is_not_taken_for_the_next_one() {
        let mut exchange = FileClipboardExchange::default();
        exchange.record_local(&REQUEST);
        assert!(exchange.retire(), "the first paste was waiting");
        request_newer(&mut exchange);
        assert!(exchange.admit(&LIST).is_err(), "it answers the first paste");
        assert!(exchange.admit(&LIST).is_ok());

        // A request that is never answered is forgotten after a while.
        exchange.record_local(&REQUEST);
        exchange.list_requests[0].deadline = Instant::now() - LATE_ANSWER_WINDOW;
        exchange.record_local(&REQUEST);
        assert!(exchange.admit(&LIST).is_ok());

        // Until then it takes the answer to the second paste, but not the one to the third.
        exchange.record_local(&REQUEST);
        run_out(&mut exchange);
        request_newer(&mut exchange);
        assert!(exchange.admit(&LIST).is_err(), "it may be a late answer");
        run_out(&mut exchange);
        request_newer(&mut exchange);
        assert!(exchange.admit(&LIST).is_ok());
        assert!(exchange.admit(&LIST).is_err());

        // A peer that is only slow answers both, and neither answer is the third paste's.
        exchange.record_local(&REQUEST);
        run_out(&mut exchange);
        request_newer(&mut exchange);
        assert!(exchange.admit(&LIST).is_err());
        run_out(&mut exchange);
        assert!(exchange.admit(&LIST).is_err());
        exchange.record_local(&REQUEST);
        assert!(exchange.admit(&LIST).is_ok());

        // A second paste that was cut short is no sign that the first will stay unanswered.
        exchange.record_local(&REQUEST);
        exchange.retire();
        request_newer(&mut exchange);
        assert!(exchange.admit(&LIST).is_err());
        exchange.retire();
        request_newer(&mut exchange);
        assert!(
            exchange.admit(&LIST).is_err(),
            "it answers the second paste"
        );
        assert!(exchange.admit(&LIST).is_ok());

        // A request that was never sent takes no answer.
        exchange.record_local(&REQUEST);
        assert!(exchange.retire());
        exchange.forget_unsent_list_request();
        request_newer(&mut exchange);
        assert!(exchange.admit(&LIST).is_ok());

        // The same files pasted again: the late answer to the first request serves the second paste.
        exchange.record_local(&REQUEST);
        run_out(&mut exchange);
        exchange.record_local(&REQUEST);
        assert!(exchange.admit(&LIST).is_ok());
        assert!(exchange.admit(&LIST).is_err(), "nothing waits for it");

        // If the first request is never answered, that costs none of the later pastes.
        exchange.record_local(&REQUEST);
        run_out(&mut exchange);
        for _ in 0..3 {
            exchange.record_local(&REQUEST);
            assert!(exchange.admit(&LIST).is_ok());
        }
    }

    /// Every outstanding list request reaches its deadline.
    fn run_out(exchange: &mut FileClipboardExchange) {
        let now = Instant::now();
        for request in &mut exchange.list_requests {
            request.deadline = now.min(request.deadline);
        }
    }

    /// The peer copied something else, and then the user pastes that.
    fn request_newer(exchange: &mut FileClipboardExchange) {
        let list = ClipboardFile::FormatList {
            format_list: Vec::new(),
        };
        exchange.admit(&list).unwrap();
        exchange.record_local(&REQUEST);
    }

    #[cfg(feature = "unix-file-copy-paste")]
    fn copy_files(exchange: &mut FileClipboardExchange) {
        let file = std::env::current_exe().unwrap();
        let files = [file.to_string_lossy().into_owned()];
        exchange.announce(
            1,
            crate::platform::unix::serv_files::list_local_files(&files).unwrap(),
        );
    }

    #[cfg(not(feature = "unix-file-copy-paste"))]
    fn copy_files(exchange: &mut FileClipboardExchange) {
        exchange.record_local(&ClipboardFile::FormatList {
            format_list: vec![(1, FILE_GROUP_DESCRIPTOR_FORMAT.to_owned())],
        });
    }

    /// The C code of Windows answers for itself, and the others say which list it is.
    fn send_list(exchange: &mut FileClipboardExchange) {
        exchange.record_local(&LIST);
        #[cfg(feature = "unix-file-copy-paste")]
        exchange.serve();
    }

    /// The Windows order: a request can be admitted and then fail in the C code, so only the list
    /// that goes out makes its files readable.
    #[test]
    fn contents_need_a_list_that_was_really_sent() {
        let mut exchange = FileClipboardExchange::default();
        let read = contents_request(1, 2, 4);
        copy_files(&mut exchange);
        assert!(exchange.admit(&REQUEST).is_ok());
        assert!(exchange.admit(&read).is_err(), "nothing was sent yet");
        send_list(&mut exchange);
        assert!(exchange.admit(&read).is_ok());

        exchange.retire();
        assert!(exchange.admit(&read).is_err());
        copy_files(&mut exchange);
        assert!(exchange.admit(&REQUEST).is_ok());
        exchange.record_local(&ClipboardFile::FormatDataResponse {
            msg_flags: RESPONSE_FAIL,
            format_data: Vec::new(),
        });
        assert!(exchange.admit(&read).is_err());

        send_list(&mut exchange);
        assert!(exchange.admit(&read).is_ok());
        assert!(exchange.admit(&REQUEST).is_ok());
        assert!(
            exchange.admit(&read).is_err(),
            "a new fetch replaces the old list"
        );
    }

    #[test]
    fn outstanding_requests_are_bounded_and_keep_the_newest() {
        let mut exchange = FileClipboardExchange::default();
        for stream_id in 0..=MAX_OUTSTANDING_REQUESTS as i32 {
            exchange.record_local(&contents_request(stream_id, 2, 1));
        }
        assert_eq!(exchange.contents_requests.len(), MAX_OUTSTANDING_REQUESTS);
        assert!(exchange.admit(&contents(0, 1)).is_err());
        assert!(exchange
            .admit(&contents(MAX_OUTSTANDING_REQUESTS as i32, 1))
            .is_ok());
    }

    #[test]
    fn local_only_messages_are_never_admitted_from_a_peer() {
        let mut exchange = FileClipboardExchange::default();
        assert!(exchange
            .admit(&ClipboardFile::Files { files: Vec::new() })
            .is_err());
        assert!(exchange
            .admit(&ClipboardFile::NotifyCallback {
                r#type: String::new(),
                title: String::new(),
                text: String::new(),
            })
            .is_err());
    }
    #[test]
    fn an_answer_that_comes_in_pieces_may_take_longer() {
        let mut exchange = FileClipboardExchange::default();
        for stream_id in [1, 2] {
            exchange.record_local(&contents_request(stream_id, 2, 100));
        }
        exchange.record_local(&ClipboardFile::FormatDataRequest { requested_format_id: 1 });
        let now = Instant::now();
        // The first one is over, and the second has a moment left.
        exchange.contents_requests[0].deadline = now;
        exchange.contents_requests[1].deadline = now + Duration::from_secs(1);
        exchange.list_requests[0].deadline = now + Duration::from_secs(1);
        exchange.answer_is_coming();
        assert!(exchange.contents_requests[1].deadline >= now + RESPONSE_DEADLINE);
        assert!(exchange.list_requests[0].deadline >= now + RESPONSE_DEADLINE);
        assert!(exchange.admit(&contents(1, 100)).is_err(), "nobody waits for it any more");
        // A peer that sends a little now and then holds nobody for ever.
        // A computer that has just been started knows no moment ten minutes ago, so this one is later.
        exchange.record_local(&contents_request(3, 2, 100));
        let asked = exchange.contents_requests[1].asked;
        let later = asked + LONGEST_ANSWER - Duration::from_secs(5);
        exchange.contents_requests[1].deadline = later + Duration::from_secs(1);
        exchange.answer_comes_at(later);
        assert_eq!(exchange.contents_requests[1].deadline, asked + LONGEST_ANSWER);
        assert!(exchange.admit(&contents(2, 100)).is_ok());
    }
}
