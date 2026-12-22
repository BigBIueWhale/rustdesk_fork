//! Log records can carry text that the other computer chose. Whatever that text is, one record is one
//! line of bounded length.

use std::fmt::{self, Display, Write};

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
