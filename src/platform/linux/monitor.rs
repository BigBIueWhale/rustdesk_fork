//! A Wayland desktop needs a monitor: without one, it has no picture, not even of the login screen.
//!
//! So while a viewer controls it and no monitor is connected, root tells the kernel to treat one
//! connector as connected. The desktop sees an ordinary new monitor. The kernel does not look any more
//! whether a real one is there, and many monitors seem unplugged while they are switched off. So this
//! must not last: it ends with the last viewer, with the service, and as soon as another monitor is there.

use hbb_common::log;
use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const CLASS: &str = "/sys/class/drm";
/// Which connectors get a description of a monitor from a file, and from which: `HDMI-A-1:edid/a.bin`,
/// several with commas, and the first one counts. An administrator may use this too. Our file in it
/// tells also a service that was started again which connector it has switched on.
const DESCRIPTIONS: &str = "/sys/module/drm/parameters/edid_firmware";
/// In the folder for firmware. The package brings it.
const DESCRIPTION: &str = "edid/rustdesk-monitor.bin";
/// A monitor that is switched off or plugged into another socket is gone for a moment.
const WAIT: Duration = Duration::from_secs(2);
/// A viewer comes back after a loss of the network, or after somebody has logged in.
const LINGER: Duration = Duration::from_secs(30);

pub(super) struct Monitor {
    without_since: Option<Instant>,
    /// When a viewer was there last, or the start of the service.
    watched: Instant,
    /// Where a real monitor has been, perhaps one that is only switched off now.
    seen: HashSet<String>,
    /// It did not work, for example without permission. Said once.
    failed: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
struct Connector {
    /// `card0-HDMI-A-1`
    folder: String,
    connected: bool,
}

impl Connector {
    /// `HDMI-A-1`
    fn name(&self) -> &str {
        self.folder.split_once('-').map_or("", |(_, name)| name)
    }

    fn card(&self) -> &str {
        self.folder.split_once('-').map_or("", |(card, _)| card)
    }
}

fn connectors(class: &Path) -> io::Result<Vec<Connector>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(class)? {
        let entry = entry?;
        // Cards have no such file, and connectors of a card that goes away lose it.
        let Ok(status) = fs::read_to_string(entry.path().join("status")) else {
            continue;
        };
        let Ok(folder) = entry.file_name().into_string() else {
            continue;
        };
        if !folder.contains("-Writeback-") {
            found.push(Connector { folder, connected: status.trim_end() == "connected" });
        }
    }
    found.sort_by(|a, b| a.folder.cmp(&b.folder));
    Ok(found)
}

/// The best one to switch on: where no monitor was seen, and the last of its kind, because a person
/// who connects one probably takes the first socket. DisplayPort asks the monitor things that nobody
/// would answer.
fn best<'a>(connectors: &'a [Connector], seen: &HashSet<String>) -> Option<&'a Connector> {
    let rank = |connector: &Connector| {
        ["Virtual-", "HDMI-", "DVI-", "VGA-", "DP-"].iter().position(|kind| connector.name().starts_with(kind))
    };
    let usable = connectors.iter().rev().filter(|connector| rank(connector).is_some());
    usable.min_by_key(|connector| (seen.contains(&connector.folder), rank(connector)))
}

fn is_ours(entry: &str) -> bool {
    entry.ends_with(&format!(":{DESCRIPTION}"))
}

/// The connector that a former step has switched on.
fn invented(connectors: &[Connector], descriptions: &str) -> Option<Connector> {
    let entry = descriptions.trim_end().split(',').find(|entry| is_ours(entry))?;
    let name = entry.split_once(':')?.0;
    connectors.iter().find(|connector| connector.name() == name).cloned()
}

/// What others have written stays.
fn without_ours(descriptions: &str) -> String {
    let entries: Vec<_> = descriptions.trim_end().split(',').filter(|entry| !is_ours(entry)).collect();
    entries.join(",")
}

fn with_ours(connector: &Connector, descriptions: &str) -> String {
    let ours = format!("{}:{DESCRIPTION}", connector.name());
    match without_ours(descriptions).as_str() {
        "" => ours,
        others => format!("{ours},{others}"),
    }
}

#[derive(Debug, PartialEq)]
enum Step {
    Nothing,
    SwitchOn(Connector),
    GiveBack(Connector),
}

/// `needed`: a viewer controls a Wayland desktop, or did a moment ago.
fn next_step(
    connectors: &[Connector],
    descriptions: &str,
    seen: &HashSet<String>,
    needed: bool,
    without_for: Duration,
) -> Step {
    let invented = invented(connectors, descriptions);
    let has_real = connectors.iter().any(|connector| connector.connected && Some(connector) != invented.as_ref());
    match invented {
        Some(connector) if has_real || !needed => Step::GiveBack(connector),
        None if needed && !has_real && without_for >= WAIT => {
            best(connectors, seen).cloned().map_or(Step::Nothing, Step::SwitchOn)
        }
        _ => Step::Nothing,
    }
}

/// Some drivers do not say it themselves. The rule of our package for udev makes this the message that
/// GNOME waits for.
fn announce(connector: &Connector) -> io::Result<()> {
    let mut id = fs::read_to_string("/proc/sys/kernel/random/uuid")?;
    id.truncate(id.trim_end().len());
    fs::write(Path::new(CLASS).join(connector.card()).join("uevent"), format!("change {id} RUSTDESK=1"))
}

fn set_status(connector: &Connector, status: &str) -> io::Result<()> {
    fs::write(Path::new(CLASS).join(&connector.folder).join("status"), status)
}

fn set_descriptions(text: &str) -> io::Result<()> {
    // An empty text would not be written at all.
    fs::write(DESCRIPTIONS, format!("{text}\0"))
}

fn give_back(connector: &Connector, descriptions: &str) -> io::Result<()> {
    log::info!("{} pretends no longer to have a monitor", connector.folder);
    set_descriptions(&without_ours(descriptions))?;
    // The kernel looks again what is really there.
    set_status(connector, "detect")?;
    announce(connector)
}

impl Monitor {
    pub(super) fn new() -> Self {
        Self { without_since: None, watched: Instant::now(), seen: HashSet::new(), failed: None }
    }

    /// From time to time, for each kind of desktop. `watched`: a viewer controls a Wayland desktop.
    pub(super) fn keep_one(&mut self, watched: bool) {
        if watched {
            self.watched = Instant::now();
        }
        match self.try_keep_one(watched) {
            Ok(()) => self.failed = None,
            Err(err) => {
                let err = err.to_string();
                if self.failed.as_ref() != Some(&err) {
                    log::error!("The connectors for monitors cannot be used: {err}");
                    self.failed = Some(err);
                }
            }
        }
    }

    fn try_keep_one(&mut self, watched: bool) -> io::Result<()> {
        let connectors = connectors(Path::new(CLASS))?;
        let descriptions = fs::read_to_string(DESCRIPTIONS).unwrap_or_default();
        let ours = invented(&connectors, &descriptions);
        let real = connectors.iter().filter(|connector| connector.connected && Some(*connector) != ours.as_ref());
        let before = self.seen.len();
        self.seen.extend(real.map(|connector| connector.folder.clone()));
        if self.seen.len() != before || connectors.iter().any(|connector| connector.connected) {
            self.without_since = None;
        }
        let without_for = self.without_since.get_or_insert_with(Instant::now).elapsed();
        // One that is there stays for a moment, but none is invented for somebody who has left.
        let needed = watched || ours.is_some() && self.watched.elapsed() < LINGER;
        match next_step(&connectors, &descriptions, &self.seen, needed, without_for) {
            Step::Nothing => Ok(()),
            Step::SwitchOn(connector) => {
                self.without_since = None;
                log::info!("No monitor is connected. {} pretends to have one", connector.folder);
                set_descriptions(&with_ours(&connector, &descriptions))?;
                set_status(&connector, "on")?;
                announce(&connector)
            }
            Step::GiveBack(connector) => give_back(&connector, &descriptions),
        }
    }

    /// At the end of the service.
    pub(super) fn end(&self) {
        let result = connectors(Path::new(CLASS)).and_then(|connectors| {
            let descriptions = fs::read_to_string(DESCRIPTIONS).unwrap_or_default();
            match invented(&connectors, &descriptions) {
                Some(connector) => give_back(&connector, &descriptions),
                None => Ok(()),
            }
        });
        if let Err(err) = result {
            log::error!("A connector still pretends to have a monitor: {err}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connector(folder: &str, connected: bool) -> Connector {
        Connector { folder: folder.to_owned(), connected }
    }

    #[test]
    fn one_is_invented_only_for_a_viewer_and_while_there_is_none() {
        let mut all = vec![
            connector("card0-DP-1", false),
            connector("card0-HDMI-A-1", false),
            connector("card0-HDMI-A-2", false),
            connector("card0-eDP-1", false),
        ];
        let nowhere = HashSet::new();
        let ours = format!("HDMI-A-2:{DESCRIPTION}\n");
        let step = |all: &[Connector], text: &str, needed| next_step(all, text, &nowhere, needed, WAIT);
        assert_eq!(step(&all, "", false), Step::Nothing);
        assert_eq!(next_step(&all, "", &nowhere, true, Duration::ZERO), Step::Nothing);
        assert_eq!(step(&all, "", true), Step::SwitchOn(all[2].clone()));
        // It counts as connected now.
        all[2].connected = true;
        assert_eq!(step(&all, &ours, true), Step::Nothing);
        assert_eq!(step(&all, &ours, false), Step::GiveBack(all[2].clone()));
        all[0].connected = true;
        assert_eq!(step(&all, &ours, true), Step::GiveBack(all[2].clone()));
        // Real ones.
        assert_eq!(step(&all, "", true), Step::Nothing);
        assert_eq!(step(&all, "HDMI-A-2:edid/other.bin", false), Step::Nothing);
        assert_eq!(step(&[], "", true), Step::Nothing);
    }

    #[test]
    fn a_monitor_that_is_only_switched_off_keeps_its_socket() {
        let all = [connector("card0-DP-1", false), connector("card0-HDMI-A-1", false)];
        let best = |seen: &[&str]| {
            let seen = seen.iter().map(|folder| folder.to_string()).collect();
            best(&all, &seen).unwrap().folder.clone()
        };
        assert_eq!(best(&[]), "card0-HDMI-A-1");
        assert_eq!(best(&["card0-HDMI-A-1"]), "card0-DP-1");
        // Better than no picture.
        assert_eq!(best(&["card0-HDMI-A-1", "card0-DP-1"]), "card0-HDMI-A-1");
    }

    #[test]
    fn descriptions_of_an_administrator_stay() {
        let hdmi = connector("card0-HDMI-A-1", true);
        for theirs in ["", "DP-1:edid/a.bin", "DP-1:edid/a.bin,edid/b.bin", "HDMI-A-1:edid/c.bin"] {
            let both = with_ours(&hdmi, &format!("{theirs}\n"));
            assert!(both.starts_with(&format!("HDMI-A-1:{DESCRIPTION}")), "{both}");
            assert_eq!(invented(&[hdmi.clone()], &both), Some(hdmi.clone()));
            assert_eq!(with_ours(&hdmi, &both), both);
            assert_eq!(without_ours(&format!("{both}\n")), theirs);
        }
    }
}
