# wl-clipboard-rs

This is wl-clipboard-rs 0.9.5 as crates.io publishes it. The SHA-256 of its archive is
`959c7ac3b8afde864f7a7448ac16f29b2b83350b7eccbf77fb781c3999aa6848`. `[patch.crates-io]` in the workspace puts it under `arboard`.

Upstream's source is unchanged. Its tests, examples and the change log are left out, and `Cargo.toml` is content with
`wayland-protocols-wlr` 0.3.3, which the lock has: the part for the clipboard is the same.

The lock had 0.9.0, which knows only `zwlr_data_control_v1`. KWin offers only its successor, `ext_data_control_v1`, since Plasma
6.4. Without it, what somebody copies on such a desktop never reaches a viewer.

The copy goes as soon as the packages of the lock have 0.9.5 or newer, and with it the line in `scripts/camera-native-probe/Cargo.toml` that
keeps the old one among the pinned packages.
