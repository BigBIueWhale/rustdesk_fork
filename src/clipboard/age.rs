//! How long ago the clip on this computer was copied.
//!
//! When a session begins, both computers have a clip, and the newest one wins. The viewer decides, and nothing
//! may make it lose a newer clip to an older one of the host. No system says reliably when something was copied,
//! so each computer names the least and the most that it can be. The host counts with the most and the viewer
//! with the least: in doubt, the viewer keeps its clip.
//!
//! Clocks of two computers differ, so they tell each other ages. A clip keeps its age when it goes to another
//! computer. Otherwise it would be younger there, and would come back after each reconnect.
//!
//! This notes only when the clipboard changes. It never reads what is there.

use hbb_common::{
    connection_time::BootTime,
    message_proto::ClipAge,
};
use std::sync::{Mutex, MutexGuard};

/// How much older a clip has to be. It covers the way between two computers, on which a clip seems to get
/// younger.
const MARGIN: i64 = 5_000;
/// A program that ends takes its clip with it. Something that keeps clips puts it back within this time.
const TAKEOVER: i64 = 2_000;

/// Before everything that somebody has copied: a hundred years.
const LONG_AGO: i64 = -100 * 365 * 24 * 60 * 60 * 1_000;

/// When something was copied, in milliseconds of `now`. It can be before the start of this computer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Copied {
    /// Not before that, or `None` if nobody knows.
    earliest: Option<i64>,
    /// Not after that.
    latest: i64,
}

impl Copied {
    fn at(now: i64) -> Self {
        Self { earliest: Some(now), latest: now }
    }

    /// What another computer has said. Without an age, it was copied just now.
    fn told(age: Option<&ClipAge>, now: i64) -> Self {
        let before = |age: u64| now.saturating_sub(i64::try_from(age).unwrap_or(i64::MAX));
        match age {
            Some(age) => {
                let latest = before(age.at_least);
                Self { earliest: age.at_most.map(|age| before(age).min(latest)), latest }
            }
            None => Self::at(now),
        }
    }

    /// For another program of ours on this computer, which finds the clip when it begins.
    fn mark(&self) -> Vec<u8> {
        let times = [Some(self.latest), self.earliest].map(|time| time.map_or(i64::MAX, |time| time.max(LONG_AGO)));
        times.iter().flat_map(|time| time.to_le_bytes()).collect()
    }

    /// Windows may report more bytes than were stored. Some programs answer a request for any format with their
    /// text.
    fn from_mark(mark: &[u8], now: i64) -> Option<Self> {
        let time = |at: usize| Some(i64::from_le_bytes(mark.get(at..at + 8)?.try_into().ok()?));
        let (latest, earliest) = (time(0)?, time(8)?);
        let earliest = (earliest != i64::MAX).then_some(earliest);
        let is_time = (LONG_AGO..=now).contains(&latest)
            && earliest.map_or(true, |earliest| (LONG_AGO..=latest).contains(&earliest));
        is_time.then_some(Self { earliest, latest })
    }

    fn age(&self, now: i64) -> ClipAge {
        let since = |time: i64| u64::try_from(now.saturating_sub(time)).unwrap_or(0);
        ClipAge {
            at_least: since(self.latest),
            at_most: self.earliest.map(since),
            ..Default::default()
        }
    }

    /// Whether this is newer than `other` whatever is not known of the two.
    fn is_newer_than(&self, other: &Self) -> bool {
        self.earliest.is_some_and(|earliest| earliest > other.latest.saturating_add(MARGIN))
    }
}

/// What has happened to the clipboard.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Change {
    Copied,
    /// Another program of ours has put it there, and says when it was copied.
    Marked(Copied),
    /// We have put there what `brings` was about.
    Brought,
    /// Something that keeps clips has it now. It may be an earlier one from its history.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    TakenOver,
    /// Its program has ended, or has cleared the clipboard.
    Gone,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Clip {
    /// Nobody has looked.
    Unknown,
    /// Nothing is there. What was there last, and since when it is gone.
    Nothing(Option<(Copied, i64)>),
    There(Copied),
}

struct Watch {
    clip: Clip,
    /// What a session has brought and is still on its way to the clipboard.
    brought: Option<Copied>,
}

impl Watch {
    const fn new() -> Self {
        Self { clip: Clip::Unknown, brought: None }
    }

    /// The listener begins. `clip` says what it has found out about the clip that is there.
    fn begins(&mut self, clip: Clip) {
        self.clip = clip;
    }

    fn changed(&mut self, change: Change, now: i64) {
        let last = match self.clip {
            Clip::There(copied) => Some(copied),
            Clip::Nothing(Some((copied, gone))) if now.saturating_sub(gone) <= TAKEOVER => Some(copied),
            _ => None,
        };
        let is_kept = change == Change::TakenOver
            || change == Change::Copied && matches!(self.clip, Clip::Nothing(_)) && last.is_some();
        self.clip = match change {
            Change::Gone => Clip::Nothing(last.map(|copied| (copied, now))),
            // On Windows all programs of ours have the same mark, so another one can have put it there.
            Change::Brought => Clip::There(self.brought.take().unwrap_or(Copied::at(now))),
            // Perhaps it is not that one but a new copy, so it can be this young.
            Change::Marked(copied) => {
                // It can also be a password of ours, which only has the mark.
                self.brought = self.brought.filter(|brought| *brought != copied);
                Clip::There(copied)
            }
            _ if is_kept => {
                Clip::There(Copied { earliest: last.and_then(|copied| copied.earliest), latest: now })
            }
            _ => Clip::There(Copied::at(now)),
        };
    }

    fn brings(&mut self, copied: Copied) {
        self.brought = Some(copied);
    }

    /// The clip that is there, or will be in a moment.
    fn clip(&self) -> Clip {
        match (self.clip, self.brought) {
            (Clip::There(there), Some(coming)) if coming.latest < there.latest => self.clip,
            (_, Some(coming)) => Clip::There(coming),
            _ => self.clip,
        }
    }

    /// Whether this computer should take what the other one has. `None` stands for nothing there.
    fn wants(&self, other: Option<Copied>) -> bool {
        match (other, self.clip()) {
            (None, _) | (_, Clip::Unknown) => false,
            (Some(_), Clip::Nothing(_)) => true,
            (Some(other), Clip::There(own)) => other.is_newer_than(&own),
        }
    }
}

static WATCH: Mutex<Watch> = Mutex::new(Watch::new());

fn watch() -> MutexGuard<'static, Watch> {
    WATCH.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Milliseconds since this computer was started, also those in which it has slept. It is the same for all
/// programs, because a mark tells it to others.
fn now() -> i64 {
    BootTime::now().map_or(0, |now| i64::try_from(now.as_millis()).unwrap_or(i64::MAX))
}

/// The listener for changes begins. What is there now was copied at some time before.
pub(crate) fn begins() {
    let now = now();
    watch().begins(Clip::There(Copied { earliest: None, latest: now }));
}

/// The mark of the clip that we put on the clipboard now.
pub(crate) fn mark() -> Vec<u8> {
    let now = now();
    watch().brought.unwrap_or(Copied::at(now)).mark()
}

/// The mark of the clip that is there, for a program of ours that begins later.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub(crate) fn mark_of_clip() -> Option<Vec<u8>> {
    match watch().clip() {
        Clip::There(copied) => Some(copied.mark()),
        Clip::Nothing(_) | Clip::Unknown => None,
    }
}

/// What the mark of a clip says, unless it is something else.
pub(crate) fn of_mark(mark: &[u8]) -> Option<Copied> { Copied::from_mark(mark, now()) }

/// A program of ours has put the clip there that the listener has found, and has marked it. Returns whether that is so.
pub(crate) fn begins_with_mark(mark: &[u8]) -> bool {
    let Some(copied) = of_mark(mark) else { return false };
    watch().begins(Clip::There(copied));
    true
}

/// Nothing was there when the listener began.
pub(crate) fn begins_empty() {
    watch().begins(Clip::Nothing(None));
}

/// The owner of the clip that the listener has found has said when it was copied.
#[cfg(target_os = "linux")]
pub(crate) fn begins_with(at_least: u64, at_most: Option<u64>) {
    let age = ClipAge { at_least, at_most, ..Default::default() };
    let copied = Copied::told(Some(&age), now());
    watch().begins(Clip::There(copied));
}

/// The listener has ended, so changes go unnoticed.
pub(crate) fn ends() {
    watch().begins(Clip::Unknown);
}

pub(crate) fn changed(change: Change) {
    let now = now();
    let clip = {
        let mut watch = watch();
        watch.changed(change, now);
        watch.clip()
    };
    // Only times. They tell later why a clip has won.
    hbb_common::log::debug!("The clipboard has changed at {now}: {change:?}, so {clip:?}");
}

/// Whether we are about to put something there, so that a change can be our own.
pub(crate) fn is_coming() -> bool {
    watch().brought.is_some()
}

pub(crate) fn just_now() -> Copied { Copied::at(now()) }

/// Another computer announces a copy, and says how old it is unless it was made just now. Its clip can need
/// minutes to arrive, so this is the moment that counts.
pub(crate) fn announced(age: Option<&ClipAge>) -> Copied { Copied::told(age, now()) }

/// What we put on the clipboard next was copied then.
pub(crate) fn brings(copied: Copied) { watch().brings(copied); }

/// We take back what we have put there: the files of a session that has ended. What takes their place is no
/// copy of anybody, and everything else is newer.
pub(crate) fn withdraws() { watch().brings(Copied::at(LONG_AGO)); }

/// The age of the clip here if it was copied after `moment`.
pub(crate) fn of_clip_since(moment: &Copied) -> Option<ClipAge> {
    let now = now();
    match watch().clip() {
        Clip::There(copied) if copied.earliest.is_some_and(|earliest| earliest >= moment.latest) => Some(copied.age(now)),
        _ => None,
    }
}

/// The age of the clip on this computer, or `None` if nothing is there or nobody knows.
pub(crate) fn of_clip() -> Option<ClipAge> {
    let now = now();
    match watch().clip() {
        Clip::There(copied) => Some(copied.age(now)),
        Clip::Nothing(_) | Clip::Unknown => None,
    }
}

/// What the viewer says of its own clip when it asks for another one. Anything is newer than nothing.
pub(crate) fn of_own_clip() -> ClipAge {
    let now = now();
    match watch().clip() {
        Clip::There(copied) => copied.age(now),
        Clip::Nothing(_) => ClipAge { at_least: u64::MAX, ..Default::default() },
        Clip::Unknown => ClipAge::default(),
    }
}

/// A clip that the host has, and that was not copied just now.
#[derive(Clone, Copy, Debug)]
pub(crate) struct HostClip(Copied);

impl HostClip {
    /// `age` comes from the host. Returns `None` if this computer should keep its own clip.
    pub(crate) fn wanted(age: Option<&ClipAge>) -> Option<Self> {
        let host = Copied::told(Some(age?), now());
        watch().wants(Some(host)).then_some(Self(host))
    }

    /// The host brings it without having been asked.
    pub(crate) fn told(age: &ClipAge) -> Self { Self(announced(Some(age))) }

    /// Whether nothing newer was copied here meanwhile.
    pub(crate) fn is_still_wanted(&self) -> bool {
        watch().wants(Some(self.0))
    }

    pub(crate) fn copied(&self) -> Copied { self.0 }

    pub(crate) fn age(&self) -> ClipAge {
        self.0.age(now())
    }

    /// Whether the user has not been told of this clip of `host` yet. It can come again after a reconnect.
    pub(crate) fn is_new_to_user(&self, host: &str) -> bool {
        static TOLD: Mutex<Vec<(String, Copied)>> = Mutex::new(Vec::new());
        let mut told = TOLD.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let is_known = told.iter().any(|(name, copied)| {
            name == host && copied.latest.abs_diff(self.0.latest) <= MARGIN as u64
        });
        told.retain(|(name, _)| name != host);
        told.push((host.to_owned(), self.0));
        !is_known
    }
}

/// "40 minutes", or `None` if nobody knows or it was just now.
pub(crate) fn in_words(age: &ClipAge) -> Option<String> {
    let minutes = age.at_most? / 60_000;
    let (count, unit) = match minutes {
        0 => return None,
        1..=119 => (minutes, "minute"),
        120..=2879 => (minutes / 60, "hour"),
        _ => (minutes / (60 * 24), "day"),
    };
    Some(format!("{count} {unit}{}", if count == 1 { "" } else { "s" }))
}

/// Sets what the listener knows. The state belongs to the process, so tests that use it take turns.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    fn set(clip: Clip) { *watch() = Watch { clip, brought: None }; }

    pub(crate) fn copied(age: i64) { set(Clip::There(Copied::at(now() - age))); }

    /// The listener has begun that long ago, and something was there.
    pub(crate) fn there_for(age: i64) { set(Clip::There(Copied { earliest: None, latest: now() - age })); }

    pub(crate) fn nothing() { set(Clip::Nothing(None)); }

    pub(crate) fn unknown() { set(Clip::Unknown); }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: i64 = 60_000;
    const HOUR: i64 = 60 * MINUTE;

    fn there(clip: Clip) -> Watch {
        Watch { clip, brought: None }
    }

    fn copied(at: i64) -> Watch {
        there(Clip::There(Copied::at(at)))
    }

    /// Whether a viewer takes the clip of a host at login. The clocks of the two have nothing in common, and
    /// the answer needs `delay` to arrive.
    fn takes(viewer: &Watch, host: &Watch, now: i64, delay: i64) -> bool {
        const OTHER_CLOCK: i64 = 77 * HOUR;
        let told = match host.clip() {
            Clip::There(copied) => Some(copied.age(now)),
            _ => None,
        };
        // As it is on the wire.
        use hbb_common::protobuf::Message;
        let told = told.map(|age| ClipAge::parse_from_bytes(&age.write_to_bytes().unwrap()).unwrap());
        let mut viewer = Watch { clip: viewer.clip, brought: viewer.brought };
        let shift = |copied: &mut Copied| {
            copied.latest += OTHER_CLOCK;
            copied.earliest = copied.earliest.map(|time| time + OTHER_CLOCK);
        };
        if let Clip::There(copied) = &mut viewer.clip { shift(copied); }
        if let Some(copied) = &mut viewer.brought { shift(copied); }
        viewer.wants(told.map(|age| Copied::told(Some(&age), now + OTHER_CLOCK + delay)))
    }

    #[test]
    fn the_newest_copy_wins_when_a_session_begins() {
        let now = 10 * HOUR;
        // Copied at the office, and at home before or after that.
        assert!(takes(&copied(HOUR), &copied(9 * HOUR), now, 200));
        assert!(!takes(&copied(9 * HOUR), &copied(HOUR), now, 200));
        // Nothing can be lost at home, however old the other one is.
        for nothing in [Clip::Nothing(None), Clip::Nothing(Some((Copied::at(HOUR), HOUR)))] {
            assert!(takes(&there(nothing), &copied(HOUR), now, 200));
            assert!(takes(&there(nothing), &there(Clip::There(Copied { earliest: None, latest: HOUR })), now, 200));
            assert!(!takes(&copied(HOUR), &there(nothing), now, 200));
            assert!(!takes(&there(nothing), &there(nothing), now, 200));
        }
    }

    /// Our window for passwords marks what it copies, but not as brought.
    #[test]
    fn a_password_of_ours_is_new_at_once_and_gone_when_it_is_cleared() {
        let mut watch = copied(HOUR);
        let password = Copied::at(3 * HOUR);
        watch.brings(password);
        assert_eq!(watch.clip(), Clip::There(password));
        watch.changed(Change::Marked(password), 3 * HOUR + 1);
        assert_eq!(watch.clip(), Clip::There(password));
        watch.changed(Change::Gone, 3 * HOUR + 2);
        assert!(matches!(watch.clip(), Clip::Nothing(_)));
        // Something that another program of ours has marked says nothing about what comes here.
        watch.brings(password);
        watch.changed(Change::Marked(Copied::at(HOUR)), 3 * HOUR + 3);
        assert_eq!(watch.clip(), Clip::There(password));
    }

    #[test]
    fn in_doubt_the_viewer_keeps_its_clip() {
        let now = 10 * HOUR;
        let since_start = |start| there(Clip::There(Copied { earliest: None, latest: start }));
        // The host does not know how old its clip is.
        assert!(!takes(&copied(HOUR), &since_start(9 * HOUR), now, 200));
        // The viewer has begun after its copy. It knows only that the clip is not younger than that.
        assert!(!takes(&since_start(9 * HOUR), &copied(8 * HOUR), now, 200));
        assert!(takes(&since_start(HOUR), &copied(8 * HOUR), now, 200));
        // Nobody listens on one of them.
        assert!(!takes(&there(Clip::Unknown), &copied(9 * HOUR), now, 200));
        assert!(!takes(&copied(HOUR), &there(Clip::Unknown), now, 200));
        // They are as good as equal.
        for apart in [-MARGIN, 0, MARGIN] { assert!(!takes(&copied(HOUR), &copied(HOUR + apart), now, 0)); }
    }

    #[test]
    fn a_clip_keeps_its_age_on_its_way() {
        // Copied at home after one hour, taken to the host after two, and the session begins again after three.
        let home = copied(HOUR);
        let mut host = copied(HOUR / 2);
        host.brings(Copied::told(Some(&Copied::at(HOUR).age(2 * HOUR)), 2 * HOUR + 900));
        // Before it is on the clipboard, and then.
        assert!(!takes(&home, &host, 3 * HOUR, 900));
        host.changed(Change::Brought, 2 * HOUR + 5 * MINUTE);
        assert!(!takes(&home, &host, 3 * HOUR, 900) && !takes(&host, &home, 3 * HOUR, 900));
        // Meanwhile something else was copied at one of them.
        let mut newer = copied(0);
        newer.changed(Change::Copied, 2 * HOUR + 10 * MINUTE);
        assert!(takes(&home, &newer, 3 * HOUR, 900) && !takes(&newer, &host, 3 * HOUR, 900));
        // From a first host to the viewer, and not on to a second one that has something newer.
        let mut viewer = copied(0);
        viewer.brings(Copied::told(Some(&Copied::at(HOUR).age(3 * HOUR)), 3 * HOUR));
        viewer.changed(Change::Brought, 3 * HOUR);
        assert!(takes(&viewer, &newer, 3 * HOUR, 200));
    }

    #[test]
    fn a_clip_that_was_withdrawn_is_asked_for_again() {
        // The network is gone, and the viewer takes the files of the host from its clipboard.
        let mut viewer = copied(0);
        viewer.brings(Copied::at(HOUR));
        viewer.changed(Change::Brought, 2 * HOUR);
        assert!(!takes(&viewer, &copied(HOUR), 3 * HOUR, 200));
        viewer.changed(Change::Gone, 3 * HOUR);
        assert!(takes(&viewer, &copied(HOUR), 3 * HOUR, 200));
    }

    /// The viewer on a computer brings and withdraws clips, and the host on the same one hears of a change.
    #[test]
    fn what_another_program_of_ours_puts_there_is_no_new_copy() {
        let now = 10 * HOUR;
        let mut watch = copied(HOUR);
        watch.changed(Change::Marked(Copied::at(2 * HOUR)), 9 * HOUR);
        assert_eq!(watch.clip(), Clip::There(Copied::at(2 * HOUR)));
        assert!(!takes(&copied(3 * HOUR), &watch, now, 200) && takes(&watch, &copied(3 * HOUR), now, 200));
        watch.changed(Change::Marked(Copied::at(LONG_AGO)), 9 * HOUR);
        assert!(!takes(&copied(HOUR), &watch, now, 200));
    }

    #[test]
    fn files_that_are_taken_back_are_older_than_everything() {
        let now = 10 * HOUR;
        let withdrawn = || {
            let mut watch = copied(9 * HOUR);
            watch.brings(Copied::at(LONG_AGO));
            watch.changed(Change::Brought, now);
            watch
        };
        // The network was gone. The viewer comes back for the files, also if they are older than its computer is up.
        for at in [HOUR, -30 * HOUR] {
            assert!(takes(&withdrawn(), &copied(at), now, 200));
            // A host does not offer what is left, and gets the clip of the viewer.
            assert!(!takes(&copied(at), &withdrawn(), now, 200));
        }
    }

    #[test]
    fn only_what_is_on_its_way_can_be_ours() {
        let mut watch = copied(0);
        watch.brings(Copied::at(HOUR));
        watch.changed(Change::Brought, 2 * HOUR);
        assert_eq!(watch.clip(), Clip::There(Copied::at(HOUR)));
        // Another program of ours on this computer has put something there.
        watch.changed(Change::Brought, 3 * HOUR);
        assert_eq!(watch.clip(), Clip::There(Copied::at(3 * HOUR)));
    }

    #[test]
    fn the_user_is_told_of_a_clip_once() {
        let clip = |at| HostClip(Copied::at(at));
        assert!(clip(HOUR).is_new_to_user("office") && clip(HOUR).is_new_to_user("server"));
        assert!(!clip(HOUR + 300).is_new_to_user("office") && !clip(HOUR).is_new_to_user("server"));
        assert!(clip(2 * HOUR).is_new_to_user("office") && !clip(2 * HOUR).is_new_to_user("office"));
    }

    /// Each session of a viewer can be a program of its own.
    #[test]
    fn another_program_of_ours_learns_the_age_from_the_mark() {
        for copied in [Copied::at(HOUR), Copied::at(LONG_AGO), Copied { earliest: None, latest: 2 * HOUR },
            Copied { earliest: Some(-HOUR), latest: HOUR }]
        {
            let mut mark = copied.mark();
            assert_eq!(Copied::from_mark(&mark, 3 * HOUR), Some(copied));
            mark.extend([0; 16]);
            assert_eq!(Copied::from_mark(&mark, 3 * HOUR), Some(copied));
            // From another start of the computer, or cut off.
            assert_eq!(Copied::from_mark(&mark, LONG_AGO - 1), None);
            assert_eq!(Copied::from_mark(&mark[..15], 3 * HOUR), None);
        }
        for other in [&b""[..], b"a text that has more than sixteen bytes", b"1234567890123456"] {
            assert_eq!(Copied::from_mark(other, 3 * HOUR), None);
        }
        // Another computer can name any age.
        let mark = Copied::told(Some(&ClipAge { at_least: u64::MAX, ..Default::default() }), HOUR).mark();
        assert_eq!(Copied::from_mark(&mark, HOUR), Some(Copied { earliest: None, latest: LONG_AGO }));
    }

    #[test]
    fn who_keeps_a_clip_does_not_make_it_younger() {
        let now = 10 * HOUR;
        let age = |watch: &Watch| match watch.clip() {
            Clip::There(copied) => copied.age(now),
            clip => panic!("{clip:?}"),
        };
        // Its program ends, and the desktop puts it back.
        let mut kept = copied(HOUR);
        kept.changed(Change::Gone, 9 * HOUR);
        assert_eq!(kept.clip, Clip::Nothing(Some((Copied::at(HOUR), 9 * HOUR))));
        kept.changed(Change::Copied, 9 * HOUR + 300);
        assert_eq!(age(&kept).at_most, Some(9 * HOUR as u64));
        // As far as this computer knows, it can also be a new copy.
        assert_eq!(age(&kept).at_least, HOUR as u64 - 300);
        // A manager that takes it at once does the same.
        let mut managed = copied(HOUR);
        managed.changed(Change::TakenOver, 9 * HOUR);
        assert_eq!((age(&managed).at_most, age(&managed).at_least), (Some(9 * HOUR as u64), HOUR as u64));
        // Somebody copies something later.
        for watch in [&mut kept, &mut managed] {
            watch.changed(Change::Copied, 9 * HOUR + MINUTE);
            assert_eq!(age(watch).at_most, Some((HOUR - MINUTE) as u64));
        }
        let mut cleared = copied(HOUR);
        cleared.changed(Change::Gone, 2 * HOUR);
        cleared.changed(Change::Copied, 2 * HOUR + TAKEOVER + 1);
        assert_eq!(age(&cleared).at_most, Some((8 * HOUR - TAKEOVER - 1) as u64));
        // What was there before the listener began stays unknown.
        let mut unknown = there(Clip::There(Copied { earliest: None, latest: HOUR }));
        unknown.changed(Change::TakenOver, 2 * HOUR);
        assert_eq!(age(&unknown).at_most, None);
    }

    #[test]
    fn a_hostile_age_does_no_harm() {
        let now = HOUR;
        for (at_least, at_most) in [(0, Some(u64::MAX)), (u64::MAX, Some(0)), (u64::MAX, None), (u64::MAX, Some(u64::MAX))] {
            let copied = Copied::told(Some(&ClipAge { at_least, at_most, ..Default::default() }), now);
            assert!(copied.earliest.map_or(true, |earliest| earliest <= copied.latest) && copied.latest <= now);
            copied.age(i64::MAX);
            copied.is_newer_than(&copied);
        }
    }

    #[test]
    fn an_age_is_told_in_words() {
        let words = |minutes: u64| in_words(&ClipAge { at_most: Some(minutes * 60_000), ..Default::default() });
        for (minutes, expected) in [(1, "1 minute"), (40, "40 minutes"), (119, "119 minutes"), (120, "2 hours"),
            (47 * 60, "47 hours"), (48 * 60, "2 days")] {
            assert_eq!(words(minutes).as_deref(), Some(expected));
        }
        assert_eq!((words(0), in_words(&ClipAge::default())), (None, None));
    }
}
