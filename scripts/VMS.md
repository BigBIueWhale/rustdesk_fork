# The test VMs

For whoever runs several at once, shares the computer with others, or had a run interrupted. To start one, nothing of this has to be known.

## The queue

The launchers queue by themselves, for up to six hours. At most four runs overlap.
`bash scripts/smoke-verifier-vm-authority.sh --queue` shows who runs, who waits and
why, since when, and the reserved and available memory.

A run starts when all of these hold:

- Its memory fits: guest memory plus 1 GiB for QEMU and its helpers, on top of what
  the active runs reserved but have not used yet, while 6 GiB stay free for the
  machine's other workloads.
- Its disk limits fit in the folder for everything large beside those of the active runs and 64 GiB of headroom.
- No earlier run could start instead. Later runs may pass an earlier one for 10 minutes;
  then no later run starts, and the active ones finish. This protects one run at a time:
  the first that would fit if nothing else ran, or did so within the last minute. A run
  that would not fit even alone holds up no other run (`--queue` says so), nor does one whose
  launcher is stopped (Ctrl-Z). A stopped run can still keep an exclusive job (see below) waiting.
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

A run needs its guest's memory and 7 GiB more: 15 GiB for most downloads, 23 GiB for the Flutter engine.
If other programs take that memory just before the guest starts, the run ends with status 75 and loses its
place; if they do so later, the monitor stops it, and its work is lost. So look at `--queue` before a large one:
`available`, plus what the active runs use, must be above that number. Do not withdraw it because small
runs pass, because a new launch goes to the end.

## Results

Status 75 means that there was no turn in time, that RAM or disk ran short before or during
the run, or that a stopped process blocked the queue. Its results do not count, and a retry
may succeed. Any other failure is a real one.

Run anything that may queue detached. The source is checked before the wait and
again as soon as the run is admitted, and the run refuses if it changed in between.
Whatever else is certain by then, such as an artifact that does not belong to the commit,
is refused before the wait as well. Only downloads and caches are looked at afterwards.
The guest gets the files of the commit, so you can go on in the worktree. A run ends
with 0 if everything in it passed. If not, it shows the end of the output and names the
file with all of it.

## Several worktrees

Worktrees of one repository share the downloads and the caches. As soon as there is more than one, only the main
one on `master` downloads. Every other one (a "lane") has a detached HEAD
and runs its own commit, landed or not, through the same command. The inputs (`online/`, `.harness-state/`) are
in the folder for everything large; `python3 -I -S scripts/vm-transient-storage.py inputs` prints it.
`VERIFIER_VM_SOURCE=admitted` in its output records the exact commit, the tree and
whether the commit has landed. Builds publish to `vm/artifacts/<kind>/<commit>/`
in the folder for everything large; the tests of the Linux service read that cache and accept only an artifact of the
same sources as the commit that is checked out. Each kind keeps 16 builds. A new one takes the place of the oldest that no run holds
([vm-artifact-cache.py](./vm-artifact-cache.py)). A lane
never writes the shared boot cache.

Create a worktree with `umask 022`, or run `chmod -R go-w` on it once: the
launcher refuses source that others could change.

## Interrupted runs

Run diagnostics are under `vm/runs/` in the folder for everything large, or in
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
2. Move the diagnostics `run.*` that the refusal names to a folder of your own, and remove the
   marker of the same name with `rmdir`. Leave the entries of an active run alone.
   If the run was a build, also move its unfinished `vm/artifacts/<kind>/<commit>/`.

An interrupted download needs nothing: the same request starts it again and clears away what the last one left. It refuses only if
the pins have changed in between. Then remove the folder `.rustdesk-*` that it names from `online/`, with no run active.
