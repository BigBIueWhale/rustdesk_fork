//! What one message of the largest frame may cost its receiver in memory.

use protobuf_it::{
    message_proto::{cliprdr, file_response, message, *},
    protobuf::Message as _,
};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
};

/// As in hbb_common::cpace::MAX_SESSION_PACKET.
const LARGEST_FRAME: usize = 32 * 1024 * 1024;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

struct Meter;

fn grow(size: usize) {
    PEAK.fetch_max(LIVE.fetch_add(size, Relaxed) + size, Relaxed);
}

unsafe impl GlobalAlloc for Meter {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        grow(layout.size());
        System.alloc(layout)
    }
    // The old and the new block exist side by side while a list grows.
    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        grow(size);
        LIVE.fetch_sub(layout.size(), Relaxed);
        System.realloc(pointer, layout, size)
    }
    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Relaxed);
        System.dealloc(pointer, layout)
    }
}

#[global_allocator]
static METER: Meter = Meter;

/// Parse the frame, and return whether it was accepted and the most that the parser held at one time.
fn parse(frame: &[u8]) -> (bool, usize) {
    assert!(frame.len() <= LARGEST_FRAME);
    let before = LIVE.load(Relaxed);
    PEAK.store(before, Relaxed);
    let accepted = Message::parse_from_bytes(frame).is_ok();
    (accepted, PEAK.load(Relaxed) - before)
}

fn varint(mut value: usize, out: &mut Vec<u8>) {
    while value >= 128 {
        out.push(value as u8 | 128);
        value >>= 7;
    }
    out.push(value as u8);
}

/// A frame of the largest size: messages nested in the given fields, the innermost one filled with `unit`.
fn hostile(fields: &[usize], mut unit: impl FnMut(&mut Vec<u8>)) -> Vec<u8> {
    let mut body = Vec::new();
    while body.len() < LARGEST_FRAME - 64 {
        unit(&mut body);
    }
    for field in fields.iter().rev() {
        let mut outer = Vec::new();
        varint(field << 3 | 2, &mut outer);
        varint(body.len(), &mut outer);
        outer.append(&mut body);
        body = outer;
    }
    body
}

#[test]
fn a_hostile_message_takes_little_memory() {
    let mut number = 1000;
    let unknown = hostile(&[], |out| {
        number += 1;
        varint(number << 3, out);
        out.push(0);
    });
    let (accepted, peak) = parse(&unknown);
    println!("unknown fields: {peak} bytes");
    assert!(accepted && peak < 4096, "{peak}");

    for (name, frame) in [
        ("clipboards", hostile(&[28], |out| out.extend([0x0a, 0]))),
        ("displays", hostile(&[25], |out| out.extend([0x22, 0]))),
        ("files", hostile(&[18, 1], |out| out.extend([0x1a, 0]))),
        // Each with a path of one letter and one file, whose list has room for four.
        ("folders", hostile(&[18, 6], |out| out.extend([0x12, 5, 0x12, 1, b'a', 0x1a, 0]))),
        ("video frames", hostile(&[6, 6], |out| out.extend([0x0a, 3, 0x0a, 1, 0]))),
    ] {
        let (accepted, peak) = parse(&frame);
        println!("{name}: {} MiB", peak >> 20);
        assert!(!accepted && peak < 512 << 20, "{name}: {peak}");
    }
}

#[test]
fn large_ordinary_messages_pass() {
    let mut directory = FileDirectory { path: "/srv/archive".to_owned(), ..Default::default() };
    directory.entries = (0..1_000_000).map(|number| FileEntry {
        entry_type: FileType::File.into(),
        name: format!("{number:07}.jpeg"),
        size: 4_000_000 + number,
        modified_time: 1_700_000_000 + number,
        ..Default::default()
    }).collect();
    let picture = Clipboard {
        content: vec![7; LARGEST_FRAME - 64].into(),
        width: 3840,
        height: 2160,
        format: ClipboardFormat::ImageRgba.into(),
        ..Default::default()
    };
    let clip = CliprdrServerFormatDataResponse { format_data: vec![7; 16 << 20].into(), ..Default::default() };
    for (name, union) in [
        ("listing of a million files", message::Union::FileResponse(FileResponse {
            union: Some(file_response::Union::Dir(directory)), ..Default::default()
        })),
        ("picture", message::Union::MultiClipboards(MultiClipboards { clipboards: vec![picture], ..Default::default() })),
        ("names of copied files", message::Union::Cliprdr(Cliprdr {
            union: Some(cliprdr::Union::FormatDataResponse(clip)), ..Default::default()
        })),
    ] {
        let sent = Message { union: Some(union), ..Default::default() };
        let frame = sent.write_to_bytes().unwrap();
        assert!(frame.len() <= LARGEST_FRAME, "{name}: {}", frame.len());
        assert!(Message::parse_from_bytes(&frame).unwrap() == sent, "{name}");
    }
}
