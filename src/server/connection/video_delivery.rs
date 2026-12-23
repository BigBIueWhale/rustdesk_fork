//! The pictures of one session on their way from the mailbox to the viewer. When a picture may go, `FramePacer` decides.

use super::*;
use crate::server::{
    frame_pacer::{FramePacer, Opening},
    video_qos::{BesideOtherData, FULL_LINE},
};

/// Other messages up to this size between two looks are keys, probes, sound and the like.
const SMALL: u64 = 4096;

pub(super) struct VideoDelivery {
    connection_id: i32,
    pacer: FramePacer,
    /// The pictures that the system has not taken yet, the oldest first.
    writing: VecDeque<hbb_common::tcp::WriterReceipt>,
    /// The last picture of each display whose capture waits until the next one may go.
    captures: Vec<VideoFrameIdentity>,
    /// A session has one source.
    source: Option<VideoSource>,
    /// What the connection had sent at the last look or picture.
    sent_bytes: u64,
    /// When something large came from the viewer for the last time, such as a part of a file.
    last_upload: Option<Instant>,
    /// What the rate control was told of the viewer's decoders.
    decoder_rate: u32,
    /// And of the line, in bytes a second, and whether it carries no more.
    line_speed: Option<(f32, bool)>,
}

impl VideoDelivery {
    pub(super) fn new(connection_id: i32) -> Self {
        Self {
            connection_id,
            pacer: FramePacer::default(),
            writing: VecDeque::new(),
            captures: Vec::new(),
            source: None,
            sent_bytes: 0,
            last_upload: None,
            decoder_rate: u32::MAX,
            line_speed: None,
        }
    }

    /// The session goes on with another connection. What was under way never gets a receipt.
    pub(super) fn begin_anew(&mut self) {
        self.pacer.begin_anew();
        self.line_speed = None;
        self.writing.clear();
        self.captures.clear();
    }

    /// Lets each capture go on whose next picture may go. Returns when to look again. If that is not later than now, a picture
    /// may go: `take` returns it.
    pub(super) fn look(&mut self, mailbox: &VideoEgressReceiver, sent_bytes: u64) -> Option<Instant> {
        if sent_bytes > self.sent_bytes + SMALL {
            // A part of a clip, a screenshot, or whatever else is large.
            self.pacer.sends_other_data((sent_bytes - self.sent_bytes) as usize, Instant::now());
        }
        self.sent_bytes = sent_bytes;
        let (interval, now) = (interval(), Instant::now());
        let Self { connection_id, pacer, captures, .. } = self;
        let mut next = mailbox.opens(now, |display| pacer.opening(display, interval, now));
        captures.retain(|picture| match pacer.opening(picture.display, interval, now) {
            Opening::Now => {
                pacer.lets_go(picture.display, now);
                video_service::notify_video_frame_fetched(
                    picture.source,
                    picture.display,
                    picture.generation,
                    *connection_id,
                    None,
                );
                false
            }
            Opening::At(time) => {
                pacer.holds_back(picture.display, interval, now);
                next = Some(next.map_or(time, |next| next.min(time)));
                true
            }
            Opening::Later => {
                pacer.holds_back(picture.display, interval, now);
                true
            }
        });
        next
    }

    /// The next thing in the mailbox that may go. Displays do not wait for each other.
    pub(super) fn take(&self, mailbox: &mut VideoEgressReceiver) -> Option<VideoEgressItem> {
        let (interval, now) = (interval(), Instant::now());
        mailbox.take_of(|display| self.pacer.opening(display, interval, now) == Opening::Now)
    }

    pub(super) async fn send(
        &mut self,
        frame: &VideoEgressFrame,
        stream: &mut super::super::Stream,
        network_delay: u32,
    ) -> ResultType<()> {
        let picture = frame.identity();
        let bytes = usize::try_from(frame.message.compute_size())?;
        let question = self.pacer.send(picture.display, picture.generation, bytes, Instant::now());
        if let Some(number) = question {
            // The viewer shows the two other values, so they are those of the last latency probe.
            let mut message = Message::new();
            message.set_test_delay(TestDelay {
                time: number,
                last_delay: network_delay,
                target_bitrate: video_service::VIDEO_QOS.lock().unwrap().bitrate(),
                ..Default::default()
            });
            stream.send(&message).await?;
        }
        self.writing.push_back(stream.send_with_receipt(frame.message.as_ref()).await?);
        self.sent_bytes = stream.sent_bytes();
        self.pacer.lets_go(picture.display, Instant::now());
        self.captures.retain(|waiting| waiting.display != picture.display);
        self.captures.push(picture);
        self.source = Some(picture.source);
        if video_service::presentation_trace_enabled() {
            let state = self.pacer.describe(picture.display, interval());
            self.trace(&format!("enqueued bytes={bytes} {state}"), picture.display, picture.generation);
        }
        Ok(())
    }

    /// Returns when the system has taken a picture. If this future is dropped before, nothing is lost.
    pub(super) async fn written(&mut self) -> ResultType<()> {
        let Some(oldest) = self.writing.front_mut() else {
            return std::future::pending().await;
        };
        let written = oldest.await;
        self.writing.pop_front();
        written.map_err(|_| hbb_common::anyhow::anyhow!("video writer retired before exact completion"))??;
        self.pacer.written();
        Ok(())
    }

    /// Returns whether this was the receipt that had to come next. Any other one says at most what the decoder has taken.
    pub(super) fn receipt(&mut self, source: Option<VideoSource>, receipt: &VideoFrameReceipt) -> bool {
        let Ok(display) = usize::try_from(receipt.display) else {
            return false;
        };
        if source.is_none() || source != self.source {
            return false;
        }
        let now = Instant::now();
        let expected = receipt.generation != 0 && self.pacer.receipt(display, receipt.generation, now);
        if receipt.taken != 0 {
            self.pacer.taken(display, receipt.taken, receipt.taken == receipt.generation, now);
        }
        if let (true, Some(source)) = (expected, source) {
            video_service::video_frame_arrived(source, display, receipt.generation, self.connection_id);
            self.trace("complete", display, receipt.generation);
        }
        expected
    }

    /// The rate that the viewer's decoders can follow, if it is another one than before.
    pub(super) fn new_decoder_rate(&mut self) -> Option<u32> {
        let rate = self.pacer.decoder_rate(Instant::now()).map_or(u32::MAX, |rate| rate.max(1.0) as u32);
        (std::mem::replace(&mut self.decoder_rate, rate) != rate).then_some(rate)
    }

    /// How many bytes the line carries in a second, if that is clearly another number than before, and whether it carries no more.
    pub(super) fn new_line_speed(&mut self) -> Option<(f32, bool)> {
        let (speed, is_most) = (self.pacer.bytes_per_second(Instant::now())?, self.pacer.is_most());
        let is_new = self.line_speed.map_or(true, |(before, was_most)| is_most != was_most || (speed - before).abs() > before / 8.0);
        is_new.then(|| *self.line_speed.insert((speed, is_most)))
    }

    /// Returns whether this was the answer to a question of the pacer, and not to a latency probe.
    pub(super) fn answer(&mut self, answer: &TestDelay) -> bool {
        !answer.from_client && self.pacer.answer(answer.time, Instant::now())
    }

    /// A message of so many bytes has come from the viewer.
    pub(super) fn has_arrived(&mut self, bytes: usize) {
        if bytes as u64 > SMALL {
            self.last_upload = Some(Instant::now());
        }
    }

    /// When something else that takes long was on the line for the last time, such as a part of a clip, and what the rate control has
    /// to know about the pictures beside it.
    pub(super) fn beside_other_data(&self) -> (Option<Instant>, BesideOtherData) {
        let now = Instant::now();
        if self.last_upload > self.pacer.last_other_data(now) {
            // The answers of the viewer wait behind it, and that says nothing about the way of the pictures. What they take themselves
            // is measured with their receipts, which come one behind the other.
            let is_full = self.pacer.load(interval(), now) > FULL_LINE;
            let held_back = if is_full { self.pacer.held_back(now) } else { 0.0 };
            return (self.last_upload, BesideOtherData { held_back, ..Default::default() });
        }
        let beside = BesideOtherData {
            held_back: self.pacer.held_back(now),
            share: self.pacer.share(now) as _,
            rate: self.pacer.rate_beside_other_data(),
        };
        (self.pacer.last_other_data(now), beside)
    }

    /// How much of the line the pictures take, see `FramePacer`. It takes the interval from the caller, who holds the lock of
    /// the rate control.
    pub(super) fn load(&self, interval: Duration) -> f32 {
        self.pacer.load(interval, Instant::now())
    }

    fn trace(&self, event: &str, display: usize, generation: u64) {
        if video_service::presentation_trace_enabled() {
            log::info!(
                "RUSTDESK_PRESENTATION_TRACE stage=server-video-delivery connection={} event={event} source={:?} display={display} wire_generation={generation}",
                self.connection_id,
                self.source,
            );
        }
    }
}

/// The time between two pictures of a display.
fn interval() -> Duration {
    video_service::VIDEO_QOS.lock().unwrap().spf()
}

/// Waits until `time`, or for ever. A timer alone would be up to a millisecond late for a time that has come.
pub(super) async fn until(time: Option<Instant>) {
    match time {
        Some(time) if time <= Instant::now() => {}
        Some(time) => time::sleep_until(time).await,
        None => std::future::pending().await,
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests;
