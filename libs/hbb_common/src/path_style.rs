//! Paths built from a directory the user chose and names another computer supplied.
//!
//! A supplied name is one component or it is nothing. It is adapted to the system that will create
//! it, and joined to the chosen directory only here. A general path join is unsafe for this, because
//! an absolute component discards everything before it.

use crate::message_proto::FileEntry;
use std::collections::{HashMap, HashSet};
use thiserror::Error;

const MAX_WINDOWS_NAME_UTF16: usize = 255;
/// `NAME_MAX` on Linux. Apple defines the same constant but documents that HFS and APFS may support
/// longer names, so on every other system the file system is left to report its own limit. Both ends
/// of a transfer from Linux are covered: a name it stores always fits.
const MAX_UNIX_NAME_BYTES: usize = if cfg!(any(target_os = "linux", target_os = "android")) {
    255
} else {
    usize::MAX
};
const MAX_REPORTED_CHARS: usize = 200;
/// A longer end of a name is not treated as its extension when the name has to be shortened.
const MAX_EXTENSION_BYTES: usize = 16;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PathStyle {
    Unix,
    Windows,
}

#[derive(Debug, Error, Eq, PartialEq)]
pub enum PathError {
    #[error("\"{0}\" does not name a file inside the transferred item")]
    Name(String),
    #[error("the transferred item has no name")]
    Unnamed,
    #[error("no destination directory is open")]
    NoDirectory,
    #[error("the other computer listed a directory outside the transferred one")]
    Outside,
}

/// Escaped, because a supplied name can contain text that rearranges the message around it.
fn reported(name: &str) -> String {
    name.chars()
        .take(MAX_REPORTED_CHARS)
        .flat_map(char::escape_debug)
        .collect()
}

impl PathStyle {
    pub const LOCAL: Self = if cfg!(windows) {
        Self::Windows
    } else {
        Self::Unix
    };

    pub fn new(is_windows: bool) -> Self {
        if is_windows {
            Self::Windows
        } else {
            Self::Unix
        }
    }

    fn separators(self) -> &'static [char] {
        match self {
            Self::Unix => &['/'],
            Self::Windows => &['\\', '/'],
        }
    }

    fn components(self, path: &str) -> impl Iterator<Item = &str> {
        path.split(self.separators())
            .filter(|component| !component.is_empty())
    }

    fn length(self, name: &str) -> usize {
        match self {
            Self::Unix => name.len(),
            Self::Windows => name.encode_utf16().count(),
        }
    }

    fn max_length(self) -> usize {
        match self {
            Self::Unix => MAX_UNIX_NAME_BYTES,
            Self::Windows => MAX_WINDOWS_NAME_UTF16,
        }
    }

    /// `name` as one ordinary file name on this system: what the system cannot store is replaced.
    /// Only a name that could lead out of its directory is refused.
    pub fn storable_name(self, name: &str) -> Result<String, PathError> {
        if matches!(name, "" | "." | "..") {
            return Err(PathError::Name(reported(name)));
        }
        let is_storable = |c: char| match self {
            _ if c == '\0' || self.separators().contains(&c) => false,
            Self::Unix => true,
            Self::Windows => c >= ' ' && !matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*'),
        };
        let mut stored: String = name
            .chars()
            .map(|c| if is_storable(c) { c } else { '_' })
            .collect();
        if self == Self::Windows && is_device_name(&stored) {
            stored.insert(stored.find('.').unwrap_or(stored.len()), '_');
        }
        Ok(self.shortened(&stored, self.max_length()))
    }

    /// `name` with at most `max` bytes on Unix or UTF-16 units on Windows. Its extension stays.
    pub fn shortened(self, name: &str, max: usize) -> String {
        self.fitted(name, "", max)
    }

    /// `name` with `mark` before its extension, shortened to `max` in the units of this system.
    fn fitted(self, name: &str, mark: &str, max: usize) -> String {
        let (stem, extension) = match name.rfind('.') {
            Some(at) if at > 0 && name.len() - at <= MAX_EXTENSION_BYTES => name.split_at(at),
            _ => (name, ""),
        };
        let room = max.saturating_sub(self.length(mark) + self.length(extension));
        let mut length = 0;
        let mut fitted: String = stem
            .chars()
            .take_while(|c| {
                length += match self {
                    Self::Unix => c.len_utf8(),
                    Self::Windows => c.len_utf16(),
                };
                length <= room
            })
            .collect();
        fitted.push_str(mark);
        fitted.push_str(extension);
        // Windows drops these at the end of a name, and would then store another one.
        if self == Self::Windows && fitted.ends_with(['.', ' ']) {
            fitted.pop();
            fitted.push('_');
        }
        fitted
    }

    fn join<'a>(
        self,
        directory: &str,
        names: impl IntoIterator<Item = &'a str>,
    ) -> Result<String, PathError> {
        if directory.is_empty() {
            return Err(PathError::NoDirectory);
        }
        let mut path = directory.to_owned();
        for name in names {
            let name = self.storable_name(name)?;
            if !path.ends_with(self.separators()) {
                path.push(self.separators()[0]);
            }
            path.push_str(&name);
        }
        Ok(path)
    }
}

/// <https://learn.microsoft.com/windows/win32/fileio/naming-a-file#naming-conventions>
fn is_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
    let stem = stem.to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return true;
    }
    let Some(port) = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
    else {
        return false;
    };
    let mut digits = port.chars();
    matches!(digits.next(), Some('1'..='9' | '¹' | '²' | '³')) && digits.next().is_none()
}

/// Where the item at `source` goes when the user transfers it into `directory`.
pub fn item_destination(
    source: &str,
    from: PathStyle,
    directory: &str,
    to: PathStyle,
) -> Result<String, PathError> {
    let name = from.components(source).last().ok_or(PathError::Unnamed)?;
    to.join(directory, [name])
}

/// Where `nested`, a directory listed inside the transferred item at `source`, goes when the user
/// transfers that item into `directory`.
pub fn nested_destination(
    source: &str,
    nested: &str,
    from: PathStyle,
    directory: &str,
    to: PathStyle,
) -> Result<String, PathError> {
    let mut inner = from.components(nested);
    for outer in from.components(source) {
        if inner.next() != Some(outer) {
            return Err(PathError::Outside);
        }
    }
    let item = item_destination(source, from, directory, to)?;
    to.join(&item, inner)
}

/// The paths, relative to one directory of `to`, under which files listed at `paths` are stored, or
/// `None` if they can stay as they are. Their separators stay.
pub fn storable_paths<'a>(
    paths: impl Iterator<Item = &'a str> + Clone,
    from: PathStyle,
    to: PathStyle,
) -> Result<Option<Vec<String>>, PathError> {
    let mut is_changed = false;
    let mut stored = Vec::new();
    for path in paths.clone() {
        let mut adapted = String::with_capacity(path.len());
        for part in path.split_inclusive(from.separators()) {
            let name = part.trim_end_matches(from.separators());
            adapted.push_str(&to.storable_name(name)?);
            adapted.push_str(&part[name.len()..]);
        }
        if path.is_empty() || path.ends_with(from.separators()) {
            return Err(PathError::Name(reported(path)));
        }
        is_changed |= adapted != path;
        stored.push(adapted);
    }
    if !is_changed {
        return Ok(None);
    }

    // Two names may have become the same one. A name that did not change is never given away.
    let mut taken: HashSet<String> = paths
        .clone()
        .zip(&stored)
        .filter(|(path, stored)| path == stored)
        .map(|(path, _)| path.to_owned())
        .collect();
    let mut copies: HashMap<String, usize> = HashMap::new();
    for (path, stored) in paths.zip(&mut stored) {
        if path == stored || taken.insert(stored.clone()) {
            continue;
        }
        let name_at = stored.rfind(from.separators()).map_or(0, |at| at + 1);
        let (directory, name) = stored.split_at(name_at);
        let copy = copies.entry(stored.clone()).or_insert(1);
        let numbered = loop {
            *copy += 1;
            let name = to.fitted(name, &format!(" ({})", copy), to.max_length());
            let numbered = format!("{}{}", directory, name);
            if taken.insert(numbered.clone()) {
                break numbered;
            }
        };
        *stored = numbered;
    }
    Ok(Some(stored))
}

/// Gives the files listed for a transferred item the names under which `to` can store them.
pub fn adapt_listed_files(
    files: &mut [FileEntry],
    from: PathStyle,
    to: PathStyle,
) -> Result<(), PathError> {
    // A transferred file is listed once, with no name relative to itself.
    if matches!(files, [file] if file.name.is_empty()) {
        return Ok(());
    }
    let adapted = storable_paths(files.iter().map(|file| file.name.as_str()), from, to)?;
    for (file, name) in files.iter_mut().zip(adapted.into_iter().flatten()) {
        file.name = name;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{PathStyle::*, *};

    fn entry(name: &str) -> FileEntry {
        FileEntry {
            name: name.to_owned(),
            ..Default::default()
        }
    }

    #[test]
    fn names_change_only_where_the_system_cannot_store_them() {
        for name in [
            "a:b",
            "a\\b",
            "C:\\x",
            "aux",
            "NUL.txt",
            "ends.",
            "ends ",
            " ",
            "...",
            "-rf",
            "a\nb",
            "\u{202e}txt.exe",
            ".bashrc",
            "<>|?*\"",
            "名前",
        ] {
            assert_eq!(Unix.storable_name(name).as_deref(), Ok(name));
        }
        for name in [
            "report.txt",
            ".gitignore",
            "COM",
            "COM0",
            "COM10",
            "console",
            "nul-device",
            "a b",
            "名前",
            "Lpt",
        ] {
            assert_eq!(Windows.storable_name(name).as_deref(), Ok(name));
        }
        for (name, stored) in [
            ("12:30.log", "12_30.log"),
            ("aux.c", "aux_.c"),
            ("NUL.tar.gz", "NUL_.tar.gz"),
            ("nul .txt", "nul _.txt"),
            ("con", "con_"),
            ("COM¹", "COM¹_"),
            ("CONIN$", "CONIN$_"),
            ("ends.", "ends_"),
            ("ends ", "ends_"),
            ("a\nb\u{1f}", "a_b_"),
            ("<a|b>?*\"", "_a_b____"),
            // None of these means a drive, a stream, a share or a parent directory any more.
            ("C:x", "C_x"),
            ("f.txt:stream", "f.txt_stream"),
            ("C:\\Windows\\x.dll", "C__Windows_x.dll"),
            ("..\\..\\x", ".._.._x"),
            (".. ", ".._"),
            (".. .", ".. _"),
            ("...", ".._"),
        ] {
            assert_eq!(Windows.storable_name(name).as_deref(), Ok(stored));
            assert_eq!(Windows.storable_name(stored).as_deref(), Ok(stored));
        }
        assert_eq!(Unix.storable_name("a\0/b").as_deref(), Ok("a__b"));
        for name in ["", ".", ".."] {
            assert!(Unix.storable_name(name).is_err() && Windows.storable_name(name).is_err());
        }
    }

    #[test]
    fn long_names_keep_their_extension() {
        let long = "名".repeat(200) + ".txt";
        assert_eq!(Windows.storable_name(&long).as_deref(), Ok(long.as_str()));
        if cfg!(any(target_os = "linux", target_os = "android")) {
            let stored = "名".repeat(83) + ".txt";
            assert_eq!(Unix.storable_name(&long), Ok(stored));
        }
        // A character that takes two UTF-16 units is not cut in half.
        let stored = Windows
            .storable_name(&("\u{1f4c4}".repeat(200) + ".a"))
            .unwrap();
        assert_eq!(stored, "\u{1f4c4}".repeat(126) + ".a");
    }

    #[test]
    fn an_item_lands_directly_in_the_chosen_directory() {
        for (source, from, directory, to, expected) in [
            ("/srv/a.txt", Unix, "/home/u/dl", Unix, "/home/u/dl/a.txt"),
            ("/srv/dir/", Unix, "/home/u/dl/", Unix, "/home/u/dl/dir"),
            ("C:\\srv\\a.txt", Windows, "/dl", Unix, "/dl/a.txt"),
            ("C:/srv\\a.txt", Windows, "D:\\dl", Windows, "D:\\dl\\a.txt"),
            ("/srv/a.txt", Unix, "D:\\", Windows, "D:\\a.txt"),
            ("C:\\", Windows, "/dl", Unix, "/dl/C:"),
            // What a listing that names an absolute path or a parent used to turn into.
            (
                "/home/u/.config/autostart/x.desktop",
                Unix,
                "/dl",
                Unix,
                "/dl/x.desktop",
            ),
            ("/srv/../../.bashrc", Unix, "/dl", Unix, "/dl/.bashrc"),
            ("/srv/a\\b", Unix, "/dl", Unix, "/dl/a\\b"),
            (
                "/srv/C:\\Windows\\x.dll",
                Unix,
                "D:\\dl",
                Windows,
                "D:\\dl\\C__Windows_x.dll",
            ),
            (
                "/srv/12:30.log",
                Unix,
                "D:\\dl",
                Windows,
                "D:\\dl\\12_30.log",
            ),
            ("C:\\", Windows, "D:\\dl", Windows, "D:\\dl\\C_"),
        ] {
            assert_eq!(
                item_destination(source, from, directory, to).as_deref(),
                Ok(expected)
            );
        }
        for (source, from, directory, to) in [
            ("/srv/..", Unix, "/dl", Unix),
            ("/", Unix, "/dl", Unix),
            ("", Unix, "/dl", Unix),
            ("/srv/a.txt", Unix, "", Unix),
        ] {
            assert!(
                item_destination(source, from, directory, to).is_err(),
                "{:?}",
                source
            );
        }
    }

    #[test]
    fn nested_directories_stay_inside_the_transferred_item() {
        let destination = |nested: &str| nested_destination("/srv/item", nested, Unix, "/dl", Unix);
        assert_eq!(destination("/srv/item").as_deref(), Ok("/dl/item"));
        assert_eq!(destination("/srv/item/a/b").as_deref(), Ok("/dl/item/a/b"));
        for nested in [
            "/srv",
            "/srv/other/a",
            "/srv/item2",
            "/etc",
            "",
            "/srv/item/../../x",
            "/srv/item/./x",
        ] {
            assert!(destination(nested).is_err(), "{:?}", nested);
        }
        for nested in ["D:\\x", "C:\\srv\\..\\x"] {
            assert!(
                nested_destination("C:\\srv", nested, Windows, "E:\\dl", Windows).is_err(),
                "{:?}",
                nested
            );
        }
        assert_eq!(
            nested_destination("/srv/a:b", "/srv/a:b/aux", Unix, "E:\\dl", Windows).as_deref(),
            Ok("E:\\dl\\a_b\\aux_")
        );
    }

    fn adapted(names: &[&str], from: PathStyle, to: PathStyle) -> Result<Vec<String>, PathError> {
        let mut files: Vec<_> = names.iter().map(|name| entry(name)).collect();
        adapt_listed_files(&mut files, from, to)?;
        Ok(files.into_iter().map(|file| file.name).collect())
    }

    #[test]
    fn one_unusual_name_does_not_stop_the_others() {
        for (names, from, to) in [
            (&[][..], Unix, Unix),
            (&[""], Unix, Unix),
            (&["a", "d/a:b", "d/a\\b"], Unix, Unix),
            (&["d\\a.txt", "d/b.txt"], Windows, Windows),
        ] {
            assert_eq!(adapted(names, from, to).unwrap(), names);
        }
        assert_eq!(
            adapted(
                &["ok", "i2c/aux.c", "l:g/12:30", "C:/a", "d. /a"],
                Unix,
                Windows
            )
            .unwrap(),
            ["ok", "i2c/aux_.c", "l_g/12_30", "C_/a", "d._/a"]
        );
        for names in [
            &["", "a"][..],
            &["/a"],
            &["d//a"],
            &["d/../a"],
            &["../a"],
            &["d/"],
            &["d/."],
        ] {
            assert!(adapted(names, Unix, Unix).is_err(), "{:?}", names);
            assert!(adapted(names, Unix, Windows).is_err(), "{:?}", names);
        }
    }

    #[test]
    fn files_that_would_share_a_name_are_numbered() {
        assert_eq!(
            adapted(
                &[
                    "d/a:b.c",
                    "d/a?b.c",
                    "d/a_b.c",
                    "a:b.c",
                    "d/a*b.c",
                    "d/a_b (3).c"
                ],
                Unix,
                Windows
            )
            .unwrap(),
            [
                "d/a_b (2).c",
                "d/a_b (4).c",
                "d/a_b.c",
                "a_b.c",
                "d/a_b (5).c",
                "d/a_b (3).c"
            ]
        );
        let long: Vec<String> = [":", "?"].iter().map(|end| "x".repeat(254) + end).collect();
        let stored = adapted(&[&long[0], &long[1]], Unix, Windows).unwrap();
        assert_eq!(stored[1], "x".repeat(251) + " (2)");
    }

    #[test]
    fn reported_names_are_escaped_and_bounded() {
        let path = format!("\u{202e}\n{}/", "x".repeat(1000));
        let error = adapted(&["a", &path], Unix, Windows)
            .unwrap_err()
            .to_string();
        assert!(error.starts_with("\"\\u{202e}\\n"), "{}", error);
        assert!(error.chars().count() < 400, "{}", error);
    }
}
