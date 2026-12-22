//! The modes that monitors had before the first change for a viewer. KWin keeps every change for good. If the desktop, the
//! computer or the server process ends in the middle of a session, only this file knows the way back.

use super::{Desktop, Mode, Output};
use hbb_common::{anyhow::anyhow, log, platform::linux::get_effective_home_dir_trusted, ResultType};
use serde_derive::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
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

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
struct Former {
    output: String,
    /// Its size, and all that it can show in an order of our own. That tells it from another monitor at the same socket.
    millimetres: [i32; 2],
    modes: BTreeSet<Timing>,
    original: Timing,
    /// What it has for the viewer. Two of them from before a change until KWin has confirmed it: either may be in effect then.
    given: Vec<Timing>,
}

impl Former {
    fn new(output: &Output, original: Timing) -> Self {
        Self {
            output: output.name.clone(),
            millimetres: [output.size_mm.width, output.size_mm.height],
            modes: output.modes.iter().map(Mode::timing).collect(),
            original,
            given: Vec::new(),
        }
    }

    fn is_of(&self, output: &Output) -> bool {
        let other = Self::new(output, self.original);
        (&self.output, self.millimetres, &self.modes) == (&other.output, other.millimetres, &other.modes)
    }
}

#[derive(Debug, PartialEq)]
pub(super) struct Formers {
    path: PathBuf,
    known: Vec<Former>,
}

impl Formers {
    fn path() -> ResultType<PathBuf> {
        let home = get_effective_home_dir_trusted().ok_or_else(|| anyhow!("the home directory is unavailable"))?;
        Ok(home.join(".config").join(crate::get_app_name().to_lowercase()).join("plasma-resolutions.json"))
    }

    pub(super) fn exist() -> bool {
        Self::path().is_ok_and(|path| path.exists())
    }

    pub(super) fn load() -> ResultType<Self> {
        Ok(Self::at(Self::path()?))
    }

    pub(super) fn at(path: PathBuf) -> Self {
        let read = || -> ResultType<Vec<Former>> {
            match fs::read(&path) {
                Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
                Err(error) if error.kind() == ErrorKind::NotFound => Ok(Vec::new()),
                Err(error) => Err(error.into()),
            }
        };
        let known = read().unwrap_or_else(|error| {
            log::error!("The former resolutions cannot be read: {error}");
            Vec::new()
        });
        Self { path, known }
    }

    /// The change is made even if this fails: only its way back is lost when the desktop ends before the session.
    fn store(&self) {
        let write = || -> ResultType<()> {
            if self.known.is_empty() {
                return match fs::remove_file(&self.path) {
                    Err(error) if error.kind() != ErrorKind::NotFound => Err(error.into()),
                    _ => Ok(()),
                };
            }
            let directory = self.path.parent().ok_or_else(|| anyhow!("no directory"))?;
            fs::DirBuilder::new().recursive(true).mode(0o700).create(directory)?;
            let new = self.path.with_extension("new");
            let mut file = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&new)?;
            file.write_all(&serde_json::to_vec(&self.known)?)?;
            file.sync_all()?;
            fs::rename(new, &self.path)?;
            fs::File::open(directory)?.sync_all()?;
            Ok(())
        };
        if let Err(error) = write() {
            log::error!("The former resolutions are not saved: {error}");
        }
    }

    /// The mode from before the viewers, if the monitor still has what it was given for them. Another one is the choice of
    /// somebody at the computer, and the way back ends there.
    pub(super) fn original(&mut self, output: &Output, now: Timing) -> Option<Timing> {
        self.known.retain(|former| !former.is_of(output) || former.given.contains(&now));
        self.known.iter().find(|former| former.is_of(output)).map(|former| former.original)
    }

    /// Before KWin hears of a change, also of the way back.
    pub(super) fn begin(&mut self, output: &Output, now: Timing, next: Timing) {
        let original = self.original(output, now).unwrap_or(now);
        self.known.retain(|former| !former.is_of(output));
        self.known.push(Former { given: vec![now, next], ..Former::new(output, original) });
        self.store();
    }

    /// KWin has confirmed the change. A monitor with its own mode has no way back any more.
    pub(super) fn confirm(&mut self, output: &Output, now: Timing) {
        self.known.retain_mut(|former| {
            if !former.is_of(output) {
                return true;
            }
            former.given = vec![now];
            now != former.original
        });
        self.store();
    }

    /// The monitors that still have what a viewer was given. One that is not there now, or switched off, is remembered, because
    /// KWin remembers it too.
    pub(super) fn left_behind(&mut self, desktop: &Desktop) -> Vec<(String, Timing)> {
        let mut left = Vec::new();
        for output in &desktop.outputs {
            let Ok(now) = output.mode().map(Mode::timing) else { continue };
            match self.original(output, now) {
                Some(original) if original == now => self.confirm(output, now),
                Some(original) => left.push((output.name.clone(), original)),
                None => {}
            }
        }
        self.store();
        left
    }
}
