//! The files of the viewer, as they lie inside `rustdesk-viewer.exe`. The build packs them, and the starter reads them.

use crate::decompress::decompress;
use std::{
    collections::HashSet,
    convert::TryInto,
    fs,
    io::{self, Read, Write},
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
};

const MAGIC: &[u8] = b"rustdesk-viewer\n";
/// What the starter runs.
pub(crate) const PROGRAM: &str = "rustdesk-viewer.exe";

pub(crate) struct PackedFile<'a> {
    /// From the folder of the program on, with `/`.
    pub(crate) path: &'a str,
    size: usize,
    md5: &'a [u8],
    compressed: &'a [u8],
}

impl PackedFile<'_> {
    pub(crate) fn content(&self) -> Result<Vec<u8>, String> {
        let content = decompress(self.compressed, self.size)?;
        if content.len() != self.size || md5::compute(&content).0 != self.md5 {
            return Err(damaged());
        }
        Ok(content)
    }
}

fn damaged() -> String {
    "This file is damaged. Download it again and compare its checksum.".to_owned()
}

/// Whether this names a file below the folder, for Windows too, where some names lead to a device or to another file.
fn is_usable(path: &str) -> bool {
    let is_device = |name: &str| {
        let name = name.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
        let numbered = ["COM", "LPT"].iter().any(|kind| name.strip_prefix(kind).map_or(false, |rest| rest.len() == 1));
        numbered || matches!(name.as_str(), "CON" | "PRN" | "AUX" | "NUL")
    };
    let is_name = |name: &str| {
        let is_plain = |byte: u8| byte.is_ascii_alphanumeric() || b"._-+() ".contains(&byte);
        !name.is_empty()
            && name.bytes().all(is_plain)
            && !name.starts_with(|first| matches!(first, '.' | ' '))
            && !name.ends_with(|last| matches!(last, '.' | ' '))
            && !is_device(name)
    };
    path.len() <= 160 && path.split('/').all(is_name)
}

/// Each path once, also for Windows, and the program among them.
fn are_complete<'a>(paths: impl Iterator<Item = &'a str>) -> bool {
    let mut known = HashSet::new();
    let mut has_program = false;
    for path in paths {
        has_program |= path == PROGRAM;
        if !is_usable(path) || !known.insert(path.to_ascii_lowercase()) {
            return false;
        }
    }
    has_program
}

pub(crate) fn read(input: &[u8]) -> Result<Vec<PackedFile<'_>>, String> {
    fn take<'a>(input: &mut &'a [u8], length: usize) -> Option<&'a [u8]> {
        let value = input.get(..length)?;
        *input = &input[length..];
        Some(value)
    }
    fn number(input: &mut &[u8]) -> Option<usize> {
        u32::from_be_bytes(take(input, 4)?.try_into().ok()?).try_into().ok()
    }
    fn sized<'a>(input: &mut &'a [u8]) -> Option<&'a [u8]> {
        let length = number(input)?;
        take(input, length)
    }
    fn file<'a>(input: &mut &'a [u8]) -> Option<PackedFile<'a>> {
        Some(PackedFile {
            path: std::str::from_utf8(sized(input)?).ok()?,
            size: number(input)?,
            md5: take(input, 16)?,
            compressed: sized(input)?,
        })
    }
    fn all(mut input: &[u8]) -> Option<Vec<PackedFile<'_>>> {
        if take(&mut input, MAGIC.len())? != MAGIC {
            return None;
        }
        let files = (0..number(&mut input)?).map(|_| file(&mut input)).collect::<Option<Vec<_>>>()?;
        (input.is_empty() && are_complete(files.iter().map(|file| file.path))).then_some(files)
    }
    all(input).ok_or_else(damaged)
}

fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// The paths of all files, in an order that does not depend on the disk.
fn paths_in(folder: &Path, before: &str, paths: &mut Vec<String>) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name();
        let path = format!("{before}{}", name.to_str().ok_or_else(|| invalid(format!("{name:?} is not a text")))?);
        let kind = entry.file_type()?;
        if kind.is_dir() {
            paths_in(&entry.path(), &format!("{path}/"), paths)?;
        } else if kind.is_file() {
            paths.push(path);
        } else {
            return Err(invalid(format!("{path} is neither a file nor a folder")));
        }
    }
    paths.sort();
    Ok(())
}

/// The same files always give the same bytes.
pub(crate) fn pack(folder: &Path, output: &mut impl Write) -> io::Result<()> {
    fn length(length: usize) -> io::Result<[u8; 4]> {
        let length: u32 = length.try_into().map_err(|_| invalid("a file is too large".to_owned()))?;
        Ok(length.to_be_bytes())
    }
    fn packed(folder: &Path, path: &str) -> io::Result<Vec<u8>> {
        let content = fs::read(folder.join(path))?;
        let mut compressed = Vec::new();
        brotli::CompressorReader::new(content.as_slice(), 4096, 11, 24).read_to_end(&mut compressed)?;
        let mut file = length(path.len())?.to_vec();
        file.extend_from_slice(path.as_bytes());
        file.extend_from_slice(&length(content.len())?);
        file.extend_from_slice(&md5::compute(&content).0);
        file.extend_from_slice(&length(compressed.len())?);
        file.extend_from_slice(&compressed);
        Ok(file)
    }

    let mut paths = Vec::new();
    paths_in(folder, "", &mut paths)?;
    if !are_complete(paths.iter().map(String::as_str)) {
        return Err(invalid(format!("{} lacks {PROGRAM}, or holds a name that Windows reads differently", folder.display())));
    }
    output.write_all(MAGIC)?;
    output.write_all(&length(paths.len())?)?;
    // The large files take minutes, each of them on one processor.
    let next = AtomicUsize::new(0);
    let work = || {
        let mut done = Vec::new();
        while let Some((index, path)) = Some(next.fetch_add(1, Ordering::Relaxed)).and_then(|i| Some((i, paths.get(i)?))) {
            done.push((index, packed(folder, path)));
        }
        done
    };
    let mut files = std::thread::scope(|scope| {
        let workers = [(); 4].map(|()| scope.spawn(work));
        workers.into_iter().flat_map(|worker| worker.join().expect("packing a file has panicked")).collect::<Vec<_>>()
    });
    files.sort_by_key(|(index, _)| *index);
    for (_, file) in files {
        output.write_all(&file?)?;
    }
    output.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str, files: &[(&str, &[u8])]) -> Self {
            let folder = Self(std::env::temp_dir().join(format!("viewer-package-{name}-{}", std::process::id())));
            for (path, content) in files {
                let path = folder.0.join(path);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, content).unwrap();
            }
            folder
        }

        fn packed(&self) -> io::Result<Vec<u8>> {
            let mut output = Vec::new();
            pack(&self.0, &mut output).map(|()| output)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    const FILES: [(&str, &[u8]); 4] = [
        ("data/app.so", &[7; 100_000]),
        ("data/flutter_assets/assets/a b.svg", b"<svg/>"),
        ("librustdesk.dll", b""),
        (PROGRAM, b"MZ"),
    ];

    #[test]
    fn what_was_packed_comes_out_again() {
        let folder = Folder::new("whole", &FILES);
        let packed = folder.packed().unwrap();
        assert_eq!(packed, folder.packed().unwrap());
        let files = read(&packed).unwrap();
        let read: Vec<_> = files.iter().map(|file| (file.path, file.content().unwrap())).collect();
        assert_eq!(read, FILES.map(|(path, content)| (path, content.to_vec())));
    }

    #[test]
    fn damage_is_noticed_everywhere() {
        let folder = Folder::new("damaged", &FILES);
        let packed = folder.packed().unwrap();
        let is_whole = |bytes: &[u8]| {
            read(bytes).map_or(false, |files| files.iter().all(|file| file.content().is_ok()))
        };
        assert!(is_whole(&packed));
        for length in 0..packed.len() {
            assert!(!is_whole(&packed[..length]), "cut off at {length}");
        }
        assert!(!is_whole(&[&packed[..], b"\0"].concat()));
        let names: Vec<_> = read(&packed).unwrap().iter().map(|file| file.path.to_owned()).collect();
        for at in 0..packed.len() {
            let mut damaged = packed.clone();
            damaged[at] ^= 1;
            // Only another name can pass, and then the program finds a file missing.
            let is_other_name = || read(&damaged).unwrap().iter().zip(&names).any(|(file, name)| file.path != name);
            assert!(!is_whole(&damaged) || is_other_name(), "changed at {at}");
        }
    }

    #[test]
    fn no_name_leads_out_of_the_folder() {
        for path in ["a", "data/flutter_assets/fonts/Material-Icons.otf", "NOTICES.Z", "a (1)+b_c.dll", "console.txt", "com10"] {
            assert!(is_usable(path), "{path}");
        }
        for path in [
            "", "/a", "a/", "a//b", "..", "../a", "a/../b", ".", "a/.", ".a", "a.", "a ", " a", "C:a", "a:b", "a\\b", "\\\\a", "a*",
            "nul", "NUL.txt", "data/con", "aux .dll", "Com1", "lpt9.dll", "ä", "a\0", "a\n",
        ] {
            assert!(!is_usable(path), "{path:?}");
        }
        assert!(!is_usable(&"a".repeat(161)));
        assert!(!are_complete(["a", PROGRAM, "A"].into_iter()));
        assert!(!are_complete(["a"].into_iter()));
    }

    #[test]
    fn a_folder_that_cannot_be_packed_is_refused() {
        assert!(Folder::new("without", &FILES[..3]).packed().is_err());
        assert!(Folder::new("name", &[(PROGRAM, b"MZ"), ("nul.dll", b"")]).packed().is_err());
        #[cfg(unix)]
        {
            let folder = Folder::new("link", &FILES);
            std::os::unix::fs::symlink("/etc/hostname", folder.0.join("link")).unwrap();
            assert!(folder.packed().is_err());
        }
    }
}
