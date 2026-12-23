//! The rule on a simulated line, with these limits:
//!
//! - *Healthy line*, which carries what the encoder makes and two thirds more: the picture that the viewer shows is never
//!   older than the round trip and 150 ms, and at least 27 of 30 frames per second arrive.
//! - *After a disturbance* these limits hold again within 2.5 seconds.
//! - *Jitter, and key frames of 500 KB on a line of 10 Mbit/s*: what the jitter, or the key frame, takes is allowed on top.
//! - *Lost packets*, 0.6 per second, delay a frame and all behind it by one and a quarter round trips. No more frames than one
//!   round trip holds are under way, so the next one waits until then, and it can be lost as well. Both delays are allowed on
//!   top. On average over the sequences, at least 24 frames per second arrive.
//! - *Another device fills a line that is too slow already*: nine of ten times the picture is as fresh as before within 2.5
//!   seconds after that, and always within 7.
//! - *A line that carries only half of what the encoder makes*: at least 80 % of it is used, and the picture is not older than
//!   the round trip, 150 ms and three times what the line needs for a large frame.
//!
//! - *A decoder that is slower than the frames come*: the picture is not older than the round trip, 150 ms and three times what
//!   the decoder needs for a frame, and the decoder is busy for at least 85 % of the time.
//!
//! No more than eight frames of a display are under way. Where that is less than the limits ask for, it is the limit.
//!
//! The simulation has the capture and encoder of each display, the mailbox with one waiting frame per display, a line that
//! carries one byte after the other in order, and a viewer that answers at once and has a decoder. The rate control (`VideoQoS`) is
//! there where something else takes part: a second viewer, or a paste. Without that it sees no delay when the pacer lets none arise,
//! so it has to learn from the pacer how busy the line is.

use super::*;
use std::{cmp::Reverse, collections::BinaryHeap};

const A_FRAME: Duration = Duration::from_micros(33_333);
const ENCODING: Duration = Duration::from_millis(8);
/// The capture goes on after this time, whatever the viewer does (`video_service`).
const PATIENCE: Duration = Duration::from_secs(3);
const MESSAGE: usize = 40;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Rule {
    Pacer,
    /// What this program did before: the receipt of one frame, whatever its display, lets the next one go.
    OneFrame,
    /// What RustDesk 1.4.7 does: a frame goes as soon as the one before was handed to the system.
    Unlimited,
}

/// The line from a point in time on.
#[derive(Clone, Copy, Debug)]
struct Line {
    from: f64,
    round_trip_ms: f64,
    /// Zero while there is no network.
    mbits: f64,
}

struct Scene<'a> {
    rule: Rule,
    lines: &'a [Line],
    /// What the encoder of each display makes.
    encoder_mbits: f64,
    displays: usize,
    /// One frame in so many loses a packet.
    loss: Option<usize>,
    /// Each frame takes up to this much longer, as over a radio.
    jitter_ms: f64,
    /// A key frame of so many bytes, every five seconds.
    key_frame: Option<usize>,
    /// All other frames have the same size.
    even: bool,
    /// From when to when another device keeps so many seconds of its own data in the buffer before the line.
    foreign: Option<(f64, f64, f64)>,
    frames_per_second: u32,
    /// So long the decoder of each display is busy with a frame.
    decoder_ms: f64,
    /// Whether the viewer tells what its decoders have taken.
    tells_taken: bool,
    seed: u64,
    seconds: f64,
}

impl Default for Scene<'_> {
    fn default() -> Self {
        Self {
            rule: Rule::Pacer,
            lines: &[],
            encoder_mbits: 4.0,
            displays: 1,
            loss: None,
            jitter_ms: 0.0,
            key_frame: None,
            even: false,
            foreign: None,
            frames_per_second: 30,
            decoder_ms: 0.0,
            tells_taken: true,
            seed: 0x2545_f491_4f6c_dd1d,
            seconds: 20.0,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Frame {
    display: usize,
    generation: u64,
    captured: f64,
    bytes: usize,
}

#[derive(Clone, Copy, Debug)]
enum Event {
    Capture(usize),
    Encoded(Frame),
    /// The capture has waited for long enough.
    Impatient(usize, u64),
    Look(u64),
    Arrives(Frame),
    /// The second says whether the decoder has taken the frame as well.
    Receipt(Frame, bool),
    Takes(Frame),
    Taken(Frame),
    Answer(i64),
}

/// One picture that the viewer got: when, from which display, and when it was captured.
type Shown = (f64, usize, f64);

fn simulate(scene: &Scene) -> Vec<Shown> {
    let epoch = Instant::now();
    let at = |time: f64| epoch + Duration::from_secs_f64(time);
    let line = |time: f64| *scene.lines.iter().rev().find(|line| line.from <= time).unwrap();
    let up = |mut time: f64| {
        while line(time).mbits == 0.0 {
            time += 0.001;
        }
        time
    };
    // Carries bytes from `time` on and returns when the last one has left.
    let carry = |mut time: f64, bytes: usize| {
        let mut bits = bytes as f64 * 8.0;
        loop {
            let carried = line(time).mbits * 1e6 * 0.001;
            if carried > 0.0 && bits <= carried {
                return time + 0.001 * bits / carried;
            }
            bits -= carried;
            time += 0.001;
        }
    };
    let interval = Duration::from_secs(1) / scene.frames_per_second;
    let mut seed = scene.seed;
    let mut random = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed >> 11
    };

    let mut pacer = FramePacer::default();
    let mut events = BinaryHeap::new();
    let mut order = 0u64;
    let mut push = |events: &mut BinaryHeap<_>, time: f64, event: Event| {
        order += 1;
        events.push((Reverse((time * 1e6).round() as u64), Reverse(order), Boxed(event)));
    };
    let mut generation = vec![0u64; scene.displays];
    let mut captured = vec![f64::MIN; scene.displays];
    let mut waits = vec![false; scene.displays];
    let mut mailbox: VecDeque<Frame> = VecDeque::new();
    let mut under_way = 0;
    let (mut forth, mut arrival, mut back) = (0.0f64, 0.0f64, 0.0f64);
    let mut shown = Vec::new();
    let mut decoded = vec![0.0f64; scene.displays];
    // One alarm, as in the program. It is set anew after each event.
    let mut alarm = 0u64;
    for display in 0..scene.displays {
        push(&mut events, 0.0, Event::Capture(display));
    }
    while let Some((Reverse(micros), _, Boxed(event))) = events.pop() {
        let now = micros as f64 / 1e6;
        if now > scene.seconds {
            break;
        }
        match event {
            Event::Capture(display) => {
                generation[display] += 1;
                captured[display] = now;
                let usual = scene.encoder_mbits * 1e6 / 8.0 * interval.as_secs_f64();
                let part = match generation[display] {
                    1 => 8.0,
                    _ if scene.even => 1.0,
                    _ => 0.5 + (random() % 1000) as f64 / 1000.0,
                };
                let mut bytes = (usual * part) as usize;
                if let Some(key) = scene.key_frame {
                    if generation[display] % (scene.frames_per_second as u64 * 5) == 0 {
                        bytes = key;
                    }
                }
                let frame = Frame { display, generation: generation[display], captured: now, bytes };
                push(&mut events, now + ENCODING.as_secs_f64(), Event::Encoded(frame));
            }
            Event::Encoded(frame) => {
                // A second one would break the sequence. That needs a new key frame, and only happens after `PATIENCE`.
                mailbox.retain(|waiting| waiting.display != frame.display);
                mailbox.push_back(frame);
                waits[frame.display] = true;
                push(&mut events, now + PATIENCE.as_secs_f64(), Event::Impatient(frame.display, frame.generation));
            }
            Event::Impatient(display, since) if waits[display] && generation[display] == since => {
                waits[display] = false;
                push(&mut events, now, Event::Capture(display));
            }
            Event::Look(set) if set != alarm => continue,
            Event::Impatient(..) | Event::Look(_) => {}
            Event::Arrives(frame) => {
                let takes = decoded[frame.display].max(now);
                decoded[frame.display] = takes + scene.decoder_ms / 1000.0;
                shown.push((decoded[frame.display], frame.display, frame.captured));
                back = back.max(up(now) + line(now).round_trip_ms / 2000.0);
                push(&mut events, back, Event::Receipt(frame, takes == now));
                if takes > now {
                    push(&mut events, takes, Event::Takes(frame));
                }
            }
            Event::Takes(frame) => {
                back = back.max(up(now) + line(now).round_trip_ms / 2000.0);
                push(&mut events, back, Event::Taken(frame));
            }
            Event::Receipt(frame, is_taken) => {
                under_way -= 1;
                assert!(pacer.receipt(frame.display, frame.generation, at(now)));
                if is_taken && scene.tells_taken {
                    pacer.taken(frame.display, frame.generation, true, at(now));
                }
            }
            Event::Taken(frame) => {
                if scene.tells_taken {
                    pacer.taken(frame.display, frame.generation, false, at(now));
                }
            }
            Event::Answer(number) => assert!(pacer.answer(number, at(now))),
        }

        let mut look: Option<Instant> = None;
        let opening = |pacer: &FramePacer, under_way: usize, display| match scene.rule {
            Rule::Pacer => pacer.opening(display, interval, at(now)),
            Rule::OneFrame if under_way > 0 => Opening::Later,
            _ => Opening::Now,
        };
        // Each display in its turn, and none waits for another one that may not send.
        let mut turn = 0;
        while turn < mailbox.len() {
            match opening(&pacer, under_way, mailbox[turn].display) {
                Opening::Now => {
                    if let Some((_, _, wait)) = scene.foreign.filter(|(from, to, _)| (*from..*to).contains(&now)) {
                        forth = forth.max(now + wait);
                    }
                    let frame = mailbox.remove(turn).unwrap();
                    let question = pacer.send(frame.display, frame.generation, frame.bytes, at(now));
                    pacer.written();
                    under_way += 1;
                    if let Some(number) = question {
                        forth = carry(forth.max(now), MESSAGE);
                        arrival = arrival.max(forth + line(forth).round_trip_ms / 2000.0);
                        back = back.max(up(arrival) + line(arrival).round_trip_ms / 2000.0);
                        push(&mut events, back, Event::Answer(number));
                    }
                    forth = carry(forth.max(now), frame.bytes);
                    let mut way = line(forth).round_trip_ms / 1000.0;
                    if scene.loss.map_or(false, |one_in| random() % one_in as u64 == 0) {
                        way += way * 2.5;
                    }
                    way += scene.jitter_ms * (random() % 1000) as f64 / 500_000.0;
                    arrival = arrival.max(up(forth + way / 2.0));
                    push(&mut events, arrival, Event::Arrives(frame));
                    turn = 0;
                }
                Opening::At(time) => {
                    look = Some(look.map_or(time, |look| look.min(time)));
                    turn += 1;
                }
                Opening::Later => turn += 1,
            }
        }
        // The capture of a display goes on when its next frame could be sent.
        for display in 0..scene.displays {
            if !waits[display] || mailbox.iter().any(|frame| frame.display == display) {
                continue;
            }
            match opening(&pacer, under_way, display) {
                Opening::Now => {
                    waits[display] = false;
                    let next = now.max(captured[display] + interval.as_secs_f64());
                    push(&mut events, next, Event::Capture(display));
                }
                Opening::At(time) => look = Some(look.map_or(time, |look| look.min(time))),
                Opening::Later => {}
            }
        }
        alarm += 1;
        if let Some(time) = look {
            push(&mut events, time.saturating_duration_since(epoch).as_secs_f64() + 1e-6, Event::Look(alarm));
        }
    }
    shown
}

/// Keeps events out of the order of the heap.
struct Boxed(Event);
impl PartialEq for Boxed {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
impl Eq for Boxed {}
impl PartialOrd for Boxed {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Boxed {
    fn cmp(&self, _: &Self) -> std::cmp::Ordering {
        std::cmp::Ordering::Equal
    }
}

/// For the worst display: the greatest age in milliseconds of the picture that the viewer shows, just before the next one
/// arrives, and the frames per second.
fn worst(shown: &[Shown], displays: usize, from: f64, to: f64) -> (f64, f64) {
    (0..displays).fold((0.0f64, f64::MAX), |(age, rate), display| {
        let of_display = || shown.iter().filter(move |shown| shown.1 == display);
        let mut last = of_display().filter(|shown| shown.0 <= from).last().map_or(0.0, |shown| shown.2);
        let (mut oldest, mut count) = (0.0f64, 0);
        for &(time, _, captured) in of_display().filter(|shown| shown.0 > from && shown.0 <= to) {
            oldest = oldest.max(time - last);
            last = captured;
            count += 1;
        }
        (age.max(oldest.max(to - last) * 1000.0), rate.min(count as f64 / (to - from)))
    })
}

const ROUND_TRIPS: [f64; 4] = [1.0, 20.0, 80.0, 250.0];
const SPEEDS: [f64; 4] = [100.0, 10.0, 1.0, 0.3];
const RECOVERY: f64 = 2.5;
const SEQUENCES: std::ops::RangeInclusive<u64> = 1..=10;

/// What the encoders make together on a healthy line, or 4 Mbit/s each.
fn encoder(mbits: f64, displays: usize) -> f64 {
    (mbits * 0.6 / displays as f64).min(4.0)
}

/// The most frames per second of a display that can be under way at once, less a tenth, if that is not enough for `wanted`.
fn possible(wanted: f64, frame_takes_ms: f64) -> f64 {
    wanted.min(0.9 * MOST_FRAMES as f64 * 1000.0 / frame_takes_ms)
}

struct Verdict(Vec<String>);

impl Verdict {
    fn check(&mut self, scene: &str, measured: (f64, f64), most_age: f64, least_rate: f64) {
        let good = measured.0 <= most_age && measured.1 >= least_rate;
        let line = format!(
            "{scene}: age {:.0} of {most_age:.0} ms, {:.1} of {least_rate:.1} frames/s",
            measured.0, measured.1
        );
        if !good {
            self.0.push(line);
        }
    }
}

impl Drop for Verdict {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            assert!(self.0.is_empty(), "\n{}", self.0.join("\n"));
        }
    }
}

/// The worst of all sequences on a line that stays as it is. With lost packets, the rate is the mean.
fn steady(rule: Rule, round_trip_ms: f64, mbits: f64, displays: usize, loss: Option<usize>, encoder_mbits: f64) -> (f64, f64) {
    let lines = [Line { from: 0.0, round_trip_ms, mbits }];
    let scene = Scene { rule, lines: &lines, encoder_mbits, displays, loss, ..Default::default() };
    worst_of_all(&scene, RECOVERY)
}

fn worst_of_all(scene: &Scene, from: f64) -> (f64, f64) {
    let all: Vec<_> = SEQUENCES
        .map(|seed| worst(&simulate(&Scene { seed, ..*scene }), scene.displays, from, scene.seconds))
        .collect();
    let rates = || all.iter().map(|measured| measured.1);
    let rate = match scene.loss {
        Some(_) => rates().sum::<f64>() / all.len() as f64,
        None => rates().fold(f64::MAX, f64::min),
    };
    (all.iter().map(|measured| measured.0).fold(0.0, f64::max), rate)
}

#[test]
fn a_healthy_line_shows_fresh_pictures_at_the_rate_of_the_encoder() {
    let mut verdict = Verdict(Vec::new());
    for round_trip in ROUND_TRIPS {
        for mbits in SPEEDS {
            for displays in [1, 3] {
                let made = encoder(mbits, displays);
                let name = format!("{round_trip} ms {mbits} Mbit/s {displays} displays");
                let measured = steady(Rule::Pacer, round_trip, mbits, displays, None, made);
                verdict.check(&name, measured, round_trip + 150.0, 27.0);
                // Three displays send as many packets as one, in smaller frames. So as many are lost, 0.6 in a second.
                let measured = steady(Rule::Pacer, round_trip, mbits, displays, Some(50 * displays), made);
                verdict.check(&format!("{name}, loss"), measured, round_trip * 3.5 + 150.0, 24.0);
            }
        }
    }
}

#[test]
fn an_overloaded_line_builds_no_queue() {
    let mut verdict = Verdict(Vec::new());
    for round_trip in ROUND_TRIPS {
        for mbits in SPEEDS {
            for displays in [1, 3] {
                let made = mbits * 2.0 / displays as f64;
                let measured = steady(Rule::Pacer, round_trip, mbits, displays, None, made);
                let frame_ms = 1.5 * made / mbits * 1000.0 / 30.0;
                let name = format!("{round_trip} ms {mbits} Mbit/s {displays} displays, twice too much");
                let most_age = round_trip + 150.0 + 3.0 * frame_ms * displays as f64;
                verdict.check(&name, measured, most_age, 0.8 * 30.0 / 2.0);
            }
        }
    }
}

#[test]
fn a_slow_decoder_gets_no_queue_and_no_rest() {
    let mut verdict = Verdict(Vec::new());
    for round_trip_ms in [1.0, 20.0, 80.0, 250.0] {
        for decoder_ms in [10.0, 25.0, 40.0, 60.0, 100.0, 250.0] {
            for displays in [1, 3] {
                let lines = [Line { from: 0.0, round_trip_ms, mbits: 100.0 }];
                let scene = Scene { lines: &lines, encoder_mbits: 1.0, displays, decoder_ms, ..Default::default() };
                let measured = worst_of_all(&scene, RECOVERY);
                let least = 27.0f64.min(0.85 * 1000.0 / decoder_ms);
                let name = format!("{round_trip_ms} ms, decoder {decoder_ms} ms, {displays} displays");
                verdict.check(&name, measured, round_trip_ms + 150.0 + 3.0 * decoder_ms, least);
            }
        }
    }
    // A viewer that does not tell would fall behind without end, if it did not ask for fewer frames.
    let lines = [Line { from: 0.0, round_trip_ms: 20.0, mbits: 100.0 }];
    let scene = Scene { lines: &lines, encoder_mbits: 1.0, decoder_ms: 60.0, tells_taken: false, ..Default::default() };
    assert!(worst_of_all(&scene, RECOVERY).0 > 5_000.0);
    let (age, rate) = worst_of_all(&Scene { frames_per_second: 15, ..scene }, RECOVERY);
    assert!(age < 200.0 && rate > 14.0, "{age} {rate}");
}

#[test]
fn after_a_disturbance_the_picture_is_fresh_again() {
    let mut verdict = Verdict(Vec::new());
    for displays in [1, 3] {
        let mut run = |name: &str, lines: &[(f64, f64, f64)], end: f64| {
            let lines: Vec<_> = lines.iter()
                .map(|&(from, round_trip_ms, mbits)| Line { from, round_trip_ms, mbits })
                .collect();
            let slowest = lines.last().unwrap();
            let encoder_mbits = encoder(slowest.mbits, displays);
            let scene = Scene { lines: &lines, encoder_mbits, displays, seconds: 25.0, ..Default::default() };
            let measured = worst_of_all(&scene, end + RECOVERY);
            verdict.check(&format!("{name}, {displays} displays"), measured, slowest.round_trip_ms + 150.0, 27.0);
        };
        for (before, after) in [(20.0, 250.0), (250.0, 20.0), (1.0, 80.0), (80.0, 150.0), (80.0, 1.0)] {
            for mbits in SPEEDS {
                let lines = [(0.0, before, mbits), (10.0, after, mbits)];
                run(&format!("{before} to {after} ms at {mbits} Mbit/s"), &lines, 10.0);
            }
        }
        for round_trip in ROUND_TRIPS {
            for (before, after) in [(100.0, 10.0), (10.0, 1.0), (1.0, 0.3), (0.3, 10.0)] {
                let lines = [(0.0, round_trip, before), (10.0, round_trip, after)];
                run(&format!("{before} to {after} Mbit/s at {round_trip} ms"), &lines, 10.0);
            }
            // The rate of the encoder stays, so the line is far too slow for five seconds.
            let lines = [(0.0, round_trip, 10.0), (8.0, round_trip, 0.3), (13.0, round_trip, 10.0)];
            run(&format!("0.3 Mbit/s for five seconds at {round_trip} ms"), &lines, 13.0);
            let lines = [(0.0, round_trip, 10.0), (8.0, round_trip, 0.0), (13.0, round_trip, 10.0)];
            run(&format!("no network for five seconds at {round_trip} ms"), &lines, 13.0);
        }
    }
}

#[test]
fn jitter_large_frames_and_hours_do_not_make_the_picture_old() {
    let mut verdict = Verdict(Vec::new());
    for round_trip in ROUND_TRIPS {
        for displays in [1, 3] {
            let of = |mbits: f64| [Line { from: 0.0, round_trip_ms: round_trip, mbits }];
            let name = format!("{round_trip} ms, {displays} displays");

            let lines = of(10.0);
            let encoder_mbits = encoder(10.0, displays);
            let scene = Scene { lines: &lines, encoder_mbits, displays, jitter_ms: 40.0, ..Default::default() };
            let measured = worst_of_all(&scene, RECOVERY);
            verdict.check(&format!("{name}, jitter"), measured, round_trip + 190.0, possible(27.0, round_trip + 40.0));

            let encoder_mbits = 2.0 / displays as f64;
            let scene = Scene { encoder_mbits, jitter_ms: 0.0, key_frame: Some(500_000 / displays), ..scene };
            let measured = worst_of_all(&scene, RECOVERY);
            verdict.check(&format!("{name}, key frames"), measured, round_trip + 550.0, 24.0);

            for (frames_per_second, least) in [(10, 9.0), (60, possible(54.0, round_trip))] {
                let scene = Scene { encoder_mbits, frames_per_second, key_frame: None, ..scene };
                let measured = worst_of_all(&scene, RECOVERY);
                verdict.check(&format!("{name}, {frames_per_second} frames"), measured, round_trip + 150.0, least);
            }
        }
    }
    let lines = [Line { from: 0.0, round_trip_ms: 80.0, mbits: 10.0 }];
    let scene = Scene { lines: &lines, displays: 3, encoder_mbits: 2.0, jitter_ms: 40.0, loss: Some(150), seconds: 1800.0, ..Default::default() };
    let shown = simulate(&scene);
    let (first, last) = (worst(&shown, 3, RECOVERY, 300.0), worst(&shown, 3, 1500.0, 1800.0));
    verdict.check("half an hour", last, first.0 + 50.0, first.1 - 1.0);
}

/// Another device keeps 200 ms of its own data before a line that carries three quarters of what the encoder makes. When it
/// stops, our own frames could take that place for good, and all of them would be late in the same way.
#[test]
fn a_queue_of_our_own_does_not_replace_a_foreign_one() {
    let mut verdict = Verdict(Vec::new());
    for round_trip_ms in [20.0, 80.0, 150.0] {
        for (begins, displays, even) in [(8.0, 1, false), (8.0, 3, false), (8.0, 1, true), (0.0, 1, false)] {
            let lines = [Line { from: 0.0, round_trip_ms, mbits: 3.0 }];
            let ends = begins + 3.0;
            let foreign = Some((begins, ends, 0.2));
            let encoder_mbits = 4.0 / displays as f64;
            let scene = Scene { lines: &lines, encoder_mbits, displays, seconds: 20.0, even, foreign, ..Default::default() };
            // As fresh as without the other device: half of the pictures of a second are, and so are those of the next one.
            let fresh = round_trip_ms / 2000.0 + 0.130;
            let mut times: Vec<f64> = (0..10)
                .flat_map(|more| SEQUENCES.map(move |seed| seed + more * 1000))
                .map(|seed| {
                    let shown = simulate(&Scene { seed, ..scene });
                    let is_fresh = |from: f64| {
                        let ages = || shown.iter().filter(|shown| shown.0 >= from && shown.0 < from + 0.5).map(|shown| shown.0 - shown.2);
                        ages().filter(|age| *age <= fresh).count() * 2 > ages().count()
                    };
                    let quarters = (0..32).map(|quarter| quarter as f64 / 4.0);
                    quarters.clone().find(|after| is_fresh(ends + after) && is_fresh(ends + after + 0.5)).unwrap_or(f64::MAX)
                })
                .collect();
            times.sort_unstable_by(f64::total_cmp);
            let (most, all) = (times[times.len() * 9 / 10 - 1], times[times.len() - 1]);
            if most > RECOVERY || all > 7.0 {
                verdict.0.push(format!("{round_trip_ms} ms, from {begins} s, {displays} displays, even {even}: {most} s, all {all} s"));
            }
        }
    }
}

/// The simulated line shows what the rule is for: the slow picture of one frame per round trip, and the picture that falls
/// behind without a limit.
#[test]
fn the_former_rules_fail_on_the_same_line() {
    let (_, rate) = steady(Rule::OneFrame, 80.0, 10.0, 1, None, 4.0);
    assert!(rate < 13.0, "{rate}");
    let (_, rate) = steady(Rule::OneFrame, 80.0, 10.0, 3, None, 2.0);
    assert!(rate < 5.0, "{rate}");
    let (age, _) = steady(Rule::Unlimited, 80.0, 1.0, 1, None, 2.0);
    assert!(age > 5_000.0, "{age}");
}

#[test]
fn another_connection_begins_with_one_frame_and_ignores_the_former_answers() {
    let now = Instant::now();
    let mut pacer = FramePacer::default();
    let former = pacer.send(0, 1, 1000, now).unwrap();
    pacer.begin_anew();
    assert_eq!(pacer.opening(0, A_FRAME, now), Opening::Now, "a former frame never gets a receipt");
    let question = pacer.send(0, 2, 1000, now).unwrap();
    pacer.written();
    let later = now + Duration::from_millis(250);
    assert!(!pacer.answer(former, later) && !pacer.receipt(0, 1, later));
    assert_eq!(pacer.opening(0, A_FRAME, later), Opening::Later);
    assert!(pacer.answer(question, later));
    assert_eq!(pacer.opening(0, A_FRAME, later), Opening::Now, "the way holds more than one");
}

#[test]
fn a_clip_beside_the_pictures_is_not_measured_as_the_way() {
    let ms = Duration::from_millis;
    let now = Instant::now();
    let mut pacer = FramePacer::default();
    let mut generation = 0;
    // Sends one frame. The question and the frame come back after `takes`.
    let mut exchange = |pacer: &mut FramePacer, at: Instant, takes: Duration| {
        generation += 1;
        let question = pacer.send(0, generation, 1000, at);
        pacer.written();
        if let Some(number) = question {
            assert!(pacer.answer(number, at + takes));
        }
        assert!(pacer.receipt(0, generation, at + takes));
        question.is_some()
    };
    assert!(exchange(&mut pacer, now, ms(20)));
    assert_eq!(pacer.round_trip, ms(20));
    assert_eq!(pacer.last_other_data(now), None);
    for second in 2..8 {
        // Another piece goes each time, and the line is busy with it for a second and a half.
        pacer.sends_other_data(65_536, now + ms(second * 2000));
        assert!(exchange(&mut pacer, now + ms(second * 2000), ms(1500)));
        assert!(pacer.round_trip == ms(20) && pacer.way == Way::Known, "the pictures wait, but no doubt arises");
    }
    // The last answer has told that everything has arrived. So the next question measures again.
    assert_eq!(pacer.last_other_data(now + ms(20_000)), Some(now + ms(14_000) + ms(1500)));
    assert!(exchange(&mut pacer, now + ms(20_000), ms(70)));
    assert_eq!(pacer.round_trip, ms(70));

    // Files that are pasted for hours, after the session has gone on with another connection. There is no gap to measure in.
    let mut pastes = FramePacer::default();
    let at = now + ms(40_000);
    pastes.sends_other_data(65_536, at);
    let question = pastes.send(0, 1, 1000, at).unwrap();
    pastes.written();
    pastes.sends_other_data(65_536, at);
    assert!(pastes.answer(question, at + ms(130)));
    assert!(pastes.way == Way::Known && pastes.round_trip == ms(130));
    assert_eq!(pastes.most_under_way(A_FRAME), 3, "and not one, nor five on a line that may be slow");
    assert!(pastes.receipt(0, 1, at + ms(130)));
    assert_eq!(pastes.most_under_way(A_FRAME), 4, "it was in time");
    // A receipt shows that the way is shorter.
    pastes.send(0, 2, 1000, at + ms(200));
    pastes.written();
    assert!(pastes.receipt(0, 2, at + ms(280)));
    assert_eq!(pastes.round_trip, ms(80));

    // A clip that begins before the way is known: each display has one frame under way until it can be measured.
    pacer.begin_anew();
    pacer.sends_other_data(65_536, now);
    assert!(exchange(&mut pacer, now + ms(30_000), ms(1500)));
    assert!(pacer.way == Way::Unknown && pacer.round_trip.is_zero());
    assert!(exchange(&mut pacer, now + ms(32_000), ms(20)));
    assert!(pacer.way == Way::Known && pacer.round_trip == ms(20));
}

/// The session has moved in the middle of a paste, and a video plays, so there is never a moment with nothing under way. The
/// paste ends after ten seconds, or the way was still unknown when it began.
#[test]
fn after_a_paste_the_pictures_have_their_whole_rate_without_a_rest() {
    let mut lines = Vec::new();
    for round_trip in [20, 80, 150, 250] {
        const PASTE_ENDS: u64 = 10_000;
        let start = Instant::now();
        let at = |millis: u64| start + Duration::from_millis(millis);
        let mut pacer = FramePacer::default();
        let (mut generation, mut next_capture, mut last) = (0, 0, 0);
        let (mut receipts, mut answers) = (VecDeque::new(), VecDeque::new());
        let mut arrived = Vec::new();
        for now in 0..20_000 {
            // Its pieces, of which as many are on the line as wait there for some 40 ms.
            if now < PASTE_ENDS && now % 50 == 0 {
                pacer.sends_other_data(65_536, at(now));
            }
            while answers.front().map_or(false, |(time, _)| *time <= now) {
                pacer.answer(answers.pop_front().unwrap().1, at(now));
            }
            while receipts.front().map_or(false, |(time, _)| *time <= now) {
                assert!(pacer.receipt(0, receipts.pop_front().unwrap().1, at(now)));
                arrived.push(now);
            }
            if now >= next_capture && pacer.opening(0, A_FRAME, at(now)) == Opening::Now {
                generation += 1;
                next_capture = now + 33;
                let waits = if now < PASTE_ENDS { now * 7 % 40 } else { 0 };
                last = last.max(now + round_trip + waits);
                if let Some(question) = pacer.send(0, generation, 10_000, at(now)) {
                    answers.push_back((last, question));
                }
                pacer.written();
                receipts.push_back((last, generation));
            }
        }
        let rate = |from: u64, to: u64| arrived.iter().filter(|time| (from..to).contains(*time)).count() as f64 * 1000.0 / (to - from) as f64;
        let (during, after) = (rate(2_000, PASTE_ENDS), rate(PASTE_ENDS + 1_500, 20_000));
        let least = (2_500.0 / round_trip as f64).min(25.0);
        lines.push((during >= least && after >= 27.0, format!("{round_trip} ms: {during:.1} a second during the paste, {after:.1} after it")));
    }
    let text = lines.iter().map(|(_, text)| text.as_str()).collect::<Vec<_>>().join("\n");
    assert!(lines.iter().all(|(good, _)| *good), "\n{text}");
    println!("{text}");
}

/// What the remote screen shows.
#[derive(Clone, Copy)]
enum Content {
    /// Pictures of so many bytes, all the time.
    Video(usize),
    Typing,
    /// Again and again for 25 seconds: typing, nothing, a page that is new as a whole, scrolling, a video, typing.
    InTurns,
    /// Every six seconds a page that is new as a whole, and letters behind it. Between them the picture rests.
    Pages { becomes_sharp: bool, beside_a_paste: bool },
    /// A film with pictures of so many bytes for 40 seconds, and then nothing.
    Film(usize),
}

impl Content {
    const TURN: f64 = 25.0;
    const PAGE: f64 = 6.0;
    const FILM_ENDS: f64 = 40.0;

    /// The bytes of a picture that is made now, if anything has changed since the one of `last`. So many as the encoder makes with
    /// the quality from before.
    fn change(self, last: f64, now: f64) -> Option<usize> {
        let typed = || ((now / 0.2).floor() > (last / 0.2).floor()).then_some(3_000);
        match self {
            // The encoder has so many bits for a second. A video that comes less often changes more from one picture to the next.
            Self::Video(bytes) => Some((bytes as f64 * ((now - last) * 30.0).clamp(1.0, 2.0)) as usize),
            Self::Typing => typed(),
            Self::InTurns => {
                let turn = now % Self::TURN;
                let is_new = |from: f64| last < now - turn + from;
                match turn {
                    t if t < 5.0 => typed(),
                    t if t < 9.0 => None,
                    _ if is_new(9.0) => Some(72_000),
                    t if t < 13.0 => Some(4_000),
                    t if t < 20.0 => Self::Video(12_000).change(last, now),
                    _ => typed(),
                }
            }
            Self::Film(bytes) => Self::Video(bytes).change(last, now).filter(|_| now < Self::FILM_ENDS),
            Self::Pages { .. } => {
                let (turn, every) = (now % Self::PAGE, self.a_letter_every());
                match last < now - turn {
                    true => Some(Self::A_PAGE),
                    false => ((now / every).floor() > (last / every).floor() && turn < 5.0).then_some(3_000),
                }
            }
        }
    }

    const A_PAGE: usize = 72_000;

    fn a_letter_every(self) -> f64 {
        if matches!(self, Self::Pages { .. }) { 0.6 } else { 0.2 }
    }

    fn is_typing(self, now: f64) -> bool {
        match self {
            Self::Video(_) | Self::Film(_) => false,
            Self::Typing => true,
            Self::InTurns => now % Self::TURN < 5.0 || now % Self::TURN >= 20.5,
            Self::Pages { .. } => now % Self::PAGE >= 0.6,
        }
    }
}

enum Arrives {
    Probe,
    /// Of the pacer, just before a frame.
    Question(i64),
    Frame(u64),
}

/// Of the time after a move in the middle of a paste.
struct Shared {
    rate: f64,
    /// Of 95 % of the pictures.
    age: f64,
    /// From a key at the viewer until its letter is there, for 95 % of them.
    letter: f64,
    /// Of the line.
    share_of_paste: f64,
    /// The same, five seconds after the end of a film.
    share_after_film: f64,
    /// The mean rate that was allowed.
    allowed: f64,
    /// While somebody types, compared with before the paste.
    quality: f64,
    /// The longest time until a new page or letter was sharp.
    sharp_after: f64,
    /// Bytes of the paste.
    most_unconfirmed: usize,
}

/// The pieces of a paste and the pictures delay each other, and each side decides by itself how much of it is under way. After ten
/// seconds the session goes on with another connection, in the middle of the paste. The rate control is the real one: its probes wait
/// on the same line, it says how many pictures are made, and how large they are.
///
/// If the paste goes to the host, the line in the other direction is the busy one, and the receipts and answers wait there.
fn share_a_line(mbits: f64, round_trip_ms: f64, content: Content, is_upload: bool, ends: f64) -> Shared {
    let paste_begins = if matches!(content, Content::Pages { beside_a_paste: false, .. }) { f64::MAX } else { 5.0 };
    const MOVES: f64 = 10.0;
    const COUNTS_FROM: f64 = 15.0;
    let (start, start_of_paste) = (Instant::now(), std::time::Instant::now());
    let at = |seconds: f64| start + Duration::from_secs_f64(seconds);
    let paste_at = |seconds: f64| start_of_paste + Duration::from_secs_f64(seconds);
    let takes = |bytes: usize| bytes as f64 * 8.0 / (mbits * 1e6);
    let (mut pacer, mut paste) = (FramePacer::default(), crate::clipboard::wire::Way::default());
    paste.peer_confirms_pieces();
    let (mut now, mut line_is_free, mut captured, mut looked) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    let mut line_back_is_free = 0.0f64;
    // What arrives at the viewer when.
    let mut at_the_viewer: VecDeque<(f64, Arrives)> = VecDeque::new();
    let (mut generation, mut last_part, mut arrived, mut unconfirmed, mut has_moved) = (0, 0, 0, 0, false);
    let mut confirmations: VecDeque<(f64, usize)> = VecDeque::new();
    let (mut at_the_host, mut most_unconfirmed): (VecDeque<(f64, usize)>, usize) = (VecDeque::new(), 0);
    let mut receipts: VecDeque<(f64, Arrives)> = VecDeque::new();
    let (mut ages, mut letters, mut pasted, mut pasted_later, mut rates) = (Vec::new(), Vec::new(), 0, 0, Vec::new());
    let mut qos = crate::server::video_qos::VideoQoS::settled(std::iter::once(7), round_trip_ms as u32).with_a_display();
    let before = f64::from(qos.ratio());
    let (mut quality, mut made, mut next_adjusted, mut while_typing) = (before, 0, 3.0, before);
    // When the probe on its way was sent, and when its answer is here.
    let (mut probe, mut next_probe): (Option<(f64, f64)>, f64) = (None, 0.5);
    // What the viewer sees coarser than it could be, and since when. The capture waits for a rest before it sends a part of that.
    let (mut sent_down, mut sent_up) = (0u64, 0u64);
    let (mut coarse, mut coarse_since, mut changed, mut next_part, mut sharp_after) = (0, 0.0, 0.0f64, 0.0f64, 0.0f64);
    while now < ends {
        if !has_moved && now >= MOVES {
            has_moved = true;
            pacer.begin_anew();
            receipts.clear();
            at_the_viewer.clear();
            qos.user_moved(7);
            probe = None;
        }
        while at_the_viewer.front().map_or(false, |(time, _)| *time <= now) {
            let (_, what) = at_the_viewer.pop_front().unwrap();
            line_back_is_free = line_back_is_free.max(now) + takes(MESSAGE);
            let arrives = line_back_is_free + round_trip_ms / 2000.0;
            match what {
                Arrives::Probe => probe = probe.map(|(sent, _)| (sent, arrives)),
                what => receipts.push_back((arrives, what)),
            }
        }
        if let Some((sent, _)) = probe.filter(|(_, answered)| *answered <= now) {
            // As `Connection` does.
            let last_other_data = pacer.last_other_data(at(now));
            qos.user_line_load(7, pacer.load(qos.spf(), at(now)));
            match last_other_data.map_or(true, |last| last < at(sent)) {
                true if is_upload && now > paste_begins => {
                    let held_back = if pacer.load(qos.spf(), at(now)) > crate::server::video_qos::FULL_LINE { pacer.held_back(at(now)) } else { 0.0 };
                    qos.user_delay_beside_other_data(7, crate::server::video_qos::BesideOtherData { held_back, ..Default::default() }, false);
                }
                true => qos.user_network_delay(7, ((now - sent) * 1000.0) as u32),
                false => qos.user_delay_beside_other_data(7, beside(&pacer, at(now)), false),
            }
            probe = None;
        }
        if now >= next_adjusted {
            next_adjusted += 3.0;
            quality = f64::from(qos.adjusted_quality(std::mem::take(&mut made)));
            if content.is_typing(now) {
                while_typing = while_typing.min(quality);
            }
        }
        while confirmations.front().map_or(false, |(time, _)| *time <= now) {
            unconfirmed -= confirmations.pop_front().unwrap().1;
            paste.learn(unconfirmed, paste_at(now));
        }
        while receipts.front().map_or(false, |(time, ..)| *time <= now) {
            match receipts.pop_front().unwrap().1 {
                Arrives::Frame(generation) => {
                    assert!(pacer.receipt(0, generation, at(now)));
                    pacer.taken(0, generation, true, at(now));
                    arrived = generation;
                }
                Arrives::Question(number) => assert!(pacer.answer(number, at(now))),
                Arrives::Probe => unreachable!(),
            }
        }
        let mut sends = |bytes: usize| {
            line_is_free = line_is_free.max(now) + takes(bytes);
            line_is_free
        };
        // The host confirms the pieces of an upload behind its pictures.
        while at_the_host.front().map_or(false, |(time, _)| *time <= now) {
            let (_, piece) = at_the_host.pop_front().unwrap();
            confirmations.push_back((sends(MESSAGE) + round_trip_ms / 2000.0, piece));
        }
        if now >= paste_begins && unconfirmed <= paste.limit(true, paste_at(now)) {
            let piece = paste.piece() + 20;
            let leaves = if is_upload {
                line_back_is_free = line_back_is_free.max(now) + takes(piece);
                line_back_is_free
            } else {
                pacer.sends_other_data(piece, at(now));
                sends(piece)
            };
            sent_down += if is_upload { 0 } else { piece as u64 };
            sent_up += if is_upload { piece as u64 } else { 0 };
            paste.sends(piece, sent_down.max(sent_up), paste_at(now));
            unconfirmed += piece;
            match is_upload {
                true => at_the_host.push_back((leaves + round_trip_ms / 2000.0, piece)),
                false => confirmations.push_back((leaves + round_trip_ms / 1000.0, piece)),
            }
            most_unconfirmed = most_unconfirmed.max(if now >= COUNTS_FROM { unconfirmed } else { 0 });
            pasted += if now >= COUNTS_FROM { piece } else { 0 };
            pasted_later += if now >= Content::FILM_ENDS + 5.0 { piece } else { 0 };
        }
        if now >= next_probe {
            next_probe += 1.0;
            match probe {
                None => {
                    probe = Some((now, f64::MAX));
                    at_the_viewer.push_back((sends(MESSAGE) + round_trip_ms / 2000.0, Arrives::Probe));
                }
                Some((sent, _)) => qos.user_delay_response_elapsed(7, ((now - sent) * 1000.0) as u128),
            }
        }
        let interval = qos.spf();
        let is_open = pacer.opening(0, interval, at(now)) == Opening::Now;
        match is_open {
            true => pacer.lets_go(0, at(now)),
            false => pacer.holds_back(0, interval, at(now)),
        }
        // The capture looks so often whether something has changed.
        let is_due = is_open && now >= looked + interval.as_secs_f64() - 0.000_5;
        if is_due {
            looked = now;
        }
        if let Some(speed) = pacer.bytes_per_second(at(now)) {
            qos.user_line_speed(7, speed);
            qos.user_line_is_full(7, pacer.is_most().then_some(speed));
        }
        let change = content.change(captured, now);
        let part = matches!(content, Content::Pages { becomes_sharp: true, .. })
            .then(|| qos.part(true).bytes.max(1_000).min(coarse))
            .filter(|bytes| *bytes > 0 && change.is_none() && now >= next_part.max(changed + 0.3) && (arrived >= last_part || now >= next_part + 0.8));
        if let Some(bytes) = change.or(part).filter(|_| is_due) {
            // When what it shows has happened.
            let every = content.a_letter_every();
            let happened = if content.is_typing(now) { ((captured / every).floor() + 1.0) * every } else { now };
            captured = now;
            generation += 1;
            let varies = 60 + generation as usize * 37 % 80;
            let bytes = match part {
                Some(bytes) => {
                    (next_part, last_part) = (now + 0.2, generation);
                    coarse -= bytes;
                    if coarse == 0 && now >= COUNTS_FROM {
                        sharp_after = sharp_after.max(now - coarse_since);
                    }
                    bytes * varies / 100
                }
                None => {
                    (made, changed) = (made + 1, now);
                    if bytes == Content::A_PAGE {
                        (coarse, coarse_since) = (100_000, now);
                    } else {
                        coarse_since = if coarse == 0 { now } else { coarse_since };
                        coarse += 1_500;
                    }
                    (bytes as f64 * quality / before) as usize * varies / 100
                }
            };
            let question = pacer.send(0, generation, bytes, at(now));
            pacer.written();
            if let Some(number) = question {
                at_the_viewer.push_back((sends(MESSAGE) + round_trip_ms / 2000.0, Arrives::Question(number)));
            }
            sent_down += if is_upload { 0 } else { bytes as u64 };
            let leaves = sends(bytes);
            at_the_viewer.push_back((leaves + round_trip_ms / 2000.0, Arrives::Frame(generation)));
            if now >= COUNTS_FROM {
                rates.push(qos.fps());
                ages.push(leaves + round_trip_ms / 2000.0 - now);
                if part.is_none() && content.is_typing(now) {
                    letters.push(leaves + round_trip_ms / 1000.0 - happened);
                }
            }
        }
        now += 0.000_5;
    }
    let most = |times: &mut Vec<f64>| {
        times.sort_by(|one, other| one.partial_cmp(other).unwrap());
        times.get(times.len() * 95 / 100).copied().unwrap_or(0.0)
    };
    let counted = ends - COUNTS_FROM;
    Shared {
        rate: ages.len() as f64 / counted,
        age: most(&mut ages),
        letter: most(&mut letters),
        share_of_paste: takes(pasted) / counted,
        share_after_film: takes(pasted_later) / (ends - Content::FILM_ENDS - 5.0),
        allowed: rates.iter().sum::<u32>() as f64 / rates.len() as f64,
        quality: if content.is_typing(0.0) { while_typing } else { quality } / before,
        sharp_after,
        most_unconfirmed,
    }
}

/// As `VideoDelivery` tells it.
fn beside(pacer: &FramePacer, now: Instant) -> crate::server::video_qos::BesideOtherData {
    crate::server::video_qos::BesideOtherData { held_back: pacer.held_back(now), share: pacer.share(now) as _, rate: pacer.rate_beside_other_data() }
}

#[test]
fn a_paste_and_a_video_share_a_line() {
    let mut lines = Vec::new();
    // At least so many pictures a second, and 95 % of them are not older than the next number says. The paste gets at least the last
    // number of the line. When the rate control judged each probe as if it was alone, 11, 8, 6 and 1 came on the lines of 4, 4, 2 and
    // 1 Mbit/s, and the paste had 53 % of the first one.
    for (mbits, round_trip_ms, frame_bytes, least, oldest, least_of_paste) in [
        (4.0, 80.0, 12_000, 10.0, 0.4, 0.6),
        (4.0, 250.0, 14_000, 8.5, 0.45, 0.55),
        (10.0, 200.0, 14_000, 22.0, 0.3, 0.6),
        (20.0, 80.0, 14_000, 27.0, 0.2, 0.75),
        (2.0, 40.0, 6_000, 9.0, 0.7, 0.6),
        (1.0, 40.0, 6_000, 8.0, 0.55, 0.5),
        (1.0, 200.0, 6_000, 8.0, 0.55, 0.5),
    ] {
        let Shared { rate, age, share_of_paste, allowed, .. } = share_a_line(mbits, round_trip_ms, Content::Video(frame_bytes), false, 40.0);
        let good = rate >= least && age <= oldest && share_of_paste >= least_of_paste;
        lines.push((good, format!("{mbits} Mbit/s, {round_trip_ms} ms: {rate:.1} pictures a second, 95 % not older than {age:.2} s, the paste has {:.0} % of the line, and {allowed:.0} pictures were allowed", share_of_paste * 100.0)));
    }
    let text = lines.iter().map(|(_, text)| text.as_str()).collect::<Vec<_>>().join("\n");
    assert!(lines.iter().all(|(good, _)| *good), "\n{text}");
    println!("{text}");
}

/// Pictures that are far too large for the line take turns with the paste. If its pieces became smaller because the pictures leave it
/// less, it would stand still. When they are over, it has all of the line soon.
#[test]
fn a_paste_goes_on_beside_a_film_and_faster_after_it() {
    let mut lines = Vec::new();
    for (mbits, round_trip_ms, bytes, least, least_later) in
        [(1.0, 80.0, 40_000, 0.25, 0.9), (1.0, 40.0, 12_000, 0.5, 0.9), (2.0, 80.0, 40_000, 0.35, 0.9), (4.0, 80.0, 40_000, 0.4, 0.9), (20.0, 80.0, 40_000, 0.55, 0.9)]
    {
        let Shared { rate, share_of_paste, share_after_film, .. } = share_a_line(mbits, round_trip_ms, Content::Film(bytes), false, 65.0);
        // The share of 25 of the 50 seconds.
        let beside = (share_of_paste * 50.0 - share_after_film * 20.0) / 30.0;
        lines.push((beside >= least && share_after_film >= least_later, format!("{mbits} Mbit/s, {round_trip_ms} ms, {bytes} bytes: the paste has {:.0} % of the line beside {:.1} pictures a second, and {:.0} % after them", beside * 100.0, rate * 2.0, share_after_film * 100.0)));
    }
    let text = lines.iter().map(|(_, text)| text.as_str()).collect::<Vec<_>>().join("\n");
    println!("{text}");
    assert!(lines.iter().all(|(good, _)| *good), "\n{text}");
}

/// The host does not know that the answers wait behind a paste of the viewer. On 2 and 1 Mbit/s one piece of 64 KiB delayed them so
/// much that it looked like a bad network: 4 and 3 pictures a second came there, with a third and a half of the quality.
#[test]
fn an_upload_leaves_the_pictures_their_line() {
    let mut lines = Vec::new();
    for (mbits, round_trip_ms, bytes, least) in [(1.0, 40.0, 3_000, 8.0), (2.0, 40.0, 6_000, 12.0), (4.0, 80.0, 12_000, 17.0), (10.0, 40.0, 14_000, 20.0), (50.0, 20.0, 14_000, 29.0)] {
        let Shared { rate, age, share_of_paste, allowed, quality, most_unconfirmed, .. } = share_a_line(mbits, round_trip_ms, Content::Video(bytes), true, 60.0);
        lines.push((rate >= least && age <= 0.5, format!("{mbits} Mbit/s, {round_trip_ms} ms: {rate:.1} pictures a second, 95 % not older than {age:.2} s, the upload has {:.0} % of its line, {allowed:.0} pictures were allowed, {:.0} % of the quality, {} KB on the way at most", share_of_paste * 100.0, quality * 100.0, most_unconfirmed / 1000)));
    }
    let text = lines.iter().map(|(_, text)| text.as_str()).collect::<Vec<_>>().join("\n");
    println!("{text}");
    assert!(lines.iter().all(|(good, _)| *good), "\n{text}");
}

/// Few pictures go while somebody types, because little changes and not because the line is full. Before, that counted as a line that
/// is full, and beside a paste the text became blurred within a minute, on every line.
#[test]
fn text_beside_a_paste_stays_sharp() {
    let mut lines = Vec::new();
    for (what, content, mbits, round_trip_ms, least_quality, latest, least_of_paste) in [
        // With pieces of 64 KiB it was 1.7 seconds there.
        ("typing", Content::Typing, 1.0, 80.0, 1.0, 0.4, 0.7),
        ("typing", Content::Typing, 4.0, 80.0, 1.0, 0.45, 0.8),
        ("typing", Content::Typing, 50.0, 20.0, 1.0, 0.1, 0.8),
        ("in turns", Content::InTurns, 2.0, 40.0, 0.6, 0.5, 0.6),
        ("in turns", Content::InTurns, 4.0, 80.0, 0.8, 0.45, 0.65),
        ("in turns", Content::InTurns, 10.0, 40.0, 1.0, 0.25, 0.75),
        ("in turns", Content::InTurns, 50.0, 20.0, 1.0, 0.1, 0.8),
    ] {
        let Shared { rate, letter, share_of_paste, quality, .. } = share_a_line(mbits, round_trip_ms, content, false, 90.0);
        let good = quality >= least_quality - 1e-6 && letter <= latest && share_of_paste >= least_of_paste;
        lines.push((good, format!("{what}, {mbits} Mbit/s, {round_trip_ms} ms: {:.0} % of the quality while typing, 95 % of the letters within {letter:.2} s, {rate:.1} pictures a second, the paste has {:.0} % of the line", quality * 100.0, share_of_paste * 100.0)));
    }
    let text = lines.iter().map(|(_, text)| text.as_str()).collect::<Vec<_>>().join("\n");
    println!("{text}");
    assert!(lines.iter().all(|(good, _)| *good), "\n{text}");
}

/// A page that rests becomes sharp in parts. They are on the line when the next letter is typed.
#[test]
fn a_letter_does_not_wait_for_the_sharp_parts_of_a_page() {
    let mut lines = Vec::new();
    for (mbits, round_trip_ms, beside_a_paste, later) in [
        (1.0, 80.0, false, 0.15), (2.0, 40.0, false, 0.15), (4.0, 80.0, false, 0.15), (50.0, 20.0, false, 0.15),
        (1.0, 80.0, true, 0.25), (4.0, 80.0, true, 0.15), (50.0, 20.0, true, 0.15),
    ] {
        let [without, with] = [false, true]
            .map(|becomes_sharp| share_a_line(mbits, round_trip_ms, Content::Pages { becomes_sharp, beside_a_paste }, false, 105.0));
        lines.push((
            // The last one has too little left for that while somebody types.
            with.letter <= without.letter + later && (with.sharp_after > 0.0 || mbits == 1.0 && beside_a_paste),
            format!("{mbits} Mbit/s, {round_trip_ms} ms, paste {beside_a_paste}: 95 % of the letters within {:.2} s, and {:.2} s without the parts; {:.0} and {:.0} pictures were allowed; sharp after {:.1} s at most; the paste has {:.0} and {:.0} % of the line", with.letter, without.letter, with.allowed, without.allowed, with.sharp_after, with.share_of_paste * 100.0, without.share_of_paste * 100.0),
        ));
    }
    let text = lines.iter().map(|(_, text)| text.as_str()).collect::<Vec<_>>().join("\n");
    println!("{text}");
    assert!(lines.iter().all(|(good, _)| *good), "\n{text}");
}

/// A viewer 20 ms away. Each frame goes when the one before has arrived, and the line needs `busy` for it.
struct Exchange {
    pacer: FramePacer,
    now: Instant,
    generation: u64,
}

impl Exchange {
    fn new() -> Self {
        let mut exchange = Self { pacer: FramePacer::default(), now: Instant::now(), generation: 0 };
        exchange.frames(1, 0, Duration::ZERO);
        exchange
    }

    fn frames(&mut self, count: usize, bytes: usize, busy: Duration) {
        for _ in 0..count {
            self.generation += 1;
            let question = self.pacer.send(0, self.generation, bytes, self.now);
            self.pacer.written();
            if let Some(number) = question {
                assert!(self.pacer.answer(number, self.now + Duration::from_millis(20)));
            }
            self.now += Duration::from_millis(20) + busy;
            assert!(self.pacer.receipt(0, self.generation, self.now));
        }
    }

    fn load(&self) -> f32 {
        self.pacer.load(A_FRAME, self.now)
    }
}

/// A line that is busy for less than an ordinary delay with each frame seems to be free, and that is right for the pace. Whoever wants
/// to send more has to know how much of it is left.
#[test]
fn the_time_for_so_many_bytes_is_known_on_a_line_that_is_not_full() {
    let ms = Duration::from_millis;
    let mut exchange = Exchange::new();
    assert_eq!(exchange.pacer.time_for(20_000, exchange.now), None, "nothing has arrived yet");
    // 24 of 33 milliseconds.
    exchange.frames(40, 20_000, ms(24));
    assert_eq!(exchange.pacer.busy_with(20_000), Duration::ZERO);
    for (bytes, expected) in [(20_000, 24), (60_000, 72)] {
        let time = exchange.pacer.time_for(bytes, exchange.now).unwrap();
        assert!(time >= ms(expected - 1) && time <= ms(expected * 5 / 4), "{bytes} bytes: {time:?}");
    }
    assert!(exchange.pacer.time_for(20_000, exchange.now + ms(4_000)).is_some());
    assert_eq!(exchange.pacer.time_for(20_000, exchange.now + ms(6_000)), None, "that was long ago");
    let alone = exchange.pacer.bytes_per_second(exchange.now).unwrap();
    assert!((650_000.0..840_000.0).contains(&alone), "20 KB in 24 ms: {alone}");
    exchange.pacer.sends_other_data(65_536, exchange.now);
    assert_eq!(exchange.pacer.time_for(20_000, exchange.now), None, "a paste takes a part of it");
    assert_eq!(exchange.pacer.bytes_per_second(exchange.now), None, "a short clip says nothing");
    // It has filled the line for a while.
    for _ in 0..30 {
        exchange.now += ms(100);
        exchange.pacer.sends_other_data(65_536, exchange.now);
    }
    let beside = exchange.pacer.bytes_per_second(exchange.now).unwrap();
    assert!((600_000.0..700_000.0).contains(&beside), "65 KB in 100 ms: {beside}");
    // It is over, and the pictures alone have not shown yet how fast the line is.
    assert_eq!(exchange.pacer.bytes_per_second(exchange.now + ms(600)), None);
    assert_eq!(exchange.pacer.bytes_per_second(exchange.now + ms(5_000)), None);
}

/// A letter of 3 KB is through a line of 1 Mbit/s in 24 ms, and an ordinary delay is as long. So it says nothing about a line that has
/// carried a page, and a fast one does not seem slow after somebody has typed.
#[test]
fn small_frames_do_not_make_a_line_seem_fast_or_slow() {
    let ms = Duration::from_millis;
    let mut exchange = Exchange::new();
    let mut speed = |count, bytes, busy| {
        exchange.frames(count, bytes, ms(busy));
        (exchange.pacer.bytes_per_second(exchange.now).unwrap(), exchange.pacer.is_most())
    };
    let speeds = [
        // At 1 Mbit/s, letters, a page, and letters again.
        (speed(30, 3_000, 24), 60_000.0..130_000.0, false),
        (speed(1, 72_000, 576), 110_000.0..130_000.0, true),
        (speed(60, 3_000, 24), 110_000.0..130_000.0, true),
        // At 50 Mbit/s.
        (speed(1, 72_000, 11), 2_000_000.0..6_250_000.0, false),
        (speed(60, 3_000, 0), 2_000_000.0..6_250_000.0, false),
        // Now the line is slow, and letters alone can tell that.
        (speed(20, 3_000, 120), 20_000.0..40_000.0, true),
    ];
    assert!(speeds.iter().all(|((speed, is_most), expected, most)| expected.contains(speed) && is_most == most), "{speeds:?}");
}

#[test]
fn a_still_screen_does_not_load_the_line() {
    let mut exchange = Exchange::new();
    exchange.frames(20, 100_000, Duration::from_millis(1000));
    assert!(exchange.load() > 2.0, "a line that is always busy: {}", exchange.load());
    // The owner reads. A cursor blinks.
    exchange.now += Duration::from_secs(2);
    assert_eq!(exchange.load(), 0.0);
    exchange.frames(1, 1000, Duration::from_millis(1));
    assert!(exchange.load() < 0.1, "{}", exchange.load());
}

#[test]
fn a_pause_of_the_network_is_not_a_slow_line() {
    let mut exchange = Exchange::new();
    exchange.frames(20, 10_000, Duration::from_millis(1));
    assert!(exchange.load() < 0.1);
    exchange.frames(1, 10_000, Duration::from_secs(2));
    exchange.frames(5, 10_000, Duration::from_millis(1));
    assert!(exchange.load() < 0.1, "{}", exchange.load());
    // A line that needs so long for every frame is slow.
    exchange.frames(3, 10_000, Duration::from_secs(2));
    assert!(exchange.load() > 2.0, "{}", exchange.load());
}

#[test]
fn no_more_than_eight_frames_wait_among_the_other_messages() {
    let now = Instant::now();
    let mut pacer = FramePacer::default();
    for display in 0..16 {
        let opens = pacer.opening(display, A_FRAME, now) == Opening::Now;
        assert_eq!(opens, display < MOST_UNWRITTEN);
        if opens {
            pacer.send(display, 1, 1000, now);
        }
    }
    pacer.written();
    assert_eq!(pacer.opening(9, A_FRAME, now), Opening::Now);
}

#[test]
fn a_viewer_that_lies_gains_nothing() {
    let now = Instant::now();
    let mut pacer = FramePacer::default();
    let question = pacer.send(0, 1, 1000, now).unwrap();
    assert!(!pacer.answer(question - 1, now), "another number");
    // It says that it has what is still in our memory.
    assert!(pacer.answer(question, now));
    for generation in 1..=20 {
        assert!(!pacer.receipt(0, generation + 1, now), "a frame that was not sent");
        assert!(!pacer.receipt(1, generation, now), "another display");
        assert!(pacer.receipt(0, generation, now));
        assert!(!pacer.receipt(0, generation, now), "twice");
        assert_eq!(pacer.opening(0, A_FRAME, now), Opening::Later);
        assert_eq!(pacer.under_way.len(), 1);
        pacer.written();
        assert_eq!(pacer.opening(0, A_FRAME, now), Opening::Now);
        pacer.send(0, generation + 1, 1000, now);
    }
    // It never answers.
    let mut pacer = FramePacer::default();
    pacer.send(0, 1, 1000, now);
    pacer.written();
    for seconds in 0..100 {
        let later = now + Duration::from_secs(seconds);
        assert_eq!(pacer.opening(0, A_FRAME, later), Opening::Later);
    }
    // Its decoder takes what was never sent, and then nothing more. Only its own picture stops, and nothing piles up here.
    let mut pacer = FramePacer::default();
    pacer.taken(0, u64::MAX, true, now);
    for generation in 1..=100 {
        pacer.send(0, generation, 1000, now);
        pacer.written();
        pacer.receipt(0, generation, now);
    }
    pacer.taken(1, 50, false, now);
    assert_eq!(pacer.opening(0, A_FRAME, now + PATIENCE * 100), Opening::Later);
    assert!(pacer.decoders[&0].waiting.len() <= MOST_FRAMES * 2 && pacer.decoders.len() == 1);
    assert_eq!(pacer.opening(1, A_FRAME, now), Opening::Now, "displays do not wait for each other");
    // Large frames for many displays: so many bytes, and then no more.
    let mut pacer = FramePacer::default();
    let question = pacer.send(0, 1, 10, now).unwrap();
    pacer.written();
    let later = now + Duration::from_millis(250);
    assert!(pacer.answer(question, later) && pacer.receipt(0, 1, later));
    let sent = (0..32).filter(|&display| {
        let opens = pacer.opening(display, A_FRAME, later) == Opening::Now;
        if opens {
            pacer.send(display, 2, 1024 * 1024, later);
            pacer.written();
        }
        opens
    });
    assert_eq!(sent.count(), MOST_BYTES / (1024 * 1024));
}

/// Two viewers of one display, with the rate control of the host and the brake of the viewer.
mod two_viewers {
    use super::*;
    use crate::server::video_qos::VideoQoS;

    const ROUND_TRIP: f64 = 0.020;
    /// A window takes a picture only when its screen shows the next one.
    const SCREEN: f64 = 1.0 / 60.0;
    /// Until then the desktop is still and changes twice in a second. Then a video plays.
    const VIDEO_FROM: f64 = 10.0;
    const SECONDS: f64 = 40.0;
    const WANTED: usize = 30;
    /// Of a large display. All that go beside a paste at 4 Mbit/s in one second have not more.
    const KEY_FRAME: usize = 150_000;

    #[derive(Clone, Copy)]
    enum Slot {
        Frame { captured: f64, generation: u64, is_key: bool },
        /// The next frame that may go has to be a key frame.
        Lost,
    }

    /// What a viewer does with a frame that its decoder begins at a point in time.
    #[derive(Clone, Copy)]
    struct Work {
        decoding_ms: f64,
        /// The window draws one picture after the other, and the decoder waits until it has taken the last one.
        drawing_ms: f64,
    }

    /// A line that carries one byte after the other, and on it from `VIDEO_FROM` on a paste.
    struct Line {
        mbits: f64,
        is_free: f64,
        paste: crate::clipboard::wire::Way,
        epoch: std::time::Instant,
        /// The pieces that are on their way.
        pieces: VecDeque<usize>,
        sent: u64,
        pasted: usize,
        was_overtaken: bool,
        /// The probe that has no answer yet.
        probe: Option<f64>,
    }

    impl Line {
        fn unconfirmed(&self) -> usize { self.pieces.iter().sum() }

        fn at(&self, now: f64) -> std::time::Instant { self.epoch + Duration::from_secs_f64(now) }

        /// When the last byte of this has left.
        fn carries(&mut self, bytes: usize, now: f64) -> f64 {
            self.is_free = self.is_free.max(now) + bytes as f64 * 8.0 / (self.mbits * 1e6);
            self.is_free
        }
    }

    /// Everything that belongs to one viewer, at the host and there.
    struct Viewer {
        id: i32,
        work: Box<dyn Fn(f64) -> Work>,
        /// Which display it shows.
        display: Box<dyn Fn(f64) -> usize>,
        joins: f64,
        leaves: f64,
        /// From then on it watches a display on which nothing moves.
        rests: f64,
        pacer: FramePacer,
        slot: Option<Slot>,
        needs_key_frame: bool,
        /// The capture may go on because of this viewer.
        lets_capture_go_on: bool,
        /// When its decoder can take the next frame, and when its window has drawn the last picture.
        decoded: f64,
        drawn: f64,
        /// What its decoder has not taken yet.
        waiting: VecDeque<u64>,
        shown: Vec<(f64, f64)>,
        /// Without one, the line is never busy.
        line: Option<Line>,
        connection: u32,
        /// From when to when its network is gone.
        outage: Option<(f64, f64)>,
    }

    impl Viewer {
        fn new(id: i32, work: impl Fn(f64) -> Work + 'static) -> Self {
            Self {
                id,
                work: Box::new(work),
                display: Box::new(|_| 0),
                joins: 0.0,
                leaves: f64::MAX,
                rests: f64::MAX,
                pacer: FramePacer::default(),
                slot: None,
                needs_key_frame: true,
                lets_capture_go_on: false,
                decoded: 0.0,
                drawn: 0.0,
                waiting: VecDeque::new(),
                shown: Vec::new(),
                line: None,
                connection: 0,
                outage: None,
            }
        }

        fn pasting(mut self, mbits: f64) -> Self {
            let mut paste = crate::clipboard::wire::Way::default();
            paste.peer_confirms_pieces();
            let epoch = std::time::Instant::now();
            self.line = Some(Line { mbits, is_free: 0.0, paste, epoch, pieces: VecDeque::new(), sent: 0, pasted: 0, was_overtaken: false, probe: None });
            self
        }

        /// So long for a frame of the still desktop, and so long for one of the video.
        fn decoding(id: i32, still_ms: f64, video_ms: f64) -> Self {
            Self::new(id, move |now| Work { decoding_ms: if now < VIDEO_FROM { still_ms } else { video_ms }, drawing_ms: 1.0 })
        }

        fn watches(&self, now: f64) -> bool { (self.joins..self.leaves).contains(&now) }

        /// The greatest age of its picture while the video plays, in milliseconds, and the frames per second.
        fn measured(&self, from: f64) -> (f64, f64) { self.between(from, SECONDS) }

        fn between(&self, from: f64, to: f64) -> (f64, f64) {
            let shown: Vec<_> = self.shown.iter().filter(|(time, _)| *time > from && *time < to).collect();
            let oldest = shown.windows(2).map(|two| two[1].0 - two[0].1).fold(0.0, f64::max);
            (oldest * 1000.0, shown.len() as f64 / (to - from))
        }

        /// How many seconds after `from` it has had `rate` frames in one second.
        fn has_rate_after(&self, from: f64, rate: usize) -> f64 {
            let times: Vec<_> = self.shown.iter().map(|(time, _)| *time).filter(|time| *time > from).collect();
            times.windows(rate).find(|some| some[rate - 1] - some[0] < 1.0).map_or(f64::MAX, |some| some[rate - 1] - from)
        }
    }

    enum Event {
        Capture,
        Encoded { captured: f64, is_key: bool },
        Arrives { viewer: usize, display: usize, captured: f64, generation: u64 },
        Receipt { viewer: usize, display: usize, generation: u64, taken: u64 },
        Answer { viewer: usize, number: i64 },
        Takes { viewer: usize, display: usize, generation: u64 },
        Confirmed { viewer: usize },
        /// The answer to a latency probe.
        Probed { viewer: usize, sent: f64 },
        /// Something on the way to a viewer or from it, on its connection of that number.
        On { viewer: usize, connection: u32, event: Box<Event> },
        /// The network of a viewer is gone, and what was on the way as well. Nothing more arrives on this connection.
        Cut { viewer: usize },
        /// Its session goes on with another connection.
        Moves { viewer: usize },
        Second,
        Look,
    }

    struct Boxed(Event);
    impl PartialEq for Boxed {
        fn eq(&self, _: &Self) -> bool {
            true
        }
    }
    impl Eq for Boxed {}
    impl PartialOrd for Boxed {
        fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
            Some(self.cmp(other))
        }
    }
    impl Ord for Boxed {
        fn cmp(&self, _: &Self) -> std::cmp::Ordering {
            std::cmp::Ordering::Equal
        }
    }

    /// Returns when the host has made a key frame.
    fn simulate(viewers: &mut [Viewer]) -> Vec<f64> {
        simulate_content(viewers, |now| if now < VIDEO_FROM { 0.5 } else { 0.0 }).0
    }

    /// `pause` is how long after a picture something changes again. Returns the key frames, and the rate that was allowed at each time.
    fn simulate_content(viewers: &mut [Viewer], pause: impl Fn(f64) -> f64) -> (Vec<f64>, Vec<(f64, u32)>) {
        let epoch = Instant::now();
        let at = |time: f64| epoch + Duration::from_secs_f64(time);
        let mut qos = VideoQoS::settled(viewers.iter().map(|viewer| viewer.id), (ROUND_TRIP * 1000.0) as u32);
        let mut events = BinaryHeap::new();
        let mut order = 0u64;
        let mut push = |events: &mut BinaryHeap<_>, time: f64, event: Event| {
            order += 1;
            events.push((Reverse((time * 1e6).round() as u64), Reverse(order), Boxed(event)));
        };
        let (mut generation, mut last_capture, mut waits) = (0u64, 0.0f64, false);
        let (mut key_frame_wanted, mut key_frames) = (false, Vec::new());
        push(&mut events, 0.0, Event::Capture);
        push(&mut events, 1.0, Event::Second);
        for (index, viewer) in viewers.iter().enumerate() {
            if let Some((from, until)) = viewer.outage {
                push(&mut events, from, Event::Cut { viewer: index });
                // A new connection needs some round trips.
                push(&mut events, until + 0.3, Event::Moves { viewer: index });
            }
        }
        let mut allowed = Vec::new();
        while let Some((Reverse(micros), _, Boxed(event))) = events.pop() {
            let now = micros as f64 / 1e6;
            if now > SECONDS {
                break;
            }
            let event = match event {
                Event::On { viewer, connection, event } if viewers[viewer].connection == connection => *event,
                Event::On { .. } => Event::Look,
                event => event,
            };
            let interval = Duration::from_secs_f64(1.0 / qos.fps() as f64);
            match event {
                Event::Capture => {
                    last_capture = now;
                    let is_due = key_frames.last().map_or(true, |last| now >= last + 1.0);
                    let is_key = generation == 0 || key_frame_wanted && is_due;
                    push(&mut events, now + ENCODING.as_secs_f64(), Event::Encoded { captured: now, is_key });
                }
                Event::Encoded { captured, is_key } => {
                    generation += 1;
                    waits = true;
                    if is_key {
                        key_frame_wanted = false;
                        key_frames.push(now);
                    }
                    for viewer in viewers.iter_mut().filter(|viewer| viewer.watches(now) && now < viewer.rests) {
                        viewer.lets_capture_go_on = false;
                        let overtakes = matches!(viewer.slot, Some(Slot::Frame { .. }));
                        viewer.needs_key_frame = !is_key && (viewer.needs_key_frame || overtakes);
                        viewer.slot = Some(if viewer.needs_key_frame { Slot::Lost } else { Slot::Frame { captured, generation, is_key } });
                    }
                }
                Event::Arrives { viewer: index, display, captured, generation } => {
                    let viewer = &mut viewers[index];
                    let takes = viewer.decoded.max(now);
                    let work = (viewer.work)(takes);
                    let taken_by_window = (takes + work.decoding_ms / 1000.0).max(viewer.drawn);
                    viewer.decoded = (taken_by_window / SCREEN).ceil() * SCREEN;
                    viewer.drawn = viewer.decoded + work.drawing_ms / 1000.0;
                    viewer.shown.push((viewer.drawn, captured));
                    let is_taken = takes == now;
                    if !is_taken {
                        viewer.waiting.push_back(generation);
                    }
                    let taken = viewer.waiting.front().map_or(generation, |oldest| oldest - 1);
                    let on = |event| Event::On { viewer: index, connection: viewer.connection, event: Box::new(event) };
                    push(&mut events, now + ROUND_TRIP / 2.0, on(Event::Receipt { viewer: index, display, generation, taken }));
                    if !is_taken {
                        push(&mut events, takes, Event::Takes { viewer: index, display, generation });
                    }
                }
                Event::Takes { viewer: index, display, generation } => {
                    viewers[index].waiting.pop_front();
                    let told = Event::Receipt { viewer: index, display, generation: 0, taken: generation };
                    push(&mut events, now + ROUND_TRIP / 2.0, Event::On { viewer: index, connection: viewers[index].connection, event: Box::new(told) });
                }
                Event::Receipt { viewer, .. } if !viewers[viewer].watches(now) => {}
                Event::Receipt { viewer, display, generation, taken } => {
                    let Viewer { pacer, .. } = &mut viewers[viewer];
                    if generation != 0 {
                        assert!(pacer.receipt(display, generation, at(now)));
                    }
                    pacer.taken(display, taken, taken == generation, at(now));
                }
                Event::Answer { viewer, number } => assert!(viewers[viewer].pacer.answer(number, at(now))),
                Event::Second => {
                    for viewer in viewers.iter_mut() {
                        if now > viewer.leaves {
                            qos.on_connection_close(viewer.id);
                        }
                        if !viewer.watches(now) {
                            continue;
                        }
                        if viewer.line.is_some() {
                            continue;
                        }
                        qos.user_line_load(viewer.id, viewer.pacer.load(interval, at(now)));
                        qos.user_network_delay(viewer.id, (ROUND_TRIP * 1000.0) as u32);
                    }
                    for (index, viewer) in viewers.iter_mut().enumerate() {
                        let Viewer { id, line: Some(line), connection, .. } = viewer else { continue };
                        if let Some(sent) = line.probe {
                            let elapsed = now - sent;
                            qos.user_delay_response_elapsed(*id, (elapsed * 1000.0) as u128);
                            qos.user_silent(*id, elapsed >= 3.0);
                            continue;
                        }
                        line.probe = Some(now);
                        let answered = line.carries(MESSAGE, now) + ROUND_TRIP;
                        let probed = Box::new(Event::Probed { viewer: index, sent: now });
                        push(&mut events, answered, Event::On { viewer: index, connection: *connection, event: probed });
                    }
                    push(&mut events, now + 1.0, Event::Second);
                }
                Event::Confirmed { viewer } => {
                    let line = viewers[viewer].line.as_mut().unwrap();
                    line.pieces.pop_front();
                    line.paste.learn(line.unconfirmed(), line.at(now));
                }
                Event::Probed { viewer, sent } => {
                    let Viewer { id, pacer, line, .. } = &mut viewers[viewer];
                    let line = line.as_mut().unwrap();
                    qos.user_line_load(*id, pacer.load(interval, at(now)));
                    // As `Connection` does.
                    let was_overtaken = std::mem::take(&mut line.was_overtaken);
                    line.probe = None;
                    qos.user_silent(*id, false);
                    match pacer.last_other_data(at(now)).map_or(true, |last| last < at(sent)) {
                        true => qos.user_network_delay(*id, ((now - sent) * 1000.0) as u32),
                        false => qos.user_delay_beside_other_data(*id, beside(pacer, at(now)), was_overtaken),
                    }
                }
                Event::Cut { viewer } => {
                    viewers[viewer].connection += 1;
                    viewers[viewer].line.as_mut().unwrap().is_free = f64::MAX / 1e9;
                }
                Event::Moves { viewer: index } => {
                    let viewer = &mut viewers[index];
                    viewer.connection += 1;
                    viewer.pacer.begin_anew();
                    viewer.waiting.clear();
                    viewer.needs_key_frame = true;
                    viewer.slot = Some(Slot::Lost);
                    viewer.lets_capture_go_on = true;
                    qos.user_moved(viewer.id);
                    let line = viewer.line.as_mut().unwrap();
                    line.is_free = now;
                    // A probe goes at once.
                    line.probe = Some(now);
                    let answered = line.carries(MESSAGE, now) + ROUND_TRIP;
                    let probed = Box::new(Event::Probed { viewer: index, sent: now });
                    push(&mut events, answered, Event::On { viewer: index, connection: viewer.connection, event: probed });
                    // The paste is kept, and goes once more.
                    for piece in line.pieces.clone() {
                        viewer.pacer.sends_other_data(piece, at(now));
                        let confirmed = line.carries(piece, now) + ROUND_TRIP;
                        let event = Box::new(Event::Confirmed { viewer: index });
                        push(&mut events, confirmed, Event::On { viewer: index, connection: viewer.connection, event });
                    }
                }
                Event::On { .. } | Event::Look => {}
            }
            allowed.push((now, qos.fps()));
            for (index, viewer) in viewers.iter_mut().enumerate().filter(|_| now >= VIDEO_FROM) {
                let Some(line) = viewer.line.as_mut() else { continue };
                while line.unconfirmed() <= line.paste.limit(true, line.at(now)) {
                    let piece = line.paste.piece() + 20;
                    viewer.pacer.sends_other_data(piece, at(now));
                    line.sent += piece as u64;
                    line.paste.sends(piece, line.sent, line.at(now));
                    line.pieces.push_back(piece);
                    line.pasted += piece;
                    let confirmed = line.carries(piece, now) + ROUND_TRIP;
                    let event = Box::new(Event::Confirmed { viewer: index });
                    push(&mut events, confirmed, Event::On { viewer: index, connection: viewer.connection, event });
                }
            }

            for viewer in viewers.iter().filter(|viewer| viewer.watches(now)) {
                let rate = viewer.pacer.decoder_rate(at(now)).map_or(u32::MAX, |rate| rate.max(1.0) as u32);
                qos.user_decoder_rate(viewer.id, rate);
            }
            let interval = Duration::from_secs_f64(1.0 / qos.fps() as f64);
            let mut look: Option<Instant> = None;
            for (index, viewer) in viewers.iter_mut().enumerate().filter(|(_, viewer)| viewer.watches(now)) {
                let display = (viewer.display)(now);
                let opening = viewer.pacer.opening(display, interval, at(now));
                match opening {
                    Opening::Now => viewer.pacer.lets_go(display, at(now)),
                    _ => viewer.pacer.holds_back(display, interval, at(now)),
                }
                match opening {
                    Opening::Now => match viewer.slot.take() {
                        Some(Slot::Frame { captured, generation, is_key }) => {
                            let bytes = match is_key {
                                true => KEY_FRAME,
                                false if viewer.line.is_some() => 12_000,
                                false => 20_000,
                            };
                            let question = viewer.pacer.send(display, generation, bytes, at(now));
                            viewer.pacer.written();
                            let leaves = viewer.line.as_mut().map_or(now, |line| {
                                line.sent += bytes as u64;
                                line.carries(bytes, now)
                            });
                            let on = |event| Event::On { viewer: index, connection: viewer.connection, event: Box::new(event) };
                            if let Some(number) = question {
                                push(&mut events, leaves + ROUND_TRIP, on(Event::Answer { viewer: index, number }));
                            }
                            push(&mut events, leaves + ROUND_TRIP / 2.0, on(Event::Arrives { viewer: index, display, captured, generation }));
                            // Whether the next one may follow at once.
                            viewer.lets_capture_go_on = viewer.pacer.opening(display, interval, at(now)) == Opening::Now;
                        }
                        Some(Slot::Lost) => {
                            key_frame_wanted = true;
                            if let Some(line) = viewer.line.as_mut() {
                                line.was_overtaken = true;
                            }
                        }
                        None => viewer.lets_capture_go_on = true,
                    },
                    Opening::At(time) => look = Some(look.map_or(time, |look| look.min(time))),
                    Opening::Later => {}
                }
            }
            // The capture waits for the slower one, but not for long.
            let patience = last_capture + interval.as_secs_f64() * 1.5;
            let who_goes_on: Vec<_> = viewers.iter().filter(|viewer| viewer.watches(now) && now < viewer.rests).map(|viewer| viewer.lets_capture_go_on).collect();
            let (some, all) = (who_goes_on.contains(&true), !who_goes_on.contains(&false));
            if waits && some && !all && now < patience {
                look = Some(look.map_or(at(patience), |look| look.min(at(patience))));
            } else if waits && (some || now > last_capture + PATIENCE.as_secs_f64()) {
                waits = false;
                push(&mut events, now.max(last_capture + interval.as_secs_f64()).max(last_capture + pause(last_capture)), Event::Capture);
            }
            if let Some(time) = look {
                push(&mut events, time.saturating_duration_since(epoch).as_secs_f64() + 1e-6, Event::Look);
            }
        }
        (key_frames, allowed)
    }

    /// One of them pastes a large file, and its line cannot carry all pictures beside it. Each picture that is made before the last
    /// one could go to it costs both a key frame.
    #[test]
    fn a_paste_of_one_viewer_costs_the_other_no_key_frame_each_second() {
        let mut lines = Vec::new();
        // At least so many pictures a second for both, at most so many key frames in the 25 seconds, and so much of the line for the
        // paste. On a line of 2 Mbit/s a key frame takes two seconds beside it, and in that time the next picture is overtaken.
        for (mbits, least, most_key_frames, least_of_paste) in [(2.0, 5.0, 9, 0.45), (4.0, 10.0, 6, 0.6), (10.0, 25.0, 6, 0.6), (50.0, 27.0, 6, 0.6)] {
            let mut viewers = [Viewer::decoding(1, 5.0, 5.0), Viewer::decoding(2, 5.0, 5.0).pasting(mbits)];
            let key_frames = simulate(&mut viewers);
            let settled = VIDEO_FROM + 5.0;
            let late = key_frames.iter().filter(|time| **time > settled).count();
            let [other, pasting] = [0, 1].map(|index| viewers[index].measured(settled));
            let pasted = viewers[1].line.as_ref().unwrap().pasted as f64 * 8e-6 / (SECONDS - VIDEO_FROM);
            let line = format!("{mbits} Mbit/s: the one that pastes {:.0} ms old, {:.1}/s, the other {:.0} ms old, {:.1}/s; {late} key frames in {} s; the paste gets {pasted:.1} Mbit/s",
                pasting.0, pasting.1, other.0, other.1, SECONDS - settled);
            lines.push((late <= most_key_frames && pasting.1 >= least && other.1 >= least && other.0 < 450.0 && pasted > mbits * least_of_paste, line));
        }
        let text = lines.iter().map(|(_, line)| line.as_str()).collect::<Vec<_>>().join("\n");
        println!("{text}");
        assert!(lines.iter().all(|(good, _)| *good), "\n{text}");
    }

    /// Nothing but typing, then nothing, and then a video. In the middle of the paste the network of its viewer is gone for five
    /// seconds. Neither the few pictures nor the outage say anything about how many can go.
    #[test]
    fn an_outage_or_a_still_screen_beside_a_paste_does_not_slow_the_other_viewer_down() {
        let pause = |now: f64| match now {
            t if t < 15.0 => 0.2,
            t if t < 18.0 => 18.0 - t,
            _ => 0.0,
        };
        let mut lines = Vec::new();
        // On a line of 4 Mbit/s 10 to 12 a second can go. After the outage it takes 0.3 seconds until there is another connection, up
        // to one until a key frame may be made, one and a half until that has arrived beside the paste, and one to count them. If one
        // step was more than a quarter, the key frame brought both viewers down to 3 a second, and it took nine seconds.
        for (mbits, outage, least, fewest) in
            [(4.0, None, 10, 7), (4.0, Some((14.0, 19.0)), 10, 7), (4.0, Some((22.0, 27.0)), 10, 7), (20.0, Some((22.0, 27.0)), 20, 15)]
        {
            let mut viewers = [Viewer::decoding(1, 5.0, 5.0), Viewer::decoding(2, 5.0, 5.0).pasting(mbits)];
            viewers[1].outage = outage;
            let (key_frames, allowed) = simulate_content(&mut viewers, pause);
            // While it is silent, others do not wait for it, but the host needs three seconds to know that.
            let is_known = |now: f64| outage.map_or(true, |(from, until)| now < from || now > until + 1.5);
            let lowest = allowed.iter().filter(|(time, _)| *time > VIDEO_FROM + 1.0 && is_known(*time)).map(|(_, fps)| *fps).min().unwrap();
            let end = outage.map_or(VIDEO_FROM + 8.0, |(_, until)| until).max(18.0);
            let back = viewers.iter().map(|viewer| viewer.has_rate_after(end, least)).fold(0.0, f64::max);
            let late = key_frames.iter().filter(|time| **time > end + 3.0).count();
            lines.push((lowest >= fewest && back < 6.0 && late <= 5, format!(
                "{mbits} Mbit/s, outage {outage:?}: never fewer than {lowest} allowed, both have {least} in a second after {back:.1} s, {late} key frames in the {:.0} s after that", SECONDS - end - 3.0)));
        }
        let text = lines.iter().map(|(_, line)| line.as_str()).collect::<Vec<_>>().join("\n");
        println!("{text}");
        assert!(lines.iter().all(|(good, _)| *good), "\n{text}");
    }

    /// The slow one has done well on the still desktop, and then a video plays that it cannot follow.
    #[test]
    fn a_viewer_that_becomes_slow_neither_falls_behind_nor_restarts_the_video_of_the_other() {
        let mut lines = Vec::new();
        for slow_ms in [40.0, 80.0, 150.0, 400.0] {
            let mut viewers = [Viewer::decoding(1, 5.0, 5.0), Viewer::decoding(2, 30.0, slow_ms)];
            let key_frames = simulate(&mut viewers);
            let settled = VIDEO_FROM + 5.0;
            let late = key_frames.iter().filter(|time| **time > settled).count();
            let [fast, slow] = [0, 1].map(|index| viewers[index].measured(settled));
            let could = 1.0 / ((slow_ms / 1000.0 / SCREEN).ceil() * SCREEN);
            let line = format!(
                "{slow_ms} ms: slow {:.0} ms old, {:.1} of {could:.1}/s, fast {:.0} ms old, {:.1}/s; {late} key frames",
                slow.0, slow.1, fast.0, fast.1
            );
            // As old as the way, one interval and three times what its decoder needs. All get the rate of the slowest.
            let interval = 1.2 * slow_ms.max(1000.0 / WANTED as f64);
            let least = 0.85 * could.min(27.0);
            let good = slow.0 < 150.0 + 3.0 * slow_ms && slow.1 > least && late <= 1
                && fast.0 < 150.0 + interval && fast.1 > least;
            lines.push((good, line));
        }
        let text = lines.iter().map(|(_, line)| line.as_str()).collect::<Vec<_>>().join("\n");
        assert!(lines.iter().all(|(good, _)| *good), "\n{text}");
        println!("{text}");
    }
    /// From `VIDEO_FROM` on something holds the slow viewer up. Then everybody has 27 frames a second again, and how soon?
    #[test]
    fn everybody_has_the_whole_rate_again_when_nothing_holds_a_viewer_up() {
        let video = |ms: f64| move |_: f64| Work { decoding_ms: ms, drawing_ms: 5.0 };
        // The frame that is decoded when the pause begins ends with it.
        let pause = |seconds: f64| {
            move |now: f64| {
                let held_up = if (VIDEO_FROM..VIDEO_FROM + seconds).contains(&now) { VIDEO_FROM + seconds - now } else { 0.0 };
                Work { decoding_ms: 10.0 + held_up * 1000.0, drawing_ms: 5.0 }
            }
        };
        let slow_until = |end: f64| move |now: f64| Work { decoding_ms: if now < end { 100.0 } else { 10.0 }, drawing_ms: 5.0 };
        let mut scenes = Vec::new();
        for seconds in [0.3, 1.0, 2.0, 4.0] {
            scenes.push((format!("a pause of {seconds} s"), Viewer::new(2, pause(seconds)), VIDEO_FROM + seconds, 3.0));
        }
        scenes.push(("the first frame takes 300 ms".into(), Viewer::new(2, |now| Work { decoding_ms: if now < 0.1 { 300.0 } else { 10.0 }, drawing_ms: 5.0 }), VIDEO_FROM, 1.5));
        scenes.push(("the computer has time again".into(), Viewer::new(2, slow_until(VIDEO_FROM + 5.0)), VIDEO_FROM + 5.0, 3.0));
        // The large display is not watched any more.
        let mut changes = Viewer::new(2, slow_until(VIDEO_FROM + 5.0));
        changes.display = Box::new(|now| usize::from(now >= VIDEO_FROM + 5.0));
        scenes.push(("another display".into(), changes, VIDEO_FROM + 5.0, 3.0));
        let mut rests = Viewer::new(2, video(200.0));
        rests.rests = VIDEO_FROM + 5.0;
        scenes.push(("another display, on which nothing moves".into(), rests, VIDEO_FROM + 5.0, 4.0));
        let mut leaves = Viewer::new(2, video(100.0));
        leaves.leaves = VIDEO_FROM + 5.0;
        let mut joins = Viewer::new(2, |now| Work { decoding_ms: if now < VIDEO_FROM + 5.1 { 300.0 } else { 10.0 }, drawing_ms: 5.0 });
        joins.joins = VIDEO_FROM + 5.0;
        scenes.push(("somebody joins".into(), joins, VIDEO_FROM + 5.0, 3.0));
        scenes.push(("the slow viewer leaves".into(), leaves, VIDEO_FROM + 5.0, 2.5));
        let mut lines = Vec::new();
        for (scene, slow, from, most) in scenes {
            let mut viewers = [Viewer::decoding(1, 5.0, 5.0), slow];
            simulate(&mut viewers);
            let took = viewers[0].has_rate_after(from, 27);
            lines.push((took < most, format!("{scene}: 27 a second after {took:.1} s")));
        }
        let text = lines.iter().map(|(_, line)| line.as_str()).collect::<Vec<_>>().join("\n");
        assert!(lines.iter().all(|(good, _)| *good), "\n{text}");
        println!("{text}");
    }

    /// Its window is slower than its decoder, as on a computer without a graphics card. The host can see only from the outside
    /// how fast it is.
    #[test]
    fn a_window_that_draws_slowly_shows_fresh_pictures_at_its_own_rate() {
        let mut lines = Vec::new();
        for (decoding_ms, drawing_ms) in [(2.0, 2.0), (3.0, 14.0), (10.0, 14.0), (3.0, 20.0), (15.0, 30.0), (2.0, 50.0), (2.0, 120.0), (2.0, 300.0)] {
            let mut viewers = [Viewer::new(1, move |_| Work { decoding_ms, drawing_ms })];
            simulate(&mut viewers);
            let (oldest, rate) = viewers[0].measured(VIDEO_FROM + 5.0);
            let could = (1.0 / ((drawing_ms / 1000.0 / SCREEN).ceil() * SCREEN)).min(WANTED as f64);
            let good = rate > if could < 29.0 { 0.8 * could } else { 28.0 } && oldest < 100.0 + 3.7 * drawing_ms;
            lines.push((good, format!("{decoding_ms} and {drawing_ms} ms: {rate:.1} of {could:.1} a second, {oldest:.0} ms old at most")));
        }
        // On a busy computer one picture takes much longer than the next.
        for (least_ms, most_ms, least_rate) in [(5.0, 30.0, 28.5), (10.0, 45.0, 24.0), (10.0, 60.0, 19.0), (50.0, 150.0, 8.0)] {
            let mut viewers = [Viewer::new(1, move |now| {
                let random = (now * 12_989.8).sin() * 43_758.5;
                Work { decoding_ms: 3.0, drawing_ms: least_ms + (most_ms - least_ms) * (random - random.floor()) }
            })];
            simulate(&mut viewers);
            let (oldest, rate) = viewers[0].measured(VIDEO_FROM + 5.0);
            let good = rate > least_rate && oldest < 100.0 + 3.5 * most_ms;
            lines.push((good, format!("between {least_ms} and {most_ms} ms: {rate:.1} a second, {oldest:.0} ms old at most")));
        }
        let text = lines.iter().map(|(_, line)| line.as_str()).collect::<Vec<_>>().join("\n");
        assert!(lines.iter().all(|(good, _)| *good), "\n{text}");
        println!("{text}");
    }
}
