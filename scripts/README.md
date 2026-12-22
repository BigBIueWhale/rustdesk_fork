# Build harness (`scripts/`)

This guide describes the build and verification entrypoints for the hardened fork.
[requirements.html](../requirements.html) defines their security and build contract;
[HARDENING_STATUS.md](../HARDENING_STATUS.md) records current evidence and OPEN /
STOP-SHIP obligations.

## Execution boundary

An ordinary-user Linux x86_64 host orchestrates authenticated disposable VMs.
Build tools, Docker daemons, RustDesk programs and test executables run inside
the guests. Acquisition uses an outbound-only guest network with no host port
forwarding; verification uses a separate no-NIC guest. Builders authenticate
their guest authority before execution and have no host-Docker fallback.

The Linux VM launchers use the shared
[transient-storage helpers](./vm-transient-storage.sh). Writable overlays,
provisioning images, source archives, input/seed media and tool temporary files
belong in one private, bounded, identity-checked workspace on the SSD.
[vm-transient-storage.py](./vm-transient-storage.py) alone defines where that is.
It refuses when the SSD itself is not mounted and never uses another filesystem.

The hard file ceilings and the live monitor remain active through exact process
joins and workspace retirement. The monitor also bounds what a verification guest
can write through its shares: 3 GiB for a published artifact and 1 GiB for the run
diagnostics.

No process of a run outlives its launcher. The kernel kills the VM, its exporters
and the capture processes when the launcher dies, the monitor kills whatever else
still holds the run's lock, and a VM whose monitor or supervisor dies is stopped.

### The run queue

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

#### Large runs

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

#### Results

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

### Running a commit before it lands

The main checkout runs only pushed master. A detached lane worktree runs its own
clean commit, landed or not, through the same command. The inputs (`online/`,
`.harness-state/`) are on the SSD, in `/media/user/EDK8/rustdesk_fork/`, for every
checkout; `python3 -I -S scripts/vm-transient-storage.py inputs` prints that place.
Launchers and acquisitions refuse when the SSD is not mounted, and before they write
bulk data to any other disk.
`VERIFIER_VM_SOURCE=admitted` in its output records the exact commit, the tree and
whether the commit has landed. Builds publish to `vm/artifacts/<kind>/<commit>/`
on the SSD; replay workloads read that cache and accept only artifacts of landed
commits. The Dart and Rust audits and release builds require pushed master. A lane
never writes the shared boot cache; test a changed deriver with `--base-readonly-test`.

Create the worktree with `umask 022`, or run `chmod -R go-w` on it once: the
launcher refuses to run from group-writable source.

### Building the program

`scripts/build deb` makes `rustdesk-VERSION.deb` from the current commit and `scripts/build apk` the application for phones,
in the sandbox of `scripts/fast`: twice, and only two equal packages count. It takes the source from Git, compares every
input that it uses with that input's own pin, and shows the build nothing else; there is no network. A build takes 5 to 7
minutes and 5 GiB of memory, 6 GiB for Android, and puts the result into `build/packages/` on the SSD. Installing and
running it belongs in a VM. `scripts/build apk-x86_64` makes the same application for the Android emulator, which starts in a
VM of 6 GiB with nested KVM.

The build of an .apk needs what [fetch-android-inputs](./fetch-android-inputs) has downloaded: every file that Gradle may
use, Gradle itself and the Android SDK, each from its fixed public address and only with the right SHA-256. These files are
stored and not run, so this needs no VM.

The .apk is signed after both builds were compared. Until the final key exists, that is a test key in
`.harness-state/android-test-key/` on the SSD, and the name of the file ends in `TEST-KEY.apk`. A phone updates an
application only to one with the same key, so whoever has the test version must remove it before installing the final one.
The build refuses an .apk that has another version than `FORK_VERSION`, exports more than the manifest check allows, lacks
our libvpx, or in which Rust and Kotlin do not find each other's functions.

### Compiling and testing in seconds

`scripts/fast` compiles and runs unit tests in a sandbox on this machine, without a VM and without the queue: any
worktree, committed or not. `fast hbb_common lib - fs::` runs tests, `fast check [linux] [flutter] [windows] [android] [dart]`
checks the types, `fast bridge` runs the bridge generator and `fast flutter test/NAME_test.dart` Flutter tests.
Use it first; `fast` alone prints its usage and limits.

### Running chosen Rust tests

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
directory=/media/user/EDK8/rustdesk_fork/online/inputs/.rustdesk-NAME.XXXXXXXXXX
python3 -I -S scripts/verify-private-tree-closure.py --remove-private-root "$directory" \
    --expected-identity "$(stat -c '%d:%i' "$directory")"
```

Nothing is lost but the download. A finished file leaves that directory in one step, and the next run checks
every file that is in place against its pin.

## Inputs and run order

Run the following entrypoints from the repository root:

1. Authenticate inert bootstrap inputs with
   `bash scripts/online-fetch.sh --verifier-vm-inputs`.
2. Acquire the canonical `online/inputs` closure through
   `bash scripts/online-fetch.sh` in its acquisition VM. Explicit maintenance
   candidates remain outside that closure. After a change of `FLUTTER_VERSION`,
   `--flutter-inputs` acquires only what that change replaces.
3. Select the required workload through
   `bash scripts/smoke-verifier-vm-authority.sh MODE`. Without a mode it lists them.

Builds use the versions and digests in [pins.env](./pins.env), compare each input that
they use with its own pin, and run without a network. Two independent builds have to
give the same file.

Gradle refuses every plugin, library and metadata file that
[verification-metadata.xml](../flutter/android/gradle/verification-metadata.xml) does not
list with its SHA-256. Never let Gradle write that file: it would record whatever it
downloaded. Regenerate it from an acquired Gradle cache with
[authenticate-gradle-dependencies.py](./authenticate-gradle-dependencies.py), which checks
each file against its publisher and a second, independent source and records both. It refuses a
signing key that [signing-keys.tsv](../flutter/android/gradle/signing-keys.tsv) does not list for
the group of the file; check a new key before you add it. Review the diff.

`settings.gradle` refuses to build when verification is off or lenient, or when the file trusts
anything without a SHA-256. Gradle does not verify what it derived from its downloads in an earlier
run, such as transformed libraries, so every build of `scripts/build` begins with an empty Gradle home.

Recover the existing Android signing identity using
[ANDROID-SIGNING-RECOVERY.md](../docs/ANDROID-SIGNING-RECOVERY.md).
`gen-android-keystore.sh` creates a new identity; it cannot recover or replace
the key required by the committed certificate pin. Verify artifacts using
[RELEASE-VERIFICATION.md](../docs/RELEASE-VERIFICATION.md).

## Entrypoints

| File | Purpose |
| --- | --- |
| [pins.env](./pins.env) | Pinned versions, source identities, artifact digests and provenance. |
| [lib.sh](./lib.sh) | Shared pin loading, input validation, offline guards and repository checks. |
| [online-fetch.sh](./online-fetch.sh), [online-fetch-vm.sh](./online-fetch-vm.sh) | Bootstrap authentication and guest-only acquisition into the canonical offline inputs. |
| [smoke-verifier-vm-authority.sh](./smoke-verifier-vm-authority.sh) | Host orchestration for the authenticated no-NIC verifier VM and its focused workload modes. |
| [smoke-verifier-vm-authority-guest.sh](./smoke-verifier-vm-authority-guest.sh) | Guest authority setup, workload execution, evidence and owned cleanup. |
| [vm-transient-storage.py](./vm-transient-storage.py), [vm-transient-storage.sh](./vm-transient-storage.sh) | SSD workspace location, the run queue with its RAM and disk reservations, storage limits, monitoring, retirement and crash recovery for Linux VM orchestration. |
| [run-named-tests.py](./run-named-tests.py) | Guest side of `--named-tests`: builds the chosen test targets and checks which tests matched and ran. |
| [vm-host-network.py](./vm-host-network.py) | Inherited host socket restrictions and listener-observation retention for offline verification. |
| [build](./build) | Builds the finished Debian package or Android application from a commit, twice, and compares. |
| [fetch-android-inputs](./fetch-android-inputs) | Downloads the files for Gradle and the Android SDK that `build` uses, by their SHA-256. |
| [fast](./fast) | Compiles and tests a worktree in a sandbox, without a VM. |
| [stage-debian-systemd-runtime-libs.sh](./stage-debian-systemd-runtime-libs.sh) | Runtime-library staging for the verifier's `--debian-systemd-lifecycle` workload. |
| [test-android-owner-state.sh](./test-android-owner-state.sh) | Focused production Kotlin state tests used by `--android-owner-tests`; framework and device acceptance remain separate. |
| [smoke-flutter-peer-presentation.sh](./smoke-flutter-peer-presentation.sh) | Source-bound Linux/X11 production-peer and viewer presentation scenarios inside the verifier VM. |
| [apple-conform-check.sh](./apple-conform-check.sh) | macOS/iOS source conformance and target compilation; signed artifacts and native Apple execution require their own acceptance. |
| [authenticate-gradle-dependencies.py](./authenticate-gradle-dependencies.py) | Authenticates an acquired Gradle cache from two independent sources per file and writes Gradle's verification metadata. |
| [vm-run-sockets.py](./vm-run-sockets.py) | Refuses an acquisition run when one of its own processes has a network listener. |
| [link-android-sdk.sh](./link-android-sdk.sh) | Joins the pinned NDK to the read-only Android SDK for Gradle. |
| [stage-flutter-engine-sources.sh](./stage-flutter-engine-sources.sh) | Acquires every source of the patched Linux engine for the pinned Flutter in one run. |
| [gen-android-keystore.sh](./gen-android-keystore.sh) | Guest-only creation of a new signing identity, subject to the signing-recovery restriction above. |
| [windows-helper-runtime.sh](./windows-helper-runtime.sh), [provision-windows-vm.sh](./provision-windows-vm.sh) | Windows helper authority and golden-VM preparation, subject to the storage restriction above. |
| [run-windows-rust-check.py](./run-windows-rust-check.py) | Guest side of `--windows-rust-check`: runs the cargo checks, stands in for the C compiler and lists what was not compiled. |
| [windows-vs-layout.py](./windows-vs-layout.py), [windows-vs-layout.tsv](./windows-vs-layout.tsv) | Pinned Visual Studio Build Tools files for the golden Windows image, and the program that lists and acquires them. |
| [authenticate-windows-vs-layout.py](./authenticate-windows-vs-layout.py), [test-authenticate-windows-vs-layout.py](./test-authenticate-windows-vs-layout.py), [windows-vs-layout-record.tsv](./windows-vs-layout-record.tsv) | Checks the origin and identity of each of those files, a trial with altered files, and the record of the last check. Run both by hand when the list changes; `online-fetch.sh` refuses a list without its record. |
| [build-windows.ps1](./build-windows.ps1) | Windows x86_64 executable/MSI recipe executed inside the disposable Windows guest. |
