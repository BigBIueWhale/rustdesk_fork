// both soundio and cpal use wasapi on windows and coreaudio on mac, they do not support loopback.
// libpulseaudio support loopback because pulseaudio is a standalone audio service with some
// configuration, but need to install the library and start the service on OS, not a good choice.
// windows: https://docs.microsoft.com/en-us/windows/win32/coreaudio/loopback-recording
// mac: https://github.com/mattingalls/Soundflower
// https://docs.microsoft.com/en-us/windows/win32/api/audioclient/nn-audioclient-iaudioclient
// https://github.com/ExistentialAudio/BlackHole

// if pactl not work, please run
// sudo apt-get --purge --reinstall install pulseaudio
// https://askubuntu.com/questions/403416/how-to-listen-live-sounds-from-input-from-external-sound-card
// https://wiki.debian.org/audio-loopback
// https://github.com/krruzic/pulsectl

use super::*;
#[cfg(not(any(target_os = "linux", target_os = "android")))]
use hbb_common::anyhow::anyhow;
use magnum_opus::{Application::*, Channels::*, Encoder};
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(any(target_os = "linux", target_os = "android"))]
mod pcm;

pub const NAME: &'static str = "audio";
pub const AUDIO_DATA_SIZE_U8: usize = 960 * 4; // 10ms in 48000 stereo
/// Changes whenever a recording may have to use another device. A running one then looks it up again.
static DEVICE_REVISION: AtomicU64 = AtomicU64::new(1);

lazy_static::lazy_static! {
    static ref VOICE_CALL_INPUT_STATE: Arc<Mutex<VoiceCallInputState>> = Default::default();
    /// Sends the microphone. It belongs to no `Server`, which would subscribe every new session to it:
    /// only the lease of an accepted call can add a listener.
    static ref MICROPHONE: GenericService = start("voice-call", Recording::Microphone);
}

/// What an audio service records, from its creation to its end.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Recording {
    /// What the computer plays, or the input that its owner selected instead.
    SystemSound,
    /// The input that voice calls use.
    Microphone,
}

impl Recording {
    fn device(self) -> String {
        let for_calls = match self {
            Self::SystemSound => None,
            Self::Microphone => get_voice_call_input_device(),
        };
        for_calls.unwrap_or_else(|| Config::get_option("audio-input"))
    }

    /// The capture process of Linux and the recorder of Android serve one recording at a time, so
    /// the system sound pauses during a call.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    fn is_paused(self) -> bool {
        self == Self::SystemSound && VOICE_CALL_INPUT_STATE.lock().unwrap().holds_recorder()
    }
}

#[derive(Default)]
struct VoiceCallInputState {
    device: Option<String>,
    owners: usize,
    #[cfg(target_os = "android")]
    last_release: Option<std::time::Instant>,
}

impl VoiceCallInputState {
    fn acquire(&mut self, default_device: Option<String>) -> Result<bool, &'static str> {
        let Some(owners) = self.owners.checked_add(1) else {
            return Err("voice-call input owner count exhausted");
        };
        self.owners = owners;
        if self.device.is_none() && default_device.is_some() {
            self.device = default_device;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn release(&mut self) -> Result<bool, &'static str> {
        let Some(owners) = self.owners.checked_sub(1) else {
            return Err("voice-call input owner count underflow");
        };
        self.owners = owners;
        #[cfg(target_os = "android")]
        {
            self.last_release = Some(std::time::Instant::now());
        }
        if owners == 0 {
            Ok(self.device.take().is_some())
        } else {
            Ok(false)
        }
    }

    fn select_device(&mut self, device: String) -> bool {
        if self.device.as_deref() == Some(device.as_str()) {
            return false;
        }
        self.device = Some(device);
        true
    }

    #[cfg(target_os = "linux")]
    fn holds_recorder(&self) -> bool {
        self.owners > 0
    }

    /// The connection manager switches the recorder back after it has heard of the end of the call, and
    /// does not report when. A lease is therefore kept until the connection manager has been told.
    #[cfg(target_os = "android")]
    fn holds_recorder(&self) -> bool {
        self.owners > 0
            || self
                .last_release
                .is_some_and(|release| release.elapsed() < std::time::Duration::from_secs(1))
    }
}

pub struct VoiceCallInputLease {
    /// The peer of a call that this host accepted, while it hears the microphone.
    listener: Option<i32>,
}

impl VoiceCallInputLease {
    /// Lets the peer of this call hear the microphone, or stops that.
    pub(super) fn set_listener(&mut self, peer: ConnInner, listens: bool) {
        if listens == self.listener.is_some() {
            return;
        }
        if listens {
            self.listener = Some(peer.id());
            MICROPHONE.on_subscribe(peer);
        } else {
            self.stop_listening();
        }
    }

    pub(super) fn stop_listening(&mut self) {
        if let Some(id) = self.listener.take() {
            MICROPHONE.on_unsubscribe(id);
        }
    }
}

impl Drop for VoiceCallInputLease {
    fn drop(&mut self) {
        self.stop_listening();
        let restart_required = match VOICE_CALL_INPUT_STATE.lock().unwrap().release() {
            Ok(restart_required) => restart_required,
            Err(err) => {
                log::error!("voice-call input ownership invariant failed: {err}");
                std::process::abort();
            }
        };
        if restart_required {
            restart();
        }
    }
}

#[cfg(target_os = "linux")]
#[derive(Clone)]
struct PaCaptureAuthority {
    token: String,
    service: GenericService,
    expected_peer: crate::ipc::LinuxProcessIdentity,
}

#[cfg(target_os = "linux")]
lazy_static::lazy_static! {
    static ref PA_CAPTURE_AUTHORITY: Arc<Mutex<Option<PaCaptureAuthority>>> = Default::default();
}

#[cfg(target_os = "linux")]
struct PaCaptureAuthorityGuard {
    token: String,
    expected_peer: crate::ipc::LinuxProcessIdentity,
}

#[cfg(target_os = "linux")]
impl PaCaptureAuthorityGuard {
    fn token(&self) -> &str {
        &self.token
    }

    fn expected_peer(&self) -> &crate::ipc::LinuxProcessIdentity {
        &self.expected_peer
    }

    fn current_subscribers(&self) -> ResultType<Vec<i32>> {
        let registry = PA_CAPTURE_AUTHORITY.lock().unwrap();
        let authority = registry
            .as_ref()
            .ok_or_else(|| hbb_common::anyhow::anyhow!("pulse audio capture authority was retired"))?;
        pa_capture_authority_subscribers(authority, &self.token, &self.expected_peer, || {
            if self.expected_peer.pid() == std::process::id() {
                crate::ipc::linux_process_identity_is_live(&self.expected_peer)
            } else {
                crate::ipc::linux_cm_child_identity_is_live(
                    &self.expected_peer,
                    std::process::id(),
                )
            }
        })
        .ok_or_else(|| hbb_common::anyhow::anyhow!("pulse audio capture authority was revoked"))
    }
}

#[cfg(target_os = "linux")]
impl Drop for PaCaptureAuthorityGuard {
    fn drop(&mut self) {
        let mut authority = PA_CAPTURE_AUTHORITY.lock().unwrap();
        if authority
            .as_ref()
            .map(|authority| authority.token == self.token)
            .unwrap_or(false)
        {
            *authority = None;
        }
    }
}

#[cfg(target_os = "linux")]
fn token_eq(left: &str, right: &str) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.as_bytes()
        .iter()
        .zip(right.as_bytes())
        .fold(0u8, |acc, (left, right)| acc | (*left ^ *right))
        == 0
}

#[cfg(target_os = "linux")]
fn expected_pa_peer(conn_ids: &[i32]) -> ResultType<crate::ipc::LinuxProcessIdentity> {
    if crate::is_server() {
        crate::server::expected_cm_peer_identity_for_conn_ids(conn_ids)
    } else {
        crate::ipc::current_linux_process_identity()
    }
}

#[cfg(target_os = "linux")]
fn install_pa_capture_authority(service: &GenericService) -> ResultType<PaCaptureAuthorityGuard> {
    let conn_ids = service.subscriber_ids();
    if conn_ids.is_empty() || conn_ids.iter().any(|conn_id| *conn_id <= 0) {
        bail!("no active audio subscriber");
    }

    let expected_peer = expected_pa_peer(&conn_ids)?;
    let token = crate::encode64(hbb_common::rand::random::<[u8; 32]>());
    *PA_CAPTURE_AUTHORITY.lock().unwrap() = Some(PaCaptureAuthority {
        token: token.clone(),
        service: service.clone(),
        expected_peer: expected_peer.clone(),
    });
    Ok(PaCaptureAuthorityGuard {
        token,
        expected_peer,
    })
}

#[cfg(all(test, target_os = "linux"))]
pub(crate) struct PaCaptureNativeFixture {
    service: GenericService,
    authority: PaCaptureAuthorityGuard,
}

#[cfg(all(test, target_os = "linux"))]
impl PaCaptureNativeFixture {
    pub(crate) fn new() -> ResultType<Self> {
        let service = EmptyExtraFieldService::new(NAME.to_owned(), true).sp;
        service.on_subscribe(ConnInner::new(42, None, None));
        let authority = install_pa_capture_authority(&service)?;
        Ok(Self { service, authority })
    }

    pub(crate) fn token(&self) -> &str {
        self.authority.token()
    }

    pub(crate) fn revoke(&self) {
        self.service.on_unsubscribe(42);
    }
}

#[cfg(target_os = "linux")]
fn ensure_pa_endpoint_matches_authority<T>(
    stream: &crate::ipc::ConnectionTmpl<T>,
    authority: &PaCaptureAuthorityGuard,
) -> ResultType<()>
where
    T: hbb_common::tokio::io::AsyncRead
        + hbb_common::tokio::io::AsyncWrite
        + std::marker::Unpin
        + std::os::unix::io::AsRawFd,
{
    crate::ipc::ensure_linux_process_identity_matches(stream, authority.expected_peer(), "_pa")
}

#[cfg(target_os = "linux")]
pub(crate) fn validate_pa_capture_authority(
    token: &str,
    peer: &crate::ipc::LinuxProcessIdentity,
) -> bool {
    if token.is_empty() {
        return false;
    }
    PA_CAPTURE_AUTHORITY
        .lock()
        .unwrap()
        .as_ref()
        .map(|authority| {
            pa_capture_authority_matches(authority, token, peer, || {
                if peer.pid() == std::process::id() {
                    crate::ipc::linux_process_identity_is_live(peer)
                } else {
                    crate::ipc::linux_cm_child_identity_is_live(peer, std::process::id())
                }
            })
        })
        .unwrap_or(false)
}

#[cfg(target_os = "linux")]
fn pa_capture_authority_matches<F>(
    authority: &PaCaptureAuthority,
    token: &str,
    peer: &crate::ipc::LinuxProcessIdentity,
    peer_is_live: F,
) -> bool
where
    F: FnOnce() -> bool,
{
    pa_capture_authority_subscribers(authority, token, peer, peer_is_live).is_some()
}

#[cfg(target_os = "linux")]
fn pa_capture_authority_subscribers<F>(
    authority: &PaCaptureAuthority,
    token: &str,
    peer: &crate::ipc::LinuxProcessIdentity,
    peer_is_live: F,
) -> Option<Vec<i32>>
where
    F: FnOnce() -> bool,
{
    if !token_eq(&authority.token, token) || authority.expected_peer != *peer || !peer_is_live() {
        return None;
    }
    let conn_ids = authority.service.subscriber_ids();
    if conn_ids.is_empty() || conn_ids.iter().any(|conn_id| *conn_id <= 0) {
        return None;
    }
    if expected_pa_peer(&conn_ids).ok().as_ref() != Some(&authority.expected_peer) {
        return None;
    }
    Some(conn_ids)
}

/// The audio of a host, for its sessions.
pub fn new() -> GenericService {
    start(NAME, Recording::SystemSound)
}

/// The audio of a viewer, for the calls that it makes itself.
pub fn new_for_viewer() -> GenericService {
    start(NAME, Recording::Microphone)
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn start(name: &str, recording: Recording) -> GenericService {
    let svc = EmptyExtraFieldService::new(name.to_owned(), true);
    GenericService::repeat::<cpal_impl::State, _, _>(&svc.clone(), 33, move |sp, state| {
        cpal_impl::run(sp, state, recording)
    });
    svc.sp
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn start(name: &str, recording: Recording) -> GenericService {
    let svc = EmptyExtraFieldService::new(name.to_owned(), true);
    GenericService::run(&svc.clone(), move |sp| pa_impl::run(sp, recording));
    svc.sp
}

#[cfg(all(test, target_os = "linux"))]
pub(super) fn microphone_listeners() -> Vec<i32> {
    MICROPHONE.subscriber_ids()
}

#[cfg(all(test, target_os = "linux"))]
pub(super) fn system_sound_is_paused() -> bool {
    Recording::SystemSound.is_paused()
}

#[inline]
pub fn get_voice_call_input_device() -> Option<String> {
    VOICE_CALL_INPUT_STATE.lock().unwrap().device.clone()
}

#[inline]
pub fn set_voice_call_input_device(device: String) {
    let restart_required = VOICE_CALL_INPUT_STATE
        .lock()
        .unwrap()
        .select_device(device);
    if restart_required {
        restart();
    }
}

pub fn acquire_voice_call_input(
    default_device: Option<String>,
) -> ResultType<VoiceCallInputLease> {
    let restart_required = match VOICE_CALL_INPUT_STATE
        .lock()
        .unwrap()
        .acquire(default_device)
    {
        Ok(restart_required) => restart_required,
        Err(err) => bail!(err),
    };
    if restart_required {
        restart();
    }
    Ok(VoiceCallInputLease { listener: None })
}

/// Makes every recording look up its device again. One whose device is still the same continues.
pub fn restart() {
    DEVICE_REVISION.fetch_add(1, Ordering::SeqCst);
}

#[cfg(any(target_os = "linux", target_os = "android"))]
mod pa_impl {
    use super::*;

    #[tokio::main(flavor = "current_thread")]
    pub async fn run(sp: EmptyExtraFieldService, recording: Recording) -> ResultType<()> {
        hbb_common::sleep(0.1).await; // one moment to wait for _pa ipc
        while recording.is_paused() {
            if !sp.ok() {
                return Ok(());
            }
            hbb_common::sleep(0.1).await;
        }
        // Read before the device, so that a change in between is seen below.
        let mut revision = DEVICE_REVISION.load(Ordering::SeqCst);
        let device = recording.device();
        #[cfg(target_os = "linux")]
        let pa_authority = super::install_pa_capture_authority(&sp.sp)?;
        #[cfg(target_os = "linux")]
        let mut stream = crate::ipc::connect(1000, "_pa").await?;
        #[cfg(target_os = "linux")]
        super::ensure_pa_endpoint_matches_authority(&stream, &pa_authority)?;
        let mut encoder = FrameEncoder::new(crate::platform::PA_SAMPLE_RATE, Stereo)?;
        #[cfg(target_os = "linux")]
        stream
            .send_pulse_audio_request_timeout(
                &crate::ipc::LinuxPulseAudioIpcRequest::StartCapture {
                    token: pa_authority.token().to_owned(),
                    source: device.clone(),
                },
                crate::ipc::PULSE_AUDIO_IPC_IO_TIMEOUT_MS,
            )
            .await?;
        #[cfg(target_os = "linux")]
        let zero_audio_frame: Vec<f32> = vec![0.; AUDIO_DATA_SIZE_U8 / 4];
        #[cfg(target_os = "android")]
        let mut android_data = vec![];
        let mut samples = Vec::new();
        while sp.ok() && !recording.is_paused() {
            let latest = DEVICE_REVISION.load(Ordering::SeqCst);
            if latest != revision {
                revision = latest;
                if recording.device() != device {
                    break;
                }
            }
            sp.snapshot(|sps| {
                sps.send(create_format_msg(crate::platform::PA_SAMPLE_RATE, 2));
                Ok(())
            })?;

            #[cfg(target_os = "linux")]
            if let Some(data) = stream
                .next_pulse_audio_frame_timeout(crate::ipc::PULSE_AUDIO_IPC_IO_TIMEOUT_MS)
                .await?
            {
                let recipients = pa_authority.current_subscribers()?;
                if data.is_empty() {
                    encoder.encode(&zero_audio_frame, |msg| sp.send_to_ids(msg, &recipients));
                    continue;
                }

                let data = pcm::decode(&data, &mut samples)?;
                encoder.encode(data, |msg| sp.send_to_ids(msg, &recipients));
            }

            #[cfg(target_os = "android")]
            if scrap::android::ffi::get_audio_raw(&mut android_data, &mut vec![]).is_some() {
                let data = pcm::decode(&android_data, &mut samples)?;
                encoder.encode(data, |msg| sp.send(msg));
            } else {
                hbb_common::sleep(0.1).await;
            }
        }
        Ok(())
    }
}

#[inline]
#[cfg(feature = "screencapturekit")]
pub fn is_screen_capture_kit_available() -> bool {
    cpal::available_hosts()
        .iter()
        .any(|host| *host == cpal::HostId::ScreenCaptureKit)
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
mod cpal_impl {
    use self::service::ServiceSwap;
    use super::*;
    use cpal::{
        traits::{DeviceTrait, HostTrait, StreamTrait},
        BufferSize, Device, Host, InputCallbackInfo, StreamConfig, SupportedStreamConfig,
    };

    lazy_static::lazy_static! {
        static ref HOST: Host = cpal::default_host();
    }

    #[cfg(feature = "screencapturekit")]
    lazy_static::lazy_static! {
        static ref HOST_SCREEN_CAPTURE_KIT: Result<Host, cpal::HostUnavailable> = cpal::host_from_id(cpal::HostId::ScreenCaptureKit);
    }

    #[derive(Default)]
    pub struct State {
        stream: Option<(Box<dyn StreamTrait>, Arc<Message>)>,
        revision: u64,
        device: Option<String>,
    }

    impl super::service::Reset for State {
        fn reset(&mut self) {
            self.stream.take();
        }
    }

    pub fn run(
        sp: EmptyExtraFieldService,
        state: &mut State,
        recording: Recording,
    ) -> ResultType<()> {
        // Read before the device, so that a change in between is seen the next time.
        let revision = DEVICE_REVISION.load(Ordering::SeqCst);
        if state.revision != revision {
            let device = recording.device();
            if state.device.as_ref() != Some(&device) {
                state.device = None;
                state.stream = None;
                sp.snapshot(|_sps: ServiceSwap<_>| Ok(()))?;
                match play(&sp, recording, &device) {
                    Ok(stream) => state.stream = stream,
                    // The next call of this function tries again. The system sound waits for another
                    // listener or device instead: many computers have no sound device at all.
                    Err(err) if recording == Recording::Microphone => return Err(err),
                    Err(err) => log::error!("The system sound is not recorded: {err}"),
                }
                state.device = Some(device);
                if let Some((_, format)) = &state.stream {
                    sp.send_shared(format.clone());
                }
            }
            state.revision = revision;
        }
        sp.snapshot(|sps| {
            if state.stream.is_none() {
                if let Some(device) = &state.device {
                    state.stream = play(&sp, recording, device)?;
                }
            }
            if let Some((_, format)) = &state.stream {
                sps.send_shared(format.clone());
            }
            Ok(())
        })
    }

    fn send(
        data: Vec<f32>,
        sample_rate0: u32,
        sample_rate: u32,
        device_channel: u16,
        encode_channel: u16,
        encoder: &mut FrameEncoder,
        sp: &GenericService,
    ) {
        let mut data = data;
        if sample_rate0 != sample_rate {
            data = crate::common::audio_resample(&data, sample_rate0, sample_rate, device_channel);
        }
        if device_channel != encode_channel {
            data = crate::common::audio_rechannel(
                data,
                sample_rate,
                sample_rate,
                device_channel,
                encode_channel,
            )
        }
        encoder.encode(&data, |msg| sp.send(msg));
    }

    /// The device that plays the computer's sound, or nothing where that cannot be recorded. The
    /// default input is no substitute: it is the microphone, and only a call may send that.
    #[cfg(feature = "screencapturekit")]
    fn get_system_sound() -> ResultType<Option<(Device, SupportedStreamConfig)>> {
        if !is_screen_capture_kit_available() {
            return Ok(None);
        }
        let device = HOST_SCREEN_CAPTURE_KIT
            .as_ref()?
            .default_input_device()
            .with_context(|| "Failed to get default input device for loopback")?;
        let format = device
            .default_input_config()
            .map_err(|e| anyhow!(e))
            .with_context(|| "Failed to get input output format")?;
        log::info!("Default input format: {:?}", format);
        Ok(Some((device, format)))
    }

    #[cfg(windows)]
    fn get_system_sound() -> ResultType<Option<(Device, SupportedStreamConfig)>> {
        let device = HOST
            .default_output_device()
            .with_context(|| "Failed to get default output device for loopback")?;
        log::info!(
            "Default output device: {}",
            device.name().unwrap_or("".to_owned())
        );
        let format = device
            .default_output_config()
            .map_err(|e| anyhow!(e))
            .with_context(|| "Failed to get default output format")?;
        log::info!("Default output format: {:?}", format);
        Ok(Some((device, format)))
    }

    #[cfg(not(any(windows, feature = "screencapturekit")))]
    fn get_system_sound() -> ResultType<Option<(Device, SupportedStreamConfig)>> {
        Ok(None)
    }

    fn find_device(name: &str) -> ResultType<Option<Device>> {
        #[cfg(feature = "screencapturekit")]
        if is_screen_capture_kit_available() {
            for d in HOST_SCREEN_CAPTURE_KIT
                .as_ref()?
                .devices()
                .with_context(|| "Failed to get audio devices")?
            {
                if d.name().unwrap_or("".to_owned()) == name {
                    return Ok(Some(d));
                }
            }
        }
        for d in HOST
            .devices()
            .with_context(|| "Failed to get audio devices")?
        {
            if d.name().unwrap_or("".to_owned()) == name {
                return Ok(Some(d));
            }
        }
        Ok(None)
    }

    fn get_device(
        recording: Recording,
        name: &str,
    ) -> ResultType<Option<(Device, SupportedStreamConfig)>> {
        let named = if name.is_empty() {
            None
        } else {
            find_device(name)?
        };
        let device = match (named, recording) {
            (Some(device), _) => device,
            (None, Recording::SystemSound) if name.is_empty() => return get_system_sound(),
            (None, Recording::SystemSound) => bail!("the selected audio input is not available"),
            (None, Recording::Microphone) => HOST
                .default_input_device()
                .with_context(|| "Failed to get default input device")?,
        };
        log::info!("Input device: {}", device.name().unwrap_or("".to_owned()));
        let format = device
            .default_input_config()
            .map_err(|e| anyhow!(e))
            .with_context(|| "Failed to get default input format")?;
        log::info!("Default input format: {:?}", format);
        Ok(Some((device, format)))
    }

    fn play(
        sp: &GenericService,
        recording: Recording,
        device: &str,
    ) -> ResultType<Option<(Box<dyn StreamTrait>, Arc<Message>)>> {
        use cpal::SampleFormat::*;
        let Some((device, config)) = get_device(recording, device)? else {
            log::warn!("This computer cannot record its own sound");
            return Ok(None);
        };
        let sp = sp.clone();
        // Sample rate must be one of 8000, 12000, 16000, 24000, or 48000.
        let sample_rate_0 = config.sample_rate().0;
        let sample_rate = if sample_rate_0 < 12000 {
            8000
        } else if sample_rate_0 < 16000 {
            12000
        } else if sample_rate_0 < 24000 {
            16000
        } else if sample_rate_0 < 48000 {
            24000
        } else {
            48000
        };
        let ch = if config.channels() > 1 { Stereo } else { Mono };
        let stream = match config.sample_format() {
            I8 => build_input_stream::<i8>(device, &config, sp, sample_rate, ch)?,
            I16 => build_input_stream::<i16>(device, &config, sp, sample_rate, ch)?,
            I32 => build_input_stream::<i32>(device, &config, sp, sample_rate, ch)?,
            I64 => build_input_stream::<i64>(device, &config, sp, sample_rate, ch)?,
            U8 => build_input_stream::<u8>(device, &config, sp, sample_rate, ch)?,
            U16 => build_input_stream::<u16>(device, &config, sp, sample_rate, ch)?,
            U32 => build_input_stream::<u32>(device, &config, sp, sample_rate, ch)?,
            U64 => build_input_stream::<u64>(device, &config, sp, sample_rate, ch)?,
            F32 => build_input_stream::<f32>(device, &config, sp, sample_rate, ch)?,
            F64 => build_input_stream::<f64>(device, &config, sp, sample_rate, ch)?,
            f => bail!("unsupported audio format: {:?}", f),
        };
        stream.play()?;
        Ok(Some((
            Box::new(stream),
            Arc::new(create_format_msg(sample_rate, ch as _)),
        )))
    }

    fn build_input_stream<T>(
        device: cpal::Device,
        config: &cpal::SupportedStreamConfig,
        sp: GenericService,
        sample_rate: u32,
        encode_channel: magnum_opus::Channels,
    ) -> ResultType<cpal::Stream>
    where
        T: cpal::SizedSample + dasp::sample::ToSample<f32>,
    {
        let err_fn = move |err| {
            // too many UnknownErrno, will improve later
            log::trace!("an error occurred on stream: {}", err);
        };
        let sample_rate_0 = config.sample_rate().0;
        log::debug!("Audio sample rate : {}", sample_rate);
        let device_channel = config.channels();
        let mut encoder = FrameEncoder::new(sample_rate, encode_channel)?;
        // https://www.opus-codec.org/docs/html_api/group__opusencoder.html#gace941e4ef26ed844879fde342ffbe546
        // https://chromium.googlesource.com/chromium/deps/opus/+/1.1.1/include/opus.h
        // Do not set `frame_size = sample_rate as usize / 100;`
        // Because we find `sample_rate as usize / 100` will cause encoder error in `encoder.encode_vec_float()` sometimes.
        // https://github.com/xiph/opus/blob/2554a89e02c7fc30a980b4f7e635ceae1ecba5d6/src/opus_encoder.c#L725
        let frame_size = sample_rate_0 as usize / 100; // 10 ms
        let encode_len = frame_size * encode_channel as usize;
        let rechannel_len = encode_len * device_channel as usize / encode_channel as usize;
        let mut pending = std::collections::VecDeque::<f32>::new();
        let timeout = None;
        let stream_config = StreamConfig {
            channels: device_channel,
            sample_rate: config.sample_rate(),
            buffer_size: BufferSize::Default,
        };
        let stream = device.build_input_stream(
            &stream_config,
            move |data: &[T], _: &InputCallbackInfo| {
                pending.extend(data.iter().map(|s| -> f32 { T::to_sample(*s) }));
                while pending.len() >= rechannel_len {
                    let frame: Vec<f32> = pending.drain(0..rechannel_len).collect();
                    send(
                        frame,
                        sample_rate_0,
                        sample_rate,
                        device_channel,
                        encode_channel as _,
                        &mut encoder,
                        &sp,
                    );
                }
            },
            err_fn,
            timeout,
        )?;
        Ok(stream)
    }
}

fn create_format_msg(sample_rate: u32, channels: u16) -> Message {
    let format = AudioFormat {
        sample_rate,
        channels: channels as _,
        ..Default::default()
    };
    let mut misc = Misc::new();
    misc.set_audio_format(format);
    let mut msg = Message::new();
    msg.set_misc(misc);
    msg
}

#[cfg(all(test, target_os = "linux"))]
mod test {
    use super::*;

    static PA_CAPTURE_AUTHORITY_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn r_s11iu_pa_capture_authority_rejects_missing_wrong_and_stale_tokens() {
        let _lock = PA_CAPTURE_AUTHORITY_TEST_LOCK.lock().unwrap();
        *PA_CAPTURE_AUTHORITY.lock().unwrap() = None;

        let expected_peer = crate::ipc::current_linux_process_identity().unwrap();
        assert!(!validate_pa_capture_authority("", &expected_peer));
        assert!(!validate_pa_capture_authority("wrong", &expected_peer));

        let service = EmptyExtraFieldService::new(NAME.to_owned(), true).sp;
        service.on_subscribe(ConnInner::new(42, None, None));
        let authority = install_pa_capture_authority(&service).unwrap();
        let token = authority.token().to_owned();
        let authority_snapshot = PA_CAPTURE_AUTHORITY
            .lock()
            .unwrap()
            .as_ref()
            .cloned()
            .unwrap();

        assert!(pa_capture_authority_matches(
            &authority_snapshot,
            &token,
            &expected_peer,
            || true
        ));
        let wrong_peer = crate::ipc::LinuxProcessIdentity::for_test(
            expected_peer.pid().saturating_add(1).max(1),
            0,
            "wrong-start-time".to_owned(),
        );
        assert!(!pa_capture_authority_matches(
            &authority_snapshot,
            &token,
            &wrong_peer,
            || true
        ));
        assert!(!pa_capture_authority_matches(
            &authority_snapshot,
            &token,
            &expected_peer,
            || false
        ));
        assert!(!validate_pa_capture_authority("wrong", &expected_peer));

        service.on_unsubscribe(42);
        assert!(!validate_pa_capture_authority(&token, &expected_peer));

        drop(authority);
        assert!(!validate_pa_capture_authority(&token, &expected_peer));
    }

    #[test]
    fn r_s11iu_pa_capture_authority_rejects_a_stopped_service() {
        let _lock = PA_CAPTURE_AUTHORITY_TEST_LOCK.lock().unwrap();
        *PA_CAPTURE_AUTHORITY.lock().unwrap() = None;

        let service = EmptyExtraFieldService::new(NAME.to_owned(), true).sp;
        service.on_subscribe(ConnInner::new(42, None, None));
        let authority = install_pa_capture_authority(&service).unwrap();
        let token = authority.token().to_owned();
        let expected_peer = crate::ipc::current_linux_process_identity().unwrap();
        assert!(validate_pa_capture_authority(&token, &expected_peer));

        service.join();
        assert!(!validate_pa_capture_authority(&token, &expected_peer));
    }

    #[test]
    fn r_s11iu_pa_capture_rechecks_exact_current_recipients() {
        let _lock = PA_CAPTURE_AUTHORITY_TEST_LOCK.lock().unwrap();
        *PA_CAPTURE_AUTHORITY.lock().unwrap() = None;

        let service = EmptyExtraFieldService::new(NAME.to_owned(), true).sp;
        service.on_subscribe(ConnInner::new(42, None, None));
        let authority = install_pa_capture_authority(&service).unwrap();
        assert_eq!(authority.current_subscribers().unwrap(), vec![42]);

        service.on_subscribe(ConnInner::new(43, None, None));
        assert_eq!(authority.current_subscribers().unwrap(), vec![42, 43]);
        service.on_unsubscribe(42);
        assert_eq!(authority.current_subscribers().unwrap(), vec![43]);
        service.on_unsubscribe(43);
        assert!(authority.current_subscribers().is_err());

        service.on_subscribe(ConnInner::new(44, None, None));
        let successor = install_pa_capture_authority(&service).unwrap();
        assert!(authority.current_subscribers().is_err());
        assert_eq!(successor.current_subscribers().unwrap(), vec![44]);
        drop(authority);
        assert_eq!(successor.current_subscribers().unwrap(), vec![44]);
    }

    #[test]
    fn r_s11iu_pa_capture_authority_requires_a_positive_subscriber_id() {
        let _lock = PA_CAPTURE_AUTHORITY_TEST_LOCK.lock().unwrap();
        *PA_CAPTURE_AUTHORITY.lock().unwrap() = None;

        let service = EmptyExtraFieldService::new(NAME.to_owned(), true).sp;
        assert!(install_pa_capture_authority(&service).is_err());
        service.on_subscribe(ConnInner::new(0, None, None));
        service.on_subscribe(ConnInner::new(-7, None, None));
        assert!(install_pa_capture_authority(&service).is_err());
    }

    /// Asks both kinds of service for a recording and reads which device each requests from the
    /// capture process. The subscriber is no session, and that must not matter.
    #[tokio::test(flavor = "current_thread")]
    async fn a_host_records_the_system_sound_and_a_viewer_the_microphone() {
        use hbb_common::tokio::time::timeout;

        let _lock = PA_CAPTURE_AUTHORITY_TEST_LOCK.lock().unwrap();
        let mut capture_process = crate::ipc::new_listener("_pa").await.unwrap();
        let system_sound = Config::get_option("audio-input");
        set_voice_call_input_device("a microphone".to_owned());
        for (service, device) in [
            (new(), system_sound.as_str()),
            (new_for_viewer(), "a microphone"),
        ] {
            service.on_subscribe(ConnInner::new(42, None, None));
            let request = timeout(std::time::Duration::from_secs(5), async {
                let stream = capture_process.next().await.unwrap().unwrap();
                let mut stream = crate::ipc::Connection::new_pulse_audio(stream);
                stream.next_pulse_audio_request_timeout(1_000).await
            });
            let crate::ipc::LinuxPulseAudioIpcRequest::StartCapture { source, .. } =
                request.await.unwrap().unwrap().unwrap();
            assert_eq!(source, device);
            service.on_unsubscribe(42);
            service.join();
        }
        VOICE_CALL_INPUT_STATE.lock().unwrap().device = None;
    }

    #[test]
    fn a_call_changes_neither_the_device_nor_the_recording_of_the_system_sound() {
        let device = Recording::SystemSound.device();
        let revision = DEVICE_REVISION.load(Ordering::SeqCst);
        let call = acquire_voice_call_input(Some("a microphone".to_owned())).unwrap();
        assert_ne!(DEVICE_REVISION.load(Ordering::SeqCst), revision);
        assert_eq!(Recording::Microphone.device(), "a microphone");
        assert_eq!(Recording::SystemSound.device(), device);
        // One recording at a time: the system sound makes room for the call.
        assert!(Recording::SystemSound.is_paused() && !Recording::Microphone.is_paused());
        drop(call);
        assert!(!Recording::SystemSound.is_paused());
        assert_eq!(Recording::Microphone.device(), device);
    }

    #[test]
    fn r_s11e83_voice_call_input_remains_selected_until_the_final_owner_releases() {
        let mut state = VoiceCallInputState::default();

        assert_eq!(state.acquire(Some("first".to_owned())), Ok(true));
        assert_eq!(state.owners, 1);
        assert_eq!(state.device.as_deref(), Some("first"));

        assert_eq!(state.acquire(Some("second".to_owned())), Ok(false));
        assert_eq!(state.owners, 2);
        assert_eq!(state.device.as_deref(), Some("first"));

        assert!(state.select_device("operator-selected".to_owned()));
        assert_eq!(state.release(), Ok(false));
        assert_eq!(state.owners, 1);
        assert_eq!(state.device.as_deref(), Some("operator-selected"));

        assert_eq!(state.release(), Ok(true));
        assert_eq!(state.owners, 0);
        assert_eq!(state.device, None);
    }

    #[test]
    fn r_s11e83_voice_call_input_owner_count_fails_closed() {
        let mut state = VoiceCallInputState::default();
        assert_eq!(
            state.release(),
            Err("voice-call input owner count underflow")
        );

        state.owners = usize::MAX;
        state.device = Some("unchanged".to_owned());
        assert_eq!(
            state.acquire(Some("replacement".to_owned())),
            Err("voice-call input owner count exhausted")
        );
        assert_eq!(state.owners, usize::MAX);
        assert_eq!(state.device.as_deref(), Some("unchanged"));
    }
}

// Noise(Zero) Gate Attack Time
// every audio data length is set to 480
// MAX_AUDIO_ZERO_COUNT=800 is similar as Gate Attack Time 3~5s(Linux) || 6~8s(Windows)
const MAX_AUDIO_ZERO_COUNT: u16 = 800;

/// Encodes the frames of one recording until it has been silent for a while.
struct FrameEncoder {
    opus: Encoder,
    zero_count: u16,
}

impl FrameEncoder {
    fn new(sample_rate: u32, channels: magnum_opus::Channels) -> ResultType<Self> {
        Ok(Self {
            opus: Encoder::new(sample_rate, channels, LowDelay)?,
            zero_count: 0,
        })
    }

    fn encode(&mut self, data: &[f32], mut send: impl FnMut(Message)) {
        if data.iter().any(|x| *x != 0.) {
            self.zero_count = 0;
        } else {
            if self.zero_count > MAX_AUDIO_ZERO_COUNT {
                if self.zero_count == MAX_AUDIO_ZERO_COUNT + 1 {
                    log::debug!("Audio Zero Gate Attack");
                    self.zero_count += 1;
                }
                return;
            }
            self.zero_count += 1;
        }
        #[cfg(target_os = "android")]
        {
            // the permitted opus data size are 120, 240, 480, 960, 1920, and 2880
            // if data size is bigger than BATCH_SIZE, AND is an integer multiple of BATCH_SIZE
            // then upload in batches
            const BATCH_SIZE: usize = 960;
            let input_size = data.len();
            if input_size > BATCH_SIZE && input_size % BATCH_SIZE == 0 {
                let n = input_size / BATCH_SIZE;
                for i in 0..n {
                    self.encode_frame(
                        &data[i * BATCH_SIZE..(i + 1) * BATCH_SIZE],
                        BATCH_SIZE,
                        &mut send,
                    );
                }
            } else {
                log::debug!("invalid audio data size:{} ", input_size);
            }
        }
        #[cfg(not(target_os = "android"))]
        self.encode_frame(data, data.len() * 6, &mut send);
    }

    fn encode_frame(&mut self, data: &[f32], max_size: usize, send: &mut impl FnMut(Message)) {
        if let Ok(data) = self.opus.encode_vec_float(data, max_size) {
            let mut msg_out = Message::new();
            msg_out.set_audio_frame(AudioFrame {
                data: data.into(),
                ..Default::default()
            });
            send(msg_out);
        }
    }
}
