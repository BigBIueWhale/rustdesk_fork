//! Which programs the service may start. Another account must not be able to replace one, or a folder or link on the way
//! to it. The tests make files of root and of another account, so they run as root in the guest of the VM.
#![cfg(target_os = "linux")]

use hbb_common::platform::trusted_executable::resolve;
use std::{
    fs::{self, Permissions},
    os::unix::fs::{chown, symlink, PermissionsExt},
    path::{Path, PathBuf},
};

const OTHER: u32 = 4001;

/// A folder below others that belong to root, unlike /tmp.
struct Place(PathBuf);

impl Place {
    fn new(name: &str) -> Self {
        let place = Path::new("/var/lib").join(format!("trusted-executable-{name}"));
        fs::create_dir(&place).unwrap();
        let place = Self(place);
        place.program("bin", 0o755);
        fs::create_dir(place.0.join("links")).unwrap();
        place
    }

    /// Put `helper` into a new folder.
    fn program(&self, folder: &str, mode: u32) {
        fs::create_dir_all(self.0.join(folder)).unwrap();
        fs::write(self.0.join(folder).join("helper"), "#!/bin/sh\n").unwrap();
        fs::set_permissions(self.0.join(folder).join("helper"), Permissions::from_mode(mode)).unwrap();
    }

    fn link(&self, name: &str, target: impl AsRef<Path>) {
        symlink(target, self.0.join("links").join(name)).unwrap();
    }

    fn accepts(&self, path: &str) {
        assert_eq!(resolve(&self.0.join(path)), Some(self.0.join("bin/helper")), "{path}");
    }

    fn refuses(&self, path: &str) {
        assert_eq!(resolve(&self.0.join(path)), None, "{path}");
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
#[ignore = "needs files of root: runs in the VM with --native-tests accounts"]
fn programs_of_the_system_are_accepted_under_every_name() {
    for path in ["/usr/bin/true", "/bin/sh"] {
        assert_eq!(resolve(Path::new(path)), Some(fs::canonicalize(path).unwrap()), "{path}");
    }
    for path in ["true", "/usr/bin/../bin/true", "/no-such-program", "/usr/bin", "/etc/passwd"] {
        assert_eq!(resolve(Path::new(path)), None, "{path}");
    }
}

#[test]
#[ignore = "needs files of root: runs in the VM with --native-tests accounts"]
fn links_of_root_are_followed_as_the_system_does() {
    let place = Place::new("links");
    place.link("relative", "../bin/helper");
    place.link("parent", "../bin/../bin/helper");
    place.link("absolute", place.0.join("bin/helper"));
    place.link("hop-40", "../bin/helper");
    for hop in 1..40 {
        place.link(&format!("hop-{hop}"), format!("hop-{}", hop + 1));
    }
    for name in ["bin/helper", "links/relative", "links/parent", "links/absolute", "links/hop-1"] {
        place.accepts(name);
    }
    place.link("hop-0", "hop-1");
    place.link("with-slash", "../bin/helper/");
    place.link("with-dot", "../bin/helper/.");
    place.link("cycle", "cycle");
    for name in ["links/hop-0", "links/with-slash", "links/with-dot", "links/cycle"] {
        place.refuses(name);
    }
}

#[test]
#[ignore = "needs files of root: runs in the VM with --native-tests accounts"]
fn a_program_that_others_can_replace_is_refused() {
    let place = Place::new("replaced");
    for (folder, mode) in [("no-program", 0o644), ("writable", 0o757), ("writable-by-a-group", 0o775)] {
        place.program(folder, mode);
        place.refuses(&format!("{folder}/helper"));
    }
    // The program and its own folder belong to root, but the folder above can be changed.
    for (folder, owner, mode) in [("owner", OTHER, 0o755), ("group", 0, 0o775), ("world", 0, 0o777)] {
        place.program(&format!("{folder}/bin"), 0o755);
        chown(place.0.join(folder), Some(owner), Some(OTHER)).unwrap();
        fs::set_permissions(place.0.join(folder), Permissions::from_mode(mode)).unwrap();
        place.refuses(&format!("{folder}/bin/helper"));
    }
    // A link of root to a link of somebody else.
    fs::create_dir(place.0.join("other")).unwrap();
    symlink("/usr/bin/true", place.0.join("other/tool")).unwrap();
    chown(place.0.join("other"), Some(OTHER), Some(OTHER)).unwrap();
    place.link("through-another-account", "../other/tool");
    place.refuses("links/through-another-account");
}
