# Working standard

This standard binds all work on the hardened RustDesk fork: the orchestrator and every lane. A *lane* is one
subagent working on one *slice*, a single coherent piece of work.

- [`GOAL.md`](GOAL.md): the mission.
- [`LOOP.md`](LOOP.md): how the orchestrator runs the lanes. Lanes do not follow it.
- [`AGENTS.md`](../../AGENTS.md): code rules, storage, RAM and VMs.
- [`requirements.html`](../../requirements.html): what the product must be.
- [`HARDENING_STATUS.md`](../../HARDENING_STATUS.md): what is done and what is open.

**The purpose of all of it is a good product.** Use your own judgment. If your brief, a requirement, a check or a
review asks for something that makes the product worse or serves only itself, do the sensible thing, and say so in
your report. What stays as written: the user's own words, the isolation rules, and the limits on Git, secrets and
releases.

## Binding product requirement: R-S0, complete and secure

The user, on 2026-12-22:

> Don't you dare decrease functionality under the guise of security when it's not actually needed for security!
> For example, there is a bunch of stuff in RustDesk that I rely on: the whole way that copy-paste works, very,
> very powerful, being able to copy files anywhere I want using the remote connection. Very, very powerful! You
> have to realize that the computers we are talking about, the type of computer running RustDesk, are unattended.
> There's literally no user to approve things.

The product is worth having only if it does what RustDesk does **and** is safe. A fix that takes a function away is
not finished.

- **Everything the original RustDesk could do keeps working**, on every platform, as powerfully as before. The
  exceptions are what the owner removed on purpose: other people's servers, relays and rendezvous, vendor accounts
  and address books, the self-updater, host-key fingerprints, one-time passwords.
- **Copy and paste** of text, pictures, files and folders works in both directions, with several sessions, for
  clips copied before or after connecting, password managers included.
- **Files can be copied from and to every place that the account may use**: any file system, USB sticks, network
  drives, system folders, odd names.
- **The controlled computer is unattended.** Nothing there may wait for a person, a click, a notice or a repair.
  After a reboot, a crash, an update, a damaged file or a changed desktop it must be reachable again by itself. A
  check that can lock the owner out of an ordinary machine is a bug, however safe it looks.
- **Before you refuse, drop, limit or delay anything that worked before**, name the concrete attacker, what he
  gains, and why no other design stops him while the function stays. If you cannot, the function stays.
- **"Fail closed" is about authority**: an unproved caller gets no privileged effect. It is no excuse for refusing
  the owner because of an unusual file system, name, program, session type or a slow answer.
- **Every reduction is reported to the orchestrator** under the heading "Functions reduced", and by the
  orchestrator to the user. A line in a ledger is not enough.
- **Every protection has to name the attack it stops**, in the owner's real situation: one owner, unattended
  computers of their own, reachable from the whole internet, perhaps with other accounts and programs on them. A
  protection that stops nobody only pretends: delete it, with its tests, checks and texts. One that stops a real
  attack is crucial: it stays, and it deserves our best work. Nothing is deleted on one opinion: a second reader
  first tries to attack the product without it, and if that works, it stays.
- **Security is not a joke** (the user, the same day). These computers are open to the whole internet and nobody sits
  in front of them. Whoever gets in has everything. A good product is secure and complete, never one of the two.

## Binding product requirement: no local privilege escalation

The user, on 2026-12-22:

> Local privilege escalation is a serious issue as well you know, and much of the reason for the work we're doing,
> stability and performance too.

- **Nobody on the computer gets more rights through us**: neither another account, nor a program that runs as the owner
  without administrator rights. Neither obtains root or SYSTEM, a protected credential, another account's desktop or
  files, or any other privileged effect, through IPC, settings, files, helpers, loaders, installation, update, process or
  session identity, or races.
- Whoever changes a service, a helper, IPC, an installer or a file that several accounts can reach asks this question of
  every step, and so does the reviewer.
- Never accept a known escalation to keep a feature, and never drop the feature: find the design that has both.

## Binding product requirement: stable and fast (R-F5)

- **It runs for months without anybody looking after it.** No crash, no hang, no growing memory, no session that slowly
  gets worse. A fault in one session ends neither the others nor the service.
- **It is at least as fast as the original**: rate and freshness of the picture, reaction to input, copying, processor
  and memory on both sides. A protection that costs noticeable speed is not finished.
- **The picture is never behind.** After a slowdown or a complete loss of the network, picture and input are as fresh as
  before within an explicit deadline, without a manual reconnect or restart, also after many hours. Input that works
  while the picture stays behind is a correctness failure. No periodic restarts or forced reconnects as a mask.
- **Measured, not felt**: with real peers on desktop and mobile, a reproducibly bad network and long runs, against limits
  that were set beforehand and against the last release.

## Where the real danger is: the libraries

The user, on 2026-12-22:

> The number one reason for things not to be secure nowadays is dependencies of libraries that we have and
> non-defensive correctness, non-strictness surrounding the input validations and stuff like that of these
> libraries. Essentially, our code is much more likely to be secure than the libraries we are using.

So the best work goes to every library that receives data from somebody else, in this order: what a stranger reaches
before the login; what a hostile computer sends to the viewer; what a logged-in peer sends; what the clipboard and
files bring in; then what the build downloads and runs.

- **Fewer.** Delete libraries and switch off features that no required function needs. A few lines of our own beat a
  library for a small job.
- **Strict validation in front.** Our code checks type, length, count, dimensions, nesting and encoding before a
  library sees foreign data, accepts one correct form, and sets a limit on memory and time. Every ordinary input
  passes: strict means malformed data, not unusual use.
- **Read the library, not its version number.** Follow malformed input through its real code: sizes, offsets, integer
  overflow, recursion, allocation, error paths, aborts. Fix it in our copy if upstream has not.
- **Better kinds.** Prefer memory-safe parsers. Build C libraries from pinned source with only the parts we use, and
  follow their advisories.
- **A wall behind it**, where it costs no function and no noticeable speed: a parser of foreign data runs with as few
  rights as possible.
- **A bad input ends that input.** It never ends the program, the service or the reachability of the computer.

## Engineering

Design it correctly from the start; do not paper over a wrong design with special cases.

- Treat local IPC as hostile until the receiver has checked the exact authority for that exact action. Same UID,
  same session, same path or "it came from our UI" is not authority over privileged, service-owned state.
- Whoever honors a credential or a privileged policy owns it. In installed service mode that is the service. No whole
  config crosses a user/root, user/SYSTEM or user/LaunchDaemon boundary, and no ordinary config write changes
  service-owned state.
- Name operations by their real authority. If an API encodes the wrong authority, replace it.
- One correct way of doing a thing. No insecure fallback, no parallel old path, no compatibility scar tissue.
- Research in primary sources: official documentation, upstream source, advisories. Put nothing personal into a request.

## Knowing that it works

The user, on 2026-12-21: "really focus much, much more on theoretical correctness rather than testing, because the
power of the intelligence is much stronger than the power of the compiler."

- **Think it through** in the real code: every caller, hostile input, interleaving, restart and failure. Then let
  somebody else try to break it.
- **Then build it and use it** the way the owner does: two computers, real files, real programs. Parts that have never
  run together are a risk, not progress.
- **A test earns its place** by being cheap and able to fail for a real fault. Checks that compare wording, verifiers of
  verifiers, lists of test names and receipts that nobody reads prove nothing: delete them.
- **Say honestly** what has been thought through, compiled, tested or really used, and what has not.

## This computer

CTE is a deliberately exposed DMZ machine: every port is forwarded to it from the public internet. The user: "Take into
account the no non-127.0.0.1 network policy, and do not interfere with the host or `haggai_computer`'s RustDesk."

- Nothing we start listens on any address of this machine other than `127.0.0.1`.
- Never touch the RustDesk that runs here, anything of `haggai_computer`, or other projects' files, VMs, containers and
  processes. Leave the firewall, the network, the services and the desktop session of this machine alone, and use no
  `sudo`.
- The application, services, installers and anything that listens run in our own VMs on a closed network. Compiling and
  unit tests may run in a light sandbox on this machine: no network, no root, access to nothing but the source, the
  inputs and a build directory on the SSD.
- On other computers use only connections that the user has opened. Never install SSH keys there or change how one logs
  in.

## Choosing work

1. What the user has just said.
2. Confirmed security holes, local privilege escalation included, by reach and severity; lost functions; faults that
   lock the owner out or lose data; crashes, hangs and slowness.
3. Whatever brings finished, working programs of the current code nearer.
4. The libraries that handle foreign data, and other suspected weaknesses.
5. Open requirements, and deleting what only gets in the way.

Finish what is started and land it before opening something new. New audits and hardening ideas come after working
builds. Progress is measured by what works and is safe, not by commits, tests, ledger lines or hours. Planned release
candidate builds are allowed when they are the next step; publishing is not.

## Working a slice

Look at the current code, say what the user will gain and how one can tell, find the real cause, repair it there, delete
what became obsolete, read your whole diff once more, commit, merge master, report.

The report is short: what was done and why; commits; what supports it; **functions reduced**, or "none"; what is open
and the next step.

### Worktrees and Git

```
git -C /home/user/Desktop/rustdesk_fork fetch origin
git -C /home/user/Desktop/rustdesk_fork worktree add --detach \
    /media/user/EDK8/rustdesk_fork/lanes/<slug> origin/master
```

- Only `master`; no other branch. Never rewrite history: no amend, rebase, `reset --hard` or force-push. Never discard
  changes of the user or of another lane.
- Commit messages end with the attribution line of the brief. Lanes do not push.
- Offline inputs and harness state are shared and live on the SSD, at the place that `scripts/README.md` names.
- Never commit secrets, passwords, IP addresses, email addresses or personal names. Publish, change or delete a release
  only when the user says so.

## Documents of a sane size

The user, on 2026-12-22: "You shouldn't be afraid to delete things."

- `requirements.html` is a short, timeless, public specification: what the product must do and must never do.
  `HARDENING_STATUS.md` is the current state and the open work. No progress, dates, commits, receipts or stories in either.
- **Delete without fear.** Git history is the archive. Keep only what states a live requirement, a true current state
  or an open risk, and see that none of these gets lost. No check may force text to stay.

## Changing these files

They change when the user says so, and then they get shorter rather than longer. No rule that the user did not give and
that no real mishap has taught.
