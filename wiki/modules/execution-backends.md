# Module: Execution backends

**Status:** `LocalBackend` runs ORCA end-to-end — isolated job dir, CPU core pinning, a sequential
in-SQLite queue, cancellation with an MPI-rank sweep, and startup reconciliation. The
`ExecutionBackend` trait (ADR-003) exists (`src-tauri/src/execution_backend.rs`); `LocalBackend`
implements it, and **the Tauri command layer dispatches through `enum Backend`** — `submit_job` by
the run target chosen next to Submit, `cancel_job` by the job's coordinates. The running machinery
still lives in `src-tauri/src/local_backend.rs` (queue, process tree, cancellation) — each trait
method **delegates** there. The remote backend's core — submit, retry and label of a remote job — is
`src-tauri/src/ssh_backend.rs` (below), reached through `SshBackend` by `submit_job` and the remote
job commands (`commands/remote_jobs.rs`), each under the job's in-flight guard (`in_flight.rs`); a
remote **cancel** is recorded and delivered by the cancel core and the poller (below, "Remote
cancel"). See ADR-024 (accepted): the remote queue lives on the server
(`tsp`), the server FS is the source of truth, and concurrency becomes a per-backend/profile setting
rather than the global rule-#4 constant.

## The `ExecutionBackend` trait (`execution_backend.rs`, ADR-003)

The trait uses ADR-003's five signatures verbatim; all methods return `Result<_, AppError>` and are
**Tauri-type-free** (no `AppHandle` in a signature) so `SshBackend` — which has no `AppHandle` to
reach app state — can implement them:

```rust
fn submit(&self, job: &Job) -> Result<JobHandle>;
fn poll_log(&self, h: &JobHandle, offset: u64) -> Result<LogChunk>;
fn status(&self, h: &JobHandle) -> Result<JobStatus>;
fn fetch_results(&self, h: &JobHandle, policy: FetchPolicy) -> Result<()>;
fn cancel(&self, h: &JobHandle) -> Result<()>;
```

- **`JobHandle(pub String)`** — a backend-opaque reference wrapping the job id (the stable key both
  backends state-key on: the DB row locally, the remote scratch dir over SSH).
- **`LogChunk { offset: u64, bytes: Vec<u8>, reset: bool }`** — one incremental log slice of **raw
  bytes**; `offset` is the **new** byte offset *after* `bytes`, fed back on the next poll. Bytes are
  never decoded at the transport: a chunk boundary can fall inside a multi-byte UTF-8 character
  (measured, `orca/remote-sync-probe.md`). `reset` means the log is now **shorter than the requested
  offset** (replaced or truncated): `offset` is 0, `bytes` empty, and the consumer drops its carry and
  live state and reads again from 0 (ADR-024 o item 7). An absent log is `LogChunk::unchanged(offset)`,
  not an error.
- **`plan_log_read(size, offset, cap) -> LogRead`** — the one rule both backends follow: `size < offset`
  ⇒ `Reset`, else `Range { start: offset, len: min(cap, size − offset) }`. The local read uses it to
  decide what to read; the remote reply parser uses it as its post-condition.
- **`LineAssembler`** — the consumer side: keeps the bytes after the last `\n` as a carry and decodes
  only complete lines (a trailing `\r` dropped, as `BufRead::lines`), so a split character is decoded
  whole and no byte is lost or repeated across polls; a `reset` chunk drops the carry; `take_partial`
  returns an unterminated last line. The carry is bounded (`MAX_LINE_CARRY`, 1 MiB): past it the valid
  UTF-8 prefix is emitted. Its caller is the remote poller's live log (`poller/live_log.rs`); a local
  job's tailing thread reads lines with `BufRead`.
- **`FetchPolicy { include_gbw: bool }`** — over SSH every fetch brings down the shared artifact list
  (below) plus `stderr.log`, the markers and `.tsp-out/`; the large `.gbw` is the opt-in.
  **Degenerate for local** (everything is already on disk).

**`poll_log` is the offset-pull name.** The ROADMAP's `stream_log` wording folds into `poll_log`:
there is one log method and it is pull-based (offset-in, chunk-out), per ADR-003's "pull, not push"
so the same interface serves a local file and a remote `tail -c +<offset>`. **The UI stays push**
(ADR-024 o16): a local job's view gets its tailing thread's `job:log` / `job:convergence` events, and
a remote job's view the same events, emitted by the poller from its `poll_log` chunks. The pull
happens at the backend layer only; the poller calls the Tauri-free cores directly, so the trait's
`poll_log` has no live caller.

**Command dispatch.** `commands::jobs::submit_job` and `cancel_job` build a `Backend` from the
`AppHandle` they receive (construct-at-call-site: the backends are zero-cost `AppHandle` wrappers)
and call the trait — see "Commands" below for the remote arms. A local submit or cancel delegates to
the same free functions as before the trait existed, so the `job:log` / `job:status` /
`job:convergence` events of a local run are unchanged, and a local `submit_job` still answers
`null`. The queue-control and log-read free functions
that have **no** trait method (`set_paused` / `is_paused` / `remove_job_dir` / `read_tail_lines` /
`read_convergence` / `read_scan_surface`) stay direct `local_backend::` calls — they are not part of
the five-method `ExecutionBackend` surface.

**No crate-level `dead_code` allow.** `submit` / `cancel` / `JobHandle` / `LocalBackend` /
`Backend` / `SshBackend` are reached by live callers. The still-unrouted trait surface —
`poll_log`, `status`, `fetch_results` and `FetchPolicy::WITH_GBW` (no per-job `.gbw` opt-in yet) —
carries a **targeted** `#[allow(dead_code)]` per item, each with a comment saying why it has no live
caller (the poller calls `ssh_backend::poll_log_remote` / `fetch_remote` itself; the UI stays push).
Targeted over blanket so a
*genuinely* unrouted item stays visible while any *accidentally* dead code elsewhere still warns.

**`LocalBackend { app: AppHandle }` — delegation map** (trait method → existing free function):

| Trait method | Delegates to |
|---|---|
| `submit` | `local_backend::submit(&app, &job.id)` → returns `JobHandle(job.id)`; its database step is the `AppHandle`-free `queue_draft_conn` (draft → `queued`), which `create_job`'s local step B runs too (`modules/mcp-server.md`, "Step B"); it refuses a Claude draft whose stored `mcp_target` is not this machine, on the row it reads (`mcp::steps::refuse_target_mismatch_conn`, only a mismatch: a NULL target passes; ADR-027 M4d amendment, item 6 — Anton's retarget can land after `submit_job`'s own check) |
| `poll_log` | `local_backend::read_log_chunk(output.out, offset, cap)` (new bounded offset read) |
| `status` | `get_job_conn(conn, id)?.status` |
| `fetch_results` | no-op (`Ok(())`) — artifacts already on disk; policy only bites over SSH |
| `cancel` | `local_backend::cancel(&app, &id)` |

`read_log_chunk(path, offset, max_bytes) -> LogChunk` is the pull read: it plans with `plan_log_read`,
seeks to `offset`, reads at most `max_bytes` (`POLL_LOG_MAX_BYTES`, 256 KiB, shared with the remote
poll) and returns raw bytes + the new offset; at EOF the offset holds, past EOF it is a `reset`. It is
the mirror of `read_tail`'s seek-from-end and never loads the whole log (domain rule #5). Unit-tested —
sequential chunks (with Å/ü/→) reassemble the original byte-exact, EOF holds the offset, past EOF
resets, the cap is respected — with a **negative control** (a wrong-offset reader) proven to make the
reassembly gate go red.

**Dispatch.** `enum Backend { Local(LocalBackend), Ssh(SshBackend) }` is the static-dispatch selector
(ADR-023: an `enum`, not `dyn`); it implements the trait by delegating to its variant.
- An existing job's backend is `backend_kind(&job)`: **keyed on the job's coordinates, never on
  `backend_id`** (ADR-024 o item 1) — no coordinates → `Local`; all three → `Ssh(RemoteCoordinates)`;
  a partial set is an error, never "local". `backend_id` only names the profile; a finished remote
  job whose profile was deleted keeps its coordinates and stays remote. `Backend::for_job` builds the
  enum from it.
- A draft's backend is the run target chosen next to Submit (o item 5): `Backend::for_submit(app,
  None | Some(profile id))` — `None` is the local backend.
- `dispatch_keys_on_the_coordinates_never_on_backend_id` pins the rule (negative control: key on
  `backend_id` and it goes red).

See `wiki/log.md` (unit 5.0 Part A / Part B, 5.3 B1 Part A / Part B).

## Where the code lives

Implemented across four modules, **not** a `backends/` trait dir: the trait, `LocalBackend`,
`SshBackend`, `enum Backend` and `backend_kind` in `src-tauri/src/execution_backend.rs`; the local
running machinery in `src-tauri/src/local_backend.rs`; the remote backend's Tauri-free core in
`src-tauri/src/ssh_backend.rs` (over the scripts and parsers of `src-tauri/src/remote/`); the remote
poller's core in `src-tauri/src/poller.rs` and `poller/` (the status step, the live log, the planner).

## How a local job runs (`local_backend.rs`)

Entry point: `submit(app, job_id)` (via the `submit_job` Tauri command). A job flows:

1. **Validate** — job exists and is `draft` (else `AppError::Backend`).
2. **Resolve ORCA path** — read `settings.orca_path`; must be non-empty. Invoked as a **full
   absolute path** (domain rule #1) so ORCA's MPI self-re-invocation for `%pal` works.
3. **Enqueue, don't reserve-or-error.** `submit` moves the draft to `queued` and calls
   `try_start_next` — it **never** returns "another job is already running" (see Sequential queue).
   The single running slot (`JobRunner.running`) is reserved by `try_start_next` when it actually
   starts a job; the mutex reservation is what makes starting race-safe, including React
   StrictMode's dev double-submit. *(Was: submit ran the draft directly and errored on a busy slot;
   changed in `[2026-07-27] LocalBackend: CPU pinning, job queue, cancel`.)*
4. **Isolated job dir** (domain rule #3) — `prepare_job_dir` creates `<data>/jobs/<job_id>/` and
   writes `input.inp`; the absolute path is stored in `jobs.job_dir`.
5. **Spawn** — `run_orca(orca_path, job_dir, cpu_mask)`: `Command` with `stdin` null, `stdout`
   piped (for tailing), `stderr` → `stderr.log`, `current_dir` = job dir. With no mask it runs
   `<orca> input.inp` directly; with a mask, the pinned form (see CPU pinning). Mark job `running`.
6. **Tailing thread** (one per run) — `BufReader` over child stdout, line by line: append each line
   to `output.out` **and** batch to the UI via `job:log` (flush every 50 lines or 100 ms). Never
   loads the whole output into memory (domain rule #5).
7. **Completion** — on `child.wait()`: write the exit code to `.exit_code`, then `detect_completion`
   reads only a ~5 KB **tail** of `output.out`: `completed` iff it contains
   `ORCA TERMINATED NORMALLY` **and** exit code == 0 (domain rule #6); else `failed` with an
   `error_message` from `stderr.log` (or the output tail). Persist via `finalize_job_conn` (which also
   records the job's real run times — start = `started_at`, end = the `.exit_code` just written, clock
   `laptop`: `modules/tauri-core.md` "Run times"), release the slot, emit terminal `job:status`.

Artifacts in each job dir: `input.inp`, `output.out`, `stderr.log`, `.exit_code` (plus ORCA's own
scratch files — the cleanup policy in `orca-basics.md` is not yet applied).

**No runner script (local).** Locally we pipe stdout in Rust and write `.exit_code` ourselves —
simpler, and it gives the live stream directly. The `SshBackend` will still use a remote runner
script (a pipe can't be held across SSH), so the `.exit_code` marker convention is shared; only the
local path skips the wrapper.

Unit-tested: `prepare_job_dir`, `read_tail`, `last_lines`, `detect_completion`; plus an `#[ignore]`d
end-to-end `real_orca_water_single_point_completes` that runs a real water single point through
`run_orca` + `detect_completion` against `/opt/orca/orca`.

## CPU pinning (domain rule #8)

- **`cpu_presets.rs`** — measured presets: `interactive` = mask `8-15` / 8 ranks (the default),
  `max_throughput` = `0,2,4,6,8-15` / 12 ranks. **The masks are specific to the dev machine's
  i5-12500H** — documented loudly in the module doc-comment; a different machine uses the `custom`
  preset. No topology auto-detection (out of scope). `get_cpu_presets` exposes them to the Settings
  UI. Preset rationale and the benchmark are in `wiki/orca/performance.md`.
- `resolve_cpu_config(&Connection) -> (Option<String>, u32)` reads `cpu_preset` / `cpu_mask` /
  `cpu_nprocs` from `settings`; falls back to the interactive preset on missing/malformed values.
  A `None` mask means no pinning (direct invocation).
- With a mask, `run_orca` spawns `taskset -c <mask> <orca> input.inp` **with
  `OMPI_MCA_hwloc_base_binding_policy=none`** so taskset and OpenMPI don't fight over placement.
  Missing `taskset` → a clear Backend error ("install util-linux, or set cpu_preset to disable
  pinning"), never a silent failure.
- `align_pal_nprocs(input, nprocs) -> (String, bool)` rewrites/inserts `%pal nprocs N end` to match
  the pinned core count (oversubscribing the mask is ~3× *slower*, not faster — 12 ranks on 4
  cores). Handles single-line and block `%pal` forms; inserts after the `!` line when absent. When
  it rewrites, an info line is emitted to the job log
  (`[OrcaStudio] %pal nprocs aligned to N (cpu preset: …)`) — not silent magic.
- Verified against real ORCA (headless): benzene B3LYP/def2-SVP `%pal nprocs 4` via the exact
  rule-8 command line — all 5 ORCA processes pinned to cores 8–15, sharing one PGID.

## The memory and disk preflight (ADR-024 o26)

A **warning, never a block** (Anton): before Create on the New Job screen, and again when a remote
submit the user started reaches the server. The facts behind it are in
[orca/memory.md](../orca/memory.md) (ORCA 6.1.1, measured). The pure core is `src-tauri/src/memory.rs`;
the commands are `commands/memory.rs`. The view (the warning row, the button, the local default in
the builder and the fan-outs) is [frontend.md](frontend.md#memory-and-disk-preflight-srcmemory--adr-024-o26).

**One estimator** (`memory::estimate(input, RankRule)`, o26.1–26.2), used by the New Job command and
by the submit-time check alike: **U = n × (m + 100) + 140 MiB** — an estimate **from the cap**, not an
upper bound (real use is usually far lower; a cap that binds is exceeded, memory.md).
- **m** = `read_maxcore(input)`: a case-insensitive `%maxcore N` simple directive (no `end`), found
  after stripping `#…` comments by the app's existing rule (`src/editor/enclosing-block.ts`); absent →
  ORCA's default **4096** (6.1.x; other versions unmeasured — an over-estimate at worst). Two
  `%maxcore` lines, or one that is not exactly `%maxcore <positive integer>`, is "cannot read the
  input's memory setting": no estimate, never a guess.
- **n** (`memory::ranks`): **local** = `resolve_cpu_config`'s count (the preset's ranks or Custom's
  `cpu_nprocs`) — the input's own `%pal` is ignored, because `align_pal_nprocs` rewrites it both ways;
  **remote** = the submit's own `ssh_backend::align_remote_pal` (`min(%pal nprocs, the mask's distinct
  CPUs)`, the mask without `%pal`; an unreadable `%pal` is no estimate, as the submit refuses it). A
  `! … PALn` keyword — any `PAL<digits>` token on a comment-stripped `!` line, the largest if several
  (o26.14.7) — makes n the larger of the two (which one ORCA honours is ADR-025's open question).
- The warning (o26.3, policy): **U > 0.9 × RAM** (`ram_threshold_mib`, whole MiB rounded down; exact
  integer arithmetic) or **free disk < 10 GiB** on the job root. **P** (o26.4) =
  ⌊((0.9 × MemTotal − 140) / n − 100) / 100⌋ × 100 MiB; P < 300 proposes nothing
  (`too_small_for_ranks`). uni at 24 ranks → 2300; the laptop at 8 → 1600, at 12 → 1000.
- **Units** (rule #11): `/proc/meminfo`'s `kB` is KiB (a determiner, memory.md) and stays KiB
  (`*_kib`); df and statvfs are bytes (`*_bytes`); `%maxcore` and U are MiB (`*_mib`).

**The button's edit** — `apply_maxcore(input, P)` (o26.4, o26.13.5): `read_maxcore`'s own locator,
so a commented-out `# %maxcore 3000` is never "replaced"; the single existing line replaced, else
`%maxcore P` inserted right after the **first** `!` line, else at the top; two lines refused; a
single malformed `%maxcore` line is replaced like a readable one (o26.14.6). The input's line ending is
kept: CRLF throughout stays CRLF (lines and the trailing newline), anything else — LF, or a mix — is
written LF. Post-condition: the result reads back as exactly P.

**Where the facts come from** (o26.6):
- **This machine** — `memory::host_resources_at(meminfo, data_dir)` (a path seam): `MemTotal` of
  `/proc/meminfo` (read capped at 64 KiB) and `statvfs(data_dir)` `f_bavail × f_frsize` (df's
  `Avail`). Read on every request, nothing stored; a fact that cannot be read is
  `Fact::Unknown { reason }`, never 0.
- **A server, at the connection test** — the profile's v23 columns `mem_total_kib`,
  `disk_avail_bytes`, `host_facts_at` ([server-profiles.md](server-profiles.md)); NULL is "server
  memory unknown — re-run the connection test". Rust still returns U then (with `ram.state ==
  "unknown"` and no P); showing no estimate is the view's rule — the view hides U whenever
  `ram.state == "unknown"` (o26.14.3).
- **A server, fresh at submit** — the prepare call's `meminfo`/`df` records
  ([remote-jobs.md](remote-jobs.md)), returned by `ready_server` from its last prepare. MemTotal and
  MemAvailable both come from that one `head -5 /proc/meminfo`; the stored `mem_total_kib` is not used
  at submit (o26.14.1).

**Commands** (`commands/memory.rs`; all `Result<_, AppError>`, nothing written):

| command (TS `invoke`) | returns | does |
|---|---|---|
| `memory_estimate({ seq, input, target })` | `MemoryEstimateReply { seq, local: MemoryCheck, server: { profile_id, …MemoryCheck } \| null }` | `target` = a profile id or `null` (this machine). Always the **Local** verdict ("Create Job" makes a draft that only ever runs here, o20.2) and, with a server selected, that server's ("Create & Run", o26.13.1). `seq` comes back unchanged, so the view keeps only the latest reply (o26.13.6). An unknown profile is `NotFound` |
| `apply_maxcore({ input, maxcoreMib })` | the new text | the button's edit; two `%maxcore` lines are `Invalid` |
| `host_resources()` | `HostResources { mem_total_kib: Fact, disk_avail_bytes: Fact }` | this machine, read now |
| `local_fitted_maxcore()` | `LocalFittedMaxcore { ranks, mem_total_kib: Fact, proposal_mib, default_maxcore_mib }` | the local P for the current preset; `default_maxcore_mib` is P, 300 when P < 300, 2000 when the RAM is unreadable (o26.13.4) |
| `fitted_maxcore({ target })` | `FittedMaxcore { mib, source: "local_fitted" \| "server_proposal" \| "server_default", clamped }` | the `%maxcore` a fan-out child gets on `target` (`null` = this machine; ADR-024 o27.3): the shared core `fitted_maxcore_for` behind the submit's own `run_target` gate (o27.12.4). An unknown profile is `NotFound`; a profile that is not a current run target (unverified, wrong slot count, bad host, no or invalid mask) is an error, so a fan-out is never fitted — or created — for it |

**The app's `%maxcore` for a target — one rule** (`commands::memory::fitted_maxcore_for`, ADR-024
o27.3, o27.12.4, o27.13). MCP's `mcp_maxcore` and the fan-outs' `fitted_maxcore` both call it, so they
cannot disagree for one server:
- **Local** — `local_fitted_maxcore_with`'s default (P for the preset; 300 below it; 2000 with the RAM
  unreadable), `local_fitted`.
- **A server** — `server_fitted_maxcore(profile)`, pure: P (`fitted_default_mib`) for the stored
  `mem_total_kib` (KiB → MiB once, inside the proposal) at n = the distinct CPUs of the core mask, as
  `align_remote_pal` derives them for an input without `%pal` (`memory::ranks("", Remote)`). Never the
  laptop's preset or CPU count. uni → 2300; a mask `0-2` on the same RAM → 19 100.
- **P below 300 → 300**, `server_proposal` with `clamped: true` — memory is tight for these ranks.
- **`server_default` (2000, `memory::SERVER_DEFAULT_MAXCORE_MIB`) means only**: the RAM is unknown
  (never read, or a read that failed), or the mask is missing or unreadable.
- The core is **ungated** (MCP still answers for an unverified profile); the command adds the gate.
- Tests (`commands/memory.rs`): `a_server_gets_p_for_its_mask_from_its_stored_ram`,
  `a_tight_server_gets_300_clamped_and_an_unknown_one_2000`, `local_is_the_local_fitted_default`,
  `the_command_answers_only_for_a_run_target`, `the_fitted_maxcore_serializes_for_the_view`. Their
  controls (each run red): the preset's 8 ranks or the host's 16 CPUs for a server, 2000 for a known
  RAM, the clamp dropped, the gate skipped.

`MemoryCheck { estimate, ram, disk, proposal_mib, too_small_for_ranks, facts_measured_at, warns }`:
`estimate` is `{ state: "estimated", ranks, maxcore_mib, maxcore_from_input, estimate_mib }` or
`{ state: "not_estimated", reason }`; `ram` is `{ state: "known", mem_total_kib, threshold_mib, warns
}` (`warns` `null` without an estimate) or `{ state: "unknown", reason }`; `disk` is `{ state:
"known", avail_bytes, min_free_bytes, warns }` or `{ state: "unknown", reason }`; `facts_measured_at`
is the server's `host_facts_at`, `null` for this machine (read now).

**The submit-time check** (o26.6, o26.13.2) rides on `ssh_backend::upload_and_submit`, i.e. only on a
submit the user started (Create & Run, Retry submit); the poller's pending re-check and re-enqueue
send through `submit_call` and never reach it. Before any ssh, `memory_inputs` reads the job's
`input_content` and the profile's **other** live remote jobs (`live_remote_jobs` minus this one); after
the attempt, `memory::submit_memory_notice` compares U (the same `estimate`, the plan's mask) with
**0.9 × MemAvailable** when no other live job of ours is on the profile (other users' load counts now),
or with **0.9 × MemTotal** when one is (MemAvailable already has our own job subtracted — the common
"queue two jobs" case would be a false positive) and shows MemAvailable as context; and the root's free
bytes with 10 GiB. The result is `SubmitAttempt::memory_notice` → `SubmitResponse.memory_notice`, a
field **beside** the `%pal` `notice`. It is `None` when everything fits or the attempt never reached the
server's facts; an unread fact, an unreadable input or a database read failure is said ("memory not
checked: …", "free disk not checked: …", o26.14.2). **Never a refusal**: it is computed after the attempt and changes nothing it did. There is
no local submit-time check (o26.13.3): the local `submit_job` returns nothing; a preset change between
Create and Run is uncovered (named in o26.8).

## Sequential queue — in SQLite, not in memory

- **No worker thread / channel.** The local queue *is* the set of **local** jobs with
  `status='queued'`. `try_start_next(app)` picks the oldest one (`next_local_queued_job`:
  `status = 'queued' AND remote_host IS NULL ORDER BY created_at ASC`) and starts it if the
  slot is free and the queue isn't paused. A remote job is also `queued` while it waits in its
  server's `tsp` queue, so the `remote_host IS NULL` filter is what keeps the laptop from running it
  (ADR-024 o item 1; a test with the filter removed goes red). Called after enqueue, after each job finishes
  (`drive_job`), and on resume. This survives an app restart for free.
- `JobRunner` = `data_dir` + `Mutex<Option<RunningJob>>` (the single slot) + two `AtomicBool`s: the
  user's pause flag `paused` and the terminal exit flag `exiting`. `RunningJob { job_id, pgid,
  cancelled }`. Concurrency = 1 (domain rule #4).
- **Pause is queue-only.** `pause_queue` stops the *next* job from starting; the running job runs to
  completion. We deliberately do **not** SIGSTOP the running ORCA: it holds all its RAM
  (nprocs × maxcore) frozen, and MPI ranks stopped mid-communication may not resume cleanly.
- **Exit stops the queue for good.** The exit flow's first step, and the backstop's (ADR-027 M2
  amendment item 6; `JobRunner::pause_for_exit`), sets the **terminal exit flag** before
  `terminate_on_exit` runs, so the slot the killed job frees starts nothing: otherwise its drive
  thread's `try_start_next` could launch the next queued ORCA during the kill's 2 s grace, and that
  mpirun would outlive the app (the SIGKILL sweep matches only the old job dir). The slot claim is
  `JobRunner::claim_next`, which refuses while the exit flag **or** the user's pause is set, under the
  `running` lock. The exit flag is separate from the user's pause (ADR-027 M3 amendment, item 4):
  `resume_queue` (`set_paused(false)` → `JobRunner::set_user_paused`) clears only the user's flag, so a
  Resume click during the exit wait — up to the backstop's 60 s, with the window still open — starts no
  queued job, and a local submit after the exit flow began queues its job but claims no slot (a
  `create_job` step B refuses before queueing once exit has begun). The user's pause and resume are
  otherwise unchanged; `is_queue_paused` reports the user's flag.
- **Lock order** is always `running` → `db` (only `claim_next`, called from `try_start_next`, nests them); `cancel` and
  `start_run` take each lock alone. No inversion, no deadlock.

## Cancellation — killpg the group **and** sweep the escaped MPI ranks by cwd

**The trap:** `process_group(0)` does **not** put ORCA and all its MPI ranks in one group. On a
`%pal nprocs 4` run (verified with real `ps`), only the `orca` parent, its `sh`, and `mpirun` share
the leader's group — **each MPI rank (`orca_*_mp`) has its own process group** (`PGID == its own
PID`), because `mpirun` `setpgid`s every rank so terminal signals can't reach them. So
`killpg(pgid, …)` reaches only orca + sh + mpirun, **not the ranks**. See
`debugging/004-mpi-ranks-escape-process-group.md` and `orca/gotchas.md`.

A plain `killpg` *appears* to work only because a SIGTERM'd `mpirun` reaps its own ranks on the way
out (pure OpenMPI cooperation). It breaks on the SIGKILL path: after the grace period
`killpg(SIGKILL)` kills `mpirun` instantly, so it can't forward anything → **N orphaned ranks burn
N cores forever** — exactly the heavy-job-won't-exit-on-SIGTERM case where the user hits Cancel.

**Fix — cwd is the reliable membership signal.** Every process of a job runs with `cwd` = the job
directory. *(Changed in `[2026-07-28] fix: MPI ranks escape process group on cancel`.)*

- `sweep_job_processes(job_dir, sig)` walks `/proc/<pid>/cwd` and signals every live process whose
  cwd matches the canonicalized job dir, skipping our own pid. Best-effort; unreadable `/proc`
  entries are skipped. This is the safety net behind `killpg`.
- `terminate_job(pgid, job_dir)`: (1) `killpg(SIGTERM)`; (2) wait **up to 10 s** for the group to
  drain (heavy jobs may still be flushing `.gbw`); (3) `sweep(SIGTERM)` — catches ranks mpirun
  never reached — **before** any SIGKILL, so ranks still get a clean exit; (4) 2 s grace;
  (5) `killpg(SIGKILL)` **and** `sweep(SIGKILL)`. Logs (`eprintln!`) if the final sweep had to
  hard-kill anything — that means the graceful path failed. (`terminate_job` and
  `sweep_job_processes` are `pub(crate)` and reused by the xtb pre-optimizer — ADR-009.)
- **Non-blocking cancel.** `terminate_job` can take ~12 s, so `cancel` spawns it on a thread and
  returns immediately; the `cancelled` flag already guarantees `drive_job` finalizes as
  `cancelled`, so the UI needn't wait. The frontend Cancel button shows a disabled "Sending
  cancel…" until the terminal `job:status` arrives (a remote job's ends when `cancel_job` returns,
  ADR-024 o22.14.8).
- **App exit** (`terminate_on_exit`, a step of the exit flow, off the main thread; ADR-027 M2 amendment
  item 6, `modules/tauri-core.md`) runs the same `terminate_job` and returns only once the tree is dead;
  `prevent_exit` keeps the process alive meanwhile, and the flow calls `app.exit` after it. The queue's
  terminal exit flag is set before it (see "Sequential queue").
- **A job still starting at exit.** Between `claim_next` and the spawn the slot holds the job with
  **pgid 0** (`prepare_job_dir` and the spawn are running). `terminate_on_exit` takes its job through
  `JobRunner::job_to_terminate`, which polls every 20 ms for at most 2 s (`STARTING_JOB_WAIT` /
  `STARTING_JOB_POLL`) until the pgid is set — then it kills that tree — or the slot is empty (the
  start failed: nothing to kill). A job still at pgid 0 after 2 s is reported on stderr and not
  killed. Without the wait, the new ORCA would start after the kill returned, outlive the app, and the
  next start's `reconcile_on_startup` would mark `failed` a job whose orphan is still writing. Worst
  case for `terminate_on_exit`: 2 s + 10 s + 2 s ≈ 14 s, inside the exit backstop's 20 s steps bound and 60 s flow bound.
- `cancel(app, job_id)`: **queued** → finalize as `cancelled` (nothing to kill); **running** → set
  the `cancelled` flag, then spawn `terminate_job`; other status → `Backend(...)`. A **remote** job
  that is queued, running or cancelling is refused first (`ssh_backend::refuse_if_remote_live`, "job …
  is <status> on server <host>: cancel it first (the cancel goes through the server)") — the belt: the
  cancel core routes such a job to the remote cancel before any backend is reached (ADR-024 o22.3),
  and a local `cancelled` would be a state the server contradicts (ADR-024 i, o item 2). `drive_job`
  checks the flag after `child.wait()` and records `cancelled` with a clean message.

## Startup reconciliation

`reconcile_on_startup(&Connection)` (called in `lib.rs` setup before the connection is managed):
every **local** job still `running` in the DB (`remote_host IS NULL`; a remote job keeps computing on
its server while the app is closed and is decided only by the server's facts) is re-checked — if its dir shows a finished ORCA run
(`.exit_code` + banner) it is finalized (with results); otherwise it is marked `failed` with "app
was closed while this job was running". Both go through `finalize_job_conn`, so the run times are
recorded: start and end from the `.exit_code` it found, or the start alone (the reconcile time is not
an end). `queued` jobs are left for the startup `try_start_next` to
resume. This closes the Phase 1 gap where a crashed `running` job stayed `running`.

## Graceful stop — investigated, not implemented

ORCA reportedly supports stopping a geometry optimization cleanly after the current cycle via a
marker file (preserving a valid `.gbw` + last geometry). This could **not** be confirmed: the ORCA
6.1 manual isn't indexed locally yet (Phase 4; `resources/manual/` holds only a README). So only
hard kill (killpg + sweep) is implemented. See `wiki/orca/gotchas.md` — revisit "Stop after current
cycle" once the manual is indexed.

## SshBackend (`ssh_backend.rs`)

The design is ADR-024 (Decisions a–o). The server-side scripts, the pure classifier and the wire
parsers are in `src-tauri/src/remote/` ([remote-jobs.md](remote-jobs.md)). The backend's **core** is
`src-tauri/src/ssh_backend.rs`: Tauri-free functions over the database (`&DbState`, locked only
around their own reads and writes — never across an ssh call, which a test checks with `try_lock`)
and a `CommandRunner` (the real `SystemRunner`, ADR-005: system `ssh`/`rsync`). `SshBackend` in
`execution_backend.rs` is the thin `AppHandle` wrapper over it, like `LocalBackend` over
`local_backend`; the commands that call it are below ("Commands and the in-flight guard"). Unit order
is ROADMAP Phase 5.

**Coordinates.** A job is remote iff `remote_host`, `remote_job_dir`, `remote_socket` are set
(`coordinates(&job)`; schema v20). They are written once at submit and every later call uses them,
never the profile's current values (n 6b); `recorded_root` reads the root back from the job dir
`<root>/jobs/<id>`.

**Submit** — `submit_remote(db, runner, sink, data_dir, job_id, profile_id) -> Result<SubmitAttempt>`
(`SubmitAttempt { outcome: SubmitOutcome, pal: PalAlignment }`; `sink` gets the `job:status` a write of
the pending flag owes):

| step | what | the row after a failure here |
|---|---|---|
| 1 | no ssh: a draft without coordinates; a Claude draft only on its stored `mcp_target` (`mcp::steps::refuse_target_mismatch_conn`, on the row just read — only a mismatch refuses, a NULL target passes; ADR-027 M4d amendment, item 6); the profile a run target (`is_run_target`, one slot, a valid host); the local job dir `<data_dir>/jobs/<id>` prepared by `local_backend::prepare_job_dir_with` (each file written only when its bytes differ, ADR-024 o23.13.5) with the input from `jobs.input_content`, its `%pal` **aligned downward** to the mask (`align_remote_pal`, below), and the aux files (`read_aux_files`, shared with the local run), then listed by `upload_expected` (an unreadable `%pal`, over 1000 files or a name outside the path rule refuses) | the row unchanged (a draft, no coordinates) — `Err`; the local dir may be written and is rewritten on the next attempt (o 14.4) |
| 2 | **persist** (o 3.1), in the same lock as step 1: one transaction sets `queued`, `backend_id`, the coordinates (`<root>/jobs/<id>`, `<root>/tsp/slot0.sock`) and the local `job_dir`, guarded on `status = 'draft' AND remote_host IS NULL` | rolled back: a draft |
| 3 | **prepare** call (read-only, o 3.2/13.1/14.1): every existing component of the root a directory at its own realpath, `<root>/bin` and `<root>/tsp` included; does each uploaded script (wrapper, cancel, collect) hash right | `queued` + coordinates; label "not on the server" |
| 4 | when `bin/`, `tsp/` or any script is missing: **install** call, then **prepare again** — every script must now hash right (post-condition) | same |
| 5 | **upload**: `rsync -a --checksum --mkpath`, never `--delete`, timeout 60 s + 1 s per 256 KiB (a floor, not measured) | same |
| 6 | **the submit call** (o 3.3, 60 s; `submit_call`): `Enqueued`, a typed refusal (`Refusal`, o23.7), `RefusedKup`, `FailedAfterClaim`, or no readable reply | `queued` + coordinates; the label call decides — or, after a slot refusal, the pending re-check |

Steps 3–6 never change the status: whatever happens, the row stays `queued` with its coordinates
and the label call (o 3.4) resolves it from the server (Decision c). Their one write
(`record_attempt(db, sink, plan, outcome, pending)`, one statement, guarded on the row still being this
remote `queued` job and acting on its row count): `error_message` = the attempt's failure for people
(`NULL` after `Enqueued`); the pending flag `submit_pending_since` by `PendingWrite` — for a submit the
user started (`after_user_attempt`), `Set` (`COALESCE(…, now)`) when the slot check refused it
(`makes_pending`: `Blocked` or `SlotCheckFailed`, ADR-024 o23.1), `Clear` on `Enqueued`, `Keep`
otherwise; and — **only** for `SubmitReply::RefusedKup` — the profile's stamp and the facts it
certified are cleared (`clear_verified`; n item 7, o 13.3). When the message or the flag changed it
emits `job:status` through `sink` after the lock. A refusal is never matched by its text. The outcome:

| `SubmitOutcome` | from | offered next |
|---|---|---|
| `Enqueued { tsp_id }` | `enqueued <id>` | (the poller, B2) |
| `NotClaimed { step, refusal }` | a failure in steps 3–5 (`Refusal::Other(why)`), or the submit call's refusal (`Blocked`, `SlotCheckFailed`, `LockBusy`, `UploadMismatch`, `Other`) | retry or cancel ("not on the server"); a slot refusal makes the job **pending** (below) |
| `KillUserProcesses { evidence }` | `refused-kup` | the profile is no run target until a connection test passes; cancel |
| `FailedAfterClaim { reason }` | `failed-after-claim` | cancel only ("submit interrupted") |
| `Unknown { reason }` | a timeout, ssh exit 255, an unreadable reply or an echo that differs | the label call decides |

Every stdin-fed call goes through one helper: `ssh -o BatchMode=yes -o ConnectTimeout=10 -o
ServerAliveInterval=30 -o ServerAliveCountMax=4 -- <host> bash -s` (the keepalive: ADR-024 o24.5)
with the script and its NUL list (n item 11); the reply is parsed first, ssh exit 255 is
ssh's own failure, and a complete reply with any exit status but 0 is not trusted.

**`%pal`, aligned downward only** (o item 14.2, domain rule #8) — `align_remote_pal(input, mask)`, on
every attempt, from `jobs.input_content` (the database keeps the user's original) with the
**attempt's** mask: `nprocs = min(the input's %pal nprocs, the distinct CPUs of the mask)`
(`models::server_profile::distinct_cpus`: `0-3,2-5` is 6); no `%pal` → the distinct-CPU count, as a
local run. A small `%pal` is never raised (a per-rank `%maxcore` multiplies with it). The input's
`nprocs` is read by `local_backend::read_pal_nprocs` (the first `%pal`, single-line or block form; a
`%pal` without a readable positive `nprocs` refuses, never guessed); the text is rewritten by the local
run's own `align_pal_nprocs` (local behaviour unchanged). Post-condition: exactly one `%pal` directive,
stating that `nprocs`. The aligned input is written into the local job dir before `upload_expected`,
so the local dir = the uploaded bytes = the hashed list. `PalAlignment { input_nprocs, nprocs,
mask_cpus, rewritten }` comes back with every attempt; `notice()` is the visible line `[OrcaStudio]
%pal nprocs aligned to N (the server profile's core mask has K CPUs; the input had …)`, `None` when
nothing changed — `submit_job` and `retry_remote_submit` return it as `notice` with the outcome (it
is not an error, so never `error_message`). Open (not measured; the local path shares it): which of a `%pal` block and a
`PALn` keyword ORCA honours when both are present.

**Label** — `label_remote(runner, &job)`: the read-only label call by the recorded coordinates →
`LabelReport { facts, label }`. Writes nothing.

**Retry** — `resubmit_remote(db, runner, sink, data_dir, job_id) -> SubmitAttempt`: for a remote `queued`
job, only when the label call says **"not on the server"** ("submit interrupted" is never retried:
the interrupted call may still be running on the server, o item 8). The profile (by `backend_id`)
supplies the mask and the ORCA path and must still be a run target with the recorded host and root;
only then (the label call comes first, so a refused retry writes nothing) is the local dir (the
recorded `job_dir`) written again from `input_content` with the **current** mask — a retry after a
mask change uploads the new `nprocs` — and steps 3–6 run. A job whose cancel is pending is refused in
the retry's locked read (`retry_checks` → `commands::jobs::refuse_while_cancel_pending`, "undo the
cancel first", ADR-024 o22.8), before any call, and so is a job whose submit is pending ("a submit is
pending; the slot is re-checked every period", o23.8). `retry_checks` is the two refusals plus
`plan_checks` (queued remote, a run target, host/root/socket unchanged), and `plan_from` derives the
plan; the pending re-check uses the same two through `pending_plan` (below).

**No Withdraw** (ADR-024 o22.7, o22.14.7). A remote job that is not in the server's hands ("not on
the server", "submit interrupted") is cancelled like any remote job: the cancel's delivery makes its
dir (`mkjob_call`: `mkdir -p <job dir>` and the o-1 shapes re-asserted after it, one call) before
`cancel.sh` (o22.4.3; below, "Remote cancel"), and the classifier decides at the next ordinary step.
The calls a delivery and a sweep share: `ready_server` (prepare → install if needed → prepare),
`label_call`, `mkjob_call`, `cancel_call(runner, coords, root)` (`cancel.sh cancel <job> <root>`
through the trampoline: rc and stderr) and `collect_and_classify`.

**The trampoline** (o item 14.1; format and controls in [remote-jobs.md](remote-jobs.md)): every call
of an uploaded `cancel.sh`/`collect.sh` is one `bash -s` call whose stdin is the trampoline and the
NUL list `<root> <name> <sha> <args…>`, so no per-job value passes through the remote login shell. It
runs only a name of its closed allow-list (`cancel`, `collect`), by its sha, as a regular file at its
own realpath, under a per-script time budget, with stdin at EOF.

**Refusals** (o item 2, n 6b): `refuse_if_remote_live(&job)` refuses a local cancel or delete of a
remote job that is remote-live — `queued`, `running` or `cancelling` (o22.5; the one set, listed in
[remote-jobs.md](remote-jobs.md#a-remote-job-in-the-database-schemas-v20v22)) — with "job … is
<status> on server <host>: cancel it first (the cancel goes through the server)" (o22.14.7).
`delete_job_conn` and `local_backend::cancel` call it, and `cancel_remote` as the local path's belt —
`local_backend::cancel` **at function entry, before any branch** (o 14.5), so no caller reaches a local
kill or a local `Cancelled` for a remote job; a profile with such jobs keeps its host and root and cannot be
deleted ([server-profiles.md](server-profiles.md)).

**`SshBackend`** holds the `AppHandle` and, for a draft, the target profile id. Its inherent
methods run the core with the real runner and block (call them off the main thread):
`submit_attempt(id, runner)` → `submit_remote` (the whole `SubmitAttempt`, `%pal` included), `retry(id,
runner)` → `resubmit_remote` — both take the runner as a seam, and the commands pass the real runner
wrapped in a `ContactRunner` (o22.8, o23.9) — and `label(&job)` → `label_remote`. A write of the pending
flag emits through `AppSink`. The trait's
`submit` is `submit_attempt` narrowed to `Ok` for `Enqueued` and an `Err` carrying any other outcome's
failure (the row is `queued` either way) — the trait has no room for the `%pal` notice, so
`submit_job` calls `submit_attempt`. `status` reads the row; `cancel` is `ssh_backend::cancel_remote`,
reached only through the cancel core's guarded path (a live remote job never gets there): a live job
gets `refuse_if_remote_live`'s reason (checked first), a terminal one "nothing to cancel";
`poll_log` reads one chunk of the remote `output.out` by the job's coordinates
(`ssh_backend::poll_log_remote`, read-only, no guard); `fetch_results` refuses — a remote job's files
are fetched by the poller's status step, under the job's in-flight guard (below).

**Commands and the in-flight guard** (`commands/remote_jobs.rs`, `in_flight.rs`; ADR-024 o items 4,
5 and 15):

| command (TS `invoke`) | returns | does |
|---|---|---|
| `submit_job({ id, target? })` | `null` (local) / `SubmitResponse` | `target` absent/`null`: the local submit, unchanged. `target` = a profile id: `SshBackend::submit_attempt` through `attempt_with_contact` — a `ContactRunner`, a slot refusal counted toward the pending notice, the last contact written to the record (ADR-024 o23.9) |
| `retry_remote_submit({ id })` | `SubmitResponse` | `SshBackend::retry` through the same `attempt_with_contact`: writes its last contact to the job's remote record whatever it returned (`note_retry_after`, inside the guarded work; ADR-024 o22.8 — no longer a removal). Refused while a cancel is pending and on a pending submit (o23.8) |
| `label_remote_job({ id })` | `LabelReport { facts, label }` | `SshBackend::label` (read-only) |
| `cancel_job({ id })` | `CancelResult` (`{ result, … }`) | async: `spawn_blocking` + `poller::app::with_poller` → `cancel_job_core` — **not** `guarded_blocking` (the core claims the guard itself). A remote live job: recorded, then delivered if the guard is free (below, "Remote cancel"); any other job: `Backend::for_job` → local cancel (`{"result":"dispatched"}`) |
| `undo_cancel({ id })` | `UndoResult` (`"undone"` / `"send_marked"` / `"nothing_pending"`) | `revoke_cancel_core`: one locked write, no guard, no ssh |
| `retry_remote_fetch({ id })` | `StatusStep` (`{ step, detail? }`) | `guarded_blocking_held` → `Poller::retry_fetch(&guard)`: refused while a cancel is pending (its first, locked read, o22.8); the strikes reset, one status step |
| `watch_job_log({ id, open })` | `null` | `LiveLog::open` / `close` (any job id; never ssh) |
| `remote_job_state({ id })` | `RemoteStateRead { seq, state }` | `RemoteStates::read`: the job's record (`null`: none) and the launch-wide change number, read together (memory only; no guard, no ssh) |

`SubmitResponse { outcome, pal, notice, memory_notice, failure }` is the attempt with `pal.notice()`,
the submit-time memory and disk check (`memory_notice`, a separate field — the view shows both; see
"The memory and disk preflight") and `outcome.failure()` in words. Retry and label dispatch on the job's coordinates
(`Backend::for_job`) and refuse a local job. Every remote operation (`run_guarded`, over the `AppHandle`-free `guarded_blocking`
and `announcing_change`; every remote entry point is pinned to go through it — `create_job`'s remote step B runs the same
guard, `announcing_change`, `attempt_with_contact` and `submit_remote` on its own blocking thread, `modules/mcp-server.md`,
"Step B"):
- claims the job's **in-flight guard** first, before `spawn_blocking`, and **refuses** a job that already
  has an operation in flight (`AppError::Conflict` "an operation on job … is already in progress");
- runs in `tauri::async_runtime::spawn_blocking` (the commands are `async`), never holding the
  database lock across an ssh call (the core's rule), the guard moved into the task so the job stays
  claimed until the operation ends;
- emits `job:status` with the local run's payload (`local_backend::emit_status`, the one emitter)
  when the row's status or `error_message` changed (`status_to_emit`): a failure after the persist
  step changes only `error_message`, and the UI must still reload to show it.

`InFlight` is managed state: a `HashSet` of job ids behind a mutex, in memory only, empty on every
launch (o item 4). `acquire(id) -> Result<InFlightGuard, AppError>` is the command's shape (refuse);
`try_acquire(id) -> Option<InFlightGuard>` is the poller's (skip the job this tick, B2); `is_busy(id)`
reads it. The guard owns an `Arc` of the set (`Send + 'static`) and frees its id on drop — on return,
on an early `?`, and while a panic unwinds (a poisoned mutex is recovered: the set is only ever
touched by one insert or remove). **`cancel_job` claims nothing itself**: its core records a remote
cancel without the guard and delivers it with `try_acquire` (a busy job leaves it pending, never a
conflict; below, "Remote cancel"); any other job takes the guarded path — claimed (`acquire`, a busy
job refused), read again and dispatched with the guard held. The claim precedes the read that acts: a
remote submit holds the guard from before its persist step, so a cancel cannot read the draft and
then act on the `queued` row the submit persisted meanwhile — such a read finds a remote-live row and
goes once to the record path (o22.3). `undo_cancel` takes no guard (one locked write). The local submit claims nothing (the persist step's
`WHERE status = 'draft' AND remote_host IS NULL` already decides between a local and a remote submit
of the same draft). `delete_job` claims the guard too (o15.2), through its `AppHandle`-free body
`delete_job_guarded`: a busy job (a poller status step, a remote command) is refused; then
`delete_job_conn` decides under one lock (refusing a non-terminal remote job, o2), and the job's
live-log state and poller memory are dropped. The poller's log poll is the one operation that takes
no guard (o16.5).

**Tests.** Over a fake runner (`ssh_backend/tests.rs`): the call order (prepare → upload → submit;
prepare → install → prepare → … on a fresh server), the row at every call (persisted before the
first), every failure point after the persist (each leaves `queued` + coordinates + the failure,
nothing after it runs, the stamp kept), only `RefusedKup` clearing the stamp, refusals before any
ssh writing nothing, retry gating, and `%pal` (48 on 4 CPUs → 4, 2 on 12 → 2, `0-3,2-5` →
6, the block form, an unreadable or doubled `%pal` refused before anything is written, a retry
aligning to the current mask), a retry whose coordinates change during its label call refused with
nothing written or sent, and `cancel_remote`. The guard (`in_flight.rs`): a second claim refused, ids
independent, freed on drop and on a panic (in place and in another thread), one winner among racing
claims. The commands (`remote_jobs.rs`, `jobs.rs`): the job claimed for the whole blocking work of
`guarded_blocking` (a concurrent `try_acquire` is `None` from inside it, the id free afterwards) and a
busy job refused before its work runs; `status_to_emit`; the `SubmitResponse` wording and wire shape,
the `Outcome` / `FailReason` / `LabelReport` / `StatusStep` (a sweep's `{ text, answered }` error) /
`CancelResult` / `UndoResult` wire shapes, a local submit answering `null` as before; and, pinned in
the source — as `AppHandle`-bound bodies, `for_submit(None)` is local and `submit_job`'s local arm
reaches nothing remote, and no command sets an arbitrary status; `cancel_job` runs `cancel_job_core`
inside `spawn_blocking` with the app's poller and claims no guard itself (no `guarded_blocking`, no
`acquire`), `undo_cancel` is a shell over `revoke_cancel_core`, and the guarded path's claim precedes
its one read that acts; the retry writes its contact inside its guarded work and no remote command
removes a record. The cores' behaviour is tested in `poller/cancel/tests.rs` (below).
End to end against the real scripts: [remote-jobs.md](remote-jobs.md) (`backend_e2e_tests.rs`).
Negative controls: [log.md](../log.md) (5.3 B1 Part A, 2026-10-05; Part B, 2026-10-06; o21, 2026-10-17).

### The remote poller's core (`poller.rs`, `poller/`; ADR-024 o item 4, o15, o16)

One loop over every non-terminal remote job, started at launch. The core below is `AppHandle`-free;
`poller/run.rs` is the loop's body and `poller/app.rs` its thin `AppHandle` shell (see "The loop"
below). Every step takes the database, a
`CommandRunner` and a **`PollerSink`** — `log(job, lines)`, `convergence(job, events)`,
`log_reset(job)`, `status(job, status)`, `remote_state(job, seq, state)`; the `AppHandle` sink maps
them to the local `job:log`, `job:convergence`, `job:status` payloads (`local_backend::emit_log` /
`emit_convergence` / `emit_status`, all `pub(crate)`) plus `job:log-reset { job_id }` and
`job:remote-state { job_id, seq, state }`. `remote_state` is called with the record map's lock held
and must not call back into it. The tests use a recording sink, which keeps the `job:remote-state`
events apart from the stream and status events and asserts each was emitted under that lock.

**The ssh calls** (`ssh_backend.rs`): `poll_log_remote(runner, coords, offset)` — one `POLL_LOG`
call, `POLL_LOG_TIMEOUT` = 10 s, reply through `parse_poll_reply`'s length post-condition;
`fetch_remote(runner, coords, local_dir, policy)` — `rsync -a --checksum <shared filter>` down
(`FETCH_TIMEOUT` 300 s, `FETCH_GBW_TIMEOUT` 1800 s with the `.gbw`; neither is measured), then the
server's `LIST` (Rust re-derives every selection), then **`compare_download`** of the filter-selected
local subset against it. Any failure is an `Err` = a failed fetch. `collect_and_classify` (one collect
+ `classify`, with its one retake, the re-enqueue count taken from the snapshot's own claim) is shared
with a cancel's delivery and the sweeps; the ordinary step's collect is `collect_readying`, which
readies the server once and collects again when the collector answers `not-installed` (an app upgrade
changed its sha; ADR-024 o25.7). `sweep_call` runs `cancel.sh sweep` for a `Lost` job's orphans, and
`reenqueue_plan` binds a re-enqueue to the local dir's digests (o25.2, o25.4).

**The status step** (`Poller::status_step(job_id)`): claims the in-flight guard with `try_acquire`
and returns `Busy` for a busy job (o15.3). Then, with nothing locked across a call:
1. **one read decides** (ADR-024 o22.13.1): `live_remote` reads the row and its pending cancel
   (`pending_cancel_conn`) under **one** lock. A row that is no longer a non-terminal remote job
   (finished, vanished, local) → `NotLive`, its live state and memory dropped, no call;
2. **a pending cancel** (`cancel_requested_at` set) → the step is the cancel's **delivery**
   (`Poller::deliver_pending`, the body of "Remote cancel" below, with this read as its step 1)
   instead of everything after it — before step 3, so delivery runs first on reconnect (Decision i)
   and no fetch runs while a cancel is pending. `retry_fetch` keeps its own pre-check ("undo the cancel
   first"); a cancel recorded after it is caught by this read. Delivery never downloads: its result is
   the step's (o22.13.2);
   - **a pending submit** (`submit_pending_since` set, read by the same read) → the step is its
     **re-check** (`Poller::recheck_submit`, below, "The pending submit") instead of everything after
     it — after the pending cancel, so a re-check never overtakes a cancel, and before step 3 and the
     label call (ADR-024 o23.10);
3. a fetching outcome already struck out `MAX_FETCH_STRIKES` = 3 times in a row → `FetchStopped`, no
   call (the manual retry below starts over);
4. a **`cancelling`** row is **swept** (below, "The sweep of a `cancelling` job");
5. a `queued` row: the read-only label call; "not on the server" / "submit interrupted" → `Labelled`,
   nothing collected or written. A `running` row skips it;
6. `collect_readying` with the recorded socket; a transport or reply failure → `CheckFailed`,
   nothing written. The step's `Clock` (the app's `SystemClock`; the tests inject `TestClock`) is read
   before and after the collect. A **never-start after the re-enqueue's claim** (`Failed {
   WrapperNeverStarted }`) is confirmed first (`Poller::never_started_again`, ADR-024 o25.15): the
   first pass of a run, and a consecutive one whose collect started less than 45 s after the first
   one's collect ended, is `Shown` with a neutral text and the row stays `queued`; a later consecutive
   pass takes the evidence path and ends `failed`. Every other verdict goes to `act_on` — the dispatch
   a sweep shares:
   - a classifier **`Cancelled { started: false }`** (row 4, nothing ran) → `Cancelled`: the row is
     written terminal `cancelled` with `completed_at`
     (`ssh_backend::mark_cancelled_conn`, the path of every poller terminal `cancelled`; ADR-024 o17; the same write
     clears the pending-cancel columns, o22.2), under one lock after the live-row re-check, acting on
     the write's row count (0 → `RowChanged`); nothing is downloaded, the live state is dropped and
     `job:status` is emitted;
   - **`Cancelled { started: true }`**, **row 1 `CorruptStarted`** (with `.cancelled` or without,
     o25.8) and **row 8 `Lost` with no orphans** (a stale boot, or an emptied session) → the
     **evidence fetch** (below);
   - **row 8 `Lost` with orphans** (this boot) → **the orphan sweep** (`poller/lost.rs`, o25.2): ready
     the server, `cancel.sh sweep` (which re-checks row 8 itself and never publishes `.cancelled`),
     collect and classify again; an empty session → the evidence fetch in the same step; orphans left
     → `LostSwept`, counted by o22.13.4's rule over the `Lost` job's own counter and baseline, the 3rd
     without progress writing `lost` anyway with the survivors named; a sweep exit 4/5 ("wrapper
     alive", "not row 8") signals nothing and is not counted;
   - **row 11 `ReEnqueue`** (the first never-start) → **the one re-enqueue** (`poller/reenqueue.rs`,
     o25.4, o25.14): the plan decided locally without writing (an unverified profile → `ReEnqueueWaiting`
     with no call; a changed core count → `failed` with no call), the server readied, one `submit.sh
     reenqueue` → `ReEnqueued`, `ReEnqueueWaiting` (slot busy, slot check error, lock busy: nothing
     claimed), `CheckFailed` (no answer) or `ReEnqueueRefused` (any other answered refusal; the 3rd →
     `failed`); the row stays `queued` until a terminal write;
   - **row 3 `Cancelling { session }`** on a `queued`/`running` row → `Shown(Cancelling)`: **one**
     guarded write sets status `cancelling` and its text and NULLs both pending-cancel columns
     (o22.12.1/o22.13.5 — the v21 CHECK admits a request on `cancelling`, so a test pins the NULLs, not
     the CHECK), 0 rows → `RowChanged`; then the sweep baseline (`PollerMemory::note_cancelling`);
   - any other **non-fetching outcome** (`is_fetching` false) → `Shown`: the classifier's `Running`
     moves a `queued` row to `running` (stamping `started_at`, clearing `error_message`); `Queued`
     clears `error_message`; `Indeterminate` writes nothing (the row keeps the last known state's
     text; "could not be decided on this check" goes only to the remote record's `check_error`,
     ADR-024 o19.3, though the live row is still re-checked, so a changed row is `RowChanged`); every
     other outcome writes its own `shown_message` and the status stays as it was. `job:status` only
     when the row changed (`status_to_emit`);
7. a **fetching outcome** (`Completed`, `Failed{NonZeroExit | BadExitCode | NoNormalTermination}`)
   sets the in-memory fetching flag (no more log polls), then `fetch_remote` into the job's local dir.
   A failure counts a strike and writes it to `error_message` ("attempt n of 3", then "automatic
   fetches stopped until a manual retry") → `FetchFailed`, the status unchanged. On success the
   status comes from **`detect_completion` over the downloaded `output.out` / `stderr.log` /
   `.exit_code`** (rule #6; `.exit_code` read with the strict `parse_exit_code`) — never from the
   classifier's verdict. The energy and wall time come from the downloaded tail
   (`RESULT_TAIL_BYTES`). Then **one transaction under one lock** re-checks the row (still this live
   remote job, else `RowChanged` and nothing written) and writes, in the local finish path's order,
   the terminal status (`finalize_job_conn`, which also records the run times from the fetched copy:
   `.started`'s start and `.exit_code`'s preserved mtime, clock `server`, cross-checked against the
   copy's `TOTAL RUN TIME`), on `Completed` the energy/wall time
   (`set_job_results_conn`), and the parsed results (`parse_results_after_completion`, which may
   advance to `parsed`). Then the live view is drained from the copy and `job:status` is emitted
   last → `Finalised`. When a delivery found the job **ended before the cancel** reached the server
   (`JobMemory.ended_before_cancel`, set by the click's and the poller's delivery alike), `finalise`
   adds `ENDED_FIRST_NOTE` ("The job finished before the cancel reached the server.") **last** in the
   same transaction, after the parse: the whole message of a `completed` row, a new line after
   `detect_completion`'s for `failed`, and after a results-parse failure's, which
   `set_job_parse_error_conn` writes over the message — so the note survives it (o22.13.2). The flag is
   per launch: a restart before that `finalise` loses the note, never the result.

### The pending submit (`poller/pending.rs`, ADR-024 o23)

A submit the user started that the slot check refused — `blocked` (slot busy) or `slot-check-error` —
is **pending** (`jobs.submit_pending_since`, v22; [remote-jobs.md](remote-jobs.md#a-remote-job-in-the-database-schemas-v20v22)).
Every status step of such a row **re-checks it, and the re-check is the submit itself**: nothing is
freed by force (m2, rule #8), the app waits for the blocking work to end and submits by itself. Two
pending jobs on one slot: the first to enqueue holds it; the other queues behind it through l's
accounting (the slot daemon's running row), in the candidates' `created_at` order.

`Poller::recheck_submit(job, coords, since)`, inside `record_step` (so every call writes
`last_contact`):
1. **the plan, as a retry's** — `ssh_backend::pending_plan`: `plan_checks` (a run target with its
   stamp, host/root/socket unchanged) + `plan_from` (the local dir from `input_content` with the
   profile's **current** mask, written only where the bytes differ; `submit_args`) — minus the label
   call and the upload, and minus the retry's cancel and pending refusals (a cancel recorded after the
   step's own read is the next step's to deliver, o23.13.7). `Poller` carries `data_dir` for it. An
   `AppError::Io` / `Database` is this machine's: `CheckFailed`, pending, not counted (o23.13.2); any
   other error is a **local refusal of the plan** (the profile unverified — a mask or other target
   edit cleared its stamp, or another job's `KillUserProcesses` did —, host/root/socket moved): its own
   guarded write NULLs the flag with "The pending submit ended: … Retry submit once this is fixed.",
   then `job:status` (o23.13.3, o23.13.9);
2. **ready** (`ready_server` through its own `ContactRunner`): a failure the server answered ends the
   pending state; one without an answer is `CheckFailed`;
3. **`submit.sh`** (`ssh_backend::submit_call` through its own tracker, so the decision reads the
   call's own contact). On `upload-mismatch` — unless the previous re-check's reply was lost — one
   `upload` (its own tracker: rsync's 12 writes no contact, so `None` there is no answer, never an
   earlier call's) and one more `submit.sh` in the same step.

**The decision** is a pure function, `decide(outcome, contact, reply_lost_before, reuploaded)`,
outcome first (o23.13.4), never by reason text:

| `submit.sh` answered | `Recheck` | the flag (`record_attempt`) | counted |
|---|---|---|---|
| `enqueued` | `Enqueued { tsp_id }` | `Clear` | — (memory reset) |
| `blocked`, `slot-check-error` | `Waiting(Wait::SlotBusy / SlotCheckFailed)` | `Set` (keeps the first time) | yes |
| `lock-busy`; an unreadable reply with an `Ok` contact | `Waiting(Wait::LockBusy / Unreadable)` | `Keep` | yes (o23.13.1) |
| no reply (timeout, ssh 255: `Unknown` + `Failed` contact) | `Lost` — the next re-check uploads nothing (o23.13.6) | `Keep` | no |
| `upload-mismatch` right after a lost reply | `Deferred` | `Keep` | no |
| `upload-mismatch` after its one re-upload; `refused` (values, marker, row, …); `refused-kup`; `failed-after-claim`; `Unknown` with no call made | `Ended(why)` — the row shows it with the manual Retry submit | `Clear` (`refused-kup` also clears the profile's stamp, ending every pending job of the profile at its next re-check) | — (memory reset) |

The step is `StatusStep::SubmitRechecked { since, recheck }` (`CheckFailed` for no answer before
`submit.sh` or from the re-upload, and for a local failure). A slot-busy wait's blockers are mapped to
**titles** in one read (`ShownBlocker { blocker, title }`): a blocker whose job dir is exactly
`<root>/jobs/<id>` and that job's recorded `remote_job_dir` gets the job's title; any other (outside
`<root>/jobs/`, deeper, unknown) is shown by `Blocker::fallback()`. A `record_attempt` that matched no
row is `RowChanged` and counts nothing.

**The counter** is `PollerMemory`'s, per launch (o23.4): `count_refusal` (one atomic operation) on
every counted answer — the first Create & Run or Retry that made the job pending counts too
(`attempt_with_contact`, only when its write really set the flag: `SubmitAttempt::made_pending`, false
for a 0-row write), so the notice is due at the 3rd refusal overall — never reset by a transport
failure, reset by `end_pending` when the wait ends (an enqueue, an end, `record_delivered`,
`record_ended_first`) and by a restart; `submit_reply_lost` (`note_submit_reply`) marks a lost reply
until the next answered `submit.sh` — a step without an answer keeps it (o23.14.5). From `PENDING_NOTICE_AT` = 3 refusals the record's
`pending_submit.notice` names why it waits in the most recent kind's words (`Wait::notice`): "Waiting
for the slot: held by <blockers>", "Waiting: the slot could not be checked: <why>", "Waiting: the
account lock is held by <openers>", "Waiting: the server's reply could not be read: <why>". The job
keeps waiting; Cancel is the exit (a pending cancel is delivered first and its not-on-server branch
ends the wait; an Undo leaves the flag, so the wait resumes).

**Writes and emits**: `record_attempt` (the flag with the message, one statement) and the plan
refusal's guarded NULL, each acting on its row count and emitting `job:status` after its lock;
memory last, with no lock held (R before M; never the database under M). While blocked, `submit.sh`
writes nothing in the job dir (Lab-tested); a re-check costs one prepare + one `submit.sh` per period
(about 1 s on uni, `orca/remote-sync-probe.md` items 8 and 10).

**Tests** (`poller/pending/tests.rs`, over a fake server that checks the database lock is free on every
call): the `decide` table; a free slot enqueued at the next step (prepare + submit only, the flag and
message cleared, `job:status`, counter reset); the plan a retry would send (current mask, `%pal`
aligned); slot busy kept with its first time and counted; a slot check error kept and counted; a
transport failure neither ending nor counting; a lost reply kept, the next step uploading nothing and
deferring a mismatch, the one after re-uploading once; the lost-reply mark surviving a no-answer step; a mismatch re-uploaded once then enqueued, or
ended after its retry; a re-upload ending in rsync 12 or 255 kept (no answer), in 23 ended; lock busy
and an unreadable answer counted to their notices; the most recent kind's notice; after a restart the
notice only after 3 new refusals; every answered refusal (marker, row, failed after claim,
`KillUserProcesses`, a refused prepare) ending it with its message and emit; a local plan refusal (a
mask edit with its stamp cleared, another host, another root) ending it before any ssh; an IO error
kept; an unchanged local dir not rewritten (mtime); a pending cancel delivered before any re-check
(`record_delivered` ending the wait); an Undo leaving the flag; titles only from `<root>/jobs/<id>`;
the record keeping the pending submit across a failed check; every terminal or `cancelling` write
(`finalize_job_conn`, `mark_cancelled_conn`, `record_cancelling`, `record_delivered`'s `cancelling`
branch) clearing the flag, and `record_ended_first` clearing it. In `ssh_backend/tests.rs`: only a slot
refusal makes a first submit pending (with its emit), the flag alone emitting, `COALESCE` keeping the
first time, a row that moved on taking nothing, Retry refused on a pending row, a retry not rewriting
an unchanged input. In `remote_jobs.rs`: the first Create & Run writing its contact and counting a slot
refusal through `attempt_with_contact`, and a slot refusal whose write matched no row counting nothing. End to end against the real scripts:
[remote-jobs.md](remote-jobs.md). Negative controls: [log.md](../log.md) (5.4c Part A, 2026-10-19).

**The sweep of a `cancelling` job** (`poller/sweep.rs`, ADR-024 l row 3, o22.5, o22.13.3–4). While the
bound is not reached, a step **readies the server as a delivery does** (`ready_server`: prepare →
install if needed → prepare — after an app upgrade the sha-named scripts read "not installed", and a
sweep reinstalls them, `collect.sh` included), runs **`cancel.sh cancel`** (idempotent), then
**collects and classifies**. A ready with **no answer** → `CheckFailed`, nothing more tried; an
**answered** ready failure sends nothing and goes straight to the collect. **One counting rule**: a
step in which the server answered any call (`ContactRunner::answered`) adds one to
`sweeps_without_progress`, unless its classify shows `Cancelling { session }` with `session` below
`min_session` — the **smallest** session size seen (a last size would let an oscillating session sweep
for ever): that is progress, the baseline falls and the count restarts at 0. No baseline yet (after a
restart) → it is set and nothing counted. Each update is **one** `PollerMemory` operation under its
lock (`count_sweep`), so a `restart_sweeps` click during the sweep's ssh calls is not overwritten.
Every write of `cancelling` (delivery's and the ordinary step's) sets the baseline
(`note_cancelling`, which only lowers it). From a baseline `b` the sweeps are bounded by `3·(b + 1)`;
with no real shrinking, 3. The step's result is `Swept { outcome, error }` — `outcome` the classify's
`Cancelling` (`None` when nothing could be classified), `error` the answered failure (a refused ready,
`cancel.sh` rc ≠ 0, a broken collect) — and the row's text is `cancelling_message(session, stopped)`
(guarded, `RowChanged` if the row changed). A sweep whose classify shows anything else (row 4, row 1
with `.cancelled`, row 2 …) goes through `act_on` in the same step, and that is the step's result.
**`MAX_SWEEPS_WITHOUT_PROGRESS` = 3**: the third sweep without progress reads `sweeps.stopped` with the
text "processes of the job still run after 3 sweeps"; from then a step makes **no ready, install or
`cancel.sh` call** — collect + classify only, `Shown(outcome)` (a collect failure `CheckFailed`), its
classify changing neither the count nor the baseline (a shrink seen while stopped does not resume the
sweeps; a terminal outcome still ends the job). Cancel on a `cancelling` job (`restart_sweeps`,
o22.12.1) zeroes the count and keeps the baseline; the next step sweeps and readies again. A sweep
never touches the delivery's `cancel_failures`.

**The evidence fetch** (`poller/evidence.rs`, ADR-024 o22.6, o22.13.5, o25.2, o25.5, o25.8) — the
`Evidence` kinds, keyed on the snapshot, never on the path that delivered: row 4 `Cancelled { started:
true }` → `cancelled`; row 1 `CorruptStarted` → `failed` (with `.cancelled`: "processes of the job may
survive on the server"; without it: ORCA is unlikely to have run, nothing can be swept); row 8 `Lost`
→ **`lost`** ("the server restarted while the job ran" or "the job's wrapper died without an exit
code", the survivors of a bounded sweep named); the confirmed second never-start → `failed` ("…never
started on the server after one re-enqueue … see .tsp-out"). The fetching flag; `fetch_remote`
(download + LIST); **only then** the terminal write — row 4 through `mark_cancelled_conn`/`cancel_row`
(its count acted on), row 1 with `.cancelled` through `finalise`, the 5.4b kinds through
`finalise_evidence` (one transaction, the live-row re-check; a cancel recorded meanwhile is dropped
by the write with "A pending cancel was dropped: the job had already stopped.") — then the drain and
`job:status` (the order of the fetch above) → `Cancelled` or `Finalised` (status `failed` or `lost`).
A **`lost`** write also decides the **automatic retry** in that same transaction (ADR-024 o29,
`poller/retry.rs`; `remote-jobs.md` § One automatic retry): a job lost to a server restart becomes one
new `draft` with the same upload set, and the decision line ends the lost row's text; a planned retry
is submitted **after** the drain and the lost row's `job:status`, on the step's thread, under the
retry's own in-flight guard, through the first-submit path (`submit_remote_expecting`). The third
failed fetch's terminal write does the same. **`detect_completion` decides nothing and nothing is
parsed**: a copy holding `.exit_code` 0 still ends `cancelled` (rule #6: the evidence path never
claims completion). The guarantee is the LIST check's moment, no more (a process the sweep could not
kill may write afterwards). A failed evidence fetch counts a strike with its own text →
`FetchFailed`; the step that takes the `MAX_FETCH_STRIKES`-th writes the terminal status itself with
"evidence not downloaded: <why>; it stays on the server" and **forgets the job, also when that write
finds the row changed** — so `FetchStopped` is never reached for an evidence job. A drain error of a
`Cancelled` evidence step (the variant has no field for it) is logged (`eprintln!`).

`Poller::retry_fetch(&guard)` is the manual retry: the caller (a command) holds the job's guard, which
names the job; a job whose cancel is pending is refused ("undo the cancel first", o22.8); the strikes
reset (`clear_strikes` releases `PollerMemory`'s lock first) and one status step runs.

**The last contact** (`remote/contact.rs`, ADR-024 o22.8). Every status step and every delivery runs
through `Poller::record_step`, which wraps the step's runner in a `ContactRunner`: it passes each call
through and remembers the **transport** result of the last one — `Ok` when the server answered
(whatever it answered: a refusal, a broken reply, `Indeterminate`), `Failed(why)` for a call that got
no answer (could not start, timed out, pipes failed, killed by a signal, or exit **255** — ssh's own
failure, and rsync's when ssh cannot connect, measured: [remote-sync-probe.md](../orca/remote-sync-probe.md#rsync-when-ssh-cannot-connect-2026-10-17)).
rsync's exit 12 is undetermined (a dropped transfer gives it; its other causes are not measured) and
writes nothing. A step that made no call leaves the last contact as it was. The log step never goes through
it: `poll_log` holds no guard (o16.5), so it is not a writer.

**The remote record** (`poller/remote_state.rs`, ADR-024 o19). The row's `error_message` carries the
words of a check; the record carries the structure the view needs. `RemoteStates` (managed state, one
mutex R, empty on launch) holds one `RemoteState { known, check_error, fetch, last_contact,
cancel_sends, sweeps, pending_submit }` per non-terminal remote job: `known` = `Labelled(Label)`, `Shown(Outcome)` or
`Fetching` (`{ kind, detail? }` on the wire), `check_error` = why the last check decided nothing and
**whether the server answered** — `CheckError { text, answered }`, `{ "text", "answered" }` on the
wire (ADR-024 o22.14.3) — so the view prefixes "Server answered: …" / "Server unreachable: …" from the
error's own flag, never from `last_contact`,
`fetch = { strikes, stopped }` re-read from `PollerMemory`'s strike counter on every apply
(`stopped = strikes >= 3`), `last_contact` = `{ kind: "ok" }` / `{ kind: "failed", detail }` / `null`
before the job's first call this launch (o22.8), and `cancel_sends = { failures, stopped }` re-read from
`PollerMemory`'s cancel-failure counter like the fetch bound (o22.4.5), and `sweeps = { count, stopped }`
re-read from the sweep counter (`stopped = count >= 3`, o22.13.3), and `pending_submit = { since,
refusals, last, notified, notice }` (o23.10) — set by a re-check's `Waiting` (`last` = the counted
kind), kept with its last kind and a check error by `Lost` / `Deferred`, kept by `CheckFailed`,
`CancelNotSent` and `CancelStopped`, removed by every other step (an enqueue or an end also clears
`known`, as after a retry); `refusals` is re-read from `PollerMemory` on every apply and `notice` is
due from the 3rd. Every `StatusStep` maps through one function,
`remote_state::next`, a `match` with no wildcard: `Labelled` sets the label and clears the error;
`Shown(Indeterminate)` keeps `known` and sets `check_error` to its `shown_message` (answered); any other `Shown`
sets the outcome and clears the error; `FetchFailed`/`FetchStopped` set `known = Fetching` (the server
reports a fetching outcome; the download is failing — ADR-024 o19.11) and clear the error;
`CheckFailed` keeps `known` (including `Fetching`) and sets the error, **answered iff the step's own
last call** — the failing one, the `ContactRunner`'s `last()` that `record_step` passes in — got an
answer (a broken reply, a collect that exited non-zero, a second retake), never by the record's
earlier `last_contact`; `Busy`/`RowChanged` change nothing; `NotLive`/`Cancelled`/`Finalised`
remove the record. A delivery's steps: `CancelNotSent(why)` keeps `known` and sets the error (answered);
`CancelStopped` shows what it saw like `Labelled` / `Shown` (an `Indeterminate` as a check error),
or, having seen nothing, keeps `known` and sets the prepare's reason as the check error — the stopped
flag comes from the bound; `EndedBeforeCancel` sets `Fetching`; `CancelDelivered(o)` reads
as an ordinary step reads `o` (a fetching verdict as `Fetching`, `Indeterminate` as a check error,
any other as `Shown(o)`). A sweep's `Swept { outcome, error }` sets `known = Shown(outcome)` when it
classified one (keeping `known` otherwise) and `check_error = error`, whose flag is the sweep's **last
failing call**'s (a joined "earlier; then why" takes the later call's). `next_with(old, step, bounds, contact)` adds the bounds and the step's
contact: a step that sets the record takes both (no call keeps the old contact); a `RowChanged` after a
call updates an existing record's contact and creates none. A retry's outcome maps through
`after_retry` (o22.8, amending o19.3's removal): no call → nothing; no answer → `known` kept,
`check_error` = why (unanswered), so a `NotOnServer` keeps Retry, which the view disables while the contact is
`Failed`; an answer → `known` and `check_error` cleared for the next status step to re-derive; a job
without a record gets one. **Every write holds the job's in-flight guard**: `status_step`,
`retry_fetch` and a delivery apply the step's change (`RemoteStates::apply_with_contact(&guard, …)`,
which takes the guard) before the guard is released — never in the loop shell, which sees a step only
after its guard is gone — and `retry_remote_submit` writes its contact (`note_retry_after`) inside its
guarded work, taking the work's result as a value, writing, then returning it (a guard refusal leaves
the record alone). **No cancel removes a record** (o22.11.1). Two writers take no guard: the tick's
`sweep`, and the **bounds-only refresh** (`RemoteStates::refresh_bounds`, o22.14.3) — `cancel_sends`
and `sweeps` re-read from `PollerMemory`, everything else kept, emitted like any change, nothing for a
job with no record — which `cancel_job` runs after it restarts a bound (a new Cancel or Retry cancel
clearing the re-send count, a click on a `cancelling` job restarting the sweeps) and `undo_cancel`
after `Undone`; it reads memory as it writes, so it never writes a bound older than memory holds. Every set or removal goes
through one function that numbers it with the next value of a launch-wide sequence (never reset) and
emits `job:remote-state` **under R**; an equal record, or the removal of an absent one, emits nothing.
**Lock order:** R before `PollerMemory`'s M; nothing takes R under M or the database lock. The local finish path, by contrast, writes
the terminal status, the energy/wall time and the parsed results under **three separate** lock
acquisitions (`drive_job`); the remote one is a single locked step, so no reader sees a remote job
terminal without its results.

**The log step** (`log_step(live, runner, sink, job_id, coords)`) takes no in-flight guard and no
database lock (o16.5): `LiveLog::begin` (only a watched job; creates the state at offset 0 on its
first step), `poll_log_remote` with nothing locked, then `LiveLog::apply` under the live-log mutex. A
failed poll changes nothing (`LogStep::Failed`).

**`LiveLog`** (`poller/live_log.rs`, o16.2–16.6): one mutex over the open counts per job id
(whatever the backend; a close saturates at 0) and each watched job's state — offset,
`LineAssembler`, `ConvergenceParser`, catch-up flag, generation. An **open** of a job with state
recreates it at 0 and emits `log_reset` in the same locked step; the **last close** drops the state;
`retain`/`drop_state` drop it for a terminal or vanished job, keeping the count. Every state takes a
fresh **generation** from one launch-long counter; `apply` discards a chunk whose ticket's generation
is no longer the state's (an open, a reset or a drop happened during the poll, also across
drop-and-reopen), refuses a chunk that does not continue the ticket's offset, recreates the state on a
`reset` chunk (emitting `log_reset`), and otherwise assembles, parses, advances the offset and
emits — all under the mutex, never across an ssh call. A chunk of exactly the cap sets catch-up.
`drain(job, read, cap, sink)` reads the verified local copy from the stored offset with
`read_log_chunk` until no bytes remain, then `finish` emits the assembler's unterminated last line and
drops the state; each step is generation-checked, and an unwatched job's copy is not read. With `ORCASTUDIO_TIMING=1` (read once, `timing.rs`; any other value is off and costs one cached bool check) `open`, `apply` and `finish` each print one `[timing] live_log.<step> job=… lines=… conv=… lock_wait_us=… hold_us=… emit_us=…` line to stderr, formatted and printed only after the guard is dropped (a source-order test pins this) — B4 measurement M4.

**The loop** (`poller/run.rs`, `poller/app.rs`). `lib.rs` setup manages `LiveLog`, `PollerMemory` and
`RemoteStates` next to `InFlight`, then — last — starts one named thread (`remote-poller`), so the loop never runs
before its state exists. Every `TICK` (500 ms: a log poll starts at most that late, and catch-up's
next chunk follows within it) it runs `run::tick` — one database query (the candidates) when there is
nothing to poll — which sweeps, plans, and marks each due step **in progress before handing it out**
(`PollerMemory::begin_step`, called only once the step's coordinates are found, so a mark is never
set for a step that is not handed out), so no later tick starts a second step for that job. Each step runs on
its own short-lived thread (`spawn_step`), never on the loop thread, through `run::run_step`, whose
drop guard (`StepEnd`) clears the mark on return, early return and panic; a step whose thread cannot
start has its mark cleared at once. One thread per step and no pool: the mark already bounds it to one
step per job, and there are as many steps as non-terminal remote jobs. What bounds the **processes**
is the per-host gate inside `SystemRunner::run` (`remote::gate::REMOTE_CALLS`, ADR-024 o24.2–o24.4):
at most 8 ssh/rsync to one host at a time, in one FIFO queue shared with the commands and the
connection test, the wait outside each call's timeout. A status step waiting for a permit keeps its
job's in-flight guard, so a command on that job is refused as busy meanwhile (Cancel is recorded as
pending instead, o22.3). A Status step is
`Poller::status_step` with `SystemRunner` and `FetchPolicy::SMALL_ONLY` (`app::with_poller`); a Log
step is `log_step` with the candidate's recorded coordinates. The **`AppSink`** emits `job:log`,
`job:convergence` and `job:status` through the local emitters (the exact local payloads) and
`job:log-reset { job_id }` (the name is `app::LOG_RESET_EVENT`, pinned with the payload's wire shape —
B3 binds to both) and `job:remote-state { job_id, seq, state }` (`app::REMOTE_STATE_EVENT`, pinned the
same way; `state` is `null` on a removal). A routine failed check or poll is not logged (the host may simply be
away); a database error or a refused chunk is (`eprintln!`).
**On exit** (ADR-024 o18, decided by Anton: leave to the OS) nothing is joined: the process ends and takes the loop and step threads with it, so exit
never waits for a step (a download may take up to 300 s). An ssh or rsync child a step started runs
in its own process group (`SystemRunner`) and is left to the OS, as for the B1 remote commands; the
next launch redoes the step from the server's facts (a download is verified against the server's
listing before it is used).

**The planner** (`poller/plan.rs`): `candidates(conn)` = every `queued`/`running`/`cancelling` row
with coordinates — a row that does not read as one (partial coordinates, a row `Job::from_row` refuses)
is set aside in `unreadable`, never polled and never taken for local, and `tick` reports it once per
launch (`PollerMemory::first_report`), so one bad row cannot stop the others, and it gets no remote
record; `sweep` drops the live state and memory of every other job, then — after snapshotting the
in-progress ids and releasing M — every remote record whose job is neither a candidate nor in a step
(each with a `null` event); `plan_inputs` + `plan(jobs, periods, now)` give each job at most one due step —
`Status` every `periods.status` (`Periods::INITIAL`: 15 s) for every job, `Log` every `periods.log`
(2 s) only while watched and not fetching, or at once on catch-up; status first when both are due;
nothing for a job whose step is still running. `PollerMemory` holds, per launch, the fetching flag,
the strikes, the consecutive answered failures of a delivery (`cancel_failures`, bound
`MAX_CANCEL_FAILURES` = 3), a `cancelling` job's sweeps without progress (`sweeps_without_progress`,
bound `MAX_SWEEPS_WITHOUT_PROGRESS` = 3) and its smallest session size (`min_session`), the ended-first
flag (`ended_before_cancel`), a pending submit's refusals (`pending_refusals`, `PENDING_NOTICE_AT` = 3)
and lost-reply mark (`submit_reply_lost`), the last run of each step and the in-progress mark.

**Tests** (`poller/tests.rs`, over a fake server that checks on every call that neither the database
lock nor the live-log mutex is held, and that a log poll runs without the job's guard): the happy
fetch (label → collect → rsync → list, energy and wall time, status last); a downloaded output without
the normal-termination line → `failed` although the classifier said `Completed`; a non-zero exit
fetched and failed; a copy that fails the listing, a failed rsync (strikes, row unchanged); three
strikes stopping the automatic fetch and a manual retry finishing it; a busy job skipped; the label
call ending a job not on the server; a `running` row skipping it; shown outcomes and their emits; the
`Running` write; a classifier `Cancelled` on a `queued` and a `running` row written terminal with no
download; a `cancelling` row (o22.5) that is a candidate, is stepped without a label call, is written
`cancelled` by the server's `Cancelled` and `completed` by a late cancel (its sweeps stopped, so the
step only collects), each terminal write clearing a pending cancel recorded while the step ran
(o22.2), and whose shown text is written while the status and the pending cancel stay; a row changed
during the fetch; a job no longer live; a failed check. The live log:
**parity** — a fixture built from real ORCA outputs (`opt_output_excerpt.txt`, the dexketoprofen tail
twice, the OptTS tail; > `CAP`) streamed in `CAP`-sized and in 7919- and 4093-byte chunks equals
`BufRead::lines` and `read_convergence` on the same file; a character split across polls; an open,
and a close + reopen, while a poll is blocked in its call (stale chunk discarded, next poll from 0);
a failed and a broken poll; a shrunken log; the tail and unterminated last line drained from the copy
before the terminal status; an unwatched fetch emitting no line. The planner over the database: a
watched draft polled once it has coordinates, a local queued job never a candidate, unwatched jobs
getting only status steps, open/open/close, no log poll after a fetching outcome, a terminal job
swept with its count kept; `is_fetching` is exactly item 4's set. The loop's body: a tick hands out
a due status step once and marks it in progress, no later tick hands out another while it runs,
`run_step` ends it, and a step that panics still ends (guard freed too); a watched job gets log steps,
an unwatched one none. The shell (`app.rs`) is source-pinned: steps run only through `run_step`, a
step whose thread cannot start is ended, the loop thread never runs a step. The commands:
`watch_job_log`'s body maps onto `LiveLog`; `guarded_blocking_held` lends the job's own guard for the
whole work and refuses a busy job; `retry_remote_fetch` is pinned to go through it; the `StatusStep`
wire shape; `delete_job_guarded` refuses a busy job and drops the job's poller state. The remote
record (o19.9): the mapping of every `StatusStep`; a failed check keeps the label; `Indeterminate`
keeps `Running` and, after a decided verdict, leaves the row's text; a failed fetch after `Running` reads
`Fetching`, and a later failed check keeps it; busy keeps and each terminal step removes; the
record and its event exist when `status_step` returns, and a terminal row's next step removes it for
good; the sweep removes with a `null` event and keeps a job in a step; a fetch retry whose check fails
no longer reads stopped; one event per change with strictly increasing seqs, none for a repeat;
`note_retry_after` writes the contact on every outcome; a failed check flagged by the step's own
contact (an earlier timeout, then a broken reply → answered), every check-error site's flag, and the
bounds-only refresh (bounds re-read, the rest kept, nothing created); the delivery steps' mapping, a step's
contact and the cancel bound (`next_with`), a retry's outcome keeping the record (`after_retry`).
Source pins: `spawn_step` never touches the record; the retry writes its contact inside its guarded
closure after the backend call; `clear_strikes` and `PollerMemory::retain` never reach the
record map and `sweep` filters it only after M is released. `live_log.rs` and `plan.rs` carry
their unit tests. End to end against the real scripts: [remote-jobs.md](remote-jobs.md). Negative
controls: [log.md](../log.md) (5.3 B2 Part A and B3 Part A, 2026-10-06).

### Remote cancel: record, deliver, undo (ADR-024 o22.3–o22.4)

Three `AppHandle`-free cores: `cancel_job` runs the cancel core (in `spawn_blocking`, with the app's
poller), `undo_cancel` the undo core, and the poller's status step runs the delivery while a cancel is
pending (above). The pending cancel lives in two columns, `cancel_requested_at` and `cancel_sent_at`
(schema v21, [remote-jobs.md](remote-jobs.md#a-remote-job-in-the-database-schemas-v20v22)): `Job`
carries both for the view (o22.14.5), and the cores read them under the lock of the read that acts
(`commands::jobs::pending_cancel_conn`). **Every write of either column emits `job:status`** for the
job once that write's lock is released (o22.14.5): the record write and Undo here, the mark, the
ended-first and the delivered writes (both branches) in `poller::cancel`, and the terminal and
`cancelling` writes that already emitted — so the list and the detail show a pending cancel, its
marked send and its end without waiting for a status change. The cores take the poller's `sink`, so
each emit is tested without an `AppHandle`.

**Cancel** — `commands::jobs::cancel_job_core(&Poller, id, dispatch) -> CancelResult`:
1. one locked pre-read; a remote job in `queued`/`running`/`cancelling` (`ssh_backend::is_remote_live`,
   the predicate behind `refuse_if_remote_live` too) goes to the record path;
2. **record**: one atomic `UPDATE … SET cancel_requested_at = now WHERE id = ? AND remote_host IS NOT
   NULL AND status IN ('queued','running') AND cancel_requested_at IS NULL` (no guard;
   `record_intent`). 0 rows → the same lock re-reads: a remote `cancelling` job → nothing recorded,
   the sweep bound restarts (`PollerMemory::restart_sweeps`, which zeroes
   `JobMemory.sweeps_without_progress`, counted by the sweeps above, and keeps the baseline) →
   `AlreadyOnServer` — the cancel is already on the server, the click (Retry cancel) is the manual
   sweep retry, the next status step sweeps, and a `cancelling` row never holds a request, so it
   never offers Undo (ADR-024 o22.12.1, o22.14.2); still remote-live with a request → already pending
   (this click is Retry cancel); otherwise `MovedOn { status }`. A write emits `job:status`;
3. the cancel-failure count restarts, the record's bounds are refreshed (`refresh_bounds`, o22.14.3;
   also after `AlreadyOnServer`'s sweep restart), then `try_acquire` — **free**: deliver now holding the guard
   (`Poller::deliver_and_record`) → `Delivered { already_pending, step }`; **busy**: `Pending {
   already_pending }`, never `Conflict`; the poller delivers at the job's next status step;
4. any other job → `cancel_guarded_or_record`, o21's guarded path: claim (busy → `Conflict`), read again,
   dispatch with the guard held → `Dispatched`. If that read finds a remote-live row (a remote submit
   persisted the draft between the two reads, o22.3 L3), it goes **once** to the record path with the
   guard it holds, never dispatching a stale local cancel.

**Undo** — `revoke_cancel_core(db, memory, remote, sink, id) -> UndoResult`: one atomic `UPDATE … SET
cancel_requested_at = NULL WHERE id = ? AND cancel_requested_at IS NOT NULL AND cancel_sent_at IS NULL
AND status IN ('queued','running')`, **no guard**; on 0 rows the same lock says why: `SendMarked` ("the
cancel may already be on the server": the send is marked, or — the status belt of o22.12.1 — the job
is `cancelling`, which never holds a request because every write of `cancelling` clears both columns)
or `NothingPending`. `Undone` restarts the re-send count (o22.14.3), then — the database lock released
— emits `job:status` and refreshes the record's bounds (R before M).

**Delivery** — `Poller::deliver_cancel(&guard) -> StatusStep` (`poller/cancel.rs`; the status step
enters at step 2 through `deliver_pending` with its own read), always holding the guard, the database
lock never across a call:
1. re-read under the lock (`live_remote`, the status step's read): not remote-live → `NotLive` (live
   state and memory dropped); nothing pending (an Undo won) → `RowChanged`;
2. ready the server (`ready_server`: prepare → install if needed → prepare); a refused or not-installed
   answer is `CancelNotSent(why)`, a transport failure `CheckFailed(why)` — told apart by the call's
   contact, never one reported as the other;
3. a `queued` row: the label call; "not on the server" / "submit interrupted" → `mkjob_call` (its
   refusal is `CancelNotSent` too), then step 5 directly;
4. one `collect_and_classify` before any cancel: rows 5/6 (a fetching outcome without `.cancelled`,
   `ended_before_cancel`) clear **both** columns and set `JobMemory.ended_before_cancel` (the note of the
   job's next `finalise`) → `EndedBeforeCancel(outcome)`, nothing sent. A
   snapshot that already holds `.cancelled` — row 2, row 3, row 4, row 1 with `cancelled`
   (`cancelled_on_server`; an earlier send whose reply was lost) — means the cancel **is delivered**:
   both columns cleared as after rc 0 (row 3 also → `cancelling` and the sweep baseline) →
   `CancelDelivered(outcome)`, nothing re-sent (ADR-024 o22.11.4; row 3's re-sweep is the poller's
   sweep). Every other verdict goes on
   (`Indeterminate`, row 1 without `.cancelled`);

   **The bound** (o22.11.3): every **answered** failure of a delivery counts — a ready refusal or
   not-installed script, an `mkjob` refusal, `cancel.sh` rc ≠ 0, a not-installed trampoline, a broken
   reply; a transport failure never does. With `MAX_CANCEL_FAILURES` in a row the delivery is
   **stopped**: it still runs steps 1–4 (so an ended job and a cancel already on the server are still
   seen) but writes nothing on the server: its ready is **prepare-only** (`ssh_backend::check_ready`,
   no install), no `mkjob`, no send (o22.12.3). It returns `CancelStopped { seen, unready }`: `seen` is
   what it saw — `Seen::Outcome` from the pre-classify or `Seen::Label` on the not-on-server path — or
   `None` with the prepare's reason in `unready` when the prepare was **answered** with a failure
   (o22.12.2); a prepare that got no answer is `CheckFailed`, as everywhere else. A successful ready
   does not reset the bound; a Retry cancel click restarts it;
5. **mark, then send**: one locked write sets `cancel_sent_at` only while `cancel_requested_at` is set
   (0 rows → `RowChanged`, nothing sent) and completes **before** `cancel_call` is spawned; its
   `job:status` follows the lock, before the send (the view drops Undo). rc 0 →
   delivered: one more collect + `classify`, and one locked write clears both columns (a row 3
   `Cancelling` also becomes status `cancelling` with its text and sets the sweep baseline;
   `job:status` emitted either way; 0 rows → `RowChanged`) →
   `CancelDelivered(outcome)`; a transport failure → `CheckFailed`, both columns kept; anything the
   server answered that is not rc 0 (rc 2/3, a refused or not-installed script, a broken reply) →
   `CancelNotSent(why)`, both columns kept, one failure counted. A post-send collect that fails is
   `CheckFailed` with the columns kept (re-sent next step, idempotently).

**Delivery never downloads and writes no terminal status** (o22.13.2): `EndedBeforeCancel` and
`CancelDelivered(_)` are the step's result — for the click and for the poller alike — and, both columns
being NULL, the **next ordinary status step** re-collects, re-classifies and finishes: rows 5/6's
fetch (with the ended-first note), row 4's or row 1's evidence fetch, row 2's fetch, or row 3's sweep,
keyed on the snapshot (o22.11.2). The cost is at most one status period.

**Tests** (`poller/cancel/tests.rs`, over a fake server that checks the database lock is free on every
call and records the pending cancel each `cancel.sh` call found): the happy delivery (ready → label →
classify → mark → send → classify; `cancel.sh` saw the mark; both columns cleared; the record shows the
verdict and an `Ok` contact); an Undo before the mark wins and nothing is sent; an Undo while `cancel.sh`
runs and after a lost reply is refused, the columns kept; a lost reply re-sent and delivered; rc 3 not
delivered; three failed sends stop the re-sends, a click restarts them; a fresh server readied before
the send; a refused prepare reported as itself and a transport failure as a failed check; a row 6 ended
first; `Indeterminate` still sending; a marked-but-unsent cancel on a job that completed ends first and
the next ordinary step finalises it `completed`; a late cancel (row 2) and a row 4 already on the
server delivered without a re-send; a stopped delivery that still classifies (row 4 → delivered,
nothing → `CancelStopped` seeing `ReEnqueue`, no send); a stopped delivery that sees `Lost` keeps
`Lost` in the record; a stopped delivery against a not-installed server makes no `Install` call, and
one whose prepare gets no answer is a failed check;
an `mkjob` refusal counted, no 4th `mkjob` after three (the record shows the label); a delivered `Cancelling`
written `cancelling`; a job not on the server made then cancelled; no call without a pending cancel or a
live row. The cores: with the guard held a cancel is recorded and pending; with it free, delivered at
once holding the guard; a click on a `cancelling` job records nothing, makes no call and answers
`AlreadyOnServer` and restarts a sweep count seeded non-zero (`PollerMemory::set_sweeps_without_progress`,
test-only); Undo refuses a `cancelling` row built with a request; the record write never records a
draft or a local job; a persist between the
two reads goes once to the record path; a local job keeps o21's guarded path (a busy draft refused, a
terminal remote job dispatched with the guard held, an unknown id `NotFound`); Undo's three answers
with the guard held by another. The commands' seam (o22.14): a `job:status` emit for each column
write (record, Undo, mark, ended first, a delivered write that changes no status); the bounds-only
refresh after a Retry cancel that answers `Pending`, after `Undone` (which restarts the count) and
after a click on a `cancelling` job; no cancel path (`Pending`, `AlreadyOnServer`, `Delivered`) removes
a seeded record (o19's source pin, made behavioural); a broken reply after a timeout is a check error
the server answered; the `CancelResult` / `UndoResult` wire shapes. Also: both retries refused while a cancel is pending; a status step's
contact; a log poll that writes no contact; `write_cancelled` acting on its row count. The run order
(o22.13): a pending cancel delivered before the fetch bound (fetching flag and strikes at the maximum);
a cancel recorded after `retry_fetch`'s pre-check delivered with no rsync; the pending predicate pinned
in the one read that acts (source pin); a poller-delivered row 5 that downloads nothing and finalises
`completed` with the note at the next step, a row 6 with the note after its message, a results-parse
failure that keeps the note; row 3 on a `running` row written `cancelling` with a request recorded
mid-step cleared, and on a changed row `RowChanged`. `poller/sweep/tests.rs`: a sweep readying a
not-installed server, re-sending and classifying; three sweeps without progress stopping, a 4th that
only collects, a restart that sweeps again; a stopped step making no ready call and changing no count
(a shrink seen while stopped); no-answer steps counting nothing; answered `cancel.sh` and collect
failures counting; a permanently failing install stopping after three; an oscillating session stopping;
a shrinking session as progress; a `restart_sweeps` during a sweep not overwritten; a non-`Cancelling`
verdict that does not end the job (`Indeterminate`) still counted, no 4th sweep; a `cancelling` row at
the fetch bound `FetchStopped` with no call at all; a sweep that sees
row 4 ending the job in the same step (with and without `.started`); a changed row; the `Swept` wire
shape (its error `{ text, answered }`), and a joined sweep error taking the later call's flag.
`poller/evidence/tests.rs`: row 4 with `.started` downloaded, listed, then written, then drained
(the row still live at the LIST call); `.exit_code` 0 without normal termination still `cancelled`; row
1 with `.cancelled` after a click's delivery ending `failed` at the next ordinary step; a failed listing
a strike with nothing terminal; the last strike writing the terminal status (rows 4 and 1) and never
`FetchStopped`; the last strike on a changed row forgetting the job; every evidence terminal write
clearing a request recorded during the download. `plan.rs` carries the counting rule's unit tests
(baseline, progress, oscillation, restart). Negative controls: [log.md](../log.md) (5.4a Part A2a,
2026-10-17; Part A2b and Part B1, 2026-10-18).

**How the job runs there:** a static wrapper (`include_str!`, uploaded content-addressed as
`<root>/bin/wrapper-<sha>.sh` by the install call, with `cancel.sh` and `collect.sh` beside it) runs through a per-slot `tsp` queue. It
publishes `.started` with a no-clobber `ln -T` and `.exit_code` by temp file + `rename`; the cancel
script is `.cancelled` first, a verified `tsp -r`, TERM to the verified wrapper's group and a
cwd-filtered SID sweep (ADR-024 i, l); status is the pure classifier over a raw-fact snapshot. Per-job
arguments cross ssh only as a NUL list on stdin, never as ssh argv (measured injection-capable, ADR-024
l / P1).

## The shared artifact list (`src-tauri/src/artifacts.rs`, ADR-024 o item 6)

`ARTIFACT_PATTERNS` is the **one** list of a job's result artifacts, as leaf-name globs (`input.inp`,
`output.out`, `input.xyz`, `.exit_code`, `*.property.txt`, `*.hess`, `*_trj.xyz`, `*.NEB.log`,
`*.final.interp`, `*_converged.xyz`, `*.relaxscan*.dat`, `input.[0-9]*.xyz`, `*.finalensemble.xyz`, `input.solvator*.xyz`). `is_artifact(name)` matches
a name against it with rsync's wildcard meaning (`glob_match`: `*` and `?` stop at `/`, `[a-z]`
classes). Two consumers derive from it and nothing else:
- the curated group export, `export_group::curated_match` ([group-export.md](group-export.md));
- the remote download filter, `remote::sync::download_filter_args(policy)`: one `--include=` per
  pattern, then `stderr.log` and the markers (`.exit_code`, `.started`, `.enqueued`, `.cancelled`,
  `.submitting`), `--include=.tsp-out/` **and** `--include=.tsp-out/**`, `--include=*.gbw` only when
  `FetchPolicy.include_gbw`, and `--exclude=*` last.

Gates, run against the **real local rsync** (3.2.7) dir to dir: a fixture with example names of every
pattern plus negatives (`input.gbw`, `input.tmp`, `input.densities`, `.tmp/x`, `sub/deep.xyz`, an rsync
temp name …) must come down exactly — nothing missing, nothing extra — under both policies; dropping
**any one** filter rule, or `*.gbw` without the opt-in, turns it red (permanent negative-control
tests). Parity: for every leaf fixture name, `curated_match` equals "came down", minus the download-only
extras; a rule added only to the curated side turns it red. `download_selects(path, policy)` — the
Rust mirror of the filter, for the local side of the download post-condition — is checked against the
same rsync runs. A reader inventory test asserts every file a reader opens comes down, with no
allowed gap (the GOAT `input.finalensemble.xyz` included). The download argv is `rsync -a --checksum
<filter> -e '…'`, so a retried fetch re-sends a locally corrupted file whose size and mtime match.
`-a` keeps the server's mtimes, which the run times read from the laptop copy (ADR-024 o28):
`the_download_keeps_the_markers_server_mtimes` runs the real rsync with the production download's own
flags (everything `download_argv` puts before `-e`) and requires each marker's local mtime to equal
the fixture's server mtime, on a first download and over an existing copy (`--no-times` → red). The class syntax `[0-9]` in an
rsync filter is confirmed by these runs (not by the 5.3a probe, which used only `*`).

## Invariants (both backends)

- Completion = `.exit_code` present **and** `ORCA TERMINATED NORMALLY` in the output tail.
- Reconciliation on startup for any non-terminal job state.
- Concurrency 1 per backend by default.
