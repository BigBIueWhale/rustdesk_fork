//! Each recording is one capture with a stream of its own, so its frames need no label. The connection
//! manager captures for a host, and a viewer captures in its own process.

use super::*;
use crate::ipc::{ConnectionTmpl, PULSE_AUDIO_IPC_IO_TIMEOUT_MS};
use hbb_common::tokio::{
    io::{AsyncRead, AsyncWrite},
    net::UnixStream,
};
use std::os::unix::io::AsRawFd;

#[tokio::main(flavor = "current_thread")]
pub(super) async fn run(sp: EmptyExtraFieldService, recording: Recording) -> ResultType<()> {
    if crate::is_server() {
        hbb_common::sleep(0.1).await; // one moment to wait for _pa ipc
        return record(&sp, recording, crate::ipc::connect(1000, "_pa").await?).await;
    }
    // A host of the same user may run too, and `_pa` belongs to its connection manager.
    let (stream, capture) = UnixStream::pair()?;
    tokio::select! {
        result = record(&sp, recording, ConnectionTmpl::new_pulse_audio(stream)) => result,
        () = ConnectionTmpl::new_pulse_audio(capture).serve_pulse_audio_capture() => {
            bail!("the capture ended")
        }
    }
}

pub(super) async fn record<T>(
    sp: &GenericService,
    recording: Recording,
    mut stream: ConnectionTmpl<T>,
) -> ResultType<()>
where
    T: AsyncRead + AsyncWrite + Unpin + AsRawFd,
{
    // Read before the device, so that a change in between is seen below.
    let mut revision = DEVICE_REVISION.load(Ordering::SeqCst);
    let device = recording.device();
    admit_listeners(sp)?;
    let authority = install_pa_capture_authority(sp)?;
    ensure_pa_endpoint_matches_authority(&stream, &authority)?;
    let mut encoder = FrameEncoder::new(crate::platform::PA_SAMPLE_RATE, Stereo)?;
    stream
        .send_pulse_audio_request_timeout(
            &crate::ipc::LinuxPulseAudioIpcRequest::StartCapture {
                token: authority.token().to_owned(),
                source: device.clone(),
            },
            PULSE_AUDIO_IPC_IO_TIMEOUT_MS,
        )
        .await?;
    let silence = [0.; AUDIO_DATA_SIZE_U8 / 4];
    let changed = sp.changed();
    let mut samples = Vec::new();
    loop {
        let latest = DEVICE_REVISION.load(Ordering::SeqCst);
        if latest != revision {
            revision = latest;
            if recording.device() != device {
                return Ok(());
            }
        }
        if admit_listeners(sp)? && recording.is_microphone() {
            return Ok(());
        }
        let frame = tokio::select! {
            frame = stream.next_pulse_audio_frame_timeout(PULSE_AUDIO_IPC_IO_TIMEOUT_MS) => frame?,
            () = changed.notified() => None,
        };
        if !sp.ok() {
            return Ok(());
        }
        // Whoever captures relies on this: the stream ends with the right to it, also while there is no sound.
        let recipients = authority.current_subscribers()?;
        let Some(frame) = frame else { continue };
        let frame = if frame.is_empty() {
            &silence[..]
        } else {
            pcm::decode(&frame, &mut samples)?
        };
        encoder.encode(frame, |msg| sp.send_to_ids(msg, &recipients));
    }
}
