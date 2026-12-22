//! Receipts for pictures from a viewer up to 1.4.7-hardened.6, which sends none.
//!
//! Behind each picture it gets a `TestDelay`. Every version sends that back as it is, as soon as it has read
//! everything before it. So the answer tells that the picture has arrived, as a receipt does.

use super::VideoFrameIdentity;
use hbb_common::message_proto::{TestDelay, VideoFrameReceipt};

/// Marks the number of such a question. A latency probe counts from one, and never comes so far. Below the
/// mark are the generation of the picture and its display.
const MARK: i64 = 1 << 62;
const BITS_OF_DISPLAY: u32 = 8;

pub(super) fn question(picture: VideoFrameIdentity) -> Option<i64> {
    let display = u8::try_from(picture.display).ok()?;
    let generation = i64::try_from(picture.generation).ok()?;
    let is_short = generation < MARK >> BITS_OF_DISPLAY;
    is_short.then_some(MARK | generation << BITS_OF_DISPLAY | i64::from(display))
}

/// The receipt that `answer` stands for, or `None` if it belongs to something else.
pub(super) fn receipt(answer: &TestDelay) -> Option<VideoFrameReceipt> {
    let number = answer.time.checked_sub(MARK).filter(|number| *number >= 0)?;
    (!answer.from_client).then(|| VideoFrameReceipt {
        display: (number & 0xff) as i32,
        generation: (number >> BITS_OF_DISPLAY) as u64,
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::video_service::VideoSource;

    #[test]
    fn the_answer_names_the_picture_and_nothing_else_does() {
        for (display, generation) in [(0, 1), (3, 1), (15, 987_654_321), (255, u64::MAX >> 10)] {
            let picture = VideoFrameIdentity { source: VideoSource::Monitor, display, generation };
            let mut answer = TestDelay { time: question(picture).unwrap(), ..Default::default() };
            let receipt = super::receipt(&answer).unwrap();
            assert_eq!((receipt.display as usize, receipt.generation), (display, generation));
            answer.from_client = true;
            assert!(super::receipt(&answer).is_none(), "a question of the viewer");
        }
        for time in [i64::MIN, -1, 0, 1, 86_400 * 365, MARK - 1] {
            assert!(receipt(&TestDelay { time, ..Default::default() }).is_none());
        }
        let endless = VideoFrameIdentity { source: VideoSource::Monitor, display: 0, generation: u64::MAX };
        assert!(question(endless).is_none());
    }
}
