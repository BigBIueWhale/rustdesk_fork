use std::path::{Path, PathBuf};

/// The part of a file that is still arriving in `directory`.
pub(crate) fn part(directory: &Path, name: &str) -> Option<PathBuf> {
    std::fs::read_dir(directory).unwrap().map(|entry| entry.unwrap().path()).find(|path| {
        let part = path.file_name().unwrap().to_str().unwrap();
        part.starts_with(&format!("{name}.")) && part.ends_with(".rustdesk.part")
    })
}
