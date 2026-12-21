//! What one file-clipboard connection may ask of this computer, and what it may answer.
//!
//! Every connection's route owns one exchange, so all of it ends with the route. A peer reads only
//! files this computer announced to that connection, and answers only what this computer asked of
//! that connection. A message outside those two rules has no effect.

use crate::{ClipboardFile, CliprdrError};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

#[cfg(feature = "unix-file-copy-paste")]
use crate::platform::unix::serv_files::SharedFileList;

pub(crate) const FILE_GROUP_DESCRIPTOR_FORMAT: &str = "FileGroupDescriptorW";
pub(crate) const FILE_CONTENTS_FORMAT: &str = "FileContents";

const RESPONSE_OK: i32 = 1;
const FILE_CONTENTS_SIZE: i32 = 1;
const FILE_CONTENTS_SIZE_BYTES: usize = std::mem::size_of::<u64>();

/// The longest any local paste waits for its answer.
const RESPONSE_DEADLINE: Duration = Duration::from_secs(30);
/// Local pastes read one block at a time, so more than this only accumulates after timeouts.
const MAX_OUTSTANDING_REQUESTS: usize = 64;

struct Announcement {
    descriptor_format_id: i32,
    #[cfg(feature = "unix-file-copy-paste")]
    files: SharedFileList,
}

struct ContentsRequest {
    stream_id: i32,
    max_bytes: usize,
    exact: bool,
    deadline: Instant,
}

#[derive(Default)]
pub(crate) struct FileClipboardExchange {
    /// The files this connection was last told about.
    announced: Option<Announcement>,
    /// The announced list the peer fetched. Content requests carry only an index into it, so it
    /// outlives a newer announcement until the peer fetches that one.
    #[cfg(feature = "unix-file-copy-paste")]
    fetched: Option<SharedFileList>,
    #[cfg(not(feature = "unix-file-copy-paste"))]
    fetched: bool,
    list_requests: VecDeque<Instant>,
    contents_requests: VecDeque<ContentsRequest>,
}

pub(crate) fn descriptor_format_id(format_list: &[(i32, String)]) -> Option<i32> {
    format_list
        .iter()
        .find(|(_, name)| name == FILE_GROUP_DESCRIPTOR_FORMAT)
        .map(|(id, _)| *id)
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
    #[cfg(feature = "unix-file-copy-paste")]
    pub(crate) fn announce(&mut self, descriptor_format_id: i32, files: SharedFileList) {
        self.announced = Some(Announcement {
            descriptor_format_id,
            files,
        });
    }

    /// The local clipboard moved on and this connection was not told, so what it was told before
    /// no longer describes anything it may read.
    pub(crate) fn retire_announcement(&mut self) {
        self.announced = None;
        self.fetched = Default::default();
    }

    /// Ends the exchange while its connection continues. Returns whether a local paste was waiting.
    pub(crate) fn retire(&mut self) -> bool {
        let now = Instant::now();
        let waiting = self.list_requests.iter().any(|deadline| *deadline > now)
            || self
                .contents_requests
                .iter()
                .any(|request| request.deadline > now);
        *self = Self::default();
        waiting
    }

    /// Records what this computer is about to send, before the peer can answer it.
    pub(crate) fn record_local(&mut self, message: &ClipboardFile) {
        match message {
            // Unix announcements carry the files themselves and go through `announce`.
            #[cfg(not(feature = "unix-file-copy-paste"))]
            ClipboardFile::FormatList { format_list } => {
                self.announced =
                    descriptor_format_id(format_list).map(|descriptor_format_id| Announcement {
                        descriptor_format_id,
                    });
            }
            ClipboardFile::FormatDataRequest { .. } => {
                push_bounded(&mut self.list_requests, Instant::now() + RESPONSE_DEADLINE);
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
                        deadline: Instant::now() + RESPONSE_DEADLINE,
                    },
                );
            }
            _ => {}
        }
    }

    /// Admits one message from the peer, consuming the request it answers.
    pub(crate) fn admit(&mut self, message: &ClipboardFile) -> Result<(), CliprdrError> {
        match message {
            ClipboardFile::MonitorReady
            | ClipboardFile::FormatList { .. }
            | ClipboardFile::FormatListResponse { .. }
            | ClipboardFile::TryEmpty => Ok(()),
            ClipboardFile::FormatDataRequest {
                requested_format_id,
            } => {
                let announced = self
                    .announced
                    .as_ref()
                    .filter(|announced| announced.descriptor_format_id == *requested_format_id)
                    .ok_or_else(|| refused("no such file list was announced to this connection"))?;
                #[cfg(feature = "unix-file-copy-paste")]
                {
                    self.fetched = Some(announced.files.clone());
                }
                #[cfg(not(feature = "unix-file-copy-paste"))]
                {
                    let _ = announced;
                    self.fetched = true;
                }
                Ok(())
            }
            ClipboardFile::FileContentsRequest { .. } => {
                #[cfg(feature = "unix-file-copy-paste")]
                let fetched = self.fetched.is_some();
                #[cfg(not(feature = "unix-file-copy-paste"))]
                let fetched = self.fetched;
                if fetched {
                    Ok(())
                } else {
                    Err(refused(
                        "this connection has not fetched an announced file list",
                    ))
                }
            }
            ClipboardFile::FormatDataResponse { .. } => {
                let now = Instant::now();
                self.list_requests.retain(|deadline| *deadline > now);
                self.list_requests
                    .pop_front()
                    .map(drop)
                    .ok_or_else(|| refused("no file list was requested from this connection"))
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
                if *msg_flags == RESPONSE_OK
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
    pub(crate) fn fetched_files(&self) -> Option<SharedFileList> {
        self.fetched.clone()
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

        for (length, admitted) in [(1, false), (8, true), (9, false)] {
            exchange.record_local(&contents_request(2, FILE_CONTENTS_SIZE, 8));
            assert_eq!(exchange.admit(&contents(2, length)).is_ok(), admitted);
        }
        exchange.record_local(&contents_request(3, 2, 4));
        assert!(exchange
            .admit(&ClipboardFile::FileContentsResponse {
                msg_flags: 2,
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
}
