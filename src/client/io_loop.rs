#[cfg(not(target_os = "ios"))]
use crate::client::ClientClipboardSession;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use crate::clipboard::{ClipboardSide, ClipboardWriter};
#[cfg(not(any(target_os = "ios")))]
use crate::{
    audio_egress_channel, audio_service, clipboard::CLIPBOARD_INTERVAL, AudioEgressReceiver,
    ConnInner, CLIENT_SERVER,
};
use crate::{
    client::{
        self, classify_connection_error, new_voice_call_close, new_voice_call_request,
        AudioFormatAdmission, AudioFrameAdmission, Client, ConnectionErrorPresentation, Data, Interface,
        LoginConfigHandler, OwnedMediaThread, OwnedVideoThread, QualityStatus, VideoControl,
        VideoControlAdmission, VideoFrameAdmission, ViewerCommandReceiver, ViewerCommandSender,
        MAX_PEER_VIDEO_DISPLAYS, SEC30,
    },
    clipboard::wire,
    common::get_default_sound_input,
    peer_text::bound_peer_notification_details,
    ui_session_interface::{Again, InvokeUiSession, Session},
};
#[cfg(feature = "unix-file-copy-paste")]
use crate::{clipboard::try_empty_clipboard_files, clipboard_file::unix_file_clip};
#[cfg(any(
    target_os = "windows",
    all(target_os = "macos", feature = "unix-file-copy-paste")
))]
use clipboard::ContextSend;
use hbb_common::futures::{future::BoxFuture, stream::FuturesUnordered, FutureExt, StreamExt};
use super::recording::{RecordingAttempt, RecordingStatus};
use super::network_return::{kind_of, Keeper, Next};
use super::silence::{self, Silence};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use crate::clipboard::age::HostClip;
use hbb_common::ResultType;
use hbb_common::{
    allow_err,
    config::{self, Config, LocalConfig, TransferSerde},
    fs::{
        self, can_enable_overwrite_detection, get_string, new_send_confirm,
        DigestCheckResult, RemoveJobMeta,
    },
    path_style::ChangedNames,
    get_time, log,
    message_proto::{option_message::BoolOption, permission_info::Permission, *},
    protobuf::{self, Message as _},
    rendezvous_proto::ConnType,
    timeout,
    tokio::{
        self,
        sync::mpsc,
        time::{self, Duration, Instant},
    },
    Stream, VIDEO_FRAME_RECEIPT_VERSION,
};
use scrap::CodecFormat;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    num::NonZeroI64,
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, AtomicUsize, Ordering},
        Arc, RwLock,
    },
};

const MAX_PENDING_SCREENSHOT_RESPONSES: usize = 8;
const MAX_PEER_INFO_PLATFORM_ADDITIONS_BYTES: usize = 8 * 1024;
const MAX_PEER_INFO_RESOLUTIONS: usize = 256;
const MAX_PEER_WINDOWS_SESSIONS: usize = 64;
const MAX_PEER_PLATFORM_ADDITION_LIST_ITEMS: usize = 64;
const MAX_PEER_PRIVACY_MODE_IMPLS: usize = 8;
const MAX_PEER_DISPLAY_DIMENSION: i32 = 32_768;
const MAX_PEER_DISPLAY_ORIGIN_ABS: i32 = 1_000_000;
const MAX_PEER_DISPLAY_SCALE: f64 = 16.0;
const PRIVACY_MODE_RESPONSE_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_PENDING_VIEWER_FILE_WRITES: usize = 256;
const MAX_PENDING_VIEWER_FILE_WRITE_BYTES: usize = hbb_common::cpace::MAX_SESSION_PACKET * 2;
const VIEWER_FILE_WRITE_TIMEOUT: Duration = Duration::from_secs(30);
/// How often the list of the transfers is saved while they run.
const SAVE_TRANSFERS_INTERVAL: Duration = Duration::from_secs(5);
/// Each selected file is a transfer, and there can be thousands of small ones. To save the list for each of them
/// takes longer than to transfer them.
const SAVE_ENDED_TRANSFERS_INTERVAL: Duration = Duration::from_secs(1);
#[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
const CLIPBOARD_RESPONSE_FAIL: i32 = 0x2;

#[cfg(all(test, target_os = "linux", feature = "flutter"))]
mod display_list_tests;

#[cfg(all(test, target_os = "linux"))]
mod file_resume_tests;

#[cfg(all(test, target_os = "linux", feature = "flutter"))]
mod frame_rate_tests;

#[cfg(all(test, target_os = "linux"))]
mod recording_status_tests;

#[cfg(all(test, target_os = "linux"))]
mod voice_call_tests;

#[cfg(all(test, target_os = "linux", feature = "unix-file-copy-paste"))]
mod hostile_host_tests;

mod files_in;
use files_in::FilesIn;
mod transfer_queue;
use transfer_queue::{NewTransfer, QueuedTransfer, TransferQueue};

#[derive(Default)]
struct VideoFrameReceiptTracker {
    last_generation: HashMap<usize, u64>,
    /// Up to which frame the host knows that the decoder has taken them.
    told: HashMap<usize, u64>,
}

impl VideoFrameReceiptTracker {
    fn reset(&mut self) {
        self.last_generation.clear();
        self.told.clear();
    }

    /// The last frame of this display that waits for no decoder any more, if `oldest_waiting` still does.
    fn taken(&mut self, display: usize, oldest_waiting: Option<u64>) -> u64 {
        let last = self.last_generation.get(&display).copied().unwrap_or(0);
        let taken = oldest_waiting.map_or(last, |oldest| oldest.saturating_sub(1));
        let told = self.told.entry(display).or_default();
        *told = taken.max(*told);
        *told
    }

    fn admit(
        &mut self,
        display: usize,
        generation: u64,
    ) -> Result<VideoFrameReceipt, &'static str> {
        if display >= MAX_PEER_VIDEO_DISPLAYS {
            return Err("video frame receipt display is outside the bounded peer display set");
        }
        if generation == 0 {
            return Err("video frame receipt generation is zero");
        }
        if self
            .last_generation
            .get(&display)
            .map_or(false, |last| generation <= *last)
        {
            return Err("video frame receipt generation is not strictly monotonic");
        }
        self.last_generation.insert(display, generation);
        Ok(VideoFrameReceipt {
            display: i32::try_from(display)
                .map_err(|_| "video frame receipt display is not representable")?,
            generation,
            ..Default::default()
        })
    }
}

/// How the host learns that a picture has arrived.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum VideoReceipts {
    /// By its display and generation.
    Exact,
    /// A host up to 1.4.7-hardened.6 waits only for a sign that something has arrived.
    Plain,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ViewerVideoRefreshRequest {
    All,
    Display(usize),
    /// Not a wish of the user: the decoder cannot go on without one.
    KeyFrame(usize),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ViewerVideoRefreshAdmissionError {
    Capacity,
    Closed,
}

#[derive(Default)]
struct ViewerVideoRefreshState {
    all: bool,
    displays: VecDeque<usize>,
    /// None of these is in `displays`.
    key_frames: VecDeque<usize>,
    closed: bool,
}

#[derive(Clone)]
pub(crate) struct ViewerVideoRefreshSender {
    state: Arc<std::sync::Mutex<ViewerVideoRefreshState>>,
    wake: mpsc::Sender<()>,
}

pub(crate) struct ViewerVideoRefreshReceiver {
    state: Arc<std::sync::Mutex<ViewerVideoRefreshState>>,
    wake: mpsc::Receiver<()>,
}

pub(crate) fn viewer_video_refresh_channel(
) -> (ViewerVideoRefreshSender, ViewerVideoRefreshReceiver) {
    let state = Arc::new(std::sync::Mutex::new(ViewerVideoRefreshState::default()));
    let (wake, receiver) = mpsc::channel(1);
    (
        ViewerVideoRefreshSender {
            state: Arc::clone(&state),
            wake,
        },
        ViewerVideoRefreshReceiver {
            state,
            wake: receiver,
        },
    )
}

impl ViewerVideoRefreshSender {
    pub(crate) fn request(
        &self,
        request: ViewerVideoRefreshRequest,
    ) -> Result<(), ViewerVideoRefreshAdmissionError> {
        {
            let mut state = self.state.lock().unwrap();
            if state.closed {
                return Err(ViewerVideoRefreshAdmissionError::Closed);
            }
            match request {
                ViewerVideoRefreshRequest::All => {
                    state.all = true;
                    state.displays.clear();
                    state.key_frames.clear();
                }
                ViewerVideoRefreshRequest::Display(display) => {
                    if !state.all && !state.displays.contains(&display) {
                        if state.displays.len() >= MAX_PEER_VIDEO_DISPLAYS {
                            return Err(ViewerVideoRefreshAdmissionError::Capacity);
                        }
                        state.displays.push_back(display);
                        state.key_frames.retain(|other| *other != display);
                    }
                }
                ViewerVideoRefreshRequest::KeyFrame(display) => {
                    if !state.all && !state.displays.contains(&display) && !state.key_frames.contains(&display) {
                        if state.key_frames.len() >= MAX_PEER_VIDEO_DISPLAYS {
                            return Err(ViewerVideoRefreshAdmissionError::Capacity);
                        }
                        state.key_frames.push_back(display);
                    }
                }
            }
        }

        match self.wake.try_send(()) {
            Ok(()) | Err(mpsc::error::TrySendError::Full(_)) => Ok(()),
            Err(mpsc::error::TrySendError::Closed(_)) => {
                let mut state = self.state.lock().unwrap();
                state.closed = true;
                state.all = false;
                state.displays.clear();
                state.key_frames.clear();
                Err(ViewerVideoRefreshAdmissionError::Closed)
            }
        }
    }
}

impl ViewerVideoRefreshReceiver {
    fn take_next(&self) -> Option<ViewerVideoRefreshRequest> {
        let mut state = self.state.lock().unwrap();
        if state.all {
            state.all = false;
            Some(ViewerVideoRefreshRequest::All)
        } else {
            let display = state.displays.pop_front().map(ViewerVideoRefreshRequest::Display);
            display.or_else(|| state.key_frames.pop_front().map(ViewerVideoRefreshRequest::KeyFrame))
        }
    }

    async fn recv(&mut self) -> Option<ViewerVideoRefreshRequest> {
        loop {
            if let Some(request) = self.take_next() {
                return Some(request);
            }
            self.wake.recv().await?;
        }
    }

    #[cfg(test)]
    pub(crate) fn try_recv(&self) -> Option<ViewerVideoRefreshRequest> {
        self.take_next()
    }
}

impl Drop for ViewerVideoRefreshReceiver {
    fn drop(&mut self) {
        {
            let mut state = self.state.lock().unwrap();
            state.closed = true;
            state.all = false;
            state.displays.clear();
            state.key_frames.clear();
        }
        self.wake.close();
    }
}

fn is_video_refresh_message(message: &Message) -> bool {
    matches!(
        &message.union,
        Some(message::Union::Misc(misc))
            if matches!(
                &misc.union,
                Some(
                    misc::Union::RefreshVideo(_)
                        | misc::Union::RefreshVideoDisplay(_)
                )
            )
    )
}

fn is_display_control_message(message: &Message) -> bool {
    matches!(
        &message.union,
        Some(message::Union::Misc(misc))
            if matches!(
                &misc.union,
                Some(
                    misc::Union::SwitchDisplay(_)
                        | misc::Union::CaptureDisplays(_)
                )
            )
    )
}

fn native_video_frame_runtime_supported(vf: &VideoFrame) -> bool {
    let format = CodecFormat::from(vf);
    if format == CodecFormat::AV1 {
        log::warn!("dropping peer AV1 video frame before viewer state admission");
        false
    } else {
        true
    }
}

pub(crate) fn starts_video_sequence(vf: &VideoFrame) -> bool {
    use video_frame::Union::*;
    match &vf.union {
        Some(vf) => match vf {
            Vp8s(f) | Vp9s(f) | Av1s(f) | H264s(f) | H265s(f) => {
                f.frames.first().map_or(false, |frame| frame.key)
            }
            Rgb(_) | Yuv(_) => true,
            _ => false,
        },
        None => false,
    }
}

struct VoiceCallAudio {
    #[cfg(not(target_os = "ios"))]
    subscription: Option<ConnInner>,
    #[cfg(not(target_os = "ios"))]
    input_lease: Option<audio_service::VoiceCallInputLease>,
    #[cfg(not(target_os = "ios"))]
    receiver: AudioEgressReceiver,
}

impl VoiceCallAudio {
    #[cfg(not(target_os = "ios"))]
    fn new(
        subscription: ConnInner,
        input_lease: audio_service::VoiceCallInputLease,
        receiver: AudioEgressReceiver,
    ) -> Self {
        Self {
            subscription: Some(subscription),
            input_lease: Some(input_lease),
            receiver,
        }
    }

    fn stop(&mut self) {
        #[cfg(not(target_os = "ios"))]
        {
            if let Some(subscription) = self.subscription.take() {
                // Removing the exact subscription and dropping our retained copy closes capture
                // admission before the input lease can release the process-wide source.
                CLIENT_SERVER
                    .write()
                    .unwrap()
                    .subscribe(audio_service::NAME, subscription, false);
            }
            drop(self.input_lease.take());
        }
    }
}

impl Drop for VoiceCallAudio {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(not(target_os = "ios"))]
async fn recv_voice_call_audio(voice_call: &mut Option<VoiceCallAudio>) -> Option<Arc<Message>> {
    match voice_call.as_mut() {
        Some(voice_call) => voice_call.receiver.recv().await.map(|(_, message)| message),
        None => std::future::pending().await,
    }
}

#[cfg(target_os = "ios")]
async fn recv_voice_call_audio(voice_call: &mut Option<VoiceCallAudio>) -> Option<Arc<Message>> {
    let _ = voice_call;
    std::future::pending().await
}

// R-S11ed: this is the sole owner of the delayed click for a picture that was admitted by one
// Remote/network round. Normal replacement and final teardown abort and await the exact task;
// hard-drop still aborts it, and the task carries only that Remote's exact sender.
#[derive(Default)]
struct OwnedWakingClickTask {
    task: Option<tokio::task::JoinHandle<()>>,
}

impl OwnedWakingClickTask {
    async fn replace<F>(&mut self, future: F)
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        self.stop_and_join().await;
        self.task = Some(tokio::spawn(future));
    }

    async fn stop_and_join(&mut self) {
        let Some(task) = self.task.take() else {
            return;
        };
        task.abort();
        match task.await {
            Ok(()) => {}
            Err(err) if err.is_cancelled() => {}
            Err(err) => {
                log::error!("the click for a picture failed: {err}");
            }
        }
    }
}

impl Drop for OwnedWakingClickTask {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ViewerFileWriteKind {
    Control,
    TransferData,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ViewerFileWriteContext {
    job_id: Option<i32>,
    file_num: i32,
    operation: &'static str,
    kind: ViewerFileWriteKind,
}

impl ViewerFileWriteContext {
    fn control(job_id: Option<i32>, file_num: i32, operation: &'static str) -> Self {
        Self {
            job_id,
            file_num,
            operation,
            kind: ViewerFileWriteKind::Control,
        }
    }

    fn transfer_data(job_id: Option<i32>, file_num: i32) -> Self {
        Self {
            job_id,
            file_num,
            operation: "file transfer data",
            kind: ViewerFileWriteKind::TransferData,
        }
    }
}

#[derive(Clone, Copy)]
struct ViewerFileWriteLimits {
    count: usize,
    bytes: usize,
    timeout: Duration,
}

const VIEWER_FILE_WRITE_LIMITS: ViewerFileWriteLimits = ViewerFileWriteLimits {
    count: MAX_PENDING_VIEWER_FILE_WRITES,
    bytes: MAX_PENDING_VIEWER_FILE_WRITE_BYTES,
    timeout: VIEWER_FILE_WRITE_TIMEOUT,
};

#[derive(Debug)]
struct ViewerFileWriteReservation {
    id: u64,
}

struct ViewerFileWriteCompletion {
    context: Option<ViewerFileWriteContext>,
    result: Result<(), FileFlowFailure>,
}

#[derive(Debug, Eq, PartialEq)]
enum ViewerFileBlockWrite {
    NoActiveJob,
    Written { update_status: bool },
}

#[derive(Debug, Eq, PartialEq)]
struct ViewerFileBlockWriteFailure {
    id: i32,
    file_num: i32,
    error: String,
}

fn append_receive_cleanup_failure(error: &mut String, job: &mut fs::TransferJob) -> bool {
    let Err(cleanup_error) = job.retire_current_file_state() else {
        return false;
    };
    error.push_str(&format!(
        "; the incomplete file could not be removed: {}", fs::explain(&cleanup_error, fs::Task::Write)
    ));
    true
}

fn retire_viewer_receive_job_after_failure(
    jobs: &mut Vec<fs::TransferJob>,
    id: i32,
    mut error: String,
) -> String {
    match fs::remove_job(id, jobs) {
        Some(mut job) => {
            append_receive_cleanup_failure(&mut error, &mut job);
        }
        None => error.push_str("; exact receive job disappeared before failure cleanup"),
    }
    error
}

async fn write_viewer_file_block(
    write_jobs: &mut Vec<fs::TransferJob>,
    block: FileTransferBlock,
) -> Result<ViewerFileBlockWrite, ViewerFileBlockWriteFailure> {
    let id = block.id;
    let file_num = block.file_num;
    let Some(job) = fs::get_job(id, write_jobs) else {
        return Ok(ViewerFileBlockWrite::NoActiveJob);
    };
    let update_status = job.r#type == fs::JobType::Generic;
    if let Err(error) = job.write(block).await {
        let error =
            retire_viewer_receive_job_after_failure(write_jobs, id, fs::explain(&error, fs::Task::Write));
        return Err(ViewerFileBlockWriteFailure {
            id,
            file_num,
            error,
        });
    }
    Ok(ViewerFileBlockWrite::Written { update_status })
}

async fn confirm_viewer_file_job(
    jobs: &mut Vec<fs::TransferJob>,
    request: &FileTransferSendConfirmRequest,
    cleanup_receive_artifacts: bool,
) -> Result<bool, String> {
    let Some(job) = fs::get_job(request.id, jobs) else {
        return Ok(false);
    };
    if let Err(error) = job.confirm(request).await {
        let mut error = error.to_string();
        if cleanup_receive_artifacts {
            error = retire_viewer_receive_job_after_failure(jobs, request.id, error);
        } else if fs::remove_job(request.id, jobs).is_none() {
            error.push_str("; exact file job disappeared before failure retirement");
        }
        return Err(error);
    }
    Ok(true)
}

async fn inspect_viewer_download_digest(
    job: &mut fs::TransferJob,
    digest: &FileTransferDigest,
    peer_supports_resume: bool,
) -> Result<(DigestCheckResult, PathBuf), String> {
    job.inspect_receive_digest(digest, peer_supports_resume).await
        .map_err(|error| fs::explain(&error, fs::Task::Write))
}

struct ViewerFileWriteTracker {
    next_id: u64,
    pending_bytes: usize,
    limits: ViewerFileWriteLimits,
    contexts: HashMap<u64, (ViewerFileWriteContext, usize)>,
    completions: FuturesUnordered<BoxFuture<'static, (u64, Result<(), FileFlowFailure>)>>,
}

/// Whether a download can take so many files now. What comes for one that has ended needs no room.
fn has_room(jobs: &mut [fs::TransferJob], id: i32, files: usize) -> bool {
    jobs.iter_mut().find(|job| job.id() == id).map_or(true, |job| job.has_room(files))
}

/// Waits until the drive has done what it had to do for one of the downloads.
async fn next_saved(jobs: &mut [fs::TransferJob]) -> (i32, ResultType<()>) {
    std::future::poll_fn(|context| {
        for job in jobs.iter_mut().filter(|job| job.is_busy()) {
            if let std::task::Poll::Ready(result) = job.poll_saved(context) {
                return std::task::Poll::Ready((job.id(), result));
            }
        }
        std::task::Poll::Pending
    })
    .await
}

/// Why the file transfer of this session cannot go on.
#[derive(Debug, Eq, PartialEq)]
enum FileFlowFailure {
    /// The viewer connects again, and the jobs go on where they were.
    ConnectionLost(String),
    Fault(String),
}

impl From<String> for FileFlowFailure {
    fn from(error: String) -> Self { Self::Fault(error) }
}

impl From<&str> for FileFlowFailure {
    fn from(error: &str) -> Self { Self::Fault(error.to_owned()) }
}

impl ViewerFileWriteTracker {
    fn new() -> Self {
        Self::with_limits(VIEWER_FILE_WRITE_LIMITS)
    }

    fn with_limits(limits: ViewerFileWriteLimits) -> Self {
        Self {
            next_id: 0,
            pending_bytes: 0,
            limits,
            contexts: HashMap::new(),
            completions: FuturesUnordered::new(),
        }
    }

    fn reserve(
        &mut self,
        context: ViewerFileWriteContext,
        bytes: usize,
    ) -> Result<ViewerFileWriteReservation, String> {
        if self.contexts.len() >= self.limits.count {
            return Err(format!(
                "viewer file writer completion capacity reached (limit {})",
                self.limits.count
            ));
        }
        let pending_bytes = self
            .pending_bytes
            .checked_add(bytes)
            .ok_or_else(|| "viewer file writer byte accounting overflowed".to_owned())?;
        if pending_bytes > self.limits.bytes {
            return Err(format!(
                "viewer file writer byte capacity reached ({} pending + {} bytes; limit {})",
                self.pending_bytes, bytes, self.limits.bytes
            ));
        }
        let id = self
            .next_id
            .checked_add(1)
            .ok_or_else(|| "viewer file writer completion sequence exhausted".to_owned())?;
        if self.contexts.contains_key(&id) {
            return Err("viewer file writer completion identity was reused".to_owned());
        }
        self.next_id = id;
        self.pending_bytes = pending_bytes;
        self.contexts.insert(id, (context, bytes));
        Ok(ViewerFileWriteReservation { id })
    }

    fn attach(
        &mut self,
        reservation: ViewerFileWriteReservation,
        receipt: hbb_common::tcp::WriterReceipt,
    ) -> Result<(), String> {
        if !self.contexts.contains_key(&reservation.id) {
            return Err("viewer file writer reservation was lost before attachment".to_owned());
        }
        let id = reservation.id;
        let timeout = self.limits.timeout;
        self.completions.push(
            async move {
                let result = match time::timeout(timeout, receipt).await {
                    Ok(Ok(Ok(()))) => Ok(()),
                    Ok(Ok(Err(err))) => Err(format!("transport writer failed: {err}")),
                    Ok(Err(_)) => {
                        Err("transport writer retired before exact completion".to_owned())
                    }
                    Err(_) => Err("transport writer completion timed out".to_owned()),
                };
                (id, result.map_err(FileFlowFailure::ConnectionLost))
            }
            .boxed(),
        );
        Ok(())
    }

    fn cancel(
        &mut self,
        reservation: ViewerFileWriteReservation,
    ) -> Result<Option<ViewerFileWriteContext>, String> {
        let Some((context, bytes)) = self.contexts.remove(&reservation.id) else {
            return Ok(None);
        };
        self.pending_bytes = self
            .pending_bytes
            .checked_sub(bytes)
            .ok_or_else(|| "viewer file writer byte accounting underflowed".to_owned())?;
        Ok(Some(context))
    }

    fn is_empty(&self) -> bool {
        self.contexts.is_empty()
    }

    fn has_transfer_data(&self) -> bool {
        self.contexts
            .values()
            .any(|(context, _)| context.kind == ViewerFileWriteKind::TransferData)
    }

    async fn next(&mut self) -> Option<ViewerFileWriteCompletion> {
        let (id, mut result) = self.completions.next().await?;
        let context = match self.contexts.remove(&id) {
            Some((context, bytes)) => {
                match self.pending_bytes.checked_sub(bytes) {
                    Some(pending_bytes) => self.pending_bytes = pending_bytes,
                    None => {
                        self.pending_bytes = 0;
                        result = Err("viewer file writer byte accounting underflowed".into());
                    }
                }
                Some(context)
            }
            None => {
                result = Err("viewer file writer completion identity was not pending".into());
                None
            }
        };
        Some(ViewerFileWriteCompletion { context, result })
    }

    fn retire(&mut self) -> Vec<ViewerFileWriteContext> {
        self.completions = FuturesUnordered::new();
        self.pending_bytes = 0;
        self.contexts
            .drain()
            .map(|(_, (context, _))| context)
            .collect()
    }
}

/// The right to load and save the list of the transfers of a peer. A second window to the same computer must
/// not start the ones that run in the first, and must not replace their list.
struct TransferList {
    peer: String,
    claim: u64,
}

/// The session that has the list of each peer, and the number of its claim.
static TRANSFER_LISTS: std::sync::Mutex<Vec<(String, u64, u64)>> = std::sync::Mutex::new(Vec::new());

impl TransferList {
    /// The next connection of the same session can come before the last one has ended.
    fn claim(peer: String, session: u64) -> Option<Self> {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let mut lists = TRANSFER_LISTS.lock().unwrap();
        if lists.iter().any(|(owned, owner, _)| *owned == peer && *owner != session) { return None; }
        lists.retain(|(owned, _, _)| *owned != peer);
        let claim = NEXT.fetch_add(1, Ordering::Relaxed);
        lists.push((peer.clone(), session, claim));
        Some(Self { peer, claim })
    }

    fn is_current(&self) -> bool {
        TRANSFER_LISTS.lock().unwrap().iter().any(|(peer, _, claim)| *peer == self.peer && *claim == self.claim)
    }
}

impl Drop for TransferList {
    fn drop(&mut self) {
        TRANSFER_LISTS.lock().unwrap().retain(|(_, _, claim)| *claim != self.claim);
    }
}

pub struct Remote<T: InvokeUiSession> {
    handler: Session<T>,
    audio_thread: OwnedMediaThread,
    receiver: ViewerCommandReceiver,
    sender: ViewerCommandSender,
    video_refresh: ViewerVideoRefreshReceiver,
    waking_click_task: OwnedWakingClickTask,
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    clipboard_writer: Option<ClipboardWriter>,
    clip_peer: wire::Peer,
    clips_out: wire::Outbox,
    clips_in: wire::Inbox,
    /// Tells the copies of this peer from those of another one.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    copy_source: u64,
    /// The newest copy of another peer that this one was offered.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    offered_copy: u64,
    /// The clip that was on the host before this session, if it is newer than the one here. The host was asked
    /// for it. It may take any time: its user may have to choose a session first, or it lists very many files. As
    /// long as it does not say that nothing is there, the older clip from here must not replace the newer one.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    asked_clip: Option<HostClip>,
    /// The copy that the host has announced, and that was made some time ago.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    told_clip: Option<HostClip>,
    /// When the user may be told next that a clip is still on its way.
    clip_hint_at: Option<Instant>,
    // Stop sending local audio to remote client.
    voice_call_audio: Option<VoiceCallAudio>,
    voice_call_request_timestamp: Option<NonZeroI64>,
    read_jobs: Vec<fs::TransferJob>,
    write_jobs: Vec<fs::TransferJob>,
    // Transfers that have failed or were cancelled. What still arrives for them is ignored, so that the
    // user keeps the first reason.
    ended_jobs: HashSet<i32>,
    /// What has come for downloads whose drive is still at work.
    files_in: FilesIn,
    read_confirmations: fs::FileConfirmations,
    write_confirmations: fs::FileConfirmations,
    read_confirmation_checkpoint: Vec<fs::TransferJobMeta>,
    write_confirmation_checkpoint: Vec<fs::TransferJobMeta>,
    remove_jobs: HashMap<i32, RemoveJob>,
    /// How many folders the host may list, because this computer has asked for them.
    awaited_folders: usize,
    awaited_empty_dirs: usize,
    transfers: TransferQueue,
    /// What the user is told about the names of a transfer when it ends.
    changed_names: HashMap<i32, ChangedNames>,
    /// What to tell about files that were no longer there at their turn.
    disappeared: HashMap<i32, String>,
    /// The files copied here last, while the host may not be told about them.
    #[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
    unannounced_files: Option<clipboard::ClipboardFile>,
    #[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
    file_clipboard_open_since: Option<Instant>,
    timer: crate::RustDeskInterval,
    last_update_jobs_status: (Instant, HashMap<i32, u64>),
    is_connected: bool,
    transfers_saved: Instant,
    transfers_unsaved: bool,
    transfer_list: Option<TransferList>,
    /// What was in this list when this connection began.
    saved_transfers: Vec<fs::TransferJobMeta>,
    /// Tells the downloads of this connection from those of another one, and from what a server receives.
    file_connection: i32,
    /// What the host could not save, of uploads that are being confirmed at this moment.
    failures_to_note: HashMap<i32, Vec<(i32, String)>>,
    first_frame: bool,
    /// Since when the session has been up, with a picture if it shows one.
    up_since: Option<Instant>,
    #[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
    client_conn_id: i32, // used for file clipboard
    data_count: Arc<AtomicUsize>,
    video_format: CodecFormat,
    peer_info: ParsedPeerInfo,
    video_threads: HashMap<usize, VideoThread>,
    /// The displays that this connection wants to see. The pictures of others are not decoded.
    wanted_displays: HashSet<usize>,
    /// While nobody sees them, those that are wanted as soon as somebody does.
    resting_displays: Option<Vec<i32>>,
    video_receipts: Option<VideoReceipts>,
    video_frame_receipt_tracker: VideoFrameReceiptTracker,
    decoder_progress: Arc<tokio::sync::Notify>,
    /// How many decoders have been left alone because they hung.
    hung_decoders: usize,
    /// The displays that are watched and get no new picture.
    missing_pictures: HashMap<usize, MissingPicture>,
    /// Why, and when that was said. `None` is about all displays.
    no_picture_because: HashMap<Option<usize>, (String, std::time::Instant)>,
    has_shown_pictures: bool,
    /// For how many seconds a display has lacked memory.
    lacks_memory_for: usize,
    /// What arrives now may have waited while the network was away (`Keeper::catches_up`).
    catches_up: bool,
    chroma: Arc<RwLock<Option<Chroma>>>,
    recording: Option<Arc<RecordingAttempt>>,
    recording_changed: Arc<tokio::sync::Notify>,
    recording_requested: bool,
    recording_stopping: bool,
    recording_status: RecordingStatus,
    sent_close_reason: bool,
    silence: Silence,
    peer_text_gate: crate::peer_text::PeerTextGate,
    has_named_cards: bool,
    pending_screenshot_requests: PendingScreenshotRequests,
    pending_privacy_mode_request: Option<PendingPrivacyModeRequest>,
    file_writes: ViewerFileWriteTracker,
    file_flow_failure: Option<(ViewerFileWriteContext, FileFlowFailure)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PrivacyModeResponseAdmission {
    Persist(bool),
    CompleteWithoutPersist,
    Ignore,
}

impl PrivacyModeResponseAdmission {
    /// Whether the host says that privacy mode is off and this may not be saved. Either the host ended
    /// it by itself (`Ignore`), or it could not answer a request yet (`CompleteWithoutPersist`).
    fn shows_off_without_saving(&self, state: back_notification::PrivacyModeState) -> bool {
        matches!(self, Self::Ignore | Self::CompleteWithoutPersist)
            && matches!(
                state,
                back_notification::PrivacyModeState::PrvOffByPeer
                    | back_notification::PrivacyModeState::PrvOffUnknown
            )
    }
}

#[derive(Clone, Debug)]
struct PendingPrivacyModeRequest {
    on: bool,
    impl_key: String,
    sent_at: Instant,
}

#[derive(Default)]
struct PendingScreenshotRequests {
    owners: HashMap<String, String>,
    next_sequence: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScreenshotRequestAdmissionError {
    Capacity,
    SequenceExhausted,
}

impl PendingScreenshotRequests {
    fn replace(&mut self, owner_sid: String) -> Result<String, ScreenshotRequestAdmissionError> {
        self.owners
            .retain(|_, existing_owner_sid| existing_owner_sid != &owner_sid);
        if self.owners.len() >= MAX_PENDING_SCREENSHOT_RESPONSES {
            return Err(ScreenshotRequestAdmissionError::Capacity);
        }
        let sequence = self
            .next_sequence
            .checked_add(1)
            .ok_or(ScreenshotRequestAdmissionError::SequenceExhausted)?;
        self.next_sequence = sequence;
        let request_id = format!("{owner_sid}:{sequence}");
        self.owners.insert(request_id.clone(), owner_sid);
        Ok(request_id)
    }

    fn complete(&mut self, request_id: &str) -> Option<String> {
        self.owners.remove(request_id)
    }

    fn len(&self) -> usize {
        self.owners.len()
    }
}

impl PendingPrivacyModeRequest {
    fn new(on: bool, impl_key: String) -> Self {
        Self::new_at(on, impl_key, Instant::now())
    }

    fn new_at(on: bool, impl_key: String, sent_at: Instant) -> Self {
        Self {
            on,
            impl_key: config::bound_peer_config_string(&impl_key),
            sent_at,
        }
    }

    fn from_message(msg: &Message, default_remote_session: bool) -> Option<Self> {
        if !default_remote_session {
            return None;
        }
        let Some(message::Union::Misc(misc)) = &msg.union else {
            return None;
        };
        match misc.union.as_ref()? {
            misc::Union::TogglePrivacyMode(toggle) => {
                Some(Self::new(toggle.on, toggle.impl_key.clone()))
            }
            misc::Union::Option(option) => {
                let on = match option.privacy_mode.enum_value().ok()? {
                    BoolOption::Yes => true,
                    BoolOption::No => false,
                    BoolOption::NotSet => return None,
                };
                Some(Self::new(on, String::new()))
            }
            _ => None,
        }
    }

    fn is_expired(&self, now: Instant) -> bool {
        now.duration_since(self.sent_at) > PRIVACY_MODE_RESPONSE_TIMEOUT
    }

    fn classify_response(
        &self,
        state: back_notification::PrivacyModeState,
        impl_key: &str,
        now: Instant,
    ) -> PrivacyModeResponseAdmission {
        if self.is_expired(now) {
            return PrivacyModeResponseAdmission::Ignore;
        }
        if !self.impl_key.is_empty() && self.impl_key != config::bound_peer_config_string(impl_key)
        {
            return PrivacyModeResponseAdmission::Ignore;
        }
        match (self.on, state) {
            (true, back_notification::PrivacyModeState::PrvOnSucceeded) => {
                PrivacyModeResponseAdmission::Persist(true)
            }
            (
                true,
                back_notification::PrivacyModeState::PrvNotSupported
                | back_notification::PrivacyModeState::PrvOnFailedDenied
                | back_notification::PrivacyModeState::PrvOnFailedPlugin
                | back_notification::PrivacyModeState::PrvOnFailed,
            ) => PrivacyModeResponseAdmission::Persist(false),
            // `PrvOffUnknown`: the request came before the host knew whether it can do this.
            (
                true,
                back_notification::PrivacyModeState::PrvOnByOther
                | back_notification::PrivacyModeState::PrvOffUnknown,
            ) => PrivacyModeResponseAdmission::CompleteWithoutPersist,
            (
                false,
                back_notification::PrivacyModeState::PrvOffSucceeded
                | back_notification::PrivacyModeState::PrvOffByPeer
                | back_notification::PrivacyModeState::PrvOffUnknown,
            ) => PrivacyModeResponseAdmission::Persist(false),
            (false, back_notification::PrivacyModeState::PrvOffFailed) => {
                PrivacyModeResponseAdmission::CompleteWithoutPersist
            }
            _ => PrivacyModeResponseAdmission::Ignore,
        }
    }
}

#[derive(Default)]
struct ParsedPeerInfo {
    platform: String,
    /// A Linux computer with hardened.6 or older. See `update_hint`.
    ends_its_own_update: bool,
    is_installed: bool,
    idd_impl: String,
    support_view_camera: bool,
    support_terminal: bool,
    display_count: usize,
    // The most displays that this connection has announced at any one time.
    announced_displays: usize,
}

/// Up to hardened.6, an update on Linux ends everything in the terminal of RustDesk, and the computer can
/// be reached again only after a restart. The new package prevents that if `apt` installs it, but not
/// with `dpkg`. Nobody can see that coming, so it is said there.
fn ends_its_own_update(pi: &PeerInfo) -> bool {
    pi.platform == "Linux" && pi.clipboard_parts_version == 0
}

fn update_hint(terminal_id: i32) -> hbb_common::message_proto::TerminalResponse {
    use hbb_common::message_proto::TerminalData;

    // In lines that fit, because a terminal breaks a longer one in the middle of a word.
    const HINT: &str = "\x1b[1;33mThis computer has an older version of RustDesk. Update it only with\r\n\
        `sudo apt install ./FILE.deb`. In this terminal, `dpkg -i` ends itself halfway,\r\n\
        and then nobody can connect until a restart.\r\n\
        Just updated? Then that did not work: `sudo journalctl -u rustdesk` says why.\x1b[0m\r\n";
    let mut response = hbb_common::message_proto::TerminalResponse::new();
    response.set_data(TerminalData {
        terminal_id,
        data: HINT.into(),
        ..Default::default()
    });
    response
}

impl ParsedPeerInfo {
    fn is_support_virtual_display(&self) -> bool {
        self.is_installed && self.platform == "Windows" && self.idd_impl == "amyuni_idd"
    }

    fn allowed_video_displays(&self) -> usize {
        if self.display_count == 0 {
            1
        } else {
            self.display_count.min(MAX_PEER_VIDEO_DISPLAYS)
        }
    }

    fn video_display_allowed(&self, display: usize) -> bool {
        display < self.allowed_video_displays()
    }

    /// Whether the display is in the current list or was in an earlier one of this connection.
    fn video_display_announced(&self, display: usize) -> bool {
        self.video_display_allowed(display) || display < self.announced_displays
    }
}

/// How many files of one list go to the window. The list of a computer with this version ends before that, and the
/// window shows only about a third of it.
const MAX_SHOWN_FILES: usize = 1_000_000;

fn take_one(awaited: &mut usize) -> bool {
    let is_awaited = *awaited > 0;
    *awaited = awaited.saturating_sub(1);
    is_awaited
}

fn bound_peer_info(mut pi: PeerInfo) -> PeerInfo {
    pi.username = config::bound_peer_config_string(&pi.username);
    pi.hostname = config::bound_peer_config_string(&pi.hostname);
    pi.platform = config::bound_peer_config_string(&pi.platform);
    pi.version = config::bound_peer_config_string(&pi.version);
    pi.platform_additions = sanitize_peer_platform_additions(&pi.platform_additions);

    if pi.displays.len() > MAX_PEER_VIDEO_DISPLAYS {
        log::warn!(
            "peer advertised {} displays; truncating to {}",
            pi.displays.len(),
            MAX_PEER_VIDEO_DISPLAYS
        );
        pi.displays.truncate(MAX_PEER_VIDEO_DISPLAYS);
    }
    for display in pi.displays.iter_mut() {
        sanitize_peer_display_info(display);
    }
    if pi.current_display < 0 || pi.current_display as usize >= pi.displays.len() {
        pi.current_display = 0;
    }
    if let Some(resolutions) = pi.resolutions.as_mut() {
        bound_resolutions(resolutions);
    }
    if let Some(windows_sessions) = pi.windows_sessions.as_mut() {
        if windows_sessions.sessions.len() > MAX_PEER_WINDOWS_SESSIONS {
            log::warn!(
                "peer advertised {} Windows sessions; truncating to {}",
                windows_sessions.sessions.len(),
                MAX_PEER_WINDOWS_SESSIONS
            );
            windows_sessions
                .sessions
                .truncate(MAX_PEER_WINDOWS_SESSIONS);
        }
        for session in windows_sessions.sessions.iter_mut() {
            session.name = config::bound_peer_config_string(&session.name);
        }
    }
    pi
}

fn bound_resolutions(resolutions: &mut SupportedResolutions) {
    if resolutions.resolutions.len() > MAX_PEER_INFO_RESOLUTIONS {
        log::warn!(
            "peer advertised {} resolutions; truncating to {}",
            resolutions.resolutions.len(),
            MAX_PEER_INFO_RESOLUTIONS
        );
        resolutions.resolutions.truncate(MAX_PEER_INFO_RESOLUTIONS);
    }
    let before = resolutions.resolutions.len();
    resolutions.resolutions.retain(|resolution| {
        is_peer_display_dimension(resolution.width)
            && is_peer_display_dimension(resolution.height)
    });
    if resolutions.resolutions.len() != before {
        log::warn!(
            "peer advertised {} invalid resolutions; dropping them",
            before - resolutions.resolutions.len()
        );
    }
}

fn sanitize_peer_display_info(display: &mut DisplayInfo) {
    display.name = config::bound_peer_config_string(&display.name);
    display.x = display
        .x
        .clamp(-MAX_PEER_DISPLAY_ORIGIN_ABS, MAX_PEER_DISPLAY_ORIGIN_ABS);
    display.y = display
        .y
        .clamp(-MAX_PEER_DISPLAY_ORIGIN_ABS, MAX_PEER_DISPLAY_ORIGIN_ABS);
    display.width = sanitize_peer_display_dimension(display.width);
    display.height = sanitize_peer_display_dimension(display.height);
    bound_original_resolution(&mut display.original_resolution);
    if !display.scale.is_finite() || display.scale <= 0.0 || display.scale > MAX_PEER_DISPLAY_SCALE
    {
        display.scale = 1.0;
    }
}

fn bound_original_resolution(original: &mut hbb_common::protobuf::MessageField<Resolution>) {
    let mut clear_original_resolution = false;
    if let Some(original_resolution) = original.as_mut() {
        if original_resolution.width == 0 && original_resolution.height == 0 {
            // RustDesk uses 0x0 as the virtual-display marker in Flutter.
        } else if is_peer_display_dimension(original_resolution.width)
            && is_peer_display_dimension(original_resolution.height)
        {
            original_resolution.width = sanitize_peer_display_dimension(original_resolution.width);
            original_resolution.height =
                sanitize_peer_display_dimension(original_resolution.height);
        } else {
            clear_original_resolution = true;
        }
    }
    if clear_original_resolution {
        *original = Default::default();
    }
}

fn bound_switch_display(mut display: SwitchDisplay) -> SwitchDisplay {
    display.x = display
        .x
        .clamp(-MAX_PEER_DISPLAY_ORIGIN_ABS, MAX_PEER_DISPLAY_ORIGIN_ABS);
    display.y = display
        .y
        .clamp(-MAX_PEER_DISPLAY_ORIGIN_ABS, MAX_PEER_DISPLAY_ORIGIN_ABS);
    // Zero says that the size is not known.
    display.width = display.width.clamp(0, MAX_PEER_DISPLAY_DIMENSION);
    display.height = display.height.clamp(0, MAX_PEER_DISPLAY_DIMENSION);
    bound_original_resolution(&mut display.original_resolution);
    if let Some(resolutions) = display.resolutions.as_mut() {
        bound_resolutions(resolutions);
    }
    display
}

fn is_peer_display_dimension(value: i32) -> bool {
    (1..=MAX_PEER_DISPLAY_DIMENSION).contains(&value)
}

fn sanitize_peer_display_dimension(value: i32) -> i32 {
    value.clamp(1, MAX_PEER_DISPLAY_DIMENSION)
}

fn sanitize_peer_platform_additions(raw: &str) -> String {
    if raw.is_empty() {
        return String::new();
    }
    if raw.len() > MAX_PEER_INFO_PLATFORM_ADDITIONS_BYTES {
        log::warn!(
            "dropping oversized peer platform_additions: {} > {} bytes",
            raw.len(),
            MAX_PEER_INFO_PLATFORM_ADDITIONS_BYTES
        );
        return String::new();
    }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(raw) else {
        log::warn!("dropping malformed peer platform_additions JSON");
        return String::new();
    };
    let Some(input) = value.as_object() else {
        log::warn!("dropping non-object peer platform_additions JSON");
        return String::new();
    };

    let mut output = serde_json::Map::new();
    for key in [
        "is_wayland",
        "headless",
        "is_installed",
        "has_file_clipboard",
        "support_view_camera",
    ] {
        if let Some(value) = input.get(key).and_then(|v| v.as_bool()) {
            output.insert(key.to_owned(), serde_json::json!(value));
        }
    }
    if let Some(value) = input.get("idd_impl").and_then(|v| v.as_str()) {
        output.insert(
            "idd_impl".to_owned(),
            serde_json::json!(config::bound_peer_config_string(value)),
        );
    }
    if let Some(value) = input
        .get("amyuni_virtual_displays")
        .and_then(|v| v.as_u64())
    {
        let value = value.min(MAX_PEER_PLATFORM_ADDITION_LIST_ITEMS as u64);
        output.insert(
            "amyuni_virtual_displays".to_owned(),
            serde_json::json!(value),
        );
    }
    if let Some(values) = input
        .get("supported_privacy_mode_impl")
        .and_then(|v| v.as_array())
    {
        let values: Vec<Vec<String>> = values
            .iter()
            .filter_map(|entry| {
                let entry = entry.as_array()?;
                let key = entry.get(0)?.as_str()?;
                let label = entry.get(1)?.as_str()?;
                Some(vec![
                    config::bound_peer_config_string(key),
                    config::bound_peer_config_string(label),
                ])
            })
            .take(MAX_PEER_PRIVACY_MODE_IMPLS)
            .collect();
        output.insert(
            "supported_privacy_mode_impl".to_owned(),
            serde_json::json!(values),
        );
    }

    if output.is_empty() {
        String::new()
    } else {
        match serde_json::to_string(&output) {
            Ok(value) => value,
            Err(err) => {
                log::warn!("dropping unserializable peer platform_additions JSON: {err}");
                String::new()
            }
        }
    }
}

/// Sends what is on the clipboard now. Returns whether files were announced instead.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn read_initial_clipboard(
    config: &crate::ui_session_interface::SessionPermissionConfig,
    _conn_id: i32,
    peer_version: &str,
    peer_platform: &str,
    send: &impl Fn(Message),
) -> bool {
    use crate::clipboard::{get_current_clipboard_msg, ClipboardSide};
    #[cfg(feature = "unix-file-copy-paste")]
    if config.is_file_clipboard_required() {
        use crate::clipboard_file::unix_file_clip;
        let newest = crate::clipboard::newest_copy();
        let files = crate::clipboard::check_clipboard_files(&mut None, ClipboardSide::Client, false);
        let files = files.filter(|urls| !crate::clipboard::is_file_url_set_by_rustdesk(urls));
        if let Some(files) = files {
            match clipboard::platform::unix::serv_files::list_local_files(&files) {
                // The listener has announced something newer.
                Ok(_) if crate::clipboard::newest_copy() != newest => return true,
                Ok(files) => {
                    clipboard::announce_files(_conn_id, files, unix_file_clip::get_format_list());
                    return true;
                }
                Err(err) => log::error!("Failed to list the copied files: {err}"),
            }
            return false;
        }
    }
    if config.is_text_clipboard_required() {
        let message = get_current_clipboard_msg(peer_version, peer_platform, ClipboardSide::Client);
        // The user may have changed the option during the read.
        if let Some(message) = message.filter(|_| config.is_text_clipboard_required()) {
            send(message);
        }
    }
    false
}

/// A session that has ended sooner than this has not lost the network.
const SHORT_SESSION: Duration = Duration::from_secs(10);

/// A viewer logs in again by itself after the network was away for longer than the host has waited.
/// A window with files says that its transfers were interrupted, and goes on with them its own way.
fn goes_on_by_itself(conn_type: ConnType) -> bool {
    matches!(
        conn_type,
        ConnType::DEFAULT_CONN | ConnType::VIEW_CAMERA | ConnType::TERMINAL
    )
}

fn is_network_error(error: &std::io::Error) -> bool {
    use std::io::ErrorKind::*;
    error.raw_os_error().is_some()
        || matches!(error.kind(), ConnectionReset | ConnectionAborted | BrokenPipe | TimedOut)
}

/// A clip that takes longer than this is worth a hint.
const SLOW_CLIP: Duration = Duration::from_secs(1);

impl<T: InvokeUiSession> Remote<T> {
    pub(crate) fn new(
        handler: Session<T>,
        receiver: ViewerCommandReceiver,
        sender: ViewerCommandSender,
        video_refresh: ViewerVideoRefreshReceiver,
    ) -> Self {
        Self {
            // The host of a file session lists its home folder by itself.
            awaited_folders: usize::from(handler.is_file_transfer()),
            awaited_empty_dirs: 0,
            handler,
            audio_thread: crate::client::start_audio_thread(),
            receiver,
            sender,
            video_refresh,
            waking_click_task: Default::default(),
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            clipboard_writer: None,
            clip_peer: Default::default(),
            clips_out: Default::default(),
            clips_in: Default::default(),
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            copy_source: {
                static SOURCE: AtomicU64 = AtomicU64::new(1);
                SOURCE.fetch_add(1, Ordering::Relaxed)
            },
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            offered_copy: 0,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            asked_clip: None,
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            told_clip: None,
            clip_hint_at: None,
            read_jobs: Vec::new(),
            write_jobs: Vec::new(),
            ended_jobs: HashSet::new(),
            files_in: Default::default(),
            read_confirmations: Default::default(),
            write_confirmations: Default::default(),
            read_confirmation_checkpoint: Vec::new(),
            write_confirmation_checkpoint: Vec::new(),
            remove_jobs: Default::default(),
            transfers: Default::default(),
            changed_names: HashMap::new(),
            disappeared: HashMap::new(),
            #[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
            unannounced_files: None,
            #[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
            file_clipboard_open_since: None,
            timer: crate::rustdesk_interval(time::interval(SEC30)),
            last_update_jobs_status: (Instant::now(), Default::default()),
            is_connected: false,
            transfers_saved: Instant::now(),
            transfers_unsaved: false,
            transfer_list: None,
            saved_transfers: Vec::new(),
            file_connection: {
                static NEXT: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);
                NEXT.fetch_sub(1, Ordering::Relaxed)
            },
            failures_to_note: HashMap::new(),
            first_frame: false,
            up_since: None,
            #[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
            client_conn_id: 0,
            data_count: Arc::new(AtomicUsize::new(0)),
            video_format: CodecFormat::Unknown,
            voice_call_audio: None,
            voice_call_request_timestamp: None,
            peer_info: Default::default(),
            video_threads: Default::default(),
            wanted_displays: Default::default(),
            resting_displays: None,
            video_receipts: None,
            video_frame_receipt_tracker: Default::default(),
            decoder_progress: Default::default(),
            hung_decoders: 0,
            missing_pictures: Default::default(),
            no_picture_because: Default::default(),
            has_shown_pictures: false,
            lacks_memory_for: 0,
            catches_up: false,
            chroma: Default::default(),
            recording: None,
            recording_changed: Arc::new(tokio::sync::Notify::new()),
            recording_requested: LocalConfig::get_bool_option(
                config::keys::OPTION_ALLOW_AUTO_RECORD_OUTGOING,
            ),
            recording_stopping: false,
            recording_status: RecordingStatus::Stopped,
            sent_close_reason: false,
            silence: Default::default(),
            peer_text_gate: Default::default(),
            has_named_cards: false,
            pending_screenshot_requests: Default::default(),
            pending_privacy_mode_request: None,
            file_writes: ViewerFileWriteTracker::new(),
            file_flow_failure: None,
        }
    }

    async fn enqueue_file_message(
        file_writes: &mut ViewerFileWriteTracker,
        peer: &mut Stream,
        message: &Message,
        context: ViewerFileWriteContext,
    ) -> Result<(), FileFlowFailure> {
        let payload_bytes = usize::try_from(message.compute_size())
            .map_err(|_| "viewer file message size does not fit usize".to_owned())?;
        let retained_bytes = payload_bytes
            .checked_add(hbb_common::sodiumoxide::crypto::secretbox::MACBYTES)
            .ok_or_else(|| "viewer file message size accounting overflowed".to_owned())?;
        let reservation = file_writes.reserve(context, retained_bytes)?;
        let receipt = match peer.send_with_receipt(message).await {
            Ok(receipt) => receipt,
            Err(err) => {
                let cancel_result = file_writes.cancel(reservation);
                return match cancel_result {
                    Ok(_) => Err(FileFlowFailure::ConnectionLost(format!(
                        "failed to admit file message to transport writer: {err}"
                    ))),
                    Err(cancel_err) => Err(FileFlowFailure::Fault(format!(
                        "failed to admit file message to transport writer: {err}; {cancel_err}"
                    ))),
                };
            }
        };
        Ok(file_writes.attach(reservation, receipt)?)
    }

    fn file_message_context(message: &Message) -> Option<ViewerFileWriteContext> {
        let Some(message::Union::FileAction(action)) = message.union.as_ref() else {
            return None;
        };
        Some(match action.union.as_ref() {
            Some(file_action::Union::Send(value)) => {
                ViewerFileWriteContext::control(Some(value.id), value.file_num, "send files")
            }
            Some(file_action::Union::Receive(value)) => {
                ViewerFileWriteContext::control(Some(value.id), value.file_num, "receive files")
            }
            Some(file_action::Union::RemoveDir(value)) => {
                ViewerFileWriteContext::control(Some(value.id), -1, "remove remote directory")
            }
            Some(file_action::Union::RemoveFile(value)) => ViewerFileWriteContext::control(
                Some(value.id),
                value.file_num,
                "remove remote file",
            ),
            Some(file_action::Union::Create(value)) => {
                ViewerFileWriteContext::control(Some(value.id), -1, "create remote directory")
            }
            Some(file_action::Union::Cancel(value)) => {
                ViewerFileWriteContext::control(Some(value.id), -1, "cancel file transfer")
            }
            Some(file_action::Union::SendConfirm(value)) => ViewerFileWriteContext::control(
                Some(value.id),
                value.file_num,
                "confirm file transfer",
            ),
            Some(file_action::Union::AheadAnswers(value)) => {
                ViewerFileWriteContext::control(Some(value.id), -1, "answer for announced files")
            }
            Some(file_action::Union::Rename(value)) => {
                ViewerFileWriteContext::control(Some(value.id), -1, "rename remote file")
            }
            Some(file_action::Union::AllFiles(value)) => {
                ViewerFileWriteContext::control(Some(value.id), -1, "enumerate remote files")
            }
            Some(file_action::Union::ReadDir(_)) => {
                ViewerFileWriteContext::control(None, -1, "read remote directory")
            }
            Some(file_action::Union::ReadEmptyDirs(_)) => {
                ViewerFileWriteContext::control(None, -1, "read remote empty directories")
            }
            _ => return None,
        })
    }

    /// Whether this computer has asked for the list of files with this number. A host could stop the window
    /// with lists that nobody wants to see.
    fn is_awaited_list(&mut self, id: i32) -> bool {
        if id == 0 {
            return take_one(&mut self.awaited_folders);
        }
        match self.remove_jobs.get_mut(&id) {
            // This computer lists the files of a local deletion itself. The host must not choose what is
            // deleted here.
            Some(job) => std::mem::take(&mut job.awaits_list),
            None => self.write_jobs.iter().any(|job| job.id() == id),
        }
    }

    async fn send_tracked_file_action(&mut self, peer: &mut Stream, message: &Message) -> bool {
        let Some(context) = Self::file_message_context(message) else {
            let context = ViewerFileWriteContext::control(None, -1, "typed file command");
            return self.record_file_flow_failure(
                context,
                "tracked file command did not contain a recognized FileAction",
            );
        };
        if self.handler.is_file_transfer() {
            match message.file_action().union {
                Some(file_action::Union::ReadDir(_)) => self.awaited_folders += 1,
                Some(file_action::Union::ReadEmptyDirs(_)) => self.awaited_empty_dirs += 1,
                _ => {}
            }
        }
        match Self::enqueue_file_message(&mut self.file_writes, peer, message, context.clone())
            .await
        {
            Ok(()) => true,
            Err(err) => self.record_file_flow_failure(context, err),
        }
    }

    async fn enqueue_file_transfer_step(
        file_writes: &mut ViewerFileWriteTracker,
        read_jobs: &mut Vec<fs::TransferJob>,
        peer: &mut Stream,
        context: ViewerFileWriteContext,
    ) -> Result<(), FileFlowFailure> {
        // Reserve before the common producer admits its one possible maximum-size session packet.
        let reservation = file_writes.reserve(context, hbb_common::cpace::MAX_SESSION_PACKET)?;
        let receipt = match fs::handle_read_jobs(read_jobs, peer).await {
            Ok((_log, Some(receipt))) => receipt,
            Ok((_log, None)) => {
                return match file_writes.cancel(reservation) {
                    Ok(Some(_)) => Ok(()),
                    Ok(None) => Err(
                        "file transfer writer reservation disappeared before cancellation".into(),
                    ),
                    Err(err) => Err(err.into()),
                };
            }
            Err(err) => {
                let cancel_result = file_writes.cancel(reservation);
                return match cancel_result {
                    // An error of a file ends its job and not this step.
                    Ok(_) => Err(FileFlowFailure::ConnectionLost(err.to_string())),
                    Err(cancel_err) => Err(FileFlowFailure::Fault(format!(
                        "file transfer producer failed: {err}; {cancel_err}"
                    ))),
                };
            }
        };
        Ok(file_writes.attach(reservation, receipt)?)
    }

    fn record_file_flow_failure(
        &mut self,
        context: ViewerFileWriteContext,
        error: impl Into<FileFlowFailure>,
    ) -> bool {
        let error = error.into();
        log::error!("viewer {} failed before peer operation completion: {error:?}", context.operation);
        if self.file_flow_failure.is_none() {
            self.file_flow_failure = Some((context, error));
        }
        false
    }

    fn finish_file_flow(&mut self) {
        let pending = self.file_writes.retire();
        let Some((failed, error)) = self.file_flow_failure.take() else {
            return;
        };
        let error = match error {
            FileFlowFailure::Fault(error) => error,
            FileFlowFailure::ConnectionLost(_) => {
                // The transfers are saved and go on after the reconnect. A deletion is not repeated by itself.
                self.handler.connection_error("Timeout", true);
                for id in self.remove_jobs.keys() {
                    self.handler.job_error(*id, "Timeout".to_owned(), -1);
                }
                return;
            }
        };
        let message = format!(
            "{} failed before peer operation completion: {}",
            failed.operation, error
        );
        self.handler.on_error(&message);

        let mut jobs = HashSet::new();
        if let Some(id) = failed.job_id {
            jobs.insert((id, failed.file_num));
        }
        for context in pending {
            if let Some(id) = context.job_id {
                jobs.insert((id, context.file_num));
            }
        }
        for job in &self.read_jobs {
            jobs.insert((job.id(), job.file_num()));
        }
        for job in &self.write_jobs {
            jobs.insert((job.id(), job.file_num()));
        }
        for meta in self.read_confirmation_checkpoint.iter()
            .chain(&self.write_confirmation_checkpoint)
            .chain(self.read_confirmations.metas())
            .chain(self.write_confirmations.metas())
        {
            jobs.insert((meta.id, meta.file_num));
        }
        for id in self.remove_jobs.keys() {
            jobs.insert((*id, -1));
        }
        for (id, file_num) in jobs {
            self.handler.job_error(id, message.clone(), file_num);
        }
    }

    pub async fn io_loop(&mut self, round: u64) {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let mut clipboard_writes = self.handler.lc.read().unwrap().clipboard_write_owner();
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            self.clipboard_writer = Some(clipboard_writes.writer());
        }
        // One UI object may own multiple network rounds. Exact video identity is scoped to one
        // authenticated connection and must never be inherited by a reconnect.
        self.video_receipts = None;
        self.no_picture_because.clear();
        self.video_frame_receipt_tracker.reset();
        // Privacy mode ended with the connection that had it.
        let was_privacy_mode_on =
            std::mem::take(&mut self.handler.lc.write().unwrap().is_privacy_mode_on);
        if was_privacy_mode_on {
            self.handler.update_privacy_mode();
        }
        #[cfg(not(target_os = "ios"))]
        let mut clipboard_session = self
            .handler
            .is_default()
            .then(Client::acquire_clipboard_session);

        // The network is gone, and the session with it. The viewer logs in again by itself.
        let mut lost = None;
        let mut silent_since = Instant::now();
        let again = self.handler.again.lock().unwrap().take();
        let terminal_output = self.handler.terminal_output.clone();
        terminal_output.restart();
        let conn_type = if self.handler.is_file_transfer() {
            ConnType::FILE_TRANSFER
        } else if self.handler.is_view_camera() {
            ConnType::VIEW_CAMERA
        } else if self.handler.is_terminal() {
            ConnType::TERMINAL
        } else {
            ConnType::default()
        };

        // Data::Close is consumed only after connection establishment. The round owner therefore
        // races Client::start against both final UI-owner retirement and explicit replacement of
        // this exact connecting round.
        let peer_id = self.handler.get_id();
        self.receiver.set_connecting(true);
        let start_result = self
            .handler
            .connection_round_owner
            .run_start(
                round,
                &self.handler.close_requested,
                &self.handler.close_notify,
                Self::start(&peer_id, conn_type, self.handler.clone(), again),
            )
            .await;
        self.receiver.set_connecting(false);

        match start_result {
            None => {
                log::debug!(
                    "Canceled connection start for id={} after its owner closed or its round was replaced",
                    peer_id
                );
            }
            Some(Ok((mut peer, stream_type))) => {
                if self
                    .handler
                    .connection_round_owner
                    .admit_connected(round, || self.handler.set_connection_type(stream_type))
                    .is_none()
                {
                    log::debug!(
                        "Discarded completed connection start for superseded id={} round={}",
                        peer_id,
                        round
                    );
                    self.shutdown_workers().await;
                    return;
                }

                #[cfg(all(
                    not(any(target_os = "android", target_os = "ios")),
                    any(target_os = "windows", feature = "unix-file-copy-paste")
                ))]
                let (_tx_holder, mut rx_clip_client) =
                    clipboard::clipboard_file_egress_channel();
                #[cfg(all(
                    not(any(target_os = "android", target_os = "ios")),
                    any(target_os = "windows", feature = "unix-file-copy-paste")
                ))]
                let _cliprdr_route = {
                    if self.handler.is_default() {
                        let (conn_id, receiver, route) =
                            clipboard::register_cliprdr_viewer(&self.handler.get_id());
                        self.client_conn_id = conn_id;
                        rx_clip_client = receiver;
                        log::debug!(
                            "registered exact viewer cliprdr route {}",
                            self.client_conn_id
                        );
                        Some(route)
                    } else {
                        None
                    }
                };

                let mut keeper = Keeper::new(conn_type);
                // Only now, because the search for the computer can take hours.
                let mut last_recv_time = Instant::now();
                let mut signals = peer.signals();
                let mut connected_at = None;
                let decoder_progress = self.decoder_progress.clone();
                let mut silence_timer = crate::rustdesk_interval(time::interval(silence::PERIOD));
                let mut status_timer =
                    crate::rustdesk_interval(time::interval(Duration::new(1, 0)));
                let mut fps_instant = Instant::now();

                loop {
                    if self.is_connected && connected_at.is_none() {
                        connected_at = Some(Instant::now());
                        signals = peer.signals();
                    }
                    // A computer that ends every session at once gets the usual pauses.
                    let is_lost = connected_at.map_or(false, |at| at.elapsed() > SHORT_SESSION)
                        && goes_on_by_itself(conn_type);
                    #[cfg(all(
                        not(any(target_os = "android", target_os = "ios")),
                        any(target_os = "windows", feature = "unix-file-copy-paste")
                    ))]
                    let file_clipboard_egress = rx_clip_client.recv();
                    #[cfg(not(all(
                        not(any(target_os = "android", target_os = "ios")),
                        any(target_os = "windows", feature = "unix-file-copy-paste")
                    )))]
                    let file_clipboard_egress = std::future::pending::<Option<()>>();
                    // Whatever was switched off was handled in an earlier round.
                    if let Err(err) = self.recheck_clips(&mut peer).await {
                        log::error!("Failed to go on with what is copied: {err}");
                        if self.clips_out.is_flooded() {
                            self.handler.on_error(wire::FLOODED);
                        }
                        break;
                    }
                    let file_goes_on = self.read_jobs.iter().any(|job| job.is_read_step_ready());
                    let drive_is_busy = self.write_jobs.iter().any(|job| job.is_busy());
                    let takes_files = !self.files_in.is_full();
                    let handler = &self.handler;
                    let last = peer.remote_addr();
                    let find = || Client::find_again(handler.clone(), last).boxed();

                    tokio::select! {
                        message = self.clips_out.next(&signals), if !self.clips_out.is_empty() => {
                            if let Some(message) = message {
                                if let Err(err) = self.clips_out.send(&message, &mut peer).await {
                                    log::error!("Failed to send a clip to the peer: {err}");
                                    break;
                                }
                            }
                        }
                        completion = self.read_confirmations.next() => {
                            if !self.complete_file_confirmation(completion, false, &mut peer).await {
                                break;
                            }
                        }
                        completion = self.write_confirmations.next() => {
                            if !self.complete_file_confirmation(completion, true, &mut peer).await {
                                break;
                            }
                        }
                        saved = next_saved(&mut self.write_jobs), if drive_is_busy => {
                            let goes_on = self.files_are_saved(
                                Some(saved),
                                &mut peer,
                                #[cfg(not(target_os = "ios"))]
                                clipboard_session.as_ref(),
                            );
                            if !goes_on.await {
                                break;
                            }
                        }
                        next = keeper.next(&mut peer, takes_files, find), if terminal_output.may_read() => {
                            let res = match next {
                                Next::Read(res) => res,
                                Next::LogIn => {
                                    if goes_on_by_itself(conn_type) {
                                        lost = Some(last);
                                    } else {
                                        self.handler.connection_error("Timeout", true);
                                    }
                                    break;
                                }
                                Next::Ended => {
                                    self.handler.connection_error(client::CLOSED_BY_HOST, false);
                                    break;
                                }
                                Next::Failed(err) => {
                                    self.report_failed_start(round, &err);
                                    break;
                                }
                            };
                            if let Some(res) = res {
                                match res {
                                    Err(err) if is_lost && is_network_error(&err) => {
                                        log::info!("The connection has broken: {err}");
                                        lost = Some(last);
                                        break;
                                    }
                                    Err(err) => {
                                        let err = hbb_common::anyhow::Error::new(err);
                                        let requires_credential_replacement =
                                            classify_connection_error(&err)
                                                == ConnectionErrorPresentation::CredentialPrompt;
                                        let _ = self
                                            .handler
                                            .connection_round_owner
                                            .with_current_establish_error(
                                                round,
                                                requires_credential_replacement,
                                                |credential_prompt_round| {
                                                    self.handler
                                                        .on_establish_connection_error(
                                                            &err,
                                                            credential_prompt_round,
                                                        )
                                                },
                                            );
                                        break;
                                    }
                                    Ok(ref bytes) => {
                                        let received_at = std::time::Instant::now();
                                        last_recv_time = Instant::now();
                                        self.catches_up = keeper.catches_up();
                                        self.data_count.fetch_add(bytes.len(), Ordering::Relaxed);
                                        #[cfg(not(target_os = "ios"))]
                                        let keep_running = self
                                            .handle_msg_from_peer(
                                                bytes,
                                                received_at,
                                                &mut peer,
                                                clipboard_session.as_ref(),
                                            )
                                            .await;
                                        #[cfg(target_os = "ios")]
                                        let keep_running = self
                                            .handle_msg_from_peer(bytes, received_at, &mut peer)
                                            .await;
                                        if !keep_running {
                                            break
                                        }
                                    }
                                }
                            } else {
                                if self.handler.is_restarting_remote_device() {
                                    log::info!("Restart remote device");
                                    self.handler.msgbox("restarting", "Restarting remote device", "The remote computer is restarting. This window connects again as soon as it is back.", "");
                                } else if is_lost {
                                    log::info!("The remote computer has closed the connection");
                                    lost = Some(last);
                                } else {
                                    log::info!("Reset by the peer");
                                    self.handler.connection_error("Reset by the peer", true);
                                }
                                break;
                            }
                        }
                        d = self.receiver.recv() => {
                            match d {
                                Some(Ok(d)) => {
                                    if !self.handle_msg_from_ui(d, &mut peer).await {
                                        break;
                                    }
                                }
                                Some(Err(err)) => {
                                    let err = format!("viewer command channel failed: {err}");
                                    log::error!("{err}");
                                    self.handler.on_error(&err);
                                    self.send_close_reason(&mut peer, &err).await;
                                    break;
                                }
                                None => {
                                    log::error!("viewer command channel ended without a terminal event");
                                    break;
                                }
                            }
                        }
                        // One at a time, and only when the last request has left this computer.
                        // Before the login is answered, nobody knows what the host can do.
                        _ = std::future::ready(()), if self.is_connected && self.file_writes.is_empty()
                            && self.transfers.has_next(self.retiring_transfers()) => {
                            if !self.start_next_transfer(&mut peer).await {
                                break;
                            }
                        }
                        completion = self.file_writes.next(), if !self.file_writes.is_empty() => {
                            let Some(completion) = completion else {
                                let context = ViewerFileWriteContext::control(
                                    None,
                                    -1,
                                    "file writer completion",
                                );
                                self.record_file_flow_failure(
                                    context,
                                    "file writer completion set ended while ownership was pending",
                                );
                                break;
                            };
                            if let Err(err) = completion.result {
                                let context = completion.context.unwrap_or_else(|| {
                                    ViewerFileWriteContext::control(
                                        None,
                                        -1,
                                        "file writer completion",
                                    )
                                });
                                self.record_file_flow_failure(context, err);
                                break;
                            }
                        }
                        _ = terminal_output.progressed() => {
                            if let Some(total) = terminal_output.take_report() {
                                let mut action = TerminalAction::new();
                                action.set_output_shown(TerminalOutputShown {
                                    total,
                                    ..Default::default()
                                });
                                let mut message = Message::new();
                                message.set_terminal_action(action);
                                if let Err(err) = peer.send(&message).await {
                                    log::error!("failed to report shown terminal output: {err}");
                                    break;
                                }
                            }
                        }
                        _ = self.recording_changed.notified() => {
                            if !self.update_record_state(&mut peer).await || !self.rest_or_show_pictures(&mut peer).await {
                                break;
                            }
                        }
                        _ = decoder_progress.notified() => {
                            if !self.tell_what_decoders_took(&mut peer).await {
                                break;
                            }
                        }
                        refresh = self.video_refresh.recv() => {
                            let Some(refresh) = refresh else {
                                log::error!("viewer video refresh mailbox closed before its network round");
                                break;
                            };
                            if !self.handle_video_refresh(refresh, &mut peer).await {
                                break;
                            }
                        }
                        voice_call_audio = recv_voice_call_audio(&mut self.voice_call_audio) => {
                            let Some(message) = voice_call_audio else {
                                self.stop_voice_call().await;
                                self.handler.on_voice_call_closed(
                                    "Voice call audio service stopped",
                                );
                                continue;
                            };
                            if let Err(err) = peer.send(&message as &Message).await {
                                log::error!("Failed to send voice call audio to peer: {err}");
                                break;
                            }
                        }
                        clip_item = file_clipboard_egress => {
                            #[cfg(all(
                                not(any(target_os = "android", target_os = "ios")),
                                any(target_os = "windows", feature = "unix-file-copy-paste")
                            ))]
                            match clip_item {
                                Some(clipboard::ClipboardFileEgressItem::Message(clip)) => {
                                    self.handle_local_clipboard_msg(&mut peer, clip).await;
                                }
                                Some(clipboard::ClipboardFileEgressItem::Failed(failure)) => {
                                    let reason = format!("viewer file-clipboard route failed: {failure}");
                                    log::error!("{reason}");
                                    self.handler.msgbox("error", "Clipboard", &reason, "");
                                    break;
                                }
                                None => {
                                    log::error!("viewer file-clipboard route closed before its network round");
                                    break;
                                }
                            }
                            #[cfg(not(all(
                                not(any(target_os = "android", target_os = "ios")),
                                any(target_os = "windows", feature = "unix-file-copy-paste")
                            )))]
                            {
                                let _ = clip_item;
                                unreachable!("inactive viewer file-clipboard future resolved");
                            }
                        }
                        // A file waits while the session keeps enough of it for the next connection.
                        _ = async {
                            signals.room().await;
                            crate::common::next_file_step(file_goes_on, &mut self.timer).await
                        }, if !self.file_writes.has_transfer_data() => {
                            // Otherwise the keeper decides.
                            if last_recv_time.elapsed() >= SEC30 && !peer.can_move() {
                                if is_lost {
                                    lost = Some(last);
                                    break;
                                }
                                self.handler.connection_error("Timeout", true);
                                break;
                            }
                            if !self.read_jobs.is_empty() {
                                let context = self
                                    .read_jobs
                                    .iter()
                                    .find(|job| job.is_read_step_ready())
                                    .or_else(|| self.read_jobs.first())
                                    .map(|job| {
                                        ViewerFileWriteContext::transfer_data(
                                            Some(job.id()),
                                            job.file_num(),
                                        )
                                    })
                                    .unwrap_or_else(|| {
                                        ViewerFileWriteContext::transfer_data(None, -1)
                                    });
                                match Self::enqueue_file_transfer_step(
                                    &mut self.file_writes,
                                    &mut self.read_jobs,
                                    &mut peer,
                                    context.clone(),
                                )
                                .await
                                {
                                    Ok(()) => {}
                                    Err(err) => {
                                        self.record_file_flow_failure(context, err);
                                        break;
                                    }
                                }
                                let mut changed_names = Vec::new();
                                for job in &mut self.read_jobs {
                                    if job.take_new_totals() {
                                        Self::show_totals(&self.handler, job);
                                        changed_names.push((job.id(), job.take_changed_names()));
                                    }
                                }
                                for (id, changed) in changed_names { self.note_changed_names(id, changed); }
                                self.update_jobs_status();
                            } else {
                                self.timer = crate::rustdesk_interval(time::interval_at(Instant::now() + SEC30, SEC30));
                            }
                        }
                        _ = silence_timer.tick(), if self.is_connected => {
                            let reads = (terminal_output.may_read() && takes_files).then(|| peer.reads());
                            if let Some(seconds) = self.silence.tick(reads) {
                                self.handler.show_silence(Some(seconds));
                            }
                        }
                        _ = status_timer.tick() => {
                            if !terminal_output.may_read() || !takes_files {
                                // It is the window or the drive that is behind, and not the host that is silent.
                                last_recv_time = Instant::now();
                            }
                            let elapsed = fps_instant.elapsed().as_millis();
                            if elapsed < 1000 {
                                continue;
                            }
                            fps_instant = Instant::now();
                            self.show_settings_notice();
                            if self.transfers_unsaved { self.save_transfers(); }
                            // A connection can be dead without a notice.
                            let mut failed = Vec::new();
                            for job in &mut self.write_jobs {
                                if let Err(error) = job.tick().await {
                                    failed.push((job.id(), job.file_num(), fs::explain(&error, fs::Task::Write)));
                                }
                            }
                            let mut goes_on = true;
                            for (id, file_num, error) in failed {
                                goes_on = goes_on && self.fail_download(id, file_num, error, &mut peer).await;
                            }
                            // A tick can have found that the drive is ready.
                            goes_on = goes_on && self.files_are_saved(
                                None,
                                &mut peer,
                                #[cfg(not(target_os = "ios"))]
                                clipboard_session.as_ref(),
                            )
                            .await;
                            let waiting: Vec<_> = self.write_jobs.iter().filter_map(fs::TransferJob::waiting_digest).collect();
                            for digest in waiting {
                                goes_on = goes_on && self.take_download_digest(digest, &mut peer).await;
                            }
                            if !goes_on { break; }
                            #[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
                            self.announce_waiting_files(&mut peer).await;
                            let mut speed = self.data_count.swap(0, Ordering::Relaxed);
                            speed = speed * 1000 / elapsed as usize;
                            let speed = format!("{:.2}kB/s", speed as f32 / 1024 as f32);

                            let fps = self.video_threads.iter().map(|(k, v)| {
                                // Correcting the inaccuracy of status_timer
                                (k.clone(), (*v.frame_count.read().unwrap() as i32) * 1000 / elapsed as i32)
                            }).collect::<HashMap<usize, i32>>();
                            self.video_threads.iter().for_each(|(_, v)| {
                                *v.frame_count.write().unwrap() = 0;
                            });
                            if !self.fps_control(fps.clone()) {
                                break;
                            }
                            self.show_what_fits_again(std::time::Instant::now());
                            self.replace_hung_decoders(std::time::Instant::now());
                            self.tell_missing_pictures(std::time::Instant::now());
                            let chroma = self.chroma.read().unwrap().clone();
                            let chroma = match chroma {
                                Some(Chroma::I444) => "4:4:4",
                                Some(Chroma::I420) => "4:2:0",
                                None => "-",
                            };
                            let chroma = Some(chroma.to_string());
                            let codec_format = if self.video_format == CodecFormat::Unknown {
                                None
                            } else {
                                Some(self.video_format.clone())
                            };
                            self.handler.update_quality_status(QualityStatus {
                                speed: Some(speed),
                                fps,
                                chroma,
                                codec_format,
                                ..Default::default()
                            });
                        }
                    }
                }
                silent_since = last_recv_time;
                if lost.is_none() {
                    // Otherwise the host waits for this viewer to come back.
                    if let Err(error) = peer.flush_writer().await {
                        log::debug!("The host does not learn that the session is over: {error}");
                    }
                }
                log::debug!("Exit io_loop of id={}", self.handler.get_id());
            }
            Some(Err(err)) => self.report_failed_start(round, &err),
        }
        self.read_confirmation_checkpoint.extend(self.read_confirmations.metas().cloned());
        self.write_confirmation_checkpoint.extend(self.write_confirmations.metas().cloned());
        self.read_confirmations.close();
        self.write_confirmations.close();
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            if let Err(error) = clipboard_writes.close_and_wait().await {
                log::error!("Viewer clipboard write retirement failed: {error}");
            }
            self.clipboard_writer.take();
        }
        for result in [self.read_confirmations.close_and_wait().await,
            self.write_confirmations.close_and_wait().await]
        {
            if let Err(error) = result {
                self.record_file_flow_failure(
                    ViewerFileWriteContext::control(None, -1, "retire file confirmations"),
                    error.to_string(),
                );
            }
        }
        self.finish_file_flow();
        if self.silence.is_back() {
            self.handler.show_silence(None);
        }
        self.shutdown_workers().await;
        // set_disconnected_ok is used to check if new connection round is started.
        let _set_disconnected_ok = self.handler.connection_round_owner.finish(round);
        if let Some(last) = lost {
            self.handler.go_on_after(round, last, silent_since);
        }

        #[cfg(not(target_os = "ios"))]
        drop(clipboard_session.take());

        #[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
        if self.handler.is_default() && _set_disconnected_ok {
            crate::clipboard::try_empty_clipboard_files(ClipboardSide::Client, self.client_conn_id);
        }
        // The program may end after the last window. What has arrived is on the drive then.
        let jobs = std::mem::take(&mut self.write_jobs);
        if let Err(error) = tokio::task::spawn_blocking(move || jobs.into_iter().for_each(fs::TransferJob::end)).await {
            log::error!("The files of the downloads are not saved: {error}");
        }
    }

    #[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
    async fn handle_local_clipboard_msg(
        &mut self,
        peer: &mut Stream,
        clip: clipboard::ClipboardFile,
    ) {
        match clip {
            clipboard::ClipboardFile::NotifyCallback {
                r#type,
                title,
                text,
            } => {
                self.handler.msgbox(&r#type, &title, &text, "");
            }
            // Only names on this computer. The host has no use for them.
            clipboard::ClipboardFile::Files { .. } => {}
            clip => {
                // Files that are older than the clip of the host wait until that is here.
                let waits = self.waits_for_asked_clip() && matches!(clip, clipboard::ClipboardFile::FormatList { .. });
                if self.is_connected && self.file_clipboard_open() && !waits {
                    #[cfg(target_os = "windows")]
                    if let Err(e) = ContextSend::make_sure_enabled() {
                        log::error!("failed to restart clipboard context: {}", e);
                        // to-do: Show msgbox with "Don't show again" option
                    };
                    log::debug!("Send system clipboard message to remote");
                    let msg = crate::clipboard_file::clip_2_msg(clip);
                    allow_err!(self.send_clip(msg, peer).await);
                    return;
                }
                log::debug!("The file clipboard is closed; not sending a local clipboard message");
                match &clip {
                    clipboard::ClipboardFile::FormatList { .. } => {
                        self.unannounced_files = Some(clip);
                    }
                    // A paste on this computer is waiting for the host.
                    clipboard::ClipboardFile::FormatDataRequest { .. } => {
                        self.retire_file_clipboard();
                        clipboard::forget_unsent_list_request(self.client_conn_id);
                    }
                    clipboard::ClipboardFile::FileContentsRequest { .. } => {
                        self.retire_file_clipboard();
                    }
                    // The host is waiting for content it may no longer have.
                    clipboard::ClipboardFile::FormatDataResponse { .. } => {
                        let refusal = clipboard::ClipboardFile::FormatDataResponse {
                            msg_flags: CLIPBOARD_RESPONSE_FAIL,
                            format_data: Vec::new(),
                        };
                        allow_err!(peer.send(&crate::clipboard_file::clip_2_msg(refusal)).await);
                    }
                    clipboard::ClipboardFile::FileContentsResponse { stream_id, .. } => {
                        let refusal = clipboard::ClipboardFile::FileContentsResponse {
                            msg_flags: CLIPBOARD_RESPONSE_FAIL,
                            stream_id: *stream_id,
                            requested_data: Vec::new(),
                        };
                        allow_err!(peer.send(&crate::clipboard_file::clip_2_msg(refusal)).await);
                    }
                    _ => {}
                }
            }
        }
    }

    /// Sends what was copied while the login was not finished or the file clipboard was off.
    #[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
    async fn announce_waiting_files(&mut self, peer: &mut Stream) {
        // By then the host has the message that switched the file clipboard on.
        const SETTLED: Duration = Duration::from_millis(500);

        if !self.is_connected || !self.file_clipboard_open() {
            self.file_clipboard_open_since = None;
            return;
        }
        if self.waits_for_asked_clip() {
            return;
        }
        let since = self
            .file_clipboard_open_since
            .get_or_insert_with(Instant::now);
        if since.elapsed() >= SETTLED {
            if let Some(files) = self.unannounced_files.take() {
                self.handle_local_clipboard_msg(peer, files).await;
            }
        }
    }

    /// The dialogs of a starting session close each other, so this one waits until those are over.
    fn show_settings_notice(&mut self) {
        const SETTLED: Duration = Duration::from_secs(3);

        let has_picture = matches!(
            self.handler.lc.read().unwrap().conn_type,
            ConnType::DEFAULT_CONN | ConnType::VIEW_CAMERA
        );
        if !self.is_connected || (has_picture && !self.first_frame) {
            self.up_since = None;
            return;
        }
        if self.up_since.get_or_insert_with(Instant::now).elapsed() < SETTLED
            || !self.handler.lc.read().unwrap().has_settings_notice()
        {
            return;
        }
        let notice = self.handler.lc.write().unwrap().take_settings_notice();
        if let Some(notice) = notice {
            self.handler.msgbox("custom-error", "Settings", &notice, "");
        }
    }

    /// Whether files may cross this session's clipboard now, in either direction.
    #[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
    fn file_clipboard_open(&self) -> bool {
        #[cfg(feature = "unix-file-copy-paste")]
        if !crate::is_support_file_copy_paste_num(self.handler.lc.read().unwrap().version) {
            return false;
        }
        self.handler.is_file_clipboard_required()
    }

    /// Withdraws everything sent to or asked of the host. The files on the clipboard stay announced
    /// for when the file clipboard is on again.
    #[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
    fn retire_file_clipboard(&self) {
        let _paste_waiting = clipboard::retire_file_exchange(self.client_conn_id);
        #[cfg(target_os = "windows")]
        if _paste_waiting {
            ContextSend::set_is_stopped();
        }
    }

    /// Follows a clipboard option change in the order the host sees it.
    #[allow(unused_variables)]
    fn apply_clipboard_options(&self, msg: &Message) {
        let Some(message::Union::Misc(misc)) = msg.union.as_ref() else {
            return;
        };
        let Some(misc::Union::Option(option)) = misc.union.as_ref() else {
            return;
        };
        #[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
        if option.enable_file_transfer.enum_value() == Ok(BoolOption::No) {
            self.retire_file_clipboard();
        }
        #[cfg(all(feature = "flutter", not(target_os = "ios")))]
        if option.disable_clipboard.enum_value() != Ok(BoolOption::NotSet) {
            crate::flutter::update_text_clipboard_required();
        }
        #[cfg(all(feature = "flutter", feature = "unix-file-copy-paste"))]
        if option.enable_file_transfer.enum_value() != Ok(BoolOption::NotSet) {
            crate::flutter::update_file_clipboard_required();
        }
    }

    fn handle_job_status(&mut self, id: i32, file_num: i32, err: Option<String>) {
        let is_transfer = !self.remove_jobs.contains_key(&id);
        if let Some(job) = self.remove_jobs.get_mut(&id) {
            if job.no_confirm {
                let file_num = (file_num + 1) as usize;
                if file_num < job.files.len() {
                    let path = format!("{}{}{}", job.path, job.sep, job.files[file_num].name);
                    if let Err(err) = self.sender.send(Data::RemoveFile((
                        id,
                        path,
                        file_num as i32,
                        job.is_remote,
                    ))) {
                        self.handler.job_error(
                            id,
                            format!("failed to continue delete operation: {err}"),
                            file_num as i32,
                        );
                        self.remove_jobs.remove(&id);
                        return;
                    }
                    let elapsed = job.last_update_job_status.elapsed().as_millis() as i32;
                    if elapsed >= 1000 {
                        job.last_update_job_status = Instant::now();
                    } else {
                        return;
                    }
                } else {
                    self.remove_jobs.remove(&id);
                }
            }
        }
        let changed = self.changed_names.remove(&id).map(|changed| changed.to_string());
        let notes: Vec<_> = self.disappeared.remove(&id).into_iter().chain(changed).collect();
        if !notes.is_empty() { self.handler.job_note(id, &notes.join(". ")); }
        if let Some(err) = err {
            self.handler.job_error(id, err, file_num);
        } else {
            self.handler.job_done(id, file_num);
        }
        // Whatever happens to this program now, a transfer that has ended does not start again.
        if is_transfer { self.transfers_changed(); }
    }

    /// Begins a round. After a loss of the network that takes as long as it is away, and the window says so.
    async fn start(
        peer: &str,
        conn_type: ConnType,
        handler: Session<T>,
        again: Option<Again>,
    ) -> ResultType<(Stream, &'static str)> {
        let Some(Again { last, since }) = again else {
            return Client::start(peer, conn_type, handler).await;
        };
        let started = Client::start_again(handler.clone(), last);
        tokio::pin!(started);
        let mut second = crate::rustdesk_interval(time::interval(Duration::from_secs(1)));
        let result = loop {
            tokio::select! {
                result = &mut started => break result,
                _ = second.tick() => {
                    handler.show_silence(Some(since.elapsed().as_secs().max(1) as u32));
                }
            }
        };
        handler.show_silence(None);
        result
    }

    /// If the login has succeeded and the host can do that too, the session goes on from here when its
    /// connection is gone.
    fn begin_moving(
        &self,
        response: LoginResponse,
        peer: &mut Stream,
    ) -> Option<login_response::Union> {
        if response.can_move && response.has_peer_info() && !peer.can_move() {
            let kind = kind_of(self.handler.lc.read().unwrap().conn_type);
            if let Err(err) = peer.tcp().move_as_viewer(kind) {
                log::error!("This session cannot move: {err}");
                return Some(login_response::Union::Error(err.to_string()));
            }
        }
        response.union
    }

    fn report_failed_start(&self, round: u64, err: &hbb_common::anyhow::Error) {
        let requires_credential_replacement =
            classify_connection_error(err) == ConnectionErrorPresentation::CredentialPrompt;
        let _ = self
            .handler
            .connection_round_owner
            .with_current_establish_error(
                round,
                requires_credential_replacement,
                |credential_prompt_round| {
                    self.handler
                        .on_establish_connection_error(err, credential_prompt_round)
                },
            );
    }

    async fn join_workers(workers: Vec<(&'static str, std::thread::JoinHandle<()>)>) {
        crate::client::join_media_workers_off_runtime(workers).await;
    }

    async fn stop_voice_call(&mut self) {
        self.voice_call_request_timestamp = None;
        let Some(mut voice_call_audio) = self.voice_call_audio.take() else {
            return;
        };
        voice_call_audio.stop();
    }

    async fn shutdown_workers(&mut self) {
        self.recording_requested = false;
        if let Some(attempt) = &self.recording {
            attempt.stop();
        }
        self.waking_click_task.stop_and_join().await;
        let mut workers = Vec::with_capacity(self.video_threads.len());
        if let Some(mut voice_call_audio) = self.voice_call_audio.take() {
            voice_call_audio.stop();
        }
        for (_, mut video_thread) in self.video_threads.drain() {
            if let Some(worker) = video_thread.media_thread.close() {
                workers.push(worker);
            }
        }
        tokio::join!(self.audio_thread.stop(), Self::join_workers(workers));
        if let Some(attempt) = self.recording.take() {
            if let Some(error) = attempt.snapshot().failure {
                self.handler.msgbox("custom-error", "Recording", &format!("Failed: {error}"), "");
            }
        }
        self.recording_status = RecordingStatus::Stopped;
        self.handler.lc.write().unwrap().record_state = RecordingStatus::Stopped;
        self.handler.update_record_status(RecordingStatus::Stopped);
    }

    // Start a voice call recorder, records audio and send to remote
    fn start_voice_call(&mut self) -> Option<VoiceCallAudio> {
        if self.handler.is_file_transfer()
            || self.handler.is_port_forward()
            || self.handler.is_terminal()
        {
            return None;
        }
        // iOS does not have this server.
        #[cfg(not(any(target_os = "ios")))]
        {
            let input_lease =
                match crate::audio_service::acquire_voice_call_input(get_default_sound_input()) {
                    Ok(input_lease) => input_lease,
                    Err(err) => {
                        log::error!("Failed to acquire voice-call input: {err}");
                        return None;
                    }
                };
            // Create a stand-alone inner, add subscribe to audio service
            let Some(conn_id) = crate::server::allocate_connection_id() else {
                log::error!("process-wide connection IDs are exhausted");
                return None;
            };
            let (tx_audio_data, rx_audio_data) = audio_egress_channel();
            let client_conn_inner = ConnInner::with_audio(conn_id, None, None, Some(tx_audio_data));
            // now we subscribe
            CLIENT_SERVER.write().unwrap().subscribe(
                audio_service::NAME,
                client_conn_inner.clone(),
                true,
            );
            return Some(VoiceCallAudio::new(
                client_conn_inner,
                input_lease,
                rx_audio_data,
            ));
        }
        #[cfg(target_os = "ios")]
        {
            None
        }
    }

    async fn send_close_reason(&mut self, peer: &mut Stream, reason: &str) {
        if self.sent_close_reason {
            return;
        }
        let mut misc = Misc::new();
        misc.set_close_reason(reason.to_owned());
        let mut msg = Message::new();
        msg.set_misc(misc);
        allow_err!(peer.send(&msg).await);
        self.sent_close_reason = true;
    }

    async fn select_displays(&mut self, command: super::DisplaySelectionCommand, peer: &mut Stream) -> bool {
        let (switch_display, capture_set, refresh) = command.into_parts();
        let rest = self.resting_displays.is_some();
        self.want_displays(if rest { &[] } else { &capture_set });
        if let Some(switch_display) = switch_display {
            let message = super::DisplaySelectionCommand::switch_message(switch_display);
            if let Err(err) = peer.send(&message).await {
                log::error!("failed to send ordered display switch to peer: {err}");
                return false;
            }
        }
        let message = if rest {
            // The host shows a display that it is switched to.
            let mut displays = capture_set.to_vec();
            displays.extend(switch_display.map(|switch| switch.display()).filter(|display| !capture_set.contains(display)));
            super::DisplaySelectionCommand::no_capture_message(&displays)
        } else {
            super::DisplaySelectionCommand::capture_message(&capture_set)
        };
        if let Err(err) = peer.send(&message).await {
            log::error!("failed to send ordered display capture set to peer: {err}");
            return false;
        }
        if rest {
            self.resting_displays = Some(capture_set.to_vec());
            return true;
        }
        match refresh {
            Some(super::DisplaySelectionRefresh::All) => {
                self.handle_video_refresh(ViewerVideoRefreshRequest::All, peer).await
            }
            Some(super::DisplaySelectionRefresh::Displays(displays)) => {
                for display in displays.iter().copied() {
                    let request = ViewerVideoRefreshRequest::Display(display);
                    if !self.handle_video_refresh(request, peer).await {
                        return false;
                    }
                }
                true
            }
            None => true,
        }
    }

    /// While the app of a phone is in the background, nobody sees the pictures. They would still use the battery, the memory and
    /// the mobile data. Sound, copies and all else go on, and a recording keeps its pictures. To be called whenever one of these
    /// conditions may have changed.
    async fn rest_or_show_pictures(&mut self, peer: &mut Stream) -> bool {
        let is_recording = self.recording_requested || self.recording.is_some();
        let rests = self.handler.pictures_unseen.load(Ordering::Acquire) && !is_recording;
        let message = match self.resting_displays.take() {
            None if rests => {
                let mut displays: Vec<_> = self.wanted_displays.iter().filter_map(|display| i32::try_from(*display).ok()).collect();
                if displays.is_empty() {
                    // The login has not been answered yet.
                    return true;
                }
                displays.sort_unstable();
                self.want_displays(&[]);
                let message = super::DisplaySelectionCommand::no_capture_message(&displays);
                self.resting_displays = Some(displays);
                message
            }
            Some(mut displays) if !rests => {
                // The host would end the session of a viewer that asks for one that is gone. The window chooses another one.
                displays.retain(|display| usize::try_from(*display).map_or(false, |display| self.peer_info.video_display_announced(display)));
                if displays.is_empty() {
                    return true;
                }
                self.want_displays(&displays);
                super::DisplaySelectionCommand::capture_message(&displays)
            }
            displays => {
                self.resting_displays = displays;
                return true;
            }
        };
        if let Err(err) = peer.send(&message).await {
            log::error!("The host does not learn whether somebody sees the pictures: {err}");
            return false;
        }
        true
    }

    /// What waits for the first picture of a connection, or for the word that there will be none for now.
    async fn begin_pictures(&mut self, peer: &mut Stream) {
        if !self.first_frame {
            self.first_frame = true;
            self.handler.close_success();
            self.handler.adapt_size();
            self.send_toggle_virtual_display_msg(peer).await;
            self.send_toggle_privacy_mode_msg(peer).await;
        }
    }

    async fn handle_video_refresh(
        &mut self,
        request: ViewerVideoRefreshRequest,
        peer: &mut Stream,
    ) -> bool {
        let message = match request {
            ViewerVideoRefreshRequest::All => {
                for (display, thread) in self.video_threads.iter() {
                    if !thread.media_thread.begin_refresh() {
                        log::error!(
                            "video decoder mailbox closed while refreshing display {display}"
                        );
                        self.handler.on_error("Video decoder stopped unexpectedly");
                        return false;
                    }
                }
                LoginConfigHandler::refresh()
            }
            ViewerVideoRefreshRequest::Display(display) | ViewerVideoRefreshRequest::KeyFrame(display) => {
                if let Some(thread) = self.video_threads.get(&display) {
                    if !thread.media_thread.begin_refresh() {
                        log::error!(
                            "video decoder mailbox closed while refreshing display {display}"
                        );
                        self.handler.on_error("Video decoder stopped unexpectedly");
                        return false;
                    }
                }
                let is_wish = matches!(request, ViewerVideoRefreshRequest::Display(_));
                if is_wish || self.video_receipts != Some(VideoReceipts::Exact) {
                    LoginConfigHandler::refresh_display(display)
                } else {
                    LoginConfigHandler::needs_key_frame(display)
                }
            }
        };
        match peer.send(&message).await {
            Ok(()) => true,
            Err(err) => {
                log::error!("failed to send viewer video refresh: {err}");
                false
            }
        }
    }

    /// Sends a clip or a list of copied files, or lets the parts of a large one follow between other
    /// messages.
    async fn send_clip(&mut self, message: Message, peer: &mut Stream) -> ResultType<()> {
        // This is newer than files that the host was not told about.
        #[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
        {
            self.unannounced_files = None;
        }
        let queued = self.clips_out.queue(message, self.clip_peer);
        self.clip_hint_at = Some(Instant::now() + SLOW_CLIP);
        if let Some(notice) = queued.notice {
            self.handler
                .msgbox("nook-nocancel-hasclose", "Clipboard", notice, "");
        }
        for message in queued.now {
            self.clips_out.send(&message, peer).await?;
        }
        Ok(())
    }

    /// " 12 of 25 MB." of the clip that is on its way.
    fn clip_progress(&self) -> Option<String> {
        let mib = |bytes: usize| (bytes as f64 / 1_048_576.0).ceil();
        let (sent, all) = self.clips_out.progress()?;
        Some(format!(" {} of {} MB.", mib(sent), mib(all)))
    }

    /// A paste with the keys waits for a clip that is on its way. One with the mouse cannot be told from
    /// other clicks, so the user should know that it would bring the previous clip.
    fn hint_at_clip(&mut self, message: &Message) {
        use crate::input::{MOUSE_TYPE_DOWN, MOUSE_TYPE_MASK};
        let is_click = matches!(&message.union, Some(message::Union::MouseEvent(mouse))
            if mouse.mask & MOUSE_TYPE_MASK == MOUSE_TYPE_DOWN);
        if !is_click || !self.clip_hint_at.is_some_and(|at| Instant::now() >= at) {
            return;
        }
        if let Some(progress) = self.clip_progress() {
            self.handler.toast(&format!("The copy is still on its way.{progress}"));
            self.clip_hint_at = Some(Instant::now() + SLOW_CLIP * 2);
        }
    }

    /// Sends what was copied on another computer that is viewed too. The user goes from one session to the
    /// next to paste it there, without copying it again on this computer.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn offer_clip(&mut self) {
        let newest = crate::clipboard::newest_copy();
        let is_from_another = newest.session.is_some_and(|session| session != self.copy_source);
        if !self.is_connected || !is_from_another || newest.number == self.offered_copy {
            return;
        }
        self.offered_copy = newest.number;
        self.send_initial_clipboard();
    }

    /// Two computers have a clip when a session begins, and the newest one wins. The host gets the one that is
    /// here, or is asked for its own.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    async fn exchange_first_clips(&mut self, age: Option<ClipAge>, peer: &mut Stream) -> ResultType<()> {
        self.offered_copy = crate::clipboard::newest_copy().number;
        let is_open = self.handler.get_permission_config().waits_for_copy(true);
        // Only the ages. They tell later why one of the two has won.
        log::info!("copied on the host: {age:?}, here: {:?}", crate::clipboard::age::of_own_clip());
        match HostClip::wanted(age.as_ref()).filter(|_| is_open) {
            Some(clip) => {
                self.asked_clip = Some(clip);
                peer.send(&wire::wanted(crate::clipboard::age::of_own_clip())).await
            }
            None => {
                self.send_initial_clipboard();
                Ok(())
            }
        }
    }

    /// The host has something newer that it cannot send, or that was copied just now. What is here must not
    /// replace that.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn leave_newer_clip(&mut self) {
        let Some(clip) = self.asked_clip.take() else { return };
        #[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
        if clip.is_still_wanted() {
            self.unannounced_files = None;
        }
        log::info!("the host keeps what was copied there: {:?}", clip.age());
    }

    /// The host has nothing to give. Then it gets what is here.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn give_up_asked_clip(&mut self) {
        if self.asked_clip.take().is_some() {
            self.send_initial_clipboard();
        }
    }

    /// A clip or files come from the host. Returns whether they may replace what is here.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn takes_copy(&mut self) -> bool {
        let asked = self.asked_clip.take();
        let told = self.told_clip.take();
        // What this session may not put on the clipboard changes nothing here.
        if !self.handler.get_permission_config().waits_for_copy(true) {
            return true;
        }
        // What the host has said last counts. Something else can have been copied there since the login.
        let older = told.or(asked);
        if older.is_some_and(|clip| !clip.is_still_wanted()) {
            log::info!("something newer than the clip of the host was copied here");
            return false;
        }
        // The files that wait here were copied before that.
        #[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
        {
            self.unannounced_files = None;
        }
        crate::clipboard::age::brings(older.map_or_else(crate::clipboard::age::just_now, |clip| clip.copied()));
        if let Some(clip) = older.filter(|clip| asked.is_some() && clip.is_new_to_user(&self.handler.get_id())) {
            let ago = crate::clipboard::age::in_words(&clip.age()).map_or(String::new(), |age| format!(" {age} ago"));
            self.handler
                .toast(&format!("What was copied on the remote computer{ago} can be pasted here now."));
        }
        true
    }

    /// Whether files that are announced here now are older than the clip that the host was asked for.
    #[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
    fn waits_for_asked_clip(&self) -> bool {
        self.asked_clip.is_some_and(|clip| clip.is_still_wanted())
    }

    /// Gives up the rest of what is on its way if it may not be sent any more.
    async fn recheck_clips(&mut self, peer: &mut Stream) -> ResultType<()> {
        if self.clips_out.is_flooded() {
            hbb_common::bail!(wire::FLOODED);
        }
        if self.clips_out.is_empty() {
            return Ok(());
        }
        #[cfg(not(target_os = "ios"))]
        let clips = self.handler.is_text_clipboard_required();
        #[cfg(target_os = "ios")]
        let clips = true;
        #[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
        let files = self.file_clipboard_open();
        #[cfg(not(any(target_os = "windows", feature = "unix-file-copy-paste")))]
        let files = false;
        for message in self.clips_out.keep(clips, files) {
            peer.send(&message).await?;
        }
        Ok(())
    }

    /// Sends what was copied before the session began. This has a thread of its own, because the picture
    /// and the input must not wait for the program that owns the clipboard.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn send_initial_clipboard(&self) {
        let (peer_version, peer_platform) = {
            let lc = self.handler.lc.read().unwrap();
            let Some(peer) = lc.peer_info.as_ref() else {
                return;
            };
            (peer.version.clone(), peer.platform.clone())
        };
        let sender = self.sender.clone();
        let config = self.handler.get_permission_config();
        #[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
        let conn_id = self.client_conn_id;
        #[cfg(not(any(target_os = "windows", feature = "unix-file-copy-paste")))]
        let conn_id = 0;
        let thread = std::thread::Builder::new().name("rustdesk-initial-clip".to_owned());
        let send = move |message| {
            if let Err(err) = sender.send(Data::Message(message)) {
                log::debug!("initial clipboard update outlived its viewer round: {err}");
            }
        };
        let read = move || {
            if !config.waits_for_copy(true) {
                return;
            }
            // The user may paste at once.
            send(match crate::clipboard::age::of_clip() {
                Some(age) => wire::news_of_copy(age),
                None => wire::news(clipboard_news::Kind::Copied),
            });
            // A clip that another peer has just sent may still be on its way to the clipboard.
            let (set, is_set) = std::sync::mpsc::channel::<()>();
            crate::clipboard::after_clipboard_updates(move || drop(set));
            let _ = is_set.recv();
            if !read_initial_clipboard(&config, conn_id, &peer_version, &peer_platform, &send) {
                send(wire::news(clipboard_news::Kind::Nothing));
            }
        };
        if let Err(err) = thread.spawn(read) {
            log::error!("Failed to read the clipboard for a new session: {err}");
        }
    }

    async fn handle_msg_from_ui(&mut self, data: Data, peer: &mut Stream) -> bool {
        match data {
            Data::Close => {
                // The transfers are saved, and what has arrived of an unfinished file stays for them.
                self.send_close_reason(peer, "").await;
                return false;
            }
            Data::Login((password, remember)) => {
                self.handler
                    .handle_login_from_ui(password, remember, peer)
                    .await;
            }
            // The window asks for it when no first picture comes. Now none is meant to come.
            Data::WakingClick if self.resting_displays.is_some() => {}
            Data::WakingClick => {
                let click = client::prepare_waking_click(&self.handler);
                self.waking_click_task.replace(client::run_waking_click(click, self.sender.clone())).await;
            }
            #[cfg(all(target_os = "windows", not(feature = "flutter")))]
            Data::ToggleClipboardFile => {
                self.check_clipboard_file_context();
            }
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            Data::OfferClip => self.offer_clip(),
            Data::LargeClip => {
                if !self.is_connected {
                    drop(self.receiver.take_large_clip());
                } else if let Some(clip) = self.receiver.take_large_clip() {
                    if let Err(err) = self.send_clip(clip, peer).await {
                        log::error!("failed to send a clip to the peer: {err}");
                        return false;
                    }
                }
            }
            Data::Message(msg) if self.silence.is_away() && silence::is_new_input(&msg) => {}
            Data::Message(msg) => {
                if is_video_refresh_message(&msg) {
                    log::error!("refusing viewer video refresh on the generic command queue");
                    return false;
                }
                if is_display_control_message(&msg) {
                    log::error!("refusing viewer display control on the generic command queue");
                    return false;
                }
                if matches!(msg.union.as_ref(), Some(message::Union::FileAction(_))) {
                    let context =
                        ViewerFileWriteContext::control(None, -1, "generic-queue file command");
                    return self.record_file_flow_failure(
                        context,
                        "file action bypassed the tracked file command path",
                    );
                }
                let is_news = matches!(msg.union, Some(message::Union::ClipboardNews(_)));
                // The login has to be answered first. Then this computer sends what is on its clipboard.
                let is_early = !cfg!(target_os = "android") && !self.is_connected;
                if is_news && !self.clip_peer.takes_parts
                    || (is_news || wire::is_clip(&msg)) && is_early
                {
                    return true;
                }
                if wire::is_clip(&msg) {
                    if let Err(err) = self.send_clip(msg, peer).await {
                        log::error!("failed to send a clip to the peer: {err}");
                        return false;
                    }
                    return true;
                }
                self.hint_at_clip(&msg);
                match peer.send(&msg).await {
                    Ok(()) => {
                        self.apply_clipboard_options(&msg);
                        self.record_pending_privacy_mode_request(&msg)
                    }
                    Err(err) => {
                        log::error!("failed to send viewer command to peer: {err}");
                        return false;
                    }
                }
            }
            Data::KeyboardInput(command) => {
                if let Err(err) = command.send_to_peer(peer, self.silence.is_away()).await {
                    log::error!("failed to send owned keyboard input: {err}");
                    return false;
                }
            }
            Data::DisplaySelection(command) => return self.select_displays(command, peer).await,
            Data::FileMessage(msg) => {
                if !self.send_tracked_file_action(peer, &msg).await {
                    return false;
                }
            }
            Data::SendFiles((id, r#type, path, to, file_num, include_hidden, is_download)) => {
                if self.is_new_file_job(id, file_num) {
                    self.transfers.push(QueuedTransfer::New(NewTransfer {
                        id,
                        r#type,
                        path,
                        to,
                        file_num,
                        include_hidden,
                        is_download,
                    }));
                }
            }
            Data::AddJob((id, r#type, path, to, file_num, include_hidden, is_download)) => {
                if self.is_new_file_job(id, file_num) {
                    let transfer = NewTransfer {
                        id,
                        r#type,
                        path,
                        to,
                        file_num,
                        include_hidden,
                        is_download,
                    };
                    let saved = self.saved_transfer(&transfer);
                    match self.new_transfer_job(transfer, saved).await {
                        Ok(mut job) => {
                            job.is_last_job = true;
                            self.add_transfer_job(job, is_download);
                        }
                        Err(err) => {
                            let error = fs::explain(&err, fs::Task::Read);
                            self.handle_job_status(id, -1, Some(error));
                        }
                    }
                }
            }
            Data::ResumeJob((id, is_download)) => {
                self.transfers
                    .push(QueuedTransfer::Resume { id, is_download });
            }
            Data::SetNoConfirm(id) => {
                if let Some(job) = self.remove_jobs.get_mut(&id) {
                    job.no_confirm = true;
                }
            }
            Data::ConfirmDeleteFiles((id, file_num)) => {
                if let Some(job) = self.remove_jobs.get_mut(&id) {
                    let i = file_num as usize;
                    if i < job.files.len() {
                        self.handler.ui_handler.confirm_delete_files(
                            id,
                            file_num,
                            job.files[i].name.clone(),
                        );
                    }
                }
            }
            Data::SetConfirmOverrideFile((id, file_num, need_override, remember, is_upload)) => {
                let (jobs, operation) = if is_upload {
                    (&mut self.read_jobs, "confirm local upload")
                } else {
                    (&mut self.write_jobs, "confirm local download")
                };
                if let Some(job) = fs::get_job(id, jobs) {
                    if remember {
                        job.set_overwrite_strategy(Some(need_override));
                    }
                    let offset = std::mem::take(&mut job.resume_offset);
                    if need_override && offset > 0 {
                        return self.prepare_file_confirmation(id, !is_upload, file_num, offset);
                    }
                }
                let request = FileTransferSendConfirmRequest {
                    id,
                    file_num,
                    union: Some(if need_override {
                        file_transfer_send_confirm_request::Union::OffsetBlk(0)
                    } else {
                        file_transfer_send_confirm_request::Union::Skip(true)
                    }),
                    ..Default::default()
                };
                match confirm_viewer_file_job(jobs, &request, !is_upload).await {
                    // The host has asked too, and ignores the rest of the job until it hears this.
                    Ok(true) => {
                        if !self.send_tracked_file_action(peer, &new_send_confirm(request)).await {
                            return false;
                        }
                    }
                    Ok(false) => {}
                    Err(error) => {
                        return self.record_file_flow_failure(
                            ViewerFileWriteContext::control(Some(id), file_num, operation),
                            error,
                        );
                    }
                }
            }
            Data::RemoveDirAll((id, path, is_remote, include_hidden)) => {
                let sep = self.handler.get_path_sep(is_remote);
                if is_remote {
                    let mut msg_out = Message::new();
                    let mut file_action = FileAction::new();
                    file_action.set_all_files(ReadAllFiles {
                        id,
                        path: path.clone(),
                        include_hidden,
                        piece: true,
                        ..Default::default()
                    });
                    msg_out.set_file_action(file_action);
                    if !self.send_tracked_file_action(peer, &msg_out).await {
                        return false;
                    }
                    self.remove_jobs
                        .insert(id, RemoveJob::new(Vec::new(), path, sep, is_remote));
                } else {
                    match fs::list_to_remove(id, path.clone(), include_hidden, true) {
                        Ok(list) => {
                            let (entries, more) = (list.entries, list.piece.more);
                            self.handler.update_folder_files(id, &entries, path.clone(), !is_remote, more);
                            self.remove_jobs
                                .insert(id, RemoveJob::new(entries, path, sep, is_remote));
                        }
                        Err(err) => {
                            self.handle_job_status(id, -1, Some(fs::explain(&err, fs::Task::Read)));
                        }
                    }
                }
            }
            Data::CancelJob(id) => {
                if !self.cancel_transfer_job(id, peer).await {
                    return false;
                }
                self.save_transfers();
            }
            Data::RemoveDir((id, path)) => {
                let mut msg_out = Message::new();
                let mut file_action = FileAction::new();
                file_action.set_remove_dir(FileRemoveDir {
                    id,
                    path,
                    recursive: true,
                    ..Default::default()
                });
                msg_out.set_file_action(file_action);
                if !self.send_tracked_file_action(peer, &msg_out).await {
                    return false;
                }
            }
            Data::RemoveFile((id, path, file_num, is_remote)) => {
                if is_remote {
                    let mut msg_out = Message::new();
                    let mut file_action = FileAction::new();
                    file_action.set_remove_file(FileRemoveFile {
                        id,
                        path,
                        file_num,
                        ..Default::default()
                    });
                    msg_out.set_file_action(file_action);
                    if !self.send_tracked_file_action(peer, &msg_out).await {
                        return false;
                    }
                } else {
                    match fs::remove_file(&path) {
                        Err(err) => {
                            self.handle_job_status(id, file_num, Some(fs::explain(&err, fs::Task::Write)));
                        }
                        Ok(()) => {
                            self.handle_job_status(id, file_num, None);
                        }
                    }
                }
            }
            Data::CreateDir((id, path, is_remote)) => {
                if is_remote {
                    let mut msg_out = Message::new();
                    let mut file_action = FileAction::new();
                    file_action.set_create(FileDirCreate {
                        id,
                        path,
                        ..Default::default()
                    });
                    msg_out.set_file_action(file_action);
                    if !self.send_tracked_file_action(peer, &msg_out).await {
                        return false;
                    }
                } else {
                    match fs::create_dir(&path) {
                        Err(err) => {
                            self.handle_job_status(id, 0, Some(fs::explain(&err, fs::Task::Write)));
                        }
                        Ok(()) => {
                            self.handle_job_status(id, 0, None);
                        }
                    }
                }
            }
            Data::RenameFile((id, path, new_name, is_remote)) => {
                if is_remote {
                    let mut msg_out = Message::new();
                    let mut file_action = FileAction::new();
                    file_action.set_rename(FileRename {
                        id,
                        path,
                        new_name,
                        ..Default::default()
                    });
                    msg_out.set_file_action(file_action);
                    if !self.send_tracked_file_action(peer, &msg_out).await {
                        return false;
                    }
                } else {
                    let err = fs::rename_file(&path, &new_name)
                        .err()
                        .map(|e| e.to_string());
                    self.handle_job_status(id, 0, err);
                }
            }
            Data::PicturesSeen => return self.rest_or_show_pictures(peer).await,
            Data::RecordScreen(start) => {
                self.recording_requested = start;
                if !self.update_record_state(peer).await || !self.rest_or_show_pictures(peer).await {
                    return false;
                }
            }
            Data::NewVoiceCall => {
                if self.voice_call_request_timestamp.is_some() || self.voice_call_audio.is_some() {
                    return true;
                }
                let Some((request_id, msg)) = new_voice_call_request() else {
                    self.handler
                        .on_voice_call_closed("Failed to allocate a voice-call request ID");
                    return true;
                };
                self.voice_call_request_timestamp = Some(request_id);
                if let Err(error) = peer.send(&msg).await {
                    self.voice_call_request_timestamp = None;
                    log::error!("Failed to send voice-call request: {error}");
                    self.handler
                        .on_voice_call_closed("Failed to send voice-call request");
                    return false;
                }
                self.handler.on_voice_call_waiting();
            }
            Data::CloseVoiceCall => {
                self.stop_voice_call().await;
                let msg = new_voice_call_close();
                self.handler
                    .on_voice_call_closed("Closed manually by the peer");
                allow_err!(peer.send(&msg).await);
            }
            Data::ResetDecoder(display) => match display {
                Some(display) => {
                    if !self.admit_decoder_reset(display) {
                        return false;
                    }
                }
                None => {
                    let displays: Vec<_> = self.video_threads.keys().copied().collect();
                    for display in displays {
                        if !self.admit_decoder_reset(display) {
                            return false;
                        }
                    }
                }
            },
            Data::TakeScreenshot((display, sid)) => {
                // A UI session owns at most one current request. Retiring its prior wire ID makes a
                // late peer response stale before a new response can replace the exact-session
                // cache or wake an old dialog.
                let request_id = match self.pending_screenshot_requests.replace(sid.clone()) {
                    Ok(request_id) => request_id,
                    Err(ScreenshotRequestAdmissionError::Capacity) => {
                        log::warn!(
                            "dropping screenshot request; {} responses already pending",
                            self.pending_screenshot_requests.len()
                        );
                        self.handler.handle_screenshot_resp(
                            sid,
                            String::new(),
                            None,
                            "Too many pending screenshot requests".to_owned(),
                        );
                        return true;
                    }
                    Err(ScreenshotRequestAdmissionError::SequenceExhausted) => {
                        self.handler.handle_screenshot_resp(
                            sid,
                            String::new(),
                            None,
                            "Screenshot request sequence exhausted".to_owned(),
                        );
                        return true;
                    }
                };
                let mut msg = Message::new();
                msg.set_screenshot_request(ScreenshotRequest {
                    display,
                    sid: request_id.clone(),
                    ..Default::default()
                });
                if let Err(err) = peer.send(&msg).await {
                    log::warn!("failed to send screenshot request: {err}");
                    self.pending_screenshot_requests.complete(&request_id);
                    self.handler.handle_screenshot_resp(
                        sid,
                        request_id,
                        None,
                        "Failed to send screenshot request".to_owned(),
                    );
                }
            }
            _ => {}
        }
        true
    }

    #[inline]
    fn update_job_status(
        job: &fs::TransferJob,
        elapsed: i32,
        last_update_jobs_status: &mut (Instant, HashMap<i32, u64>),
        handler: &Session<T>,
    ) {
        if elapsed <= 0 {
            return;
        }
        let transferred = job.transferred();
        let last_transferred = {
            if let Some(v) = last_update_jobs_status.1.get(&job.id()) {
                v.to_owned()
            } else {
                0
            }
        };
        last_update_jobs_status.1.insert(job.id(), transferred);
        let speed = (transferred - last_transferred) as f64 / (elapsed as f64 / 1000.);
        let file_num = job.file_num() - 1;
        handler.job_progress(job.id(), file_num, speed, job.finished_size() as f64);
    }

    fn show_totals(handler: &Session<T>, job: &fs::TransferJob) {
        handler.update_job_totals(job.id(), job.end_of_files(), job.total_size(), !job.list_goes_on());
    }

    fn update_jobs_status(&mut self) {
        let elapsed = self.last_update_jobs_status.0.elapsed().as_millis() as i32;
        if elapsed >= 1000 {
            for job in self.read_jobs.iter() {
                Self::update_job_status(
                    job,
                    elapsed,
                    &mut self.last_update_jobs_status,
                    &self.handler,
                );
            }
            for job in self.write_jobs.iter() {
                Self::update_job_status(
                    job,
                    elapsed,
                    &mut self.last_update_jobs_status,
                    &mut self.handler,
                );
            }
            self.last_update_jobs_status.0 = Instant::now();
            if self.transfers_saved.elapsed() >= SAVE_TRANSFERS_INTERVAL { self.save_transfers(); }
        }
    }

    /// Before a job ends.
    fn note_disappeared(&mut self, id: i32) {
        let told = self.write_jobs.iter().chain(&self.read_jobs).find(|job| job.id() == id).and_then(|job| job.disappeared());
        if let Some(told) = told { self.disappeared.insert(id, told); }
    }

    async fn cancel_transfer_job(&mut self, id: i32, peer: &mut Stream) -> bool {
        self.transfers.cancelled(id);
        self.files_in.forget_job(id);
        peer.tcp().withhold_reports(self.files_in.has_enough());
        self.changed_names.remove(&id);
        self.disappeared.remove(&id);
        self.read_confirmations.cancel(id);
        self.write_confirmations.cancel(id);
        let mut msg_out = Message::new();
        let mut file_action = FileAction::new();
        file_action.set_cancel(FileTransferCancel {
            id,
            ..Default::default()
        });
        msg_out.set_file_action(file_action);
        let sent = self.send_tracked_file_action(peer, &msg_out).await;
        let job = fs::remove_job(id, &mut self.write_jobs);
        if job.is_some() || self.write_confirmations.contains(id) { self.ended_jobs.insert(id); }
        let cleanup_failure = job.and_then(|mut job| {
            job.retire_current_file_state()
                .err()
                .map(|error| fs::explain(&error, fs::Task::Write))
        });
        let _ = fs::remove_job(id, &mut self.read_jobs);
        self.remove_jobs.remove(&id);
        if let Some(error) = cleanup_failure {
            return self.record_file_flow_failure(
                ViewerFileWriteContext::control(Some(id), -1, "cancel file transfer"),
                format!("the incomplete file could not be removed: {error}"),
            );
        }
        sent
    }

    /// The host asks about files of a download before their turn.
    async fn take_files_ahead(&mut self, ahead: FileTransferAhead, peer: &mut Stream) -> bool {
        let Some(job) = fs::get_job(ahead.id, &mut self.write_jobs) else { return true };
        // What the user has decided is known here, whatever the host says.
        let (overwrite, resumes) = (job.default_overwrite_strategy(), job.is_resume);
        match job.look_ahead(&ahead, overwrite, resumes).await {
            Ok(answers) => {
                let mut action = FileAction::new();
                action.set_ahead_answers(answers);
                let mut message = Message::new();
                message.set_file_action(action);
                self.send_tracked_file_action(peer, &message).await
            }
            Err(error) => {
                let file_num = job.file_num();
                self.fail_download(ahead.id, file_num, fs::explain(&error, fs::Task::Write), peer).await
            }
        }
    }

    async fn take_bundle(&mut self, bundle: FileTransferBundle, peer: &mut Stream) -> bool {
        let Some(job) = fs::get_job(bundle.id, &mut self.write_jobs) else { return true };
        let (id, file_num) = (bundle.id, bundle.files.first().copied().unwrap_or(0));
        if let Err(error) = job.write_bundle(bundle).await {
            return self.fail_download(id, file_num, fs::explain(&error, fs::Task::Write), peer).await;
        }
        self.update_jobs_status();
        true
    }

    /// The host announces the next file of a download.
    async fn take_download_digest(&mut self, digest: FileTransferDigest, peer: &mut Stream) -> bool {
        let peer_ver = self.handler.lc.read().unwrap().version;
        let peer_supports_resume =
            crate::is_support_file_transfer_resume_num(peer_ver);
        let inspected = {
            let Some(job) = fs::get_job(digest.id, &mut self.write_jobs)
            else {
                return true;
            };
            inspect_viewer_download_digest(
                job,
                &digest,
                peer_supports_resume,
            ).await
        };
        let (result, write_path) = match inspected {
            Ok(inspected) => inspected,
            Err(error) => {
                return self.fail_download(digest.id, digest.file_num, error, peer).await;
            }
        };
        let Some(job) = fs::get_job(digest.id, &mut self.write_jobs) else {
            let context = ViewerFileWriteContext::control(
                Some(digest.id),
                digest.file_num,
                "inspect download digest",
            );
            return self.record_file_flow_failure(
                context,
                "download job disappeared after digest inspection",
            );
        };
        match result {
            DigestCheckResult::NeedConfirm(digest) => {
                let mut overwrite_strategy =
                    job.default_overwrite_strategy();
                let mut offset = 0;
                if let Some(overwrite) = job.continues(&digest, true) {
                    overwrite_strategy = Some(overwrite);
                }
                if digest.is_identical { offset = digest.transferred_size; }
                job.resume_offset = offset;
                if let Some(overwrite) = overwrite_strategy {
                    if overwrite {
                        return self.prepare_file_confirmation(digest.id, true, digest.file_num, offset);
                    }
                    let request = FileTransferSendConfirmRequest {
                        id: digest.id,
                        file_num: digest.file_num,
                        union: Some(file_transfer_send_confirm_request::Union::Skip(true)),
                        ..Default::default()
                    };
                    let confirmation = job.confirm(&request).await.map(|()| request);
                    let req = match confirmation {
                        Ok(req) => req,
                        Err(error) => {
                            let error =
                                retire_viewer_receive_job_after_failure(
                                    &mut self.write_jobs,
                                    digest.id,
                                    error.to_string(),
                                );
                            return self.record_file_flow_failure(
                                ViewerFileWriteContext::control(
                                    Some(digest.id),
                                    digest.file_num,
                                    "confirm peer upload",
                                ),
                                error,
                            );
                        }
                    };
                    let msg = new_send_confirm(req);
                    if !self.send_tracked_file_action(peer, &msg).await {
                        return false;
                    }
                } else {
                    self.handler.override_file_confirm(
                        digest.id,
                        digest.file_num,
                        write_path.to_string_lossy().into_owned(),
                        false,
                    );
                }
            }
            DigestCheckResult::Refused => {
                let msg = new_send_confirm(FileTransferSendConfirmRequest {
                    id: digest.id,
                    file_num: digest.file_num,
                    union: Some(file_transfer_send_confirm_request::Union::Skip(true)),
                    ..Default::default()
                });
                if !self.send_tracked_file_action(peer, &msg).await {
                    return false;
                }
            }
            // The next status tick asks again.
            DigestCheckResult::InUse => {}
            DigestCheckResult::NoSuchFile => {
                let req = match job.confirm_with_offset(digest.file_num, 0).await {
                    Ok(req) => req,
                    Err(error) => {
                        return self.fail_download(
                            digest.id, digest.file_num, fs::explain(&error, fs::Task::Write), peer).await;
                    }
                };
                let msg = new_send_confirm(req);
                if !self.send_tracked_file_action(peer, &msg).await {
                    return false;
                }
            }
        }
        true
    }

    /// Ends one download, whose job may be gone already. The connection and the other jobs go on.
    async fn fail_download(&mut self, id: i32, file_num: i32, error: String, peer: &mut Stream) -> bool {
        let error = if fs::get_job(id, &mut self.write_jobs).is_some() {
            retire_viewer_receive_job_after_failure(&mut self.write_jobs, id, error)
        } else {
            error
        };
        log::warn!("download {id} failed at file {file_num}: {error}");
        self.ended_jobs.insert(id);
        if !self.cancel_transfer_job(id, peer).await { return false; }
        self.handle_job_status(id, file_num, Some(error));
        true
    }

    /// A transfer has begun or ended. As long as others go on, the list can wait for the next status tick.
    fn transfers_changed(&mut self) {
        let is_waiting = self.transfers.metas(false).chain(self.transfers.metas(true)).next().is_some();
        let is_busy = is_waiting || !self.read_jobs.is_empty() || !self.write_jobs.is_empty();
        self.transfers_unsaved = true;
        if !is_busy || self.transfers_saved.elapsed() >= SAVE_ENDED_TRANSFERS_INTERVAL { self.save_transfers(); }
    }

    /// Saves the list of the transfers, so that they go on even if this program ends without a notice.
    fn save_transfers(&mut self) {
        self.transfers_saved = Instant::now();
        self.transfers_unsaved = false;
        let saved = self.transfer_checkpoint().and_then(|transfers| match transfers {
            Some(transfers) => self.handler.lc.write().unwrap().save_transfer(transfers),
            None => Ok(()),
        });
        if let Err(error) = saved { log::warn!("cannot save the list of the transfers: {error}"); }
    }

    pub fn transfer_checkpoint(&self) -> hbb_common::ResultType<Option<TransferSerde>> {
        // A desktop session to the same computer knows nothing about them.
        if !self.is_connected || !self.transfer_list.as_ref().is_some_and(TransferList::is_current) {
            return Ok(None);
        }
        let mut transfer_metas = TransferSerde::default();
        for job in self.read_jobs.iter() {
            let json_str = serde_json::to_string(&job.gen_meta())?;
            transfer_metas.read_jobs.push(json_str);
        }
        for job in self.write_jobs.iter() {
            let json_str = serde_json::to_string(&job.gen_meta())?;
            transfer_metas.write_jobs.push(json_str);
        }
        for meta in self.read_confirmation_checkpoint.iter().chain(self.read_confirmations.metas()) {
            transfer_metas.read_jobs.push(serde_json::to_string(meta)?);
        }
        for meta in self.write_confirmation_checkpoint.iter().chain(self.write_confirmations.metas()) {
            transfer_metas.write_jobs.push(serde_json::to_string(meta)?);
        }
        for meta in self.transfers.metas(false) {
            transfer_metas.read_jobs.push(serde_json::to_string(&meta)?);
        }
        for meta in self.transfers.metas(true) {
            transfer_metas.write_jobs.push(serde_json::to_string(&meta)?);
        }
        Ok(Some(transfer_metas))
    }

    fn file_confirmation_pending(&self, id: i32) -> bool {
        self.read_confirmations.contains(id) || self.write_confirmations.contains(id)
    }

    fn is_new_file_job(&mut self, id: i32, file_num: i32) -> bool {
        let is_new = !self.transfers.contains(id)
            && !self.file_confirmation_pending(id)
            && !self
                .read_jobs
                .iter()
                .chain(&self.write_jobs)
                .any(|job| job.id() == id);
        if !is_new {
            let error = "this transfer already exists".to_owned();
            self.handle_job_status(id, file_num, Some(error));
        } else {
            self.ended_jobs.remove(&id);
        }
        is_new
    }

    /// What is saved about a transfer that is started again. The window knows only a part of it.
    fn saved_transfer(&self, transfer: &NewTransfer) -> Option<fs::TransferJobMeta> {
        let known = transfer.meta();
        self.saved_transfers.iter().find(|saved| {
            (&saved.remote, &saved.to, saved.show_hidden, saved.file_num, saved.is_remote)
                == (&known.remote, &known.to, known.show_hidden, known.file_num, known.is_remote)
        }).cloned()
    }

    /// Cancelled uploads and downloads whose workers have not finished yet.
    fn retiring_transfers(&self) -> (usize, usize) {
        let retiring = |pending: &fs::FileConfirmations| pending.len() - pending.metas().count();
        (
            retiring(&self.read_confirmations),
            retiring(&self.write_confirmations),
        )
    }

    fn note_changed_names(&mut self, id: i32, changed: Option<ChangedNames>) {
        if let Some(changed) = changed {
            let earlier = self.changed_names.remove(&id);
            let all = match earlier {
                Some(earlier) => earlier.and(Some(changed)),
                None => changed,
            };
            self.changed_names.insert(id, all);
        }
    }

    /// Lists what the user sends, or only the first files if there are many and the host takes the others
    /// later. `saved` is what an earlier attempt has left.
    async fn new_transfer_job(
        &mut self,
        transfer: NewTransfer,
        saved: Option<fs::TransferJobMeta>,
    ) -> hbb_common::ResultType<fs::TransferJob> {
        let NewTransfer {
            id,
            r#type,
            path,
            to,
            file_num,
            include_hidden,
            is_download,
        } = transfer;
        let changed = self.handler.changed_destination(&path, &to, is_download);
        self.note_changed_names(id, changed);
        let (od, in_pieces) = {
            let lc = self.handler.lc.read().unwrap();
            (can_enable_overwrite_detection(lc.version), lc.takes_file_lists_in_pieces())
        };
        let mut job = if is_download {
            let mut job = fs::TransferJob::new_write(id, r#type, path, PathBuf::from(to), file_num, include_hidden,
                is_download, od);
            job.conn_id = self.file_connection;
            job
        } else {
            let styles = self.handler.path_styles(false);
            let start_at = saved.as_ref().map(|saved| saved.start_at.clone()).unwrap_or_default();
            // For an older host, the job finds the number again. The folder can have fewer files now.
            let file_num = match &saved {
                Some(saved) if !in_pieces && !saved.start_here.is_empty() => 0,
                _ => file_num,
            };
            let mut job = tokio::task::spawn_blocking(move || {
                let path = PathBuf::from(path);
                if in_pieces {
                    let pieces = fs::Pieces { styles, start_at };
                    fs::TransferJob::new_read_in_pieces(id, r#type, to, path, file_num, include_hidden, false, od, pieces)
                } else {
                    fs::TransferJob::new_read(id, r#type, to, path, file_num, include_hidden, false, od)
                }
            }).await??;
            job.keeps_until_answer = true;
            log::debug!("job {id} uploads {} files at first", job.files().len());
            Self::show_totals(&self.handler, &job);
            job
        };
        if let Some(saved) = saved { job.restore(&saved); }
        if self.handler.lc.read().unwrap().takes_files_ahead() { job.announce_ahead(); }
        Ok(job)
    }

    fn add_transfer_job(&mut self, job: fs::TransferJob, is_download: bool) {
        if is_download {
            self.write_jobs.push(job);
        } else {
            self.read_jobs.push(job);
            self.timer = crate::rustdesk_interval(time::interval(crate::common::FILE_CLOCK));
        }
    }

    /// Starts one transfer that waited until the host had room for it.
    async fn start_next_transfer(&mut self, peer: &mut Stream) -> bool {
        let Some(transfer) = self.transfers.next(self.retiring_transfers()) else {
            return true;
        };
        let id = transfer.id();
        // The job is there before the request leaves, so it is saved if the connection breaks.
        let request = match transfer {
            QueuedTransfer::New(transfer) => {
                let is_download = transfer.is_download;
                match self.new_transfer_job(transfer, None).await {
                    Ok(mut job) => {
                        let request = self.transfer_request(&mut job, is_download);
                        if request.is_ok() {
                            self.add_transfer_job(job, is_download);
                            self.transfers_changed();
                        }
                        request
                    }
                    Err(error) => Err(error),
                }
            }
            QueuedTransfer::Resume { id, is_download } => {
                let jobs = if is_download {
                    &mut self.write_jobs
                } else {
                    &mut self.read_jobs
                };
                let resumed = jobs
                    .iter_mut()
                    .position(|job| job.id() == id && job.resume());
                let Some(index) = resumed else {
                    self.transfers.ended(id);
                    return true;
                };
                let jobs = if is_download {
                    &mut self.write_jobs
                } else {
                    &mut self.read_jobs
                };
                let mut job = jobs.remove(index);
                let request = self.transfer_request(&mut job, is_download);
                self.add_transfer_job(job, is_download);
                request
            }
        };
        match request {
            Ok((request, changed)) => {
                self.note_changed_names(id, changed);
                self.send_tracked_file_action(peer, &request).await
            }
            Err(err) => {
                self.transfers.ended(id);
                self.handle_job_status(id, -1, Some(fs::explain(&err, fs::Task::Read)));
                true
            }
        }
    }

    /// Asks the host to send or to take the files of `job`, and tells which names that changes.
    fn transfer_request(
        &self,
        job: &mut fs::TransferJob,
        is_download: bool,
    ) -> hbb_common::ResultType<(Message, Option<ChangedNames>)> {
        if is_download {
            let start_at = job.gen_meta().start_at;
            let request = fs::new_send(job.id(), job.r#type, job.remote.clone(), job.file_num, job.show_hidden, start_at);
            return Ok((request, None));
        }
        let mut list = job.list_for_receiver();
        let mut changed = job.take_changed_names();
        if list.piece.is_none() {
            changed = self.handler.adapt_transferred_files(&mut list.entries, false)?;
            #[cfg(windows)]
            if self.handler.peer_platform() != "Windows" {
                // peer is not windows, need transform \ to /
                fs::transform_windows_path(&mut list.entries);
            }
        }
        let request = fs::new_receive(job.id(), job.remote.clone(), job.file_num, list, job.total_size(), job.age());
        Ok((request, changed))
    }

    fn prepare_file_confirmation(
        &mut self,
        id: i32,
        receiving: bool,
        file_num: i32,
        offset: u64,
    ) -> bool {
        let context = ViewerFileWriteContext::control(Some(id), file_num, "prepare file confirmation");
        let opposite = if receiving { &self.read_jobs } else { &self.write_jobs };
        if self.file_confirmation_pending(id)
            || opposite.iter().any(|current| current.id() == id)
        {
            return self.record_file_flow_failure(context, "duplicate file job during confirmation");
        }
        let (owner, jobs) = if receiving { (&mut self.write_confirmations, &mut self.write_jobs) }
            else { (&mut self.read_confirmations, &mut self.read_jobs) };
        match owner.prepare(jobs, id, file_num, offset) {
            Ok(()) => true,
            Err(error) => self.record_file_flow_failure(context, error.to_string()),
        }
    }

    /// The host has compared a file that this viewer wants to continue.
    async fn begin_file_at(&mut self, start: FileTransferStart, peer: &mut Stream) -> bool {
        if let Some(job) = fs::get_job(start.id, &mut self.read_jobs) {
            if let Err(error) = job.begins_at(&start).await {
                fs::remove_job(start.id, &mut self.read_jobs);
                let context = ViewerFileWriteContext::control(Some(start.id), start.file_num, "begin a file again");
                return self.record_file_flow_failure(context, fs::explain(&error, fs::Task::Read));
            }
            self.timer = crate::rustdesk_interval(time::interval(crate::common::FILE_CLOCK));
        } else if let Some(job) = fs::get_job(start.id, &mut self.write_jobs) {
            if let Err(error) = job.begins_at(&start).await {
                return self.fail_download(start.id, start.file_num, fs::explain(&error, fs::Task::Write), peer).await;
            }
        }
        true
    }

    async fn complete_file_confirmation(
        &mut self,
        completion: fs::FileConfirmationCompletion,
        receiving: bool,
        peer: &mut Stream,
    ) -> bool {
        let context = ViewerFileWriteContext::control(
            Some(completion.id), completion.file_num, "complete file confirmation",
        );
        match completion.job {
            Ok(Some(mut job)) => {
                if self.read_jobs.iter().chain(&self.write_jobs).any(|current| current.id() == job.id()) {
                    let mut error = "file job ID was reused during confirmation".to_owned();
                    append_receive_cleanup_failure(&mut error, &mut job);
                    return self.record_file_flow_failure(context, error);
                }
                for (file_num, failure) in self.failures_to_note.remove(&job.id()).unwrap_or_default() {
                    job.note_failure(file_num, &failure);
                }
                if receiving { self.write_jobs.push(job); }
                else {
                    self.read_jobs.push(job);
                    self.timer = crate::rustdesk_interval(time::interval(crate::common::FILE_CLOCK));
                }
                if let Some(request) = completion.confirmation {
                    return self.send_tracked_file_action(peer, &new_send_confirm(request)).await;
                }
                true
            }
            Ok(None) => true,
            Err(error) if receiving => {
                self.fail_download(completion.id, completion.file_num,
                    fs::explain(&error, fs::Task::Write), peer).await
            }
            Err(error) => self.record_file_flow_failure(context, error.to_string()),
        }
    }

    async fn send_toggle_virtual_display_msg(&self, peer: &mut Stream) {
        if !self.peer_info.is_support_virtual_display() {
            return;
        }
        let lc = self.handler.lc.read().unwrap();
        let displays = lc.get_option("virtual-display");
        for d in displays.split(',') {
            if let Ok(index) = d.parse::<i32>() {
                let mut misc = Misc::new();
                misc.set_toggle_virtual_display(ToggleVirtualDisplay {
                    display: index,
                    on: true,
                    ..Default::default()
                });
                let mut msg_out = Message::new();
                msg_out.set_misc(misc);
                allow_err!(peer.send(&msg_out).await);
            }
        }
    }

    async fn send_toggle_privacy_mode_msg(&mut self, peer: &mut Stream) {
        let impl_key = {
            let lc = self.handler.lc.read().unwrap();
            if lc.version < hbb_common::get_version_number("1.2.4")
                || !lc.asks_for_privacy_mode()
            {
                return;
            }
            lc.get_option("privacy-mode-impl-key")
        };
        if impl_key == crate::privacy_mode::PRIVACY_MODE_IMPL_WIN_VIRTUAL_DISPLAY
            && !self.peer_info.is_support_virtual_display()
        {
            return;
        }
        let mut misc = Misc::new();
        misc.set_toggle_privacy_mode(TogglePrivacyMode {
            impl_key,
            on: true,
            ..Default::default()
        });
        let mut msg_out = Message::new();
        msg_out.set_misc(misc);
        match peer.send(&msg_out).await {
            Ok(()) => self.record_pending_privacy_mode_request(&msg_out),
            Err(err) => log::error!("Failed to send privacy-mode request: {}", err),
        }
    }

    fn record_pending_privacy_mode_request(&mut self, msg: &Message) {
        if let Some(request) =
            PendingPrivacyModeRequest::from_message(msg, self.handler.is_default())
        {
            self.pending_privacy_mode_request = Some(request);
        }
    }

    fn privacy_mode_response_admission(
        &mut self,
        state: back_notification::PrivacyModeState,
        impl_key: &str,
    ) -> PrivacyModeResponseAdmission {
        let now = Instant::now();
        if self
            .pending_privacy_mode_request
            .as_ref()
            .map_or(false, |request| request.is_expired(now))
        {
            self.pending_privacy_mode_request = None;
        }
        let Some(request) = self.pending_privacy_mode_request.as_ref() else {
            return PrivacyModeResponseAdmission::Ignore;
        };
        let admission = request.classify_response(state, impl_key, now);
        if !matches!(admission, PrivacyModeResponseAdmission::Ignore) {
            self.pending_privacy_mode_request = None;
        }
        admission
    }

    fn native_video_frame_within_limit(vf: &VideoFrame) -> bool {
        use video_frame::Union::*;
        let result = match &vf.union {
            Some(Vp8s(f)) => scrap::codec::validate_native_video_frames("vp8", f),
            Some(Vp9s(f)) => scrap::codec::validate_native_video_frames("vp9", f),
            Some(Av1s(f)) => scrap::codec::validate_native_video_frames("av1", f),
            Some(H264s(f)) => scrap::codec::validate_native_video_frames("h264", f),
            Some(H265s(f)) => scrap::codec::validate_native_video_frames("h265", f),
            _ => Ok(()),
        };
        if let Err(err) = result {
            log::warn!("dropping oversized video frame before decode queue: {err}");
            false
        } else {
            true
        }
    }

    // Currently, this function only considers decoding speed and queue length, not network delay.
    // The controlled end can consider auto fps as the maximum decoding fps.
    #[inline]
    fn fps_control(&mut self, real_fps_map: HashMap<usize, i32>) -> bool {
        if self.video_receipts == Some(VideoReceipts::Exact) {
            // The host learns how far the decoders are, limits the rate by itself, and lets no queue arise here.
            return true;
        }
        self.video_threads.iter_mut().for_each(|(k, v)| {
            let real_fps = real_fps_map.get(k).cloned().unwrap_or_default();
            if real_fps == 0 {
                v.fps_control.inactive_counter += 1;
            } else {
                v.fps_control.inactive_counter = 0;
            }
        });
        let custom_fps = self.handler.lc.read().unwrap().custom_fps.clone();
        let custom_fps = custom_fps.lock().unwrap().clone();
        let mut custom_fps = custom_fps.unwrap_or(30);
        if custom_fps < 5 || custom_fps > 120 {
            custom_fps = 30;
        }
        let inactive_threshold = 15;
        let mut max_queue_len = 0;
        for (display, thread) in self.video_threads.iter() {
            let Some(pending_frames) = thread.media_thread.pending_frames() else {
                log::error!(
                    "video decoder mailbox closed while observing display {display} backlog"
                );
                self.handler.on_error("Video decoder stopped unexpectedly");
                return false;
            };
            max_queue_len = max_queue_len.max(pending_frames);
        }
        let min_decode_fps = self
            .video_threads
            .iter()
            .filter(|v| v.1.fps_control.inactive_counter < inactive_threshold)
            .filter_map(|v| *v.1.decode_fps.read().unwrap())
            .min();
        let Some(min_decode_fps) = min_decode_fps else {
            return true;
        };
        let mut limited_fps = min_decode_fps * 9 / 10; // 30 got 27
        if limited_fps > custom_fps {
            limited_fps = custom_fps;
        }
        let last_auto_fps = self.handler.lc.read().unwrap().last_auto_fps.clone();
        let mut should_decrease = false;
        let mut should_increase = false;
        for (display, thread) in self.video_threads.iter_mut() {
            let ctl = &mut thread.fps_control;
            let Some(len) = thread.media_thread.pending_frames() else {
                log::error!("video decoder mailbox closed while calculating display {display} FPS");
                self.handler.on_error("Video decoder stopped unexpectedly");
                return false;
            };
            let Some(decode_fps) = *thread.decode_fps.read().unwrap() else {
                continue;
            };
            let last_auto_fps = last_auto_fps.clone().unwrap_or(custom_fps as _);
            if ctl.inactive_counter > inactive_threshold {
                continue;
            }
            if len > 1 && last_auto_fps > limited_fps || len > std::cmp::max(1, decode_fps / 2) {
                ctl.idle_counter = 0;
                should_decrease = true;
                continue;
            }
            if len <= 1 {
                ctl.idle_counter += 1;
                if ctl.idle_counter > 3 && last_auto_fps + 3 <= limited_fps {
                    should_increase = true;
                }
            }
            if len > 1 {
                ctl.idle_counter = 0;
            }
        }
        should_increase = !should_decrease && should_increase;
        if last_auto_fps.is_none() || should_decrease || should_increase {
            // limited_fps to ensure decoding is faster than encoding
            let mut auto_fps = limited_fps;
            if should_decrease && limited_fps < max_queue_len {
                auto_fps = limited_fps / 2;
            }
            if should_decrease {
                // A decode backlog cannot justify raising the admitted sending limit.
                auto_fps = auto_fps.min(last_auto_fps.unwrap_or(custom_fps));
            }
            if auto_fps < 1 {
                auto_fps = 1;
            }
            if Some(auto_fps) != last_auto_fps {
                let mut misc = Misc::new();
                misc.set_option(OptionMessage {
                    custom_fps: auto_fps as _,
                    ..Default::default()
                });
                let mut msg = Message::new();
                msg.set_misc(misc);
                if let Err(err) = self.sender.send(Data::Message(msg)) {
                    log::error!("failed to admit automatic FPS update: {err}");
                    return false;
                }
                log::info!("Set fps to {}", auto_fps);
                self.handler.lc.write().unwrap().last_auto_fps = Some(auto_fps);
            }
        }
        // A real-time frame backlog must not remain delayed merely because the producer and
        // decoder later run at the same rate. Supersede the obsolete GOP immediately; the
        // mailbox admits no further deltas until the requested keyframe arrives.
        for (display, thread) in self.video_threads.iter_mut() {
            let tolerable = std::cmp::min(min_decode_fps, client::VIDEO_FRAME_QUEUE_CAPACITY / 2);
            let Some(pending_frames) = thread.media_thread.pending_frames() else {
                log::error!(
                    "video decoder mailbox closed while recovering display {display} backlog"
                );
                self.handler.on_error("Video decoder stopped unexpectedly");
                return false;
            };
            if pending_frames > tolerable {
                if !thread.media_thread.begin_refresh() {
                    log::error!(
                        "video decoder mailbox closed while recovering display {display} backlog"
                    );
                    self.handler.on_error("Video decoder stopped unexpectedly");
                    return false;
                }
                if let Err(err) = self.handler.request_key_frame(*display) {
                    log::error!(
                        "failed to admit viewer backlog refresh for display {display}: {err}"
                    );
                    return false;
                }
                log::info!("Refresh display {} to supersede queued video", display);
            }
        }
        true
    }

    fn check_view_camera_support(&self, peer_version: &str, peer_platform: &str) -> bool {
        if self.peer_info.support_view_camera {
            return true;
        }
        if hbb_common::get_version_number(&peer_version) < hbb_common::get_version_number("1.3.9")
            && (peer_platform == "Windows" || peer_platform == "Linux")
        {
            self.handler.msgbox(
                "error",
                "Download new version",
                "upgrade_remote_rustdesk_client_to_{1.3.9}_tip",
                "",
            );
        } else {
            self.handler.on_error("view_camera_unsupported_tip");
        }
        return false;
    }

    fn check_terminal_support(&self, peer_version: &str) -> bool {
        if self.peer_info.support_terminal {
            return true;
        }
        if hbb_common::get_version_number(&peer_version) < hbb_common::get_version_number("1.4.1") {
            self.handler.msgbox(
                "error",
                "Remote terminal not supported",
                "Remote terminal is not supported by the remote side. Please upgrade to version 1.4.1 or higher.",
                "",
            );
        } else {
            self.handler
                .on_error("Remote terminal is not supported by the remote side");
        }
        return false;
    }

    fn terminal_response_allowed(&self) -> bool {
        self.handler.is_terminal()
            && config::option2bool(
                config::keys::OPTION_ENABLE_TERMINAL,
                &Config::get_option(config::keys::OPTION_ENABLE_TERMINAL),
            )
    }

    async fn handle_msg_from_peer(
        &mut self,
        data: &[u8],
        received_at: std::time::Instant,
        peer: &mut Stream,
        #[cfg(not(target_os = "ios"))] clipboard_session: Option<&ClientClipboardSession>,
    ) -> bool {
        let msg_in = match Message::parse_from_bytes(data) {
            Ok(msg) => msg,
            Err(err) => {
                log::warn!("Malformed post-key Message frame from peer: {err}");
                self.handler
                    .on_error("Malformed encrypted message from peer");
                return false;
            }
        };
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        if wire::is_nothing(&msg_in) {
            // It can also mean that no files are there, and the answer to an earlier question is still on its way.
            self.told_clip = wire::age_of_kept_clip(&msg_in).map(|age| HostClip::told(&age));
            if self.told_clip.is_some() {
                self.leave_newer_clip();
            }
            self.give_up_asked_clip();
        } else if let Some(age) = wire::age_of_copy(&msg_in) {
            self.told_clip = age.map(|age| HostClip::told(&age));
            if self.told_clip.is_none() {
                self.leave_newer_clip();
            }
        }
        let whole = self.clips_in.receive(msg_in);
        if self.clips_in.take_news_of_files() {
            #[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
            clipboard::answer_is_coming(self.client_conn_id);
        }
        let Some(msg_in) = whole else {
            return true;
        };
        let jobs = &mut self.write_jobs;
        let Some(msg_in) = self.files_in.admit(msg_in, |id, files| has_room(jobs, id, files)) else {
            peer.tcp().withhold_reports(self.files_in.has_enough());
            return true;
        };
        self.handle_message(
            msg_in,
            received_at,
            peer,
            #[cfg(not(target_os = "ios"))]
            clipboard_session,
        )
        .await
    }

    /// The drive has done something for a download, which may take what has come for it meanwhile. Returns whether the
    /// session goes on.
    async fn files_are_saved(
        &mut self,
        saved: Option<(i32, ResultType<()>)>,
        peer: &mut Stream,
        #[cfg(not(target_os = "ios"))] clipboard_session: Option<&ClientClipboardSession>,
    ) -> bool {
        if let Some((id, Err(error))) = saved {
            let file_num = fs::get_job(id, &mut self.write_jobs).map_or(-1, |job| job.file_num());
            if !self.fail_download(id, file_num, fs::explain(&error, fs::Task::Write), peer).await {
                return false;
            }
        }
        loop {
            let jobs = &mut self.write_jobs;
            let message = self.files_in.next(|id, files| has_room(jobs, id, files));
            peer.tcp().withhold_reports(self.files_in.has_enough());
            let Some(message) = message else {
                return true;
            };
            let goes_on = self.handle_message(
                message,
                std::time::Instant::now(),
                peer,
                #[cfg(not(target_os = "ios"))]
                clipboard_session,
            );
            if !goes_on.await {
                return false;
            }
        }
    }

    async fn handle_message(
        &mut self,
        msg_in: Message,
        received_at: std::time::Instant,
        peer: &mut Stream,
        #[cfg(not(target_os = "ios"))] clipboard_session: Option<&ClientClipboardSession>,
    ) -> bool {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        if wire::brings_copy(&msg_in) && !self.takes_copy() {
            return true;
        }
        {
            match msg_in.union {
                Some(message::Union::VideoFrame(vf)) => {
                    let Some(receipts) = self.video_receipts else {
                        self.handler
                            .on_error("Remote video arrived before exact receipt negotiation");
                        return false;
                    };
                    if !native_video_frame_runtime_supported(&vf) {
                        self.handler
                            .on_error("Remote sent an unsupported video codec");
                        return false;
                    }
                    if !Self::native_video_frame_within_limit(&vf) {
                        self.handler
                            .on_error("Remote sent an oversized video frame");
                        return false;
                    }
                    let Ok(display) = usize::try_from(vf.display) else {
                        self.handler
                            .on_error("Remote sent an invalid video display");
                        return false;
                    };
                    if !self.accept_peer_video_display(display) {
                        self.handler
                            .on_error("Remote sent an out-of-range video display");
                        return false;
                    }
                    let mut receipt_message = Message::new();
                    match receipts {
                        VideoReceipts::Exact => {
                            let thread = self.video_threads.get(&display).map(|video| &video.media_thread);
                            let (waits, oldest) = match thread {
                                _ if !self.wanted_displays.contains(&display) => (false, None),
                                Some(thread) => (!thread.takes_at_once(), thread.oldest_waiting()),
                                // It gets a decoder, unless the host has removed the display meanwhile.
                                None => (self.peer_info.video_display_allowed(display), None),
                            };
                            let oldest = waits.then(|| oldest.unwrap_or(vf.generation));
                            let tracker = &mut self.video_frame_receipt_tracker;
                            match tracker.admit(display, vf.generation) {
                                Ok(mut receipt) => {
                                    receipt.taken = tracker.taken(display, oldest);
                                    receipt_message.set_video_frame_receipt(receipt);
                                }
                                Err(err) => {
                                    log::warn!("rejecting remote video identity: {err}");
                                    self.handler
                                        .on_error("Remote sent an invalid video generation");
                                    return false;
                                }
                            }
                        }
                        VideoReceipts::Plain => {
                            let mut misc = Misc::new();
                            misc.set_video_received(true);
                            receipt_message.set_misc(misc);
                        }
                    }
                    if let Err(err) = peer.send(&receipt_message).await {
                        log::warn!("failed to send exact video frame receipt: {err}");
                        self.handler
                            .on_error("Failed to acknowledge remote video frame");
                        return false;
                    }
                    if !self.peer_info.video_display_allowed(display)
                        && !self.video_threads.contains_key(&display)
                    {
                        // The host sent this frame before it removed the display. The receipt
                        // keeps its other video moving, and no view shows this picture. A decoder
                        // that exists still takes such a frame, because the display may return in
                        // the middle of its sequence.
                        return true;
                    }
                    // Receipt is intentionally before decode/mailbox/publication/presentation. A
                    // backgrounded or unfocused renderer must not stall network freshness.
                    self.begin_pictures(peer).await;
                    if !self.wanted_displays.contains(&display) {
                        // It was on its way when the user left that display, or nobody asked for it.
                        return true;
                    }
                    self.video_format = CodecFormat::from(&vf);
                    if !self.video_threads.contains_key(&display) && !self.new_video_thread(display, peer).await
                    {
                        return false;
                    }
                    let Some(thread) = self.video_threads.get_mut(&display) else {
                        log::error!(
                            "video decoder ownership missing after admission for display {display}"
                        );
                        self.handler
                            .on_error("Video decoder state became inconsistent");
                        return false;
                    };
                    let is_keyframe = starts_video_sequence(&vf);
                    match thread
                        .media_thread
                        .admit_received_frame(vf, is_keyframe, received_at)
                    {
                        VideoFrameAdmission::Queued => {}
                        VideoFrameAdmission::AwaitingKeyframe => {
                            log::debug!(
                                "dropping peer delta frame while awaiting a fresh keyframe"
                            );
                        }
                        VideoFrameAdmission::RefreshRequired => {
                            log::warn!(
                                "viewer video backlog lost freshness; requesting a fresh keyframe"
                            );
                            if let Err(err) = self.handler.request_key_frame(display) {
                                log::error!(
                                    "failed to admit viewer video recovery for display {display}: {err}"
                                );
                                return false;
                            }
                        }
                        VideoFrameAdmission::Closed => {
                            log::error!(
                                "video decoder mailbox closed while admitting a frame for display {display}"
                            );
                            self.handler.on_error("Video decoder stopped unexpectedly");
                            return false;
                        }
                    }
                    // It may have been dropped, or the decoder is faster than this.
                    if !self.tell_what_decoders_took(peer).await {
                        return false;
                    }
                }
                // R-T15c: the server no longer sends `Hash` (CPace is the sole authenticator); the
                // viewer logs in PROACTIVELY in Client::start, so there is no reactive Hash arm.
                Some(message::Union::LoginResponse(lr)) => match self.begin_moving(lr, peer) {
                    Some(login_response::Union::Error(err)) => {
                        let err = crate::peer_text::bound_peer_login_error(err);
                        if !self.handler.handle_login_error(&err) {
                            return false;
                        }
                    }
                    Some(login_response::Union::PeerInfo(pi)) => {
                        let named_display = pi.current_display;
                        let mut pi = bound_peer_info(pi);
                        let initial_display = pi.current_display;
                        self.clip_peer =
                            wire::Peer::new(pi.clipboard_parts_version, &pi.platform);
                        let shows_pictures =
                            self.handler.is_default() || self.handler.is_view_camera();
                        let receipts = match pi.video_frame_receipt_version {
                            _ if !shows_pictures => None,
                            0 => Some(VideoReceipts::Plain),
                            VIDEO_FRAME_RECEIPT_VERSION => Some(VideoReceipts::Exact),
                            _ => {
                                self.handler.msgbox(
                                    "error",
                                    "Incompatible remote video protocol",
                                    "Upgrade both RustDesk peers to a version with exact video receipt support.",
                                    "",
                                );
                                return false;
                            }
                        };
                        if shows_pictures && pi.displays.is_empty() {
                            let reason = if self.handler.is_view_camera() { "No cameras" } else { client::NO_SCREEN };
                            log::warn!("{reason}");
                            // Windows can be without a screen for a moment, and this box offers to connect again.
                            self.handler.connection_error(reason, false);
                            return false;
                        }
                        if let Err(error) = self
                            .handler
                            .bind_initial_display_owner(initial_display, pi.displays.len())
                        {
                            let message =
                                format!("Failed to establish the initial display owner: {error}");
                            log::error!("{message}");
                            self.handler.on_error(&message);
                            return false;
                        }
                        let mut shows_nothing = false;
                        if self.video_receipts.is_none() {
                            // The host begins with this one by itself, once.
                            self.wanted_displays.extend(usize::try_from(initial_display));
                            // Up to hardened.6, a host goes on naming the display that was the main one when its
                            // server process began. If that one is gone, the host tries to show it and nothing else.
                            shows_nothing = shows_pictures && named_display != initial_display;
                        }
                        self.video_receipts = receipts;
                        let peer_version = pi.version.clone();
                        let peer_platform = pi.platform.clone();
                        #[cfg(not(any(target_os = "android", target_os = "ios")))]
                        let clipboard_age = pi.clipboard_age.clone().into_option();
                        self.set_peer_info(&pi);
                        if self.handler.is_view_camera() {
                            if !self.check_view_camera_support(&peer_version, &peer_platform) {
                                self.handler.lc.write().unwrap().handle_peer_info(&pi);
                                return false;
                            }
                        }
                        if self.handler.is_terminal() {
                            if !self.check_terminal_support(&peer_version) {
                                self.handler.lc.write().unwrap().handle_peer_info(&pi);
                                return false;
                            }
                        }
                        let waits_for_logon = crate::ui_session_interface::waits_for_logon(&pi);
                        // The window shows it when it has taken away what it showed while connecting.
                        let missing = self.handler.lc.read().unwrap().missing_administrator_rights(&pi);
                        pi.features.mut_or_insert_default().no_administrator = missing.unwrap_or_default();
                        self.handler.handle_peer_info(pi);
                        if shows_nothing {
                            log::info!("The host begins with display {named_display}, which is gone");
                            match super::DisplaySelectionCommand::only(initial_display) {
                                Ok(command) => {
                                    if !self.select_displays(command, peer).await {
                                        return false;
                                    }
                                }
                                Err(error) => log::error!("No other display can be asked for: {error}"),
                            }
                        }
                        // The app may have been in the background when the last connection was lost.
                        if !self.rest_or_show_pictures(peer).await {
                            return false;
                        }
                        if self.resting_displays.is_some() {
                            self.begin_pictures(peer).await;
                        }
                        #[cfg(all(target_os = "windows", not(feature = "flutter")))]
                        self.check_clipboard_file_context();
                        if self.handler.is_default() {
                            #[cfg(feature = "flutter")]
                            #[cfg(not(target_os = "ios"))]
                            let rx = clipboard_session.and_then(|session| {
                                Client::try_start_clipboard(session, Default::default())
                            });
                            #[cfg(not(feature = "flutter"))]
                            #[cfg(not(any(target_os = "android", target_os = "ios")))]
                            let rx = clipboard_session.and_then(|session| {
                                Client::try_start_clipboard(
                                    session,
                                    Some(crate::client::ClientClipboardContext {
                                        cfg: self.handler.get_permission_config(),
                                        tx: self.sender.clone(),
                                    }),
                                )
                            });
                            // To make sure current text clipboard data is updated.
                            #[cfg(not(target_os = "ios"))]
                            if let Some(mut rx) = rx {
                                timeout(CLIPBOARD_INTERVAL, rx.recv()).await.ok();
                            }

                            #[cfg(not(any(target_os = "android", target_os = "ios")))]
                            if let Err(err) = self.exchange_first_clips(clipboard_age, peer).await {
                                log::error!("failed to ask the host for its clip: {err}");
                                return false;
                            }
                            // Android sends its clip itself when the app is in front.

                            #[cfg(feature = "flutter")]
                            #[cfg(not(target_os = "ios"))]
                            crate::flutter::update_text_clipboard_required();

                            #[cfg(all(feature = "flutter", feature = "unix-file-copy-paste"))]
                            crate::flutter::update_file_clipboard_required();
                        }

                        if self.handler.is_file_transfer() && !waits_for_logon {
                            let session = self.handler.lc.read().unwrap().session_id;
                            self.transfer_list = TransferList::claim(self.handler.get_id(), session);
                            if self.transfer_list.is_some() {
                                let saved = self.handler.lc.read().unwrap().saved_transfers().unwrap_or_default();
                                self.saved_transfers = saved.read_jobs.iter().chain(&saved.write_jobs)
                                    .filter_map(|job| serde_json::from_str(job).ok()).collect();
                                self.handler.load_last_jobs();
                            }
                        }

                        self.is_connected = true;
                    }
                    _ => {}
                },
                Some(message::Union::CursorData(cd)) => {
                    self.handler.set_cursor_data(cd);
                }
                Some(message::Union::CursorId(id)) => {
                    self.handler.set_cursor_id(id.to_string());
                }
                Some(message::Union::CursorPosition(cp)) => {
                    self.handler.set_cursor_position(cp);
                }
                Some(message::Union::Clipboard(cb)) => {
                    #[cfg(not(any(target_os = "android", target_os = "ios")))]
                    if let Some(writer) = self.clipboard_writer.as_ref() {
                        // Files of the host that still wait for a closed clipboard are older than this.
                        #[cfg(target_os = "windows")]
                        ContextSend::forget_unset_files();
                        self.handler
                            .lc
                            .read()
                            .unwrap()
                            .queue_peer_clipboard(writer, vec![cb]);
                    }
                    #[cfg(any(target_os = "android", target_os = "ios"))]
                    if self.handler.lc.read().unwrap().text_clipboard_allowed() {
                        #[cfg(target_os = "android")]
                        crate::clipboard::handle_msg_clipboard(cb);
                        #[cfg(target_os = "ios")]
                        self.set_ios_clipboard(&[cb]);
                    }
                }
                Some(message::Union::MultiClipboards(_mcb)) => {
                    #[cfg(not(any(target_os = "android", target_os = "ios")))]
                    if let Some(writer) = self.clipboard_writer.as_ref() {
                        #[cfg(target_os = "windows")]
                        ContextSend::forget_unset_files();
                        self.handler
                            .lc
                            .read()
                            .unwrap()
                            .queue_peer_clipboard(writer, _mcb.clipboards);
                        crate::clipboard::found_copy(Some(self.copy_source));
                        // The user may have gone on to another session already.
                        #[cfg(feature = "flutter")]
                        if let Some(session) = crate::flutter::get_cur_session() {
                            session.send(Data::OfferClip);
                        }
                    }
                    #[cfg(any(target_os = "android", target_os = "ios"))]
                    if self.handler.lc.read().unwrap().text_clipboard_allowed() {
                        #[cfg(target_os = "android")]
                        crate::clipboard::handle_msg_multi_clipboards(_mcb);
                        #[cfg(target_os = "ios")]
                        self.set_ios_clipboard(&_mcb.clipboards);
                    }
                }
                #[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
                Some(message::Union::Cliprdr(clip)) => {
                    self.handle_cliprdr_msg(clip, peer).await;
                }
                Some(message::Union::FileResponse(fr)) => {
                    match fr.union {
                        Some(file_response::Union::EmptyDirs(res)) => {
                            if !take_one(&mut self.awaited_empty_dirs) {
                                log::warn!("dropping empty folders that nobody asked for");
                            } else if res.empty_dirs.len() > MAX_SHOWN_FILES
                                || res.empty_dirs.len() > 1 && res.empty_dirs.iter().any(|dir| dir.path.is_empty()) {
                                log::warn!("dropping empty folders that have no names or are too many");
                            } else {
                                self.handler.update_empty_dirs(res);
                            }
                        }
                        Some(file_response::Union::Dir(fd)) => {
                            if self.write_confirmations.contains(fd.id) {
                                self.write_confirmations.cancel(fd.id);
                                return self.record_file_flow_failure(
                                    ViewerFileWriteContext::control(Some(fd.id), -1, "receive file list"),
                                    "file list arrived during pending confirmation",
                                );
                            }
                            if !self.is_awaited_list(fd.id) {
                                log::warn!("dropping a file list that nobody asked for, job {}", fd.id);
                                return true;
                            }
                            let (mut entries, piece) = (fd.entries, fd.piece.into_option());
                            // The list of a transfer has more checks, see `take_list`.
                            let is_shown = !self.write_jobs.iter().any(|job| job.id() == fd.id);
                            let fault = if !is_shown {
                                None
                            } else if entries.len() > MAX_SHOWN_FILES {
                                Some("This folder has too many files to show them.")
                            } else if entries.len() > 1 && entries.iter().any(|file| file.name.is_empty()) {
                                Some("The remote computer sent a list with nameless files.")
                            } else {
                                None
                            };
                            if let Some(error) = fault {
                                let error = error.to_owned();
                                if fd.id == 0 {
                                    self.handler.folder_error(&fd.path, &error);
                                } else {
                                    self.handle_job_status(fd.id, -1, Some(error));
                                }
                                return true;
                            }
                            #[cfg(not(windows))]
                            {
                                if self.handler.peer_platform() == "Windows" {
                                    fs::transform_windows_path(&mut entries);
                                }
                            }
                            let more = piece.as_ref().map_or(false, |piece| piece.more);
                            // We cannot call cancel_transfer_job/handle_job_status while holding
                            // a mutable borrow from fs::get_job(&mut self.write_jobs), so defer
                            // the error handling until after the borrow scope ends.
                            let mut set_files_err = None;
                            let mut changed_names = None;
                            if let Some(job) = fs::get_job(fd.id, &mut self.write_jobs) {
                                log::info!("job {} lists {} files", fd.id, entries.len());
                                // With pieces, the host has adapted the names already.
                                let adapted = if piece.is_some() { Ok(None) }
                                    else { self.handler.adapt_transferred_files(&mut entries, true) };
                                let taken = match adapted {
                                    Ok(changed) => {
                                        changed_names = changed;
                                        job.take_list(entries, piece).await
                                    }
                                    Err(error) => Err(error),
                                };
                                match taken {
                                    Err(err) => set_files_err = Some(fs::explain(&err, fs::Task::Write)),
                                    Ok(()) => {
                                        changed_names = changed_names.or_else(|| job.take_changed_names());
                                        let here = job.take_names_changed_here();
                                        changed_names = match changed_names {
                                            Some(names) => Some(names.and(here)),
                                            None => here,
                                        };
                                        Self::show_totals(&self.handler, job);
                                    }
                                }
                            } else if let Some(job) = self.remove_jobs.get_mut(&fd.id) {
                                // The peer performs these deletions, so its names stay as sent.
                                job.files = entries;
                                self.handler
                                    .update_folder_files(fd.id, &job.files, fd.path, false, more);
                            } else {
                                self.handler
                                    .update_folder_files(fd.id, &entries, fd.path, false, more);
                            }
                            self.note_changed_names(fd.id, changed_names);
                            if let Some(err) = set_files_err {
                                log::warn!(
                                    "Rejected unsafe file list from remote peer for job {}: {}",
                                    fd.id,
                                    err
                                );
                                if !self.cancel_transfer_job(fd.id, peer).await {
                                    return false;
                                }
                                self.handle_job_status(fd.id, -1, Some(err));
                            }
                        }
                        Some(file_response::Union::Digest(digest)) => {
                            if self.file_confirmation_pending(digest.id) {
                                self.read_confirmations.cancel(digest.id);
                                self.write_confirmations.cancel(digest.id);
                                return self.record_file_flow_failure(
                                    ViewerFileWriteContext::control(Some(digest.id), digest.file_num, "receive file digest"),
                                    "file digest arrived during pending confirmation",
                                );
                            }
                            if digest.is_upload {
                                let host_tells = self.handler.lc.read().unwrap().takes_file_lists_in_pieces();
                                if let Some(job) = fs::get_job(digest.id, &mut self.read_jobs) {
                                    if let Some(file) = job.file(digest.file_num) {
                                        let read_path =
                                            get_string(&fs::TransferJob::join(job.path(), &file.name));
                                        let mut overwrite_strategy =
                                            job.default_overwrite_strategy();
                                        let mut offset = 0;
                                        if let Some(overwrite) = job.continues(&digest, host_tells) {
                                            overwrite_strategy = Some(overwrite);
                                        }
                                        // An older host does not know what a later part is, and would begin the file with it.
                                        if digest.is_identical && host_tells { offset = digest.transferred_size; }
                                        job.resume_offset = offset;
                                        if let Some(overwrite) = overwrite_strategy {
                                            if overwrite {
                                                return self.prepare_file_confirmation(digest.id, false, digest.file_num, offset);
                                            }
                                            let request = FileTransferSendConfirmRequest {
                                                id: digest.id,
                                                file_num: digest.file_num,
                                                union: Some(file_transfer_send_confirm_request::Union::Skip(true)),
                                                ..Default::default()
                                            };
                                            let confirmation = job.confirm(&request).await.map(|()| request);
                                            let req = match confirmation {
                                                Ok(req) => req,
                                                Err(error) => {
                                                    let _ = fs::remove_job(
                                                        digest.id,
                                                        &mut self.read_jobs,
                                                    );
                                                    return self.record_file_flow_failure(
                                                        ViewerFileWriteContext::control(
                                                            Some(digest.id),
                                                            digest.file_num,
                                                            "confirm peer download",
                                                        ),
                                                        error.to_string(),
                                                    );
                                                }
                                            };
                                            let msg = new_send_confirm(req);
                                            if !self.send_tracked_file_action(peer, &msg).await
                                            {
                                                return false;
                                            }
                                        } else {
                                            self.handler.override_file_confirm(
                                                digest.id,
                                                digest.file_num,
                                                read_path,
                                                true,
                                            );
                                        }
                                    }
                                }
                            } else {
                                return self.take_download_digest(digest, peer).await;
                            }
                        }
                        Some(file_response::Union::Ahead(FileTransferAhead { id, .. }))
                            | Some(file_response::Union::Bundle(FileTransferBundle { id, .. }))
                            if self.write_confirmations.contains(id) =>
                        {
                            self.write_confirmations.cancel(id);
                            return self.record_file_flow_failure(
                                ViewerFileWriteContext::control(Some(id), -1, "receive files ahead"),
                                "files arrived before confirmation completed",
                            );
                        }
                        Some(file_response::Union::Ahead(ahead)) => {
                            return self.take_files_ahead(ahead, peer).await;
                        }
                        Some(file_response::Union::Bundle(bundle)) => {
                            return self.take_bundle(bundle, peer).await;
                        }
                        Some(file_response::Union::Start(start)) => {
                            return self.begin_file_at(start, peer).await;
                        }
                        Some(file_response::Union::Block(block)) => {
                            if self.write_confirmations.contains(block.id) {
                                self.write_confirmations.cancel(block.id);
                                return self.record_file_flow_failure(
                                    ViewerFileWriteContext::control(Some(block.id), block.file_num, "receive file block"),
                                    "file block arrived before confirmation completed",
                                );
                            }
                            match write_viewer_file_block(&mut self.write_jobs, block).await {
                                Ok(ViewerFileBlockWrite::NoActiveJob) => {}
                                Ok(ViewerFileBlockWrite::Written { update_status }) => {
                                    if update_status {
                                        self.update_jobs_status();
                                    }
                                }
                                Err(failure) => {
                                    return self.fail_download(
                                        failure.id, failure.file_num, failure.error, peer).await;
                                }
                            }
                        }
                        Some(file_response::Union::Done(d))
                            if self.read_confirmations.contains(d.id)
                                || self.read_jobs.iter().any(|job| job.id() == d.id && !job.awaits_answer()) =>
                        {
                            // Only this computer knows when it has sent everything.
                            log::warn!("the host ended upload {} too early", d.id);
                        }
                        Some(file_response::Union::Done(d)) => {
                            let mut finished = Ok(());
                            if let Some(job) = fs::get_job(d.id, &mut self.write_jobs) {
                                finished = job.finish_files(d.file_num).await;
                                if finished.is_ok() && job.is_busy() {
                                    // The last files get their names. This message comes once more after that.
                                    let mut message = Message::new();
                                    message.mut_file_response().set_done(d.clone());
                                    self.files_in.put_back(d.id, message);
                                    return true;
                                }
                            }
                            self.transfers.ended(d.id);
                            self.note_disappeared(d.id);
                            if self.write_confirmations.contains(d.id) {
                                self.write_confirmations.cancel(d.id);
                                return self.record_file_flow_failure(
                                    ViewerFileWriteContext::control(Some(d.id), d.file_num, "finalize received file"),
                                    "file completion arrived before confirmation completed",
                                );
                            }
                            let err =
                                if let Some(mut job) = fs::remove_job(d.id, &mut self.write_jobs) {
                                    let finalized = match finished {
                                        Ok(()) => job.finalize_write(d.file_num).await,
                                        Err(error) => Err(error),
                                    };
                                    match finalized {
                                        Ok(()) => job.job_error(),
                                        Err(error) => {
                                            let mut error = fs::explain(&error, fs::Task::Write);
                                            if append_receive_cleanup_failure(&mut error, &mut job) {
                                                return self.record_file_flow_failure(
                                                    ViewerFileWriteContext::control(
                                                        Some(d.id),
                                                        d.file_num,
                                                        "finalize received file",
                                                    ),
                                                    error,
                                                );
                                            }
                                            Some(error)
                                        }
                                    }
                                } else if let Some(job) = fs::remove_job(d.id, &mut self.read_jobs) {
                                    job.earlier_failures().with(None)
                                } else if self.ended_jobs.contains(&d.id) {
                                    return true;
                                } else {
                                    // The host has finished an upload or a deletion.
                                    None
                                };
                            self.handle_job_status(d.id, d.file_num, err);
                        }
                        Some(file_response::Union::Error(FileTransferError {
                            folder: Some(folder),
                            error,
                            ..
                        })) => self.handler.folder_error(&folder, &bound_peer_notification_details(error)),
                        Some(file_response::Union::Error(FileTransferError { id, changed_names: protobuf::MessageField(Some(names)), .. })) => {
                            let is_known = self.transfers.contains(id) || self.file_confirmation_pending(id)
                                || self.read_jobs.iter().chain(&self.write_jobs).any(|job| job.id() == id);
                            if is_known { self.note_changed_names(id, ChangedNames::from_message(&names)); }
                        }
                        Some(file_response::Union::Error(mut e)) if e.transfer_continues => {
                            e.error = bound_peer_notification_details(e.error);
                            if self.write_confirmations.contains(e.id) {
                                self.write_confirmations.cancel(e.id);
                                return self.record_file_flow_failure(
                                    ViewerFileWriteContext::control(Some(e.id), e.file_num, "skip a file"),
                                    "a file was withdrawn before its confirmation completed",
                                );
                            }
                            if let Some(job) = fs::get_job(e.id, &mut self.write_jobs) {
                                if let Err(error) = job.skip_received_file(e.file_num, &e.error).await {
                                    return self.fail_download(e.id, e.file_num, error.to_string(), peer).await;
                                }
                            } else if let Some(job) = fs::get_job(e.id, &mut self.read_jobs) {
                                job.note_failure(e.file_num, &e.error);
                            } else if self.read_confirmations.contains(e.id) {
                                let failures = self.failures_to_note.entry(e.id).or_default();
                                if failures.len() < 100 { failures.push((e.file_num, e.error)); }
                            }
                        }
                        Some(file_response::Union::Error(e)) if self.ended_jobs.contains(&e.id) => {
                            log::debug!("transfer {} had ended before: {}", e.id, e.error);
                        }
                        Some(file_response::Union::Error(e)) => {
                            self.transfers.ended(e.id);
                            self.note_disappeared(e.id);
                            self.read_confirmations.cancel(e.id);
                            self.write_confirmations.cancel(e.id);
                            let mut error = bound_peer_notification_details(e.error);
                            if let Some(mut job) = fs::remove_job(e.id, &mut self.write_jobs) {
                                if append_receive_cleanup_failure(&mut error, &mut job) {
                                    return self.record_file_flow_failure(
                                        ViewerFileWriteContext::control(
                                            Some(e.id),
                                            e.file_num,
                                            "retire peer-failed receive job",
                                        ),
                                        error,
                                    );
                                }
                                self.ended_jobs.insert(e.id);
                            } else if let Some(job) = fs::remove_job(e.id, &mut self.read_jobs) {
                                error = job.earlier_failures().with(Some(error)).unwrap_or_default();
                                self.ended_jobs.insert(e.id);
                            }
                            self.handle_job_status(e.id, e.file_num, Some(error));
                        }
                        _ => {}
                    }
                }
                Some(message::Union::Misc(misc)) => match misc.union {
                    Some(misc::Union::AudioFormat(f)) => {
                        if client::native_opus_format_within_limit(f.sample_rate, f.channels) {
                            match self.audio_thread.admit_format(f) {
                                AudioFormatAdmission::Queued => {}
                                AudioFormatAdmission::Duplicate => {
                                    log::debug!(
                                        "dropping repeated peer Opus format before viewer decode"
                                    );
                                }
                                AudioFormatAdmission::Changed => {
                                    log::warn!(
                                        "dropping peer Opus format change after viewer audio setup"
                                    );
                                }
                                AudioFormatAdmission::Unsupported => {
                                    log::warn!("viewer audio mailbox refused an unsupported format");
                                }
                                AudioFormatAdmission::Closed => {
                                    log::warn!(
                                        "viewer audio decoder is closed; dropping peer audio format"
                                    );
                                }
                            }
                        } else {
                            log::warn!(
                                "dropping unsupported Opus format before audio queue: sample_rate={}, channels={}",
                                f.sample_rate,
                                f.channels
                            );
                        }
                    }
                    Some(misc::Union::ChatMessage(c)) => {
                        if let Some(text) = self.peer_text_gate.admit_chat(c.text) {
                            self.handler.new_message(text);
                        }
                    }
                    Some(misc::Union::PermissionInfo(p)) => {
                        log::info!("Change permission {:?} -> {}", p.permission, p.enabled);
                        // https://github.com/rustdesk/rustdesk/issues/3703#issuecomment-1474734754
                        match p.permission.enum_value() {
                            Ok(Permission::Keyboard) => {
                                *self.handler.server_keyboard_enabled.write().unwrap() = p.enabled;
                                #[cfg(any(
                                    target_os = "windows",
                                    feature = "unix-file-copy-paste"
                                ))]
                                if !p.enabled {
                                    self.retire_file_clipboard();
                                }
                                #[cfg(feature = "flutter")]
                                #[cfg(not(target_os = "ios"))]
                                crate::flutter::update_text_clipboard_required();
                                #[cfg(all(feature = "flutter", feature = "unix-file-copy-paste"))]
                                crate::flutter::update_file_clipboard_required();
                                self.handler.set_permission("keyboard", p.enabled);
                            }
                            Ok(Permission::Clipboard) => {
                                *self.handler.server_clipboard_enabled.write().unwrap() = p.enabled;
                                #[cfg(feature = "flutter")]
                                #[cfg(not(target_os = "ios"))]
                                crate::flutter::update_text_clipboard_required();
                                self.handler.set_permission("clipboard", p.enabled);
                            }
                            Ok(Permission::Audio) => {
                                self.handler.set_permission("audio", p.enabled);
                            }
                            Ok(Permission::File) => {
                                *self.handler.server_file_transfer_enabled.write().unwrap() =
                                    p.enabled;
                                #[cfg(any(
                                    target_os = "windows",
                                    feature = "unix-file-copy-paste"
                                ))]
                                if !p.enabled {
                                    self.retire_file_clipboard();
                                }
                                if !p.enabled && self.handler.is_file_transfer() {
                                    return true;
                                }
                                #[cfg(all(feature = "flutter", feature = "unix-file-copy-paste"))]
                                crate::flutter::update_file_clipboard_required();
                                self.handler.set_permission("file", p.enabled);
                                #[cfg(feature = "unix-file-copy-paste")]
                                if !p.enabled {
                                    try_empty_clipboard_files(
                                        ClipboardSide::Client,
                                        self.client_conn_id,
                                    );
                                }
                            }
                            Ok(Permission::Restart) => {
                                self.handler.set_permission("restart", p.enabled);
                            }
                            Ok(Permission::Recording) => {
                                self.handler.lc.write().unwrap().record_permission = p.enabled;
                                if !self.update_record_state(peer).await {
                                    return false;
                                }
                                self.handler.set_permission("recording", p.enabled);
                            }
                            Ok(Permission::BlockInput) => {
                                self.handler.set_permission("block_input", p.enabled);
                            }
                            Ok(Permission::PrivacyMode) => {
                                self.handler.set_permission("privacy_mode", p.enabled);
                            }
                            _ => {}
                        }
                    }
                    Some(misc::Union::SwitchDisplay(s)) => {
                        let s = bound_switch_display(s);
                        self.handler.handle_peer_switch_display(&s);
                        if !self.admit_decoder_reset(s.display as usize) {
                            return false;
                        }

                        let mut scale = 1.0;
                        if let Some(pi) = &self.handler.lc.read().unwrap().peer_info {
                            if let Some(d) = pi.displays.get(s.display as usize) {
                                scale = d.scale;
                            }
                        }

                        if s.width > 0 && s.height > 0 {
                            self.handler.set_display(
                                s.x,
                                s.y,
                                s.width,
                                s.height,
                                s.cursor_embedded,
                                scale,
                            );
                        }
                    }
                    Some(misc::Union::CloseReason(c)) => {
                        self.sent_close_reason = true; // The controlled end will close, no need to send close reason
                        let c = crate::peer_text::bound_peer_close_reason(c);
                        self.handler.connection_error(&c, client::host_reason_passes(&c));
                        return false;
                    }
                    Some(misc::Union::BackNotification(notification)) => {
                        if !self.handle_back_notification(notification).await {
                            return false;
                        }
                    }
                    Some(misc::Union::Uac(uac)) => {
                        let keyboard = self.handler.server_keyboard_enabled.read().unwrap().clone();
                        #[cfg(feature = "flutter")]
                        {
                            if uac && keyboard {
                                self.peer_notification_msgbox(
                                    "on-uac",
                                    "Prompt",
                                    "Please wait for confirmation of UAC...",
                                    "",
                                );
                            } else {
                                self.handler.cancel_msgbox("on-uac");
                                self.handler.cancel_msgbox("wait-uac");
                                self.handler.cancel_msgbox("elevation-error");
                            }
                        }
                        #[cfg(not(feature = "flutter"))]
                        {
                            let msgtype = "custom-uac-nocancel";
                            let title = "Prompt";
                            let text = "Please wait for confirmation of UAC...";
                            let link = "";
                            if uac && keyboard {
                                self.peer_notification_msgbox(msgtype, title, text, link);
                            } else {
                                self.handler.cancel_msgbox(&format!(
                                    "{}-{}-{}-{}",
                                    msgtype, title, text, link,
                                ));
                            }
                        }
                    }
                    Some(misc::Union::ForegroundWindowElevated(elevated)) => {
                        let keyboard = self.handler.server_keyboard_enabled.read().unwrap().clone();
                        #[cfg(feature = "flutter")]
                        {
                            if elevated && keyboard {
                                self.peer_notification_msgbox(
                                    "on-foreground-elevated",
                                    "Prompt",
                                    "elevated_foreground_window_tip",
                                    "",
                                );
                            } else {
                                self.handler.cancel_msgbox("on-foreground-elevated");
                                self.handler.cancel_msgbox("wait-uac");
                                self.handler.cancel_msgbox("elevation-error");
                            }
                        }
                        #[cfg(not(feature = "flutter"))]
                        {
                            let msgtype = "custom-elevated-foreground-nocancel";
                            let title = "Prompt";
                            let text = "elevated_foreground_window_tip";
                            let link = "";
                            if elevated && keyboard {
                                self.peer_notification_msgbox(msgtype, title, text, link);
                            } else {
                                self.handler.cancel_msgbox(&format!(
                                    "{}-{}-{}-{}",
                                    msgtype, title, text, link,
                                ));
                            }
                        }
                    }
                    // R-X9 (slices 2-4): the `PortableServiceRunning` Misc variant (proto
                    // field 20) is excised with the portable run-mode — the host never sends
                    // it; the viewer-side status handler is removed too.
                    Some(misc::Union::SupportedEncoding(e)) => {
                        log::info!(
                            "update supported encoding: {}",
                            crate::peer_text::supported_encoding_for_log(&e)
                        );
                        self.handler.lc.write().unwrap().supported_encoding = e;
                    }
                    Some(misc::Union::FollowCurrentDisplay(d_idx)) => {
                        self.handler.set_current_display(d_idx);
                    }
                    // Once for each connection, because it can write a file.
                    Some(misc::Union::NetworkCards(cards)) if !self.has_named_cards => {
                        self.has_named_cards = true;
                        self.handler.lc.write().unwrap().remember_network_cards(&cards);
                    }
                    _ => {}
                },
                Some(message::Union::TestDelay(t)) => {
                    // What arrives before that may be from before the outage, also a question of the host.
                    if !self.catches_up && self.silence.is_back() {
                        self.handler.show_silence(None);
                    }
                    self.handler.handle_test_delay(t, peer).await;
                }
                Some(message::Union::AudioFrame(frame)) => {
                    if !self.handler.lc.read().unwrap().disable_audio.v {
                        if client::native_opus_packet_within_limit(frame.data.len()) {
                            match self.audio_thread.admit_frame(frame) {
                                AudioFrameAdmission::Queued => {}
                                AudioFrameAdmission::ReplacedOldest => {
                                    log::debug!(
                                        "viewer audio mailbox retired its oldest queued frame"
                                    );
                                }
                                AudioFrameAdmission::AwaitingFormat => {
                                    log::debug!(
                                        "dropping peer audio frame before viewer format admission"
                                    );
                                }
                                AudioFrameAdmission::Oversized => {
                                    log::warn!("viewer audio mailbox refused an oversized packet");
                                }
                                AudioFrameAdmission::Closed => {
                                    log::debug!(
                                        "viewer audio decoder is closed; dropping peer audio frame"
                                    );
                                }
                                AudioFrameAdmission::ResourceUnavailable => {
                                    log::error!("viewer audio mailbox could not reserve frame storage; admission closed");
                                }
                            }
                        } else {
                            log::warn!(
                                "dropping oversized Opus packet before audio queue: {} > {}",
                                frame.data.len(),
                                client::MAX_NATIVE_OPUS_PACKET_BYTES
                            );
                        }
                    }
                }
                Some(message::Union::FileAction(action)) => match action.union {
                    Some(file_action::Union::AheadAnswers(answers)) => {
                        let id = answers.id;
                        if self.file_confirmation_pending(id) {
                            self.read_confirmations.cancel(id);
                            self.write_confirmations.cancel(id);
                            return self.record_file_flow_failure(
                                ViewerFileWriteContext::control(Some(id), -1, "take answers for announced files"),
                                "file confirmation is already pending",
                            );
                        }
                        let Some(job) = fs::get_job(id, &mut self.read_jobs) else { return true };
                        if let Err(error) = job.take_answers_ahead(&answers) {
                            let file_num = job.file_num();
                            if !self.cancel_transfer_job(id, peer).await { return false; }
                            self.handle_job_status(id, file_num, Some(error.to_string()));
                        }
                    }
                    Some(file_action::Union::SendConfirm(c)) => {
                        if self.file_confirmation_pending(c.id) {
                            self.read_confirmations.cancel(c.id);
                            self.write_confirmations.cancel(c.id);
                            return self.record_file_flow_failure(
                                ViewerFileWriteContext::control(Some(c.id), c.file_num, "apply peer file confirmation"),
                                "file confirmation is already pending",
                            );
                        }
                        if self.read_jobs.iter().any(|job| job.id() == c.id) {
                            let (id, file_num) = (c.id, c.file_num);
                            if let Err(error) = self.read_confirmations.start(&mut self.read_jobs, c) {
                                return self.record_file_flow_failure(
                                    ViewerFileWriteContext::control(
                                        Some(id),
                                        file_num,
                                        "apply peer file confirmation",
                                    ),
                                    error.to_string(),
                                );
                            }
                        }
                    }
                    _ => {}
                },
                Some(message::Union::ClipboardNews(news)) => {
                    let text = match news.kind.enum_value() {
                        Ok(clipboard_news::Kind::PasteWaits) => format!(
                            "Pasting as soon as the copy has arrived.{} Esc cancels.",
                            self.clip_progress().unwrap_or_default()
                        ),
                        Ok(clipboard_news::Kind::PasteDropped) => {
                            "The copy did not arrive, so nothing was pasted.".to_owned()
                        }
                        _ => return true,
                    };
                    if self.peer_text_gate.admit_notification() {
                        self.handler.toast(&text);
                    }
                }
                Some(message::Union::MessageBox(msgbox)) => {
                    // Not one of a dialog's few places: it is a line on the display, and each has one.
                    if msgbox.title == client::NO_PICTURE {
                        let display = usize::try_from(msgbox.display).ok().and_then(|display| display.checked_sub(1));
                        let display = display.filter(|display| self.peer_info.video_display_announced(*display));
                        let now = std::time::Instant::now();
                        let reason = crate::peer_text::bound_peer_notification_details(msgbox.text);
                        self.no_picture_because.insert(display, (reason, now));
                        self.tell_missing_pictures(now);
                        return true;
                    }
                    let Some(msgbox) = self.peer_text_gate.admit_message_box(msgbox) else {
                        return true;
                    };
                    let mut link = msgbox.link;
                    if let Some(v) = config::HELPER_URL.get(&link as &str) {
                        link = v.to_string();
                    } else {
                        log::warn!(
                            "Message box ignore link {} for security",
                            hbb_common::log_field(&link)
                        );
                        link = "".to_string();
                    }
                    self.handler
                        .msgbox(&msgbox.msgtype, &msgbox.title, &msgbox.text, &link);
                }
                Some(message::Union::VoiceCallRequest(request)) => {
                    if request.is_connect {
                        // TODO: maybe we will do a voice call from the peer in the future.
                    } else {
                        log::debug!("The remote has requested to close the voice call");
                        if self.voice_call_audio.is_some()
                            || self.voice_call_request_timestamp.is_some()
                        {
                            self.stop_voice_call().await;
                            self.handler.on_voice_call_closed("");
                        }
                    }
                }
                Some(message::Union::VoiceCallResponse(response)) => {
                    if let Some(ts) = self.voice_call_request_timestamp {
                        if response.req_timestamp != ts.get() {
                            log::debug!("Ignored voice-call response for a different request");
                        } else {
                            self.voice_call_request_timestamp = None;
                            if response.accepted {
                                // The peer accepted the voice call.
                                self.stop_voice_call().await;
                                self.voice_call_audio = self.start_voice_call();
                                if self.voice_call_audio.is_some() {
                                    self.handler.on_voice_call_started();
                                } else {
                                    self.handler
                                        .on_voice_call_closed("Failed to start voice call audio");
                                    let msg = new_voice_call_close();
                                    allow_err!(peer.send(&msg).await);
                                }
                            } else {
                                // The peer refused the voice call.
                                self.handler.on_voice_call_closed("");
                            }
                        }
                    }
                }
                Some(message::Union::PeerInfo(pi)) => {
                    let pi = bound_peer_info(pi);
                    let previous_count = self.peer_info.display_count;
                    self.set_peer_info(&pi);
                    // Refresh requests are checked against this inventory, and the UI reacts to
                    // the list with such requests, so replace it before announcing the list.
                    if let Some(known) = self.handler.lc.write().unwrap().peer_info.as_mut() {
                        known.displays = pi.displays.clone();
                    }
                    // The decoders of removed displays stay. A host can change its list faster
                    // than decoders finish, and one decoder per display index bounds them.
                    // A decoder could not request a frame while its display was removed, and the
                    // view may not select the display again, so ask once when it returns. That
                    // includes display zero, although its video is accepted without a list.
                    for display in previous_count..self.peer_info.display_count {
                        if !self.video_threads.contains_key(&display) {
                            continue;
                        }
                        if let Err(err) = self.handler.refresh_video(display as _) {
                            log::error!(
                                "failed to request video for returned display {display}: {err}"
                            );
                            return false;
                        }
                    }
                    self.handler.set_displays(&pi.displays);
                    self.handler.set_platform_additions(&pi.platform_additions);
                }
                Some(message::Union::ScreenshotResponse(response)) => {
                    match crate::peer_text::admit_peer_screenshot_response(response) {
                        Ok(response) => {
                            let request_id = response.sid;
                            let Some(sid) = self.pending_screenshot_requests.complete(&request_id)
                            else {
                                log::warn!("dropping unrequested or stale screenshot response");
                                return true;
                            };
                            let data = response.data;
                            let msg = response.msg;
                            let data = (!data.is_empty()).then_some(data);
                            self.handler
                                .handle_screenshot_resp(sid, request_id, data, msg);
                        }
                        Err((request_id, msg)) => {
                            if let Some(sid) =
                                self.pending_screenshot_requests.complete(&request_id)
                            {
                                self.handler
                                    .handle_screenshot_resp(sid, request_id, None, msg);
                            } else {
                                log::warn!(
                                    "dropping oversized screenshot response for unrequested or stale sid"
                                );
                            }
                        }
                    }
                }
                Some(message::Union::TerminalResponse(response)) => {
                    if !self.terminal_response_allowed() {
                        log::warn!(
                            "dropping TerminalResponse while terminal is disabled or not the active session type"
                        );
                        return true;
                    }
                    use hbb_common::message_proto::terminal_response::Union;
                    if let Some(Union::Opened(opened)) = &response.union {
                        if opened.success && !opened.service_id.is_empty() {
                            let mut lc = self.handler.lc.write().unwrap();
                            let key = lc.get_key_terminal_service_id().to_owned();
                            // R-S15 / Appendix C #19: the peer-supplied service_id is persisted to the
                            // on-disk PeerConfig (via save_config) — bound it (strip control chars +
                            // clamp to 256) so a keyed-but-hostile host can't write an arbitrary blob,
                            // the same treatment the impl_key and PeerInfo strings already get.
                            lc.set_option(
                                key,
                                hbb_common::config::bound_peer_config_string(&opened.service_id),
                            );
                        }
                    }
                    let opened = match &response.union {
                        Some(Union::Opened(opened)) if opened.success => Some(opened.terminal_id),
                        _ => None,
                    };
                    let cost = self.handler.handle_terminal_response(response);
                    self.handler.terminal_output.hand_over(cost);
                    if let Some(terminal_id) = opened.filter(|_| self.peer_info.ends_its_own_update) {
                        let cost = self.handler.handle_terminal_response(update_hint(terminal_id));
                        self.handler.terminal_output.hand_over(cost);
                    }
                }
                _ => {}
            }
        }
        true
    }

    fn set_peer_info(&mut self, pi: &PeerInfo) {
        self.peer_info.platform = pi.platform.clone();
        self.peer_info.ends_its_own_update = ends_its_own_update(pi);
        self.peer_info.display_count = pi.displays.len().min(MAX_PEER_VIDEO_DISPLAYS);
        self.peer_info.announced_displays = self
            .peer_info
            .announced_displays
            .max(self.peer_info.display_count);

        // Check features field for terminal support
        if let Some(features) = pi.features.as_ref() {
            self.peer_info.support_terminal = features.terminal;
        }

        self.peer_info.is_installed = false;
        self.peer_info.idd_impl.clear();
        self.peer_info.support_view_camera = false;
        if !pi.platform_additions.is_empty() {
            match serde_json::from_str::<HashMap<String, serde_json::Value>>(&pi.platform_additions)
            {
                Ok(platform_additions) => {
                    self.peer_info.is_installed = platform_additions
                        .get("is_installed")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    self.peer_info.idd_impl = platform_additions
                        .get("idd_impl")
                        .and_then(|v| v.as_str())
                        .unwrap_or_default()
                        .to_string();
                    self.peer_info.support_view_camera = platform_additions
                        .get("support_view_camera")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                }
                Err(err) => {
                    log::warn!("dropping unparsable sanitized peer platform_additions: {err}");
                }
            }
        }
    }

    fn peer_notification_msgbox(&mut self, msgtype: &str, title: &str, text: &str, link: &str) {
        if self.peer_text_gate.admit_notification() {
            self.handler.msgbox(msgtype, title, text, link);
        }
    }

    async fn handle_back_notification(&mut self, mut notification: BackNotification) -> bool {
        notification.details =
            bound_peer_notification_details(notification.details);
        match notification.union {
            Some(back_notification::Union::BlockInputState(state)) => {
                self.handle_back_msg_block_input(
                    state.enum_value_or(back_notification::BlockInputState::BlkStateUnknown),
                    notification.details,
                )
                .await;
            }
            Some(back_notification::Union::PrivacyModeState(state)) => {
                if !self
                    .handle_back_msg_privacy_mode(
                        state.enum_value_or(back_notification::PrivacyModeState::PrvStateUnknown),
                        notification.details,
                        notification.impl_key,
                    )
                    .await
                {
                    return false;
                }
            }
            _ => {}
        }
        true
    }

    #[inline(always)]
    fn update_block_input_state(&mut self, on: bool) {
        self.handler.update_block_input_state(on);
    }

    async fn handle_back_msg_block_input(
        &mut self,
        state: back_notification::BlockInputState,
        details: String,
    ) {
        match state {
            back_notification::BlockInputState::BlkOnSucceeded => {
                self.update_block_input_state(true);
            }
            back_notification::BlockInputState::BlkOnFailed => {
                self.peer_notification_msgbox(
                    "custom-error",
                    "Block user input",
                    if details.is_empty() {
                        "Failed"
                    } else {
                        &details
                    },
                    "",
                );
                self.update_block_input_state(false);
            }
            back_notification::BlockInputState::BlkOffSucceeded => {
                self.update_block_input_state(false);
            }
            back_notification::BlockInputState::BlkOffFailed => {
                self.peer_notification_msgbox(
                    "custom-error",
                    "Unblock user input",
                    if details.is_empty() {
                        "Failed"
                    } else {
                        &details
                    },
                    "",
                );
            }
            _ => {}
        }
    }

    /// Privacy mode is off and the switch must say so, but the saved choice stays. If the host ended it
    /// by itself, a reconnect must not ask for it again.
    fn show_privacy_mode_off(&self, is_ended_by_host: bool) {
        {
            let mut lc = self.handler.lc.write().unwrap();
            lc.is_privacy_mode_on = false;
            lc.privacy_mode_ended_by_host |= is_ended_by_host;
        }
        self.handler.update_privacy_mode();
    }

    #[inline(always)]
    fn update_privacy_mode(&mut self, impl_key: String, on: bool) {
        {
            let mut lc = self.handler.lc.write().unwrap();
            lc.is_privacy_mode_on = on;
            lc.privacy_mode_ended_by_host = false;
        }
        let mut saved_impl_key = None;
        if on {
            // For compatibility, version < 1.2.4, the default value is 'privacy_mode_impl_mag'.
            let impl_key = if impl_key.is_empty() {
                "privacy_mode_impl_mag".to_string()
            } else {
                // R-S15: bound the peer-supplied impl_key before it reaches the on-disk PeerConfig.
                hbb_common::config::bound_peer_config_string(&impl_key)
            };
            // R-S15 / Appendix C #19: REJECT a peer-supplied impl_key that is not in the compile-time
            // set of names — a keyed-but-hostile host must not persist an arbitrary
            // privacy-mode-impl-key to our PeerConfig (the bound above is belt-and-suspenders). The set
            // is the same on every viewer: without the name, the switch would show "off".
            if crate::privacy_mode::is_impl_of_any_host(&impl_key) {
                saved_impl_key = Some(impl_key);
            }
        }
        let saved = self.handler.lc.write().unwrap().update_config(|config| {
            config.privacy_mode.v = on;
            if let Some(impl_key) = &saved_impl_key {
                config
                    .options
                    .insert("privacy-mode-impl-key".to_string(), impl_key.clone());
            }
        });
        if let Err(err) = saved {
            log::error!("The privacy mode setting of this host was not saved: {err}");
        }

        self.handler.update_privacy_mode();
    }

    fn persist_privacy_mode_response_if_admitted(
        &mut self,
        admission: PrivacyModeResponseAdmission,
        impl_key: String,
        on: bool,
    ) {
        if admission == PrivacyModeResponseAdmission::Persist(on) {
            self.update_privacy_mode(impl_key, on);
        }
    }

    async fn handle_back_msg_privacy_mode(
        &mut self,
        state: back_notification::PrivacyModeState,
        details: String,
        impl_key: String,
    ) -> bool {
        let admission = self.privacy_mode_response_admission(state, &impl_key);
        if admission.shows_off_without_saving(state) {
            self.show_privacy_mode_off(admission == PrivacyModeResponseAdmission::Ignore);
        }
        match state {
            back_notification::PrivacyModeState::PrvOnByOther => {
                self.peer_notification_msgbox(
                    "error",
                    "Connecting...",
                    "Someone turns on privacy mode, exit",
                    "",
                );
                return false;
            }
            back_notification::PrivacyModeState::PrvNotSupported => {
                self.peer_notification_msgbox("custom-error", "Privacy mode", "Unsupported", "");
                self.persist_privacy_mode_response_if_admitted(admission, impl_key, false);
            }
            back_notification::PrivacyModeState::PrvOnSucceeded => {
                self.peer_notification_msgbox(
                    "custom-nocancel",
                    "Privacy mode",
                    "Enter privacy mode",
                    "",
                );
                self.persist_privacy_mode_response_if_admitted(admission, impl_key, true);
            }
            back_notification::PrivacyModeState::PrvOnFailedDenied => {
                self.peer_notification_msgbox("custom-error", "Privacy mode", "Peer denied", "");
                self.persist_privacy_mode_response_if_admitted(admission, impl_key, false);
            }
            back_notification::PrivacyModeState::PrvOnFailedPlugin => {
                self.peer_notification_msgbox(
                    "custom-error",
                    "Privacy mode",
                    "Please install plugins",
                    "",
                );
                self.persist_privacy_mode_response_if_admitted(admission, impl_key, false);
            }
            back_notification::PrivacyModeState::PrvOnFailed => {
                self.peer_notification_msgbox(
                    "custom-error",
                    "Privacy mode",
                    if details.is_empty() {
                        "Failed"
                    } else {
                        &details
                    },
                    "",
                );
                self.persist_privacy_mode_response_if_admitted(admission, impl_key, false);
            }
            back_notification::PrivacyModeState::PrvOffSucceeded => {
                self.peer_notification_msgbox(
                    "custom-nocancel",
                    "Privacy mode",
                    "Exit privacy mode",
                    "",
                );
                self.persist_privacy_mode_response_if_admitted(admission, impl_key, false);
            }
            back_notification::PrivacyModeState::PrvOffByPeer => {
                self.peer_notification_msgbox("custom-error", "Privacy mode", "Peer exit", "");
                self.persist_privacy_mode_response_if_admitted(admission, impl_key, false);
            }
            back_notification::PrivacyModeState::PrvOffFailed => {
                self.peer_notification_msgbox(
                    "custom-error",
                    "Privacy mode",
                    if details.is_empty() {
                        "Failed to turn off"
                    } else {
                        &details
                    },
                    "",
                );
            }
            back_notification::PrivacyModeState::PrvOffUnknown => {
                self.peer_notification_msgbox(
                    "custom-error",
                    "Privacy mode",
                    if details.is_empty() {
                        "Turned off"
                    } else {
                        &details
                    },
                    "",
                );
                // log::error!("Privacy mode is turned off with unknown reason");
                self.persist_privacy_mode_response_if_admitted(admission, impl_key, false);
            }
            _ => {}
        }
        true
    }

    #[cfg(all(target_os = "windows", not(feature = "flutter")))]
    fn check_clipboard_file_context(&self) {
        let enabled = *self.handler.server_file_transfer_enabled.read().unwrap()
            && self.handler.lc.read().unwrap().enable_file_copy_paste.v;
        ContextSend::enable(enabled);
    }

    /// iOS lets only the app itself set the clipboard. It takes text.
    #[cfg(target_os = "ios")]
    fn set_ios_clipboard(&self, clips: &[Clipboard]) {
        let text = clips
            .iter()
            .find(|clip| clip.format.enum_value() == Ok(ClipboardFormat::Text));
        let Some(text) = text else { return };
        match crate::clipboard::limits::clipboard_content_for_native(text) {
            Ok(text) => match String::from_utf8(text) {
                Ok(text) => self.handler.clipboard(text),
                Err(_) => log::warn!("ignoring a peer's clip that is no text"),
            },
            Err(error) => log::warn!("ignoring a peer's clip: {error}"),
        }
    }

    #[cfg(any(target_os = "windows", feature = "unix-file-copy-paste"))]
    async fn handle_cliprdr_msg(
        &mut self,
        clip: hbb_common::message_proto::Cliprdr,
        peer: &mut Stream,
    ) {
        log::debug!("handling cliprdr msg from server peer");
        let clip = match crate::clipboard_file::msg_2_clip(clip) {
            Ok(clip) => clip,
            Err(refusal) => {
                log::warn!("a clipboard message of the host is not handled");
                if let Some(refusal) = refusal.filter(|_| self.handler.is_default()) {
                    allow_err!(peer.send(&refusal).await);
                }
                return;
            }
        };

        // Every message is subject to the live session: the kinds that answer or read are as
        // powerful as the ones that begin an exchange.
        if !self.is_connected || !self.file_clipboard_open() {
            log::debug!("The file clipboard is closed; refusing a peer clipboard message");
            // An answer still spends its request, or it would later be expected of another one. The
            // paste that asked is stopped first, because the option message may not be handled yet.
            if matches!(
                clip,
                clipboard::ClipboardFile::FormatDataResponse { .. }
                    | clipboard::ClipboardFile::FileContentsResponse { .. }
            ) {
                self.retire_file_clipboard();
                let _ = clipboard::admit_peer_message(self.client_conn_id, &clip);
            }
            if self.handler.is_default() {
                if let Some(refusal) = crate::clipboard_file::refusal_msg(&clip) {
                    allow_err!(peer.send(&refusal).await);
                }
            }
            return;
        }
        #[cfg(feature = "flutter")]
        if matches!(clip, clipboard::ClipboardFile::FormatList { .. })
            && clipboard::current_cliprdr_viewer_id(&crate::flutter::get_cur_peer_id())
                != Some(self.client_conn_id)
        {
            return;
        }

        if matches!(clip, clipboard::ClipboardFile::FormatList { .. }) {
            crate::clipboard::files_were_copied();
        }

        #[cfg(any(
            target_os = "windows",
            all(target_os = "macos", feature = "unix-file-copy-paste")
        ))]
        if let Err(e) = ContextSend::make_sure_enabled() {
            log::error!("failed to restart clipboard context: {}", e);
        };
        #[cfg(target_os = "windows")]
        {
            let _ = ContextSend::proc(|context| -> ResultType<()> {
                context
                    .server_clip_file(self.client_conn_id, clip)
                    .map_err(|e| e.into())
            });
        }
        #[cfg(feature = "unix-file-copy-paste")]
        {
            let mut out_msgs = vec![];

            #[cfg(target_os = "macos")]
            if clipboard::platform::unix::macos::should_handle_msg(&clip) {
                if let Err(e) = ContextSend::proc(|context| -> ResultType<()> {
                    context
                        .server_clip_file(self.client_conn_id, clip)
                        .map_err(|e| e.into())
                }) {
                    log::error!("failed to handle cliprdr msg: {}", e);
                }
            } else {
                out_msgs = unix_file_clip::serve_clip_messages(
                    ClipboardSide::Client,
                    clip,
                    self.client_conn_id,
                );
            }

            #[cfg(not(target_os = "macos"))]
            {
                out_msgs = unix_file_clip::serve_clip_messages(
                    ClipboardSide::Client,
                    clip,
                    self.client_conn_id,
                );
            }

            for msg in out_msgs.into_iter() {
                allow_err!(self.send_clip(msg, peer).await);
            }
        }
    }

    /// Whether a frame of this display may belong to the connection. A frame can arrive after the
    /// list that removed its display, so every display announced so far counts.
    fn accept_peer_video_display(&self, display: usize) -> bool {
        if !self.peer_info.video_display_announced(display) {
            log::warn!(
                "refusing peer video frame for display {} that was never announced (allowed displays: {})",
                display,
                self.peer_info.allowed_video_displays()
            );
            return false;
        }
        if !self.video_threads.contains_key(&display)
            && self.video_threads.len() >= MAX_PEER_VIDEO_DISPLAYS
        {
            log::warn!(
                "dropping peer video frame for display {}; decoder thread cap {} reached",
                display,
                MAX_PEER_VIDEO_DISPLAYS
            );
            return false;
        }
        true
    }

    fn admit_decoder_reset(&self, display: usize) -> bool {
        let Some(thread) = self.video_threads.get(&display) else {
            return true;
        };
        match thread.media_thread.admit_control(VideoControl::Reset) {
            VideoControlAdmission::Accepted => true,
            VideoControlAdmission::RefreshRequired => {
                if let Err(err) = self.handler.request_key_frame(display) {
                    log::error!(
                        "failed to admit post-reset video refresh for display {display}: {err}"
                    );
                    false
                } else {
                    true
                }
            }
            VideoControlAdmission::Closed => {
                log::error!(
                    "video decoder mailbox closed while admitting reset for display {display}"
                );
                false
            }
        }
    }

    /// Decode these displays from now on, and free what the decoders of the others hold. Coming back to a display
    /// takes no longer for that, because the refresh that goes with a selection starts its decoder anew anyway.
    fn want_displays(&mut self, displays: &[i32]) {
        self.wanted_displays = displays
            .iter()
            .filter_map(|display| usize::try_from(*display).ok())
            .collect();
        if let Some(recording) = &self.recording {
            recording.show(self.wanted_displays.iter().copied());
        }
        for (display, thread) in &self.video_threads {
            if !self.wanted_displays.contains(display) {
                // False means that the decoder has ended, so there is nothing to free.
                thread.media_thread.release();
            }
        }
    }

    /// Asks for a picture of each display that had no memory, as soon as so much is free as it needs. Each try costs the other
    /// viewers a key frame, so the next one waits longer if this one fails as well.
    fn show_what_fits_again(&mut self, now: std::time::Instant) {
        const FIRST_PAUSE: Duration = Duration::from_secs(2);
        const LONGEST_PAUSE: Duration = Duration::from_secs(60);
        if self.video_threads.values().any(|video| video.picture.needs.load(Ordering::Relaxed) > 0) {
            // What was freed since then may still be kept for this program, and would not count as free. Most of it is freed in the
            // first seconds.
            if self.lacks_memory_for < 10 || self.lacks_memory_for % 10 == 0 {
                hbb_common::give_back::give_back_to_the_system();
            }
            self.lacks_memory_for += 1;
        } else {
            self.lacks_memory_for = 0;
        }
        let taken = scrap::picture_memory::taken();
        for (display, video) in self.video_threads.iter_mut() {
            let needs = video.picture.needs.load(Ordering::Relaxed);
            if needs == 0 {
                video.next_try = None;
                continue;
            }
            // Other pictures have given something back since the last try, so it says nothing any more.
            let last_try = video.next_try.take().filter(|last| taken >= last.taken);
            let (at, pause) = last_try.as_ref().map_or((now, FIRST_PAUSE), |last| (last.next, last.pause));
            if now < at || scrap::picture_memory::room() < needs {
                video.next_try = last_try;
                continue;
            }
            video.next_try = Some(FailedTry { next: now + pause, pause: (pause * 2).min(LONGEST_PAUSE), taken });
            if let Err(err) = self.handler.request_key_frame(*display) {
                log::error!("failed to ask for display {display} again: {err}");
            }
            // The next one looks at what this one leaves.
            break;
        }
    }

    /// The host lets no more frames wait here than the decoders take in a round trip. For that it has to know how far they
    /// are. If a decoder takes each frame at once, the receipts have said so already, and this sends nothing.
    async fn tell_what_decoders_took(&mut self, peer: &mut Stream) -> bool {
        if self.video_receipts != Some(VideoReceipts::Exact) {
            return true;
        }
        let tracker = &mut self.video_frame_receipt_tracker;
        let displays: Vec<_> = tracker.last_generation.keys().copied().collect();
        for display in displays {
            let oldest = self.video_threads.get(&display).and_then(|video| video.media_thread.oldest_waiting());
            let told = tracker.told.get(&display).copied().unwrap_or(0);
            let taken = tracker.taken(display, oldest);
            if taken == told {
                continue;
            }
            let mut message = Message::new();
            message.set_video_frame_receipt(VideoFrameReceipt { display: display as _, taken, ..Default::default() });
            if let Err(err) = peer.send(&message).await {
                log::warn!("The host does not learn what the decoder has taken: {err}");
                self.handler.on_error("Failed to acknowledge remote video frame");
                return false;
            }
        }
        true
    }

    /// A picture that stands still looks alive, and its user would type into it. So a display that is watched and gets no new one
    /// says that on itself, with the reason, if there is one: from this computer or from the host. A screen that rests has its last
    /// picture, and that is fresh.
    fn tell_missing_pictures(&mut self, now: std::time::Instant) {
        const SOON: Duration = Duration::from_secs(3);
        const GENERAL: &str = "There is no new picture at the moment. What you see here may be old.";
        // A lost request would leave a screen that rests covered for good. Each one costs the other viewers a key frame, and with an
        // older host a new capture.
        const FIRST_PAUSE: Duration = Duration::from_secs(5);
        const LONGEST_PAUSE: Duration = Duration::from_secs(60);
        if !self.is_connected || self.silence.is_away() || !(self.handler.is_default() || self.handler.is_view_camera()) {
            // The window says that the other computer does not answer.
            return;
        }
        let last_shown = |display: &usize| self.video_threads.get(display).and_then(|video| *video.picture.last_shown.lock().unwrap());
        let last_of_all = self.video_threads.keys().filter_map(last_shown).max();
        self.has_shown_pictures |= last_of_all.is_some();
        // A picture that came later is the better answer.
        self.no_picture_because.retain(|display, (_, since)| {
            display.as_ref().map_or(last_of_all, last_shown).map_or(true, |shown| shown < *since)
        });
        // Each one that lacks a picture, with the reason.
        let missing: HashMap<usize, Option<String>> = self.wanted_displays.iter().filter_map(|display| {
            let video = self.video_threads.get(display);
            let is_fresh = video.map_or(false, |video| {
                video.picture.is_fresh.load(Ordering::Relaxed)
                    && !video.media_thread.awaits_key_frame()
                    && video.media_thread.stuck_for(now) < SOON
            });
            let own = video.and_then(|video| video.picture.reason.lock().unwrap().clone());
            let of_host = || self.no_picture_because.get(&Some(*display)).or_else(|| self.no_picture_because.get(&None));
            let reason = own.or_else(|| of_host().map(|(reason, _)| reason.clone()));
            (!is_fresh || reason.is_some()).then(|| (*display, reason))
        }).collect();
        let window = &self.handler.ui_handler;
        for (display, reason) in &missing {
            let missing = self.missing_pictures.entry(*display).or_insert(MissingPicture { asks: now + SOON, pause: FIRST_PAUSE, is_late: false, asked: 0 });
            missing.is_late |= now >= missing.asks;
            // Until the first one the window waits for it with a dialog.
            if reason.is_some() || missing.is_late && self.has_shown_pictures {
                window.picture_note(*display, Some(reason.as_deref().unwrap_or(GENERAL)));
            }
            // Another picture would not help. Without memory here `show_what_fits_again` asks when there is some.
            let is_ours = self.video_threads.get(display).map_or(false, |video| {
                video.picture.reason.lock().unwrap().is_some() || video.media_thread.stuck_for(now) >= SOON
            });
            if now >= missing.asks && self.has_shown_pictures && !is_ours {
                missing.asks = now + missing.pause;
                missing.pause = (missing.pause * 2).min(LONGEST_PAUSE);
                missing.asked += 1;
                // Two questions have brought none, so something is wrong with the capture that the host has not noticed.
                let result = match missing.asked {
                    3 => self.handler.refresh_video(*display as _),
                    _ => self.handler.request_key_frame(*display),
                };
                if let Err(err) = result {
                    log::error!("failed to ask for a new picture of display {display}: {err}");
                }
            }
        }
        self.missing_pictures.retain(|display, _| {
            let is_missing = missing.contains_key(display);
            if !is_missing {
                window.picture_note(*display, None);
            }
            is_missing
        });
    }

    /// A decoder that hangs would stop its display for good, because the host waits for it. The next frame gets a new one.
    /// Each that hangs keeps its memory, so this happens only a few times.
    fn replace_hung_decoders(&mut self, now: std::time::Instant) {
        const HANGS_AFTER: Duration = Duration::from_secs(10);
        const MOST: usize = 3;
        let hangs = |video: &VideoThread| video.media_thread.stuck_for(now) >= HANGS_AFTER;
        if self.hung_decoders == MOST {
            for video in self.video_threads.values().filter(|video| hangs(video)) {
                let reason = "The video decoder of this computer hangs again and again. Close this program and start it once more.";
                *video.picture.reason.lock().unwrap() = Some(reason.to_owned());
            }
            return;
        }
        let Some(display) = self.video_threads.iter().find(|(_, video)| hangs(video)).map(|(display, _)| *display) else {
            return;
        };
        self.hung_decoders += 1;
        if let Some(video) = self.video_threads.remove(&display) {
            video.media_thread.abandon();
        }
        if let Some(attempt) = &self.recording {
            attempt.forget_writer(display);
        }
        // The host learns that nothing waits there any more.
        self.decoder_progress.notify_one();
        if let Err(err) = self.handler.request_key_frame(display) {
            log::error!("failed to ask for display {display} after its decoder hung: {err}");
        }
    }

    async fn new_video_thread(&mut self, display: usize, peer: &mut Stream) -> bool {
        let (video_sender, video_receiver) = client::video_mailbox();
        video_sender.tell_progress_to(self.decoder_progress.clone());
        let decode_fps = Arc::new(RwLock::new(None));
        let frame_count = Arc::new(RwLock::new(0));
        let handler = self.handler.ui_handler.clone();
        let decoder_frame_count = frame_count.clone();
        let picture = Arc::new(client::PictureState::default());
        let thread = crate::client::start_video_thread(
            self.handler.clone(),
            display,
            video_receiver,
            decode_fps.clone(),
            self.chroma.clone(),
            picture.clone(),
            // An older host would send more meanwhile, and all of that would wait.
            self.video_receipts == Some(VideoReceipts::Exact),
            move |display: usize, data: &mut scrap::ImageRgb| {
                *decoder_frame_count.write().unwrap() += 1;
                handler.on_rgba(display, data)
            },
        );
        let video_thread = VideoThread {
            media_thread: OwnedVideoThread::new("video decoder", video_sender, thread),
            decode_fps,
            frame_count,
            fps_control: Default::default(),
            picture,
            next_try: None,
        };
        self.video_threads.insert(display, video_thread);
        if let Some(attempt) = &self.recording {
            if let Some(writer) = attempt.writer(display) {
                if self.video_threads[&display].media_thread
                    .admit_control(VideoControl::RecordScreen(Some(writer)))
                    == VideoControlAdmission::Closed
                {
                    return false;
                }
            }
        }
        self.update_record_state(peer).await
    }

    async fn update_record_state(&mut self, peer: &mut Stream) -> bool {
        if !self.handler.lc.read().unwrap().record_permission {
            self.recording_requested = false;
        }
        loop {
            if let Some(attempt) = &self.recording {
                let snapshot = attempt.snapshot();
                if let Some(error) = snapshot.failure {
                    // A failure while draining the old attempt must not cancel a
                    // subsequently requested retry. That retry still waits below.
                    if !self.recording_stopping {
                        self.recording_requested = false;
                    }
                    self.handler.msgbox("custom-error", "Recording", &format!("Failed: {error}"), "");
                }
                if (!self.recording_requested || snapshot.stopping) && !self.recording_stopping {
                    attempt.stop();
                    self.recording_stopping = true;
                    for video in self.video_threads.values() {
                        if video.media_thread.admit_control(VideoControl::RecordScreen(None))
                            == VideoControlAdmission::Closed
                        {
                            log::error!("video decoder mailbox closed while stopping recording");
                            return false;
                        }
                    }
                }
                if self.recording_stopping && snapshot.writers == 0 {
                    self.recording = None;
                    self.recording_stopping = false;
                } else {
                    let status = if self.recording_stopping {
                        RecordingStatus::Stopping
                    } else if snapshot.started {
                        RecordingStatus::Active
                    } else {
                        RecordingStatus::Starting
                    };
                    return self.publish_record_status(status, peer).await;
                }
            }
            if !self.recording_requested {
                return self.publish_record_status(RecordingStatus::Stopped, peer).await;
            }
            if self.video_threads.is_empty() {
                return self.publish_record_status(RecordingStatus::Starting, peer).await;
            }
            let attempt = RecordingAttempt::new(scrap::record::RecorderContext {
                server: false,
                id: self.handler.lc.read().unwrap().id.clone(),
                dir: crate::ui_interface::video_save_directory(false),
                display_idx: 0,
                camera: self.handler.is_view_camera(),
            }, self.recording_changed.clone());
            attempt.show(self.wanted_displays.iter().copied());
            for (&display, video) in &self.video_threads {
                if let Some(writer) = attempt.writer(display) {
                    if video.media_thread.admit_control(VideoControl::RecordScreen(Some(writer)))
                        == VideoControlAdmission::Closed
                    {
                        attempt.stop();
                        self.recording = Some(attempt);
                        return false;
                    }
                }
            }
            self.recording = Some(attempt);
            // Admit the writer before requesting its first keyframe. Refreshing
            // from the UI before Start can let that keyframe pass the writer.
            if !self.handle_video_refresh(ViewerVideoRefreshRequest::All, peer).await {
                return false;
            }
        }
    }

    async fn publish_record_status(&mut self, status: RecordingStatus, peer: &mut Stream) -> bool {
        if self.recording_status == status {
            return true;
        }
        let was_active = self.recording_status == RecordingStatus::Active;
        let active = status == RecordingStatus::Active;
        self.recording_status = status;
        self.handler.lc.write().unwrap().record_state = status;
        self.handler.update_record_status(status);
        if was_active == active {
            return true;
        }
        let mut misc = Misc::new();
        misc.set_client_record_status(active);
        let mut msg = Message::new();
        msg.set_misc(misc);
        if let Err(err) = peer.send(&msg).await {
            log::error!("failed to send remote recording-state update: {err}");
            return false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;

    fn file_write_test_limits(count: usize, bytes: usize) -> ViewerFileWriteLimits {
        ViewerFileWriteLimits {
            count,
            bytes,
            timeout: Duration::from_millis(25),
        }
    }

    #[hbb_common::tokio::test]
    async fn r_s11fg_file_writer_success_releases_exact_count_and_bytes() {
        let mut tracker = ViewerFileWriteTracker::with_limits(file_write_test_limits(2, 16));
        let context = ViewerFileWriteContext::control(Some(7), 3, "test file request");
        let reservation = tracker.reserve(context.clone(), 16).unwrap();
        let (completion, receipt) = hbb_common::tokio::sync::oneshot::channel();
        tracker.attach(reservation, receipt).unwrap();
        assert!(!tracker.is_empty());
        completion.send(Ok(())).unwrap();

        let completed = tracker.next().await.unwrap();
        assert_eq!(completed.context, Some(context));
        assert_eq!(completed.result, Ok(()));
        assert!(tracker.is_empty());
        assert_eq!(tracker.pending_bytes, 0);

        let replacement = tracker
            .reserve(
                ViewerFileWriteContext::control(Some(8), 4, "replacement request"),
                16,
            )
            .unwrap();
        assert!(tracker.cancel(replacement).unwrap().is_some());
        assert_eq!(tracker.pending_bytes, 0);
    }

    #[test]
    fn r_s11fg_file_writer_count_byte_and_sequence_limits_fail_closed() {
        let mut tracker = ViewerFileWriteTracker::with_limits(file_write_test_limits(1, 8));
        let first = tracker
            .reserve(
                ViewerFileWriteContext::control(Some(1), 0, "first request"),
                8,
            )
            .unwrap();
        assert!(tracker
            .reserve(
                ViewerFileWriteContext::control(Some(2), 0, "count overflow"),
                0,
            )
            .unwrap_err()
            .contains("completion capacity"));
        tracker.cancel(first).unwrap();
        assert!(tracker
            .reserve(
                ViewerFileWriteContext::control(Some(3), 0, "byte overflow"),
                9,
            )
            .unwrap_err()
            .contains("byte capacity"));

        tracker.next_id = u64::MAX;
        assert!(tracker
            .reserve(
                ViewerFileWriteContext::control(Some(4), 0, "sequence overflow"),
                1,
            )
            .unwrap_err()
            .contains("sequence exhausted"));
        assert!(tracker.is_empty());
        assert_eq!(tracker.pending_bytes, 0);
    }

    #[hbb_common::tokio::test]
    async fn r_s11fg_file_writer_failure_and_retirement_are_explicit() {
        let mut tracker = ViewerFileWriteTracker::with_limits(file_write_test_limits(2, 16));
        let failed_context = ViewerFileWriteContext::control(Some(5), 2, "failed request");
        let reservation = tracker.reserve(failed_context.clone(), 4).unwrap();
        let (completion, receipt) = hbb_common::tokio::sync::oneshot::channel();
        tracker.attach(reservation, receipt).unwrap();
        completion
            .send(Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "test writer failure",
            )))
            .unwrap();
        let completed = tracker.next().await.unwrap();
        assert_eq!(completed.context, Some(failed_context));
        assert!(matches!(completed.result, Err(FileFlowFailure::ConnectionLost(error)) if error.contains("test writer failure")));

        let canceled_context = ViewerFileWriteContext::control(Some(11), 4, "canceled receipt");
        let reservation = tracker.reserve(canceled_context.clone(), 4).unwrap();
        let (completion, receipt) = hbb_common::tokio::sync::oneshot::channel();
        tracker.attach(reservation, receipt).unwrap();
        drop(completion);
        let completed = tracker.next().await.unwrap();
        assert_eq!(completed.context, Some(canceled_context));
        assert!(matches!(completed.result, Err(FileFlowFailure::ConnectionLost(error)) if error.contains("retired before exact completion")));

        let retained_context = ViewerFileWriteContext::transfer_data(Some(6), 9);
        let reservation = tracker.reserve(retained_context.clone(), 4).unwrap();
        let (_completion, receipt) = hbb_common::tokio::sync::oneshot::channel();
        tracker.attach(reservation, receipt).unwrap();
        assert!(tracker.has_transfer_data());
        assert_eq!(tracker.retire(), vec![retained_context]);
        assert!(tracker.is_empty());
        assert_eq!(tracker.pending_bytes, 0);
    }

    #[hbb_common::tokio::test]
    async fn r_s11fg_file_writer_timeout_is_terminal_and_bounded() {
        let mut tracker = ViewerFileWriteTracker::with_limits(file_write_test_limits(1, 8));
        let context = ViewerFileWriteContext::control(Some(10), 0, "timed request");
        let reservation = tracker.reserve(context.clone(), 1).unwrap();
        let (_completion, receipt) = hbb_common::tokio::sync::oneshot::channel();
        tracker.attach(reservation, receipt).unwrap();

        let completed = tracker.next().await.unwrap();
        assert_eq!(completed.context, Some(context));
        assert!(matches!(completed.result, Err(FileFlowFailure::ConnectionLost(error)) if error.contains("timed out")));
        assert!(tracker.is_empty());
    }

    struct ViewerFileTestDir {
        path: PathBuf,
    }

    impl ViewerFileTestDir {
        fn new() -> Self {
            let nonce = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "rustdesk_viewer_file_failure_{}_{}",
                std::process::id(),
                nonce
            ));
            std::fs::create_dir(&path).expect("create viewer file test directory");
            Self { path }
        }
    }

    impl Drop for ViewerFileTestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    #[hbb_common::tokio::test]
    async fn r_s11fi_incoming_write_failure_retires_exact_job_and_partial_artifacts() {
        let temp = ViewerFileTestDir::new();
        let mut entry = FileEntry::new();
        entry.name = "incoming.bin".to_owned();
        entry.size = 2;
        let job = fs::TransferJob::new_write(
            73,
            fs::JobType::Generic,
            "remote.bin".to_owned(),
            temp.path.clone(),
            0,
            false,
            true,
            false,
        )
        .with_files(vec![entry])
        .expect("create exact viewer receive job");
        let mut jobs = vec![job];

        let written = write_viewer_file_block(
            &mut jobs,
            FileTransferBlock {
                id: 73,
                file_num: 0,
                data: vec![0x40].into(),
                ..Default::default()
            },
        )
        .await
        .expect("open the exact receive stream before the terminal failure");
        assert_eq!(
            written,
            ViewerFileBlockWrite::Written {
                update_status: true
            }
        );
        assert_eq!(jobs.len(), 1);
        let part = crate::receive_test::part(&temp.path, "incoming.bin").unwrap();
        assert_eq!(std::fs::read(&part).unwrap(), [0x40]);

        let failure = write_viewer_file_block(
            &mut jobs,
            FileTransferBlock {
                id: 73,
                file_num: 1,
                data: vec![0x41].into(),
                ..Default::default()
            },
        )
        .await
        .expect_err("an out-of-range peer file number must fail the exact receive job");

        assert_eq!(failure.id, 73);
        assert_eq!(failure.file_num, 1);
        assert!(failure.error.contains("Wrong file number"));
        assert!(jobs.is_empty(), "the failed exact receive job must retire");
        assert!(!part.exists(), "the partial download must be removed");
    }

    #[cfg(unix)]
    #[hbb_common::tokio::test]
    async fn r_s11fi_next_file_setup_failure_leaves_out_only_that_file() {
        let temp = ViewerFileTestDir::new();
        let mut entries = Vec::new();
        for name in ["first.bin", "second.bin"] {
            let mut entry = FileEntry::new();
            entry.name = name.to_owned();
            entry.size = 1;
            entries.push(entry);
        }
        let job = fs::TransferJob::new_write(
            76,
            fs::JobType::Generic,
            "remote".to_owned(),
            temp.path.clone(),
            0,
            false,
            true,
            false,
        )
        .with_files(entries)
        .expect("admit both viewer files");
        let mut survivor_entry = FileEntry::new();
        survivor_entry.name = "survivor.bin".to_owned();
        survivor_entry.size = 2;
        let survivor = fs::TransferJob::new_write(
            77,
            fs::JobType::Generic,
            "other remote".to_owned(),
            temp.path.clone(),
            0,
            false,
            true,
            false,
        )
        .with_files(vec![survivor_entry])
        .expect("admit an independent viewer job");
        let mut jobs = vec![job, survivor];
        write_viewer_file_block(
            &mut jobs,
            FileTransferBlock {
                id: 77,
                file_num: 0,
                data: b"D".to_vec().into(),
                ..Default::default()
            },
        )
        .await
        .expect("persist the independent job's first block");
        write_viewer_file_block(
            &mut jobs,
            FileTransferBlock {
                id: 76,
                file_num: 0,
                data: b"A".to_vec().into(),
                ..Default::default()
            },
        )
        .await
        .expect("persist the first viewer file");
        std::fs::create_dir(temp.path.join("second.bin")).expect("take the name of the next file");
        let survivor_part = crate::receive_test::part(&temp.path, "survivor.bin").unwrap();
        write_viewer_file_block(
            &mut jobs,
            FileTransferBlock {
                id: 76,
                file_num: 1,
                data: b"B".to_vec().into(),
                ..Default::default()
            },
        )
        .await
        .expect("a refused file must not end the job");
        assert_eq!(jobs.len(), 2);
        assert!(survivor_part.exists());
        let mut failed = fs::remove_job(76, &mut jobs).expect("take the job with the refused file");
        let error = failed.finalize_write(2).await.expect_err("a missing file must be reported").to_string();
        assert!(error.contains("second.bin: a directory has the name of this file"), "{error}");
        assert_eq!(jobs[0].finished_size(), 1);
        assert_eq!(jobs[0].transferred(), 1);
        write_viewer_file_block(
            &mut jobs,
            FileTransferBlock {
                id: 77,
                file_num: 0,
                data: b"E".to_vec().into(),
                ..Default::default()
            },
        )
        .await
        .expect("independent viewer job must remain writable");
        let mut survivor = fs::remove_job(77, &mut jobs).expect("take the surviving job");
        survivor.finalize_write(1).await.expect("commit the surviving job");
        assert_eq!(std::fs::read(temp.path.join("survivor.bin")).unwrap(), b"DE");
        assert!(jobs.is_empty());
        assert_eq!(std::fs::read(temp.path.join("first.bin")).unwrap(), b"A");
        assert!(temp.path.join("second.bin").is_dir());
        assert_eq!(std::fs::read_dir(&temp.path).unwrap().count(), 3);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn r_s11fj_download_digest_accepts_a_time_before_1970() {
        use std::os::unix::ffi::OsStrExt;

        let temp = ViewerFileTestDir::new();
        let destination = temp.path.join("existing.bin");
        std::fs::write(&destination, b"existing").expect("stage existing destination");
        let destination_c = std::ffi::CString::new(destination.as_os_str().as_bytes())
            .expect("test destination contains no NUL");
        let timestamp = hbb_common::libc::timespec {
            tv_sec: -1,
            tv_nsec: 0,
        };
        let timestamps = [timestamp, timestamp];
        let result = unsafe {
            hbb_common::libc::utimensat(
                hbb_common::libc::AT_FDCWD,
                destination_c.as_ptr(),
                timestamps.as_ptr(),
                0,
            )
        };
        assert_eq!(result, 0, "stage a pre-epoch destination timestamp");

        let mut entry = FileEntry::new();
        entry.name = "existing.bin".to_owned();
        entry.size = 8;
        let mut job = fs::TransferJob::new_write(
            75,
            fs::JobType::Generic,
            "remote.bin".to_owned(),
            temp.path.clone(),
            0,
            false,
            true,
            true,
        )
        .with_files(vec![entry])
        .expect("create exact viewer download job");
        let digest = FileTransferDigest {
            id: 75,
            file_num: 0,
            file_size: 8,
            last_modified: 1,
            ..Default::default()
        };

        match inspect_viewer_download_digest(&mut job, &digest, false).await.unwrap().0 {
            DigestCheckResult::NeedConfirm(existing) => assert_eq!(
                (existing.file_size, existing.last_modified, existing.is_identical), (8, 0, false)),
            _ => panic!("the existing file must be reported"),
        }
        assert_eq!(job.id(), 75);
        assert_eq!(job.file_num(), 0);
    }

    #[tokio::test]
    async fn r_s11fj_download_digest_refuses_an_unlisted_file() {
        let temp = ViewerFileTestDir::new();
        let mut entry = FileEntry::new();
        entry.name = "incoming.bin".to_owned();
        let mut job = fs::TransferJob::new_write(
            76,
            fs::JobType::Generic,
            "remote.bin".to_owned(),
            temp.path.clone(),
            0,
            false,
            true,
            true,
        )
        .with_files(vec![entry])
        .expect("create exact viewer download job");
        let wrong_file = FileTransferDigest {
            id: 76,
            file_num: 1,
            file_size: 1,
            last_modified: 1,
            ..Default::default()
        };

        let error = match inspect_viewer_download_digest(&mut job, &wrong_file, false).await {
            Ok(_) => panic!("a digest for another file cannot advance the active job"),
            Err(error) => error,
        };
        assert!(error.contains("invalid digest file number 1"));
        assert_eq!(job.file_num(), 0);
    }

    #[tokio::test]
    async fn r_s11fj_download_digest_takes_the_size_that_a_file_has_now() {
        let temp = ViewerFileTestDir::new();
        let mut entry = FileEntry::new();
        entry.name = "incoming.bin".to_owned();
        entry.size = 8;
        let mut job = fs::TransferJob::new_write(
            77,
            fs::JobType::Generic,
            "remote.bin".to_owned(),
            temp.path.clone(),
            0,
            false,
            true,
            true,
        )
        .with_files(vec![entry])
        .expect("create exact viewer download job");
        let digest = FileTransferDigest {
            id: 77,
            file_num: 0,
            file_size: 9,
            last_modified: 1,
            ..Default::default()
        };

        // A file can grow or shrink between its listing and its turn.
        assert!(matches!(inspect_viewer_download_digest(&mut job, &digest, false).await.unwrap().0,
            DigestCheckResult::NoSuchFile));
        assert_eq!((job.file_num(), job.files()[0].size, job.total_size()), (0, 9, 9));
    }

    #[test]
    fn r_s11ff_refresh_mailbox_coalesces_duplicates_and_preserves_distinct_order() {
        let (sender, receiver) = viewer_video_refresh_channel();
        assert_eq!(
            sender.request(ViewerVideoRefreshRequest::Display(3)),
            Ok(())
        );
        assert_eq!(
            sender.request(ViewerVideoRefreshRequest::Display(3)),
            Ok(())
        );
        assert_eq!(
            sender.request(ViewerVideoRefreshRequest::Display(7)),
            Ok(())
        );

        assert_eq!(
            receiver.try_recv(),
            Some(ViewerVideoRefreshRequest::Display(3))
        );
        assert_eq!(
            receiver.try_recv(),
            Some(ViewerVideoRefreshRequest::Display(7))
        );
        assert_eq!(receiver.try_recv(), None);
    }

    #[test]
    fn r_s11ff_all_displays_supersedes_pending_display_refreshes() {
        let (sender, receiver) = viewer_video_refresh_channel();
        assert_eq!(
            sender.request(ViewerVideoRefreshRequest::Display(1)),
            Ok(())
        );
        assert_eq!(
            sender.request(ViewerVideoRefreshRequest::Display(2)),
            Ok(())
        );
        assert_eq!(sender.request(ViewerVideoRefreshRequest::All), Ok(()));
        assert_eq!(
            sender.request(ViewerVideoRefreshRequest::Display(3)),
            Ok(())
        );

        assert_eq!(receiver.try_recv(), Some(ViewerVideoRefreshRequest::All));
        assert_eq!(receiver.try_recv(), None);
    }

    #[test]
    fn r_s11ff_refresh_mailbox_has_a_fixed_display_identity_cap() {
        let (sender, receiver) = viewer_video_refresh_channel();
        for display in 0..MAX_PEER_VIDEO_DISPLAYS {
            assert_eq!(
                sender.request(ViewerVideoRefreshRequest::Display(display)),
                Ok(())
            );
        }
        assert_eq!(
            sender.request(ViewerVideoRefreshRequest::Display(MAX_PEER_VIDEO_DISPLAYS)),
            Err(ViewerVideoRefreshAdmissionError::Capacity)
        );
        assert_eq!(
            receiver.try_recv(),
            Some(ViewerVideoRefreshRequest::Display(0))
        );
        assert_eq!(
            sender.request(ViewerVideoRefreshRequest::Display(MAX_PEER_VIDEO_DISPLAYS)),
            Ok(())
        );
    }

    #[test]
    fn r_s11ff_refresh_mailbox_fails_after_its_exact_round_receiver_drops() {
        let (sender, receiver) = viewer_video_refresh_channel();
        assert_eq!(
            sender.request(ViewerVideoRefreshRequest::Display(2)),
            Ok(())
        );
        drop(receiver);
        assert_eq!(
            sender.request(ViewerVideoRefreshRequest::Display(2)),
            Err(ViewerVideoRefreshAdmissionError::Closed)
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn r_s11ff_refresh_mailbox_wakes_without_polling() {
        let (sender, mut receiver) = viewer_video_refresh_channel();
        sender
            .request(ViewerVideoRefreshRequest::Display(5))
            .expect("the exact round is live");
        assert_eq!(
            receiver.recv().await,
            Some(ViewerVideoRefreshRequest::Display(5))
        );
    }

    #[derive(Clone, Default)]
    struct InputSequenceTestInterface {
        lch: Arc<RwLock<crate::client::LoginConfigHandler>>,
    }

    #[async_trait]
    impl Interface for InputSequenceTestInterface {
        fn send(&self, _data: Data) {
            panic!("the exact-round input sequence must not use the mutable interface sender");
        }

        fn try_send(&self, _data: Data) -> hbb_common::ResultType<()> {
            panic!("the exact-round input sequence must not use the mutable interface sender");
        }

        fn require_credential_replacement(&self) -> Option<u64> {
            None
        }

        fn msgbox(&self, _msgtype: &str, _title: &str, _text: &str, _link: &str) {}

        fn handle_login_error(&self, _err: &str) -> bool {
            false
        }

        fn handle_peer_info(&self, _pi: PeerInfo) {}

        fn set_multiple_windows_session(&self, _sessions: Vec<WindowsSession>) {}

        async fn handle_login_from_ui(
            &self,
            _password: String,
            _remember: bool,
            _peer: &mut Stream,
        ) {
        }

        async fn handle_test_delay(&self, _delay: TestDelay, _peer: &mut Stream) {}

        fn get_lch(&self) -> Arc<RwLock<crate::client::LoginConfigHandler>> {
            self.lch.clone()
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn r_s11e148_waking_click_is_cancelled_and_joined_before_round_replacement() {
        let mut owner = OwnedWakingClickTask::default();
        let (old_sender, mut old_receiver) = client::viewer_command_channel();
        let (replacement_sender, mut replacement_receiver) = client::viewer_command_channel();

        owner
            .replace(client::run_waking_click(
                client::prepare_waking_click(&InputSequenceTestInterface::default()),
                old_sender,
            ))
            .await;

        let first = time::timeout(Duration::from_secs(1), old_receiver.recv())
            .await
            .expect("the admitted round must receive the sequence's first event")
            .expect("the exact old-round sender must be live")
            .expect("the exact old-round command must be admitted");
        assert!(
            matches!(first, Data::Message(_)),
            "the first activation event must stay on the admitted round"
        );

        owner
            .replace(async move {
                replacement_sender
                    .send(Data::Close)
                    .expect("the replacement test receiver must remain live");
            })
            .await;

        assert!(
            matches!(
                old_receiver.try_recv(),
                Some(Err(client::ViewerCommandFailure::ProducersGone))
            ),
            "replacement must abort, await, and drop the old exact-round sender before it starts"
        );
        assert!(
            matches!(replacement_receiver.recv().await, Some(Ok(Data::Close))),
            "the replacement task must retain only its replacement-round sender"
        );
        assert!(
            replacement_receiver.recv().await.is_none(),
            "the completed replacement task must release its exact sender"
        );

        owner.stop_and_join().await;
    }

    #[test]
    fn r_s11e149_screenshot_responses_require_the_current_exact_request() {
        let mut pending = PendingScreenshotRequests::default();
        let first = pending
            .replace("ui-session".to_owned())
            .expect("first screenshot request");
        let replacement = pending
            .replace("ui-session".to_owned())
            .expect("replacement screenshot request");

        assert_ne!(first, replacement);
        assert!(
            pending.complete(&first).is_none(),
            "a response for the replaced request must be stale"
        );
        assert_eq!(
            pending.complete(&replacement).as_deref(),
            Some("ui-session"),
            "only the current exact request may recover its owning UI session"
        );
        assert!(
            pending.complete(&replacement).is_none(),
            "a response ID may complete only once"
        );
    }

    fn peer_info_with_display_count(count: usize) -> PeerInfo {
        let mut pi = PeerInfo::new();
        pi.displays = (0..count).map(|_| DisplayInfo::new()).collect();
        pi
    }

    #[test]
    fn only_an_old_linux_computer_gets_the_hint_about_updates() {
        for (platform, clipboard_parts_version, expected) in
            [("Linux", 0, true), ("Linux", 1, false), ("Windows", 0, false)]
        {
            let pi = PeerInfo {
                platform: platform.to_owned(),
                clipboard_parts_version,
                ..Default::default()
            };
            assert_eq!(ends_its_own_update(&pi), expected);
        }
    }

    #[test]
    fn a_session_says_why_it_has_only_ordinary_rights() {
        let mut lc = LoginConfigHandler::default();
        lc.conn_type = ConnType::TERMINAL;
        let mut pi = PeerInfo::new();
        assert_eq!(lc.missing_administrator_rights(&pi), None, "nobody has asked for them");
        lc.config.options.insert("terminal-as-administrator".to_owned(), "Y".to_owned());
        pi.platform = "Linux".to_owned();
        assert_eq!(lc.missing_administrator_rights(&pi), None, "Linux has no such rights");
        pi.platform = "Windows".to_owned();
        let too_old = lc.missing_administrator_rights(&pi).unwrap();
        assert!(too_old.contains("too old"), "{too_old}");
        pi.features.mut_or_insert_default().no_administrator = "The user has none.".to_owned();
        let none = lc.missing_administrator_rights(&pi).unwrap();
        assert!(none.ends_with("ordinary rights. The user has none."), "{none}");
        pi.features.mut_or_insert_default().is_administrator = true;
        assert_eq!(lc.missing_administrator_rights(&pi), None);
        lc.conn_type = ConnType::DEFAULT_CONN;
        pi.features.mut_or_insert_default().is_administrator = false;
        assert_eq!(lc.missing_administrator_rights(&pi), None, "a desktop has no such choice");
    }

    #[test]
    fn peer_video_display_gate_allows_only_display_zero_before_peer_info() {
        let info = ParsedPeerInfo::default();
        assert!(info.video_display_allowed(0));
        assert!(!info.video_display_allowed(1));
    }

    #[test]
    fn peer_video_display_gate_caps_advertised_display_count() {
        let info = ParsedPeerInfo {
            display_count: MAX_PEER_VIDEO_DISPLAYS + 100,
            ..Default::default()
        };
        assert!(info.video_display_allowed(MAX_PEER_VIDEO_DISPLAYS - 1));
        assert!(!info.video_display_allowed(MAX_PEER_VIDEO_DISPLAYS));
    }

    #[test]
    fn r_s11fk_viewer_receipts_are_nonzero_display_exact_and_monotonic() {
        let mut tracker = VideoFrameReceiptTracker::default();
        let first = tracker.admit(2, 7).expect("first exact generation");
        assert_eq!((first.display, first.generation), (2, 7));
        assert!(tracker.admit(2, 7).is_err());
        assert!(tracker.admit(2, 6).is_err());
        assert!(tracker.admit(2, 0).is_err());

        let other_display = tracker
            .admit(3, 1)
            .expect("display generations are isolated");
        assert_eq!((other_display.display, other_display.generation), (3, 1));
        let next = tracker
            .admit(2, 9)
            .expect("a later generation may skip values");
        assert_eq!((next.display, next.generation), (2, 9));
        assert!(tracker.admit(MAX_PEER_VIDEO_DISPLAYS, 10).is_err());
    }

    #[test]
    fn r_s11fk_viewer_receipt_tracker_resets_only_at_connection_replacement() {
        let mut tracker = VideoFrameReceiptTracker::default();
        tracker.admit(0, 50).expect("first network round");
        assert!(tracker.admit(0, 1).is_err());
        tracker.reset();
        assert_eq!(tracker.admit(0, 1).unwrap().generation, 1);
    }

    #[test]
    fn peer_info_display_list_is_truncated_to_thread_cap() {
        let mut pi = peer_info_with_display_count(MAX_PEER_VIDEO_DISPLAYS + 1);
        pi.current_display = (MAX_PEER_VIDEO_DISPLAYS + 10) as i32;
        let bounded = bound_peer_info(pi);
        assert_eq!(bounded.displays.len(), MAX_PEER_VIDEO_DISPLAYS);
        assert_eq!(bounded.current_display, 0);
    }

    fn one_encoded_video_frame() -> EncodedVideoFrames {
        EncodedVideoFrames {
            frames: vec![EncodedVideoFrame {
                data: vec![0; 8].into(),
                key: true,
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn av1_video_frame_is_rejected_before_viewer_state_admission() {
        let mut av1 = VideoFrame::new();
        av1.set_av1s(one_encoded_video_frame());
        assert!(!native_video_frame_runtime_supported(&av1));

        let mut vp9 = VideoFrame::new();
        vp9.set_vp9s(one_encoded_video_frame());
        assert!(native_video_frame_runtime_supported(&vp9));
    }

    #[test]
    fn peer_info_bounder_limits_peer_strings_and_vectors() {
        let mut pi = peer_info_with_display_count(MAX_PEER_VIDEO_DISPLAYS + 1);
        pi.username = format!("user\u{0000}{}", "x".repeat(400));
        pi.hostname = "h".repeat(400);
        pi.platform = "p".repeat(400);
        pi.version = "v".repeat(400);
        pi.displays[0].name = format!("display\u{0000}{}", "x".repeat(400));
        pi.displays[0].x = MAX_PEER_DISPLAY_ORIGIN_ABS + 1;
        pi.displays[0].y = -MAX_PEER_DISPLAY_ORIGIN_ABS - 1;
        pi.displays[0].width = 0;
        pi.displays[0].height = MAX_PEER_DISPLAY_DIMENSION + 1;
        pi.displays[0].scale = f64::INFINITY;
        pi.displays[0].original_resolution = Some(Resolution {
            width: -1,
            height: 1080,
            ..Default::default()
        })
        .into();
        pi.resolutions = Some(SupportedResolutions {
            resolutions: (0..(MAX_PEER_INFO_RESOLUTIONS + 1))
                .map(|i| Resolution {
                    width: if i == 0 { 0 } else { 1920 },
                    height: if i == 1 {
                        MAX_PEER_DISPLAY_DIMENSION + 1
                    } else {
                        1080
                    },
                    ..Default::default()
                })
                .chain(std::iter::once(Resolution {
                    width: 1920,
                    height: 1080,
                    ..Default::default()
                }))
                .collect(),
            ..Default::default()
        })
        .into();
        pi.windows_sessions = Some(WindowsSessions {
            sessions: (0..(MAX_PEER_WINDOWS_SESSIONS + 1))
                .map(|i| WindowsSession {
                    sid: i as u32,
                    name: format!("name\u{0007}{}", "x".repeat(400)),
                    ..Default::default()
                })
                .collect(),
            current_sid: 1,
            ..Default::default()
        })
        .into();
        pi.platform_additions = serde_json::json!({
            "is_installed": true,
            "unknown": "drop",
            "idd_impl": format!("idd\u{0000}{}", "x".repeat(270)),
            "amyuni_virtual_displays": 9_999,
            "supported_privacy_mode_impl": (0..(MAX_PEER_PRIVACY_MODE_IMPLS + 4))
                .map(|_| vec![format!("impl\u{0000}{}", "x".repeat(270)), "tip".repeat(90)])
                .collect::<Vec<_>>(),
        })
        .to_string();

        let bounded = bound_peer_info(pi);

        assert_eq!(bounded.displays.len(), MAX_PEER_VIDEO_DISPLAYS);
        assert_eq!(bounded.current_display, 0);
        assert!(bounded.displays[0].name.len() <= 256);
        assert!(!bounded.displays[0].name.contains('\u{0000}'));
        assert_eq!(bounded.displays[0].x, MAX_PEER_DISPLAY_ORIGIN_ABS);
        assert_eq!(bounded.displays[0].y, -MAX_PEER_DISPLAY_ORIGIN_ABS);
        assert_eq!(bounded.displays[0].width, 1);
        assert_eq!(bounded.displays[0].height, MAX_PEER_DISPLAY_DIMENSION);
        assert_eq!(bounded.displays[0].scale, 1.0);
        assert!(bounded.displays[0].original_resolution.as_ref().is_none());
        assert!(bounded.username.len() <= 256);
        assert!(!bounded.username.contains('\u{0000}'));
        assert!(bounded.hostname.len() <= 256);
        assert!(bounded.platform.len() <= 256);
        assert!(bounded.version.len() <= 256);
        assert!(bounded.resolutions.resolutions.len() <= MAX_PEER_INFO_RESOLUTIONS);
        assert!(bounded.resolutions.resolutions.iter().all(|resolution| {
            is_peer_display_dimension(resolution.width)
                && is_peer_display_dimension(resolution.height)
        }));
        assert_eq!(
            bounded.windows_sessions.sessions.len(),
            MAX_PEER_WINDOWS_SESSIONS
        );
        assert!(!bounded.windows_sessions.sessions[0]
            .name
            .contains('\u{0007}'));

        let additions: serde_json::Value =
            serde_json::from_str(&bounded.platform_additions).unwrap();
        assert!(additions.get("unknown").is_none());
        assert_eq!(additions["is_installed"], serde_json::json!(true));
        assert_eq!(
            additions["amyuni_virtual_displays"],
            serde_json::json!(MAX_PEER_PLATFORM_ADDITION_LIST_ITEMS as u64)
        );
        let privacy_impls = additions["supported_privacy_mode_impl"].as_array().unwrap();
        assert_eq!(privacy_impls.len(), MAX_PEER_PRIVACY_MODE_IMPLS);
        assert!(privacy_impls[0][0].as_str().unwrap().len() <= 256);
        assert!(!privacy_impls[0][0].as_str().unwrap().contains('\u{0000}'));
    }

    #[test]
    fn peer_platform_additions_rejects_oversized_or_malformed_json() {
        assert_eq!(
            sanitize_peer_platform_additions(
                &"x".repeat(MAX_PEER_INFO_PLATFORM_ADDITIONS_BYTES + 1)
            ),
            ""
        );
        assert_eq!(sanitize_peer_platform_additions("{not-json"), "");
        assert_eq!(sanitize_peer_platform_additions("[1,2,3]"), "");
    }

    #[test]
    fn privacy_mode_response_classifier_requires_matching_pending_request() {
        let now = Instant::now();
        let request = PendingPrivacyModeRequest::new_at(true, "impl-a".to_owned(), now);

        assert_eq!(
            request.classify_response(
                back_notification::PrivacyModeState::PrvOnSucceeded,
                "impl-a",
                now,
            ),
            PrivacyModeResponseAdmission::Persist(true)
        );
        assert_eq!(
            request.classify_response(
                back_notification::PrivacyModeState::PrvOnFailed,
                "impl-a",
                now,
            ),
            PrivacyModeResponseAdmission::Persist(false)
        );
        assert_eq!(
            request.classify_response(
                back_notification::PrivacyModeState::PrvOnSucceeded,
                "impl-b",
                now,
            ),
            PrivacyModeResponseAdmission::Ignore
        );
        assert_eq!(
            request.classify_response(
                back_notification::PrivacyModeState::PrvOffSucceeded,
                "impl-a",
                now,
            ),
            PrivacyModeResponseAdmission::Ignore
        );
    }

    #[test]
    fn privacy_mode_ended_by_the_host_is_shown_but_not_taken_for_an_answer() {
        use back_notification::PrivacyModeState::*;
        let ignored = PrivacyModeResponseAdmission::Ignore;
        assert!(ignored.shows_off_without_saving(PrvOffByPeer));
        assert!(ignored.shows_off_without_saving(PrvOffUnknown));
        for state in [PrvOnSucceeded, PrvOffSucceeded, PrvOffFailed, PrvOnFailed] {
            assert!(!ignored.shows_off_without_saving(state), "{state:?}");
        }

        // The person at the host ended it: this is no answer to a request to turn it on.
        let now = Instant::now();
        let request = PendingPrivacyModeRequest::new_at(true, "impl-a".to_owned(), now);
        assert_eq!(
            request.classify_response(PrvOffByPeer, "impl-a", now),
            ignored
        );
        // The answer to a request to turn it off is saved as before.
        let request = PendingPrivacyModeRequest::new_at(false, "impl-a".to_owned(), now);
        assert!(!request
            .classify_response(PrvOffByPeer, "impl-a", now)
            .shows_off_without_saving(PrvOffByPeer));
    }

    #[test]
    fn privacy_mode_request_that_came_too_early_is_answered_without_a_refusal() {
        use back_notification::PrivacyModeState::PrvOffUnknown;
        let now = Instant::now();
        let request = PendingPrivacyModeRequest::new_at(true, "impl-a".to_owned(), now);
        let admission = request.classify_response(PrvOffUnknown, "impl-a", now);
        // Not `Persist`: the saved choice stays. Not `Ignore`: the next connection asks again.
        assert_eq!(
            admission,
            PrivacyModeResponseAdmission::CompleteWithoutPersist
        );
        assert!(admission.shows_off_without_saving(PrvOffUnknown));
    }

    #[test]
    fn privacy_mode_response_classifier_handles_off_and_expiry() {
        let now = Instant::now();
        let request = PendingPrivacyModeRequest::new_at(false, "impl-a".to_owned(), now);

        assert_eq!(
            request.classify_response(
                back_notification::PrivacyModeState::PrvOffSucceeded,
                "impl-a",
                now,
            ),
            PrivacyModeResponseAdmission::Persist(false)
        );
        assert_eq!(
            request.classify_response(
                back_notification::PrivacyModeState::PrvOffFailed,
                "impl-a",
                now,
            ),
            PrivacyModeResponseAdmission::CompleteWithoutPersist
        );
        assert_eq!(
            request.classify_response(
                back_notification::PrivacyModeState::PrvOnSucceeded,
                "impl-a",
                now,
            ),
            PrivacyModeResponseAdmission::Ignore
        );

        let old = PendingPrivacyModeRequest::new_at(
            true,
            "impl-a".to_owned(),
            now - PRIVACY_MODE_RESPONSE_TIMEOUT - Duration::from_secs(1),
        );
        assert_eq!(
            old.classify_response(
                back_notification::PrivacyModeState::PrvOnSucceeded,
                "impl-a",
                now,
            ),
            PrivacyModeResponseAdmission::Ignore
        );
    }

    #[test]
    fn privacy_mode_pending_request_is_recorded_only_from_local_remote_toggle() {
        let mut toggle = Misc::new();
        toggle.set_toggle_privacy_mode(TogglePrivacyMode {
            impl_key: "impl-a".to_owned(),
            on: true,
            ..Default::default()
        });
        let mut msg = Message::new();
        msg.set_misc(toggle);
        let request = PendingPrivacyModeRequest::from_message(&msg, true).unwrap();
        assert!(request.on);
        assert_eq!(request.impl_key, "impl-a");
        assert!(PendingPrivacyModeRequest::from_message(&msg, false).is_none());

        let mut option = OptionMessage::new();
        option.privacy_mode = BoolOption::No.into();
        let mut legacy = Misc::new();
        legacy.set_option(option);
        let mut legacy_msg = Message::new();
        legacy_msg.set_misc(legacy);
        let request = PendingPrivacyModeRequest::from_message(&legacy_msg, true).unwrap();
        assert!(!request.on);
        assert_eq!(request.impl_key, "");
    }

    fn encoded_video_frame(keys: &[bool]) -> VideoFrame {
        let mut frames = EncodedVideoFrames::new();
        for key in keys {
            let mut frame = EncodedVideoFrame::new();
            frame.key = *key;
            frames.frames.push(frame);
        }
        let mut video = VideoFrame::new();
        video.set_vp8s(frames);
        video
    }

    #[test]
    fn r_s11ev_only_a_leading_keyframe_starts_an_encoded_sequence() {
        assert!(starts_video_sequence(&encoded_video_frame(&[true, false])));
        assert!(
            !starts_video_sequence(&encoded_video_frame(&[false, true])),
            "a later keyframe cannot recover when an earlier dependent frame fails first"
        );
        assert!(!starts_video_sequence(&encoded_video_frame(&[])));
    }

    #[test]
    fn r_s11ev_raw_video_frames_are_independent_sequences() {
        let mut rgb = VideoFrame::new();
        rgb.set_rgb(RGB::new());
        assert!(starts_video_sequence(&rgb));

        let mut yuv = VideoFrame::new();
        yuv.set_yuv(YUV::new());
        assert!(starts_video_sequence(&yuv));
    }
}

struct RemoveJob {
    files: Vec<FileEntry>,
    path: String,
    sep: &'static str,
    is_remote: bool,
    /// Until the host has listed what is to be deleted.
    awaits_list: bool,
    no_confirm: bool,
    last_update_job_status: Instant,
}

impl RemoveJob {
    fn new(files: Vec<FileEntry>, path: String, sep: &'static str, is_remote: bool) -> Self {
        Self {
            files,
            path,
            sep,
            is_remote,
            awaits_list: is_remote,
            no_confirm: false,
            last_update_job_status: Instant::now(),
        }
    }

    pub fn _gen_meta(&self) -> RemoveJobMeta {
        RemoveJobMeta {
            path: self.path.clone(),
            is_remote: self.is_remote,
            no_confirm: self.no_confirm,
        }
    }
}

#[derive(Debug, Default)]
struct FpsControl {
    idle_counter: usize,
    inactive_counter: usize,
}

struct MissingPicture {
    /// When to ask the host for one, and how long to wait after that.
    asks: std::time::Instant,
    pause: Duration,
    /// How often that was.
    asked: usize,
    /// It has been missing for some seconds.
    is_late: bool,
}

/// The last time that a display without memory was asked for.
struct FailedTry {
    next: std::time::Instant,
    /// Before the one after that.
    pause: Duration,
    /// What all pictures took then.
    taken: usize,
}

struct VideoThread {
    media_thread: OwnedVideoThread,
    decode_fps: Arc<RwLock<Option<usize>>>,
    frame_count: Arc<RwLock<usize>>,
    fps_control: FpsControl,
    // Bytes that must be free before the display can be shown, or zero (`client::NoPicture`).
    picture: Arc<client::PictureState>,
    /// When it may be asked for again, and how long the pause after that is.
    next_try: Option<FailedTry>,
}
