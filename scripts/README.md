# Build and test

Everything runs on one Linux computer (x86-64) as an ordinary user, never as root.

```sh
scripts/fast check                               # does it compile? Linux, Flutter, Windows, macOS, iOS, Android, Dart
scripts/fast test                                # all tests of the program, of its packages, of the windows and of the Android app
scripts/fast rustdesk lib                        # only those of the program; add a word to choose some
scripts/fast hbb_common lib                      # the tests of the shared library
scripts/fast flutter test/NAME_test.dart         # the tests of the windows
scripts/build deb                                # the package for Debian and Ubuntu, from the present commit
scripts/build apk                                # the app for Android phones and tablets
```

`scripts/fast` takes the worktree as it is and needs seconds to minutes. `scripts/build` takes the present commit out of Git, builds twice, and
gives a package only if both are equal; `--once` leaves out the second time. Both run in a sandbox without a network. The result of a build is in
`build/packages/`. One build takes 5 to 7 minutes and 5 GiB of memory, 6 GiB for Android. Before a package for Debian counts as made, its files, owners,
modes and scripts are compared with a list ([verify-debian-package-authority.py](./verify-debian-package-authority.py)), because its service runs
as root.

The app is signed after the comparison, with a test key, and the name of the file ends in `TEST-KEY.apk`. `--final-key` takes the
[key for publishing](../docs/ANDROID-SIGNING-RECOVERY.md). A phone updates an app only to one with the same key, so the test version has to be
removed before the final one can be installed. `scripts/build apk-x86_64` makes the same app for the Android emulator.

Whatever opens a port, installs something or starts the program does not belong on your computer. It runs in a VM without a network:

```sh
bash scripts/smoke-verifier-vm-authority.sh                              # lists what can be tried, with a line for each
bash scripts/smoke-verifier-vm-authority.sh --debian-systemd-lifecycle   # for example your package on a real Debian
```

The VMs wait for each other and for memory; [VMS.md](./VMS.md) says how, and what to do when a run was interrupted.

## The first time

It has been done on Ubuntu 24.04 only. You need 15 GiB of free memory and about 150 GB of disk.

1. *Tools.* `python3` (3.11 or newer), `git`, `openssl`, `dpkg`, `xorriso`, `bubblewrap`, `qemu-system-x86`, `qemu-utils`, and `rootlesskit`,
   which Docker has in its package `docker-ce-rootless-extras`. You have to be logged in with systemd and may use `/dev/kvm`.
2. *The source.* `(umask 022; git clone …)`: a VM refuses source that others could change, and Ubuntu lets your group do that by default.
3. *A folder for everything large.* Make it with `mkdir -m 700 FOLDER` and write its whole path into `~/.config/rustdesk-build-folder`. All
   paths like `online/` and `build/` below are in it. Every VM leaves 64 GiB of that disk free.
4. *The system of the VMs.* `bash scripts/online-fetch.sh --verifier-vm-inputs`
5. *The images with the compilers*, [see below](#the-images-with-the-compilers). Commit your change of `pins.env`, on any branch: the VMs and
   `scripts/build` take the files of a commit.
6. *Everything else.* `bash scripts/online-fetch.sh` fetches about 9 GB in a VM. For the Android app, and for `scripts/fast test`, also run
   `scripts/fetch-android-inputs`. It gets the Android SDK, Gradle and the Java libraries, only stores them and runs none of them, so it needs no VM.

Only steps 4 to 6 use the network. Every file is compared with its SHA-256 in [pins.env](./pins.env) before it gets its name, and again before a build
uses it. After a change of the Flutter version, `online-fetch.sh --flutter-inputs` fetches what that changes.

### The images with the compilers

Every build runs in an image with the system's compilers and libraries. The archives of ours are not published yet, so make your own:

```sh
bash scripts/online-fetch.sh --build-deb-builder-image       # for the Debian package
bash scripts/online-fetch.sh --build-android-builder-image   # for the app and scripts/fast test
bash scripts/online-fetch.sh --build-devcheck-image          # for scripts/fast
bash scripts/online-fetch.sh --build-apple-check-image       # only for scripts/fast check macos ios; after devcheck is in its place
```

Each lands in `online/candidates/images/` and prints its values. Move the first two archives to `online/inputs/build-images/` and the others to
`online/inputs/verifier-images/` (make these with `mkdir -m 700`), and put the values into `pins.env`. `devcheck` takes its packages from a dated archive of Debian, so its "config"
should be `DEV_CHECK_IMAGE_CONFIG_ID`. The builders get the packages that Ubuntu has on that day. Whether such an image gives the same package as ours
has not been tried.

### Android's libraries

Gradle refuses every plugin, library and metadata file that
[verification-metadata.xml](../flutter/android/gradle/verification-metadata.xml) does not list with its SHA-256. Never let Gradle write that file:
it would record whatever it has downloaded. [authenticate-gradle-dependencies.py](./authenticate-gradle-dependencies.py) makes it from an acquired
cache, compares each file with its publisher and a second source, and refuses a signing key that
[signing-keys.tsv](../flutter/android/gradle/signing-keys.tsv) does not list for its group. Check a new key before you add it, and read the diff.
Gradle does not check what it made from its downloads in an earlier run, so each build begins with an empty Gradle home.

## Tests that need more than the sandbox has

`scripts/fast` has one account, no display, no sound server and no logind. Tests that need these are marked `#[ignore]` with
the reason, and run in the VM:

```
bash scripts/smoke-verifier-vm-authority.sh --native-tests                    # all of them
bash scripts/smoke-verifier-vm-authority.sh --native-tests accounts sound     # some groups
```

| Group | What it needs and finds |
| --- | --- |
| `accounts` | root, a second account and a FAT disk: files, settings and programs that somebody else could change |
| `x11` | an X server: the clipboard, the whiteboard, held keys and the end of the input threads |
| `keys`, `contexts`, `focus`, `screen`, `cursor` | an X server that stalls, dies, refuses or answers wrongly: the library XDO, the capture, the cursors ([x11_native_tests.py](./x11_native_tests.py)) |
| `capture` | every pixel of a captured screen with 24 and with 16 bits |
| `whiteboard` | the whiteboard program and the end of its parent |
| `sound` | a sound server: recording, playing, changing and losing devices |
| `logind` | real sessions of systemd's logind |

Before the first time, get the X server and the sound server for them:

```
bash scripts/online-fetch.sh --flutter-peer-archives
bash scripts/online-fetch.sh --maintenance-stage-pa-runtime-candidate
```

The archive of the second names the image `devcheck` in which it was made. With an image of your own, put its size, its SHA-256 and that of its
`manifest.tsv` into `PA_RUNTIME_CANDIDATE_…` in `pins.env`.

A new test needs only the mark, and its name in [native-tests.py](./native-tests.py) if its group does not run it already.

## What a type check cannot see

`scripts/fast check` compiles nothing to the end for Windows, Android, macOS and iOS. It says whether the Rust code fits together there, with the C headers of
the package. It cannot see C, C++ and Objective-C code, whether Rust declares its functions correctly, missing symbols, resources, the installers, and
how the program behaves. [windows-check.py](./windows-check.py) and [apple-check.sh](./apple-check.sh) say at their beginning what stands in for the
missing parts.

## The other programs here

| File | What for |
| --- | --- |
| [pins.env](./pins.env) | versions and SHA-256 of everything that is downloaded, and where each comes from |
| [fast](./fast), [build](./build) | compile, test, build; see above |
| [build-native-libraries.sh](./build-native-libraries.sh) | the four libraries in C ([more](../docs/NATIVE-CODEC-WATCH.md)) |
| [fetch-android-inputs](./fetch-android-inputs) | the downloads for the Android app |
| [build-windows.ps1](./build-windows.ps1) | the setup program, the MSI and the viewer in a single file, and the tests on Windows, inside a Windows computer that has the tools; it says at its beginning what it expects. `scripts/build` cannot start it yet |
| [online-fetch.sh](./online-fetch.sh), [online-fetch-vm.sh](./online-fetch-vm.sh) | all other downloads |
| [smoke-verifier-vm-authority.sh](./smoke-verifier-vm-authority.sh) and its [guest part](./smoke-verifier-vm-authority-guest.sh) | starts the test VMs and runs a mode in them |
| [vm-transient-storage.py](./vm-transient-storage.py) | the folder for everything large; [the queue](./VMS.md), memory and disk of the VMs |
| [native-tests.py](./native-tests.py), [x11_native_tests.py](./x11_native_tests.py) | the tests that need a display, a sound server or a second account |
| [licences.py](./licences.py) | collects the licences of all libraries for the package; `build.py` and `build` call it |
| [windows-imports.py](./windows-imports.py) | refuses Windows programs that need more than Windows has; `build.py` calls it |
| [known-holes](./known-holes) | compares the Rust and Dart packages with the holes that are publicly known today, and says how far the origins of our own copies and of Git packages have moved on; needs the network |
| [native-codec-watch.sh](./native-codec-watch.sh) | pins of the libraries in C |
| [compare-apps.py](./compare-apps.py) | whether two Android apps are the same but for the signature ([how](../docs/RELEASE-VERIFICATION.md#android)) |
| [release](./release) | makes the draft of a release from finished packages; [how](../docs/VERSIONING.md#preparing-a-release) |
| [package-identity.py](./package-identity.py) | [versions](../docs/VERSIONING.md) |
| [stage-flutter-engine-sources.sh](./stage-flutter-engine-sources.sh) | the sources of the patched Flutter engine for Linux |
| [authenticate-windows-vs-layout.py](./authenticate-windows-vs-layout.py) | checks the origin of Microsoft's Build Tools; run it by hand when their list changes |
