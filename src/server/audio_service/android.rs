//! Each recording is one `AudioRecord` of Android. This thread opens it, reads it and closes it, so its
//! samples need no label and pass through nothing that another recording uses.

use super::*;
use std::{thread, time::Duration};

#[cfg(target_os = "android")]
pub(super) fn run(sp: EmptyExtraFieldService, recording: Recording) -> ResultType<()> {
    use scrap::android::{AudioRecording, AudioSource};

    let source = match recording {
        Recording::SystemSound => AudioSource::SystemSound,
        Recording::AcceptedCalls => AudioSource::AcceptedCalls,
        Recording::OwnCalls => AudioSource::OwnCalls,
    };
    record(
        &sp,
        recording,
        || Ok(AudioRecording::open(source)?),
        |recorder: &mut AudioRecording, frame| Ok(recorder.read(frame)?),
    )
}

/// `open` returns `None` while the screen is not shared, or the Android side has not heard of the call.
/// `read` waits for a whole frame and returns false when the Android side has stopped the recorder.
pub(super) fn record<R>(
    sp: &GenericService,
    recording: Recording,
    open: impl Fn() -> ResultType<Option<R>>,
    read: impl Fn(&mut R, &mut [u8]) -> ResultType<bool>,
) -> ResultType<()> {
    let mut encoder = FrameEncoder::new(crate::platform::PA_SAMPLE_RATE, Stereo)?;
    let mut recorder = loop {
        if !sp.ok() {
            return Ok(());
        }
        admit_listeners(sp)?;
        match open()? {
            Some(recorder) => break recorder,
            None => thread::sleep(Duration::from_millis(100)),
        }
    };
    let mut frame = vec![0; AUDIO_DATA_SIZE_U8];
    let mut samples = Vec::new();
    while sp.ok() {
        if admit_listeners(sp)? && recording.is_microphone() {
            break;
        }
        if !read(&mut recorder, &mut frame)? {
            break;
        }
        encoder.encode(pcm::decode(&frame, &mut samples)?, |msg| sp.send(msg));
    }
    Ok(())
}
