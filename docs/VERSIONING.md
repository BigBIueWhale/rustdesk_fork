# Versioning

The hardened fork carries **two** version identities, deliberately kept separate:

| Identity | Value | Lives in | Purpose |
|---|---|---|---|
| **App / wire version** | `1.4.7` | `Cargo.toml` `version` (Cargo exposes it as `CARGO_PKG_VERSION`; `build.rs` emits `OUT_DIR/version.rs`), and the version name in `flutter/pubspec.yaml` | The upstream RustDesk base the fork derives from. It is the **wire/protocol version** peers exchange for feature-negotiation (`hbb_common::get_version_number`), so it must track the upstream base. `rustdesk --version` prints it, always numeric. The root build script generates `VERSION` and `BUILD_DATE` only under Cargo's target-owned build-script `OUT_DIR`, never as Rust source in the checkout. **Do not** change it to encode fork releases. |
| **Fork release** | `1.4.7-hardened.N` | `FORK_VERSION` (repo root — the single source of truth) | The fork's own release identity, distinguishing successive releases built on the same upstream base. It is the release title, the `CHANGELOG.md` heading, the `dist/SHA256SUMS` header, and `rustdesk --fork-version` (embedded via `build.rs` → `RUSTDESK_FORK_VERSION`). Every [package version](#package-versions) derives from it. The build script requires one canonical newline-terminated value whose base equals `CARGO_PKG_VERSION`; missing, unreadable, empty, multiline, malformed, or mismatched input aborts every platform build. The canonical GitHub release tag is `fork-version-<version>-commit-<full-sha>`; it binds the fork identity and exact source commit in one ref. |

## The fork-release string

```
<app-version>-hardened.<N>
   │                    └ a monotonic release counter: 1, 2, 3, …
   └ equals Cargo.toml's version, e.g. 1.4.7
```

- The **base** (`1.4.7`) MUST equal `Cargo.toml`'s `version`. A `verify.sh` gate enforces this — the
  two can never silently drift.
- `N` increments by 1 for every release and never resets while the base is unchanged.
- When the fork rebases onto a newer upstream (say `1.4.8`), bump `Cargo.toml` to `1.4.8`, set
  `FORK_VERSION` to `1.4.8-hardened.1`, and record the rebase in the changelog.
- Every `CHANGELOG.md` release heading is parsed, calendar-validated, and checked newest-first.
  Releases on one app-version base advance by exactly one. A newer app-version base starts at
  `hardened.1`; skipped counters, duplicate versions, invalid dates, and base regressions fail.

Why two identities: the wire version must stay a plain upstream `M.m.p` so peer feature-negotiation
keeps working, while releases of the fork on that same base still need to be told apart. Encoding the
fork release into the wire version would either break negotiation or make two different builds
indistinguishable — so they are separate, and `FORK_VERSION` is the one you bump.

## Package versions

Each package manager decides by its own version whether a package is an update. `scripts/package-identity.py`
derives all of them from `FORK_VERSION`, and nothing else sets one. For `<major>.<minor>.<patch>-hardened.<N>`:

| Package | Version | Why this form |
|---|---|---|
| Debian `Version` | the fork release itself, `1.4.7-hardened.7` | `hardened.7` is the Debian revision. A version with a revision [sorts after](https://manpages.debian.org/bookworm/dpkg-dev/deb-version.7.en.html) the same version without one, and numbers inside it compare as numbers. |
| MSI `ProductVersion` | `<major>.<minor>.<patch × 1000 + N>`, `1.4.7007` | Windows Installer [compares only the first three fields](https://learn.microsoft.com/en-us/windows/win32/msi/productversion), with maxima 255, 255 and 65535. |
| MSI `ProductCode` | a UUID of the name and `ProductVersion` | A major upgrade [needs a new code](https://learn.microsoft.com/en-us/windows/win32/msi/major-upgrades). With the old one, Windows Installer stops with error 1638. |
| Android `versionCode` | the digits `M mm pp A NNN`: major, minor, patch, ABI, N; `104072007` for arm64 | Android allows [at most 2100000000](https://developer.android.com/studio/publish/versioning). Flutter adds the ABI digit to each split APK, 2 for arm64 and 4 for x86_64. `versionName` is the fork release. |

These forms hold up to major 20, minor 99, patch 64 and N 999. The packaging scripts refuse a larger
`FORK_VERSION`; a fork that needs one must first choose a new form that still sorts after every older release.

The build number after `+` in `flutter/pubspec.yaml` is not a release number. On Windows it is the fourth
field of the file version of `rustdesk.exe`, and it must not go down while the base stays the same:
Windows Installer keeps an installed file whose version is higher.

### Upgrades

`hardened.1` to `hardened.6` all carry the same package versions, so they do not reliably replace one
another. Every later release replaces every earlier one:

| From → to | Debian `Version` | MSI `ProductVersion` | Android `versionCode` (arm64) |
|---|---|---|---|
| released `1.4.7-hardened.1` … `.6` → `1.4.7-hardened.7` | `1.4.7` → `1.4.7-hardened.7` | `1.4.7` → `1.4.7007` | `2065` → `104072007` |
| `1.4.7-hardened.7` → `1.4.7-hardened.8` | `1.4.7-hardened.7` → `1.4.7-hardened.8` | `1.4.7007` → `1.4.7008` | `104072007` → `104072008` |
| `1.4.7-hardened.8` → `1.4.8-hardened.1` | `1.4.7-hardened.8` → `1.4.8-hardened.1` | `1.4.7008` → `1.4.8001` | `104072008` → `104082001` |
| `1.4.8-hardened.1` → `1.5.0-hardened.1` | `1.4.8-hardened.1` → `1.5.0-hardened.1` | `1.4.8001` → `1.5.1` | `104082001` → `105002001` |

`scripts/test-package-identity.py` checks this order for many more pairs, under each platform's own rules.

### The original RustDesk on Windows

The fork installs to the same folder, service and registry keys as the original RustDesk, so a computer can
have only one of them. Windows Installer finds another product
[only by its `UpgradeCode`](https://learn.microsoft.com/en-us/windows/win32/msi/upgradecode), so the fork keeps the
original's `UpgradeCode`. With its own, neither product would notice the other, and each could be installed over
the other's files. The fork has its own component codes, because its files are
[not compatible](https://learn.microsoft.com/en-us/windows/win32/msi/organizing-applications-into-components) with
the original's.

| Installed | Installing the fork |
|---|---|
| a release of the fork, from its MSI or from `rustdesk-setup.exe` of `hardened.6` or later | replaces it |
| the original RustDesk, any version, from its MSI | refused: "not recognized as a release of this fork" or, if its version number is higher, "A newer RustDesk is already installed" |
| the original RustDesk from its `.exe`, or the fork from `rustdesk-setup.exe` of `hardened.5` or earlier | refused: "was not installed by Windows Installer" |

Each release records its `ProductCode` in the registry, and the next release replaces only the product with that
code, or the one code that `hardened.1` to `.6` share. `rustdesk-setup.exe` and the MSI refuse with a message, or
with a failure code in a silent installation. Uninstall the other RustDesk first.

The other direction is not in the fork's hands. The original's MSI refuses to install over a fork release with a
higher version number, and otherwise replaces it as if it were an update. The original's `.exe` refuses to
install over an MSI installation from version 1.5.0 on, which it recognizes by `WindowsInstaller=1` in the
registry; older ones copy their files over the fork without asking. Uninstall the fork before you install the
original.

### Downgrades

| Platform | Installing an older release over a newer one |
|---|---|
| Debian | `apt` asks first, and refuses with `-y` unless `--allow-downgrades` is given. From `hardened.7` on, the package itself refuses in its `preinst` script, and the installed release starts again. The packages up to `hardened.6` have no such check: `dpkg -i` only warns, and `apt` installs them if you confirm. |
| Windows | Refused by every MSI, and by `rustdesk-setup.exe` from `hardened.6` on, because a newer RustDesk is installed. **`rustdesk-setup.exe` of `hardened.1` to `.5` does not use Windows Installer. It overwrites a newer release without asking.** Do not run those files again; if it happened, uninstall RustDesk and install the current release. |
| Android | Refused by the system, for the packages up to `hardened.6` as well. |

To go back on purpose, uninstall the installed release first. Removing keeps the host password on Debian and
Windows ([deployment guide](DEPLOYMENT.md#operational-notes)); on Android it deletes all app data.

Windows can list the fork twice under installed apps: once with the fork release as its version, and once with
`ProductVersion`, the entry that Windows Installer adds. Both uninstall the same product.

Two builds that share one `FORK_VERSION` are the same release to every package manager. On Windows the
second one stops with error 1638, so uninstall the first when you test unreleased builds.

## Preparing a release

The [hardening ledger](../HARDENING_STATUS.md#current-verdict) records the current
release blockers. Version preparation does not establish release acceptance.
Build, compiler, scanner and verification commands below run inside the authenticated
no-NIC verifier VM described in the [build guide](../scripts/README.md#execution-boundary).
The host only orchestrates the owned VM launchers.

1. **Settle source and requirements.** Complete the implementation and finalize
   [`requirements.html`](../requirements.html). Review the native, installed-service
   and release gates in `HARDENING_STATUS.md`; keep current evidence and unresolved
   obligations there. Artifact acceptance follows the builds below.
2. **Review the dependency inventory.** `scripts/dependency-inventory.py --text`
   compares the source inventory with its committed expectations. Review each
   dependency or build-surface change before updating those expectations.
3. **Review native-codec advisories.** Refresh
   [`NATIVE-CODEC-WATCH.md`](./NATIVE-CODEC-WATCH.md) against the pinned source set.
   `bash scripts/native-codec-watch.sh` checks package, pin and ledger synchronization;
   the advisory review and any required remediation remain separate obligations.
4. **Bump `FORK_VERSION` last.** Once source, requirements, inventory and advisory
   dispositions are settled, increment the counter and update the matching top
   `CHANGELOG.md` heading and date.
5. **Verify the complete tree.** Run `bash scripts/verify-release.sh` in the verifier
   VM and resolve every failure without weakening a gate. Its source and portable
   checks have the scope described by that script; target artifacts, installed
   privilege boundaries and native acceptance require their own evidence. A source
   or requirements change returns the sequence to step 1.
6. **Commit and push the release source.** Include the settled implementation,
   documentation, reviewed inventory expectations, advisory dispositions, version
   and changelog in signed-off commits. Require a clean worktree and push the exact
   `HEAD` with `git push origin HEAD:master`. The build requires live `origin/master`
   to equal that commit before and after verification and target builds.
7. **Build and verify one complete release set.** Invoke `scripts/build-release.sh`
   only through the completed no-NIC VM orchestration. It coordinates independent
   Debian, Android and Windows builds, requires byte-identical artifacts across both
   snapshots, and installs the immutable four-artifact `dist/` set with its
   commit/version-bound `SHA256SUMS`. R-B2 and R-B10 define the build and input rules;
   partial release sets and unresolved publication state fail closed. The ledger
   tracks the still-open release orchestration and artifact acceptance.

Android's signing certificate must match the pin in
[`scripts/pins.env`](../scripts/pins.env). Supply the keystore and its password as
private, read-only file inputs at signing time; never put the private key or password
in arguments or environment values. Follow
[`ANDROID-SIGNING-RECOVERY.md`](./ANDROID-SIGNING-RECOVERY.md) for key loss or suspected
compromise. Authenticate the complete manifest independently and verify every
artifact under [`RELEASE-VERIFICATION.md`](./RELEASE-VERIFICATION.md) before installation.

GitHub publication is a separate optional action through
[`scripts/publish-github-release.sh`](../scripts/publish-github-release.sh). It requires
the exact verified release set, source and canonical tag, plus GitHub's immutable-release
policy. It verifies all uploaded assets before publishing and revalidates the immutable
result. A failure retains its tag/draft state for reconciliation. Build and verification
do not authorize publication.

Read the fork identity through `scripts/fork-version.sh` (`fork_version`), and package versions through
`scripts/package-identity.py`, rather than hardcoding them in downstream tools.
