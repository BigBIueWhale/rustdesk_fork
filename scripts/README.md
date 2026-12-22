# Build and test

Everything runs on one Linux computer (x86-64) as an ordinary user, never as root.

```sh
scripts/fast check                               # does it compile? Linux, Flutter, Windows, Android, Dart
scripts/fast rustdesk lib linux-pkg-config       # the tests of the program; add a word to choose some
scripts/fast hbb_common lib -                    # the tests of the shared library
scripts/fast flutter test/NAME_test.dart         # the tests of the windows
scripts/build deb                                # the package for Debian and Ubuntu, from the present commit
scripts/build apk                                # the app for Android phones and tablets
```

`scripts/fast` takes the worktree as it is and needs seconds to minutes. `scripts/build` takes the present commit out of Git, builds twice, and
gives a package only if both are equal; `--once` leaves out the second time. Both run in a sandbox without a network. The result of a build is in
`build/packages/`. One build takes 5 to 7 minutes and 5 GiB of memory, 6 GiB for Android.

The app is signed after the comparison. Until there is a final key, that is a test key in `.harness-state/android-test-key/`, and the name of the
file ends in `TEST-KEY.apk`. A phone updates an app only to one with the same key, so the test version has to be removed before the final one can be
installed. `scripts/build apk-x86_64` makes the same app for the Android emulator, which starts in a VM of 6 GiB with nested KVM.

Whatever opens a port, installs something or starts the program does not belong on your computer. It runs in a VM without a network:

```sh
bash scripts/smoke-verifier-vm-authority.sh              # lists the modes
bash scripts/smoke-verifier-vm-authority.sh --queue      # who is running, who is waiting
```

## The first time

1. *Tools.* QEMU with KVM, Docker's `rootlesskit`, `bubblewrap`, Python 3.
2. *A place for large files*, about 150 GB on an ext4 disk of its own. It is written into
   [vm-transient-storage.py](./vm-transient-storage.py) (`STORAGE_MOUNT`) and so far fits only the computer on which this fork is made. **Change it
   for yours.** Everything else asks this program: `python3 -I -S scripts/vm-transient-storage.py inputs` prints where the downloads are.
3. *Downloads.* `bash scripts/online-fetch.sh --verifier-vm-inputs`, then `bash scripts/online-fetch.sh`. It
   runs in a VM of its own, and every file is compared with its SHA-256 in [pins.env](./pins.env). For the Android app also
   `scripts/fetch-android-inputs`: it only stores files and runs none of them, so it needs no VM. These two are the only steps with a network.

A build compares each input with its pin again and stops with its name if one is missing or different. After a change of the Flutter version,
`online-fetch.sh --flutter-inputs` fetches only what that changes.

### Android's libraries

Gradle refuses every plugin, library and metadata file that
[verification-metadata.xml](../flutter/android/gradle/verification-metadata.xml) does not list with its SHA-256. Never let Gradle write that file:
it would record whatever it has downloaded. [authenticate-gradle-dependencies.py](./authenticate-gradle-dependencies.py) makes it from an acquired
cache, compares each file with its publisher and a second source, and refuses a signing key that
[signing-keys.tsv](../flutter/android/gradle/signing-keys.tsv) does not list for its group. Check a new key before you add it, and read the diff.

`scripts/fetch-android-inputs` downloads the files on that list, Gradle itself and the Android SDK. Gradle does not check what it made from its
downloads in an earlier run, so each build begins with an empty Gradle home.

## The queue of the VMs

The launchers queue by themselves, for up to six hours. At most four runs overlap.
`bash scripts/smoke-verifier-vm-authority.sh --queue` shows who runs, who waits and
why, since when, and the reserved and available memory.

A run starts when all of these hold:

- Its memory fits: guest memory plus 1 GiB for QEMU and its helpers, on top of what
  the active runs reserved but have not used yet, while 6 GiB stay free for the
  machine's other workloads.
- Its disk limits fit on the SSD beside those of the active runs and 64 GiB of headroom.
- No earlier run could start instead. Later runs may pass an earlier one for 10 minutes;
  then no later run starts, and the active ones finish. This protects one run at a time:
  the first that would fit if nothing else ran, or did so within the last minute. A run
  that would not fit even alone holds up no other run, nor does one whose launcher is
  stopped (Ctrl-Z). A stopped run can still keep an exclusive job (see below) waiting.
- It is alone, if it changes what the others read (every acquisition, and the run in the
  main checkout that publishes the boot cache) or if the noise of another guest could
  hide what it looks for (the PAKE timing comparisons). When nothing is active, such runs
  start before the others, one after the other, for at most those 10 minutes. So queue the
  next step of a chain of acquisitions before the previous one ends, if it needs no new
  commit: then the other runs have to finish only once for several steps.

If memory or disk falls below the headroom for three seconds, runs stop, the youngest first,
and only as many as it takes. The next one gives the younger ones ten seconds each to return
their memory. With half of the headroom gone, it is at once and two seconds.

Every process of a run inherits the lock on its ticket in `vm/queue/`. The reservation
counts as long as that lock is held, so it ends with the last process of the run and
not because of a timeout. Runs also hold `locks/heavy.lock` in shared mode. Any other
RAM-heavy job takes that lock exclusively, so it never overlaps with a run and gets its
turn after the runs that came before it. **Do not
hold that lock around a launcher**: it would wait for its own caller, so it refuses at
once with status 2, as for other wrong usage; do not retry that. Do not take the lock
to wait for a turn either, because that stops new runs until the active ones finish.

### Large runs

A run needs its guest's memory and 7 GiB more: 27 GiB for a rebuild of the native
libraries, 23 GiB for the Flutter engine or `--apple-conform`.
Other projects often use so much of this machine that this is not there, and the queue can
only wait for them.

- While the memory would not be enough even with no run active, small runs keep passing.
  `--queue` says "it would not fit alone either". If that lasts for six hours, the run ends
  with status 75.
- Once it would fit alone, and earlier runs that also would have had their turn, small runs
  may pass it for 10 more minutes. Then no run that came later starts, and it starts when
  the active runs are over. That usually takes minutes, but a long build may still have hours
  to go. If its memory is gone for a minute, small runs pass again until it is back.
- If somebody else uses the memory for more than a minute just before its guest starts, it ends
  with status 75 and loses its place. If they do so later, the monitor stops it, and its work is lost.
- While it runs, hardly anything else fits beside it, and nothing starts beside the rebuild
  of the native libraries, because that is an acquisition. The time limits are twelve hours
  for that rebuild, 130 minutes for the engine and
  one hour for `--apple-conform`. Runs that wait behind it for six hours end with status 75.

So look at `--queue` first: `available`, plus what the active runs use, must be above the
number. If it is not, choose a quiet time or ask the owner of the machine for memory. Start the
run detached, and do not withdraw it because small runs pass: a new launch goes to the end.

### Results

Status 75 means that there was no turn in time, that RAM or disk ran short before or during
the run, or that a stopped process blocked the queue. Its results do not count, and a retry
may succeed. Any other failure is a real one.

Run anything that may queue detached. The source is checked before the wait and
again as soon as the run is admitted, and the run refuses if it changed in between.
Leave the worktree unchanged until the run ends: every run compares its harness
files again at the end, and some workloads compare the whole tree.

Follow [AGENTS.md](../AGENTS.md) before launching a VM. Separate media and Windows
VM paths require equivalent storage admission, limits, isolation and joined
cleanup before execution. Existing names, PID files or directory prefixes do
not authorize adopting or deleting leftovers.

## Special runs

### A commit that has not landed

The main checkout runs only pushed master. A detached lane worktree runs its own
clean commit, landed or not, through the same command. The inputs (`online/`,
`.harness-state/`) are at the place for large files, for every
checkout; `python3 -I -S scripts/vm-transient-storage.py inputs` prints that place.
Launchers and acquisitions refuse when the SSD is not mounted, and before they write
bulk data to any other disk.
`VERIFIER_VM_SOURCE=admitted` in its output records the exact commit, the tree and
whether the commit has landed. Builds publish to `vm/artifacts/<kind>/<commit>/`
on the SSD; replay workloads read that cache and accept only artifacts of landed
commits. The Dart and Rust audits require pushed master. A lane
never writes the shared boot cache; test a changed deriver with `--base-readonly-test`.

Create the worktree with `umask 022`, or run `chmod -R go-w` on it once: the
launcher refuses to run from group-writable source.

### Chosen Rust tests

`--named-tests` builds the test targets of one or more packages from the current commit and runs the
tests that the filters match:

```
bash scripts/smoke-verifier-vm-authority.sh --named-tests PACKAGE TARGETS FEATURES FILTER... [+ PACKAGE ...]
bash scripts/smoke-verifier-vm-authority.sh --named-tests rustdesk lib linux-pkg-config direct_service:: privacy_mode::tests::backend_
bash scripts/smoke-verifier-vm-authority.sh --named-tests cpace_it test:handshake,test:responder_deadline - --all + scrap lib linux-pkg-config android_frame
```

- `PACKAGE` is a member of the root workspace, or `rustdesk-privacy-cover`, whose workspace is
  `libs/privacy_cover`. The runner names such separate workspaces in `OWN_WORKSPACES`.
- `TARGETS` is a comma-separated list of `lib`, `test:NAME` and `bin:NAME`.
- `FEATURES` is a comma-separated list, or `-` for none. `rustdesk` and `scrap` need
  `linux-pkg-config`. The `flutter` feature is refused, because this mode generates no Rust bridge;
  `src/flutter*.rs` is therefore not compiled.
- A `FILTER` is a cargo test filter: it matches every test whose name contains it. `--all` alone runs
  every test of the targets.
- `+` starts another group of the same four parts. All groups run in one VM, in order, even after a
  failure; the run passes only if every group does. Put related packages into one run, because the
  queue costs more than the build.
- One run takes at most 78 words after `--named-tests`, each `+` included.

The run fails if a filter matches no test that can run, if a target contributes none, if a test
fails, or if the tests that ran are not exactly the tests that matched. The output has one
`NAMED_TESTS_FILTER` line per filter and target, and one `NAMED_TEST=ok` or `NAMED_TEST=ignored` line
per test. `matched=` counts only tests that can run; ignored ones are counted in `ignored=`.

A failed build or test prints its errors at once, and the first lines of every failed group again at the
end. The launcher shows only the last 240 lines; its failure message names the file with all of them.

It needs about 13 GiB of available RAM (a 6 GiB guest). The VM is stopped after about 20 minutes, all groups
together. Within that, the build of a group may take 10 minutes and the tests of each target 2 minutes.
The whole `rustdesk` library takes about 4 minutes to build. The tests run one at a
time as an ordinary user, with loopback as the only network and without a display, a D-Bus session or
root. Tests that need more have their own modes.

### Type check of the Windows code

```
bash scripts/smoke-verifier-vm-authority.sh --windows-rust-check
```

runs `cargo check` for `x86_64-pc-windows-msvc` on the library with the `flutter` feature and the generated bridge,
on the setup program and on the privacy cover. If they pass, it also checks the tests and probes that
`build-windows.ps1` compiles. It sees the code that these features and this target select. It uses the release profile where the Windows
build does, and one cargo call per package, so that a missing feature shows. It needs the input that
`online-fetch.sh --windows-check-inputs` acquires, and 13 GiB of available RAM (a 6 GiB guest). The checks may take
25 minutes and the VM 40; these limits are estimates until a run has been measured.

The run fails if a step fails, or if the compiler did not read the Windows source files that
[run-windows-rust-check.py](./run-windows-rust-check.py) names for it. On failure it ends with one
`WINDOWS_CHECK_ERROR` line per compiler error. On success it lists every native source that was not compiled
(`WINDOWS_CHECK_NOT_COMPILED`) and every Rust file that was not read (`WINDOWS_CHECK_NOT_READ`). Files outside that
list may stay unread without failing the run, and code behind an inactive `cfg` in a file that was read is not reported.

It is not a Windows build. It cannot see:

- C and C++ code, such as `wf_cliprdr.c`, `windows.cc` and the Flutter runner, and whether the Rust declarations
  of their functions are right;
- resources and manifests, the MSI, and everything in `build-windows.ps1`;
- linking: missing symbols, import libraries, DLL imports and linker flags;
- how the program behaves.

The bindings to libvpx, libyuv and opus come from the headers of the pinned Linux libraries, parsed for the
Windows target. They are right as long as both platforms build the same port versions.

## When something was interrupted

### Interrupted runs

Run diagnostics are under `vm/runs/` on the SSD, or in
`.harness-state/verifier-vm/online-fetch-runs/` for the acquisition launcher. When a
run fails but all of its processes and its workspace are gone, its diagnostics are
kept as `failed.*` and the next run can start; the newest sixteen are kept. There,
`output.log` is everything that the workload printed, also when the VM was stopped at
its time limit.

When a launcher is killed, the machine reboots, or cleanup is uncertain, the
workspace (`vm/workspaces/run.*`), the diagnostics (`run.*` in the directory above)
and, for the verifier launcher, an empty marker of the same name in
`.harness-state/verifier-vm/` remain, and every new run refuses. Then:

1. Run `python3 -I -S scripts/vm-transient-storage.py reconcile`. It deletes the
   workspaces whose ticket nobody holds, which proves that no process of the run is
   left, in this boot or an earlier one. Another run may be active meanwhile; its
   workspace stays.
2. Move the diagnostics `run.*` that the refusal names to `evidence/`, and remove the
   marker of the same name with `rmdir`. Leave the entries of an active run alone.
   If the run was a build, also move its unfinished `vm/artifacts/<kind>/<commit>/`.

### Interrupted downloads

A download that is interrupted starts again from the beginning. What it had written stays in a private directory
`.rustdesk-*.XXXXXXXXXX` in `online/inputs`, or in the directory of its candidate below `online/candidates`, and the next
run of the same request removes it.
That run refuses instead if the pins or `online-fixed-archive-output.py` have changed in the meantime, because it
cannot judge a directory that another version left. Then remove the directory by hand, with no run active or
queued:

```
directory="$(python3 -I -S scripts/vm-transient-storage.py inputs)/online/inputs/.rustdesk-NAME.XXXXXXXXXX"
python3 -I -S scripts/verify-private-tree-closure.py --remove-private-root "$directory" \
    --expected-identity "$(stat -c '%d:%i' "$directory")"
```

Nothing is lost but the download. A finished file leaves that directory in one step, and the next run checks
every file that is in place against its pin.

## The other programs here

| File | What for |
| --- | --- |
| [pins.env](./pins.env) | versions and SHA-256 of everything that is downloaded, and where each comes from |
| [fast](./fast), [build](./build) | compile, test, build; see above |
| [build-native-libraries.sh](./build-native-libraries.sh) | the four libraries in C ([more](../docs/NATIVE-CODEC-WATCH.md)) |
| [fetch-android-inputs](./fetch-android-inputs) | the downloads for the Android app |
| [build-windows.ps1](./build-windows.ps1), [build-windows-vm.sh](./build-windows-vm.sh) | the Windows installer, inside a Windows VM; not finished |
| [online-fetch.sh](./online-fetch.sh), [online-fetch-vm.sh](./online-fetch-vm.sh) | all other downloads |
| [smoke-verifier-vm-authority.sh](./smoke-verifier-vm-authority.sh) and its [guest part](./smoke-verifier-vm-authority-guest.sh) | starts the test VMs and runs a mode in them |
| [vm-transient-storage.py](./vm-transient-storage.py) | the place of all large files, the queue, memory and disk |
| [run-named-tests.py](./run-named-tests.py), [run-windows-rust-check.py](./run-windows-rust-check.py) | the guest part of these two modes |
| [smoke-flutter-peer-presentation.sh](./smoke-flutter-peer-presentation.sh) | two real programs, host and viewer, measured on the screen of the viewer |
| [apple-conform-check.sh](./apple-conform-check.sh) | type check for macOS and iOS, as far as Linux can |
| [known-holes](./known-holes) | compares the Rust and Dart packages with the holes that are publicly known today, and says how far the origins of our own copies and of Git packages have moved on; needs the network |
| [native-codec-watch.sh](./native-codec-watch.sh) | pins of the libraries in C |
| [audit.sh](./audit.sh), [dart-audit.sh](./dart-audit.sh) | the scanners of before, whose databases have expired |
| [package-identity.py](./package-identity.py), [fork-version.sh](./fork-version.sh) | [versions](../docs/VERSIONING.md) |
| [gen-android-keystore.sh](./gen-android-keystore.sh) | a new [signing key](../docs/ANDROID-SIGNING-RECOVERY.md) for Android |
| [stage-flutter-engine-sources.sh](./stage-flutter-engine-sources.sh) | the sources of the patched Flutter engine for Linux |
| [authenticate-windows-vs-layout.py](./authenticate-windows-vs-layout.py) | checks the origin of Microsoft's Build Tools; run it by hand when their list changes |
