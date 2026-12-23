# Versions

There are two version numbers.

| | Example | Where | For whom |
| --- | --- | --- | --- |
| The version of the original that this fork is based on | `1.4.7` | `Cargo.toml`; `rustdesk --version` | Two computers use it to find out what the other one can do. Never change it to mark a release of the fork. |
| The release of the fork | `1.4.7-hardened.7` | the file `FORK_VERSION`; `rustdesk --fork-version` | People and package managers |

The first part of `FORK_VERSION` is always the version in `Cargo.toml`. The number behind `hardened` grows by one with each release and
starts at 1 again when the fork moves to a newer version of the original. `CHANGELOG.md` has a heading for each release, the newest first;
`scripts/release` refuses a gap or a wrong date.

## Package versions

A package manager decides by a version of its own whether a package is an update. `scripts/package-identity.py` makes all of them from
`FORK_VERSION`, and nothing else sets one. For `<major>.<minor>.<patch>-hardened.<N>`:

| Package | Version | Why like this |
| --- | --- | --- |
| Debian | the release itself, `1.4.7-hardened.7` | A version with a revision [sorts after](https://manpages.debian.org/bookworm/dpkg-dev/deb-version.7.en.html) the same one without. |
| MSI, `ProductVersion` | `<major>.<minor>.<patch × 1000 + N>`, `1.4.7007` | Windows Installer [compares only three fields](https://learn.microsoft.com/en-us/windows/win32/msi/productversion), up to 255, 255 and 65535. |
| MSI, `ProductCode` | a UUID made of the name, `ProductVersion` and the files of the program | An update [needs a new one](https://learn.microsoft.com/en-us/windows/win32/msi/major-upgrades). |
| `rustdesk-viewer.exe` | none | It installs nothing, so there is nothing to update. Put the new file in the place of the old one. |
| Android, `versionCode` | the digits `M mm pp A NNN`, `104072007` | [At most 2100000000](https://developer.android.com/studio/publish/versioning). `A` is 2 for arm64 and 4 for x86_64. |

This works up to major 20, minor 99, patch 64 and N 999; the scripts refuse more. The files of the Windows program have the version
`<major>.<minor>.<patch>.<patch × 1000 + N>`, `1.4.7.7007`, because Windows Installer replaces a file only by one with a higher version.

`hardened.1` to `.6` all carried the same package versions and do not reliably replace one another. Every later release replaces every
earlier one. `scripts/test-package-identity.py` checks that. On Windows only `rustdesk-setup.exe` can replace these six, and the MSI refuses:
Windows Installer would leave the computer without a service (`libs/portable/src/replace_former.rs`).

## Windows and the original RustDesk

Both use the same folder, service and registry keys, so a computer can have only one of them. The fork keeps the `UpgradeCode` of the
original, because Windows Installer finds another product only by that, and has component codes of its own.

- Installing the fork over the original is refused with a message. Uninstall the original first.
- The other way round is not in our hands. The installer of the original replaces the fork, or before its version 1.5.0 copies its files
  over it, without asking. Uninstall the fork first.
- `rustdesk-viewer.exe` uses none of that, so it can be opened beside either of them.

## Going back

| | An older release over a newer one |
| --- | --- |
| Debian | `apt` asks, and from `hardened.7` on the package itself refuses. |
| Windows | Refused. But `rustdesk-setup.exe` of `hardened.1` to `.5` overwrites a newer release without asking: do not run it again. `rustdesk-viewer.exe` replaces nothing, whatever its release. |
| Android | Refused by the system. |

To go back on purpose, uninstall first. On Windows the password stays, on Android everything is deleted.

**On Linux, nobody can connect after that until you set a password again.** The older versions look for it in the settings of the account, and it has gone
from there since you set a different one after the update. So have a second way in before you go back, such as SSH or somebody who is there. In these
versions, all programs of the account can read the password. So set a different one once more when you have the newer release again.

Releases before `hardened.7` know no [port of your own](DEPLOYMENT.md#another-port). They listen on 21118 again, so let that in at the
firewall before you go back from afar.

Two builds with the same `FORK_VERSION` are the same release for every package manager. On Windows the second one replaces the first.

## Preparing a release

1. Finish the source. [HARDENING_STATUS.md](../HARDENING_STATUS.md) must be true, and nothing marked **first** may be open for a system
   that gets a package.
2. Look up known holes in the libraries: `scripts/known-holes`, the Java libraries of the Android app by hand, and
   [NATIVE-CODEC-WATCH.md](NATIVE-CODEC-WATCH.md).
3. Raise `FORK_VERSION` and add the heading with today's date to `CHANGELOG.md`.
4. Run `scripts/fast check` and the tests, commit, and push.
5. Build from that commit: `scripts/build deb` for Debian, `scripts/build apk --final-key` for Android.
6. Install the finished packages in test computers and use them.
7. `scripts/release` checks the packages and shows the text of the release and the checksums. `scripts/release --draft` puts the same on
   GitHub as a draft, which only the owner sees. Read it there. The button *Publish release* publishes it and makes the tag.
8. Hand out the checksums as [RELEASE-VERIFICATION.md](RELEASE-VERIFICATION.md) says.
