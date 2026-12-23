//! Log records can carry text that the other computer chose. Whatever that text is, one record is one
//! line of bounded length.

#[cfg(any(test, not(debug_assertions)))]
use flexi_logger::filter::{LogLineFilter, LogLineWriter};
use std::fmt::{self, Display, Write};
#[cfg(any(test, not(debug_assertions)))]
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

/// The longest message of one record. flexi_logger keeps a buffer for the longest record of every
/// thread, and the rotation of the log files bounds the directory only if one record is small.
#[cfg(any(test, not(debug_assertions)))]
const MAX_RECORD_BYTES: usize = 16 * 1024;
/// Enough to recognise a name, a path or a reason.
const MAX_FIELD_BYTES: usize = 256;
const CUT: &str = "... (cut)";

/// Shows a value that the other computer chose as one field of a log record.
///
/// Do not log a protobuf message with `{:?}`. That also prints every field this version does not
/// know, byte by byte, and builds the whole text in memory before the logger can cut it.
pub fn log_field(value: impl Display) -> impl Display {
    OneLine {
        value,
        max_bytes: MAX_FIELD_BYTES,
    }
}

/// The record format of the log files.
#[cfg(any(test, not(debug_assertions)))]
pub(crate) fn format_record(
    out: &mut dyn std::io::Write,
    now: &mut flexi_logger::DeferredNow,
    record: &log::Record,
) -> std::io::Result<()> {
    let message = OneLine {
        value: record.args(),
        max_bytes: MAX_RECORD_BYTES,
    };
    flexi_logger::opt_format(
        out,
        now,
        &log::Record::builder()
            .level(record.level())
            .target(record.target())
            .file(record.file())
            .line(record.line())
            .args(format_args!("{message}"))
            .build(),
    )?;
    Ok(())
}

/// So many lines of one place in the source are written in a minute, and the others are counted.
///
/// A stranger who can cause a line can cause millions, on the network or at a pipe of this computer. The log files have a
/// limited size together, so a flood would wipe out what they say about the time before it. The text does not count,
/// because he can change a part of it each time.
#[cfg(any(test, not(debug_assertions)))]
const MOST_LINES: u32 = 60;
#[cfg(any(test, not(debug_assertions)))]
const MINUTE: Duration = Duration::from_secs(60);

#[cfg(any(test, not(debug_assertions)))]
type Place = (Option<&'static str>, Option<u32>);

#[cfg(any(test, not(debug_assertions)))]
#[derive(Default)]
struct Counts {
    /// The begin of the minute, and the lines since then.
    places: HashMap<Place, (Instant, u32)>,
    is_leaving_out: bool,
}

#[cfg(any(test, not(debug_assertions)))]
impl Counts {
    /// Counts a line and returns how many there are in this minute.
    fn add(&mut self, place: Place, now: Instant) -> u32 {
        let (begin, lines) = self.places.entry(place).or_insert((now, 0));
        if now.duration_since(*begin) >= MINUTE {
            (*begin, *lines) = (now, 0);
        }
        *lines = lines.saturating_add(1);
        self.is_leaving_out |= *lines > MOST_LINES;
        *lines
    }

    /// The places whose minute is over, with the number of lines that were left out there.
    fn take_left_out(&mut self, now: Instant) -> Vec<(Place, u32)> {
        if !self.is_leaving_out {
            return Vec::new();
        }
        self.is_leaving_out = false;
        let mut ended = Vec::new();
        for (place, (begin, lines)) in &mut self.places {
            if *lines <= MOST_LINES {
                continue;
            }
            if now.duration_since(*begin) >= MINUTE {
                ended.push((*place, *lines - MOST_LINES));
                *lines = 0;
            } else {
                self.is_leaving_out = true;
            }
        }
        ended
    }
}

#[cfg(any(test, not(debug_assertions)))]
#[derive(Default)]
pub(crate) struct FloodFilter(Mutex<Counts>);

#[cfg(any(test, not(debug_assertions)))]
impl LogLineFilter for FloodFilter {
    fn write(
        &self,
        now: &mut flexi_logger::DeferredNow,
        record: &log::Record,
        writer: &dyn LogLineWriter,
    ) -> std::io::Result<()> {
        let place = (record.file_static(), record.line());
        let (left_out, lines) = {
            let mut counts = self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            let now = Instant::now();
            (counts.take_left_out(now), counts.add(place, now))
        };
        let mut say = |(file, line): Place, text: fmt::Arguments| {
            writer.write(
                now,
                &log::Record::builder()
                    .level(log::Level::Warn)
                    .file_static(file)
                    .line(line)
                    .args(text)
                    .build(),
            )
        };
        for (place, number) in left_out {
            say(place, format_args!("{number} more lines from here were left out"))?;
        }
        if lines > MOST_LINES {
            return Ok(());
        }
        if lines == MOST_LINES {
            say(place, format_args!("After the next one, lines from here are only counted for up to a minute"))?;
        }
        writer.write(now, record)
    }
}

struct OneLine<T> {
    value: T,
    max_bytes: usize,
}

impl<T: Display> Display for OneLine<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut line = LineWriter {
            out: f,
            left: self.max_bytes,
            is_cut: false,
        };
        let result = write!(line, "{}", self.value);
        if line.is_cut {
            return f.write_str(CUT);
        }
        result
    }
}

struct LineWriter<'a> {
    out: &'a mut dyn Write,
    left: usize,
    is_cut: bool,
}

impl Write for LineWriter<'_> {
    /// Fails at the limit, so that formatting stops there instead of running to its end.
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let mut plain_from = 0;
        for (at, c) in text.char_indices() {
            let is_escaped = could_forge_a_line(c);
            let width = if is_escaped {
                c.escape_default().len()
            } else {
                c.len_utf8()
            };
            if width > self.left {
                self.out.write_str(&text[plain_from..at])?;
                self.left = 0;
                self.is_cut = true;
                return Err(fmt::Error);
            }
            self.left -= width;
            if is_escaped {
                self.out.write_str(&text[plain_from..at])?;
                write!(self.out, "{}", c.escape_default())?;
                plain_from = at + c.len_utf8();
            }
        }
        self.out.write_str(&text[plain_from..])
    }
}

/// Characters that end a line, control a terminal, or change the order in which a line is shown.
fn could_forge_a_line(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn recorded(message: fmt::Arguments<'_>) -> String {
        let mut out = Vec::new();
        format_record(
            &mut out,
            &mut flexi_logger::DeferredNow::new(),
            &log::Record::builder()
                .level(log::Level::Info)
                .file(Some("src/peer.rs"))
                .line(Some(371))
                .args(message)
                .build(),
        )
        .unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn a_flood_does_not_wipe_out_the_lines_before_it() {
        let mut counts = Counts::default();
        let begin = Instant::now();
        let (flood, other) = ((Some("src/ipc.rs"), Some(1)), (Some("src/ipc.rs"), Some(2)));
        for number in 1..=1_000_000 {
            assert_eq!(counts.add(flood, begin), number);
        }
        // Another place is not concerned.
        assert_eq!(counts.add(other, begin), 1);
        assert_eq!(counts.take_left_out(begin + MINUTE / 2), []);
        assert_eq!(counts.take_left_out(begin + MINUTE), [(flood, 999_940)]);
        assert_eq!(counts.take_left_out(begin + MINUTE * 2), []);
        assert_eq!(counts.add(flood, begin + MINUTE * 2), 1);
    }

    #[test]
    fn a_flood_is_counted_in_the_log() {
        #[derive(Default)]
        struct Written(std::cell::RefCell<Vec<String>>);
        impl LogLineWriter for Written {
            fn write(&self, _: &mut flexi_logger::DeferredNow, record: &log::Record) -> std::io::Result<()> {
                self.0.borrow_mut().push(record.args().to_string());
                Ok(())
            }
        }
        let (filter, written) = (FloodFilter::default(), Written::default());
        let log = |line, text: fmt::Arguments| {
            let record = log::Record::builder().file_static(Some("src/ipc.rs")).line(Some(line)).args(text).build();
            filter.write(&mut flexi_logger::DeferredNow::new(), &record, &written).unwrap();
        };
        for pid in 0..1000 {
            log(1, format_args!("Rejected {pid}"));
        }
        assert_eq!(written.0.borrow().len() as u32, MOST_LINES + 1);
        assert_eq!(written.0.borrow().last().unwrap(), "Rejected 59");
        log(2, format_args!("a login"));
        assert_eq!(written.0.borrow().last().unwrap(), "a login");
        // As if the minute were over.
        for (begin, _) in filter.0.lock().unwrap().places.values_mut() {
            *begin -= MINUTE;
        }
        log(2, format_args!("another login"));
        let written = written.0.borrow();
        assert_eq!(written[written.len() - 2..], ["940 more lines from here were left out", "another login"]);
    }

    #[test]
    fn a_peer_cannot_start_a_line_of_its_own() {
        let forged = "bye\r\n[2026-01-01 00:00:00] INFO \u{1b}[2K\u{202e}\u{2028}x";
        for line in [
            recorded(format_args!("{forged}")),
            log_field(forged).to_string(),
        ] {
            assert!(!line.chars().any(could_forge_a_line), "{}", line);
            assert!(line.ends_with(r"bye\r\n[2026-01-01 00:00:00] INFO \u{1b}[2K\u{202e}\u{2028}x"));
        }
        let record = recorded(format_args!(
            "ordinary text, \u{5e9}\u{5dc}\u{5d5}\u{5dd} \"C:\\x\""
        ));
        assert!(
            record.ends_with(
                " INFO [src/peer.rs:371] ordinary text, \u{5e9}\u{5dc}\u{5d5}\u{5dd} \"C:\\x\""
            ),
            "{}",
            record
        );
    }

    #[test]
    fn long_text_is_cut_at_a_character() {
        for (text, limit) in [
            ("x".repeat(1 << 20), MAX_RECORD_BYTES),
            ("\u{20ac}".repeat(1 << 18), MAX_RECORD_BYTES),
            ("\n".repeat(1 << 20), MAX_RECORD_BYTES),
        ] {
            let record = recorded(format_args!("{text}"));
            let header = record.find("] ").unwrap();
            assert!(record.ends_with(CUT), "{}", &record[record.len() - 32..]);
            assert!(
                record.len() <= header + 64 + limit + CUT.len(),
                "{}",
                record.len()
            );
            let field = log_field(&text).to_string();
            assert!(field.ends_with(CUT) && field.len() <= MAX_FIELD_BYTES + CUT.len());
        }
        let exact = "x".repeat(MAX_FIELD_BYTES);
        assert_eq!(log_field(&exact).to_string(), exact);
    }

    #[test]
    fn formatting_stops_at_the_limit() {
        struct Endless<'a>(&'a Cell<usize>);
        impl Display for Endless<'_> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                loop {
                    self.0.set(self.0.get() + 1);
                    f.write_str("0123456789")?;
                }
            }
        }
        let writes = Cell::new(0);
        assert!(recorded(format_args!("{}", Endless(&writes))).ends_with(CUT));
        assert!(writes.get() <= MAX_RECORD_BYTES / 10 + 1);
    }
}
