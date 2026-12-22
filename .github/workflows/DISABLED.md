# GitHub-hosted automation — DISABLED (verifier VM only)

This fork does **not** use GitHub Actions. Programs are built and tested on the owner's own computer, without a network, by
`scripts/build`, `scripts/fast` and the test VMs ([`scripts/README.md`](../../scripts/README.md)). Release preparation is
described in [`VERSIONING.md`](../../docs/VERSIONING.md).

This directory contains only this policy document. GitHub Actions workflow definitions and disabled
copies are absent. Git history preserves the obsolete upstream workflows; they are not build inputs,
release recipes, or a supported activation path. Adding hosted automation requires a change of the
requirements.

No Dependabot configuration or disabled copy is retained. The obsolete upstream updater targeted the sole
`hbb_common` git submodule, which this fork absorbed in-tree; `.gitmodules` and every gitlink are absent. This
fork's dependency world is **exactly pinned** (`Cargo.lock` + `pubspec.lock` + `vcpkg.json` + `scripts/pins.env`,
R-R1/R-R1a/R-B12), so dependency changes require an explicit reviewed pin/provenance transaction rather than an
automated pull-request configuration. GitHub's separate repository-level alert/security-update settings are not
controlled by this source file and are not represented as a source guarantee.
