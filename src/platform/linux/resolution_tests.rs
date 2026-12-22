//! Changes of the resolution with a program in the place of xrandr that answers as it does.
use super::{change_resolution_directly, current_resolution, resolutions};
use crate::platform::change_resolution;
use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf, sync::Mutex};

/// What `xrandr_path` gives instead of the real one.
pub(super) static XRANDR: Mutex<Option<PathBuf>> = Mutex::new(None);

struct Monitors(PathBuf);

impl Monitors {
    /// The second of two monitors has this size and is turned so.
    fn new(turned: &str, width: i32, height: i32) -> Self {
        let folder = std::env::temp_dir().join(format!("xrandr-test-{}", std::process::id()));
        fs::create_dir(&folder).unwrap();
        let program = folder.join("xrandr");
        let place = folder.display();
        fs::write(&program, format!("#!/bin/sh\n[ \"$1\" = --query ] && exec cat {place}/answer\necho \"$@\" >>{place}/commands\n")).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(folder.join("commands"), "").unwrap();
        *XRANDR.lock().unwrap() = Some(program);
        let monitors = Self(folder);
        monitors.show(turned, width, height);
        monitors
    }

    fn show(&self, turned: &str, width: i32, height: i32) {
        fs::write(self.0.join("answer"), format!("\
eDP-1 connected primary 1600x900+0+0 (normal left inverted right x axis y axis)
   1600x900  60.00*+
DP-1 connected {width}x{height}+1600+0 {turned} (normal left inverted right x axis y axis)
   1920x1080  60.00
   1280x720  60.00
")).unwrap();
    }

    fn commands(&self) -> String {
        fs::read_to_string(self.0.join("commands")).unwrap()
    }
}

impl Drop for Monitors {
    fn drop(&mut self) {
        *XRANDR.lock().unwrap() = None;
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn size(name: &str) -> (i32, i32) {
    let resolution = current_resolution(name).unwrap();
    (resolution.width, resolution.height)
}

#[test]
fn a_monitor_that_is_turned_gets_the_size_that_is_seen() {
    for (turned, is_upright) in [("", false), ("inverted", false), ("left", true), ("right", true),
        ("normal x axis", false), ("inverted x axis y axis", false), ("left x axis", true), ("right x axis y axis", true)]
    {
        let seen = |width: i32, height: i32| if is_upright { (height, width) } else { (width, height) };
        let (full, small) = (seen(1920, 1080), seen(1280, 720));
        let monitors = Monitors::new(turned, full.0, full.1);
        assert_eq!(size("DP-1"), full, "{turned}");
        let offered: Vec<_> = resolutions("DP-1").iter().map(|r| (r.width, r.height)).collect();
        assert_eq!(offered, [full, small]);
        change_resolution("DP-1", small.0 as _, small.1 as _).unwrap();
        assert_eq!(monitors.commands(), "--output DP-1 --mode 1280x720\n");
        monitors.show(turned, small.0, small.1);
        // It already has this size.
        change_resolution("DP-1", small.0 as _, small.1 as _).unwrap();
        change_resolution("DP-1", full.0 as _, full.1 as _).unwrap();
        assert_eq!(monitors.commands(), "--output DP-1 --mode 1280x720\n--output DP-1 --mode 1920x1080\n");
    }
}

#[test]
fn a_monitor_that_is_not_there_changes_nothing() {
    let monitors = Monitors::new("left", 1080, 1920);
    assert_eq!(size("eDP-1"), (1600, 900));
    assert!(change_resolution_directly("DP", 720, 1280).is_err());
    fs::write(monitors.0.join("answer"), "").unwrap();
    assert!(change_resolution_directly("DP-1", 720, 1280).is_err());
    assert_eq!(monitors.commands(), "");
}
