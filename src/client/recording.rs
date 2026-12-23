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
    /// The number and the display of each, until its files are ended.
    writers: Vec<(u64, usize)>,
    last_writer: u64,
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
    /// As in `State`, but only until they write no more. The last one of a display ends its file.
    writers: Vec<(u64, usize)>,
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
        self.end_files_without(None);
        self.changed.notify_one();
    }

    /// Ends the files of displays that no writer has. `leaving` writes no more.
    fn end_files_without(&self, leaving: Option<u64>) {
        let ended: Vec<_> = {
            let mut files = self.files.lock().unwrap();
            let Files { open, writers, .. } = &mut *files;
            writers.retain(|(number, _)| Some(*number) != leaving);
            let is_written = |display: &usize| writers.iter().any(|(_, of_display)| of_display == display);
            let without: Vec<_> = open.keys().copied().filter(|display| !is_written(display)).collect();
            without.into_iter().filter_map(|display| open.remove(&display)).collect()
        };
        for file in ended {
            if let Err(error) = file.finish() {
                self.fail(error);
            }
        }
    }

    pub fn snapshot(&self) -> RecordingSnapshot {
        let mut state = self.state.lock().unwrap();
        RecordingSnapshot {
            writers: state.writers.len(),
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
        state.last_writer += 1;
        let number = state.last_writer;
        state.writers.push((number, display));
        self.files.lock().unwrap().writers.push((number, display));
        Some(RecordingWriter { display, attempt: self.clone(), number })
    }

    /// The decoder of this display hangs, so its writer may never end. The next decoder gets a new one, which goes on
    /// with the file.
    pub fn forget_writer(&self, display: usize) {
        let is_stopping = {
            let mut state = self.state.lock().unwrap();
            state.writers.retain(|(_, of_display)| *of_display != display);
            self.files.lock().unwrap().writers.retain(|(_, of_display)| *of_display != display);
            state.stopping
        };
        if is_stopping {
            self.end_files_without(None);
        }
        self.changed.notify_one();
    }
}

// This owner moves from the bounded control mailbox into exactly one decoder
// worker. Dropping a coalesced start, closing the mailbox, and joining the worker
// all release the same reservation; a retry waits for every reservation to drain.
pub(crate) struct RecordingWriter {
    display: usize,
    attempt: Arc<RecordingAttempt>,
    number: u64,
}

impl RecordingWriter {
    /// Or it was forgotten, because its decoder hung.
    fn is_known(&self, files: &Files) -> bool {
        files.writers.iter().any(|(number, _)| *number == self.number)
    }

    pub fn write(&mut self, frame: &video_frame::Union, width: usize, height: usize) -> bool {
        if self.attempt.state.lock().unwrap().stopping || !self.is_known(&self.attempt.files.lock().unwrap()) {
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
        let forgotten = {
            let mut files = self.attempt.files.lock().unwrap();
            if self.is_known(&files) {
                files.open.insert(self.display, recorder);
                None
            } else {
                Some(recorder)
            }
        };
        if let Some(recorder) = forgotten {
            // The next writer has a file of its own by now.
            if let Err(error) = recorder.finish() {
                log::error!("The recording of a decoder that hung has no proper end: {error}");
            }
            return false;
        }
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
        // The next writer goes on with the file of one that was forgotten.
        let is_known = self.is_known(&self.attempt.files.lock().unwrap());
        if is_known {
            self.attempt.end_files_without(Some(self.number));
        }
        let mut state = self.attempt.state.lock().unwrap();
        let Some(place) = state.writers.iter().position(|(number, _)| *number == self.number) else {
            // It had been forgotten, and the recording went on without it.
            return;
        };
        if !state.stopping {
            state.stopping = true;
            state.failed = true;
            state.failure = Some("Recording video worker stopped".to_owned());
        }
        state.writers.swap_remove(place);
        drop(state);
        self.attempt.changed.notify_one();
    }
}

#[cfg(all(test, target_os = "linux"))]
#[path = "recording_tests.rs"]
mod tests;
