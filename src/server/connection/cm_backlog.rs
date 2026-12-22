use crate::ipc::Data;
use hbb_common::tokio::{
    sync::mpsc::Receiver,
    time::{timeout_at, Duration, Instant},
};
use std::collections::VecDeque;

/// More than a viewer sends to somebody who is not there.
const MOST: usize = 64;

/// What a session tells its connection manager. Nobody is logged in after a restart, and then there is none
/// for a long time. The session goes on meanwhile, and the manager learns the rest when it comes.
pub(super) struct CmBacklog {
    receiver: Receiver<Data>,
    waiting: VecDeque<Data>,
}

impl CmBacklog {
    pub(super) fn new(receiver: Receiver<Data>) -> Self {
        Self {
            receiver,
            waiting: VecDeque::new(),
        }
    }

    /// Whether the session has ended.
    pub(super) fn is_closed(&self) -> bool {
        self.receiver.is_closed()
    }

    /// Waits and takes what comes meanwhile. Returns at once when the session has ended.
    pub(super) async fn sleep(&mut self, seconds: f32) {
        let end = Instant::now() + Duration::from_secs_f32(seconds);
        while let Ok(Some(data)) = timeout_at(end, self.receiver.recv()).await {
            self.keep(data);
        }
    }

    pub(super) async fn recv(&mut self) -> Option<Data> {
        match self.waiting.pop_front() {
            Some(data) => Some(data),
            None => self.receiver.recv().await,
        }
    }

    fn keep(&mut self, data: Data) {
        self.waiting.retain(|earlier| !is_outdated_by(earlier, &data));
        if self.waiting.len() >= MOST {
            let is_login = |data: &Data| matches!(data, Data::Login { .. });
            if let Some(oldest) = self.waiting.iter().position(|data| !is_login(data)) {
                self.waiting.remove(oldest);
            }
        }
        self.waiting.push_back(data);
    }
}

/// Of a state only the last one counts.
fn is_outdated_by(earlier: &Data, later: &Data) -> bool {
    match (earlier, later) {
        (Data::ClipboardFileEnabled(_), Data::ClipboardFileEnabled(_)) => true,
        #[cfg(target_os = "windows")]
        (
            Data::ClipboardFile(clipboard::ClipboardFile::FormatList { .. }),
            Data::ClipboardFile(clipboard::ClipboardFile::FormatList { .. }),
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
        let (sender, receiver) = mpsc::channel(2);
        let mut backlog = CmBacklog::new(receiver);
        let session = tokio::spawn(async move {
            for number in 0..MOST + 10 {
                sender.send(chat(number)).await.unwrap();
                sender.send(Data::ClipboardFileEnabled(number % 2 == 0)).await.unwrap();
            }
            sender
        });
        let start = Instant::now();
        while !session.is_finished() {
            assert!(start.elapsed() < Duration::from_secs(5), "the session is held up");
            backlog.sleep(0.02).await;
        }
        backlog.sleep(0.02).await;
        assert!(!backlog.is_closed());
        let sender = session.await.unwrap();
        sender.send(chat(1000)).await.unwrap();
        drop(sender);

        let (mut chats, mut states) = (Vec::new(), Vec::new());
        while let Some(data) = backlog.recv().await {
            match data {
                Data::ChatMessage { text } => chats.push(text),
                Data::ClipboardFileEnabled(state) => states.push(state),
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(states, [false]);
        let expected = (11..MOST + 10).chain([1000]).map(|number| number.to_string());
        assert_eq!(chats, expected.collect::<Vec<_>>());
    }

    #[tokio::test]
    async fn the_end_of_the_session_ends_the_waiting() {
        let (sender, receiver) = mpsc::channel(2);
        let mut backlog = CmBacklog::new(receiver);
        drop(sender);
        timeout_at(Instant::now() + Duration::from_secs(5), backlog.sleep(60.0)).await.unwrap();
        assert!(backlog.is_closed());
    }
}
