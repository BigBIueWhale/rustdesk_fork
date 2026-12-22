use crate::ipc::{CmVoiceCallEvent, Data, FS};
use hbb_common::tokio::{
    sync::mpsc::Receiver,
    time::{sleep_until, timeout_at, Duration, Instant},
};
use std::collections::VecDeque;

/// More than a person writes to somebody who is not there.
const MOST: usize = 1000;

/// What a session tells its connection manager. Nobody is logged in after a restart, and then there is none
/// for a long time. The session goes on meanwhile, and the manager learns the rest when it comes. Nothing is
/// left out: what cannot be kept has to wait. A manager that takes the place of a lost one begins with the
/// login again.
pub(super) struct CmBacklog {
    receiver: Receiver<Data>,
    waiting: VecDeque<Data>,
    /// What this manager was told about the session.
    login: Option<Data>,
    files_enabled: Option<Data>,
    /// The last call that this manager was told of.
    call: Option<i64>,
}

impl CmBacklog {
    pub(super) fn new(receiver: Receiver<Data>) -> Self {
        Self {
            receiver,
            waiting: VecDeque::new(),
            login: None,
            files_enabled: None,
            call: None,
        }
    }

    /// Whether the session has ended.
    pub(super) fn is_closed(&self) -> bool {
        self.receiver.is_closed()
    }

    /// Waits and takes what comes meanwhile. Returns at once when the session has ended.
    pub(super) async fn sleep(&mut self, seconds: f32) {
        let end = Instant::now() + Duration::from_secs_f32(seconds);
        while !self.is_full() {
            match timeout_at(end, self.receiver.recv()).await {
                Ok(Some(data)) => self.keep(data),
                _ => return,
            }
        }
        sleep_until(end).await;
    }

    pub(super) async fn recv(&mut self) -> Option<Data> {
        loop {
            let data = match self.waiting.pop_front() {
                Some(data) => data,
                None => self.receiver.recv().await?,
            };
            if self.tell(&data) {
                return Some(data);
            }
        }
    }

    /// Notes what the manager is told. It would leave the session if it heard of a call that only the one
    /// before it knew.
    fn tell(&mut self, data: &Data) -> bool {
        match data {
            Data::Login { .. } => self.login = Some(data.clone()),
            Data::ClipboardFileEnabled(_) => self.files_enabled = Some(data.clone()),
            Data::VoiceCallEvent(CmVoiceCallEvent::Incoming { call_id }) => self.call = Some(*call_id),
            Data::VoiceCallEvent(
                CmVoiceCallEvent::Started { call_id } | CmVoiceCallEvent::Closed { call_id, .. },
            ) => return self.call == Some(*call_id),
            _ => {}
        }
        true
    }

    /// The manager is lost, and `undelivered` did not reach it any more. The next one learns who is here.
    pub(super) fn begin_again(&mut self, undelivered: Option<Data>) {
        self.call = None;
        let undelivered = undelivered.filter(|data| {
            !matches!(data, Data::Login { .. } | Data::ClipboardFileEnabled(_)) && !is_for_the_lost_one(data)
        });
        let again = [undelivered, self.files_enabled.take(), self.login.take()];
        again.into_iter().flatten().for_each(|data| self.waiting.push_front(data));
    }

    /// The messages of a file transfer are large, and each of them counts. The first one closes the backlog,
    /// and the others wait at the session.
    fn is_full(&self) -> bool {
        self.waiting.len() >= MOST || self.waiting.back().is_some_and(|last| !is_small(last))
    }

    fn keep(&mut self, data: Data) {
        // The clock of the files that the manager writes. It writes none yet.
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        if matches!(data, Data::AuthorizedFS { fs: FS::WriteTick, .. }) {
            return;
        }
        if is_for_the_lost_one(&data) {
            return;
        }
        self.waiting.retain(|earlier| !is_outdated_by(earlier, &data));
        self.waiting.push_back(data);
    }
}

fn is_small(data: &Data) -> bool {
    match data {
        Data::Login { .. }
        | Data::ClipboardFileEnabled(_)
        | Data::ChatMessage { .. }
        | Data::VoiceCallEvent(_) => true,
        // There is only one of each kind, see below.
        #[cfg(target_os = "windows")]
        Data::ClipboardFile(clip) => waits_for_manager(clip),
        _ => false,
    }
}

/// Whether a manager that comes later can use it: the viewer has copied files, or something else instead. The
/// others are questions and answers about files that only the manager knew that is gone.
#[cfg(any(target_os = "windows", all(test, feature = "unix-file-copy-paste")))]
pub(super) fn waits_for_manager(clip: &clipboard::ClipboardFile) -> bool {
    use clipboard::ClipboardFile::{FormatList, TryEmpty};
    matches!(clip, FormatList { .. } | TryEmpty)
}

fn is_for_the_lost_one(_data: &Data) -> bool {
    #[cfg(target_os = "windows")]
    if let Data::ClipboardFile(clip) = _data {
        return !waits_for_manager(clip);
    }
    false
}

/// Of a state only the last one counts.
fn is_outdated_by(earlier: &Data, later: &Data) -> bool {
    match (earlier, later) {
        (Data::ClipboardFileEnabled(_), Data::ClipboardFileEnabled(_)) => true,
        #[cfg(target_os = "windows")]
        (
            Data::ClipboardFile(clipboard::ClipboardFile::FormatList { .. }),
            Data::ClipboardFile(clipboard::ClipboardFile::FormatList { .. }),
        )
        | (
            Data::ClipboardFile(clipboard::ClipboardFile::TryEmpty),
            Data::ClipboardFile(clipboard::ClipboardFile::TryEmpty),
        ) => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hbb_common::tokio::{self, sync::mpsc};

    fn chat(number: usize) -> Data {
        Data::ChatMessage {
            text: number.to_string(),
        }
    }

    #[tokio::test]
    async fn a_session_without_a_manager_is_not_held_up() {
        const CHATS: usize = 300;
        let (sender, receiver) = mpsc::channel(2);
        let mut backlog = CmBacklog::new(receiver);
        let session = tokio::spawn(async move {
            for number in 0..CHATS {
                sender.send(chat(number)).await.unwrap();
                sender.send(Data::ClipboardFileEnabled(number % 2 == 0)).await.unwrap();
                let tick = Data::AuthorizedFS {
                    cm_auth_token: String::new(),
                    fs: FS::WriteTick,
                };
                sender.send(tick).await.unwrap();
            }
        });
        let start = Instant::now();
        while !session.is_finished() {
            assert!(start.elapsed() < Duration::from_secs(5), "the session is held up");
            backlog.sleep(0.02).await;
        }
        backlog.sleep(0.02).await;

        let (mut chats, mut states) = (Vec::new(), Vec::new());
        while let Some(data) = backlog.recv().await {
            match data {
                Data::ChatMessage { text } => chats.push(text),
                Data::ClipboardFileEnabled(state) => states.push(state),
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(states, [false]);
        assert_eq!(chats, (0..CHATS).map(|number| number.to_string()).collect::<Vec<_>>());
    }

    #[tokio::test]
    async fn no_message_of_a_file_transfer_is_lost() {
        const BLOCKS: i32 = 200;
        let block = |file_num| Data::AuthorizedFS {
            cm_auth_token: String::new(),
            fs: FS::WriteBlock {
                id: 1,
                file_num,
                conn_id: 1,
                data: Default::default(),
                compressed: false,
                generation: 1,
            },
        };
        let (sender, receiver) = mpsc::channel(2);
        let mut backlog = CmBacklog::new(receiver);
        let session = tokio::spawn(async move {
            sender.send(chat(0)).await.unwrap();
            for number in 0..BLOCKS {
                sender.send(block(number)).await.unwrap();
            }
        });
        for _ in 0..5 {
            backlog.sleep(0.02).await;
        }
        assert!(!session.is_finished(), "the blocks have to wait at the session");
        assert_eq!(backlog.waiting.len(), 2);

        assert!(matches!(backlog.recv().await, Some(Data::ChatMessage { .. })));
        for number in 0..BLOCKS {
            match backlog.recv().await {
                Some(Data::AuthorizedFS {
                    fs: FS::WriteBlock { file_num, .. },
                    ..
                }) => assert_eq!(file_num, number),
                other => panic!("{other:?}"),
            }
        }
        assert!(backlog.recv().await.is_none());
    }

    #[tokio::test]
    async fn the_end_of_the_session_ends_the_waiting() {
        let (sender, receiver) = mpsc::channel(2);
        let mut backlog = CmBacklog::new(receiver);
        drop(sender);
        timeout_at(Instant::now() + Duration::from_secs(5), backlog.sleep(60.0)).await.unwrap();
        assert!(backlog.is_closed());
    }

    #[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
    #[test]
    fn only_the_news_of_copied_files_waits_for_a_manager() {
        use clipboard::ClipboardFile::*;
        assert!(waits_for_manager(&FormatList { format_list: Vec::new() }));
        assert!(waits_for_manager(&TryEmpty));
        for clip in [
            FormatListResponse { msg_flags: 1 },
            FormatDataRequest { requested_format_id: 1 },
            FormatDataResponse { msg_flags: 1, format_data: Vec::new() },
            FileContentsResponse { msg_flags: 1, stream_id: 1, requested_data: Vec::new() },
        ] {
            assert!(!waits_for_manager(&clip), "{clip:?}");
        }
    }

    /// The viewer sends `TryEmpty` to all its other sessions whenever files are copied in one of them.
    #[cfg(target_os = "windows")]
    #[tokio::test]
    async fn files_that_are_copied_elsewhere_do_not_hold_up_a_session() {
        use clipboard::ClipboardFile::{FileContentsResponse, TryEmpty};
        let (sender, receiver) = mpsc::channel(2);
        let mut backlog = CmBacklog::new(receiver);
        let session = tokio::spawn(async move {
            for _ in 0..4 {
                let late = FileContentsResponse { msg_flags: 1, stream_id: 1, requested_data: vec![0; 9] };
                sender.send(Data::ClipboardFile(late)).await.unwrap();
                sender.send(Data::ClipboardFile(TryEmpty)).await.unwrap();
            }
            sender.send(chat(0)).await.unwrap();
        });
        backlog.sleep(0.5).await;
        assert!(session.is_finished(), "the session is held up");
        assert!(matches!(backlog.recv().await, Some(Data::ClipboardFile(TryEmpty))));
        assert!(matches!(backlog.recv().await, Some(Data::ChatMessage { .. })));
        assert!(backlog.recv().await.is_none());
    }
}
