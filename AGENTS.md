# RustDesk Guide

## Project Layout

### Directory Structure
* `src/` Rust app
* `src/server/` audio / clipboard / input / video / network
* `src/platform/` platform-specific code
* `src/client/` viewer; `src/direct_service.rs` listener; `src/ipc.rs`, `src/ipc/` channels between our processes
* `flutter/` UI
* `libs/hbb_common/` config / proto / shared utils
* `libs/scrap/` screen capture
* `libs/enigo/` input control
* `libs/clipboard/` clipboard
* `libs/hbb_common/src/config.rs` all options

### Key Components
- **Connection**: direct TCP, CPace (`libs/pake`, `libs/hbb_common/src/cpace.rs`), then `message.proto`; described in `requirements.html`
- **Screen Capture**: Platform-specific screen capture in `libs/scrap/`
- **Input Handling**: Cross-platform input simulation in `libs/enigo/`
- **Audio/Video Services**: Real-time audio/video streaming in `src/server/`
- **File Transfer**: Secure file transfer implementation in `libs/hbb_common/`

### UI Architecture
- Desktop: `flutter/lib/desktop/`
- Mobile: `flutter/lib/mobile/`
- Shared: `flutter/lib/common/` and `flutter/lib/models/`

### State and requirements
- `HARDENING_STATUS.md`: what works, how that is known, what is open. Change its sentence when you change the thing. No dates, commits or stories.
- `requirements.html`: what the product must do and must never do, and the protocol.
- `scripts/fast` compiles and tests in seconds; `scripts/build` makes the packages. See `scripts/README.md`.

## Rust Rules

* Avoid `unwrap()` / `expect()` in production code.
* Exceptions:

  * tests;
  * lock acquisition where failure means poisoning, not normal control flow.
* Otherwise prefer `Result` + `?` or explicit handling.
* Do not ignore errors silently.
* Avoid unnecessary `.clone()`.
* Prefer borrowing when practical.
* Do not add dependencies unless needed.
* Keep code simple and idiomatic.

## Tokio Rules

* Assume a Tokio runtime already exists.
* Never create nested runtimes.
* Never call `Runtime::block_on()` inside Tokio / async code.
* Do not hide runtime creation inside helpers or libraries.
* Do not hold locks across `.await`.
* Prefer `.await`, `tokio::spawn`, channels.
* Use `spawn_blocking` or dedicated threads for blocking work.
* Do not use `std::thread::sleep()` in async code.

## Editing Hygiene

* Change only what is required.
* Prefer the smallest valid diff.
* Do not refactor unrelated code.
* Do not make formatting-only changes.
* Keep naming/style consistent with nearby code.

## Bulk Storage, RAM and Disposable VMs

### Bulk storage

* Put all bulk data on the 8 TB SSD, under `/media/user/EDK8/rustdesk_fork/`:

  | Directory | Contents |
  | --- | --- |
  | `lanes/` | lane worktrees |
  | `build/` | build outputs and caches |
  | `vm/` | VM images, overlays and run workspaces |
  | `online/` | acquired inputs and candidates, for every checkout |
  | `.harness-state/` | boot cache, run markers and older evidence, for every checkout |
  | `scratch/` | container output and temporary files |
  | `research/` | research clones and downloads |
  | `evidence/` | retained evidence too large for the repository |
  | `locks/` | lock files |

* Everything on that SSD outside `rustdesk_fork/` belongs to other projects. Never read, write or delete it.
* The root filesystem is nearly full. Put nothing new and bulky there or in `/tmp`, and that includes the main checkout and container writable layers: bind-mount outputs onto the SSD and point tool temporary directories at `scratch/`.
* Check that `/media/user/EDK8` is a mounted filesystem before writing to it. If it is not, stop bulk work; never fall back to the root filesystem.
* Delete your own scratch when you no longer need it. Never delete anything this work did not create, and preserve source, canonical offline inputs and unrelated host data.

### RAM admission

* RAM is the scarcest resource on this machine. RAM-heavy means any build, a `cargo check` of the main crate, a VM, an emulator, or a container likely to use more than about 2 GB.
* The VM launchers queue by themselves, across all lanes. At most four of their runs overlap, and only when the memory for all of them is there with 6 GiB to spare. `bash scripts/smoke-verifier-vm-authority.sh --queue` shows the queue. Never hold `/media/user/EDK8/rustdesk_fork/locks/heavy.lock` around a launcher, and never take it just to wait for a turn.
* Compile and run unit tests with `scripts/fast`, not in a VM: it takes seconds, needs no commit and no lock, limits its own memory, and gives way to the VMs. Whatever listens, installs or runs the application stays in a VM.
* Run any other RAM-heavy job alone: hold an exclusive `flock` on that lock for the whole job, including its cleanup. It waits for the active runs and keeps new ones out. Check `free -g` after taking the lock and before starting; if headroom is short, release the lock and wait.
* Give every container an explicit `--memory` limit, and every VM a fixed memory size.
* Prefer the narrowest compile that settles the question.

### Disposable VMs

* Use the shared `scripts/vm-transient-storage.py` and `.sh` orchestration for disposable Linux VMs.
* Keep writable overlays, provisioning raw/partition images, input/seed media, source archives/bundles, and tool temporary files in one bounded, identity-checked, private workspace on the SSD, never in RAM (`/dev/shm`).
* Admit guest RAM, scratch capacity, and host headroom before creating bulk files. Keep hard file-size ceilings and the live memory/storage monitor enabled; refuse when resources are insufficient.
* Keep the run's queue ticket locked through exact process joins and workspace retirement. An uncertain owner or cleanup retains its marker and blocks another run.
* Do not execute another VM launcher until it provides equivalent storage admission, limits, isolation, and joined cleanup. This includes the separate media and Windows VM paths, whose storage acceptance remains open.
* Retain only bounded evidence and intentional authenticated caches/artifacts.
* Reuse source-bound artifacts and run focused checks. Repeat a passed check only for a relevant change, failure, or unresolved concern.

## Localization (`src/lang/*.rs`)

Each file is a `HashMap<key, translation>`. Layout:

* `template.rs` is the master list of every key. **Never edit it** as part of translation work.
* `en.rs` holds only the keys whose English display text differs from the key itself.
* Every other file (`de.rs`, `fr.rs`, …) carries the full key set; an untranslated entry has an empty value: `("key", "")`.

### Finding the English source for a key

When filling an empty entry, determine the source English text with this rule:

* If `key` exists in `en.rs` **with a non-empty value**, that value is the source text (look it up in `en.rs`).
* Otherwise the **key string itself is the source text** (the key is already plain English).

Then translate that source into the file's target language (infer the language from the file's existing non-empty entries / filename).

### Translation hygiene

* Only fill empty values. Never change keys, and never touch existing non-empty translations.
* Preserve placeholders (`{}`) and escape sequences (`\n`, `\"`) exactly as in the source.
* Do not translate brand or technical tokens: `RustDesk`, `Socks5`, `TLS`, `UAC`, `Wayland`, `X11`, `TCP`, `UDP`, `2FA`, `RDP`, `D3D`, etc.
* Copy URL values (e.g. `doc_*` keys) verbatim from `en.rs`.
