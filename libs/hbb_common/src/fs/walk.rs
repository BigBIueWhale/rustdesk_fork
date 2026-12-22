//! The files of a folder, found one after another while they are transferred.
//!
//! A whole drive has millions of files. If all were listed first, the first one would move after many
//! minutes, and both computers would hold the list in memory. So a transfer lists a piece, sends its
//! files, and goes on with the next piece. In memory are that piece and the names in the directories
//! that are open. What appears or disappears meanwhile is found or not, as in any copy of a folder that
//! is in use.
//!
//! Each directory gets the names under which the receiving system can store what is in it, and the walk
//! follows their order. So a name always has the same place, whatever else is in the folder, and an
//! interrupted transfer goes on at the name where it was. What is before that is not looked at again.

use super::{explain, get_string, Directory, FileEntry, FileType, Links, ListSize, ResultType, Task};
use crate::{message_proto::WindowsNames, path_style::{storable_paths, ChangedNames, PathStyle}};
use std::{
    collections::VecDeque,
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// A file with the name that the receiver gets, relative to the path. A single file has none.
#[derive(Debug)]
pub(super) struct FoundFile {
    pub(super) entry: FileEntry,
    /// Its path here, if that is another one.
    pub(super) here: Option<PathBuf>,
}

pub(super) enum Found {
    File(FoundFile),
    /// A directory in which nothing was found, as the receiver gets it.
    EmptyDirectory(String),
    /// Something that cannot be sent, and why.
    NotSent(String, String),
}

struct Name {
    /// How the receiver stores it.
    sent: String,
    /// How it stores it on a drive that refuses the same names as Windows, if that is another one.
    windows: Option<String>,
    here: OsString,
    is_directory: bool,
}

struct Level {
    directory: Directory,
    prefix: PathBuf,
    sent: String,
    windows: String,
    names: std::vec::IntoIter<Name>,
    is_empty: bool,
}

/// What is below a path. Links are followed only in what is sent, see `Links`.
pub(super) struct Walk {
    single: Option<FileEntry>,
    levels: Vec<Level>,
    include_hidden: bool,
    /// Whether what cannot be sent is reported as such, and not as a file.
    to_send: bool,
    links: Links,
    /// The systems of the sender and of the receiver, if the names are adapted here.
    styles: Option<(PathStyle, PathStyle)>,
    /// The names that lead from the directory `start_in` to the first file.
    start: VecDeque<String>,
    start_in: String,
    /// The folder on this way that is gone, with everything that was still to be sent of it.
    gone: Option<String>,
    changed_names: Option<ChangedNames>,
    windows_names: WindowsNames,
    changed_for_windows: Option<ChangedNames>,
}

impl std::fmt::Debug for Walk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Walk").field("levels", &self.levels.len()).finish()
    }
}

fn joined(directory: &str, name: &str) -> String {
    if directory.is_empty() { name.to_owned() } else { format!("{directory}/{name}") }
}

impl Walk {
    pub(super) fn new(path: &Path, include_hidden: bool, to_send: bool) -> ResultType<Self> {
        Self::starting(path, include_hidden, to_send, None, "")
    }

    /// Goes on at the file that the receiver calls `start`, or at the first one after it.
    pub(super) fn starting(path: &Path, include_hidden: bool, to_send: bool, styles: Option<(PathStyle, PathStyle)>,
        start: &str) -> ResultType<Self> {
        let mut walk = Self {
            single: None,
            levels: Vec::new(),
            include_hidden,
            to_send,
            links: if to_send { Links::new([path], include_hidden) } else { Links::default() },
            styles,
            start: start.split('/').filter(|name| !name.is_empty()).map(str::to_owned).collect(),
            start_in: String::new(),
            gone: None,
            changed_names: None,
            windows_names: Default::default(),
            changed_for_windows: None,
        };
        let found = std::fs::metadata(path)?;
        if found.is_file() {
            walk.single = Some(FileEntry {
                entry_type: FileType::File.into(),
                size: found.len(),
                modified_time: super::seconds_since_epoch(&found),
                ..Default::default()
            });
        } else {
            walk.enter(Directory::open(path)?, PathBuf::new(), String::new(), String::new())?;
        }
        Ok(walk)
    }

    fn names(&self, directory: &Directory) -> ResultType<Vec<Name>> {
        let found = directory.names()?;
        let mut names: Vec<_> = found.into_iter().map(|(here, is_directory)| {
            Name { sent: here.to_string_lossy().into_owned(), windows: None, here, is_directory }
        }).collect();
        if let Some((sender, receiver)) = self.styles {
            // All names of the directory are known here, so two of them cannot meet.
            let adapted = storable_paths(names.iter().map(|name| name.sent.as_str()), sender, receiver)?;
            if let Some((adapted, _)) = adapted {
                for (name, sent) in names.iter_mut().zip(adapted) { name.sent = sent; }
            }
            if (sender, receiver) == (PathStyle::Unix, PathStyle::Unix) {
                // The sender cannot know the drive. This also separates names that differ only in their case.
                let adapted = storable_paths(names.iter().map(|name| name.sent.as_str()), sender, PathStyle::Windows)?;
                if let Some((adapted, _)) = adapted {
                    for (name, windows) in names.iter_mut().zip(adapted) {
                        name.windows = Some(windows).filter(|windows| *windows != name.sent);
                    }
                }
            }
        }
        names.sort_unstable_by(|left, right| (&left.sent, &left.here).cmp(&(&right.sent, &right.here)));
        Ok(names)
    }

    fn enter(&mut self, directory: Directory, prefix: PathBuf, sent: String, windows: String) -> ResultType<()> {
        let mut names = self.names(&directory)?;
        if let Some(first) = self.start.pop_front() {
            let before = names.partition_point(|name| name.sent < first);
            names.drain(..before);
            self.start_in = joined(&sent, &first);
            // If it is gone, the walk goes on after its place.
            let is_here = names.first().map_or(false, |name| name.sent == first
                && (name.is_directory || self.to_send && directory.leads_to_folder(&name.here)));
            if !is_here { self.lose_start(); }
        }
        self.levels.push(Level { directory, prefix, sent, windows, names: names.into_iter(), is_empty: true });
        Ok(())
    }

    /// The first file cannot be reached. If only that file is gone, there is nothing to tell.
    fn lose_start(&mut self) {
        if self.start.is_empty() { return; }
        self.start.clear();
        self.gone = Some(self.start_in.clone());
    }

    /// The names that were changed since the last call.
    pub(super) fn take_changed_names(&mut self) -> Option<ChangedNames> { self.changed_names.take() }

    /// For what was found since the last call.
    pub(super) fn take_windows_names(&mut self) -> Option<WindowsNames> {
        let mut names = std::mem::take(&mut self.windows_names);
        names.changed_names = self.changed_for_windows.take().map(|changed| changed.to_message()).into();
        (!names.names.is_empty()).then_some(names)
    }

    fn note_windows_name(&mut self, sent: &str, windows: String) {
        if windows == sent { return; }
        self.windows_names.names.push(sent.to_owned());
        self.windows_names.stored.push(windows);
    }

    /// The next files, up to the limits, and whether there can be more. Everything else that was found on
    /// the way goes to `other`.
    pub(super) fn files(&mut self, limits: Limits, mut other: impl FnMut(Found)) -> ResultType<(Vec<FoundFile>, bool)> {
        let (started, mut size, mut files, mut others) = (Instant::now(), limits.size, Vec::new(), 0);
        let mut counted = 0;
        loop {
            for windows in &self.windows_names.stored[counted..] {
                size.add(windows)?;
                counted += 1;
            }
            if files.len() + others >= limits.files || others >= limits.others || size.used >= limits.enough
                || started.elapsed() >= limits.time {
                return Ok((files, true));
            }
            match self.next() {
                Some(Found::File(file)) => {
                    size.add(&file.entry.name)?;
                    files.push(file);
                }
                Some(found) => {
                    if let Found::EmptyDirectory(name) = &found { size.add(name)?; }
                    others += 1;
                    other(found);
                }
                None => return Ok((files, false)),
            }
        }
    }

    fn note_change(&mut self, name: &Name) {
        if let Some(windows) = &name.windows {
            let change = ChangedNames::new(&name.sent, windows);
            self.changed_for_windows = Some(match self.changed_for_windows.take() {
                Some(earlier) => earlier.and(Some(change)),
                None => change,
            });
        }
        let here = name.here.to_string_lossy();
        if here == name.sent.as_str() { return; }
        let change = ChangedNames::new(&here, &name.sent);
        self.changed_names = Some(match self.changed_names.take() {
            Some(earlier) => earlier.and(Some(change)),
            None => change,
        });
    }
}

impl Iterator for Walk {
    type Item = Found;

    fn next(&mut self) -> Option<Found> {
        if let Some(entry) = self.single.take() { return Some(Found::File(FoundFile { entry, here: None })); }
        loop {
            if let Some(folder) = self.gone.take().filter(|_| self.to_send) {
                return Some(Found::NotSent(folder, "this folder is gone".to_owned()));
            }
            let level = self.levels.last_mut()?;
            let Some(name) = level.names.next() else {
                let level = self.levels.pop()?;
                if level.is_empty {
                    self.note_windows_name(&level.sent, level.windows);
                    return Some(Found::EmptyDirectory(level.sent));
                }
                continue;
            };
            let Some((mut entry, problem)) = level.directory.examine(&name.here, name.is_directory, self.include_hidden) else {
                self.lose_start();
                continue;
            };
            let here = level.prefix.join(&entry.name);
            if let (Some(problem), true) = (problem, self.to_send) {
                self.start.clear();
                return Some(Found::NotSent(here.to_string_lossy().into_owned(), problem));
            }
            let is_link = matches!(entry.entry_type.enum_value(), Ok(FileType::FileLink | FileType::DirLink));
            if is_link && self.to_send {
                match self.links.follow(&level.directory.reach(OsStr::new("")), &level.directory.reach(&name.here)) {
                    Ok(found) if found.is_dir() => entry.entry_type = FileType::Dir.into(),
                    Ok(found) => {
                        entry.entry_type = FileType::File.into();
                        (entry.size, entry.modified_time) = (found.len(), super::seconds_since_epoch(&found));
                    }
                    Err(problem) => {
                        self.start.clear();
                        return Some(Found::NotSent(get_string(&here), problem));
                    }
                }
            }
            level.is_empty = false;
            // Without styles, the receiver gets the path in the form of this system.
            let sent = match self.styles {
                Some(_) => joined(&level.sent, &name.sent),
                None => get_string(&here),
            };
            let windows = joined(&level.windows, name.windows.as_ref().unwrap_or(&name.sent));
            match entry.entry_type.enum_value() {
                Ok(FileType::File) => {
                    self.lose_start();
                    self.note_change(&name);
                    if self.styles.is_some() { self.note_windows_name(&sent, windows); }
                    let is_same = Path::new(&sent) == here;
                    entry.name = sent;
                    return Some(Found::File(FoundFile { entry, here: (!is_same).then_some(here) }));
                }
                Ok(FileType::Dir) => {
                    let entered = level.directory.open_child(&entry.name, is_link).map_err(Into::into)
                        .and_then(|child| self.enter(child, here.clone(), sent, windows));
                    match entered {
                        Ok(()) => self.note_change(&name),
                        Err(error) if error.downcast_ref::<std::io::Error>()
                            .map_or(false, |error| error.kind() == std::io::ErrorKind::NotFound) => self.lose_start(),
                        Err(error) => {
                            self.start.clear();
                            return Some(Found::NotSent(get_string(&here), explain(&error, Task::Read)));
                        }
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
    /// Empty folders and what cannot be sent. The receiver makes the folders before it does anything else.
    others: usize,
    time: Duration,
}

impl Limits {
    /// Everything, for a computer that takes a list in one message only.
    pub(super) fn all() -> Self {
        Self { size: ListSize::default(), enough: usize::MAX, files: usize::MAX, others: usize::MAX, time: Duration::MAX }
    }

    /// Waiting a second at the start is worth it, because the total of a usual folder is known then.
    pub(super) fn first_piece() -> Self { Self::piece(Duration::from_secs(1)) }

    pub(super) fn next_piece() -> Self { Self::piece(Duration::from_millis(250)) }

    fn piece(time: Duration) -> Self {
        #[cfg(not(test))]
        let files = 10_000;
        #[cfg(test)]
        let files = super::tests::PIECE_FILES.load(std::sync::atomic::Ordering::SeqCst);
        Self { size: ListSize::default(), enough: 4 * 1024 * 1024, files, others: 1_000, time }
    }

    #[cfg(test)]
    pub(super) fn of_size(limit: usize) -> Self {
        Self { size: ListSize { used: 0, limit }, ..Self::all() }
    }
}
