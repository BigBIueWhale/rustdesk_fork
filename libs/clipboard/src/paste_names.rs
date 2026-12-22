//! The names a peer gives the files that a paste on Windows is about to create.

use hbb_common::path_style::{storable_paths, PathStyle};

const DESCRIPTOR_BYTES: usize = 592;
const DESCRIPTOR_NAME_OFFSET: usize = 72;

/// Explorer creates pasted files at the names in a FILEGROUPDESCRIPTORW, relative to the folder the
/// user pasted into, and does not reject names that leave it. Unix peers separate components with
/// `/`, so both separators split a name here. Names that Windows cannot store are adapted.
pub(crate) fn adapt_descriptor_names(format_data: &mut [u8]) -> Result<(), String> {
    let truncated = || "the file list is truncated".to_owned();
    let count = format_data.get(..4).ok_or_else(truncated)?;
    let count = u32::from_le_bytes([count[0], count[1], count[2], count[3]]) as usize;
    let descriptors = &mut format_data[4..];
    if descriptors.len() / DESCRIPTOR_BYTES < count {
        return Err(truncated());
    }
    let mut names = Vec::new();
    for descriptor in descriptors.chunks_exact(DESCRIPTOR_BYTES).take(count) {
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
        PathStyle::Windows,
        PathStyle::Windows,
    )
    .map_err(|error| error.to_string())?;
    for (descriptor, name) in descriptors
        .chunks_exact_mut(DESCRIPTOR_BYTES)
        .zip(adapted.into_iter().flat_map(|(names, _)| names))
    {
        let slot = &mut descriptor[DESCRIPTOR_NAME_OFFSET..];
        let name: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
        if name.len() + 2 > slot.len() {
            return Err("a path is too long".to_owned());
        }
        slot.fill(0);
        slot[..name.len()].copy_from_slice(&name);
    }
    Ok(())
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
        adapt_descriptor_names(&mut data).map(|()| data)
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
}
