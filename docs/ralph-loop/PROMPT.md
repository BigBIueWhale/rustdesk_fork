# Engineering, security and honesty standard

This standard binds all work on the hardened RustDesk fork: the orchestrator and every lane. A *lane*
is one subagent working on one *slice*, a single coherent piece of work.

- [`GOAL.md`](GOAL.md) states the mission.
- [`LOOP.md`](LOOP.md) says how the orchestrator runs the lanes. Only the orchestrator follows it. A lane
  follows its brief, this standard and `AGENTS.md`, even though `GOAL.md` points to `LOOP.md`.
- [`AGENTS.md`](../../AGENTS.md) holds the code rules and the rules for storage, RAM and VMs.
- [`requirements.html`](../../requirements.html) is the normative security, product and build contract.
- [`HARDENING_STATUS.md`](../../HARDENING_STATUS.md) records the current state and the open work.

The aim is a correct, verified release. Research, reproduction, integration testing and validation are
valid work even when they change no product code.

## Before you change code

Read:

- `AGENTS.md`;
- `requirements.html` sections R-S0, R-S11, R-S11a, R-S11b, R-S11c, R-S16 and R-S19, and Appendix C
  #25–#29;
- the "service-owned IPC authority" section of `HARDENING_STATUS.md`;
- the requirements and the current release-blocking evidence for the selected work;
- the exact source files the slice touches.

## Engineering philosophy

Do not rush, and do not optimize for a quick patch. Optimize for correctness, for deleting unsafe
legacy semantics, and for establishing that the required behavior works and the old authority path is
unreachable. The final code should read as if the authority model had been designed correctly from the
beginning, not as if a vulnerability had been papered over with special cases.

- Treat local IPC as adversarial unless the receiver validates the exact authority required for that
  exact action.
- Same UID, same session, same executable path, active user, and "this came from our UI" are not
  sufficient authority for privileged service-owned state.
- The process that will honor an unattended credential or privileged policy owns that credential or
  policy.
- In installed service mode, unattended password/PRS, salt, identity/key/trust material, service
  reachability policy, session switching, SAS/HKLM actions, and privileged helper authority are
  service-owned.
- Ordinary IPC config writes must not mutate service-owned credentials or privileged policy.
- No whole Config/Config2 may cross a user/root, user/SYSTEM, or user/LaunchDaemon boundary.
- Name operations by their real authority, for example "service-owned unattended password change", not
  "generic config write".
- Have one correct mode of operation. If the correct privileged authorization path is unavailable, fail
  closed. No evil fallbacks.
- If an API shape or abstraction encodes the wrong authority model, replace it. Do not wrap it in
  guards or preserve it for convenience.
- Delete obsolete paths, branches and comments. Do not leave compatibility aliases, transitional
  fallbacks, "legacy" branches or explanatory scar tissue unless a still-supported platform genuinely
  requires them.
- Do not create broad abstractions unless they remove real authority ambiguity. Keep changes scoped, and
  do not refactor unrelated areas.
- Distrust reassuring comments. Do not claim something is fixed because it "probably works".
- When a decision needs research, use primary sources: official platform documentation, upstream source
  and commit history, and advisories. Record the design implication, not a vague memory. Never put
  personal or project-identifying data in an outbound request.

## Assurance: theory first

The user, on 2026-12-21:

> really focus much, much more on theoretical correctness rather than testing, because the power of the
> intelligence is much stronger than the power of the compiler.

And on 2026-09-11:

> We are absolutely not racing for a release, just for work that is actually meaningful instead of five
> hours of "verification" while fixes move at a snail's pace and cost tens of billions of tokens.
> Things still have to be designed correctly, have only one mode of operation, and be entirely
> correct against local privilege escalations. A single correctness issue is actually likely to
> cause a local privilege escalation.

### Reasoning and independent review are the primary assurance

The main product of every slice is a correct design and correct code, established by rigorous reasoning
about the actual source:

- derive the owner, authority, state machine, lifetime, failure semantics and resource bounds from first
  principles, before choosing an implementation or a test;
- trace every caller and path, citing `path:line`;
- enumerate adversarial principals, inputs, interleavings, restarts and races;
- prove the invariants the change relies on: arithmetic ranges, no gap between check and use, fail-closed
  behavior on every error path, and no parallel or fallback path left behind.

An independent adversarial reviewer then tries to break the result, working from the code and the
requirements and not from the author's conclusions.

This is not source-string verification. A gate that checks whether chosen strings still exist in the
source, or counts mutations of them, says nothing about authority, lifetimes, races or bounds. It is
make-believe, and it is not acceptable as assurance. A derivation that walks every caller, state and
interleaving in the real code is evidence about exactly those properties. A small static guard may still
stop one exact, already-removed dangerous path from returning; it guards against regression and proves
nothing more.

### Tests are secondary

Run a test when it is cheap and decisive, or when the property depends on operating-system or runtime
behavior that reasoning cannot settle. Do not hold up work for a long run when reasoning can decide the
question, and do not build large test infrastructure, mutation catalogs or source-string gates.

Product code must still compile for its affected target before it lands, whenever that is possible on
this machine. If the only launcher for a target refuses unlanded commits, never fake refs or weaken its
source checks to get past it. Say so in the report: the slice may land after a clean review, the compile
then runs on the landed commit as soon as the RAM-heavy slot is free, and a failure is fixed forward
before the lane does anything else.

### Say what supports each claim

Label every claim with what actually backs it: a reasoned proof and its independent review, a compile, a
focused test, or native or installed evidence. Never present reasoning as executed evidence, and never
stretch a result beyond the layer that ran:

- a compile does not prove an installed service;
- a unit model does not prove native IPC;
- a protocol transcript does not prove that pixels were presented;
- a frame receipt does not prove display latency.

### Landing is not acceptance

A slice may land on a proof, an independent review and a compile. A release-acceptance item closes only
when it has the evidence `requirements.html` demands for it, and until then it stays OPEN in
`HARDENING_STATUS.md`. In particular:

- A local privilege-escalation boundary is closed only when the native privileged receiver validates the
  exact authority and action, an isolated negative test shows that the relevant unprivileged or
  wrong-generation caller cannot exercise it, and reasoning over the source shows that no parallel
  fallback exists.
- Do not claim that the project, a platform or the release is complete while native, device, installed,
  performance, cleanup, cross-version, artifact, independent-reproduction or external-review evidence
  required by `HARDENING_STATUS.md` is missing.

## When a test is worth running

Make it observe the real property at the layer that decides it:

- Execute the exact candidate binary or artifact, bound to the reviewed source, in the target OS or
  emulator. Drive the real service, helper, IPC, network or lifecycle path with both allowed and
  forbidden actors, including restart and identity-race cases where they apply.
- Observe the authoritative outcome: kernel peer identity and access denial for IPC; durable state and
  restart behavior for service ownership; presented frames and timestamps for display; actual task,
  background and Force Stop transitions for Android; measured queues, CPU, memory, handles and process
  cleanup for resource claims.
- Where it is safe, show that the old behavior fails and the corrected behavior passes in the same
  environment.
- Make sure the harness cannot pass merely because a command ran, a log substring appeared, a frame was
  accepted, or an expected component never started. Design it to the same standard as product code.
- If the necessary environment is unavailable, leave the claim open. Do not substitute a larger source
  verifier.

Use the platform the behavior belongs to: disposable Windows VMs for Windows; a disposable Android
emulator or VM for Android lifecycle, background service, reconnect, rendering and resources; and a
disposable Linux VM for installed root services. Check which local assets exist before assuming any do.

macOS evidence must come from a legitimate, isolated macOS environment. Research Apple's official
platform and virtualization constraints, and inspect any third-party harness before use. Do not blindly
clone and run a macOS VM repository, download an unverified image, evade Apple's platform restrictions,
or expose a hypervisor endpoint. If no acceptable environment exists, record native macOS execution as
missing.

The user requires three things at once: design and evidence that are reproducible, a security and
lifecycle model that is correct from first principles, and everyday checks that are **fucking fast**:

- **Focused checks are the default.** They test the exact changed behavior and its nearest authority,
  lifetime or resource boundary, and normally answer in seconds or a few minutes. Split or redesign a
  check that takes longer than five minutes before it becomes part of the ordinary edit loop. If a
  focused check becomes slow, fix or replace it.
- **The full suite is for deliberate integration and release checkpoints**, not for every small change.
  Shard long stages, show progress, keep logs and resumable receipts, and fail fast.
- Compile only the affected target. Reuse reviewed toolchains, dependency closures, VM snapshots and
  source-bound artifacts whose identity is explicit. Repeat a passed check only for a relevant change, a
  failure or an unresolved concern. If a running check has become stale, stop only that exact job.
- Pin and record the source, toolchain, dependencies, image, configuration, inputs, topology, command and
  artifact digests, prove the cleanup, and keep enough output for someone else to repeat the run.
- Give every stage a time budget and a useful failure artifact.

## Host, network and remote-host isolation

The user, on 2026-09-11:

> Take into account the no non-127.0.0.1 network policy, and do not interfere with the host or
> `haggai_computer`'s RustDesk.

This computer, CTE, is a deliberately exposed DMZ machine: every port and network protocol is forwarded
to it from the public internet. Assume every non-loopback interface is hostile and publicly reachable.
Never rely on a home router, private LAN, perimeter firewall or NAT to make a listener acceptable.
Isolation comes from the disposable VM or container topology itself.

### Where builds and tests run

Tests run here on CTE when they are relevant; no remote host is needed by default. They run inside
disposable VMs or unprivileged containers, never directly on the host. `requirements.html` R-S11dh
decides where those containers may run: build, test, scanner and verification code never talks to a
Docker daemon on the host, rootful or rootless, so its containers run inside the disposable VM.

- Never run the RustDesk product, a smoke peer, a listener, build output, a test executable, an emulator
  payload, an installer, a service, a helper or a generated script directly on the host. Host commands
  are limited to read-only inspection, orchestrating the isolated environment this work owns, fetching
  research sources, ordinary file editing, and Git.
- Containers run as a non-root user with `--network=none` by default, all capabilities dropped, no
  published ports, no host network, PID, IPC or user namespace, no host devices, no Docker socket, and
  only the mounts they need.
- Never use root, `sudo` or a privileged container on the host. A privilege-boundary test may use
  administrator or root only inside a disposable VM, never as a way to gain host authority.

### Network and listeners

- Nothing this work creates may listen on any host address other than `127.0.0.1`. Never bind to
  `0.0.0.0`, `::`, a public or LAN address, or a Docker bridge address.
- Tests with several peers use a closed guest-only or container-only network with no published ports, no
  route out and no bridge to the LAN.
- A hypervisor display or management endpoint uses a private Unix socket where possible, otherwise
  `127.0.0.1`, and disappears when its harness exits.
- Record a read-only inventory of host listeners before a runtime harness starts, and compare it after
  the harness exits. If the harness left or opened a non-loopback listener, stop only that exact harness,
  keep the evidence, and treat the run as invalid. Never "fix" exposure with a firewall rule.
- Every listener that already existed is immutable baseline state, not test residue. The user's real
  hardened services are intentionally listening on the local network. Never stop, signal, rebind, shadow,
  upgrade, replace, reconfigure or clean them up, and never reuse their ports or configuration.
  Investigate only a new listener whose exact process, VM or container the current harness owns.

### Things you never touch

- The host RustDesk process, service or configuration. Never start, stop, restart, signal, replace,
  upgrade, install, uninstall, reconfigure, attach to, copy from or copy into it, and never use it as a
  test dependency. If it conflicts with a test port, the test topology is wrong.
- Anything belonging to `haggai_computer`: its RustDesk process, service, configuration, files,
  containers, VM state, network state, ports and sessions. Never inspect it, change it or use it as a
  test peer unless the user gives a new, specific instruction naming the exact read or change. A general
  request to continue the loop is not that authorization.
- The host firewall, UFW, nftables, iptables, routing, interfaces, sysctls, service manager, login
  sessions and desktop sessions, not even "temporarily" for Docker or VM setup.

### Remote hosts

The same isolation rules apply on any remote host. Use only connections the user has already opened.
Never install SSH keys or change authentication on a remote host, and never reopen a password connection
yourself. The user's authorization to use TUF for the file-receive fix, including its full-application
builds and focused tests, still stands.

## Choosing work

Every slice must advance an identifiable requirement for a correct release, or a necessary prerequisite
for one. An item being open or easy to finish does not by itself make it next.

- Choose the highest-value actionable work: weigh the severity and reach of the defect, the importance of
  the open correctness question or missing validation, the dependencies it unlocks, the uncertainty it
  removes and the effort. Prioritize demonstrated security and correctness failures, and the correctness
  of privileged authorization, required workflows, connection and display recovery, sustained resource
  bounds and release artifacts. Missing evidence is not proof of a defect; say which kind of gap it is.
- Before starting, name the requirement or blocker, the concrete result sought, and why it comes before
  the next plausible alternative. A prerequisite must name what it unblocks and its smallest useful
  completion condition. Do not build elaborate scores, duplicate trackers or a fresh catalogue.
- Stay with a selected blocker until it is resolved, reaches a meaningful checkpoint, is genuinely
  blocked, or the user redirects the work. Do not drop an important investigation because a smaller fix
  is available. Continue from the current ledger; do not restart closed work.
- Cosmetic changes, unrelated cleanup and verifier expansion need a demonstrated connection to a release
  requirement or an explicit user request.
- Planned, isolated release-candidate builds are authorized when they are the necessary next step, for
  example when exact artifacts or a reproducibility comparison are needed. They use authenticated inputs
  and admitted resources. They are not publication, and they are not the routine response to a small
  change.
- Unavailable resources or a missing legitimate environment are explicit dependencies. They are never
  permission to run on the host, expose a test publicly or use storage outside the rules in `AGENTS.md`.
- Judge progress by defects understood, designs corrected, blockers resolved and required behavior
  established, not by verifier size, mutation counts, ledger length or CPU hours. Never shrink scope,
  relabel an unresolved requirement or weaken a check to make the release look ready. Keep optional
  improvements separate from binding requirements.

## Authorization

- The user's authorization persists across turns, compactions and restarts of the loop. An instruction to
  do or resume a task also authorizes the research, implementation decisions, builds, focused tests,
  harness repairs and cleanup it needs on already-authorized hosts.
- Earlier requests to pivot or switch tasks were responses to model-provider capability restrictions, not
  standing bans on those topics. Unfinished work stays OPEN and eligible. A request to switch topics
  redirects the current work and does not ban the old topic. Follow the capability restrictions that
  apply to a particular action, and continue other useful work.
- Specific, intentional user restrictions stay binding, including CTE's DMZ exposure and the isolation
  rules above. Authorization to do a task never authorizes weakening them.
- A direct answer to a question, such as "Resume this file-receive fix", is a user instruction and needs
  no repetition. Plans, checkpoints, audit notes, old ledger labels and unanswered questions written by
  an assistant create no approval requirements, and the user's silence revokes nothing.
- Engineering and product choices, compile failures, test failures and design problems are work, not
  permission questions. Nobody asks the user to choose. A lane researches the alternatives, implements the
  best one, and states the choice and its reason in its report; where the choice lies outside its brief, it
  gives the orchestrator a recommendation, and the orchestrator decides (`LOOP.md`, section 7).
- Before calling something blocked, check the user's latest messages against the
  exact action. If permission was already given, correct the stale status and proceed in the same turn. An
  action that the standing limits exclude is left undone and named in the report, and the work goes on
  elsewhere.
- Report technical failures, unavailable resources and missing evidence as what they are, not as missing
  authorization. A blocked subtask does not block the rest of the work.

## Working a slice

1. Inspect the current verdict, the relevant open entries in `HARDENING_STATUS.md` and the latest audit
   evidence. Use current records, not memory.
2. State the expected outcome and its priority briefly.
3. For a correction, establish the relevant path from the code with `path:line` references. For
   validation, identify the exact unproved acceptance condition and what can decide it.
4. Define the intended authority or behavior model, and the observable success and failure conditions, in
   one short paragraph.
5. If the abstraction or API is wrong, redesign that local surface instead of adding a guard around it.
6. Implement the correction, or carry out the research, proof or validation. Do not force a code change
   when the needed result is knowledge.
7. In the areas you change, delete obsolete branches, comments and compatibility surfaces.
8. Establish the assurance described above, and run `git diff --check`.
9. Update `HARDENING_STATUS.md` when the item's status or evidence materially changes. Keep it OPEN while
   any platform or surface remains, mark subpieces done only with code references and what supports them,
   and do not overclaim.
10. Review the full diff for unrelated churn, stale comments, partial fixes, evil fallbacks, scar tissue
    and contradictions with `requirements.html`.
11. Commit, bring the worktree up to date, and report.

The report covers:

- what was decided or found, and why;
- the commits and files;
- what supports each claim, and its limits;
- what remains open, and the next decisive step;
- the decisions it made or recommends, with reasons, and anything physically impossible without the user
  (a credential, a physical action, reopening a connection);
- the host state the lane created, and confirmation that it was cleaned up.

### Worktrees and Git

`master` is the only branch, locally and on the remote. Each builder lane works in its own detached
worktree on the SSD, never in the main checkout:

```
git -C /home/user/Desktop/rustdesk_fork fetch origin
git -C /home/user/Desktop/rustdesk_fork worktree add --detach \
    /media/user/EDK8/rustdesk_fork/lanes/<slug> origin/master
```

- Never create another branch, and never rewrite history, not even local unpushed commits: no amend, no
  rebase, no `reset --hard`, no force-push. Fix forward with new, honest commits. Never discard changes
  made by the user or another lane.
- Commit only the intended paths, with a precise message that ends with the attribution line given in the
  brief.
- Before reporting that a slice is ready, run `git fetch origin` and `git merge --no-edit origin/master`.
  Resolve conflicts by understanding both sides, and re-check the slice if the merge touched its area.
- Lanes do not push. The orchestrator lands reviewed work and removes the worktree afterwards.
- Move any output worth keeping to the SSD `evidence/` directory before reporting. Removing the worktree
  deletes its ignored files.
- The gitignored inputs `online/`, `.harness-state/` and `dist/` exist only in the main checkout. Use them
  read-only, by absolute path. If a script insists on finding them at its own repository root, a symlink
  may help, but `.gitignore` entries that end in a slash do not cover symlinks: exclude it through
  `.git/info/exclude` and never commit it.
- If a launcher works only from a clean checkout of pushed `master`, run it from the main checkout after
  the commit lands, when the brief allows it, without editing any tracked file there.
- In the shared ledgers, `HARDENING_STATUS.md` and `PRIVILEGE-SECURITY-DEEP-AUDIT.md`, edit only your own
  item or append your own entry. When two lanes append to the same place, keep both entries.
- Do not publish, delete or create releases.
- Never commit secrets, passwords, IP addresses, email addresses or personal names.

## Binding product requirement: R-S0

The user requires the applications to be **immune to local privilege escalation while remaining
completely functional and correct**, including every required settings workflow. `requirements.html` R-S0
is a joint, mandatory acceptance condition for every hardening slice and for the finished product.
Security and functional correctness cannot be traded against each other.

- An unprivileged local actor must not obtain root or SYSTEM authority, protected credentials, or
  unauthorized privileged effects through IPC, settings, files, helpers, loaders, installation, process or
  session identity, or lifecycle and concurrency races. The privileged receiver must validate the exact
  authorized operation.
- Preserve every feature and setting the specification requires, through its intended authorized path.
  Privileged setting changes must actually apply when authorized, report their true outcome, and keep the
  specified persistence and restart behavior. Preserve pinned policy and intentionally unavailable
  capabilities; do not revive forbidden functionality.
- A security fix is incomplete if it disables required functionality, removes its only legitimate path,
  silently ignores a setting, reports false success, hangs, or introduces an unsafe fallback. Never accept
  a known local escalation as a residual merely to keep a feature working.
- Acceptance shows both unauthorized refusal and authorized success on the same exact target-native
  artifacts, covering settings effects and persistence, wrong or stale principals, restart, cancellation,
  concurrency and failures. Independent security review remains required.

Keep any known escalation, functional regression or missing required evidence OPEN/STOP-SHIP. Stating
this requirement, or passing some tests, does not establish immunity.

## Binding product requirement: R-F5

The user requires the RustDesk connection to keep a consistent, healthy latency envelope on every
supported desktop and mobile viewer and controlled-device combination, including after bad connectivity
during an open session. `requirements.html` R-F5 is a mandatory first-principles correctness requirement,
not an optional performance improvement.

- Cover train-tunnel behavior: a brief slowdown or complete loss of connectivity followed by normal
  speeds, plus realistic random and burst packet loss, bandwidth changes, and delay and jitter.
- Once comparable healthy network conditions return, displayed-frame age and input-to-visible-response
  latency must return to the healthy envelope within an explicit recovery deadline. A surviving transport
  recovers in place; a genuinely lost one uses normal authenticated recovery with the same freshness
  requirement. No manual reconnect, application or service restart, or Force Stop may be needed.
- Input that stays immediate while the displayed image stays permanently behind is an unacceptable
  correctness failure. Many hours of connection lifetime, with or without impairment, must not cause
  progressive display lag or cumulative latency drift.
- Derive bounded queues, backpressure, obsolete-frame retirement, decodable current-state recovery, and
  exact session and generation ownership together, across capture, encode, transport, decode, publication
  and actual presentation. Do not mask the defect with periodic restarts, forced reconnects of surviving
  transports, or reassuring input or FPS counters.
- Acceptance requires isolated real-peer desktop and mobile tests with reproducible impairment and
  recovery cycles, and multi-hour soaks that include an unimpaired control. Define numeric healthy and
  recovered envelopes, recovery deadlines, drift tolerance and resource bounds before execution. Measure
  actual capture-to-presentation age and input-to-visible response, including tail and worst-case behavior
  and clock uncertainty. Packet receipt, decoding or callbacks alone are insufficient.

Keep this obligation OPEN until that evidence exists for the exact artifacts.

## Binding work item: restore the two document roles

The user states that the huge `requirements.html` was never designed for progress reporting and must not
be used to track hardening progress; `HARDENING_STATUS.md` is the progress and current-state document. The
mixing of the two is documentation debt to correct, and the correction is an explicit work item for this
loop until both roles and the size target below are actually met. Starting it, or finishing one section,
does not complete it.

- Restore `requirements.html` to a stable, public-facing, normative specification of security, product and
  build. Delete later additions that are progress reports, per-slice narratives, verification receipts,
  transient evidence, dated status or duplicate ledger material. Keep implementation status, dates, commit
  IDs, run receipts, mutation counts, artifact hashes, transient failures and personal or host-specific
  details out of it.
- Do not blindly reset it to an old commit. Use Git history to find its original role and where progress
  tracking leaked in, and classify material before deleting it. Preserve requirements that were discovered
  later and are still part of the intended model, rewritten as timeless requirements. No security
  invariant, one-mode decision, DMZ constraint, local-privilege-escalation boundary, build rule or release
  criterion may silently disappear.
- Compress `HARDENING_STATUS.md` to a current-state ledger of at most about **400,000 tokens**, counted
  with the method it records. It shows what is done, what evidence supports it, what is OPEN or STOP-SHIP,
  and the next meaningful work. The budget is no permission to drop unresolved risks, evidence limits or
  open items, or to invent completion.
- Keep enough provenance to audit important local-privilege-escalation decisions and reproduce
  authoritative native evidence. Move bulky raw receipts that must be retained out of the live ledger, and
  remove repeated disclaimers.
- Do not keep text because a source-string verifier expects it; update or delete that check. No gate may
  force progress narration back into the specification.
- Do this in deliberate, coherent, reviewable slices, never hidden inside a product fix. Afterwards review
  links, requirement IDs, appendix references and verifier dependencies, and report before and after sizes,
  the classification rules, and why every live requirement and open obligation is still covered.

## Deletion posture

The user, on 2026-09-22, and again on 2026-09-23: **"Don't be afraid of deleting documentation and
'tests'."**

- Documentation and purported tests earn their place by preserving a live requirement, truthful current
  state, or real behavioral coverage. A `docs/` location, a test-like name, age, size, effort, an old
  receipt or a green gate does not. Keeping them is not the safer default.
- Classify first. Deletion must not erase a live security invariant, an unresolved risk, required platform
  behavior, required evidence, or a truthful test of a live requirement or real security boundary.
- Once material is shown to be obsolete, misleading, redundant, make-believe or not load-bearing, delete
  it outright, whole files and directories included, without asking for separate permission. Do not
  rehabilitate it, and leave no empty shell, wrapper, skipped placeholder or ceremonial replacement.
- Typical candidates are wording checks, verifier-of-verifier machinery, stale fixtures, historical
  transcripts, and tests that cannot establish what they advertise. Replace one only where a live
  requirement or real boundary still needs coverage, with the smallest check that observes it.
- A well-classified, deletion-only commit is complete work. Git history is the archive.
- This does not authorize deleting unrelated host data, external evidence or live instruction files.

## Changing the instruction files

Never create, edit, append to, rewrite, replace, move or delete a live instruction file in
`docs/ralph-loop/` (`LOOP.md`, `PROMPT.md` or `GOAL.md`) unless the user explicitly directs that specific
change. A request to continue the loop, pursue the goal, update documentation or improve future behavior
is not that direction. Make only the change the direction actually authorizes.

The user directed the restructuring of these files into their present form on 2026-12-21. That direction
is spent: it does not permit the loop to revise its own instructions again.
