//! What a Remote or ViewCamera session contributes to the video state that all viewers share.

use crate::server::{video_qos::VideoQoS, video_service::VIDEO_QOS};
use hbb_common::{
    message_proto::{ImageQuality, OptionMessage, SupportedDecoding},
    protobuf::Enum,
    tokio::time::{Duration, Instant},
};
use scrap::codec::PeerDecoding;
use std::collections::HashMap;

/// The shortest time between two restarts of the same kind that one peer can cause.
const RESTART_INTERVAL: Duration = Duration::from_millis(500);

/// A peer request that restarts an encoder which other viewers may be watching.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Restart {
    /// Another choice of codec, for every encoder.
    Decoding,
    /// Another key-frame interval, for every encoder.
    Recording,
    /// A new capture of one display.
    Display(usize),
}

struct Grant {
    next: Instant,
    waiting: bool,
}

/// Grants each restart at most once per `RESTART_INTERVAL`. A request that comes too early waits for
/// the end of the interval, so the last one always takes effect.
#[derive(Default)]
struct RestartBudget(HashMap<Restart, Grant>);

impl RestartBudget {
    /// Returns whether to restart now. Otherwise `take_due` returns the request later.
    fn request(&mut self, restart: Restart, now: Instant) -> bool {
        self.0.retain(|_, grant| grant.waiting || now < grant.next);
        if let Some(grant) = self.0.get_mut(&restart) {
            grant.waiting = true;
            return false;
        }
        self.0.insert(restart, Self::granted(now));
        true
    }

    fn due(&self) -> Option<Instant> {
        self.0
            .values()
            .filter(|grant| grant.waiting)
            .map(|grant| grant.next)
            .min()
    }

    fn take_due(&mut self, now: Instant) -> Vec<Restart> {
        let mut due = Vec::new();
        for (restart, grant) in &mut self.0 {
            if grant.waiting && grant.next <= now {
                *grant = Self::granted(now);
                due.push(*restart);
            }
        }
        due
    }

    fn granted(now: Instant) -> Grant {
        Grant {
            next: now + RESTART_INTERVAL,
            waiting: false,
        }
    }
}

/// The only access a connection has to the shared codec choice, rate control and refresh. A session
/// of another type never gets one, and everything it registered ends when it is dropped.
pub(super) struct VideoPeer {
    conn_id: i32,
    decoding: PeerDecoding,
    wanted_decoding: Option<SupportedDecoding>,
    wanted_recording: bool,
    restarts: RestartBudget,
    was_served: bool,
}

impl VideoPeer {
    pub(super) fn open(conn_id: i32, decoding: Option<SupportedDecoding>) -> Self {
        VIDEO_QOS.lock().unwrap().on_connection_open(conn_id);
        Self {
            conn_id,
            decoding: PeerDecoding::new(decoding.clone()),
            wanted_decoding: decoding,
            wanted_recording: false,
            restarts: RestartBudget::default(),
            was_served: true,
        }
    }

    pub(super) fn update_qos(&self, update: impl FnOnce(&mut VideoQoS, i32)) {
        let mut qos = VIDEO_QOS.lock().unwrap();
        update(&mut *qos, self.conn_id);
    }

    /// Applies the options that change what all viewers are sent.
    pub(super) fn apply_options(&mut self, options: &OptionMessage, now: Instant) {
        let image_quality = match options.image_quality.enum_value() {
            Ok(ImageQuality::NotSet) => options.custom_image_quality,
            Ok(quality) => quality.value(),
            Err(_) => 0,
        };
        if image_quality > 0 {
            self.update_qos(|qos, id| qos.user_image_quality(id, image_quality));
        }
        if options.custom_fps > 0 {
            self.update_qos(|qos, id| qos.user_custom_fps(id, options.custom_fps as _));
        }
        if options.supported_decoding.is_some()
            && self.wanted_decoding.as_ref() != options.supported_decoding.as_ref()
        {
            self.wanted_decoding = options.supported_decoding.as_ref().cloned();
            if self.restarts.request(Restart::Decoding, now) {
                self.declare_wanted_decoding();
            }
        }
    }

    /// Whether the viewer can decode what the host sends.
    pub(super) fn is_served(&self) -> bool {
        self.decoding.is_served()
    }

    /// Whether negotiation has left the viewer without a codec since the last call.
    pub(super) fn lost_its_codec(&mut self) -> bool {
        let served = self.decoding.is_served();
        std::mem::replace(&mut self.was_served, served) && !served
    }

    /// Notes whether the viewer is recording.
    pub(super) fn set_recording(&mut self, recording: bool, now: Instant) {
        if self.wanted_recording != recording {
            self.wanted_recording = recording;
            if self.restarts.request(Restart::Recording, now) {
                self.declare_wanted_recording();
            }
        }
    }

    /// Returns whether to refresh `display` now. Otherwise `take_due` returns it later.
    pub(super) fn request_refresh(&mut self, display: usize, now: Instant) -> bool {
        self.restarts.request(Restart::Display(display), now)
    }

    /// When the next waiting request is due.
    pub(super) fn restart_due(&self) -> Option<Instant> {
        self.restarts.due()
    }

    /// Applies the changes that are due, and returns the displays to refresh.
    pub(super) fn take_due(&mut self, now: Instant) -> Vec<usize> {
        let mut displays = Vec::new();
        for restart in self.restarts.take_due(now) {
            match restart {
                Restart::Decoding => self.declare_wanted_decoding(),
                Restart::Recording => self.declare_wanted_recording(),
                Restart::Display(display) => displays.push(display),
            }
        }
        displays
    }

    fn declare_wanted_decoding(&self) {
        if let Some(decoding) = self.wanted_decoding.as_ref() {
            self.decoding.declare(decoding.clone());
        }
    }

    fn declare_wanted_recording(&self) {
        self.update_qos(|qos, id| qos.user_record(id, self.wanted_recording));
    }
}

impl Drop for VideoPeer {
    fn drop(&mut self) {
        VIDEO_QOS.lock().unwrap().on_connection_close(self.conn_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::video_service::SHARED_VIDEO_TEST;
    use scrap::{codec::Encoder, CodecFormat};

    #[test]
    fn a_request_flood_restarts_once_per_interval_and_keeps_the_last_request() {
        let start = Instant::now();
        let mut budget = RestartBudget::default();
        let mut restarts = 0;
        for millisecond in 0..=2_000 {
            let now = start + Duration::from_millis(millisecond);
            restarts += budget.take_due(now).len();
            restarts += usize::from(budget.request(Restart::Display(0), now));
        }
        assert_eq!(restarts, 5);
        assert_eq!(budget.due(), Some(start + Duration::from_millis(2_500)));
        assert_eq!(
            budget.take_due(start + Duration::from_millis(2_500)),
            vec![Restart::Display(0)]
        );
        assert_eq!(budget.due(), None);
    }

    #[test]
    fn restarts_of_different_displays_do_not_delay_each_other() {
        let now = Instant::now();
        let mut budget = RestartBudget::default();
        assert!(budget.request(Restart::Display(0), now));
        assert!(budget.request(Restart::Display(1), now));
        assert!(budget.request(Restart::Decoding, now));
        assert!(budget.request(Restart::Recording, now));
        assert!(!budget.request(Restart::Display(1), now));
        assert!(budget.request(Restart::Display(0), now + RESTART_INTERVAL));
        assert_eq!(
            budget.take_due(now + RESTART_INTERVAL),
            vec![Restart::Display(1)]
        );
    }

    #[test]
    fn a_peer_changes_the_shared_codec_at_a_bounded_rate_and_only_while_it_lives() {
        let _turn = SHARED_VIDEO_TEST.lock().unwrap();
        let options = |ability_vp8, ability_vp9| OptionMessage {
            supported_decoding: Some(SupportedDecoding {
                ability_vp8,
                ability_vp9,
                ..Default::default()
            })
            .into(),
            ..Default::default()
        };
        let start = Instant::now();
        let mut peer = VideoPeer::open(4_000_001, None);
        assert_eq!(Encoder::negotiated_codec(), CodecFormat::VP9);
        peer.apply_options(&options(0, 1), start);
        peer.apply_options(&options(1, 0), start);
        // The first declaration spelled out the VP9 default, so it already used this interval.
        assert_eq!(Encoder::negotiated_codec(), CodecFormat::VP9);
        assert_eq!(peer.restart_due(), Some(start + RESTART_INTERVAL));
        assert!(peer.take_due(start + RESTART_INTERVAL).is_empty());
        assert_eq!(Encoder::negotiated_codec(), CodecFormat::VP8);
        assert_eq!(peer.restart_due(), None);
        drop(peer);
        assert_eq!(Encoder::negotiated_codec(), CodecFormat::Unknown);
    }

    #[test]
    fn a_waiting_request_is_not_forgotten_by_later_ones() {
        let now = Instant::now();
        let mut budget = RestartBudget::default();
        assert!(budget.request(Restart::Display(0), now));
        assert!(!budget.request(Restart::Display(0), now));
        let late = now + RESTART_INTERVAL * 3;
        assert!(budget.request(Restart::Display(1), late));
        assert_eq!(budget.due(), Some(now + RESTART_INTERVAL));
        assert_eq!(budget.take_due(late), vec![Restart::Display(0)]);
    }
}
