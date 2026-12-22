//! Files that are announced before their turn.
//!
//! The content of files goes strictly in the order of their numbers. But the sender needs an answer for each: the
//! receiver may have the file already, or a part of it. If the sender asks only when it is the turn of the file, every
//! small file takes one way there and back. So it asks for some files ahead.
//!
//! The receiver only looks, changes nothing, and answers for each file: send it, leave it out, or ask at its turn. The
//! last answer stands for everything that is not plain: a question to the user, a part that can be continued, a fault. Then
//! it goes as if nobody had asked before.
//!
//! An answer is about the moment in which it was given. When the content comes, the receiver looks again. A file that has
//! appeared meanwhile stays, as one that appears while a file arrives.

use super::{report::Recent, FileDigest};
use crate::{bail, message_proto::*, ResultType};
use std::{collections::{BTreeMap, VecDeque}, convert::TryFrom};

/// So many files, and about so many bytes, are asked for ahead. It is what a fast line takes in a tenth of a second.
pub const MAX_FILES: usize = 256;
const MAX_BYTES: u64 = 16 << 20;
/// The receiver looks at the files of one message, or opens them, before it does anything else. Each open one has two
/// descriptors, and a process may have no more than 1024.
pub(super) const FILES_IN_A_MESSAGE: usize = super::receive::Group::FILES;
/// Files of this size share a message with others.
pub(super) const SMALL: u64 = 64 * 1024;

pub(super) type Answer = file_ahead_answers::Answer;

#[derive(Debug)]
struct Announced {
    file_num: i32,
    digest: FileDigest,
    answer: Option<Answer>,
}

/// What the sender has asked, from the current file on.
#[derive(Debug, Default)]
pub(super) struct Announcements {
    files: VecDeque<Announced>,
    /// The first file that has not been announced.
    next: i32,
    /// For each message without an answer: how many files it has, and which one was sent next then.
    on_the_way: VecDeque<(usize, i32)>,
    /// All files before this one have arrived.
    arrived: i32,
    /// The file that the receiver has named last as the first one that it has not saved.
    saved: Option<(i32, String)>,
}

impl Announcements {
    pub(super) fn new(first: i32) -> Self { Self { next: first, arrived: first, ..Default::default() } }

    pub(super) fn next(&self) -> i32 { self.next }

    /// `sent` is how much of the current file is on the line already.
    pub(super) fn has_room(&self, sent: u64) -> bool {
        let bytes = self.files.iter().fold(0u64, |sum, file| sum.saturating_add(file.digest.size));
        // Many small messages would be no better than none.
        self.files.len() + FILES_IN_A_MESSAGE <= MAX_FILES && bytes.saturating_sub(sent) < MAX_BYTES
    }

    /// Notes the files from `next` on. One without a digest cannot be read, and that is told at its turn. Returns what the
    /// receiver has to be asked.
    pub(super) fn announce(&mut self, current: i32, files: Vec<Option<FileDigest>>) -> Vec<AheadFile> {
        let mut asked = Vec::new();
        for digest in files {
            let file_num = self.next;
            self.next += 1;
            if let Some(FileDigest { size, modified }) = digest {
                asked.push(AheadFile { file_num, size, last_modified: modified, ..Default::default() });
            }
            let answer = if digest.is_some() { None } else { Some(Answer::AtItsTurn) };
            self.files.push_back(Announced { file_num, digest: digest.unwrap_or_default(), answer });
        }
        if !asked.is_empty() { self.on_the_way.push_back((asked.len(), current)); }
        asked
    }

    /// The answers come in the order of the questions, each for all files of one message.
    pub(super) fn answer(&mut self, answers: &FileAheadAnswers) -> ResultType<()> {
        let refused = || crate::anyhow::anyhow!("the other computer answered for files that were not announced");
        let (count, current) = *self.on_the_way.front().ok_or_else(refused)?;
        if answers.files.len() != count || answers.answers.len() != count { return Err(refused()); }
        let mut asked: Vec<_> = self.files.iter_mut().filter(|file| file.answer.is_none()).take(count).collect();
        if asked.len() != count || asked.iter().zip(&answers.files).any(|(file, file_num)| file.file_num != *file_num) {
            return Err(refused());
        }
        for (file, answer) in asked.iter_mut().zip(&answers.answers) {
            // A later version may know other answers.
            file.answer = Some(answer.enum_value().unwrap_or(Answer::AtItsTurn));
        }
        self.on_the_way.pop_front();
        self.arrived = self.arrived.max(current);
        Ok(())
    }

    pub(super) fn drop_before(&mut self, file_num: i32) {
        while self.files.front().map_or(false, |file| file.file_num < file_num) { self.files.pop_front(); }
        self.next = self.next.max(file_num);
    }

    fn get(&self, file_num: i32) -> Option<&Announced> {
        let first = self.files.front()?.file_num;
        self.files.get(usize::try_from(file_num.checked_sub(first)?).ok()?)
    }

    pub(super) fn awaits_answer(&self, file_num: i32) -> bool {
        self.get(file_num).map_or(false, |file| file.answer.is_none())
    }

    pub(super) fn is_unwanted(&self, file_num: i32) -> bool {
        self.get(file_num).map_or(false, |file| file.answer == Some(Answer::Skip))
    }

    /// The file as it was announced, if the receiver wants it without another question.
    pub(super) fn wanted(&self, file_num: i32) -> Option<FileDigest> {
        self.get(file_num).filter(|file| file.answer == Some(Answer::Send)).map(|file| file.digest)
    }

    /// The receiver has to be asked at the turn of this file.
    pub(super) fn ask_again(&mut self, file_num: i32) {
        if let Some(file) = self.files.iter_mut().find(|file| file.file_num == file_num) { file.answer = Some(Answer::AtItsTurn); }
    }

    /// The receiver has answered for this file at its turn, so it has everything before.
    pub(super) fn has_arrived(&mut self, file_num: i32) { self.arrived = self.arrived.max(file_num); }

    pub(super) fn has_saved(&mut self, file_num: i32, name: String) { self.saved = Some((file_num, name)); }

    /// Where a later attempt starts, if that is not the beginning of this one.
    pub(super) fn resume_point<'a>(&'a self, recent: &'a Recent) -> Option<&'a (i32, String)> {
        self.saved.iter().chain(recent.first_before(self.arrived)).max_by_key(|(file_num, _)| *file_num)
    }
}

/// What the receiver has answered, for files whose turn has not come.
#[derive(Clone, Copy, Debug)]
pub(super) struct Agreed {
    /// The file as the sender has announced it.
    pub(super) digest: FileDigest,
    pub(super) is_wanted: bool,
    /// There was no file with this name.
    pub(super) is_new: bool,
}

#[derive(Debug, Default)]
pub(super) struct Agreements {
    files: BTreeMap<i32, Agreed>,
    /// How many of them are wanted. The others are done with for the sender, and there are no more than the list has.
    wanted: usize,
    /// The first file that the sender can announce.
    next: i32,
}

impl Agreements {
    /// Checks the numbers of an announcement. `next` is the first file that has not come, and `end` that of the list.
    pub(super) fn admit(&mut self, files: &[AheadFile], next: i32, end: usize) -> ResultType<()> {
        if files.is_empty() || files.len() > FILES_IN_A_MESSAGE || self.wanted + files.len() > MAX_FILES {
            bail!("the other computer announced {} files at once", self.wanted + files.len());
        }
        let mut first = self.next.max(next);
        for file in files {
            if file.file_num < first || usize::try_from(file.file_num).map_or(true, |file_num| file_num >= end) {
                bail!("the other computer announced file {} out of turn", file.file_num);
            }
            first = file.file_num + 1;
        }
        self.next = first;
        Ok(())
    }

    pub(super) fn insert(&mut self, file_num: i32, agreed: Agreed) {
        self.wanted += usize::from(agreed.is_wanted);
        self.files.insert(file_num, agreed);
    }

    pub(super) fn is_empty(&self) -> bool { self.files.is_empty() }

    pub(super) fn wanted(&self, file_num: i32) -> Option<&Agreed> { self.files.get(&file_num).filter(|agreed| agreed.is_wanted) }

    pub(super) fn is_unwanted(&self, file_num: i32) -> bool {
        self.files.get(&file_num).map_or(false, |agreed| !agreed.is_wanted)
    }

    pub(super) fn remove(&mut self, file_num: i32) -> Option<Agreed> {
        let agreed = self.files.remove(&file_num)?;
        self.wanted -= usize::from(agreed.is_wanted);
        Some(agreed)
    }
}
