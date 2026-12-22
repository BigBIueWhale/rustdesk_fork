//! Where the links in a copied folder lead.
//!
//! A copy of a link would lead nowhere on the other computer. So the owner gets what it leads to, wherever
//! that is. A folder is copied once: a link is not followed if its folder is copied anyway, or if it leads
//! back to a folder around it. Some folders would have no end otherwise. One of wine has a link to the whole
//! system, and in one of pnpm each package has links to others.

use super::{explain_io, is_hidden, words, Task};
use std::{collections::HashSet, io::ErrorKind, path::{Path, PathBuf}};

#[derive(Default)]
pub struct Links {
    /// Where the copied folders are, without any link on the way.
    copied: HashSet<PathBuf>,
    include_hidden: bool,
}

impl Links {
    /// For a copy of the items `chosen`.
    pub fn new<'a>(chosen: impl IntoIterator<Item = &'a Path>, include_hidden: bool) -> Self {
        Self { copied: chosen.into_iter().filter_map(|path| path.canonicalize().ok()).collect(), include_hidden }
    }

    /// The file or the folder to which `link` in `folder` leads, or why it is not copied.
    pub fn follow(&mut self, folder: &Path, link: &Path) -> Result<std::fs::Metadata, String> {
        let found = std::fs::metadata(link).map_err(|error| {
            #[cfg(unix)]
            let is_circle = error.raw_os_error() == Some(crate::libc::ELOOP);
            #[cfg(not(unix))]
            let is_circle = false;
            if is_circle || error.kind() == ErrorKind::NotFound { return "this link leads nowhere".to_owned(); }
            explain_io(&error, Task::Read)
        })?;
        if found.is_file() { return Ok(found); }
        if !found.is_dir() { return Err(words::DEVICE.to_owned()); }
        let place = |path: &Path| path.canonicalize().map_err(|error| explain_io(&error, Task::Read));
        let target = place(link)?;
        if place(folder)?.starts_with(&target) { return Err("this link leads to a folder that it is in".to_owned()); }
        for copied in target.ancestors().filter(|folder| self.copied.contains(*folder)) {
            if !self.include_hidden && has_hidden(copied, &target) { continue; }
            let shown = copied.parent().and_then(|around| target.strip_prefix(around).ok()).unwrap_or(&target);
            return Err(format!("this link leads to \"{}\", which is copied itself", shown.display()));
        }
        self.copied.insert(target);
        Ok(found)
    }
}

/// Whether something on the way from `folder` down to `target` is left out as hidden.
fn has_hidden(folder: &Path, target: &Path) -> bool {
    target.ancestors().take_while(|path| *path != folder).any(|path| {
        path.file_name().map_or(false, |name| is_hidden(name, std::fs::symlink_metadata(path).ok().as_ref()))
    })
}
