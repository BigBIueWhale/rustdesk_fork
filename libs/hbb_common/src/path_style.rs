//! Paths built from a directory the user chose and names another computer supplied.
//!
//! A supplied name is one component or it is nothing: it is checked against the rules of the system
//! that will create it, and joined to the chosen directory only here. A general path join is unsafe
//! for this, because an absolute component discards everything before it.

use crate::{message_proto::FileEntry, ResultType};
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PathStyle {
    Unix,
    Windows,
}

#[derive(Debug, Error, Eq, PartialEq)]
pub enum PathError {
    #[error("\"{name}\" is not a valid file name on {system}: {reason}")]
    Name {
        name: String,
        system: &'static str,
        reason: &'static str,
    },
    #[error("\"{path}\" cannot be transferred: {error}")]
    Listed { path: String, error: Box<PathError> },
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

    /// Checks that `name` is exactly one ordinary file name on this system.
    pub fn check_name(self, name: &str) -> Result<(), PathError> {
        let reason = match self {
            _ if name.is_empty() => "it is empty",
            _ if name == "." || name == ".." => "it refers to a directory",
            _ if name.contains('\0') => "it contains a null character",
            _ if name.contains(self.separators()) => "it contains a path separator",
            Self::Unix if name.len() > MAX_UNIX_NAME_BYTES => "it is too long",
            Self::Unix => return Ok(()),
            Self::Windows if name.encode_utf16().count() > MAX_WINDOWS_NAME_UTF16 => {
                "it is too long"
            }
            Self::Windows if name.contains(|c: char| c < ' ') => "it contains a control character",
            Self::Windows if name.contains(['<', '>', ':', '"', '|', '?', '*']) => {
                "it contains one of < > : \" | ? *"
            }
            Self::Windows if name.ends_with(['.', ' ']) => "it ends with a period or a space",
            Self::Windows if is_device_name(name) => "it is reserved for a device",
            Self::Windows => return Ok(()),
        };
        Err(PathError::Name {
            name: reported(name),
            system: match self {
                Self::Unix => "this system",
                Self::Windows => "Windows",
            },
            reason,
        })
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
            self.check_name(name)?;
            if !path.ends_with(self.separators()) {
                path.push(self.separators()[0]);
            }
            path.push_str(name);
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

/// Checks every name in the recursive listing of a transferred item.
pub fn refused_files(
    files: &[FileEntry],
    from: PathStyle,
    to: PathStyle,
) -> ResultType<Vec<(usize, String)>> {
    let mut refused = Vec::new();
    // A transferred file is listed once, with no name relative to itself.
    if matches!(files, [file] if file.name.is_empty()) {
        return Ok(refused);
    }
    for (index, file) in files.iter().enumerate() {
        for name in file.name.split(from.separators()) {
            let error = match name {
                "" | "." => PathError::Unnamed,
                ".." => PathError::Outside,
                _ => continue,
            };
            return Err(PathError::Listed { path: reported(&file.name), error: Box::new(error) }.into());
        }
        if let Some(reason) = refusal(&file.name, from, to) { refused.push((index, reason)); }
    }
    Ok(refused)
}

/// Why the receiving system does not allow a relative path from the sender.
pub fn refusal(path: &str, from: PathStyle, to: PathStyle) -> Option<String> {
    path.split(from.separators()).find_map(|name| to.check_name(name).err()).map(|error| error.to_string())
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
    fn unix_accepts_every_name_it_can_store() {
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
            assert_eq!(Unix.check_name(name), Ok(()), "{name:?}");
        }
        for name in ["", ".", "..", "/", "a/b", "/etc/passwd", "a\0b"] {
            assert!(Unix.check_name(name).is_err(), "{:?}", name);
        }
        assert!(Unix.check_name(&"x".repeat(255)).is_ok());
        assert_eq!(
            Unix.check_name(&"x".repeat(256)).is_err(),
            cfg!(any(target_os = "linux", target_os = "android"))
        );
        // 128 characters, 256 UTF-16 units.
        assert!(Windows.check_name(&"\u{1f4c4}".repeat(127)).is_ok());
        assert!(Windows.check_name(&"\u{1f4c4}".repeat(128)).is_err());
    }

    #[test]
    fn windows_refuses_names_that_mean_something_else() {
        for name in [
            "",
            ".",
            "..",
            "a\\b",
            "a/b",
            "C:",
            "C:x",
            "C:\\x",
            "\\\\server\\share",
            "f.txt:stream",
            "..  ",
            ".. .",
            "ends.",
            "ends ",
            "a\0b",
            "a\nb",
            "a\u{1f}",
            "a?",
            "a*",
            "a|b",
            "\"a\"",
            "CON",
            "con",
            "Aux.txt",
            "NUL.tar.gz",
            "nul .txt",
            "COM1",
            "lpt9.log",
            "COM¹",
            "CONIN$",
        ] {
            assert!(Windows.check_name(name).is_err(), "{:?}", name);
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
            assert_eq!(Windows.check_name(name), Ok(()), "{name:?}");
        }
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
            ("/srv/C:\\Windows\\x.dll", Unix, "D:\\dl", Windows),
            ("/srv/a:b", Unix, "D:\\dl", Windows),
            ("C:\\", Windows, "D:\\dl", Windows),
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
        assert!(nested_destination("/srv", "/srv/C:\\Windows", Unix, "E:\\dl", Windows).is_err());
    }

    #[test]
    fn listed_files_are_checked_component_by_component() {
        let check = |names: &[&str], from, to| {
            let files: Vec<_> = names.iter().map(|name| entry(name)).collect();
            refused_files(&files, from, to).map_or(false, |refused| refused.is_empty())
        };
        assert!(check(&[], Unix, Unix));
        assert!(check(&[""], Unix, Unix));
        assert!(check(&["a", "d/a:b", "d/a\\b"], Unix, Unix));
        assert!(check(&["d\\a.txt", "d/b.txt"], Windows, Windows));
        for names in [
            &["", "a"][..],
            &["/a"],
            &["d//a"],
            &["d/../a"],
            &["../a"],
            &["d/"],
        ] {
            assert!(!check(names, Unix, Unix), "{:?}", names);
        }
        for name in ["d/a\\..\\..\\b", "d/a:b", "d/NUL", "d. /a", "C:/a"] {
            assert!(!check(&[name], Unix, Windows), "{:?}", name);
        }
    }

    #[test]
    fn reported_names_are_escaped_and_bounded() {
        let error = Windows
            .check_name(&format!("\u{202e}\n{}:", "x".repeat(1000)))
            .unwrap_err()
            .to_string();
        assert!(error.starts_with("\"\\u{202e}\\n"), "{}", error);
        assert!(error.chars().count() < 400, "{}", error);

        // A name that only the receiving system refuses does not stop the other files.
        let files = [entry("ok"), entry("drivers/i2c/aux.c"), entry("a:b/c"), entry("d")];
        let refused = refused_files(&files, Unix, Windows).unwrap();
        assert_eq!(refused.iter().map(|(index, _)| *index).collect::<Vec<_>>(), [1, 2]);
        assert!(refused[0].1.contains("aux.c"), "{}", refused[0].1);
        let error = refused_files(&[entry("ok"), entry("d/../a")], Unix, Windows).unwrap_err().to_string();
        assert!(error.starts_with("\"d/../a\" cannot be transferred"), "{}", error);
    }
}
