// 24FPS (actually 23.976FPS) is what video professionals ages ago determined to be the
// slowest playback rate that still looks smooth enough to feel real.
// Our eyes can see a slight difference and even though 30FPS actually shows
// more information and is more realistic.
// 60FPS is commonly used in game, teamviewer 12 support this for video editing user.

// how to capture with mouse cursor:
// https://docs.microsoft.com/zh-cn/windows/win32/direct3ddxgi/desktop-dup-api?redirectedfrom=MSDN

// RECORD: The following Project has implemented audio capture, hardware codec and mouse cursor drawn.
// https://github.com/PHZ76/DesktopSharing

// dxgi memory leak issue
// https://stackoverflow.com/questions/47801238/memory-leak-in-creating-direct2d-device
// but per my test, it is more related to AcquireNextFrame,
// https://forums.developer.nvidia.com/t/dxgi-outputduplication-memory-leak-when-using-nv-but-not-amd-drivers/108582

// to-do:
// https://slhck.info/video/2017/03/01/rate-control.html

use super::{display_service::check_display_changed, service::ServiceTmpl, video_qos::VideoQoS, *};
#[path = "video_qos_apply.rs"]
mod qos_apply;
use qos_apply::check_qos;
#[path = "screenshot_png.rs"]
mod screenshot_png;
use screenshot_png::BoundedScreenshotPng;
use super::capture_health;
use super::capture_memory::{CaptureMemory, DoesNotFit, Need};
use super::incoming_recording::{IncomingRecording, RecordingWorkers};
#[cfg(test)]
mod capture_stop_tests;
#[cfg(all(test, target_os = "linux"))]
mod unreadable_tests;
#[cfg(all(test, target_os = "linux"))]
mod incoming_recording_tests;
#[cfg(all(test, target_os = "linux"))]
mod recording_only_tests;
#[cfg(target_os = "linux")]
use crate::common::SimpleCallOnReturn;
#[cfg(target_os = "linux")]
use crate::platform::linux::is_x11;
use crate::privacy_mode::{get_privacy_mode_conn_id, INVALID_PRIVACY_MODE_CONN_ID};
#[cfg(windows)]
use crate::{
    platform::windows::is_process_consent_running,
    privacy_mode::{is_current_privacy_mode_impl, PRIVACY_MODE_IMPL_WIN_MAG},
    ui_interface::is_installed,
};
use hbb_common::{anyhow::anyhow, config};
#[cfg(feature = "hwcodec")]
use scrap::hwcodec::{HwRamEncoder, HwRamEncoderConfig};
#[cfg(feature = "vram")]
use scrap::vram::{VRamEncoder, VRamEncoderConfig};
// R-X9 (slices 2-4): `Capturer` is now used on ALL platforms in `create_capturer` — the
// Windows portable-service capture route was excised, so the direct `Capturer::new` path
// (formerly the `#[cfg(not(windows))]` arm) is unconditional. The import was previously
// `#[cfg(not(windows))]`-gated because Windows went through portable_service::client; it is
// valid on Windows (the deleted portable_service.rs used `scrap::Capturer` there too).
use scrap::Capturer;
use scrap::{
    codec::{Decoder, Encoder, EncoderCfg},
    record::RecorderContext,
    vpxcodec::{VpxEncoderConfig, VpxVideoCodecId},
    CodecFormat, Display, EncodeInput, EncodeYuvFormat, ImageFormat, ImageRgb, ImageTexture,
    yuv_samples, Pixfmt, TraitCapturer, TraitPixelBuffer,
};
#[cfg(windows)]
use std::sync::Once;
use std::{
    collections::{HashMap, HashSet},
    io::ErrorKind::WouldBlock,
    ops::{ControlFlow, Deref, DerefMut},
    sync::{Arc, Condvar, Mutex, OnceLock, Weak},
    time::{self, Duration, Instant},
};

pub const OPTION_REFRESH: &'static str = "refresh";
/// A viewer has lost frames that the next ones depend on. The capture and the encoder go on.
pub const OPTION_KEY_FRAME: &'static str = "key-frame";
/// A key frame for one viewer is a large frame for all of them.
const KEY_FRAME_INTERVAL: Duration = Duration::from_secs(1);

const MAX_VIDEO_FRAME_ACK_CONTROLLERS: usize = 64;
const MAX_SCREENSHOT_REQUEST_OWNERS: usize = 64;
const SCREENSHOT_ENCODE_QUEUE_CAPACITY: usize = 2;

pub(super) fn presentation_trace_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        std::env::var("RUSTDESK_PRESENTATION_TRACE")
            .as_deref()
            .map_or(false, |value| value == "1")
    })
}

struct PresentationVideoTrace {
    decoder: Decoder,
    rgb: ImageRgb,
    texture: ImageTexture,
    pixelbuffer: bool,
    chroma: Option<Chroma>,
}

impl PresentationVideoTrace {
    fn new(format: CodecFormat) -> Option<Self> {
        if !presentation_trace_enabled() || !matches!(format, CodecFormat::VP8 | CodecFormat::VP9)
        {
            return None;
        }
        let decoder = Decoder::new(format, None);
        if !decoder.valid() {
            log::error!(
                "RUSTDESK_PRESENTATION_TRACE stage=server-shadow-decoder-init codec={format:?} valid=false"
            );
            return None;
        }
        Some(Self {
            decoder,
            rgb: ImageRgb::new(ImageFormat::ABGR, crate::get_dst_align_rgba()),
            texture: ImageTexture::default(),
            pixelbuffer: true,
            chroma: None,
        })
    }

    fn sample_rgba(&self) -> Option<([u8; 4], [u8; 4])> {
        let width = self.rgb.w;
        let height = self.rgb.h;
        if width == 0 || height == 0 {
            return None;
        }
        let row_bytes = width.checked_mul(4)?;
        let stride = if self.rgb.align <= 1 {
            row_bytes
        } else {
            let padding = self.rgb.align.checked_sub(1)?;
            row_bytes
                .checked_add(padding)?
                .checked_div(self.rgb.align)?
                .checked_mul(self.rgb.align)?
        };
        let y = height / 2;
        let sample = |x: usize| -> Option<[u8; 4]> {
            let offset = y.checked_mul(stride)?.checked_add(x.checked_mul(4)?)?;
            let bytes = self.rgb.raw.get(offset..offset.checked_add(4)?)?;
            Some([bytes[0], bytes[1], bytes[2], bytes[3]])
        };
        Some((
            sample(width / 4)?,
            sample(width.checked_mul(3)?.checked_div(4)?)?,
        ))
    }

    fn trace_capture(&self, display: usize, service_ms: i64, frame: &scrap::Frame<'_>) {
        let scrap::Frame::PixelBuffer(pixels) = frame else {
            log::info!(
                "RUSTDESK_PRESENTATION_TRACE stage=server-capture display={display} service_ms={service_ms} storage=texture"
            );
            return;
        };
        let Some((left, right)) = pixelbuffer_rgb_samples(pixels) else {
            log::info!(
                "RUSTDESK_PRESENTATION_TRACE stage=server-capture display={display} service_ms={service_ms} format={:?} dimensions={}x{} samples=unavailable",
                pixels.pixfmt(),
                pixels.width(),
                pixels.height()
            );
            return;
        };
        log::info!(
            "RUSTDESK_PRESENTATION_TRACE stage=server-capture display={display} service_ms={service_ms} format={:?} dimensions={}x{} left={:02x}{:02x}{:02x}{:02x} right={:02x}{:02x}{:02x}{:02x}",
            pixels.pixfmt(),
            pixels.width(),
            pixels.height(),
            left[0], left[1], left[2], left[3],
            right[0], right[1], right[2], right[3]
        );
    }

    fn trace_yuv(
        &self,
        display: usize,
        service_ms: i64,
        format: &EncodeYuvFormat,
        frame: &EncodeInput<'_>,
    ) {
        let EncodeInput::YUV(data) = frame else {
            log::info!(
                "RUSTDESK_PRESENTATION_TRACE stage=server-convert display={display} service_ms={service_ms} storage=texture"
            );
            return;
        };
        let Some((left, right)) = yuv_samples(data, format) else {
            log::info!(
                "RUSTDESK_PRESENTATION_TRACE stage=server-convert display={display} service_ms={service_ms} format={:?} dimensions={}x{} samples=unavailable",
                format.pixfmt,
                format.w,
                format.h
            );
            return;
        };
        log::info!(
            "RUSTDESK_PRESENTATION_TRACE stage=server-convert display={display} service_ms={service_ms} format={:?} dimensions={}x{} left={:02x}{:02x}{:02x} right={:02x}{:02x}{:02x}",
            format.pixfmt,
            format.w,
            format.h,
            left[0], left[1], left[2],
            right[0], right[1], right[2]
        );
    }

    fn trace_encoded(&mut self, display: usize, service_ms: i64, frame: &VideoFrame) {
        use video_frame::Union::*;
        let Some(union) = frame.union.as_ref() else {
            return;
        };
        let (codec, frames) = match union {
            Vp8s(frames) => ("VP8", frames),
            Vp9s(frames) => ("VP9", frames),
            _ => return,
        };
        let packet_count = frames.frames.len();
        let encoded_bytes = frames
            .frames
            .iter()
            .fold(0usize, |total, encoded| total.saturating_add(encoded.data.len()));
        let first_key = frames.frames.first().map_or(false, |encoded| encoded.key);
        let first_pts = frames.frames.first().map_or(-1, |encoded| encoded.pts);
        match self.decoder.handle_video_frame(
            union,
            &mut self.rgb,
            &mut self.texture,
            &mut self.pixelbuffer,
            &mut self.chroma,
        ) {
            Ok(true) => {
                if let Some((left, right)) = self.sample_rgba() {
                    log::info!(
                        "RUSTDESK_PRESENTATION_TRACE stage=server-encoded-decode display={display} service_ms={service_ms} codec={codec} packets={packet_count} bytes={encoded_bytes} first_key={first_key} first_pts={first_pts} dimensions={}x{} left={:02x}{:02x}{:02x}{:02x} right={:02x}{:02x}{:02x}{:02x}",
                        self.rgb.w,
                        self.rgb.h,
                        left[0], left[1], left[2], left[3],
                        right[0], right[1], right[2], right[3]
                    );
                } else {
                    log::info!(
                        "RUSTDESK_PRESENTATION_TRACE stage=server-encoded-decode display={display} service_ms={service_ms} codec={codec} packets={packet_count} bytes={encoded_bytes} first_key={first_key} first_pts={first_pts} samples=unavailable"
                    );
                }
            }
            Ok(false) => log::info!(
                "RUSTDESK_PRESENTATION_TRACE stage=server-encoded-decode display={display} service_ms={service_ms} codec={codec} packets={packet_count} bytes={encoded_bytes} first_key={first_key} first_pts={first_pts} output=none"
            ),
            Err(error) => log::error!(
                "RUSTDESK_PRESENTATION_TRACE stage=server-encoded-decode display={display} service_ms={service_ms} codec={codec} packets={packet_count} bytes={encoded_bytes} first_key={first_key} first_pts={first_pts} error={error}"
            ),
        }
    }
}

fn pixelbuffer_rgb_samples(pixels: &scrap::PixelBuffer<'_>) -> Option<([u8; 4], [u8; 4])> {
    let width = pixels.width();
    let height = pixels.height();
    let stride = pixels.stride();
    if width == 0 || height == 0 {
        return None;
    }
    let data = pixels.data();
    let y = height / 2;
    let sample = |x: usize| -> Option<[u8; 4]> {
        let bytes_per_pixel = pixels.pixfmt().bytes_per_pixel();
        let offset = y
            .checked_mul(stride)?
            .checked_add(x.checked_mul(bytes_per_pixel)?)?;
        match pixels.pixfmt() {
            Pixfmt::BGRA => {
                let value = data.get(offset..offset.checked_add(4)?)?;
                Some([value[2], value[1], value[0], value[3]])
            }
            Pixfmt::RGBA => {
                let value = data.get(offset..offset.checked_add(4)?)?;
                Some([value[0], value[1], value[2], value[3]])
            }
            Pixfmt::RGB565LE => {
                let value = data.get(offset..offset.checked_add(2)?)?;
                let packed = u16::from_le_bytes([value[0], value[1]]);
                let red = ((packed >> 11) & 0x1f) as u8;
                let green = ((packed >> 5) & 0x3f) as u8;
                let blue = (packed & 0x1f) as u8;
                Some([
                    ((u16::from(red) * 255 + 15) / 31) as u8,
                    ((u16::from(green) * 255 + 31) / 63) as u8,
                    ((u16::from(blue) * 255 + 15) / 31) as u8,
                    255,
                ])
            }
            _ => None,
        }
    };
    Some((
        sample(width / 4)?,
        sample(width.checked_mul(3)?.checked_div(4)?)?,
    ))
}

lazy_static::lazy_static! {
    static ref VIDEO_FRAME_ACK_CONTROLLERS: Mutex<HashMap<VideoFrameStreamKey, Weak<VideoFrameAckState>>> = Default::default();
    pub static ref VIDEO_QOS: Arc<Mutex<VideoQoS>> = Default::default();
    pub static ref IS_UAC_RUNNING: Arc<Mutex<bool>> = Default::default();
    pub static ref IS_FOREGROUND_WINDOW_ELEVATED: Arc<Mutex<bool>> = Default::default();
    static ref SCREENSHOTS: Mutex<PendingScreenshots> = Default::default();
    static ref SCREENSHOT_ENCODER: Result<ScreenshotEncoder, String> = ScreenshotEncoder::new();
}

// Tests that change the negotiated codec or the shared QoS state take turns.
#[cfg(test)]
pub(super) static SHARED_VIDEO_TEST: Mutex<()> = Mutex::new(());

struct PendingScreenshotRequest {
    source: VideoSource,
    display_idx: usize,
    sid: String,
    restore_vram: bool,
}

struct PendingScreenshotOwner {
    tx: Sender,
    pending: Option<PendingScreenshotRequest>,
    in_flight: bool,
}

#[derive(Default)]
struct PendingScreenshots {
    owners: HashMap<i32, PendingScreenshotOwner>,
}

struct ScreenshotWork {
    connection_id: i32,
    tx: Sender,
    request: PendingScreenshotRequest,
}

struct ScreenshotEncodeJob {
    screenshots: Vec<ScreenshotWork>,
    msg: String,
    width: usize,
    height: usize,
    rgba: Vec<u8>,
}

struct ScreenshotEncoder {
    sender: std::sync::mpsc::SyncSender<ScreenshotEncodeJob>,
    _worker: std::thread::JoinHandle<()>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScreenshotAdmissionError {
    Capacity,
}

impl PendingScreenshots {
    fn replace(
        &mut self,
        connection_id: i32,
        source: VideoSource,
        display_idx: usize,
        sid: String,
        tx: Sender,
    ) -> Result<(), ScreenshotAdmissionError> {
        let request = PendingScreenshotRequest {
            source,
            display_idx,
            sid,
            restore_vram: false,
        };
        if let Some(owner) = self.owners.get_mut(&connection_id) {
            if owner.tx.same_channel(&tx) {
                owner.pending = Some(request);
                return Ok(());
            }
        }
        if !self.owners.contains_key(&connection_id)
            && self.owners.len() >= MAX_SCREENSHOT_REQUEST_OWNERS
        {
            return Err(ScreenshotAdmissionError::Capacity);
        }
        self.owners.insert(
            connection_id,
            PendingScreenshotOwner {
                tx,
                pending: Some(request),
                in_flight: false,
            },
        );
        Ok(())
    }

    fn take_for_frame(&mut self, source: VideoSource, display_idx: usize) -> Vec<ScreenshotWork> {
        let mut screenshots = Vec::new();
        for (&connection_id, owner) in self.owners.iter_mut() {
            let matches_frame = !owner.in_flight
                && owner
                    .pending
                    .as_ref()
                    .map(|request| request.source == source && request.display_idx == display_idx)
                    .unwrap_or(false);
            if matches_frame {
                if let Some(request) = owner.pending.take() {
                    owner.in_flight = true;
                    screenshots.push(ScreenshotWork {
                        connection_id,
                        tx: owner.tx.clone(),
                        request,
                    });
                }
            }
        }
        screenshots
    }

    fn complete(&mut self, connection_id: i32, tx: &Sender) {
        let remove = if let Some(owner) = self.owners.get_mut(&connection_id) {
            if owner.tx.same_channel(tx) && owner.in_flight {
                owner.in_flight = false;
                owner.pending.is_none()
            } else {
                false
            }
        } else {
            false
        };
        if remove {
            self.owners.remove(&connection_id);
        }
    }

    fn retry_after_texture(&mut self, mut screenshot: ScreenshotWork) {
        let Some(owner) = self.owners.get_mut(&screenshot.connection_id) else {
            return;
        };
        if !owner.tx.same_channel(&screenshot.tx) || !owner.in_flight {
            return;
        }
        owner.in_flight = false;
        if owner.pending.is_none() {
            screenshot.request.restore_vram = true;
            owner.pending = Some(screenshot.request);
        }
    }

    fn cancel(&mut self, connection_id: i32, tx: &Sender) {
        let remove = self
            .owners
            .get(&connection_id)
            .map(|owner| owner.tx.same_channel(tx))
            .unwrap_or(false);
        if remove {
            self.owners.remove(&connection_id);
        }
    }

    fn is_in_flight(&self, screenshot: &ScreenshotWork) -> bool {
        self.owners
            .get(&screenshot.connection_id)
            .map(|owner| owner.in_flight && owner.tx.same_channel(&screenshot.tx))
            .unwrap_or(false)
    }
}

impl ScreenshotEncoder {
    fn new() -> Result<Self, String> {
        let (sender, receiver) =
            std::sync::mpsc::sync_channel::<ScreenshotEncodeJob>(SCREENSHOT_ENCODE_QUEUE_CAPACITY);
        let worker = std::thread::Builder::new()
            .name("screenshot-encoder".to_owned())
            .spawn(move || {
                while let Ok(job) = receiver.recv() {
                    handle_screenshot_job(job);
                }
            })
            .map_err(|err| format!("failed to start screenshot encoder: {err}"))?;
        Ok(Self {
            sender,
            _worker: worker,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct VideoFrameStreamKey {
    source: VideoSource,
    display_idx: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VideoFrameTargetState {
    Pending,
    Retired,
    Acknowledged,
}

#[derive(Default)]
struct VideoFrameAckRound {
    generation: u64,
    targets: HashMap<i32, VideoFrameTargetState>,
    // Peer progress is historical for the round: disconnecting the peer that
    // acknowledged must not restore the shared capture barrier.
    progressed: bool,
    prepared: Option<Instant>,
}

impl VideoFrameAckRound {
    /// When the capture may go on: as soon as every viewer can take the next frame or has lost this one. If only some can, the
    /// others get a moment, because each frame that is overtaken costs all of them a key frame.
    fn capture_may_advance(&self, patience: Duration, now: Instant) -> Option<Instant> {
        let nobody_waits = self.targets.values().all(|state| *state != VideoFrameTargetState::Pending);
        if self.targets.is_empty() || self.progressed && nobody_waits {
            return Some(now);
        }
        self.progressed.then(|| self.prepared.map_or(now, |prepared| prepared + patience))
    }
}

#[derive(Default)]
struct VideoFrameAckState {
    round: Mutex<VideoFrameAckRound>,
    changed: Condvar,
    #[cfg(test)]
    test_waiter_blocked: std::sync::atomic::AtomicBool,
}

impl VideoFrameAckState {
    fn reset(&self) {
        let mut round = self.round.lock().unwrap();
        round.targets.clear();
        round.progressed = false;
        self.changed.notify_all();
    }

    fn prepare(&self, connection_ids: &HashSet<i32>, generation: u64) -> ResultType<()> {
        let mut round = self.round.lock().unwrap();
        if generation == 0 || generation <= round.generation {
            bail!("video acknowledgement generation is not strictly monotonic");
        }
        round.generation = generation;
        round.targets.clear();
        round.targets.extend(
            connection_ids
                .iter()
                .copied()
                .map(|connection_id| (connection_id, VideoFrameTargetState::Pending)),
        );
        round.progressed = false;
        round.prepared = Some(Instant::now());
        self.changed.notify_all();
        Ok(())
    }

    fn acknowledge(&self, generation: u64, connection_id: i32) -> bool {
        let mut round = self.round.lock().unwrap();
        if round.generation != generation {
            return false;
        }
        let Some(state) = round.targets.get_mut(&connection_id) else {
            return false;
        };
        if *state != VideoFrameTargetState::Pending {
            return false;
        }
        *state = VideoFrameTargetState::Acknowledged;
        round.progressed = true;
        self.changed.notify_all();
        true
    }

    fn retire_connection(&self, connection_id: i32) -> bool {
        let mut round = self.round.lock().unwrap();
        let removed = round.targets.remove(&connection_id).is_some();
        if removed {
            self.changed.notify_all();
        }
        removed
    }

    fn retire(&self, generation: u64, connection_id: i32) -> bool {
        let mut round = self.round.lock().unwrap();
        if round.generation != generation {
            return false;
        }
        let Some(state) = round.targets.get_mut(&connection_id) else {
            return false;
        };
        if *state != VideoFrameTargetState::Pending {
            return false;
        }
        // Supersession bounds this connection's candidate ownership, but it is
        // not evidence that any peer consumed the shared frame.
        *state = VideoFrameTargetState::Retired;
        self.changed.notify_all();
        true
    }

    /// `patience` is how long after the frame the slower viewers may hold up the others.
    fn wait_for_progress(&self, timeout: Duration, patience: Duration) -> bool {
        let give_up = Instant::now() + timeout;
        let mut round = self.round.lock().unwrap();
        loop {
            let now = Instant::now();
            let advances = round.capture_may_advance(patience, now);
            if advances.map_or(false, |at| at <= now) {
                return true;
            }
            let until = advances.map_or(give_up, |at| at.min(give_up));
            if until <= now {
                return false;
            }
            #[cfg(test)]
            self.test_waiter_blocked
                .store(true, std::sync::atomic::Ordering::SeqCst);
            round = self.changed.wait_timeout(round, until - now).unwrap().0;
            #[cfg(test)]
            self.test_waiter_blocked
                .store(false, std::sync::atomic::Ordering::SeqCst);
        }
    }
}

pub(super) struct VideoFrameController {
    key: VideoFrameStreamKey,
    state: Arc<VideoFrameAckState>,
    is_capturing: Box<dyn Fn() -> bool + Send + Sync>,
}

impl VideoFrameController {
    pub(super) fn new(source: VideoSource, display_idx: usize) -> ResultType<Self> {
        let key = VideoFrameStreamKey {
            source,
            display_idx,
        };
        let state = Arc::new(VideoFrameAckState::default());
        let mut controllers = VIDEO_FRAME_ACK_CONTROLLERS.lock().unwrap();
        controllers.retain(|_, state| state.strong_count() != 0);
        if controllers.get(&key).and_then(Weak::upgrade).is_some() {
            bail!(
                "video acknowledgement controller is already active for {:?} display {}",
                source,
                display_idx
            );
        }
        if controllers.len() >= MAX_VIDEO_FRAME_ACK_CONTROLLERS {
            bail!(
                "video acknowledgement controller limit {} reached",
                MAX_VIDEO_FRAME_ACK_CONTROLLERS
            );
        }
        controllers.insert(key, Arc::downgrade(&state));
        drop(controllers);
        Ok(Self {
            key,
            state,
            is_capturing: Box::new(|| true),
        })
    }

    /// Without this, the capture lasts as long as its run.
    #[cfg(any(target_os = "android", test))]
    fn capturing_while(
        mut self,
        is_capturing: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Self {
        self.is_capturing = Box::new(is_capturing);
        self
    }

    /// Whether what this run has captured may still be sent.
    fn is_capturing(&self) -> bool {
        (self.is_capturing)()
    }

    pub(super) fn reset(&self) {
        self.state.reset();
    }

    pub(super) fn prepare(&self, connection_ids: &HashSet<i32>, generation: u64) -> ResultType<()> {
        self.state.prepare(connection_ids, generation)
    }

    pub(super) fn wait_for_progress(&self, timeout: Duration, patience: Duration) -> bool {
        self.state.wait_for_progress(timeout, patience)
    }
}

fn frame_wait_can_finish(
    sp: &GenericService,
    frame_controller: &VideoFrameController,
    timeout: Duration,
    patience: Duration,
) -> bool {
    sp.is_option_true(OPTION_REFRESH) || frame_controller.wait_for_progress(timeout, patience)
}

impl Drop for VideoFrameController {
    fn drop(&mut self) {
        let mut controllers = VIDEO_FRAME_ACK_CONTROLLERS.lock().unwrap();
        let remove = controllers
            .get(&self.key)
            .and_then(Weak::upgrade)
            .map(|state| Arc::ptr_eq(&state, &self.state))
            .unwrap_or(false);
        if remove {
            controllers.remove(&self.key);
        }
        drop(controllers);
        self.state.reset();
    }
}

fn video_frame_ack_state(key: VideoFrameStreamKey) -> Option<Arc<VideoFrameAckState>> {
    let mut controllers = VIDEO_FRAME_ACK_CONTROLLERS.lock().unwrap();
    let state = controllers.get(&key).and_then(Weak::upgrade);
    if state.is_none() {
        controllers.remove(&key);
    }
    state
}

#[inline]
pub fn notify_video_frame_fetched(
    source: VideoSource,
    display_idx: usize,
    round: u64,
    conn_id: i32,
    frame_tm: Option<Instant>,
) {
    let key = VideoFrameStreamKey {
        source,
        display_idx,
    };
    if video_frame_ack_state(key)
        .map(|state| state.acknowledge(round, conn_id))
        .unwrap_or(false)
    {
        if let Some(tm) = frame_tm {
            log::trace!("Channel recv latency: {}", tm.elapsed().as_secs_f32());
        }
    }
}

#[inline]
pub fn retire_video_frame_round(source: VideoSource, display_idx: usize, round: u64, conn_id: i32) {
    let key = VideoFrameStreamKey {
        source,
        display_idx,
    };
    if let Some(state) = video_frame_ack_state(key) {
        state.retire(round, conn_id);
    }
}

#[inline]
pub fn retire_video_frame_connection(conn_id: i32) {
    let states = {
        let mut controllers = VIDEO_FRAME_ACK_CONTROLLERS.lock().unwrap();
        controllers.retain(|_, state| state.strong_count() != 0);
        controllers
            .iter()
            .filter_map(|(_, state)| state.upgrade())
            .collect::<Vec<_>>()
    };
    for state in states {
        state.retire_connection(conn_id);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VideoSource {
    Monitor,
    Camera(u64),
}

impl VideoSource {
    pub fn service_name_prefix(&self) -> &'static str {
        match self {
            VideoSource::Monitor => "monitor",
            VideoSource::Camera(_) => "camera",
        }
    }

    pub fn is_monitor(&self) -> bool {
        matches!(self, VideoSource::Monitor)
    }

    pub fn is_camera(&self) -> bool {
        matches!(self, VideoSource::Camera(_))
    }
}

#[derive(Clone)]
pub struct VideoService {
    sp: GenericService,
    idx: usize,
    source: VideoSource,
    #[cfg(target_os = "linux")]
    camera_catalog: Option<Arc<camera::CameraCatalog>>,
    #[cfg(target_os = "android")]
    android_generation: u64,
}

impl Deref for VideoService {
    type Target = ServiceTmpl<ConnInner>;

    fn deref(&self) -> &Self::Target {
        &self.sp
    }
}

impl DerefMut for VideoService {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.sp
    }
}

pub fn get_service_name(source: VideoSource, idx: usize) -> String {
    match source {
        VideoSource::Monitor => format!("monitor{}", idx),
        VideoSource::Camera(generation) => format!("camera{}-{}", generation, idx),
    }
}

/// The display that `name` serves, if it is a video service of `source`.
fn service_display(source: VideoSource, name: &str) -> Option<usize> {
    let display = match source {
        VideoSource::Monitor => name.strip_prefix("monitor")?.parse().ok()?,
        VideoSource::Camera(generation) => name
            .strip_prefix("camera")?
            .strip_prefix(&format!("{generation}-"))?
            .parse()
            .ok()?,
    };
    (get_service_name(source, display) == name).then_some(display)
}

/// Asks for a new capture (`OPTION_REFRESH`) or a key frame (`OPTION_KEY_FRAME`) of each display of `source` that `conn_id` is
/// watching and `select` accepts.
pub(super) fn refresh_watched(
    server: &Server,
    source: VideoSource,
    conn_id: i32,
    option: &str,
    mut select: impl FnMut(usize) -> bool,
) {
    for (name, service) in &server.services {
        if !service.is_subed(conn_id) {
            continue;
        }
        if let Some(display) = service_display(source, name).filter(|display| select(*display)) {
            server.set_video_service_opt(
                Some((source, display)),
                option,
                super::service::SERVICE_OPTION_VALUE_TRUE,
            );
        }
    }
}

pub fn new(
    source: VideoSource,
    idx: usize,
    #[cfg(target_os = "linux")] camera_catalog: Option<Arc<camera::CameraCatalog>>,
    #[cfg(target_os = "android")] android_generation: u64,
) -> GenericService {
    let vs = VideoService {
        sp: GenericService::new(get_service_name(source, idx), true),
        idx,
        source,
        #[cfg(target_os = "linux")]
        camera_catalog,
        #[cfg(target_os = "android")]
        android_generation,
    };
    let mut recordings = RecordingWorkers::default();
    let mut recording = None;
    GenericService::run(&vs, move |vs| {
        let sp = vs.sp.clone();
        let name = sp.name();
        // All of it, also the wait for the permission of a phone.
        let result = capture_health::watch(&name, || run(vs, &mut recordings, &mut recording));
        // It goes on when the encoder starts anew, as long as somebody watches.
        if !sp.ok() {
            recording = None;
        }
        result
    });
    vs.sp
}

// Capturer object is expensive, avoiding to create it frequently.
fn create_capturer(
    privacy_mode_id: i32,
    display: Display,
    _current: usize,
) -> ResultType<Box<dyn TraitCapturer>> {
    #[cfg(not(windows))]
    let c: Option<Box<dyn TraitCapturer>> = None;
    #[cfg(windows)]
    let mut c: Option<Box<dyn TraitCapturer>> = None;
    if privacy_mode_id > 0 {
        #[cfg(windows)]
        {
            if let Some(c1) = crate::privacy_mode::win_mag::create_capturer(
                privacy_mode_id,
                display.origin(),
                display.width(),
                display.height(),
            )? {
                c = Some(Box::new(c1));
            }
        }
    }

    match c {
        Some(c1) => return Ok(c1),
        None => {
            // R-X9: the helper capturer route is excised; always create the direct
            // dxgi|gdi/scrap capturer.
            log::debug!("Create capturer from scrap");
            return Ok(Box::new(
                Capturer::new(display).with_context(|| "Failed to create capturer")?,
            ));
        }
    };
}

// This function works on privacy mode. Windows only for now.
pub fn test_create_capturer(
    privacy_mode_id: i32,
    display_idx: usize,
    timeout_millis: u64,
) -> String {
    let test_begin = Instant::now();
    loop {
        let err = match Display::all() {
            Ok(mut displays) => {
                if displays.len() <= display_idx {
                    anyhow!(
                        "Failed to get display {}, the displays' count is {}",
                        display_idx,
                        displays.len()
                    )
                } else {
                    let display = displays.remove(display_idx);
                    match create_capturer(privacy_mode_id, display, display_idx) {
                        Ok(_) => return "".to_owned(),
                        Err(e) => e,
                    }
                }
            }
            Err(e) => e.into(),
        };
        if test_begin.elapsed().as_millis() >= timeout_millis as _ {
            return err.to_string();
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

// Note: This function is extremely expensive, do not call it frequently.
#[cfg(windows)]
fn check_uac_switch(privacy_mode_id: i32, capturer_privacy_mode_id: i32) -> ResultType<()> {
    if capturer_privacy_mode_id != INVALID_PRIVACY_MODE_CONN_ID
        && is_current_privacy_mode_impl(PRIVACY_MODE_IMPL_WIN_MAG)
    {
        if !is_installed() {
            if privacy_mode_id != capturer_privacy_mode_id {
                if !is_process_consent_running()? {
                    bail!("consent.exe is not running");
                }
            }
            if is_process_consent_running()? {
                bail!("consent.exe is running");
            }
        }
    }
    Ok(())
}

pub(super) struct CapturerInfo {
    pub origin: (i32, i32),
    pub width: usize,
    pub height: usize,
    #[cfg(target_os = "android")]
    pub android_scale: u16,
    pub ndisplay: usize,
    pub current: usize,
    pub privacy_mode_id: i32,
    pub _capturer_privacy_mode_id: i32,
    pub capturer: Box<dyn TraitCapturer>,
    saves: Option<Saves>,
    /// The last field, because it is dropped last.
    _memory: CaptureMemory,
}

impl Deref for CapturerInfo {
    type Target = Box<dyn TraitCapturer>;

    fn deref(&self) -> &Self::Target {
        &self.capturer
    }
}

impl DerefMut for CapturerInfo {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.capturer
    }
}

/// The displays that this viewer watches, and why one has no picture or an old one.
pub(super) fn watched_displays(server: &Server, source: VideoSource, viewer: i32) -> HashMap<usize, Option<String>> {
    server.services.iter().filter(|(_, service)| service.is_subed(viewer)).filter_map(|(name, _)| {
        Some((service_display(source, name)?, capture_health::missing(name)))
    }).collect()
}

/// What a display goes without if there is not enough memory for all that its viewers want. A picture with less is better than
/// none. It stays so until the capture starts anew.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Saves {
    /// VP9 without 4:4:4.
    Colours,
    /// VP8, which needs more of the line for the same picture.
    Vp9,
}

fn hold_memory(service: String, width: usize, height: usize) -> ResultType<(CaptureMemory, Option<Saves>)> {
    let codec = Encoder::negotiated_codec();
    let vp8 = (Some(Saves::Vp9), None);
    let choices: Vec<_> = match codec {
        CodecFormat::VP8 => vec![(None, None)],
        _ => {
            let has_all_colours = Encoder::vp9_uses_i444();
            let mut choices = vec![(None, Some(has_all_colours))];
            choices.extend(has_all_colours.then_some((Some(Saves::Colours), Some(false))));
            choices.extend(Encoder::all_decode(CodecFormat::VP8).then_some(vp8));
            choices
        }
    };
    let needs: Vec<_> = choices.iter().map(|(_, vp9)| Need::of(width, height, *vp9)).collect();
    let (memory, choice) = CaptureMemory::hold(service.clone(), &needs).ok_or(DoesNotFit)?;
    let saves = choices[choice].0;
    if let Some(saves) = saves {
        log::warn!("{service} begins with less, because there is not enough memory: {saves:?}");
    }
    Ok((memory, saves))
}

/// This display has to wait until there is memory for it. It is tried again as long as somebody wants to see it.
fn wait_for_memory(sp: &GenericService, display: usize) {
    // A viewer that comes asks for a new picture. That was this try, and only the next question ends the wait.
    sp.set_option_bool(OPTION_REFRESH, false);
    // The viewer translates this sentence.
    if capture_health::cannot(&sp.name(), format!(
        "There is not enough memory to show display {{{}}}. Show fewer displays, or choose a lower resolution.",
        display + 1
    )) {
        log::warn!("{} does not begin: {DoesNotFit}", sp.name());
    }
    let begun = Instant::now();
    while sp.ok() && !sp.is_option_true(OPTION_REFRESH) && begun.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn get_capturer_monitor(
    current: usize,
    #[cfg(target_os = "android")] android_generation: u64,
) -> ResultType<CapturerInfo> {
    #[cfg(target_os = "android")]
    let mut displays = Display::all_for_generation(android_generation)?;
    #[cfg(not(target_os = "android"))]
    let mut displays = Display::all()?;
    let ndisplay = displays.len();
    if ndisplay <= current {
        bail!(
            "Failed to get display {}, displays len: {}",
            current,
            ndisplay
        );
    }

    let display = displays.remove(current);

    #[cfg(target_os = "linux")]
    if let Display::X11(inner) = &display {
        if let Err(err) = inner.get_shm_status() {
            log::warn!(
                "MIT-SHM extension not working properly on select X11 server: {:?}",
                err
            );
        }
    }

    let (origin, width, height) = (display.origin(), display.width(), display.height());
    #[cfg(target_os = "android")]
    let android_scale = display.scale();
    let name = display.name();
    log::debug!(
        "#displays={}, current={}, origin: {:?}, width={}, height={}, cpus={}/{}, name:{}",
        ndisplay,
        current,
        &origin,
        width,
        height,
        num_cpus::get_physical(),
        num_cpus::get(),
        &name,
    );

    let privacy_mode_id = get_privacy_mode_conn_id().unwrap_or(INVALID_PRIVACY_MODE_CONN_ID);
    #[cfg(not(windows))]
    let capturer_privacy_mode_id = privacy_mode_id;
    #[cfg(windows)]
    let mut capturer_privacy_mode_id = privacy_mode_id;
    #[cfg(windows)]
    {
        if capturer_privacy_mode_id != INVALID_PRIVACY_MODE_CONN_ID
            && is_current_privacy_mode_impl(PRIVACY_MODE_IMPL_WIN_MAG)
        {
            if !is_installed() {
                if is_process_consent_running()? {
                    capturer_privacy_mode_id = INVALID_PRIVACY_MODE_CONN_ID;
                }
            }
        }
    }
    log::debug!(
        "Try create capturer with capturer privacy mode id {}",
        capturer_privacy_mode_id,
    );

    if privacy_mode_id != INVALID_PRIVACY_MODE_CONN_ID {
        if privacy_mode_id != capturer_privacy_mode_id {
            log::info!("In privacy mode, but show UAC prompt window for now");
        } else {
            log::info!("In privacy mode, the peer side cannot watch the screen");
        }
    }
    let service = get_service_name(VideoSource::Monitor, current);
    let (memory, saves) = hold_memory(service, width, height)?;
    let capturer = create_capturer(capturer_privacy_mode_id, display, current)?;
    Ok(CapturerInfo {
        origin,
        width,
        height,
        #[cfg(target_os = "android")]
        android_scale,
        ndisplay,
        current,
        privacy_mode_id,
        _capturer_privacy_mode_id: capturer_privacy_mode_id,
        capturer,
        saves,
        _memory: memory,
    })
}

fn get_capturer_camera(
    current: usize,
    #[cfg(target_os = "linux")] catalog: &Arc<camera::CameraCatalog>,
) -> ResultType<CapturerInfo> {
    #[cfg(not(target_os = "linux"))]
    let cameras = camera::Cameras::get_sync_cameras();
    #[cfg(target_os = "linux")]
    let cameras = catalog.display(current).cloned().into_iter().collect::<Vec<_>>();
    let ncamera = cameras.len();
    if ncamera <= current {
        bail!("Failed to get camera {}, cameras len: {}", current, ncamera,);
    }
    let Some(camera) = cameras.get(current) else {
        bail!(
            "Camera of index {} doesn't exist or platform not supported",
            current
        );
    };
    let (width, height) = (camera.width as usize, camera.height as usize);
    // All cameras are of one generation, or on their way out.
    let service = get_service_name(VideoSource::Camera(0), current);
    let (memory, saves) = hold_memory(service, width, height)?;
    #[cfg(not(target_os = "linux"))]
    let capturer = camera::Cameras::get_capturer(current)?;
    #[cfg(target_os = "linux")]
    let capturer = catalog.capturer(current)?;
    let origin = (camera.x as i32, camera.y as i32);
    let name = &camera.name;
    let privacy_mode_id = get_privacy_mode_conn_id().unwrap_or(INVALID_PRIVACY_MODE_CONN_ID);
    let _capturer_privacy_mode_id = privacy_mode_id;
    log::debug!(
        "#cameras={}, current={}, origin: {:?}, width={}, height={}, cpus={}/{}, name:{}",
        ncamera,
        current,
        &origin,
        width,
        height,
        num_cpus::get_physical(),
        num_cpus::get(),
        name,
    );
    return Ok(CapturerInfo {
        origin,
        width,
        height,
        #[cfg(target_os = "android")]
        android_scale: 1,
        ndisplay: ncamera,
        current,
        privacy_mode_id,
        _capturer_privacy_mode_id: privacy_mode_id,
        capturer,
        saves,
        _memory: memory,
    });
}
fn get_capturer(
    source: VideoSource,
    current: usize,
    #[cfg(target_os = "linux")] catalog: Option<&Arc<camera::CameraCatalog>>,
    #[cfg(target_os = "android")] android_generation: u64,
) -> ResultType<CapturerInfo> {
    match source {
        VideoSource::Monitor => get_capturer_monitor(
            current,
            #[cfg(target_os = "android")]
            android_generation,
        ),
        VideoSource::Camera(generation) => {
            #[cfg(target_os = "linux")]
            let catalog = catalog.filter(|catalog| catalog.generation() == generation)
                .ok_or_else(|| anyhow!("Camera capture generation is unavailable"))?;
            get_capturer_camera(current, #[cfg(target_os = "linux")] catalog)
        }
    }
}

fn run(
    vs: VideoService,
    recordings: &mut RecordingWorkers,
    recorder: &mut Option<IncomingRecording>,
) -> ResultType<()> {
    #[cfg(target_os = "android")]
    let screen_capture = if vs.source.is_monitor() {
        let capture = wait_for_screen_capture(&vs.sp, vs.android_generation);
        if capture.is_none() {
            return Ok(());
        }
        capture
    } else {
        None
    };
    // Reconfiguration completes this capture generation normally. Only failures
    // enter ServiceTmpl's error backoff; all exits retire the generation's owners.
    let mut _raii = Raii::new(vs.sp.name());

    let display_idx = vs.idx;
    let source = vs.source; // R-S19: screenshot requests are keyed by (source, display_idx)
    let sp = vs.sp;
    let mut c = match get_capturer(
        source,
        display_idx,
        #[cfg(target_os = "linux")]
        vs.camera_catalog.as_ref(),
        #[cfg(target_os = "android")]
        vs.android_generation,
    ) {
        Err(err) if err.is::<DoesNotFit>() => {
            wait_for_memory(&sp, display_idx);
            return Ok(());
        }
        capturer => capturer?,
    };
    #[cfg(windows)]
    let mut way_back = WayBackToDxgi::default();
    #[cfg(windows)]
    if !scrap::codec::enable_directx_capture() {
        if !c.is_gdi() {
            log::info!("disable dxgi with option, fall back to gdi");
            c.set_gdi();
        }
    } else if c.is_gdi() {
        way_back.lost(Instant::now());
    }
    let mut video_qos = VIDEO_QOS.lock().unwrap();
    let mut spf = video_qos.spf();
    let mut quality = video_qos.ratio();
    #[cfg(target_os = "linux")]
    let record_incoming = crate::ipc::recording_policy::records_now();
    #[cfg(not(target_os = "linux"))]
    let record_incoming = config::option2bool(
        "allow-auto-record-incoming",
        &Config::get_option("allow-auto-record-incoming"),
    );
    let client_record = video_qos.record();
    drop(video_qos);
    let (mut encoder, encoder_cfg, codec_format, use_i444) = setup_encoder(
        &c,
        sp.name(),
        quality,
        client_record,
        record_incoming,
        vs.source,
    )?;
    // Without a codec for any viewer, only the recording gets the frames.
    let viewers_can_decode = codec_format != CodecFormat::Unknown;
    keep_recorder(recorder, record_incoming, recorder_context(display_idx, source.is_camera()), recordings);
    #[cfg(feature = "vram")]
    c.set_output_texture(encoder.input_texture());
    #[cfg(target_os = "android")]
    if vs.source.is_monitor() {
        if check_change_scale(vs.android_generation, encoder.is_hardware())?.is_break() {
            let _ = try_broadcast_display_changed(&sp, display_idx, &c, true, vs.android_generation)?;
            return Ok(());
        }
    }
    let bitrate = encoder.bitrate();
    let support_changing_quality = encoder.support_changing_quality();
    {
        let mut video_qos = VIDEO_QOS.lock().unwrap();
        if !video_qos.is_display_current(&_raii.name, &_raii.generation)
            || client_record != video_qos.record()
        {
            return Ok(());
        }
        if !video_qos.set_display_bitrate(&_raii.name, &_raii.generation, bitrate) {
            return Ok(());
        }
        if !video_qos.set_support_changing_quality(
            &_raii.name, &_raii.generation, support_changing_quality,
        ) {
            return Ok(());
        }
    }
    log::info!("initial quality: {quality:?}");

    if sp.is_option_true(OPTION_REFRESH) {
        sp.set_option_bool(OPTION_REFRESH, false);
    }
    // A new encoder begins with a key frame.
    sp.set_option_bool(OPTION_KEY_FRAME, false);
    let mut last_key_frame = Instant::now();

    let frame_controller = VideoFrameController::new(source, display_idx)?;
    // On Android the capture has an owner of its own, who can stop it, and start another one, without
    // an error in this run.
    #[cfg(target_os = "android")]
    let frame_controller = if source.is_monitor() {
        let generation = vs.android_generation;
        frame_controller.capturing_while(move || {
            scrap::android::video_capture_for_generation(generation) == screen_capture
        })
    } else {
        frame_controller
    };

    let start = time::Instant::now();
    let mut last_check_displays = time::Instant::now();
    #[cfg(windows)]
    let mut try_gdi = 1;
    #[cfg(windows)]
    log::info!("gdi: {}", c.is_gdi());
    #[cfg(windows)]
    start_uac_elevation_check();

    #[cfg(target_os = "linux")]
    let mut would_block_count = 0u32;
    let mut yuv = Vec::new();
    let mut mid_data = Vec::new();
    let mut repeat_encode_counter = 0;
    let repeat_encode_max = 10;
    let mut frame_pending = false;
    let mut encode_fail_counter = 0;
    let mut first_frame = true;
    let capture_width = c.width;
    let capture_height = c.height;
    let mut presentation_trace = PresentationVideoTrace::new(codec_format);
    let Some(mut activity) = VIDEO_QOS.lock().unwrap()
        .new_display_activity(&_raii.name, &_raii.generation)
    else {
        return Ok(());
    };

    while sp.ok() && frame_controller.is_capturing() {
        #[cfg(target_os = "linux")]
        if crate::ipc::recording_policy::records_now() != record_incoming {
            return Ok(());
        }
        #[cfg(windows)]
        check_uac_switch(c.privacy_mode_id, c._capturer_privacy_mode_id)?;
        if check_qos(
            &mut encoder,
            &mut quality,
            &mut spf,
            client_record,
            &mut activity,
            &_raii.name,
            &_raii.generation,
        )?.is_break() {
            return Ok(());
        }
        if sp.is_option_true(OPTION_REFRESH) {
            if vs.source.is_monitor() {
                let _ = try_broadcast_display_changed(
                    &sp,
                    display_idx,
                    &c,
                    true,
                    #[cfg(target_os = "android")]
                    vs.android_generation,
                )?;
                #[cfg(target_os = "android")]
                if let Err(err) = scrap::android::call_main_service_renew_picture_for_generation(vs.android_generation) {
                    log::error!("The phone does not renew its picture: {err}");
                }
            }
            log::info!("switch to refresh");
            return Ok(());
        }
        if sp.is_option_true(OPTION_KEY_FRAME) && last_key_frame.elapsed() >= KEY_FRAME_INTERVAL {
            sp.set_option_bool(OPTION_KEY_FRAME, false);
            if !encoder.force_key_frame() {
                return Ok(());
            }
            last_key_frame = Instant::now();
            // On a still screen the last picture is encoded once more.
            frame_pending = true;
        }
        if codec_format != Encoder::negotiated_codec() {
            log::info!(
                "switch due to codec changed, {:?} -> {:?}",
                codec_format,
                Encoder::negotiated_codec()
            );
            return Ok(());
        }
        if Encoder::use_i444(&encoder_cfg) != use_i444 {
            log::info!("switch due to i444 changed");
            return Ok(());
        }
        #[cfg(all(windows, feature = "vram"))]
        if c.is_gdi() && encoder.input_texture() {
            log::info!("changed to gdi when using vram");
            VRamEncoder::set_fallback_gdi(sp.name(), true);
            return Ok(());
        }
        if vs.source.is_monitor() {
            if check_privacy_mode_changed(
                &sp,
                display_idx,
                &c,
                #[cfg(target_os = "android")]
                vs.android_generation,
            )?.is_break() {
                return Ok(());
            }
        }
        #[cfg(windows)]
        {
            // The service error path selects the input desktop after this
            // generation's capturer and encoder have been destroyed.
            if crate::platform::windows::desktop_changed() {
                bail!("Desktop changed");
            }
        }
        let now = time::Instant::now();
        #[cfg(windows)]
        if c.is_gdi() && way_back.is_due(now) {
            if c.leave_gdi() {
                log::info!("Captures through dxgi again");
            } else {
                way_back.lost(Instant::now());
            }
        }
        if vs.source.is_monitor() && last_check_displays.elapsed().as_millis() > 1000 {
            last_check_displays = now;
            // This check may be redundant, but it is better to be safe.
            // The previous check in `sp.is_option_true(OPTION_REFRESH)` block may be enough.
            if try_broadcast_display_changed(
                &sp,
                display_idx,
                &c,
                false,
                #[cfg(target_os = "android")]
                vs.android_generation,
            )?.is_break() {
                return Ok(());
            }
        }

        frame_controller.reset();

        let time = now - start;
        let ms = (time.as_secs() * 1000 + time.subsec_millis() as u64) as i64;
        let res = match c.frame(spf) {
            Ok(frame) => {
                repeat_encode_counter = 0;
                if frame.valid() {
                    if let Some(trace) = presentation_trace.as_ref() {
                        trace.trace_capture(display_idx, ms, &frame);
                    }
                    let screenshots = SCREENSHOTS
                        .lock()
                        .unwrap()
                        .take_for_frame(source, display_idx);
                    if !screenshots.is_empty() {
                        let restore_vram = screenshots
                            .iter()
                            .any(|screenshot| screenshot.request.restore_vram);
                        match &frame {
                            scrap::Frame::PixelBuffer(f) => {
                                let (msg, width, height, rgba) =
                                    if screenshot_dimensions_are_bounded(f.width(), f.height()) {
                                        match scrap::convert_to_rgba(f) {
                                            Ok(rgba) => {
                                                (String::new(), f.width(), f.height(), rgba)
                                            }
                                            Err(err) => {
                                                log::error!(
                                                    "Failed to convert screenshot pixels into RGBA: {err}"
                                                );
                                                (
                                                    "Failed to convert screenshot pixels."
                                                        .to_owned(),
                                                    0,
                                                    0,
                                                    Vec::new(),
                                                )
                                            }
                                        }
                                    } else {
                                        log::warn!(
                                            "Rejecting screenshot dimensions {}x{}",
                                            f.width(),
                                            f.height()
                                        );
                                        (
                                            "Screenshot dimensions exceed the safety limit."
                                                .to_owned(),
                                            0,
                                            0,
                                            Vec::new(),
                                        )
                                    };
                                submit_screenshot_job(ScreenshotEncodeJob {
                                    screenshots,
                                    msg,
                                    width,
                                    height,
                                    rgba,
                                });
                            }
                            scrap::Frame::Texture(_) => {
                                let (retry, failed): (Vec<_>, Vec<_>) = screenshots
                                    .into_iter()
                                    .partition(|screenshot| !screenshot.request.restore_vram);
                                if !failed.is_empty() {
                                    submit_screenshot_job(ScreenshotEncodeJob {
                                        screenshots: failed,
                                        msg: "Please change codec and try again.".to_owned(),
                                        width: 0,
                                        height: 0,
                                        rgba: Vec::new(),
                                    });
                                }
                                if !retry.is_empty() {
                                    let mut pending = SCREENSHOTS.lock().unwrap();
                                    for screenshot in retry {
                                        pending.retry_after_texture(screenshot);
                                    }
                                    drop(pending);
                                    #[cfg(all(windows, feature = "vram"))]
                                    VRamEncoder::set_not_use(sp.name(), true);
                                    _raii.try_vram = false;
                                }
                            }
                        }
                        if restore_vram || matches!(&frame, scrap::Frame::Texture(_)) {
                            return Ok(());
                        }
                    }

                    let yuv_format = encoder.yuvfmt();
                    let frame = frame.to(yuv_format, &mut yuv, &mut mid_data)?;
                    if let Some(trace) = presentation_trace.as_ref() {
                        trace.trace_yuv(display_idx, ms, &yuv_format, &frame);
                    }
                    let ControlFlow::Continue(encoded) = handle_one_frame(
                        display_idx,
                        &sp,
                        &frame_controller,
                        frame,
                        ms,
                        &mut encoder,
                        recorder,
                        &mut encode_fail_counter,
                        &mut first_frame,
                        capture_width,
                        capture_height,
                        viewers_can_decode,
                        &mut presentation_trace,
                    )? else {
                        return Ok(());
                    };
                    frame_pending = !encoded;
                    activity.on_frame();
                }
                #[cfg(windows)]
                {
                    #[cfg(feature = "vram")]
                    if try_gdi == 1 && !c.is_gdi() {
                        VRamEncoder::set_fallback_gdi(sp.name(), false);
                    }
                    try_gdi = 0;
                }
                Ok(())
            }
            Err(err) => Err(err),
        };

        let is_silent = is_silent_camera(vs.source, &res);
        match res {
            Err(ref e) if e.kind() == WouldBlock || is_silent => {
                #[cfg(windows)]
                if try_gdi > 0 && !c.is_gdi() {
                    if try_gdi > 3 {
                        if c.set_gdi() {
                            log::info!("No image, fall back to gdi");
                        }
                        try_gdi = 0;
                    }
                    try_gdi += 1;
                }
                if !yuv.is_empty()
                    && (frame_pending
                        || (!encoder.latency_free() && repeat_encode_counter < repeat_encode_max))
                {
                    // Capture equality does not imply delivery: an encoder may
                    // have dropped the last changed frame. Retry the retained
                    // latest pixels at the normal cadence until output exists.
                    if repeat_encode_counter < repeat_encode_max {
                        repeat_encode_counter += 1;
                    }
                    let ControlFlow::Continue(encoded) = handle_one_frame(
                        display_idx,
                        &sp,
                        &frame_controller,
                        EncodeInput::YUV(&yuv),
                        ms,
                        &mut encoder,
                        recorder,
                        &mut encode_fail_counter,
                        &mut first_frame,
                        capture_width,
                        capture_height,
                        viewers_can_decode,
                        &mut presentation_trace,
                    )? else {
                        return Ok(());
                    };
                    frame_pending = !encoded;
                    activity.on_frame();
                }
            }
            Err(err) => {
                // This check may be redundant, but it is better to be safe.
                // The previous check in `sp.is_option_true(OPTION_REFRESH)` block may be enough.
                if vs.source.is_monitor() {
                    if try_broadcast_display_changed(
                        &sp,
                        display_idx,
                        &c,
                        true,
                        #[cfg(target_os = "android")]
                        vs.android_generation,
                    )?.is_break() {
                        return Ok(());
                    }
                }

                #[cfg(windows)]
                {
                    let is_gdi = c.is_gdi();
                    retry_through_gdi(is_gdi, || c.set_gdi(), err)?;
                    way_back.lost(Instant::now());
                    continue;
                }
                #[cfg(target_os = "linux")]
                if err.kind() == std::io::ErrorKind::Unsupported {
                    // The user has to know why, and what to report.
                    capture_health::cannot(&sp.name(), format!("Keyboard, mouse, files and terminal work, but RustDesk {err}"));
                }
                #[cfg(not(windows))]
                return Err(err.into());
            }
            _ => {
                #[cfg(target_os = "linux")]
                {
                    would_block_count = 0;
                }
            }
        }

        // Also if nothing has changed. A picture that cannot be encoded is none.
        let works = !is_silent && encode_fail_counter == 0;
        #[cfg(target_os = "android")]
        let works = works && !(vs.source.is_monitor() && phone_has_trouble(&_raii.name, vs.android_generation));
        if works {
            capture_health::works(&_raii.name);
        }
        let timeout_millis = 3_000u64;
        let wait_begin = Instant::now();
        while wait_begin.elapsed().as_millis() < timeout_millis as _ {
            if !frame_controller.is_capturing() {
                return Ok(());
            }
            if works {
                // A viewer that is slow says nothing about the capture.
                capture_health::works(&_raii.name);
            }
            if vs.source.is_monitor() {
                if check_privacy_mode_changed(
                    &sp,
                    display_idx,
                    &c,
                    #[cfg(target_os = "android")]
                    vs.android_generation,
                )?.is_break() {
                    return Ok(());
                }
            }
            if frame_wait_can_finish(&sp, &frame_controller, Duration::from_millis(300), spf * 3 / 2) {
                break;
            }
        }

        let elapsed = now.elapsed();
        if presentation_trace_enabled() {
            let ack_wait = wait_begin.elapsed();
            log::info!(
                "RUSTDESK_PRESENTATION_TRACE stage=server-pacing display={display_idx} service_ms={ms} spf_us={} work_us={} ack_wait_us={} planned_pace_us={}",
                spf.as_micros(),
                wait_begin.duration_since(now).as_micros(),
                ack_wait.as_micros(),
                spf.saturating_sub(elapsed).as_micros()
            );
        }
        log::trace!("{:?} {:?}", time::Instant::now(), elapsed);
        VideoQoS::wait_for_next_frame(VIDEO_QOS.lock().unwrap(), now);
    }

    Ok(())
}

/// The camera gave no picture in time. The next one may come, so the capture goes on.
fn is_silent_camera<T>(source: VideoSource, result: &std::io::Result<T>) -> bool {
    !source.is_monitor() && matches!(result, Err(error) if error.kind() == std::io::ErrorKind::TimedOut)
}

/// Succeeds if the capturer now captures through GDI after `err`. Otherwise the error stands, and the
/// service waits before it tries again. A display that is gone has no GDI capturer.
#[cfg(any(windows, test))]
fn retry_through_gdi(
    is_gdi: bool,
    set_gdi: impl FnOnce() -> bool,
    err: std::io::Error,
) -> std::io::Result<()> {
    if is_gdi || !set_gdi() {
        return Err(err);
    }
    log::info!("dxgi error, fall back to gdi: {err:?}");
    Ok(())
}

/// When to try DXGI again. GDI is slower, and what stopped DXGI, such as a new screen mode or a restarted
/// graphics driver, is mostly over in a moment.
#[cfg(any(windows, test))]
#[derive(Default)]
struct WayBackToDxgi {
    /// The next attempt, and how long it was put off.
    next: Option<(Instant, Duration)>,
}

#[cfg(any(windows, test))]
impl WayBackToDxgi {
    const SHORTEST: Duration = Duration::from_secs(1);
    const LONGEST: Duration = Duration::from_secs(60);

    /// DXGI does not work now. The pause doubles each time, unless DXGI has worked for long since.
    fn lost(&mut self, now: Instant) {
        let pause = match self.next {
            Some((at, pause)) if now < at + Self::LONGEST => (pause * 2).min(Self::LONGEST),
            _ => Self::SHORTEST,
        };
        self.next = Some((now + pause, pause));
    }

    fn is_due(&self, now: Instant) -> bool {
        self.next.map_or(false, |(at, _)| now >= at)
    }
}

struct Raii {
    name: String,
    generation: super::video_qos::DisplayGeneration,
    try_vram: bool,
}

impl Raii {
    fn new(name: String) -> Self {
        log::info!("new video service: {}", name);
        let generation = VIDEO_QOS.lock().unwrap().new_display(name.clone());
        Raii {
            name,
            generation,
            try_vram: true,
        }
    }
}

impl Drop for Raii {
    fn drop(&mut self) {
        log::info!("stop video service: {}", self.name);
        #[cfg(feature = "vram")]
        if self.try_vram {
            VRamEncoder::set_not_use(self.name.clone(), false);
        }
        #[cfg(feature = "vram")]
        Encoder::update(scrap::codec::EncodingUpdate::Check);
        VIDEO_QOS.lock().unwrap().remove_display(&self.name, &self.generation);
        // This is dropped last, after the encoder and the capture.
        hbb_common::give_back::give_back_to_the_system();
    }
}

/// Starts an encoder for the negotiated codec, or for VP9 if that one does not start. The returned
/// codec is the negotiated one as long as this encoder is the right one. It is unknown if no viewer can
/// decode anything; then an encoder starts only for the incoming recording.
fn setup_encoder(
    c: &CapturerInfo,
    _name: String,
    quality: f32,
    client_record: bool,
    record_incoming: bool,
    _source: VideoSource,
) -> ResultType<(Encoder, EncoderCfg, CodecFormat, bool)> {
    #[cfg(all(windows, feature = "vram"))]
    if c.is_gdi() || _source.is_camera() {
        log::info!("gdi:{}", c.is_gdi());
        VRamEncoder::set_not_use(_name, true);
    }
    #[cfg(feature = "vram")]
    Encoder::update(scrap::codec::EncodingUpdate::Check);
    let negotiated = Encoder::negotiated_codec();
    let record = client_record || record_incoming;
    if negotiated == CodecFormat::Unknown {
        if !record_incoming {
            bail!("no viewer can decode a codec that this computer encodes");
        }
        let encoder_cfg = get_encoder_config(c, CodecFormat::VP9, quality, record);
        let encoder = Encoder::new(encoder_cfg.clone(), false)?;
        return Ok((encoder, encoder_cfg, negotiated, false));
    }
    if let Some(saves) = c.saves {
        let codec = if saves == Saves::Vp9 { CodecFormat::VP8 } else { CodecFormat::VP9 };
        let encoder_cfg = get_encoder_config(c, codec, quality, record);
        let encoder = Encoder::new(encoder_cfg.clone(), false)?;
        // The other displays have what was agreed on, and this one starts anew when that changes.
        let wanted_i444 = Encoder::use_i444(&encoder_cfg);
        return Ok((encoder, encoder_cfg, negotiated, wanted_i444));
    }
    let start = |encoder_cfg: EncoderCfg| -> ResultType<(Encoder, EncoderCfg, CodecFormat, bool)> {
        let codec_format = Encoder::set_fallback(negotiated, &encoder_cfg);
        let use_i444 = Encoder::use_i444(&encoder_cfg);
        let encoder = Encoder::new(encoder_cfg.clone(), use_i444)?;
        Ok((encoder, encoder_cfg, codec_format, use_i444))
    };
    start(get_encoder_config(c, negotiated, quality, record)).or_else(|err| {
        log::error!("Failed to create encoder: {err:?}, fallback to VP9");
        start(get_encoder_config(c, CodecFormat::VP9, quality, record))
    })
}

fn get_encoder_config(
    c: &CapturerInfo,
    codec: CodecFormat,
    quality: f32,
    record: bool,
) -> EncoderCfg {
    // https://www.wowza.com/community/t/the-correct-keyframe-interval-in-obs-studio/95162
    let keyframe_interval = if record { Some(240) } else { None };
    match codec {
        CodecFormat::H264 | CodecFormat::H265 => {
            #[cfg(feature = "vram")]
            if let Some(feature) = VRamEncoder::try_get(&c.device(), codec) {
                return EncoderCfg::VRAM(VRamEncoderConfig {
                    device: c.device(),
                    width: c.width,
                    height: c.height,
                    quality,
                    feature,
                    keyframe_interval,
                });
            }
            #[cfg(feature = "hwcodec")]
            if let Some(hw) = HwRamEncoder::try_get(codec) {
                return EncoderCfg::HWRAM(HwRamEncoderConfig {
                    name: hw.name,
                    mc_name: hw.mc_name,
                    width: c.width,
                    height: c.height,
                    quality,
                    keyframe_interval,
                });
            }
            EncoderCfg::VPX(VpxEncoderConfig {
                width: c.width as _,
                height: c.height as _,
                #[cfg(target_os = "android")]
                android_scale: c.android_scale,
                quality,
                codec: VpxVideoCodecId::VP9,
                keyframe_interval,
            })
        }
        format @ (CodecFormat::VP8 | CodecFormat::VP9) => EncoderCfg::VPX(VpxEncoderConfig {
            width: c.width as _,
            height: c.height as _,
            #[cfg(target_os = "android")]
            android_scale: c.android_scale,
            quality,
            codec: if format == CodecFormat::VP8 {
                VpxVideoCodecId::VP8
            } else {
                VpxVideoCodecId::VP9
            },
            keyframe_interval,
        }),
        CodecFormat::AV1 => EncoderCfg::VPX(VpxEncoderConfig {
            width: c.width as _,
            height: c.height as _,
            #[cfg(target_os = "android")]
            android_scale: c.android_scale,
            quality,
            codec: VpxVideoCodecId::VP9,
            keyframe_interval,
        }),
        _ => EncoderCfg::VPX(VpxEncoderConfig {
            width: c.width as _,
            height: c.height as _,
            #[cfg(target_os = "android")]
            android_scale: c.android_scale,
            quality,
            codec: VpxVideoCodecId::VP9,
            keyframe_interval,
        }),
    }
}

fn recorder_context(display_idx: usize, camera: bool) -> RecorderContext {
    #[cfg(windows)]
    let root = crate::platform::is_root();
    #[cfg(not(windows))]
    let root = false;
    RecorderContext {
        server: true,
        id: Config::get_id(),
        dir: crate::ui_interface::video_save_directory(root),
        display_idx,
        camera,
    }
}

/// The recording from before the encoder has started anew goes on.
fn keep_recorder(
    recorder: &mut Option<IncomingRecording>,
    record_incoming: bool,
    context: RecorderContext,
    recordings: &mut RecordingWorkers,
) {
    if record_incoming && recorder.as_ref().map_or(false, IncomingRecording::is_open) {
        return;
    }
    *recorder = None;
    if record_incoming {
        match recordings.start(context) {
            Ok(started) => *recorder = Some(started),
            Err(error) => log::error!("Failed to initialize incoming recording: {error:#}"),
        }
    }
}

/// Returns the capture that is running, or `None` if the service ends before there is one. That can take hours, until somebody
/// allows it on the phone.
#[cfg(target_os = "android")]
fn wait_for_screen_capture(sp: &GenericService, android_generation: u64) -> Option<u64> {
    const SOON: Duration = Duration::from_secs(3);
    let begun = Instant::now();
    while sp.ok() {
        // startCapture() in Android enables the frames last.
        let capture = scrap::android::video_capture_for_generation(android_generation);
        if capture.is_some() {
            return capture;
        }
        let is_soon = begun.elapsed() < SOON;
        if !is_soon {
            phone_has_trouble(&sp.name(), android_generation);
        }
        std::thread::sleep(Duration::from_millis(if is_soon { 50 } else { 250 }));
    }
    None
}

/// Whether the phone knows why it gives no picture. The viewers are told, and translate these sentences.
#[cfg(target_os = "android")]
fn phone_has_trouble(service: &str, android_generation: u64) -> bool {
    use scrap::android::CaptureTrouble;
    let text = match scrap::android::capture_trouble_for_generation(android_generation) {
        None => return false,
        Some(CaptureTrouble::ScreenOff) => "The screen of the phone is off. A click on the picture turns it on.",
        Some(CaptureTrouble::NotAllowed) => {
            // The viewer knows this one (`kPhoneShowsNothing`), because such a phone takes no input.
            "The phone does not show its screen. Somebody has to allow the screen capture there, or turn on Input Control."
        }
        Some(CaptureTrouble::Refused) => capture_health::FAILS,
    };
    if capture_health::cannot(service, text.to_owned()) {
        log::warn!("{service}: {text}");
    }
    true
}

#[cfg(target_os = "android")]
fn check_change_scale(android_generation: u64, hardware: bool) -> ResultType<ControlFlow<()>> {
    use hbb_common::config::keys::OPTION_ENABLE_ANDROID_SOFTWARE_ENCODING_HALF_SCALE as SCALE_SOFT;

    let screen_size = scrap::android::screen_size_for_generation(android_generation)
        .ok_or_else(|| anyhow!("Android screen generation is inactive"))?;
    let scale_soft = hbb_common::config::option2bool(SCALE_SOFT, &Config::get_option(SCALE_SOFT));
    let half_scale = !hardware && scale_soft;
    log::info!("hardware: {hardware}, scale_soft: {scale_soft}, screen_size: {screen_size:?}",);
    scrap::android::call_main_service_set_half_scale_for_generation(
        android_generation,
        half_scale,
    )?;
    let old_scale = screen_size.2;
    let new_scale = scrap::android::screen_size_for_generation(android_generation)
        .ok_or_else(|| anyhow!("Android screen generation was retired during scale update"))?
        .2;
    log::info!("old_scale: {old_scale}, new_scale: {new_scale}");
    if old_scale != new_scale {
        log::info!("switch due to scale changed, {old_scale} -> {new_scale}");
        // switch is not a must, but it is better to do so.
        return Ok(ControlFlow::Break(()));
    }
    Ok(ControlFlow::Continue(()))
}

fn check_privacy_mode_changed(
    sp: &GenericService,
    display_idx: usize,
    ci: &CapturerInfo,
    #[cfg(target_os = "android")] android_generation: u64,
) -> ResultType<ControlFlow<()>> {
    // Only the capture depends on privacy mode here. Who may still see the screen is decided where
    // privacy mode is turned on (`connection::host_end`).
    if ci.privacy_mode_id != get_privacy_mode_conn_id().unwrap_or(INVALID_PRIVACY_MODE_CONN_ID) {
        log::info!("switch due to privacy mode changed");
        let _ = try_broadcast_display_changed(
            &sp,
            display_idx,
            ci,
            true,
            #[cfg(target_os = "android")]
            android_generation,
        )?;
        return Ok(ControlFlow::Break(()));
    }
    Ok(ControlFlow::Continue(()))
}

/// Continues with whether a frame was encoded and handed to the recording and to the current
/// subscribers that can decode it, or requests reconfiguration for a changed subscriber set.
#[inline]
fn handle_one_frame(
    display: usize,
    sp: &GenericService,
    frame_controller: &VideoFrameController,
    frame: EncodeInput,
    ms: i64,
    encoder: &mut Encoder,
    recorder: &mut Option<IncomingRecording>,
    encode_fail_counter: &mut usize,
    first_frame: &mut bool,
    width: usize,
    height: usize,
    viewers_can_decode: bool,
    presentation_trace: &mut Option<PresentationVideoTrace>,
) -> ResultType<ControlFlow<(), bool>> {
    let mut reconfigure = false;
    sp.snapshot(|sps| {
        // so that new sub and old sub share the same encoder after switch
        if sps.has_subscribes() {
            log::info!("switch due to new subscriber");
            reconfigure = true;
        }
        Ok(())
    })?;
    if reconfigure {
        return Ok(ControlFlow::Break(()));
    }

    let first = *first_frame;
    *first_frame = false;
    match encoder.encode_to_message(frame, ms) {
        Ok(Some(mut vf)) => {
            *encode_fail_counter = 0;
            vf.display = display as _;
            if let Some(trace) = presentation_trace.as_mut() {
                trace.trace_encoded(display, ms, &vf);
            }
            // The encoder may still hold a frame from before the stop, or have just been given one
            // again.
            if !frame_controller.is_capturing() {
                return Ok(ControlFlow::Break(()));
            }
            if let (Some(recording), Some(frame)) = (recorder.as_mut(), vf.union.as_ref()) {
                if let Err(error) = recording.enqueue_frame(frame, width, height) {
                    log::error!(
                        "Incoming recording stopped for {:?} display {display}: {error:#}",
                        frame_controller.key.source,
                    );
                    *recorder = None;
                }
            }
            if viewers_can_decode {
                let mut msg = Message::new();
                msg.set_video_frame(vf);
                sp.send_video_frame_with_targets(
                    msg,
                    frame_controller.key.source,
                    frame_controller.key.display_idx,
                    |connection_ids, generation| {
                        frame_controller.prepare(connection_ids, generation)
                    },
                )?;
            }
            return Ok(ControlFlow::Continue(true));
        }
        Ok(None) => *encode_fail_counter = 0,
        Err(e) => {
            *encode_fail_counter += 1;
            // Encoding errors are not frequent except on Android
            if !cfg!(target_os = "android") {
                log::error!("encode fail: {e:?}, times: {}", *encode_fail_counter,);
            }
            let max_fail_times = if cfg!(target_os = "android") && encoder.is_hardware() {
                9
            } else {
                3
            };
            let repeat = !encoder.latency_free();
            // repeat encoders can reach max_fail_times on the first frame
            if (first && !repeat) || *encode_fail_counter >= max_fail_times {
                if encoder.is_hardware() {
                    encoder.disable();
                    log::error!("switch due to encoding fails, first frame: {first}, error: {e:?}");
                    return Err(e);
                }
            }
            match e.to_string().as_str() {
                scrap::codec::ENCODE_NEED_SWITCH => {
                    encoder.disable();
                    log::error!("switch due to encoder need switch");
                    return Err(e);
                }
                _ => {}
            }
        }
    }
    Ok(ControlFlow::Continue(false))
}

#[cfg(windows)]
fn start_uac_elevation_check() {
    static START: Once = Once::new();
    START.call_once(|| {
        if !crate::platform::is_installed() && !crate::platform::is_root() {
            std::thread::spawn(|| loop {
                std::thread::sleep(std::time::Duration::from_secs(1));
                if let Ok(uac) = is_process_consent_running() {
                    *IS_UAC_RUNNING.lock().unwrap() = uac;
                }
                if !crate::platform::is_elevated(None).unwrap_or(false) {
                    if let Ok(elevated) = crate::platform::is_foreground_window_elevated() {
                        *IS_FOREGROUND_WINDOW_ELEVATED.lock().unwrap() = elevated;
                    }
                }
            });
        }
    });
}

#[inline]
fn try_broadcast_display_changed(
    sp: &GenericService,
    display_idx: usize,
    cap: &CapturerInfo,
    refresh: bool,
    #[cfg(target_os = "android")] android_generation: u64,
) -> ResultType<ControlFlow<()>> {
    if refresh {
        // Get display information immediately.
        crate::display_service::check_displays_changed(
            #[cfg(target_os = "android")]
            android_generation,
        )?;
    }
    if let Some(display) = check_display_changed(
        cap.ndisplay,
        cap.current,
        (cap.origin.0, cap.origin.1, cap.width, cap.height),
    ) {
        log::info!("Display {} changed", display);
        if let Some(msg_out) =
            make_display_changed_msg(display_idx, Some(display), VideoSource::Monitor,
                #[cfg(target_os = "linux")] None)
        {
            let msg_out = Arc::new(msg_out);
            sp.send_shared(msg_out.clone());
            // switch display may occur before the first video frame, add snapshot to send to new subscribers
            sp.snapshot(move |sps| {
                sps.send_shared(msg_out.clone());
                Ok(())
            })?;
            return Ok(ControlFlow::Break(()));
        }
    }
    Ok(ControlFlow::Continue(()))
}

pub fn make_display_changed_msg(
    display_idx: usize,
    opt_display: Option<DisplayInfo>,
    source: VideoSource,
    #[cfg(target_os = "linux")] catalog: Option<&Arc<camera::CameraCatalog>>,
) -> Option<Message> {
    let display = match opt_display {
        Some(d) => d,
        None => match source {
            VideoSource::Monitor => display_service::get_display_info(display_idx)?,
            VideoSource::Camera(generation) => {
                #[cfg(target_os = "linux")]
                { catalog.filter(|catalog| catalog.generation() == generation)?.display(display_idx)?.clone() }
                #[cfg(not(target_os = "linux"))]
                { camera::Cameras::get_sync_cameras().get(display_idx)?.clone() }
            }
        },
    };
    let mut misc = Misc::new();
    misc.set_switch_display(SwitchDisplay {
        display: display_idx as _,
        x: display.x,
        y: display.y,
        width: display.width,
        height: display.height,
        cursor_embedded: match source {
            VideoSource::Monitor => display_service::capture_cursor_embedded(),
            VideoSource::Camera(_) => false,
        },
        #[cfg(not(target_os = "android"))]
        resolutions: Some(SupportedResolutions {
            resolutions: match source {
                VideoSource::Monitor => {
                    if display.name.is_empty() {
                        vec![]
                    } else {
                        crate::platform::resolutions(&display.name)
                    }
                }
                VideoSource::Camera(_) => display.original_resolution.as_ref().cloned()
                    .into_iter()
                    .collect(),
            },
            ..SupportedResolutions::default()
        })
        .into(),
        original_resolution: display.original_resolution,
        ..Default::default()
    });
    let mut msg_out = Message::new();
    msg_out.set_misc(misc);
    Some(msg_out)
}

// R-S11ef/R-S19: source/display chooses the capture loop, while connection id plus the exact
// response channel owns the request. One connection may have one in-flight and one replaceable
// pending request; different connections never overwrite each other.
pub fn set_take_screenshot(
    connection_id: i32,
    source: VideoSource,
    display_idx: usize,
    sid: String,
    tx: Sender,
) -> bool {
    match SCREENSHOTS.lock().unwrap().replace(
        connection_id,
        source,
        display_idx,
        sid.clone(),
        tx.clone(),
    ) {
        Ok(()) => true,
        Err(ScreenshotAdmissionError::Capacity) => {
            log::warn!(
                "Rejecting screenshot request because {} owners are already pending",
                MAX_SCREENSHOT_REQUEST_OWNERS
            );
            send_screenshot_response(
                &tx,
                sid,
                "Too many screenshot requests are pending.".to_owned(),
                bytes::Bytes::new(),
            );
            false
        }
    }
}

pub fn cancel_take_screenshot(connection_id: i32, tx: &Sender) {
    match SCREENSHOTS.lock() {
        Ok(mut pending) => pending.cancel(connection_id, tx),
        Err(err) => log::error!("Failed to cancel screenshot request after lock poisoning: {err}"),
    }
}

fn screenshot_dimensions_are_bounded(width: usize, height: usize) -> bool {
    width > 0
        && height > 0
        && width <= crate::peer_text::MAX_PEER_SCREENSHOT_DIMENSION as usize
        && height <= crate::peer_text::MAX_PEER_SCREENSHOT_DIMENSION as usize
        && width
            .checked_mul(height)
            .map(|pixels| pixels as u64 <= crate::peer_text::MAX_PEER_SCREENSHOT_PIXELS)
            .unwrap_or(false)
        && width
            .checked_mul(height)
            .and_then(|pixels| pixels.checked_mul(4))
            .is_some()
}

fn send_screenshot_response(tx: &Sender, sid: String, msg: String, data: bytes::Bytes) {
    let mut response = ScreenshotResponse::new();
    response.sid = sid;
    response.msg = msg;
    response.data = data;
    let mut msg_out = Message::new();
    msg_out.set_screenshot_response(response);
    if let Err(err) = tx.send(Arc::new(msg_out)) {
        log::error!("Failed to send screenshot: {err}");
    }
}

fn complete_screenshot_work(screenshot: ScreenshotWork, msg: &str, data: &bytes::Bytes) {
    send_screenshot_response(
        &screenshot.tx,
        screenshot.request.sid,
        msg.to_owned(),
        data.clone(),
    );
    SCREENSHOTS
        .lock()
        .unwrap()
        .complete(screenshot.connection_id, &screenshot.tx);
}

fn fail_screenshot_job(job: ScreenshotEncodeJob, msg: &str) {
    let empty = bytes::Bytes::new();
    for screenshot in job.screenshots {
        if SCREENSHOTS.lock().unwrap().is_in_flight(&screenshot) {
            complete_screenshot_work(screenshot, msg, &empty);
        }
    }
}

fn submit_screenshot_job(job: ScreenshotEncodeJob) {
    if job.screenshots.is_empty() {
        return;
    }
    let sender = match &*SCREENSHOT_ENCODER {
        Ok(encoder) => &encoder.sender,
        Err(err) => {
            log::error!("{err}");
            fail_screenshot_job(job, "Screenshot encoder is unavailable.");
            return;
        }
    };
    match sender.try_send(job) {
        Ok(()) => {}
        Err(std::sync::mpsc::TrySendError::Full(job)) => {
            log::warn!("Screenshot encoder queue is full");
            fail_screenshot_job(job, "Screenshot encoder is busy; please try again.");
        }
        Err(std::sync::mpsc::TrySendError::Disconnected(job)) => {
            log::error!("Screenshot encoder worker stopped");
            fail_screenshot_job(job, "Screenshot encoder is unavailable.");
        }
    }
}

fn handle_screenshot_job(mut job: ScreenshotEncodeJob) {
    {
        let pending = SCREENSHOTS.lock().unwrap();
        job.screenshots
            .retain(|screenshot| pending.is_in_flight(screenshot));
    }
    if job.screenshots.is_empty() {
        return;
    }

    if !job.msg.is_empty() {
        let msg = std::mem::take(&mut job.msg);
        fail_screenshot_job(job, &msg);
        return;
    }
    if !screenshot_dimensions_are_bounded(job.width, job.height) {
        fail_screenshot_job(job, "Screenshot dimensions exceed the safety limit.");
        return;
    }
    let Some(expected_len) = job
        .width
        .checked_mul(job.height)
        .and_then(|pixels| pixels.checked_mul(4))
    else {
        fail_screenshot_job(job, "Screenshot dimensions exceed the safety limit.");
        return;
    };
    if job.rgba.len() != expected_len {
        fail_screenshot_job(job, "Screenshot pixel data is invalid.");
        return;
    }

    let mut png = BoundedScreenshotPng::new();
    let encoded = (|| -> ResultType<()> {
        let mut encoder =
            repng::Options::smallest(job.width as _, job.height as _).build(&mut png)?;
        encoder.write(&job.rgba)?;
        encoder.finish()?;
        Ok(())
    })();
    if let Err(err) = encoded {
        log::error!("Failed to encode screenshot PNG: {err}");
        fail_screenshot_job(job, "Failed to encode screenshot.");
        return;
    }
    let png = png.into_bytes();
    if png.len() > crate::peer_text::MAX_PEER_SCREENSHOT_RESPONSE_BYTES {
        log::warn!(
            "Rejecting encoded screenshot of {} bytes (limit {})",
            png.len(),
            crate::peer_text::MAX_PEER_SCREENSHOT_RESPONSE_BYTES
        );
        fail_screenshot_job(job, "Encoded screenshot exceeds the safety limit.");
        return;
    }

    let png = bytes::Bytes::from(png);
    for screenshot in job.screenshots {
        if SCREENSHOTS.lock().unwrap().is_in_flight(&screenshot) {
            complete_screenshot_work(screenshot, "", &png);
        }
    }
}

#[cfg(test)]
mod video_frame_ack_tests {
    use super::*;

    static ACK_TEST_LOCK: Mutex<()> = Mutex::new(());

    fn ids(values: &[i32]) -> HashSet<i32> {
        values.iter().copied().collect()
    }

    fn prepare(
        controller: &VideoFrameController,
        connection_ids: &HashSet<i32>,
        generation: u64,
    ) -> u64 {
        controller
            .prepare(connection_ids, generation)
            .expect("test acknowledgement generation must be valid");
        generation
    }

    #[test]
    fn r_s11eg_monitor_and_camera_acknowledgements_are_source_exact() {
        let _test = ACK_TEST_LOCK.lock().unwrap();
        let monitor = VideoFrameController::new(VideoSource::Monitor, 10_001).unwrap();
        let camera = VideoFrameController::new(VideoSource::Camera(1), 10_001).unwrap();
        let replacement = VideoFrameController::new(VideoSource::Camera(2), 10_001).unwrap();
        let monitor_round = prepare(&monitor, &ids(&[11]), 1);
        let camera_round = prepare(&camera, &ids(&[12]), 1);
        let replacement_round = prepare(&replacement, &ids(&[12]), 1);

        notify_video_frame_fetched(VideoSource::Monitor, 10_001, monitor_round, 11, None);
        assert!(monitor.wait_for_progress(Duration::ZERO, Duration::ZERO));
        assert!(!camera.wait_for_progress(Duration::ZERO, Duration::ZERO));

        notify_video_frame_fetched(VideoSource::Camera(1), 10_001, camera_round, 12, None);
        assert!(camera.wait_for_progress(Duration::ZERO, Duration::ZERO));
        assert!(!replacement.wait_for_progress(Duration::ZERO, Duration::ZERO));
        notify_video_frame_fetched(VideoSource::Camera(2), 10_001, replacement_round, 12, None);
        assert!(replacement.wait_for_progress(Duration::ZERO, Duration::ZERO));
    }

    #[test]
    fn r_s11fl_one_exact_peer_receipt_paces_shared_capture_without_the_slow_peer() {
        let _test = ACK_TEST_LOCK.lock().unwrap();
        let controller = VideoFrameController::new(VideoSource::Monitor, 10_002).unwrap();
        let round = prepare(&controller, &ids(&[21, 22]), 1);

        notify_video_frame_fetched(VideoSource::Monitor, 10_002, round, 99, None);
        assert!(!controller.wait_for_progress(Duration::ZERO, Duration::ZERO));

        notify_video_frame_fetched(VideoSource::Monitor, 10_002, round, 21, None);
        assert!(controller.wait_for_progress(Duration::ZERO, Duration::ZERO));
        retire_video_frame_connection(21);
        assert!(controller.wait_for_progress(Duration::ZERO, Duration::ZERO));
    }

    #[test]
    fn r_s11fl_blocked_capture_wait_wakes_on_one_exact_peer_receipt() {
        let _test = ACK_TEST_LOCK.lock().unwrap();
        let controller = VideoFrameController::new(VideoSource::Monitor, 10_008).unwrap();
        let round = prepare(&controller, &ids(&[23, 24]), 1);
        let wait_state = Arc::clone(&controller.state);
        let (wait_result_tx, wait_result_rx) = std::sync::mpsc::sync_channel(0);

        let waiter = std::thread::spawn(move || {
            let advanced = controller.wait_for_progress(Duration::from_secs(5), Duration::ZERO);
            wait_result_tx
                .send(advanced)
                .expect("test wait-result receiver must remain live");
        });
        let waiter_deadline = Instant::now() + Duration::from_secs(1);
        while !wait_state
            .test_waiter_blocked
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            assert!(
                Instant::now() < waiter_deadline,
                "test capture waiter must enter the condition-variable wait"
            );
            std::thread::yield_now();
        }
        assert!(matches!(
            wait_result_rx.recv_timeout(Duration::from_millis(100)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));

        notify_video_frame_fetched(VideoSource::Monitor, 10_008, round, 23, None);
        assert!(wait_result_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("one exact peer receipt must wake the shared capture wait"));
        waiter.join().expect("test capture waiter must not panic");
    }

    /// All viewers get the same frames. One that is a little slower would lose every other one, and each loss costs all of
    /// them a key frame.
    #[test]
    fn the_capture_gives_a_slower_viewer_a_moment_and_no_more() {
        let _test = ACK_TEST_LOCK.lock().unwrap();
        let controller = VideoFrameController::new(VideoSource::Monitor, 10_009).unwrap();
        let (moment, long) = (Duration::from_millis(80), Duration::from_secs(5));
        let fetched = |round, viewer| notify_video_frame_fetched(VideoSource::Monitor, 10_009, round, viewer, None);
        let begun = Instant::now();
        let round = prepare(&controller, &ids(&[41, 42]), 1);
        fetched(round, 41);
        assert!(!controller.wait_for_progress(Duration::ZERO, moment));
        assert!(controller.wait_for_progress(long, moment));
        assert!(begun.elapsed() >= moment && begun.elapsed() < long / 2);
        // Both can take the next one, or one of them has lost this one: nobody has to wait.
        for is_lost in [false, true] {
            let round = prepare(&controller, &ids(&[41, 42]), 2 + u64::from(is_lost));
            fetched(round, 41);
            if is_lost {
                retire_video_frame_round(VideoSource::Monitor, 10_009, round, 42);
            } else {
                fetched(round, 42);
            }
            assert!(controller.wait_for_progress(Duration::ZERO, long));
        }
        // A frame that all have lost is no progress.
        let round = prepare(&controller, &ids(&[41]), 9);
        retire_video_frame_round(VideoSource::Monitor, 10_009, round, 41);
        assert!(!controller.wait_for_progress(Duration::ZERO, Duration::ZERO));
    }

    #[test]
    fn r_s11fb_late_completion_cannot_satisfy_a_new_round() {
        let _test = ACK_TEST_LOCK.lock().unwrap();
        let controller = VideoFrameController::new(VideoSource::Monitor, 10_003).unwrap();
        let old_round = prepare(&controller, &ids(&[31]), 1);
        let current_round = prepare(&controller, &ids(&[31]), 2);

        notify_video_frame_fetched(VideoSource::Monitor, 10_003, old_round, 31, None);
        assert!(!controller.wait_for_progress(Duration::ZERO, Duration::ZERO));
        notify_video_frame_fetched(VideoSource::Monitor, 10_003, current_round, 31, None);
        assert!(controller.wait_for_progress(Duration::ZERO, Duration::ZERO));
    }

    #[test]
    fn r_s11fb_local_disconnect_retires_all_exact_pending_sources() {
        let _test = ACK_TEST_LOCK.lock().unwrap();
        let monitor = VideoFrameController::new(VideoSource::Monitor, 10_004).unwrap();
        let camera = VideoFrameController::new(VideoSource::Camera(0), 10_004).unwrap();
        prepare(&monitor, &ids(&[31]), 1);
        prepare(&camera, &ids(&[31]), 1);

        retire_video_frame_connection(31);
        assert!(monitor.wait_for_progress(Duration::ZERO, Duration::ZERO));
        assert!(camera.wait_for_progress(Duration::ZERO, Duration::ZERO));
    }

    #[test]
    fn r_s11fl_superseded_frame_is_not_peer_progress_for_its_exact_round() {
        let _test = ACK_TEST_LOCK.lock().unwrap();
        let controller = VideoFrameController::new(VideoSource::Monitor, 10_005).unwrap();
        let old_round = prepare(&controller, &ids(&[32]), 1);
        let current_round = prepare(&controller, &ids(&[32]), 2);

        retire_video_frame_round(VideoSource::Monitor, 10_005, old_round, 32);
        assert!(!controller.wait_for_progress(Duration::ZERO, Duration::ZERO));
        retire_video_frame_round(VideoSource::Monitor, 10_005, current_round, 32);
        assert!(!controller.wait_for_progress(Duration::ZERO, Duration::ZERO));
        notify_video_frame_fetched(VideoSource::Monitor, 10_005, current_round, 32, None);
        assert!(
            !controller.wait_for_progress(Duration::ZERO, Duration::ZERO),
            "a receipt for a locally retired candidate must remain inert"
        );

        let successor_round = prepare(&controller, &ids(&[32]), 3);
        notify_video_frame_fetched(
            VideoSource::Monitor,
            10_005,
            successor_round,
            32,
            None,
        );
        assert!(controller.wait_for_progress(Duration::ZERO, Duration::ZERO));
    }

    #[test]
    fn r_s11fl_empty_or_fully_disconnected_round_does_not_delay_capture() {
        let _test = ACK_TEST_LOCK.lock().unwrap();
        let controller = VideoFrameController::new(VideoSource::Monitor, 10_006).unwrap();

        prepare(&controller, &HashSet::new(), 1);
        assert!(controller.wait_for_progress(Duration::ZERO, Duration::ZERO));

        prepare(&controller, &ids(&[33, 34]), 2);
        retire_video_frame_connection(33);
        assert!(!controller.wait_for_progress(Duration::ZERO, Duration::ZERO));
        retire_video_frame_connection(34);
        assert!(controller.wait_for_progress(Duration::ZERO, Duration::ZERO));
    }

    #[test]
    fn r_s11fl_refresh_interrupts_an_obsolete_capture_wait() {
        let _test = ACK_TEST_LOCK.lock().unwrap();
        let controller = VideoFrameController::new(VideoSource::Monitor, 10_007).unwrap();
        let service = GenericService::new("video-refresh-wait-test".to_owned(), false);
        prepare(&controller, &ids(&[35]), 1);

        assert!(!frame_wait_can_finish(
            &service,
            &controller,
            Duration::ZERO,
            Duration::ZERO
        ));
        service.set_option_bool(OPTION_REFRESH, true);
        assert!(frame_wait_can_finish(&service, &controller, Duration::ZERO, Duration::ZERO));
    }

    #[test]
    fn r_s11eg_controller_registration_is_bounded_and_exactly_retired() {
        let _test = ACK_TEST_LOCK.lock().unwrap();
        let controllers = (0..MAX_VIDEO_FRAME_ACK_CONTROLLERS)
            .map(|display_idx| {
                VideoFrameController::new(VideoSource::Monitor, 20_000 + display_idx)
            })
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert!(VideoFrameController::new(VideoSource::Camera(0), 30_000).is_err());
        assert!(
            VideoFrameController::new(VideoSource::Monitor, 20_000).is_err(),
            "an active stream key must not be adopted or replaced"
        );

        drop(controllers);
        VideoFrameController::new(VideoSource::Monitor, 20_000).unwrap();
    }

    #[test]
    fn r_s11eg_acknowledgement_round_is_installed_before_frame_enqueue() {
        let _test = ACK_TEST_LOCK.lock().unwrap();
        let service = GenericService::new("ack-order-test".to_owned(), false);
        let (sender, mut receiver) = crate::server::connection::video_egress_channel();
        service.on_subscribe(ConnInner::new(41, None, Some(sender)));
        let mut video = VideoFrame::new();
        video.display = 0;
        video.set_rgb(RGB::new());
        let mut message = Message::new();
        message.set_video_frame(video);

        service
            .send_video_frame_with_targets(
                message,
                VideoSource::Monitor,
                0,
                |connection_ids, generation| {
                    assert_eq!(connection_ids, &ids(&[41]));
                    assert_eq!(generation, 1);
                    assert!(
                        receiver.try_recv().is_none(),
                        "the frame must not be enqueued before acknowledgement ownership exists"
                    );
                    Ok(())
                },
            )
            .unwrap();
        let Some(crate::server::connection::VideoEgressItem::Frame(frame)) = receiver.try_recv()
        else {
            panic!("the frame must be enqueued after exact targets are prepared");
        };
        assert_eq!(frame.test_identity_generation(), 1);
        assert_eq!(frame.test_wire_generation(), Some(1));

        let mut second_video = VideoFrame::new();
        second_video.display = 0;
        second_video.set_rgb(RGB::new());
        let mut second_message = Message::new();
        second_message.set_video_frame(second_video);
        service
            .send_video_frame_with_targets(
                second_message,
                VideoSource::Monitor,
                0,
                |connection_ids, generation| {
                    assert_eq!(connection_ids, &ids(&[41]));
                    assert_eq!(generation, 2);
                    Ok(())
                },
            )
            .unwrap();
        let Some(crate::server::connection::VideoEgressItem::Frame(frame)) = receiver.try_recv()
        else {
            panic!("the restarted producer must retain service-lifetime generation ownership");
        };
        assert_eq!(frame.test_identity_generation(), 2);
        assert_eq!(frame.test_wire_generation(), Some(2));
    }

    #[test]
    fn r_s11fk_controller_rejects_zero_and_reused_wire_generations() {
        let state = VideoFrameAckState::default();
        let connection_ids = ids(&[51]);
        assert!(state.prepare(&connection_ids, 0).is_err());
        state.prepare(&connection_ids, 9).unwrap();
        state.reset();
        assert!(state.prepare(&connection_ids, 9).is_err());
        assert!(state.prepare(&connection_ids, 8).is_err());
        state.prepare(&connection_ids, 10).unwrap();
    }
}

#[cfg(test)]
mod screenshot_ownership_tests {
    use super::*;

    fn sender() -> Sender {
        let (tx, _rx) = crate::server::connection::control_egress_channel();
        tx
    }

    #[test]
    fn r_s11ef_concurrent_connections_keep_distinct_screenshot_requests() {
        let mut pending = PendingScreenshots::default();
        let first_tx = sender();
        let second_tx = sender();
        pending
            .replace(11, VideoSource::Monitor, 0, "first".to_owned(), first_tx)
            .unwrap();
        pending
            .replace(12, VideoSource::Monitor, 0, "second".to_owned(), second_tx)
            .unwrap();

        let mut work = pending.take_for_frame(VideoSource::Monitor, 0);
        work.sort_by_key(|screenshot| screenshot.connection_id);
        assert_eq!(work.len(), 2);
        assert_eq!(work[0].connection_id, 11);
        assert_eq!(work[0].request.sid, "first");
        assert_eq!(work[1].connection_id, 12);
        assert_eq!(work[1].request.sid, "second");
    }

    #[test]
    fn r_s11ef_in_flight_request_has_one_replaceable_successor() {
        let mut pending = PendingScreenshots::default();
        let tx = sender();
        pending
            .replace(21, VideoSource::Monitor, 1, "first".to_owned(), tx.clone())
            .unwrap();
        let mut first = pending.take_for_frame(VideoSource::Monitor, 1);
        assert_eq!(first.len(), 1);

        pending
            .replace(21, VideoSource::Monitor, 1, "second".to_owned(), tx.clone())
            .unwrap();
        pending
            .replace(21, VideoSource::Monitor, 1, "latest".to_owned(), tx.clone())
            .unwrap();
        assert!(pending.take_for_frame(VideoSource::Monitor, 1).is_empty());

        let first = first.pop().unwrap();
        pending.complete(first.connection_id, &first.tx);
        let successor = pending.take_for_frame(VideoSource::Monitor, 1);
        assert_eq!(successor.len(), 1);
        assert_eq!(successor[0].request.sid, "latest");
    }

    #[test]
    fn r_s11ef_stale_channel_cannot_cancel_reused_connection_id() {
        let mut pending = PendingScreenshots::default();
        let stale_tx = sender();
        let replacement_tx = sender();
        pending
            .replace(
                31,
                VideoSource::Monitor,
                0,
                "stale".to_owned(),
                stale_tx.clone(),
            )
            .unwrap();
        pending
            .replace(
                31,
                VideoSource::Camera(0),
                2,
                "replacement".to_owned(),
                replacement_tx.clone(),
            )
            .unwrap();

        pending.cancel(31, &stale_tx);
        let work = pending.take_for_frame(VideoSource::Camera(0), 2);
        assert_eq!(work.len(), 1);
        assert_eq!(work[0].request.sid, "replacement");
        assert!(work[0].tx.same_channel(&replacement_tx));
    }

    #[test]
    fn r_s11ef_disconnect_retires_pending_and_in_flight_authority() {
        let mut pending = PendingScreenshots::default();
        let pending_tx = sender();
        let in_flight_tx = sender();
        pending
            .replace(
                35,
                VideoSource::Monitor,
                0,
                "pending".to_owned(),
                pending_tx.clone(),
            )
            .unwrap();
        pending
            .replace(
                36,
                VideoSource::Monitor,
                0,
                "in-flight".to_owned(),
                in_flight_tx.clone(),
            )
            .unwrap();
        let work = pending.take_for_frame(VideoSource::Monitor, 0);
        assert_eq!(work.len(), 2);

        pending.cancel(35, &pending_tx);
        pending.cancel(36, &in_flight_tx);
        assert!(!pending.owners.contains_key(&35));
        assert!(!pending.owners.contains_key(&36));
        assert!(work
            .iter()
            .all(|screenshot| !pending.is_in_flight(screenshot)));
    }

    #[test]
    fn r_s11ef_texture_retry_never_overwrites_newer_pending_request() {
        let mut pending = PendingScreenshots::default();
        let tx = sender();
        pending
            .replace(41, VideoSource::Monitor, 3, "old".to_owned(), tx.clone())
            .unwrap();
        let mut old = pending.take_for_frame(VideoSource::Monitor, 3);
        pending
            .replace(41, VideoSource::Monitor, 3, "new".to_owned(), tx.clone())
            .unwrap();
        pending.retry_after_texture(old.pop().unwrap());

        let work = pending.take_for_frame(VideoSource::Monitor, 3);
        assert_eq!(work.len(), 1);
        assert_eq!(work[0].request.sid, "new");
        assert!(!work[0].request.restore_vram);
    }

    #[test]
    fn r_s11ef_texture_retry_is_owned_and_happens_only_once() {
        let mut pending = PendingScreenshots::default();
        let tx = sender();
        pending
            .replace(51, VideoSource::Monitor, 4, "retry".to_owned(), tx)
            .unwrap();
        let mut first = pending.take_for_frame(VideoSource::Monitor, 4);
        pending.retry_after_texture(first.pop().unwrap());

        let retry = pending.take_for_frame(VideoSource::Monitor, 4);
        assert_eq!(retry.len(), 1);
        assert_eq!(retry[0].request.sid, "retry");
        assert!(retry[0].request.restore_vram);
    }

    #[test]
    fn r_s11ef_screenshot_owner_table_is_bounded() {
        let mut pending = PendingScreenshots::default();
        for connection_id in 0..MAX_SCREENSHOT_REQUEST_OWNERS {
            pending
                .replace(
                    connection_id as i32,
                    VideoSource::Monitor,
                    0,
                    format!("request-{connection_id}"),
                    sender(),
                )
                .unwrap();
        }
        assert_eq!(pending.owners.len(), MAX_SCREENSHOT_REQUEST_OWNERS);
        assert_eq!(
            pending.replace(
                MAX_SCREENSHOT_REQUEST_OWNERS as i32,
                VideoSource::Monitor,
                0,
                "overflow".to_owned(),
                sender(),
            ),
            Err(ScreenshotAdmissionError::Capacity)
        );
        pending
            .replace(
                0,
                VideoSource::Camera(0),
                1,
                "replacement".to_owned(),
                sender(),
            )
            .unwrap();
        assert_eq!(pending.owners.len(), MAX_SCREENSHOT_REQUEST_OWNERS);
    }

    #[test]
    fn r_s11ef_screenshot_dimensions_and_pixels_are_bounded() {
        assert!(screenshot_dimensions_are_bounded(1920, 1080));
        assert!(!screenshot_dimensions_are_bounded(0, 1080));
        assert!(!screenshot_dimensions_are_bounded(
            crate::peer_text::MAX_PEER_SCREENSHOT_DIMENSION as usize + 1,
            1
        ));
        assert!(!screenshot_dimensions_are_bounded(8_193, 8_193));
    }

    #[test]
    fn r_s11ef_png_writer_stops_at_encoded_byte_limit() {
        let mut png = BoundedScreenshotPng::with_limit(4);
        std::io::Write::write_all(&mut png, b"1234").unwrap();
        assert!(std::io::Write::write_all(&mut png, b"5").is_err());
        assert_eq!(png.into_bytes(), b"1234");
    }
}

#[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
mod refresh_tests {
    use super::*;

    #[test]
    fn a_refresh_reaches_only_the_displays_its_own_session_watches() {
        let camera = VideoSource::Camera(7);
        let mut server = Server {
            connections: Default::default(),
            services: Default::default(),
            #[cfg(target_os = "linux")]
            camera_pool: Default::default(),
            #[cfg(target_os = "linux")]
            camera_connections: Default::default(),
            #[cfg(target_os = "linux")]
            retiring_camera_services: Vec::new(),
        };
        let mut services = Vec::new();
        for (source, display, viewers) in [
            (VideoSource::Monitor, 0, vec![1, 2]),
            (VideoSource::Monitor, 1, vec![1]),
            (VideoSource::Monitor, 10, vec![2]),
            (camera, 0, vec![3]),
            (VideoSource::Camera(8), 0, vec![]),
        ] {
            let service = GenericService::new(get_service_name(source, display), true);
            for viewer in viewers {
                service.on_subscribe(ConnInner::new(viewer, None, None));
            }
            server.add_service(Box::new(service.clone()));
            services.push(service);
        }
        let refreshed = |source, conn_id, display: Option<usize>| {
            refresh_watched(&server, source, conn_id, OPTION_REFRESH, |watched| {
                display.map_or(true, |display| display == watched)
            });
            let mut names = Vec::new();
            for service in &services {
                if service.is_option_true(OPTION_REFRESH) {
                    service.set_option_bool(OPTION_REFRESH, false);
                    names.push(service.name());
                }
            }
            names
        };

        assert_eq!(refreshed(camera, 3, None), ["camera7-0"]);
        assert_eq!(
            refreshed(VideoSource::Monitor, 1, None),
            ["monitor0", "monitor1"]
        );
        assert_eq!(refreshed(VideoSource::Monitor, 1, Some(1)), ["monitor1"]);
        assert!(refreshed(VideoSource::Monitor, 1, Some(10)).is_empty());
        assert!(refreshed(VideoSource::Monitor, 3, None).is_empty());
        assert!(refreshed(VideoSource::Camera(8), 3, None).is_empty());
    }

    #[test]
    fn dxgi_gets_another_chance_soon_and_then_ever_more_rarely() {
        let start = Instant::now();
        let after = |seconds| start + Duration::from_secs(seconds);
        let mut way_back = WayBackToDxgi::default();
        assert!(!way_back.is_due(after(1000)), "GDI by choice stays");

        way_back.lost(start);
        assert!(!way_back.is_due(start) && way_back.is_due(after(1)));
        way_back.lost(after(1));
        assert!(!way_back.is_due(after(2)) && way_back.is_due(after(3)));
        for _ in 0..9 {
            way_back.lost(after(3));
        }
        assert!(!way_back.is_due(after(62)) && way_back.is_due(after(63)));

        // It came back at 63 and works for an hour.
        way_back.lost(after(3663));
        assert!(way_back.is_due(after(3664)));
    }

    #[test]
    fn a_capture_error_stands_unless_gdi_takes_over() {
        let lost = || std::io::Error::from(std::io::ErrorKind::ConnectionReset);

        assert!(retry_through_gdi(false, || true, lost()).is_ok());
        let error = retry_through_gdi(false, || false, lost()).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::ConnectionReset);
        let error = retry_through_gdi(true, || panic!("already GDI"), lost()).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::ConnectionReset);
    }
}
