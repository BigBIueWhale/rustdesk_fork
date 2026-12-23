use super::*;
use scrap::codec::{Part, Quality, BR_BALANCED, BR_BEST, BR_SPEED};
use std::{
    collections::VecDeque,
    sync::{Arc, Condvar, MutexGuard},
    time::{Duration, Instant},
};

/*
FPS adjust:
a. new user connected =>set to INIT_FPS
b. TestDelay receive => update user's fps according to network delay
    When network delay < DELAY_THRESHOLD_150MS, set minimum fps according to image quality, and increase fps;
    When network delay >= DELAY_THRESHOLD_150MS, set minimum fps according to image quality, and decrease fps;
c. second timeout / TestDelay receive => update real fps to the minimum fps from all users

ratio adjust:
a. user set image quality => update to the maximum ratio of the latest quality
b. 3 seconds timeout => update ratio according to network delay
    When network delay < DELAY_THRESHOLD_150MS, increase ratio, max 150kbps;
    When network delay >= DELAY_THRESHOLD_150MS, decrease ratio;

adjust between FPS and ratio:
    When network delay < DELAY_THRESHOLD_150MS, fps is always higher than the minimum fps, and ratio is increasing;
    When network delay >= DELAY_THRESHOLD_150MS, fps is always lower than the minimum fps, and ratio is decreasing;

delay:
    use delay minus RTT as the actual network delay
*/

// Constants
pub const FPS: u32 = 30;
pub const MIN_FPS: u32 = 1;
pub const MAX_FPS: u32 = 120;
pub const INIT_FPS: u32 = 15;

// Bitrate ratio constants for different quality levels
const BR_MAX: f32 = 40.0; // 2000 * 2 / 100
const BR_MIN: f32 = 0.2;
const BR_MIN_HIGH_RESOLUTION: f32 = 0.1; // For high resolution, BR_MIN is still too high, so we set a lower limit
const MAX_BR_MULTIPLE: f32 = 1.0;

const HISTORY_DELAY_LEN: usize = 2;
const ADJUST_RATIO_INTERVAL: usize = 3; // Adjust quality ratio every 3 seconds
const DYNAMIC_SCREEN_THRESHOLD: usize = 2; // Allow increase quality ratio if encode more than 2 times in one second
const DELAY_THRESHOLD_150MS: u32 = 150; // 150ms is the threshold for good network condition

/// The line is busy with a part of a resting picture for so long, and then free for as long.
pub(super) const PART_TAKES: Duration = Duration::from_millis(100);
/// Bytes a second, as long as nothing has arrived. That is 1 Mbit/s.
const UNKNOWN_LINE: f32 = 125_000.0;

/// At four fifths of a line there is no more to gain.
pub(super) const FULL_LINE: f32 = 0.8;

/// What a viewer's `FramePacer` tells while a clip or a file is on the line as well.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct BesideOtherData {
    /// For how much of the last second a picture could have been made and had to wait.
    pub(super) held_back: f32,
    /// How much of all that went in the last seconds was pictures.
    pub(super) share: f32,
    /// How many pictures of a display can go in a second, if that is known.
    pub(super) rate: Option<f32>,
}

#[derive(Default, Debug, Clone)]
struct UserDelay {
    pending_delay: Option<u32>,
    delay_history: VecDeque<u32>,
    fps: Option<u32>,
    rtt_calculator: RttCalculator,
    /// How much of the line the pictures would take. Above one, it cannot carry them. `FramePacer` tells it, and lets no delay
    /// arise that could be measured.
    line_load: f32,
    /// The last probe was on the line together with a clip or a file of ours. Then the delays above are from before that.
    beside_other_data: Option<BesideOtherData>,
    quick_increase_fps_count: usize,
    increase_fps_count: usize,
}

impl UserDelay {
    fn add_delay(&mut self, delay: u32) {
        self.rtt_calculator.update(delay);
        if self.delay_history.len() >= HISTORY_DELAY_LEN {
            self.delay_history.pop_front();
        }
        self.delay_history.push_back(delay);
    }

    // Completed delay average or outstanding-probe age, minus RTT.
    fn avg_delay(&self) -> u32 {
        let len = self.delay_history.len();
        let measured_delay = if len > 0 {
            let total: u64 = self.delay_history.iter().map(|&delay| u64::from(delay)).sum();
            (total / len as u64) as u32
        } else {
            DELAY_THRESHOLD_150MS
        };
        let delay = measured_delay.max(self.pending_delay.unwrap_or_default());
        let delay = match self.rtt_calculator.get_rtt() {
            Some(rtt) => delay.saturating_sub(rtt),
            None => delay,
        };
        delay.max((self.line_load / FULL_LINE * DELAY_THRESHOLD_150MS as f32) as u32)
    }
}

// User session data structure
#[derive(Default, Debug, Clone)]
struct UserData {
    auto_adjust_fps: Option<u32>, // reserve for compatibility
    custom_fps: Option<u32>,
    /// What its decoders can follow, as `FramePacer` measures it.
    decoder_fps: Option<u32>,
    /// How many bytes its line carries in a second, from there as well.
    line_speed: Option<f32>,
    /// The same, if it is known to carry no more.
    line_is_full: Option<f32>,
    delay: UserDelay,
    record: bool,
    silent: bool,
}

impl UserData {
    fn requested_fps(&self) -> u32 {
        let mut fps = self.custom_fps.unwrap_or(FPS);
        if let Some(auto_adjust_fps) = self.auto_adjust_fps {
            if fps == 0 || auto_adjust_fps < fps {
                fps = auto_adjust_fps;
            }
        }
        fps
    }

    /// What it can follow of that. The rate for its line is learned slowly, so it does not depend on this: a decoder is slow for a
    /// moment at each beginning.
    fn followed_fps(&self) -> u32 {
        match (self.requested_fps(), self.decoder_fps) {
            (fps, Some(decoder_fps)) if fps == 0 || decoder_fps < fps => decoder_fps,
            (fps, _) => fps,
        }
    }
}

#[derive(Default, Debug, Clone)]
pub(super) struct DisplayGeneration(Arc<()>);

#[derive(Debug)]
/// Encoded frames from one display and one uninterrupted adaptation epoch.
pub(super) struct DisplayActivity {
    display: DisplayGeneration,
    epoch: Arc<()>,
    send_counter: usize,
    second_instant: Instant,
}

impl DisplayActivity {
    pub(super) fn on_frame(&mut self) {
        self.send_counter = self.send_counter.saturating_add(1)
            .min(ADJUST_RATIO_INTERVAL * DYNAMIC_SCREEN_THRESHOLD);
    }

    #[cfg(test)]
    pub(super) fn elapse_for_test(&mut self, age: Duration) {
        self.second_instant = Instant::now().checked_sub(age).unwrap();
    }

    #[cfg(test)]
    pub(super) fn pending_for_test(&self) -> (usize, Instant) {
        (self.send_counter, self.second_instant)
    }
}

#[derive(Default, Debug, Clone)]
struct DisplayData {
    generation: DisplayGeneration,
    send_counter: usize, // Encoded frames, bounded by the dynamic-screen threshold
    support_changing_quality: bool,
    bitrate: u32,
}

// Main QoS controller structure
pub struct VideoQoS {
    fps: u32,
    rate_changed: Arc<Condvar>,
    ratio: f32,
    /// Before a paste began beside the pictures of a viewer. It stays after that until the quality has reached it again, because the next
    /// paste can begin before.
    ratio_before: Option<f32>,
    users: HashMap<i32, UserData>,
    // One current choice per live viewer, ordered by its latest request.
    qualities: Vec<(i32, Quality)>,
    displays: HashMap<String, DisplayData>,
    activity_epoch: Arc<()>,
    adjust_ratio_instant: Instant,
    abr_config: bool,
    new_user_instant: Instant,
}

impl Default for VideoQoS {
    fn default() -> Self {
        VideoQoS {
            fps: FPS,
            rate_changed: Arc::new(Condvar::new()),
            ratio: BR_BALANCED,
            ratio_before: None,
            users: Default::default(),
            qualities: Default::default(),
            displays: Default::default(),
            activity_epoch: Arc::new(()),
            adjust_ratio_instant: Instant::now(),
            abr_config: true,
            new_user_instant: Instant::now(),
        }
    }
}

// Basic functionality
impl VideoQoS {
    #[cfg(test)]
    pub(super) fn display_activity_for_test(&self, name: &str) -> Option<(usize, Instant)> {
        self.displays.get(name).map(|display| (display.send_counter, self.adjust_ratio_instant))
    }

    // Calculate seconds per frame based on current FPS
    pub fn spf(&self) -> Duration {
        Duration::from_secs_f32(1. / (self.fps() as f32))
    }

    pub(super) fn wait_for_next_frame(mut qos: MutexGuard<'_, Self>, frame_start: Instant) {
        let changed = qos.rate_changed.clone();
        loop {
            let remaining = qos.spf().saturating_sub(frame_start.elapsed());
            if remaining.is_zero() {
                return;
            }
            qos = changed.wait_timeout(qos, remaining).unwrap().0;
        }
    }

    // Get current FPS within valid range
    pub fn fps(&self) -> u32 {
        let fps = self.fps;
        if fps >= MIN_FPS && fps <= MAX_FPS {
            fps
        } else {
            FPS
        }
    }

    pub(super) fn set_display_bitrate(&mut self, name: &str, generation: &DisplayGeneration, bitrate: u32) -> bool {
        match self.displays.get_mut(name) {
            Some(display) if Arc::ptr_eq(&display.generation.0, &generation.0) => {
                display.bitrate = bitrate;
                true
            }
            _ => false,
        }
    }

    // The status protocol carries u32; adaptation uses the complete live total.
    pub fn bitrate(&self) -> u32 {
        self.total_bitrate().min(u128::from(u32::MAX)) as u32
    }

    fn total_bitrate(&self) -> u128 {
        self.displays.values().map(|display| u128::from(display.bitrate)).sum()
    }

    // Get current bitrate ratio with bounds checking
    pub fn ratio(&mut self) -> f32 {
        if self.ratio < BR_MIN_HIGH_RESOLUTION || self.ratio > BR_MAX {
            self.ratio = BR_BALANCED;
        }
        self.ratio
    }

    // Check if any user is in recording mode
    pub fn record(&self) -> bool {
        self.users.iter().any(|u| u.1.record)
    }

    pub(super) fn set_support_changing_quality(
        &mut self, name: &str, generation: &DisplayGeneration, support: bool,
    ) -> bool {
        let was_available = self.in_vbr_state();
        match self.displays.get_mut(name) {
            Some(display) if Arc::ptr_eq(&display.generation.0, &generation.0) => {
                display.support_changing_quality = support;
            }
            _ => return false,
        }
        if was_available != self.in_vbr_state() {
            self.retire_activity();
        }
        true
    }

    // Check if variable bitrate encoding is supported and enabled
    pub fn in_vbr_state(&self) -> bool {
        self.abr_config && self.displays.iter().all(|e| e.1.support_changing_quality)
    }
}

// User session management
impl VideoQoS {
    /// With these viewers, which have been there for a while, at this round trip.
    #[cfg(test)]
    /// One display, whose encoder follows the quality.
    pub(super) fn with_a_display(mut self) -> Self {
        let generation = self.new_display("monitor".to_owned());
        assert!(self.set_support_changing_quality("monitor", &generation, true));
        assert!(self.set_display_bitrate("monitor", &generation, 2_500));
        self
    }

    /// What happens every three seconds.
    #[cfg(test)]
    pub(super) fn adjusted_quality(&mut self, pictures: usize) -> f32 {
        let before = self.ratio;
        self.adjust_ratio(pictures >= ADJUST_RATIO_INTERVAL * DYNAMIC_SCREEN_THRESHOLD);
        for display in self.displays.values_mut() {
            display.bitrate = (display.bitrate as f32 * self.ratio / before).round() as u32;
        }
        self.ratio
    }

    #[cfg(test)]
    pub(super) fn settled(ids: impl Iterator<Item = i32>, round_trip_ms: u32) -> Self {
        let mut qos = Self::default();
        let ids: Vec<_> = ids.collect();
        for id in &ids {
            qos.on_connection_open(*id);
        }
        qos.new_user_instant = Instant::now().checked_sub(Duration::from_secs(2)).unwrap();
        for id in ids.iter().cycle().take(ids.len() * 60) {
            qos.user_network_delay(*id, round_trip_ms);
        }
        qos
    }

    // Initialize new user session
    pub fn on_connection_open(&mut self, id: i32) {
        let nobody_answers = self.users.iter().all(|(other, user)| *other == id || user.silent);
        self.users.insert(id, UserData::default());
        self.retire_quality(id);
        if nobody_answers {
            // The quality fell for a network that is gone, and says nothing about the one of this viewer.
            self.ratio = self.latest_quality().ratio();
            self.ratio_before = None;
        }
        let was_available = self.in_vbr_state();
        self.abr_config = Config::get_option("enable-abr") != "N";
        if was_available != self.in_vbr_state() {
            self.retire_activity();
        }
        self.new_user_instant = Instant::now();
        self.adjust_fps();
    }

    // Clean up user session
    pub fn on_connection_close(&mut self, id: i32) {
        self.users.remove(&id);
        self.retire_quality(id);
        if self.users.is_empty() {
            // Capture waiters still belong to the same controller across a reset.
            *self = Self { rate_changed: self.rate_changed.clone(), ..Default::default() };
            self.rate_changed.notify_all();
        } else {
            self.adjust_fps();
        }
    }

    fn retire_quality(&mut self, id: i32) {
        let previous = self.latest_quality();
        self.qualities.retain(|(owner, _)| *owner != id);
        let current = self.latest_quality();
        if current != previous {
            self.ratio = current.ratio();
            self.ratio_before = None;
        }
    }

    pub fn user_custom_fps(&mut self, id: i32, fps: u32) {
        if fps < MIN_FPS || fps > MAX_FPS {
            return;
        }
        if let Some(user) = self.users.get_mut(&id) {
            user.custom_fps = Some(fps);
            self.adjust_fps();
        }
    }

    pub fn user_auto_adjust_fps(&mut self, id: i32, fps: u32) {
        if fps < MIN_FPS || fps > MAX_FPS {
            return;
        }
        if let Some(user) = self.users.get_mut(&id) {
            user.auto_adjust_fps = Some(fps);
            self.adjust_fps();
        }
    }

    pub fn user_image_quality(&mut self, id: i32, image_quality: i32) {
        let convert_quality = |q: i32| -> Quality {
            if q == ImageQuality::Balanced.value() {
                Quality::Balanced
            } else if q == ImageQuality::Low.value() {
                Quality::Low
            } else if q == ImageQuality::Best.value() {
                Quality::Best
            } else {
                let b = ((q >> 8 & 0xFFF) * 2) as f32 / 100.0;
                Quality::Custom(b.clamp(BR_MIN, BR_MAX))
            }
        };

        if self.users.contains_key(&id) {
            let quality = convert_quality(image_quality);
            self.qualities.retain(|(owner, _)| *owner != id);
            self.qualities.push((id, quality));
            self.ratio = quality.ratio();
            // This is what counts now, also beside a paste.
            self.ratio_before = None;
        }
    }

    pub fn user_record(&mut self, id: i32, v: bool) {
        if let Some(user) = self.users.get_mut(&id) {
            user.record = v;
        }
    }

    /// A peer that no longer answers slows down the others only until this is known.
    pub fn user_silent(&mut self, id: i32, silent: bool) {
        if let Some(user) = self.users.get_mut(&id) {
            user.silent = silent;
            self.adjust_fps();
        }
    }

    pub fn user_decoder_rate(&mut self, id: i32, fps: u32) {
        if let Some(user) = self.users.get_mut(&id) {
            user.decoder_fps = Some(fps.max(MIN_FPS));
            self.adjust_fps();
        }
    }

    pub fn user_line_speed(&mut self, id: i32, bytes: f32) {
        if let Some(user) = self.users.get_mut(&id) {
            user.line_speed = Some(bytes);
        }
    }

    pub fn user_line_is_full(&mut self, id: i32, at: Option<f32>) {
        if let Some(user) = self.users.get_mut(&id) {
            user.line_is_full = at;
        }
    }

    /// How much of a resting picture may go now, so that a letter that is typed next does not wait longer than `PART_TAKES` for it on
    /// the slowest line. It becomes as sharp as the viewers have chosen, also if the line is too slow for a moving picture like that.
    pub(super) fn part(&self, is_still: bool) -> Part {
        let slowest = self.pacing_users().map(|user| user.line_speed.unwrap_or(UNKNOWN_LINE)).fold(f32::MAX, f32::min);
        let bytes = slowest * PART_TAKES.as_secs_f32() / self.displays.len().max(1) as f32;
        Part { quality: self.latest_quality().ratio(), bytes: bytes as usize, is_still }
    }

    /// How long after a part the next one may go. `None` if none may go now: beside a film that needs most of the line, a letter would wait
    /// behind both. And the film stands still in a part, which counts if the network allows only few pictures.
    pub(super) fn pause_after_part(&self, is_still: bool) -> Option<Duration> {
        let least = 2 * PART_TAKES;
        if is_still {
            return Some(least);
        }
        if self.pacing_users().any(|user| user.delay.line_load > 0.6) {
            return None;
        }
        // Beside a paste nobody knows how much of the line the pictures take.
        let is_shared = self.pacing_users().any(|user| user.delay.beside_other_data.is_some());
        Some((6 * self.spf()).max(if is_shared { 10 * PART_TAKES } else { least }))
    }

    pub fn user_line_load(&mut self, id: i32, load: f32) {
        if let Some(user) = self.users.get_mut(&id) {
            user.delay.line_load = load.min(100.0);
        }
    }

    /// The session goes on with another connection, and the way there is another one: what a round trip took on the old one
    /// says nothing about it.
    pub fn user_moved(&mut self, id: i32) {
        if let Some(user) = self.users.get_mut(&id) {
            // The paste goes on, too.
            user.delay = UserDelay { fps: user.delay.fps, beside_other_data: user.delay.beside_other_data, ..Default::default() };
            (user.line_speed, user.line_is_full) = (None, None);
        }
    }

    pub fn user_network_delay(&mut self, id: i32, delay: u32) {
        let sending_fps = self.fps.min(self.highest_fps());
        let target_ratio = self.latest_quality().ratio();

        // For bad network, small fps means quick reaction and high quality
        let (min_fps, normal_fps) = if target_ratio >= BR_BEST {
            (8, 16)
        } else if target_ratio >= BR_BALANCED {
            (10, 20)
        } else {
            (12, 24)
        };

        // Calculate minimum acceptable delay-fps product
        let dividend_ms = DELAY_THRESHOLD_150MS * min_fps;

        let mut adjust_ratio = false;
        if let Some(user) = self.users.get_mut(&id) {
            let highest_fps = user.requested_fps().clamp(MIN_FPS, MAX_FPS);
            let delay = delay.max(10);
            let old_avg_delay = user.delay.avg_delay();
            user.delay.pending_delay = None;
            user.delay.beside_other_data = None;
            user.delay.add_delay(delay);
            let mut avg_delay = user.delay.avg_delay();
            avg_delay = avg_delay.max(10);
            let previous_fps = user.delay.fps.unwrap_or(INIT_FPS);
            let mut fps = previous_fps;

            // Adaptive FPS adjustment based on network delay:
            if avg_delay < 50 {
                user.delay.quick_increase_fps_count += 1;
                let mut step = if fps < normal_fps { 1 } else { 0 };
                if user.delay.quick_increase_fps_count >= 3 {
                    // After 3 consecutive good samples, increase more aggressively
                    user.delay.quick_increase_fps_count = 0;
                    step = 5;
                }
                fps = min_fps.max(fps + step);
            } else if avg_delay < 100 {
                let step = if avg_delay < old_avg_delay {
                    if fps < normal_fps {
                        1
                    } else {
                        0
                    }
                } else {
                    0
                };
                fps = min_fps.max(fps + step);
            } else if avg_delay < DELAY_THRESHOLD_150MS {
                fps = min_fps.max(fps);
            } else {
                let devide_fps = ((fps as f32) / (avg_delay as f32 / DELAY_THRESHOLD_150MS as f32))
                    .ceil() as u32;
                if avg_delay < 200 {
                    fps = min_fps.max(devide_fps);
                } else if avg_delay < 300 {
                    fps = min_fps.min(devide_fps);
                } else if avg_delay < 600 {
                    fps = dividend_ms / avg_delay;
                } else {
                    fps = (dividend_ms / avg_delay).min(devide_fps);
                }
                // Congested feedback cannot establish capacity for a higher rate.
                fps = fps.min(previous_fps);
            }

            if avg_delay < DELAY_THRESHOLD_150MS {
                user.delay.increase_fps_count += 1;
            } else {
                user.delay.increase_fps_count = 0;
            }
            if user.delay.increase_fps_count >= 3 {
                // After 3 stable samples, try increasing FPS
                user.delay.increase_fps_count = 0;
                fps += 1;
            }

            // Reset quick increase counter if network condition worsens
            if avg_delay >= 50 {
                user.delay.quick_increase_fps_count = 0;
            }

            fps = fps.clamp(MIN_FPS, highest_fps);
            // A limited shared stream cannot probe an increase in this user's rate.
            if sending_fps < previous_fps {
                fps = fps.min(previous_fps);
                user.delay.quick_increase_fps_count = 0;
                user.delay.increase_fps_count = 0;
            }
            // first network delay message
            adjust_ratio = user.delay.fps.is_none();
            user.delay.fps = Some(fps);
            hbb_common::log::debug!(
                target: "rustdesk::video_qos",
                "completed_probe id={id} delay_ms={delay} previous_avg_ms={old_avg_delay} avg_ms={avg_delay} previous_fps={previous_fps} sending_fps={sending_fps} user_fps={fps} requested_fps={highest_fps} quality={:.3}", self.ratio
            );
        }
        self.adjust_fps();
        if adjust_ratio && !cfg!(target_os = "linux") {
            //Reduce the possibility of vaapi being created twice
            self.adjust_ratio(false);
        }
    }

    /// The answer to a probe had to wait for a clip or a file of ours, so its delay says nothing about the network. How many pictures
    /// go beside that is decided by how fast they arrive (`FramePacer`), so a rate that was low before may rise.
    ///
    /// All viewers get the same pictures. If one was made before the last one could go to this viewer (`was_overtaken`), it needs a
    /// key frame, and that goes to everybody. So with others the rate is no higher than what can go to this one.
    pub(super) fn user_delay_beside_other_data(&mut self, id: i32, beside: BesideOtherData, was_overtaken: bool) {
        let sending_fps = self.fps.min(self.highest_fps());
        let has_others = self.pacing_users().count() > 1;
        if let Some(user) = self.users.get_mut(&id) {
            user.delay.pending_delay = None;
            user.delay.beside_other_data = Some(beside);
            let previous = user.delay.fps.unwrap_or(INIT_FPS);
            let fps = match beside.rate {
                // The previous rate was too high in any case. But `rate` can be wrong in both directions: if only few pictures went, they
                // came fast, and a single key frame takes as long as many others. So one step is a quarter at most.
                Some(rate) if has_others && was_overtaken => match rate as u32 {
                    rate if rate > previous * 5 / 4 => previous * 3 / 4,
                    rate => rate.min(previous.saturating_sub(1)).max(previous * 3 / 4),
                },
                // It waits for its first key frame after a move, and that says nothing about the line.
                None if has_others && was_overtaken => previous,
                _ if sending_fps < previous => previous,
                _ => previous + 1,
            };
            let fps = fps.clamp(MIN_FPS, user.requested_fps().clamp(MIN_FPS, MAX_FPS));
            user.delay.fps = Some(fps);
            hbb_common::log::debug!(
                target: "rustdesk::video_qos",
                "probe_beside id={id} held_back={} rate={:?} overtaken={was_overtaken} previous_fps={previous} user_fps={fps} quality={:.3}",
                beside.held_back, beside.rate, self.ratio
            );
            self.adjust_fps();
        }
    }

    pub fn user_delay_response_elapsed(&mut self, id: i32, elapsed: u128) {
        if let Some(user) = self.users.get_mut(&id) {
            user.delay.pending_delay = (elapsed > 2000)
                .then(|| elapsed.min(u32::MAX as u128) as u32);
            hbb_common::log::debug!(
                target: "rustdesk::video_qos",
                "pending_probe id={id} elapsed_ms={elapsed} pending_ms={:?}",
                user.delay.pending_delay
            );
            self.adjust_fps();
        }
    }
}

// Common adjust functions
impl VideoQoS {
    pub(super) fn new_display(&mut self, video_service_name: String) -> DisplayGeneration {
        let was_available = self.in_vbr_state();
        let display = DisplayData::default();
        let generation = display.generation.clone();
        self.displays.insert(video_service_name, display);
        if was_available != self.in_vbr_state() {
            self.retire_activity();
        }
        generation
    }

    pub(super) fn is_display_current(&self, name: &str, generation: &DisplayGeneration) -> bool {
        self.displays.get(name)
            .map(|display| Arc::ptr_eq(&display.generation.0, &generation.0))
            .unwrap_or(false)
    }

    pub(super) fn remove_display(&mut self, name: &str, generation: &DisplayGeneration) {
        if self.is_display_current(name, generation) {
            let was_available = self.in_vbr_state();
            self.displays.remove(name);
            if was_available != self.in_vbr_state() {
                self.retire_activity();
            }
        }
    }

    fn retire_activity(&mut self) {
        self.activity_epoch = Arc::new(());
        for display in self.displays.values_mut() {
            display.send_counter = 0;
        }
        self.adjust_ratio_instant = Instant::now();
    }

    pub(super) fn new_display_activity(
        &self, name: &str, generation: &DisplayGeneration,
    ) -> Option<DisplayActivity> {
        self.is_display_current(name, generation).then(|| DisplayActivity {
            display: generation.clone(),
            epoch: self.activity_epoch.clone(),
            send_counter: 0,
            second_instant: Instant::now(),
        })
    }

    pub(super) fn sync_display_activity(
        &self, name: &str, generation: &DisplayGeneration, activity: &mut DisplayActivity,
    ) -> bool {
        if !self.is_display_current(name, generation)
            || !Arc::ptr_eq(&activity.display.0, &generation.0)
        {
            return false;
        }
        if !Arc::ptr_eq(&activity.epoch, &self.activity_epoch) {
            activity.epoch = self.activity_epoch.clone();
            activity.send_counter = 0;
            activity.second_instant = Instant::now();
        }
        true
    }

    pub(super) fn update_display_data(
        &mut self, name: &str, generation: &DisplayGeneration, activity: &mut DisplayActivity,
    ) -> bool {
        if !self.sync_display_activity(name, generation, activity) {
            return false;
        }
        if activity.second_instant.elapsed() <= Duration::from_secs(1) {
            return true;
        }
        let Some(display) = self.displays.get_mut(name) else {
            return false;
        };
        display.send_counter = display.send_counter
            .saturating_add(activity.send_counter)
            .min(ADJUST_RATIO_INTERVAL * DYNAMIC_SCREEN_THRESHOLD);
        self.adjust_fps();
        let abr_enabled = self.in_vbr_state();
        if abr_enabled {
            if self.adjust_ratio_instant.elapsed().as_secs() >= ADJUST_RATIO_INTERVAL as u64 {
                let dynamic_screen = self
                    .displays
                    .iter()
                    .any(|d| d.1.send_counter >= ADJUST_RATIO_INTERVAL * DYNAMIC_SCREEN_THRESHOLD);
                self.displays.iter_mut().for_each(|d| {
                    d.1.send_counter = 0;
                });
                self.adjust_ratio(dynamic_screen);
            }
        } else {
            for display in self.displays.values_mut() {
                display.send_counter = 0;
            }
            self.adjust_ratio_instant = Instant::now();
            self.ratio = self.latest_quality().ratio();
        }
        activity.send_counter = 0;
        activity.second_instant = Instant::now();
        true
    }

    /// The users that pace the shared capture: those that answer, or all of them if none does.
    fn pacing_users(&self) -> impl Iterator<Item = &UserData> {
        let nobody_answers = self.users.values().all(|user| user.silent);
        self.users
            .values()
            .filter(move |user| nobody_answers || !user.silent)
    }

    #[inline]
    fn highest_fps(&self) -> u32 {
        let fps = self
            .pacing_users()
            .map(UserData::followed_fps)
            .filter(|u| *u >= MIN_FPS)
            .min()
            .unwrap_or(FPS);

        fps.clamp(MIN_FPS, MAX_FPS)
    }

    // Get latest quality settings from all users
    pub fn latest_quality(&self) -> Quality {
        self.qualities
            .last()
            .map(|(_, quality)| *quality)
            .unwrap_or_default()
    }

    /// With this quality, the bitrate of all displays would just fit into the slowest line, if one is known to be slow.
    fn ratio_that_fits(&self) -> f32 {
        let bitrate = self.total_bitrate() as f32 * 1000.0;
        let share = self.pacing_users().filter_map(|user| {
            // Beside a paste the pictures get a third.
            let share = if user.delay.beside_other_data.is_some() { 0.33 } else { FULL_LINE };
            user.line_is_full.map(|bytes| bytes * 8.0 * share)
        });
        share.reduce(f32::min).filter(|_| bitrate > 0.0).map_or(f32::MAX, |fits| self.ratio * fits / bitrate)
    }

    // Adjust quality ratio based on network delay and screen changes
    fn adjust_ratio(&mut self, dynamic_screen: bool) {
        if !self.in_vbr_state() {
            return;
        }
        // Beside a paste nobody knows how much the network could carry, so the quality does not rise above what it was. It falls if
        // pictures have to wait, because smaller ones wait less, and as ever if the network of another viewer is bad.
        let held_back = self.pacing_users().filter_map(|user| user.delay.beside_other_data).map(|beside| beside.held_back).reduce(f32::max);
        let alone = self.pacing_users().filter(|user| user.delay.beside_other_data.is_none()).map(|user| user.delay.avg_delay()).max();
        // Three pictures at a time are the least. On a slow line, that can be more than half of it, unless they become smaller soon.
        let take_too_much = self.pacing_users().filter_map(|user| user.delay.beside_other_data).any(|beside| beside.share > 0.5);
        let worst = if take_too_much { 2 * DELAY_THRESHOLD_150MS } else { DELAY_THRESHOLD_150MS };
        let max_delay = match (alone, held_back) {
            (None, None) => return,
            (delay, Some(share)) if share > 0.5 || take_too_much => delay.unwrap_or(0).max(worst),
            (delay, _) => delay.unwrap_or(0),
        };
        if alone.map_or(false, |delay| delay >= DELAY_THRESHOLD_150MS) {
            // The network of that viewer has become worse, so the former quality may be too much now.
            self.ratio_before = None;
        } else if held_back.is_some() {
            self.ratio_before = self.ratio_before.or(Some(self.ratio));
        }

        let target_quality = self.latest_quality();
        let target_ratio = self.latest_quality().ratio();
        let current_ratio = self.ratio;
        let current_bitrate = self.total_bitrate();

        // Calculate minimum ratio for high resolution (1Mbps baseline)
        let ratio_1mbps = if current_bitrate > 0 {
            Some((current_ratio * 1000.0 / current_bitrate as f32).max(BR_MIN_HIGH_RESOLUTION))
        } else {
            None
        };

        // Calculate ratio for adding 150kbps bandwidth
        let ratio_add_150kbps = if current_bitrate > 0 {
            let ceiling = (current_bitrate as f64 + 150.0) * f64::from(current_ratio)
                / current_bitrate as f64;
            let rounded = ceiling as f32;
            // Round the positive ceiling down so conversion cannot exceed the budget.
            Some(if f64::from(rounded) > ceiling {
                f32::from_bits(rounded.to_bits() - 1)
            } else {
                rounded
            })
        } else {
            None
        };

        // Set minimum ratio based on quality mode
        let min = match target_quality {
            Quality::Best => {
                // For Best quality, ensure minimum 1Mbps for high resolution
                let mut min = BR_BEST / 2.5;
                if let Some(ratio_1mbps) = ratio_1mbps {
                    if min > ratio_1mbps {
                        min = ratio_1mbps;
                    }
                }
                min.max(BR_MIN)
            }
            Quality::Balanced => {
                let mut min = (BR_BALANCED / 2.0).min(0.4);
                if let Some(ratio_1mbps) = ratio_1mbps {
                    if min > ratio_1mbps {
                        min = ratio_1mbps;
                    }
                }
                min.max(BR_MIN_HIGH_RESOLUTION)
            }
            Quality::Low => BR_MIN_HIGH_RESOLUTION,
            Quality::Custom(_) => BR_MIN_HIGH_RESOLUTION,
        };
        // A changing bitrate floor cannot justify growth while feedback is congested.
        let min = if max_delay >= DELAY_THRESHOLD_150MS {
            min.min(current_ratio)
        } else {
            min
        };
        let max = target_ratio * MAX_BR_MULTIPLE;

        // Few pictures use little of the network, so nothing is at risk if the quality that the user has chosen comes back. Before, text
        // stayed blurred for as long as somebody read or typed. But the next moment he can scroll. If the line is known not to carry
        // that quality then, it would only have to fall again. What rests becomes as sharp as he has chosen anyway (`part`).
        let has_few_pictures = !dynamic_screen && max_delay < 100 && held_back.map_or(true, |share| share < 0.25);
        let mut v = current_ratio;

        // Adjust ratio based on network delay thresholds
        if has_few_pictures {
            v = (current_ratio + target_ratio / 4.0).min(self.ratio_that_fits().max(current_ratio));
        } else if let (Some(before), Some(share), true) = (self.ratio_before, held_back, max_delay < DELAY_THRESHOLD_150MS) {
            if dynamic_screen && share < 0.25 {
                v = (current_ratio * 1.05).min(before.max(current_ratio));
            }
        } else if max_delay < 50 {
            if dynamic_screen {
                v = current_ratio * 1.15;
            }
        } else if max_delay < 100 {
            if dynamic_screen {
                v = current_ratio * 1.1;
            }
        } else if max_delay < DELAY_THRESHOLD_150MS {
            if dynamic_screen {
                v = current_ratio * 1.05;
            }
        } else if max_delay < 200 {
            v = current_ratio * 0.95;
        } else if max_delay < 300 {
            v = current_ratio * 0.9;
        } else if max_delay < 500 {
            v = current_ratio * 0.85;
        } else {
            v = current_ratio * 0.8;
        }

        v = v.clamp(min, max);
        // Apply the growth ceiling after the quality floor and target bounds.
        if let Some(ratio_add_150kbps) = ratio_add_150kbps {
            if v > ratio_add_150kbps
                && current_ratio >= BR_SPEED
                && !has_few_pictures
            {
                v = ratio_add_150kbps;
            }
        }

        self.ratio = v;
        if held_back.is_none() && self.ratio_before.map_or(false, |before| v >= before) {
            self.ratio_before = None;
        }
        self.adjust_ratio_instant = Instant::now();
    }

    // Adjust fps based on network delay and user response time
    fn adjust_fps(&mut self) {
        let highest_fps = self.highest_fps();
        let mut fps = self
            .pacing_users()
            .map(|user| user.delay.fps.unwrap_or(INIT_FPS))
            .min()
            .unwrap_or(INIT_FPS);

        if self
            .pacing_users()
            .any(|user| user.delay.pending_delay.is_some())
        {
            if fps > MIN_FPS + 1 {
                fps = MIN_FPS + 1;
            }
        }

        // For new connections (within 1 second), cap fps to INIT_FPS to ensure stability
        if self.new_user_instant.elapsed().as_secs() < 1 {
            if fps > INIT_FPS {
                fps = INIT_FPS;
            }
        }

        // Ensure fps stays within valid range
        let fps = fps.clamp(MIN_FPS, highest_fps);
        if self.fps != fps {
            self.fps = fps;
            self.rate_changed.notify_all();
        }
    }
}

#[derive(Default, Debug, Clone)]
struct RttCalculator {
    min_rtt: Option<u32>,        // Historical minimum RTT ever observed
    window_min_rtt: Option<u32>, // Minimum RTT within last 60 samples
    smoothed_rtt: Option<u32>,   // Smoothed RTT estimation
    samples: VecDeque<u32>,      // Last 60 RTT samples
}

impl RttCalculator {
    const WINDOW_SAMPLES: usize = 60; // Keep last 60 samples
    const ALPHA: f32 = 0.5; // Smoothing factor for weighted average

    /// Update RTT estimates with a new sample
    pub fn update(&mut self, delay: u32) {
        // 1. Update historical minimum RTT
        match self.min_rtt {
            Some(min_rtt) if delay < min_rtt => self.min_rtt = Some(delay),
            None => self.min_rtt = Some(delay),
            _ => {}
        }

        // 2. Update sample window
        if self.samples.len() >= Self::WINDOW_SAMPLES {
            self.samples.pop_front();
        }
        self.samples.push_back(delay);

        // 3. Calculate minimum RTT within the window
        self.window_min_rtt = self.samples.iter().min().copied();

        // 4. Calculate smoothed RTT
        // Use weighted average if we have enough samples
        if self.samples.len() >= Self::WINDOW_SAMPLES {
            if let (Some(min), Some(window_min)) = (self.min_rtt, self.window_min_rtt) {
                // Weighted average of historical minimum and window minimum
                let new_srtt =
                    ((1.0 - Self::ALPHA) * min as f32 + Self::ALPHA * window_min as f32) as u32;
                self.smoothed_rtt = Some(new_srtt);
            }
        }
    }

    /// Get current RTT estimate
    /// Returns None if no valid estimation is available
    pub fn get_rtt(&self) -> Option<u32> {
        // The first probe goes out before the first picture, so already that one shows how long the way is. Otherwise
        // the distance would count as congestion until there are more of them.
        self.smoothed_rtt.or(self.min_rtt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl VideoQoS {
        fn set_test_support(&mut self, name: &str, support: bool) {
            let generation = self.displays.get(name).unwrap().generation.clone();
            assert!(self.set_support_changing_quality(name, &generation, support));
        }

        fn update_test_display_data(&mut self, name: &str, count: usize) {
            let generation = self.displays.get(name).unwrap().generation.clone();
            let mut activity = self.new_display_activity(name, &generation).unwrap();
            activity.send_counter = count;
            activity.elapse_for_test(Duration::from_secs(2));
            assert!(self.update_display_data(name, &generation, &mut activity));
        }
    }

    fn publish_test_bitrate(qos: &mut VideoQoS, name: &str, generation: &DisplayGeneration, bitrate: u32) -> bool {
        qos.set_display_bitrate(name, generation, bitrate)
    }

    fn store_test_bitrate(qos: &mut VideoQoS, bitrate: u32) {
        let generation = match qos.displays.get("monitor") {
            Some(display) => display.generation.clone(),
            None => qos.new_display("monitor".into()),
        };
        assert!(publish_test_bitrate(qos, "monitor", &generation, bitrate));
        qos.set_test_support("monitor", true);
    }

    fn healthy_controller() -> VideoQoS {
        let mut qos = VideoQoS::default();
        qos.on_connection_open(7);
        qos.new_user_instant = Instant::now().checked_sub(Duration::from_secs(2)).unwrap();
        for _ in 0..60 {
            qos.user_network_delay(7, 20);
        }
        assert_eq!(qos.fps(), FPS);
        qos
    }

    #[test]
    fn capture_pacing_tracks_rate_changes_and_rechecks_notifications() {
        use std::sync::{mpsc, Mutex};
        use std::thread;

        for case in ["recovered", "lower-limit", "last-peer", "notification-only"] {
            let mut qos = healthy_controller();
            if matches!(case, "recovered" | "last-peer") {
                qos.user_network_delay(7, 4020);
                qos.user_network_delay(7, 4020);
                assert_eq!(qos.fps(), 1);
            } else {
                qos.user_custom_fps(7, 5);
                assert_eq!(qos.fps(), 5);
            }
            let qos = Arc::new(Mutex::new(qos));
            let worker_qos = qos.clone();
            let (ready_tx, ready_rx) = mpsc::sync_channel(1);
            let worker = thread::spawn(move || {
                let guard = worker_qos.lock().unwrap();
                let start = Instant::now();
                ready_tx.send(()).unwrap();
                VideoQoS::wait_for_next_frame(guard, start);
                start.elapsed()
            });
            ready_rx.recv_timeout(Duration::from_secs(2)).unwrap();
            // Acquiring the mutex proves that the worker entered its wait.
            let mut guard = qos.lock().unwrap();
            match case {
                "recovered" => {
                    guard.user_network_delay(7, 20);
                    guard.user_network_delay(7, 20);
                    assert_eq!(guard.fps(), 10);
                }
                "lower-limit" => guard.user_custom_fps(7, 1),
                "last-peer" => guard.on_connection_close(7),
                "notification-only" => guard.rate_changed.notify_all(),
                _ => unreachable!(),
            }
            drop(guard);
            let elapsed = worker.join().unwrap();
            println!("VIDEO_QOS_PACING=observed case={case} elapsed_us={} worker=joined", elapsed.as_micros());
            match case {
                "recovered" | "last-peer" => assert!(elapsed < Duration::from_millis(600)),
                "lower-limit" => assert!(elapsed >= Duration::from_secs(1)),
                "notification-only" => assert!(elapsed >= Duration::from_millis(200)),
                _ => unreachable!(),
            }
        }
    }

    fn write_test_display_support(
        qos: &mut VideoQoS, name: &str, generation: &DisplayGeneration, support: bool,
    ) {
        let _ = qos.set_support_changing_quality(name, generation, support);
    }

    fn write_test_display_activity(
        qos: &mut VideoQoS, name: &str, generation: &DisplayGeneration, count: usize,
    ) {
        let mut activity = DisplayActivity {
            display: generation.clone(), epoch: qos.activity_epoch.clone(),
            send_counter: count, second_instant: Instant::now() - Duration::from_secs(2),
        };
        let _ = qos.update_display_data(name, generation, &mut activity);
    }

    /// Where half of the usual quality is after three seconds with few pictures.
    const A_CALM_STEP: f32 = BR_BALANCED / 2.0 + BR_BALANCED / 4.0;

    #[test]
    fn display_support_and_activity_require_the_exact_generation() {
        let mut outcomes = Vec::new();
        for role in ["replaced", "reset", "other-display", "removed", "current"] {
            for action in ["support", "activity"] {
                let mut qos = healthy_controller();
                let mut actor = qos.new_display("monitor".into());
                match role {
                    "replaced" => { qos.new_display("monitor".into()); }
                    "reset" => {
                        qos = healthy_controller();
                        qos.new_display("monitor".into());
                    }
                    "other-display" => { actor = qos.new_display("other".into()); }
                    "removed" => qos.remove_display("monitor", &actor),
                    _ => {}
                }
                for display in qos.displays.values_mut() {
                    display.support_changing_quality = true;
                    display.send_counter = 1;
                }
                qos.ratio = BR_BALANCED / 2.0;
                qos.adjust_ratio_instant = Instant::now().checked_sub(Duration::from_secs(4)).unwrap();
                let snapshot = |qos: &VideoQoS| (
                    qos.fps, qos.ratio, qos.adjust_ratio_instant,
                    qos.displays.get("monitor").map(|display|
                        (display.support_changing_quality, display.send_counter, display.bitrate)),
                );
                let before = snapshot(&qos);
                if action == "support" {
                    write_test_display_support(&mut qos, "monitor", &actor, false);
                } else {
                    write_test_display_activity(&mut qos, "monitor", &actor, 2);
                }
                let after = snapshot(&qos);
                let correct = if role != "current" {
                    before == after
                } else if action == "support" {
                    after.3 == Some((false, 0, 0)) && after.2 > before.2
                } else {
                    after.3 == Some((true, 0, 0)) && after.2 > before.2
                        && after.0 == before.0 && after.1 == A_CALM_STEP
                };
                println!("VIDEO_QOS_ACTIVITY_OWNER=observed role={role} action={action} current={} unchanged={} correct={correct}",
                    role == "current", before == after);
                outcomes.push(correct);
            }
        }
        let mut qos = healthy_controller();
        let monitor = qos.new_display("monitor".into());
        qos.set_test_support("monitor", true);
        let other = qos.new_display("other".into());
        qos.set_test_support("other", true);
        let mut activity = qos.new_display_activity("other", &other).unwrap();
        activity.send_counter = usize::MAX;
        activity.on_frame();
        let bounded = activity.send_counter == ADJUST_RATIO_INTERVAL * DYNAMIC_SCREEN_THRESHOLD;
        activity.elapse_for_test(Duration::from_secs(2));
        qos.displays.get_mut("monitor").unwrap().send_counter = 1;
        let before = (activity.send_counter, activity.second_instant,
            qos.displays["monitor"].send_counter, qos.adjust_ratio_instant);
        let epoch = qos.activity_epoch.clone();
        assert!(qos.set_support_changing_quality("monitor", &monitor, true));
        let refused = !qos.sync_display_activity("monitor", &monitor, &mut activity)
            && !qos.update_display_data("monitor", &monitor, &mut activity)
            && qos.new_display_activity("monitor", &other).is_none();
        let after = (activity.send_counter, activity.second_instant,
            qos.displays["monitor"].send_counter, qos.adjust_ratio_instant);
        let preserved = before == after && Arc::ptr_eq(&epoch, &qos.activity_epoch);
        println!("VIDEO_QOS_ACTIVITY_OWNER=observed role=incompatible-activity refused={refused} preserved={preserved} bounded={bounded}");
        outcomes.push(refused && preserved && bounded);
        assert!(outcomes.into_iter().all(|correct| correct),
            "display support and activity updates must retain their exact generation");
        println!("VIDEO_QOS_ACTIVITY_OWNER=pass cases=11 stale=preserved current=applied missing=inert");
    }

    #[test]
    fn display_activity_is_bounded_and_retires_without_adaptation() {
        let threshold = ADJUST_RATIO_INTERVAL * DYNAMIC_SCREEN_THRESHOLD;
        let mut outcomes = Vec::new();
        for mode in ["disabled", "unsupported", "blocked-sibling"] {
            let mut qos = healthy_controller();
            qos.new_display("monitor".into());
            qos.set_test_support("monitor", mode != "unsupported");
            qos.abr_config = mode != "disabled";
            if mode == "blocked-sibling" {
                qos.new_display("blocked".into());
            }
            qos.adjust_ratio_instant = Instant::now().checked_sub(Duration::from_secs(4)).unwrap();
            for _ in 0..3 {
                qos.update_test_display_data("monitor", 2);
            }
            let retired = qos.displays.values().all(|display| display.send_counter == 0);
            let fixed_quality = qos.ratio() == qos.latest_quality().ratio();
            qos.abr_config = true;
            qos.set_test_support("monitor", true);
            if mode == "blocked-sibling" {
                qos.set_test_support("blocked", true);
            }
            qos.ratio = BR_BALANCED / 2.0;
            let before = qos.ratio();
            qos.update_test_display_data("monitor", 0);
            let fresh_window = qos.ratio() == before;
            println!("VIDEO_QOS_ACTIVITY=observed case={mode} retired={retired} fixed_quality={fixed_quality} fresh_window={fresh_window}");
            outcomes.push(retired && fixed_quality && fresh_window);
        }

        let mut qos = healthy_controller();
        qos.new_display("monitor".into());
        qos.set_test_support("monitor", true);
        let completed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            qos.update_test_display_data("monitor", usize::MAX);
            qos.update_test_display_data("monitor", 1);
        })).is_ok();
        let bounded = qos.displays["monitor"].send_counter <= threshold;
        println!("VIDEO_QOS_ACTIVITY=observed case=maximum completed={completed} bounded={bounded}");
        outcomes.push(completed && bounded);

        for count in [0, threshold - 1, threshold] {
            let mut qos = healthy_controller();
            qos.new_display("monitor".into());
            qos.set_test_support("monitor", true);
            qos.ratio = BR_BALANCED / 2.0;
            let before = qos.ratio();
            qos.adjust_ratio_instant = Instant::now().checked_sub(Duration::from_secs(4)).unwrap();
            qos.update_test_display_data("monitor", count);
            let expected = if count >= threshold { qos.ratio() > before && qos.ratio() < before * 1.2 }
                else { qos.ratio() == A_CALM_STEP };
            let retired = qos.displays["monitor"].send_counter == 0;
            println!("VIDEO_QOS_ACTIVITY=observed case=threshold count={count} expected={expected} retired={retired}");
            outcomes.push(expected && retired);
        }
        for transition in ["support", "sibling"] {
            let mut qos = healthy_controller();
            let generation = qos.new_display("monitor".into());
            assert!(qos.set_support_changing_quality("monitor", &generation, true));
            qos.displays.get_mut("monitor").unwrap().send_counter = threshold;
            let mut pending = qos.new_display_activity("monitor", &generation).unwrap();
            for _ in 0..threshold { pending.on_frame(); }
            pending.elapse_for_test(Duration::from_secs(2));
            qos.ratio = BR_BALANCED / 2.0;
            let before = qos.ratio;
            qos.adjust_ratio_instant = Instant::now().checked_sub(Duration::from_secs(4)).unwrap();
            let previous_period = qos.adjust_ratio_instant;
            if transition == "support" {
                assert!(qos.set_support_changing_quality("monitor", &generation, false));
                assert!(qos.set_support_changing_quality("monitor", &generation, true));
            } else {
                let blocked = qos.new_display("blocked".into());
                qos.remove_display("blocked", &blocked);
            }
            let retired = qos.displays["monitor"].send_counter == 0
                && qos.adjust_ratio_instant > previous_period;
            assert!(qos.update_display_data("monitor", &generation, &mut pending));
            let (pending_count, pending_since) = pending.pending_for_test();
            let old_batch_retired = pending_count == 0
                && pending_since.elapsed() < Duration::from_secs(1)
                && qos.displays["monitor"].send_counter == 0;
            qos.update_test_display_data("monitor", 0);
            let fresh_window = qos.ratio == before;
            qos.adjust_ratio_instant = Instant::now().checked_sub(Duration::from_secs(4)).unwrap();
            qos.update_test_display_data("monitor", threshold);
            let fresh_growth = qos.ratio > before;
            println!("VIDEO_QOS_ACTIVITY=observed case=transition-{transition} retired={retired} old_batch_retired={old_batch_retired} fresh_window={fresh_window} fresh_growth={fresh_growth}");
            outcomes.push(retired && old_batch_retired && fresh_window && fresh_growth);
        }
        assert!(outcomes.into_iter().all(|correct| correct),
            "only bounded activity from the current adaptation window may affect quality");
        println!("VIDEO_QOS_ACTIVITY=pass cases=9 counter=bounded unavailable=retired reenable=fresh threshold=preserved clock=controlled");
    }

    #[test]
    fn bitrate_growth_respects_budget_across_u32_range() {
        let mut cases = 0;
        let mut panics = 0;
        let mut budget_violations = 0;
        let mut failures = 0;
        for (name, quality) in [
            ("low", ImageQuality::Low.value()),
            ("balanced", ImageQuality::Balanced.value()),
            ("best", ImageQuality::Best.value()),
            ("custom-low", 10 << 8),
            ("custom-high", 2000 << 8),
        ] {
            for bitrate in [0, 1, 150, 2000, 1 << 24,
                u32::MAX - 150, u32::MAX - 149, u32::MAX - 1, u32::MAX] {
                let mut qos = healthy_controller();
                qos.user_custom_fps(7, 20);
                qos.user_image_quality(7, quality);
                qos.user_delay_response_elapsed(7, 4000);
                qos.adjust_ratio(true);
                qos.user_network_delay(7, 20);
                let previous = qos.ratio();
                let target = qos.latest_quality();
                let fps = qos.fps();
                store_test_bitrate(&mut qos, bitrate);
                let completed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    qos.adjust_ratio(true);
                })).is_ok();
                let current = qos.ratio();
                let increase = f64::from(bitrate)
                    * (f64::from(current) / f64::from(previous) - 1.0);
                let budgeted = bitrate == 0 || previous < BR_SPEED || increase <= 150.0 + 1e-6;
                let useful = bitrate > (1 << 24) || current > previous;
                let owner = qos.users.len() == 1 && qos.users[&7].custom_fps == Some(20)
                    && qos.latest_quality() == target && qos.fps() == fps && qos.bitrate() == bitrate;
                let valid = current.is_finite() && current >= previous && current <= target.ratio();
                store_test_bitrate(&mut qos, 2000);
                qos.user_network_delay(7, 20);
                let next_previous = qos.ratio();
                qos.adjust_ratio(true);
                let subsequent = qos.ratio() >= next_previous && qos.latest_quality() == target;
                cases += 1;
                panics += (!completed) as usize;
                budget_violations += (!budgeted) as usize;
                failures += (!(completed && budgeted && useful && owner && valid && subsequent)) as usize;
                println!("VIDEO_QOS_BITRATE_STEP=observed quality={name} bitrate={bitrate} completed={completed} increase_kbps={increase} budgeted={budgeted} useful={useful} owner={owner} valid={valid} subsequent={subsequent}");
            }
        }
        println!("VIDEO_QOS_BITRATE_STEP=complete cases={cases} panics={panics} budget_violations={budget_violations} failures={failures}");
        assert_eq!(cases, 45);
        assert_eq!(failures, 0, "bitrate adaptation must preserve its increase budget and live owner");

        let mut budget_violations = 0;
        let mut metadata_failures = 0;
        for (first, second) in [(2000, 2000), (1000, 8000), (8000, 1000),
            (u32::MAX, u32::MAX), (u32::MAX, 1), (1, u32::MAX)] {
            let mut qos = healthy_controller();
            qos.user_custom_fps(7, 20);
            qos.user_image_quality(7, ImageQuality::Best.value());
            let a = qos.new_display("first".into());
            let b = qos.new_display("second".into());
            assert!(publish_test_bitrate(&mut qos, "first", &a, first));
            assert!(publish_test_bitrate(&mut qos, "second", &b, second));
            qos.set_test_support("first", true);
            qos.set_test_support("second", true);
            qos.user_delay_response_elapsed(7, 4000);
            qos.adjust_ratio(true);
            qos.user_network_delay(7, 20);
            let previous = qos.ratio();
            assert!(previous >= BR_SPEED && previous < BR_BEST);
            let total = u64::from(first) + u64::from(second);
            let reported = qos.bitrate();
            qos.adjust_ratio(true);
            let current = qos.ratio();
            let increase = total as f64 * (f64::from(current) / f64::from(previous) - 1.0);
            let budgeted = increase <= 150.0 + 1e-6;
            let metadata = u64::from(reported) == total.min(u64::from(u32::MAX));
            let owner = qos.users.len() == 1 && qos.users[&7].custom_fps == Some(20)
                && qos.latest_quality() == Quality::Best && qos.fps() == 20;
            budget_violations += usize::from(!budgeted);
            metadata_failures += usize::from(!(metadata && owner));
            println!("VIDEO_QOS_DISPLAY_BITRATE=observed first={first} second={second} total_kbps={total} reported_kbps={reported} increase_kbps={increase} budgeted={budgeted} metadata={metadata} owner={owner}");
        }

        let mut qos = healthy_controller();
        qos.user_custom_fps(7, 20);
        let a = qos.new_display("first".into());
        let old_b = qos.new_display("second".into());
        assert!(publish_test_bitrate(&mut qos, "first", &a, 2000));
        assert!(publish_test_bitrate(&mut qos, "second", &old_b, 8000));
        let mut retirement = vec![("two-live", qos.bitrate() == 10000)];
        qos.remove_display("first", &a);
        retirement.push(("first-retired", qos.bitrate() == 8000));
        let b = qos.new_display("second".into());
        retirement.push(("replacement-unpublished", qos.bitrate() == 0));
        let stale = publish_test_bitrate(&mut qos, "second", &old_b, 99999);
        retirement.push(("stale-publication", !stale && qos.bitrate() == 0));
        assert!(publish_test_bitrate(&mut qos, "second", &b, 7000));
        retirement.push(("replacement-published", qos.bitrate() == 7000));
        qos.remove_display("second", &old_b);
        retirement.push(("stale-retirement", qos.bitrate() == 7000));
        let unknown = publish_test_bitrate(&mut qos, "missing", &b, 100000);
        retirement.push(("missing-owner", !unknown && qos.bitrate() == 7000 && qos.displays.len() == 1));
        qos.remove_display("second", &b);
        retirement.push(("last-retired", qos.bitrate() == 0));
        retirement.push(("viewer-preserved", qos.users.len() == 1 && qos.users[&7].custom_fps == Some(20)));
        for (stage, passed) in &retirement {
            println!("VIDEO_QOS_DISPLAY_BITRATE=retirement stage={stage} passed={passed}");
        }
        let retirement_failures = retirement.iter().filter(|(_, passed)| !passed).count();
        println!("VIDEO_QOS_DISPLAY_BITRATE=complete growth_cases=6 budget_violations={budget_violations} metadata_failures={metadata_failures} retirement_checks=9 retirement_failures={retirement_failures}");
        assert_eq!((budget_violations, metadata_failures, retirement_failures), (0, 0, 0),
            "the shared ratio must use only live display-owned bitrate and preserve its total growth budget");

        let mut floor_outcomes = Vec::new();
        for excess in [0, 50, 100, 149] {
            for remaining_bitrate in [0, 100, 750, 800, 820, 840, 1000, u32::MAX] {
                for dynamic in [false, true] {
                    let mut qos = controller_with_baseline(20);
                    qos.user_custom_fps(7, 20);
                    qos.user_image_quality(7, ImageQuality::Best.value());
                    store_test_bitrate(&mut qos, 10000);
                    // Reach the growth-limited range through actual congestion adaptation.
                    for delay in [1020, 1020, 1020, 1020, 170, 170, 170, 170] {
                        for _ in 0..2 { qos.user_network_delay(7, delay); }
                        qos.adjust_ratio(true);
                    }
                    let before = qos.ratio();
                    assert!((BR_SPEED..BR_SPEED + 0.01).contains(&before));
                    let retiring = qos.displays["monitor"].generation.clone();
                    let survivor = qos.new_display("survivor".into());
                    assert!(qos.set_support_changing_quality("survivor", &survivor, true));
                    assert!(qos.set_display_bitrate("survivor", &survivor, remaining_bitrate));
                    qos.remove_display("monitor", &retiring);
                    for _ in 0..2 { qos.user_network_delay(7, 20 + excess); }
                    let measured = qos.users[&7].delay.avg_delay();
                    let fps = qos.fps();
                    let mut increases = Vec::new();
                    let mut budgeted = true;
                    let mut valid = true;
                    for _ in 0..3 {
                        let previous = qos.ratio();
                        qos.adjust_ratio(dynamic);
                        let current = qos.ratio();
                        let increase = f64::from(remaining_bitrate)
                            * (f64::from(current) / f64::from(previous) - 1.0);
                        // The limit is for a screen that uses the bitrate.
                        budgeted &= !dynamic || remaining_bitrate == 0 || increase <= 150.0 + 1e-6;
                        valid &= current.is_finite() && current >= previous && current <= BR_BEST;
                        increases.push(increase);
                    }
                    let owner = qos.users.len() == 1 && qos.users[&7].custom_fps == Some(20)
                        && qos.latest_quality() == Quality::Best && qos.displays.len() == 1
                        && qos.is_display_current("survivor", &survivor)
                        && qos.bitrate() == remaining_bitrate && qos.fps() == fps;
                    println!("VIDEO_QOS_BITRATE_STEP=observed kind=quality-floor excess_ms={excess} measured_ms={measured} remaining_kbps={remaining_bitrate} dynamic={dynamic} before={before} increases_kbps={increases:?} budgeted={budgeted} valid={valid} owner={owner}");
                    floor_outcomes.push(measured == excess && budgeted && valid && owner);
                }
            }
        }
        let failures = floor_outcomes.iter().filter(|&&ok| !ok).count();
        println!("VIDEO_QOS_BITRATE_STEP=complete kind=quality-floor cases={} failures={failures}", floor_outcomes.len());
        assert_eq!(failures, 0, "quality floors must retain the final bitrate-growth ceiling");
    }

    fn healthy_pair() -> VideoQoS {
        let mut qos = healthy_controller();
        qos.on_connection_open(8);
        qos.new_user_instant = Instant::now().checked_sub(Duration::from_secs(2)).unwrap();
        for _ in 0..60 {
            qos.user_network_delay(7, 20);
            qos.user_network_delay(8, 20);
        }
        assert_eq!(qos.fps(), FPS);
        assert_eq!(qos.users[&8].delay.fps, Some(FPS));
        qos
    }

    #[test]
    fn quality_requests_in_one_clock_tick_follow_request_order() {
        let mut qos = healthy_pair();
        for _ in 0..1024 {
            let tick = hbb_common::get_time();
            qos.user_image_quality(7, ImageQuality::Low.value());
            qos.user_image_quality(8, ImageQuality::Best.value());
            let forward = qos.latest_quality() == Quality::Best && qos.ratio() == BR_BEST;
            qos.user_image_quality(8, ImageQuality::Low.value());
            qos.user_image_quality(7, ImageQuality::Best.value());
            let reverse = qos.latest_quality() == Quality::Best && qos.ratio() == BR_BEST;
            if hbb_common::get_time() == tick {
                println!("VIDEO_QOS_QUALITY_ORDER=observed same_tick=true forward={forward} reverse={reverse}");
                assert!(forward && reverse, "latest request must win in either viewer order");
                return;
            }
        }
        panic!("could not observe four quality requests in one millisecond");
    }

    #[test]
    fn closing_quality_requester_restores_latest_live_choice() {
        let mut qos = healthy_pair();
        qos.on_connection_open(9);
        qos.user_image_quality(7, ImageQuality::Low.value());
        qos.user_image_quality(8, ImageQuality::Balanced.value());
        qos.user_image_quality(9, ImageQuality::Best.value());
        qos.user_image_quality(8, ImageQuality::Low.value());
        let updated = qos.latest_quality() == Quality::Low && qos.ratio() == BR_SPEED;
        qos.on_connection_close(8);
        let previous = qos.latest_quality() == Quality::Best && qos.ratio() == BR_BEST;
        qos.on_connection_close(9);
        let oldest = qos.latest_quality() == Quality::Low && qos.ratio() == BR_SPEED;
        qos.on_connection_close(7);
        let reset = qos.latest_quality() == Quality::Balanced && qos.ratio() == BR_BALANCED;
        println!("VIDEO_QOS_QUALITY_RETIRE=observed updated={updated} previous={previous} oldest={oldest} reset={reset}");
        assert!(updated && previous && oldest && reset);
    }

    #[test]
    fn quality_requests_require_a_live_viewer_and_retire_on_replacement() {
        let mut qos = healthy_controller();
        qos.user_image_quality(7, ImageQuality::Best.value());
        qos.user_image_quality(999, ImageQuality::Low.value());
        let unknown_refused = qos.latest_quality() == Quality::Best && qos.ratio() == BR_BEST;
        qos.on_connection_open(8);
        let unconfigured_preserved = qos.latest_quality() == Quality::Best && qos.ratio() == BR_BEST;
        qos.on_connection_open(7);
        let replacement_retired = qos.latest_quality() == Quality::Balanced && qos.ratio() == BR_BALANCED;
        qos.user_image_quality(8, 75 << 8);
        let custom_preserved = qos.latest_quality() == Quality::Custom(1.5);
        qos.on_connection_close(8);
        let live_default = qos.latest_quality() == Quality::Balanced && qos.ratio() == BR_BALANCED;
        println!("VIDEO_QOS_QUALITY_OWNER=observed unknown_refused={unknown_refused} unconfigured_preserved={unconfigured_preserved} replacement_retired={replacement_retired} custom_preserved={custom_preserved} live_default={live_default}");
        assert!(unknown_refused && unconfigured_preserved && replacement_retired
            && custom_preserved && live_default);
    }

    #[test]
    fn quality_retirement_preserves_adaptation_when_target_unchanged() {
        let mut cases = 0;
        for quality in [ImageQuality::Best.value(), ImageQuality::Balanced.value(), ImageQuality::Low.value(), 75 << 8] {
            for replacement in [false, true] {
                for id in [7, 8, 999] {
                    let mut qos = healthy_pair();
                    qos.new_display("quality-continuity".into());
                    qos.set_test_support("quality-continuity", true);
                    qos.user_image_quality(7, quality);
                    qos.user_image_quality(8, quality);
                    let target = qos.latest_quality();
                    qos.user_delay_response_elapsed(7, 4000);
                    qos.adjust_ratio(true);
                    let adapted = qos.ratio();
                    assert!(adapted < target.ratio(), "actual congestion adjustment must run");
                    if replacement { qos.on_connection_open(id); }
                    else { qos.on_connection_close(id); }
                    assert_eq!(qos.latest_quality(), target);
                    assert_eq!(qos.ratio(), adapted,
                        "unchanged quality must retain congestion adaptation: quality={quality} replacement={replacement} id={id}");
                    cases += 1;
                }
            }
        }
        assert_eq!(cases, 24);
        println!("VIDEO_QOS_QUALITY_CONTINUITY=observed cases={cases} preserved=true");
    }

    #[test]
    fn pending_peer_does_not_reduce_healthy_peer_estimate() {
        let mut qos = healthy_pair();
        qos.user_delay_response_elapsed(7, 4000);
        assert_eq!(qos.fps(), MIN_FPS + 1);
        for _ in 0..60 {
            qos.user_network_delay(8, 20);
            assert_eq!(qos.fps(), MIN_FPS + 1,
                "the shared stream must retain pending-peer congestion control");
        }
        assert_eq!(qos.users[&8].delay.fps, Some(FPS),
            "a healthy peer's estimate must not inherit another peer's pending cap");
        qos.on_connection_close(7);
        assert_eq!(qos.fps(), FPS);
        assert_eq!(qos.users.len(), 1);
    }

    #[test]
    fn a_silent_peer_does_not_pace_the_others() {
        let mut qos = healthy_pair();
        store_test_bitrate(&mut qos, 2000);
        qos.user_custom_fps(7, 5);
        qos.user_delay_response_elapsed(7, 4000);
        assert_eq!(qos.fps(), MIN_FPS + 1);

        qos.user_silent(7, true);
        assert_eq!(qos.fps(), FPS);
        let ratio = qos.ratio();
        qos.adjust_ratio(false);
        assert!(qos.ratio() >= ratio);

        // While nobody answers, there is no reason to send more.
        qos.user_silent(8, true);
        assert_eq!(qos.fps(), MIN_FPS + 1);
        qos.user_silent(8, false);
        assert_eq!(qos.fps(), FPS);
        // A peer that is back counts again, with the probe that it still owes.
        qos.user_silent(7, false);
        assert_eq!(qos.fps(), MIN_FPS + 1);
    }

    #[test]
    fn opening_a_viewer_recalculates_rate_from_current_owners() {
        let mut outcomes = Vec::new();
        for replacement in [false, true] {
            for (prior, limited, pending, new_fps, replacement_fps) in [
                ("healthy", None, None, INIT_FPS, INIT_FPS),
                ("limited-owner", Some(7), None, 5, INIT_FPS),
                ("pending-owner", None, Some(7), MIN_FPS + 1, INIT_FPS),
                ("limited-other", Some(8), None, 5, 5),
                ("pending-other", None, Some(8), MIN_FPS + 1, MIN_FPS + 1),
            ] {
                let mut qos = healthy_pair();
                if let Some(id) = limited {
                    qos.user_custom_fps(id, 5);
                    qos.user_network_delay(id, 20);
                }
                if let Some(id) = pending {
                    qos.user_delay_response_elapsed(id, 4000);
                }
                let other = qos.users[&8].clone();
                let id = if replacement { 7 } else { 9 };
                qos.on_connection_open(id);
                let user = &qos.users[&id];
                let fresh_owner = user.custom_fps.is_none() && user.auto_adjust_fps.is_none()
                    && user.delay.fps.is_none() && user.delay.pending_delay.is_none()
                    && user.delay.delay_history.is_empty() && user.delay.rtt_calculator.samples.is_empty();
                let current = &qos.users[&8];
                let other_preserved = current.custom_fps == other.custom_fps
                    && current.delay.fps == other.delay.fps
                    && current.delay.pending_delay == other.delay.pending_delay
                    && current.delay.delay_history == other.delay.delay_history
                    && current.delay.rtt_calculator.samples == other.delay.rtt_calculator.samples;
                let expected = if replacement { replacement_fps } else { new_fps };
                let actual = qos.fps();
                println!("VIDEO_QOS_RATE_ADMISSION=observed replacement={replacement} prior={prior} expected_fps={expected} actual_fps={actual} fresh_owner={fresh_owner} other_preserved={other_preserved}");
                outcomes.push(actual == expected && fresh_owner && other_preserved
                    && qos.users.len() == if replacement { 2 } else { 3 });
            }
        }
        assert_eq!(outcomes.len(), 10);
        assert!(outcomes.into_iter().all(|ok| ok),
            "admission must immediately derive the shared rate from the fresh and retained owners");
    }

    #[test]
    fn peer_fps_limits_do_not_reduce_other_peers_estimates() {
        let mut immediate = Vec::new();
        for automatic in [false, true] {
            let mut qos = healthy_pair();
            if automatic {
                qos.user_auto_adjust_fps(7, 5);
            } else {
                qos.user_custom_fps(7, 5);
            }
            let actual = qos.fps();
            let requested = qos.users[&7].requested_fps();
            let other_estimate = qos.users[&8].delay.fps;
            println!("VIDEO_QOS_RATE_LIMIT=observed automatic={automatic} expected_fps=5 actual_fps={actual} requested_fps={requested} other_estimate={other_estimate:?}");
            immediate.push(actual == 5 && requested == 5 && other_estimate == Some(FPS));
            for _ in 0..60 {
                qos.user_network_delay(7, 20);
                qos.user_network_delay(8, 20);
                assert_eq!(qos.fps(), 5,
                    "the shared stream must honor the remaining peer's requested limit");
            }
            assert_eq!(qos.users[&7].delay.fps, Some(5));
            assert_eq!(qos.users[&8].delay.fps, Some(FPS),
                "a peer's requested limit must not become another peer's estimate");
            qos.on_connection_close(7);
            assert_eq!(qos.fps(), FPS);
        }
        assert!(immediate.into_iter().all(|ok| ok),
            "an admitted viewer rate limit must take effect without another feedback or display update");
    }

    #[test]
    fn closing_pending_peer_recalculates_rate_without_another_frame() {
        let mut qos = healthy_pair();
        qos.user_custom_fps(8, 20);
        qos.user_delay_response_elapsed(7, 4000);
        assert_eq!(qos.fps(), MIN_FPS + 1);
        assert_eq!(qos.users[&8].delay.fps, Some(FPS));
        qos.on_connection_close(7);
        assert_eq!(qos.fps(), 20,
            "retirement must immediately derive the rate from the remaining live peers");
        assert_eq!(qos.users[&8].custom_fps, Some(20));
        assert_eq!(qos.users.len(), 1);
        qos.on_connection_close(8);
        assert!(qos.users.is_empty());
        assert_eq!(qos.fps(), FPS);
    }

    #[test]
    fn pending_probe_observation_preserves_completed_rtt_history() {
        let mut qos = healthy_controller();
        let samples = qos.users[&7].delay.rtt_calculator.samples.clone();
        let delays = qos.users[&7].delay.delay_history.clone();
        for elapsed in [2001, 3000, 5000] {
            qos.user_delay_response_elapsed(7, elapsed);
            assert_eq!(qos.fps(), MIN_FPS + 1);
        }
        assert_eq!(qos.users[&7].delay.rtt_calculator.samples, samples,
            "one unanswered probe cannot manufacture completed RTT measurements");
        assert_eq!(qos.users[&7].delay.delay_history, delays);
        assert!(qos.users[&7].delay.avg_delay() >= 4980);
    }

    #[test]
    fn pictures_that_the_line_cannot_carry_get_smaller_until_it_can() {
        // The pacer keeps the measured delay at the round trip, however slow the line is.
        for (line, begins_with) in [(1500.0f32, 6000), (100_000.0, 4000)] {
            let mut qos = healthy_controller();
            qos.user_image_quality(7, ImageQuality::Best.value());
            let per_ratio = begins_with as f32 / qos.ratio();
            let mut bitrate = begins_with;
            let mut loads = Vec::new();
            for _ in 0..120 {
                store_test_bitrate(&mut qos, bitrate);
                let load = bitrate as f32 / line;
                loads.push(load);
                qos.user_line_load(7, load);
                qos.user_network_delay(7, 20);
                qos.adjust_ratio_instant = Instant::now().checked_sub(Duration::from_secs(4)).unwrap();
                qos.update_test_display_data("monitor", 100);
                bitrate = (qos.ratio() * per_ratio) as u32;
            }
            let last = loads[loads.len() - 1];
            if line < 2000.0 {
                assert!(loads[0] > 3.0 && last < 1.0, "{} to {}", loads[0], last);
            } else {
                assert!(bitrate >= begins_with && qos.fps() == FPS, "a fast line keeps {bitrate} at {}", qos.fps());
            }
        }
    }

    #[test]
    fn a_long_way_is_no_congestion_neither_at_the_start_nor_after_a_move() {
        let mut qos = healthy_controller();
        qos.on_connection_open(8);
        qos.on_connection_close(7);
        qos.new_user_instant = Instant::now().checked_sub(Duration::from_secs(2)).unwrap();
        let rates = |qos: &mut VideoQoS, delay| -> Vec<u32> {
            (0..12).map(|_| { qos.user_network_delay(8, delay); qos.fps() }).collect()
        };
        let new = rates(&mut qos, 300);
        assert!(new[0] >= INIT_FPS && new[11] == FPS, "{new:?}");
        // The same way, and now there is a queue in it.
        assert!(rates(&mut qos, 700)[11] < 10);
        assert_eq!(rates(&mut qos, 300)[11], FPS);
        qos.user_moved(8);
        assert_eq!(rates(&mut qos, 600), [FPS; 12]);
        // Back at a near place, a queue is seen at once.
        qos.user_moved(8);
        assert_eq!(rates(&mut qos, 20), [FPS; 12]);
        assert!(rates(&mut qos, 320)[2] <= 10);
    }

    #[test]
    fn completed_probe_reply_retires_pending_congestion() {
        let mut qos = healthy_controller();
        qos.user_delay_response_elapsed(7, 2500);
        assert!(qos.users[&7].delay.pending_delay.is_some());
        qos.user_network_delay(7, 2500);
        assert!(qos.users[&7].delay.pending_delay.is_none(),
            "an observed reply completes the pending probe immediately");
        assert_eq!(qos.users[&7].delay.delay_history.back(), Some(&2500));
        assert_eq!(qos.users[&7].delay.rtt_calculator.samples.back(), Some(&2500));
    }

    #[test]
    fn pending_probe_congestion_controls_rate_and_quality() {
        let mut qos = healthy_controller();
        qos.new_display("monitor".to_owned());
        qos.set_test_support("monitor", true);
        store_test_bitrate(&mut qos, 2000);
        qos.user_delay_response_elapsed(7, 2000);
        assert_eq!(qos.fps(), FPS);
        let ratio = qos.ratio();
        qos.user_delay_response_elapsed(7, 4000);
        assert_eq!(qos.fps(), MIN_FPS + 1);
        assert!(qos.users[&7].delay.avg_delay() >= DELAY_THRESHOLD_150MS);
        qos.adjust_ratio(true);
        assert!(qos.ratio() < ratio,
            "an unanswered probe must still lower the sending bitrate");
        qos.user_delay_response_elapsed(999, 4000);
        assert_eq!(qos.users.len(), 1);
        assert_eq!(qos.fps(), MIN_FPS + 1);
    }

    #[test]
    fn fresh_probes_after_outage_restore_rate_without_reopening_user() {
        let mut qos = healthy_controller();
        qos.user_custom_fps(7, 20);
        for _ in 0..3 {
            qos.user_delay_response_elapsed(7, 2500);
            assert_eq!(qos.fps(), MIN_FPS + 1);
            qos.user_network_delay(7, 2500);
            for _ in 0..60 {
                qos.user_delay_response_elapsed(7, 0);
                qos.user_network_delay(7, 20);
                assert!((MIN_FPS..=20).contains(&qos.fps()));
            }
            assert_eq!(qos.fps(), 20);
            assert_eq!(qos.users.len(), 1);
        }
        qos.on_connection_close(7);
        assert!(qos.users.is_empty());
        assert_eq!(qos.fps(), FPS);
    }

    #[test]
    fn shared_rate_limit_does_not_manufacture_higher_rate_estimates() {
        let mut qos = healthy_pair();
        qos.user_custom_fps(8, MAX_FPS);
        qos.user_custom_fps(7, 5);
        // A newly requested shared limit is effective before its owner's next reply.
        qos.user_network_delay(8, 20);
        for _ in 0..60 {
            qos.user_network_delay(7, 20);
            qos.user_network_delay(8, 20);
            assert_eq!(qos.fps(), 5);
        }
        assert_eq!(qos.users[&8].delay.fps, Some(FPS),
            "low delay at a restricted sending rate cannot prove higher capacity");
        qos.on_connection_close(7);
        assert_eq!(qos.fps(), FPS);
        for _ in 0..60 {
            qos.user_network_delay(8, 20);
        }
        assert_eq!(qos.fps(), MAX_FPS,
            "new feedback at the unrestricted rate must still allow adaptation");
        let mut streak_outcomes = Vec::new();
        for pending in [false, true] {
            for restricted_samples in [1, 2, 4, 5] {
                let mut qos = healthy_pair();
                qos.user_custom_fps(8, MAX_FPS);
                if pending {
                    qos.user_delay_response_elapsed(7, 4000);
                } else {
                    qos.user_custom_fps(7, 5);
                }
                for _ in 0..restricted_samples {
                    qos.user_network_delay(8, 20);
                }
                let restricted_fps = qos.fps();
                let quick = qos.users[&8].delay.quick_increase_fps_count;
                let stable = qos.users[&8].delay.increase_fps_count;
                qos.on_connection_close(7);
                let mut fresh_rates = Vec::new();
                for _ in 0..3 {
                    qos.user_network_delay(8, 20);
                    fresh_rates.push(qos.fps());
                }
                println!("VIDEO_QOS_CONGESTION=observed kind=restricted-streak pending={pending} restricted_samples={restricted_samples} restricted_fps={restricted_fps} quick={quick} stable={stable} fresh_rates={fresh_rates:?}");
                streak_outcomes.push(restricted_fps == if pending { 2 } else { 5 }
                    && quick == 0 && stable == 0 && fresh_rates == [FPS, FPS, FPS + 6]);
            }
        }
        assert!(streak_outcomes.into_iter().all(|ok| ok),
            "restricted feedback cannot seed either FPS increase streak after release");
        let mut outcomes = Vec::new();
        for (excess, expected_fps, expected_quick) in [(49, 36, 2), (50, 31, 1), (51, 31, 1)] {
            let mut qos = healthy_controller();
            qos.user_custom_fps(7, MAX_FPS);
            let mut observed_excess = 0;
            for delay in [20, 20, 20 + 2 * excess, 20, 20] {
                qos.user_network_delay(7, delay);
                observed_excess = observed_excess.max(qos.users[&7].delay.avg_delay());
            }
            let actual_fps = qos.fps();
            let actual_quick = qos.users[&7].delay.quick_increase_fps_count;
            println!("VIDEO_QOS_CONGESTION=observed kind=quick-boundary excess_ms={excess} observed_excess_ms={observed_excess} expected_fps={expected_fps} actual_fps={actual_fps} expected_quick={expected_quick} actual_quick={actual_quick}");
            outcomes.push(observed_excess == excess && actual_fps == expected_fps
                && actual_quick == expected_quick);
        }
        assert!(outcomes.into_iter().all(|ok| ok),
            "only consecutive delay samples below 50 ms may trigger rapid FPS probing");
    }

    fn controller_with_baseline(round_trip: u32) -> VideoQoS {
        let mut qos = VideoQoS::default();
        qos.on_connection_open(7);
        qos.new_user_instant = Instant::now().checked_sub(Duration::from_secs(2)).unwrap();
        qos.new_display("monitor".to_owned());
        qos.set_test_support("monitor", true);
        store_test_bitrate(&mut qos, 2000);
        for _ in 0..120 {
            qos.user_network_delay(7, round_trip);
            qos.adjust_ratio(true);
        }
        qos
    }

    #[test]
    fn baseline_round_trip_is_not_congestion() {
        let mut outcomes = Vec::new();
        for round_trip in [150, 250, 1000] {
            let mut qos = controller_with_baseline(round_trip);
            let excess = qos.users[&7].delay.avg_delay();
            let fps = qos.fps();
            let quality_restored = qos.ratio() == qos.latest_quality().ratio();
            println!("VIDEO_QOS_BASE_RTT=observed rtt_ms={round_trip} excess_ms={excess} fps={fps} quality_restored={quality_restored}");
            outcomes.push(excess == 0 && fps == FPS && quality_restored);
        }
        assert!(outcomes.into_iter().all(|ok| ok),
            "completed delay equal to its learned baseline has no excess congestion");
    }

    #[test]
    fn baseline_round_trip_recovers_after_pending_outage() {
        let mut qos = controller_with_baseline(250);
        qos.user_custom_fps(7, 20);
        let mut outcomes = Vec::new();
        for cycle in 0..3 {
            qos.user_delay_response_elapsed(7, 4000);
            assert!((MIN_FPS..=MIN_FPS + 1).contains(&qos.fps()));
            qos.adjust_ratio(true);
            qos.user_network_delay(7, 4250);
            for _ in 0..120 {
                qos.user_network_delay(7, 250);
                qos.adjust_ratio(true);
            }
            let excess = qos.users[&7].delay.avg_delay();
            let fps = qos.fps();
            let quality_restored = qos.ratio() == qos.latest_quality().ratio();
            let pending_retired = qos.users[&7].delay.pending_delay.is_none();
            let owner_preserved = qos.users.len() == 1 && qos.users[&7].custom_fps == Some(20);
            println!("VIDEO_QOS_RECOVERY=observed cycle={cycle} excess_ms={excess} fps={fps} quality_restored={quality_restored} pending_retired={pending_retired} owner_preserved={owner_preserved}");
            outcomes.push(excess == 0 && fps == 20 && quality_restored
                && pending_retired && owner_preserved);
        }
        assert!(outcomes.into_iter().all(|ok| ok),
            "fresh feedback must restore the same viewer's rate and quality after each outage");
    }

    #[test]
    fn excess_delay_above_baseline_still_reduces_rate() {
        let mut qos = controller_with_baseline(250);
        let previous_fps = qos.fps();
        let previous_ratio = qos.ratio();
        for _ in 0..6 {
            qos.user_network_delay(7, 1500);
            qos.adjust_ratio(true);
        }
        let excess = qos.users[&7].delay.avg_delay();
        let rate_reduced = qos.fps() < previous_fps;
        let quality_not_increased = qos.ratio() <= previous_ratio;
        println!("VIDEO_QOS_CONGESTION=observed excess_ms={excess} rate_reduced={rate_reduced} quality_not_increased={quality_not_increased}");
        assert!(excess >= DELAY_THRESHOLD_150MS && rate_reduced && quality_not_increased);

        let mut outcomes = Vec::new();
        for quality in [ImageQuality::Low, ImageQuality::Balanced, ImageQuality::Best] {
            for excess in [150, 199, 200, 299, 300, 599, 600, 1000] {
                let mut qos = controller_with_baseline(20);
                qos.user_image_quality(7, quality.value());
                qos.user_custom_fps(7, 20);
                for _ in 0..2 {
                    qos.user_network_delay(7, 4020);
                }
                assert_eq!(qos.fps(), MIN_FPS);
                let mut rates = Vec::new();
                let mut nonincreasing = true;
                for _ in 0..3 {
                    let before = qos.fps();
                    qos.user_network_delay(7, 20 + excess);
                    nonincreasing &= qos.fps() <= before;
                    rates.push(qos.fps());
                }
                let measured = qos.users[&7].delay.avg_delay();
                for _ in 0..60 {
                    qos.user_network_delay(7, 20);
                }
                let recovered = qos.fps() == 20 && qos.users.len() == 1
                    && qos.users[&7].custom_fps == Some(20)
                    && qos.users[&7].delay.avg_delay() == 0;
                println!("VIDEO_QOS_CONGESTION=observed kind=post-outage quality={quality:?} excess_ms={excess} measured_ms={measured} rates={rates:?} nonincreasing={nonincreasing} recovered={recovered}");
                outcomes.push(measured == excess && nonincreasing && recovered);
            }
        }
        let failures = outcomes.iter().filter(|&&ok| !ok).count();
        println!("VIDEO_QOS_CONGESTION=complete kind=post-outage cases={} failures={failures}", outcomes.len());
        assert_eq!(failures, 0,
            "continued congestion cannot justify increasing the sending rate after an outage");

        let mut quality_outcomes = Vec::new();
        for quality in [ImageQuality::Low.value(), ImageQuality::Balanced.value(),
            ImageQuality::Best.value(), 75 << 8] {
            for excess in [150, 199, 200, 299, 300, 499, 500, 1000] {
                for remaining_bitrate in [0, 100] {
                    let mut qos = controller_with_baseline(20);
                    qos.user_custom_fps(7, 20);
                    qos.user_image_quality(7, quality);
                    let target = qos.latest_quality();
                    store_test_bitrate(&mut qos, 10000);
                    let retiring = qos.displays["monitor"].generation.clone();
                    let surviving = qos.new_display("survivor".into());
                    assert!(qos.set_support_changing_quality("survivor", &surviving, true));
                    assert!(qos.set_display_bitrate("survivor", &surviving, remaining_bitrate));
                    qos.user_delay_response_elapsed(7, 4000);
                    for _ in 0..20 { qos.adjust_ratio(true); }
                    let before = qos.ratio();
                    assert!(before < target.ratio());
                    qos.remove_display("monitor", &retiring);
                    for _ in 0..2 { qos.user_network_delay(7, 20 + excess); }
                    let measured = qos.users[&7].delay.avg_delay();
                    let mut ratios = Vec::new();
                    let mut nonincreasing = true;
                    for _ in 0..3 {
                        let previous = qos.ratio();
                        qos.adjust_ratio(true);
                        let ratio = qos.ratio();
                        nonincreasing &= ratio.is_finite() && ratio <= previous
                            && ratio >= BR_MIN_HIGH_RESOLUTION;
                        ratios.push(ratio);
                    }
                    for _ in 0..60 {
                        qos.user_network_delay(7, 20);
                        qos.adjust_ratio(true);
                    }
                    let recovered = qos.ratio() == target.ratio() && qos.fps() == 20
                        && qos.users[&7].delay.avg_delay() == 0;
                    let owner = qos.users.len() == 1 && qos.users[&7].custom_fps == Some(20)
                        && qos.latest_quality() == target && qos.displays.len() == 1
                        && qos.is_display_current("survivor", &surviving)
                        && qos.bitrate() == remaining_bitrate;
                    println!("VIDEO_QOS_CONGESTION=observed kind=quality-floor quality={target:?} excess_ms={excess} measured_ms={measured} remaining_kbps={remaining_bitrate} before={before} ratios={ratios:?} nonincreasing={nonincreasing} recovered={recovered} owner={owner}");
                    quality_outcomes.push(measured == excess && nonincreasing && recovered && owner);
                }
            }
        }
        let failures = quality_outcomes.iter().filter(|&&ok| !ok).count();
        println!("VIDEO_QOS_CONGESTION=complete kind=quality-floor cases={} failures={failures}", quality_outcomes.len());
        assert_eq!(failures, 0,
            "a changed bitrate floor cannot increase quality during continued congestion");
    }

    fn beside(held_back: f32, rate: f32) -> BesideOtherData { BesideOtherData { held_back, share: 0.3, rate: Some(rate) } }

    /// The delays are from before the paste, or there are none, after a move. Before, the quality followed them all the time.
    #[test]
    fn beside_a_paste_the_quality_falls_only_if_pictures_wait_and_comes_back() {
        for has_moved in [false, true] {
            let mut qos = healthy_controller().with_a_display();
            let quality = qos.ratio();
            qos.user_delay_beside_other_data(7, beside(0.0, 12.0), false);
            if has_moved {
                qos.user_moved(7);
            }
            // Somebody types, or nothing changes, or much does and most of it goes.
            for pictures in [15, 0, 45].repeat(10) {
                qos.user_delay_beside_other_data(7, beside(0.4, 12.0), false);
                assert_eq!(qos.adjusted_quality(pictures), quality, "{has_moved}");
            }
            for _ in 0..6 {
                qos.user_delay_beside_other_data(7, beside(0.7, 12.0), false);
                qos.adjusted_quality(20);
            }
            let small = qos.ratio();
            assert!(small < quality * 0.8, "{has_moved}: {small} of {quality}");
            for _ in 0..20 {
                qos.user_delay_beside_other_data(7, beside(0.1, 12.0), false);
                qos.adjusted_quality(20);
            }
            assert_eq!(qos.ratio(), quality, "{has_moved}: no higher than before");
        }
    }

    /// Somebody reads or types after the network had to catch up. Before, only a screen that moved brought the quality back.
    #[test]
    fn a_calm_screen_gets_the_chosen_quality_back() {
        for quality in [ImageQuality::Best.value(), ImageQuality::Balanced.value(), ImageQuality::Low.value(), 75 << 8] {
            for (bitrate, paste) in [(700, None), (30_000, None), (700, Some(0.0)), (30_000, Some(0.2))] {
                let mut qos = healthy_controller().with_a_display();
                qos.user_image_quality(7, quality);
                store_test_bitrate(&mut qos, bitrate);
                let chosen = qos.ratio();
                for _ in 0..12 {
                    qos.user_network_delay(7, 700);
                    qos.adjusted_quality(20);
                }
                let low = qos.ratio();
                assert!(low < chosen * 0.8, "{quality} {bitrate}: {low} of {chosen}");
                let mut calm = |delay: u32, pictures: usize| {
                    for _ in 0..3 {
                        match paste {
                            Some(share) => qos.user_delay_beside_other_data(7, beside(share, 12.0), false),
                            None => qos.user_network_delay(7, delay),
                        }
                    }
                    qos.adjusted_quality(pictures)
                };
                if paste.is_none() {
                    // The probes still have to wait.
                    assert!(calm(400, 2) <= low, "{quality} {bitrate}");
                }
                let back: Vec<_> = [0, 5, 2, 4].iter().map(|pictures| calm(20, *pictures)).collect();
                assert_eq!(back[3], chosen, "{quality} {bitrate} {paste:?}: {back:?}");
                assert!(calm(20, 0) == chosen, "no more than what was chosen");
            }
        }
        // At 700 kbit/s for the chosen quality. Of a line that is known, four fifths are for the pictures, or a third beside a paste.
        // One that has never been full says nothing.
        for (line, is_full, paste, share) in [
            (500, true, false, 400.0 / 700.0), (500, false, false, 1.0), (4_000, true, false, 1.0),
            (500, true, true, 0.0), (1_600, true, true, 528.0 / 700.0),
        ] {
            let mut qos = healthy_controller().with_a_display();
            store_test_bitrate(&mut qos, 700);
            let chosen = qos.ratio();
            for _ in 0..12 {
                qos.user_network_delay(7, 700);
                qos.adjusted_quality(20);
            }
            let low = qos.ratio();
            qos.user_line_speed(7, line as f32 * 125.0);
            qos.user_line_is_full(7, is_full.then_some(line as f32 * 125.0));
            for _ in 0..10 {
                match paste {
                    true => qos.user_delay_beside_other_data(7, beside(0.0, 12.0), false),
                    false => qos.user_network_delay(7, 20),
                }
                qos.adjusted_quality(3);
            }
            let expected = low.max(chosen * share);
            assert!((qos.ratio() - expected).abs() < 0.01, "{line} {paste}: {} instead of {expected}", qos.ratio());
        }
        // Few pictures go because they have to wait for the paste.
        let mut qos = healthy_controller().with_a_display();
        for _ in 0..6 {
            qos.user_delay_beside_other_data(7, beside(0.7, 2.0), false);
            qos.adjusted_quality(4);
        }
        let low = qos.ratio();
        qos.user_delay_beside_other_data(7, beside(0.4, 2.0), false);
        assert_eq!(qos.adjusted_quality(4), low);
    }

    /// The viewer has crashed or its computer is off, and its user connects from another one. The host notices only later that the first
    /// one is gone.
    #[test]
    fn a_new_viewer_does_not_get_the_quality_that_a_dead_one_has_left() {
        for others_answer in [false, true] {
            let mut qos = healthy_controller().with_a_display();
            let chosen = qos.ratio();
            if others_answer {
                qos.on_connection_open(9);
                qos.user_network_delay(9, 20);
            }
            for seconds in 1..20 {
                qos.user_delay_response_elapsed(7, seconds * 1000);
                qos.adjusted_quality(0);
            }
            qos.user_silent(7, true);
            let low = qos.ratio();
            assert!(low < chosen * 0.8);
            qos.on_connection_open(8);
            assert_eq!(qos.ratio(), if others_answer { low } else { chosen });
        }
    }

    /// At 1 Mbit/s a film of usual quality takes three quarters of the line, and a paste beside it stood nearly still for a minute.
    #[test]
    fn pictures_that_take_more_than_half_of_the_line_become_smaller_soon() {
        let mut qos = healthy_controller().with_a_display();
        let chosen = qos.ratio();
        for _ in 0..5 {
            qos.user_delay_beside_other_data(7, BesideOtherData { share: 0.75, ..beside(0.4, 6.0) }, false);
            qos.adjusted_quality(20);
        }
        assert!(qos.ratio() < chosen * 0.6, "after 15 seconds: {} of {chosen}", qos.ratio());
        let small = qos.ratio();
        qos.user_delay_beside_other_data(7, BesideOtherData { share: 0.45, ..beside(0.4, 6.0) }, false);
        assert_eq!(qos.adjusted_quality(20), small);
    }

    /// How far the quality comes back in a paste in which nothing has to wait.
    fn quality_in_a_calm_paste(qos: &mut VideoQoS) -> f32 {
        for _ in 0..40 {
            qos.user_delay_beside_other_data(7, beside(0.0, 30.0), false);
            qos.adjusted_quality(20);
        }
        qos.ratio()
    }

    #[test]
    fn a_quality_that_is_chosen_beside_a_paste_counts() {
        let mut qos = healthy_controller().with_a_display();
        let lower = |qos: &mut VideoQoS| for _ in 0..6 {
            qos.user_delay_beside_other_data(7, beside(0.7, 12.0), false);
            qos.adjusted_quality(20);
        };
        lower(&mut qos);
        // The picture is blurred, so the user wants the best.
        qos.user_image_quality(7, ImageQuality::Best.value());
        assert_eq!(qos.ratio(), BR_BEST);
        lower(&mut qos);
        assert!(qos.ratio() < BR_BEST * 0.8);
        assert_eq!(quality_in_a_calm_paste(&mut qos), BR_BEST);
        // It was the wish of another viewer, who leaves.
        qos.on_connection_open(8);
        qos.user_image_quality(8, ImageQuality::Low.value());
        qos.user_delay_beside_other_data(7, beside(0.0, 30.0), false);
        qos.adjusted_quality(20);
        qos.on_connection_close(8);
        assert_eq!(quality_in_a_calm_paste(&mut qos), BR_BEST);
    }

    /// Between them the quality has no time to come back. Before, each of them began with what the one before had left.
    #[test]
    fn several_pastes_do_not_lower_the_quality_step_by_step() {
        for is_silent in [false, true] {
            let mut qos = healthy_controller().with_a_display();
            qos.on_connection_open(8);
            let before = qos.ratio();
            for _ in 0..60 {
                qos.user_network_delay(8, 20);
            }
            for _ in 0..4 {
                for _ in 0..6 {
                    qos.user_delay_beside_other_data(7, beside(0.7, 12.0), false);
                    qos.adjusted_quality(20);
                }
                // One judgement without a paste: it is over, or that viewer says nothing for some seconds.
                match is_silent {
                    true => qos.user_silent(7, true),
                    false => qos.user_network_delay(7, 20),
                }
                qos.adjusted_quality(20);
                qos.user_silent(7, false);
            }
            assert!(qos.ratio() < before * 0.6);
            assert_eq!(quality_in_a_calm_paste(&mut qos), before, "{is_silent}");
            // After it the usual rules hold again.
            for _ in 0..3 {
                qos.user_network_delay(7, 20);
                qos.adjusted_quality(20);
            }
            assert!(qos.ratio_before.is_none() && qos.ratio() >= before);
        }
    }

    #[test]
    fn a_paste_of_one_viewer_does_not_hide_the_bad_network_of_another() {
        let mut qos = healthy_controller().with_a_display();
        qos.on_connection_open(8);
        let quality = qos.ratio();
        for _ in 0..5 {
            qos.user_network_delay(8, 20);
        }
        for _ in 0..5 {
            qos.user_delay_beside_other_data(7, beside(0.0, 30.0), false);
            qos.user_network_delay(8, 600);
            qos.adjusted_quality(20);
        }
        assert!(qos.ratio() < quality * 0.8, "{} of {quality}", qos.ratio());
    }

    #[test]
    fn only_with_others_the_rate_follows_what_can_go_beside_a_paste() {
        let mut qos = healthy_controller();
        qos.user_delay_beside_other_data(7, beside(0.6, 12.4), true);
        assert_eq!(qos.fps(), FPS, "nobody else gets a key frame for it");
        qos.on_connection_open(8);
        qos.new_user_instant = Instant::now().checked_sub(Duration::from_secs(2)).unwrap();
        for _ in 0..60 {
            qos.user_network_delay(8, 20);
        }
        qos.user_delay_beside_other_data(7, beside(0.6, 12.4), false);
        assert_eq!(qos.fps(), FPS);
        // After a move it waits for a key frame, and nobody knows yet what can go.
        qos.user_delay_beside_other_data(7, BesideOtherData::default(), true);
        assert_eq!(qos.fps(), FPS);
        for expected in [22, 16, 12] {
            qos.user_delay_beside_other_data(7, beside(0.6, 12.4), true);
            assert_eq!(qos.fps(), expected);
        }
        qos.user_delay_beside_other_data(7, beside(0.6, 12.4), false);
        assert_eq!(qos.fps(), 13);
        // Few pictures went, and those came fast. Or it was a key frame, and that took two seconds.
        for rate in [60.0, 1.5] {
            qos.user_delay_beside_other_data(7, beside(0.0, rate), true);
            assert_eq!(qos.fps(), 9);
            for _ in 0..4 {
                qos.user_delay_beside_other_data(7, beside(0.0, 12.4), false);
            }
            assert_eq!(qos.fps(), 13);
        }
        qos.on_connection_close(7);
        qos.user_network_delay(8, 20);
        assert_eq!(qos.fps(), FPS);
    }

    /// On a line of 4 Mbit/s a part of a clip takes 0.13 seconds, and each probe behind it as much longer.
    #[test]
    fn a_probe_beside_a_paste_does_not_lower_the_rate() {
        let mut qos = healthy_controller();
        for _ in 0..20 {
            qos.user_delay_beside_other_data(7, beside(0.6, 18.0), true);
        }
        assert_eq!(qos.fps(), FPS);
        // The network itself becomes slow, and then the paste begins.
        for _ in 0..5 {
            qos.user_network_delay(7, 600);
        }
        let low = qos.fps();
        assert!(low < 12, "{low}");
        for _ in 0..FPS {
            qos.user_delay_beside_other_data(7, beside(0.6, 18.0), true);
        }
        assert_eq!(qos.fps(), FPS, "the pacer lets no more go than arrive in time");
        // After the paste it judges again.
        for _ in 0..5 {
            qos.user_network_delay(7, 600);
        }
        assert!(qos.fps() < 12, "{}", qos.fps());
    }

    #[test]
    fn two_fresh_replies_retire_a_completed_delay_spike() {
        let mut qos = healthy_controller();
        qos.user_custom_fps(7, 20);
        qos.user_network_delay(7, 2020);
        qos.user_network_delay(7, 20);
        assert!(qos.users[&7].delay.avg_delay() >= DELAY_THRESHOLD_150MS);
        qos.user_network_delay(7, 20);
        let excess = qos.users[&7].delay.avg_delay();
        let retained = qos.users[&7].delay.delay_history.len();
        let owner_preserved = qos.users.len() == 1 && qos.users[&7].custom_fps == Some(20);
        println!("VIDEO_QOS_DELAY_WINDOW=observed excess_ms={excess} retained={retained} fps={} owner_preserved={owner_preserved}", qos.fps());
        assert_eq!(excess, 0, "two fresh replies must retire the preceding spike");
        assert_eq!(retained, 2);
        assert!(qos.fps() >= 10 && owner_preserved);
    }

    #[test]
    fn delay_average_accepts_the_full_u32_measurement_domain() {
        let mut delay = UserDelay::default();
        // The round trip, which is subtracted.
        delay.add_delay(0);
        delay.add_delay(u32::MAX);
        delay.add_delay(u32::MAX - 2);
        let average = delay.avg_delay();
        delay.pending_delay = Some(u32::MAX);
        let pending = delay.avg_delay();
        println!("VIDEO_QOS_DELAY_RANGE=observed average_ms={average} pending_ms={pending}");
        assert_eq!(average, u32::MAX - 1);
        assert_eq!(pending, u32::MAX);
    }

    #[test]
    fn large_completed_delays_recover_in_the_same_controller() {
        let mut qos = healthy_controller();
        qos.user_custom_fps(7, 20);
        qos.user_network_delay(7, u32::MAX);
        qos.user_network_delay(7, u32::MAX - 2);
        let excess = qos.users[&7].delay.avg_delay();
        assert!(excess >= DELAY_THRESHOLD_150MS && qos.fps() == MIN_FPS);
        qos.user_delay_response_elapsed(7, u128::MAX);
        let pending_excess = qos.users[&7].delay.avg_delay();
        assert!(pending_excess >= excess);
        qos.user_network_delay(7, 20);
        qos.user_network_delay(7, 20);
        let recovered = qos.users[&7].delay.avg_delay();
        let owner_preserved = qos.users.len() == 1 && qos.users[&7].custom_fps == Some(20)
            && qos.users[&7].delay.pending_delay.is_none();
        println!("VIDEO_QOS_DELAY_RECOVERY=observed excess_ms={excess} pending_excess_ms={pending_excess} recovered_ms={recovered} fps={} owner_preserved={owner_preserved}", qos.fps());
        assert_eq!(recovered, 0);
        assert!(qos.fps() >= 10 && owner_preserved);
    }

    #[test]
    fn beside_a_film_the_parts_live_on_what_it_leaves() {
        let mut qos = healthy_controller();
        let pauses = |qos: &VideoQoS| [true, false].map(|is_still| qos.pause_after_part(is_still).map(|pause| pause.as_millis()));
        assert_eq!(pauses(&qos), [Some(200), Some(200)]);
        qos.user_line_load(7, 0.5);
        assert_eq!(pauses(&qos), [Some(200), Some(200)]);
        qos.user_line_load(7, 0.8);
        assert_eq!(pauses(&qos), [Some(200), None]);
        // Another viewer does not make the line of the first one free.
        qos.on_connection_open(8);
        assert_eq!(pauses(&qos), [Some(200), None]);
        qos.on_connection_close(8);
        qos.user_line_load(7, 0.0);
        qos.user_custom_fps(7, 10);
        assert_eq!(pauses(&qos), [Some(200), Some(600)]);
        qos.user_delay_beside_other_data(7, beside(0.0, 12.0), false);
        assert_eq!(pauses(&qos), [Some(200), Some(1_000)]);
    }

    /// A letter that is typed next waits for the part of a resting picture that is on the line.
    #[test]
    fn a_part_of_a_resting_picture_suits_the_slowest_line() {
        let mut qos = VideoQoS::default().with_a_display();
        qos.on_connection_open(1);
        assert_eq!(qos.part(true).bytes, 12_500, "a tenth of a second at 1 Mbit/s, as long as nobody knows the line");
        qos.user_line_speed(1, 1_000_000.0);
        assert_eq!(qos.part(true).bytes, 100_000);
        // From the network at home to that of a phone.
        qos.user_moved(1);
        assert_eq!(qos.part(true).bytes, 12_500);
        qos.user_line_speed(1, 1_000_000.0);
        qos.on_connection_open(2);
        assert_eq!(qos.part(true).bytes, 12_500, "the line of the new viewer");
        qos.user_line_speed(2, 500_000.0);
        assert_eq!(qos.part(true).bytes, 50_000);
        // Its network is gone, and nobody waits for it.
        qos.user_silent(2, true);
        assert_eq!(qos.part(true).bytes, 100_000);
        // All displays can rest at the same time.
        qos.new_display("monitor1".to_owned());
        assert_eq!(qos.part(true).bytes, 50_000);
        // What the user has chosen, and not what a bad network leaves of it.
        qos.user_image_quality(1, ImageQuality::Best.value());
        qos.ratio = BR_MIN;
        assert_eq!(qos.part(true).quality, BR_BEST);
    }
}
