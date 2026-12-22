use hbb_common::{
    get_time,
    message_proto::{Message, VoiceCallRequest, VoiceCallResponse},
};
use scrap::CodecFormat;
use std::{
    collections::HashMap,
    num::NonZeroI64,
    sync::atomic::{AtomicI64, Ordering},
};

#[derive(Debug, Default)]
pub struct QualityStatus {
    pub speed: Option<String>,
    pub fps: HashMap<usize, i32>,
    pub delay: Option<i32>,
    pub target_bitrate: Option<i32>,
    pub codec_format: Option<CodecFormat>,
    pub chroma: Option<String>,
}

static VOICE_CALL_REQUEST_ID: AtomicI64 = AtomicI64::new(0);

fn allocate_voice_call_request_id(last_id: &AtomicI64) -> Option<NonZeroI64> {
    let previous = last_id
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |last| {
            last.checked_add(1).filter(|next| *next > 0)
        })
        .ok()?;
    previous.checked_add(1).and_then(NonZeroI64::new)
}

#[inline]
pub fn new_voice_call_request() -> Option<(NonZeroI64, Message)> {
    let request_id = allocate_voice_call_request_id(&VOICE_CALL_REQUEST_ID)?;
    let mut req = VoiceCallRequest::new();
    req.is_connect = true;
    req.req_timestamp = request_id.get();
    let mut msg = Message::new();
    msg.set_voice_call_request(req);
    Some((request_id, msg))
}

#[inline]
pub fn new_voice_call_close() -> Message {
    let mut msg = Message::new();
    msg.set_voice_call_request(VoiceCallRequest::new());
    msg
}

#[inline]
pub fn new_voice_call_response(request_timestamp: i64, accepted: bool) -> Message {
    let mut resp = VoiceCallResponse::new();
    resp.accepted = accepted;
    resp.req_timestamp = request_timestamp;
    resp.ack_timestamp = get_time();
    let mut msg = Message::new();
    msg.set_voice_call_response(resp);
    msg
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_voice_call_request_never_repeats_a_number() {
        for (last, next) in [(0, vec![1, 2]), (i64::MAX - 1, vec![i64::MAX]), (-1, vec![]), (i64::MIN, vec![])] {
            let counter = AtomicI64::new(last);
            let numbers: Vec<_> = std::iter::from_fn(|| allocate_voice_call_request_id(&counter))
                .map(NonZeroI64::get).take(2).collect();
            assert_eq!(numbers, next, "after {last}");
        }
        let workers: Vec<_> = (0..4)
            .map(|_| std::thread::spawn(|| (0..16).map(|_| new_voice_call_request().unwrap()).collect::<Vec<_>>()))
            .collect();
        let mut numbers = std::collections::HashSet::new();
        for (id, message) in workers.into_iter().flat_map(|worker| worker.join().unwrap()) {
            let request = message.voice_call_request();
            assert!(request.is_connect && request.req_timestamp == id.get() && id.get() > 0);
            assert!(numbers.insert(id));
        }
    }
}
