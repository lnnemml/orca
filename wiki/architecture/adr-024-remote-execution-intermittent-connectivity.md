# ADR-024: Remote execution under intermittent connectivity

**Status:** Accepted · 2026-10-02 (Proposed → Accepted after the review + acceptance amendments below) · amended 2026-10-03 (probe; probe review; d′ resolution — ready for implementation; l — unit 5.2 script and classifier shape; m — 5.3 submit rules; n — 5.1 Part B profile and connection test) · amended 2026-10-05 (o — 5.3 transport, sync and monitoring; accepted after DESIGN round 4; o13 — Part A2 amendments, accepted after DESIGN review 2026-10-05; o14 — B1 amendments, accepted after DESIGN review 2026-10-05) · amended 2026-10-06 (o15 — B1 Part B: the in-flight guard's scope, accepted after DESIGN review 2026-10-06; o16 — B2: the remote live log is pushed, accepted after DESIGN review 2026-10-06; o17 — B2 Part A: classifier `Cancelled` terminal, drain while watched, accepted after DESIGN review 2026-10-06; o18 — B2 Part B: exit leaves in-flight ssh/rsync to the OS, accepted after DESIGN review 2026-10-06; o19 — B3: the poller's remote state reaches the view, accepted after DESIGN review 2026-10-06) · amended 2026-10-07 (o20 — B3 Part B: run target remembered app-wide, run target only via Create & Run, Withdraw confirms; accepted after DESIGN review 2026-10-07) · amended 2026-10-17 (o21 — Cancel refuses a live remote job before the guard; accepted after DESIGN review 2026-10-17; o22 — unit 5.4a: remote cancel, the pending cancel and the guard; accepted after DESIGN review 2026-10-17, round 2 PASS WITH FINDINGS applied; o22.11–12 — A2a clarifications, reviewed with A2a's CODE verification 2026-10-17) · amended 2026-10-18 (o22.13 — A2b clarifications; accepted after DESIGN review 2026-10-18, round 2 PASS WITH FINDINGS applied; o22.14 — Part B: commands and view; accepted after DESIGN review 2026-10-18, round 2 PASS WITH FINDINGS applied) · amended 2026-10-19 (o23 — unit 5.4c: the pending submit; accepted after DESIGN review 2026-10-19, round 2 PASS WITH FINDINGS applied as o23.13) · amended 2026-11-18 (o24 — B4 fixes: a per-host cap on concurrent ssh/rsync, an app-owned keepalive, the wrapper waits for its session; accepted after DESIGN review 2026-11-18, rounds 1–3 PASS WITH FINDINGS applied) · amended 2026-11-18 (o25 — unit 5.4b: `Lost` terminal, the bounded re-enqueue with a server-side counter, the `Indeterminate` count; accepted after DESIGN review 2026-11-18: round 1 FAIL applied, round 2 PASS WITH FINDINGS applied as o25.14) · amended 2026-11-18 (o26 — unit 5.5: the memory and disk preflight; accepted after DESIGN review 2026-11-18: round 1 FAIL applied, round 2 PASS WITH FINDINGS applied as o26.13; o26.14 — Part A clarifications) · amended 2026-11-25 (o27 — a run target for the five fan-outs, the source job's target preselected, `%maxcore` fitted to the chosen target by one Rust core shared with MCP; accepted by Anton 2026-11-25 after DESIGN review: round 1 FAIL applied, round 2 PASS WITH FINDINGS applied as o27.12; o27.13 — Part A clarifications; o27.14 — Part A verification) · amended 2026-12-11 (o28 — real run times (A10): a run-time pair on one clock, the end from `.exit_code`'s mtime, a laptop-only backfill; accepted by Anton 2026-12-11 after DESIGN review: round 1 FAIL applied, round 2 PASS WITH FINDINGS (7 LOW) applied) · amended 2026-12-12 (o29 — one automatic retry of a job lost to a server restart (A8), superseding o25.1's "no automatic restart" for that case; accepted by Anton 2026-12-12 after DESIGN review: round 1 FAIL applied, round 2 PASS WITH FINDINGS (2 MED, 6 LOW) applied)

Refines [ADR-003](adr-003-execution-backend.md) (the `ExecutionBackend` trait + job state
machine) and extends [ADR-023](adr-023-server-agnostic-remote-execution.md) (one `SshBackend`
per `ServerProfile`). Rides on [ADR-005](adr-005-system-ssh.md) (system `ssh`/`rsync`). The
first profiled host is the university server — [infrastructure/uni-server.md](../infrastructure/uni-server.md).

## Context

The first remote target (the university server) is **not continuously reachable**:

- The university **cuts internet outside 08:00–22:00 Europe/Kyiv**. The laptop loses the link
  every night, but the server keeps computing.
- The server is on a **UPS good for only a few minutes**; whether it signals a clean shutdown is
  unknown. A server restart mid-study is a realistic event.
- A mechanism study is 300–800 jobs that run far longer than any one connected session.

So a job's lifetime routinely **exceeds** the laptop↔server connection's lifetime. The laptop
cannot be the thing that keeps a job alive or the authority on its state — both must survive the
laptop being closed, asleep, or off-network for hours. ADR-003 already anticipated this ("jobs
survive laptop sleep, app restarts, and SSH drops" via marker-file reconciliation); this ADR
makes the mechanism concrete for a link that is *expected* to be down, not merely *might* drop.

## Decision

**a) The queue lives on the server.** For the MVP, use **task-spooler** (`tsp`) on the server as
the job queue. The laptop enqueues a job and disconnects; the server runs it whether or not the
laptop is connected. The number of slots is a **per-profile setting** (see f), passed to `tsp`.

**b) Detached execution.** The per-job wrapper is launched **through `tsp`** and does **not**
depend on the ssh session that submitted it — closing the laptop does not stop the job. The
wrapper:
- writes `.exit_code` into the job directory on completion (**rule #6**: completion =
  `.exit_code` **and** `ORCA TERMINATED NORMALLY`);
- invokes ORCA by absolute path `/opt/orca/orca` (**rule #1**);
- runs in **one directory per job** (**rule #3**).

**Amended 2026-10-02 (review) — core pinning (rule #8).** The wrapper pins ORCA to the
profile's measured core mask and disables OpenMPI's own binding so the two don't fight:
`OMPI_MCA_hwloc_base_binding_policy=none taskset -c <mask> /opt/orca/orca …` (domain rule #8,
`../orca/performance.md`). For a **slot count > 1** the slot↔mask assignment must be
deterministic, so run **one `tsp` queue per slot** — each its own `TS_SOCKET`, each with **1
slot** and **its own mask** (the natural split is one slot per NUMA node, e.g. the uni server's
node0 `0–11,24–35` / node1 `12–23,36–47`, once measured — rule #10, still UNDETERMINED). **Not**
one `tsp` daemon with `-S N`: `tsp` does not pass the task its slot index, so a single N-slot
queue cannot map a job to a fixed mask, and two jobs could land on the same cores while another
node sits idle. One-queue-per-slot makes the mapping explicit and keeps `%pal`/mask aligned
(`align_pal_nprocs`, gotchas).

**Amended 2026-10-02 (review) — isolation & queue survival** (Decision a/b). The account `yats`
is **shared** (uni-server.md), so nothing may rely on the user's default `tsp` state:
- Each queue uses a **dedicated `TS_SOCKET`** under OrcaStudio's own server directory (not the
  shared default socket), so OrcaStudio's queue is isolated from anything else `yats` runs.
- The wrapper's and ORCA's **stdout/stderr are redirected into the job directory**, not left to
  `tsp`'s default sink in `/tmp` (which the OS clears on reboot — the logs would vanish exactly
  when a restart makes them most needed).
- The **`tsp` queue lives in the daemon's memory and is lost on a server restart**: a job that
  was *enqueued but not yet started* simply disappears from `tsp` after a reboot. This is not a
  loss of results (nothing ran) but it **is** a reconciliation case — see Decision d's
  **never-started** sub-case.

**Amended 2026-10-03 (probe) — measured mechanism** ([task-spooler-uni-probe.md](task-spooler-uni-probe.md)).
On the uni host (task-spooler 1.0.1):
- **tsp makes every task a session leader** (wrapper `PID == PGID == SID`); a separate `setsid` in
  the wrapper is unnecessary. MPI ranks get their own PGID but **keep the wrapper's SID** and the job
  dir as cwd.
- **Survival of logout is a logind property, not a tsp one.** Daemon, runner and job stay in the ssh
  session's scope (`session-N.scope`), which logind leaves `active (abandoned)` because
  `KillUserProcesses=false` (`Linger=no`). The `SshBackend` connection test should check this setting —
  if it were `yes`, every job would die at logout.
- **Per-slot masks hold.** Two queues (`0-11`, `12-23`) ran concurrently; every thread of `orca`,
  `mpirun` and the ranks had `Cpus_allowed_list` exactly the slot mask, and OpenMPI with
  `binding_policy=none` did not rebind. Only the wrapper's own idle `bash` (taskset's parent) is
  unpinned — pin it too (`taskset -c <mask> wrapper`) if a clean invariant is wanted.
- **`TMPDIR` must be set by the wrapper** (e.g. to the job dir): the task inherits tsp's `TMPDIR`,
  and OpenMPI leaves `pmix-gds-shmem.*` / `ompi.*` litter there after every killed run.

**Amended 2026-10-03 (probe review) — wrapper-owned `TMPDIR`.** The wrapper exports its **own
`TMPDIR` inside the job directory** (e.g. `<job_dir>/.tmp/`) before launching ORCA, and the cancel
path (Decision i) **removes it** after the kill. Rationale (probe): a tsp task inherits the daemon's
`TMPDIR`, and every killed MPI run left `pmix-gds-shmem.*` files and `ompi.*` session-dir entries in
it. A per-job `TMPDIR` keeps that litter inside the one directory that belongs to the job (rule #3).
A shared directory would collect it without limit.

**Amended 2026-10-03 (d′ resolution) — `HWLOC_COMPONENTS=-gl`.** The wrapper also exports
**`HWLOC_COMPONENTS=-gl`** for ORCA. Measured on the uni host (`../infrastructure/uni-server.md`):
without it, hwloc running under a non-GUI user writes **~310 lines** of `Authorization required, but
no authorization protocol specified` to `stderr.log` per water run. With it, stderr is **empty** and
the energy is **bit-identical** (−76.418938720745 Eh). The variable only switches off hwloc's GL
plugin; it does not touch the numerics.

**Amended 2026-10-03 (d′ resolution) — wrapper start sequence.** The wrapper's order is now:
1. write `.started` — still the first action (atomically, via a temp file + `rename`); *(superseded by Decision l: step 0 is now `cd "$job_dir"`, `.started` is published by a no-clobber `ln -T` (refused if present), and a self-check follows step 1)*
2. **check for `.cancelled`** — if present, **exit at once without launching ORCA**. It writes no
   `.exit_code`; `.cancelled` alone decides the classification (Decision d);
3. export `TMPDIR` and `HWLOC_COMPONENTS`, then run the pinned ORCA (rules #1, #8);
4. write `.exit_code` last.

**c) The server filesystem is the source of truth.** The local SQLite is a **cache** that is
**reconciled** against the server's job directories after the link is restored. Where the two
disagree, the server's on-disk state wins. (Consistent with ADR-003's reconciliation-on-startup;
this ADR names the authority explicitly for the remote case.)

**d) Reconnect reconciliation protocol.** On reconnect, for every **non-terminal** remote job,
derive its state from the **contents of its job directory** (plus whether its `tsp`/process is
still live):
- **queued** — enqueued in `tsp`, not yet started (no output / no `.pid` live).
- **running** — process alive (`.pid` / `tsp` running), no `.exit_code` yet.
- **completed** — `.exit_code == 0` **and** `ORCA TERMINATED NORMALLY` (rule #6).
- **failed** — `.exit_code` present and non-zero, or normal-termination marker absent.
- **lost** — a **new terminal state**: the process is gone **and** no `.exit_code` was ever
  written (e.g. the server restarted mid-run, or the UPS gave out). Neither running nor cleanly
  finished — the run was interrupted and cannot be trusted.

**Amended 2026-10-02 (review) — boot-id-anchored liveness.** A bare "PID alive?" check is unsafe
across a server restart: the kernel reuses PIDs, so after a reboot some unrelated process may
hold the old PID and a dead job would read as `running`. So the wrapper, **at start**, writes a
`.started` marker into the job directory: its **PID**, the host **boot id**
(`/proc/sys/kernel/random/boot_id` — a fresh UUID every boot), and the start time. The classifier
then uses:
- **running** = `.started` present **and** its `boot_id` equals the host's *current* `boot_id`
  **and** that PID is alive *("alive" redefined by Decision l: state ≠ `Z` and the same `starttime` as `.started`)* **and** `/proc/<pid>/cmdline` is **our** wrapper/ORCA (all three —
  boot-id guards against a stale marker surviving a reboot; the cmdline check guards against PID
  reuse *within* the same boot).
- **lost** = `.started` present, its `boot_id` ≠ current `boot_id`, and no `.exit_code` (something
  ran, then the machine rebooted under it).
- **never-started** (**new sub-case**) = the job directory exists but there is **no `.started`**
  and `tsp` does not know the job. Nothing ever executed (the enqueued-but-unstarted job the
  restart dropped from `tsp`'s in-memory queue, per Decision b).

**`never-started` is NOT folded into `lost`, and is NOT a new terminal state.** Argument: `lost`
is *terminal* and means "a run began and was interrupted" → its recovery is
**restart-from-last-geometry** (Decision e) *(o29, 2026-12-12: a job lost to a server restart is also retried once automatically with the same input, as a new job)*, which must select and validate a seed from partial
output. `never-started` means **nothing computed** → there is no seed, no partial data, no
trust question; the safe and correct action is to simply **re-enqueue the original input** and
return the job to **`queued`**. Conflating the two would force a clean re-submission through the
seed-selection path (an open question, e) for no reason, and would mislabel a job as "interrupted
mid-run" when it never ran. So `never-started` is a **non-terminal reconciliation outcome** that
transitions the job back to `queued`; only a genuinely-interrupted run becomes `lost`.

**Amended 2026-10-02 (acceptance) — bounded re-enqueue.** Two tightenings make the
`never-started` path safe to automate:
- The wrapper writes **`.started` as its very first action**, before any other logic, so the
  window in which a started job looks like `never-started` is as small as possible.
- Automatic re-enqueue of a `never-started` job is capped at **once per job** (a counter in the
  local DB *(o25.3: the count is the server's `.reenqueue-<n>` claims; no DB column)*); a **second** `never-started` on the same job becomes **`failed`** with reason
  *"wrapper never started"* and requires a user decision. Rationale: `never-started` also covers
  a **wrapper that crashed before writing `.started`** (not only a restart-dropped queue entry) —
  without a bound, such a job would re-enqueue, crash, and re-enqueue forever. One retry absorbs
  the benign restart-drop case; a repeat is a real fault the user must see.

**Amended 2026-10-03 (probe review) — `.cancelled` is checked first.** The classifier checks for a
**`.cancelled`** marker in the job directory **before every other rule**, and in particular before
`never-started`. If it is present, the job is **`cancelled`** and is never re-enqueued. Rationale: the
probe (C, queued cancel) showed that a job removed from the queue with `tsp -r` leaves a directory
holding only `input.inp`. That is byte-for-byte the `never-started` shape, so without a server-side
marker a cancelled queued job cannot be told apart from a restart-dropped one. A purely local
"cancelled" flag is not a fix, because it would contradict Decision c (the server filesystem is the
source of truth).

**Amended 2026-10-03 (d′ resolution) — classifying a cancelled job.** `.cancelled` is still checked
first. If it is present:
- **process still alive** — `.started` exists, its `boot_id` is current, its PID is alive and
  `/proc/<pid>/cmdline` is ours (the same three-part test as `running` *("alive" redefined by Decision l: state ≠ `Z` and the same `starttime` as `.started`)*) → transient
  **`cancelling`**. The reconcile **repeats the session sweep** (Decision i) and checks again next
  time.
- **process dead, or no `.started` at all** → **`cancelled`**, **whatever the `boot_id`**. A
  cancelled job is never `lost` and never `never-started`, so it is never re-enqueued or restarted.

This closes the gap where a running job killed by cancel (current `boot_id`, dead PID, no
`.exit_code`) matched none of the rules above. `cancelling` is **non-terminal**: a job sits there only
while a cancelled process tree is still alive. That is a new transient status next to
`Cancelled` in `JobStatus` (`src-tauri/src/models/job.rs`); the implementation unit adds it.

**e) Restart of a `lost` job is a separate path.** Re-running a `lost` job is
**restart-from-last-geometry**, a distinct flow that seeds from the last geometry written to the
job directory. It does **NOT** go through `resolveCarryForwardGeometry`
(`src/scene/carryForward.ts`), which **deliberately refuses** on non-converged / scan / NEB
results — a `lost` job is interrupted and almost never converged, so carry-forward would
(correctly, for its own purpose) refuse. The exact seed-selection and safety rules for a `lost`
restart are an **open question** (see Open questions), not settled here.

**f) Concurrency is a backend/profile setting, not a global constant.** `LocalBackend` stays at
**1** (domain rule #4). The university-server profile is **also 1 slot** until parallel slots
(e.g. 2×12 cores) are **measured** (rule #10 — the box's parallel behaviour is unmeasured today,
see uni-server.md Open items). Each profile carries its own slot count.

**g) Profiles carry an optional availability window.** A `ServerProfile` may declare an expected
availability window (the 08:00–22:00 cutoff). Outside it, the UI shows **"unreachable — outside
expected window"**, an informational state — **not** an error. A failed connection *inside* the
window is still a real error.

**h) Resource invariants + preflight (Amended 2026-10-02, review).** Before a job is enqueued to
a profile *(o26: and before a local job is created — local jobs are covered too)*, a **preflight** checks, in the profile's measured terms (rule #10):
- **`nprocs ≤ physical cores of the slot`** *(o26.3: dropped — `%pal` is aligned down to the mask's **logical** CPUs (o14.2) and locally to the preset, so no input oversubscribes)* — oversubscribing a slot's mask runs *slower*, not
  faster (gotchas / `align_pal_nprocs`).
- **`nprocs × %maxcore ≤ the profile's RAM budget`** — `%maxcore` is per-process, so the whole
  job's peak is `nprocs × %maxcore` *(o26.1: a cap, not a use (M); per-rank overhead ~100 MiB + ~140 MiB once (I); overshot when it binds (M); [orca/memory.md](../orca/memory.md))*; swapping is a failure mode (uni-server.md: swap-is-failure).
- An input **without `%maxcore`** (a hand-written Monaco input — the builders always emit it)
  inherits ORCA's **default 4000 MB/proc since 6.1.0** *(4096 on 6.1.1, M; its unit MiB, I — o26.1)* (`../orca/gotchas.md`); on a 24-proc,
  62 GiB host that is ~96 GB → over RAM. Preflight raises a **warning that proposes a concrete
  value for the user to confirm**; **silent insertion is forbidden** (honest-or-absent — we do
  not mutate the user's input behind their back).
- Preflight also checks **free space in the profile's working directory** (ORCA litters scratch;
  a full disk fails mid-run). The remote disk is a single aging HDD with no redundancy
  (uni-server.md), so this is not hypothetical.

**i) Cancel (Amended 2026-10-02, review).** A remote cancel maps to the **existing `Cancelled`**
state (no new state):
- **queued** → delete the job from its `tsp` queue; nothing ran, mark `cancelled`.
- **running** → kill the **entire process group** (the wrapper, `mpirun`, and every MPI rank it
  forked), then **no `.exit_code` is written** → the reconnect classifier must not read a killed
  job as `lost`; the local record marks it `cancelled` directly.
- The **process-group kill mechanism is a probe, not a fact.** Locally this is already hard —
  `mpirun` `setpgid`s each rank into its own group, so a single `killpg` misses the ranks and a
  cwd-sweep is needed (`../debugging/004-mpi-ranks-escape-process-group.md`, gotchas). The
  equivalent over SSH (e.g. `pkill -g` / `fuser -k <job_dir>` / a recorded rank list) is
  **UNDETERMINED until measured on the server** (Open questions).

**Amended 2026-10-03 (probe) — measured cancel mechanism** ([task-spooler-uni-probe.md](task-spooler-uni-probe.md)): *(Superseded for the running case by Decision l: no `tsp -k`; TERM to the verified wrapper's group + a cwd-filtered sweep.)*
- **queued** → `tsp -r <id>` removes it (its runner process exits too); the job dir keeps only
  `input.inp`. That is the same on-disk shape as `never-started` (d), so the local record must be set
  to `cancelled` **before** the next reconcile, or the reconciler would re-enqueue the job.
- **running** → `tsp -k <id>` (SIGTERM to the wrapper's group), then a **session sweep**: take `sid` +
  `boot_id` from `.started`; if the `boot_id` is current and the `sid` is not the sweeping shell's own,
  TERM+CONT every PID in `ps -s <sid>`, wait, then KILL whatever remains. `tsp -k` alone left **0
  survivors** in every measured case; the sweep is belt-and-braces and does not depend on OpenMPI.
- **Discrepancy with the assumption above:** on the uni host the ranks **do not** survive a group
  kill. They escape the PGID as expected, but the kernel SIGKILLs them within <50 ms of `mpirun`
  dying — even when the ranks were SIGSTOPped (parent-death-signal behaviour; that OpenMPI sets it is
  an inference). So the `debugging/004` orphan scenario did not reproduce here. Why it differs from
  the laptop is **not explained** (not re-measured). The session sweep replaces the cwd sweep as the
  remote safety net; both cover the ranks.
- A killed job has `.started`, **no `.exit_code`**, and `tsp -l` shows it as `finished` with E-Level
  −1 (no distinction from a crash). If only `mpirun` dies, ORCA reports `error termination` but **exits
  0** → `.exit_code = 0` without `TERMINATED NORMALLY`. Rule #6's two-part completion check catches
  this; `.exit_code` alone must never mean success.

**Amended 2026-10-03 (probe review) — queued cancel writes `.cancelled`.** To cancel a **queued**
job, the app first writes **`.cancelled`** into the job's server directory, **then** runs `tsp -r <id>`.
Decision d checks `.cancelled` first, so the job reconciles to `cancelled` from the server's own
state. This replaces the 2026-10-03 (probe) wording above that the local record must be set "before
the next reconcile".

*(Decision l replaces `tsp -k` with TERM to the verified wrapper's group; the sweep itself stays, now cwd-filtered.)* **Amended 2026-10-03 (probe review) — the SID sweep stays.** The session-id sweep after `tsp -k`
remains part of the running-cancel path, **even though** on the uni host the ranks die by themselves
when `mpirun` dies. Rationale: on the laptop (`../debugging/004-mpi-ranks-escape-process-group.md`)
the same group kill **did** leave orphaned ranks, and the cause of the difference is not established.
A cancel that silently depends on an unexplained host behaviour would regress on the next host. The
sweep is cheap (one `ps -s <sid>`), guarded by `boot_id`, and harmless when there is nothing to kill.

**Amended 2026-10-03 (d′ resolution) — one cancel script for every state.** A cancel is **one remote
script**, run on the server in the job directory *(superseded by Decision l: it never `cd`s into the job dir and uses absolute paths only)*, the same for queued and running jobs. It supersedes
the queued-only `.cancelled` amendment above.
1. **write `.cancelled`** (atomically: temp file + `rename`);
2. **`tsp -r <id>`**, **ignoring its error** — the job may already be running, finished or gone; *(steps 2–3 superseded by Decision l: `tsp -r` only for a verified `queued` row on a live daemon; no `tsp -k`)*
3. **if `.started` exists and the process is alive** (current `boot_id` + live PID + our cmdline *("alive" redefined by Decision l: state ≠ `Z` and the same `starttime` as `.started`)*, as
   in Decision d) → **`tsp -k <id>`** + the **SID sweep** (TERM+CONT → wait → KILL);
4. remove the job's own `TMPDIR` (`<job_dir>/.tmp/`, Decision b).

**Why there is no race.** The two sides use mirror-image orders on the **same local filesystem**:
- the wrapper **writes `.started`, then checks `.cancelled`**;
- the cancel script **writes `.cancelled`, then checks `.started`**.

Whichever side's write lands second, that side's own check comes after *both* writes, so it sees the
other side's marker. There are only two outcomes:
- **the wrapper sees `.cancelled`** → it exits before launching ORCA (if the script also saw
  `.started`, step 3 finds a dying or dead process — harmless);
- **the cancel script sees `.started`** → it kills the process tree in step 3.

Either way, ORCA is never left running under a `.cancelled` marker. Both markers are created by
`rename` in the same directory on one local filesystem, so visibility is immediate. *(`.started` is now published by a no-clobber hard link, `ln -T` = one `linkat`, per Decision l Part B item 5; still atomic in the same directory, so the argument holds)* The argument would
**not** hold over NFS-style caching; on the uni host the job root `/home/<user>/.orcastudio/` is on local `ext4` (`/dev/sdb4`, measured with `findmnt` on 2026-10-03; uni-server.md).

**Amended 2026-10-03 (d′ resolution) — cancel outside the connection window.** If the user cancels
while the server is unreachable (e.g. outside the 08:00–22:00 window, Decision g), the request is
**stored locally as a pending cancel** and **executed first on reconnect**, before reconciliation.
*(Mechanics: o22 — two DB columns, delivery before the normal status step, Undo until the send is marked.)*
Until then the job's status **does not change** — it shows its last known server state with a
"cancel pending" indication. Rationale: Decision c — the server's state is the truth, and a job
marked `cancelled` locally while it is in fact still running would be a lie that reconciliation then
has to undo.

**j) Single-host time (Amended 2026-10-03, probe review).** The app **never compares a laptop
timestamp with a server timestamp**. Durations and event order are always computed from times taken
on **one** host — server times (`.started`'s `started_at`, file mtimes) are compared only with other
server times, and laptop times only with laptop times. Rationale (measured): the uni server's clock is
**not NTP-synchronised** and was **~2 min 52 s ahead** of the laptop on 2026-10-03. *(o28, measured 2026-12-11: 144.4 s ahead, and 126–148 s through November — the offset drifts; [job-timestamps.md](job-timestamps.md).)* Any cross-host
difference ("stale for N minutes", "started before submit") would be skewed by an unknown, drifting
offset. The boot-id liveness rule (d) already uses no time at all.

**k) Dedicated server account (Amended 2026-10-03, probe review).** A server profile runs under a
**dedicated user without sudo**. OrcaStudio's server root is **`/home/<user>/.orcastudio/`** *(narrowed by Decision n: the root is the profile's `remote_scratch_dir`; this path is the suggested default)*: the tsp
sockets (`TS_SOCKET`, one per slot) and the job directories live under it. Administration (packages,
`/opt/orca`, logind/NTP settings) is done separately, through an admin account the app never uses.
Rationale: the boundary between our jobs and other people's data is then held by **OS permissions,
not by prompt discipline** (e.g. "never `pkill` by name", "never touch the legacy installs"). This is
what makes automatic agent mode acceptable on a shared host: a mistake can at worst damage the
dedicated user's own tree. Measured for the uni host (user `anton`, 2026-10-03): no `sudo` group;
writing or deleting in the shared account's home fails with `Permission denied`; `/opt/orca` is
readable and executable but not writable; the water benchmark is bit-identical
(`../infrastructure/uni-server.md`). The 2026-10-02 "isolation & queue survival" amendment (b) was
written for the shared `yats` account. Its rules (dedicated `TS_SOCKET`, job-dir stdout/stderr) still
apply, now under the dedicated user's root.

**l) Shape of the server-side scripts and the classifier (Amended 2026-10-03, unit 5.2
decomposition; Anton decided every fork, before and after DESIGN review rounds 1 and 2).**

*Scripts.*
- **Static scripts with arguments.** The wrapper and the cancel script are static `.sh` files kept in
  `src-tauri` and embedded with `include_str!`. Every per-job value (job dir, ORCA path, core mask)
  is a **positional argument**, never substituted into the script text. *Rejected:* rendering a
  script per job with `format!` — every quoting rule becomes a place for a bug, and the tests would
  have to check generated text.
- **Two re-parse points remain, outside the scripts** (review H3). `ssh host cmd args` joins the
  arguments into one string that the **remote login shell parses again** (ADR-005), and `tsp` may or
  may not run its command through a shell. So the claim is only "the scripts never parse a value as
  shell". Measured 2026-10-03 (probe P1, [task-spooler-uni-probe.md](task-spooler-uni-probe.md)):
  - **`tsp` passes argv verbatim** (no `sh -c`). Eight hostile arguments (a space, `$HOME`, `'`,
    `;`, `*`, empty, `x;touch …`, a backtick) arrived byte-for-byte, and nothing was executed.
  - **Plain ssh argv is injection-capable.** `ssh uni bash $W <args>` word-split them, expanded
    `$HOME`, ended the command at `;` and ran `*` as a command.
  - **Transport rule:** per-job arguments cross ssh **only as a NUL-separated list on stdin**, read
    by an uploaded script (`while IFS= read -r -d '' a`) *(for cancel/collect: by the stdin trampoline
    that runs the uploaded script, o14.1)*. That form preserved every argument,
    including an embedded newline and an empty one, and it does not depend on the remote login shell.
    `printf '%q'` into one command string also worked, but needs bash as the remote login shell, so it
    is not adopted.
- **Upload: content-addressed, never overwritten** (review M1). 5.3 uploads each script *(wrapper,
  cancel, collect — o14.1)* as
  `<root>/bin/<name>-<sha256 prefix>.sh` *(full 64-hex, o13.2)* (the root per Decision n) via a temp file + `rename`, then checks
  the remote `sha256sum` against the embedded bytes (rule #9). A running wrapper keeps executing its
  own file, because a new version gets a new name. Measured 2026-10-03 (probe P3, laptop and uni,
  bash 5.2.21): when a running script is overwritten **in place** (`cp`/`cat >`, same inode), bash
  resumes at its old byte offset **in the new content**. It runs new lines, or a mid-line fragment as
  a command. A `mv` (rename) leaves the running instance on the old content. **Never `cp`/`>` over a
  script that may be running.** (`rsync`'s default temp + rename was not run.)
- **`.enqueued` marker** (Anton, H1). At submit, after `tsp` returns, the submit step writes
  `.enqueued` (temp file + `rename`) holding the slot's `TS_SOCKET` path and the `tsp` id. The cancel
  script uses it to find the queue entry. Nothing trusts the bare id: `tsp` ids are per daemon and
  restart at 0 after a daemon restart (P4), which is the tsp version of PID reuse.
- **Every marker is written by temp file + `rename`** *(`.started` is now published by a no-clobber hard link, `ln -T` = one `linkat`, per Decision l Part B item 5; still atomic in the same directory, so the argument holds)* — `.started`, `.cancelled`, `.enqueued`, and
  also **`.exit_code`**, including the 97 path below (review round 2, MED-3). A snapshot must never see
  a half-written `.exit_code`: row 6 would make a job that is completing permanently `Failed`.
- **Cancel script, revised** (Anton, round 2 HIGH-1 and MED-5). This supersedes steps 2–3 of Decision
  i's "one cancel script" amendment. Steps 1 (write `.cancelled`) and 4 (remove `.tmp/`) are unchanged.
  - **Queued:** `tsp -r <id>` runs **only if** `tsp -l` on the `.enqueued` socket has a row with
    that id, in state **`queued`**, whose command carries this job's dir as a whole token (round 3
    LOW-F: what `tsp -r` does to a running row is not measured). Otherwise it is skipped, and
    `.cancelled` alone makes sure the job never runs (the wrapper checks it, Decision b).
  - **Running:** **no `tsp -k`**. The script sends TERM to the wrapper's process group (PGID = the
    wrapper PID) **only after** checking the wrapper is ours and alive: a current `boot_id`, plus
    alive and ours as defined below — state ≠ `Z`, field 22 = `.started`'s `starttime`, and the
    "ours" cmdline (round 5 LOW-1). Then comes the sweep.
  - **Sweep and SID guard only within the same boot** (round 5 LOW-4). Field 22 counts ticks since
    boot. So the cancel script evaluates the SID guard and sweeps (orphans included) **only when
    `.started`'s `boot_id` equals the current one**. With a stale `boot_id` there is nothing of ours
    left to kill.
  - **The sweep is cwd-filtered:** TERM+CONT → wait → KILL, applied only to the members of
    `ps -s <sid>` whose `/proc/<pid>/cwd` is **this job's dir**. MPI ranks keep the job dir as cwd
    (probe, process anatomy). **Measured for every member** (probe 5.2b, round 3 LOW-C), in a wrapper
    that `cd`s into the job dir, on a 4-process MPI HF run and a 4-process NumFreq run. The wrapper,
    `orca`, `sh -c mpirun`, `mpirun`, the `orca_*_mpi` ranks, `orca_numfreq` and the per-displacement
    `orca_leanscf` all had cwd **exactly** the job dir. All of them had the wrapper's SID, and no
    process outside the SID had the job dir as cwd. Not measured: Opt/Freq, other ORCA tools, or a
    process that `chdir`s or `setsid`s itself. **The wrapper's step 0 is `cd "$job_dir"`.** The cwd
    filter alone does **not** make a reused SID harmless (round 3
    LOW-B): our own tools, or a debugging shell, can sit in the job dir. So:
    - **SID-reuse guard, by start time** (Anton, round 4 N-2). Before it signals anything, the sweep
      reads `/proc/<sid>/stat`. The SID has been **reused** only if a process exists at that number
      whose field 22 **differs** from the `starttime` recorded in `.started`; then the sweep signals
      **nothing**. If the process is absent, or has the same start time (alive, or a **zombie** that
      tsp's runner has not reaped yet), the wrapper is ours, and the cwd-filtered sweep proceeds.
      - Measured (probe 5.2c, `task-spooler-uni-probe.md`): a zombie keeps its `/proc/<pid>` and an
        **unchanged field 22**, in state `Z`, with an empty cmdline. That was measured on the laptop;
        on uni, state `Z` and the empty cmdline were measured, but the start-time comparison was not.
      - So the cmdline check used alone would have misread a dying wrapper as "reused" — the hazard
        round 4 found.
      - Forced PID reuse was not measured. That a reused number gets a different start time is
        inference (resolution 10 ms, `CLK_TCK` = 100; two processes 50 ms apart differed by 5
        ticks).
    - **Own-SID exclusion:** the sweep never signals its own session. This is the probe-era guard,
      carried over (Decision i, 2026-10-03 probe amendment).
    - **The collector and the cancel script never `cd` into a job dir.** They use absolute paths
      only, so they never match the filter themselves.
    - That a live member pins its SID number, and that a live wrapper's PID = PGID cannot be
      reallocated while it lives (so a TERM to that PGID after the check reaches only our group), is
      **inference from kernel semantics, not measured** (round 3 LOW-H). The window between the
      check and the signal is not closed by a measurement.
  - **Trigger:** the sweep runs when the wrapper is alive and ours **or** the cwd-filtered session is
    non-empty (round 2 MED-2). So orphans of a dead wrapper are swept too.
  - **No kill is ever addressed by a `tsp` id.**

*The classifier — `classify(snapshot, reenqueue_count) -> Outcome`, a pure Rust function.*
- **Raw facts in, decision in Rust.** The snapshot holds raw facts only. It does not accept a remote
  verdict such as `alive=yes/no` or "tsp knows the job" (rule #9; review H1).
- **Snapshot fields:**
  - the host's current `boot_id`;
  - the raw bytes of `.started`. Its fields are `pid`, `pgid`, `sid`, `boot_id`, `started_at` (the
    probe's set) and **`starttime`**, the wrapper's own kernel start time (`/proc/$$/stat` field 22,
    clock ticks since boot; Anton, round 4 N-2). Decision i needs `sid` + `boot_id` + `starttime` for
    the sweep;
  - the raw `/proc/<pid>/stat` line (or "absent") and the raw `/proc/<pid>/cmdline`;
  - for each member of `ps -s <sid>`, its PID and raw `/proc/<pid>/cwd` (taken only when `boot_id` is
    current; Anton, M7). Rust keeps only the members whose cwd is this job's dir — the **job
    session** (Anton, round 2 MED-5). A member whose cwd cannot be read (ENOENT: it exited, or it is
    a zombie, per probe 5.2c) is **not** in the job session; this is not an `Error` (round 5 LOW-3). **The classifier applies the same SID-reuse guard** as the cancel
    script (Anton, 5.2 Part A): if the SID is reused (a process at that number has a different
    start time), the job session is **empty**. Otherwise a foreign process in the job dir would hold a
    cancelled job in `Cancelling` forever, because the guarded sweep signals nothing, or it would show
    up as phantom `Lost` orphans. For this the snapshot also carries the raw `/proc/<sid>/stat` line
    (or "absent");
  - for **each of the profile's slot sockets, plus the socket recorded in `.enqueued`** (it may have
    left the profile after a slot-count change), a three-way raw fact (round 3 MED-A):
    - `NoDaemon` — nothing listens on the socket path: the path is absent, or the socket file is
      stale. This is read from **`/proc/net/unix`**, which is read-only. **`tsp` is never run to find
      out.**
    - `Rows(..)` — a daemon listens, and these are the raw `tsp -l` rows whose command contains
      **this job's dir**;
    - `Error` — any other failure.

    "Query failed" is never read as "no rows" (round 2 MED-4). `NoDaemon` **counts as no rows**: the
    queue lived in the dead daemon's memory. A queued runner dies with it after `tsp -K` (P4,
    measured) and after a reboot (trivially). After a daemon **SIGKILL or crash**, the fate of a queued
    task's live runner is **not measured** (round 4 N-4). If such a runner went on to start its
    wrapper, `.started` would appear and the bracketing re-read of `.started` would catch it. The
    ReEnqueue window that remains is inference.

    Measured, probe 5.2b on tsp 1.0.1 (`task-spooler-uni-probe.md`):
    - **`tsp -l`, `-s` and `-r` on a missing or stale socket silently start a new daemon**, as long
      as the parent dir exists. `-l` then returns rc 0 with only the header.
    - `test -S` is true for a stale socket too, while `/proc/net/unix` / `ss -xl` list only a live
      one.
    - So a collector that called `tsp -l` to look would create empty daemons as a side effect. That
      would make a restart-dropped queue look empty and let the next job start on a mask that a
      surviving job still holds (rule #8).
    - **Rule:** only an explicit submit may touch a socket that has no listening daemon. The cancel
      script makes the same `/proc/net/unix` check before `tsp -l`/`-r`, and does nothing with tsp
      when no daemon listens. (`tsp -K` on a dead socket is **not measured**, so it is not on the
      allowed list; round 4 N-3.)
    - **Accepted residual window** (round 4 N-1): the daemon can die between the `/proc/net/unix` read
      and a `tsp -l`. That `tsp -l` then spawns a new daemon and returns only the header. The
      classification stays correct (`Rows([])` = `NoDaemon`), and the side effect is made harmless by
      the **unconditional slot check on every submit** (Anton, round 4; see the 5.3 note below).
    - **Socket path length:** the probe read both `ss -xlp` and `/proc/net/unix`. It saw `ss`
      truncate long paths. Whether `/proc/net/unix` truncates was not checked. The limit on a Unix socket path is a
      `sun_path` of 108 bytes including the NUL — **sourced** from the laptop's `man 7 unix`:
      *"char sun_path[108]; /* Pathname */"* (https://man7.org/linux/man-pages/man7/unix.7.html), and
      `/usr/include/linux/un.h`: `#define UNIX_PATH_MAX 108` (read 2026-10-03). It was not measured on
      uni. **Submit asserts that each socket path is ≤ 100 bytes** (round 4 N-3). **Post-condition for
      5.3** (rule #9, round 5 LOW-5): after each submit, the socket path must appear **verbatim** in
      `/proc/net/unix`, so a truncated listing can never fake `NoDaemon`.

    Rows are matched by job dir, never by id. Job dirs are unique per job. Measured (probe P4, tsp
    1.0.1):
    - `tsp -l` did not truncate a 256-char line, with or without a tty or `COLUMNS`. Longer lines
      were not tested.
    - Row order is running → queued → finished, not id order.
    - E-Level is `0`, the exit code, or `-1` after `tsp -k`.
    - The command column is argv **joined by single spaces, unquoted**. So a job dir is matched as a
      whole space-separated token. **Job-dir paths must match `[A-Za-z0-9._/-]+`** *(narrowed by Part B item 4: one path rule that also rejects `//`, `.` and `..`, for job dirs, the root and sockets alike)*, which the submit
      step asserts (round 2 LOW-7). That also keeps every per-job path that 5.3's rsync/poll commands
      carry free of shell metacharacters.
    - After `tsp -K` and a fresh daemon on the same socket, the old rows are gone and ids **restart
      at 0**. A **running** job survives `tsp -K` (its runner and process stay), while a queued task's
      runner dies. Rows 7/8 do not need a `tsp` row, so a running job is still classified correctly
      once its row is gone.
  - the raw `.exit_code` bytes, whether `.cancelled` exists, and the last **5 KiB** of `output.out`
    (the local `TAIL_BYTES`, rule #5). Rust checks the tail for `ORCA TERMINATED NORMALLY`, the same
    test as `detect_completion` (`local_backend.rs`).
- **Collection order is fixed** (review H2): `boot_id` → `.started` → `/proc` and `ps -s` → `tsp -l`
  → `.exit_code`, `.cancelled`, tail → **`.started` again**. The wrapper writes `.exit_code` before it
  exits. So once the process has been read as dead, a missing `.exit_code` read afterwards really
  means the wrapper died without writing it. A job that finishes between two reads cannot look
  `lost`.
  - **The second `.started` read closes the reverse window** (round 2 LOW-2). If it is absent at the
    first read and present at the last, the job started during collection. The snapshot is discarded
    and taken again, so a job that ran is never `NeverStarted`. **At most one retake** (round 3
    LOW-E). The retake terminates because `.started` is never removed once written. If the bracketing
    reads still differ (including present → absent, which should not happen), the outcome is
    `Indeterminate`.
- **"Ours"** (review M2): the PID is ours only if its cmdline runs our wrapper from
  `<root>/bin/` **and** carries **this job's dir** as its positional argument. Without the second
  condition, another job's wrapper reusing the PID would pass. The fixture cmdline strings come from a
  recorded run, never invented. Measured (probe P2), a tsp-launched wrapper's `/proc/<pid>/cmdline`
  with NULs shown as `|`:
  `bash|/home/anton/.orcastudio/probe-5.2/bin/wrapper.sh|/home/anton/.orcastudio/probe-5.2/jobs/j1|0-3|/opt/orca|`.
  So "ours" means argv[0] = `bash`, argv[1] is `<root>/bin/wrapper-<any sha>.sh`, and argv[2] is this
  job's dir.
  - **"Alive"** means the stat line exists, its state (field 3) is **not `Z`**, and its field 22
    equals `.started`'s `starttime`. A zombie is dead for every rule in the table (probe 5.2c).
  - **Parsing the stat line:** take the text after the **last** `) `, because comm may contain
    spaces and parens; field N is then token N−2. Measured with a script named `w q) x.sh`.
  - **The wrapper reads its own stat** with the builtin `read -r l </proc/$$/stat`. `/proc/self`
    under `$(…)` or `cat` reports the child's PID (measured). The sha is **any** sha, because after an upgrade the old wrapper is still running (M1).
  The 5.2 fixtures use this **recorded shape**: the probe's path was `bin/wrapper.sh`, without a sha
  (round 2 LOW-5).
  - The wrapper is `PID = PGID = SID`. Its parent is the per-task tsp runner, and `tsp -p` prints the
    wrapper PID.
  - **`taskset` execs.** Its child shows as `sleep|60|` with no `taskset` in the cmdline, so no sweep
    may anchor on `taskset`.
  - The tsp daemon's own argv is rewritten to the first job's command. No sweep may assume a fixed
    daemon cmdline.
- **Precedence table.** First match wins. It supersedes the earlier classification wording, including
  `.pid` (now `.started`) and "five-way classification" in d and in Consequences (review L1). It also
  supersedes the d′ amendment's "`.cancelled` before every other rule" and "cancelled whatever the
  `boot_id`", in two cases (round 2 LOW-3):
  - **row 1** — a cancelled job with a corrupt `.started` is `Failed`. This is intended: without `sid`
    the job cannot be swept, and the user must see that;
  - **row 2** — the late cancel.

  "Job session" below means the cwd-filtered `ps -s` members.

  | # | Condition | Outcome |
  |---|---|---|
  | 1 | `.started` exists but does not parse (empty or missing fields — a disk-full write can publish an empty file, whether by `rename` or by `ln -T`) | `Failed` ("corrupt `.started`"). The cancel sweep is impossible without `sid`; the reason says so. *(After a delivered cancel: terminal `failed` with evidence, o22.4.5.)* |
  | 2 | `.cancelled` + `.exit_code` = 0 + `ORCA TERMINATED NORMALLY` | `Completed { late_cancel: true }` (Anton, M6). A clean result is never discarded, and the UI shows that the cancel came too late. |
  | 3 | `.cancelled`, `boot_id` current, and the wrapper PID is alive and ours **or** the job session is non-empty | `Cancelling` (transient). The reconcile re-runs the cancel script, which sweeps on the same trigger. 5.4 counts the sweeps. **Progress** = the job session shrinks. After 3 sweeps without progress (e.g. a D-state process), the **automatic sweeps stop**, and the job stays `Cancelling` with a user-visible notice and a manual retry (round 2 MED-2, round 3 LOW-D). *(Realised by o22.5: `Cancelling { session }`, the count in `PollerMemory`, Cancel = the manual retry.)* |
  | 4 | `.cancelled` (anything else) | `Cancelled` |
  | 5 | `.exit_code` parses to 0 + `TERMINATED NORMALLY` | `Completed` |
  | 6 | `.exit_code` present (non-zero, empty or not a number; or 0 without `TERMINATED NORMALLY`) | `Failed` (rule #6) |
  | 7 | `.started`, `boot_id` current, wrapper PID alive and ours | `Running` |
  | 8 | `.started` (any other case: a different `boot_id`; or current `boot_id` with the wrapper dead or not ours — OOM, an outside kill) | `Lost { orphans }` (Anton, H2: at once, with no re-check). `orphans` = the job-session PIDs, which are non-empty only with a current `boot_id`. 5.4 sweeps them, with the same cwd-filtered sweep (Anton, round 2 MED-1): an orphan with no wrapper never writes `.exit_code`, so its result can never pass rule #6, and it holds the slot's cores that tsp is already handing to the next job. |
  | 9 | no `.started`, a `tsp` row in state queued or running | `Queued` (the job may be starting right now; the next reconcile sees `.started`) |
  | 10 | no `.started`, and any socket fact in the snapshot is `Error` | `Indeterminate` — no action this pass (round 2 MED-4). Re-enqueueing a job that may still be queued would put two wrappers in one job dir. 5.4 counts consecutive `Indeterminate` passes and tells the user after 3 (round 3 LOW-D) *(unit 5.4b, o22.1)*. |
  | 11 | no `.started`, no socket fact is `Error` (`NoDaemon` = no rows), and either a finished `tsp` row (a wrapper that crashed before writing `.started`) or no row at all (a restart dropped the queue) | `NeverStarted`: `ReEnqueue` if `reenqueue_count` = 0, otherwise `Failed` ("wrapper never started") |
- **The wrapper's start sequence** is now 0 `cd "$job_dir"` (round 3 LOW-C; if the `cd` fails, the
  wrapper exits at once, before writing `.started`, so ORCA never runs outside its job dir: rule #3,
  round 4 N-7) → 1 `.started` → 1a the
  self-check below → 2 `.cancelled` check → 3 env + pinned ORCA → 4 `.exit_code` by `rename`.
- **The wrapper checks its own marker** (rule #9). This is step 1a in Decision b's start sequence
  (round 2 LOW-4). After the `rename` *(`.started` is now published by a no-clobber hard link, `ln -T` = one `linkat`, per Decision l Part B item 5; still atomic in the same directory, so the argument holds)*, the wrapper reads `.started` back and parses it. If that fails,
  it exits without launching ORCA and writes `.exit_code` = 97 (by `rename`), so row 1 or row 6
  explains the failure. Exit code 97 is our own choice, not an ORCA code.
- **The outcome type is the classifier's own enum:** `Queued`, `Running`, `Completed { late_cancel }`,
  `Failed { reason }`, `Lost { orphans }`, `Cancelling`, `Cancelled`, `Indeterminate`, `ReEnqueue`.
  `Lost` and `Cancelling` join `JobStatus` only in 5.4, so 5.2 does not change `JobStatus`.
- **The re-enqueue count is an input.** The `jobs` column (schema v19 *(renumbered v20 by Decision n: v19 is the 5.1 Part B profile columns; then v21 by Decision o: v20 is the 5.3 job coordinates; then later than v21 by o22.1: v21 is 5.4a's pending cancel)*) lands in **unit 5.4** *(5.4b, o22.1)*. The bound
  holds only if 5.4 **persists the increment before** it issues the re-enqueue (review M5). Otherwise
  a crash between `tsp` submit and the DB write would re-enqueue again, without limit. *(o25.3: the count is the server's `.reenqueue-<n>` claims; no DB column)*

*Details fixed while building 5.2 Part B (2026-10-03).* Items 1–4 are the orchestrator's calls
within (l); items 5–6 are Anton's decisions.
1. **`.enqueued` format:** `socket=<abs path>\nid=<decimal>\n`, keys in any order, each exactly
   once. 5.3's submit writes exactly this, by `rename`.
2. **An unparsable `.enqueued`** is a socket `Error` fact. So with no `.started` the job is row 10
   `Indeterminate`; with a `.started` it does not block classification.
3. **Failure classes:**
   - a failed `tsp -l` is a socket `Error` fact (row 10);
   - a failed read of `/proc/net/unix` fails the whole snapshot, like any read error other than
     ENOENT/ESRCH (verifier Part A, LOW-1).
4. **Paths:** Rust and shell use **one** validity rule. It rejects `//` and `.`/`..` components (the
   shell rule, which is stricter). The cwd filter compares the kernel's canonical cwd, so **5.3's
   submit asserts that the job dir equals its `realpath`**; a symlink component would never match.
5. **A `.started` that already exists** (Anton): the wrapper **refuses**. It exits at once, runs no
   ORCA, and touches neither `.started` nor `.exit_code`. The test and the creation of the marker
   are atomic, so two wrappers can never run in one job dir. Re-enqueue happens only when there is
   no `.started` (row 11), so this case is a fault, never a normal path. This is also what makes the
   accepted residual ReEnqueue window harmless: after a daemon SIGKILL the fate of a queued runner is
   not measured, but if that runner later starts its wrapper, the second of the two wrappers refuses
   (verifier Part B, D4). `.started` is published by `ln -T` (one `linkat`; it fails on an existing
   file, dir or dangling symlink — measured on the laptop and re-measured by the verifier; **measured on uni
   too**, probe 5.3: one `linkat`, `File exists` in all three forms; strace EEXIST shown for the
   file case).
6. **Failure to create `<job>/.tmp`** (Anton): the wrapper writes `.exit_code` = **96** by `rename`
   and exits without ORCA. With a `TMPDIR` outside the job dir, OpenMPI litter would escape it
   (rule #3), so the run is not allowed. Row 6 → `Failed`. Like 97, 96 is our own code, not ORCA's.
   **Open (rule #10):** ORCA's own exit-code range is not measured, so 96/97 are not *shown* to be
   disjoint from it. They map to `Failed` either way. **Fork for Anton, later (5.4 UI):** whether
   `FailReason` should name 96/97 (e.g. "TMPDIR not creatable", "self-check failed") or keep them as
   `NonZeroExit` (verifier Part B, D5).
7. **`.tmp` is removed at the end of every cancel that completes** (verifier Part B, F6; a cancel that
   stops on a read error fails closed with exit 3 before this step, per the hardening review N4). This keeps
   Decision i step 4 as stated. It is safe: a wrapper that starts later sees `.cancelled` at step 2,
   before it creates `.tmp` at step 3.
8. **The wrapper's core mask is validated** as `^[0-9]+([,-][0-9]+)*$` before `taskset` (verifier
   Part B, F3). A value starting with `-` would otherwise be parsed as an option.

*Tests (5.2 needs no server).*
- **Classifier:** a table test over synthetic snapshots, one or more per row. That includes the
  restart simulations: a stale `boot_id` gives `Lost`, and an empty `tsp` row list gives
  `NeverStarted`.
- **What is synthetic** (review M4): `tsp` is not installed on the laptop (measured 2026-10-03, `command
  -v tsp ts` is empty). So in 5.2 "`tsp -K`" is only a snapshot with no rows, and the wrapper/cancel
  script tests use a **stub `tsp`** on `PATH`.
  - Probe P4 measured what real `tsp -K` does: the running job survives, and the queued runner dies.
    So `tsp -K` simulates a reboot only for **queued** jobs. A stale `boot_id` simulates it for
    running ones.
  - The remaining third-party facts of Open question b stay open (round 2 LOW-1): daemon auto-restart
    and partial dirs after a real reboot.
  - Settled by probe 5.2b: after the daemon dies, a stale socket file is left behind (with SIGKILL),
    and a `tsp` call on it silently starts a new daemon. This is why the collector reads
    `/proc/net/unix` instead.
  - The `NoDaemon` case is part of the 5.2 table tests.
  - **For 5.3** (round 2 LOW-9): a running job that survives `tsp -K`, plus a fresh daemon on the same
    socket, lets tsp start a second job on the same mask (rule #8). **Every submit to a slot checks the
    slot, whether or not a daemon is alive** (Anton, round 4 N-1). An accidentally spawned daemon is
    then harmless.
    - **What is checked** (wording corrected in round 5, MED-1; the literal round-4 wording would
      have refused to queue behind a running job and so defeated Decision a): **every live job session
      on the slot's mask must be accounted for by a `running` row of that slot's daemon, matched by
      job dir.**
      - **"Live job session"** means row 3's trigger: a wrapper that is alive and ours, **or** a
        non-empty cwd-filtered session. Orphans hold cores too.
      - Socket fact `Rows`: a live session with no matching `running` row **blocks** the submit.
      - Socket fact `NoDaemon`: **any** live session on the mask blocks it.
      - Socket fact `Error`: the submit is blocked.
    - **A blocked submit** stays pending locally and is retried on the next reconcile. 5.4 tells the
      user after 3 refusals *(realised by o23: unit 5.4c; the counter per launch, o23.4)*.
    - **Accepted residual:** the daemon could die between this check and the `tsp` submit, leaving a
      survivor unaccounted for. This window is not closed.
  - **Also for 5.3:** tsp writes a `/tmp/ts-out.*` file per task (P4); not yet prevented. Probe 5.3
    measured a candidate remedy: a `TMPDIR` on every `tsp` enqueue (the client's `TMPDIR` decides).
    Where that directory lives and how it is cleaned is decided with 5.3.
- **Shell and Rust liveness agree:** only the **liveness predicate** ("ours and alive") and the
  **cwd filter** of the job session are compared between shell and Rust. A materialiser builds a real job dir and starts a real local process whose
  cmdline has the recorded shape. Both predicates must give the same answer for every fixture. The
  required materialised fixtures (round 5 LOW-3) are:
  - (a) a live wrapper → alive;
  - (b) a **zombie** wrapper (an unreaped child of a parent that does not wait, as in probe 5.2c)
    → not alive, but the SID guard says "ours";
  - (c) a forged `.started` `starttime` → not alive, and the SID guard says "reused";
  - (d) a zombie session member whose cwd gives ENOENT → excluded from the job session;
  - (e) a live member whose cwd is a different dir → excluded.
- **The d′ race:** a model test that enumerates all 6 interleavings of the wrapper's `.started` → check
  and the cancel script's `.cancelled` → check. In every one, ORCA never runs under `.cancelled`.
  The real scripts are also run in both sequential orders, with a stub ORCA.

**m) Unit 5.3 submit rules (Amended 2026-10-03; Anton accepted the orchestrator's leans; DESIGN
review pending, together with the 5.3 decomposition).**
1. **Where `tsp` writes its output file:** in a per-job subdirectory **`<job>/.tsp-out/`**. The
   submit step creates it and passes it as `TMPDIR` on **every** `tsp` enqueue; probe 5.3 measured
   that the client's `TMPDIR` decides where the file goes.
   - The name differs from `.tmp`, which cancel removes.
   - The file holds only the wrapper's own messages (ORCA writes to `output.out`), so it stays with
     the job: it is **always fetched** with the job's results (round 1 MED-8; the always-fetched set
     becomes output/xyz/hess/`.tsp-out/`; *superseded by o item 6: one shared artifact-pattern list feeds `curated_match` and the rsync filter*) and goes away with the job dir (rule #3).
   - **Open (5.3/5.4):** the policy for removing a job dir on the server after a successful fetch is
     not decided. Until it is, nothing removes remote job dirs.
   - Creation is idempotent (`mkdir -p`, also on a ReEnqueue). If it fails, the submit refuses and
     nothing is enqueued.
   - Open, not measured: the `tsp` daemon is started by the first enqueue and inherits that job's
     `TMPDIR`. What happens once that job dir is gone is unknown. It is likely harmless because
     `TS_SOCKET` is always explicit.
   - *Rejected:* a shared directory under the root. It grows without bound and needs its own
     cleanup.
2. **A blocked submit** (the slot check of l refuses):
   - The submit stays pending locally and is **re-checked on every reconcile**. The check only reads
     state; it signals nothing and changes nothing *(o23.3: the re-check is the submit attempt itself,
     which writes nothing in the job dir while blocked and submits when the slot is free)*.
   - After 3 refusals the user is told, and the notice **names the blocking job(s)**.
   - The user may withdraw the pending submit, cancel the blocking job, or keep waiting. *(Withdrawing a pending submit is local; the remote Withdraw command is gone, o22.7. Superseded by o23.8: there is no local withdraw; Cancel is the exit.)*
   - **No automatic action** ever frees a slot: a blocked slot almost always means something really
     is still computing on those cores (rule #8).
   - **Persistence and sequencing** (round 1 MED-9): the pending submit and its refusal counter live
     in the local DB *(o23.4–5: the flag in the DB, v22; the counter per launch in `PollerMemory`)*. Unit **5.4** adds them with the v21 migration *(renumbered from v20 by Decision o: v20 is the 5.3 job coordinates; moved past v21 with unit 5.4c by o22.1)*, next to the re-enqueue counter *(o25.3: the count is the server's `.reenqueue-<n>` claims; no DB column)*,
     and runs the re-check from its reconcile loop. Until 5.4, a refused submit simply fails with
     the blocking job named.
3. **"On the slot's mask" means the cores intersect.** *(Scope widened by o item 9: the scan covers every process and live queue of the account, not only the profile's jobs, and runs once inside the submit call instead of through per-job collects; the accounting rule of l round-5 MED-1 stays.)*
   - A session's cores come from the wrapper's mask argument (argv[3]) or, for an orphan, from
     `Cpus_allowed_list` in `/proc/<pid>/status`.
   - The check covers **every non-terminal job of the profile**, across all sockets, including
     `.enqueued` ones — not just the jobs of this slot.
   - This is what stays safe when the slot count changes: a job still running on an old `0-23`
     mask blocks a new `12-23` slot.
   - **This extends the 5.2 collector** (round 1 MED-10). Per member, the snapshot gains the raw
     `Cpus_allowed_list` from `/proc/<pid>/status`; the wrapper's mask is argv[3] of its cmdline,
     which is already collected. The wire format, its strict parser and the shell/Rust parity tests
     grow accordingly in 5.3. The cross-job enumeration is one collect per non-terminal job of the
     profile.
   - Residual: a live session from a job the local DB no longer knows (e.g. its row was deleted
     while it ran) is outside the enumeration. 5.4 decides whether deleting a non-terminal remote
     job is allowed.

**n) Unit 5.1 Part B: profile columns, connection test, verification lifecycle (Amended
2026-10-03; Anton decided every fork; DESIGN review round 1 → FAIL, rewritten).**

*Profile data (schema v19).*
1. `slot_count INTEGER NOT NULL DEFAULT 1 CHECK (slot_count = 1)` (Anton, round 1 HIGH-1).
   - The profile has **one** `core_mask`, and Decision b requires one disjoint mask per slot.
   - So until parallel slots are measured (Decision f), a profile has **exactly one slot**: the
     UI shows it fixed, and the database rejects any other value.
   - Per-slot masks arrive with a later migration, together with the measurement.
   - Existing rows backfill to 1.
2. **A run target** = `verified_at IS NOT NULL` **and** a valid `core_mask`. A valid mask has the
   `taskset` list syntax that the wrapper validates (`^[0-9]+([,-][0-9]+)*$`), and every CPU in it
   lies within `0..core_count-1` (rule #8). A profile with `core_mask` NULL is not a run target, so
   submit refuses.
3. `availability_window TEXT NULL` (Decision g; Anton): `HH:MM-HH:MM`, in the **laptop's local time
   zone**, evaluated only against the laptop's own clock (Decision j).
   - A window may wrap past midnight, e.g. `22:00-08:00`. Equal endpoints (`08:00-08:00`) are
     rejected on write (round 2 F8).
   - A malformed value is rejected on write; NULL means no window.
   - The result is only an informational label, never an error.
4. **`remote_scratch_dir` is the root** of Decision k (Anton, round 1 MED-4). The job dirs, the
   `tsp/` sockets and `bin/` all live under it.
   - When a profile is **saved**, the root is validated:
     - an absolute path;
     - the one path rule of (l) item 4;
     - the socket paths under it fit the ≤ 100-byte bound of (l).
   - The realpath rule is checked by the connection test.
   - `remote_orca_path` must be absolute (rule #1).

*The verification lifecycle* (round 1 HIGH-2).
5. **Changing the value** of any of `host`, `remote_orca_path`, `remote_scratch_dir`, `core_mask`
   or `slot_count` sets `verified_at` and the verified_* facts back to **NULL**: a changed target is
   not the target that was verified.
   - Renaming a profile or editing its `availability_window` keeps the stamp. A save that rewrites
     a field with its unchanged value is not a change (round 2 F3).
   - The existing test that asserts the stamp survives an update is inverted for target fields, not
     deleted.
6. A re-test that is not a **full pass** also sets `verified_at` and the verified_* facts to NULL. A
   stamp never outlives the facts it certified.
   - **Full pass** = every item-8 check passes.
   - Item-9 values are stored when present and NULL otherwise, so `openmpi_version` becomes optional
     in the stamp (round 2 F2).
6a. **`verified_at` gates new submits only.** Reconcile, cancel and fetch of existing jobs never
   consult it, so a transient failure cannot cut off monitoring or cancel (round 2 F1).
6b. **Jobs keep their own coordinates** (Anton, round 2 F1).
   - **At submit:** each job records its absolute job dir, its socket and the profile host it was
     submitted to. Reconcile, cancel and fetch use these, never the profile's current values (5.3).
   - **While non-terminal jobs exist:** the UI refuses to change a profile's `host` or
     `remote_scratch_dir` as long as the profile still has non-terminal jobs (enforced from 5.3 on,
     when such jobs can first exist).
6c. **The stamp is bound to the target that was tested** (orchestrator, 5.1 Part B Part A; acknowledged by Anton 2026-10-03). The
   stamp is written only if the profile still has the exact target that was tested (host, ORCA
   path, root, mask, slot count); otherwise it is refused as a conflict. An edit made while the ssh
   test was running must never be certified.
6d. **Post-condition of the transport** (refines item 11; acknowledged by Anton 2026-10-03). The script echoes every received
   **value**, not only the count, and Rust compares them with what it sent. A script line after the
   read loop lands *inside* value 0 while the count stays correct, so a count alone would not catch
   it (shown by a negative control).
7. **Every submit re-checks `KillUserProcesses`** (Anton): one `busctl` read in the same ssh call.
   Anything other than `b false` refuses the submit and sets `verified_at` to NULL *(signalled by
   `refused-kup`, o13.3)*. This is the one
   host setting that silently kills jobs (Consequences).

*The connection test.*
8. **Mandatory — each one must pass, and "undetermined" counts as "not passed"** (round 1 LOW-7):
   - **ORCA:** `test -x`, then `<path> --version </dev/null 2>&1`. It passes only with a `Program
     Version x.y.z` line. ORCA exits **2** on `--version` (measured), so the rc is not the signal;
     rc 127 or 126 means not runnable.
   - **cores:** `nproc` parses as an integer.
   - **the core mask** (Anton, round 2 F3): when `core_mask` is set, every CPU in it lies within
     `0..nproc-1`, checked in the same test. One test is then enough to make the profile a run
     target. With no mask, or a mask out of range, the profile is not a run target, and the UI says
     why.
   - **KillUserProcesses:** `busctl` prints exactly `b false` with rc 0. `b true`, any other output or
     any rc ≠ 0 means not passed. So a host without logind cannot be a run target; this is accepted
     for now (measured only on systemd 255).
   - **the root:** created with `mkdir -p` if absent (Anton: the test may write inside the profile
     user's own tree). It must equal its `realpath`. `findmnt -no FSTYPE --target <root>` must print
     a type on the **allow-list = `{ext4}`** — the only type measured; any other type, or empty
     output, means not passed. A type joins the allow-list only after a run measures it (rule #10).
9. **Recorded, not gating** (Anton, round 1 MED-3):
   - **OpenMPI:** the version is **recorded**. Rule #2's *match* is **not** checked here: no
     expected version is sourced. The match is shown in practice by a real run (water on uni was
     bit-identical). The stored version is the one `ompi_info --version` reports.
     `mpirun --version` was measured in the connection test's non-tty `bash -s` context. That this
     equals the wrapper's environment under `tsp` is **inference**. Both report 4.1.6 from
     `openmpi-bin` (probe 5.1c).
   - **`sudo` group membership:** a warning (Decision k).
10. **Not checked, by Anton's choice:** that `tsp` is present, and a self-test of the readers. They
    surface at the first submit or collect, which fails closed.
11. **Transport (measured, probe 5.1c):** one static, embedded script followed, on the **same
    `bash -s` stdin**, by the profile's values as a NUL-separated list. This works on both hosts and
    preserved an empty value, an embedded newline, `'`, `$HOME` and `;`, but only with a strict
    shape:
    - bash reads its script from the pipe one command at a time, so any script line after the
      `read` loop is itself read as "values" — silently, rc 0 (measured);
    - the script's **last line** is therefore `args=(); while IFS= read -r -d '' a; do args+=("$a");
      done; main "${args[@]}"; exit`. Before it there may be only definitions and commands that do
      not read stdin (each with `</dev/null`), e.g. a prepended `head.sh` (round 2 F7). Nothing may
      follow it but the NUL list;
    - **every child command gets `</dev/null`**, because a child that reads stdin swallows the rest of
      the script and the data, silently (measured with `cat`);
    - post-condition (rule #9): the script echoes the received argument count, and the Rust side
      asserts it equals what was sent (values too, see 6d);
    - **the same rule applies to 5.3:** any script fed through ssh stdin follows this shape.

**o) Unit 5.3 — transport, sync and monitoring** (2026-10-05; decided by Anton in four rounds, the
rest derived from probes 5.3a/5.3b/5.3c — [orca/remote-sync-probe.md](../orca/remote-sync-probe.md).
DESIGN rounds 1–3 FAILed, each escalated to Anton. After round 3 Anton chose to **simplify the submit
to one atomic server-side call** (items 3, 9) rather than patch the two-call protocol, and that the
status after a withdraw comes from the classifier. DESIGN round 4 → PASS WITH FINDINGS (MED-A/B, LOW-1…8),
findings applied the same day; Anton decided MED-B (a per-child `timeout` plus a holder notice).
**Accepted** 2026-10-05.)

1. **Schema v20 = the job coordinates of n 6b** (Anton). `jobs` gains `remote_host`, the absolute
   remote job dir and the socket, written once and never rewritten from the profile. 5.4's columns
   (re-enqueue counter, pending cancel, pending submit) move to **v21** *(split by o22.1: v21 = the pending cancel; the others move with 5.4b/5.4c; o25.3: 5.4b needs no version)*.
   - **A job is remote iff its coordinates are non-NULL.** Dispatch (`enum Backend`) keys on the
     coordinates, never on `backend_id`. Remote jobs keep `Queued`/`Running` in `jobs.status`
     (Anton); **every local-only query filters `remote_host IS NULL`** — today exactly
     `next_local_queued_job` (used by `try_start_next`) and `reconcile_on_startup`, both in
     `local_backend.rs`.
   - The remote job dir is `<remote_scratch_dir>/jobs/<job_id>`. Before any ssh it is checked against
     the path rule of (l) detail 4 (the root as the connection test stamped it). On the server,
     the submit call asserts `realpath <job> == <job>` and `realpath <job>/.. == <root>/jobs` (l
     detail 4; shapes measured, probe 5.3c — a path reached through a symlink fails the first).
2. **Refusals and the one exit, until 5.4** (Anton; extends n 6b).
   - For a non-terminal remote job, `cancel_job` and `delete_job` refuse with "remote cancel arrives
     in unit 5.4" — never a local `Cancelled` (Decision i). `delete_server_profile` refuses while the
     profile has non-terminal jobs (today it NULLs `backend_id`, `server_profiles.rs:205`, which would
     turn the job local).
   - **Withdraw** *(superseded by o22.7: one Cancel; this sequence is delivery's not-on-the-server branch, o22.4.3)* (Anton, round 2 fork, closes round 2 HIGH-2): a job in the **"not on the server"**
     or **"submit interrupted"** state (item 3.5) can be withdrawn **while the host answers**:
     `mkdir -p <job dir>` then the 5.2 `cancel.sh cancel` *(sequence and transport: o14.1)* (it needs the dir; it publishes
     `.cancelled` first, so a late enqueue's wrapper refuses at its step 2, and it only `tsp -r`s a
     verified row). On rc 0 **one collect + `classify` decides the status** (Anton, round 3): row 4
     `Cancelled`, row 3 `Cancelling` (shown, 5.4's), or row 2 `Completed{late_cancel}` — a job that
     did run cleanly keeps its result — or row 1 `Failed{CorruptStarted}` (a wrapper that started
     before `.cancelled` and left a corrupt `.started`; stays `Queued`, shown, 5.4's, item 4). Never a hard-coded `Cancelled` (Decision c). Once terminal, the
     profile can be edited or deleted.
   - Negative controls: a remote `queued` row is not started by `try_start_next`; a remote `running`
     row survives `reconcile_on_startup` unchanged; cancel of a remote queued job and delete of its
     profile are refused; withdraw of a "not on the server" job leaves `.cancelled` on the server and
     the row `Cancelled` via the classifier; withdraw of a job that has `.exit_code` 0 and a normal
     termination yields `Completed`.
3. **Submit = upload + one atomic server-side call** (Anton, round 3; closes round 3 HIGH-B/C, MED-4
   and removes the two-call TOCTOU of round 2 MED-1). The DB knows the coordinates before any remote
   side effect; the server is the source of truth (Decision c).
   1. Derive the coordinates and persist them with status `Queued` *(failures after it: o14.4)* in one transaction — before any
      ssh. Submits are serialised **per account** by the server lock (3.3.1), aliases included; the
      app adds no per-host guard. The per-job in-flight guard (item 4) keeps one operation per job.
   2. **Upload** *(input aligned first, o14.2; prepare/install cover three scripts + `tsp/`, o14.1/14.3)*: `rsync -a --checksum --mkpath <local job>/ <host>:<remote job>/` (item 6). rc must
      be 0. `--checksum` so a retry does not trust size+mtime over a wrong remote file (rsync semantics,
      **inference** — not load-bearing: the 3.3.4 hash check is the post-condition). **No
      `--delete`**: it would run before the no-marker assert and could touch a live dir. **Before**
      the rsync, a read-only call asserts the realpath shapes of item 1 for every existing component
      (`<root>`, `<root>/jobs`, `<root>/jobs/<id>` if present), so the upload never writes through a
      symlinked component (round 4 LOW-6). **A stale extra file** (e.g. an rsync temp left by a
      killed upload — whether the remote receiver leaves one is **not measured**) makes every retry
      refuse with that file named; the exit is **withdraw** *(Cancel since o22.7)* and a new job (round 4 LOW-5).
   3. **One submit call** (n-11 shape). Its NUL list carries the job dir, root, slot socket, slot
      mask, ORCA path and the **expected name + sha256 of every uploaded file** — **two NUL values per
      file**, within n-11's echoed count; Rust refuses a job dir of more than 1000 files before any
      ssh — so the server checks the upload itself and no Rust step sits inside the protocol. In order:
      1. `exec 9>"$HOME/.orcastudio-submit.lock"; flock -w 20 9` — one lock per account, outside
         every root, so submits from profiles aliasing one host serialise. Timeout → refuse "lock
         busy". (Measured, probe 5.3c: `-w` returns rc 1 after the wait across ssh sessions; the lock
         is released when the script exits; **a laptop-side kill does not release it** — the
         remote script keeps it until it ends, which the 20 s wait and the call's own bound limit.)
         The call's ssh timeout is 60 s (> wait + scan + enqueue).
         - **Every `tsp` invocation inside the lock (`-l` included) and every child that may outlive
           the script runs with `9>&-`**, like `</dev/null` (round 4 MED-A): a `tsp -l` on a stale
           socket starts a daemon by the same fork path (5.2b), and a daemon that inherits fd 9 keeps
           the account lock for life (5.3c C2). Negative control: a `tsp -l` on a stale socket inside
           the lock leaves `flock -n` succeeding after the script exits.
         - **The holder is bounded on the server** (Anton, round 4 MED-B): every child that can block
           inside the lock (`tsp`, `busctl`, `sha256sum`, the scan's reads) runs under `timeout N`
           (N per call, sum < 40 s); a timeout refuses (before the claim) or is `failed-after-claim`
           (after it). The laptop-side 60 s does **not** bound the remote script (5.3b fact 4, 5.3c
           C1) — only the waiters' 20 s is bounded by `flock -w`.
         - **A "lock busy" refusal names the holder PIDs** *(all openers, o13.4)* (own-uid `/proc/*/fd` entries resolving
           to the lock file) and their cmdlines, so a stuck holder can be found and killed by hand.
      2. `KillUserProcesses` re-check; the realpath asserts of item 1.
      3. **No marker** (`.started`, `.enqueued`, `.exit_code`, `.cancelled`, `.submitting`) and **no
         row holding this job dir** on the slot socket (after the `/proc/net/unix` check; `NoDaemon`
         = no rows; a failed `tsp -l` refuses).
      4. **Upload post-condition (rule #9):** the set of files under the job dir (excluding
         `.tsp-out/`) and their sha256 equal the expected list; a refusal **names** the missing,
         extra and differing files (an rsync temp left by a killed upload is an "extra"). Negative
         control: one corrupted uploaded byte → refused.
      5. **The slot check of item 9.**
      6. `mkdir -p .tsp-out` (not a marker; harmless if the submit later refuses).
      7. **Claim:** `ln -sT x .submitting` — no-clobber, rc 1 "File exists" on a second claim
         (measured, probe 5.3c; a symlink claim — (l) publishes `.started` by a hard-link `ln -T` and
         `.enqueued` by rename; all three are no-clobber). **Every refusal so far wrote no
         claim**, so the job stays "not on the server" and retry — or 5.4's pending re-check — remains
         possible (round 3 HIGH-B).
      8. Enqueue: `TMPDIR=<job>/.tsp-out TS_SOCKET=<sock> tsp bash <wrapper> <job> <mask> <orca>
         9>&-`. **The lock fd is closed for tsp** — without that a fresh daemon and its task inherit
         it and hold the account lock for their whole life (measured, probe 5.3c; `9>&-` and `flock
         -o` both prevent it). Then publish `.enqueued` (the (l) atomic form) and the (l)
         post-condition (the socket verbatim in `/proc/net/unix`, measured verbatim for a 90-byte
         path).
      9. The script reports one of *(o13.3 adds `refused-kup`)*: `refused <reason>` (nothing claimed), `enqueued <id>`, or
         `failed-after-claim <reason>` (claim stays; the label call of 3.4 decides from the server).
      Negative controls: a fresh daemon started by a submit does not hold the lock afterwards
      (`flock -n` succeeds); a slot-check refusal leaves no `.submitting`; a concurrent second submit
      for the same host waits on the lock and then sees the first one's claim/row.
   4. **The label call** (round 3 HIGH-A). For every remote `Queued` job, before any collect, the
      poller runs one **read-only** call reporting: the dir exists, which markers exist, and the
      rows holding the job dir on the recorded socket (after `/proc/net/unix`). Labels, **checked in
      this order**:
      1. no dir → **"not on the server"**;
      2. any of `.started`, `.exit_code`, `.cancelled`, `.enqueued`, or a row → **the classifier's**
         (collect + `classify`, item 4);
      3. `.submitting` → **"submit interrupted"** (claimed, never enqueued, or the call is still
         running on the server);
      4. otherwise → **"not on the server"**.
      A socket **`Error`** (a failed `tsp -l`) hands the job to the classifier (row 10
      `Indeterminate`), never to "not on the server" (round 4 LOW-4). It is checked **before**
      `.submitting`: an unreadable queue may hold the job, so "submit interrupted" (withdraw-only) is
      not claimed on missing evidence.
      "Not on the server" offers **retry** (3.2–3.3) and **withdraw** (item 2); "submit interrupted"
      offers **withdraw** only, never retry in 5.3 *(from 5.4a: Cancel instead of withdraw, o22.7; retry disabled while unreachable, o22.8)*. A withdraw's `.cancelled` moves the job to rule 2,
      so a lost withdraw reply is not a dead end. The collector is never run on a missing dir.
   5. **5.4's `ReEnqueue` is a different variant** (round 3 MED-3): a restart-dropped job already has
      `.submitting` and `.enqueued`, so this call would refuse it. The variant asserts no `.started`,
      `.exit_code`, `.cancelled` and no row *(no queued/running row, o25.4)*, claims a name keyed by the v21 counter *(5.4b's version, o22.1; o25.3–4: the claim `.reenqueue-1` comes after the slot check, under the flock, and is the counter itself)*
      (`.reenqueue-<n>`, `ln -sT`), re-checks the slot and replaces `.enqueued` by rename. Its exact
      form is 5.4's; it is never a bare `tsp` re-enqueue.
4. **Monitoring is polling while the host answers; it resumes on launch** (Anton). One loop over all
   non-terminal remote jobs, started at app launch; 5.4 **extends this loop**, it does not add a
   second one.
   - `poll_log` by byte offset (item 7) feeds the live convergence view while the job's view is open
     *(pushed as the local `job:log`/`job:convergence` events, opened by `watch_job_log` — o16)*.
   - The collector + classifier run on a timer for jobs the label call (3.4) hands to the classifier.
     **Collect is always passed the job's recorded socket (o1) plus the `.enqueued` socket**, never
     the profile's current sockets (n 6b) — so a withdrawn job without `.enqueued`, or a
     failed-after-claim job with a row but no `.enqueued`, still has a socket fact (`classify`
     errors with `NoSocketFacts` on none, `classify.rs:105`) (round 4 LOW-3). **The fetching
     outcomes** are exactly the rows that need `.exit_code`: `Completed{..}` (rows 2, 5) and
     `Failed{NonZeroExit | BadExitCode | NoNormalTermination}` (row 6). Both download (item 6); the
     final status comes from `detect_completion` on the **downloaded** files (rule #6). A failed
     job's output is downloaded too — it is the debugging evidence.
   - Every other outcome (`Queued`, `Running`, `Indeterminate`, `ReEnqueue`, `Lost`, `Cancelling`,
     `Cancelled` *(now terminal, o17; with `.started` fetched as evidence first, o22.6)*, `Failed{CorruptStarted}` *(with `.cancelled`: terminal `failed`, o22.4.5)*) *(`Cancelling` becomes a status, o22.5)* *(o25: `Lost`, `ReEnqueue`, `WrapperNeverStarted` and row 1 are acted on and made terminal or re-enqueued from 5.4b)* is **shown, with "handled in unit 5.4" where it needs an
     action**; the row stays `Queued`/`Running` (so it still blocks profile edits and deletion).
     5.3 passes `reenqueue_count = 0` (the column is v21's *(5.4b's version, o22.1; o25.3: no column — the server's claims)*), so `Failed{WrapperNeverStarted}` cannot
     occur in 5.3.
   - **One in-flight guard per job** covers submit, withdraw, collect and fetch *(also cancel, retry
     and label; a command refuses a busy job — o15)*: a tick skips a job with an operation still running.
   - **Bounded retries:** after 3 consecutive failed fetches of a fetching outcome, automatic retries
     stop, the reason is shown, and a manual retry is offered.
   - The retry counter, the in-flight guard and the log offset live in memory and **reset on
     launch**; the bound holds per launch.
   - Initial periods: log 2 s while the view is open, status 15 s. Tunable; not a contract.
5. **The run target is chosen next to Submit** (Anton): `Local` plus every profile that passes the
   same run-target predicate submit uses (n item 2); the others are listed disabled with their
   reason. Default `Local`; the last choice is remembered per project *(amended by o20: app-wide,
   since there is no project entity)*. **Nothing is deleted on the
   server in 5.3** (Anton): the remote job dir stays after download; cleanup is a later unit, once
   disk use is measured.
6. **rsync rules (measured, probe 5.3a):**
   - **Both transports get the same ssh options:** rsync runs with `-e 'ssh -o BatchMode=yes -o
     ConnectTimeout=10'` (as `ssh_bash_argv`), through `SystemRunner` (own process group, timeout
     kill). The timeout scales with the expected bytes (an opt-in `.gbw` is large).
   - **Up:** item 3.2. Without `--mkpath` a missing parent fails with rc 11 (measured); a repeated
     upload is a no-op (measured). Whether a partial multi-file upload leaves the earlier files
     complete under their final names is **inference** (only a single-file drop was measured) — the
     set-and-hash post-condition of item 3.3 makes that irrelevant.
   - **Down: never `--partial`; always `--checksum`** (Anton, 5.3 Part A1: a fetch retried after a
     hash mismatch must not skip a corrupted local file with the same size and mtime — mirror of the
     upload). With `--partial` an interrupted transfer leaves the half file under its
     **final name** (rc 12, measured). Without it, a killed ssh child left nothing (single file,
     measured; a real network drop is not measured).
   - **The download set has one source** (rounds 1 M1, 2 MED-4): one `pub const` list of glob
     patterns in one module. **Both** `export_group::curated_match` and the rsync filter args are
     derived from it (the readers use its names). It is not restated here — the code is the list.
     The markers (`.exit_code`, `.started`, `.enqueued`, `.cancelled`, `.submitting`), `stderr.log`
     and `.tsp-out/` (needs **both** `--include=.tsp-out/` and `--include=.tsp-out/**`, measured) are
     added for the download; `*.gbw` only when the job opts in. **Gates:** (a) a fixture dir with
     every pattern's example names plus negatives (`input.gbw`, `input.tmp`, `input.densities`,
     `.tmp/x`, `sub/deep.xyz`) goes through the **real local rsync** with the derived args, asserted
     in both directions; (b) **parity:** for every fixture name, `curated_match(name)` == "came down
     via rsync" (minus the download-only extras). Negative controls: drop one include → red; `*.gbw`
     without opt-in → red; a pattern added to `curated_match` only → parity red.
   - **Post-condition of the final download:** after rsync rc 0, one server call lists name + `sha256`
     of every file the same filter selects (excluding `.tsp-out/`); the **filter-selected local
     subset** must equal that set and every hash match. A mismatch is a failed fetch (item 4's
     bound), not a parse. That the files are static once `.exit_code` exists is **inference** (the
     wrapper writes `.exit_code` last, (l)); the hash check catches it if it is ever wrong.
   - **Residual (measured under a different kill):** a SIGKILL of the rsync *process alone* left a
     `.<name>.XXXXXX` temp file locally and an orphan remote sender alive ≥ 40 s. `SystemRunner`
     kills the *group*; that case is not measured. `export_group`'s Full mode skips `.*.??????` rsync
     temp names ([modules/group-export.md](../modules/group-export.md) updated in the same change).
7. **`poll_log` over ssh (measured):** one call, size first —
   `sz=$(stat -c %s f); echo "$sz"; head -c "$sz" f | tail -c +$((off+1)) | head -c CAP`, framed in
   the 5.2 length-prefixed wire format.
   - **`LogChunk` changes:** raw `bytes` and `reset: bool` instead of a lossily decoded `String`; the
     consumer keeps a byte carry and decodes complete lines only (66 polls rebuilt a file with Å/ü/→
     sha256-exact). `LocalBackend` implements the same shape.
   - `tail -c +K` past the end returns empty with **rc 0** (measured): **`size < offset` ⇒ `reset`** —
     offset to 0, the live state dropped. (Inference: a replacement that grows past the offset is
     invisible; `.started` refuses a second wrapper in one dir.)
   - Post-condition: ssh rc 0, the size header parses, and `len(bytes) == min(CAP, sz − off)` when
     `sz ≥ off`. An absent `output.out` returns no bytes at the same offset, not an error. `CAP` stays
     under `MAX_OUTPUT_BYTES` (1 MiB) minus framing.
   - Live parsing is an estimate; completion is decided by item 4 only.
8. **ssh multiplexing is the user's `~/.ssh/config`'s business** — OrcaStudio adds no `ControlPath`
   (≥ 108 bytes fails with rc 255, measured). Probe 5.3b (a Python emulation of the runner's pipes;
   its `communicate()` waits for EOF, so it is not exact on the kill path):
   - an app-spawned ssh that becomes the persisted master does not hold the caller's pipes after the
     session (separate reparented process, fds 0–2 on `/dev/null`): 0.71 s cold, 0.11–0.13 s warm;
     rsync with the item 6 `-e` options 0.95 s / 0.28 s;
   - during a session the master holds the session's pipes, so a reader that waits for EOF after a
     kill waits until the remote command ends. **`SystemRunner` already returns at the deadline right
     after `killpg` without draining** (`ssh.rs:225-228`); keep that. New negative control: a muxed
     `sleep 30` with a 2 s timeout returns in < 5 s. Reader threads are left until the remote command
     ends;
   - **a laptop-side kill does not stop remote work** (with or without the mux) — hence item 3.4's
     "submit interrupted" is never retried.
9. **The slot check scans the server** (Anton; restates (l) round-5 MED-1, which stays in force).
   Inside the submit call's lock (3.3.5):
   - **"Full set"** = the scanning shell's own `Cpus_allowed_list` (reasoning, not measured: so a cpuset
     cgroup would not mark everything pinned); unreadable → refuse (fail closed).
   - **Candidates** (own uid only; other users' cwd is EACCES — measured): every **wrapper** —
     argv element-wise `bash`, a path of the shape `*/bin/wrapper-<hex>.sh` (any root of this
     account), job dir, mask — with its argv[3] mask (the wrapper bash itself is **not** pinned,
     `0-47`, measured); and **every process whose `Cpus_allowed_list` differs from the full set,
     whatever its cwd** (rule #8; the list is inherited by children and grandchildren, measured).
     Match argv element-wise, never a grep of the joined cmdline (measured: the scanning `bash -c`
     holds the wrapper text). A failed read means "gone" (ENOENT races measured); unreadable-cwd
     own processes and zombies are skipped unless pinned.
   - **Queued work:** every socket in `/proc/net/unix` whose path has the layout
     `<dir>/tsp/slot<N>.sock` (`remote/mod.rs:49`) **and** is owned by us (`[[ -O path ]]` — the
     file has no uid column; `-O` measured true for ours, false for root's) is read with `tsp -l`;
     each **queued** row contributes its mask = the token two after the `wrapper-<hex>.sh` token
     (measured in queued, running and finished rows, lines up to 552 chars, no truncation with or
     without a tty/`COLUMNS`; parse from the command side, never by column index — the Output column
     is `(file)` for queued rows and a path otherwise). **A failed `tsp -l` on a qualifying socket
     refuses** (`Error`). Other paths are ignored.
   - **Accounted for:** a wrapper whose argv[2], or a pinned process whose **cwd equals** a job-dir
     token (exact equality, as (l)'s cwd filter), matches a `running` row of **this slot's own
     daemon**; and this daemon's own queued rows. **Blocks:** any other candidate whose cores
     intersect the slot's mask. `NoDaemon` on this slot → every intersecting candidate blocks;
     `Error` → the submit refuses. Refusals name the blockers. Until 5.4 a refused submit fails with
     the blockers named (m2); it wrote no claim (3.3.7), so it stays retryable.
   - Cost ≈ 0.65 s with bash builtins vs 1.2 s forking per pid (measured) — the builtin form is
     required.
   - Negative controls: a submit to a slot with a running job of the same slot is accepted; the same
     job with its row removed is refused; a queued row on another own socket with an overlapping mask
     refuses; a pinned `sleep` outside any root with an overlapping mask refuses; an unowned socket
     matching the layout is ignored.
   - **Residuals:** processes of **other accounts** on the same host are not checked (Anton's own-uid
     decision; M6 closed for one account only); a user's own pinned process whose cwd is a running
     job's dir counts as accounted for; a late queued row left by a withdraw that raced an enqueue
     blocks other profiles with an overlapping mask until it runs (its wrapper then exits at step 2);
     the (l) residual (daemon dies between check and submit) stays.
10. **Every script 5.3 sends through ssh stdin follows n item 11.**
11. **Propagation.** Superseded by this item and marked where they stand: m1's hand-listed fetch set,
    m3's per-profile slot scope and its collect-based mechanism (item 9: one scan inside the submit
    call, over the account), ROADMAP 5.3,
    `modules/execution-backends.md`, the `FetchPolicy` doc comments (the implementer updates code
    comments in the same change), and `modules/group-export.md` (item 6's temp-name skip and the
    shared pattern list).
12. **Measured for this item:** probes 5.3a, 5.3b, 5.3c. **Open questions:** what `timeout` does
    to a hung `tsp` client inside the lock; whether rsync's remote receiver leaves a temp file after a
    laptop-side kill (upload direction); SIGKILL of the lock holder on the server itself; a daemon already running during a second submit (lock inheritance
    was measured for a fresh daemon); `tsp -l` lines longer than 552 chars; real mpirun/ORCA rank
    allowed-lists and masks like `0,2,4-5`; scan cost with hundreds of own-uid processes; a master
    dying mid-session; whether `orca_2json`/`orca_plot` on the laptop read a `.gbw` from the server's
    ORCA when the recorded versions differ; `--timeout`, `ServerAlive` on a dead link and rsync rc
    23/24/30 under a real drop *(the options decided by o24.5; the drop measurement waived, o24.9)*.
13. **Part A2 amendments** (2026-10-05). They refine items 3.2, 3.3, 3.4, 6 and 7 of (o), n7, and
    (l)'s upload name; nothing else changes. Accepted after DESIGN review (PASS WITH FINDINGS, findings
    applied) on 2026-10-05.
    1. **The wrapper is named by its sha, never by a path** (Anton; closes a gap: 3.3.3's list had no
       wrapper, but 3.3.8 runs it). The submit's NUL list is: job dir, root, slot socket, slot mask,
       ORCA path, **the wrapper's sha256** (exactly 64 lowercase hex digits; anything else refuses at
       the value check), then two values per file — **6 + 2n**. The script itself builds
       `<root>/bin/wrapper-<sha>.sh`; in step 2 (inside the lock, before the claim) it requires that
       path to be a regular file equal to its `realpath` (so neither the file nor `<root>/bin` is a
       symlink) and its `sha256sum` to equal `<sha>`, else it refuses (`refused`, never
       `failed-after-claim`). Every child of this check (`realpath`, `sha256sum`) runs under `timeout`
       within MED-B's budget (sum < 40 s). The client never sends a wrapper path, so the enqueued argv
       cannot point outside `<root>/bin/`.
       - **Wrapper upload precedes the submit** *(extended to cancel, collect and `tsp/`, o14.1/14.3)* (part of 3.2, outside the lock): the same read-only
         call that asserts 3.2's realpath shapes also asserts `realpath <root>/bin == <root>/bin` when
         it exists and reports whether `<root>/bin/wrapper-<sha>.sh` already hashes right; if not, the
         wrapper is uploaded per (l) — a unique temp name in `<root>/bin/`, then `rename` — so two
         aliased profiles uploading at once cannot clobber each other.
       - Negative controls: a wrapper whose bytes differ from its name refuses; a symlinked wrapper
         refuses; `<root>/bin` a symlink to a directory holding a correct-bytes wrapper refuses; a 6th
         value that is a path, or not 64 lowercase hex, refuses at the value check; an absent wrapper
         is `refused`, not `failed-after-claim`.
       - **Residual:** the check binds the bytes at submit time only; tsp opens the path at dequeue,
         possibly hours later. A later replacement or deletion is excluded only by (l)'s
         never-overwrite rule and by nothing being deleted in 5.3. **A future `bin/` cleanup must keep
         every wrapper referenced by a queued or running row.** A wrapper deleted anyway surfaces as
         a wrapper that never starts (the `NeverStarted` family), not as a refusal.
    2. **Upload names carry the full sha** (orchestrator; acknowledged by Anton 2026-10-05). (l)'s
       `<root>/bin/<name>-<sha256 prefix>.sh` is narrowed to the **full 64-hex** sha256 — the form the
       code already uses (`scripts.rs` `upload_path`) and the submit now requires. The slot scan's
       "ours" shape (`wrapper-<hex>.sh`, item 9) is unchanged and matches it.
    3. **`KillUserProcesses` has its own outcome** (Anton; item 7/n7 needs a signal that is not free
       text). **Every** result of the step-2 `busctl` other than rc 0 + exactly `b false` — `b true`,
       other output, any rc ≠ 0, a `timeout` (rc 124) — is reported as `refused-kup <len>` with the
       evidence (`rc`, stdout verbatim, first stderr line) instead of `refused`. Like `refused`, it
       means nothing was claimed and the job stays retryable. The parser maps it to its own
       `SubmitReply` variant and treats a `refused-kup` whose evidence is rc 0 + `b false` as a
       protocol error (rule #9). **Only that variant** sets `verified_at` to NULL; Part B never
       matches a refusal's text. Negative controls: a stub `busctl` printing `b true` yields the
       variant; a stub `busctl` exiting 1, and one sleeping past its timeout, yield it too; a plain
       `refused` whose text starts `KillUserProcesses:` does not; Part B: a non-KUP refusal leaves
       `verified_at` set.
    4. **"Lock busy" lists the lock file's openers, not "the holder"** (Anton). Refines 3.3.1's last
       bullet. The refusal keeps the step-prefix convention — shape `lock busy: lock file open in:
       <pid> <cmdline> …` (a shape, not a byte literal) — and lists every own-uid process with the
       lock file open: the holder, any other waiting submit, and a daemon that leaked fd 9 (5.3c C2,
       the case the list exists for). It does not claim which one holds the lock. If none is found
       (the holder exited before the scan), it says so.
    5. **Reply formats of the label (3.4) and listing (item 6) calls** (orchestrator; acknowledged by
       Anton 2026-10-05) were left open by (o); A2 defines them and `modules/remote-jobs.md` is their
       spec of record (a wire format between our own script and parser is a module interface, like
       o6's "the code is the list"). The decision-weight rules stay here: both follow item 10 (n-11
       framing, echo of every value), both carry the raw evidence and Rust re-derives the result
       (rule #9): the label parser re-checks the `/proc/net/unix` evidence and counts a row only on a
       whole-token match of the job dir; the listing describes a symlink by its `readlink` target,
       never following it, and Rust re-derives every selection from the shared pattern list.
    Not changed: item 9's "zombies are skipped unless pinned" is implemented literally. Measured on
    the laptop (kernel 6.14, DESIGN review 2026-10-05; **not measured on the server**): a pinned
    zombie keeps its `Cpus_allowed_list` and its cwd reads ENOENT, so it is never accounted for and
    blocks its cores until reaped. Consequence: a transient zombie of the slot's own running ORCA
    child refuses a same-slot submit as "slot busy" (retryable) until reaped — item 9's control "a
    running job of the same slot is accepted" must not leave such a zombie, or it is flaky.
14. **B1 amendments** (2026-10-05; forks found by the B1 Part A implementer, decided by Anton).
    They refine (l)'s transport and upload rules, items 2, 3.1–3.3 and o13.1, and n 11; nothing else
    changes. Accepted after DESIGN review (PASS WITH FINDINGS, findings applied; MED-3 decided by
    Anton) on 2026-10-05.
    1. **Uploaded job scripts are run through one stdin trampoline** (Anton, F1). *(Delivery readies the server the same way, o22.4.2.)* (l) uploads the
       cancel script — and, new here, `collect.sh` — and gives them positional arguments, but
       `ssh host cmd args` re-parses the joined string in the remote login shell ((l)'s own re-parse
       point). Every call of an uploaded script (`cancel`, `collect`; the wrapper stays tsp's) is one
       `bash -s` call whose stdin is the trampoline (head + body, n 11 framing, every value echoed per
       item 10) followed by the NUL list `<root> <name> <sha> <args…>`. The per-job values stay
       positional arguments of the static scripts ((l) holds); only the reader of the NUL list
       changes — it is the stdin-fed trampoline, not the uploaded script. The trampoline:
       - checks `<root>` against (l)'s one path rule, `<name>` against a **closed allow-list**
         (`cancel`, `collect`), `<sha>` = exactly 64 lowercase hex;
       - builds `<root>/bin/<name>-<sha>.sh` itself and requires a regular file equal to its
         `realpath` whose `sha256sum` equals `<sha>` (o13.1's check; each child under `timeout -k`);
         an absent file is a distinct "not installed" refusal;
       - runs it as `timeout -k 1 <N> bash <path> <args…> </dev/null` (N per script, stated in the
         module page; a hung `tsp` inside cancel/collect is thus bounded — B0 measured `timeout -k`
         ending a hung client), with stdout and stderr captured into temp files, each capped below
         the laptop's `MAX_OUTPUT_BYTES` (1 MiB);
       - replies with length-framed `rc`, `stdout`, `stderr` records and exits 0 whenever its reply is
         complete, whatever the script's rc (the script's rc lives in the record). The collector's
         snapshot is the verbatim payload of the `stdout` record; Rust unwraps it before
         `parse_snapshot`.
       None of **these calls'** values passes through the remote login shell (the rsync upload's remote
       path still does, made safe by (l)'s path rule). Residual, as o13.1: the sha binds the bytes only
       until `bash` opens the file; (l)'s never-overwrite rule closes that window.
       - **Prepare and install** (o3.2, o13.1) cover all three uploaded scripts (wrapper, cancel,
         collect), each by its own sha, plus `<root>/tsp/` (14.3).
       - **Withdraw's sequence** (item 2), with no `verified_at` gate (n 6a): prepare → install if any
         script is missing → prepare again as post-condition → one call that runs `mkdir -p <job dir>`
         and then re-asserts o1's shapes (`realpath <job> == <job>`, `realpath <job>/.. ==
         <root>/jobs`) **after** the `mkdir`, in the same call → cancel via the trampoline → collect
         via the trampoline → `classify`.
       - Negative controls: `<name>` = `wrapper` (outside the allow-list; it would start ORCA outside
         tsp) refuses; a sha that is not 64 lowercase hex refuses; a script whose bytes differ from its
         sha refuses; a symlinked script or `<root>/bin` refuses; a missing script is "not installed";
         a script exiting non-zero yields a complete reply with
         that rc; an argument containing `'`, `$`, a space and a newline reaches the script
         byte-identical (observed with a test-only allow-list entry that echoes its argv — `cancel`
         and `collect` themselves reject such values with `valid_path`).
       - Observation, not a control: a script that reads stdin gets EOF — the `bash -s` read loop drains
         stdin before the script runs, so removing `</dev/null` cannot turn a test red (verifier, B1);
         `</dev/null` stays as defence in depth against a future framing change.
    2. **The remote input's `%pal` is aligned downward only** (Anton, F2 + DESIGN MED-3; domain rule
       #8, `orca/performance.md` "Memory ceiling on nprocs"). On **every attempt** (first submit and
       each retry) the input is derived from `jobs.input_content` (the DB keeps the user's original)
       with the **attempt's** profile mask: `nprocs = min(the input's %pal nprocs, the number of
       distinct CPUs in core_mask)`; an input with no `%pal` gets the distinct-CPU count, as a local
       run does. A deliberately small `%pal` is never raised (raising it multiplies the memory of a
       per-rank `%maxcore`; 5.5's preflight owns `%maxcore`/RAM/disk). The result is written into the
       local job dir **before** `upload_expected`, so the local dir = the uploaded bytes = the hashed
       list and o3.3.4's server-side set check binds it. A change is announced visibly, like the local
       `[OrcaStudio] %pal nprocs aligned to N` notice. Post-condition (rule #9): the rewritten input
       holds exactly one `%pal` directive stating that N. Negative controls: `%pal nprocs 48 end` on a
       4-CPU mask uploads `nprocs 4`; `%pal nprocs 2 end` on a 12-CPU mask uploads `nprocs 2`; a retry
       after a mask change uploads the new N. Open (not measured; the local path shares it): which of a
       `%pal` block and a `PALn` simple keyword ORCA honours when both are present — `align_pal_nprocs`
       rewrites only the first `%pal`. (ADR-025: the builder emits no `%pal` by default.)
    3. **`<root>/tsp/` is created by the install call** (Anton, G2): `mkdir -p <root>/bin <root>/tsp`,
       then both asserted equal to their `realpath`; the prepare call asserts `tsp/`'s realpath too.
       What real tsp does when the socket's directory is missing is **not measured** (rule #10; probe
       5.2b had the parent present) — the B4 live run records it.
    4. **A failed attempt leaves the row `Queued` with its coordinates and the reason in
       `error_message`** (Anton): every failure after the o3.1 persist — prepare, install, upload,
       `refused`, `refused-kup`, `failed-after-claim`, a transport error — keeps `status = queued` and
       the coordinates; the label call (3.4) then decides "not on the server" / "submit interrupted" /
       the classifier's. `Enqueued` clears `error_message`. A failure **before** the persist (run
       target, `MAX_UPLOAD_FILES`, a bad name) leaves the **row** untouched (the local job dir may
       already be written; it is rewritten on the next attempt).
    5. **The local cancel path refuses a live remote job** (Anton) *(still true for the local path; the remote arm records and delivers from 5.4a, o22.3)*: `local_backend::cancel` refuses a
       non-terminal job with coordinates **at function entry**, before any branch, so no caller can
       reach a local kill or a local `Cancelled` for a remote job *(holds under concurrency through
       `cancel_job`'s guard, o15)*.
    6. **Propagation** (marked where they stand): (l)'s transport rule and upload rule; item 2's
       withdraw; items 3.1 and 3.2; o13.1. Moving with B1 (code and module pages):
       `modules/remote-jobs.md` and `modules/execution-backends.md` ("fork F1 … not decided"), the doc
       comment on `ssh_backend.rs`'s withdraw, the "input verbatim" comment in `ssh_backend.rs`, and
       `install.sh`'s comment on the tsp directory.
15. **B1 Part B amendment** (2026-10-06; found by the B1 Part B implementer, agreed by the CODE
    verifier, decided by Anton). It refines item 4's in-flight guard and completes o14.5 under
    concurrency; nothing else changes. Accepted after DESIGN review (PASS WITH FINDINGS, findings
    applied; MED-3 decided by Anton) on 2026-10-06.
    1. **The guard covers every operation on one job that reaches the server** *(remote cancel records without it and delivers under it; Undo takes none — o22.3)* — submit to a server,
       retry, withdraw, label, collect, fetch — **plus cancel**, local or remote *(the read-only log
       poll excepted, o16.5)*. Cancel needs it
       because of a race item 4's list leaves open: cancel reads a draft (dispatch picks the local
       backend; `local_backend::cancel`'s o14.5 entry check sees the draft and passes), a concurrent
       remote submit persists it as `Queued` with coordinates (o3.1), and the local cancel's later,
       separately locked status read sees `Queued` and records a local `Cancelled` on a live remote
       job. o14.5's entry check alone does not close this; the guard, claimed before the job is read,
       does *(the read that acts; o21's pre-check before it only refuses)*. A local `queued`/`running` job's id is otherwise claimed only for the instant a remote
       command takes to refuse it (the remote commands claim before they read; the B2 poller polls
       remote jobs only), so a local cancel is at worst refused with a conflict error, never
       misdirected. A cancel of a draft that a remote submit holds is refused, by design.
    2. **Two operations stay outside it, each decided atomically under the DB lock instead:** a
       **local submit** (its draft-status check and the remote persist's `WHERE status = 'draft' AND
       remote_host IS NULL` are each one locked step; the loser is refused) and, **until B2**,
       **delete** (`delete_job_conn` decides under one lock and refuses a non-terminal remote job,
       o2). That exclusion is safe only while no guarded operation writes to a job after it turns
       terminal; the B2 poller may (a results write after the terminal status, a manual fetch retry), so
       **B2 makes `delete_job` claim the guard too, refusing a busy job** (Anton, MED-3), with a
       negative control.
    3. **Shape:** the guard lives in memory and resets on launch (item 4). A command claims it before
       any work on the job — the remote commands in `guarded_blocking` before `spawn_blocking`,
       moving it into the task; `cancel_job` as its first statement *(amended by o21: a live remote
       job is refused by a read-only pre-check before the claim)* — and holds it until that work
       ends; a busy job is **refused** with a conflict error. The poller (B2) uses a non-blocking
       claim and **skips** a busy job. The DB lock is never held across an ssh or rsync call.
    4. Negative controls (B1 Part B, `wiki/log.md` 2026-10-06): the guard dropped at the start of the
       blocking work; the claim moved inside the task; a command bypassing the guarded path; cancel's
       claim moved below its job read — each turns a test red. Cancel's is a source-order pin (no
       `AppHandle` test harness), a weaker kind of evidence than a behavioural race test *(superseded by o21.5:
       behavioural tests through `cancel_job_guarded`, the pin retargeted to the guarded read)*.
    5. **Propagation:** item 4's guard bullet and o14.5 (marked); `modules/execution-backends.md`'s
       guard section; the header comment of `src-tauri/src/in_flight.rs`; ROADMAP B2 (delete joins the
       guard).
16. **B2: the remote live log is pushed** (2026-10-06; fork raised at B2 start, decided by Anton).
    It refines item 4's `poll_log` bullet, item 7's consumer and o15.1's guard scope; it adds one
    command (`watch_job_log`) and one event (`job:log-reset`), and it settles the earlier plan to
    flip the view from push to pull: the view stays push. Accepted after DESIGN review (PASS WITH
    FINDINGS, findings applied; MED-3 and HIGH-2 decided by Anton) on 2026-10-06.
    1. **One live path for both backends.** The poller turns a remote job's `poll_log` chunks into
       the **existing** `job:log` and `job:convergence` events, with the local payloads and the local
       emitters (`local_backend::emit_log` / `emit_convergence`, made `pub(crate)` with their
       payloads, as `emit_status` already is), so the view listens to the same events whatever the
       backend. Per job it keeps a `LineAssembler` (item 7: raw bytes in, complete lines out, split
       UTF-8 carried) and a `ConvergenceParser` fed line by line, as the local tail does. One poll is
       one batch (up to item 7's `CAP`), not the local 50-line / 100 ms batching. Rejected: the view
       pulling `poll_log` itself — a second code path in the view for remote jobs and a second
       convergence parse outside Rust.
    2. **The view says when it is open.** A command `watch_job_log(id, open)` keeps an in-memory
       count of open views **per job id, whatever the backend** (empty on launch, like item 4's
       state). Only the poller decides what to poll: the log of a job is polled every 2 s while its
       count is > 0 **and** it is remote **and** non-terminal **and** no fetching outcome has been
       classified for it (16.6). So a draft watched before its remote submit is polled once its
       coordinates exist, a watched local job gets no ssh call, and an open on a terminal job creates
       no state. The status tick (15 s, item 4) runs for every non-terminal remote job, watched or
       not.
    3. **Every open re-streams.** Each `watch_job_log(id, true)` increments the count and resets the
       job's log state to offset 0 (assembler and parser recreated), emitting `job:log-reset
       { job_id }` first if state existed, so every open view — new or existing — rebuilds from the
       start. A close decrements, saturating at 0 (a close with no matching open is a no-op). The
       last close drops the state, and so do the job turning terminal and its row vanishing, so a
       lost close (a webview reload, an IPC reorder — not measured) leaks at most until the job ends.
       Streaming from 0 is the remote job's backfill: nothing is downloaded before the fetch, and
       `read_job_output` returns an empty list while there is no local `output.out`. **Catch-up:**
       while a poll returns exactly `CAP` bytes, the job's next poll follows without the 2 s wait,
       still one call at a time and bounded by the file's size. Memory per job stays bounded: one
       `CAP` chunk, the assembler's carry (≤ 1 MiB) and the parser's state. **Generation:** the job's
       log state carries a generation, bumped by every open, reset and drop; the generation comes
       from one counter that never resets within a launch (it outlives a dropped state). A poll or
       drain step records it when it starts and applies its chunk only if the generation is
       unchanged — otherwise the chunk is discarded (the next poll starts from the state's offset).
       The generation check, the state update and the emit of that step's events happen under one
       mutex, and so does an open's reset and its `job:log-reset` emit (that a Tauri emit returns promptly is
       an inference, not measured; the rule holds even if it blocks briefly); the mutex is never held
       across an ssh call.
    4. **Reset** (item 7: `size < offset`): offset to 0, assembler and parser recreated, and
       `job:log-reset { job_id }` tells the view to drop the lines and convergence points it holds
       before the re-streamed ones arrive.
    5. **The log poll takes no in-flight guard** (Anton, MED-3) — the one exception to o15.1's "every
       operation that reaches the server". It is read-only and touches no state machine; guarding it
       would make Retry, Withdraw and Cancel in the watching view refuse whenever they landed inside
       a poll. Instead the loop runs each job's operations off the loop thread and **sequences, per
       job, the log poll and the status step itself** — never concurrent with each other, the status
       step first when both are due — so a log poll can never make the status step skip, and the
       guard arbitrates between the status step (label/collect/fetch) and commands, and among
       commands, as before. A slow job does
       not hold up other jobs. The log poll's ssh timeout is short (≤ 10 s, stated in the module
       page). A failed poll (transport or `PollError`) leaves the state and offset unchanged, emits
       nothing and does not touch the status. Like the rest of item 4, the log is polled only while
       the host answers. The DB lock is never held across a poll.
    6. **The tail is drained from the downloaded copy** (Anton, HIGH-2). The live stream is an
       estimate (item 7) and its convergence points are not stored (nor are a local job's: the
       local view re-parses `output.out`). Once the classifier returns a fetching outcome the remote
       log is final and is no longer polled. When the fetch has downloaded and hash-verified
       `output.out` (o6), the poller drains the job's live state from the **local** copy before it
       emits the terminal `job:status`: `read_log_chunk` from the stored offset until no bytes remain
       (the same `plan_log_read` rule; the copy is sha256-equal to the remote file), then the
       assembler's `take_partial`, each batch through the same emitters — so a watching view holds
       the whole log and every convergence point, as for a local job. Then the state is dropped. A
       fetch that fails leaves the state as it was (the row stays non-terminal, item 4's 3 strikes),
       and a watching view stays empty until a fetch succeeds. The drain runs only when state exists
       *(read: while the job is watched, o17.2)* (no watcher, nothing to emit). The "fetching outcome classified" flag lives in memory like
       item 4's state; status-first sequencing sets it again on the first tick after a launch.
    7. **Testability and B3's side.** The poller's log step is an `AppHandle`-free core that takes an
       event sink (as `status_to_emit` does), tested with a recording sink over the fake runner.
       B3's view: calls `watch_job_log(id, true)` only after its `job:log`, `job:convergence` and
       `job:log-reset` listeners have resolved (else the offset-0 chunk is lost); closes only if its
       open was sent; skips the `read_job_output` / `read_job_convergence` backfill for a **remote
       non-terminal** job (during a failing fetch a local `output.out` exists while the row is still
       non-terminal, and backfill plus re-stream would duplicate lines and convergence points).
    8. Negative controls: **parity** — a fixture `output.out` streamed through the remote path in
       `CAP`-sized and odd-sized chunks yields exactly the lines and `ConvergenceEvent`s that
       `read_convergence` gives on the same file; an unwatched job gets no `poll_log` call while its
       status step still runs; a watched local job gets no ssh call; a watched draft is polled once
       its coordinates exist; open, open, close keeps polling; a close at count 0 stays at 0; a
       second open emits one reset and the next poll asks for offset 0; a terminal job's state is
       dropped with the count > 0; a chunk boundary inside a multi-byte character yields the same
       lines as one chunk; a reset recreates the state and emits `job:log-reset` once; a failed poll
       leaves the offset unchanged; a due status step of a watched job is not skipped because of its
       own log poll; a fixture whose last lines (and an unterminated last line) arrive only in the
       downloaded copy has them emitted before the terminal `job:status`; a job with a fetching
       outcome gets no further `poll_log`; an unwatched job's successful fetch reads no log chunk; an
       open issued while a (fake) poll is blocked makes the next poll ask for offset 0 and no line of
       the stale chunk is emitted after the reset; open, a poll blocked, last close, open again,
       then the poll released — the stale chunk is discarded.
    9. **Propagation:** item 4's `poll_log` bullet and o15.1 (marked); ROADMAP B2 (fork decided:
       push) and B3 (the watch order, `job:log-reset`, no backfill for a live remote job). Moving
       with B2's code: ROADMAP 5.0's "push→pull flip rides with `SshBackend`";
       `modules/execution-backends.md` (the "push→pull flip" lines and "`poll_log` … refuse until
       the poller"); `modules/remote-jobs.md` (the poller's log step, the command, the event); the
       code comments that still predict the flip (`execution_backend.rs` module and trait docs,
       `local_backend.rs`'s `poll_log` doc); `in_flight.rs`'s header (the log poll is not guarded).
       ADR-003's "pull, not push" still holds at the backend layer; the UI stays push.
17. **B2 Part A amendments** (2026-10-06; found by the B2 Part A implementer, decided by Anton). They
    refine item 4's outcome list and o16.6's drain condition; nothing else changes. Accepted after
    DESIGN review (PASS WITH FINDINGS, findings applied) on 2026-10-06.
    1. **A classifier `Cancelled` from the poller is terminal** (Anton) *(evidence fetch first when `.started` exists: o22.6)*. Item 4 listed `Cancelled`
       among the outcomes that are only shown, the row staying `Queued`. Read literally, a withdraw
       whose reply is lost becomes a dead end — the label call then hands the job to the
       classifier, so a second withdraw is refused and cancel is refused until 5.4 — contradicting
       o3.4 ("a lost withdraw reply is not a dead end"). So the status step writes terminal
       `cancelled` (with `completed_at`) for a classifier `Cancelled` (row 4: `.cancelled`, nothing
       of the job runs), the same write `record_withdraw` makes, under one lock after re-checking
       that the row is still this live remote job; it drops the job's live-log state and emits the
       terminal `job:status`. **Nothing is downloaded** (o6 fetches only `Completed` and the `Failed`
       variants). Row 4 precedes row 6, so it **includes a job that ran and wrote `.exit_code`**
       (non-zero, unreadable, or 0 without normal termination) before the cancel: its output and
       exit code are **not** downloaded and `detect_completion` does not run; they stay on the server
       (item 5: nothing is deleted there in 5.3). In 5.3 this is rarely reachable (a withdraw follows
       only "not on the server" / "submit interrupted"); in 5.4 every running job killed by a cancel
       takes this arm, so **5.4 decides** whether a started-then-cancelled job's evidence is fetched
       while it still ends `cancelled` (open question, Anton). The withdraw's "nothing ran" message
       has the same imprecision. `Cancelling` (row 3) stays shown *(from 5.4a a status, `cancelling`, o22.5)*. Negative control: the arm
       reverted to "shown" turns its test red.
    2. **o16.6's "only when state exists" means "while the job is watched".** A view opened during
       the fetch window has a count > 0 but no state yet (no log poll runs once a fetching outcome is
       classified); the drain then creates the state at offset 0 and streams the whole verified
       local copy, so that view is not left empty. With no watcher nothing is read (o16.8's control
       holds).
    3. **Propagation:** item 4's outcome list and o16.6 (marked); `modules/remote-jobs.md` and
       `modules/execution-backends.md` move with B2's code.
18. **B2 Part B: exit leaves in-flight ssh/rsync to the OS** (2026-10-06; fork raised by the B2 Part B
    implementer, decided by Anton). Accepted after DESIGN review (PASS WITH FINDINGS, findings
    applied) on 2026-10-06. App exit joins neither the poller loop nor its step threads, so
    it never waits for a step (a download may take up to its unmeasured 300 s bound). The ssh and
    rsync children of in-flight steps run in their own process groups (`SystemRunner`) and are left
    to the OS — as the B1 remote commands already are. This is safe because every such call is
    read-only on the server or idempotent, the in-flight guard and the poller memory reset on launch
    (item 4), and the next launch redoes the step from the server's facts. A leftover rsync from the
    previous run can still rename a whole file into the local job dir **after** the new run's LIST +
    sha256 post-condition (o6), which is a point-in-time snapshot. That is content-neutral only
    because of **finality**: a fetching outcome is classified only after `.exit_code` is published,
    which `wrapper.sh` step 4 does only after ORCA has returned, right before the wrapper exits, so
    the selected artifacts on the server no longer change *(false when the driver is killed alone —
    B4 M7; restored for new jobs by o24.7)* and both transfers bring the same bytes,
    each written to a temp file and renamed whole (`.tsp-out/` may still change but is outside the
    comparison and decides nothing; rsync temp names are not selected). A future change that lets a
    server artifact change after a fetching outcome breaks this argument. Rejected: tracking live
    process groups in `SystemRunner` and killing them on `ExitRequested` — extra shared state for no
    correctness gain. Residuals (not measured, B4): an orphaned ssh/rsync loses its 60 s / 300 s
    timeout (it was enforced by the dead process's thread; no `ServerAliveInterval`, no `rsync
    --timeout`), so on a silently dropped link it may hang for an unknown time — B4 decides whether
    to add those options *(decided by o24.5: the app's argv carries `ServerAliveInterval=30` /
    `CountMax=4`; no `rsync --timeout`)*; an orphaned rsync can recreate files under a job dir the new launch has
    just deleted (orphan files, not corruption); that the children survive the parent's exit is
    asserted, not yet observed; classifier row 6 does not inspect the job session, so ORCA children
    (MPI ranks, `orca_*` helpers) orphaned by a main process that died with a non-zero exit could, if
    they survive, still append to `output.out`/`stderr.log` after `.exit_code` exists — plausible,
    not seen in a run (rule #10) *(seen in B4 M7, 2026-11-18; closed for jobs run by the new wrapper,
    except the paths named in o24.8, by o24.7–8)*. **Propagation:** `modules/execution-backends.md` ("On exit"),
    `modules/tauri-core.md` (startup and exit), ROADMAP B4 (the measurements).
19. **B3: the poller's per-job remote state reaches the view** (2026-10-06; fork raised at B3 start,
    decided by Anton). Accepted after DESIGN review (three rounds, each PASS WITH FINDINGS, findings
    applied; MED-1 / MED-3 / LOW-2 and round-2 LOW-d decided by Anton) on 2026-10-06. It refines item 4's "shown, with 'handled in unit 5.4'", item 4's
    bounded retries ("the reason is shown, and a manual retry is offered") and item 3.4's "not on the
    server" / "submit interrupted" offers. **The gap it closes:** the row's `error_message` already
    carries the words of every `Shown` outcome except `Indeterminate` (o19.3) (`shown_message`, with "handled in unit 5.4") *(o25: `Lost`, `ReEnqueue`, `WrapperNeverStarted` and row 1 are acted on from 5.4b; the text goes, o25.9)* and of
    every strike / stop (`Poller::strike`), and they reach the view through `job:status`. What the
    view cannot see is the **structure**: the labels of `Labelled` (which decide retry vs withdraw),
    `CheckFailed` (the host is away), and a structured "fetch stopped" flag for the retry button —
    the loop (`poller/app.rs` `spawn_step`) drops the `StatusStep`.
    1. **One in-memory record per job.** Beside `PollerMemory`, a `RemoteState` per non-terminal
       remote job: `known: Option<Known>` (`Labelled(Label)` or `Shown(Outcome)`; *amended by
       o19.11: or `Fetching`*), `check_error:
       Option<String>`, and `fetch: { strikes, stopped }` **re-read from `PollerMemory`'s strike
       counter on every apply** (Anton, MED-1; equality suppresses the emit) — the counter the bound acts on stays the
       one source; `stopped = strikes >= MAX_FETCH_STRIKES`, so the third `FetchFailed` already
       reads stopped. It lives for one launch and starts empty, like item 4's counter, guard and
       offset.
    2. **Words come from the row; structure from the record** (Anton, MED-3). The view shows the
       row's `error_message` as the text of a remote non-terminal job. While the record has no `known`
       state (no record before the first status step of a launch, or a record holding only
       `check_error`) that text is labelled **"from the last check"** beside
       "checking": it may be stale across a restart (e.g. "automatic fetches stopped" while the
       strikes have reset to 0 and automatic fetches resume), and no action button is offered from it. The record decides the badges and the
       offered actions; it carries text only where the row has none: the `check_error` reason. The
       view keeps **no** TypeScript copy of item 4's "handled in 5.4" list or of `shown_message`.
    3. **What each `StatusStep` does to the record** — one function, a `match` with **no wildcard**
       (a new variant fails to compile):
       - `Labelled(l)` → `known = Labelled(l)`, clear `check_error`;
       - `Shown(Indeterminate)` → **keep** `known`, set `check_error` to its `shown_message` (Anton,
         LOW-2: "could not be decided on this check" is a check error, not a new state). And
         `record_shown` **no longer writes the row's `error_message`** for `Indeterminate` (Anton,
         round-2 LOW-d — a code change in B3 Part A; it still re-checks the live row and returns
         `Written::Yes(None)`, so `RowChanged` keeps its meaning and no `job:status` is emitted): the row keeps the text of the last known state
         (e.g. `Lost`'s "handled in unit 5.4"), and the explanation lives only in `check_error`, so
         the view never shows one sentence twice;
       - `Shown(o)` otherwise → `known = Shown(o)`, clear `check_error`;
       - `FetchFailed` / `FetchStopped` *(amended by o19.11: they set `known = Fetching`)* → clear
         `check_error`; `known` kept (`fetch` is re-read on
         every apply, o19.1);
       - `CheckFailed(why)` → set `check_error`, **keep** `known` (a host away does not erase what
         was last seen; the view shows it as "last seen"). With no `known` yet (host away at
         launch) the record holds only `check_error` and the view says "server unreachable: why";
       - `Busy`, `RowChanged` → nothing;
       - `NotLive`, `Cancelled`, `Finalised` → **remove** the record (the terminal status arrives
         as `job:status`).
       `clear_strikes` (the manual `retry_remote_fetch`) refreshes `fetch`, so a retry whose own
       step is `CheckFailed` no longer reads stopped. **Any** `retry_remote_submit` or
       `withdraw_remote_job` *(removed by o22.7; its removal moves to `cancel_job`'s remote arm)* outcome — success, refusal or transport failure — removes the record
       (the next status step re-derives it): inside the guarded closure the removal runs **first**,
       whatever the inner `Result`, and only then is that result propagated (a `?` must not skip it).
       A refusal by the in-flight guard itself (`Conflict`, before the closure) leaves the record
       alone — writing without the guard would break o19.4; so no stale `NotOnServer` keeps offering a retry the
       server would refuse. The existing `label_remote_job` command does not feed the record and the
       B3 view does not call it.
    4. **Every write holds the job's in-flight guard** (review HIGH-1). The record change and its
       emit happen **before** the guard is released: in the loop inside the status step (a wrapper
       around the step's body applying it while the guard is alive), never in `spawn_step`, which
       sees the step only after the guard is gone; in `retry_remote_fetch` inside its guarded
       closure; for retry and withdraw inside the `run_guarded` work closure, not after its
       `.await`. So every writer of a job's record holds that job's guard, writes are serialised per
       job, and a step cannot land after a later command — e.g. a `Labelled(NotOnServer)` step
       finishing after a withdraw made the row `cancelled` cannot resurrect the record. The one
       unguarded writer is `sweep` (5), which touches only non-candidates and skips jobs with a step
       in progress.
    5. **Every exit path removes, and every removal emits** (review MED-2). `sweep` filters the
       records by the current candidates (keeping jobs with a step in progress), so a job that left
       the candidates without a step on it (another writer, a `RowChanged`) loses its record. All
       removals — the step mapping, `sweep`, the commands — go through the one emitting function;
       none drops a record silently (e.g. inside `forget`). Removing an absent record emits nothing.
       **Lock order** (review round 2 MED-A): the record map's lock R before `PollerMemory`'s M;
       nothing takes R while holding M or the database lock. `retry_fetch` calls `clear_strikes`,
       releases M, then applies; `sweep` snapshots the in-progress ids from M, releases it, then
       filters R (never inside `memory.retain`'s closure). The sink never calls back into R. Emitting
       under R relies on a Tauri emit returning promptly — the same inference as o16.3, measured in
       B4.
    6. **Push, read, and order** (review HIGH-2). Every record change (set or removal) takes the
       next value of one launch-wide sequence counter that never resets (like o16.3's generation),
       and is emitted under the record map's mutex, so emit order equals change order on the Rust
       side. The event is `job:remote-state { job_id, seq, state: RemoteState | null }` through a
       new `PollerSink` method (the `AppSink` emits it, its name pinned like `LOG_RESET_EVENT`; the
       recording sink records it). A command `remote_job_state(id) -> { seq, state: RemoteState |
       null }` returns the current record and the **global counter's current value**, taken under R,
       whatever the state (so any event emitted after the read has a greater seq by construction). A change that
       leaves the record equal emits nothing (a repeated `Shown(Running)` every 15 s). The view
       attaches its `job:remote-state` listener **first**, then reads `remote_job_state`, and
       applies any value — event or read — only if its `seq` is greater than the one it holds. So
       neither an older read nor an older event delivered late overwrites a newer state, whatever
       order Tauri delivers an event and a command response in (unmeasured — open question below).
    7. **What the view offers** (B3) *(from 5.4a: Cancel replaces withdraw and is offered for every live remote job; Retry is disabled while the last contact failed — o22.7, o22.8)*: `Labelled(NotOnServer)` → retry submit + withdraw;
       `Labelled(SubmitInterrupted)` → withdraw only; `Shown(o)` → the row's text (which already
       says "handled in unit 5.4" where an action is needed); `fetch.stopped` → a "retry fetch"
       button (`retry_remote_fetch`); `check_error` → "server unreachable / not decided: <why>"
       beside the last-seen state; no record → "checking". Cancel and delete stay refused by the
       backend for a non-terminal remote job (o2); the view shows the refusal text.
    8. **Not in the record.** A row with partial coordinates (B2 F-3, set aside by `candidates`
       before any step) gets no record; the view derives "corrupt coordinates" from the row itself
       (some but not all of `remote_host` / `remote_job_dir` / `remote_socket` set). The record is
       not persisted: it is a view of the server's facts, re-derived by the next status step after a
       launch (item 4).
    9. Negative controls (each must be shown to bite):
       - `Labelled(NotOnServer)` → `CheckFailed` keeps the label (removing the keep branch → red);
       - `Shown(Running)` → `Shown(Indeterminate)` keeps `Running` and sets `check_error`;
       - `Shown(Lost)` → `Shown(Indeterminate)` leaves the row's `error_message` equal to `Lost`'s
         text (restoring the `Indeterminate` write in `record_shown` → red);
       - `Busy` does not overwrite; `Finalised`, `Cancelled` and `NotLive` each remove;
       - the guard scope, behavioural: when `Poller::status_step` returns, the record and the
         recording sink already show its change; a following withdraw / `retry_remote_submit` removes
         it and later ticks do not set it again — moving the apply out of `status_step` leaves the
         record unset at return (red);
       - the guard scope, source pin (like `every_handed_out_step_is_ended`): `spawn_step` contains no
         record apply; `retry_remote_submit` and `withdraw_remote_job` *(removed by o22.7; `cancel_job`'s remote arm instead)* call the removal inside their
         `run_guarded` closure, before propagating the inner result;
       - the lock order, deterministic source pin: the bodies of `clear_strikes` and
         `PollerMemory::retain` never reference the record map, and `sweep` does not filter R inside
         `memory.retain`'s closure (a looped concurrency test may be added, stated as probabilistic);
       - `sweep`: a job dropped from the candidates with no step loses its record and emits `null`;
         a silent `forget`-style removal turns it red;
       - one `job:remote-state` per change, none for an unchanged repeat; seqs strictly increase;
       - a `retry_remote_fetch` whose step is `CheckFailed` leaves `fetch.stopped == false`;
       - the view: an event with a lower seq delivered after the read leaves the read's state;
         an event emitted between the listener's resolve and the read's resolve with a higher seq
         wins; dropping the seq comparison turns one of them red.
    10. **Propagation:** ROADMAP B3; `modules/execution-backends.md` (command table:
        `remote_job_state`; the `PollerSink`/`AppSink` section: the new sink method and the pinned
        event name); `modules/remote-jobs.md` ("Not built yet"); `modules/tauri-core.md` (command
        list); the `PollerSink` doc comment in `poller.rs`; Open questions (the cross-channel order). With the
        `Indeterminate` change: `modules/execution-backends.md` ("every other outcome writes
        `shown_message`"), and in `poller.rs` the `shown_message` doc ("What `error_message` shows")
        and the module doc's step 4 ("`error_message` says what the server reports").
    11. **B3 Part A amendments** (2026-10-06; found by the Part A verifier, decided by Anton).
        1. **`Known::Fetching`** (verifier MED; also the implementer's point A). o19.3's
           "`FetchFailed` / `FetchStopped` → `known` kept" let a job last seen `Shown(Running)` whose
           fetch then failed show "running" beside the row's "fetch failed" text, and a job with no
           `known` label its fresh strike text "from the last check". Amended: `FetchFailed` and
           `FetchStopped` set `known = Fetching` (the server reports a fetching outcome; the download
           is failing) and clear `check_error`; `fetch` is re-read as before. A later `CheckFailed`
           keeps `Fetching` like any known state. The view shows "fetching results" with the fetch
           state; since `known` is set, the "from the last check" label (o19.2) does not apply.
           Negative control: `Shown(Running)` → `FetchFailed` reads `known == Fetching`; keeping
           `known` turns it red.
        2. **A retry or withdraw whose row cannot be loaded** (verifier LOW): `run_guarded` loads
           the job before the work closure, so a missing row skips the closure's removal. Accepted:
           the row is gone, so the job is not a candidate and the next `sweep` removes the record
           with a `null` emit (o19.5).

20. **B3 Part B amendments** (2026-10-07; found by the B3 Part B implementer, decided by Anton;
    DESIGN review: two rounds, PASS WITH FINDINGS each, applied).
    1. **The run-target choice is remembered app-wide, not per project.** o5's "per project" has no
       referent: the app has no project entity (no projects table, no per-project preferences).
       Remembered is **the target of the last Create & Run**, one app setting `last_run_target`
       (named apart from `ServerProfile.run_target`), read and written through the existing
       `get_settings` / `set_setting` (a plain upsert, no key validation). Rules:
       - **Encoding:** a profile **id** (a rename keeps the choice; delete-and-recreate loses it);
         `""` is Local. No stored value is Local.
       - **Resolve on load** (pure, `resolveRunTarget`): the stored id is preselected only while it
         is among the current `runTargetOptions` **and** enabled; otherwise Local. A failed
         `get_settings` reads as nothing stored → Local; a failed `list_server_profiles` gives an
         empty list → Local, and its error is shown.
       - **The fallback never writes.** A stored profile that is disabled today is preselected again
         once it becomes a run target again. Nothing "self-heals" the stored value.
       - **When it is written:** on Create & Run, when the job is created and handed to the view,
         regardless of the submit's outcome (Anton: a retry after an unreachable server keeps the
         choice). Changing the select writes nothing; "Create Job" writes nothing. Accepted side
         effect: if a load failed and the user runs on Local, the stored server choice becomes `""`.
       - **Load race:** a choice the user makes while the load is pending wins over the stored value.
       Submit re-checks the run-target predicate in Rust (n2), so a preselect that went stale between
       load and submit is refused there. Rejected: keying the choice per destination group.
    2. **A run target is chosen only through Create & Run** (Anton; an MCP draft runs on the target
       Claude asked for: ADR-027 M4c amendment). *(Amended by o27, 2026-11-25: the five fan-outs choose a target too,
       preselecting the source job's; the Jobs table's Run on a user draft stays local.)* The Jobs table's Run on a draft
       and the re-opt fan-out submit locally (`target: null`) and **say so**: the table button reads
       "Run locally", and **every** fan-out that submits without a target (re-opt, 2D surface
       scan, scan profile, NEB band, connectivity — CODE verifier L5, Anton) says its jobs run
       locally where the user sees it before or as it runs: re-opt in its queued message; the
       refines that navigate straight to the child (scan profile, NEB band, 2D surface) next to
       their button or in their hint; connectivity in its pending line. These labels are
       checked in Anton's live gate, not by a unit test. Choosing a target there is
       recorded as open in `modules/remote-jobs.md` ("Not built yet") and ROADMAP; not built in 5.3.
    3. **Withdraw asks for confirmation like Delete job** (Anton) *(the confirm moves to the one remote Cancel, o22.7; only its first Cancel — Retry cancel and Undo have none, o22.14.2)*: the Tauri plugin-dialog `confirm`,
       the app's pattern for destructive actions (never `window.confirm`, unreliable in WebKitGTK).
       Declining sends nothing. `withdraw_remote_job` is called only if `withdraw` is still among the
       view's offered actions after the dialog closes (a record change during the dialog must not
       fire a withdraw from a stale offer): the check reads the view's **current** actions (a ref or
       the latest state) after `await confirm(...)` resolves, never the offer captured by the click
       handler *(for Cancel: re-read from the backend, o22.14.14.1)*. A `confirm` that rejects (a plugin error) counts as declining.
    4. **Negative controls** (each must turn its test red):
       a. `resolveRunTarget`: a stored disabled profile → Local, a deleted one → Local, an enabled one
          → preselected, a failed settings read → Local; dropping the enabled check turns the
          disabled case red. At the load path (not the pure resolver, which cannot write): a load
          with a stored disabled profile makes no `set_setting` call — a fallback write turns it red;
          a choice made before the load resolves survives it — removing the "touched" guard turns
          it red.
       b. Changing the select writes nothing and Create & Run writes the id (`""` for Local). Not
          unit-testable without rendering New Job (Monaco, 3Dmol; no screen harness): **checked in
          Anton's live gate**, not by a negative control.
       c. Withdraw: declining sends nothing, confirming sends exactly one call, a rejecting
          `confirm` sends nothing, and an offer withdrawn **while the mocked `confirm` is still
          pending** sends nothing; bypassing the confirm, or re-checking the click-time offer instead
          of the current one, turns it red.
    5. **Propagation:** o5 (marked); ROADMAP B3 ("per project" marked); `modules/remote-jobs.md`
       ("The view", "Not built yet"); `modules/frontend.md`.
21. **Cancel refuses a live remote job before the guard** *(the refusal is superseded by o22 in unit 5.4a; the pre-check read stays)* (2026-10-17; found in Anton's live gate of
    B3 Part B, decided by Anton). It refines o15.1, o15.3 and o15.4 for `cancel_job` only; nothing
    else changes. Accepted after DESIGN review (PASS WITH FINDINGS, findings applied) on 2026-10-17.
    1. **Symptom and cause.** While a remote job's server was unreachable, Cancel answered
       `conflict: an operation on job … is already in progress` on most clicks (Anton's live gate,
       `wiki/log.md` 2026-10-17), never the real reason. The poller's status step holds the job's
       guard through its ssh calls: the label call for a `queued` job, the collect for both. A connect
       that hangs (packets silently dropped) costs up to `ConnectTimeout` (10 s, `remote/ssh.rs`), a
       collect up to its run timeout. The step's period is 15 s, stamped at its start, so a 10 s hang
       keeps the guard busy about ⅔ of the time. A refused connection or an unresolvable host fails
       fast. `cancel_job` claimed the guard as its first statement (o15.3), so the conflict hid
       o14.5's refusal ("remote cancel arrives in unit 5.4").
    2. **Rule.** Before it claims the guard, `cancel_job` reads the row once under the DB lock (one
       `get_job_conn`). If that read fails (not found, a lock error), its error is returned as is.
       If `refuse_if_remote_live` refuses the job — remote and `queued`/`running`, the very predicate
       of o14.5 — `cancel_job` returns that refusal **without claiming the guard**. In every other
       case it claims the guard, reads the row again and dispatches, exactly as o15.3 says. That
       guarded path, and o14.5's entry check in `local_backend::cancel`, are unchanged.
    3. **Why o15.1's race stays closed.** The pre-check **only refuses; it never acts**. Its premise:
       **a remote-live row is monotone** — it can only turn terminal (withdraw, the poller's
       finalise) or be deleted, never back to a draft or a local job. No production code clears the
       coordinates; the v20 CHECK keeps them all set or all NULL. The only way to gain coordinates is
       the draft→`queued` persist, which is o15.1's race itself. There the pre-check reads a draft,
       passes, and the guarded path decides as before. A pre-check that sees a live remote job
       refuses; if the job turns terminal right after that read, the refusal is stale but harmless:
       a later Cancel takes the guarded path, which never acts on a terminal remote job.
    4. **Lifetime.** Unit 5.4 replaces the refusal with remote cancel. While the server is
       unreachable — inside or outside the window — that is Decision i's pending cancel (its
       2026-10-03 amendment; "inside the window" clarifies, it does not change). The cancel is
       stored and runs first on reconnect; the job's status does not change meanwhile; the view shows
       "cancel pending". Anton re-confirmed this on 2026-10-17 against the alternative of a local
       "forget" (mark the row cancelled while the job may still run on the server), which stays
       rejected: Decision c, and rule #9. **Left to 5.4's amendment:** how a pending cancel meets
       the guard. *Lean, not decided:* recording the intent needs no server call and is not refused
       while the poller holds the guard. Retry and Withdraw meet the same conflict while the server
       is unreachable; their true answer is a transport failure anyway, so 5.4 decides them too.
    5. **Seam and negative controls** (behavioural; o15.4's cancel pin was only source order).
       - **Seam:** `pub(crate) fn cancel_job_guarded(in_flight: &InFlight, db: &DbState, id: &str,
         dispatch: impl FnOnce(Job) -> Result<(), AppError>) -> Result<(), AppError>`, the twin of
         `delete_job_guarded`: the pre-check (a named helper), then `in_flight.acquire(id)?`, the
         guarded locked read, then `dispatch(job)` with the guard held. `cancel_job` passes the
         backend dispatch (`Backend::for_job(app, &job)?.cancel(…)`).
       - **Tests**, each with the job's guard held unless stated: (a) a remote `queued` row, then a
         `running` one → the o14.5 refusal, not `Conflict`, and `dispatch` is not called; (b) a local
         draft → `Conflict`, no dispatch; (c) a local `queued` row → `Conflict`, no dispatch (the
         pre-check never acts); (d) guard free, a terminal remote row → `dispatch` gets the job, and
         inside it `in_flight.try_acquire(id)` is `None` (the guard is held while the action runs).
       - **Pin, retargeted:** the claim precedes the *guarded* read (the core body has exactly one
         `get_job_conn(`, after `acquire`; the pre-check's read lives in its helper).
       - **Controls that must turn red:** the pre-check moved after the claim → (a); the pre-check
         dropped → (a); the local dispatch moved before the claim → (c); the guard bound as `let _ =`
         → (d); the guarded read moved above the claim → the pin.
    6. **Propagation:** o15.1, o15.3 and o15.4 (marked); `modules/execution-backends.md` (the guard
       section and its Tests paragraph); the header comment of `src-tauri/src/in_flight.rs`;
       `cancel_job`'s doc comment and the o15.4 pin test in `commands/jobs.rs`; ROADMAP unit 5.4
       (pending cancel while unreachable, and its meeting with the guard).
22. **Unit 5.4a: remote cancel, the pending cancel and the guard** (2026-10-17; forks raised by the
    orchestrator, decided by Anton). This amendment gives Decision i's pending cancel (2026-10-03
    amendment) its mechanics, closes the o17 open question and **supersedes** o21's refusal and
    o2's Withdraw for remote jobs. `Lost`, re-enqueue and the pending submit are not covered.
    DESIGN round 1: FAIL (H1 + 9 MED); round 2: PASS WITH FINDINGS (2 MED + 6 LOW), applied.
    1. **Unit 5.4 is split** (orchestrator; see ROADMAP).
       - **5.4a** (this item): remote cancel, the pending cancel and `Cancelling`.
       - **5.4b**: `Lost`, the orphan sweep of row 8, the re-enqueue counter and acting on
         `ReEnqueue`, and the `Indeterminate` counter of l row 10 (Decisions d, e, l).
       - **5.4c**: the pending submit and its refusal counter (Decision m2).

       Each unit migrates only its own columns: **v21 = 5.4a's two columns** (item 2), and the
       re-enqueue counter and the pending submit move to later versions with their units *(renumbers
       the "v21" of l, m2, o1, o3.5 and o4, each marked; o23.5: 5.4c = v22, 5.4b = v23; o25.3: 5.4b takes no version)*.
    2. **Two DB columns**, so a cancel survives a quit and a closed laptop.
       - **Columns:** `jobs.cancel_requested_at TEXT NULL` (the user asked) and
         `jobs.cancel_sent_at TEXT NULL` (a delivery is about to run `cancel.sh`; item 4.5). Both
         hold laptop time, are only displayed, and are never compared with a server time
         (Decision j).
       - **Invariant:** `cancel_requested_at` is non-NULL only on a remote job in `queued`,
         `running` or `cancelling`; `cancel_sent_at` is non-NULL only where `cancel_requested_at`
         is. The schema states it, in the v20 form of an ADD-COLUMN CHECK that names earlier
         columns (`db.rs`): `CHECK (cancel_requested_at IS NULL OR (remote_host IS NOT NULL AND
         status IN ('queued','running','cancelling')))` and `CHECK (cancel_sent_at IS NULL OR
         cancel_requested_at IS NOT NULL)`.
       - **Every terminal write of a remote row NULLs both columns in the same statement:**
         `finalize_job_conn` (the poller's finalise) and `mark_cancelled_conn` (`record_cancelled`,
         and delivery). The CHECK turns a forgotten NULL into a failed write, not a silent breach.
         Part A tests each of these sites with the columns set. `record_shown`'s
         `queued`→`running` is not terminal and keeps them. The local writes
         (`update_job_status_conn`, the local `finalize_job_conn` callers) never meet a remote row.
       - Also: `CHECK (status <> 'cancelling' OR remote_host IS NOT NULL)`.
    3. **Cancel records first, needs no guard to record, and is never refused for being busy.**
       `cancel_job` reads the row once (o21's pre-check).
       - **A remote job in `queued`, `running` or `cancelling`:**
         1. One atomic `UPDATE … SET cancel_requested_at = now WHERE id = ? AND remote_host IS NOT
            NULL AND status IN ('queued','running','cancelling') AND cancel_requested_at IS NULL`
            *(narrowed by o22.12.1: `queued`/`running` only; a `cancelling` click is the manual
            sweep retry)*.
            0 rows means the row moved on or a cancel is already pending; re-read and report.
         2. `try_acquire` the guard. **Free:** run the delivery (item 4) now, in `spawn_blocking`
            holding the guard, like the other remote commands.
         3. **Busy** (a poller step, a fetch): return **"cancel pending"**; the poller delivers at
            the job's next status step.
         - The command returns once delivery has classified (item 4.5). An evidence fetch the
           verdict needs (item 6) runs in the poller's next step, not in the click.
       - **Any other job** (local, draft, terminal) takes o21's guarded path, unchanged.
       - **o15.1's race stays closed.** A draft has no coordinates, so the `UPDATE` matches nothing
         and the guarded local path decides, as in o21.3.
         - If the remote persist lands **before** the pre-read, the `UPDATE` matches and the job is
           cancelled on its server; that is the job the user cancelled.
         - If it lands **between** the pre-read (a draft) and the guarded read, the guarded read
           finds a remote-live row. The command then **goes once to the record path** (step 1)
           instead of refusing with stale text.
       - **Undo cancel** (Anton) is one atomic `UPDATE … SET cancel_requested_at = NULL WHERE id = ?
         AND cancel_requested_at IS NOT NULL AND cancel_sent_at IS NULL`, **with no guard**, so it
         is never refused for a busy poller.
         - It is offered only while `cancel_sent_at` is NULL. Once a delivery has marked the send,
           the button is gone, with the text "the cancel may already be on the server".
         - While the server is unreachable delivery never reaches `cancel.sh` (item 4.5), so Undo
           stays available exactly when a change of mind is likely.
         - **Why this is sound:** delivery marks the send under the DB lock **before** spawning
           `cancel.sh`, and re-reads `cancel_requested_at` in that same locked step. An Undo that
           lands first wins and nothing is sent. An Undo that comes after the mark is refused.
           A lost reply after a real `cancel.sh` can no longer be "undone" locally while
           `.cancelled` sits on the server (round 1 H1).
    4. **Delivery: one function, called by the command and by the poller, always holding the
       guard.**
       - **Order.** The poller reads `cancel_requested_at` in the step's own locked read, under the
         guard. While it is set, the poller runs delivery **instead of** the normal status step.
         Delivery comes **before** the `FetchStopped` short-circuit, so delivery runs first on
         reconnect (Decision i).
       - **Steps:**
         1. Re-read the row under the lock. If it is no longer remote-live with
            `cancel_requested_at` set, stop.
         2. **Ready the server**: prepare → install if needed → prepare, as o14.1 does for submit
            and withdraw. The uploaded `cancel.sh`/`collect.sh` are sha-named, so an app upgrade
            needs them reinstalled. A not-installed or refused prepare is reported as itself,
            never as "unreachable".
         3. **`queued` → label call.**
            - "Not on the server" or "submit interrupted" → o2's withdraw tail: `mkdir -p`, then
              step 5.
            - Otherwise go on.
         4. **One collect + `classify` before any cancel** (Anton).
            - **Already ended without `.cancelled`** (row 5 `Completed`, row 6 `Failed{…}`): clear
              **both** columns (a marked but unsent cancel may precede this, item 4.5), keep the
              result, take the normal fetch path. Tell the user
              "the job finished before the cancel reached the server".
            - **Every other outcome** — `Queued`, `Running`, `Lost`, `ReEnqueue`, `Cancelling`,
              `Indeterminate` — goes on *(narrowed by o22.11.4: an outcome showing `.cancelled` on
              the server — rows 2, 3, 4, 1+`cancelled` — is delivered, nothing re-sent)*. `Indeterminate` implies no `.exit_code` (rows 5–6 precede
              row 10), and `cancel.sh` publishes `.cancelled` first and skips tsp when it cannot
              read the queue, so it is safe there (round 1 M1).
            - **Row 1 `Failed{CorruptStarted}`** goes on too (step 5's verdict) *(with `cancelled`:
              delivered, o22.11.4)*.
         5. **Mark, then send.** In one locked step: re-check `cancel_requested_at IS NOT NULL`
            (an Undo may have won), set `cancel_sent_at = now`, and release the lock. Then run
            `cancel.sh cancel`.
            - **rc 0:** the server holds `.cancelled`; the cancel is **delivered**. One collect +
              `classify` decides, never a hard-coded `Cancelled` (Decision c):
              - **row 4 `Cancelled`** → item 6;
              - **row 3 `Cancelling`** → status `cancelling` (item 5);
              - **row 2 `Completed{late_cancel}`** → the normal fetching path, so a clean result is
                kept;
              - **row 1 `Failed{CorruptStarted}`** → terminal `failed`, as l row 1 intends ("without
                `sid` the job cannot be swept; the user must see it"). The rule is keyed on the
                **snapshot**, not on the path that delivered: row 1 gains `cancelled: bool`
                (`CorruptStarted { cancelled }`), and **any** status step that sees row 1 with
                `.cancelled` runs item 6's evidence fetch and writes terminal `failed`. A click's
                delivery (which returns after classifying, item 3) is therefore finished by the
                poller's next ordinary step. The reason says processes of the job may survive on
                the server. That is consistent with rule #8:
                - a surviving wrapper keeps a `running` row on its slot's one-slot daemon, which
                  queues any new job behind it;
                - pinned orphans are seen by o9's account-wide scan, which refuses a submit whose
                  mask overlaps them;
                - once the row is terminal, the profile becomes editable while survivors may run,
                  and o9's scan still blocks overlapping cores.
              - `Indeterminate` → shown; later status steps decide, since `.cancelled` is now on
                the server.
              - **Columns:** a terminal write NULLs both (item 2). A non-terminal verdict NULLs
                `cancel_requested_at` and `cancel_sent_at` in the same locked write that records it.
            - **A transport failure, a timeout or rc 2/3** (a usage error; or fail-closed — an
              unreadable or not-a-directory job dir): **not delivered**. Both columns stay set.
              The record shows the script's stderr or the transport error. The next step tries
              again (re-sending is safe, item 4.6).
              - **Transport failures** retry on every step, like any check while the host is away.
              - **rc 2/3** (the server answered, the script failed) is bounded: after **3**
                consecutive non-zero exits *(widened by o22.11.3: every answered failure of a
                delivery)*, automatic re-sends stop with a notice, and Cancel *(Retry cancel, o22.14.1)* is
                the manual retry. The counter lives in `PollerMemory`, per launch like the strikes. Undo is no longer offered: the send is marked, and a
              lost reply looks exactly like a transport failure.
         6. **Re-sending must be safe.** `cancel.sh cancel` must be **idempotent** on a dir that
            already holds `.cancelled`. Its only new effect may be `.cancelled`'s mtime, which no
            rule reads. **Part A pins this with script tests (the Lab harness):**
            - a second run gives rc 0, `.cancelled` present, `.tmp` absent, and no signal outside
              the job session;
            - the verdict is unchanged (row 4 stays row 4, row 2 stays row 2);
            - two concurrent runs behave the same;
            - a missing job dir gives rc 3.

            The B4-style live run confirms it on uni.
       - **`StatusStep` and the record** *(the variant list is replaced by o22.12.5)*. Delivery returns the existing variants where they fit:
         `CheckFailed` (transport, before or after the send), `Labelled`, `Shown`, `Cancelled`,
         `Finalised`, `FetchFailed`. It adds two:
         - `CancelNotSent(why)` (rc 2/3) → `check_error` in the record;
         - `CancelStopped` (the rc bound reached) → a "cancel re-sends stopped" flag in the record,
           like the fetch bound.

         o19.3's exhaustive `match` maps both.
       - **Accepted residual.** A job that fails between step 4's classify and step 5's
         `cancel.sh` ends `cancelled` (row 4), not `failed`, with its evidence fetched. The window
         is one ssh round-trip, and its files are kept either way.
    5. **`Cancelling` joins `JobStatus`**: transient, non-terminal, only ever on a remote job
       (Decision d; the CHECK of item 2).
       - `JobStatus::from_db` gets the explicit arm. It has a wildcard, so the compiler does not
         force this: a missing arm breaks every read of such a row.
       - It joins every remote-live predicate, at each site:
         - `poller/plan.rs` (`candidates`);
         - `poller.rs` (`is_live`, `live_row`, `set_message`'s SQL, `mark_cancelled_conn`'s
           `from` list);
         - `ssh_backend.rs` (`refuse_if_remote_live`);
         - `commands/server_profiles.rs` (`live_remote_jobs`, `refuse_while_live`);
         - `commands/jobs.rs` (`delete_job_conn`);
         - and in TypeScript, `types.ts`, `jobs/remote.ts`, `JobsScreen.tsx`,
           `JobDetailScreen.tsx`, `App.tsx` and `ConnectivityPanel.tsx`: the status union, the
           live/terminal splits, filters and badges.
       - The local paths (`try_start_next`, `reconcile_on_startup`) select explicit statuses with
         `remote_host IS NULL` and never see it.
       - **The sweep bound is l row 3's, kept** (round 1 M3). Each status step of a `cancelling`
         job re-runs `cancel.sh cancel` *(readies the server first, o22.13.3)*, then collects and classifies.
         - **Progress** = the job session shrinks. `Outcome::Cancelling` gains the session size
           (`Cancelling { session: usize }`) for this purpose.
         - After **3 sweeps without progress**, automatic sweeps stop. The job stays `cancelling`
           with a notice ("processes of the job still run after 3 sweeps") and a manual retry:
           Cancel on a `cancelling` job runs one delivery and restarts the count *(replaced by
           o22.12.1: the click records no request, restarts the sweep count, and the next step
           sweeps)*.
         - The counter and the last session size *(the smallest, o22.13.4)* live in `PollerMemory` (per launch, like the
           strikes).
         - Once automatic sweeps have stopped, status steps still **collect and classify** (without
           `cancel.sh`), so a process that finally exits is noticed and the job ends `cancelled`.
    6. **o17 decided: a cancelled job that ran is fetched as evidence** (Anton).
       - **When:** a classifier `Cancelled` (row 4) whose snapshot has `.started`, whether the
         verdict came from a delivery or from an ordinary status step. Row 1 with `.cancelled`
         (`CorruptStarted { cancelled: true }`, item 4.5) takes the same evidence path and ends
         `failed`. `Outcome::Cancelled` gains `started: bool` so the decision is
         made from the outcome.
       - **What:**
         - The step sets the fetching flag, which stops the log poll as for any fetch (o16.6).
         - It downloads with the shared filter, then runs the LIST check (o6).
         - The live view is drained from the local copy.
         - `detect_completion` decides nothing, and no results are parsed or written; the files are
           for the log and file views. o18's finality argument rests on `.exit_code`, which a
           cancelled job may lack. Here the guarantee is weaker and stated as such: the copy
           equals the server's listing at the moment of the LIST check. A process the sweep could
           not kill (row 1) may still write afterwards.
       - **Status:** terminal `cancelled` (or row 1's `failed`) is written only **after** the LIST
         check passes. A failed evidence fetch counts a strike. **The step that takes the
         `MAX_FETCH_STRIKES`-th strike writes the terminal status itself**, with "evidence not
         downloaded: <why>; it stays on the server". It never reaches `FetchStopped`, so a job is
         never left non-terminal waiting for a manual retry that item 8 may disable.
       - **Without `.started`** (nothing ran), row 4 downloads nothing and is written `cancelled` at
         once.
    7. **One Cancel for a remote job; Withdraw goes** (Anton).
       - A remote job in `queued`, `running` or `cancelling` shows one **Cancel** *(for a pending or `cancelling` row: Undo / Retry cancel, o22.14.1–2)*. It sits behind
         o20.3's plugin-dialog `confirm` and its re-check of the current actions.
       - The `withdraw_remote_job` command and its button are removed. Withdraw lives on as
         delivery's not-on-the-server branch (item 4.3). o19's record removal and its source pin
         move to `cancel_job`'s remote arm *(withdrawn by o22.11.1: a cancel never removes the
         record)*.
       - A pending cancel shows a **"cancel pending"** badge with the request time, and **Undo
         cancel** while the send is not marked (item 3). The row's status does not change until
         the server decides (Decision i).
       - User-facing texts change: `refuse_if_remote_live` (no "arrives in unit 5.4 … can be
         withdrawn") and `refuse_while_live` ("cancel it first").
       - Local cancel is unchanged and has no dialog.
    8. **Retry while the server is unreachable is disabled, with the reason** (Anton).
       - **Record field.** The remote record (o19) gains `last_contact: Ok | Failed(why)`. Every
         ssh/rsync call the poller or a command makes for the job writes it from its **transport**
         result: label, collect, prepare, install, mkjob, cancel, fetch, LIST, and the upload and
         submit calls of `retry_remote_submit` *(and of the first Create & Run attempt and the pending
         re-check, o23.9)*. Every one of them holds the job's guard (o19.4).
         `poll_log` is **not** a writer: it holds no guard (o16.5), and o19.4 stays whole. "The
         server answered" is `Ok`, even when the answer is a refusal or an `Indeterminate`. A
         connect failure, timeout or ssh exit 255 is `Failed`.
         - `check_error` keeps its o19 meaning.
         - A job with no record yet reads as unknown, and Retry is offered.
         - `retry_remote_submit` **no longer removes the record at all** *(amends o19.3's "removal
           runs first" for retry)*. Its outcome writes `last_contact`, and its other fields as
           o19's mapping says. So a retry that failed to connect leaves Retry disabled.
       - **Offer rule.** `retry_remote_submit` and `retry_remote_fetch` are offered only while
         `last_contact` is not `Failed`. Otherwise the button is disabled with "server unreachable
         — retry when it answers".
       - **The Rust commands gain one predicate:** both refuse while `cancel_requested_at` is set
         ("undo the cancel first"). The check is made in the command's locked read, since the
         guard alone does not express it. Otherwise they still refuse a busy job (o15).
       - Cancel stays enabled while unreachable: it is the action that is useful then *(for a pending row the actions are o22.14.1's table: Undo, or Retry cancel once stopped)*.
    9. **Seams and negative controls** (each control must turn its test red).
       - **Seams, `AppHandle`-free:**
         - the cancel core (`in_flight`, `db`, `runner`, `sink`, `id`, the local dispatch);
         - `deliver_cancel(&Poller-like ctx, &InFlightGuard)`;
         - the undo core (`db`, `id`).
       - **Controls:**
         - with the guard held, recording still records and returns "cancel pending", not
           `Conflict`;
         - an `UPDATE` without the remote predicate makes a draft's cancel record an intent;
         - delivery that skips the pre-cancel classify turns a **row-6** job (failed, no
           `.cancelled`) `cancelled` instead of keeping `failed`;
         - delivery that marks the send **after** spawning `cancel.sh`, plus a lost reply, lets
           Undo succeed while `.cancelled` is on the server; Undo after the mark must be refused;
         - clearing `cancel_requested_at` before rc 0 loses the cancel after a transport failure;
         - rc 3 treated as delivered;
         - delivery without the ready step fails on a not-installed `cancel.sh`;
         - `Indeterminate` that never sends;
         - a terminal write that keeps either column fails the CHECK (each site of item 2);
         - `from_db` without the `cancelling` arm;
         - each live predicate of item 5 without `cancelling`;
         - a 4th automatic sweep without progress;
         - evidence written `cancelled` before the LIST check;
         - the third evidence strike that does not write the terminal status;
         - a row 4 without `.started` that downloads;
         - Retry offered while `last_contact` is `Failed` (frontend pure logic), and Retry accepted
           while a cancel is pending;
         - `cancel.sh` run twice on one dir changes its verdict;
         - a marked but unsent cancel on a job that then completes must reach `completed` (both
           columns cleared, M1 of round 2);
         - a click's delivery that leaves row 1 + `.cancelled` must end `failed` at the next
           ordinary step (keying on the path instead of the snapshot turns it red);
         - a 4th automatic re-send after three rc 3;
         - a `poll_log` that writes `last_contact`.
    10. **Propagation** (all marked where they stand):
        - Decision i (the mechanics); l row 1 and row 3 (realised here) and row 10 (5.4b);
        - the "v21" of l, m2, o1, o3.5 and o4;
        - m2's and o3.2's "withdraw";
        - o2 (Withdraw → Cancel), o3.4, o14.1, o14.5, o15.1 (the remote arm), o17 (closed);
        - o19.3 (`withdraw_remote_job`; retry no longer removes the record), o19.7 and o19.9, o20.3
          (the confirm moves to Cancel);
        - o4's "shown … handled in unit 5.4" list and o17.1's "`Cancelling` stays shown";
        - o21 (superseded);
        - Consequences "Job state machine" (`Cancelling`); Open questions (o17 closed);
        - ROADMAP 5.4 (split).

        Moving with 5.4a's code: `modules/remote-jobs.md` (its v21 text),
        `modules/execution-backends.md`, `modules/frontend.md`, and the doc comment at
        `ssh_backend.rs` that names v21.
    11. **Clarifications from Part A2a** (2026-10-17; found by the A2a implementer, settled by the
        orchestrator from Decision c and l row 3's bound philosophy; no new fork).
        1. **The record is never removed by a cancel.** o22.7's "o19's record removal moves to
           `cancel_job`'s remote arm" is withdrawn. A removal would erase both the verdict and
           `last_contact` (o22.8). Instead, the cancel core applies its delivery's `StatusStep` to the
           record under the guard, like any step (o19.4).
        2. **rc 0 clears both columns for every verdict** (item 4.5's "a non-terminal verdict NULLs
           both"). Rows 4, 1+`.cancelled` and 2 are finished by the next ordinary status step, which
           re-derives them from the server (item 4.5, row 1 keyed on the snapshot).
        3. **The rc bound counts every answered failure of a delivery**, not only `cancel.sh`'s.
           Before the mark, that includes ready (not installed, refused) and `mkjob`; after it,
           `cancel.sh` rc ≠ 0, a not-installed trampoline and a broken reply. A transport failure
           (no answer) is never counted. A click on an already-pending cancel is the manual retry:
           it restarts the count and delivers if the guard is free.
        4. **A stopped delivery still classifies** (Decision c: the server is the truth). With
           `CancelStopped` reached, each status step still runs delivery's steps 1–4: re-read,
           ready, label, pre-classify. It sends nothing.
           - If the pre-classify (at any time, stopped or not) shows that `.cancelled` is already on
             the server — row 2, row 3, row 4 or row 1 with `cancelled` — the cancel **is
             delivered**. Both columns are cleared in the step's locked write, and the verdict is
             handled as after an rc 0. Nothing is re-sent unless the verdict is row 3, whose
             re-sweep is item 5's.
           - An ended job (rows 5/6) is still caught as ended-first.
        5. **`last_contact` and rsync exit codes.** ssh exit 255 and rsync exit 255 (measured:
           rsync 3.2.7 exits 255 when ssh cannot connect — `wiki/orca/remote-sync-probe.md`) are
           `Failed`. rsync exit 12 writes **no** contact: a dropped transfer gives 12 (probe 5.3a),
           but its other causes are unmeasured, so it is left undetermined rather than guessed
           (rule #10).
        6. **Propagation:** item 7's record-removal sentence (marked); B's source pin keeps the
           record.
    12. **Clarifications from the A2a review** (2026-10-17; CODE + DESIGN verifier; D1 decided by
        Anton, the rest settled by the orchestrator from the verifier's fixes).
        1. **A click on a `cancelling` job records no request** (Anton, D1). The cancel already
           sits on the server, so the click is item 5's **manual sweep retry**:
           - it restarts the sweep counter (A2b's, in `PollerMemory`) and answers "the cancel is
             already on the server; sweeping again";
           - Undo is never offered;
           - the next status step sweeps.

           The record `UPDATE` admits `queued` and `running` only (item 3.1 narrowed). The CHECK
           stays as it is. **Every write of `cancelling` NULLs both columns in the same statement**,
           like the terminal writes of item 2: delivery's write does so today, and A2b's
           ordinary-step write of row 3 must as well. So a `cancelling` row never holds a request.
           As a belt, Undo also requires `status IN ('queued','running')`.
           - **Accepted residual (Anton):** after a delivery on a `queued`/`running` row, the next
             ordinary step finishes the verdict. Until then a second click records a fresh request
             and offers an Undo that cannot stop the cancel already on the server. How long that
             lasts depends on the server:
             - **while it answers:** up to one status period (≤ 15 s). With the guard free, the
               click's own delivery pre-classifies `.cancelled` and clears the request at once.
             - **while it does not answer:** for as long as it does not.

             The next step that reaches the server clears the request (pre-classify: `.cancelled`
             present → delivered). The rejected alternative was a third
             column, a persisted "delivered" marker (v22).
        2. **`CancelStopped` carries what was seen** (D3): `CancelStopped { seen: Option<Seen>,
           unready: Option<String> }`, where `Seen` is the pre-classify's `Outcome` or, on the
           not-on-server path, the `Label`, and `unready` is the prepare's reason when nothing could
           be seen.
           - The record maps it like `Shown` / `Labelled`, plus the "re-sends stopped" flag.
           - So a stopped job's view keeps showing the server's current verdict (`Lost`,
             `ReEnqueue`, `Indeterminate`), and 5.4b's `Indeterminate` counter is fed.
           - `seen` is `None` only when a stopped delivery's prepare-only ready was **answered** with
             a failure (12.3; a ready with no answer is `CheckFailed`) and nothing could be
             classified; then `unready` holds the reason and the record keeps `known`, with
             `check_error` set *(wording corrected by o22.13.6)*.
        3. **While stopped, ready is prepare-only** (D4): no `install` (a server write), so nothing
           is written on every period. A stopped delivery whose prepare is **answered** with a failure
           cannot classify; the record says so (`CancelStopped { seen: None, unready: Some(reason) }`).
           A prepare that gets **no answer** is `CheckFailed`, as everywhere else.
        4. **A recovered server still needs a click** (D5): a successful ready does not reset the
           bound. A transient answered failure (e.g. an install on a full quota) stops automatic
           delivery after 3 steps (~45 s); after recovery the user's Cancel *(Retry cancel, o22.14.1)* restarts it.
           Accepted: bounded, and visible.
        5. **`StatusStep` variants, as built** (supersedes item 4's list): `EndedBeforeCancel(Outcome)`
           (A2b takes the normal fetch path *(at the next ordinary step, o22.13.2)*), `CancelDelivered(Outcome)` (the record reads it like an
           ordinary step), `CancelNotSent(String)`, and `CancelStopped { seen, unready }`. `CancelResult` (the cancel
           core's answer) gains `AlreadyOnServer` for 12.1. Plus the
           existing `CheckFailed` (transport) and `RowChanged`.
        6. **A2b keeps the pending-cancel predicate in the read that acts.** `retry_fetch`'s check
           takes its own lock today. Once delivery replaces the normal step while a request is set,
           the run-status read must carry the predicate, so a cancel recorded between the two reads
           cannot let one fetch run.
        7. **Propagation:** item 3.1's status set; item 4.4's "`Cancelling` / row 1 go on" (narrowed
           by 11.4: `.cancelled` on the server = delivered); item 4.5's "3 consecutive non-zero exits"
           and item 4's variant list (widened by 11.3; replaced by 12.5); item 5's "Cancel on a
           `cancelling` job runs one delivery" (replaced by 12.1); all marked. `poller/plan.rs`'s
           counter docs move with A2a's code.
    13. **Clarifications for Part A2b** (2026-10-18; found by the A2b archaeology, settled by the
        orchestrator from l row 3's bound, o22.11.2 and o22.4; 13.2's notice and 13.3's ready decided
        by Anton). DESIGN round 1: PASS WITH FINDINGS (4 MED + 5 LOW), applied; round 2: PASS WITH
        FINDINGS (6 LOW), applied.
        1. **One read decides.** `run_status`'s first locked read (`live_remote`) also returns
           `cancel_requested_at`. While it is set, the step runs the delivery body **instead of**
           everything after that read, before the `FetchStopped` short-circuit, inside the same
           `record_step` — one record apply per step. `retry_fetch` keeps its pre-check (the "undo
           the cancel first" refusal, before `clear_strikes`); a cancel recorded after it is caught
           by the step's own read and delivered, so no fetch runs (12.6).
        2. **Delivery never downloads; the next ordinary step finishes.** `EndedBeforeCancel` and
           `CancelDelivered(_)` are the step's result. Both columns are already NULL, so the next
           step is an ordinary one: it re-collects, re-classifies and takes rows 5/6's fetch, row 4's
           or row 1's evidence path (item 6), row 2's fetch, or row 3's sweep (11.2, keyed on the
           snapshot). The cost is at most one status period.
           - **The ended-first notice survives the hand-over** (Anton, option a; item 4.4's "tell the
             user"). Delivery's ended-first write also sets `JobMemory.ended_before_cancel` (both
             paths: the click's and the poller's). The job's next `finalise` adds "the job finished
             before the cancel reached the server" to the message it writes (the whole message for
             `completed`, appended after `detect_completion`'s for `failed`), and keeps it when a
             results-parse failure then rewrites the message (`set_job_parse_error_conn`).
             **Accepted residual:** the flag is per launch and lives until the job's `finalise` —
             possibly many periods (failed fetches, `FetchStopped` waiting for a retry, a server that
             does not answer) — so a restart before that `finalise` loses the note (the result is
             kept either way).
        3. **The sweep of a `cancelling` job** (item 5). While the bound is not reached, the step
           **readies the server as delivery does** (prepare → install if needed → prepare; Anton,
           option a — so after an app upgrade, whose sha-named scripts read "not installed", a
           sweep reinstalls them, `collect.sh` included), runs `cancel.sh cancel`, then collects and
           classifies. Once the bound is reached, the step collects and classifies only; the click
           of 12.1 restarts the count, so the next step sweeps and readies again.
           - **Counting is one rule** (round 1 MED-1): a sweep step in which the server **answered
             any call** (ready, `cancel.sh`, collect) adds 1 to `sweeps_without_progress`, unless its
             classify shows progress (13.4). A step whose calls got **no answer at all** is
             `CheckFailed` and counts nothing. So a sweep that may have written to the server is
             always counted, whether the failure was the script's, the collect's or the classify's.
           - An answered failure is recorded as the step's `check_error`; the step still collects and
             classifies when it can. An answered **ready** failure sends nothing (no `cancel.sh`) and
             goes straight to collect + classify; the step counts +1.
           - **A stopped step** (bound reached) makes no ready, install or `cancel.sh` call: it is an
             ordinary collect + classify whose result is `Shown(outcome)` (a collect failure is
             `CheckFailed`, as everywhere), the record's `sweeps.stopped` staying set from `Bounds`.
             Its classify changes neither `min_session` nor the count, so a shrink seen while stopped
             does not resume sweeps; a terminal outcome (row 4 …) still ends the job (13.5).
           - `cancel_failures` stays the delivery's counter (11.3); a sweep never touches it.
           - **The step's result** (round 1 MED-3) is a new `StatusStep::Swept { outcome:
             Option<Outcome>, error: Option<String> }`: `outcome` is the classify's `Cancelling` (or
             `None` when nothing could be classified), `error` the answered failure. `next` maps it
             explicitly (known ← outcome when present, `check_error` ← error). The record's `Bounds`
             gain the sweep counter (`sweeps { count, stopped }`), read from `PollerMemory` like the
             fetch and cancel bounds; TS mirrors both (types only). A sweep whose classify shows a
             **non-`Cancelling`** outcome (row 4, row 1 + `.cancelled`, row 2 …) is dispatched like
             an ordinary step's outcome in the same step (13.5), and that path's result is the step's.
        4. **Progress has a baseline.** `JobMemory` gains `min_session: Option<usize>`, the
           **smallest** session size seen for the job (named for what it holds; a "last size" would
           let an oscillating session sweep forever). Every write of `cancelling` (delivery's and the
           ordinary step's) sets it from that outcome. A sweep whose classify gives
           `Cancelling { session }`:
           - `min_session` is `None` (e.g. after a restart) → set it, count nothing;
           - `session < min_session` → progress: set it, count restarts at 0;
           - otherwise → counted (13.3), `min_session` unchanged.

           Because the baseline only falls, a session that grows and shrinks back is not progress.
           The sweeps are bounded: from a first baseline `b` the baseline can fall at most `b` times,
           and each fall allows at most 3 further sweeps, so at most `3·(b + 1)` sweeps (plus the one
           that sets the baseline after a restart); with no real shrinking, 3. The click's
           `restart_sweeps` (12.1) zeroes the count and keeps the baseline. At the 3rd sweep without
           progress the record's `sweeps.stopped` is set, with the text "processes of the job still
           run after 3 sweeps".
           - **Atomic updates** (round 1 LOW-5): the count's increment, its reset and the baseline's
             minimum are each **one** `PollerMemory` operation under its lock (as `cancel_failed`
             is), never "value read before the ssh calls + 1", so a `restart_sweeps` click during a
             sweep is not overwritten.
        5. **The ordinary-step outcomes, as A2b builds them:**
           - **row 3** `Cancelling { session }` on a `queued`/`running` row → one write: status
             `cancelling`, the message, **both columns NULL** (12.1), guarded on the row still being
             live; plus the baseline (13.4). The CHECK does not catch a forgotten NULL here (it admits
             a request on `cancelling`), so a test pins it (13.7);
           - **row 4** `Cancelled { started: false }` → `cancelled` at once, no download (unchanged);
           - **row 4** `Cancelled { started: true }` and **row 1** `CorruptStarted { cancelled: true }`
             → item 6's evidence fetch: the fetching flag, `fetch_remote` (download + LIST), then the
             terminal write, then the live view drained from the local copy (the same order as
             `fetch_and_finalise`). The write is `cancelled` through `write_cancelled`, or for row 1
             `failed` with "processes of the job may survive on the server" through `finalise` (its
             live-row re-check). No `detect_completion`, no parse — a copy holding `.exit_code` 0
             still ends `cancelled` (rule #6: the evidence path never claims completion). The step's
             result is `Cancelled` or `Finalised`.
           - **A failed evidence fetch** counts a strike with its own text; the step's result is
             `FetchFailed`. The step that takes the `MAX_FETCH_STRIKES`-th strike writes the terminal
             status itself, with "evidence not downloaded: <why>; it stays on the server", and
             forgets the job — also when that write finds the row changed — so `FetchStopped` is never
             reached for an evidence job.
        6. **Propagation** (marked where they stand): 12.2's "`seen` is `None`" wording (corrected);
           item 5's "the last session size" (now the smallest, 13.4); 12.5's "(A2b takes the normal
           fetch path)" (the next step, 13.2). With A2b's code: `poller.rs`'s stale `shown_message`
           comment on `Cancelled` and its `Cancelling` text ("handled in unit 5.4"), its module doc's
           "row 4 … with no download", the "caller takes the normal fetch path" doc on the
           ended-first variant; `poller/cancel.rs`'s "the caller fetches" docs;
           `modules/remote-jobs.md`.
        7. **Negative controls for 13.x** (each must turn its test red):
           - delivery placed after the `FetchStopped` check → a pending cancel on a job with the
             fetching flag and strikes at the maximum sends no `cancel.sh`;
           - the pending predicate dropped from the read that acts → a cancel recorded after
             `retry_fetch`'s pre-check lets an rsync run; a second, separate read of it in
             `run_status` is caught by a source pin, since no seam lands a click between two reads
             inside one step *(wording corrected by 13.8.1)*;
           - a delivery step that downloads → an rsync call is counted;
           - a poller-delivered row 5 that loses `ended_before_cancel` → `completed` without the note;
           - a sweep with no ready step → a not-installed `cancel.sh` is never reinstalled;
           - transport-only failures counted → the 4th sweep does not run after three; answered
             failures (of `cancel.sh`, or of the collect after an rc-0 sweep) not counted → a 4th
             sweep runs;
           - a baseline tracking the last size → an oscillating session (5, 6, 5, 6 …) never stops;
             after `restart_sweeps`, a session equal to the baseline counted as progress;
           - a non-atomic increment → a `restart_sweeps` between the sweep's read and its increment
             leaves the count above 1;
           - the row-3 write without the NULLs → a request recorded between the step's read and that
             write survives on the `cancelling` row;
           - the evidence path through `detect_completion` → a row 4 with `.exit_code` 0 and no
             `ORCA TERMINATED NORMALLY` ends `failed`, not `cancelled`;
           - the terminal write before the LIST check; a row 4 without `.started` that downloads;
           - the `MAX_FETCH_STRIKES`-th evidence strike that does not write the terminal status, or
             that leaves memory at the maximum with the fetching flag after a changed row;
           - a permanently failing install → the 4th sweep step makes an install call;
           - the ready step moved before the "stopped" check → a stopped, collect-only step makes a
             prepare or install call;
           - a results-parse failure after an ended-first `finalise` → the note is lost.

        8. **Clarifications from the A2b implementation** (2026-10-18; found by the A2b implementer,
           settled by the orchestrator; no new fork). Reviewed with A2b's CODE verification.
           1. **The 13.7 control for 13.1** is two: a behavioural test (the predicate dropped from the
              read that acts → an rsync runs) and a source pin (no second lock or pending read in
              `run_status`). A separate read *before* the deciding one stays green behaviourally,
              because no seam lands a click between two reads of one step; only the pin guards it.
           2. **The stopped text lives in the row's `error_message`**, written by the sweep that
              reaches the bound when it classifies `Cancelling`, and by every stopped step that
              classifies `Cancelling`. If the 3rd count comes from a sweep that classified nothing,
              the text appears one step later; the record's `sweeps.stopped` shows the stop at once.
           3. **A non-`Cancelling` verdict after an answered sweep still counts +1** (13.3's one rule).
              So a `cancelling` row whose verdict is row 2 with a failing fetch re-runs the idempotent
              `cancel.sh` (item 4.6) at most until the bound stops it. Accepted: bounded, and harmless.
           4. **`FetchStopped` precedes the sweep** in the run order (it follows only the pending
              delivery, 13.1). It can reach a `cancelling` row only through a row-2 fetch that failed
              `MAX_FETCH_STRIKES` times; that row is then shown as fetch-stopped and is not swept,
              which is acceptable: `.cancelled` is on the server and the job has ended.
           5. **A drain error after an evidence `Cancelled`** is logged, not carried: `StatusStep::
              Cancelled` has no field, and the copy on disk is complete (the LIST check passed). A
              field would change the TS wire shape for no user-visible gain. Accepted.
    14. **Part B: the commands and the view** (2026-10-18; forks raised by the orchestrator from the
        Part B archaeology; 14.1–14.4's choices decided by Anton, the rest settled by the
        orchestrator). DESIGN round 1: FAIL (H1 + 5 MED + 6 LOW), applied; round 2: PASS WITH FINDINGS (3 MED + 8 LOW),
        applied.
        1. **"cancel pending" in the list and the detail** (Anton). A remote job with
           `cancel_requested_at` set shows a **"cancel pending since <time>"** badge in the Jobs table
           and in the detail's remote panel; once `cancel_sent_at` is set it reads "cancel pending —
           the cancel may already be on the server" (item 3). **The action set of a pending row**
           (round 1 H1; 11.3: a click on a pending cancel is the manual delivery retry):

           | `cancel_sent_at` | `cancel_sends.stopped` | offered |
           |---|---|---|
           | NULL | no | **Undo cancel** |
           | NULL | yes | **Undo cancel** + **Retry cancel** |
           | set | no | nothing (delivery re-sends by itself on every step) |
           | set | yes | **Retry cancel** |

           Undo and Retry cancel replace the Cancel button in the row and in the panel. Retry cancel
           calls `cancel_job` (the already-pending click: the failure count restarts, delivery runs if
           the guard is free) with no confirm, like 14.2. *(Amends o22.7's "shows one Cancel" for a
           pending row.)*
        2. **On a `cancelling` job the button is "Retry cancel", with no confirm** (Anton). It calls
           the same `cancel_job` (12.1: no request, the sweep count restarts); the answer
           `AlreadyOnServer` shows the notice "the cancel is already on the server; sweeping again".
           No Undo (12.1). The confirm of item 7 / o20.3 stays on the first Cancel of a `queued` or
           `running` remote job, with o20.3's re-check of the current actions after the dialog:
           title "Cancel job", text "Cancel "<name>" on <host>? The server stops it; files already
           written stay on the server and are downloaded for viewing. You can undo until the cancel is
           sent." Local Cancel is unchanged and has no dialog. *(Amends o22.7's confirm for
           `cancelling` and o22.12.4's "the user's Cancel restarts it": Retry cancel.)*
        3. **Cancel problems are separate badges; an error says whether the server answered**
           (Anton; round 1 M3).
           - The record's `check_error` becomes `{ text, answered: bool }`, set **at each site that
             writes it** (`next` / `after_retry` in `remote_state.rs`):
             - `Shown(Indeterminate)`, `CancelNotSent`, `CancelStopped` (its `Indeterminate` and its
               `seen: None` with `unready`), `CancelDelivered(Indeterminate)` → `answered: true`;
             - `after_retry`'s `Failed` → `answered: false`;
             - **`CheckFailed` → from the step's own contact** (the tracker's `last()` that
               `record_step` already passes to `apply_with_contact`; the failing call is the step's
               last call), not from the record's `last_contact` — `CheckFailed` also carries answered
               failures (a broken reply, "collect exited N after a complete snapshot", a second
               retake, a label parse error) (round 2 MED-1);
             - **`Swept`**: its `error` carries the flag of the **last failing call** (a joined
               "earlier; then why" text takes the later call's flag).

             The view prefixes "Server unreachable: …" when `answered` is false and "Server answered:
             …" when true. The old "Server unreachable / not decided" goes. **Wire shape** (round 2
             LOW-2): TS `check_error: string | null` becomes `{ text: string; answered: boolean } |
             null`; the serde pin in `remote_state.rs` and the TS readers in `remote.ts` change with
             it.
           - `cancel_sends.stopped` **while a cancel is pending** → a warn badge "cancel re-sends
             stopped — Retry cancel to send again". `undo_cancel`'s `Undone` also clears the
             failure count (round 1 L3).
           - **The record's bounds are refreshed by the commands that change them** (round 2 MED-3):
             after `cancel_job` clears `cancel_failures` (Retry cancel, a new Cancel) or restarts the
             sweeps, and after `undo_cancel`'s `Undone`, the command applies a **bounds-only refresh**
             to the record — `cancel_sends` and `sweeps` re-read from `PollerMemory`, `known`,
             `check_error` and `last_contact` untouched — and emits it like any record change. It
             needs no guard: it reads memory at the moment it writes, so it can never write a bound
             older than memory holds, and any later step re-reads memory too. So "stopped" is not
             shown next to the "cancel pending" notice after a Retry cancel that answered `Pending`.
           - `sweeps.stopped` → a warn badge "sweeps stopped — processes still run; Retry cancel to
             sweep again". The row's own text (13.8.2) is not shown a second time as a red banner.
           - No counters are shown before a bound is reached.
        4. **Retry is hidden while a cancel is pending** (Anton). Retry submit / Retry fetch are not
           offered while `cancel_requested_at` is set; the badge and 14.1's actions explain why.
           "Disabled with a reason" stays only for the unreachable case of item 8 ("server
           unreachable — retry when it answers"). The Rust refusals stay as the belt.
        5. **The seam: `Job` carries both columns; every column write emits** (orchestrator; round 1
           M2).
           - `Job::COLUMNS`, the struct, `from_row` and the TS `Job` gain `cancel_requested_at` /
             `cancel_sent_at` (no migration: v21 has them). Rejected: a `pending_cancel(id)` command
             (N+1 on the list); the in-memory record (invisible after a restart until the first step).
           - **Every write of either column emits `job:status`** for that job, **after the write's
             lock is released, from the same step** (the existing pattern of `record_delivered` and
             `run_guarded`): `record_intent`, `revoke_cancel_core` (`Undone`), `mark_sent`,
             `record_ended_first`, `record_delivered` (both branches), and the writes that already
             emit (terminal, `record_cancelling`). These are every write of the two columns (grep,
             round 2). `status_to_emit` stops being the only trigger for these paths. So that each
             emit is testable without an `AppHandle`, the cancel core's record path and the undo
             core take a `sink` (and the undo core `memory` and the record store, for 14.3's
             refresh) *(amends o22.9's undo-core seam `(db, id)`)*. The list and the detail already reload on `job:status`; the clicking screen also
             reloads when `cancel_job` / `undo_cancel` returns.
        6. **Times** (round 1 M1; rule #10). SQLite's `datetime('now')` is **UTC** — measured
           2026-10-18: `datetime('now')` = `06:18:01` while the laptop read `09:18:01 EEST` (SQLite
           3.45.1); B1 pins it for the app's own SQLite with a test against the system clock. The
           view therefore converts: a pure `formatLaptopUtc(ts)` parses `"YYYY-MM-DD HH:MM:SS"`
           explicitly as UTC (`ts.replace(" ", "T") + "Z"`, never `new Date(ts)` on the bare form,
           whose parse is implementation-defined) and shows local time; an unparsable value is shown
           raw, never "Invalid Date". It replaces `formatTimestamp` **everywhere** (`created_at` in
           the Jobs, Molecules and Reactions tables, which today show raw UTC — 3 h off here) and
           the detail's unformatted `created_at`, `started_at` and `completed_at` (all
           `datetime('now')`; grep found no displayed time that is not SQLite UTC, and no server
           time); `formatTimestamp` is retired. A vitest under a non-UTC `TZ` pins it; the Rust
           test of the app's own SQLite (rusqlite `bundled`, not the system 3.45.1 measured above)
           runs with a non-UTC `TZ` too, so "≠ system UTC" can bite. The measurement is logged as a
           `probe` entry (2026-10-18). `db.rs`'s
           "laptop time" doc says "UTC, laptop clock" (Decision j unaffected).
        7. **Commands.**
           - `cancel_job` becomes async and runs `cancel_job_core` inside `spawn_blocking` +
             `with_poller` — **not** `guarded_blocking`: the core claims the guard itself
             (`try_acquire` remote, `acquire` local), and a pre-claimed guard would turn every remote
             cancel into `Pending` and every local one into `Conflict`. It returns `CancelResult`
             (a local job: `{"result":"dispatched"}`). The shell is a thin, source-pinned wrapper;
             the behaviour is tested on the core. `cancel_job_guarded` and
             `refuse_cancel_if_remote_live` go (superseded by the core).
           - New `undo_cancel(id) -> UndoResult` over `revoke_cancel_core` (no guard).
           - **Every answer has a defined notice** (round 1 M4), from pure `cancelNotice` /
             `undoNotice`: `Delivered{step}` maps by its step — `CancelDelivered`/`Cancelled`/
             `Finalised` → "cancel sent"; `EndedBeforeCancel` → "the job finished before the cancel
             reached the server"; `CancelDelivered(Completed{late_cancel})` → "the job completed
             before the cancel took effect; its result is kept"; **`CheckFailed` by the reloaded row
             and the error's flag** (round 2 MED-2): `cancel_sent_at` set → "no answer after the
             cancel was sent; it may already be on the server; checked again at the next step";
             not set and unanswered → "server unreachable — the cancel stays pending and is sent
             when it answers"; not set and answered → "the server's answer could not be read: <why>;
             the cancel stays pending"; `CancelNotSent` → "the cancel failed on the server: <why>; it
             stays pending" (it may follow a real `cancel.sh` whose reply was broken);
             `CancelStopped` → "cancel re-sends stopped"; `RowChanged`/`NotLive` → "the job changed
             meanwhile"; every other `StatusStep` (`Busy`, `Labelled`, `Shown`, `FetchFailed`,
             `FetchStopped`, `Swept`; delivery returns none of them) → no notice, never "sent"
             (the TS switch stays exhaustive); `Pending` → "cancel pending — sent at the next check";
             `AlreadyOnServer` → 14.2's text; `MovedOn{status}` → "the job is already <status>";
             `Dispatched` → none. `Undone` → "cancel undone"; `SendMarked` → "too late to undo: the
             cancel may already be on the server"; `NothingPending` → "no cancel to undo". "sent" is
             never shown for a step that did not deliver.
           - `withdraw_remote_job` is removed with its registration, its button, its dialog,
             `confirmThenWithdraw`, `SshBackend::withdraw`, `withdraw_remote`, `record_withdraw`,
             `WithdrawReport` (Rust and TS), the `"withdraw"` `RemoteAction`, the fake-runner
             `withdraw_remote` tests and their `withdraw_server` helper (`ssh_backend/tests.rs`), the
             `ssh_backend.rs` module doc's Withdraw section, and `forget_after` / `forget_in_app` if
             nothing else needs them (`poller/tests.rs` uses `forget_after`: retarget or drop).
             `refuse_if_remote_live`'s third caller, `cancel_remote`, stays as the local backend's
             belt (unreachable for a live job once the core routes). The three
             `backend_e2e_tests.rs` withdraw tests are **ported** (round 1 L1: they are the only
             real-script coverage of label → mkjob → `cancel.sh` → collect for a job not on the
             server), driving `cancel_job_core` and then **one ordinary status step** (delivery
             alone ends at `CancelDelivered`, the status unchanged, 13.2) before asserting
             `cancelled`; e2e1's "unit 5.4" assertion inverts (a queued job is now cancellable). o19's removal pin becomes a **behavioural** test: with a record seeded,
             `cancel_job_core` answering `Pending`, `AlreadyOnServer` and `Delivered` leaves it
             present (the step mapping's own `NotLive`/terminal removal is exempt).
           - Texts: `refuse_if_remote_live` (its callers: delete and the local path's belt) says
             "job … is <status> on server <host>: cancel it first (the cancel goes through the
             server)"; `refuse_while_live` says "cancel them first, or wait until they finish";
             `cancelling_message`'s "Cancel sweeps again" says "Retry cancel sweeps again" (and the
             doc comments at `poller.rs` ~227 and `plan.rs` ~42 follow);
             `queued_remote` says "only a queued remote job can be retried"; the poller's "handled in
             unit 5.4" (`Lost`, `ReEnqueue`, the shown `Failed`) says "handled in unit 5.4b".
        8. **`cancelling` is live in the view** (item 5's TS sites). `remoteView`, `backfillsLog`,
           `RemotePanel`, `RemoteJobBadges`, the detail's live/terminal split, the Jobs table's live
           branch (Retry cancel, no Delete) and its status chips, and the status bar's active count
           all treat `cancelling` like `running`. `backfillsLog` keeps its no-duplicate-line rule for
           a `cancelling` job (the poller's candidates already include it); a test pins it. **The
           Cancel click's in-flight state** is labelled "Sending cancel…" (not "Cancelling…", now a
           status) and, for a remote job, **ends when `cancel_job` returns** (round 1 M5), not on a
           terminal `job:status`; a local job keeps today's behaviour.
        9. **Accepted:** an answered sweep error followed by a non-`Cancelling` verdict is not shown
           (13.3's last bullet; the job has moved on).
        10. **Split** (round 1 M5). **B1**: the Rust commands and texts, the emits (14.5), the `Job`
            columns, the record pin, the removals and the e2e port, plus the pure TS logic —
            `remoteView`'s actions with a per-action `confirm: bool` (`cancel`, `retry_cancel`,
            `undo_cancel`, the hidden and disabled retries), the badges and prefixes,
            `cancelNotice` / `undoNotice`, `formatLaptopUtc`, `backfillsLog`, and a
            `confirmThenCancel` with o20.3's re-check, and the Jobs table's row actions as a pure
            function (`rowActions(job, record)`: Retry cancel and no Delete for `cancelling`) —
            **and the minimal screen edits that keep B1
            safe and building**: the withdraw branch and button go, and every remote Cancel already
            goes through `confirmThenCancel` (a B1 tree never cancels a running remote job without
            the dialog), with the in-flight reset of 14.8. A B1 commit has no badge, Undo or notice yet
            (accepted: B2 follows before the live gate). Then STOP. **B2**: the rest of the
            screens (badges, Undo/Retry cancel in the row and panel, notices, chips, counts, time
            formatting), then Anton's live gate (WebKitGTK) and the uni run.
        11. **Negative controls** (each must turn its test red; "user-facing string" = a non-comment
            string literal in `src-tauri/src` or `src`, tests excluded):
            - `remoteView` with Undo but no Retry cancel for a stopped re-send with `sent_at` NULL,
              or nothing for a stopped one with `sent_at` set (H1); Undo offered once `sent_at` is set;
            - Retry offered while a cancel is pending; Retry offered (not disabled) while
              `last_contact` is `Failed`;
            - the prefix keyed on `last_contact` (a transport `check_error` followed by an answered
              call → "Server answered"); a `Swept` that loses its error's flag;
            - `cancelNotice(Delivered{CheckFailed})` containing "sent"; `SendMarked` → "undone";
            - a column write without its emit (one per site of 14.5);
            - `formatLaptopUtc` via `new Date(ts)` on the bare form, or without the `Z` (red under
              `TZ=Europe/Kyiv`); the app's SQLite `datetime('now')` ≠ system UTC;
            - `Job::from_row` with the two new columns swapped;
            - after Retry cancel → `Pending`, the record still reading `cancel_sends.stopped: true`
              (no bounds-only refresh); after `Undone`, the record still reading it (round 2 MED-3);
            - `CheckFailed` flagged from the record's `last_contact` instead of the step's contact (a
              broken reply → "Server unreachable"); a joined `Swept` error taking the earlier
              call's flag;
            - `cancelNotice(Delivered{CheckFailed})` saying "is sent when it answers" when
              `cancel_sent_at` is set (rc 0 then a failed collect); `CancelDelivered(Completed{
              late_cancel})` → "cancel sent";
            - a ported e2e: a not-on-server delivery without `mkjob` → `cancel.sh` rc 3 (Lab);
            - each screen's Cancel invoking `cancel_job` other than through the one shared helper
              behind `confirmThenCancel` (a source pin; the dialog itself is a live-gate item);
              `rowActions` offering Delete for `cancelling`;
            - a cancel path that removes the record (the behavioural pin); the shell not calling
              `cancel_job_core` inside `spawn_blocking` without `guarded_blocking` (a source pin —
              no `AppHandle`-free seam exists for the shell);
            - `remoteView` treating `cancelling` as terminal; `backfillsLog` re-streaming a
              `cancelling` job's log twice;
            - `confirmThenCancel` sending when the offer vanished during the dialog; `retry_cancel`
              or `undo_cancel` with `confirm: true`; a remote `cancel` with `confirm: false`;
            - the remote in-flight state not ending when `cancel_job` returns (a pure reducer or the
              wiring helper);
            - a stray "withdraw", "unit 5.4" (matched as `unit 5\.4(?![a-c])`) or "Cancel sweeps
              again" in a user-facing string (the text guard);
        12. **Propagation** (round 1 L5, round 2 LOW-7; marked where they stand): o22.4.5 ("Cancel is
            the manual retry"), o22.7 ("one Cancel", its confirm), o22.8 ("Cancel stays enabled
            while unreachable"), o22.9 (the undo-core seam), o22.12.4 ("the user's Cancel restarts
            it"), o20.3 (the confirm moves to the
            first remote Cancel; Retry cancel and Undo have none). Moving with B's code:
            `modules/frontend.md`, `modules/tauri-core.md`, `modules/execution-backends.md`,
            `modules/remote-jobs.md`, `db.rs`'s time doc, ROADMAP 5.4a.
        13. **Clarifications from the B1 implementation** (2026-10-18; found by the B1 implementer,
            settled by the orchestrator; reviewed with B1's CODE verification).
            1. `cancelNotice(Delivered{CheckFailed})` reads the flag from the **reloaded** record's
               `check_error.answered`; when the record cannot be read, the notice is the neutral
               "The cancel stays pending: <why>" (it claims neither "unreachable" nor "answered").
            2. A `CheckFailed` with **no call made** (an argument-build failure, practically
               unreachable) is flagged `answered: false` and so reads "Server unreachable". Accepted:
               the step made no contact, which is what that prefix reports to the user.
            3. **What a B1 tree shows** (14.10's "no badge, Undo or notice yet", corrected): the new
               badges and the prefixed check error already render, because `RemotePanel` /
               `RemoteJobBadges` draw every `view.badges` entry; the retries render disabled with
               their reason. A pending, unsent, not-stopped row has **no button** until B2 wires
               Undo (accepted for the B1 commit; B2 follows before the live gate). Retry-cancel offers
               keep the label "Cancel" until B2 relabels them.
        14. **Decisions from the B2 review** (2026-10-18; B2 CODE verifier F1 + the implementer's
            questions; decided by Anton).
            1. **The cancel helpers trust nothing the screen hands them** (Anton, F1, option b).
               `sendCancel` and `sendUndo` take **only the job id** (plus the in-flight callbacks).
               Each reads the row (`get_job`) and the record (`remote_job_state`) itself and derives
               its offer from that read; after the dialog it reads both **again** and re-derives
               (o20.3's re-check, now from the backend, not from the view). The dialog `confirm` is
               the Tauri plugin's, **imported inside `live-wiring.ts`**, never injected by a screen
               (tests mock the module). So a screen cannot forge a job, a record, an offer or a
               dialog — a structural guard, not a text pin. The Rust refusals stay the belt.
               Rejected: (a) a wider source pin (text, not structure); accepting the gap.
            2. **In the job view, a remote job's cancel buttons live only in its panel** (Anton); a
               local job keeps them in the header. The Jobs table row keeps its own (14.1).
            3. **The Jobs notice banner is dismissed by hand** (✕), never by a timer (Anton); the
               **next answer replaces it** (Anton, B2 round 2 G6). A click that produces no answer
               (a declined dialog, nothing offered) leaves the banner as it is; an **error** clears it,
               so an older notice never stands beside the error banner (orchestrator, B2 round 3).
            4. **`cancelling` gets its own badge tone** (Anton), distinct from `cancelled` (e.g. an
               amber outline instead of a fill): "still being cancelled" must not read as
               "cancelled".
            5. **A Retry in flight disables the cancel buttons too** (verifier F2, orchestrator), as
               a cancel in flight already disables the retries.
            6. **Clarifications from B2 round 2** (orchestrator): the in-flight state starts **before**
               the helper's first backend read, so a double click cannot send twice (G3); a failed
               read after the dialog rejects and sends nothing, and a test pins it (G1); the
               one-helper source pin scans every non-test `src/**/*.{ts,tsx}` except
               `live-wiring.ts` for the `cancel_job` / `undo_cancel` literals (G2).
23. **Unit 5.4c: the pending submit** (2026-10-19; forks raised by the orchestrator from the 5.4c
    archaeology and the DESIGN review; 23.1–23.4 and 23.6's `Unknown` and socket-error rules decided
    by Anton, the rest settled by the orchestrator). Realises Decision m item 2. DESIGN round 1:
    PASS WITH FINDINGS (6 MED + 7 LOW), applied; round 2: PASS WITH FINDINGS (4 MED + 6 LOW),
    applied as 23.13 (which wins over the items above where they differ).
    1. **Scope: only a slot the server cannot clear** (Anton). A submit becomes **pending** only when
       `submit.sh` answers that the slot check of Decision l / o9 blocks it:
       - **slot busy** (step 5: live blockers on the mask);
       - **slot check error** — the scan itself failed (step 5: timeout, a bad `tsp -l` of another
         socket, unexpected output) **or** the slot's own socket gave l's `Error` (step 3: `tsp -l`
         on the slot socket failed, `/proc/net/unix` unreadable) (Anton, round 1 MED-5).

       Every other outcome stays what it is today: a transport failure of the first attempt, a
       refused prepare, install, upload, lock or values, `KillUserProcesses` leave the row "not on
       the server" with the manual Retry submit (o22.8's offer rule). A pending submit exists only
       after the server **answered** a submit the user started (Create & Run or Retry) *(o29: or one the poller started for an automatic retry)*, so the app
       never writes to a server it has not heard from for this job, and B4's "step 0 before any
       write" holds (no submit is allowed before step 0).
    2. **A free slot submits by itself** (Anton). The pending state exists to submit when the slot
       frees; nothing is ever freed by force (m2, rule #8): the app waits for the blocking work to
       end on its own. Two pending jobs on one slot: the first to enqueue holds the slot; the second's
       next attempt is accounted by the slot daemon's running row (l round-5 MED-1) and queues behind
       it. The order between pending jobs is the poller's candidate order (`created_at`).
    3. **The re-check is the submit itself** (Anton). Each status step of a pending job:
       1. **derives the plan exactly as `resubmit_remote` does** (round 1 MED-1) — `retry_checks`
          (the profile's run target with its verified stamp, host/root/socket unchanged) and
          `write_local_dir` + `submit_args` with the profile's **current** mask (o14.2: nprocs ≤ the
          mask's CPUs) — **minus** the label call (step 3's marker and row checks under the account
          lock replace it) **and minus the upload**;
       2. runs the ready step (prepare → install if needed → prepare);
       3. runs `submit.sh`. Its upload post-condition (step 4: the exact file set and every sha256)
          proves the server copy matches the plan; only if it answers **upload mismatch** (23.7) does
          the step upload once and run `submit.sh` once more, in the same step *(a mask edit does not
          reach this path: it clears the profile's stamp and ends the pending state, 23.13.3)*.

       While blocked, an attempt refuses at step 3 or 5, **before** the `.tsp-out` dir (step 6) and
       the claim (step 7), so it writes **nothing in the job dir** (pinned by a Lab script test). It
       does touch, outside the job dir (round 1 LOW-1): the account lock file
       (`$HOME/.orcastudio-submit.lock`, created on the first submit, opened for write each time); a
       `mktemp -d` dir removed by the EXIT trap (whether the trap runs on SIGHUP or a kill is **not
       measured**); and `tsp -l` on sockets `/proc/net/unix` lists (the stale-socket daemon start of
       probe 5.2b is guarded by that check; a daemon dying between the read and `tsp -l` is l's
       harmless residual, now met once per period). A free slot is the submit, under the same
       account lock as its check, so there is no window between "checked" and "submitted" beyond l's
       accepted residual (the daemon dying between the scan and `tsp`).
       - **Cost, accepted without backoff** (round 1 LOW-3): one prepare + one `submit.sh` per period
         (~15 s), about 1 s measured (scan 0.6–0.8 s, `orca/remote-sync-probe.md` items 8 and 10),
         plus a `sha256sum` of the uploaded inputs (small) under the account lock. m2 asks for a
         re-check on every reconcile; the notice (23.7) tells the user it is waiting.
       - No new script and no new probe: the scan and its refusal are the ones measured in
         `orca/remote-sync-probe.md` item 10.
    4. **The refusal counter is per launch** (Anton), in `PollerMemory` like the fetch strikes,
       the re-send failures and the sweeps (a deviation from m2's "in the local DB", recorded at m2).
       The **pending flag** is in the DB (it must survive a restart). The counter counts slot-busy and
       slot-check-error answers; it is **not** reset by a transport failure, only when the pending
       state ends (and by a restart). After a restart the notice comes back after 3 more refusals.
    5. **Schema v22: `jobs.submit_pending_since TEXT NULL`** (UTC, laptop clock, o22.14.6), with
       `CHECK (submit_pending_since IS NULL OR (remote_host IS NOT NULL AND status = 'queued'))` in
       v21's ADD-COLUMN form. 5.4b takes v23 *(o25.3: it takes none)*. `Job` carries the column (o22.14.5's seam).
       - **Set** by the write that records a slot-busy / slot-check-error attempt (`record_attempt`,
         same statement), as `COALESCE(submit_pending_since, now)`: a later refusal keeps the first
         time (round 1 LOW-4).
       - **NULLed** by every write that leaves the pending state: the enqueue, a refusal that ends it
         (23.6), `record_delivered` (both branches — the not-on-server delivery leaves `queued` and
         the terminal write is the next step's, round 1 MED-4), `record_ended_first`, and every
         terminal or `cancelling` write (`finalize_job_conn`, `mark_cancelled_conn`,
         `record_cancelling`). The CHECK catches a forgotten NULL on a terminal or `cancelling`
         write; on the two `queued`-keeping writes (`record_delivered`, `record_ended_first`) it
         cannot, so tests pin them (23.11).
       - `record_shown`'s queued→running write (`poller.rs` ~568) and `update_job_status_conn`
         (local) never meet a flagged row: the pending branch runs before the label/collect path,
         and a local row has no coordinates. The CHECK would fail loudly if they did (round 1
         LOW-5).
       - Every write of the flag emits `job:status` after its lock (o22.14.5's rule).
    6. **While pending, per status step** (keyed on the step's contact, not on the step name —
       round 1 MED-3):
       - a **pending cancel comes first** (o22.13.1): delivery's not-on-server branch (`mkjob` →
         `cancel.sh`); `record_delivered` NULLs the flag; the next ordinary step writes `cancelled`.
         Undo resumes the pending submit (the flag is untouched by an Undo);
       - **no answer** — the step's `ContactRunner` saw a transport failure (ssh/rsync 255, a
         timeout) or rsync 12 (no contact, o22.11.5) on its last call, before `submit.sh` answered
         → stays pending, `CheckFailed`, nothing counted;
       - **the submit reply lost** (`Unknown`: the call was sent, no reply) → **stays pending**
         (Anton): the next attempt's step 3, under the account lock, sees the claim or the slot row
         if the first one enqueued and refuses ("marker" / "row") — that refusal ends the pending
         state (below) and the label decides from then on (o14.4); if it did not enqueue, the next
         attempt simply submits;
       - **slot busy / slot check error** → stays pending; one refusal counted; the record carries
         the blockers or the reason (23.7);
       - **lock busy** (another submit holds the account lock) → stays pending *(counted, with its
         own notice: 23.13.1)*;
       - **enqueued** → the flag is NULLed, the row is an ordinary queued job;
       - **a local refusal of the plan** (23.3.1: the run target unverified — e.g. another job's
         `KillUserProcesses` cleared the stamp —, host/root/socket changed) and **any other answered
         refusal** (prepare, install, upload after its one retry, values, markers, a slot row,
         `KillUserProcesses`, failed after the claim) → the pending state **ends**: the flag is
         NULLed, the row shows the refusal with the manual Retry submit, as after a first attempt.
         These need a person.
       - After a restart (memory lost, flag set) the step simply re-checks; the counter starts at 0.
    7. **Structured outcomes from `submit.sh`** (round 1 MED-2; no caller decides on reason text,
       `remote/submit.rs`). The refusals 23.6 distinguishes get their own reply kinds, in the
       length-prefixed records of the existing `Reader` format (not `%q`-quoted text):
       - **blocked** — one record per blocker: a process (pid, kind wrapper|pinned, cores, job dir or
         "cwd not readable") or a queued row (tsp id, socket, job dir);
       - **slot-check-error** — the reason (step 3's socket `Error` or step 5's scan failure);
       - **lock-busy**;
       - **upload-mismatch** — missing / extra / differing names (step 4's comparison only; its other
         failures, e.g. listing the dir, stay ordinary refusals).

       Rust parses them into `SubmitOutcome::NotClaimed` reasons with a typed `Refusal`
       (`Blocked { blockers }`, `SlotCheckFailed(why)`, `LockBusy`, `UploadMismatch`, `Other(why)`).
       A blocker whose job dir is `<root>/jobs/<id>` of a local job is shown by that job's title; any
       other (including a job dir outside `<root>/jobs/`) by pid and cores. At the **3rd** refusal the
       record's notice reads "Waiting for the slot: held by <blockers>" (or "the slot could not be
       checked: <why>"); before it, the view shows "Waiting for the slot" only. The pending job keeps
       waiting until the slot frees or the user cancels. `submit.sh` is stdin-fed (`STDIN_SCRIPTS`),
       so the change needs no reinstall (round 1 LOW-2).
    8. **The user's actions on a pending row:** **Cancel** (the one remote Cancel, o22.7, with its
       confirm): delivery takes the not-on-server branch. Retry submit is **not offered** while
       pending (the poller re-checks every period), and the Rust `retry_remote_submit` **refuses** on
       a pending row ("a submit is pending; the slot is re-checked every period") as the belt (round 1
       LOW-7). There is no local withdraw (m2's sentence superseded, marked). While the server is
       unreachable, Cancel stays pending and is delivered on reconnect, before any re-check.
    9. **Every attempt writes `last_contact`** (drift with o22.8 found by the archaeology): the first
       Create & Run attempt (`SshBackend::submit_attempt`, today a hard-coded `SystemRunner`) gains a
       runner seam and runs through the `ContactRunner` like the retry; the pending re-check runs
       inside the poller's `record_step`.
    10. **Split.** **Part A** (Rust, tested; then STOP): v22; the `submit.sh` reply kinds with their
        Lab tests; the typed `Refusal`; the poller's re-check in `run_status` (after the pending-
        cancel branch, before `FetchStopped` and the label); the counter; the record fields and a
        `StatusStep` for the re-check with its TS mirror (types only); the NULLs and emits; the
        `retry_remote_submit` refusal; 23.9's contact. **Interim (Part A alone):** the view shows a
        pending row's record as today's queued row — no "Waiting for the slot" badge yet, and Retry
        hidden only because the Rust command refuses; accepted while uni is offline. **Part B**: the
        view (badge, notice, blockers by title, Retry hidden by the offer rule), then Anton's live
        gate and the uni run.
    11. **Negative controls** (each must turn its test red):
        - a blocked attempt that writes `.tsp-out` or the claim (Lab); a slot-busy answer that does not
          make the row pending; a step-3 socket `Error` that ends it instead (MED-5);
        - a transport failure that ends the pending state or counts; an `Unknown` that ends it; a
          lock-busy that counts; a non-slot answered refusal or a local plan refusal that keeps it;
        - a terminal write that keeps the flag (the CHECK); `record_delivered` (unchanged-status
          branch) or `record_ended_first` keeping it; a later refusal overwriting
          `submit_pending_since`; a flag write that emits no `job:status`;
        - the re-check placed before the pending-cancel branch; a re-check that uploads when the
          post-condition passes, or never re-uploads on an upload mismatch; a re-check that reuses
          the old args after a mask change (o14.2's nprocs post-condition);
        - the notice before the 3rd refusal; after a restart, the notice before the 3rd new refusal;
          a blocker mapped to the wrong local job (a job dir outside `<root>/jobs/`);
        - `retry_remote_submit` accepted on a pending row; a first Create & Run that writes no
          `last_contact` (through the new runner seam); a free slot that does not enqueue at the
          next step.
    12. **Propagation** (marked where they stand): l ("5.4 tells the user after 3 refusals"); m2 (the
        re-check "only reads state", "withdraw the pending submit", the counter's home); o22.1's
        v-order; o22.8's `last_contact` writers. Moving with the code: `modules/remote-jobs.md`,
        `modules/execution-backends.md`, `modules/frontend.md`, ROADMAP 5.4c.
    13. **Clarifications from DESIGN round 2** (2026-10-19; 13.1–13.3 decided by Anton, the rest
        settled by the orchestrator). Where these differ from items 1–12, these win.
        1. **No pending loop is silent** (Anton, round 2 MED-A). Besides slot busy and slot check
           error, two more answers **stay pending and are counted**, each toward the 3rd-refusal
           notice with its own text: **lock busy** ("Waiting: the account lock is held by <the
           lock's openers>") and **an unreadable answer** — the server answered (the call's contact
           `Ok`) but the reply did not parse ("Waiting: the server's reply could not be read:
           <why>"). The notice shows the most recent kind. The job keeps waiting; Cancel is the exit.
        2. **Transient refusals stay pending** (Anton, round 2 MED-B). A **timeout of a bounded child
           before the claim** (rc 124 of `realpath`, the wrapper's sha, `find`, `sha256sum`, the
           scan) is a **slot check error**: pending, counted. A **local** failure of the re-check —
           a DB or IO error in `write_local_dir` (e.g. disk full) — is `CheckFailed`: pending, not
           counted. The `busctl` timeout stays **fail-closed** as today (`refuse_kup`: it clears the
           profile's verified stamp and so ends every pending job of that profile via 13.3) —
           accepted: safe, if annoying.
        3. **An unverified profile ends the pending state** (Anton, round 2 MED-C). Editing the
           mask (or any target field) clears the stamp (`server_profiles.rs`), so the next re-check's
           `run_target` refuses locally and the pending state ends with "profile not verified"; after
           re-verifying, the user's Retry submit starts again (and goes pending again if the slot is
           still busy). The 23.11 mask-change control becomes: a re-check after a mask edit that
           submits instead of ending.
        4. **"No answer" is the failing call's own contact** (round 2 MED-D, LOW-3). The step
           classifies by **outcome first**: the `submit.sh` outcomes of 23.7 / `Unknown` /
           enqueued; "no answer" applies only to the calls **before** `submit.sh` (prepare,
           install) and to the one re-upload, and is decided from that call's own contact
           (`Failed`, or none for rsync 12), not from `ContactRunner::last()`. A submit call that
           times out or exits 255 is `Unknown` (stays pending, 23.6), never both.
        5. **The local dir is rewritten only when the derived bytes differ** (round 2 LOW-1):
           `write_local_dir` compares before writing, so a per-period re-check writes nothing
           locally while the plan is unchanged.
        6. **No upload in the step right after an `Unknown`** (round 2 LOW-2): that step runs
           `submit.sh` only; an upload mismatch there ends nothing and is retried at the next step.
           So a lagging first call cannot have its dir overwritten by the re-upload.
        7. **Delivery's branch is the label's** (round 2 LOW-4): a pending cancel goes to delivery,
           which labels first; for a job never enqueued that is the not-on-server branch. A cancel
           recorded **during** a re-check does not stop that re-check's `submit.sh`; the next step
           delivers it (the job may start briefly). Accepted: the one remote Cancel then sweeps it
           like any running job.
        8. **The reply kinds, precisely** (round 2 LOW-5): `slot_scan` hands its blockers to `main`
           through a byte-exact channel (length-prefixed records, not `%q` lines), since a cwd can
           hold a newline; the queued-row record carries the mask too, and its fallback text is "tsp
           row <id> on <socket>"; slot-check-error from step 3 covers all three branches (the socket
           absent or unreadable in `/proc/net/unix`, `tsp -l` failed, the header mismatch); the
           tests that move off reason text move with it (`call_script_tests.rs`,
           `ssh_backend/tests.rs`, `remote/submit.rs`). An upload mismatch made only of **extra**
           files cannot be fixed by an rsync without `--delete`: its one retry fails and the pending
           state ends — correct, and stated.
        9. **Writers and controls** (round 2 LOW-6): the local-plan-refusal NULL is its own guarded
           write (before `record_attempt`); `record_attempt` gains a sink for its emit. Added
           controls: a v22 CHECK test (a flag on a local, `running` or `draft` row is rejected;
           `SCHEMA_VERSION` = 22); an Undo that clears the flag; a lock-busy loop that reaches its
           notice; an unreadable answer that ends the pending state or never notifies; a DB/IO error
           that ends it; a re-upload ended by rsync 12 treated as an answered refusal; a rewrite of
           an unchanged local dir; an upload in the step after an `Unknown`.
    14. **Clarifications from the Part A implementation** (2026-10-19; found by the Part A
        implementer, settled by the orchestrator; reviewed with Part A's CODE verification).
        1. **An unreadable reply is not a `Refusal`.** It does not prove nothing was claimed, so it
           is a wait kind (`Wait::Unreadable`): `SubmitOutcome::Unknown` with the submit call's own
           contact `Ok`. A lost reply (contact `Failed`) is `Lost`. Both stay pending (23.6, 13.1).
        2. **The attempt that makes a job pending is refusal 1.** The notice comes at the 3rd
           refusal overall (l, m2: "after 3 refusals"); after a restart, at the 3rd new one.
        3. **The re-check's plan leaves out the retry's pending-cancel refusal.** The pending-cancel
           branch already runs first (o22.13.1); a cancel recorded after the step's read must not
           *end* the wait (then an Undo could not resume it, 23.6, 13.7) — the next step delivers it.
        4. **Any plan error other than a local IO/DB error ends the wait** (broader than 23.6's list),
           so nothing deterministic loops silently; an `Unknown` with no call made ends it too.
        5. **The lost-reply mark is cleared by the next *answered* `submit.sh`**, not strictly by the
           next step — so 13.6's "no upload right after an `Unknown`" holds across transport failures.
        6. **rc 137** (`timeout`'s kill-after) stays an ordinary refusal **for the children whose
           other failures are ordinary refusals** (realpath, the wrapper's realpath and sha256sum,
           `find`, the upload's sha256sum): only rc 124 is measured (probe B0 item 5; rule #10). For
           the slot's `tsp -l` and the scan, any non-zero rc — 137 included — is a slot check error,
           as 23.1 requires.
        7. On the command path `job:status` may be emitted twice (`run_guarded` and
           `record_attempt`'s sink): harmless, a reload is idempotent.
        8. The slot-check-error notice reads "Waiting: the slot could not be checked: <why>"; Part B
           may reword the view texts.
    15. **Part B: the view of a pending submit** (2026-10-19; settled by the orchestrator from
        o22.14's view decisions; reviewed with Part B's CODE verification).
        1. **Where.** A job with `submit_pending_since` set shows a **"Waiting for the slot since
           <local time>"** badge (`formatLaptopUtc`) in the Jobs table row and in the detail's remote
           panel — the same two places as o22.14.1's "cancel pending". The DB flag decides (it
           survives a restart); the record only adds detail.
        2. **The notice.** Once the record's `pending_submit.notified` is true (the 3rd refusal,
           23.7, 14.2), the panel shows `pending_submit.notice` as a warn line, with the blockers
           of a `slot_busy` wait listed: a blocker with a local job's title shows that title (as
           text — `ShownBlocker` carries no job id, and Part B stays frontend-only); any other shows
           its fallback text (pid and cores, or "tsp row <id> on
           <socket>"). Before the 3rd refusal only the badge shows. The Jobs row shows the badge
           only (the notice is the detail's).
        3. **Actions** (o23.8, the offer rule): Cancel — the first remote Cancel, behind o22.14.2's
           confirm. Retry submit is **not offered** while the flag is set (the Rust refusal stays the
           belt). If a cancel is also pending, o22.14.1's table decides the actions (Undo / Retry
           cancel) and both badges show.
        4. **The interim text.** While the flag is set, the row's `error_message` ("not submitted
           (Submit step …): slot busy …", written by the first refused attempt) is **not** shown as an
           error: the badge and the notice replace it. Once the flag is NULLed (23.6: the pending
           state ended), the row shows what it shows today ("Not on the server" + the refusal +
           Retry submit) — or the queued job, once enqueued.
        5. **Controls** (each must turn its test red): the badge keyed on the record instead of the
           flag (gone after a restart); the notice before `notified`; a blocker titled when its job
           dir is not a local job's; Retry submit offered while pending; the interim
           `error_message` shown as an error while pending; the ended state not offering Retry
           submit again; a pending cancel's actions overridden by the waiting badge.
        6. **Live gate.** A pending row exists only after uni answers "slot busy", so the view is
           live-gated in the uni run (with 5.4a's server-side states and B4), not before.
24. **B4 fixes: a per-host cap on concurrent ssh/rsync, an app-owned keepalive, and the wrapper waits
    for its session** (2026-11-18; from the B4 measurements, [remote-live-run-b4.md](remote-live-run-b4.md)
    § M6 raw burst, M1, M7; direction and the forks of 24.2/24.3/24.5 decided by Anton, the rest the
    orchestrator's; 24.7's cancel-in-the-wait rule decided by Anton). DESIGN round 1: PASS WITH
    FINDINGS (1 HIGH + 7 MED + 8 LOW); round 2: PASS WITH FINDINGS (4 MED + 11 LOW); round 3: PASS
    WITH FINDINGS (2 MED + 6 LOW); all applied in this text. `FETCH_TIMEOUT` stays 300 s (M1: the largest real fetch takes 3–10 s).
    1. **The fact (M6).** With no ssh control master, 15 simultaneous new connections to uni lose
       2–4 (rc 255, "kex_exchange_identification … reset by peer"); 8 and 10 lose none; with a warm
       master 15 calls all succeed, 5 of them falling back from the master to a fresh connection
       (M). The drops fit sshd's `MaxStartups` and the fallbacks its `MaxSessions`, both unset on uni
       so at their defaults (10:30:100, 10) — the attribution and the defaults are **inferred**: the
       server's sshd version was not read. The app has **no** cap today: the poller runs each planned
       step on its own thread (`poller/app.rs` `spawn_step`; the doc at `app.rs:8-12` bounds steps
       per job only), and the launch tick makes every non-terminal remote job due at once (`plan.rs`,
       `last_status: None`). A rc 255 in a status step is a `CheckFailed` ("Server unreachable",
       Retry disabled); in a fetch's rsync or LIST it **counts one of the 3 fetch strikes**, so a
       burst can push a finished job toward `FetchFailed` for no server-side reason.
    2. **The rule: at most `MAX_CONCURRENT_REMOTE_CALLS = 8` ssh/rsync processes per host at a time**
       (Anton: per host). The host key is the profile's host string the process connects to (an
       alias, or `user@alias` — two profiles naming one server differently get 8 permits each, a
       residual), read in one place from the production argv shapes (`ssh_bash_argv`: the argument after `--`;
       `upload_argv`/`download_argv`: the `host:` prefix of the remote argument); an argv with no
       recognisable host is gated under one shared fallback key, never ungated. 8 leaves room under
       both inferred defaults (10) for the user's own sessions; it reduces drops but cannot rule them
       out — `MaxStartups` counts every unauthenticated connection to the server, other users'
       included — so a rc 255 can still, rarely, cost a fetch strike (residual).
    3. **One fair queue** (Anton). The gate is a struct (`new(n)`) with a **FIFO ticket** discipline
       per key, in the `InFlight` RAII style: a `Mutex` + `Condvar`, per key a `next_ticket` and a
       `released` counter; a caller takes ticket `t` and is admitted **iff `t < released + n`**;
       `released` moves only on a release, never on admission, and every release `notify_all`s. The
       predicate is monotone and admits a FIFO prefix, so no wakeup is lost and a later arrival never
       overtakes an earlier waiter. A key's entry may be dropped only when `next_ticket == released`.
       The runner composes with an injectable gate (`run_gated(&Gate, …)`; `SystemRunner::run` calls it
       with the process-global instance, which lives in a `LazyLock`). The global gate is used by
       `SystemRunner::run` (`remote/ssh.rs`), the single production
       spawn site of every ssh and rsync — poller steps, commands (submit, Retry, cancel, label) and
       the connection test alike. User commands share the queue with the poller (no reserved
       permit). Latency for a user command: typically a call takes 0.3–10 s (M6/M1), so a wait is seconds;
       the worst case is ⌈(N_ahead + 1) / 8⌉ rounds of the holders' timeouts (60 s for script calls,
       300 s for a fetch), where N_ahead ≤ the non-terminal remote jobs on that host + watched log
       polls + concurrent commands — each sequential call of a step (rsync, then LIST) re-queues at
       the back. The long rounds happen only when calls hang on a silently dropped link, which 24.5's
       keepalive bounds sooner. A status step waiting for a permit keeps that job's in-flight guard,
       so a user command on **that** job is refused as busy meanwhile (o15's existing refusal text; a
       visible but bounded change) — except Cancel, which is recorded as pending and never refused
       (o22.3). The gate is
       in-process: it resets on restart and does not count ssh/rsync orphaned by a previous run (o18).
       Mutex poisoning is recovered (`into_inner`), never `.unwrap()`.
    4. **The wait is outside the call's timeout; release on every path.** The permit is taken in
       `SystemRunner::run` **before** `run_with_timeout` computes its deadline, and is an RAII guard on
       the caller's stack, so it is released after the child is reaped on every path (exit, the
       timeout/too-large kill, a spawn error, a reader-thread panic). A call that waited for a permit
       still gets its full timeout (10/30/60/300 s; uploads their size-scaled `60 s + bytes/256 KiB`),
       never times out because of the queue, and never reports a contact failure it did not have.
       No new `TransportError`, no change to `ContactRunner`, the step code or the view. **No
       deadlock:** every holder is one child process; no path holds a permit while taking another
       (calls in a step, rsync then LIST, the submit sequence are sequential separate calls; reader
       threads never call the runner); rsync's internal ssh is its one process and one permit. Every
       command that reaches `SystemRunner` runs in `spawn_blocking` (`remote_jobs.rs`,
       `server_profiles.rs`, `jobs.rs`), so a wait never blocks the UI thread.
    5. **An app-owned keepalive** (Anton). `ssh_options()` adds `-o ServerAliveInterval=30 -o
       ServerAliveCountMax=4` (the values of the author's config), so a silently dropped link ends an
       ssh — and the rsync running over it — in ~2 min whatever the user's `~/.ssh/config` says.
       Command-line `-o` overrides the config file (M, recorded in remote-live-run-b4.md § B4 fixes
       facts: `ssh -G -o ServerAliveInterval=15 … uni` resolves 15/3 over the config's 30/4). For a
       call multiplexed over an existing control master (uni: `ControlMaster auto`, `ControlPersist
       600`), the **master's** keepalive applies, and a master opened by the user's own terminal
       carries the config's values (I, OpenSSH mux design, not measured): with no keepalive in the
       config, a dead link would then be bounded only by the per-call timeout, and an orphan after
       exit (o18) not at all — a residual; on uni the config and the app carry the same values. This
       settles o18's open "`ServerAliveInterval` /
       `rsync --timeout`" in favour of the ssh options; no `rsync --timeout`. Residual: that a dead
       link actually ends the call in ~2 min is inferred from the options, not measured (M2 waived,
       24.9); o18's "children survive the parent's exit" stays asserted, not observed.
    6. **The fact (M7).** Killing ORCA's main process alone (TERM to the driver) makes the wrapper
       publish `.exit_code` (143) within the same second, while the MPI ranks, `mpirun` and the
       intermediate shell survive in the job's session and append to `output.out` for 5–7 s
       (+27.5 KB) (M). tsp counts the slot free at once (M), so a queued job would start on cores the
       orphans still hold (I: no second job was queued). This is o18's "plausible, not seen"
       residual: **seen**, and o18's finality sentence is false for this case. Cancel is not affected
       (it TERMs the wrapper's whole group; the wrapper, which has no trap today, dies and publishes
       nothing; 24.7 adds a trap for the post-ORCA wait only).
    7. **The rule: the wrapper publishes `.exit_code` only once its session is empty.**
       - **Guard first (round 1 HIGH).** The sweep runs only if the wrapper leads its own session and
         group: `$$` = the SID = the PGID recorded in `.started` (tsp's setsid, probe P2). Otherwise
         the wrapper publishes at once, as before, with a note (below) — it never lists or signals a
         session it does not lead.
       - **The member set.** One snapshot `ps -o pid=,ppid=,stat= -s <SID>`; exclude `$$` and its
         descendants **within that snapshot** (its own `ps`/subshells, whatever bash's exec
         optimisation makes of them; orphans are re-parented away from `$$`, in M7 to pid 1); exclude
         zombies (`Z`). **Every** remaining member counts — not the cwd-filtered set of
         `collect.sh`/`cancel.sh`, because a pinned process holds cores whatever its cwd. Signals go
         to individual PIDs, never to the wrapper's own group; the set is re-listed right before each
         signal round (as `cancel.sh` does), which narrows the PID-reuse window to the same as
         `cancel.sh`'s.
       - **Cancel during the wait keeps a clean result** (Anton: row 2's "a clean result is never
         discarded" holds without exception). The wrapper installs a TERM trap **immediately after
         `rc=$?`**, before the snapshot `ps`, so the healthy path's publish is covered too, and keeps
         it until its own publish (then it clears it: a TERM after the normal publish prints
         nothing). The handler is **single-shot**: its first action is `trap '' TERM` (a cancel sends
         TERM twice — the group TERM, then `cancel.sh`'s per-PID sweep, and bash re-enters a running
         handler, measured on the laptop's bash 5.2 by the DESIGN verifier); then it prints its line,
         publishes `.exit_code` = ORCA's rc, and **keeps the tsp slot**: it waits in short steps until
         its members are gone (`cancel.sh` KILLs what remains, the wrapper included, after its 5 s
         sweep wait), so the cores are free when the next job starts (Anton's M7 rule, not a new
         choice). A cancel that lands in the wait therefore classifies as before — rc 0 + `ORCA
         TERMINATED NORMALLY` → `Completed { late_cancel }` (row 2), anything else → `Cancelled`
         (rows 3 → 4 while members remain). Any TERM in the wait, not only a cancel (e.g. a server
         shutdown), now publishes ORCA's rc — rows 5/6 instead of row 8: more honest, and a change.
         The wait sleeps in short steps (≤ 0.2 s, or `sleep … & wait`), because bash defers a trap
         until a foreground command returns (measured by the DESIGN verifier: a per-PID TERM during
         `sleep 3` ran the trap ~2.7 s late; a group TERM, which also kills the `sleep`, ran it within
         2 ms); the Lab gate covers the per-PID case (24.10). No trap while ORCA runs: a cancel then
         kills the wrapper as before and nothing is published.
       - **The sequence.** None: publish at once. Otherwise wait up to **10 s** for them to end on
         their own (their work is useless to the result — the driver is gone and row 6 classifies
         `Failed` — but letting them end gives a complete `output.out` as evidence, and M7's module
         ended within ~7 s), then TERM + CONT, wait up to 5 s, KILL, re-list, and publish. A `ps`
         error at any point: publish at once with a note. `.exit_code` keeps ORCA's own rc. The tsp
         slot stays occupied until the wrapper exits, so the cores are free when the next job
         starts. Bound: ≤ ~15 s after ORCA's return; a member that survives KILL (D state) does not
         block the publish and is named in the note — left to row 6, not hidden.
       - **Honest, not silent (rule #9).** Every action prints one line to the wrapper's stdout —
         each **before** `.exit_code` is published, since a fetch may follow it at once — which tsp
         captures in `.tsp-out/` (fetched with the job): the members found (pid, stat,
         comm), the wait, each signal round, survivors, a skipped guard, a `ps` error. The healthy
         path prints one line ("session empty at ORCA's return").
       - **The healthy path waiting zero is inferred**, not measured: `mpirun` reaps its ranks before
         ORCA returns in a normal run, but M7 sampled only the killed-driver case. The uni live check
         of this unit reads that line on a real healthy job (24.10).
    8. **Finality restored for new jobs, not for queued ones.** A changed wrapper has a new sha
       (`WRAPPER` = `head.sh` + `wrapper.sh`, so an edit of `head.sh` also changes the cancel and
       collect shas) and a new content-addressed `bin/wrapper-<sha>.sh`, installed by the next prepare
       (o13.1). A job already queued keeps its baked path (`submit.sh`'s enqueue) to the **old**
       wrapper and runs with the old behaviour — accepted. **Old wrapper files are never pruned** (no
       code deletes them today); a future prune must first prove no tsp task of any slot references
       the file. o18's finality holds again for jobs run by the new wrapper, except four named paths that
       publish without an empty session: a member that survives KILL, the guard-skipped path (the
       wrapper does not lead its session), a `ps` error — each printed in `.tsp-out` — and a cancel
       in the wait, where the handler publishes first and finality rests on `cancel.sh`'s sweep
       (which ends before the delivery classifies, under the job's in-flight guard; a lost cancel
       reply that lets a later step fetch row 2 while members still die is a residual, limited by
       o6's LIST + sha256); classifier row 6 is unchanged.
    9. **B4 measurements waived** (Anton, 2026-11-18; named so they are not re-opened as gaps):
       M3/M4 (the live log — informally seen to keep up; not a priority); M5 (quit mid-fetch — a 3–10 s
       window that cannot be hit by hand; a partial copy is caught by o6's LIST + sha256
       post-condition and re-fetched by the next launch); M2 (a silently dropped link — settled by
       24.5's keepalive, residual named there; the overnight suspend G1b kills idle connections the
       same way); M8 (no decision depends on it). **Not waived:** 5.4a's "Retry cancel / stopped
       re-sends" live check, which rode on M2 — it becomes a hand check (Cancel on a throwaway job
       with the network off, then on). M6 in the app (15 queued jobs) becomes this unit's live check.
       G1b stays.
    10. **Gates and negative controls** (each must turn its test red):
        - **Gate behaviour, on a local instance** (`Gate::new(n)`, not the global, so parallel tests
          cannot interfere): with n = 8 and 12 calls on one key, the observed overlap **reaches**
          exactly 8 and never exceeds it, and all 12 succeed — holders parked on barriers, not
          sleeps (controls: n raised → overlap 9+ red; the assertion is on the literal 8 reached, so a
          cap of 1 is red too); FIFO under a **forced** interleaving — the gate exposes its waiting
          count, the test waits until waiter A is queued, then a releaser re-acquires at once and must
          queue behind A (control: plain condvar wake → red); two releases before either of two
          waiters runs admit both with no third release (control: a head-of-line `serving` counter
          advanced on admission with no notify on admission → red); both scheduler-dependent controls
          run in a bounded loop (e.g. 500 fresh gates, each with a timeout) so they are reliably red; two keys do not block each other (control: one shared key → red);
          the wait is outside the deadline — a short-timeout call queued longer than its timeout
          still runs to completion (control: permit taken after the deadline → red); a spawn error
          and a timeout kill release the permit (control: release only on success → red under a
          bounded test timeout).
        - **Wiring:** `SystemRunner::run` goes through the global gate with 8, and the host key is
          extracted from all three argv shapes (controls: bypass → red; a wrong key → red). The
          `ssh.rs` timing tests (`elapsed < 5 s` from before `run`) call `run_gated` with their own
          local gate or the ungated `run_with_timeout`, so the many `SystemRunner` tests that share the
          global gate's fallback key under cargo's parallelism (`backend_e2e_tests.rs`) cannot skew them.
        - **Keepalive:** `ssh_options()` contains both options, and `download_argv`/`upload_argv`'s
          `-e` transport carries them (control: drop one → red).
        - **Wrapper (Lab harness, real `bash`, stub ORCA):** a new stub extra leaves a background
          member in the session that keeps writing to `output.out` for ~2 s after the stub exits with
          143 — `.exit_code` = 143 appears only after the writer's last write and the writer is gone
          (control: the wait removed → red); a writer that never stops is TERMed/KILLed and `.exit_code`
          appears within the bound (control: no kill → red under a bounded test timeout); the healthy
          stub publishes with no added delay and prints the "session empty" line (the Lab's
          `wrapper_command` captures stdout for these tests instead of `/dev/null`); every printed
          line precedes `.exit_code` (control: print after publish → red); a TERM to the wrapper's
          group during the wait publishes ORCA's rc (0 → row 2 `Completed { late_cancel }` with
          `.cancelled`) and exits (control: no trap → no `.exit_code`, row 4, red), and a TERM while
          the stub still runs publishes nothing (as today); a **per-PID** TERM to the wrapper in the
          wait runs the trap within a bound (control: one long `sleep` in the wait → late, red); two
          TERMs in the wait give exactly one trap line and one `.exit_code` (control: no `trap ''` →
          two lines, red); an integration case runs the real `cancel.sh cancel` against the Lab
          wrapper in the wait and asserts `.exit_code` = rc, `.cancelled` present, one trap line; the guard — the
          wrapper run **without** setsid inside a test-made session that also holds a sentinel
          `sleep` publishes at once and the sentinel survives (control: guard removed → sentinel dies,
          red); a `ps` stub on the Lab `PATH` covers a `ps` error (publish at once, note), a
          zombie-only session (no wait), and a pid still listed after KILL (publish bounded, survivor
          named).
        - The grace may be shortened in tests by `ORCASTUDIO_TEST_SESSION_GRACE`: an integer 0–9
          shortens it; anything else (absent, 10 or more, not an integer) means 10, so it can only
          shorten the wait (the wrapper inherits tsp's environment, so a generic name could
          collide); production never sets it.
        - The wrapper/cancel/collect sha tests and the `wrapper-<sha>` install tests are updated, not
          bypassed.
        - **Live (uni):** M6 in the app (≥ 11 jobs queued, app restarted cold: no "Server
          unreachable" from the burst); a healthy real job's `.tsp-out` shows "session empty at ORCA's
          return".
    11. **Rejected: staggering the status steps** (the B4 M6 row's first idea). A stagger spreads the
        launch burst but bounds nothing — user commands, fetches and log polls still add up past
        sshd's limits, and a fixed spread delays every check after a restart. The cap bounds the
        count directly at the one spawn site.
    12. **Annotations elsewhere:** o18's residual ("no `ServerAliveInterval`, no `rsync --timeout` …
        B4 decides") and o12's open list ("`--timeout`, `ServerAlive` on a dead link and rsync rc
        23/24/30 under a real drop") point here: decided by 24.5, the drop measurement waived by 24.9.
    13. **Wiki in the same change:** `modules/remote-jobs.md` (the gate, the keepalive, the wrapper's
        session wait and its lines, no prune), `modules/execution-backends.md` if it states the
        poller's concurrency, `remote-live-run-b4.md` (waivers, order line, the Retry-cancel hand
        check), `wiki/log.md`, ROADMAP "B4 fixes" and B4.
    14. **Part A clarifications** (2026-11-18, orchestrator, following 24.7's bounded-wait rule). (1) The
        bound is **≈ 16 s**, not ~15: after KILL the wrapper re-lists for up to 1 s, because a member
        just KILLed is often still listed for a moment and would otherwise be named a false survivor.
        (2) The normal publish runs under `trap '' TERM` (then `trap - TERM`), so a TERM between the
        publish and clearing the trap cannot publish twice or print after `.exit_code`. (3) The TERM
        handler's hold is **bounded**: after its publish it runs the normal path's sequence on what
        remains (grace, TERM+CONT, 5 s, KILL, 1 s) silently — its one line, before the publish,
        announces the hold and its bound — then exits with ORCA's rc; a cancel still ends it sooner.
        (4) The listing is `ps -o pid=,ppid=,stat=,comm=`: `comm` only names members in the lines.

25. **Unit 5.4b: `Lost`, the bounded re-enqueue, the `Indeterminate` count** (2026-11-18; the
    archaeology is the explorer map of that date). Decided by Anton: 25.1 (`Lost` is terminal, no
    automatic restart — *superseded for a job lost to a server restart by o29*), 25.4's plan binding (check the re-derived input, stop on a mismatch), 25.4's
    bound on repeated refusals (`failed` after 3), 25.7 (ready on a not-installed collect), 25.10's
    two live checks; the rest are the orchestrator's within Decisions d, l and o22.1. DESIGN round 1:
    FAIL (2 HIGH + 8 MED + 13 LOW), all applied in this text. Today the classifier already emits
    `Lost`, `ReEnqueue`, `Failed { WrapperNeverStarted }` and `Indeterminate` (rows 8–11), but nothing
    acts on them: the poller shows a "handled in unit 5.4b" text and leaves the row
    `queued`/`running`, so it is polled every 15 s forever and blocks profile edits;
    `collect_and_classify` passes a literal `reenqueue_count = 0` (`ssh_backend.rs` ~l.871), so the
    bound cannot trip.
    1. **`Lost` is terminal; the user decides what follows** (Anton).
       - `Outcome::Lost` gains `stale_boot: bool` (`Lost { orphans, stale_boot }`), so the text can
         say which case it is (serde and the `types.ts` `Outcome` mirror updated).
       - A new `JobStatus::Lost`: `as_str`/`from_db` "lost" (an explicit `from_db` arm), an
         `update_job_status_conn` arm that stamps `completed_at` like the other terminal states, and
         every match audited — the wildcard arms in `local_backend.rs` ~l.597 and
         `poller/evidence.rs` ~l.98 included, not left to `_`. TS: the `JobStatus` union, a chip,
         `.badge.lost` (error tone), not counted by `queueCounts`; not live anywhere (`isLiveStatus`,
         `is_remote_live`, the poller candidates SQL, `live_remote_jobs`, `RECORD_CANCEL_SQL` — all
         positive lists, so `lost` is excluded by construction; a test pins it); a failed terminal
         child for the TS aggregates that list terminal states (`reopt-aggregate`; not a success in
         `ensemble`). `ConnectivityPanel.isTerminal` serves local children only (a `lost` row is
         always remote) and is left as is, with a comment. Actions on a `lost` row are those of any
         terminal row (open, delete).
       - `lost` gets **no status CHECK and no migration**: the column is unconstrained (the base
         table has no status CHECK; adding one is a table rebuild), the value is written only by the
         poller's finalise for a remote row, and the v21/v22 CHECKs already reject the pending
         columns on it — which `finalize_job_conn` NULLs.
       - **No automatic restart** *(superseded for a job lost to a server restart by o29: one automatic retry as a new job)* in Phase 5: restart-from-last-geometry stays Decision e's open
         path; the user starts a new job.
    2. **Before the terminal write: sweep, then evidence.**
       - Row 8's `orphans` are non-empty only with a current `boot_id` (a wrapper that died in the
         same boot: OOM, an outside kill). They are swept automatically (Decision l row 8, round 2
         MED-1) by a new **`cancel.sh sweep`** mode, after `ready_server` (the mode exists only in the
         new `cancel` sha; o22.13.3's "ready before every sweep"). The mode shares the running
         cancel's SID-reuse guard, cwd-filtered `job_session`, own-session exclusion and
         TERM+CONT → 5 s → KILL body, and removes `.tmp` as every cancel does (l Part B item 7); it
         **never** publishes `.cancelled`. **Rule #9 at the actor:** it re-checks row 8 in shell
         first — if the wrapper reads alive, ours and same-boot, it signals nothing and exits with
         its own non-zero code ("wrapper alive"), and the poller just classifies again next step.
         `run.sh`'s allow-list is by script name and is unchanged; `cancel.sh`'s mode check grows
         `sweep` (an unknown mode still exits 2).
       - **The count** is o22.13.4's: `count_sweep` with `min_session` seeded from the first
         observed `orphans.len()`, progress = the session shrinks, `MAX_SWEEPS_WITHOUT_PROGRESS` = 3.
         After 3 without progress the job is written `lost` anyway with a notice naming the
         survivors (as row 3's notice), and the evidence is then **weaker** — survivors may still
         write after the LIST check (stated in the text, as o22.6 does). If a user Cancel turns the
         row `cancelling` meanwhile, the cancel path keeps its own count (o22.13.4), started fresh;
         d′ holds: a delivered `.cancelled` makes the job `cancelled`, not `lost`.
       - **Evidence:** the artifacts are fetched through o22.6's evidence path (rsync down + LIST; it
         never reads `.exit_code`; with a stale boot, or after a sweep that emptied the session, the
         job dir no longer changes). `.reenqueue-1` joins `sync.rs::MARKERS` (downloaded and listed).
         A failed evidence fetch counts the existing fetch strikes; after 3 the row is finalised
         `lost` without evidence and says so.
       - **The write:** `finalize_job_conn` (it NULLs the three pending columns), `error_message`
         "the server restarted while the job ran" (`stale_boot`) or "the job's wrapper died without
         an exit code" (current boot). A cancel recorded while the row is being finalised `lost` is
         moot (the job already stopped) and its columns are NULLed by that write — stated in the
         row's text ("a pending cancel was dropped: the job had already stopped").
    3. **The re-enqueue counter lives on the server, not in the DB.** This supersedes Decision l's
       "a `jobs` column" and o22.1's "5.4b = v23": 5.4b adds **no schema version** (v23 stays free).
       - The count is the number of `.reenqueue-<n>` claims in the job dir. `collect.sh` reports
         them (a new recorded marker); the snapshot header becomes `orcastudio-snapshot 2`, so a
         v1 snapshot fails `parse_snapshot` loudly (rule #9 belt; the trampoline already runs only
         the app's own `collect-<sha>.sh`, so an old collector cannot feed a new parser).
         `collect_and_classify` passes the reported count to `classify` instead of the literal 0.
       - The claim is made **no-clobber (`ln -sT`) inside the same server call and under the same
         per-account `flock` as the enqueue, after the slot check and before the enqueue** — the
         review-M5 rule ("persist the increment before the re-enqueue") held at the source of truth
         (Decision c): a laptop crash, a lost reply, two launches or two racing steps cannot repeat
         the enqueue, because a second attempt finds the claim and refuses.
       - **The two-wrapper guarantee** does not rest on the row check alone (a runner orphaned by a
         daemon SIGKILL is invisible to `tsp -l`, Decision l's N-4 residual): what holds is the
         wrapper's no-clobber `.started` (`ln -T`, l Part B item 5) on the local-ext4 job dir — a
         second wrapper in the same dir cannot publish `.started` and exits.
    4. **The re-enqueue call** (o item 5's "5.4 variant"), sent automatically by the poller on a
       `ReEnqueue` outcome (Decision d), in the status step, under the job's in-flight guard, after
       `ready_server`.
       - **The plan** is derived exactly as `pending_plan` derives a pending submit's (Anton): the run
         target's checks (`plan_checks`), host/root/socket unchanged, `write_local_dir` with the
         profile's **current** mask, and **no upload**; the expected NUL list (paths + sha256) is
         sent, and the server's sha check proves "this mask's derivation = the uploaded bytes".
         Never re-uploaded: if the mask (and so the aligned `%pal`, o14.2/ADR-025) or the ORCA path
         changed since the first submit, the shas differ and the job is **not** re-enqueued — it is
         finalised `failed` at once: "never started on the server, and the profile changed since it
         was submitted (core mask or ORCA path); start it again as a new job" (Anton: check and
         stop). A plan refusal (the profile is no longer a run target) ends the same way.
       - **The new `submit.sh reenqueue` mode**, stdin-fed, sharing `submit`'s steps under one
         `flock`: the job dir exists; the uploaded files match the expected list; **no** `.started`,
         `.exit_code`, `.cancelled`, no `.reenqueue-1`; **no tsp row in state queued or running
         holding the job dir as a whole token** on the recorded socket or `.enqueued`'s — finished
         rows are allowed (row 11 includes a wrapper that crashed before `.started`; row 9's
         predicate); then the same slot check (step 5); then the claim `.reenqueue-1` (`ln -sT`);
         then the enqueue exactly as step 8 (`TMPDIR=<job>/.tsp-out`, the current mask, the current
         wrapper sha path — `ready_server` installed it; nothing old is baked once the tsp entry is
         gone); then `.enqueued` replaced by rename, with the same `/proc/net/unix` post-condition.
         The old `.submitting` symlink stays (it is a claim, not a state); a stale `.tsp-out/` is
         harmless (tsp writes a new file in it). It answers with `submit`'s typed reply kinds. **Lock
         budget:** the extra `tsp -l` of `.enqueued`'s socket is folded into the existing socket
         probe when the sockets coincide, and the implementer re-derives and states the budget so
         the sum stays **below** the 40 s cap.
       - **Refusals.** Slot busy, a slot-check error and `lock-busy` are transient: no claim is made,
         the count stays 0, and the next status step tries again; the row stays `queued` and the
         record carries a distinct **`ReEnqueueWaiting { refusals, notified, notice }`** (a new
         `StatusStep` and record field with its TS mirror and a view gate keyed on the shown
         `re_enqueue` outcome — **not** o23's `pending_submit`, which belongs to a first submit and
         whose view requires `submit_pending_since`); the blockers' notice shows at the 3rd refusal;
         the waiting state resets on success or on any decided outcome other than `ReEnqueue`. The
         5.4c `submit_pending_since` flag is **not** set (it would route the job into
         `recheck_submit`, whose plain `submit` refuses on `.submitting`). Any **other** refusal
         (`upload-mismatch` aside, which 25.4's plan binding already finalises; `refused-kup`, which
         also clears the profile's `verified_at` as o13.3 says; an install failure; an unknown reply)
         is shown and counted per launch; at the **3rd** the row is finalised `failed` with that
         refusal's text (Anton). Refusals the next classify re-decides (`.started`, `.reenqueue-1`
         or a live row appeared) are not counted.
    5. **A second never-start is terminal `failed`** (Decision d), after a fetch of `.tsp-out/` and
       the markers as evidence, via `finalize_job_conn`, with the text "the job never started on the
       server after one re-enqueue (or the re-enqueue did not reach the queue); see `.tsp-out`" — one
       honest text for both cases, which the markers then tell apart. No third attempt; Retry submit
       stays refused for it (its label is `Classifier`).
    6. **`Indeterminate` count** (row 10). `Outcome::Indeterminate` gains `why` (the socket error,
       or "the `.started` read disagreed twice" for the retake case). The count is per launch, in
       `JobMemory` (like the sweep and refusal counts: a restart is a fresh look), consecutive per
       job. It is fed by the status step's `Indeterminate` and by o22.12.2's `CancelStopped` /
       `CancelDelivered(Indeterminate)`; a decided outcome resets it; a `CheckFailed` (no answer)
       neither counts nor resets. At the **3rd** consecutive pass the record carries a new field
       `undecided { passes, notice }` ("the server's state of this job could not be decided 3 times
       in a row: <why>") — not `check_error`, which stays the per-step error. No row write, no action
       (row 10's rule).
    7. **Ready on a not-installed collect** (Anton). The ordinary status step does not ready the
       server (label → collect), so after an app upgrade that changes the `collect` sha (5.4b does)
       every live remote job's collect answers `NotInstalled` until some submit, cancel or sweep
       reinstalls. From 5.4b: a status step whose collect answers `NotInstalled` runs `ready_server`
       once and collects again in the same step; a second `NotInstalled` is a `CheckFailed` as
       today. This closes the gap for o24's and every later script change.
    8. **Row 1 without `.cancelled`** (`Failed { CorruptStarted { cancelled: false } }`, assigned to
       no unit so far) becomes terminal `failed` with evidence, like o22.6's cancelled case: the
       wrapper's step-1a self-check makes it unlikely ORCA ran, and a corrupt `.started` cannot be
       swept (no `sid`); the text says so.
    9. **Texts.** Every "handled in unit 5.4b" string goes; the shown texts become the outcomes' own;
       the text guards forbid `unit 5.4b` in user-facing strings from now on (`text-guard.test.ts`,
       `text_guard_tests.rs`) — that is 25.9's own negative control. The view's
       `OUTCOME_NAME`/`OUTCOME_TONE` already cover `lost` and `re_enqueue`. Every new `StatusStep`
       variant (the re-enqueue sent, waiting, refused; the lost sweep and finalise; the never-started
       finalise) is mapped in `remote_state::next` with no wildcard, mirrored in TS, and handled in
       the `cancelNotice` switch.
    10. **Restart fidelity and the live checks** (Anton).
        - **Simulation (tests):** the classifier tables and the Lab — a stale `boot_id` in a real
          `.started` (→ `Lost { stale_boot }` → evidence → `lost`), a same-boot dead wrapper with a
          live session member (→ `sweep` → `lost`), an emptied rows file standing in for the dropped
          queue, with and without a finished row (→ `reenqueue` → a new row → row 9 `Queued`,
          `.reenqueue-1`, the new `.enqueued`), a second empty queue (→ `failed`), a changed mask
          (→ `failed` at once). The stub `tsp` may gain a `-K` that models P4 (a running job
          survives, the queued runner dies).
        - **Live on uni, with throwaway jobs, only when the slot's queue holds no real work** (a
          daemon kill touches the whole slot): (1) the prober `kill -9`s the wrapper of a throwaway
          running app job → same-boot `Lost` with real MPI orphans → sweep → evidence → `lost`;
          (2) a throwaway running job and a throwaway queued job on the slot, then the prober runs
          `tsp -K` on the app's slot socket → the running job survives (P4), the queued one is
          dropped → `ReEnqueue` → re-enqueued → it runs. Plus the regression check: normal jobs
          still classify, finish and fetch with the grown collect format and the new shas.
        - **Stale boot** needs a real reboot (the admin's machine): simulation-only; the first
          natural reboot of uni with a live app job is recorded when it happens (Open question b).
    11. **Gates and negative controls** (each must turn its test red):
        - Status: `Lost` round-trips `as_str`/`from_db` (control: no `from_db` arm → red); the
          `update_job_status_conn` arm stamps `completed_at` (control: missing → red); `lost` is not
          live in any listed predicate (control: one counting it → red); the TS chip (exhaustiveness
          guard).
        - Lost (fake server): stale boot → evidence → `lost` with the restart text, pending columns
          NULL (control: no terminal write → polled again, red; wrong text for `stale_boot` → red);
          same boot with orphans → ready, then sweep, finalise only after the session is empty or
          3 sweeps without progress (control: finalise before the sweep → red); evidence strikes.
        - Re-enqueue: the reported claim count reaches `classify` (control: literal 0 → no `failed`
          on the second never-start, red); `ReEnqueue` sends one `reenqueue` per pass (control: two →
          red); slot busy → no claim, `ReEnqueueWaiting` notice at the 3rd (control: claim before the
          slot check → red; the waiting state not reset → red); a changed mask → `failed` at once, no
          call sent with a mismatching list (control: re-enqueued anyway → red); 3 non-slot refusals
          → `failed` (control: unbounded → red); the second never-start → `failed` (control: third
          attempt → red).
        - Scripts (Lab, real `bash`): `submit.sh reenqueue` refuses on each of `.started`,
          `.exit_code`, `.cancelled`, `.reenqueue-1`, a queued/running row, a sha mismatch (one
          control per assertion), **accepts with a finished row** (control: any row refuses → red),
          and on success leaves the claim, the new `.enqueued` and the row; `cancel.sh sweep` kills
          a cwd-matching member, spares a foreign one, never writes `.cancelled`, removes `.tmp`,
          and signals nothing when the wrapper is alive and ours (controls: publish `.cancelled` →
          red; drop the cwd filter → red; drop the row-8 re-check → red); an unknown mode exits 2;
          `collect.sh` reports the claim under the v2 header (controls: claim not reported → red; a
          v1 header accepted → red); `.reenqueue-1` is in the download set and the LIST.
        - `Indeterminate`: the notice at the 3rd consecutive pass, reset on a decided one, unchanged
          by a `CheckFailed` (controls: no reset → red; notice at the 1st → red; `CheckFailed` resets
          → red).
        - Ready on `NotInstalled`: one ready + one re-collect, then `CheckFailed` (control: no
          ready → stays `NotInstalled`, red).
        - Row 1 without `.cancelled` → `failed` with evidence (control: left live → red).
        - Text guard: `unit 5.4b` forbidden (control: one string left → red).
        - The `cancel`/`collect` sha and install tests are updated, not bypassed.
    12. **Propagation** (marked where they stand, in this change): Decision d's "a counter in the
        local DB", l's "the `jobs` column … lands in unit 5.4", m2's "next to the re-enqueue
        counter", o1, o3.5's "keyed by the v21 counter" and its order (now: claim after the slot
        check), o4's "handled in unit 5.4" / "the column is v21's", o22.1's "5.4b = v23", o23.5's
        "5.4b takes v23", ROADMAP 5.4b ("incremented before … Its own schema version"),
        `wiki/modules/remote-jobs.md` ("The DB re-enqueue counter (a later schema version…)"); the
        `db.rs` version-history comment ("5.4b takes v23") changes with the code.
    13. **Wiki in the same change as the code:** `modules/remote-jobs.md` (Lost, the sweep mode, the
        server-side counter and the `reenqueue` mode, the waiting state, the Indeterminate count, the
        ready-on-not-installed step), `modules/frontend.md` (the `lost` status and the new notices),
        `modules/execution-backends.md` if it lists statuses, ADR-024 Consequences' `JobStatus` list,
        `wiki/log.md`, ROADMAP 5.4b.

    14. **DESIGN round 2 clarifications** (PASS WITH FINDINGS, 4 MED + 6 LOW; 14.2 and 14.3 decided by
        Anton). **They win over the items above where they differ.**
        1. **"Profile changed" is decided locally, without writing** (MED-A). The poller derives the
           input **in memory** with the current mask (as `plan_from` would, but `write_local_dir` is
           not called) and compares its digests with the local job dir as it stands — which holds
           exactly the bytes the enqueuing attempt uploaded. Differ → terminal `failed`, the local
           dir untouched, **no call sent**. Equal → that list is sent. In `submit.sh reenqueue` the
           step-3 marker and row checks run **before** the step-4 file check, and step 4 excludes
           `.submitting`, `.enqueued`, `.reenqueue-*` and `.tsp-out/`. A server `upload-mismatch` is
           then an "other refusal" (14.4), never the "profile changed" text. `submit.sh`'s existing
           "any row holds the job dir" refusal is filtered by state (`row_fields`) in this mode.
        2. **What the binding covers** (MED-B; Anton: take the current values). The digest binds only
           what is in the uploaded files — the aligned `%pal` **count**. A re-enqueue uses the
           profile's **current** ORCA path and core mask, as a retry does (o14.2); a mask edit that
           keeps the CPU count re-enqueues on the new cores. The `failed` text says exactly that: "never
           started on the server, and the core count of the profile changed since it was submitted
           (the input's `%pal` no longer matches); start it again as a new job". 25.4's "or the ORCA
           path" is withdrawn.
        3. **An unverified profile is a wait, not an end** (MED-C; Anton: wait). If `plan_checks`
           refuses because the profile is not a run target (its `verified_at` cleared by an edit, a
           failed or timed-out connection test, or a `refused-kup`), the re-enqueue makes **no ssh
           call** and the row stays `queued` in `ReEnqueueWaiting` with the notice "re-test the server
           profile to continue"; the next step after a passing test re-enqueues. It is not counted.
           So `refused-kup` is a count of one followed by this wait; 25.4's "3rd `refused-kup`" is
           withdrawn.
        4. **Only answered refusals count** (MED-D, o23.13.4's contact rule). An `Unknown` reply whose
           call's contact `Failed` is a lost reply: not counted, the next step re-decides. A ready or
           install that got no answer is a `CheckFailed`: not counted. Counted (3rd → `failed`): an
           answered refusal outside the transient set (slot busy, slot-check error, lock-busy) — e.g.
           `upload-mismatch`, `refused-kup`, an install refusal, an unreadable answered reply. **Never
           counted:** the transient set, a reply that never came, and the 14.3 unverified wait (no
           call is made) *(reworded by o25.15.7: the earlier "and the 14.3 wait" read as counted)*. "Refusals the next classify re-decides are not counted" is mechanised as:
           the count is kept only while the next classify is `ReEnqueue` again; any other outcome
           resets it.
        5. **Lock budget** (LOW-1): `submit.sh`'s budget sums to 37 s; one more `tsp -l` (2 + 1 s)
           would make 40 s, not below the cap. The reenqueue mode probes `.enqueued`'s socket **only
           when it differs** from the recorded socket and, when it does, a bound elsewhere in the mode
           shrinks so the sum stays < 40 s; the implementer states the arithmetic.
        6. **Mechanics** (LOW-4): a sweep's "wrapper alive" exit does not count toward its 3 (the job
           is re-classified, not swept); `Labelled` and `SubmitRechecked` neither count nor reset the
           `Indeterminate` run (only decided classify outcomes reset it); `ReEnqueueWaiting` is kept
           across `CheckFailed`, `CancelNotSent` and `CancelStopped`, cleared by any decided outcome
           other than `ReEnqueue` and by success, and sets `known = Shown(ReEnqueue)` so the view gate
           works (as o23.10 states for `pending_submit`).
        7. **Gates added** (LOW-3, LOW-5): the claim-after-slot-check order is a **Lab** gate (the
           fake server cannot see it); the local dir is byte-identical after a "profile changed"
           (control: rewritten → red); a success with `.submitting` and `.enqueued` present (control:
           no exclusion → red); a `.started` yields the marker refusal kind, not `upload-mismatch`
           (control: file check first → red); an unverified profile waits with no call (control:
           terminal → red); a lost reply is not counted (control: counted → red); `refused-kup`
           clears `verified_at`; `Indeterminate { why }` on the retake path; the "pending cancel was
           dropped" text; `Lost` reached from a `queued` row (label → Classifier → `lost`); the sweep
           removes `.tmp` (control: kept → red).
        8. **Live check (2) expectation** (LOW-6): the P4 survivor has no tsp row, so the slot scan
           counts it as a blocker: the re-enqueue waits `blocked` (notice after ~45 s) until the
           survivor ends, then runs. That is the expected sequence, not a failure.
        9. **Propagation** (LOW-2): o3.5's "no row" reads "no queued/running row (o25.4)"; o4's
           "shown, with 'handled in unit 5.4' … the row stays `Queued`/`Running`" gets an o25 mark.

    15. **Part A clarifications** (2026-11-18; found by the Part A implementer, settled by the
        orchestrator within o25). **They win over the items above where they differ.**
        1. **A never-start with the claim is confirmed before it is terminal** (closes a race o25 left
           open). The collector does not take the account lock, and the claim precedes the enqueue
           under it, so a re-enqueue call still running on the server — its reply lost — can have
           claimed and not yet enqueued when a collect reads the claim and no row: o25.5's `failed`
           would then leave an ORCA run nobody watches or fetches. Rule: with the claim present, a
           never-start is finalised `failed` only on **two consecutive never-start passes whose
           collects are ≥ 45 s apart** (45 s > the 40 s cap on any `submit.sh` call under the flock,
           so any re-enqueue call that could still enqueue has ended). The 45 s bound the gap between
           the two **server reads** (CODE review F2): the first pass is remembered when its collect
           **ended**, and a confirming pass counts only if its collect **started** (the step's time
           before `collect_readying`) at least 45 s after that. Per launch, in `JobMemory`; any
           other verdict resets it (a step that decided nothing keeps it); the first such pass, and any
           consecutive one sooner than 45 s, is shown, not terminal, with a neutral text. The time is
           the poller's injected clock. Gates: one pass → not terminal (control: terminal at the
           first → red); two passes < 45 s apart → not terminal (control: no spacing check → red);
           two passes ≥ 45 s apart → `failed`; another verdict between them restarts it (control: not
           reset → red); with a slow collect, a confirming pass whose collect starts 44 s after the
           first collect ended is not terminal (controls: the first timed at its collect's start → red;
           the confirming one timed after its collect → red).
        2. **The count is `.reenqueue-1` only**: the collector reports `reenqueue_claim yes|no` from
           `path_exists` (error-aware), not a glob over `.reenqueue-<n>` (whose readdir failure would
           read as "no claim"); the re-enqueue refuses on `.reenqueue-1`, so no other claim exists.
        3. **`StatusStep::Finalised` is reused** for the `lost` and never-started terminal writes
           (`status` `lost`/`failed`, `outcome` the verdict); o25.9's list of new variants is satisfied
           by it — the new variants are `lost_swept`, `re_enqueued`, `re_enqueue_waiting`,
           `re_enqueue_refused`.
        4. **`cancel.sh sweep` exit 5** ("not row 8": no parsable `.started`, or `.exit_code` /
           `.cancelled` present) beside exit 4 ("wrapper alive"); both signal nothing and neither is
           counted.
        5. **Smaller readings:** the unverified wait shows its notice at once; `Labelled` ends the
           re-enqueue's waiting state; any other plan refusal (host or root moved, the input refused)
           ends the job `failed` with its text, and a local DB/IO error is `CheckFailed`; the "core
           count changed" text is used when exactly `input.inp` differs, any other difference named as
           it is; an `Unknown` reply with no call made is counted; an unparsable `.enqueued` in the
           re-enqueue form is a counted refusal; the dropped-cancel note applies to the 5.4b evidence
           kinds only; a `refused-kup` clears the stamp even when the row changed (as
           `record_attempt` does); the record's `undecided` field is null below the 3rd pass. "Any
           other plan refusal → `failed`" is reachable only through a deleted or edited profile, which
           o item 2 refuses while the job is non-terminal (`refuse_while_live`): a belt, not a path.
           Gates (CODE review F3, each with a control): an `Unknown` with no call made is counted; a
           `collect.sh` claim read error ends the snapshot (an `error` record), never "no claim"; a
           `Labelled` step ends the re-enqueue's waiting state.
        6. **`job_dir_files`**, the pure half extracted from `prepare_job_dir_with`, validates every aux
           name before anything is written (before, `input.inp` was written ahead of an invalid aux
           name's error); the existing tests are unchanged and green.
        7. **Wording** (CODE review F7): o25.14.4 is reworded in place so the unverified wait reads as
           never counted (it never was, in the code). Named residuals, in `modules/remote-jobs.md`: a
           stray `.started.tmp.<pid>` left by a wrapper killed between its temp write and its link is
           an extra file to the re-enqueue's file check — an `upload-mismatch`, counted, so `failed`
           after 3; and a sweep exit 4/5 is not counted, so a job whose shell and Rust predicates
           disagreed would be swept forever — their agreement is the parity tests' through
           `cancel.sh check`.
        8. **The view (Part B)**: the record's `re_enqueue_waiting` also carries `last` (the wait it
           names), so a busy slot's blockers are listed as a pending submit's are; a never-start
           awaiting its confirmation is shown as waiting ("never started — confirming"), never as a
           failure.

26. **Unit 5.5: the memory and disk preflight** (2026-11-18; realises Decision h). Decided by Anton:
    **warn, never block**; the warning shows **before Create** with a one-click fix, plus a fresh check
    at submit; **local jobs too**; the **local default `%maxcore` is lowered** to a value that fits;
    derived local fan-outs are **out of scope** *(o27: fan-out children are fitted to their chosen target)*; **one estimator, in Rust**; the live gate runs
    **after the commit**. The rest are the orchestrator's. DESIGN round 1: FAIL (1 HIGH + 5 MED +
    7 LOW), applied in this text. Facts: [orca/memory.md](../orca/memory.md) (ORCA 6.1.1, measured
    the same day).
    1. **The cap-based estimate.** From the job's input and its run target:
       **U = n × (m + 100) + 140 MiB**, where
       - m = the input's `%maxcore` value (MiB, I — memory.md), or ORCA's default **4096** if absent
         (the value M, its unit I);
       - n = what the backend will actually run:
         - **local:** always `resolve_cpu_config`'s count (the preset's ranks, or Custom's
           `cpu_nprocs`, with its fallbacks) — `align_pal_nprocs` rewrites an explicit `%pal` in
           **both** directions (ADR-025 item 4), so the input's own `%pal` is ignored;
         - **remote:** `min(explicit %pal nprocs, the mask's distinct logical CPUs)` or, without
           `%pal`, the mask count (o14.2's downward alignment);
         - a `! … PALn` keyword, with or without `%pal`, makes n = max(that n, the backend's count) —
           which of the two ORCA honours is ADR-025's open question, so the larger is assumed.
       - +100 MiB per rank and +140 MiB once are the runtime overheads read off memory.md's table (I).
       U is an **estimate from the cap, not an upper bound**: real use is usually far lower (the
       measured Freq used ~459 MiB per rank under a 2000 cap), and a cap that binds is exceeded
       (1.93× at 100) — heavier modules' overshoot is unmeasured. The warning says so.
    2. **One estimator, in Rust** (Anton). A pure `memory_estimate(input, target)` (and its Tauri
       command, called debounced from the New Job editor and on target change) reuses
       `read_pal_nprocs`, the mask parser (`parse_core_mask`/`distinct_cpus`) and
       `resolve_cpu_config`; it gains a `read_maxcore` (case-insensitive `%maxcore N`, a simple
       directive with no `end`, after stripping `#` comments as `read_pal_nprocs` does; two
       `%maxcore` lines or a malformed value after stripping → "cannot read the input's memory
       setting", no estimate — rule #9, never guess). The submit-time check calls the same function.
    3. **When it warns (policy, not a measured threshold):** U > **0.9 × MemTotal** of the target
       (10 % for the OS), or free space on the target's job root < **10 GiB** (the largest measured
       job dir is 183 MB, a mid-run Freq scratch 180 MB; heavier methods unmeasured — a conservative
       floor). Decision h's "nprocs ≤ physical cores" bullet is dropped (no input can oversubscribe:
       remote `%pal` is aligned down to the mask's **logical** CPUs, local to the preset). Worked: uni,
       builder default 24 × 2000 → U ≈ 49.4 GiB < 0.9 × 62.75 = 56.5 GiB → no warning; a hand input
       without `%maxcore` (24 × 4096) → ≈ 98.5 GiB → warns.
    4. **The proposal P** = ⌊((0.9 × MemTotal − 140) / n − 100) / 100⌋ × 100 MiB (the builder's
       step); P < 300 → the warning says the target is too small for n ranks at any useful `%maxcore`
       and proposes nothing. Worked: uni at 24 ranks → 2300; laptop (15.25 GiB) at 8 ranks → 1600.
       (`orca/performance.md`'s older "~1400 MB at 8 ranks" table has no recorded derivation; P, from
       memory.md's measurements, governs.) The button "Set `%maxcore` to P" edits the **editor buffer**,
       one deterministic rule (as `align_pal_nprocs` places `%pal`): replace the single existing
       `%maxcore` line, else insert `%maxcore P` right after the **first** `!` line, else at the top —
       never silently, only before Create (the input is immutable afterwards, ADR-025 item 6).
    5. **The local default is lowered** (Anton). When the target is local, the builder's `%maxcore`
       field defaults to the local P (from `memory_estimate`'s proposal for the current preset; 2000
       if the host facts are unreadable) — visible in the field and in the generated input, so not a
       silent insertion; the remote default stays 2000. The local fan-outs that build from
       `DEFAULT_BUILDER_STATE` (re-opt, OptTS, scan/NEB refines, connectivity) use the same local P
       through one frontend accessor, so they fit too *(o27: the fan-outs now take the chosen target's value
       from `fitted_maxcore` as a builder argument; the accessor stays for New Job and the CREST buffer)*. They get **no warning of their own**: derived
       local fan-outs are out of scope (Anton) — named here and in Open.
    6. **Where the numbers come from.**
       - **Server, stored at the connection test:** `head -5 /proc/meminfo` (MemTotal in kB = KiB —
         M by a determiner: on the laptop `MemTotal × 1024` = `getconf _PHYS_PAGES × PAGESIZE` =
         `free -b` total = 16 372 129 792) and `df --output=avail,target -B1 <root>` (**not** `-P`,
         which conflicts with `--output` on coreutils 9.4 — M); df's row parses as first token = bytes,
         rest = target. Stored in **schema v23** nullable columns on `server_profiles`:
         `mem_total_kib`, `disk_avail_bytes`, `host_facts_at`. **Written only inside
         `set_profile_verified_conn`'s `UPDATE`** (the same target-bound `WHERE`, 6c), with **NULL on
         a failed or unparsable read** (old values are never kept); **`clear_verified` NULLs them**
         too (n5 target edit, n6 non-full-pass re-test, and the `refused-kup` clears). **Recorded,
         never gating** (n9): a failed read does not fail the test and does not clear `verified_at`.
         The existing `findmnt -no FSTYPE --target` check (n8's ext4 allow-list) is left unchanged;
         the df read names its own mount.
       - **Server, fresh at submit:** `prepare.sh` (stdin-fed — `STDIN_SCRIPTS`, no sha/install
         change) also reports MemAvailable and the root's free bytes. **Recorded, never gating:** each
         read is bounded (`timeout -k 1 N </dev/null`), a failed read is a `-` fact — never `die`,
         never `error`/exit 3 — and `parse_prepare_reply` accepts its absence, because `ready_server`
         is shared with cancel delivery, sweep, Lost, re-enqueue, the pending re-check and
         `collect_readying`, none of which may break on a df failure. The `CALL_TIMEOUT` budget comment
         (`ssh_backend.rs` "prepare's three = 28 s") is re-derived. `ready_server` returns the facts of
         its last successful prepare. Rust compares U (same estimator) with **MemAvailable** (other
         users' load counts now) and free space with 10 GiB, and returns a **separate**
         `memory_notice` in `SubmitResponse` (beside o14.2's `%pal` `notice`; the view shows both) — on
         a user-initiated Create & Run and Retry; the poller's pending re-check and re-enqueue show
         nothing (o23/o25 already gate those).
       - **Local:** `host_resources` reads `/proc/meminfo` MemTotal and `statvfs` of the app's data
         dir (`f_bavail × f_frsize`, matching df's Avail; `libc` is already a dependency), behind a
         path seam for tests; nothing stored.
    7. **Where it shows.** On the New Job screen, for the selected Run On target and the current
       buffer: one `role="status"` row (non-blocking, like the parity warning), recomputed on edit and
       target change, with U, the target's RAM and its date ("measured at the last connection test,
       <date>" for a server), free disk, P and the button. Server facts NULL → "server memory unknown —
       re-run the connection test", no estimate. Create and Create & Run are never disabled by it.
    8. **Not in scope / Open:** derived local fan-outs' warnings (Anton; they use the fitted local
       default instead; *o27: a server child gets the remote submit's memory notice*); per-module memory needs; peak scratch; choosing n automatically; the
       overshoot of a binding cap beyond memory.md's note.
    9. **Gates and negative controls** (each must turn its test red):
       - Estimate: m explicit / absent (4096); n local = the preset's count even with `%pal nprocs 4`
         in the input (control: the input's 4 used → red); n remote = min(explicit, mask) and the mask
         when absent (control: no min → red); `PALn` → max (control: ignored → red); overheads
         (control: dropped → red); `read_maxcore` with a comment line, `%MaxCore`, two lines,
         malformed (control: first value taken on two lines → red).
       - Thresholds and P: the uni-default case does not warn at 0.9 (control: 0.75 → red); the
         boundary (`>`), the disk boundary, P's rounding, P < 300 → no proposal.
       - Button edit: replace / after the first `!` / at the top (controls: a duplicate line → red;
         an insert inside a `%pal` block → red); unavailable after Create.
       - Stored facts: strict parse of the memory.md fixtures; a failed read → NULL and the test still
         passes with `verified_at` set (control: failure fails the test → red); written only under
         `set_profile_verified_conn`'s `WHERE` (control: a separate write → a host edit during the
         test stores the old host's RAM → red); `clear_verified` NULLs them (control: kept → red);
         `df -P --output` never used.
       - prepare: a failing `df` stub leaves `ready()` true and a cancel delivery succeeds (control:
         `die` on df failure → red); the facts' absence parses.
       - Notices: `memory_notice` separate from `notice`, both shown on submit and Retry (control: one
         overwrites the other → red); never a refusal (control); not on poller-sent submits.
       - View: NULL facts → "unknown", no estimate (control: NULL read as 0 → red); Create never
         disabled (control: disabled → red); the local default field shows P (control: 2000 → red).
       - Migration v23: additive, nullable, a v22 fixture keeps every profile (control: NOT NULL →
         red); `SCHEMA_VERSION` 23.
    10. **Live gate (Anton, WebKitGTK), after the commit** (Anton): before the code reaches his
        checkout he stops `tauri dev` and backs up the DB (the established rule — a running watcher
        migrates the real DB); after the commit he restarts it (v22 → v23), re-runs uni's connection
        test, and checks the warning row and the button for the local target and for uni with a
        hand-written input lacking `%maxcore`, and the local default field. Anything wrong → a
        separate fix commit.
    11. **Propagation (in this change):** Decision h's bullets marked; ADR-025 item 7 and Open get a
        pointer to o26 and memory.md (local now covered; MB = MiB); `orca/gotchas.md`'s "future-unit
        candidate" and "only hand-written inputs run remotely" point to o26.
    12. **Wiki in the same change as the code:** `modules/server-profiles.md` (stored facts, the
        clears), `modules/remote-jobs.md` (prepare's facts, the notice), `modules/execution-backends.md`
        (local resources), `modules/frontend.md` (the warning row, the local default), the schema
        history (v23), `wiki/log.md` (decision + feat), ROADMAP 5.5.

    13. **DESIGN round 2 clarifications** (PASS WITH FINDINGS, 1 HIGH + 3 MED + 9 LOW; the
        orchestrator's, within Anton's decisions). **They win over 26.1–26.12 where they differ.**
        1. **Two targets on the New Job screen** (H-1). "Create Job" makes a draft that can only ever
           run **locally** (o20.2; an MCP draft is the exception: ADR-027 M4c amendment), while "Create & Run" runs on the selected target. The row therefore
           evaluates **Local for Create** and **the selected target for Create & Run**, and shows both
           verdicts when they differ (one line each, each with its own button if it warns). Gate:
           select = a server, a no-`%maxcore` input → the local verdict warns (control: Create
           evaluated against the select → red). The builder's default follows the **selected** target
           (26.5) and only while the user has not touched the `%maxcore` field.
        2. **The submit-time memory threshold** (M-1): `slot_count` is 1, so a job submitted behind our
           own running job waits for it. With **no** live remote job of ours on that profile, warn when
           U > 0.9 × MemAvailable; **with** one, compare with 0.9 × MemTotal (MemAvailable then
           already has our running job subtracted, a false positive in the common "queue two jobs"
           case) and show MemAvailable as context only.
        3. **No local submit-time check** (M-2): the local `submit_job` returns nothing today and stays
           so; a preset change between Create and Run (e.g. Interactive 8 → Max-throughput 12) is
           uncovered — named in Open (26.8).
        4. **The fan-out accessor** (M-3) *(superseded for the five fan-outs by o27.3: a required builder
           argument from `fitted_maxcore`)* is a frontend cache of the local P: loaded at app start,
           re-read when the Settings CPU preset changes; before it loads or if the host facts are
           unreadable it yields 2000 (today's value — no regression); a P < 300 yields 300. Every
           fan-out builder (`scene/optts.ts`, `scene/reopt.ts` incl. connectivity, `crest/reopt.ts`,
           the scan/NEB refines) takes its `%maxcore` from it. Gate: each emits the accessor's value
           (control: one keeps `DEFAULT_BUILDER_STATE.maxcore` → red).
        5. **One parser for the button too** (L-7): the edit is a Rust command (`apply_maxcore(input,
           P)`) that uses `read_maxcore`'s own locator and returns the new text; a commented-out
           `# %maxcore 3000` is never "replaced". Comments are stripped by the `#…` rule of
           `src/editor/enclosing-block.ts` (the app's existing rule; ORCA's comment syntax has no
           rule-#10 record) — **not** "as `read_pal_nprocs` does" (it strips nothing; L-1).
        6. **Out-of-order estimates** (L-6): each `memory_estimate` request carries a sequence number
           and the view keeps only the latest; gate (control: an older reply applied → red).
        7. **Wording** (L-3, L-4, L-9): "no input can oversubscribe" holds for `%pal` only — a `PALn`
           that ORCA honours, or a Custom preset whose `cpu_nprocs` exceeds its mask, can (o26.1 already
           assumes the larger); m = 4096 is measured on 6.1.x only (other versions unmeasured — an
           over-estimate at worst); `host_facts_at` is set when at least one fact was read, and each
           fact is NULL independently.
        8. **Gates added** (L-6, M-3, H-1, and `host_resources`): the ones above, plus a
           `host_resources` fixture gate (a seam path to a fixture `/proc/meminfo`; a tmpdir `statvfs`).

    14. **Part A clarifications** (2026-11-18, the implementer's report on Part A; accepted by the
        orchestrator within Anton's decisions). **They win over 26.1–26.13 where they differ.**
        1. **Submit-time MemTotal** is read fresh by the same prepare call as MemAvailable (`head -5
           /proc/meminfo` gives both), not taken from the stored `mem_total_kib`.
        2. **`memory_notice` also says what was not checked** ("memory not checked: …", "free disk not
           checked: …" — an unread fact, an unreadable input, a database read failure); `None` only when
           everything fits or the attempt never reached the server's facts.
        3. **NULL server facts → "no estimate" (26.7) is the view's rule:** Rust still returns U with
           `ram.state == "unknown"` and no P; Part B hides U whenever `ram.state == "unknown"`.
        4. **The connection test's `df`/`meminfo` reads are bounded too** (`timeout -k 1 3`), so a hung
           df cannot run the test into `CONNTEST_TIMEOUT` and clear the stamp (which would gate).
        5. **The wire headers stay version 1** (`orcastudio-conntest 1`, `orcastudio-prepare 1`): both
           scripts are stdin-fed, so no deployed copy can lag, and the new records are additive.
        6. **`apply_maxcore` replaces a single malformed `%maxcore` line** (same locator) and refuses two.
        7. **`PALn`** is any `PAL<digits>` token on a comment-stripped `!` line; several → the largest.
        8. **The `f_bfree` control is filesystem-dependent:** it bites where the statvfs'd fs has a root
           reserve (the dev laptop's ext4 `/`), not on a reserve-free fs (tmpfs).
        9. **Test and scope notes** (26.9 items 8, 9, 11 of the report): existing tests were edited only
           where the new fields or version require it (`migrate_v21_to_v22` asserts `SCHEMA_VERSION`
           rather than 22, `assert_cleared` covers the host facts, fixtures carry `df`/`meminfo`, the
           stamp helper passes host facts, `SubmitAttempt` literals add `memory_notice`); the
           "duplicate line" control goes red through `apply_maxcore`'s own post-condition; the view gates
           of 26.9/26.13 (NULL shown "unknown", Create never disabled, the local default field, an older
           reply applied, the fan-out accessor) are Part B's.
        10. **A pending-only job counts as live** (verifier F3, accepted as worded in 26.13.2): "a live
            remote job of ours" is any other `queued`/`running`/`cancelling` remote job on the profile
            (`live_remote_jobs`), so a job still pending its submit also switches the comparison to
            0.9 × MemTotal.
        11. **The warning row is a disclosure, closed by default** (Anton, 2026-11-19, after the live
            gate): a one-line summary with U and the threshold per warning target (`uni: memory
            unknown` for an unread RAM), and the full lines with the "Set %maxcore" button one click
            away; the open state is per New Job visit. o26.7's intent holds: it warns, never blocks.
        12. **`apply_maxcore` keeps the input's line ending** (2026-11-19): CRLF throughout stays
            CRLF; LF, or a mix, is written LF (it had always written LF).

27. **A run target for the five fan-outs** (2026-11-25; amends o20.2, the o26 header, o26.5, o26.8,
    o26.13.4 and ADR-027 decision 4's server `%maxcore`). Anton reported that the connectivity check
    of a TS that ran on uni cannot run there: every fan-out submits `target: null` by o20.2.

    Decided by Anton (2026-11-25):
    - **All five fan-outs** get the choice.
    - The **source job's target is preselected**.
    - A server child gets **that server's fitted P**.
    - The navigating refines **submit through the child's detail**, as Create & Run.
    - A fan-out choice **does not write** `last_run_target`.
    - **Unknown server RAM → 2000; P below 300 → 300**, for fan-outs and MCP alike (DESIGN H2).
    - **The run target is pre-checked before anything is created**, and a still-refused submit leaves
      an honestly labelled draft (DESIGN H1).
    - **Re-opt stops at the first child that is neither enqueued nor waiting for the slot** (DESIGN M2).

    The rest are the orchestrator's. DESIGN round 1: FAIL (2 HIGH + 5 MED + 12 LOW), applied in this
    text. Anchors are at `ed6fbb8`.
    1. **Scope: the five fan-outs.** Each creates a child and today submits with `target: null`:
       - **connectivity:** `src/spectrum/ConnectivityPanel.tsx:154-155`, two children polled on the
         page;
       - **DFT re-opt:** `src/screens/JobDetailScreen.tsx:357`, "Re-optimize top N", N children
         aggregated on the page;
       - **scan-profile OptTS refine:** `src/scan/ScanProfilePanel.tsx:257`, opens the child;
       - **NEB-band refine:** `src/reactions/NebBandPanel.tsx:612`, opens the child;
       - **2D-surface refine:** `src/scan/ScanSurface2dPanel.tsx:141`, a grid-node click, opens the
         child.

       `crest/reopt.ts` is not a fan-out: it loads an input into the New Job editor
       (`CrestPanel.tsx:291-296`), whose own Run on applies. Its buffer still carries the local P
       (Open). No other path creates and submits a derived job.
    2. **The choice.**
       - **The select.** A `RunTargetSelect` component is extracted from New Job's inline select
         (`NewJobScreen.tsx:2141-2165`, `#job-run-on`). It keeps the same options, disabled reasons
         and unlisted option. New Job's behaviour is unchanged. Each fan-out shows the select next
         to its trigger. The 2D surface has no button (its trigger is a node click), so the select
         sits above the grid.
       - **The options** are `runTargetOptions(list_server_profiles)` (`src/jobs/remote.ts:688`),
         Local included.
       - **The preselect** is a pure `resolveSourceTarget(options, source.backend_id)`:
         - the source's `backend_id` is preselected while it is among the options **and enabled**;
         - otherwise Local;
         - a NULL `backend_id` (local, ADR-023; a deleted profile, ON DELETE SET NULL) → Local;
         - a failed profile load → Local, with the error shown;
         - a choice made while the load is pending wins (as o20.1).

         `backend_id` is written at persist (`ssh_backend.rs:440`) and records where the source
         **ran**. A fan-out's source always has results, so a source that ran on uni preselects uni.
       - **The target is captured once, at the click.** The same value goes to the fit (item 3) and
         to the submit or the `openDetail` call (item 4). A later change of the select affects only
         the next click.
       - **It writes nothing.** Not `last_run_target` (Anton: it would silently move New Job's
         preselect; the only writer stays `NewJobScreen.tsx:1470`). Not `mcp_target`: the children
         are `origin = 'user'`, and the schema's `CHECK (mcp_target IS NULL OR origin = 'mcp')`
         (`db.rs:166`) is the guard.
    3. **`%maxcore` is fitted to the chosen target by one function in Rust.**
       - **The shared core.** Rust already answers "the app's `%maxcore` for this target" for MCP:
         `mcp::preflight::mcp_maxcore` (`src-tauri/src/mcp/preflight.rs:65-76`, ADR-027 decision 4).
         Its core becomes one shared `fitted_maxcore_for(target)`. `mcp_maxcore` calls it, and so
         does a new **read-only** Tauri command, `fitted_maxcore(target: Option<profile id>)`.
       - **The rule, the same for both callers:**
         - **Local:** `local_fitted_maxcore_with`, unchanged (P; 300 when P is below it; 2000 when
           this machine's RAM is unknown).
         - **A server:** P from the 5.5 proposal (`proposal_mib`). Its inputs are the stored
           `mem_total_kib` and n = the distinct logical CPUs of the profile's core mask. These are
           the ranks `align_remote_pal` gives an input without `%pal` (`ssh_backend.rs:343-348`),
           which every fan-out child is (the builders write no `%pal`, `build-input.ts:130`; the
           method slice drops `PAL*`, `compare.ts:671`).
           - Worked, per o26.4 and [orca/memory.md](../orca/memory.md): uni, 65 795 232 KiB at 24
             CPUs → threshold 57 827 → (57 827 − 140) div 24 − 100 = 2303 → **2300**.
         - **P below 300 → 300** (Anton). This is a change for MCP, which used 2000 there. P below
           300 means memory is tight, so 2000 was the worse guess. ADR-027 carries the pointer.
         - **Unknown RAM → 2000** (`SERVER_DEFAULT_MAXCORE_MIB`). Unknown means never read, or a
           read that failed or did not parse during a passing test (o26.6).
         - **No core mask, or an invalid one:**
           - MCP keeps 2000, as today.
           - The fan-out command returns an **error**, because such a profile is not a run target
             (`run_target`, `ssh_backend.rs:401-411`).
         - **An unknown or deleted profile id** is an error.
       - **The edge.** A `! PALn` in re-opt's free-text method makes o26.1's n = max(PALn, mask
         count), so the fitted P can be too large for that input. The remote submit's memory notice
         (o26) reports it. Named, not fixed.
       - **The builders take `%maxcore` as a required argument:** `buildReoptInput` (so
         `buildConnectivityChildren`) and both paths of `buildOptTSInput`. Every caller is a
         fan-out. `localMaxcore()` stays only for `crest/reopt.ts` and the New Job form
         (`useLocalMaxcore`). The o26.13.4 gate (`src/memory/fanout-maxcore.test.ts`) is rewritten
         to the argument.
       - **A runtime post-condition** in each builder runs after the input is built and before
         anything is created, like the charge check. The input has **exactly one** `%maxcore`,
         equal to the argument; otherwise it throws.
    4. **The pre-check, and where the child is submitted.**
       1. **The pre-check (Anton, H1).** The handler awaits `fitted_maxcore(target)` before
          creating anything. For a server, that call fails unless the profile is a current run
          target. A failure **refuses the fan-out with no job created** ("could not prepare a job
          for <target>: …"). Rule #9: never build with a guessed value. After this, a pre-persist
          refusal is only a race.
       2. **One shared handler core.** A pure-plus-thin `runFanout` covers fit → build → create →
          assign the group → submit or open. It is what each fan-out calls, so every per-fan-out
          control bites on shared code (the panels have no render tests).
       3. **The navigating refines** (scan profile, NEB band, 2D surface) no longer call
          `submit_job`. They:
          1. create the child;
          2. assign the group;
          3. call a **required** `onOpenJob(id, target)` prop that opens the child's detail with
             auto-run and that target.

          The prop replaces today's optional `onOpenJob?: (id) => void`, which is wired to
          `openDetail(id, false)`. It is threaded App → JobDetailScreen → ResultsCard → panel, so a
          missing callback is a type error, never a silently unsubmitted draft.
       4. **Connectivity, re-opt and the detail's auto-run** all submit through one helper,
          `submitChild(id, target)`. It invokes `submit_job` and returns the outcome plus
          `submitNotices`' three texts. The detail's existing auto-run block
          (`JobDetailScreen.tsx:430-452`) is moved onto it, so there is one submit-and-notices path.
       5. **The outcomes it reports** (`SubmitOutcome`, `ssh_backend.rs:273-288`):
          - `Enqueued`;
          - `NotClaimed` with `Blocked` or `SlotCheckFailed` → waiting for the slot (o23);
          - any other `NotClaimed` (an unreachable server at prepare/install/upload, a refused
            submit) → not on the server, Retry in the detail;
          - `KillUserProcesses` → not on the server, and the profile stops being a run target until
            a connection test passes;
          - `FailedAfterClaim` → submit interrupted, cancel only;
          - `Unknown` → the reply was lost, and the label call decides.

          A pre-persist `Err` (item 5) is not one of these.
    5. **A refused submit leaves an honest draft** (Anton). A pre-persist `Err` from `submit_job`
       (the profile stopped being a run target between the pre-check and the submit) leaves the
       created child as a `draft`.
       - **Re-read the row first.** An `Err` can also come **after** persist (a database error at
         `record_attempt`, `ssh_backend.rs:511`), so the handler re-reads the row before calling it
         a draft, and names its actual status otherwise.
       - **The message** names the draft's title and the reason, and says: "fitted for <server>
         (`%maxcore` P) — the Jobs table can only run it locally, where P may not fit; re-run the
         fan-out instead". It replaces the false "no jobs created" / "no job created" wording
         wherever a child may already exist (`JobDetailScreen.tsx:370`, `ConnectivityPanel.tsx:252`,
         the 2D banner).
       - **Nothing is rolled back.** The draft keeps its group and its pathway membership
         (`create_optts_job_conn` attaches it, `commands/jobs.rs:140-142`).
       - **Connectivity records both child ids right after they are created,** before any submit,
         in state and `localStorage`. If forward is refused (pre-persist) or ends not on the server,
         backward is **not** submitted: it stays a draft, and the message names both. A new
         "Verify" can then never create a third and fourth child while two are live.
       - **Re-opt stops at the first child whose outcome is neither `Enqueued` nor waiting for the
         slot** (Anton, M2). That child stays as it ended: a draft, not on the server, or
         interrupted. The rest are not created. The message counts by outcome, e.g. "2 queued,
         1 waiting for the slot, 1 not on the server (Retry in its detail), 2 not created". An
         unreachable server therefore costs one prepare timeout, not N.
    6. **Children's labels on the fan-out pages.**
       - **Shared labels.** Connectivity's `ChildBadge` and re-opt's aggregate (`reopt-aggregate.ts:173-183`)
         take a remote child's label from the same pure derivation the detail uses (o19's remote
         view), never a re-derivation: waiting for the slot, not on the server (open the job to
         Retry), cancelling, lost. A `draft` child reads "not submitted (draft)".
       - **Connectivity's `isTerminal`** (`ConnectivityPanel.tsx:406-408`) adds `lost`, `completed`
         with an `error_message` (a resting state that today polls forever, a defect older than
         o27), and `draft`.
       - **Connectivity's failure banner** shows on `failed` or `lost` with the child's
         `error_message`, replacing the local-only "Re-run after fixing the input"
         (`ConnectivityPanel.tsx:431`).
       - **The navigating refines** inherit the detail's remote view unchanged.
    7. **The wording follows the choice.** The five "runs locally on this machine" sites that o20.2
       required now name the target selected at the click: "runs on <profile name>" or "runs
       locally on this machine". The sites are `ConnectivityPanel.tsx:438`,
       `JobDetailScreen.tsx:363`, `ScanProfilePanel.tsx:270`, `NebBandPanel.tsx:625` and
       `ScanSurface2dPanel.tsx:170`. They are checked in Anton's live gate, not by a unit test (as
       o20.2). The o27.5 draft message applies to the fan-outs that submit on their own page. The
       navigating refines show the detail's Create & Run notices.
    8. **Rust.**
       - The shared `fitted_maxcore_for` core.
       - `mcp_maxcore` rewired to it, with P < 300 → 300.
       - The read-only `fitted_maxcore` command.

       There is no schema change and no change to `submit_job`, so `tauri dev` migrates nothing.
    9. **Negative controls** (each must turn its test red):
       1. **`resolveSourceTarget`.**
          - An enabled source target → preselected.
          - Disabled → Local; deleted → Local; NULL → Local.
          - Dropping the enabled check turns the disabled case red.
       2. **`fitted_maxcore_for`.**
          - uni facts → 2300.
          - A mask `0-2` on fixture facts → the P for n = 3.
          - Unknown RAM → 2000; a tiny RAM → 300; Local equals `local_fitted_maxcore_with`.
          - MCP's `mcp_maxcore` equals the core for the same server.
          - Each of these turns red:
            - dropping the 300 clamp;
            - using the host's CPU count, or the local preset's ranks, for a server;
            - returning 2000 for a known RAM;
            - MCP keeping its own P < 300 rule.
       3. **The fan-out command.**
          - A profile that is not a run target, or has no mask → error, and no job is created.
          - Letting it fall through to 2000 turns the case red.
       4. **`runFanout`, all five fan-outs.**
          - The chosen server's value reaches the child input (mocked command).
          - That **same captured** target reaches `submitChild` or `onOpenJob`.
          - Each of these turns red:
            - hard-coding `target: null`;
            - passing `localMaxcore()`;
            - reading the select again after the await.
       5. **The builder post-condition.** A builder that ignores its argument, or emits two
          `%maxcore` lines, throws. Removing the check turns the test red.
       6. **No fan-out writes `last_run_target`.** Writing it turns the test red.
       7. **A refused submit names the draft** and the "fitted for <server>" sentence. The old "no
          jobs created" text turns it red.
       8. **Connectivity.**
          - The ids are persisted before the submit; a refused forward does not submit backward.
          - `lost`, `completed` with an error, and `draft` are terminal.
          - Each turns its test red when reverted.
       9. **Re-opt stops after the first child that is not enqueued and not pending.** Carrying on
          turns the test red.
    10. **Docs updated in the same change:**
        - **In this ADR:** pointers in o20.2, the o26 header, o26.5, o26.8 and o26.13.4.
        - **ADR-027:** pointers in decision 4's server `%maxcore` rule and in M4c's "Who never
          reaches the refusal".
        - **`modules/remote-jobs.md`:** l.1177-1184.
        - **`modules/frontend.md`:** l.50-56, l.171-179, l.336-357, l.996-1017.
        - **`modules/execution-backends.md`:** the new command.
        - **`modules/mcp-server.md`:** l.773, plus the P < 300 change.
        - **The fan-out module pages:** `scan-surface-2d.md`, `reactions-ui.md`,
          `conformer-reoptimization.md`.
        - **`ROADMAP.md`:** l.1469 and l.1564.
        - **Code comments:**
          - the six that cite o20.2;
          - `JobDetailScreen.tsx:356` ("The fan-out runs on this machine");
          - `ConnectivityPanel.tsx:404-405`;
          - the `src/memory/local-maxcore.ts:7-9` header;
          - `src/App.tsx:65`.
    11. **Out of scope, named in Open:**
        - **New Job's server default stays 2000 (o26.5),** while a fan-out child on the same
          server gets P. Aligning New Job is Anton's later call.
        - **The CREST cluster re-opt buffer** carries the local P.
        - **The `! PALn` edge** of item 3.

    12. **DESIGN round 2 findings, applied** (2026-11-25; PASS WITH FINDINGS, 3 MED + 9 LOW, within
        Anton's decisions). **They win over 27.1–27.11 where they differ.**
        1. **Two props, not one (MED-1).**
           - The view-only `onOpenJob(id)` stays. Connectivity's `ChildBadge` and the other "open
             this job" links use it, and it never runs anything.
           - The three refines get a separate **required** `onOpenAndRun(id, target)` →
             `openDetail(id, true, target)`, threaded App → JobDetailScreen → ResultsCard → panel.
             27.4.3's "replaces `onOpenJob`" is withdrawn.
           - Control: a badge click calls the view-only prop and never auto-runs.
        2. **The H1 sentence reaches the navigating refines too (MED-2).**
           - `openDetail` carries a "fan-out child" flag.
           - When a fan-out child's **server** submit is refused before persist, the detail appends
             27.5's "fitted for <server> … re-run the fan-out instead" sentence. Create & Run keeps
             its wording.
           - Control: removing the flag's sentence turns the test red.
        3. **Remote labels need the remote record (MED-3).**
           - Connectivity keeps each child's full `Job` row. Re-opt's aggregate gets the child rows
             (`get_job`, or an extended aggregate).
           - Both subscribe through `trackRemoteStates` (`live-wiring.ts:108`: the listener plus
             `remote_job_state`), as JobsScreen and the detail do, so `remoteView(job, record)`
             (`remote.ts:264`) can produce "not on the server", "unknown" and Retry.
           - Control: a `draft` child in the re-opt aggregate reads "not submitted (draft)".
             Reverting it to "still running" turns the test red.
        4. **The run-target gate lives in the `fitted_maxcore` command, not in `fitted_maxcore_for`
           (LOW-1).**
           - The command errors for **any** profile that is not a run target: unverified, wrong slot
             count, bad host or no mask.
           - `fitted_maxcore_for` stays ungated, so MCP does not start erroring on unverified
             profiles, and keeps 2000 for "no mask". 27.3's "the same for both callers" reads
             "…except no mask and the run-target gate".
           - The P < 300 → 300 case reports `MaxcoreSource::ServerProposal`, clamped. It is no
             longer `ServerDefault`, which now means unknown RAM or no mask only.
             `preflight.rs:9-11` and `mcp-server.md` are updated to match.
        5. **The detail's auto-run on `submitChild` (LOW-2).**
           - `autoRunRefusal` stays ahead of it.
           - Create & Run's handling (`setError`/`setNotice`/`setMemoryNotice`, and `String(e)` on
             an error) is unchanged.
           - `submitChild` returns the outcome, or throws the raw refusal, and composes no message.
           - `JobDetailScreen.claude.test.tsx` and `.memory.test.tsx` are the regression gate.
        6. **A pre-persist `Err` after the pre-check** is a race, **or** a local I/O or database
           failure (`write_local_dir`, `ssh_backend.rs:435,457-461`) (LOW-3).
        7. **More false "no job created" texts:** `ScanProfilePanel.tsx:287` and
           `NebBandPanel.tsx:646` (false when `assignPicked` fails after create) join 27.5's list
           (LOW-4).
        8. **Connectivity uses re-opt's rule (LOW-5).**
           - Backward is submitted only after forward is `Enqueued` or waiting for the slot.
           - **Reset** (`ConnectivityPanel.tsx:175-185`) refuses while a child is live (queued,
             running, waiting, or cancelling) and says why. 27.5's "never a third and fourth child"
             holds through that refusal.
        9. **A local child** refused before persist gets the reason only, never the "fitted for
           <server>" sentence (LOW-6).
        10. **Controls added (LOW-7):** 12.1, 12.2 and 12.3 above. Each one is in 27.9's set.
        11. **ADR-027's status line** gets an "amended 2026-11-25 (ADR-024 o27: the shared `%maxcore`
            core, P < 300 → 300)" entry (LOW-8).

    13. **Part A clarifications** (2026-11-26, from the implementer's report on Part A; accepted by
        Anton). **They win over 27.1–27.12 where they differ.**
        1. **`mcp_maxcore` takes no input header.** A server's n is always the mask's distinct CPUs, as
           27.3 states, for MCP too. Claude's `memory_estimate` tool, given an input with `%pal` or
           `PALn`, therefore reports the mask-count P: smaller, so more conservative. `create_job`
           refuses such headers anyway (R3).
        2. **`McpMaxcore` is the shared `FittedMaxcore`** `{ mib, source, clamped }`. The MCP
           `memory_estimate` output (`app_maxcore`) gains the `clamped` field.
        3. **The "wrong slot count" branch of the run-target gate is unreachable from a fixture**:
           the schema's CHECK allows only 1. The gate is still `run_target` itself, reused, never
           re-derived.

    14. **Part A verification** (2026-11-26; CODE PASS WITH FINDINGS at tree `f437283`; decided by
        Anton). **They win over 27.1–27.13 where they differ.**
        1. **A gone child allows Reset (F1).** Connectivity's Reset reads each child as **live**
           (refuse), **not yet read** (refuse briefly), or **gone** (a `NotFound` read, e.g. a deleted
           draft: allow). A deleted child can never trap the panel. This refines 27.12.8.
        2. **Every draft a fan-out leaves is named (F2).** Its title appears in the report, and a
           server-fitted one gets 27.5's "fitted for <server>" sentence. That covers connectivity's
           held-back backward child, a child whose group assignment failed, and children left by a
           stop. Counts alone are not enough.
        3. **Pending mirrors Rust exactly (F3):** `classifySubmit` reads `pending` only for
           `NotClaimed` at `step: submit` with `Blocked` or `SlotCheckFailed`, as `makes_pending`
           (`ssh_backend.rs:536-541`).
        4. **Connectivity records every child it created (F4),** including the forward child when the
           backward create fails.

28. **Real run times (A10)** (2026-12-11; post-M5 wave 2, item A10 of the sultone handoff; realises
    Decision j for the times the app shows). Measured first by a prober on uni
    ([job-timestamps.md](job-timestamps.md)); forks decided by Anton the same day, after the probe
    revised the first leans. DESIGN round 1: FAIL (1 HIGH, 7 MED, 9 LOW), applied in this text; round 2: PASS WITH FINDINGS
    (7 LOW), applied. **Accepted** by Anton 2026-12-11.
    Anchors are at `aaa8351` (no `src-tauri` change since `00f7526`).

    **Problem.** `jobs.started_at` is set when the app first *sees* a job running —
    `commands/jobs.rs:676` for a local job, the poller's own SQL at `poller.rs:755` for a remote one — and
    `completed_at` when the app finalises it (`commands/jobs.rs:646`). For a remote job both are
    observation times on the laptop's clock. Measured on the real DB: 222 of 603 remote rows have
    `started_at` NULL (they ended between two polls or while the app was down), and where it is set it
    lags the real start by up to 2 h 7 min. `.started`'s `started_at` is parsed
    (`remote/markers.rs:82-119`) but stored nowhere.

    Decided by Anton (2026-12-11):
    - **A separate run-time pair, one clock per pair.** Schema v28 adds `jobs.run_started_at`,
      `jobs.run_ended_at` and `jobs.run_clock`. Both times of a pair are taken on the host named by
      `run_clock`, so their difference is a real duration (Decision j). `created_at`, `started_at` and
      `completed_at` keep their meaning: laptop-clock times of the app's own events. No server time is
      ever written into them, and no skew is ever subtracted (the skew drifts: 172 s on 2026-10-03,
      126–148 s through November, 144.4 s on 2026-12-11; uni is not NTP-synchronised).
    - **The end is `.exit_code`'s mtime, not a new marker.** Measured: it is within 1 s of `output.out`'s
      last write on 619 of 619 dirs, and `mtime − started_at` equals ORCA's `TOTAL RUN TIME` within
      ±1.12 s on 596 jobs. A `.finished` marker would add nothing measurable and would need the wrapper,
      `MARKERS` and the server LIST changed together. The wrapper is unchanged.
    - **Old jobs are backfilled from the laptop's own copies.** `.started` and `.exit_code` are already
      synced down by `MARKERS` (`remote/sync.rs:42`) with `rsync -a` (mtime preserved, 601/601 and
      597/597 equal to the server's). No ssh.

    The rest are the orchestrator's.
    1. **Columns (v28).** `run_started_at TEXT NULL`, `run_ended_at TEXT NULL`, `run_clock TEXT NULL`,
       added by a v28 arm guarded by `column_exists` (as v21+). The CHECK sits on the last added column
       and names the earlier two (the v20 form):
       ```
       CHECK ((run_clock IS NULL AND run_started_at IS NULL AND run_ended_at IS NULL)
         OR (run_clock IS NOT NULL AND run_clock IN ('laptop','server') AND run_started_at IS NOT NULL
             AND (run_ended_at IS NULL OR run_ended_at >= run_started_at)))
       ```
       So a pair is all-NULL, a start alone, or a start and a later end — never an end without a start.
       (`run_clock IS NOT NULL` is explicit because SQLite passes a CHECK whose result is NULL, and
       `NULL IN (…)` is NULL: without it a start with no clock would pass — found and measured in Part A.)
       Times use the other columns' naive-UTC `YYYY-MM-DD HH:MM:SS` format. **One formatter:** an epoch
       is floored to whole seconds and formatted by SQLite `datetime(?, 'unixepoch')` (formatting, not a
       clock conversion). Which server a `server` pair belongs to is the job's stored `remote_host` (the
       host owns the clock; `backend_id` is a profile and can outlive it). The arm fills nothing.
    2. **Sources.** All are read from the **laptop's** job dir; nothing is read over ssh.
       | job | `run_started_at` | `run_ended_at` | `run_clock` |
       |---|---|---|---|
       | local | `started_at` as written at spawn (exact: equal to `input.inp`'s mtime on 97/97) | `.exit_code`'s mtime (laptop-written, `local_backend.rs:928`; equal to `completed_at` on 95/95) | `laptop` |
       | remote | `.started`'s `started_at` (server epoch, `parse_started`) | `.exit_code`'s mtime in the laptop copy (server mtime, preserved by `rsync -a`) | `server` |

       Cases, from the marker rules (`wrapper.sh:25-48`, `:197-216`, `:268-271`):
       - **Both ends:** a completed or failed job; a remote job cancelled during the wrapper's session
         wait (the TERM trap publishes `.exit_code`); a local job cancelled while running (the laptop
         writes `cancelled` to `.exit_code`); a local job that ended while the app was closed and is
         finalised by `reconcile_on_startup` from its `.exit_code` (`local_backend.rs:826-836`).
       - **Start only:** a remote job cancelled while ORCA ran (no trap while ORCA runs, nothing
         published); a remote job cancelled at wrapper step 2 (`.started`, ORCA never ran); a `lost` job;
         a local job failed by `reconcile_on_startup` with no `.exit_code` (its `completed_at` is the
         reconcile time, not an end).
       - **No pair:** a remote job that never wrote `.started` (cancelled while queued, a pre-submit
         classifier row-4 `Cancelled{started:false}` through `mark_cancelled_conn` from `poller.rs:713`, a terminal
         write after the evidence strike bound with nothing downloaded); a local job that never started (a
         spawn failure, `local_backend.rs:488`; cancelled while queued, `:668`); a `.started` that does not parse (never a guess). `mark_cancelled_conn` handles both row-4 forms; the function tells
         `Cancelled{started:false}` from the evidence `Cancelled{started:true}` by whether the laptop's
         `.started` exists.
       - **Re-enqueue and retry cannot rewrite a pair:** a re-enqueue is classifier row 11 (no
         `.started`); `.started` is published once by `ln -T` and a wrapper that finds one refuses
         (`wrapper.sh:34-48`, `:268-271`); `retry_remote_submit` applies only to jobs not on the server.
    3. **Post-conditions (rule #9), in our terms.** Both ends are whole seconds (floored).
       - An **end** is written only if `end ≥ start`; otherwise the end is NULL, the start is kept, and a
         `warn!` names the job.
       - When ORCA's `TOTAL RUN TIME` is known, `|(end − start) − total| ≤ 3 s`; otherwise the end is
         withheld the same way. Envelope: remote ±1.12 s on fractional mtimes (596 jobs), so ≤ ±2.12 s
         after flooring; local ±0.95 s on the stored whole-second times (89 jobs,
         `(completed_at − started_at) − wall_time`, [job-timestamps.md](job-timestamps.md)).
         `total` is the stored `jobs.wall_time` when set, else `extract_wall_time` over the bounded tail
         read of `output.out` (`read_tail(RESULT_TAIL_BYTES)`, rule #5). No `TOTAL RUN TIME` (a failed or
         cancelled ORCA) → no cross-check; the end stands on the mtime evidence alone.
       - **Local only, same clock:** `run_ended_at ≤ completed_at + 1 s` (measured equal on 95/95).
       - **Residuals, stated:** `.exit_code` is published after the wrapper's bounded session wait
         (`wrapper.sh:197-205`, ≤ 16 s), so a job whose MPI ranks linger more than 3 s gets its end
         withheld — honest-or-absent, not an error. Without `TOTAL RUN TIME`, an mtime shifted by a
         laptop-side touch or a whole-tree copy is not detectable.
    4. **When it is written — at the terminal write, never live.** The pair is written by **one
       function** (`record_run_times_conn(conn, job_id)`, the only SQL that writes the three columns). It
       reads the row and the laptop job dir, applies items 2–3, and writes `(start, Option<end>, clock)`.
       A failure to read or verify never fails the caller's status write: the pair stays as it was and a
       `warn!` names the reason. It is panic-free by construction (no `unwrap`, no slice indexing; every
       parse returns a `Result`) and its body is also wrapped in `catch_unwind` — a panic means "pair
       unchanged, `warn!`" — because it parses third-party bytes under the `DbState` mutex. It is **called from inside the terminal SQL writers** —
       `finalize_job_conn` (`commands/jobs.rs:639`), the terminal arm of `update_job_status_conn`
       (`:672`, Completed/Failed/Cancelled/Lost) and `mark_cancelled_conn` — so every path that makes a
       job terminal is covered by construction: `poller::finalise` after its fetch, the evidence path
       (`finalise_evidence`, `mark_cancelled_conn` for `Cancelled{started:true}`), the local backend's
       finalisers, `reconcile_on_startup`. A test lists every SQL statement that sets `completed_at` and
       fails if one is not followed by the call. **No live write:** a running job has no pair (the
       collect path returns only an `Outcome`, `ssh_backend.rs:1080-1101`, and no snapshot reaches
       `record_shown`); the classifier, `collect.sh` and the collect API are unchanged.
    5. **Backfill.** A one-shot startup pass built exactly like ADR-031 L3's (`lineage/backfill.rs`):
       - it selects jobs in `completed`, `parsed`, `failed`, `cancelled`, `lost` with `run_clock` NULL and
         writes each through `record_run_times_conn` (the stored `wall_time` is the cross-check, so the
         pass reads no `output.out` for parsed rows);
       - the whole pass runs under `catch_unwind` (it reads third-party files), rolling back any open
         transaction;
       - the marker `run_times_backfill` is set **after a completed run** (the listing succeeded), also
         when zero rows needed a write; unreadable or failing rows are counted and left NULL;
       - it runs in setup **after `reconcile_on_startup`** (`lib.rs:81`) and before `app.manage`, on the
         setup connection, so no poller runs at the same time.
       Expected on the real DB (probe): ~601 remote starts (597 with an end), ~97 local starts (95 with an
       end).
       **Downgrade (residual):** there is no newer-DB guard and `Job::COLUMNS` is an explicit list, so an
       older build ignores the columns; jobs it finalises keep no pair after a re-upgrade, because the
       marker is already set.
    6. **Reads.**
       - **UI** (`JobDetailScreen.tsx:793-798`): a terminal job with a pair shows a "Ran" line — start →
         end and the duration, labelled "server clock" or "this computer's clock"; "end unknown" for a
         start-only pair. **A running job shows no elapsed time** (now − a server start would break
         Decision j); its existing "Started" line stays. The existing Created/Started/Completed lines are
         labelled as the app's own times. The "time" value (`wall_time`, ORCA's `TOTAL RUN TIME`) stays
         where it is and keeps its label; the Jobs list column (`JobsScreen.tsx:548`) is unchanged.
       - **MCP** `get_job` gains `run_started_at_utc`, `run_ended_at_utc`, `run_clock` (`"laptop"` |
         `"server"` | null) and `run_s` (integer seconds, null unless both ends are known); `list_jobs`
         rows gain `run_s` only. `run_s` is null above 9,999,999 s (a bogus epoch on a job with no `TOTAL RUN
         TIME` cross-check must not push a page over its cap); 39,906 below is therefore an upper bound. `run_s` follows the rule-#11 unit suffix (`_s`, as `wall_time_s`). It
         differs from `wall_time_s`: `wall_time_s` is ORCA's own `TOTAL RUN TIME` (absent for a failed
         ORCA), `run_s` is the wrapper's start-to-exit on one clock.
       - **The `_utc` convention** (`wiki/modules/mcp-server.md` ~:1401, "`datetime('now')` times are UTC
         on the laptop's clock and end in `_utc`") is amended: an `_utc` value is UTC; it is on the
         laptop's clock unless it is a `run_*` time whose `run_clock` is `"server"`.
       - **Descriptions.** `get_job` gets the sentence "run_started_at_utc / run_ended_at_utc / run_s are
         the job's real run, both ends on the clock named by run_clock (laptop or server); never subtract
         them from any other time." `list_jobs` gets "run_s: the real run time in seconds (start to exit on
         one clock)." The two tools' description cap (900, ADR-031 L5) rises to **1,100 for `get_job` and
         1,000 for `list_jobs`**; the cap test pins both.
       - **Page budget.** `,"run_s":<≤7 digits>` is ≤ 16 B, ≤ 640 B per 40-row page. The worst page,
         recomputed with a 24-character energy (L5 LOW C), is 39,266 + 640 = **39,906 of 40,000** bytes;
         the worst-row page test includes the field and pins the figure.
       - **Propagation:** ADR-027 decision 7's `get_job`/`list_jobs` rows get a pointer to o28 (as L5
         did); `m5-metrics-journal.md`'s "`started_at_utc` is null … until that is fixed" points to the
         `run_*` fields.
    7. **Not changed:** the wrapper, `collect.sh`, `MARKERS`, the classifier, the collect API, the status
       machine, `created_at`/`started_at`/`completed_at`. Decision j's skew figure is updated to the
       measured history.
    8. **Checks the implementer must show bite:** the CHECK (an end without a start, an end before the
       start → refused); the ≥ and the ±3 s post-conditions (a swapped pair; a 10 s mismatch → end NULL,
       start kept); the local `≤ completed_at + 1 s` bound; the terminal-writer coverage test (remove the
       call from one writer → red); a remote terminal write with a fixture `.started` hours away from the
       laptop's now leaves `started_at` unchanged and `completed_at` the laptop's now, not the marker
       time; the backfill marker (a second run writes nothing; zero rows still sets it; a panic in one row
       is contained); mtime preservation (a real-rsync fetch test: the local `.exit_code` mtime equals the
       fixture's server mtime — probe caveat C4); the `run_s` suffix walk; the page and description caps.
    9. **Carried LOWs folded into the unit:** ADR-031 L5 — (A) a test that the
       coordinate guard runs before the 80-byte clip for `source_ref`/`source_note` in `list_jobs` (a
       fixture whose coordinate row straddles byte 80), (B) the "2,014 bytes" figure corrected to 2,007
       (jobs.rs, mcp-server.md), (C) the worst-row figures with a 24-character energy (item 6); ADR-030
       U4 — (C) the `move_group` cycle message names the moved group first, and `unchanged` MCP results
       carry the same identifying fields as `moved`/`renamed`.
    10. **Not taken (Anton may revisit):** for a remote job with a start and no `.exit_code` (cancelled
        while ORCA ran, `lost`), `output.out`'s mtime could serve as an end (≤ 1 s from `.exit_code` where
        both exist). The ADR leaves those ends unknown — honest, and no third source of "end" to explain.

29. **One automatic retry of a job lost to a server restart (A8)** (2026-12-12; post-M5 wave 2, item A8
    of the sultone handoff — "a job computing during a server restart or a power cut becomes `lost`;
    repeat the same input automatically, with an attempt limit"). **Supersedes o25.1's "no automatic
    restart"** for the one case below; everything else of o25.1 stands (`Lost` is terminal; the user
    decides what follows any other `lost`). Decision e's restart-from-last-geometry and its Open
    question (e) are untouched. DESIGN round 1: FAIL (2 HIGH, 8 MED, 9 LOW), applied in this text; three
    forks it raised decided by Anton the same day; round 2: PASS WITH FINDINGS (2 MED, 6 LOW), applied.
    **Accepted** by Anton 2026-12-12. Anchors are at `9b8f1cf`.

    **Problem.** On uni a restart or a UPS-length power cut turns every running job `lost`
    (classifier row 8, `remote/classify.rs:214-220`). In M5 one such job (`9d9f775b…`) was re-run by
    hand. Nothing in the app re-runs a `lost` job: o25.1 forbids it (`:2938-2939`), the manual Retry
    takes only a `queued` job the server reports as not on it (`ssh_backend.rs:761-775`), and the same
    job id cannot be resubmitted — `.started` is write-once (`wrapper.sh:269-273`) and `submit.sh`
    refuses a dir holding it (`MARKERS`, `:96-97`). Local jobs are out of scope by construction: the
    local reconcile writes `failed`, never `lost` (`local_backend.rs:799-843`).

    Decided by Anton (2026-12-12), on the orchestrator's leans:
    - **F1 — only a job lost after a server restart.** A retry is considered only for
      `Evidence::Lost { stale_boot: true }` (`poller/evidence.rs:56`, `:78-79`): `.started` names a boot
      that is no longer the server's (Decision d's boot rule) — **the server restarted since the job
      started**. (That is all `stale_boot` proves: with the laptop offline overnight, a wrapper that died
      in the same boot followed by a later reboot reads the same; F3 bounds the cost.) A same-boot `lost`
      (the wrapper itself died — a SIGKILL, an OOM kill of the wrapper; ORCA's own crash with a live
      wrapper is `failed`, row 6) stays terminal with no retry.
    - **F2 — a new job, the lost one kept as evidence.** The retry is a **new job** (new id, new job dir,
      rule #3) with the **same upload set** — `input_content` and `aux_files_json` copied byte for byte —
      on the same run target. The lost job stays `lost`, with its evidence.
    - **F3 — at most one automatic retry per original**, never a retry of a retry.
    - **F4 — the poller does it, through the first-submit path** (item 4), every server gate unchanged,
      only if the profile is still a run target.
    - **F5 — visible and switchable:** audit rows, `get_job` `retry_of`/`retried_as`, links in both
      details, a per-profile `auto_retry_lost` switch (default on).
    - **F6 — the same input only.** No restart from the last geometry.
    - **Fork A (round 1) — the profile changed since the lost job was submitted** (the derived `%pal`
      would differ): **no retry**, reason "the server profile changed since the job was submitted". The
      upload set stays identical (as F2, and o25.4's check-and-stop).
    - **Fork B (round 1) — re-opt children:** the ensemble linkage
      (`source_ensemble_job_id`/`source_conformer_index`) is **copied**, and the re-opt aggregate treats a
      `lost` child that has `retried_as` as **superseded** by its retry (it waits for the retry instead of
      counting the conformer as failed).
    - **Fork C (round 1) — an `origin='mcp'` job whose grant is revoked:** **no retry** (reason "Claude's
      grant was revoked"): a revoke is an explicit stop. An expired grant or MCP switched off does not
      stop the retry — it repeats work already authorised and charges no grant. An `origin='mcp'` job with
      `grant_id` NULL (a PROPOSED draft Anton ran himself) is retried: there is no grant to revoke.

    The rest are the orchestrator's.
    1. **Schema v29.**
       - `jobs.retry_of_job_id TEXT NULL` — **no FK** (like `mcp_audit.job_id`: the link outlives a
         deleted original; `get_job` returns null for an id that is gone) — and `jobs.auto_retry INTEGER
         NOT NULL DEFAULT 0 CHECK (auto_retry IN (0,1))`, 1 on a row the poller created as a retry. F3
         reads `auto_retry`, so deleting an original can never make its retry eligible again.
       - `CREATE UNIQUE INDEX jobs_one_retry ON jobs(retry_of_job_id) WHERE retry_of_job_id IS NOT NULL`
         (a job is retried at most once).
       - `server_profiles.auto_retry_lost INTEGER NOT NULL DEFAULT 1 CHECK (auto_retry_lost IN (0,1))` —
         **not** a target field: changing it keeps the verification stamp
         (`update_server_profile_conn`, `server_profiles.rs:162-195`). Touchpoints: `ProfileFields`,
         `validate`, `from_row`, the TS type, Settings → Servers.
       - Guarded arms; nothing filled.
    2. **The decision is pure:** `should_retry(lost_row, evidence, profile, grant) -> Retry | NoRetry(reason)`.
       NoRetry, each with a stored reason, when: the evidence is not `stale_boot: true`; the job has
       `auto_retry = 1`; a retry of it exists; `cancel_requested_at` is set ("you cancelled it" — a Cancel
       recorded during the evidence fetch is folded into the Lost write as `DROPPED_CANCEL_NOTE`,
       `evidence.rs:155-160`); the profile is gone (`backend_id` NULL), has `auto_retry_lost = 0`, or
       `run_target()` (`ssh_backend.rs:403-415`: slot count, host, core mask — the same check
       `persist_submit` makes) refuses it; the profile's mask differs from the one the lost job was
       submitted with (Fork A: "changed" means **the derived upload differs** — `align_remote_pal`
       (`ssh_backend.rs:343`) over the copied `input_content` with the profile's current mask, compared by
       sha256 **by name only** with the same-named files in the lost job's local dir (`input.inp` and the
       aux names; the dir also holds `output.out`, markers and `.tsp-out/`, which are ignored). `input.inp`
       is re-checked by the evidence LIST (`artifacts.rs:35`); aux files are the copies written at submit.
       A mask moved to the same CPU count, or an ORCA-path change after re-verification, is not detected —
       o25.4's limitation too, the submit-time mask is stored nowhere); the lost job's `job_dir` is NULL or
       a needed local file is missing or unreadable ("the job's files are not on this computer"); an `origin='mcp'` job's grant is revoked (Fork C). This also covers the third failed
       evidence fetch (`evidence.rs:249-250`): the verdict came from the collect, so it is decided the
       same way.
    3. **Where: inside the Lost transaction (no new scan of terminal rows).** No poller step ever runs on
       a `lost` row (the candidates SQL lists only live statuses, `poller/plan.rs:125-130`; o25.1 pins it),
       so the decision cannot be deferred. In `write_evidence`'s `Evidence::Lost { stale_boot: true }`
       arm (`evidence.rs:234`), `finalise_evidence`'s single locked transaction, after its `live_row`
       check and the Lost write:
       - runs `should_retry` on the same snapshot;
       - on Retry, INSERTs the retry as a `draft` through `create_job_with_source_conn`'s single stamped
         INSERT, extended with `retry_of_job_id`, `auto_retry = 1` and the copy list (item 5);
       - writes the audit pre-row (item 6);
       - appends the decision to the lost row's `error_message`: "Retried automatically as <title> (the
         server restarted since the job started)." or "Not retried automatically: <reason>.".
       Then commits. A crash after the commit leaves a visible `draft` retry (honest, the user may run it);
       a crash before it leaves the job live, and the next step decides again. `get_job` on the lost job
       never shows `lost` without its decision.
    4. **The submit: the first-submit path, as MCP step B does it** (`mcp/step_b.rs::remote_step_b`,
       `:108-130`). The o23 pending path cannot submit a job that was never prepared (it needs
       coordinates and `submit_pending_since`, `poller.rs:517-518`, `ssh_backend.rs:740-758`). After the
       commit, on the same step thread, **after the drain and the lost job's `job:status` emit** in both
       callers of `write_evidence` (`fetch_evidence`, `evidence.rs:188-191`; `evidence_strike`'s terminal
       branch, `:250-257`) — so the lost row's emit never waits for an upload:
       1. `in_flight.try_acquire(<retry id>)` — held from before `persist_submit` until the attempt
          ends, so the next tick cannot label the fresh retry "not on the server" mid-upload, and a user's
          Retry or Cancel cannot race the poller's writes;
       2. `announcing_change`, `attempt_with_contact`;
       3. `submit_remote(db, runner, sink, data_dir, <retry id>, profile_id)` (`ssh_backend.rs:388-399`:
          `persist_submit` then `upload_and_submit`) — every server gate unchanged (prepare/install,
          `submit.sh` lock, markers, slot check, claim).
       The `Poller` already holds everything `submit_remote` needs (`poller.rs:389-407`); no `AppHandle`.
       Outcomes are those of any first submit: enqueued → an ordinary queued job; slot busy → pending
       (o23; **o23.1's "a pending submit exists only after the server answered a submit the user
       started" is amended: or one the poller started for an automatic retry**); a transport failure →
       queued "not on the server" with the manual Retry; a refusal → its text with Retry; Unknown → as
       o14. On exit the attempt relies on o18 (an interrupted persist or upload lands in the existing
       "not on the server" / "submit interrupted" labels).
    5. **The copy list.** Copied: `input_content`, `aux_files_json` (a NEB job's `product.xyz` travels
       there, `local_backend.rs:514-524`, `ssh_backend.rs:463`), `scene_json`/`scene_log_json`, the run
       target (`backend_id`), `group_id`, `pathway_id`, the lineage (`source_ref`/`source_job_id`/
       `source_note`; `SourceStamp::columns` accepts a Recorded stamp with a NULL id, `lineage.rs:262-273`),
       the ensemble linkage (Fork B), `origin` and `mcp_target` (`refuse_off_target_conn` refuses an MCP
       draft with a NULL `mcp_target`); the title with " (retry)". **Not** copied (NULL): `grant_id`,
       `mcp_state`, `mcp_reasons` — the retry charges no grant and is not counted in `max_in_flight`
       (`grant.rs:229-236`). Charge and multiplicity ride inside `input_content`; they are not columns.
       `mcp/steps.rs:14-17`'s "`origin='mcp'` is written only by `decide_conn`" gains the retry as a
       second writer.
       **Post-condition (rule #9):** the retry's `input_content` and `aux_files_json` hash equal to the
       lost row's (in the transaction; it checks what the same INSERT copied, so its negative control must
       break the copy itself, e.g. insert from another column); and **inside `persist_submit`'s
       transaction, before its UPDATE** (a `pub(crate)` variant taking the expected `(name, sha256)`
       list), the retry's derived upload set (as `write_local_dir`/`submit_args` compute it) must equal
       the same-named files in the lost job's local dir. A mismatch rolls the transaction back — the
       retry really stays a `draft` — and a separate write records why (this is how Fork A is enforced if
       the mask changed between the decision and the derive).
    6. **Audit.** Two rows, `tool = 'app:auto_retry'`, no grant, `job_id` = the retry:
       - a **pre-row** in the creation transaction, `disposition` NULL,
         `reasons = [{"row":"auto_retry","message":"retry of <id>: the server restarted since the job started"}]`;
       - an **outcome row** after the submit, in step C's encoding
         (`[{"row":"state",…},{"row":"step_b","message":<describe(attempt)>}]`, `audit.rs:31-37`,
         `step_b.rs:133-138`), with the o26 memory notice and the `%pal` notice folded into the message
         (the poller has no caller to return them to).
       `disposition` (the MCP classifier's vocabulary) is never set on these rows. No MCP tool reads
       `mcp_audit`; Anton's Settings → MCP audit list shows them. Experiment metrics filter
       `tool NOT LIKE 'app:%'` (`m5-metrics-journal.md`).
    7. **MCP.** `get_job` gains `retry_of` and `retried_as` (ids or null; `retried_as` is one probe on
       `jobs_one_retry`). Its description gains "retry_of / retried_as: automatic-retry links, else null."
       (57 B with its trailing space: 1,032 + 57 = 1,089 < 1,100; the cap unchanged, the pinned `GET_JOB_LEN` moves 1,032 → 1,089). `list_jobs` is not extended (the o28 page
       margin is 94 B); the retry is its own row there. `wait_for_jobs` is unchanged — it reports the
       `lost` change, whose `get_job` already carries `retried_as` (item 3), so an agent never sees a
       window to resubmit by hand. "Cancel Claude's jobs" takes a snapshot and can miss a retry created
       just after it (negligible; the retry is visible and cancellable).
    8. **UI.** The lost job's detail shows the stored decision line with a link to the retry; the retry's
       detail: "Automatic retry of <title>" with a link. Settings → Servers: the `auto_retry_lost` checkbox
       with one explanatory line. The re-opt aggregate (Fork B): the superseded child is filtered **in the Rust read** of a
       re-opt's children (`commands/jobs.rs:374-378`), `AND NOT (j.status = 'lost' AND EXISTS (SELECT 1
       FROM jobs r WHERE r.retry_of_job_id = j.id))`, so every count (`children`,
       `freq_requested_count`, `mode_inconsistent`, `provisional`) sees one row per conformer; a deleted
       retry makes the lost child reappear as failed, which is correct. (`reopt-aggregate.ts:74-75`'s text
       is optional.)
    9. **Run times (o28):** the lost job keeps its start-only pair; the retry gets its own. No interaction.
    10. **Not changed:** the classifier, `wrapper.sh`, `submit.sh`, `collect.sh`, row 11's re-enqueue, the
        manual Retry, `Lost` as a terminal state, local jobs.
    11. **Propagation (rides with the unit):** `wiki/modules/remote-jobs.md` ("Nothing restarts a `lost`
        job automatically"), `wiki/modules/frontend.md` ("terminal, no automatic restart"), (inside this ADR,
        placed at acceptance: the o25 header, Decision d, o23.1); ADR-027's audit paragraph
        (~:553) and `mcp/audit.rs`'s "What gets a row" (app rows); `mcp/steps.rs:14` (a second `origin`
        writer); `models/job.rs:43` and `poller/lost.rs:2-3` doc comments; `m5-metrics-journal.md` ("no
        automatic retry, A8"); ROADMAP's A8 marker.
    12. **Part A clarifications** (2026-12-12, from the implementer's report; orchestrator, within o29's
        intent). **They win over 29.1–29.11 where they differ.**
        1. **The decision runs on every `lost` write**, not only in the `stale_boot: true` arm: a same-boot
           `lost` stores "Not retried automatically: the server did not restart; the job's wrapper died in the
           same boot." — so item 2's first NoRetry reason is a real, tested refusal and item 3's "never `lost`
           without its decision" holds for every `lost`.
        2. **"The job's files are not on this computer" is checked before Fork A's comparison** (the comparison
           needs the files); otherwise item 2's order.
        3. **Two more refusal reasons**, for cases item 2 does not name: "its upload cannot be prepared again
           (…)" when re-deriving the upload errors, and "the retry could not be created (…)" when the INSERT or
           its in-transaction hash check fails. That failure rolls back **to a savepoint** inside the Lost
           transaction, so the Lost write and its decision line still commit (a whole-transaction rollback
           would leave the job live, re-fetching its evidence every step).
        4. **Audit `args`** = `{"retry_of": <id>, "profile_id": <id>}`; the decision line is appended to
           `error_message` after a newline.

## Alternatives rejected

- **Queue on the laptop.** The laptop is offline 22:00–08:00, so a laptop-side queue would idle
  the server all night — exactly the resource the design exists to keep busy. Rejected.
- **A custom server-side daemon.** Writing and operating our own long-lived server process is
  extra attack/ops surface for an MVP; `tsp` already gives detached queued execution. Rejected
  for now.
- **SLURM on a single node.** Heavyweight administration for one box; deferred to Phase 6 if a
  real multi-node allocation ever appears. Rejected for the MVP.
- **`tmux`/`screen` per job.** Gives detachment but **no queue** and no clean, machine-readable
  state to reconcile — you would be scraping terminal scrollback. Rejected.
- **`systemd-run --user`.** Needs lingering enabled for the user and has **no queue semantics**
  (slots, ordering). Rejected.

## Consequences

- **ExecutionBackend (ADR-003).** `SshBackend`'s `submit` enqueues via `tsp` rather than spawning
  directly; `status` is derived from job-directory contents + `tsp`/process liveness (the
  reconnect protocol in d). `poll_log`'s offset-pull (already in ADR-003) is what makes
  tail-after-reconnect work. **Amends ADR-003**'s reconciliation sketch by naming the server FS
  as authoritative and defining the five-way classification.
- **Job state machine.** Adds a new terminal state **`lost`**. When this ADR was written `JobStatus`
  (`src-tauri/src/models/job.rs`) was `{ Draft, Queued, Running, Completed, Parsed, Failed,
  Cancelled }`, with no `Lost`; it now holds `Lost` (o25.1, unit 5.4b) and `Cancelling` (o22.5).
  **Amends ADR-003** (and the Phase 5 ROADMAP item that
  listed only `uploading → running → syncing`): `lost` is required to represent "interrupted, no
  `.exit_code`". (The `uploading`/`syncing` transient states from the ROADMAP are orthogonal and
  still apply to the rsync phases.) **o22.5** adds the transient **`Cancelling`** (remote only, unit 5.4a);
  **o25.1** adds the terminal **`Lost`** (remote only, unit 5.4b): no automatic restart (o29: except one retry, as a new job, of a job lost to a server restart), no schema
  version, live for no predicate.
- **Domain rule #4.** Rule #4 today reads as a **global** "default concurrency = 1". This ADR
  makes concurrency a **per-backend/profile** setting (Local = 1; each server profile carries its
  own slot count, defaulting to 1 until measured). **Amends rule #4** — proposed re-wording is in
  the session report, not applied to `CLAUDE.md` here.
- **ADR-023.** **Extends** it: the `ServerProfile` gains a **slot count** and an **optional
  availability window**. No contradiction with the server-agnostic model — these are more
  per-profile measured/configured data, exactly "specs as data, not code."
- **Rules #1, #3, #6 — reaffirmed, not changed.** The `tsp` wrapper preserves absolute-path
  invocation, one-dir-per-job, and `.exit_code` + normal-termination completion.
- **`fetch_results` to the laptop is backup by design, not just convenience** (Amended
  2026-10-02, review). The server's results live on a single aging HDD with no redundancy
  (`sdb` — uni-server.md); it is **not** a backup. So pulling results down after each job
  (ADR-003 `fetch_results` / rsync-down) is the only durable copy, and the reconnect
  reconciliation (Decision c/d) is also what drives that pull. This makes the laptop cache's
  job both "source of UI truth after a disconnect" and "the backup of record."
- **Job survival depends on a host setting** (Amended 2026-10-03, probe review). A tsp job outlives
  the ssh session only because logind leaves the abandoned session scope alone —
  **`KillUserProcesses=false`** (probe A). This is not a guarantee given by tsp. So the ADR-023
  **connection test checks `KillUserProcesses=false` as a mandatory precondition**: a profile whose
  host would kill user processes at logout is not offered as a run target. *Candidate hardening (not
  now):* enable linger for the profile user and run the tsp daemon as a `systemd --user` service. That
  would take the queue out of the login-session scope and remove the dependency.

## Open questions

- **(o27) New Job's server default vs a fan-out child's P.** o26.5 keeps New Job's server
  `%maxcore` default at 2000, while o27.3 gives a fan-out child on the same server that server's
  fitted P (uni at 24 → 2300). Also open: the CREST cluster re-opt buffer bakes the local P before
  New Job's Run on is chosen, and a `! PALn` in re-opt's free-text method can make the fitted P too
  large (the remote memory notice reports it). Aligning these is Anton's call.

- **(o19) Does Tauri deliver an event emitted before a command's response ahead of that response?**
  Events and command responses travel different IPC paths; the order is unmeasured. o19.6 does not
  depend on it (the seq comparison), and no other design relies on this order (o16.7 needs only the
  listeners registered before the emit). Measure in B4 or B3's live gate if it ever matters.
- **(o17) Fetch a started-then-cancelled job's evidence?** Classifier row 4 (`Cancelled`) includes a
  job that ran and wrote `.exit_code` before the cancel; o17.1 makes it terminal `cancelled` with no
  download, so its output stays on the server. Rarely reachable in 5.3; in 5.4 every cancelled
  running job lands here. Options: keep (no download) or treat `Cancelled` with `.started` /
  `.exit_code` as a fetching outcome that still ends `cancelled`. **Anton decides at 5.4.** *(Decided 2026-10-17, o22.6: fetched as evidence when `.started` exists; ends `cancelled`.)*
- **(e) `lost`-restart seed selection.** How restart-from-last-geometry picks and validates its
  seed (last `_trj.xyz` frame? last `.xyz`? a post-condition that the geometry is sane?), given
  it bypasses `resolveCarryForwardGeometry`. Unresolved.
- **Exact nightly cutoff window in UTC** — stated as 08:00–22:00 Europe/Kyiv, to confirm
  (uni-server.md).
- **UPS → clean shutdown** — does the UPS signal the server (`lsusb` / `nut`)? Affects how often
  `lost` actually occurs (uni-server.md).
- **Parallel slots on the university server** — whether 2×12-core slots are safe is unmeasured;
  the profile stays at 1 slot until a rule-#10 measurement (f, uni-server.md). *Partly measured
  2026-10-03:* the **binding** half is settled (two concurrent queues with masks `0-11`/`12-23` stay
  inside their masks — [task-spooler-uni-probe.md](task-spooler-uni-probe.md#probe-d--two-queues-two-masks-decision-b-rule-8-not-performance)).
  The **throughput** half is still unmeasured.
- **(a) Does the `tsp` daemon survive the ssh session that launched it exiting?** (Amended
  2026-10-02, review.) **Resolved by probe 2026-10-03:** **yes**. A job was enqueued over a one-shot
  ssh, the ControlMaster was closed, and the job ran on for over 2 minutes with no connection, then
  finished normally. The reason is logind's `KillUserProcesses=false` (the session scope is left
  `abandoned`), not tsp itself — see Decision b's 2026-10-03 amendment and
  [task-spooler-uni-probe.md](task-spooler-uni-probe.md#probe-a--survival-after-the-ssh-session-exits-open-question-a).
- **(b) `tsp` behaviour across a server restart** (Amended 2026-10-02, review). We assert the
  in-memory queue is lost (Decision b) and reconcile via `never-started` (Decision d), but the
  exact post-reboot `tsp` state — does the daemon auto-restart, does `tsp -C`/socket survive,
  are partially-written job dirs left clean — is **unmeasured** (probe). *Still open after the
  2026-10-03 probe* (it needs an author-run reboot). Measured since then: a queued task also holds a
  live runner process, and `TS_SAVELIST` saves the queue only on SIGTERM of the server (`man tsp`).
  **Amended 2026-10-03 (probe review) — covered by simulation.** The reconciliation logic does not
  need a real reboot to be tested. In the implementation unit, (1) **`tsp -K`** simulates the lost
  in-memory queue — queued jobs must reconcile to `never-started` and re-enqueue at most once — and
  (2) a **substituted `boot_id`** in `.started` simulates "this run began in an earlier boot" — the job
  must reconcile to `lost`. A real restart is observed at the **first natural occasion** (e.g. a power
  event) and recorded then. It is **not** triggered on purpose: an unattended HP ProLiant may stop at
  POST after a reboot, and nobody has physical access to it.
- ~~**(d′) Running-cancel classification and the cancel/start race**~~ — **Resolved 2026-10-03.**
  Resolved by the "d′ resolution" amendments:
  - one cancel script for every state that writes `.cancelled` first (Decision i);
  - a wrapper that checks `.cancelled` right after writing `.started` (Decision b);
  - `.cancelled` classified as `cancelling` / `cancelled` regardless of `boot_id` (Decision d).
  The race is closed by the mirror-image write-then-check order on one local filesystem.
- **(c) Process-group kill for an MPI job over SSH** (Amended 2026-10-02, review). **Resolved by probe
  2026-10-03** (mechanism later revised by Decision l: no `tsp -k`): `tsp -k` plus a session-id sweep (Decision i's 2026-10-03 amendment) left no survivors,
  including when `mpirun` and the ranks were SIGSTOPped. This differs from the laptop (`debugging/004`) —
  see [task-spooler-uni-probe.md](task-spooler-uni-probe.md#probe-c--cancel-open-question-c).
