# wl-clipboard-rs

This is wl-clipboard-rs 0.9.5 as crates.io publishes it, with the changes below. The SHA-256 of its archive is
`959c7ac3b8afde864f7a7448ac16f29b2b83350b7eccbf77fb781c3999aa6848`. `[patch.crates-io]` in the workspace puts it under `arboard`.

0.9.0, which the lock had before, knows only `zwlr_data_control_v1`. KWin offers only its successor, `ext_data_control_v1`, since Plasma
6.4. Without it, what somebody copies on such a desktop never reaches a viewer.

## What is changed

Any program of the desktop, also one in a sandbox, can be the one that copies or pastes. Our program ends at a panic.

- `paste.rs`: a type that a program adds to its copy while we read it is ignored. It ended the process before; `watch.rs` ignores it upstream too.
- `copy.rs`: whoever reads our copy is served beside the others, may pause for a minute, and gets the rest if it goes on. Before, one program that
  asked and did not read kept it from all others, and one that handed over a file it could not write to ended the offer. Only pipes are written
  to, and through a descriptor of our own. If there is no thread left, that is an error and no panic.
- `common.rs`: a desktop that does not answer within five seconds is given up, at every operation. Upstream waits for ever.
- `watch.rs`: `Watcher::present` tells what was there before the watcher began.
- Left out: upstream's tests with their attributes, the examples, the change log, and the features `native_lib` and `dlopen`, which would load the system's
  `libwayland-client`. `WAYLAND_SOCKET` is not looked at. `Cargo.toml` is content with `wayland-protocols-wlr` 0.3.3, which the lock has: the part for the
  clipboard is the same.

`tests/hostile_desktop.rs` tries all this with a compositor of its own.

The copy can go when a published version has the first three of these. The line in `scripts/camera-native-probe/Cargo.toml` that keeps 0.9.0 among
the pinned packages goes when the packages are renewed.
