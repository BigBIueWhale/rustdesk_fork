//! The names a peer gives the files that a paste on Windows is about to create.

use hbb_common::path_style::PathStyle;

const DESCRIPTOR_BYTES: usize = 592;
const DESCRIPTOR_NAME_OFFSET: usize = 72;

/// Explorer creates pasted files at the names in a FILEGROUPDESCRIPTORW, relative to the folder the
/// user pasted into, and does not reject names that leave it. Unix peers separate components with
/// `/`, so both separators split a name here.
pub(crate) fn check_descriptor_names(format_data: &[u8]) -> Result<(), String> {
    let truncated = || "the file list is truncated".to_owned();
    let count = format_data.get(..4).ok_or_else(truncated)?;
    let count = u32::from_le_bytes([count[0], count[1], count[2], count[3]]) as usize;
    let descriptors = &format_data[4..];
    if descriptors.len() / DESCRIPTOR_BYTES < count {
        return Err(truncated());
    }
    for descriptor in descriptors.chunks_exact(DESCRIPTOR_BYTES).take(count) {
        let name: Vec<u16> = descriptor[DESCRIPTOR_NAME_OFFSET..]
            .chunks_exact(2)
            .map(|unit| u16::from_le_bytes([unit[0], unit[1]]))
            .collect();
        let length = name
            .iter()
            .position(|unit| *unit == 0)
            .ok_or("a file name is not terminated")?;
        let name = String::from_utf16(&name[..length])
            .map_err(|_| "a file name is not valid Unicode".to_owned())?;
        for component in name.split(['\\', '/']) {
            PathStyle::Windows
                .check_name(component)
                .map_err(|error| error.to_string())?;
        }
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

    fn check(name: &str) -> Result<(), String> {
        check_descriptor_names(&list(&[&name.encode_utf16().collect::<Vec<_>>()]))
    }

    #[test]
    fn ordinary_names_from_either_system_are_pasted() {
        assert_eq!(check_descriptor_names(&list(&[])), Ok(()));
        for name in [
            "report.txt",
            "folder\\nested\\report.txt",
            "folder/nested/report.txt",
            "名前.txt",
            ".gitignore",
        ] {
            assert_eq!(check(name), Ok(()), "{name:?}");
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
            ".. \\evil.exe",
            "..\\",
            "\\Windows\\evil.dll",
            "/evil.exe",
            "\\\\server\\share\\evil.exe",
            "C:\\Windows\\evil.dll",
            "C:evil.dll",
            "a\\C:evil.dll",
            "report.txt:stream",
            "a\\\\b",
            "folder\\",
            "a\\NUL",
            "a\nb",
        ] {
            assert!(check(name).is_err(), "{name:?}");
        }
    }

    #[test]
    fn every_listed_name_is_checked_and_malformed_lists_are_refused() {
        let good: Vec<u16> = "good".encode_utf16().collect();
        let evil: Vec<u16> = "..\\evil".encode_utf16().collect();
        assert!(check_descriptor_names(&list(&[&good, &good])).is_ok());
        assert!(check_descriptor_names(&list(&[&good, &evil])).is_err());

        let unterminated = vec![u16::from(b'a'); 260];
        assert!(check_descriptor_names(&list(&[&unterminated])).is_err());
        assert!(check_descriptor_names(&list(&[&[0xd800, u16::from(b'a')]])).is_err());

        let complete = list(&[&good, &good]);
        for length in [0, 3, 4, 4 + DESCRIPTOR_BYTES, complete.len() - 1] {
            assert!(
                check_descriptor_names(&complete[..length]).is_err(),
                "{length}"
            );
        }
        assert!(check_descriptor_names(&u32::MAX.to_le_bytes()).is_err());
    }
}
