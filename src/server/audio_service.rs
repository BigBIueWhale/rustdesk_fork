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
#[cfg(not(any(target_os = "linux", target_os = "android")))]
use std::sync::atomic::AtomicBool;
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
    static ref MICROPHONE: GenericService = start("voice-call", Recording::AcceptedCalls);
}

/// What an audio service records, from its creation to its end. Each service has a recorder of its own,
/// so its listeners can hear nothing else.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Recording {
    /// What the computer plays, or the input that its owner selected instead.
    SystemSound,
    /// The input that voice calls use, for the calls that this computer accepted.
    AcceptedCalls,
    /// The input that voice calls use, for the calls that this computer made.
    OwnCalls,
}

impl Recording {
    fn is_microphone(self) -> bool {
        self != Self::SystemSound
    }

    #[cfg(not(target_os = "android"))]
    fn device(self) -> String {
        let for_calls = if self.is_microphone() {
            get_voice_call_input_device()
        } else {
            None
        };
        for_calls.unwrap_or_else(|| Config::get_option("audio-input"))
    }
}

#[derive(Default)]
struct VoiceCallInputState {
    device: Option<String>,
    owners: usize,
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

    fn stop_listening(&mut self) {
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
    /// One for each recording that is open now.
    static ref PA_CAPTURE_AUTHORITIES: Mutex<Vec<PaCaptureAuthority>> = Default::default();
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
        let registry = PA_CAPTURE_AUTHORITIES.lock().unwrap();
        let authority = pa_capture_authority(&registry, &self.token)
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
        PA_CAPTURE_AUTHORITIES
            .lock()
            .unwrap()
            .retain(|authority| authority.token != self.token);
    }
}

#[cfg(target_os = "linux")]
fn pa_capture_authority<'a>(
    registry: &'a [PaCaptureAuthority],
    token: &str,
) -> Option<&'a PaCaptureAuthority> {
    registry
        .iter()
        .find(|authority| token_eq(&authority.token, token))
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
    PA_CAPTURE_AUTHORITIES.lock().unwrap().push(PaCaptureAuthority {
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

/// Somebody who hears one recording, with everything that the program has between him and the sound server.
#[cfg(all(test, target_os = "linux"))]
pub(crate) struct NativeListener {
    service: GenericService,
    heard: super::connection::AudioEgressReceiver,
    decoder: magnum_opus::Decoder,
}

#[cfg(all(test, target_os = "linux"))]
impl NativeListener {
    const ID: i32 = 42;

    pub(crate) fn new() -> Self {
        let (sender, heard) = super::connection::audio_egress_channel();
        let service = EmptyExtraFieldService::new(NAME.to_owned(), true).sp;
        service.on_subscribe(ConnInner::with_audio(Self::ID, None, None, Some(sender)));
        let decoder = magnum_opus::Decoder::new(crate::platform::PA_SAMPLE_RATE, Stereo).unwrap();
        Self { service, heard, decoder }
    }

    /// Records until nobody listens any more.
    pub(crate) fn record<T>(
        &self,
        is_call: bool,
        stream: crate::ipc::ConnectionTmpl<T>,
    ) -> impl std::future::Future<Output = ResultType<()>>
    where
        T: hbb_common::tokio::io::AsyncRead
            + hbb_common::tokio::io::AsyncWrite
            + std::marker::Unpin
            + std::os::unix::io::AsRawFd,
    {
        let service = self.service.clone();
        let recording = if is_call { Recording::AcceptedCalls } else { Recording::SystemSound };
        async move { recorder::record(&service, recording, stream).await }
    }

    /// One channel of the next piece of sound.
    pub(crate) async fn hear(&mut self) -> Vec<f32> {
        loop {
            let (_, message) = self.heard.recv().await.unwrap();
            if let Some(message::Union::AudioFrame(frame)) = &message.union {
                let mut samples = vec![0.; AUDIO_DATA_SIZE_U8];
                let count = self.decoder.decode_float(&frame.data, &mut samples, false).unwrap();
                return samples[..2 * count].chunks_exact(2).map(|both| both[0]).collect();
            }
        }
    }

    /// As at the end of a call (`VoiceCallInputLease`).
    pub(crate) fn leave(&self) {
        self.service.on_unsubscribe(Self::ID);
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
    pa_capture_authority(&PA_CAPTURE_AUTHORITIES.lock().unwrap(), token)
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
    start(NAME, Recording::OwnCalls)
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
    GenericService::run(&svc.clone(), move |sp| recorder::run(sp, recording));
    svc.sp
}

#[cfg(all(test, target_os = "linux"))]
pub(super) fn microphone_listeners() -> Vec<i32> {
    MICROPHONE.subscriber_ids()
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

/// Admits the listeners that joined since the last time and tells them the format. A listener gets no
/// sound before that. Only the thread that sends the sound calls this.
///
/// A recording of the microphone ends when somebody joins, and the next one starts for all. So nobody
/// hears what was said before the own call, whatever the recorder and the queues still hold.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn admit_listeners(sp: &GenericService) -> ResultType<bool> {
    let mut joined = false;
    sp.snapshot(|listeners| {
        listeners.send(create_format_msg(crate::platform::PA_SAMPLE_RATE, 2));
        joined = true;
        Ok(())
    })?;
    Ok(joined)
}

#[cfg(target_os = "linux")]
#[path = "audio_service/linux.rs"]
mod recorder;
#[cfg(target_os = "android")]
#[path = "audio_service/android.rs"]
mod recorder;
#[cfg(all(test, target_os = "linux"))]
#[path = "audio_service/android.rs"]
mod android_recorder;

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
    use crate::sound_device::{Advice, DeviceWatch};
    use std::time::Instant;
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
        /// The input that was chosen, or nothing for the default.
        device: Option<String>,
        /// The device that the stream records.
        watch: DeviceWatch,
        /// What the log said last about a device that does not open.
        error: String,
    }

    impl super::service::Reset for State {
        fn reset(&mut self) {
            self.close();
        }
    }

    impl State {
        fn close(&mut self) {
            self.stream = None;
            self.watch.uses_none();
        }

        fn open(&mut self, sp: &GenericService, recording: Recording, device: &str) -> ResultType<()> {
            self.close();
            match play(sp, recording, device, &mut self.watch) {
                Ok(stream) => {
                    self.stream = stream;
                    self.error.clear();
                    Ok(())
                }
                Err(err) => {
                    self.watch.uses_none();
                    Err(err)
                }
            }
        }

        /// The device can go away and come back, or another one can become the default.
        fn follow_device(&mut self, sp: &GenericService, recording: Recording) {
            let Some(device) = self.device.clone() else {
                return;
            };
            if !self.watch.is_due(Instant::now()) {
                return;
            }
            let present = choose_device(recording, &device)
                .ok()
                .flatten()
                .and_then(|source| source.device.name().ok());
            match self.watch.advice(present.as_deref()) {
                Advice::Keep => {}
                Advice::Close => self.close(),
                Advice::Open => match self.open(sp, recording, &device) {
                    Ok(()) => {
                        if let Some((_, format)) = &self.stream {
                            sp.send_shared(format.clone());
                        }
                    }
                    Err(err) => {
                        let err = err.to_string();
                        if self.error != err {
                            log::error!("The sound device does not open: {err}");
                            self.error = err;
                        }
                    }
                },
            }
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
                state.close();
                sp.snapshot(|_sps: ServiceSwap<_>| Ok(()))?;
                match state.open(&sp, recording, &device) {
                    Ok(()) => {}
                    // The next call of this function tries again. The system sound waits for another
                    // listener or device instead: many computers have no sound device at all.
                    Err(err) if recording.is_microphone() => return Err(err),
                    Err(err) => log::error!("The system sound is not recorded: {err}"),
                }
                state.device = Some(device);
                if let Some((_, format)) = &state.stream {
                    sp.send_shared(format.clone());
                }
            }
            state.revision = revision;
        }
        state.follow_device(&sp, recording);
        sp.snapshot(|sps| {
            if state.stream.is_none() {
                if let Some(device) = state.device.clone() {
                    state.open(&sp, recording, &device)?;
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

    struct Source {
        device: Device,
        /// Windows records what an output plays.
        is_output: bool,
    }

    impl Source {
        fn format(&self) -> ResultType<SupportedStreamConfig> {
            let format = if self.is_output {
                self.device.default_output_config()
            } else {
                self.device.default_input_config()
            };
            format.map_err(|e| anyhow!(e)).with_context(|| "Failed to get the format of the sound device")
        }
    }

    /// The device that plays the computer's sound, or nothing where that cannot be recorded. The
    /// default input is no substitute: it is the microphone, and only a call may send that.
    #[cfg(feature = "screencapturekit")]
    fn get_system_sound() -> ResultType<Option<Source>> {
        if !is_screen_capture_kit_available() {
            return Ok(None);
        }
        let device = HOST_SCREEN_CAPTURE_KIT
            .as_ref()?
            .default_input_device()
            .with_context(|| "Failed to get default input device for loopback")?;
        Ok(Some(Source { device, is_output: false }))
    }

    #[cfg(windows)]
    fn get_system_sound() -> ResultType<Option<Source>> {
        let device = HOST
            .default_output_device()
            .with_context(|| "Failed to get default output device for loopback")?;
        Ok(Some(Source { device, is_output: true }))
    }

    #[cfg(not(any(windows, feature = "screencapturekit")))]
    fn get_system_sound() -> ResultType<Option<Source>> {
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

    fn choose_device(recording: Recording, name: &str) -> ResultType<Option<Source>> {
        let named = if name.is_empty() {
            None
        } else {
            find_device(name)?
        };
        let device = match (named, recording) {
            (Some(device), _) => device,
            (None, Recording::SystemSound) if name.is_empty() => return get_system_sound(),
            (None, Recording::SystemSound) => bail!("the selected audio input is not available"),
            (None, Recording::AcceptedCalls | Recording::OwnCalls) => HOST
                .default_input_device()
                .with_context(|| "Failed to get default input device")?,
        };
        Ok(Some(Source { device, is_output: false }))
    }

    fn play(
        sp: &GenericService,
        recording: Recording,
        device: &str,
        watch: &mut DeviceWatch,
    ) -> ResultType<Option<(Box<dyn StreamTrait>, Arc<Message>)>> {
        use cpal::SampleFormat::*;
        let Some(source) = choose_device(recording, device)? else {
            log::warn!("This computer cannot record its own sound");
            return Ok(None);
        };
        let config = source.format()?;
        let device = source.device;
        let name = device.name().unwrap_or_default();
        log::info!("Recording the sound of {name}: {config:?}");
        let ended = watch.uses(name);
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
            I8 => build_input_stream::<i8>(device, &config, sp, sample_rate, ch, ended)?,
            I16 => build_input_stream::<i16>(device, &config, sp, sample_rate, ch, ended)?,
            I32 => build_input_stream::<i32>(device, &config, sp, sample_rate, ch, ended)?,
            I64 => build_input_stream::<i64>(device, &config, sp, sample_rate, ch, ended)?,
            U8 => build_input_stream::<u8>(device, &config, sp, sample_rate, ch, ended)?,
            U16 => build_input_stream::<u16>(device, &config, sp, sample_rate, ch, ended)?,
            U32 => build_input_stream::<u32>(device, &config, sp, sample_rate, ch, ended)?,
            U64 => build_input_stream::<u64>(device, &config, sp, sample_rate, ch, ended)?,
            F32 => build_input_stream::<f32>(device, &config, sp, sample_rate, ch, ended)?,
            F64 => build_input_stream::<f64>(device, &config, sp, sample_rate, ch, ended)?,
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
        ended: Arc<AtomicBool>,
    ) -> ResultType<cpal::Stream>
    where
        T: cpal::SizedSample,
        f32: cpal::FromSample<T>,
    {
        let err_fn = move |err| {
            // The stream is opened again, see `follow_device`.
            if !ended.swap(true, Ordering::AcqRel) {
                log::warn!("The recording of the sound ended: {err}");
            }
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
                pending.extend(data.iter().map(|sample| sample.to_sample::<f32>()));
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
        PA_CAPTURE_AUTHORITIES.lock().unwrap().clear();

        let expected_peer = crate::ipc::current_linux_process_identity().unwrap();
        assert!(!validate_pa_capture_authority("", &expected_peer));
        assert!(!validate_pa_capture_authority("wrong", &expected_peer));

        let service = EmptyExtraFieldService::new(NAME.to_owned(), true).sp;
        service.on_subscribe(ConnInner::new(42, None, None));
        let authority = install_pa_capture_authority(&service).unwrap();
        let token = authority.token().to_owned();
        let authority_snapshot =
            pa_capture_authority(&PA_CAPTURE_AUTHORITIES.lock().unwrap(), &token)
                .unwrap()
                .clone();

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
        PA_CAPTURE_AUTHORITIES.lock().unwrap().clear();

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
        PA_CAPTURE_AUTHORITIES.lock().unwrap().clear();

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
        assert_eq!(successor.current_subscribers().unwrap(), vec![44]);
        drop(authority);
        assert_eq!(successor.current_subscribers().unwrap(), vec![44]);
    }

    #[test]
    fn two_recordings_are_authorized_at_once_and_end_apart() {
        let _lock = PA_CAPTURE_AUTHORITY_TEST_LOCK.lock().unwrap();
        PA_CAPTURE_AUTHORITIES.lock().unwrap().clear();

        let peer = crate::ipc::current_linux_process_identity().unwrap();
        let open = |id| {
            let service = EmptyExtraFieldService::new(NAME.to_owned(), true).sp;
            service.on_subscribe(ConnInner::new(id, None, None));
            install_pa_capture_authority(&service).unwrap()
        };
        let system_sound = open(42);
        let microphone = open(43);
        assert_ne!(system_sound.token(), microphone.token());
        assert!(validate_pa_capture_authority(system_sound.token(), &peer));
        assert!(validate_pa_capture_authority(microphone.token(), &peer));
        assert_eq!(system_sound.current_subscribers().unwrap(), vec![42]);
        assert_eq!(microphone.current_subscribers().unwrap(), vec![43]);

        let ended = microphone.token().to_owned();
        drop(microphone);
        assert!(!validate_pa_capture_authority(&ended, &peer));
        assert_eq!(system_sound.current_subscribers().unwrap(), vec![42]);
    }

    #[test]
    fn r_s11iu_pa_capture_authority_requires_a_positive_subscriber_id() {
        let _lock = PA_CAPTURE_AUTHORITY_TEST_LOCK.lock().unwrap();
        PA_CAPTURE_AUTHORITIES.lock().unwrap().clear();

        let service = EmptyExtraFieldService::new(NAME.to_owned(), true).sp;
        assert!(install_pa_capture_authority(&service).is_err());
        service.on_subscribe(ConnInner::new(0, None, None));
        service.on_subscribe(ConnInner::new(-7, None, None));
        assert!(install_pa_capture_authority(&service).is_err());
    }

    type Capture = crate::ipc::ConnectionTmpl<tokio::net::UnixStream>;

    /// A recording for `service`, and the end of its stream where the test plays the capture process.
    fn open(
        service: &GenericService,
        recording: Recording,
    ) -> (
        impl std::future::Future<Output = ResultType<()>> + '_,
        Capture,
    ) {
        let (stream, capture) = tokio::net::UnixStream::pair().unwrap();
        (
            recorder::record(service, recording, Capture::new_pulse_audio(stream)),
            Capture::new_pulse_audio(capture),
        )
    }

    async fn requested_device(capture: &mut Capture) -> String {
        let request = capture.next_pulse_audio_request_timeout(5_000).await;
        let crate::ipc::LinuxPulseAudioIpcRequest::StartCapture { source, .. } =
            request.unwrap().unwrap();
        source
    }

    /// Delivers one frame of sound, unless the recording has ended.
    async fn play(capture: &mut Capture) {
        let sample = 0.25f32.to_ne_bytes();
        let frame = sample.repeat(AUDIO_DATA_SIZE_U8 / sample.len());
        capture
            .send_pulse_audio_frame_timeout(frame.into(), 1_000)
            .await
            .ok();
    }

    fn listener(service: &GenericService, id: i32) -> connection::AudioEgressReceiver {
        let (sender, receiver) = connection::audio_egress_channel();
        service.on_subscribe(ConnInner::with_audio(id, None, None, Some(sender)));
        receiver
    }

    async fn hears(listener: &mut connection::AudioEgressReceiver) -> bool {
        let wait = std::time::Duration::from_millis(300);
        while let Ok(Some((_, message))) = tokio::time::timeout(wait, listener.recv()).await {
            if matches!(message.union, Some(message::Union::AudioFrame(_))) {
                return true;
            }
        }
        false
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_host_records_the_system_sound_and_a_viewer_the_microphone() {
        let _lock = PA_CAPTURE_AUTHORITY_TEST_LOCK.lock().unwrap();
        let system_sound = Config::get_option("audio-input");
        set_voice_call_input_device("a microphone".to_owned());
        for (recording, device) in [
            (Recording::SystemSound, system_sound.as_str()),
            (Recording::AcceptedCalls, "a microphone"),
            (Recording::OwnCalls, "a microphone"),
        ] {
            let service = EmptyExtraFieldService::new(NAME.to_owned(), true).sp;
            let _listener = listener(&service, 42);
            let (recording, mut capture) = open(&service, recording);
            let script = async move { assert_eq!(requested_device(&mut capture).await, device) };
            let (ended, ()) = tokio::join!(recording, script);
            assert!(ended.is_err(), "the capture process left");
        }
        VOICE_CALL_INPUT_STATE.lock().unwrap().device = None;
    }

    /// The peer of a second call gets nothing from a recording that began before that call, which ends when
    /// he comes. The next recording is for both.
    #[tokio::test(flavor = "current_thread")]
    async fn nobody_hears_the_microphone_from_before_the_own_call() {
        let _lock = PA_CAPTURE_AUTHORITY_TEST_LOCK.lock().unwrap();
        set_voice_call_input_device("a microphone".to_owned());
        let service = EmptyExtraFieldService::new(NAME.to_owned(), true).sp;
        let mut first = listener(&service, 42);

        let (recording, mut capture) = open(&service, Recording::AcceptedCalls);
        let script = async {
            requested_device(&mut capture).await;
            play(&mut capture).await;
            assert!(hears(&mut first).await);
            let mut second = listener(&service, 43);
            play(&mut capture).await;
            play(&mut capture).await;
            assert!(!hears(&mut second).await);
            while hears(&mut first).await {}
            second
        };
        let (ended, mut second) = tokio::join!(recording, script);
        ended.unwrap();

        let (recording, mut capture) = open(&service, Recording::AcceptedCalls);
        let script = async {
            requested_device(&mut capture).await;
            play(&mut capture).await;
            assert!(hears(&mut first).await && hears(&mut second).await);
            // The same peer hangs up and calls again. That is another call.
            service.on_unsubscribe(43);
            let mut second = listener(&service, 43);
            play(&mut capture).await;
            play(&mut capture).await;
            assert!(!hears(&mut second).await);
        };
        let (ended, ()) = tokio::join!(recording, script);
        ended.unwrap();
        VOICE_CALL_INPUT_STATE.lock().unwrap().device = None;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_new_session_does_not_interrupt_the_system_sound() {
        let _lock = PA_CAPTURE_AUTHORITY_TEST_LOCK.lock().unwrap();
        let service = &EmptyExtraFieldService::new(NAME.to_owned(), true).sp;
        let mut first = listener(service, 42);
        let (recording, mut capture) = open(service, Recording::SystemSound);
        let script = async move {
            requested_device(&mut capture).await;
            play(&mut capture).await;
            assert!(hears(&mut first).await);
            let mut second = listener(service, 43);
            // The recording admits a listener between two frames.
            play(&mut capture).await;
            play(&mut capture).await;
            assert!(hears(&mut first).await && hears(&mut second).await);
        };
        let (ended, ()) = tokio::join!(recording, script);
        assert!(ended.is_err(), "the capture process left");
    }

    /// The capture process sees the end of its right only by the end of the stream, so this must not wait for
    /// the next sound. There is none while nothing plays and the sound server has suspended the device.
    #[tokio::test(flavor = "current_thread")]
    async fn a_recording_ends_with_its_last_listener_also_while_there_is_no_sound() {
        let _lock = PA_CAPTURE_AUTHORITY_TEST_LOCK.lock().unwrap();
        for has_ended in [false, true] {
            let service = EmptyExtraFieldService::new(NAME.to_owned(), true).sp;
            let _listeners = [listener(&service, 42), listener(&service, 43)];
            let (recording, mut capture) = open(&service, Recording::SystemSound);
            let script = async {
                let wait = std::time::Duration::from_millis(300);
                requested_device(&mut capture).await;
                service.on_unsubscribe(42);
                assert!(tokio::time::timeout(wait, capture.next_raw()).await.is_err(), "it goes on");
                match has_ended {
                    true => service.stop(),
                    false => service.on_unsubscribe(43),
                }
                assert!(tokio::time::timeout(wait, capture.next_raw()).await.unwrap().is_err());
            };
            let (ended, ()) = tokio::join!(recording, script);
            ended.unwrap();
        }
    }

    /// The right can be gone although nobody has left, for example with the connection of a session. No event tells
    /// of that, so the recording looks after each frame, and once a second while there is none.
    #[tokio::test(flavor = "current_thread")]
    async fn a_recording_without_its_right_ends_also_without_an_event_and_without_sound() {
        let _lock = PA_CAPTURE_AUTHORITY_TEST_LOCK.lock().unwrap();
        for plays in [true, false] {
            let service = EmptyExtraFieldService::new(NAME.to_owned(), true).sp;
            let _listener = listener(&service, 42);
            let (recording, mut capture) = open(&service, Recording::SystemSound);
            let script = async {
                requested_device(&mut capture).await;
                // Until the recording waits for sound.
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                PA_CAPTURE_AUTHORITIES.lock().unwrap().clear();
                if plays {
                    play(&mut capture).await;
                }
                let wait = std::time::Duration::from_millis(if plays { 300 } else { 1_500 });
                assert!(tokio::time::timeout(wait, capture.next_raw()).await.unwrap().is_err());
            };
            let (ended, ()) = tokio::join!(recording, script);
            assert!(ended.is_err());
        }
    }

    /// Runs the recording of an Android phone on a thread, with a recorder that delivers a frame for each
    /// `true` and is stopped by `false`. It is open as long as its sender accepts either. Each time that it
    /// waits for the next frame, it says so: whoever joins or leaves then is noticed after that frame.
    #[tokio::test]
    async fn an_android_phone_records_only_while_the_same_peers_listen() {
        use std::{sync::mpsc, thread, time::Duration};

        let service = EmptyExtraFieldService::new(NAME.to_owned(), true).sp;
        let start = |recording| {
            let (opened, recorder) = mpsc::channel();
            let (waits, waiting) = mpsc::channel();
            let service = service.clone();
            // Android hears of the call only after the first attempt.
            let attempts = std::cell::Cell::new(0);
            let thread = thread::spawn(move || {
                android_recorder::record(
                    &service,
                    recording,
                    || {
                        attempts.set(attempts.get() + 1);
                        if attempts.get() == 1 {
                            return Ok(None);
                        }
                        let (sound, sounds) = mpsc::channel();
                        opened.send(sound).unwrap();
                        Ok(Some(sounds))
                    },
                    |sounds: &mut mpsc::Receiver<bool>, frame| {
                        waits.send(()).unwrap();
                        frame.copy_from_slice(&0.25f32.to_ne_bytes().repeat(frame.len() / 4));
                        Ok(sounds.recv().unwrap())
                    },
                )
                .unwrap();
            });
            let sound = recorder.recv_timeout(Duration::from_secs(5)).unwrap();
            let next_frame = move || waiting.recv_timeout(Duration::from_secs(5)).unwrap();
            next_frame();
            (thread, sound, next_frame)
        };

        // A second caller ends the recording and hears nothing of it. The next one is for both.
        let mut first = listener(&service, 42);
        let (recording, sound, next_frame) = start(Recording::AcceptedCalls);
        sound.send(true).unwrap();
        assert!(hears(&mut first).await);
        next_frame();
        let mut second = listener(&service, 43);
        sound.send(true).unwrap();
        assert!(hears(&mut first).await && !hears(&mut second).await);
        recording.join().unwrap();
        assert!(sound.send(true).is_err());
        let (recording, sound, next_frame) = start(Recording::AcceptedCalls);
        sound.send(true).unwrap();
        assert!(hears(&mut first).await && hears(&mut second).await);

        // The peer that is left keeps the recorder open, and the last one closes it.
        next_frame();
        service.on_unsubscribe(42);
        sound.send(true).unwrap();
        assert!(hears(&mut second).await && !hears(&mut first).await);
        next_frame();
        service.on_unsubscribe(43);
        sound.send(true).unwrap();
        recording.join().unwrap();
        assert!(sound.send(true).is_err() && !hears(&mut second).await);

        // Another session does not interrupt the system sound, but the Android side can stop it.
        let mut first = listener(&service, 44);
        let (recording, sound, _next_frame) = start(Recording::SystemSound);
        sound.send(true).unwrap();
        assert!(hears(&mut first).await);
        let mut second = listener(&service, 45);
        sound.send(true).unwrap();
        sound.send(true).unwrap();
        assert!(hears(&mut first).await && hears(&mut second).await);
        sound.send(false).unwrap();
        recording.join().unwrap();
        assert!(sound.send(true).is_err());
    }

    #[test]
    fn a_call_changes_neither_the_device_nor_the_recording_of_the_system_sound() {
        let _lock = PA_CAPTURE_AUTHORITY_TEST_LOCK.lock().unwrap();
        let device = Recording::SystemSound.device();
        let revision = DEVICE_REVISION.load(Ordering::SeqCst);
        let call = acquire_voice_call_input(Some("a microphone".to_owned())).unwrap();
        assert_ne!(DEVICE_REVISION.load(Ordering::SeqCst), revision);
        for microphone in [Recording::AcceptedCalls, Recording::OwnCalls] {
            assert_eq!(microphone.device(), "a microphone");
        }
        assert_eq!(Recording::SystemSound.device(), device);
        drop(call);
        assert_eq!(Recording::AcceptedCalls.device(), device);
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

    fn encode(&mut self, data: &[f32], send: impl FnOnce(Message)) {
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
        if let Ok(data) = self.opus.encode_vec_float(data, data.len() * 6) {
            let mut msg_out = Message::new();
            msg_out.set_audio_frame(AudioFrame {
                data: data.into(),
                ..Default::default()
            });
            send(msg_out);
        }
    }
}
