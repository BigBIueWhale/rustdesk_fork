use hbb_common::{log, message_proto::video_frame, tokio::sync::Notify};
use scrap::record::{Recorder, RecorderContext};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum RecordingStatus {
    #[default]
    Stopped,
    Starting,
    Active,
    Stopping,
}

impl RecordingStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stopped => "stopped",
            Self::Starting => "starting",
            Self::Active => "active",
            Self::Stopping => "stopping",
        }
    }
}

#[derive(Default)]
struct State {
    writers: usize,
    started: bool,
    stopping: bool,
    failed: bool,
    failure: Option<String>,
}

#[derive(Default)]
struct Files {
    /// By the display whose frames they get.
    open: HashMap<usize, Recorder>,
    /// The displays that the viewer shows.
    shown: Vec<usize>,
    /// The display of each writer. The last one of a display ends its file.
    writers: Vec<usize>,
}

pub(super) struct RecordingAttempt {
    context: RecorderContext,
    state: Mutex<State>,
    changed: Arc<Notify>,
    files: Mutex<Files>,
}

pub(super) struct RecordingSnapshot {
    pub writers: usize,
    pub started: bool,
    pub stopping: bool,
    pub failure: Option<String>,
}

impl RecordingAttempt {
    pub fn new(context: RecorderContext, changed: Arc<Notify>) -> Arc<Self> {
        Arc::new(Self { context, state: Mutex::new(State::default()), changed, files: Default::default() })
    }

    pub fn show(&self, displays: impl Iterator<Item = usize>) {
        self.files.lock().unwrap().shown = displays.collect();
    }

    /// Hands out the file for `display`, or none if the viewer has left it. When the viewer has gone over to it
    /// from another one, the recording goes on in the same file.
    fn take_file(&self, display: usize) -> hbb_common::ResultType<Option<Recorder>> {
        let mut files = self.files.lock().unwrap();
        let Files { open, shown, .. } = &mut *files;
        if !shown.contains(&display) {
            return Ok(None);
        }
        if let Some(file) = open.remove(&display) {
            return Ok(Some(file));
        }
        let left = open.iter().filter(|(left, _)| !shown.contains(left));
        let last = left.max_by_key(|(_, file)| file.last_written()).map(|(left, _)| *left);
        if let Some(mut file) = last.and_then(|left| open.remove(&left)) {
            file.go_on_with(display);
            return Ok(Some(file));
        }
        Recorder::new(RecorderContext { display_idx: display, ..self.context.clone() }).map(Some)
    }

    pub fn stop(&self) {
        self.state.lock().unwrap().stopping = true;
        self.changed.notify_one();
    }

    pub fn snapshot(&self) -> RecordingSnapshot {
        let mut state = self.state.lock().unwrap();
        RecordingSnapshot {
            writers: state.writers,
            started: state.started,
            stopping: state.stopping,
            failure: state.failure.take(),
        }
    }

    fn fail(&self, error: impl std::fmt::Display) {
        log::error!("Recording failed: {error}");
        let mut state = self.state.lock().unwrap();
        // One retained failure per attempt survives notification coalescing.
        if !state.failed {
            state.failure = Some(error.to_string());
            state.failed = true;
        }
        state.stopping = true;
        drop(state);
        self.changed.notify_one();
    }

    pub fn writer(self: &Arc<Self>, display: usize) -> Option<RecordingWriter> {
        let mut state = self.state.lock().unwrap();
        if state.stopping {
            return None;
        }
        state.writers += 1;
        self.files.lock().unwrap().writers.push(display);
        Some(RecordingWriter { display, attempt: self.clone() })
    }
}

// This owner moves from the bounded control mailbox into exactly one decoder
// worker. Dropping a coalesced start, closing the mailbox, and joining the worker
// all release the same reservation; a retry waits for every reservation to drain.
pub(crate) struct RecordingWriter {
    display: usize,
    attempt: Arc<RecordingAttempt>,
}

impl RecordingWriter {
    pub fn write(&mut self, frame: &video_frame::Union, width: usize, height: usize) -> bool {
        if self.attempt.state.lock().unwrap().stopping {
            return false;
        }
        let mut recorder = match self.attempt.take_file(self.display) {
            Ok(Some(recorder)) => recorder,
            Ok(None) => return true,
            Err(error) => {
                self.attempt.fail(error);
                return false;
            }
        };
        // Nobody else waits while the disk is slow.
        let written = recorder.write_frame(frame, width, height);
        let has_frames = recorder.has_frames();
        self.attempt.files.lock().unwrap().open.insert(self.display, recorder);
        match written {
            Ok(()) => {
                if has_frames {
                    let mut state = self.attempt.state.lock().unwrap();
                    if !state.started {
                        state.started = true;
                        drop(state);
                        self.attempt.changed.notify_one();
                    }
                }
                true
            }
            Err(error) => {
                self.attempt.fail(error);
                false
            }
        }
    }
}

impl Drop for RecordingWriter {
    fn drop(&mut self) {
        let file = {
            let mut files = self.attempt.files.lock().unwrap();
            let own = files.writers.iter().position(|display| *display == self.display);
            own.map(|own| files.writers.swap_remove(own));
            let is_last = !files.writers.contains(&self.display);
            is_last.then(|| files.open.remove(&self.display)).flatten()
        };
        if let Some(Err(error)) = file.map(Recorder::finish) {
            self.attempt.fail(error);
        }
        let mut state = self.attempt.state.lock().unwrap();
        if !state.stopping {
            state.stopping = true;
            state.failed = true;
            state.failure = Some("Recording video worker stopped".to_owned());
        }
        state.writers -= 1;
        drop(state);
        self.attempt.changed.notify_one();
    }
}

#[cfg(all(test, target_os = "linux"))]
#[path = "recording_tests.rs"]
mod tests;
