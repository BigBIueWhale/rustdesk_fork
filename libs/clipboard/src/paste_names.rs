//! The names a peer gives the files that a paste on Windows is about to create.

use crate::ClipboardFile;
use hbb_common::path_style::{storable_paths, ChangedNames, PathStyle};
use std::collections::HashMap;

/// The size of a FILEDESCRIPTORW, one for each file in the list.
pub(crate) const DESCRIPTOR_BYTES: usize = 592;
const DESCRIPTOR_NAME_OFFSET: usize = 72;
/// `FLAGS_FD_UNIX_MODE`, which every version for Linux and macOS sets, and none for Windows.
const FROM_UNIX: u8 = 0x08;

/// Explorer creates pasted files at the names in a FILEGROUPDESCRIPTORW, relative to the folder the
/// user pasted into, and does not reject names that leave it. Names that Windows cannot store are
/// adapted. Unix separates them with `/`, and there `a\b` is one name. In all other lists both
/// characters separate.
pub(crate) fn adapt_descriptor_names(format_data: &mut [u8]) -> Result<Option<ChangedNames>, String> {
    let truncated = || "the file list is truncated".to_owned();
    let count = format_data.get(..4).ok_or_else(truncated)?;
    let count = u32::from_le_bytes([count[0], count[1], count[2], count[3]]) as usize;
    let descriptors = &mut format_data[4..];
    if descriptors.len() / DESCRIPTOR_BYTES < count {
        return Err(truncated());
    }
    let mut names = Vec::new();
    let mut from = PathStyle::Unix;
    for descriptor in descriptors.chunks_exact(DESCRIPTOR_BYTES).take(count) {
        if descriptor[0] & FROM_UNIX == 0 { from = PathStyle::Windows; }
        let name: Vec<u16> = descriptor[DESCRIPTOR_NAME_OFFSET..]
            .chunks_exact(2)
            .map(|unit| u16::from_le_bytes([unit[0], unit[1]]))
            .collect();
        let length = name
            .iter()
            .position(|unit| *unit == 0)
            .ok_or("a file name is not terminated")?;
        // Half of a surrogate pair is replaced like any other character that has no meaning.
        names.push(String::from_utf16_lossy(&name[..length]));
    }
    let adapted = storable_paths(
        names.iter().map(String::as_str),
        from,
        PathStyle::Windows,
    )
    .map_err(|error| error.to_string())?;
    let Some((names, changed)) = adapted else { return Ok(None) };
    for (descriptor, name) in descriptors.chunks_exact_mut(DESCRIPTOR_BYTES).zip(names) {
        let slot = &mut descriptor[DESCRIPTOR_NAME_OFFSET..];
        let name: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
        if name.len() + 2 > slot.len() {
            return Err("a path is too long".to_owned());
        }
        slot.fill(0);
        slot[..name.len()].copy_from_slice(&name);
    }
    Ok(Some(changed))
}

/// What the user was told about the names in the current copy of each connection. Explorer can ask for
/// the same list again.
#[derive(Default)]
pub(crate) struct ToldNames(HashMap<i32, String>);

impl ToldNames {
    /// The person at the viewer sees this, whichever side pastes.
    pub(crate) fn notice(&mut self, conn_id: i32, changed: &ChangedNames) -> Option<ClipboardFile> {
        let text = format!("Windows cannot store all pasted names as they are. {changed}");
        if self.0.get(&conn_id) == Some(&text) { return None; }
        self.0.insert(conn_id, text.clone());
        Some(ClipboardFile::NotifyCallback {
            r#type: "custom-warn-nocancel-nook-hasclose".to_owned(),
            title: "Clipboard".to_owned(),
            text,
        })
    }

    /// The peer has copied something else, or is gone.
    pub(crate) fn forget(&mut self, conn_id: i32) { self.0.remove(&conn_id); }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(names: &[&[u16]]) -> Vec<u8> {
        let mut data = (names.len() as u32).to_le_bytes().to_vec();
        for name in names {
            let mut descriptor = vec![0u8; DESCRIPTOR_BYTES];
            for (unit, slot) in name
                .iter()
                .zip(descriptor[DESCRIPTOR_NAME_OFFSET..].chunks_exact_mut(2))
            {
                slot.copy_from_slice(&unit.to_le_bytes());
            }
            data.extend(descriptor);
        }
        data
    }

    fn units(name: &str) -> Vec<u16> {
        name.encode_utf16().collect()
    }

    /// The list that Explorer gets for `names`.
    fn pasted(names: &[&str]) -> Result<Vec<u8>, String> {
        let names: Vec<_> = names.iter().map(|name| units(name)).collect();
        let names: Vec<_> = names.iter().map(Vec::as_slice).collect();
        let mut data = list(&names);
        adapt_descriptor_names(&mut data).map(|_| data)
    }

    fn expected(names: &[&str]) -> Result<Vec<u8>, String> {
        let names: Vec<_> = names.iter().map(|name| units(name)).collect();
        Ok(list(&names.iter().map(Vec::as_slice).collect::<Vec<_>>()))
    }

    #[test]
    fn ordinary_names_from_either_system_are_pasted() {
        assert_eq!(pasted(&[]), expected(&[]));
        for name in [
            "report.txt",
            "folder\\nested\\report.txt",
            "folder/nested/report.txt",
            "名前.txt",
            ".gitignore",
        ] {
            assert_eq!(pasted(&[name]), expected(&[name]), "{name:?}");
        }
    }

    #[test]
    fn names_that_leave_the_paste_folder_are_refused() {
        for name in [
            "",
            "..\\evil.exe",
            "a\\..\\..\\evil.exe",
            "a/../../evil.exe",
            "a/..\\..\\evil.exe",
            "..\\",
            "\\Windows\\evil.dll",
            "/evil.exe",
            "\\\\server\\share\\evil.exe",
            "a\\\\b",
            "folder\\",
        ] {
            assert!(pasted(&["good", name]).is_err(), "{name:?}");
        }
    }

    #[test]
    fn every_listed_name_is_checked_and_malformed_lists_are_refused() {
        // A name that Windows cannot store does not stop the paste.
        assert_eq!(
            pasted(&[
                "logs",
                "logs/12:30.log",
                "src\\aux.c",
                "ok.txt",
                "logs/12?30.log"
            ]),
            expected(&[
                "logs",
                "logs/12_30.log",
                "src\\aux_.c",
                "ok.txt",
                "logs/12_30 (2).log"
            ])
        );
        // Without the changes these would be a drive, a stream, a device or another directory.
        assert_eq!(
            pasted(&[
                "C:evil.dll",
                "a\\C:evil.dll",
                "report.txt:stream",
                "NUL",
                ".. \\evil.exe"
            ]),
            expected(&[
                "C_evil.dll",
                "a\\C_evil.dll",
                "report.txt_stream",
                "NUL_",
                ".._\\evil.exe"
            ])
        );
        let mut half_pair = list(&[&[0xd800, u16::from(b':')]]);
        adapt_descriptor_names(&mut half_pair).unwrap();
        assert_eq!(Ok(half_pair), expected(&["\u{fffd}_"]));

        let unterminated = vec![u16::from(b'a'); 260];
        assert!(adapt_descriptor_names(&mut list(&[&unterminated])).is_err());

        let complete = pasted(&["good", "good.txt"]).unwrap();
        for length in [0, 3, 4, 4 + DESCRIPTOR_BYTES, complete.len() - 1] {
            assert!(
                adapt_descriptor_names(&mut complete[..length].to_vec()).is_err(),
                "{length}"
            );
        }
        assert!(adapt_descriptor_names(&mut u32::MAX.to_le_bytes()).is_err());
    }

    /// The list that Explorer gets for `names` of a Unix system, and what the user is told.
    fn pasted_from_unix(names: &[&str]) -> Result<(Vec<String>, String), String> {
        let units: Vec<_> = names.iter().map(|name| units(name)).collect();
        let mut data = list(&units.iter().map(Vec::as_slice).collect::<Vec<_>>());
        for descriptor in data[4..].chunks_exact_mut(DESCRIPTOR_BYTES) { descriptor[0] = FROM_UNIX | 4; }
        let changed = adapt_descriptor_names(&mut data)?;
        let names = data[4..].chunks_exact(DESCRIPTOR_BYTES).map(|descriptor| {
            let units: Vec<_> = descriptor[DESCRIPTOR_NAME_OFFSET..].chunks_exact(2)
                .map(|unit| u16::from_le_bytes([unit[0], unit[1]])).take_while(|unit| *unit != 0).collect();
            String::from_utf16(&units).unwrap()
        }).collect();
        Ok((names, changed.map(|changed| changed.to_string()).unwrap_or_default()))
    }

    #[test]
    fn a_backslash_from_unix_is_no_folder() {
        let (names, told) = pasted_from_unix(&["a\\b"]).unwrap();
        assert_eq!((names, told.as_str()), (vec!["a_b".to_owned()], "1 name changed: a\\b \u{2192} a_b"));
        // Each of them as a file, and as a folder with a file in it.
        for (name, stored) in [("a\\b", "a_b"), ("12:30", "12_30"), ("end.", "end_"), ("end ", "end_"), ("CON", "CON_"),
            ("aux.txt", "aux_.txt"), ("a\tb\u{1}", "a_b_"), ("..\\up", ".._up"), ("C:\\x", "C__x"), ("a<>\"|?*b", "a______b")] {
            let (names, told) = pasted_from_unix(&["x", name, &format!("x/{name}"), &format!("{name}/inner")]).unwrap();
            assert_eq!(names, ["x", stored, &format!("x/{stored}"), &format!("{stored}/inner")]);
            assert!(told.starts_with("2 names changed, e.g. "), "{told}");
        }
        // Names that become the same stay apart, and what is in a folder stays there.
        let (names, _) = pasted_from_unix(&["a_b", "a\\b", "a:b", "README", "Readme", "Readme/x", "README/x"]).unwrap();
        assert_eq!(names, ["a_b", "a_b (2)", "a_b (3)", "README", "Readme (2)", "Readme (2)/x", "README/x"]);
        let (names, told) = pasted_from_unix(&["ordinary", "ordinary/name.txt"]).unwrap();
        assert_eq!((names.len(), told.as_str()), (2, ""));
        for name in ["", "..", "../up", "a/../../up", "/up", "a//b", "a/"] { assert!(pasted_from_unix(&["good", name]).is_err(), "{name:?}"); }
        // A list that is only partly from Unix is none.
        let mut mixed = list(&[&units("good"), &units("a\\..\\..\\up")]);
        mixed[4] = FROM_UNIX;
        assert!(adapt_descriptor_names(&mut mixed).is_err());
    }

    #[test]
    fn the_user_hears_once_which_names_were_changed() {
        let changed = |name: &str| adapt_descriptor_names(&mut list(&[&units(name)])).unwrap().unwrap();
        let mut told = ToldNames::default();
        let Some(ClipboardFile::NotifyCallback { text, .. }) = told.notice(7, &changed("12:30")) else { panic!("nothing was told") };
        assert_eq!(text, "Windows cannot store all pasted names as they are. 1 name changed: 12:30 \u{2192} 12_30");
        assert!(told.notice(7, &changed("12:30")).is_none());
        assert!(told.notice(8, &changed("12:30")).is_some() && told.notice(7, &changed("12:31")).is_some());
        told.forget(7);
        assert!(told.notice(7, &changed("12:31")).is_some());
    }
}
