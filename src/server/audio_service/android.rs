//! Each recording is one `AudioRecord` of Android. This thread opens it, reads it and closes it, so its
//! samples need no label and pass through nothing that another recording uses.

use super::*;
use scrap::android::{AudioRecording, AudioSource};
use std::{thread, time::Duration};

pub(super) fn run(sp: EmptyExtraFieldService, recording: Recording) -> ResultType<()> {
    let source = match recording {
        Recording::SystemSound => AudioSource::SystemSound,
        Recording::AcceptedCalls => AudioSource::AcceptedCalls,
        Recording::OwnCalls => AudioSource::OwnCalls,
    };
    let mut encoder = FrameEncoder::new(crate::platform::PA_SAMPLE_RATE, Stereo)?;
    let mut recorder = loop {
        if !sp.ok() {
            return Ok(());
        }
        admit_listeners(&sp)?;
        match AudioRecording::open(source)? {
            Some(recorder) => break recorder,
            // The screen is not shared yet, or the Android side has not heard of the call yet.
            None => thread::sleep(Duration::from_millis(100)),
        }
    };
    let mut frame = vec![0; AUDIO_DATA_SIZE_U8];
    let mut samples = Vec::new();
    while sp.ok() {
        if admit_listeners(&sp)? && recording.is_microphone() {
            break;
        }
        if !recorder.read(&mut frame)? {
            break;
        }
        encoder.encode(pcm::decode(&frame, &mut samples)?, |msg| sp.send(msg));
    }
    Ok(())
}
