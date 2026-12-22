//! The files of a folder, found one after another while they are transferred.
//!
//! A whole drive has millions of files. If all were listed first, the first one would move after many
//! minutes, and both computers would hold the list in memory. So a transfer lists a piece, sends its
//! files, and goes on with the next piece. In memory are that piece and the names in the directories
//! that are open. What appears or disappears meanwhile is found or not, as in any copy of a folder that
//! is in use.
//!
//! The names of a directory are sorted. So an interrupted transfer finds its place again.

use super::{explain, get_string, Directory, FileEntry, FileType, ListSize, ResultType, Task};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

pub(super) enum Found {
    /// Its name is relative to the path. A single file has none.
    File(FileEntry),
    /// A directory in which nothing was found, relative to the path.
    EmptyDirectory(String),
    /// Something that cannot be sent, and why.
    NotSent(String, String),
}

struct Level {
    directory: Directory,
    prefix: PathBuf,
    names: std::vec::IntoIter<(OsString, bool)>,
    is_empty: bool,
}

/// What is below a path, without following links.
pub(super) struct Walk {
    single: Option<FileEntry>,
    levels: Vec<Level>,
    include_hidden: bool,
    /// Whether what cannot be sent is reported as such, and not as a file.
    to_send: bool,
}

impl std::fmt::Debug for Walk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Walk").field("levels", &self.levels.len()).finish()
    }
}

impl Walk {
    pub(super) fn new(path: &Path, include_hidden: bool, to_send: bool) -> ResultType<Self> {
        let mut walk = Self { single: None, levels: Vec::new(), include_hidden, to_send };
        let found = std::fs::metadata(path)?;
        if found.is_file() {
            walk.single = Some(FileEntry {
                entry_type: FileType::File.into(),
                size: found.len(),
                modified_time: super::seconds_since_epoch(&found),
                ..Default::default()
            });
        } else {
            walk.enter(Directory::open(path)?, PathBuf::new())?;
        }
        Ok(walk)
    }

    fn enter(&mut self, directory: Directory, prefix: PathBuf) -> std::io::Result<()> {
        let names = directory.names()?.into_iter();
        self.levels.push(Level { directory, prefix, names, is_empty: true });
        Ok(())
    }

    /// The next files, up to the limits, and whether there can be more. Everything else that was found on
    /// the way goes to `other`.
    pub(super) fn files(&mut self, limits: Limits, mut other: impl FnMut(Found)) -> ResultType<(Vec<FileEntry>, bool)> {
        let (started, mut size, mut files) = (Instant::now(), limits.size, Vec::new());
        loop {
            if files.len() >= limits.files || size.used >= limits.enough || started.elapsed() >= limits.time {
                return Ok((files, true));
            }
            match self.next() {
                Some(Found::File(file)) => {
                    size.add(&file.name)?;
                    files.push(file);
                }
                Some(found) => {
                    if let Found::EmptyDirectory(name) = &found { size.add(name)?; }
                    other(found);
                }
                None => return Ok((files, false)),
            }
        }
    }
}

impl Iterator for Walk {
    type Item = Found;

    fn next(&mut self) -> Option<Found> {
        if let Some(file) = self.single.take() { return Some(Found::File(file)); }
        loop {
            let level = self.levels.last_mut()?;
            let Some((name, is_directory)) = level.names.next() else {
                let level = self.levels.pop()?;
                if level.is_empty { return Some(Found::EmptyDirectory(get_string(&level.prefix))); }
                continue;
            };
            let Some((mut entry, problem)) = level.directory.examine(&name, is_directory, self.include_hidden) else {
                continue;
            };
            let path = level.prefix.join(&entry.name);
            if let (Some(problem), true) = (problem, self.to_send) {
                return Some(Found::NotSent(path.to_string_lossy().into_owned(), problem));
            }
            level.is_empty = false;
            match entry.entry_type.enum_value() {
                Ok(FileType::File) => {
                    entry.name = get_string(&path);
                    return Some(Found::File(entry));
                }
                Ok(FileType::Dir) => {
                    let entered = level.directory.open_child(&entry.name)
                        .and_then(|child| self.enter(child, path.clone()));
                    match entered {
                        Err(error) if error.kind() != std::io::ErrorKind::NotFound =>
                            return Some(Found::NotSent(get_string(&path), explain(&error.into(), Task::Read))),
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }
}

/// How much is listed at once.
pub(super) struct Limits {
    size: ListSize,
    enough: usize,
    files: usize,
    time: Duration,
}

impl Limits {
    /// Everything, for a computer that takes a list in one message only.
    pub(super) fn all() -> Self {
        Self { size: ListSize::default(), enough: usize::MAX, files: usize::MAX, time: Duration::MAX }
    }

    /// Waiting a second at the start is worth it, because the total of a usual folder is known then.
    pub(super) fn first_piece() -> Self { Self::piece(Duration::from_secs(1)) }

    pub(super) fn next_piece() -> Self { Self::piece(Duration::from_millis(250)) }

    fn piece(time: Duration) -> Self {
        Self { size: ListSize::default(), enough: 4 * 1024 * 1024, files: 10_000, time }
    }

    #[cfg(test)]
    pub(super) fn for_test(files: usize) -> Self {
        Self { files, ..Self::piece(Duration::from_secs(60)) }
    }

    #[cfg(test)]
    pub(super) fn of_size(limit: usize) -> Self {
        Self { size: ListSize { used: 0, limit }, ..Self::all() }
    }
}
