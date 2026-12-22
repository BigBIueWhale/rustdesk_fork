//! Nothing that a peer sends may end the program, which stops at a panic, or keep it busy.

use hbb_common::{
    message_proto::{Cpace, KeyEvent, Message},
    protobuf::{EnumOrUnknown, Message as _},
};
use std::{
    panic::{catch_unwind, AssertUnwindSafe},
    time::{Duration, Instant},
};

/// The same numbers in every run.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as usize % limit
    }

    fn number(&mut self, out: &mut Vec<u8>) {
        let mut value = match self.below(4) {
            0 => u64::MAX >> self.below(64),
            1 => 1 << self.below(64),
            _ => self.below(200) as u64,
        };
        while value > 0x7f {
            out.push(value as u8 | 0x80);
            value >>= 7;
        }
        out.push(value as u8);
    }

    /// Fields with small numbers and mostly correct lengths, which all our messages have.
    fn message(&mut self, depth: usize) -> Vec<u8> {
        let mut out = Vec::new();
        for _ in 0..1 + self.below(6) {
            let kind = [0, 0, 1, 2, 2, 2, 2, 2, 3, 5][self.below(10)];
            let numbers = [12, 12, 60][self.below(3)];
            let tag = (1 + self.below(numbers)) << 3 | kind;
            if tag > 0x7f {
                out.push(tag as u8 | 0x80);
                out.push((tag >> 7) as u8);
            } else {
                out.push(tag as u8);
            }
            match kind {
                0 => self.number(&mut out),
                1 => out.extend((0..8).map(|_| self.below(256) as u8)),
                5 => out.extend((0..4).map(|_| self.below(256) as u8)),
                3 => {
                    if depth > 0 {
                        out.extend(self.message(depth - 1));
                    }
                    out.push(tag as u8 | 7);
                }
                _ => {
                    let part = match self.below(4) {
                        0 => (0..self.below(20)).map(|_| self.below(256) as u8).collect(),
                        1 => b"text \xc3\xa9"[..self.below(8)].to_vec(),
                        _ if depth > 0 => self.message(depth - 1),
                        _ => Vec::new(),
                    };
                    match self.below(40) {
                        0 => self.number(&mut out),
                        _ => {
                            assert!(part.len() < 1 << 21);
                            out.extend([part.len() as u8 | 0x80, (part.len() >> 7) as u8 | 0x80, (part.len() >> 14) as u8]);
                        }
                    }
                    out.extend(part);
                }
            }
        }
        out
    }
}

/// Whether it is a message. What was read can be written, and then says the same.
fn read<M: hbb_common::protobuf::Message + PartialEq>(data: &[u8]) -> bool {
    let Ok(message) = M::parse_from_bytes(data) else { return false };
    let again = message.write_to_bytes().unwrap();
    // A number that is not a number differs from itself.
    let twice = M::parse_from_bytes(&again).unwrap().write_to_bytes().unwrap();
    assert_eq!(again.len(), twice.len());
    true
}

/// The host writes the keys for a phone anew. The size of a negative number was wrong there.
#[test]
fn an_unknown_key_can_be_passed_on() {
    let event = KeyEvent { modifiers: vec![EnumOrUnknown::from_i32(-1); 2], ..Default::default() };
    assert_eq!(KeyEvent::parse_from_bytes(&event.write_to_bytes().unwrap()).unwrap(), event);
}

/// `FUZZ_SECONDS=600` makes a long run of it.
#[test]
fn damaged_messages_end_nothing() {
    let seconds = std::env::var("FUZZ_SECONDS").map_or(2, |seconds| seconds.parse().unwrap());
    let begin = Instant::now();
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    let (mut tried, mut accepted, mut kinds) = (0, 0, std::collections::HashSet::new());
    while begin.elapsed() < Duration::from_secs(seconds) {
        let depth = random.below(7);
        let mut data = random.message(depth);
        for _ in 0..random.below(3) {
            let at = random.below(data.len());
            data[at] = random.below(256) as u8;
        }
        let start = Instant::now();
        let result = catch_unwind(AssertUnwindSafe(|| {
            read::<Cpace>(&data);
            if let Ok(Some(union)) = Message::parse_from_bytes(&data).map(|message| message.union) {
                kinds.insert(std::mem::discriminant(&union));
            }
            read::<Message>(&data)
        }));
        assert!(result.is_ok() && start.elapsed() < Duration::from_secs(5), "{:?}: {data:02x?}", start.elapsed());
        tried += 1;
        accepted += usize::from(result.unwrap());
    }
    println!("{tried} messages, {accepted} of them accepted, of {} kinds", kinds.len());
    assert!(accepted > 0 && accepted < tried && kinds.len() > 20, "the test does not reach the messages");
}
