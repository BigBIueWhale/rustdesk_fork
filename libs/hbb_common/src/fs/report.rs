//! What the user is told at the end of a transfer, and what an interrupted one remembers.

use serde_derive::{Deserialize, Serialize};
use std::collections::VecDeque;

/// The files of a job that were not transferred, and why. The others are.
#[derive(Debug, Default)]
pub(super) struct Report {
    failures: Vec<Failure>,
    length: usize,
    more: usize,
    /// Files that got another name than their own.
    renamed: String,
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

/// The most that a list may have. It has to fit into an error message, however many files there are.
const LIST: usize = 2048;

impl Report {
    pub(super) fn add(&mut self, file_num: i32, name: &str, reason: &str) {
        // Without a name, it is a list of the sender.
        let reason = if name.is_empty() { reason.chars().take(LIST).collect() } else { short(reason) };
        let failure = Failure { file_num, name: short(name), reason };
        // A file that is tried again after a lost connection fails again.
        if self.failures.iter().any(|known| known.name == failure.name && known.reason == failure.reason) { return; }
        if self.length > LIST {
            self.more += 1;
            return;
        }
        self.length += failure.name.len() + failure.reason.len() + 4;
        self.failures.push(failure);
    }

    /// Also tells it to the sender.
    pub(super) fn add_here(&mut self, file_num: i32, name: &str, reason: &str) {
        if self.untold.len() < 100 { self.untold.push((file_num, format!("{}: {}", short(name), short(reason)))); }
        self.add(file_num, name, reason);
    }

    pub(super) fn take_untold(&mut self) -> Vec<(i32, String)> { std::mem::take(&mut self.untold) }

    pub(super) fn rename(&mut self, name: &str, other: &str) {
        if self.renamed.len() > 1024 { return; }
        if !self.renamed.is_empty() { self.renamed.push_str("; "); }
        self.renamed.push_str(&format!("{} as \"{}\"", short(name), short(other)));
    }

    pub(super) fn append(&mut self, others: &Self) {
        for failure in &others.failures { self.add(failure.file_num, &failure.name, &failure.reason); }
        self.more += others.more;
    }

    /// What a later attempt that starts at this number does not find out again.
    pub(super) fn before(&self, file_num: i32) -> SavedReport {
        SavedReport {
            failures: self.failures.iter().filter(|failure| failure.file_num < file_num)
                .map(|failure| (failure.name.clone(), failure.reason.clone())).collect(),
            more: self.more,
            renamed: self.renamed.clone(),
        }
    }

    pub(super) fn restore(&mut self, saved: &SavedReport) {
        for (name, reason) in &saved.failures { self.add(-1, name, reason); }
        self.more += saved.more;
        self.renamed.push_str(&saved.renamed);
    }

    /// The files and the reasons, without an introduction.
    pub(super) fn list(&self) -> Option<String> {
        if self.failures.is_empty() { return None; }
        let failures: Vec<_> = self.failures.iter().map(|failure| {
            if failure.name.is_empty() { failure.reason.clone() } else { format!("{}: {}", failure.name, failure.reason) }
        }).collect();
        let more = if self.more > 0 { format!("; and {} more", self.more) } else { String::new() };
        Some(format!("{}{more}", failures.join("; ")))
    }

    pub(super) fn message(&self) -> Option<String> {
        let mut parts = Vec::new();
        if let Some(list) = self.list() { parts.push(format!("not transferred: {list}")); }
        if !self.renamed.is_empty() {
            parts.push(format!("saved under another name, because another file has got the name meanwhile: {}",
                self.renamed));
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
    const FILES: usize = super::receive::Group::FILES + 1;

    pub(super) fn push(&mut self, file_num: i32, name: String) {
        if self.0.len() == Self::FILES { self.0.pop_front(); }
        self.0.push_back((file_num, name));
    }

    /// The first file that may be missing, if there were that many.
    pub(super) fn first(&self) -> Option<&(i32, String)> {
        if self.0.len() < Self::FILES { return None; }
        self.0.front()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_of_the_sender_is_kept_whole_and_introduced_once() {
        let mut sender = Report::default();
        for file in 0..20 { sender.add(-1, &format!("folder/pipe {file}"), "it is a device, a pipe or a socket"); }
        let mut receiver = Report::default();
        receiver.add(-1, "", &sender.list().unwrap());
        receiver.add(3, "a:b", "the file name is not allowed on this drive");
        let message = receiver.message().unwrap();
        assert!(message.starts_with("not transferred: folder/pipe 0: it is"));
        assert_eq!(message.matches("not transferred").count(), 1);
        assert!(message.contains("folder/pipe 19: ") && message.ends_with("a:b: the file name is not allowed on this drive"));
        assert_eq!((Report::default().list(), Report::default().message()), (None, None));
    }
}
