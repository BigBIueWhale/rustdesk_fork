use hbb_common::regex;
use std::{io, process::Output};

pub(super) fn connected_output_pattern(name: &str) -> String {
    format!(
        r"(?m)^{}[ \t]+connected.+?(?P<width>\d+)x(?P<height>\d+)\+(?P<x>\d+)\+(?P<y>\d+)(?:[ \t]+(?P<rotation>normal|left|inverted|right)\b)?.*?\n",
        regex::escape(name)
    )
}

pub(super) fn rotation_swaps_axes(output: &regex::Captures<'_>) -> bool {
    matches!(output.name("rotation").map(|r| r.as_str()), Some("left" | "right"))
}

pub(super) fn admit_output(output: Output) -> io::Result<String> {
    if !output.status.success() {
        return Err(io::Error::new(
            io::ErrorKind::Other,
            format!("xrandr query failed: {}", output.status),
        ));
    }
    let text = String::from_utf8(output.stdout)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let mut normalized = String::with_capacity(text.len());
    let mut previous_was_space = false;
    for c in text.chars() {
        if c == ' ' {
            if !previous_was_space {
                normalized.push(c);
            }
            previous_was_space = true;
        } else {
            normalized.push(c);
            previous_was_space = false;
        }
    }
    Ok(normalized)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    const TWO_MONITORS: &str = "\
Screen 0: minimum 320 x 200, current 4480 x 1440, maximum 16384 x 16384
eDP-1 connected primary 1920x1080+0+0 (normal left inverted right x axis y axis) 344mm x 193mm
   1920x1080     60.01*+
   1280x720      60.00
DP-1 connected 2560x1440+1920+0 (normal left inverted right x axis y axis) 597mm x 336mm
   2560x1440     59.95*+
";

    fn admit(script: &str) -> io::Result<String> {
        admit_output(Command::new("/bin/sh").args(["-c", script]).output().unwrap())
    }

    fn matches(name: &str, line: &str) -> bool {
        regex::Regex::new(&connected_output_pattern(name)).unwrap().is_match(line)
    }

    #[test]
    fn only_the_whole_answer_of_a_command_that_succeeded_counts() {
        assert_eq!(admit("echo 'DP-1  connected   1x1+0+0'").unwrap(), "DP-1 connected 1x1+0+0\n");
        assert!(admit("echo 'DP-1 connected 1x1+0+0'; exit 7").is_err());
        assert!(admit("echo 'DP-1 connected 1x1+0+0'; kill -TERM $$").is_err());
        assert_eq!(admit("printf 'DP-1 \\377\\n'").unwrap_err().kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn a_monitor_is_found_by_its_whole_name() {
        let monitor = regex::Regex::new(&connected_output_pattern("DP-1")).unwrap();
        let found = monitor.captures(TWO_MONITORS).unwrap();
        assert_eq!((&found["width"], &found["height"], &found["x"], &found["y"]), ("2560", "1440", "1920", "0"));
        assert!(!matches("P-1", TWO_MONITORS));
        // A name is no pattern.
        assert!(matches("DP.1[2]", "DP.1[2] connected 1920x1080+0+0\n"));
        assert!(!matches("DP.1[2]", "DPx12 connected 1920x1080+0+0\n"));
        assert!(!matches("DP-1", "DP-1\n connected 1920x1080+0+0\n"));
        assert!(!matches("DP-1", "DP-1 disconnected 1920x1080+0+0\n"));
    }
}
