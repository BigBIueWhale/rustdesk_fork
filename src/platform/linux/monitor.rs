//! A Wayland desktop needs a monitor: without one, it has no picture, not even of the login screen.
//!
//! So when none is connected, root tells the kernel to treat one connector as connected. The desktop
//! sees an ordinary new monitor. As soon as a real one is connected, the invented one goes away.

use hbb_common::log;
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const CLASS: &str = "/sys/class/drm";
/// Which connectors get a description of a monitor from a file, and from which. Our file in it tells
/// also a service that was started again which connector it has switched on.
const DESCRIPTIONS: &str = "/sys/module/drm/parameters/edid_firmware";
/// In the folder for firmware. The package brings it.
const DESCRIPTION: &str = "edid/rustdesk-monitor.bin";
/// A monitor that is switched off or plugged into another socket is gone for a moment.
const WAIT: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(super) struct Monitor {
    without_since: Option<Instant>,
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

/// The best one to switch on. A person who connects a monitor later probably takes the first socket, so
/// this is the last of its kind. DisplayPort asks the monitor things that nobody would answer.
fn best(connectors: &[Connector]) -> Option<&Connector> {
    let rank = |connector: &Connector| {
        ["Virtual-", "HDMI-", "DVI-", "VGA-", "DP-"].iter().position(|kind| connector.name().starts_with(kind))
    };
    let usable = connectors.iter().rev().filter(|connector| rank(connector).is_some());
    usable.min_by_key(|connector| rank(connector))
}

/// The connector that a former step has switched on.
fn invented(connectors: &[Connector], descriptions: &str) -> Option<Connector> {
    let (name, file) = descriptions.trim_end().split_once(':')?;
    if file != DESCRIPTION {
        return None;
    }
    connectors.iter().find(|connector| connector.name() == name).cloned()
}

#[derive(Debug, PartialEq)]
enum Step {
    Nothing,
    SwitchOn(Connector),
    GiveBack(Connector),
}

fn next_step(connectors: &[Connector], descriptions: &str, without_for: Duration) -> Step {
    let invented = invented(connectors, descriptions);
    let has_real = connectors.iter().any(|connector| connector.connected && Some(connector) != invented.as_ref());
    match (invented, has_real) {
        (Some(connector), true) => Step::GiveBack(connector),
        (None, false) if without_for >= WAIT => best(connectors).cloned().map_or(Step::Nothing, Step::SwitchOn),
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

impl Monitor {
    /// From time to time while a Wayland desktop is there.
    pub(super) fn keep_one(&mut self) {
        match self.try_keep_one() {
            Ok(()) => self.failed = None,
            Err(err) => {
                let err = err.to_string();
                if self.failed.as_ref() != Some(&err) {
                    log::error!("A computer without a monitor shows nothing now: {err}");
                    self.failed = Some(err);
                }
            }
        }
    }

    fn try_keep_one(&mut self) -> io::Result<()> {
        let connectors = connectors(Path::new(CLASS))?;
        if connectors.iter().any(|connector| connector.connected) {
            self.without_since = None;
        }
        let without_for = self.without_since.get_or_insert_with(Instant::now).elapsed();
        let descriptions = fs::read_to_string(DESCRIPTIONS).unwrap_or_default();
        match next_step(&connectors, &descriptions, without_for) {
            Step::Nothing => return Ok(()),
            Step::SwitchOn(connector) => {
                self.without_since = None;
                log::info!("No monitor is connected. {} pretends to have one", connector.folder);
                fs::write(DESCRIPTIONS, format!("{}:{DESCRIPTION}", connector.name()))?;
                set_status(&connector, "on")?;
                announce(&connector)
            }
            Step::GiveBack(connector) => {
                log::info!("A monitor was connected. {} pretends no longer", connector.folder);
                fs::write(DESCRIPTIONS, "")?;
                set_status(&connector, "detect")?;
                announce(&connector)
            }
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
    fn one_is_invented_only_while_there_is_none() {
        let mut all = vec![
            connector("card0-DP-1", false),
            connector("card0-HDMI-A-1", false),
            connector("card0-HDMI-A-2", false),
            connector("card0-eDP-1", false),
        ];
        let chosen = all[2].clone();
        let ours = format!("HDMI-A-2:{DESCRIPTION}\n");
        assert_eq!(next_step(&all, "", Duration::ZERO), Step::Nothing);
        assert_eq!(next_step(&all, "(null)\n", WAIT), Step::SwitchOn(chosen));
        // It counts as connected now, and that is no reason to give it back.
        all[2].connected = true;
        assert_eq!(next_step(&all, &ours, WAIT), Step::Nothing);
        all[0].connected = true;
        assert_eq!(next_step(&all, &ours, WAIT), Step::GiveBack(all[2].clone()));
        // A real one where nothing was invented.
        assert_eq!(next_step(&all, "", WAIT), Step::Nothing);
        // An administrator's own description is not ours.
        assert_eq!(next_step(&all, "HDMI-A-2:edid/other.bin", WAIT), Step::Nothing);
        assert_eq!(next_step(&[], "", WAIT), Step::Nothing);
    }
}
