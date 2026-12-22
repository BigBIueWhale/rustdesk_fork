//! The modes that monitors had before the first change for a viewer. KWin keeps every change for good. If the desktop, the
//! computer or the server process ends in the middle of a session, only this file knows the way back.

use super::{Desktop, Mode, Output};
use hbb_common::{anyhow::anyhow, log, platform::linux::get_effective_home_dir_trusted, ResultType};
use serde_derive::{Deserialize, Serialize};
use std::{
    fs,
    io::{ErrorKind, Write as _},
    os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _},
    path::PathBuf,
};

/// Width, height, and the refresh rate in mHz. The numbers of the modes can change.
pub(super) type Timing = [i32; 3];

impl Mode {
    pub(super) fn timing(&self) -> Timing {
        [self.size.width, self.size.height, (self.refresh_rate * 1000.0).round() as i32]
    }
}

impl Output {
    /// Its size and all that it can show. That tells it from another monitor at the same socket.
    fn monitor(&self) -> String {
        let modes = self.modes.iter().map(|mode| format!(" {:?}", mode.timing())).collect::<String>();
        format!("{}x{} mm{modes}", self.size_mm.width, self.size_mm.height)
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
struct Former {
    output: String,
    monitor: String,
    original: Timing,
    /// The mode that it has for the viewer.
    given: Timing,
}

impl Former {
    fn is_of(&self, output: &Output) -> bool {
        self.output == output.name && self.monitor == output.monitor()
    }
}

#[derive(Debug, Default, PartialEq)]
pub(super) struct Formers(Vec<Former>);

impl Formers {
    fn path() -> ResultType<PathBuf> {
        let home = get_effective_home_dir_trusted().ok_or_else(|| anyhow!("the home directory is unavailable"))?;
        Ok(home.join(".config").join(crate::get_app_name().to_lowercase()).join("plasma-resolutions.json"))
    }

    pub(super) fn exist() -> bool {
        Self::path().is_ok_and(|path| path.exists())
    }

    pub(super) fn load() -> Self {
        let read = || -> ResultType<Self> {
            match fs::read(Self::path()?) {
                Ok(bytes) => Ok(Self(serde_json::from_slice(&bytes)?)),
                Err(error) if error.kind() == ErrorKind::NotFound => Ok(Self::default()),
                Err(error) => Err(error.into()),
            }
        };
        read().unwrap_or_else(|error| {
            log::error!("The former resolutions cannot be read: {error}");
            Self::default()
        })
    }

    /// The change is made even if this fails: only its way back is lost when the desktop ends before the session.
    pub(super) fn store(&self) {
        let write = || -> ResultType<()> {
            let path = Self::path()?;
            if self.0.is_empty() {
                return match fs::remove_file(path) {
                    Err(error) if error.kind() != ErrorKind::NotFound => Err(error.into()),
                    _ => Ok(()),
                };
            }
            let directory = path.parent().ok_or_else(|| anyhow!("no directory"))?;
            fs::DirBuilder::new().recursive(true).mode(0o700).create(directory)?;
            let new = path.with_extension("new");
            let mut file = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&new)?;
            file.write_all(&serde_json::to_vec(&self.0)?)?;
            file.sync_all()?;
            fs::rename(new, &path)?;
            fs::File::open(directory)?.sync_all()?;
            Ok(())
        };
        if let Err(error) = write() {
            log::error!("The former resolutions are not saved: {error}");
        }
    }

    /// The monitor goes from one mode to another. Back in its own one, there is nothing left to remember.
    pub(super) fn note(&mut self, output: &Output, before: Timing, after: Timing) {
        match self.0.iter_mut().find(|former| former.is_of(output)) {
            Some(former) => former.given = after,
            None => self.0.push(Former {
                output: output.name.clone(),
                monitor: output.monitor(),
                original: before,
                given: after,
            }),
        }
        self.0.retain(|former| former.given != former.original);
    }

    pub(super) fn original(&self, output: &Output) -> Option<Timing> {
        self.0.iter().find(|former| former.is_of(output)).map(|former| former.original)
    }

    /// The monitors that still have what a viewer was given. One with another mode has got that from somebody at the computer, so
    /// it is forgotten. One that is not there now is remembered, because KWin does so too.
    pub(super) fn left_behind(&mut self, desktop: &Desktop) -> Vec<(String, Timing)> {
        let mode = |former: &Former| {
            let output = desktop.outputs.iter().find(|output| former.is_of(output))?;
            output.mode().ok().map(Mode::timing)
        };
        self.0.retain(|former| mode(former).map_or(true, |mode| mode == former.given));
        let there = self.0.iter().filter(|former| mode(former).is_some());
        there.map(|former| (former.output.clone(), former.original)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desktop(mode: &str, millimetres: i32) -> Desktop {
        let text = super::super::tests::TEXT
            .replacen(r#""currentModeId": "1""#, &format!(r#""currentModeId": "{mode}", "sizeMM": {{"width": {millimetres}, "height": 340}}"#), 1);
        serde_json::from_str(&text).unwrap()
    }

    #[test]
    fn a_monitor_gets_its_own_mode_back_and_no_other_one_does() {
        let (own, given, third) = ([3840, 2160, 59_997], [2560, 1440, 144_000], [2560, 1440, 59_950]);
        let mut formers = Formers::default();
        let before = desktop("1", 600);
        formers.note(&before.outputs[0], own, third);
        formers.note(&before.outputs[0], third, given);
        assert_eq!(formers.original(&before.outputs[0]), Some(own), "the first change counts");
        let saved: Formers = Formers(serde_json::from_slice(&serde_json::to_vec(&formers.0).unwrap()).unwrap());
        assert_eq!(saved, formers);

        // Another monitor is there now. The first one can come back.
        assert_eq!(formers.left_behind(&desktop("2", 500)), []);
        assert_eq!(formers.left_behind(&desktop("2", 600)), [("DP-1".to_owned(), own)]);
        // Somebody has chosen a mode since.
        assert_eq!(formers.left_behind(&desktop("3", 600)), []);
        assert_eq!(formers, Formers::default());

        formers.note(&before.outputs[0], own, given);
        formers.note(&before.outputs[0], given, own);
        assert_eq!(formers, Formers::default(), "it has its own mode again");
    }
}
