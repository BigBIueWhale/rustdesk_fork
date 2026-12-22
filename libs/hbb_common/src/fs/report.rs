//! What the user is told at the end of a transfer, and what an interrupted one remembers.

use serde_derive::{Deserialize, Serialize};
use std::collections::VecDeque;

/// The files of a job that were not transferred, and why. The others are.
#[derive(Debug, Default)]
pub(super) struct Report {
    failures: Vec<Failure>,
    length: usize,
    more: usize,
    /// Files that got another name than their own, by their numbers.
    renamed: Vec<(i32, String)>,
    /// Failures that the other computer does not know yet. It needs them if the connection is lost.
    untold: Vec<(i32, String)>,
}

#[derive(Debug)]
struct Failure {
    /// The number that the file had, or the one of a file before it.
    file_num: i32,
    name: String,
    reason: String,
}

fn short(text: &str) -> String { text.chars().take(150).collect() }

/// One failure for a computer that knows it only as this text.
pub(super) fn line(name: &str, reason: &str) -> String {
    if name.is_empty() { short(reason) } else { format!("{}: {}", short(name), short(reason)) }
}

/// Senders of earlier versions have put all of their failures into one text.
const NOT_TRANSFERRED: &str = "not transferred: ";
/// The receiver tells a new name like a failure, but it is none.
const RENAMED: &str = "saved under another name, because another file has got the name meanwhile: ";

impl Report {
    pub(super) fn add(&mut self, file_num: i32, name: &str, reason: &str) {
        let failure = if name.is_empty() {
            let line = reason.strip_prefix(NOT_TRANSFERRED).unwrap_or(reason);
            Failure { file_num, name: String::new(), reason: line.chars().take(302).collect() }
        } else {
            Failure { file_num, name: short(name), reason: short(reason) }
        };
        // A file that is tried again after a lost connection fails again.
        if self.failures.iter().any(|known| known.name == failure.name && known.reason == failure.reason) { return; }
        // The text has to fit into an error message, however many files there are.
        if self.length > 2048 {
            self.more += 1;
            return;
        }
        self.length += failure.name.len() + failure.reason.len() + 4;
        self.failures.push(failure);
    }

    /// Also tells it to the sender.
    pub(super) fn add_here(&mut self, file_num: i32, name: &str, reason: &str) {
        if self.untold.len() < 100 { self.untold.push((file_num, line(name, reason))); }
        self.add(file_num, name, reason);
    }

    pub(super) fn take_untold(&mut self) -> Vec<(i32, String)> { std::mem::take(&mut self.untold) }

    /// Also tells it to the sender, because the connection may be lost before the end.
    pub(super) fn rename(&mut self, file_num: i32, name: &str, other: &str) {
        let renamed = format!("{} as \"{}\"", short(name), short(other));
        if self.untold.len() < 100 { self.untold.push((file_num, format!("{RENAMED}{renamed}"))); }
        self.add_renamed(file_num, renamed);
    }

    fn add_renamed(&mut self, file_num: i32, renamed: String) {
        if renamed.is_empty() || self.renamed.iter().any(|(_, known)| *known == renamed)
            || self.renamed.iter().map(|(_, known)| known.len()).sum::<usize>() > 1024 { return; }
        self.renamed.push((file_num, renamed));
    }

    /// What the receiver has told about a file.
    pub(super) fn add_told(&mut self, file_num: i32, told: &str) {
        match told.strip_prefix(RENAMED) {
            Some(renamed) => self.add_renamed(file_num, renamed.chars().take(320).collect()),
            None => self.add(file_num, "", told),
        }
    }

    /// What has happened before the file with this number.
    pub(super) fn before(&self, file_num: i32) -> SavedReport {
        let renamed = self.renamed.iter().filter(|(number, _)| *number < file_num);
        self.saved_with(file_num, renamed)
    }

    /// What a later attempt that starts at this number does not find out again. A file that has got another name keeps
    /// it.
    pub(super) fn saved(&self, file_num: i32) -> SavedReport { self.saved_with(file_num, self.renamed.iter()) }

    fn saved_with<'a>(&self, file_num: i32, renamed: impl Iterator<Item = &'a (i32, String)>) -> SavedReport {
        SavedReport {
            failures: self.failures.iter().filter(|failure| failure.file_num < file_num)
                .map(|failure| (failure.name.clone(), failure.reason.clone())).collect(),
            more: self.more,
            renamed: renamed.map(|(_, renamed)| renamed.as_str()).collect::<Vec<_>>().join("; "),
        }
    }

    pub(super) fn restore(&mut self, saved: &SavedReport) {
        for (name, reason) in &saved.failures { self.add(-1, name, reason); }
        self.more += saved.more;
        self.add_renamed(-1, saved.renamed.clone());
    }

    pub(super) fn message(&self) -> Option<String> {
        let mut parts = Vec::new();
        if !self.failures.is_empty() {
            let failures: Vec<_> = self.failures.iter().map(|failure| {
                if failure.name.is_empty() { failure.reason.clone() } else { format!("{}: {}", failure.name, failure.reason) }
            }).collect();
            let more = if self.more > 0 { format!("; and {} more", self.more) } else { String::new() };
            parts.push(format!("{NOT_TRANSFERRED}{}{more}", failures.join("; ")));
        }
        if !self.renamed.is_empty() {
            let renamed: Vec<_> = self.renamed.iter().map(|(_, renamed)| renamed.as_str()).collect();
            parts.push(format!("{RENAMED}{}", renamed.join("; ")));
        }
        (!parts.is_empty()).then(|| parts.join(". "))
    }
}

/// The part of a report that is saved with an interrupted transfer.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedReport {
    failures: Vec<(String, String)>,
    more: usize,
    renamed: String,
}

impl SavedReport {
    /// What a finished job tells, if an earlier part of it had failures already.
    pub fn with(&self, message: Option<String>) -> Option<String> {
        let mut report = Report::default();
        report.restore(self);
        match (report.message(), message) {
            (Some(earlier), Some(message)) if message != earlier => Some(format!("{earlier}. {message}")),
            (earlier, message) => earlier.or(message),
        }
    }
}

/// The last files that have arrived. The receiver saves some files together, see `Group`, and the sender
/// does not know whether the last one has arrived. So a later attempt goes back as far as this.
#[derive(Debug, Default)]
pub(super) struct Recent(VecDeque<(i32, String)>);

impl Recent {
    pub(super) const FILES: usize = super::receive::Group::FILES + 1;
    /// A sender that asks ahead learns later what has arrived.
    const KEPT: usize = Self::FILES + super::ahead::MAX_FILES + 1;

    pub(super) fn push(&mut self, file_num: i32, name: String) {
        if self.0.len() == Self::KEPT { self.0.pop_front(); }
        self.0.push_back((file_num, name));
    }

    /// The first file that may be missing, if there were that many.
    pub(super) fn first(&self) -> Option<&(i32, String)> { self.0.get(self.0.len().checked_sub(Self::FILES)?) }

    pub(super) fn get(&self, file_num: i32) -> Option<&(i32, String)> { self.0.iter().find(|(known, _)| *known == file_num) }

    /// The first file that may be missing, if all that were sent before this number have arrived. Files that the receiver did
    /// not want do not count, because it saves nothing for them.
    pub(super) fn first_before(&self, file_num: i32) -> Option<&(i32, String)> {
        let arrived = self.0.partition_point(|(known, _)| *known < file_num);
        if arrived == 0 || arrived < Self::FILES && self.0.len() == Self::KEPT { return None; }
        self.0.get(arrived.saturating_sub(Self::FILES))
    }
}
