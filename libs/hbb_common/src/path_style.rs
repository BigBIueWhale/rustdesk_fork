//! Paths built from a directory the user chose and names another computer supplied.
//!
//! A supplied name is one component or it is nothing. It is adapted to the system that will create
//! it, and joined to the chosen directory only here. A general path join is unsafe for this, because
//! an absolute component discards everything before it.

use crate::message_proto::FileEntry;
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
};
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
/// Room for the number of a copy, such as " (12)".
const NUMBER_LENGTH: usize = 10;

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
    #[error("the list has too many folders")]
    TooManyDirectories,
}

/// Escaped, because a supplied name can contain text that rearranges the message around it. A backslash and
/// quotation marks do not, and are shown as they are.
fn reported(name: &str) -> String {
    let mut shown = String::new();
    for c in name.chars().take(MAX_REPORTED_CHARS) {
        if matches!(c, '\\' | '\'' | '"') { shown.push(c) } else { shown.extend(c.escape_debug()) }
    }
    shown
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
        let replaced: String = name
            .chars()
            .map(|c| if is_storable(c) { c } else { '_' })
            .collect();
        let stored = self.fitted(&replaced, "", self.max_length());
        // Shortening can turn a name into that of a device.
        if self == Self::Windows && is_device_name(&stored) {
            let mut stored = self.fitted(&replaced, "", self.max_length() - 1);
            stored.insert(stored.find('.').unwrap_or(stored.len()), '_');
            return Ok(stored);
        }
        Ok(stored)
    }

    /// The same for two names that mean one file.
    fn folded(self, name: Cow<str>) -> Cow<str> {
        match self {
            Self::Unix => name,
            Self::Windows => match name.to_lowercase() {
                folded if folded == name => name,
                folded => folded.into(),
            },
        }
    }

    /// Where each name in `path` begins and ends.
    fn names(self, path: &str) -> impl Iterator<Item = (usize, usize)> + '_ {
        let mut next = Some(0);
        std::iter::from_fn(move || {
            let start = next?;
            let end = path[start..].find(self.separators()).map(|at| start + at);
            next = end.map(|end| end + 1);
            Some((start, end.unwrap_or(path.len())))
        })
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

/// How many names a transfer had to change, with the first of them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChangedNames {
    count: usize,
    name: String,
    stored: String,
}

impl ChangedNames {
    pub fn new(name: &str, stored: &str) -> Self {
        Self {
            count: 1,
            name: reported(name),
            stored: reported(stored),
        }
    }

    pub fn from_message(names: &crate::message_proto::ChangedNames) -> Option<Self> {
        let count = std::convert::TryFrom::try_from(names.count).ok().filter(|count: &usize| *count > 0)?;
        // The other computer has written this. It is escaped and shortened again.
        Some(Self { count, ..Self::new(&names.name, &names.stored) })
    }

    pub fn to_message(&self) -> crate::message_proto::ChangedNames {
        crate::message_proto::ChangedNames {
            count: std::convert::TryFrom::try_from(self.count).unwrap_or(i32::MAX),
            name: self.name.clone(),
            stored: self.stored.clone(),
            ..Default::default()
        }
    }

    pub fn and(mut self, other: Option<Self>) -> Self {
        self.count += other.map_or(0, |other| other.count);
        self
    }
}

impl std::fmt::Display for ChangedNames {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.count {
            1 => write!(f, "1 name changed: ")?,
            count => write!(f, "{} names changed, e.g. ", count)?,
        }
        write!(f, "{} \u{2192} {}", self.name, self.stored)
    }
}

/// What `item_destination` changed in the name of the item.
pub fn changed_destination(
    source: &str,
    from: PathStyle,
    destination: &str,
    to: PathStyle,
) -> Option<ChangedNames> {
    let name = from.components(source).last()?;
    let stored = to.components(destination).last()?;
    (name != stored).then(|| ChangedNames::new(name, stored))
}

/// The directories in a list of paths, beside the listed files themselves. An honest list has far fewer. A
/// hostile one could name a new directory with every second byte, and each needs memory here.
const MAX_DIRECTORIES: usize = 1_000_000;

/// The files and directories of a list of paths, by number. 0 is the directory that they are relative to. No
/// path is kept as a whole, because the paths of a deep directory together are far longer than the list.
#[derive(Default)]
struct Tree<'a> {
    /// By the directory and the name in the list.
    numbers: HashMap<(u32, &'a str), u32>,
    /// The name under which each is stored, from number 1 on.
    stored: Vec<Cow<'a, str>>,
    /// The names that are taken in each directory, as the system compares them.
    taken: HashSet<(u32, Cow<'a, str>)>,
}

impl<'a> Tree<'a> {
    /// `files` is the number of the listed paths until now.
    fn add(&mut self, directory: u32, name: &'a str, stored: Cow<'a, str>, files: usize) -> Result<u32, PathError> {
        if self.stored.len() >= files.saturating_add(MAX_DIRECTORIES) {
            return Err(PathError::TooManyDirectories);
        }
        self.stored.push(stored);
        let number: u32 = std::convert::TryFrom::try_from(self.stored.len()).map_err(|_| PathError::TooManyDirectories)?;
        self.numbers.insert((directory, name), number);
        Ok(number)
    }

    fn stored(&self, number: u32) -> &str {
        &self.stored[number as usize - 1]
    }
}

/// The paths, relative to one directory of `to`, under which what is listed at `paths` is stored, or
/// `None` if all of them can stay as they are. Their separators stay.
pub fn storable_paths<'a>(
    paths: impl Iterator<Item = &'a str> + Clone,
    from: PathStyle,
    to: PathStyle,
) -> Result<Option<(Vec<String>, ChangedNames)>, PathError> {
    let is_storable = |name: &str| {
        to.storable_name(name)
            .map_or(false, |stored| stored == name)
    };
    // Two different names never meet on Unix.
    if to == PathStyle::Unix
        && paths.clone().all(|path| {
            from.names(path)
                .all(|(start, end)| is_storable(&path[start..end]))
        })
    {
        return Ok(None);
    }

    // Where each file and directory goes. First come those that keep their names, because another
    // one must not get such a name.
    let mut tree = Tree::default();
    let mut files = 0;
    let mut is_complete = true;
    for path in paths.clone() {
        files += 1;
        let mut directory = 0;
        for (start, end) in from.names(path) {
            let name = &path[start..end];
            directory = match tree.numbers.get(&(directory, name)) {
                Some(number) => *number,
                None if is_storable(name) && tree.taken.insert((directory, to.folded(name.into()))) => {
                    tree.add(directory, name, name.into(), files)?
                }
                None => {
                    is_complete = false;
                    break;
                }
            };
        }
    }
    if is_complete {
        return Ok(None);
    }

    let mut changed: Option<ChangedNames> = None;
    let mut copies: HashMap<(u32, Cow<str>), usize> = HashMap::new();
    let mut result = Vec::new();
    for path in paths {
        let mut directory = 0;
        let mut whole = String::with_capacity(path.len());
        for (start, end) in from.names(path) {
            let listed = &path[start..end];
            let known = tree.numbers.get(&(directory, listed)).copied();
            let number = match known {
                Some(number) => number,
                None => {
                    let mut name = to
                        .storable_name(listed)
                        .map_err(|_| PathError::Name(reported(path)))?;
                    if !tree.taken.insert((directory, to.folded(name.clone().into()))) {
                        // Names that differ only in what the number replaces share one counter.
                        let common = to.fitted(&name, "", to.max_length() - NUMBER_LENGTH);
                        let copy = copies
                            .entry((directory, to.folded(common.into())))
                            .or_insert(1);
                        name = loop {
                            *copy += 1;
                            let numbered = to.fitted(&name, &format!(" ({})", copy), to.max_length());
                            if tree.taken.insert((directory, to.folded(numbered.clone().into()))) {
                                break numbered;
                            }
                        };
                    }
                    if name != listed {
                        let change = ChangedNames::new(listed, &name);
                        changed = Some(match changed {
                            Some(changed) => changed.and(Some(change)),
                            None => change,
                        });
                    }
                    tree.add(directory, listed, name.into(), files)?
                }
            };
            if start > 0 {
                whole.push_str(&path[start - 1..start]);
            }
            whole.push_str(tree.stored(number));
            directory = number;
        }
        result.push(whole);
    }
    Ok(changed.map(|changed| (result, changed)))
}

/// Gives the files listed for a transferred item the names under which `to` can store them.
pub fn adapt_listed_files(
    files: &mut [FileEntry],
    from: PathStyle,
    to: PathStyle,
) -> Result<Option<ChangedNames>, PathError> {
    // A transferred file is listed once, with no name relative to itself.
    if matches!(files, [file] if file.name.is_empty()) {
        return Ok(None);
    }
    let adapted = storable_paths(files.iter().map(|file| file.name.as_str()), from, to)?;
    Ok(adapted.map(|(names, changed)| {
        for (file, name) in files.iter_mut().zip(names) {
            file.name = name;
        }
        changed
    }))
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
        // Without its end this one would be a device.
        let stored = Windows
            .storable_name(&format!("NUL{}x.txt", " ".repeat(260)))
            .unwrap();
        assert_eq!(stored, format!("NUL{}_.txt", " ".repeat(247)));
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

        // Windows does not tell these apart. What is in a folder goes with it.
        assert_eq!(
            adapted(
                &["A:1", "a_1", "README", "readme", "Docs/x", "docs/x", "docs/y"],
                Unix,
                Windows
            )
            .unwrap(),
            [
                "A_1 (2)",
                "a_1",
                "README",
                "readme (2)",
                "Docs/x",
                "docs (2)/x",
                "docs (2)/y"
            ]
        );
        assert_eq!(adapted(&["A", "a"], Unix, Unix).unwrap(), ["A", "a"]);
        assert_eq!(
            adapted(&["a:b", "a:b/x", "a?b", "a?b/x"], Unix, Windows).unwrap(),
            ["a_b", "a_b/x", "a_b (2)", "a_b (2)/x"]
        );
    }

    /// Each of these is cut to the same name, and each number replaces what tells them apart.
    #[test]
    fn many_names_that_meet_are_numbered_quickly() {
        const FILES: usize = 50_000;
        let names: Vec<String> = (0..FILES)
            .map(|index| format!("{}{:06}:.txt", "x".repeat(245), index))
            .collect();
        let started = std::time::Instant::now();
        let (stored, changed) = storable_paths(names.iter().map(String::as_str), Unix, Windows)
            .unwrap()
            .unwrap();
        assert!(started.elapsed().as_secs() < 10, "{:?}", started.elapsed());
        assert_eq!(changed.count, FILES);
        assert_eq!(stored.iter().collect::<HashSet<_>>().len(), FILES);
        assert!(stored
            .iter()
            .all(|name| Windows.storable_name(name).as_ref() == Ok(name)));
    }

    #[test]
    fn a_list_of_deep_paths_needs_little_memory() {
        use crate::fs::peak_memory;
        const MIB: usize = 1024 * 1024;
        // One path, and at its end a name that has to be changed.
        let deep = "a/".repeat(20_000) + "b:";
        let (stored, peak) = peak_memory(|| storable_paths(std::iter::once(deep.as_str()), Unix, Windows));
        assert_eq!(stored.unwrap().unwrap().0, ["a/".repeat(20_000) + "b_"]);
        assert!(peak < 32 * MIB, "{} bytes", peak);
        // Many paths that have nothing in common. No real folder looks like this.
        let deep = "/a".repeat(128) + ":";
        let hostile: Vec<_> = (0..20_000).map(|index| format!("{index}{deep}")).collect();
        let (refused, peak) = peak_memory(|| storable_paths(hostile.iter().map(String::as_str), Unix, Windows));
        assert_eq!(refused.unwrap_err(), PathError::TooManyDirectories);
        assert!(peak < 256 * MIB, "{} bytes", peak);
    }

    #[test]
    fn a_large_real_folder_goes_through() {
        let mut names = Vec::new();
        for package in 0..3_000 {
            for file in 0..100 {
                names.push(format!("node_modules/@scope/package-{package}/node_modules/dep-{}/dist/esm/lib/{file}.js",
                    file / 10));
            }
        }
        names.push("notes 12:30.txt".to_owned());
        let started = std::time::Instant::now();
        let (stored, changed) = storable_paths(names.iter().map(String::as_str), Unix, Windows).unwrap().unwrap();
        assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
        assert_eq!((stored.len(), changed.count, stored.last().unwrap().as_str()), (300_001, 1, "notes 12_30.txt"));
        assert_eq!(stored[..300_000], names[..300_000]);
        // One folder can have more files than a list may have folders.
        let many: Vec<_> = (0..MAX_DIRECTORIES + 100_000).map(|index| format!("{index}")).collect();
        assert!(storable_paths(many.iter().map(String::as_str), Unix, Windows).unwrap().is_none());
    }

    #[test]
    fn the_user_is_told_what_was_changed() {
        let changed = |names: &[&str]| {
            let mut files: Vec<_> = names.iter().map(|name| entry(name)).collect();
            adapt_listed_files(&mut files, Unix, Windows).unwrap()
        };
        assert_eq!(changed(&["a", "b/c"]), None);
        let one = changed(&["l:g/a", "l:g/b", "c"]).unwrap();
        assert_eq!(one.to_string(), "1 name changed: l:g \u{2192} l_g");
        let item =
            changed_destination("/srv/12:30.log", Unix, "D:\\in\\12_30.log", Windows).unwrap();
        assert_eq!(
            item.and(changed(&["l:g/aux", "l:g/b"])).to_string(),
            "3 names changed, e.g. 12:30.log \u{2192} 12_30.log"
        );
        assert_eq!(
            changed_destination("/srv/a", Unix, "D:\\in\\a", Windows),
            None
        );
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
