//! Decides when the next picture may go to a viewer.
//!
//! What is sent cannot be taken back. If the host sends as fast as the system takes it, the pictures wait in the buffers of
//! the network, and the viewer falls further and further behind while its input still works. If it waits for the receipt of
//! each picture, there is only one in each round trip. So as many are under way as the way to the viewer holds without a
//! queue. For that the pacer has to know two things:
//!
//! - *How long the way is.* A frame that comes late can mean a longer way or a slower line, and the wrong answer builds up a
//!   queue. So this is asked with a tiny message that the viewer sends back, just before a frame and only while nothing else
//!   of ours is under way. Receipts can only show that the way is shorter. The queue of another device counts as a part of the
//!   way, because we cannot empty it. When it goes, our own frames could take its place unseen. So the pacer rests for a
//!   moment now and then: if frames were waiting for each other, the next ones are faster.
//! - *How long the line is busy with a frame.* That is what a receipt took beyond the way, or beyond the receipt before it.
//!
//! A receipt says that a frame has arrived, and not that it is shown. The decoder of an old phone or a small computer can be
//! slower than the line, and then the frames would wait there. So the viewer also tells which ones its decoder has taken, and
//! only as many as it takes in a round trip are on their way or wait. The decoder takes the next one when the window has taken
//! the last picture, so a window that draws slowly counts as well. A viewer up to 1.4.7-hardened.6 does not tell this. It asks for
//! fewer frames when its decoder falls behind.

use hbb_common::tokio::time::{Duration, Instant};
use std::collections::{BTreeMap, VecDeque};

/// Of one display. After a stall all of them arrive at once, and a viewer lets this many wait for its decoder.
const MOST_FRAMES: usize = 8;
/// With so many it begins beside a paste, if nothing is known about how fast the line is. There may be one more after each that
/// has taken no longer than the way and this, and one less after each other one. A paste can go on for hours.
const FIRST_BESIDE_OTHER_DATA: usize = 3;
const IN_TIME: Duration = Duration::from_millis(150);
/// Of all bytes in the last seconds. Somebody waits for the end of the paste, and somebody looks at the picture. So the pictures get
/// more than `FIRST_BESIDE_OTHER_DATA` of them take only up to this, and give something back above the second one.
const SHARE_BESIDE_OTHER_DATA: [f64; 2] = [0.33, 0.4];
const SHARE_OVER: Duration = Duration::from_secs(2);
/// Of all displays, unless it is a single frame. 100 Mbit/s over 250 ms hold 3 MiB, and large frames overlap.
const MOST_BYTES: usize = 8 * 1024 * 1024;
/// Of all displays, that the system has not taken yet. They wait among keys, probes and sound, and sound is dropped when 64
/// messages wait (`tcp::moving`). On a line that carries them, the system takes each at once.
const MOST_UNWRITTEN: usize = 8;
/// How long a frame may wait for those before it. Without any wait, the line would stand still after each small mistake.
const QUEUE: Duration = Duration::from_millis(30);
/// A frame that takes this much longer than the fastest one is late. If all are for a while, the way may have become longer.
const LATE: Duration = Duration::from_millis(30);
const LATE_FOR: Duration = Duration::from_millis(500);
/// A frame that takes longer than this, and four times as long as its size explains, was held up by a pause of the network. The
/// next one tells how fast the line is now.
const PAUSE: Duration = Duration::from_secs(1);
/// What frames have told about the speed of the line.
const KNOWN_FOR: Duration = Duration::from_secs(5);
/// An answer that comes so fast while a clip or a file is on the line tells more than nothing.
const SOON: Duration = Duration::from_millis(1_000);
const MEASURE_EVERY: Duration = Duration::from_secs(1);
/// A rest shows whether the way is shorter than it seems, and then it is measured. That is more likely while it is new.
const REST: Duration = Duration::from_millis(50);
const REST_EVERY: Duration = Duration::from_millis(1_500);
const REST_LATER_EVERY: Duration = Duration::from_secs(10);
const NEW_FOR: Duration = Duration::from_secs(10);
/// To measure the way, the line has to be empty for a round trip. If it had not changed, late frames are no doubt for so long.
const TRUSTED_FOR: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Opening {
    Now,
    /// Or earlier, as `Later`.
    At(Instant),
    /// When a receipt has come, or the system has taken a frame.
    Later,
}

/// A decoder that was never seen busy for so long may be twice as fast. The longer, the more: after three times this, 28 times.
const MAYBE_FASTER_AFTER: Duration = Duration::from_millis(1_500);
/// One slow frame may be a pause of that computer, so no decoder counts as more than four times as slow for it, or as this.
const NOT_SLOW: Duration = Duration::from_millis(10);
/// Nobody watches a display whose frames were taken longer ago, or it does not change. Then it does not matter how slow it is.
const IN_USE: Duration = Duration::from_secs(1);
/// Windows draw with their screen, so a frame can take so long on a fast computer as well.
const A_SCREEN: Duration = Duration::from_millis(20);
/// If each frame takes longer than this, one that waits makes the picture noticeably older. So the rate stays a little below what
/// the decoder could do.
const WORTH_A_RESERVE: Duration = Duration::from_millis(40);

/// The decoder of a display, as far as the viewer tells.
#[derive(Default)]
struct Decoder {
    /// What it has not taken yet, on the way or there.
    waiting: VecDeque<u64>,
    /// How many it has taken so far.
    taken: usize,
    last_taken: Option<Instant>,
    /// How long it was busy with a frame when a frame had to wait for it the last time.
    busy: Duration,
    was_busy: Option<Instant>,
}

impl Decoder {
    /// How long it is busy with a frame. If no frame has to wait, it needs less than was seen, but nobody can see how much.
    /// So this becomes shorter until the frames come too fast for it again.
    fn busy(&self, now: Instant) -> Duration {
        let idle = self.was_busy.map_or(Duration::ZERO, |then| now.saturating_duration_since(then));
        self.busy.div_f64(1.0 + (idle.as_secs_f64() / MAYBE_FASTER_AFTER.as_secs_f64()).powi(3))
    }

    fn is_in_use(&self, now: Instant) -> bool {
        !self.waiting.is_empty() || self.last_taken.map_or(false, |last| now < last + IN_USE)
    }
}

struct UnderWay {
    display: usize,
    generation: u64,
    bytes: usize,
    sent: Instant,
    // Both have to come, in any order: a receipt alone may be a lie, and the frame still in our memory.
    written: bool,
    received: Option<Instant>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Way {
    /// It has changed. When all frames have arrived, it is measured.
    Unknown,
    /// What goes behind the question does not delay its answer, so the former number may go, or one frame of each display at
    /// the beginning. A viewer that never answers stays at that.
    Asked,
    Known,
}

/// No frame goes before `ends`. So many from after it tell what it has shown, because a large one can be slow.
struct Rest {
    ends: Instant,
    round_trip_before: Duration,
    frames_to_come: usize,
}

/// Whether other data of ours, such as a clip, can be under way. It would be measured as well.
#[derive(Clone, Copy, Eq, PartialEq)]
enum OtherData {
    None,
    Sent,
    /// The answer to a question from after it tells that it has arrived.
    Asked,
}

/// When frames of a display could have been made and had to wait.
#[derive(Default)]
struct Waits {
    since: Option<Instant>,
    /// Those times in the last second that are over.
    ended: VecDeque<(Instant, Instant)>,
}

/// The pictures that are on their way to one viewer.
pub(super) struct FramePacer {
    under_way: VecDeque<UnderWay>,
    decoders: BTreeMap<usize, Decoder>,
    /// Whether the viewer tells what its decoders take.
    tells_taken: bool,
    way: Way,
    /// The way was measured beside a paste, and nobody knows how fast the line is, until so many frames have arrived without
    /// anything beside them.
    beside_other_data: usize,
    /// How many frames of a display may be under way until then.
    most_beside: usize,
    round_trip: Duration,
    /// What the fastest frame has taken since the way was measured.
    fastest: Duration,
    question: Option<(i64, Instant)>,
    last_question: i64,
    measured: Option<Instant>,
    /// Since when the way is as long as it is, or longer than before.
    new_since: Option<Instant>,
    rest: Option<Rest>,
    next_rest: Option<Instant>,
    other_data: OtherData,
    /// When the last of it had arrived.
    other_data_until: Option<Instant>,
    /// A frame that was sent before this may have waited for other data, or for the end of a pause.
    held_up_until: Option<Instant>,
    last_receipt: Option<Instant>,
    late_since: Option<Instant>,
    no_doubt_before: Option<Instant>,
    /// What a frame has taken beside other data, from sending to the receipt.
    took_beside: Option<f64>,
    waits: BTreeMap<usize, Waits>,
    /// The frames that went in the last seconds: when, of which display, and how large. And other data.
    went: VecDeque<(Instant, usize, usize)>,
    other_data_went: VecDeque<(Instant, usize)>,
    /// The frames that arrived in the last second: when, of which display, and how long the line was busy with each.
    recent: VecDeque<(Instant, usize, Duration)>,
    // Sums over the last frames, in which each older one counts less.
    frames: f64,
    bytes: f64,
    /// From sending to the receipt.
    took: f64,
    /// What of that the line was busy with the frame itself.
    busy: f64,
    /// So many bytes in so many seconds: what the line carries at least, for whoever wants to send more. Small frames are through it
    /// faster than anybody can see. So they say nothing about it, unless it has become slow.
    carries: (f64, f64),
}

impl Default for FramePacer {
    fn default() -> Self {
        Self {
            under_way: VecDeque::new(),
            decoders: BTreeMap::new(),
            tells_taken: false,
            way: Way::Unknown,
            beside_other_data: 0,
            most_beside: FIRST_BESIDE_OTHER_DATA,
            round_trip: Duration::ZERO,
            fastest: Duration::MAX,
            question: None,
            last_question: 0,
            measured: None,
            new_since: None,
            rest: None,
            next_rest: None,
            other_data: OtherData::None,
            other_data_until: None,
            held_up_until: None,
            last_receipt: None,
            late_since: None,
            no_doubt_before: None,
            took_beside: None,
            waits: BTreeMap::new(),
            went: VecDeque::new(),
            other_data_went: VecDeque::new(),
            recent: VecDeque::new(),
            frames: 0.0,
            bytes: 0.0,
            took: 0.0,
            busy: 0.0,
            carries: (0.0, 0.0),
        }
    }
}

impl FramePacer {
    /// The session goes on with another connection. What was under way is gone, and the way is another one. The questions are
    /// counted on, because an answer from before may still come.
    pub(super) fn begin_anew(&mut self) {
        *self = Self { last_question: self.last_question, ..Self::default() };
    }

    /// When the next frame of this display may go. `interval` is the time between two of its frames.
    pub(super) fn opening(&self, display: usize, interval: Duration, now: Instant) -> Opening {
        if self.waits_for_decoder(display, interval, now) {
            return Opening::Later;
        }
        if self.under_way.is_empty() {
            return Opening::Now;
        }
        let of_display = self.under_way.iter().filter(|frame| frame.display == display).count();
        let most = match self.way {
            Way::Unknown => 0,
            Way::Asked | Way::Known => self.most_under_way(interval),
        };
        let bytes: usize = self.under_way.iter().map(|frame| frame.bytes).sum();
        let unwritten = self.under_way.iter().filter(|frame| !frame.written).count();
        if of_display >= most || bytes >= MOST_BYTES || unwritten >= MOST_UNWRITTEN {
            return Opening::Later;
        }
        let free = self.line_is_free().and_then(|free| free.checked_sub(QUEUE));
        let rested = self.rest.as_ref().map(|rest| rest.ends);
        match free.max(rested) {
            Some(time) if time > now => Opening::At(time),
            _ => Opening::Now,
        }
    }

    /// Something else goes to the viewer that takes the line longer than a key or a probe does.
    pub(super) fn sends_other_data(&mut self, bytes: usize, now: Instant) {
        self.other_data = OtherData::Sent;
        self.other_data_went.push_back((now, bytes));
        while self.other_data_went.front().map_or(false, |(sent, _)| *sent + SHARE_OVER <= now) {
            self.other_data_went.pop_front();
        }
    }

    /// How much of all that went in the last seconds was pictures.
    pub(super) fn share(&self, now: Instant) -> f64 {
        let [pictures, other] = self.went_lately(now);
        pictures as f64 / (pictures + other).max(1) as f64
    }

    /// The bytes of the pictures and of the other data.
    fn went_lately(&self, now: Instant) -> [usize; 2] {
        [
            self.went.iter().filter(|(sent, ..)| now < *sent + SHARE_OVER).map(|(.., bytes)| bytes).sum(),
            self.other_data_went.iter().filter(|(sent, _)| now < *sent + SHARE_OVER).map(|(_, bytes)| bytes).sum(),
        ]
    }

    /// The next frame of this display could be made, `interval` after the last one, but may not go yet.
    pub(super) fn holds_back(&mut self, display: usize, interval: Duration, now: Instant) {
        let Some(sent) = self.went.iter().rev().find(|(_, of, _)| *of == display).map(|(sent, ..)| *sent) else {
            return;
        };
        let waits = self.waits.entry(display).or_default();
        if waits.since.is_none() && now > sent + interval {
            waits.since = Some(sent + interval);
        }
    }

    /// The next frame of this display may go as soon as there is one.
    pub(super) fn lets_go(&mut self, display: usize, now: Instant) {
        let Some(waits) = self.waits.get_mut(&display) else { return };
        if let Some(since) = waits.since.take() {
            waits.ended.push_back((since, now));
        }
        while waits.ended.front().map_or(false, |(_, end)| *end + Duration::from_secs(1) <= now) {
            waits.ended.pop_front();
        }
    }

    /// For how much of the last second frames had to wait that would have waited less if they were smaller. Of the display where that
    /// was the most. A display on which nothing changes is not held back, however few frames of it go. And if all of them use less
    /// than half of their part of the line, as with somebody who types, they wait for the paste and not for each other.
    pub(super) fn held_back(&self, now: Instant) -> f32 {
        if self.share(now) < SHARE_BESIDE_OTHER_DATA[0] / 2.0 {
            return 0.0;
        }
        let begin = now.checked_sub(Duration::from_secs(1)).unwrap_or(now);
        let shares = self.waits.values().map(|waits| {
            let ongoing = waits.since.map(|since| (since, now));
            let times = waits.ended.iter().copied().chain(ongoing);
            times.map(|(from, to)| to.saturating_duration_since(from.max(begin)).as_secs_f32()).sum::<f32>()
        });
        shares.fold(0.0, f32::max)
    }

    /// How many frames of a display can go in a second beside other data. `None` if none has arrived beside it yet.
    pub(super) fn rate_beside_other_data(&self) -> Option<f32> {
        self.took_beside.map(|took| self.most_beside as f32 / took.max(0.001) as f32)
    }

    /// How long the line is busy with so many bytes, rather too long than too short, for whoever wants to send more. `None` if nobody
    /// knows it now: no frames have arrived in the last seconds, or something else is on the line as well.
    pub(super) fn time_for(&self, bytes: usize, now: Instant) -> Option<Duration> {
        let is_fresh = self.recent.back().map_or(false, |(arrived, ..)| now < *arrived + KNOWN_FOR);
        let is_known = is_fresh && self.carries.0 > 0.0 && !self.is_beside_other_data();
        is_known.then(|| Duration::from_secs_f64(self.carries.1 * bytes as f64 / self.carries.0))
    }

    /// How many bytes the line carries in a second, rather too few than too many. Beside a paste that is what both have taken lately, if
    /// it has gone on for so long: a short clip fills no line.
    pub(super) fn bytes_per_second(&self, now: Instant) -> Option<f32> {
        if self.is_beside_other_data() {
            let begun = self.other_data_went.front().map_or(false, |(sent, _)| *sent + SHARE_OVER * 3 / 4 <= now);
            let goes_on = self.other_data_went.back().map_or(false, |(sent, _)| now < *sent + SHARE_OVER / 4);
            return (begun && goes_on).then(|| self.went_lately(now).iter().sum::<usize>() as f32 / SHARE_OVER.as_secs_f32());
        }
        const MANY: usize = 1_000_000;
        self.time_for(MANY, now).map(|time| MANY as f32 / time.as_secs_f32().max(0.001))
    }

    /// Whether the line carries no more than that. A fast one is seldom busy for long enough to tell.
    pub(super) fn is_most(&self) -> bool {
        self.is_beside_other_data() || self.carries.1 > LATE.as_secs_f64()
    }

    /// When something else was on the line for the last time.
    pub(super) fn last_other_data(&self, now: Instant) -> Option<Instant> {
        match self.other_data {
            OtherData::None => self.other_data_until,
            OtherData::Sent | OtherData::Asked => Some(now),
        }
    }

    /// A frame goes to the writer now. If this returns a number, a `TestDelay` with it as `time` has to go before.
    pub(super) fn send(&mut self, display: usize, generation: u64, bytes: usize, now: Instant) -> Option<i64> {
        let due = self.measured.map_or(true, |measured| now >= measured + MEASURE_EVERY);
        let ask = self.question.is_none()
            && match self.other_data {
                OtherData::None => self.under_way.is_empty() && (self.way != Way::Known || due),
                OtherData::Sent | OtherData::Asked => true,
            };
        if ask {
            if self.other_data != OtherData::None {
                self.other_data = OtherData::Asked;
            }
            // The latency probe counts upwards from one.
            self.last_question -= 1;
            self.question = Some((self.last_question, now));
            if self.way == Way::Unknown {
                self.way = Way::Asked;
            }
        }
        self.under_way.push_back(UnderWay { display, generation, bytes, sent: now, written: false, received: None });
        self.went.push_back((now, display, bytes));
        while self.went.front().map_or(false, |(sent, ..)| *sent + SHARE_OVER <= now) {
            self.went.pop_front();
        }
        let waiting = &mut self.decoders.entry(display).or_default().waiting;
        waiting.push_back(generation);
        if waiting.len() > MOST_FRAMES * 2 {
            // The viewer tells nothing.
            waiting.pop_front();
        }
        ask.then_some(self.last_question)
    }

    /// The system has taken the oldest frame that it had not taken before.
    pub(super) fn written(&mut self) {
        if let Some(frame) = self.under_way.iter_mut().find(|frame| !frame.written) {
            frame.written = true;
        }
        self.settle();
    }

    /// Returns whether this was the receipt that had to come next.
    pub(super) fn receipt(&mut self, display: usize, generation: u64, now: Instant) -> bool {
        let next = self.under_way.iter_mut().find(|frame| frame.received.is_none());
        let Some(frame) = next.filter(|frame| (frame.display, frame.generation) == (display, generation)) else {
            return false;
        };
        frame.received = Some(now);
        self.settle();
        true
    }

    /// The decoder of this display has taken the frame `generation` and all before it. `at_once` means that it did so when that
    /// frame arrived, so it had been idle.
    pub(super) fn taken(&mut self, display: usize, generation: u64, at_once: bool, now: Instant) {
        self.tells_taken = true;
        let Some(decoder) = self.decoders.get_mut(&display) else { return };
        let before = decoder.waiting.len();
        decoder.waiting.retain(|waiting| *waiting > generation);
        let taken = before - decoder.waiting.len();
        if taken == 0 {
            return;
        }
        // Before the first frame a decoder is made, and that takes its time as well.
        let is_measured = decoder.taken > 1 && !at_once;
        let is_new = decoder.taken < 10;
        decoder.taken += taken;
        if let Some(last) = decoder.last_taken.replace(now).filter(|_| is_measured) {
            // The frame had to wait, so the decoder was busy with the last one all the time.
            let took = now.saturating_duration_since(last) / taken as u32;
            let before = decoder.busy(now);
            decoder.busy = match decoder.was_busy {
                None if is_new => took,
                _ => (before + took.min(before.max(NOT_SLOW) * 4)) / 2,
            };
            decoder.was_busy = Some(now);
        }
    }

    /// How many frames per second the slowest decoder can follow, if that is known. All viewers get the same frames, so more
    /// of them would only be lost for this one, and each loss costs all a key frame.
    pub(super) fn decoder_rate(&self, now: Instant) -> Option<f32> {
        let in_use = self.decoders.values().filter(|decoder| decoder.is_in_use(now));
        let busy = in_use.map(|decoder| decoder.busy(now)).max().filter(|busy| *busy > A_SCREEN)?;
        let reserve = busy.saturating_sub(WORTH_A_RESERVE) / 9;
        self.tells_taken.then(|| 1.0 / (busy + reserve).as_secs_f32())
    }

    /// Whether as many frames as the decoder takes in a round trip are on their way to it or wait there. At the beginning nobody
    /// knows how fast it is, so each frame that it takes lets one more follow.
    fn waits_for_decoder(&self, display: usize, interval: Duration, now: Instant) -> bool {
        let decoder = self.decoders.get(&display).filter(|_| self.tells_taken);
        decoder.map_or(false, |decoder| {
            let busy = decoder.busy(now);
            let mut most = self.held_by_the_way(interval.max(busy));
            if self.is_beside_other_data() && busy <= interval {
                // It keeps up. What it has not taken yet is on the way, behind the paste.
                most = most.max(self.most_beside);
            }
            decoder.waiting.len() >= most.min(decoder.taken + 1)
        })
    }

    fn settle(&mut self) {
        while self.under_way.front().map_or(false, |frame| frame.written && frame.received.is_some()) {
            let Some(frame) = self.under_way.pop_front() else { return };
            let Some(received) = frame.received else { return };
            if self.way == Way::Known {
                self.learn_from(&frame, received);
            }
            self.last_receipt = Some(received);
        }
    }

    fn learn_from(&mut self, frame: &UnderWay, received: Instant) {
        let took = received.saturating_duration_since(frame.sent);
        let start = self.line_starts(frame, self.line_was_free());
        let beyond = received.saturating_duration_since(start + self.round_trip);
        self.fastest = self.fastest.min(took);
        self.round_trip = self.round_trip.min(took);
        if self.other_data != OtherData::None
            || self.held_up_until.map_or(false, |end| frame.sent < end)
        {
            // So it is not late, and the line not slow.
            self.late_since = None;
            if self.is_beside_other_data() {
                let seconds = took.as_secs_f64();
                self.took_beside = Some(self.took_beside.map_or(seconds, |before| before * 0.875 + seconds * 0.125));
                let (in_time, share) = (took <= self.round_trip + IN_TIME, self.share(received));
                let [enough, too_much] = SHARE_BESIDE_OTHER_DATA;
                if !in_time || share > too_much {
                    self.most_beside = (self.most_beside - 1).max(FIRST_BESIDE_OTHER_DATA);
                } else if share < enough {
                    self.most_beside = (self.most_beside + 1).min(MOST_FRAMES);
                }
            }
            return;
        }
        if self.frames > 0.0 && beyond > PAUSE.max(self.busy_with(frame.bytes) * 4) {
            self.held_up_until = Some(received);
            self.late_since = None;
            self.forget_the_line();
            return;
        }
        if took <= self.fastest + LATE {
            self.late_since = None;
        } else if received >= *self.late_since.get_or_insert(received) + LATE_FOR.max(self.round_trip * 2)
            && self.no_doubt_before.map_or(true, |end| received >= end)
        {
            self.way = Way::Unknown;
        }
        self.beside_other_data = self.beside_other_data.saturating_sub(1);
        const KEPT: f64 = 0.875;
        // A line that was free is late now and then without being slow. In a row of frames that does not add up.
        let busy = if start > frame.sent { beyond } else { beyond.saturating_sub(LATE) };
        self.frames = self.frames * KEPT + 1.0;
        self.bytes = self.bytes * KEPT + frame.bytes as f64;
        self.took = self.took * KEPT + took.as_secs_f64();
        self.busy = self.busy * KEPT + busy.as_secs_f64();
        let (bytes, seconds) = (frame.bytes as f64, beyond.max(LATE).as_secs_f64());
        if beyond > LATE {
            self.carries = (self.carries.0 * KEPT + bytes, self.carries.1 * KEPT + seconds);
        } else if bytes * self.carries.1 >= self.carries.0 * seconds {
            self.carries = (bytes, seconds);
        }
        self.recent.push_back((received, frame.display, busy));
        while self.recent.front().map_or(false, |(arrived, ..)| *arrived + Duration::from_secs(1) < received) {
            self.recent.pop_front();
        }
        self.rest_now_and_then(frame.sent, received);
    }

    /// The viewer has sent a `TestDelay` back. Returns whether it was the answer to our question.
    pub(super) fn answer(&mut self, number: i64, now: Instant) -> bool {
        let Some((_, asked)) = self.question.filter(|(asked, _)| *asked == number) else {
            return false;
        };
        self.question = None;
        if self.other_data != OtherData::None {
            // This was no measurement. If more has gone since the question, the next one asks for that.
            if self.other_data == OtherData::Asked {
                self.other_data = OtherData::None;
                self.other_data_until = Some(now);
                self.held_up_until = Some(now);
                if self.way == Way::Asked {
                    self.way = Way::Unknown;
                }
            } else if self.way == Way::Asked && now.saturating_duration_since(asked) < SOON {
                // A paste can go on for hours, and only so much of it is on the line that little waits there. The way is no longer
                // than this, and each receipt can show that it is shorter. That is better than one frame in each round trip.
                self.round_trip = now.saturating_duration_since(asked);
                self.fastest = Duration::MAX;
                self.way = Way::Known;
                self.beside_other_data = 3;
                self.most_beside = FIRST_BESIDE_OTHER_DATA;
            }
            return true;
        }
        let before = self.measured.map(|_| self.round_trip + LATE);
        self.measured = Some(now);
        self.beside_other_data = 0;
        self.round_trip = now.saturating_duration_since(asked);
        if before.map_or(true, |before| self.round_trip > before) {
            self.new_since = Some(now);
        }
        self.next_rest = Some(self.rest_after(now));
        if self.way != Way::Known {
            if before.map_or(false, |before| self.round_trip <= before) {
                self.no_doubt_before = Some(now + TRUSTED_FOR);
            }
            // What a longer way took had counted as the time of a slow line.
            self.forget_the_line();
            self.late_since = None;
            self.fastest = Duration::MAX;
            self.way = Way::Known;
        }
        true
    }

    /// Begins a rest when it is time for one, or looks at what it has shown.
    fn rest_now_and_then(&mut self, sent: Instant, now: Instant) {
        if let Some(rest) = self.rest.as_mut() {
            if sent < rest.ends {
                return;
            }
            rest.frames_to_come -= 1;
            let shorter = self.round_trip + LATE / 3 < rest.round_trip_before;
            if shorter {
                self.way = Way::Unknown;
            }
            if shorter || rest.frames_to_come == 0 {
                self.rest = None;
                self.next_rest = Some(self.rest_after(now));
            }
        } else if self.next_rest.map_or(false, |next| now >= next) && self.other_data == OtherData::None {
            // First what waits now has to go. Only what comes on top can make a frame faster than the way seems to be.
            let waits = Duration::from_secs_f64(self.took / self.frames).saturating_sub(self.round_trip).min(REST * 4);
            self.rest = Some(Rest {
                ends: now + waits + self.round_trip.min(REST),
                round_trip_before: self.round_trip,
                frames_to_come: 3,
            });
        }
    }

    fn rest_after(&self, now: Instant) -> Instant {
        let is_new = self.new_since.map_or(false, |since| now < since + NEW_FOR);
        now + if is_new { REST_EVERY } else { REST_LATER_EVERY }
    }

    /// How many frames of a display are sent until the receipt of the first one, if it takes as long as usual. A queue makes it
    /// take longer, so no more than one interval beyond the round trip counts. Half an interval is for the encoder: the capture
    /// of a frame begins when it could be sent, and not when it is ready.
    fn held_by_the_way(&self, interval: Duration) -> usize {
        let interval = interval.as_secs_f64().max(0.001);
        let way = self.round_trip.as_secs_f64();
        let took = if self.frames > 0.0 { (self.took / self.frames).clamp(way, way + interval) } else { way };
        ((took / interval + 0.5).ceil() as usize).clamp(1, MOST_FRAMES)
    }

    fn most_under_way(&self, interval: Duration) -> usize {
        match self.is_beside_other_data() {
            // The paste takes what the pictures leave. If fewer of them were under way because fewer are made, even fewer could go.
            true => self.most_beside,
            false => self.held_by_the_way(interval),
        }
    }

    fn is_beside_other_data(&self) -> bool {
        self.beside_other_data > 0 || self.other_data != OtherData::None
    }

    /// For the trace: why no more frames of this display are under way.
    pub(super) fn describe(&self, display: usize, interval: Duration) -> String {
        let under_way = self.under_way.iter().filter(|frame| frame.display == display).count();
        let way = match self.way {
            Way::Unknown => "unknown",
            Way::Asked => "asked",
            Way::Known => "known",
        };
        format!(
            "under_way={under_way} most={} interval_ms={} way={way} round_trip_ms={} beside={} at_the_decoder={}",
            self.most_under_way(interval), interval.as_millis(), self.round_trip.as_millis(), self.other_data != OtherData::None,
            self.decoders.get(&display).map_or(0, |decoder| decoder.waiting.len()),
        )
    }

    /// How long the line needs for so many bytes.
    fn busy_with(&self, bytes: usize) -> Duration {
        if self.bytes > 0.0 {
            Duration::from_secs_f64(self.busy * bytes as f64 / self.bytes)
        } else {
            Duration::ZERO
        }
    }

    fn forget_the_line(&mut self) {
        (self.frames, self.bytes, self.took, self.busy, self.carries) = (0.0, 0.0, 0.0, 0.0, (0.0, 0.0));
        self.recent.clear();
    }

    /// How much of the line the pictures take, measured over the last second. If it was hardly ever free, it may not carry
    /// them. Then this is how much they would take at the wanted rate, and can be more than one.
    pub(super) fn load(&self, interval: Duration, now: Instant) -> f32 {
        let recent = || self.recent.iter().filter(|(arrived, ..)| now < *arrived + Duration::from_secs(1));
        let busy = recent().map(|(_, _, busy)| busy.as_secs_f32()).sum::<f32>();
        if busy < 0.8 {
            return busy;
        }
        let mut displays: Vec<_> = recent().map(|(_, display, _)| *display).collect();
        displays.sort_unstable();
        displays.dedup();
        let wanted = (self.busy / self.frames.max(1.0)) as f32 * displays.len() as f32;
        busy.max(wanted / interval.as_secs_f32().max(0.001))
    }

    /// When the line had carried the last frame that has arrived.
    fn line_was_free(&self) -> Option<Instant> {
        self.last_receipt.and_then(|receipt| receipt.checked_sub(self.round_trip))
    }

    /// When the line begins with a frame, if it is free from then on.
    fn line_starts(&self, frame: &UnderWay, free: Option<Instant>) -> Instant {
        free.map_or(frame.sent, |free| free.max(frame.sent))
    }

    /// When the line has carried everything that is under way.
    fn line_is_free(&self) -> Option<Instant> {
        self.under_way.iter().fold(self.line_was_free(), |free, frame| {
            Some(self.line_starts(frame, free) + self.busy_with(frame.bytes))
        })
    }
}

#[cfg(test)]
mod tests;
