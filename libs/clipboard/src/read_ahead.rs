//! Small files of a pasted folder, asked for before the program reads them.
//!
//! A program that pastes a folder reads one file after the other, and each read is a request to the other computer. So every
//! small file would take one way there and back. When a program has read some files in the order of the list, the next small
//! ones are asked for while it still waits for the current one.
//!
//! The answers share their connection with the picture of the remote screen. What is on the way delays it, so there is only
//! as much as the line takes without a longer wait.

use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

/// A larger file is worth its way.
const SMALL: u64 = 128 * 1024;
/// An older computer answers one request after the other, so more of them would only wait there.
const MAX_FILES: usize = 32;
const MAX_BYTES: u64 = 4 << 20;
const FIRST_BYTES: u64 = 256 * 1024;
const MIN_BYTES: u64 = 32 * 1024;
/// The answers may take so much longer than the fastest one. A picture waits as long.
const LONGER: Duration = Duration::from_millis(100);
/// No answer comes after this time any more, see `RESPONSE_DEADLINE`.
const DEADLINE: Duration = Duration::from_secs(30);
/// So many files have to be read in order. A program that only looks at some files does not ask for the others.
const FILES_IN_ORDER: usize = 2;

/// A request for a whole file.
#[derive(Debug, PartialEq)]
pub(crate) struct Request {
    pub(crate) index: i32,
    pub(crate) length: i32,
    pub(crate) stream_id: i32,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Found {
    Content(Vec<u8>),
    /// The answer to an earlier request will have it.
    OnTheWay,
    Nothing,
}

#[derive(Debug)]
struct Asked {
    index: i32,
    stream_id: i32,
    size: u64,
    at: Instant,
    content: Option<Vec<u8>>,
}

/// The files of one list, and what has been asked for.
#[derive(Debug)]
pub(crate) struct ReadAhead {
    /// The size of each file. A folder has none.
    sizes: Vec<Option<u64>>,
    /// In the order of the list.
    asked: VecDeque<Asked>,
    current: Option<i32>,
    in_order: usize,
    /// How many bytes may be on the way or wait here.
    room: u64,
    fastest: Option<Duration>,
    /// Requests from before this moment do not say anything about the present `room`.
    changed: Option<Instant>,
}

impl ReadAhead {
    pub(crate) fn new(sizes: Vec<Option<u64>>) -> Self {
        Self { sizes, asked: VecDeque::new(), current: None, in_order: 0, room: FIRST_BYTES, fastest: None, changed: None }
    }

    /// The next file with something in it. Nobody reads the others.
    fn next_file(&self, after: i32) -> Option<(i32, u64)> {
        let first = usize::try_from(after).ok()? + 1;
        let (index, size) = self.sizes.iter().enumerate().skip(first).find_map(|(index, size)| Some((index, size.filter(|size| *size > 0)?)))?;
        Some((i32::try_from(index).ok()?, size))
    }

    /// A program reads `length` bytes of a file from `offset` on.
    pub(crate) fn read(&mut self, index: i32, offset: u64, length: u64, now: Instant) -> Found {
        // An answer that is lost must not make the program wait once more.
        self.asked.retain(|asked| asked.content.is_some() || now.duration_since(asked.at) < DEADLINE);
        if self.current != Some(index) {
            let is_next = self.current.and_then(|current| self.next_file(current)).map_or(false, |(next, _)| next == index);
            // One that the program leaves out, for example because it exists, does not matter.
            let is_expected = is_next || self.asked.iter().any(|asked| asked.index == index);
            self.in_order = if is_expected { self.in_order + 1 } else { 0 };
            if is_expected { self.asked.retain(|asked| asked.index >= index); } else { self.asked.clear(); }
            self.current = Some(index);
        }
        let Some(asked) = self.asked.iter().find(|asked| asked.index == index) else { return Found::Nothing };
        let Some(content) = &asked.content else { return Found::OnTheWay };
        let start = usize::try_from(offset).unwrap_or(usize::MAX).min(content.len());
        let end = start.saturating_add(usize::try_from(length).unwrap_or(usize::MAX)).min(content.len());
        Found::Content(content[start..end].to_vec())
    }

    /// What to ask for now. Call it after `read`, when that comes to the `end` of the file.
    pub(crate) fn next_requests(&mut self, end: u64, now: Instant, mut new_id: impl FnMut() -> Option<i32>) -> Vec<Request> {
        let mut requests = Vec::new();
        let Some(current) = self.current.filter(|_| self.in_order >= FILES_IN_ORDER) else { return requests };
        // The rest of a large file goes first.
        let size = usize::try_from(current).ok().and_then(|current| self.sizes.get(current).copied().flatten());
        if size.map_or(true, |size| end < size) { return requests; }
        let mut bytes: u64 = self.asked.iter().map(|asked| asked.size).sum();
        let mut last = self.asked.back().map_or(current, |asked| asked.index.max(current));
        while self.asked.len() < MAX_FILES {
            let Some((index, size)) = self.next_file(last) else { break };
            if size > SMALL || bytes > 0 && bytes + size > self.room { break; }
            let Some(stream_id) = new_id() else { break };
            self.asked.push_back(Asked { index, stream_id, size, at: now, content: None });
            requests.push(Request { index, length: size as i32, stream_id });
            bytes += size;
            last = index;
        }
        requests
    }

    pub(crate) fn has_asked(&self, stream_id: i32) -> bool {
        self.asked.iter().any(|asked| asked.stream_id == stream_id && asked.content.is_none())
    }

    /// An answer has come, or a refusal. Returns the file if it was asked for here.
    pub(crate) fn take(&mut self, stream_id: i32, content: Option<Vec<u8>>, now: Instant) -> Option<i32> {
        let position = self.asked.iter().position(|asked| asked.stream_id == stream_id && asked.content.is_none())?;
        let (index, size, at) = (self.asked[position].index, self.asked[position].size, self.asked[position].at);
        match content {
            Some(content) if content.len() as u64 <= size => self.asked[position].content = Some(content),
            // The program asks again when it comes to this file, and hears why it cannot have it.
            _ => { self.asked.remove(position); }
        }
        let took = now.duration_since(at);
        let fastest = self.fastest.map_or(took, |fastest| fastest.min(took));
        self.fastest = Some(fastest);
        if took > fastest + LONGER {
            if self.changed.map_or(true, |changed| at >= changed) {
                self.room = (self.room / 2).max(MIN_BYTES);
                self.changed = Some(now);
            }
        } else {
            // Fast until the line was full once, and carefully from then on.
            let more = if self.changed.is_none() { size } else { size / 16 };
            self.room = (self.room + more).min(MAX_BYTES);
        }
        Some(index)
    }

    /// No request can be sent any more.
    pub(crate) fn give_up(&mut self) {
        self.asked.retain(|asked| asked.content.is_some());
        self.in_order = 0;
    }
}

/// What to do for a program that waits for the content of a file.
#[cfg(any(windows, test))]
#[derive(Debug, PartialEq)]
pub(crate) enum Step {
    Ask(Request, u64),
    /// The content for the request with this number.
    Give(i32, Vec<u8>),
}

/// The pastes on Windows. The C code asks for a piece of a file and waits for the answer to exactly this request. It does
/// not know that some answers are here already, or belong to an earlier request.
#[cfg(any(windows, test))]
#[derive(Default)]
pub(crate) struct Pastes {
    pastes: std::collections::HashMap<i32, Paste>,
    asked: i32,
}

#[cfg(any(windows, test))]
struct Paste {
    ahead: ReadAhead,
    /// What the C code asked for while the file was on the way.
    waiting: Option<(Request, u64)>,
}

#[cfg(any(windows, test))]
impl Pastes {
    /// The numbers of the C code begin at 1.
    const FIRST_ID: i32 = 1 << 30;

    /// A connection has a new list.
    pub(crate) fn begin(&mut self, conn_id: i32, sizes: Vec<Option<u64>>) {
        self.pastes.insert(conn_id, Paste { ahead: ReadAhead::new(sizes), waiting: None });
    }

    pub(crate) fn forget(&mut self, conn_id: i32) { self.pastes.remove(&conn_id); }

    /// Nothing can be sent to this connection.
    pub(crate) fn give_up(&mut self, conn_id: i32) {
        if let Some(paste) = self.pastes.get_mut(&conn_id) { paste.ahead.give_up(); }
    }

    /// The C code asks for a piece of a file.
    pub(crate) fn ask(&mut self, conn_id: i32, request: Request, offset: u64, now: Instant) -> Vec<Step> {
        let Some(paste) = self.pastes.get_mut(&conn_id) else { return vec![Step::Ask(request, offset)] };
        let (index, length) = (request.index, u64::try_from(request.length).unwrap_or(0));
        paste.waiting = None;
        let first = match paste.ahead.read(index, offset, length, now) {
            Found::Content(content) => Some(Step::Give(request.stream_id, content)),
            Found::OnTheWay => {
                paste.waiting = Some((request, offset));
                None
            }
            Found::Nothing => Some(Step::Ask(request, offset)),
        };
        let asked = &mut self.asked;
        let requests = paste.ahead.next_requests(offset.saturating_add(length), now, || {
            *asked = asked.checked_add(1)?;
            Self::FIRST_ID.checked_add(*asked)
        });
        first.into_iter().chain(requests.into_iter().map(|request| Step::Ask(request, 0))).collect()
    }

    /// An answer has come, or a refusal. Without steps for one that was not asked for here, which the C code takes.
    pub(crate) fn take(&mut self, conn_id: i32, stream_id: i32, content: &mut Option<Vec<u8>>, now: Instant) -> Option<Vec<Step>> {
        let paste = self.pastes.get_mut(&conn_id).filter(|paste| paste.ahead.has_asked(stream_id))?;
        let index = paste.ahead.take(stream_id, content.take(), now)?;
        let Some((request, offset)) = paste.waiting.take() else { return Some(Vec::new()) };
        if request.index != index {
            paste.waiting = Some((request, offset));
            return Some(Vec::new());
        }
        Some(vec![match paste.ahead.read(index, offset, u64::try_from(request.length).unwrap_or(0), now) {
            Found::Content(content) => Step::Give(request.stream_id, content),
            // The program hears why, or it works this time.
            _ => Step::Ask(request, offset),
        }])
    }
}

/// The sizes of the files in a FILEGROUPDESCRIPTORW.
#[cfg(any(windows, test))]
pub(crate) fn listed_sizes(format_data: &[u8]) -> Vec<Option<u64>> {
    const DESCRIPTOR_BYTES: usize = 592;
    const FOLDER: u32 = 0x10;
    let number = |descriptor: &[u8], at: usize| u32::from_le_bytes([descriptor[at], descriptor[at + 1], descriptor[at + 2], descriptor[at + 3]]);
    // Paths that have no room in a descriptor can stand after the last one.
    let Some(count) = format_data.get(..4).map(|count| number(count, 0) as usize) else { return Vec::new() };
    format_data[4..].chunks_exact(DESCRIPTOR_BYTES).take(count).map(|descriptor| {
        let size = u64::from(number(descriptor, 64)) << 32 | u64::from(number(descriptor, 68));
        (number(descriptor, 36) & FOLDER == 0).then_some(size)
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOON: Duration = Duration::from_millis(40);

    struct Program {
        ahead: ReadAhead,
        now: Instant,
        ids: i32,
    }

    impl Program {
        fn new(sizes: &[Option<u64>]) -> Self {
            Self { ahead: ReadAhead::new(sizes.to_vec()), now: Instant::now(), ids: 0 }
        }

        /// A program reads a whole file. Returns what it finds, and which files are asked for then.
        fn read(&mut self, index: i32) -> (Found, Vec<Request>) {
            let size = self.ahead.sizes[index as usize].unwrap();
            let found = self.ahead.read(index, 0, size, self.now);
            let ids = &mut self.ids;
            let requests = self.ahead.next_requests(size, self.now, || { *ids += 1; Some(*ids) });
            (found, requests)
        }

        fn answer(&mut self, requests: &[Request], after: Duration) {
            self.now += after;
            for request in requests {
                let content = vec![request.index as u8; request.length as usize];
                assert_eq!(self.ahead.take(request.stream_id, Some(content), self.now), Some(request.index));
            }
        }
    }

    fn indexes(requests: &[Request]) -> Vec<i32> { requests.iter().map(|request| request.index).collect() }

    #[test]
    fn small_files_are_asked_for_when_a_program_reads_in_order() {
        // A folder, an empty file and a large one are among them.
        let mut sizes = vec![Some(1000); 60];
        (sizes[0], sizes[4], sizes[5], sizes[8]) = (None, None, Some(0), Some(200_000));
        let mut paste = Program::new(&sizes);
        assert_eq!(paste.read(1), (Found::Nothing, vec![]));
        assert_eq!(paste.read(2), (Found::Nothing, vec![]));
        let (found, requests) = paste.read(3);
        assert_eq!((found, indexes(&requests)), (Found::Nothing, vec![6, 7]));
        // Reading the same file again changes nothing.
        assert!(paste.read(3).1.is_empty());
        assert_eq!(paste.read(6).0, Found::OnTheWay);
        paste.answer(&requests, SOON);
        assert_eq!(paste.read(6).0, Found::Content(vec![6; 1000]));
        assert_eq!(paste.ahead.read(6, 990, 100, paste.now), Found::Content(vec![6; 10]));
        assert_eq!(paste.ahead.read(6, 1000, 100, paste.now), Found::Content(vec![]));
        assert_eq!(paste.read(7).0, Found::Content(vec![7; 1000]));
        // The large file is read by the program itself, and only its end leads on.
        assert_eq!(paste.ahead.read(8, 0, 100_000, paste.now), Found::Nothing);
        let mut id = || Some(100);
        assert!(paste.ahead.next_requests(100_000, paste.now, &mut id).is_empty());
        assert_eq!(paste.ahead.read(8, 100_000, 100_000, paste.now), Found::Nothing);
        let requests = paste.ahead.next_requests(200_000, paste.now, &mut id);
        assert_eq!(indexes(&requests), (9..41).collect::<Vec<_>>());
    }

    #[test]
    fn a_program_that_jumps_gets_what_it_asks_for() {
        let mut paste = Program::new(&vec![Some(1000); 200]);
        for index in [5, 3, 100, 50, 51, 10, 11] { assert_eq!(paste.read(index), (Found::Nothing, vec![])); }
        let requests = paste.read(12).1;
        assert_eq!(indexes(&requests), (13..45).collect::<Vec<_>>());
        paste.answer(&requests, SOON);
        // It leaves out some files, for example because they exist.
        let (found, more) = paste.read(20);
        assert_eq!((found, indexes(&more)), (Found::Content(vec![20; 1000]), (45..52).collect()));
        // Somewhere else nothing of this is of use, and it does not stay in the memory.
        assert_eq!(paste.read(3), (Found::Nothing, vec![]));
        assert!(paste.ahead.asked.is_empty());
        // Late answers belong to nobody.
        assert_eq!(paste.ahead.take(more[0].stream_id, Some(vec![1]), paste.now), None);
        // No file, and one that the list does not have.
        for index in [-1, 200, i32::MAX] { assert_eq!(paste.ahead.read(index, 0, 10, paste.now), Found::Nothing); }
    }

    #[test]
    fn a_refused_or_wrong_answer_is_no_content() {
        let mut paste = Program::new(&vec![Some(1000); 50]);
        paste.read(0);
        paste.read(1);
        let requests = paste.read(2).1;
        for (request, content) in requests.iter().zip([None, Some(vec![0; 1001]), Some(vec![5; 400])]) {
            assert_eq!(paste.ahead.take(request.stream_id, content, paste.now), Some(request.index));
        }
        // Each answer counts once.
        assert_eq!(paste.ahead.take(requests[2].stream_id, Some(vec![1]), paste.now), None);
        assert_eq!(paste.read(3).0, Found::Nothing);
        assert_eq!(paste.read(4).0, Found::Nothing);
        // A file that has become shorter ends where it ends.
        assert_eq!(paste.read(5).0, Found::Content(vec![5; 400]));
        assert_eq!(paste.read(6).0, Found::OnTheWay);
        // An answer that never comes: when the program tries again, it does not wait for it once more. There is room for new
        // questions, too.
        paste.now += DEADLINE;
        let (found, requests) = paste.read(6);
        assert_eq!((found, indexes(&requests)), (Found::Nothing, (7..39).collect::<Vec<_>>()));
        // And if nothing can be sent, the program waits for nothing.
        paste.ahead.give_up();
        assert_eq!(paste.read(7), (Found::Nothing, vec![]));
    }

    /// Everything that is on the way delays the picture.
    #[test]
    fn a_slow_line_has_little_on_the_way() {
        // Bytes per second, and how long the first byte takes.
        for (line, way) in [(1_250_000u64, 40), (125_000, 40), (125_000_000, 200)] {
            let mut paste = Program::new(&vec![Some(20_000); 3000]);
            // When each request will be answered: the line sends one answer after the other.
            let (mut on_the_way, mut free): (VecDeque<(Instant, Request)>, _) = (VecDeque::new(), paste.now);
            let (began, mut worst) = (paste.now, Duration::ZERO);
            for index in 0..3000 {
                let (found, requests) = paste.read(index);
                let own = (found == Found::Nothing).then(|| Request { index, length: 20_000, stream_id: -1 });
                for request in own.into_iter().chain(requests) {
                    free = free.max(paste.now + Duration::from_millis(way)) + Duration::from_micros(20_000 * 1_000_000 / line);
                    on_the_way.push_back((free, request));
                }
                // How long a picture would have to wait now, after the first files.
                if index > 200 { worst = worst.max(free.saturating_duration_since(paste.now + Duration::from_millis(way))); }
                while match paste.ahead.read(index, 0, 20_000, paste.now) { Found::Content(_) => false, _ => true } {
                    let (at, request) = on_the_way.pop_front().unwrap();
                    paste.now = paste.now.max(at);
                    if request.stream_id == -1 { break; }
                    paste.answer(&[request], Duration::ZERO);
                }
            }
            let took = paste.now.duration_since(began);
            let at_best = Duration::from_micros(3000 * 20_000 * 1_000_000 / line);
            // Two of these files alone take 320 ms on the slowest line.
            assert!(worst < Duration::from_millis(500), "{line} {way}: {worst:?}");
            // One after the other, each would take its way there and back.
            let one_by_one = at_best + Duration::from_millis(way) * 3000;
            assert!(took < at_best * 5 / 4 + one_by_one / 15, "{line} {way}: {took:?} instead of {at_best:?}");
        }
    }

    /// The C code gets an answer to each of its requests, and to no other one.
    #[test]
    fn the_c_code_does_not_notice_anything() {
        let now = Instant::now();
        let piece = |index, stream_id| Request { index, length: 1000, stream_id };
        let mut pastes = Pastes::default();
        // Without a list, everything goes as it is.
        assert_eq!(pastes.ask(7, piece(0, 1), 5, now), [Step::Ask(piece(0, 1), 5)]);
        pastes.begin(7, vec![Some(1000); 40]);
        pastes.begin(8, vec![Some(1000); 40]);
        assert_eq!(pastes.ask(7, piece(0, 2), 0, now), [Step::Ask(piece(0, 2), 0)]);
        assert_eq!(pastes.ask(7, piece(1, 3), 0, now), [Step::Ask(piece(1, 3), 0)]);
        let steps = pastes.ask(7, piece(2, 4), 0, now);
        assert_eq!((steps.len(), &steps[0]), (33, &Step::Ask(piece(2, 4), 0)));
        let ids: Vec<_> = steps[1..].iter().map(|step| match step {
            Step::Ask(Request { index, length: 1000, stream_id }, 0) => (*index, *stream_id),
            other => panic!("{other:?}"),
        }).collect();
        assert!(ids.iter().all(|(_, id)| *id > Pastes::FIRST_ID) && ids[0].0 == 3);
        // The answers to the C code are not for this.
        let mut content = Some(vec![2; 1000]);
        assert_eq!((pastes.take(7, 4, &mut content, now), content), (None, Some(vec![2; 1000])));
        // Nor is one that another connection sends.
        let mut content = Some(vec![9; 1000]);
        assert_eq!(pastes.take(8, ids[0].1, &mut content, now), None);

        // The C code waits for a file that is on the way, and another one comes first.
        assert_eq!(pastes.ask(7, piece(3, 5), 0, now), []);
        assert_eq!(pastes.take(7, ids[1].1, &mut Some(vec![4; 1000]), now), Some(vec![]));
        assert_eq!(pastes.take(7, ids[0].1, &mut Some(vec![3; 1000]), now), Some(vec![Step::Give(5, vec![3; 1000])]));
        // This one is here, and it can be read in pieces.
        assert_eq!(pastes.ask(7, piece(4, 6), 0, now)[0], Step::Give(6, vec![4; 1000]));
        assert_eq!(pastes.ask(7, piece(4, 7), 600, now)[0], Step::Give(7, vec![4; 400]));
        // A refused one is asked for once more, by the number of the C code.
        assert!(!pastes.ask(7, piece(5, 8), 100, now).iter().any(|step| matches!(step, Step::Give(..))));
        assert_eq!(pastes.take(7, ids[2].1, &mut None, now), Some(vec![Step::Ask(piece(5, 8), 100)]));
        // Nobody waits for a file that the program has given up for another one.
        pastes.ask(7, piece(6, 9), 0, now);
        pastes.ask(7, piece(20, 10), 0, now);
        assert_eq!(pastes.take(7, ids[3].1, &mut Some(vec![6; 1000]), now), None);
        // A new copy, and a connection that is gone.
        pastes.begin(7, vec![Some(5); 3]);
        assert_eq!(pastes.take(7, ids[17].1, &mut Some(vec![1; 1000]), now), None);
        pastes.forget(8);
        assert_eq!(pastes.ask(8, piece(0, 11), 0, now), [Step::Ask(piece(0, 11), 0)]);
    }

    #[test]
    fn sizes_come_from_the_list() {
        let mut list = vec![0; 4 + 3 * 592];
        list[0] = 3;
        for (index, (attributes, high, low)) in [(0x80u32, 0u32, 7u32), (0x10, 0, 0), (0x20, 1, 5)].into_iter().enumerate() {
            let descriptor = &mut list[4 + index * 592..];
            descriptor[36..40].copy_from_slice(&attributes.to_le_bytes());
            descriptor[64..68].copy_from_slice(&high.to_le_bytes());
            descriptor[68..72].copy_from_slice(&low.to_le_bytes());
        }
        assert_eq!(listed_sizes(&list), [Some(7), None, Some((1 << 32) + 5)]);
        assert!(listed_sizes(&[]).is_empty() && listed_sizes(&[1, 0, 0, 0, 5]).is_empty());
    }
}
