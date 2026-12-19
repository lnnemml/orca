# ADR-027: The MCP orchestration server — T3, Stage 1

**Status:** Accepted · 2026-11-19 (forks decided by Anton 2026-11-19; accepted by Anton the same day) · amended 2026-11-25 (ADR-024 o27: the shared `%maxcore` core `fitted_maxcore_for`, P < 300 → 300) · amended 2026-12-13 (B13 — the relay reconnects after an app restart; accepted by Anton 2026-12-13 after DESIGN review: round 1 FAIL applied, round 2 PASS WITH FINDINGS applied)
- DESIGN round 1: FAIL (4 HIGH + 12 MED + LOW). All findings applied.
- Four follow-up forks were decided by Anton the same day: the SMILES and molecule sources, the
  cancel scope, TightOpt, and data leaving the machine.
- DESIGN round 2: PASS WITH FINDINGS (3 MED + 8 LOW). All applied. Two of them were decided by
  Anton: the grant keeps a stored charge counter, and it does not limit the run type.
- DESIGN round 3: PASS WITH FINDINGS (1 MED + 4 LOW). All applied. Anton decided the MED: a job
  still in step B counts as in flight.

Opens tier **T3 orchestrate** of [ADR-014](adr-014-ai-integration-boundary.md) (2). It keeps every
invariant of ADR-014:
- **(1)** the AI never produces a number that lands in an input's coordinates;
- **(1a)** geometric constants are retrieved and never recalled. Its own text extends this to scan
  windows, step sizes and point counts;
- **(3)** methodology is a guard in code, not a prompt;
- **(4)** every compute-spending operation has a pollable path;
- **the charge/multiplicity amendment**: neither value is ever set silently by the AI.

ADR-014 is narrowed here, not edited. An amendment pointer is appended there, as was done for ADR-015.

## Context

### The goal

Anton's goal after Phase 5 is to do real research **together with an AI assistant driving the app**.
In his words (2026-11-19), the advantage is that the assistant does not sleep. It can watch the job
queue in real time, start the next jobs when results arrive, and help design the study from real
results.

He also framed it as an experiment. As far as he knows, nobody has done this. Stage 1 is the
baseline from which more autonomy will be tested later, with the agent's behaviour as the data.

### The worked example

Anton's plan for re-computing the sultone cyclization mechanism ("Перерозрахунок механізму циклізації
сультонів — план", 2026-09-30, a document outside the repo) shows what the assistant has to do. Its
stages are:

- **Stage 1 — minima.** A conformer search (GOAT) for eight species. Then Opt + Freq at
  ωB97X-3c + CPCM(DMF) for every conformer within 3 kcal/mol. The gate: no imaginary frequency in
  any minimum.
- **Stage 2 — transition states.** Relaxed scans with stated ranges (C···C 3.4 → 1.6 Å, C–OMe 1.45
  → 2.8 Å). Then NEB-TS where a scan has a maximum, OptTS with an exact Hessian, and IRC from every
  TS with both ends optimized.
- **Stages 3–5.** Competing pathways (E1cb, attack on S), K⁺ ion pairs in two solvents, and the
  Thorpe branch.
- **Stage 6.** Single points at ωB97M-V/ma-def2-TZVP + SMD on every stationary point, and a
  DLPNO-CCSD(T) benchmark.

The plan also lists the original thesis's errors. Two of them are method errors a guard can catch:
**"ωB97X-3c + def2-QZVP"** (a composite method with a foreign basis) and **ALPB used for DFT** (an
xTB solvation model).

**Most of the compute is chaining**: take a geometry from a finished job, write a new method header,
run the next job. Three kinds of decision bring in **a new geometric number**: a scan range, a
constraint value, and placing K⁺. ADR-014 (1a) forbids the model from recalling those. The split
between chaining and new numbers is the spine of this ADR. Bringing in **a new species** is a third
kind of decision, whose charge and spin someone has to confirm.

ADR-014 (2) gated T3 on Phase 4.5 because "there is nothing to orchestrate" while the Job is the
central object. Phase 4.5 is now core-complete (ROADMAP), and the example shows that chaining Jobs
already carries most of a real study. Orchestrating at the level of a reaction (si/re approaches,
scans, ΔΔE‡) is Stage 2 (decision 10).

### The code this rests on (anchors at `4f0062a`)

**The DB and the queues.**
- There is one DB connection, `DbState(pub Mutex<Connection>)` (`commands/settings.rs:14`).
- Transactions are deferred `unchecked_transaction`s, for example `ssh_backend.rs:419`. No
  `busy_timeout` is set.
- The local queue lives in SQLite and has one run slot (`JobRunner`, `local_backend.rs:64`).
- The remote poller is one thread (`poller/app.rs:116`).

**Job statuses and submission.**
- `models/job.rs:22–45` defines `Draft`, `Queued`, `Running`, `Cancelling`, `Completed`, `Parsed`,
  `Failed`, `Cancelled` and `Lost`.
- Only a `Draft` can be submitted, locally (`local_backend.rs:382–389`) and remotely
  (`ssh_backend.rs:420–425`).
- The remote `persist_submit` takes `&DbState` and **locks it itself** (`ssh_backend.rs:417–419`).
  So a caller cannot hold the lock across it.
- `submit_to_server` runs under a per-job in-flight guard (`remote_jobs.rs:120`, `:144`).
- A job becomes *pending* only on a slot refusal (`makes_pending`, `ssh_backend.rs:534`).
- A failed upload leaves the job `queued`, labelled "not on the server (retry or cancel)"
  (`ssh_backend.rs:276`). Recovery is a user Retry or a cancel (`poller/cancel.rs:14–15`).

**Pollable paths.**
- `get_job` (`commands/jobs.rs:746`; its core `get_job_conn` is `pub(crate)`).
- `read_job_results` (`results.rs:1341`, `pub`).
- `remote_job_state` (`remote_jobs.rs:249`).
- `xtb_optimize` and `crest_grow` are event-only (`xtb.rs:682`, `crest.rs:282`).

**Building inputs.**
- Rust has no input builder on any app path. The `* xyz` block is built in TypeScript.
- `orcastudio-core/src/emit.rs:58` `emit_coordinate_block` is a byte-identical twin of the TypeScript
  emitter. Only tests call it.
- The derived-input builders inherit charge and multiplicity through `sceneFromOrcaInput`
  (`src/scene/reopt.ts:59–62`). Rust has no counterpart.

**Checks that live only in TypeScript**, which a Rust-side caller would bypass:
- The constraint index must be in range. The human path **blocks both Create and Create & Run**
  (`NewJobScreen.tsx:1372–1376`).
- A scan needs `! Opt` (`scan.ts:367`); the human path blocks it at `NewJobScreen.tsx:1380`.
- The content must not be empty (`preflight.ts:25–30`).
- Electron parity is checked only for information (`parity.ts:48`).

**SMILES and molecules.**
- The sidecar's `/smiles-to-3d` **always returns multiplicity 1** (`sidecar/app/smiles.py:25`,
  `:60`).
- `molecules.multiplicity` defaults to 1 (`db.rs:216`).

**What reaches the UI.**
- `create_job` emits nothing. The Jobs screen reloads on `job:status` (`JobsScreen.tsx:192`).

**Network.**
- The Rust process has no inbound listener and is HTTP-client only (`ureq`).
- The webview calls the sidecar's routes; Rust does not.

**Several app instances can run at once.** The sidecar port is chosen dynamically "so multiple app
instances don't clash" (`sidecar.rs:5`).

**Geometry math** already exists in Rust: distance, angle and dihedral (`xtb::distance`,
`xtb::angle`, `xtb::dihedral`). The dihedral "matches ASE / `measure.ts`" (measured false in M2b: it
returns 360° − ASE; [mcp-transport-probe.md](mcp-transport-probe.md), "M2b facts").

### Facts about MCP clients

Each fact below is **sourced** from the vendor's documentation. Every quote was checked against the
live page on 2026-11-19. When written, nothing here had been run; M0 has since measured them
([mcp-transport-probe.md](mcp-transport-probe.md), and the M0 amendment at the end).

- **SSE is deprecated** — [code.claude.com/docs/en/mcp](https://code.claude.com/docs/en/mcp): *"The
  SSE (Server-Sent Events) transport is deprecated. Use HTTP servers instead, where available."*
- **The tool-call limit is hard** — same page: *"The per-server `timeout` is a hard wall-clock limit
  per tool call, and progress notifications from the server don't extend it."*
- **The default limit is about 28 hours** — same page: *"…or to its default of about 28 hours when
  that variable is unset."*
- **Large results go to a file** — same page: *"Claude Code saves a successful result with no image
  content to a file once it's longer than 50,000 characters, whatever its token count."* The page
  qualifies this: it applies to tools that do not declare `anthropic/maxResultSizeChars`, and to
  foreground calls.
- **Per-server permission rules** — [code.claude.com/docs/en/permissions](https://code.claude.com/docs/en/permissions):
  *"To match every tool from an MCP server, write `mcp__<server>__*`."*
- **Tool annotations are hints only** — [MCP spec 2025-06-18, schema](https://modelcontextprotocol.io/specification/2025-06-18/schema):
  *"Clients should never make tool use decisions based on ToolAnnotations received from untrusted
  servers."*
- **Remote connectors must be public** — [support.claude.com 11175166](https://support.claude.com/en/articles/11175166-get-started-with-custom-connectors-using-remote-mcp):
  *"This means your MCP server must be reachable over the public internet from Anthropic's IP
  ranges."* So a localhost HTTP server is not a connector for the desktop app.
- **Local HTTP servers must check `Origin`** — [MCP spec, transports](https://modelcontextprotocol.io/specification/2025-06-18/basic/transports):
  *"Servers **MUST** validate the `Origin` header on all incoming connections to prevent DNS
  rebinding attacks"*.

**Not established, and left to M0 or later:**
- that Claude Code talks to a stdio server the way this ADR assumes (M0 measures it);
- whether the `rmcp` crate can serve over a Unix socket (Open question a);
- how auto mode treats MCP calls (Open question d);
- whether the Claude desktop app works with the relay. The desktop app is out of Stage-1 scope.

## Decision

### (1) One server, inside the app process, off by default

The MCP server runs **inside the OrcaStudio process**. It shares `DbState`, `JobRunner` and the
poller with the UI, so inside one process there is no second writer. Several app instances can share
the DB file, and that is an existing condition (`sidecar.rs:5`). Across instances, ordering rests on
SQLite's file lock. So every transaction this ADR adds that reads and then writes a grant starts
`BEGIN IMMEDIATE`. A `SQLITE_BUSY` from another instance becomes a tool error the model may retry.
The server itself never retries.

The server is **off by default**. Settings → MCP turns it on, and the setting persists. While it is
off, no socket exists.

The handlers run on the server's threads, never on the GTK main thread, which keeps the
`tauri-core.md` threading rule. A handler holds the DB lock for one query or transaction at most.
It never holds it across ssh or a wait. At most **4 connections** are served at once. Each
connection has at most 4 requests in flight (M0 amendment, item 5, which replaces the earlier
"one at a time").

### (2) Transport: a stdio relay into a Unix socket that only Anton's user can open

**Not HTTP.** An HTTP port can be reached by every local process and every browser tab, so the spec's
`Origin` check and a bearer token would become the whole boundary. And the desktop app cannot use a
localhost HTTP server as a connector (sourced, above).

**The socket.**
- **Location.** The app holds an exclusive `flock` on `orcastudio/mcp.lock` in `$XDG_RUNTIME_DIR`.
  It is released **only at process exit** (qualified by the M0 amendment, item 4: the exit of the
  last process holding the fd), never when MCP is switched off. That way no other instance
  can take the lock and reconcile while a step B here is still running. Only the instance holding the lock may unlink a stale `mcp.sock` and bind.
  An instance that cannot take the lock does not serve, and its Settings → MCP says so. This rule
  replaces a check-then-act on the socket file, which two instances starting together could race.
- **Permissions.** The directory is created `0700` and the socket `0600`.
- **Peer check.** On every accept, the app reads `SO_PEERCRED` and drops a peer whose uid differs
  from its own. That check is defence in depth.
- **What still needed measuring** (now measured: M0 amendment, item 2). Whether Linux enforces the
  socket file's mode on `connect`, and the `XDG_RUNTIME_DIR` facts. M0 measures both, with a negative control:
  `chmod 000` must give `EACCES` (Open question c).
- **Fallback.** If `XDG_RUNTIME_DIR` is unset, the app uses the app data dir with the same modes. If
  that path would exceed the `sun_path` limit, MCP refuses to start and says why.
- **Exit.** A clean exit first closes the task tracker (the gate: M2 amendment, item 4) and waits for every `create_job` task (M0
  amendment, item 6; each is bounded by its transactions and its own ssh timeouts). Only then does it
  unlink the socket and release the lock. So no other instance can reconcile a job this process is still submitting.

**The relay.** The MCP client launches **`orcastudio --mcp`** (the binary's real name; M2 amendment, item 3), the same binary, which in this mode
never opens a window. It is a **dumb byte relay**: stdin → socket, socket → stdout. It holds no
logic, so no guard lives in it. If it cannot connect, it writes one line to stderr ("OrcaStudio is
not running, or its MCP server is off") and exits non-zero.
*B13 note (2026-12-13):* the relay is now framing-aware and keeps the client's session across a lost
socket — it reconnects for up to 60 s, never re-sends a byte it wrote and still holds no guard; the
start-up connect still fails fast (exit 2). See the B13 amendment.

**Lifecycle.**

| event | effect |
|---|---|
| the client session ends | the relay sees stdin EOF and closes the socket. The server sets that connection's `closed` flag. A waiting or reading handler sees the flag on its next tick and ends; handlers are not cancelled (M0 amendment, items 6 and 10) |
| the app exits, or MCP is turned off | the listener and every connection close: the server sets each connection's `closed` flag and cancels its service (M0 amendment, item 10). Switching off keeps the `flock`. A `create_job` already past its charge step finishes its order of operations (decision 5): its task runs on, the tracker refuses new ones (the gate: M2 amendment, item 4), and a clean exit waits for them before releasing the lock ("Exit" above). The relay sees socket EOF, exits, and the client shows the server as disconnected. *B13 note:* the relay now reconnects and keeps the session; it answers what was in flight "outcome unknown" and exits 1 only after 60 s without a working connection (B13 amendment, items 3–6) |
| the app restarts | the dependable recovery is a new client session (measured, M0 amendment, item 3). *B13 note:* the relay reconnects by itself; a new client session is the fallback when the tools stay unavailable (B13 amendment, item 8). Jobs, grants and the audit log live in SQLite and survive. Only the per-connection read counters are lost (and, by the M4 amendment, item 2, the read total since app start) |

### (3) Three dispositions, chosen by a pure Rust classifier

Every `create_job` call ends in exactly one of three outcomes:

| disposition | what happens | who spends compute |
|---|---|---|
| **REFUSED** | nothing is created; the tool returns the reasons | nobody |
| **PROPOSED** | a `Draft` job with `origin = 'mcp'` and its reasons; Jobs shows it with a "Claude proposes" badge and the reasons | Anton, by pressing Run (the existing draft path; qualified by the M4c amendment: it runs on the target Claude asked for) |
| **SUBMITTED** | the job is created and submitted to the requested target under the active grant | the grant |

The disposition comes from **`classify_mcp_job`**, a pure function. Its inputs are:
- the parsed header;
- the resolved source;
- the target;
- the memory verdict, computed before step A (decision 4);
- the active grant and its counters;
- the number of open proposals.

**The header grammar is closed.** Every line is one of: a `!` line, a `%` block through its `end`,
a `#` comment, or blank. Nothing else is accepted.

*(W3-D, 2026-12-17: `%docker` gains two list sub-blocks, `GRIDCENTERATOMS` and `BIAS`, and the grammar stays
closed — see "Amendment (2026-12-17) — W3-D" below, items 2 and 3.)*

**REFUSED rows.** These mirror or exceed what the human path refuses (ADR-014's amendment: the AI
path refuses where the human path warns):

- **R1** — a line outside the grammar. This includes `$new_job` and any second job.
- **R2** — coordinates in the text: any `*` geometry block (`* xyz`, `* int`, `* gzmt`,
  `* xyzfile`), or a `%coords` block. W3-D adds a `%docker GRIDCENTER` position
  (amendment item 4, F-b).
- **R3** — `%pal`, `%maxcore` or a `! PAL<n>` token. Compute shape belongs to the app (ADR-025;
  ADR-024 o26). ADR-025 records as unmeasured which of `! PALn` and `%pal` ORCA honours.
- **R4** — the source does not resolve, is not terminal-successful, or is an optimization with
  `converged == Some(false)` (`results.rs:252`). The IRC reasons (`IrcEndNotConverged`, `IrcEndAbsent`,
  `IrcNeedsFrame`, `IrcUnitCheck`, `IrcVerdictMissing`, `NotAnIrcJob`) are
  [ADR-029](adr-029-geometry-by-operations.md) §2 (landed with G1).
- **R5** — the source's charge and multiplicity are parity-impossible.
- **R6** — a constraint atom index is out of range for the source. This mirrors
  `NewJobScreen.tsx:1394–1400`, where a draft "would be an un-runnable landmine". W3-D widens it to every atom
  index list: `%docker GRIDCENTERATOMS` and the `j` of `BIAS` (amendment item 3).
- **R7** — a `%geom Scan` without an Opt-family token. This mirrors `scan.ts:367` and
  `NewJobScreen.tsx:1402–1406`.
- **R8** — 50 open MCP proposals already exist, so Jobs cannot fill with unrun drafts.
- **R9** — a NEB-family token (`NEB`, `NEB-TS`, `NEB-CI`). A NEB needs two endpoints, and
  `create_job` takes one geometry source. Anton runs a NEB from the app's builder (N2). This is a
  limit of the tool's shape, not a claim about ORCA.

**PROPOSED rows.** Every row that matches is listed, so Anton sees all the reasons at once:

- **P1** — the source is `smiles:` or `molecule:`. **A new species enters the study by Anton's
  click** (decided by Anton). The draft shows the charge and multiplicity with their source. For a
  SMILES source it adds that the sidecar always gives multiplicity 1. Anton reads them and either
  runs the draft or leaves it. No draft-edit path exists: a job's input is fixed at creation
  (`NewJobScreen.tsx:1397`). A different charge or spin means Anton builds that job himself in New
  Job. Every later job chained from a job Anton ran inherits its charge and multiplicity.
- **P2** — a block outside the allowlist, or a key outside its block's allowlist (decision 6). That
  covers every model-chosen geometric number, such as a `Scan` or a constraint value, and every file
  path.
- **P3** — a Freq-type job (`Freq` or `NumFreq` without an Opt-family token) whose source is not a
  converged optimization **at the same method signature**. That covers scan frames, NEB images,
  SMILES and molecules (decided by Anton: same level, no TightOpt requirement in Stage 1). It also
  covers an optimization run with `%geom` constraints or a scan, because a constrained optimization
  is not a stationary point (decided by Anton 2026-11-19, M1b). It also covers a `%geom` holding any
  key other than `Calc_Hess`, `Recalc_Hess` or `MaxIter`: the resolver cannot tell such a source is
  a stationary point, so it fails closed.
- **P4** — the memory preflight (`commands/memory.rs:76` `memory_estimate_with`) warns for the
  target after the app's own `%maxcore`, **or** the target's memory facts are unknown. In that case
  a single reason names the remedy for either target: re-run the connection test for a server, or
  check that this machine's `/proc/meminfo` and data directory can be read (M1b; exact text in
  `modules/mcp-server.md`).
- **P5** — the grant does not cover the job:
  - there is no active grant, or it has expired or been revoked;
  - the target is not in the grant;
  - the method signature is not one of the grant's levels;
  - the grant's `max_jobs` is used up;
  - its `max_in_flight` is reached.

**SUBMITTED** — no row matched.

**The model cannot change a disposition.** No tool argument says "submit anyway", and no tool
creates, extends or reads around a grant.

### (4) Geometry, charge and multiplicity come by reference; the app assembles the input

**What `create_job` takes:**
- a **header**: the grammar above;
- a **geometry source**;
- a **target**: Local or a server profile id;
- an optional group and title.

It has **no parameter for coordinates, charge or multiplicity**. ADR-014's provenance rule is the
tool's shape.

**Geometry sources:**
- `job:<id>` — that job's `final_geometry`;
- `job:<id>/scan:<k>` — scan frame k: `read_scan_geometries`, or for a 2D relaxed surface (a three-column
  `.dat`), `read_scan_surface` point `k+1` (ADR-031 amendment 1, F2; a 1D scan with no stored profile stays
  refused);
- `job:<id>/neb:<k|ts>` — a NEB image or the TS (`read_neb_geometries`);
- `job:<id>/goat:<k>` — GOAT ensemble member k (`read_job_ensemble`);
- `job:<id>/irc:F|B|TS` — an IRC end or the IRC job's TS; a bare `job:<IRC id>` is refused
  ([ADR-029](adr-029-geometry-by-operations.md) §2, landed with G1);
- `molecule:<id>` — always P1;
- `smiles:<s>` — the sidecar's `/smiles-to-3d`, which Rust calls with `ureq` (always P1).

**Charge and multiplicity:**
- **From a job.** Taken from the source job's own `* xyz` line, by a **Rust port of
  `sceneFromOrcaInput`'s locator**. A shared-fixture parity test pins it to the TypeScript one.
- **From a molecule.** Its stored columns.
- **From SMILES.** The sidecar's charge, and multiplicity 1.
- **How it is recorded.** The response names the source, and the input carries an
  `# charge/mult from <source>` comment.

**`%maxcore` is set by the app, never silently:**
- **Local.** `local_fitted_maxcore_with`.
- **A server with known memory facts.** P from the 5.5 preflight.
- **A server with unknown memory.** 2000, the builder's server default (unit 5.5 Part B), and the job
  goes to P4.
- *(ADR-024 o27, 2026-11-25: the rule is one Rust core, `fitted_maxcore_for`, shared with the fan-outs;
  a server whose P is below 300 now gets 300, not 2000.)*

The response reports it as "set by the app", and the stored input shows it.

`%maxcore` and the memory verdict for P4 are computed **before step A**, outside any lock. The reason
is that `memory_estimate_with` and `local_fitted_maxcore_with` lock `DbState` themselves
(`commands/memory.rs:85`, `:121`). The classifier receives the verdict. M1b owns this.

**How the input is assembled:**
1. The model's header.
2. The app's `%maxcore`.
3. The coordinate block from `emit_coordinate_block`.

**The post-condition (rule #9).** The assembled input is re-parsed and must give back the source's
atom count, element order, coordinates, charge and multiplicity. A mismatch is a REFUSED internal
error.

Atom indices are **0-based**, as in ORCA's `%geom` (`wiki/orca/constraints.md`). The tool
descriptions say so.

### (5) The grant, and the order in which a SUBMITTED job is charged and submitted

**What a grant is.** A grant is a row Anton creates in Settings → MCP (until M4 builds it, by hand through the same
Rust command: M3 amendment, item 2). Its fields are:
- **Targets.**
- **Levels** — method signatures, decision 6. Anton adds one either with "this job's level" or by
  pasting a `!` line and a solvation block.
- **`max_jobs`** and **`max_in_flight`.**
- **`expires_at`** — on the laptop's clock. No server time is involved, so ADR-024 (j) does not
  apply.
- **`created_at`** and **`revoked_at`.**

**One grant at a time.** At most one grant is unrevoked. An **expression** partial unique index
enforces this: `CREATE UNIQUE INDEX … ON mcp_grants((revoked_at IS NULL)) WHERE revoked_at IS NULL`.
The column form `ON mcp_grants(revoked_at) WHERE …` would enforce nothing, because NULLs are distinct
in a UNIQUE index (measured with SQLite 3.45.1 in DESIGN round 3). Creating a new grant revokes the
previous one in the same `BEGIN IMMEDIATE` transaction. The *active* grant is the unrevoked one whose `expires_at` is
in the future. The grant create and revoke commands are Rust, owned by M1b.

**How the counters are defined (decided by Anton).**
- **`max_jobs`** is checked against a stored counter, `mcp_grants.charged_jobs`.
  - Step A increments it.
  - Only a step-C refund decrements it.
  - Deleting jobs never re-opens the budget.
- **`max_in_flight`** counts **every** job that is not terminal and has a non-null `grant_id`, under
  any grant (decided by Anton). That includes a `Draft` in step B, so concurrent connections cannot
  overshoot the cap. A refunded draft has `grant_id = NULL` and does not count. In-flight work is
  load on the machines, so a new grant does not get around jobs still running under an old one.
- **Run type is not limited** (decided by Anton). A DFT GOAT costs one job, the same as an SP. The
  core-hour budget remains the follow-up.

**Order of operations for a SUBMITTED job.**
- **Step A** — a `BEGIN IMMEDIATE` transaction under the mutex. It classifies the job, checks the
  grant and its counters, and inserts the job as `Draft` with `origin = 'mcp'`, `grant_id = g` and
  `mcp_state = 'submitting'`. Then it commits, releases the lock and emits `job:status`.
- **Step B** — no lock is held. Step B calls the existing path: local `submit`, or remote
  `submit_to_server` under its in-flight guard. `persist_submit` takes the lock itself.
  - **The window.** While `mcp_state = 'submitting'`, the `submit_job` **command** refuses the job,
    and the UI shows "Claude is submitting" instead of Run. So Anton cannot submit it during the
    window. This is a guard in the command, not in the backends.
- **Step C** — a transaction that **re-reads the row** and always clears `mcp_state`. What else it
  does depends on the **row's state**, not on step B's outcome type:

  | row state at step C | step C |
  |---|---|
  | still `Draft` with `grant_id = g` | **refund**: set `grant_id = NULL` and decrement `charged_jobs`. Add the reason "submit refused: <message>". The job becomes a normal PROPOSED draft |
  | left `Draft` (queued, pending, running, or any later state) | no refund. This covers every outcome after the claim: success, pending (a slot refusal, the o23 path), "not on the server", `FailedAfterClaim` ("submit interrupted", which can only be cancelled), `Unknown`, and the `KillUserProcesses` refusal. The job stays charged. Recovery for the stuck cases is Anton's Retry, or a cancel by Anton or Claude. The panel and the audit log show it |
  | the row is gone | nothing to do. The counter keeps the charge |

  (Qualified in M3a, decided by Anton: step C's transaction is retried a bounded number of times; if
  every attempt fails, the job stays `submitting` and the reconciliation recovers it, as after a crash —
  at the next lock acquisition, which in practice is the next app start; until then the job counts
  toward `max_in_flight` and the `submit_job` command refuses it.)

- **The remote step B takes time.** It makes several ssh calls and an rsync, each bounded by its
  own timeout.
- **A crash between A and C.** A reconciliation turns every `Draft` with `mcp_state = 'submitting'`
  into PROPOSED: refunded, with the reason "interrupted before submit". Every non-`Draft` row with
  that flag only has the flag cleared.
  - **Only the lock holder runs it.** It runs only in the instance that holds the `mcp.lock` `flock`,
    right after it takes the lock and before it serves. An instance without the lock never touches
    `mcp_state`, so it cannot refund a job that the serving instance is still submitting.
  - **Retaking the lock.** An instance with MCP enabled that does not hold the lock retries it every
    30 s. Taking it starts the reconciliation and then serving. (Replaced by the M2 amendment, item 2: one
    30 s tick per instance, which also starts a switched-off holder.)
  - **Bounds.** The reconciliation runs once per acquisition and never retries a submit. (An
    acquisition counts as done only when its reconciliation commits; a failed one is retried on the
    next tick: M2 amendment, items 2 and 6.)

**Revoke.** A revoke is a `BEGIN IMMEDIATE` transaction. Whichever of a step A and a revoke commits
first wins: a job charged before the revoke proceeds, and none is charged after it. Revoking does
not cancel running jobs.

**When Anton runs a PROPOSED job** (on its stored target: M4c amendment, item 3; Anton may change that target first: M4d amendment). It is not charged to any grant, and it keeps `origin = 'mcp'`.
Claude may cancel it (decided by Anton). The panel's "Cancel Claude's jobs" acts on every
`origin = 'mcp'` job in `queued`, `running` or `cancelling`, through `cancel_job_core` per job. A
`Draft` cannot be cancelled (`local_backend.rs:563–566`).

**Core-hours are deferred.** A core-hour budget needs a remote wall time from the server alone,
because ADR-024 (j) forbids comparing the laptop and server clocks. Stage 1 bounds compute by count
and concurrency instead. The core-hour budget is a named follow-up.

### (6) Method signature and block allowlists — conservative by default

Anything these rules do not recognize goes to Anton as **PROPOSED**. It is never silently admitted.
That is what makes them safe with a mediocre model, and it means they claim no new ORCA fact
(rule #10): every admitted key cites a run record, and an unknown key routes to a human.

**Method signature.**
- **How it is built.** It is the case-folded, sorted set of `!` tokens, minus a closed list of
  non-method tokens. The normalized text of an admitted `%cpcm` block is added.
- **The non-method list** is a Rust copy of `NON_METHOD` (`src/reactions/compare.ts:626`): run
  types, the `*Opt` presets, the SCF thresholds and print control. A parity test pins the two lists
  equal.
- **What it catches.** "ωB97X-3c def2-QZVP" cannot match a "ωB97X-3c" level, which was exactly the
  thesis's error.
- **No divergence risk.** This function is not the ΔΔ table's `methodSignature`. A divergence
  between them can only send a job to Anton; it cannot weaken this guard.

**Key allowlist per block.** A key is admitted only with a run record. Any other key, any value that
is a file path, and any block not listed here → P2.

| block | admitted keys | record |
|---|---|---|
| `%geom` | `Calc_Hess` | `orca/optts.md` (the DA OptTS run) |
| `%geom` | `MaxIter` | `orca/gotchas.md` (honoured from 6.1.1) |
| `%geom` | `Constraints` with **Cartesian** `{C n C}` entries only | `orca/constraints.md:108–111` |
| `%cpcm` | `smd`, `SMDsolvent` | `orca/solvation.md` (form 2) |

**What stays out until a probe records it.** Bond, angle and dihedral constraints, with or without a
value, are not admitted: only explicit-value entries were run, and an explicit value is a geometric
number. Nor are `Recalc_Hess`, `TS_Mode`, and every key of `%scf`, `%irc`, `%freq`, `%goat` and
`%basis`. ADR-014 (1a) counts step sizes as geometric constants, and an unrecorded key could set the
spin state or a file.

`! IRC`, `! Freq`, `! OptTS` and `! XTB GOAT` with no block need no key, so they are unaffected. Each
probe that records a key widens this list by a one-line ADR amendment.

**What this enforces of ADR-014 (3) in Stage 1:**
- **R4** — chain only from a converged source;
- **R5** — parity;
- **R7** — a scan needs Opt;
- **P3** — a frequency calculation at the optimization's level.

**What stays debt.** ADR-014 (3) names three guards: `! XTB GOAT` before a pathway, the
ΔΔE‡-without-thermochemistry warning, and TightOpt before Freq. The first two guard tools that Stage
1 does not expose. Anton decided that **TightOpt is not required in Stage 1**: P3's same-level rule
stands in for it.

### (7) The Stage-1 tool surface

*(Qualified by the W1-M amendment, 2026-12-06: four new read tools — `compare_geometry`,
`get_mode`, `list_molecules`, `get_goat_ensemble` — and changed rows for `get_results`,
`read_output`, `get_grant`, `list_groups` and `create_job`.)*
*(Qualified by the B7 amendment, 2026-12-10: three new write tools — `move_jobs`, `rename_group`,
`move_group` — and changed rows for `create_group` (`parent_id` required), `list_groups` (path,
`project`, `path_contains`, page 50) and `create_job` (the stored group's path); a group's rename is
now exposed.)*
*(Qualified by ADR-032 §9, 2026-12-15: one new read tool, `get_profile` — the row below; 23 tools, 17
reads.)*

| tool | kind | reuses | notes |
|---|---|---|---|
| `list_jobs` | read | `list_jobs_conn` | filters: status, origin, group; paged (ADR-024 o28: + `run_s`) |
| `get_job` | read | `get_job_conn` | status, **header and atom count, never the coordinate block**, charge and multiplicity with their source, notices, error, `origin`, reasons, `grant_id`, `mcp_state` (and `requested_target`: M4c amendment, item 5, its meaning widened by the M4d amendment, item 5; `source_ref` and `source_note`: ADR-031 L5, amendment 2; ADR-024 o28: + `run_*` fields — `run_started_at_utc`, `run_ended_at_utc`, `run_clock`, `run_s`; ADR-024 o29: + `retry_of`, `retried_as`) |
| `get_results` | read | `results::read_job_results` | a bounded summary with units in the field names (rule #11): energy (Eh), `converged`, imaginary-mode count and values (cm⁻¹), thermochemistry, scan profile, NEB summary |
| `get_geometry` | read | the source readers of (4) | xyz with charge and multiplicity and their source. Refused above 600 atoms, with a pointer to `measure` |
| `measure` | read | `xtb::distance`/`angle`/`dihedral` | distance, angle or dihedral by 0-based indices on a source. A number for the model to **quote**, not compute. Cross-checked against ASE on fixtures |
| `read_output` | read | the `read_job_output` tail/search | bounded, never the whole `output.out` (rule #5) |
| `search_manual` | read | the manual FTS search | hits with section ids: a source for ADR-014 (1a) retrieval |
| `list_run_targets` | read | profiles, `is_run_target`, the poller's reachability | includes "outside expected window" |
| `memory_estimate` | read | `memory_estimate_with` | |
| `list_groups` | read | groups core | |
| `get_grant` | read | grant row + counters | read only |
| `create_job` | write | decisions 3–5 | returns the disposition, job id and reasons |
| `cancel_job` | write | `cancel_job_core` | **only `origin = 'mcp'` jobs** (any other → refused) |
| `create_group` | write | groups core | spends nothing |
| `wait_for_jobs` | read | DB re-read | decision 8 |
| `get_profile` | read | `profile::compute_profile` (ADR-032), `local_backend::read_tail` | caller-declared points (job ids, role, count, labels; no coordinates, no input text) → ΔG at 1 atm, the standard-state terms and the linear span; member rows under one lock hold, the bounded `output.out` head/tail after it; writes nothing, starts nothing; a refusal is a successful result (`refused` request/profile, `profile: null`, every refusal in `refusals[]` — identity in `point_indices`/`job_ids`, the reason alone in `problem` — cut only at an entry boundary with `refusals_truncated`), an answer over the cap a `TooLarge` tool error (ADR-032 Part B amendment) |

**Not exposed in Stage 1:**
- delete, rename and retry;
- server-profile writes and connection tests;
- `reparse_job` and `read_orbital_cube` (synchronous I/O);
- the queue pause;
- `xtb_optimize` and `crest_grow` (no pollable path);
- grants and settings.

**Result size.** Every result stays under the 50,000-character threshold by these caps: paging, the
600-atom cap, the bounded output reads, and no coordinates in `get_job`. One client "session" is not
a concept the server tracks. "Claude's jobs" means every `origin = 'mcp'` job, whichever client
session created it.

### (8) Following a long job: polling plus one bounded long-poll

No decision relies on server-to-client notifications, because the client's per-call limit is hard
(sourced). **`get_job` is the poll.**

**`wait_for_jobs(known: {job_id: status}, timeout_s)`:**
- **It returns at once** if any named job's current status differs from the status the caller
  passed. So a change between the model's last read and the wait is never lost.
- **Otherwise it waits.** It re-reads the DB every 2 s, holding no lock while it sleeps, until a
  status differs or `timeout_s` passes. `timeout_s` is capped at 600.
- **It checks the connection.** Each tick, it reads the connection's `closed` flag and ends if it is
  set (how the flag is set: M0 amendment, items 6 and 10).

The repeat is bounded by the cap, and because each call is one client action.

**The limits, stated plainly:**
- **The laptop must be on**, with the app and the client running.
- **uni is unreachable 22:00–08:00** (ADR-024). At night the assistant sees uni jobs as unreachable
  and cannot advance a uni chain. Local chains do advance.
- **Server-side dependency chains** are a Stage-2 candidate.

### (9) What Anton sees, and what leaves the machine

**What Anton sees:**
- **Jobs.** Each MCP job carries an **`origin = 'mcp'`** badge ("Claude"). A PROPOSED job also shows
  its reasons and Run. A job in step B shows "Claude is submitting". Step A emits `job:status`, so the
  list refreshes.
- **Settings → MCP:**
  - the switch, the socket path, and whether this instance serves;
  - whether a client is connected;
  - the active grant with its usage, plus Revoke and "Cancel Claude's jobs";
  - **the audit log** (qualified by the M3 amendment, item 1: and the per-connection read count, built
    in M4; carried out with a total since app start by the M4 amendment, item 2).
- **The audit log** is an `mcp_audit` table. It holds every state-changing call, every refusal and
  every proposal (qualified by the M3 amendment, item 3): time, tool, bounded argument text,
  disposition, reasons, `job_id` and `grant_id`. *(ADR-024 o29, 2026-12-12: the app also writes its
  own rows there — `tool` starting `app:`, never an MCP call, no grant, `disposition` NULL — for an
  automatic retry of a job lost to a server restart, `app:auto_retry`; experiment metrics filter
  `tool NOT LIKE 'app:%'`.)*
  Read calls are counted per connection in memory, and those counts are lost on restart (qualified by
  the M4 amendment, item 2: which calls count, and a total since app start). The log is
  also **the data of the experiment**: how the agent behaves at a given level of autonomy.

**What leaves the machine (accepted by Anton).** T3 sends unpublished research to the model's
provider: geometries, headers, energies, output excerpts. T1 excluded geometry by construction
(ADR-014, the T1 amendment). T3 cannot, because chaining needs it. The Settings → MCP switch states
this in one line, next to the toggle.

### (10) Stage 2 — named, not designed

These items are not designed here. Each needs its own ADR, written from Stage-1 experience:
- reaction building through MCP: si/re approaches, scans whose range is **derived** from a measured
  geometry (ADR-014 (1a)(b)), pathway comparison and ΔΔE‡. Their logic is TypeScript today, so a
  Rust port or a bridge is the first fork;
- a ΔΔE‡ / energetic-span tool with ADR-014 (3)'s guards;
- server-side dependency chains;
- the core-hour budget;
- pollable `xtb_optimize` and `crest_grow`;
- each block key that a probe records;
- **wider-autonomy experiments**, for example scan ranges taken from an Anton-authored protocol the
  app can verify. Anton decides those one at a time, from the audit log.

### Honest limits

- **The OS boundary is the uid**, provided the socket mode is enforced. M0 measured the owner bits;
  denial of a foreign uid stays Open (M0 amendment, items 2 and 8). Every
  process running as Anton's user can open the socket, including the development Claude Code
  sessions on this repository. Inside the uid, the separation is:
  - the server is off by default;
  - grants are explicit, bounded and expiring;
  - this repository's `.claude/settings.json` gets a `deny` rule on `mcp__orcastudio__*`. Anton adds
    it himself (unit M4; moved to before M5 by the M4 amendment, item 1), because agents may not edit
    that file.

  The deny rule matches names; it is a guardrail, not a boundary.
- **The client's own permission prompts are a second line, never the first.** The authority boundary
  is the classifier and the grant. Tool annotations are hints (sourced) and are not used.
- **PROPOSED drafts cost nothing but clutter Jobs.** R8 caps them at 50 (a step-C refund may exceed it:
  M3 amendment, item 1).

## Consequences

- **Schema v24.** It is the next free version: v23 at `d1551db`, and neither sibling worktree changes
  it. It adds:
  - `jobs.origin TEXT NOT NULL DEFAULT 'user' CHECK (origin IN ('user','mcp'))`;
  - `jobs.mcp_reasons` (JSON, nullable);
  - `jobs.grant_id` (nullable FK);
  - `jobs.mcp_state` (nullable, `'submitting'`);
  - `mcp_grants`, with `charged_jobs` and the **expression** partial unique index of decision 5;
  - `mcp_audit`.

  `tauri dev` must be stopped and the DB backed up before the migration (memory).
- **`submit_job`** gains the `mcp_state` refusal of decision 5. That is a command guard; the backends
  do not change. The reconciliation of decision 5 is added; it runs on each acquisition of the lock (M2 amendment, item 6).
- **`wiki/modules/tauri-core.md`** gets a new MCP section. Its pollable-path debt now names
  `crest_grow`.
- **A new module page, `wiki/modules/mcp-server.md`**, written in M1a.
- **[ADR-014](adr-014-ai-integration-boundary.md)** gets the amendment pointer. **`ROADMAP.md`**
  lists units M0–M5.
- **No change** (qualified by the M4c amendment: an MCP draft's Run goes to its stored target) to ADR-024's state machine, to the backends, or to the UI's own Create/Run paths,
  apart from the `mcp_state` display.

## Open questions

M0 closed (a) and (c), apart from a foreign uid, and part of (d). The remainder is listed under
"Open questions after M0" in the M0 amendment.

- **(a) The server library.** Does `rmcp` serve over an arbitrary `AsyncRead + AsyncWrite` stream?
  If not, Stage 1 implements the JSON-RPC 2.0 methods it needs (`initialize`, `tools/list`,
  `tools/call`). M0 settles this.
- **(c) The socket host facts.** On the laptop:
  - Does `XDG_RUNTIME_DIR` exist, and what are its mode and owner?
  - Does `connect` on a `0000` socket fail with `EACCES`?
  - Does `SO_PEERCRED` return the peer's uid?
  - Is the `flock` exclusive between two processes, and is it released when its holder is killed?

  M0 measures these.
- **(d) The client side.** M0 measures:
  - whether Claude Code reconnects after the app restarts;
  - how auto mode and its classifier treat MCP calls;
  - whether a `deny` rule on `mcp__orcastudio__*` blocks them.

(b), TightOpt before Freq, was decided by Anton: not in Stage 1.

## Decomposition — Stage 1 units

Each unit follows the CLAUDE.md loop: Part A pure and tested, then STOP, verifier CODE, Anton, then
Part B. Every listed control must turn the suite red.

- **M0 — probe** (prober).
  - **What it measures:**
    - a toy relay plus a socket server against the real Claude Code;
    - a tool call blocking 15 minutes;
    - the 50,000-character threshold;
    - the `deny` rule;
    - reconnect after a server restart;
    - `rmcp` over a Unix stream (a);
    - the socket host facts, including `chmod 000` → `EACCES` and the `flock` exclusivity and release
      on kill (c).
  - **Where it is recorded:** `wiki/architecture/mcp-transport-probe.md`.
- **M1a — the classifier and the input assembly** (implementer `opus`; pure, Part A).
  - **What it contains:**
    - the header grammar;
    - `classify_mcp_job` with R1–R9 and P1–P5;
    - the method signature and its `NON_METHOD` parity test;
    - the block key allowlist;
    - the Rust charge/multiplicity locator and its parity test against `sceneFromOrcaInput`;
    - the input assembly with its re-parse post-condition;
    - parity.
  - **Controls:**
    - one per row;
    - "ωB97X-3c def2-QZVP" against a "ωB97X-3c" level, which must be PROPOSED;
    - `! PAL16` → REFUSED;
    - `%irc` with any key → PROPOSED;
    - a valueless `{B 3 17 C}` → PROPOSED;
    - out-of-range index → REFUSED;
    - `smiles:` → PROPOSED;
    - Freq from a scan frame → PROPOSED;
    - `! NEB-TS` → REFUSED;
    - a dropped re-parse check lets a reordered block through.
  - **Wiki:** `modules/mcp-server.md`.
- **M1b — the resolver, the schema and the grant core** (implementer `opus`).
  - **What it contains:**
    - the source resolver over the DB and the readers, and the sidecar for SMILES;
    - computing `%maxcore` and the memory verdict before step A;
    - schema v24, with `charged_jobs` and the partial unique index;
    - the grant create and revoke commands;
    - the `submit_job` `mcp_state` guard;
    - the lock-holder reconciliation.
  - **Controls:**
    - a non-converged source → REFUSED;
    - the v24 `CHECK`;
    - creating grant 2 leaves grant 1 active;
    - a raw second unrevoked `INSERT` succeeding, which is what a column-form index would allow;
    - deleting a charged job re-opens the budget;
    - `max_in_flight` ignoring an old grant's running job;
    - `submit_job` accepting a `submitting` job;
    - the reconciliation leaving a `submitting` Draft charged;
    - an instance without the lock reconciling.
- **M2 — the server, read-only.** Split into **M2a** (transport) and **M2b** (the read tools) by the
  M2 amendment, item 1, which governs where it differs from this bullet.
  - **What it contains:** the `flock`, the socket and its modes, `SO_PEERCRED`, the `--mcp` relay,
    the 4-connection cap, the lifecycle table, and the read tools including `measure` with its ASE
    cross-check.
  - **Controls:**
    - a foreign-uid peer accepted;
    - a second instance binding without the lock;
    - `get_job` returning coordinates;
    - `get_geometry` above 600 atoms;
    - `read_output` reading the whole file;
    - the M0-amendment obligations listed in its item 9.
- **M3 — the write tools.** Split into **M3a** (`create_job`) and **M3b** (the other write tools) by
  the M3 amendment, item 1, which governs where it differs from this bullet.
  - **What it contains:** `create_job` through the step A/B/C order, `cancel_job`, `create_group`,
    `wait_for_jobs`, the audit log, R8, and the `job:status` emit.
  - **Controls:**
    - revoke vs step A (a job charged after the revoke);
    - a step-B refusal not refunded;
    - two concurrent step As with `max_in_flight = 1`, where the second is not PROPOSED;
    - step C refunding a job that already left `Draft`;
    - `cancel_job` on a `user` job accepted;
    - `wait_for_jobs` ignoring `known`;
    - a refusal with no audit row;
    - the 51st proposal accepted;
    - a grant check outside `BEGIN IMMEDIATE`;
    - the M0-amendment obligations listed in its item 9.
- **M4 — the UI (Part B, live WebKitGTK gate).** The switch, the data line and "this instance serves"
  move to M2a Part B (M2 amendment, item 2). Split into M4a/M4b by the M4 amendment, item 1, which
  governs where it differs from this bullet.
  - Settings → MCP: the switch with the data line, "this instance serves", the grant editor with
    "this job's level", Revoke, "Cancel Claude's jobs", and the audit view (qualified by the M3
    amendment, item 1: also the per-connection read count and its display).
  - In Jobs: the badge, the reasons and "Claude is submitting" (and the groups refresh: M4 amendment,
    item 7).
  - Anton adds the `.claude/settings.json` deny rule himself (before M5: M4 amendment, item 1).
- **M5 — the live research gate (Anton).** A Claude Code session in a separate research folder.
  - Anton runs the PROPOSED GOAT from a SMILES.
  - Claude then chains Opt+Freq of the lowest conformers and an SP, Local and uni, under a grant.
  - At least one PROPOSED scan is run by Anton's click.
  - The run is recorded with the audit log.

## Amendment (2026-11-19) — M0 results

**Status:** Accepted by Anton on 2026-11-19. DESIGN review: PASS WITH FINDINGS (4 MED + 7 LOW), all
applied; the semaphore-full fork was decided by Anton.

The decision text above stands, **except where an item below says it replaces or qualifies a
sentence**; those sentences carry an inline pointer here. This amendment records what the M0 probe measured
([mcp-transport-probe.md](mcp-transport-probe.md); Claude Code 2.1.318, `rmcp` 3.11.0, kernel
6.14). It closes Open questions (a) and (c), apart from a foreign uid, and part of (d). Where a
measurement qualifies a decision, the rule below governs.

1. **Unknown methods (decision 2).** The client sends `server/discover` **before** `initialize`. The
   server answers any method it does not implement with a JSON-RPC error and keeps the connection.
   `rmcp` already does this (−32602).
2. **The socket's mode (decision 2).** Under umask 022 a bound socket comes out 0755
   (measured). So the app creates the directory and the socket with explicit modes, `0700` and
   `0600`. After bind it `stat`s both, and refuses to serve if either mode differs (rule #9).
   **Measured:** `connect` on a 0000 or 0400 socket fails with `EACCES`, and on 0600 it succeeds.
   **Open:** denial of a foreign uid on 0600 (no second account to test with). `SO_PEERCRED` stays
   as the check.
3. **Restarts (decision 2, lifecycle table, "the app restarts").**
   - **How the client recovers.** It re-launches a dead stdio server lazily, on the next tool call.
     If that attempt finds the app down, it did not retry for at least 44 s.
   - **Its status cannot be trusted.** The client keeps reporting the server as "connected" while it
     is dead.
   - **The rule.** After an app restart, the dependable recovery is **a new client session**. The
     research workflow and the tool descriptions say so. Jobs, grants and the audit log are
     unaffected.
   - **Open:** a manual `/mcp` reconnect, and the client's retry schedule beyond 44 s.
   - *B13 note (2026-12-13):* the relay now reconnects by itself after an app restart (the B13
     amendment); the tool descriptions say "After an app restart, the connection resumes by itself.",
     and a new client session stays the fallback, named in the instructions, when the tools stay
     unavailable.
4. **The lock (decision 2).** `flock` is exclusive, and it is released when the holder is killed —
   **unless a child process inherited the fd**. Measured: a forked child kept the lock after its
   parent was `kill -9`ed. So the lock file is opened `O_CLOEXEC`, and nothing in the app forks
   without exec while holding it. Whether Rust's `File::open` sets it by default is **not
   measured**; M2's check settles it. "Released only at process exit" means the
   exit of the last process holding the fd. M2 checks that the fd carries `FD_CLOEXEC`.
5. **Concurrency on one connection (decision 1).** `rmcp` serves a connection's requests
   **concurrently** (measured). That replaces the sentence "each connection handles its requests
   one at a time":
   - each connection holds a semaphore of **4** in-flight requests;
   - **when it is full**, a fifth request gets an immediate tool error, "busy, retry" (decided by
     Anton). It never queues: an abandoned `wait_for_jobs` keeps its permit for up to 600 s, because
     a client timeout sends no `notifications/cancelled` (measured);
   - **a permit returns when its work ends**: when its handler returns, or, for `create_job`, when
     its task ends after step C (item 6). A connection's slot among the 4 frees only when its
     last permit has returned. So **16 handlers** is a real bound, even though handlers
     outlive their transport (measured);
   - correctness never rests on serial handling. Inside one process, the `DbState` mutex orders two
     step As; across instances, `BEGIN IMMEDIATE` does (decision 5). That holds on one connection
     exactly as on two.
6. **Hang-up (decision 8).** `rmcp` does **not** cancel a handler when the transport closes
   (measured: the handler ran to completion after the relay was killed). So each connection's serve
   task sets an `AtomicBool closed` when its transport ends. Each `wait_for_jobs` tick reads that
   flag and returns. Any future **waiting or reading** handler must check the same flag.
   **`create_job` never abandons on hang-up** once step A has committed. It finishes steps B and C,
   so no job is left at `mcp_state = 'submitting'` except after a crash.
   - **Why this holds by construction (decided by Anton).** The **whole** `create_job` (the
     memory verdict, step A, step B and step C) runs as **one task on the app's own runtime**, which
     the `rmcp` service does not own.
     - **The order.** The handler first checks the **task tracker** (the gate: M2 amendment, item 4). If the tracker is closed, the
       handler refuses with "MCP is shutting down". Otherwise it registers the task in the tracker,
       moves its semaphore permit into the task, spawns the task, and then only awaits the result,
       in order to return it.
     - **What this guarantees.** Nothing the task does depends on the handler surviving. The spawn
       happens **before** any DB write, so no cancellation point lies between step A's commit and
       steps B and C.
   - **Why that matters.** Neither a transport close (measured: it does not cancel handlers) nor a
     service cancel on switch-off or exit can abort the task, or come between its steps. What a
     service cancel does to a handler is **not measured**, and the construction makes it irrelevant:
     a handler cut off before the spawn has written nothing.
   - **Switch-off and exit.**
     - They first **close the tracker** (the gate: M2 amendment, item 4), so no new `create_job` task can start.
     - Then they set every connection's `closed` flag and cancel the services.
     - Then they wait for every tracked task. Each is bounded by its DB transactions and its own ssh
       timeouts.
     - A clean exit only then unlinks the socket and releases the lock (decision 2, "Exit"), so every
       job finishes.
   - **What a crash leaves.** A crash anywhere between step A's commit and step C's commit leaves a
     `submitting` row. The next lock holder's reconciliation covers every such row, and it can take
     the lock only after the crashed process, and any child holding the fd, is gone (item 4).
   - **The permit goes with the work.** The permit (item 5) lives in the task, so it returns when
     step C ends, not when the handler returns. A connection's slot frees only when its last permit
     has returned. So the 16 bound covers `create_job` work too.
7. **Large results (decision 7).** Over 50,000 characters, the client writes the result to
   `~/.claude/projects/…/tool-results/` and hands the model an error-style pointer. The rule counts
   characters, not tokens (measured). ADR-027's caps keep every result below this, and M2's controls
   pin the caps.
8. **Where the server is registered (Honest limits).** A `deny` rule on `mcp__<server>__*` hides
   the tools from the model in every mode tested (default, `auto`, `bypassPermissions`). **But the
   client still connects** and runs `initialize` and `tools/list`, so it would take one of the 4
   connection slots and show as "connected".
   - **The rule.** OrcaStudio's server is registered **only in the research folder's project
     `.mcp.json`**, never in user scope. Sessions in this repository then never launch the relay at
     all.
   - The repository's `deny` rule (before M5: M4 amendment, item 1) stays as the second layer.
   - In `auto` mode an MCP call without an allow rule went through (measured on `echo`). That
     confirms the client's gates are not the authority boundary. The auto-mode classifier on a
     spend-type tool stays Open.

9. **Who owns the new obligations, and their controls.** Each control must turn its unit's suite
   red.
   - **M2:** (carried into M2a by the M2 amendment, item 1)
     - an unknown method such as `server/discover` closing the connection instead of returning an
       error;
     - serving after a socket or directory mode differs from `0600`/`0700` post-bind;
     - the lock fd without `FD_CLOEXEC`;
     - a fifth concurrent request queued instead of refused "busy";
     - a connection slot freed while a permit is still held;
     - the tool descriptions not stating that a new client session is the recovery after an app
       restart.
   - **M3:** (split into M3a/M3b by the M3 amendment, item 1)
     - `wait_for_jobs` ignoring `closed`;
     - `create_job` abandoning step B or C when `closed` is set after step A;
     - any step of `create_job` running inside the handler instead of the tracked task;
     - a service cancel right after step A's commit leaving the job at `mcp_state = 'submitting'`;
     - a `create_job` task starting after the tracker has closed (the gate: M2 amendment, item 4);
     - switching MCP off between step A and step C leaving the job at `mcp_state = 'submitting'`;
     - switch-off or exit not setting every connection's `closed` flag;
     - a clean exit releasing the lock while a `create_job` task is still running;
     - the permit returned when the `create_job` handler returns instead of when step C ends.
10. **Ending connections (decision 2, lifecycle).** Closing a transport does not stop its handlers
    (measured). So when a client hangs up, the server sets that connection's `closed` flag. When MCP
    is switched off or the app exits, it also cancels each connection's service. Handlers then end:
    - a waiting or reading handler, at its next `closed` check;
    - a `create_job` handler returns once its task has run through step C (item 6). If the handler
      itself is cut off by the service cancel, the task still completes. Switch-off and exit close
      the tracker (the gate: M2 amendment, item 4) first and wait for the tasks.

**Open questions after M0:**
- (c′) denial of a foreign uid;
- (d′) the auto-mode classifier on a spend-type tool, the `/mcp` manual reconnect, and the
  client's retry schedule beyond 44 s.
- (e′) whether an **interactive** Claude Code session asks before loading the research folder's
  project `.mcp.json`. M0 measured `-p` mode only; M5 observes this.
- (f′) the packaged binary's name (M2 amendment, item 3): unmeasured until a release build exists.

Neither blocks M1a.

## Amendment (2026-11-19) — M2: the split, the switch, the binary name

**Status:** Accepted by Anton on 2026-11-19.
- The four forks below were decided by Anton on 2026-11-19, each on the orchestrator's lean: items
  1–3, and the two-instance rule in item 2.
- The rest follows from the code at `642d1af`, as mapped by the explorer.
- DESIGN round 1: FAIL (3 HIGH + 8 MED + 5 LOW), all applied; one fork from it was decided by Anton
  (item 2).
- DESIGN round 2: FAIL (1 HIGH + 3 MED + 4 LOW), all applied. The second FAIL was escalated to Anton,
  who decided to fix and run round 3, and decided the exit fork (item 6).
- DESIGN round 3: FAIL (1 HIGH + 1 MED + 5 LOW), all applied. The third FAIL was escalated to Anton,
  who decided to fix and run a narrow round 4 over the delta.
- DESIGN round 4 (the delta only): PASS WITH FINDINGS (1 MED + 4 LOW), all applied.

The decision text above stands, except where an item below says it replaces or qualifies a sentence.

1. **M2 is two units (decided by Anton).** Each follows the CLAUDE.md loop (Part A, STOP, verifier
   CODE, Anton, Part B), and every listed control must turn its suite red.
   - **M2a — the transport** (implementer `opus`, because of the concurrency).
     - **What it contains:**
       - **The lock.** The `flock` on the lock file, opened `O_CLOEXEC`, with the `FD_CLOEXEC`
         assertion.
       - **The socket.**
         - The path is resolved through `XDG_RUNTIME_DIR`. If that is unset or not absolute, the
           app data dir is used with the same modes (decision 2, "Fallback").
         - If the path is longer than `sun_path` allows, MCP refuses to start and says why.
         - The directory (`0700`) and the socket (`0600`) get explicit modes. Both are `stat`ed
           after bind (M0 amendment, item 2).
       - **`SO_PEERCRED`**, with the uid comparison as an injectable function.
       - **The `orcastudio --mcp` relay** (item 3).
       - **The caps.** At most 4 connections are served; a fifth connection is closed at once.
         Each connection holds a semaphore of 4 permits, and a fifth request gets "busy, retry"
         (M0 amendment, item 5). The 4-permit cap counts `tools/call` only; `initialize`,
         `tools/list` and `ping` take no permit (acknowledged by Anton, M2a Part A verification).
       - **The per-connection `closed` flag.**
       - **The admission gate and the tracker (item 4).** Created here, empty. M3 adds tasks.
       - **The lifecycle owner and the order of operations (item 6).** Switch-on, switch-off, exit and
         the one 30 s tick, every transition serialised by one lifecycle mutex.
       - **The reconciliation.** The lock holder calls `reconcile_submitting_conn`, then binds
         (decision 5, "Only the lock holder runs it").
       - **The switch** of item 2.
       - **One tool, `get_grant`**, over `current_grant_core`. It proves the stack end to end
         without M2b's projections.
       - **The runtime requirement (not a control).** The first bind-and-serve test runs on
         `tauri::async_runtime`, not on a test runtime (item 5).
       - **A test hook** between the gate's check and the spawn, so the interleave control can place
         a close there.
       - **The recovery sentence.** The "after an app restart, start a new client session" text is
         one shared constant, used in the server instructions and in every tool description
         (M0 amendment, item 3).
     - **Controls:**
       - **The lock and the reconciliation:**
         - a second instance binding without the lock;
         - an instance without the lock reconciling. This is already an M1b control; the wiring
           must keep it red.
         - binding or accepting before `reconcile_submitting_conn` returns;
         - exit running `terminate_on_exit` before the MCP wait has ended (a local step B could start
           ORCA after the kill), or the wait running on the main thread (item 6). Seam: the exit flow
           is a function over an injected handle and executor, so a test can drive it without a
           `RunEvent` and assert the thread and the order;
         - a reconcile error (for example `SQLITE_BUSY`) followed by serving. The required
           outcome: no serve, the reason shown, a new attempt on the next tick.
         - the lock fd without `FD_CLOEXEC`;
         - `mcp_set_enabled(false)`, or the tick reading "off", releasing the `flock`.
       - **The socket and the peer:**
         - serving after a mode differs from `0600`/`0700` post-bind;
         - an over-long `sun_path` bound instead of refused;
         - a foreign-uid peer accepted. The uid source is injected, since no second account
           exists (Open question c′).
       - **The caps:**
         - a fifth concurrent request queued instead of refused "busy";
         - a connection slot freed while a permit is still held;
         - a fifth connection served.
       - **The gate:**
         - work admitted after the gate is closed;
         - the gate's check and the spawn not done under one lock (item 4). The control
           interleaves a close between them.
       - **The tick and the switch:**
         - a non-holder that stops retrying after the row has been off and then on again;
         - the holder not starting to serve within one tick after another instance writes
           `mcp_enabled = "true"`;
         - the holder still serving one tick after the row reads "off";
         - a socket on disk once a stop has completed;
         - two concurrent tick steps (the background tick and `mcp_set_enabled`) with the row "on"
           giving more than one reconcile or more than one bind;
         - a row reading "on" while a stop is still running (`stopping_tasks > 0` or the unlink
           pending) reconciling or binding;
         - an old stop's unlink removing a newer socket;
         - exit releasing the lock while a task of an older tracker generation still runs;
         - a tick whose row read fails (for example `SQLITE_BUSY`) changing any state;
         - a tick or `mcp_set_enabled(true)` after exit began binding or opening the gate (bites by
           removing the `exiting` check). The control places the tick where no other guard makes it
           a no-op: after stop complete and before the lock release, and, for a second instance's
           view, after the release with the row "on";
         - `mcp_set_enabled` writing the row during exit;
         - a second user-initiated `ExitRequested` during the exit flow passing through (bites by
           keying the pass-through on "the first time" instead of `exit_ready`);
         - exit releasing the lock while a stop's unlink is still pending;
         - a second switch-on after a completed stop, on the same acquisition, reconciling again;
         - `mcp_enabled` writable through the generic `set_setting` (`commands/settings.rs:43`).
       - **The relay:**
         - writing anything but MCP bytes to stdout;
         - exiting 0, or writing no stderr line, when connect fails (decision 2);
         - not exiting on socket EOF (the lifecycle table).
       - **The protocol:**
         - an unknown method such as `server/discover` closing the connection instead of returning
           an error;
         - a tool description without the recovery sentence.
   - **M2b — the read tools** (implementer `opus`, because of the units and the geometry).
     - **What it contains:** `list_jobs`, `get_job`, `get_results`, `get_geometry`, `measure`,
       `read_output`, `search_manual`, `list_run_targets`, `memory_estimate` and `list_groups`,
       with the character caps of item 7.
     - **What stays in M3:** `wait_for_jobs`, as the decomposition already says.
     - **What M2b re-asserts:** each new tool's description carries M2a's recovery sentence.
     - **Controls:** M2's original ones (`get_job` returning coordinates, `get_geometry` above 600
       atoms, `read_output` reading the whole file), plus those of items 7 and 8.
2. **The switch before M4 (decided by Anton, including the two-instance rule).**
   - **Storage.** One `settings` row, `mcp_enabled`, holding `"true"` or `"false"`. A missing row
     means off. The row is in the **shared** DB, so it is one switch for every instance using that
     DB. `mcp_set_enabled` is its **only writer**: the generic `set_setting` refuses the key.
   - **The lock** is taken the first time this instance finds the row "on", whether at start, on a
     toggle or on a tick. It is then held until process exit, and never released on switch-off
     (decision 2).
   - **The tick.** Each instance runs one 30 s tick on a background thread. Each tick re-reads the
     row, and then:
     - a **holder** that reads "on" and is not serving starts to serve (the item 6 order);
     - a **holder** that reads "off" and is serving stops (the item 6 order);
     - a **non-holder** that reads "on" tries the lock. Taking it starts the item 6 order;
     - a tick whose row read fails (for example `SQLITE_BUSY` from another instance) changes nothing
       and is retried on the next tick;
     - while a stop is still running (`stopping_tasks > 0` or the unlink pending), a row reading
       "on" is a no-op; the next tick after the stop completes starts serving;
     - once exit has begun (the terminal `exiting` flag, item 6), every tick step and every
       `mcp_set_enabled` is a no-op: no row write, nothing started. The call returns a status with
       `reason = "exiting"`. Writing the shared row while exiting would silently change other
       instances.

     Every tick step, `mcp_set_enabled` (its row write included) and exit take **one lifecycle
     mutex** for the whole transition decision, so two starts or a start and a stop never run at
     once (item 6).

     This replaces decision 5's "an instance with MCP enabled that does not hold the lock retries it
     every 30 s". The tick covers that retry, and it also covers the holder that is switched off
     while another instance switches MCP on: that holder starts serving within one tick.
   - **Commands.**
     - `mcp_status() -> McpStatus`.
     - `mcp_set_enabled(on) -> McpStatus` writes the row, then runs the tick's step once, at once,
       instead of waiting up to 30 s.
     - Neither command runs on the GTK main thread (`tauri-core.md`, the threading rule): both are
       `async` commands whose work runs through `spawn_blocking`, as `test_server_profile` does
       (`commands/server_profiles.rs:594`), so the main thread never takes the lifecycle mutex
       (item 6). Switch-off returns once it has closed the gate, set the `closed` flags and cancelled
       the services. Waiting for the tracked tasks and unlinking the socket then run on the server's
       runtime, and the status reads "stopping (N tasks)" until they end.
     - Their I/O is the row write, the lock file, the reconciliation transaction, the bind and the
       `stat`s.
   - **`McpStatus`** has these fields:
     - `enabled` — the DB-wide row;
     - `holds_lock`;
     - `serving` — this instance only;
     - `stopping_tasks`;
     - `connections` — the number of connected clients;
     - `socket_path`;
     - `reason` — why this instance does not serve, for example "another OrcaStudio instance holds
       the MCP lock", the `sun_path` refusal, or "exiting".

     The status is **advisory**. Its fields may be momentarily inconsistent with one another (for
     example right after a toggle), and no decision reads it. If it is kept behind its own lock, that
     lock is a leaf (lifecycle → snapshot).
   - **M2a Part B** adds one row to Settings → MCP:
     - the switch;
     - decision 9's one-line statement of what leaves the machine, beside the toggle;
     - a line saying whether this instance serves, with the socket path, the number of connected
       clients, or the reason it does not serve.

     That is a small render gate. The rest of decision 9's Settings → MCP (the grant, the audit log,
     Revoke, "Cancel Claude's jobs") stays in M4. This item governs where M4's bullet still lists
     the switch, the data line or "this instance serves".
   - No environment variable or other second mechanism is added.
3. **The binary is `orcastudio` (decided by Anton).**
   - That is the cargo artifact's name (`src-tauri/Cargo.toml` `[package] name`). Decision 2's relay
     text is corrected in place.
   - In development the research folder's `.mcp.json` names `<repo>/target/debug/orcastudio`
     (workspace `target/`, measured to exist). The packaged binary's name is not measured and stays
     Open until a release build exists.
   - The relay branches in `main.rs` before `run()`. It therefore opens no window, initialises no
     GTK, and writes diagnostics only to stderr.
4. **The admission gate (replaces the M0 amendment's reliance on the tracker refusing work).**
   `tokio-util`'s `TaskTracker::close` "does not prevent you from spawning new tasks" (sourced:
   `tokio-util-0.7.20/src/task/task_tracker.rs:331`; a `reopen()` exists at `:340`). So the refusal
   is app-owned:
   - A `Mutex<bool>` "open" is held across both the check and `tracker.spawn`. `close` takes the
     same mutex.
   - `TaskTracker` is used only for `wait()`.
   - Switch-on after a completed switch-off makes a fresh tracker under that mutex. Every tracker
     generation is kept until its tasks have ended, and exit waits on all of them (item 6).
   - Wherever the M0 amendment says "the tracker refuses" or "close the tracker", read "the gate".
5. **Dependencies and the runtime.**
   - **New direct dependencies:**
     - `rmcp` 3.11.0 with features `server` and `macros`, as M0 measured (`mcp-transport-probe.md`);
     - `tokio`, adding `net`. Today it is transitive only, with `rt`, `rt-multi-thread`, `sync`,
       `fs` and `io-util`;
     - `tokio-util`, for `TaskTracker`.
   - **The runtime.** The server runs on Tauri's tokio runtime (`tauri::async_runtime`). M0 ran
     `rmcp` on its own runtime with tokio 1.54.1, while the workspace pins 1.53.1. So M2a's first
     serve test runs on Tauri's runtime (item 1), and a failure there is a finding, not a workaround.
   - **DB work.** A handler's DB work goes through `spawn_blocking`. It locks `DbState` for one query
     or transaction, and never holds the lock across an `.await` (decision 1).
6. **The order of operations (qualifies the lifecycle table).**
   - **One owner.** Every transition (a tick step, `mcp_set_enabled`, exit) runs under **one
     lifecycle mutex**, which serialises transitions. A start never overlaps a stop, and two starts
     never overlap. The mutex is held only for the decision and the short synchronous steps (row
     read, lock, reconcile, bind, `stat`s, gate open or close), never across the wait for tasks.
   - **Lock order.** lifecycle → gate, and lifecycle → `DbState`. The lifecycle mutex is never taken
     while `DbState` or the gate is held. Handlers take the gate and `DbState`, never the lifecycle
     mutex. `mcp_status` reads a snapshot without the lifecycle mutex. **No step under the lifecycle
     mutex waits on the main thread**, and the main thread never takes the lifecycle mutex.
   - **Acquisition.** Taking the `flock` begins an acquisition. Its reconciliation
     (`reconcile_submitting_conn`) runs **once per acquisition**, as decision 5 says, before the first
     bind. An acquisition counts as done only when that reconciliation commits. If it fails (for
     example `SQLITE_BUSY`), nothing is bound, the reason is shown, and the next tick retries it. A
     later switch-on on the same acquisition does not reconcile again. That is safe, because a
     completed stop leaves no `submitting` row of this instance: every tracked task ran through
     step C before the stop completed.
   - **Switch-on (holder, acquisition done, no stop running):** bind, `stat` both modes, open the
     gate, accept. While a stop is still running, a switch-on is a no-op, and the next tick retries.
   - **Switch-off:** close the gate, set every `closed` flag, cancel the services (synchronous, under
     the mutex). Then, off the main thread and outside the mutex: wait for the tracked tasks, unlink
     the socket **this start bound** (checked by its inode, so an older stop can never remove a newer
     socket), and only then mark the stop complete. The `flock` is **kept**.
   - **Exit (decided by Anton: `prevent_exit` and an asynchronous wait).**
     - `RunEvent::ExitRequested` (`lib.rs:226`) passes through only when the app-owned `exit_ready`
       flag is set. Otherwise it calls `prevent_exit` and sets the terminal **`exiting`** flag, an
       `AtomicBool`, with one `compare_exchange` and no mutex. That one operation is both the
       "already running" test and the terminal flag: only the request that wins it starts the exit
       flow, and a second request during the flow is absorbed.
     - Tick steps and `mcp_set_enabled` check `exiting` **after** taking the lifecycle mutex, so any
       transition that takes the mutex after the flag is set is a no-op (item 2). A transition
       already in flight when the flag is set is undone by the flow's switch-off, which takes the
       mutex after it.
     - Off the main thread, the flow then takes the lifecycle mutex, runs the switch-off order and
       releases the mutex. It then waits for **stop complete** (every tracker generation ended and
       the unlink done, including a stop that began before exit), and then runs the existing
       `terminate_on_exit` and the sidecar stop, in that order. Running the MCP wait first means a
       `create_job` task's local step B cannot start ORCA after the kill.
     - It then releases the lock, sets `exit_ready`, and calls `app.exit()`. How a programmatic
       `app.exit()` re-enters `ExitRequested` (Tauri 2.11.5) is not measured: M2a settles it from
       the crate source or a run before relying on it (rule #10). (Settled from the crate source,
       not run: [mcp-transport-probe.md](mcp-transport-probe.md), "M2a facts".) A second signal is sourced
       (`tauri-2.11.5/src/app.rs:226-228`, on `ExitRequested`'s `code`): "[`Option::None`] when the
       exit is requested by user interaction, [`Option::Some`] when requested programmatically via
       [`AppHandle#method.exit`] and [`AppHandle#method.restart`]."
     - What the user sees during the wait is **not measured**. On the close-the-last-window path
       there might be no window left. M2a records what actually happens.
     - In M2a the trackers are empty, so the wait is immediate. The mechanism and the order are
       built here all the same.
     - **The backstop (added in M2a Part B, decided by Anton 2026-11-19; the grace and `_exit` in
       its fix round).** A thread starts with the exit flow and ends the process in two cases:
       - the flow has not reached `exit` within **60 s**, or dies first: the backstop runs its own
         queue pause, kill and sidecar stop (bounded at 20 s), then ends the process (the pause becomes
         the terminal exit flag: M3 amendment, item 4);
       - the flow reached `exit`, but the process is still alive **10 s** later: it ends the process
         (the flow has already run the kill and the sidecar stop).

       The end is `libc::_exit(1)`, not `std::process::exit`, so no atexit handler runs that could
       deadlock against the GTK/WebKit loop. Without the backstop, a stuck flow would absorb every
       later close request, so the app could never close. A forced end counts as a **crash** for the
       reconciliation: a job left in step B stays `submitting`, and the next lock holder's
       reconciliation refunds it only if it is still a `draft` (decision 5); a job `persist_submit`
       has already moved to `queued` keeps its charge and only has its flag cleared. The 60 s is kept
       against a remote step B (decided by Anton; M3 amendment, item 1).
     - **The local queue (decided by Anton, M2a Part B fix round).** The flow's first step, before
       the MCP wait, pauses the local queue for good (now the terminal exit flag, which `resume_queue`
       cannot clear: M3 amendment, item 4). Otherwise the job `terminate_on_exit` kills frees
       its slot, and its drive thread could start the next queued ORCA job during the kill's grace;
       that job's ranks would outlive the app. It holds whether or not MCP was ever switched on.

7. **Result caps (M0 amendment, item 7: "M2's controls pin the caps").** *(Unchanged by the W1-M
   amendment; every new tool is sized to it.)* Each M2b tool has a
   character cap below 50,000 on its serialised result, and paging or truncation that says so in
   the result. The reused readers are not bounded in characters:
   - `read_job_output` caps at 10,000 **lines** (`commands/jobs.rs:1205`);
   - `search_manual`'s `limit` is unbounded (`commands/manual.rs:89–96`).

   **Control, one per tool:** its largest page or result exceeding 50,000 characters.
8. **What decision 7's "reuses" column needs in code** (explorer and DESIGN r1, `642d1af`). This does
   not change the decision. It records what M2b builds:
   - **`list_jobs`.** `list_jobs_conn` is private and has no filters or paging. M2b adds a
     filtered, paged query over `Job::COLUMNS`/`Job::from_row`.
   - **`get_job`.** `get_job_conn` returns the full `Job`, with `input_content` and `scene_json`.
     M2b serialises a **projection**, never `Job`. Control: any field of the projection carrying a
     coordinate line.
     `get_job`'s header is reconstructed from M1a's parsed structure, and raw header text is never served (decided by Anton after two verifier FAILs on filtering, M2b): `!` tokens are shown with every numeric-looking one hidden; allowlisted keys show their admitted values; `%geom Constraints` entries are shown with their targets, although the M1a SUBMITTED allowlist admits only `{C n C}`; a display-only list shows exactly one integer value for `%pal nprocs`, `%scf MaxIter`, `%neb NImages` and `%geom Recalc_Hess` (any other value hidden), and `%maxcore N` comes from the strict reader; every other key is named without values; geometry constructs are markers; every error the view builds (the header's, the charge and multiplicity's, a coordinate row's) is a kind and a line, while the job's `error` field is ORCA's stored text, guarded by the tripwire; and the rule-#9 tripwire replaces any field holding a coordinate-like row (a geometry line, which in text fields means a geometry opener `* xyz`/`* int`/`* gzmt`/`* xyzfile` in any case and spacing, also after ORCA's input-echo prefix, and in the header field any `*` line; or an element-or-label token followed by ≥3 numbers at any position on a line; a `{` or `=` line is skipped in the header field only) with a "withheld" marker and serves the rest. The ID fields are not guarded one by one: a coordinate-like ID field trips the backstop (`jobs::tripwire`, a walk of the whole serialised view) and refuses the whole `get_job` view; `list_jobs` guards its title, `error_excerpt`, `source_ref` and `source_note` and has no backstop (its IDs are v4 UUIDs). The exact definitions of "numeric-looking", "label" and "numbers" are in [mcp-server.md](../modules/mcp-server.md), "The read tools", `get_job`.
   - **`get_results`.** `read_job_results` returns per-atom arrays. M2b builds the bounded summary,
     with units in the field names (rule #11).
   - **`measure`.** Results are `distance_ang`, `angle_deg` and `dihedral_deg` (rule #11).
     - **Refusals.** `xtb::distance`, `xtb::angle` and `xtb::dihedral` index without a range check
       (the functions themselves). For degenerate input they return plausible numbers: a distance of
       0.0, an angle of NaN, a dihedral of 0.0 for a zero axis or a collinear inner triple
       (`xtb::dihedral`). M2b refuses, never panics and never returns a number, for each of these
       cases, as `measure.ts` returns null (`src/scene/measure.ts:106–141`):
       - an index out of range;
       - a repeated index;
       - coincident atoms in a distance;
       - a zero-length vector in an angle;
       - a zero axis or a collinear inner triple in a dihedral.

       **Control:** one per case.
     - **The ASE cross-check.** It uses the existing rule-#10 record: the butane fixtures in
       `sidecar/tests/test_geometry.py` (ASE 3.29.0; anti 179.998°, gauche 67.523°, still passing
       on 2026-11-19).
       - That record pins only the dihedral. M2b extends the same pytest to pin ASE
         `get_distance(0,1)` and `get_angle(0,1,2)` on that fixture, which is a recorded run, and
         copies all three values into the Rust tests.
       - **Controls:** the Rust value differing from the ASE value, and the dihedral not folded to
         [0, 360).
     - **The dihedral (decided by Anton, M2b).** `measure` does not reuse `xtb::dihedral`'s formula, because `xtb::dihedral` returns 360° − ASE (measured on the butane fixture, M2b; [mcp-transport-probe.md](mcp-transport-probe.md), "M2b facts"); it ports ASE's formula.
   - **`list_run_targets`.** No per-profile reachability exists, and nothing computes "outside
     expected window".
     - **The window.** M2b computes "outside the window" with a pure function of the profile's
       `availability_window` (ADR-024 g: `HH:MM-HH:MM` in the laptop's local time, possibly
       wrapping midnight) and `now` as local minutes, passed in as a parameter. The local time comes
       from SQLite's `datetime('now','localtime')`, the one measured route (`db.rs:827–850`).
       Controls: a wrapping window (`22:00-08:00`) at 23:00 and at 07:59, and the end minute
       excluded.
     - **Reachability.** The poller's `last_contact` is per **job**, held in memory with no
       timestamp (`poller/remote_state.rs:203`, `remote/contact.rs:42`). So `list_run_targets`
       reports the window and the profile's validity, and reachability as `"unknown"`. Per-profile
       reachability is not built in Stage 1.
   - **Private helpers.** `list_groups_conn`, `list_server_profiles_conn` and `RunTargetStatus::of`
     become `pub(crate)`. That is visibility only.

## Amendment (2026-11-21) — M3: the split and the live check

**Status:** Accepted by Anton on 2026-11-21.
- Two forks (items 1 and 2) were decided by Anton on 2026-11-21, each on the orchestrator's lean.
- DESIGN round 1 was PASS WITH FINDINGS (6 MED + 6 LOW), all applied. It raised two more forks, also
  decided by Anton on the leans: the audit scope (item 3) and the exit flag (item 4).
- DESIGN round 2 was PASS WITH FINDINGS (3 MED + 7 LOW), all applied. The 60 s revisit becomes a
  fork for M3a (MED-3).

The decision text above stands, except where an item below says it replaces or qualifies a sentence.

1. **M3 is two units (decided by Anton).** Each follows the CLAUDE.md loop, and every listed control
   must turn its unit's suite red.
   - **M3a — `create_job`** (implementer `opus`: money, concurrency, chemistry consequences).
     - **What it contains:**
       - **One tracked task.** `create_job` is one task admitted through the M2 amendment's gate
         (item 4). It runs the memory verdict, step A, step B and step C around `classify_mcp_job`
         and `assemble` (decisions 3–5; M0 amendment, item 6).
       - **`SidecarSmiles`.** It is handed to the resolver and run off the main thread.
       - **The audit rows of item 3.**
       - **R8's open-proposal count.**
         - It is read in the same `BEGIN IMMEDIATE` transaction that inserts the draft, so two
           concurrent step As in the serving instance cannot both read 49 and insert 50 and 51.
         - A step-C refund may raise the count above 50: that is allowed and is not an error. It only
           makes the next `create_job` refused by R8 until proposals are run or deleted.
       - **The `job:status` emit**, after step A and after step C.
       - **The R4 source-charge reason.** It is mapped to a kind and a line, and never quotes the
         source `* xyz` line (verifier finding F8, M2b).
       - **Bounded arguments.**
         - The bounds cover the header, the title and every other string argument.
         - Every result stays under the 40,000-byte cap of the M2 amendment, item 7.
         - This closes M1a's note that "M3 bounds tool arguments". The implementer fixes the numbers and
           records them in `wiki/modules/mcp-server.md`; the controls bite on those numbers.
       - **The 60 s exit backstop** (M2 amendment, item 6), revisited against a remote step B. A remote
         step B can outlast it: `SUBMIT_TIMEOUT` and `CALL_TIMEOUT` are 60 s each (`ssh_backend.rs`).
         A forced end mid-step-B counts as a crash.
         - **Criterion:** a forced end never refunds a job that any ssh call reached. This is
           guaranteed: `persist_submit` commits `queued` before any ssh (`submit_remote`), and the
           reconciliation refunds only a job that is still a `draft`.
         - **The worst case** of a remote step B, computed from the code's constants (M3a Part A),
           not measured: 300 s + ⌊bytes / 256 KiB⌋ s (the prepare call, the install call and the
           prepare call again, and the submit call, at 60 s each; the upload's 60 s plus 1 s per
           256 KiB). It is not bounded by step B's own constants: each process first takes one of the
           host's 8 call permits (`remote/gate.rs`), outside its timeout, and waits only when all 8 are
           held — then possibly behind a poller fetch of up to 300 s or 1800 s.
         - **Kept at 60 s (decided by Anton, 2026-11-21).**
         - **Step B refuses before `persist_submit`** once the exit flow has begun or the admission
           gate has closed (decided by Anton): the job stays a charged `draft`, step C refunds it to
           PROPOSED, and no ssh starts for it. After `persist_submit` has committed `queued`, the job
           is never refunded. The residual window: the check is a read, not a lock shared with the exit
           flow, so an exit that begins after it — during the wait for the `DbState` mutex or
           `persist_submit`'s own transaction and file writes — is not seen, and that job's ssh calls
           do start during the exit (it is then `queued` and kept).
         - **Step C's SQLite lock waits** are ≈ 31.25 s (nominal 3 × (5 s + 5 s) + 1.25 s: two busy
           timeouts per attempt, at `BEGIN IMMEDIATE` and at `COMMIT`, under the rollback journal; three
           attempts), derived from measured per-statement waits (each ≈ the busy timeout + ~10–15 ms).
           This is not wall time and does not include the `DbState` mutex wait. Record:
           [sqlite-commit-wait.md](sqlite-commit-wait.md).
       - **The exit flag of item 4.**
     - **Controls:**
       - **The decomposition's `create_job` controls:**
         - revoke vs step A;
         - a step-B refusal not refunded;
         - two concurrent step As with `max_in_flight = 1`, where the second is not PROPOSED;
         - step C refunding a job that already left `Draft`;
         - the 51st proposal accepted;
         - a grant check outside `BEGIN IMMEDIATE`.
       - **The M0 amendment's item-9 obligations for `create_job`:**
         - abandoning step B or C when `closed` is set after step A;
         - any step running inside the handler instead of the tracked task;
         - a service cancel right after step A's commit leaving `mcp_state = 'submitting'`;
         - a task starting after the gate has closed;
         - switching MCP off between step A and step C leaving `mcp_state = 'submitting'`;
         - a clean exit releasing the lock while a `create_job` task is still running;
         - the permit returned when the handler returns instead of when step C ends.
       - **The remaining item-9 obligation, "switch-off or exit not setting every connection's
         `closed` flag".** M2a's test covers one connection and has no recorded control on the
         switch-off arm. M3a extends it to **at least two connections**, and records the control:
         delete the `closed` store in the listener's `shut`, and the test goes red.
       - **Audit (item 3):**
         - a charge committed without its audit row;
         - a step-C refund leaving the log at SUBMITTED only;
         - a classifier REFUSED with no audit row.
       - **R8:** two concurrent PROPOSED calls at 49 open proposals, where both are inserted (a SUBMITTED
         job does not count toward R8).
       - **Arguments:** an over-long header accepted; a result over the cap.
       - **R4:** an R4 reason quoting the source line.
       - **Exit (item 4):**
         - `resume_queue` during exit lets a queued job be claimed;
         - a local step B that runs after the exit flow has begun starts ORCA, i.e. claims a slot.
   - **M3b — the other write tools** (implementer `opus`).
     - **What it contains:**
       - **The tools:** `cancel_job` (only `origin = 'mcp'` jobs), `create_group` and
         `wait_for_jobs` (decision 8, with `timeout_s` capped at 600).
       - **Audit rows** for `cancel_job` (a refusal included) and `create_group`. `wait_for_jobs`
         is a read, counted in memory only (decision 9).
       - **Bounded arguments:** the group name and the size of `wait_for_jobs`' `known` map.
       - **No grant needed.** No M3b tool needs an active grant: `create_group` spends nothing
         (decision 7), and a cancel stops spending (decision 5).
       - **The details (decided by Anton, 2026-11-21).**
         - **`cancel_job` writes two rows.** A pre-check in one `BEGIN IMMEDIATE` transaction reads
           the job and writes one row: `refused` if `origin` is not `mcp` or the job is a `Draft`
           (the cancel core is then not called), else a NULL-disposition pre-row. Then
           `cancel_job_core` runs with no lock held, and a NULL-disposition outcome row follows in
           its own transaction. A crash between them leaves the pre-row only. An unknown job id is an
           argument error with no row. The rows carry the job's `grant_id`.
         - **`wait_for_jobs`.** A named job that no longer exists counts as changed (`"gone"`), and
           the call returns at once. An empty `known` or an unknown status is an argument error.
           `timeout_s` is 600 when omitted, clamped to 600 above it (the result says so), and 0 is a
           one-shot check. It reads any job, not only `mcp` ones.
         - **Bounds.** A group name is at most 200 characters and not empty after trimming, and it
           is stored trimmed. `known` has at most 50 entries, and each job id at most 64 bytes.
         - **`create_group`.** An optional `parent_id` must exist *(B7 amendment, 2026-12-10:
           `parent_id` is required, item 3)*. The insert and its NULL-disposition
           row are one transaction, with no `grant_id`.
         - **The read count (decided by Anton, 2026-11-21).** Decision 9's per-connection in-memory
           read count is not built in M2b or M3b. It is built in M4, together with its display. Until
           then, three sentences describe M4's state, not the code:
           - decision 9's "Read calls are counted per connection in memory";
           - decision 2's lifecycle table, "Only the per-connection read counters are lost";
           - this item's "counted in memory only".

           So the decomposition's M4 item gains the per-connection read count and its display in
           Settings → MCP, and decision 9's list of what Anton sees in Settings → MCP gains that
           display. Both carry a pointer here. (Carried out by the M4 amendment, item 2.)
     - **Controls:**
       - `cancel_job` on a `user` job accepted;
       - `wait_for_jobs` ignoring `known`;
       - `wait_for_jobs` ignoring `closed`;
       - `timeout_s` above 600 honoured;
       - a `cancel_job` or `create_group` call with no audit row;
       - an over-long group name or `known` map accepted.
2. **The live check of the SUBMITTED path before M4 (decided by Anton).** The order stays M3 → M4.
   - **What this qualifies.** It qualifies decision 5's "a row Anton creates in Settings → MCP", until
     M4.
   - **How the grant is made.** Anton himself creates the grant through the same Rust command,
     `mcp_create_grant`, the only grant writer. He types it by hand in the `tauri dev` devtools
     console.
   - **What else must not create or change a grant.** No agent, test hook, script, environment
     variable or direct SQL creates or changes a grant in the app's database. No MCP tool can reach the command
     (decision 7).
   - **The arguments**, the values Anton types (`commands/mcp.rs`). The core enforces only its own
     refusals (a bad level, a count below 1, an expiry not after now, an unknown profile); the limits
     below are Anton's procedure, and he checks the returned `GrantView` against them before the check:
     - `targets: ["local"]`;
     - `levels: [<one "!" line>]`;
     - `max_jobs` 1–2;
     - `max_in_flight` 1;
     - `expires_at` as UTC `YYYY-MM-DD HH:MM:SS`, within the hour.
   - **Revocation.** Anton revokes the grant the same way (`mcp_revoke_grant`) after the check.
   - **When and from where.** The check runs in M3a Part B, before M3a's commit. The client is a
     Claude Code session in a research folder with a project `.mcp.json` (M0 amendment, item 8).
   - **The PROPOSED path** is checked without a grant (P5).
   - **Unmeasured (rule #10).** These facts are settled at the live check:
     - that devtools opens in `tauri dev` on WebKitGTK;
     - that its console can reach the Tauri `invoke` (`withGlobalTauri` is not set);
     - that the default capability admits the command;
     - the JavaScript argument spelling `invoke` expects (its default argument-name conversion).

     If any of them fails, stop and bring it to Anton. No other mechanism is added.
3. **The audit scope (decided by Anton).** *(B7 amendment, 2026-12-10, item 8: the organization
   writes' rows and their policy refusals are added.)*
   - **What it records.** The audit log records **dispositions**, not tool errors:
     - each SUBMITTED, PROPOSED and REFUSED from the classifier;
     - step C's outcome (a refund to PROPOSED with its reason, or no refund with the job's state);
     - the reconciliation's refund after a crash ("interrupted before submit"), as an outcome row;
     - a REFUSED internal error (decision 4: a failed re-parse post-condition), as REFUSED;
     - the M3b rows of item 1.

     Outcome rows use the v24 columns: `disposition` `proposed` for a refund, NULL otherwise, with the
     reason or the job's state in `reasons`. No schema change is implied. `db.rs`'s "one row per MCP
     tool call" comment is updated in M3a.
   - **Where the SUBMITTED row is written.** Inside step A's transaction, so a charge without its
     audit row is impossible.
   - **What is not recorded.** A call that ends before classification is not a disposition and is not
     audited: a busy refusal, "MCP is shutting down", an argument error, `SQLITE_BUSY` at step A, or a
     resolver error before classification. It qualifies decision 9's "every refusal", which means every classifier
     refusal.
4. **The exit flag (decided by Anton).**
   - **The flag.** The exit flow's queue pause (M2 amendment, item 6) becomes a separate, terminal
     exit flag. `pause_for_exit`, called by both the flow and the backstop, sets the exit flag instead
     of the shared `paused` flag. `claim_next` checks it, and `resume_queue` cannot clear it.
   - **Pages M3a updates** (accurate today, stale after the change): `wiki/modules/execution-backends.md`
     (the exit pause), `wiki/modules/mcp-server.md` (the exit flow's queue pause),
     `wiki/modules/tauri-core.md` (exit), and the `JobRunner.paused` doc comment in `local_backend.rs`.
   - **Why.** It closes the case where a Resume click during an exit wait lasting up to 60 s (window
     still open, `prevent_exit`) clears the shared pause flag. The freed slot would then start the
     next queued ORCA job, and that job would outlive the app.
   - **What stays.** The user's pause and resume are unchanged.

## Amendment (2026-11-21) — M4: the split, the read count, "Cancel Claude's jobs", the grant editor

**Status:** Accepted by Anton on 2026-11-21, together with the orchestrator's defaults.
- Anton decided four forks on 2026-11-21, each on the orchestrator's lean: items 1, 2, 3 and 5.
- The other items are the orchestrator's defaults, put to Anton at acceptance.
- DESIGN round 1 was PASS WITH FINDINGS (7 MED, 10 LOW, 3 INFO). All findings are applied.
- DESIGN round 2 was PASS WITH FINDINGS (1 MED, 7 LOW, 3 INFO). All findings are applied, except
  that `wiki/index.md` is updated at acceptance, with the `decision` log entry.
- DESIGN round 3 (delta) was PASS WITH FINDINGS (1 LOW: the page bound, corrected; 1 INFO, applied).

The decision text above stands, except where an item below says it replaces or qualifies a sentence.
The code anchors are at `91daa94`.

1. **M4 is two units (decided by Anton).**
   - **M4a, Settings → MCP.** The grant editor, Revoke, "Cancel Claude's jobs", the audit view, and
     the read count with its display.
   - **M4b, Jobs.** The Claude badge, the proposal reasons, "Claude is submitting" in place of Run,
     and the groups refresh of item 7.
   - **The loop.** Each unit follows the CLAUDE.md loop:
     - **Part A:** the Rust commands and the pure TypeScript logic, with tests. No component.
     - **STOP.**
     - **Part B:** the React components and their wiring, with the live WebKitGTK gate.
   - **Implementers.** M4a Part A runs on `opus`, because it adds a counter on the tool-call path
     and a bulk cancel through the poller. The other parts run on `sonnet` unless the verifier marks
     one high-risk.
   - **Controls.** Every listed control must turn its unit's suite red.
   - **The deny rule.** Anton adds **this repository's** `.claude/settings.json` deny rule on
     `mcp__orcastudio__*` himself, before M5 ("Honest limits"; M0 amendment, item 8). It is not part
     of M4. The research folder is where Claude must be able to use the tools.
2. **The read count (decided by Anton).** *(B7 amendment, 2026-12-10, item 12: twenty-two tools,
   still sixteen reads.)* This carries out the M3 amendment's deferral (item 1) and
   adds a running total.
   - **What counts.** Every call `call_tool` admits, meaning after its permit is taken, to one of
     decision 7's twelve `read` tools *(sixteen since the W1-M amendment)*: the eleven read tools, `get_grant` among them, plus
     `wait_for_jobs`. A call that then fails argument parsing still counts.
   - **What does not count.**
     - A call refused "busy" before admission.
     - An unknown tool.
     - A write tool (`create_job`, `cancel_job`, `create_group`). Those are audited instead (M3
       amendment, item 3).
   - **The classification table.** One table classifies every tool as read or write. A parity test
     pins it equal to the service's tool list, so a future tool cannot go uncounted silently.
   - **Per connection.**
     - Each live connection carries its count and a per-tool breakdown, in atomics in `ConnState`.
     - Counting takes no lock on the call path.
     - Each entry has a stable id, its accept ordinal, so entries map across status polls.
   - **"Since app start".** This is not a client "session" (decision 7).
     - **The ledger.** One lifecycle-level ledger lives outside the per-start `Registry`: an `Arc`
       behind its own leaf mutex. It holds the live connections' counter handles and the folded
       counts of the ones that ended.
     - **When a connection enters it.** At admission: right after `Registry::register` succeeds and
       before its service is spawned.
     - **When a connection is folded.** After its `drain()`, once no permit can be taken. Adding it to
       the folded counts and removing its live entry happen under that one leaf mutex, and the status
       snapshot takes the same mutex. So the snapshot sees every count exactly once.
     - **The displayed figure.** folded + live.
     - **Lifetime.** It survives a switch-off and switch-on. It is lost when the process ends
       (decision 9).
     - **Scope.** It covers this instance only. When this instance does not serve, the display says
       so; it does not show 0 as a fact.
     - **A closing connection.** One whose transport has closed but which is still draining shows as
       "closing".
   - **Where it shows.** `mcp_status` gains `reads`: the total since app start, and one entry per
     live or closing connection (id, state, count, per-tool breakdown).
   - **The status read.** `mcp_status` never takes the lifecycle transitions mutex (M2 amendment,
     item 6). For the reads it takes only the ledger's leaf mutex, which no handler holds across an
     `.await`.
   - **Lock nesting.** Nothing else is locked while the ledger mutex is held. `status()` takes it
     alone, after it has released the facts clone, and never together with `DbState`.
3. **"Cancel Claude's jobs" is a Rust command (decided by Anton).**
   - **The selection.** `mcp_cancel_claude_jobs()` selects, under one lock, every job with
     `origin = 'mcp'` whose status is `queued`, `running` or `cancelling` (decision 5). It never
     selects a draft or a `user` job.
   - **The order.** It cancels the selected `queued` jobs before the `running` ones. Otherwise a freed
     local slot would start a queued `mcp` job only to kill it.
   - **Each job.** Each one goes through the same per-job body as the `cancel_job` command:
     `with_poller` + `cancel_job_core` + `dispatch_cancel` on the blocking pool. That body is
     extracted so the two cannot drift.
   - **What it returns.**
     - One result per job, as `{job_id, result}` or `{job_id, error}`. The command defines this
       shape itself; it is not serde's `Ok`/`Err`.
     - The number of charged drafts in step B it skipped (`mcp_state = 'submitting'`).
   - **The count for the dialog.** A synchronous read command, `mcp_claude_jobs_summary()`, returns
     `{to_cancel, submitting}`. It uses the same SQL predicate as the cancel, plus the count of
     submitting drafts. TypeScript does not re-implement the filter.
   - **The confirm.** It states the count and says: "drafts Claude is still submitting (not yet
     queued), and any it creates later, are not cancelled — revoke the grant to stop new ones"
     (wording made precise in M4a Part B: a job already queued by step C is cancelled even while its
     `mcp_state` still reads `submitting`, so "jobs being submitted right now" overstated what is
     skipped).
   - **During the call.** The button shows "Cancelling N…" until the answer arrives. Remote
     deliveries make ssh calls, so this can take minutes.
   - **No audit.** It is Anton's action. The audit records Claude's dispositions (M3 amendment, item
     3).
4. **The audit view.**
   - **The command.** `mcp_list_audit(before_id: Option<i64>, limit: Option<u32>)` is synchronous, like
     the grant commands.
     - Newest first, with keyset paging on `id`.
     - `limit` defaults to 50. Zero is clamped to 1, and anything above 200 to 200.
   - **Why keyset paging is correct.** `mcp_audit.id` is an `INTEGER PRIMARY KEY` and no code deletes
     an audit row, so ids are monotonic. A future purge would need `AUTOINCREMENT`.
   - **Each row.**
     - `args` is clipped to 1,024 characters and marked when clipped. `mcp_audit_row(id)` returns the
       full text on demand. That command is synchronous and returns the whole row; its `args` is
       bounded at 8,192 characters by the v24 CHECK, and an unknown id is `NotFound`.
     - `reasons` is parsed into `[{row, message}]`.
   - **Unreadable `reasons`.** It is shown as "reasons unreadable" together with its raw text, cut to
     1,024 characters, and it never fails the page. This deliberately differs from the rule-#9 error
     of `audit_rows_conn`, which stays test-only.
   - **Worst case of a page**, as JSON serialised by serde_json (Tauri's IPC framing is not counted):
     - with ASCII text, about 200 × (1,024 chars of args + 20 × 400 B of reasons) ≈ 2 MB;
     - at the bound, ≈ 3.2 MB. Only `args` scales, at up to 6 bytes per character. Each reason's
       message and row are already clipped to 400 and 40 serialised bytes (`bounded_reasons` →
       `tools::clip`), so a row is ≈ 16 KB at most.

     This is accepted. The MCP 40,000-byte cap does not apply: this is IPC, not MCP.
   - **The view.**
     - A table of time (local, through `formatLaptopUtc`), tool, disposition, job, reasons and args
       (collapsed).
     - "Load older" for older rows; "Refresh" reloads the newest page.
     - No filters in M4.
5. **The grant editor (the expiry decided by Anton).**
   - **Targets.** Checkboxes for "local" and for each server profile.
   - **Levels.** A list. A level is added in one of two ways:
     - by pasting a `!` line, with an optional solvation block (decision 5);
     - with "this job's level", a picker of finished jobs that calls `mcp_level_from_job`.

     The core refuses a bad level. The UI shows its error and does not re-implement the grammar.
   - **`max_jobs` and `max_in_flight`.** Integers ≥ 1, defaulting to 5 and 1.
   - **The expiry.**
     - **Presets:** 1 h, 8 h (the default), 24 h and 7 days, computed at Create. The form shows "8 h
       from Create" and the local time it gives.
     - **A custom local date and time.** A strict regex splits the input's value into its components,
       and a pure helper builds the instant from them (`new Date(y, m-1, d, h, min)`); never
       `new Date(string)`. A WebKitGTK that renders the input as plain text therefore fails safe. The
       helper then converts the instant to the UTC `YYYY-MM-DD HH:MM:SS` text that `mcp_create_grant`
       takes.
     - **The round-trip check (rule #9).** A local time that does not read back the same is refused:
       "does not exist — DST".
     - **The fall-back hour.** The resulting time is shown with its UTC offset.
     - **Unmeasured (rule #10).** How WebKitGTK's `datetime-local` input behaves is settled at the
       M4a live gate. If the gate shows the input does not work, stop and bring it to Anton. How
       JavaScriptCore resolves a nonexistent or ambiguous local time needs no measurement: the
       round-trip refusal holds whatever the engine does, and the shown offset is honest whatever
       offset it picks. The gate still observes both. vitest runs V8.
       (Settled at the M4a live gate, 2026-11-22: WebKitGTK's `datetime-local` picker hangs; decided
       by Anton, the custom time is a text date + hour/minute selects, composed into the same strict
       helper. JavaScriptCore's choice of offset in the repeated hour was not recorded; by design none
       is needed: the shown offset is honest whatever offset the engine picks
       (`log.md`, the `[2026-11-21] feat | ADR-027 M4a Part B` entry, its 2026-11-22 live-gate bullet).)
   - **Replacing a grant.** Creating a grant revokes the active one (decision 5). Whether to confirm
     "this replaces the active grant" is decided from a fresh `mcp_get_grant` read at the click, not
     from the form's snapshot.
   - **Revoke.** It also confirms.
   - **The grant card.**
     - What it shows: the state, charged out of `max_jobs`, "in flight (all grants)" out of
       `max_in_flight` (decision 5 counts every grant), the local expiry, the targets and the levels.
     - It re-reads `mcp_get_grant` on the section's 5 s poll and on `job:status`.
6. **Jobs (M4b).**
   - **The TS `Job` type.** It gains these fields, all required, because every `Job` comes from
     `Job::COLUMNS`:
     - `origin: "user" | "mcp"`;
     - `mcp_reasons: string | null`;
     - `grant_id: string | null`;
     - `mcp_state: "submitting" | null`.
   - **The badge.** "Claude" in the status cell, for `origin = 'mcp'` only.
   - **The reasons of a PROPOSED job.** PROPOSED means `draft` and `origin = 'mcp'` and
     `grant_id IS NULL` and `mcp_state IS NULL`.
     - The row shows the first reason; the job detail shows the full list.
     - A pure helper parses them. Malformed JSON shows as "reasons unreadable" and never throws.
   - **Submitting** (an MCP draft's Run otherwise goes to its stored target: M4c amendment, item 3).
     On a job with `mcp_state = 'submitting'`, Run is replaced by a disabled "Claude
     is submitting". The `submit_job` refusal stays as the backstop.
     (decided by Anton, 2026-11-23) Delete is hidden for a submitting draft, and every job-delete
     command refuses while `mcp_state = 'submitting'`; a job stuck there after a crash becomes
     deletable once the reconciliation clears it.
     (decided by Anton, 2026-11-23, after the verifier) Delete is withheld for **any** job whose
     `mcp_state` is set, on the same predicate as the Rust refusal, so a terminal job a crash left
     flagged shows a muted note instead of a Delete that would fail. The refusal's message names both
     ways out ("…once Claude's create_job ends, or once MCP is on and reconciles it"). A Rust source
     pin (`job_delete_pin_tests`) keeps `delete_job_conn` the one place to guard: in the non-test
     sources it fails on a second `DELETE FROM jobs`, on `REPLACE INTO jobs` or `UPDATE OR REPLACE
     jobs`, and on a definition of `jobs` itself (`ALTER TABLE jobs`, `CREATE TABLE jobs`, at a word
     boundary: `jobs_archive` is another table) that carries `ON DELETE CASCADE`. It is lexical: it
     reads string literals (joining a `concat!`, and reading the file a production `include_str!` /
     `include_bytes!` names, binary ones lossily), after folding case, quotes and brackets, schema
     qualifiers (with or without whitespace around the dot), SQL comments and the whitespace
     escapes. **Not covered:** SQL assembled at run time or by another macro (`format!`,
     `stringify!`, a `+` join, a file read at run time); a char literal inside `concat!`; a letter
     written as a non-whitespace escape (`\x6a`, `\u{6a}`); a comment marker (`--`, `/*`) inside an
     SQL string value, which can hide a later delete in the same literal; a computed include path
     (refused on purpose: the pin fails rather than guess); a cascade defined on a table other than
     `jobs`; a delete from outside `src-tauri/src`; a migration that deletes jobs by other means (a
     migration is reviewed as one). **False positive:** the dot folding joins any `word . word`, so
     a prose string like "…delete from Settings. Jobs…" fails the pin (fail-safe); reword it.
7. **The groups refresh (M4b).** *(B7 amendment, 2026-12-10, item 9: four tools emit it, it means
   "the organization changed", and every group picker re-reads on it.)*
   - **The event.** The MCP `create_group` tool emits a payload-free `groups:changed` after its
     commit, and only after a successful insert.
     - **The path.** The service has no `AppHandle`, so the event goes through the emit seam it
       already carries: a `groups_changed()` method beside `AppEmit` (`server/wiring.rs`), with a
       recording fake for tests. It is emitted after the commit and after `DbState` is released,
       like the `job:status` emits.
     - **The listener.** The Jobs screen listens and reloads.
   - **What stays.** The app's own `create_group` command is unchanged, because its caller already
     reloads.
   - **The M3b live check.** It recorded the group appearing "without a reload", but its cause is not
     established. The Jobs screen reloads on mount, on any `job:status` (the cancel of `c21c1c0c` at
     14:51 UTC came after the group's creation at 12:23), and after Anton's own cancel, delete or
     move. The M4b log entry records this.
8. **Controls.**
   - **M4a:**
     - a read call not counted, or a write tool, a busy refusal or an unknown tool counted;
     - the read/write table diverging from the tool list;
     - a closed connection's reads lost from the total, or counted twice (live and folded);
     - `mcp_status` failing to return while another thread holds the lifecycle mutex, the gate's
       mutex, or every permit of a connection;
     - "Cancel Claude's jobs" touching a `user` job or a draft, cancelling a `running` job before a
       `queued` one, not routing through the shared per-job body, or not reporting the skipped
       `submitting` count;
     - its cancels running on the IPC thread or the async runtime;
     - the summary's predicate diverging from the command's;
     - an audit `limit` of 0 or above 200 honoured;
     - `args` over 1,024 characters not clipped, or clipped without its mark;
     - a row skipped or repeated at a page boundary;
     - unreadable `reasons` failing the page;
     - the expiry helper wrong under `TZ=Europe/Kyiv`, including across both DST changes;
     - a nonexistent local time accepted;
     - a time in the repeated (fall-back) hour shown without its offset;
     - the grant card not re-reading on the poll or on `job:status`;
     - Create without the replace confirmation while a fresh read shows an active grant.
   - **M4b:**
     - the badge on a `user` job;
     - Run enabled while `submitting`;
     - Delete offered for a submitting draft or for a terminal job that still carries `mcp_state`,
       or a job-delete command accepting one;
     - a second `DELETE FROM jobs`, a `REPLACE INTO jobs` or `UPDATE OR REPLACE jobs`, or a `jobs`
       definition with `ON DELETE CASCADE`, written in any of the forms the source pin folds (the
       limits are in item 6);
     - a submitting draft shown as PROPOSED;
     - malformed reasons throwing;
     - `create_group` over MCP not emitting `groups:changed`, or emitting it on a refused or failed
       insert;
     - the Jobs screen not reloading on it.
9. **The live gates (Part B, Anton on WebKitGTK).**
   - **M4a:**
     - create a grant with "this job's level", then with a custom expiry entered and shown (rule #10
       of item 5);
     - without Create, enter a time in the next spring-forward gap (refused) and one in the next
       fall-back hour (shown with its offset);
     - replace it, then revoke it;
     - "Cancel Claude's jobs" on a queued `mcp` job, while a `user` job stays untouched;
     - page through the audit view;
     - the read count moves with a `claude -p` session's reads and keeps them in the total after it
       disconnects.
   - **M4b:**
     - the badge;
     - a PROPOSED job's reasons;
     - "Claude is submitting" during a remote step B, with no Delete on that row (or on a terminal
       job that still carries `mcp_state`: a muted note instead), and "Delete selected" skipping it;
     - a group created over MCP appears while the Jobs screen stays open, with no navigation, no job
       transition and no click by Anton.
10. **Pages the units update** (accurate today, stale once the code lands):
    - `wiki/modules/mcp-server.md`: "The app's `create_group` command emits nothing, so neither does
      the tool" (M4b), the "No read count" paragraph (M4a), and "Not yet wired" (both);
    - the `McpStatus` type and its test fixtures (M4a);
    - `wiki/modules/tauri-core.md`, the MCP command list and the `McpStatus` fields (M4a);
    - `wiki/modules/groups-ui.md`, where `JobsScreen` owns the groups and loads `list_groups` on
      mount (M4b: the `groups:changed` listener);
    - `wiki/modules/frontend.md`, the `JobsScreen` description (M4b: the badge, the reasons and
      "Claude is submitting").

## Amendment (2026-11-23) — M4c: a proposal keeps its target

**Status:** Accepted (Anton, 2026-11-23).
- Anton decided two forks on 2026-11-23: the target is stored on the draft (item 2), and drafts from
  before v25 are not runnable (item 4).
- DESIGN round 1 was PASS WITH FINDINGS (6 MED, 8 LOW, 5 INFO), all applied.
- DESIGN round 2 was PASS WITH FINDINGS (2 MED, 6 LOW, 3 INFO), all applied.
- DESIGN round 3 (narrow) was PASS WITH FINDINGS (1 LOW), applied.

The decision text above stands, except where an item below says it replaces or qualifies a sentence.
The code anchors are at `7b6c3a5`.

**What this qualifies:**
- **ADR-024 o20.2** ("a run target is chosen only through Create & Run") and **o26.13.1** ("Create
  Job makes a draft that can only ever run locally"). An MCP draft is the exception: it runs on the
  target Claude asked for.
- **Decision 3's PROPOSED row** ("Anton, by pressing Run (the existing draft path)").
- **Decision 5's "When Anton runs a PROPOSED job"** and the **Consequences' "No change … to the UI's
  own Create/Run paths"**.
- **The M4 amendment, item 6** (Run for a draft).
- **Decision 7's tool table**, the `get_job` row (its field list gains `requested_target`).

Each of these carries a pointer here.

1. **The defect, found at the start of M5 (2026-11-23).** The research session asked for 9 GOAT
   jobs with `target` = the uni profile. All 9 came back PROPOSED (P1, a new species).
   - **The target is not stored.**
     - `create_job` fits `%maxcore` for the requested target (`mcp/create_job.rs`, `assemble_for` →
       `preflight::mcp_maxcore`, and `memory_verdict_for`) and writes it into the input.
     - The draft does not keep that target. Only `stamp_proposed` and `charge_in_tx` write
       `origin = 'mcp'`, and neither stores it.
     - The read tools' `target_profile_id` is `jobs.backend_id` (`mcp/tools/jobs.rs`), which only a
       remote submit writes.
   - **The Jobs screen cannot run it there.** The row's Run is `onOpenDetail(id, true)` with no target
     (`JobsScreen.tsx`). `App.openDetail` defaults `runTarget` to null, so the detail's auto-run
     submits `target: null`, which means local.
   - **The consequence.** Anton's only click would run a `%maxcore` fitted for uni (2300 MiB, read
     from the 9 drafts' stored inputs) with the local rank count. That is 8 ranks under the default
     Interactive preset (`cpu_presets.rs`; `wiki/orca/performance.md`) and 12 under Max throughput.
     The resulting `%maxcore` budget is about 18 GiB (or 27 GiB) on a 15 GB laptop
     (`performance.md`). `%maxcore` is a per-rank budget, not a measured footprint.
   - **The rule this sets.** A proposal must run where Claude assembled it, or not at all.
   - **What is already correct.** Step B of a SUBMITTED job already passes the same target that
     `%maxcore` was fitted for (`submit_charged_with`). The defect is in PROPOSED drafts, and in a
     SUBMITTED job turned PROPOSED by a step-C refund or the reconciliation.
2. **The target is stored (decided by Anton).**
   - **The column.** Schema v25 adds
     `jobs.mcp_target TEXT CHECK (mcp_target IS NULL OR (origin = 'mcp' AND mcp_target <> ''))`.
     - It follows the v20 form: a guarded ALTER (`column_exists`), and a CHECK that names only its
       own column and an earlier one (`origin`).
     - The v25 arm is gated on `target >= 25`, so a v24 fixture can be built with `migrate_to(conn, 24)`.
     - The column is not NOT NULL for `origin = 'mcp'`, because the existing rows stay NULL (item 4).
   - **The value.** It is `target_text` of the `Target` that step A classified: `local`, or a
     profile id the preflight found. An unknown profile is already `NotFound` in the preflight,
     before step A. (`target_text(&target_of(x)) == x` for every accepted `x`, so the stored text
     equals Claude's argument byte for byte; what the rule adds is that the profile existed.)
     *(Qualified by the W1-M amendment, item 7: a profile name is resolved to its id at argument
     parsing, so the stored text is the resolved `Target`'s `target_text`.)*
   - **Who writes it.** Step A writes it, inside the `BEGIN IMMEDIATE` transaction that inserts the
     job (`decide_with`'s insert, for both PROPOSED and SUBMITTED), from the same `Target` value that
     `%maxcore` was fitted for.
     - A REFUSED call inserts no job and writes nothing.
     - Nothing else writes the column. *(Qualified by the M4d amendment: the automatic retry copies it, and
       Anton's retarget rewrites it.)*
     - A step-C refund and the reconciliation leave it unchanged.
     - The unused `insert_proposed_conn` is removed, or takes the target. The test fixture
       `charge_and_insert_with` writes it too.
   - **No FK.** A deleted profile leaves the value as it is, and the run refuses (item 3). An FK with
     `ON DELETE CASCADE` on `jobs` would also trip the job-delete pin (M4 amendment, item 6).
3. **Run goes to the stored target.**
   - **The row's Run.** For a draft with `origin = 'mcp'` and a non-NULL `mcp_target`, the Run
     button passes the stored target through `onOpenDetail` to `openDetail(…, runTarget)`. The
     detail's auto-run submits it. The mapping is `local` → `target: null`, and a profile id is
     passed as is: `Backend::for_submit(Some("local"))` would look for an ssh profile named "local".
   - **The label.** The row reads "Run on <the profile's name>", or "Run locally" for `local`. The
     Jobs screen reads the server profiles in order to name the target.
   - **No other target is offered.** *(Qualified by the M4d amendment: "Change target…" moves the draft to
     another run target; the transitions re-check a mismatch, M4d item 6.)* There are two ways out:
     - delete the draft and ask Claude again;
     - use the detail's **New iteration**, which seeds New Job with the input as a **user** job that
       Anton targets. New Job's `%maxcore` (the seeded value, or the Run-on default if the builder
       replaces an untouched one) is judged for the chosen target by New Job's memory row. Which of
       the two it is gets checked at Anton's live gate.
   - **The order in the row's Run slot:**
     1. `submitting` (M4 amendment, item 6);
     2. a legacy draft (item 4) or a deleted profile: a note, and no Run;
     3. a stored profile that is not a run target (unverified, or its facts cleared by an edit):
        shown disabled, with the reason, as New Job's select does;
     4. "Run on <name>".
   - **The note for a deleted profile:** "its target profile was deleted — delete it and ask Claude
     again".
   - **The Rust backstop.** `submit_job` refuses an `origin = 'mcp'` draft whose requested target
     (`None` = local) differs from its `mcp_target`, with "Claude assembled this job for <target>; run
     it there, or delete it". It also refuses when the stored profile no longer exists.
     - The check runs under the same lock as `submittable_job_conn`'s read.
     - `mcp_target` is written once, in step A, so a check that passes stays true.
     - `autoRunRefusal` declines the legacy and mismatch cases on the UI side (it gains
       `runTarget`). A deleted profile is caught by Rust only: the detail does not load profiles.
   - **Who never reaches the refusal.**
     - Fan-out child submits (`target: null`: scan, 2D surface, NEB band, connectivity, re-opt) act
       on fresh **user** jobs, so the refusal never fires for them. *(ADR-024 o27: they now carry a chosen target, still on
       user jobs.)*
     - Retry and re-enqueue act on jobs that are no longer drafts.
   - **Window and reachability.** A stored server target outside its window, or unreachable, behaves
     like any remote submit today (ADR-024).
4. **Drafts from before v25 are not runnable (decided by Anton).** An `origin = 'mcp'` draft with
   `mcp_target` NULL does not record its target on the row. The audit row's `args` does, but there
   is no backfill.
   - **The row.** It offers no Run, and shows the note "assembled before targets were stored —
     delete it and ask Claude again".
   - **`submit_job`.** It refuses the draft with the same words.
   - **User drafts.** `origin = 'user'` drafts are unchanged.
5. **What Claude sees.**
   - **`requested_target`.** `get_job` and `list_jobs` gain `requested_target`, the stored
     `mcp_target`.
   - **Where Claude reads it.** `JobSummary` and `JobView` derive only `Serialize`, so their Rust doc
     comments never reach the client. What Claude reads is the tool description consts in
     `mcp/server/read_tools.rs` (`LIST_JOBS`, `GET_JOB`). Both gain the two meanings:
     - `requested_target`: "where Claude asked it to run: `local` or a profile id; null for a job
       Claude did not create, or one created before targets were stored (`origin = 'mcp'`; it
       cannot be run)";
     - `target_profile_id`: "the server profile it was submitted to; null = not submitted, or ran
       on this machine (see `remote_host`)".

     Today `LIST_JOBS` says only "target profile" and `GET_JOB` does not mention the target, which
     leaves an unsubmitted uni draft's `null` ambiguous. The Rust doc comments (`tools/jobs.rs`)
     are corrected too.
   - **No new tripwire.** The value is always `local` or an app-minted profile id, so the
     `list_jobs` rationale that ID fields need no tripwire covers it. The module page names the field
     there.
6. **One unit, M4c.**
   - **Part A** (implementer `opus`: a migration and a compute-shape guard):
     - the migration;
     - step A writes the target;
     - the `submit_job` refusals;
     - the read-tool field and its docs;
     - the TS `Job` field;
     - the pure helpers for the row's Run slot and the submit target.
   - **Part B:** the row's "Run on <name>", the notes, and the profile read. Anton's live gate follows.
   - **The real database.** Anton stops `tauri dev` and the database is backed up **before Part A
     is delegated**. Otherwise a running `tauri dev` would rebuild and migrate it to v25 during the
     work.
     - A v24 binary does not panic on a v25 database. It silently ignores `mcp_target` and has no
       backstop, so no pre-M4c build is run against the migrated database.
   - **Between Part A and Part B.** The old row's "Run locally" on a uni-targeted MCP draft is
     refused by `submit_job`. That fails closed.
7. **Controls.** Each must turn its unit's suite red:
   - **Writing the target:**
     - a PROPOSED or SUBMITTED MCP job not storing its target;
     - the target written outside step A's transaction;
     - the target written from a constant `Local` instead of the `Target` that `%maxcore` was
       fitted for;
     - a stored target that differs from the one `%maxcore` was fitted for: the stored input's
       `%maxcore` equals `mcp_maxcore(…, stored target)`. The test uses a **server** target whose
       facts give `mcp_maxcore(server) ≠ mcp_maxcore(local)`, so the equality cannot pass by
       coincidence;
     - a step-C refund or the reconciliation clearing it.
   - **The schema:**
     - a user row with `mcp_target` accepted;
     - an MCP row with `mcp_target = ''` accepted;
     - the migration not idempotent, or not guarded;
     - a v24 row changed by the v25 arm (a full-row compare).
   - **Submitting:**
     - an MCP draft run on a target other than its own accepted;
     - a legacy MCP draft accepted;
     - a draft whose profile was deleted accepted;
     - a user draft refused, or its Run changed.
   - **The UI:**
     - the Run click submitting with a target other than `mcp_target`;
     - the row offering "Run locally" for a uni-targeted MCP draft;
     - the deleted-profile row offering Run;
     - a legacy MCP draft's row offering Run;
     - a non-run-target profile's Run enabled.
   - **The read tools:**
     - `requested_target` not exposed;
     - a test on the `LIST_JOBS` and `GET_JOB` consts: either description saying null means this
       machine without "not submitted", either saying null means "not Claude's" without the
       legacy case, or either not naming `requested_target`.
8. **Pages the unit updates:**
   - `wiki/modules/mcp-server.md`: step A, the read tools, the sentence "the proposed draft keeps
     no target of its own: Anton chooses one at Run" (now false), and the list of ID fields in the
     tripwire paragraph.
   - `wiki/modules/tauri-core.md`: `submit_job`'s refusals, and the schema version list.
   - The schema notes in `db.rs`.
   - `wiki/modules/frontend.md`: the Jobs row ("Run locally for a draft"; "every other draft gets
     `run_locally`").
   - `wiki/modules/remote-jobs.md`: "a run target is chosen only through Create & Run".
   - The code comments `JobsScreen.tsx` (Run → detail) and `remote.ts` (`rowActions`: "a draft runs
     locally or is deleted").
   - **At acceptance** (in the commit that accepts this amendment): `ROADMAP.md` gains the M4c line
     and marks M5's precondition (Anton's `mcp__orcastudio__*` deny rule) done; `wiki/index.md`'s
     ADR-027 line names the amendment; `wiki/log.md` gains a `decision` entry.
9. **Accepted limits.**
   - **The stored target pins a profile id, not the host facts.** Editing the profile, or changing
     the local CPU preset, leaves the fitted `%maxcore` stale, as it does for any draft today. A
     remote submit still prints its memory notice.

## Amendment (2026-12-06) — W1-M: read tools the research run needed

**Status:** Accepted (Anton, 2026-12-06).
- Anton decided four forks on 2026-12-06: F1 a mass-weighted cosine (item 3; first decided as raw
  Cartesian, re-decided the same day on a measured fact found in Part A), F2 s-block contacts in a
  list of their own (item 2), F3 a Rust port of the ensemble weighting (item 5), F4 refuse when the
  GOAT unit check cannot run (item 5). F5 (item 2's radii) is the orchestrator's: a separate
  perception table, leaving the SOLVATOR post-condition's table as it is (round-2 R1, option a).
- DESIGN round 1 was PASS WITH FINDINGS (2 HIGH, 7 MED, 8 LOW, 5 INFO), all applied.
- DESIGN round 2 was PASS WITH FINDINGS (5 MED, 7 LOW, 1 INFO), all applied.
- DESIGN round 3 (narrow) was PASS WITH FINDINGS (2 MED, 1 LOW, 1 cosmetic), all applied.
- **Revision 1 (2026-12-06, after Part A):** F1 re-decided by Anton (mass-weighted), and four
  precisions from implementing the cores (items 2, 3, 7, marked "rev. 1"). DESIGN (narrow) on it was
  PASS WITH FINDINGS (2 MED, 6 LOW), all applied; V3 (`share_on_atoms` mass-weighted) decided by
  Anton. **Revision 1 accepted by Anton, 2026-12-06.**

The decision text above stands, except where an item below says it qualifies a sentence. The code
anchors are at `998fe20`. **What this qualifies** (each carries a pointer here on acceptance):
- **Decision 7's tool table:** four new read rows (`compare_geometry`, `get_mode`, `list_molecules`,
  `get_goat_ensemble`) and five changed rows (`get_results`, `read_output`, `get_grant`,
  `list_groups`, `create_job`).
- **The M4 amendment, item 2** ("decision 7's twelve read tools"): there are now sixteen read tools,
  nineteen tools in all (twenty-two since the B7 amendment, item 12); the new reads take the first `READ_TOOL_COUNT` slots of `TOOL_KINDS`
  (`mcp/server/reads.rs`). The stale counts in `reads.rs`, `reads_tests.rs`, `server/mod.rs`,
  `read_tools.rs`, `service.rs` and `wiki/modules/mcp-server.md` are corrected in the same change.
- **The M2 amendment, item 7** (the result cap): unchanged, and every new tool is sized to it.
- **The M4c amendment, item 2** (the stored target equals Claude's argument byte for byte): see item 7.
- **The single-Boltzmann rule** (`src/scene/ensemble.ts` doc comment,
  `wiki/modules/conformer-reoptimization.md`): see item 5.

Nothing here is a write. Every new tool reads stored results, job-dir artifacts or the `molecules`
table, and returns **measurements, not verdicts**; ADR-028 (the Scientific Validator, to be written)
reuses their cores for its structure-equivalence and reaction-mode checks. The invariants of
decisions 4–6 are untouched: the agent never writes coordinates, never sets charge or multiplicity,
and gets no new source-reference form. `atoms`, `groups` and `compare_to` select over data the tool
reads; none reaches an input, so none is an ADR-014 (1a) constant. The geometry operations (B1–B3,
B14) are ADR-029 (to be written), wave 3.

1. **Why (measured, not assumed).** The sultone research run drove 585 `mcp` jobs (M5 journal,
   `m5-metrics-journal.md`, entry 1). Each item below replaced an orchestrator script outside the app
   or a database read Anton had to allow. The letters are the research handoff's (`log.md`,
   2026-12-05 session entry):
   - B4: a wrong-source job (`6bd3659a…` used instead of `d316e31a…`) and a missed MeO–S bond were
     found only by a coordinate-comparison script.
   - B5: a mode's composition by fragment, and |cos| between the modes of two jobs, were scripted from
     `.hess`.
   - B6: `molecule:<name>` is not a reference form, and ids are not shown anywhere the agent can read.
   - B9: GOAT ensemble energies were grepped from `input.finalensemble.xyz`.
   - A11: `read_output` search keeps only the first 500 matches from the start of the file, so the
     second NORMAL MODES block was unreachable.
   - A12: `get_grant` times carry no zone; a duplicate-name check over 114 groups needs several
     `list_groups` pages; `create_job.target` takes only a profile id.
2. **`compare_geometry(a, b, atoms?)` — new read.** `a` and `b` are source references of decision 4,
   resolved by the same readers as `get_geometry`, so lengths are Å by construction (rule #11).
   - **Atoms compared.** Without `atoms`, both must have the same atom count and element sequence,
     else the refusal names the first mismatch and suggests `atoms`. With `atoms` (0-based indices,
     distinct, in range in both), the elements at those indices must agree in order (e.g. the solute
     prefix of a SOLVATOR cluster against its source). No permutation search: symmetric permutations
     stay with ADR-028.
   - **Superposition.** Unweighted least-squares superposition over the compared atoms (rotation +
     translation) by Horn's quaternion method — a proper rotation by construction, no sign
     correction — pure Rust with no new dependency. Runtime post-conditions (rule #9): RᵀR = I and
     det R = +1 within 1e-9; the RMSD recomputed from the applied transform equals the closed-form
     value within 1e-8 Å plus the closed form's own round-off floor √(64 ε Σ|x|² / n), where x are the
     coordinates **centred** on each structure's compared-atom centroid, summed over both structures
     (rev. 1: on an exact 20-atom copy the closed form alone is ≈ 5e-8 Å off; the floor is
     ≈ 1.2e-7 × rms(Å), so a rotation error it could hide is ≲ 3e-4 rad at RMSD ≈ 1 Å, far less near 0, a cosine shift ≈ 1e-7). The
     controls: a mirror image must not superpose, and a 0.01 rad perturbation of R must go red.
     A degenerate set (fewer than 3 atoms, collinear, or a degenerate top eigenvalue) still gets an
     RMSD, flagged `rotation_determined: false`. Non-finite or coincident coordinates go through
     `measure`'s refusals (`COINCIDENT_ANG`). Cross-checked against numpy on fixtures, reusing
     `sidecar/probes/hess_frame_kabsch.py` as the reference, and against a rotated-and-translated
     copy (RMSD 0).
   - **Returns:** `atom_count`, `rmsd_ang`, `rotation_determined`, `max_abs_distance_delta_ang` over
     all compared pairs (alignment-free) with the pair attaining it (`pair_indices`), and four lists
     of changed pairs: `bonds_formed`, `bonds_broken`, `cation_contacts_formed`,
     `cation_contacts_broken`.
   - **Perception (F5, orchestrator; round-2 R1 option a):** bonded iff d < 1.2·(r_a + r_b), with r
     from a new `parse::elements::perception_radius_angstrom` — Cordero single-bond radii, every entry
     of `src/scene/covalent-radii.ts`'s single-bond table, with a parity test over all TS symbols
     (identity with the sidecar's ASE radii is **not** claimed). `covalent_radius_angstrom` keeps its
     deliberate main-group scope, so SOLVATOR check 4 and its measured [0.6, 1.3] band are unchanged.
     A pair with an element absent from the perception table is skipped and counted in
     `unperceived_pair_count`.
   - **s-block contacts (F2, Anton):** a pair with an s-block end (`CATION_ELEMENTS` of
     `src/viewer/bond-display.ts`, a Rust copy with a parity test) goes to
     `cation_contacts_formed` / `cation_contacts_broken`, not to `bonds_formed` / `bonds_broken`; in
     the sultone system every K⁺···O under 3.23 Å would otherwise flood the bond lists.
   - An entry is `{atom_a_index, atom_b_index, distance_a_ang, distance_b_ang, threshold_ang}`, the
     distances rounded to 4 decimals; each list is ordered by |Δd| descending, at most 50 entries,
     with its full `_count`. The cap test fills all four lists at 600 atoms.
   - Refused above `GEOMETRY_MAX_ATOMS` (600) **compared** atoms (rev. 1): `compare_geometry` reads its
     sources without `get_geometry`'s whole-source cap, so a larger source (a big SOLVATOR cluster)
     can be compared through `atoms`; an `atoms` list longer than 600 is refused before any work.
3. **`get_mode(source, mode_index, groups?, include_vector?, compare_to?)` — new read.** `source` is
   `job:<id>` with parsed results that hold normal modes.
   - **`mode_index`** is the index into `.hess` `$vibrational_frequencies` and the output's frequency
     list, which include the trans/rot zero modes (`parse-sources.md`, measured `6: -33.66`). It is
     column `mode_index` of the row-major `normal_modes`. An index whose frequency is exactly 0 (a
     trans/rot mode: 6, 5 for linear, 3 for one atom) is refused. **`get_results` (changed row) adds
     `imaginary_mode_indices`**, so the agent never guesses the index.
   - **Post-conditions (rule #9):** `normal_modes.len() == n_modes²`, `n_modes == 3 · atom_count`,
     Σ v² over 3N within 1e-6 of 1 (the measured normalization), else refused.
   - **Returns:** `frequency_cm1`; per-atom shares of the squared norm (Σ = 1, asserted) — the atoms
     with share ≥ 0.001, sorted descending, at most 100, plus `omitted_share`; for each `groups` entry
     (a list of distinct in-range 0-based indices; groups may overlap; at most 20) its `share`, in the
     order given, the indices not echoed. Each per-atom entry is `{atom_index, share}`. The
     displacement vector (Cartesian, not mass-weighted — the `.hess` convention, `parse-sources.md`)
     only when `include_vector: true`, as `[[x, y, z] …]` rounded to 6 decimals (dimensionless).
   - **`compare_to: {source, mode_index, atoms?}` (F1, Anton: mass-weighted — rev. 1).** `abs_cos`
     over the compared atoms (all if absent; item 2's element-sequence rule), in **mass-weighted**
     coordinates: each Cartesian component of a mode is multiplied by √m of its atom before the
     cosine. Why (measured 2026-12-06, `parse-sources.md`): `.hess` columns are Cartesian
     displacements, each normalised (norm 1.000000), i.e. x_k ∝ M^-½ l_k, so M^½ x_k ∝ the
     orthonormal mass-weighted eigenvector l_k. Raw, two *different* modes of the same job are not
     orthogonal (max |cos| 0.618 on the saddle fixture, 0.729 on ethane; saddle modes 6/7: 0.239);
     mass-weighted they are (max 1.2e-11 and 8.0e-12). Only there does an unrelated pair read ≈ 0 and
     the same mode 1. The masses are ORCA's own, from the `.hess` `$atoms` block (`SYM mass x y z`),
     read at call time, outside the DB lock: the size-capped `.hess` reader is extended to return
     them (today it skips the column, `parse/hess.rs`), finite and > 0, with the elements equal to the
     stored `frequencies.elements` (rule #9); its doc comment is updated. No mass unit needs
     determining: the cosine is invariant under a common scale of the masses. A missing `.hess`
     refuses the cosine by name. **Post-condition (rule #9), for each job:** `mode_index` against
     every other non-zero-frequency mode has mass-weighted |cos| < 1e-6 (measured ≤ 1.2e-11; 0.87
     with permuted masses); with fewer than two vibrational modes the check cannot run and
     `compare_to` is refused. Negative control: unit masses → red on the saddle. Per-atom and group
     shares stay Cartesian (they describe where the displacement is). The mode vectors are in the
     `.hess` frame, which is `final_geometry` plus a pure translation (`parse-sources.md`, the
     unit-3.12 gate). Jobs outside that measurement are refused by the input's own tokens, no
     measurement needed to refuse: any NEB variant (`input_has_neb`, `!` lines), and `UseSym` as a
     case-insensitive whole token on any line outside `#` comments, without parsing `%` blocks (a
     refusal guard may over-flag, never miss; whether `%sym` admits sub-blocks is unmeasured;
     `wiki/orca/usesym-atom-order.md`: UseSym reorients). The second job's
     `final_geometry` is superposed on the first over the compared atoms (item 2's core, after
     asserting `frequencies.elements == final_geometry.elements` for both), its mode vector is rotated
     by the same R, and the cosine ignores sign. Returned next to `abs_cos`: the alignment
     `rmsd_ang`, `rotation_determined` (`false` → `abs_cos` refused), and each mode's
     `share_on_atoms` — its squared norm on the compared atoms in the **same mass-weighted metric as
     `abs_cos`** (V3, Anton, 2026-12-06) — so a mode living mostly outside them —
     e.g. on the DMF of a cluster — is visible as such. Projecting the solute's rigid-body motion out
     of a cluster subvector is decided after a real comparison, not now.
   - **Size:** the source is refused above `GEOMETRY_MAX_ATOMS` (600) atoms (the per-atom shares and
     the vector cover the whole source), and so are more than 600 compared atoms; the worst-case
     result is tested at 600 (estimated ≈ 27 KB, under `RESULT_CAP_BYTES`). Frequencies exist only up
     to roughly 200 atoms anyway (the 16 MB `.hess` cap; ~23 bytes per value measured on 19 atoms —
     an estimate, not a measurement).
   - **Limit stated:** for near-degenerate modes one mode-to-mode |cos| can be low although the
     physics is the same.
4. **`list_molecules(name_contains?, offset?, limit?)` — new read.** Rows: `id`, name (clipped by
   `clip` to 120 bytes, `name_truncated`), charge, multiplicity with its source (a reagent's reads
   "stored default 1", `create_reagent_conn`), `atom_count` and formula derived from the stored xyz
   (rule #9; not the `formula` column, which reagents leave empty; clipped to 32 bytes,
   `formula_truncated`), created time (`_utc`), and `is_reagent`. Reagents are included (the Tauri
   list excludes them; the agent needs them as `molecule:<id>`, which stays P1 under decision 4, so
   nothing becomes cheaper to spend). Default page 50, max 80 (round-3 N1: 100 worst-case rows exceed
   the cap), with a largest-page test as in `groups_tests` (escape-heavy 120-byte names, the longest
   formula); `name_contains` with `%` and `_` escaped. `molecule:<name>` stays **not** a reference
   form: names are not unique (`db.rs`). Molecule names now leave the machine (decision 9), the same
   class as the job titles `list_jobs` already exposes.
5. **`get_goat_ensemble(job_id, offset?, limit?)` — new read.** For a terminal-success job whose
   input passes `input_is_goat` (the router's own test; `debugging/017` keeps it `completed`). Member
   index k is the same index `job:<id>/goat:<k>` resolves (a parity test on one fixture). Returns,
   per member: `energy_eh`, `delta_e_kcal_mol` against member 0, `boltzmann_weight_electronic` at
   298.15 K (named so it is not read as a free-energy population), the member's `converged` flag
   (from the comment, `goat.md`) and ORCA's `degeneracy_count` from the table; plus the job's method
   level (the input's `!` line, clipped by `clip` to 120 bytes), so an xTB-level ΔE is not read as
   DFT. **No coordinates.** Paged: default and max 200 members, with `next_offset` (the stored
   ensembles reach 240 members). ΔE and the weights are computed over the whole ensemble before
   paging; the unit check runs on every page.
   - **Rule #11 (F4, Anton: refuse when the check cannot run).** The comment energy's unit is checked
     on every call against `output.out`'s "Final ensemble info" block (header, row and terminator
     regexes recorded in `goat.md`; measured on 28 xTB-level GOAT dirs, 2026-12-06: Eh, the ratio
     E₀(comment) / E(`Lowest energy conformer`) = 1.0000000). The block is streamed and the scan
     stops after it (rule #5). Checks: table rows = xyz frames; k contiguous from 0;
     |E₀ − `Lowest energy conformer … Eh`| ≤ 1e-6 Eh; for every row |ΔE_comment − ΔE_table| ≤ 0.001
     kcal/mol (twice the observed 0.0005, the print rounding). A ratio near 627.5, 1/627.5, 2625.5 or
     27.21 is named as a unit failure; any other failure, no block, or no `output.out` → refused with
     the reason, never served unchecked. A DFT-level GOAT is unmeasured: its first real run is checked
     by this same block, and a layout the regexes do not match is refused, not guessed; its first
     pass gets a `probe` log line and updates `goat.md`.
   - **Post-conditions:** comment energies non-decreasing (degenerate conformers may tie; measured in
     `goat.md`), else refused, so member 0 is the lowest. A member with no finite comment energy fails
     the row check, so the call is refused (honest-or-absent; no partial ensemble). When every
     `degeneracy_count` is 1, the ported weights equal ORCA's "Final ensemble info" `% total` within
     0.01 percentage points (twice the 0.005 print rounding; measured 2026-12-06 over the 28 stored
     xTB-level dirs, 793 rows, max 0.00498, every degeneracy 1) — an external cross-check, not only TS
     parity. When any degeneracy is > 1 (none in the 28 dirs) that check is skipped and the
     electronic weight is served as defined; whether to fold degeneracy in is a chemistry question
     left for when it occurs.
   - **The single-Boltzmann rule is qualified (F3, Anton).** The ΔE and weights are a Rust port of
     `deltaEKcal` / `boltzmannWeights` (`src/scene/ensemble.ts`), with a parity test on the same
     fixture; the Hartree→kcal factor is one Rust constant, parity-tested against `src/units.ts`
     (627.5094740631). The `ensemble.ts` doc comment and `conformer-reoptimization.md` are updated in
     the same change: two implementations, held equal by the parity test. The probe found Eh
     (`goat.md`, 2026-12-06), so `ensemble.ts` and the GOAT panel stand.
   - File I/O (the ensemble, `output.out`) stays outside the DB lock, as in `read_output`.
6. **`read_output` search (changed row).** `SearchOptions` gains `skip` (0 for the UI, which is
   unchanged); the scan counts **all** matches and keeps those in `skip … skip+limit`. Still streaming
   (rule #5) and under the cap. `kept_match_count` and its tool-description text are redefined
   accordingly, `next_offset` is present iff `end < total`, and `mcp-server.md`'s "keeps the first
   500" line is corrected.
7. **Small changes (changed rows).**
   - `get_grant`: the times are emitted as RFC 3339 (`YYYY-MM-DDTHH:MM:SSZ`; the stored values are
     UTC and `check_utc_text` is unchanged) — deliberately unlike the other tools' `_utc` keys, because
     the grant's expiry is the one time the research session compares with its own clock — and
     `expires_in_s` is added — null unless the grant is
     active, computed from the same `now_utc_conn` read as the status.
   - `list_groups` *(B7 amendment, 2026-12-10, item 10: the page becomes 50; `path`, `project`,
     `path_contains` added)*: gains `name_contains` and `name_equals` (an exact match, for the duplicate check in
     one call). The page stays at `GROUPS_MAX` = 100 (the M2 cap; the largest-page test unchanged).
   - `create_job.target` (a write tool's argument, not a new capability): resolved once, at argument
     parsing, into a `Target`, in this order — `local`; an exact profile id; then a byte-exact name
     matching exactly one profile. A name equal to `local` or to any profile id, or matching 0 or ≥ 2
     profiles, is refused by name. Rev. 1: a text that would resolve as `local` or as an id is also
     refused when another profile is named with that text (otherwise the rule above is dead under
     plain precedence); so a profile named `local` blocks the `local` target until it is renamed, and
     the refusal names the conflicting profile id and says so. Nothing downstream (preflight, the grant check, step A,
     `mcp_target`) sees the name: `mcp_target` stores the resolved id. **This qualifies the M4c
     amendment, item 2's byte-for-byte sentence**: the stored text is the `target_text` of the
     resolved `Target` that `%maxcore` was fitted for, which keeps its guarantee. The audit `args`
     keep the raw argument; the response names the resolved id. `memory_estimate.target` uses the
     same resolver. A target text the resolver refuses is an argument error before classification,
     so — like every argument error (the M3 amendment, item 3) — it writes no audit row.
8. **Field names follow the unit convention** of `tools/mod.rs` and the walk in
   `tools/test_support.rs`: `atom_count`, `rmsd_ang`, `max_abs_distance_delta_ang`, `distance_*_ang`,
   `threshold_ang`, `mode_index`, `frequency_cm1`, `energy_eh`, `delta_e_kcal_mol` (`_kcal_mol` added
   to `UNIT_SUFFIXES`), `expires_in_s`; every index field ends in `_index` / `_indices`
   (`atom_a_index`, `atom_index`, `member_index`, `pair_indices`), never a bare `[i, j]`. The walk's
   allowlist matches exact keys, so each test names its dimensionless keys explicitly: `abs_cos`,
   `share`, `omitted_share`, `share_on_atoms`, `boltzmann_weight_electronic`, the vector's key, and
   `charge`, `multiplicity`, `offset`, `limit`, `next_offset` as in `jobs_tests`. Every
   new argument gets a row in `mcp-server.md`'s argument-bounds table.
9. **Not in this amendment.**
   - **B10, live output of a remote running job.** A read tool would open ssh on demand
     (`poll_log_remote`): a new kind of side effect for a read (network, latency, decision 8's
     window), and not live-gateable while uni is down. It moves to the A7 unit (the collect timeout),
     when uni is back; ROADMAP's wave-1 line is corrected.
   - **B7 (move/rename via MCP)** is a write: wave 2, its own amendment (scoped by
     [ADR-030](adr-030-organization-workspace.md) §7). **B8** (the allowlist by
     grant): only on the M5 journal's metrics.
10. **Checks the implementation owes (each with a negative control):** RMSD 0 on a rotated copy and a
    numpy-matched value on a real pair; the rotation post-conditions; the element-sequence refusal; the
    alignment applied before the cosine (a rotated copy of the same job gives `abs_cos` 1, and without
    the rotation it does not); the zero-mode and normalization refusals; per-atom shares summing to 1;
    `cation_contacts_*` separated from the bond lists; the GOAT unit check failing loudly on a
    deliberately mis-scaled comment energy, and refusing without `output.out`; the Rust/TS parity
    tests (radii, cations, Boltzmann, kcal factor); the search window reaching a match past the 500th;
    the `target` resolver's refusals; `TOOL_KINDS` and the read-count parity test updated; every
    result at or under `RESULT_CAP_BYTES` (40,000 UTF-8 bytes, M2 amendment item 7) at each tool's own
    atom cap and largest page.
11. **Acceptance.** On acceptance the decision-7 table rows, the M4 / M2 / M4c amendment sentences
    and `TOOL_KINDS` carry a pointer here; `wiki/modules/mcp-server.md` describes the tools (present
    tense); `wiki/log.md` gains a `decision` entry; ROADMAP's wave-1 line names W1-M and moves B10 to
    A7.

## Amendment (2026-12-10) — B7: organization writes (scoped by ADR-030 §7)

**Status:** Accepted (Anton, 2026-12-10), with the orchestrator's reading of ADR-030 §7 that a project
is not renamed by the agent (item 2). Anton decided forks F1–F4 on 2026-12-10, each the orchestrator's
lean: F1 any job, F2 the project boundary stays his, F3 the picker's search rule, F4 one audit row per
moved job.
- DESIGN round 1: PASS WITH FINDINGS (0 HIGH, 6 MED, 6 LOW, 1 INFO), all applied. Two were forks,
  decided by Anton the same day, each the orchestrator's lean: F5 name the two-call route across
  projects (item 4), F6 every group picker re-reads on `groups:changed` (item 9).
- DESIGN round 2 (narrow): PASS WITH FINDINGS (0 HIGH, 4 MED, 4 LOW), all applied.

The decision text above stands, except where an item below says it qualifies a sentence. The code
anchors are at `ef33e27`. Scope: [ADR-030](adr-030-organization-workspace.md) §7 (accepted with the
orchestrator's lean F7, 2026-12-07). Implementation is ADR-030 unit U4. **What this qualifies** (each
carries a pointer here on acceptance):
- **Decision 7's tool table:** three new write rows (`move_jobs`, `rename_group`, `move_group`) and
  three changed rows (`create_group`, `list_groups`, `create_job`).
- **Decision 7's "Not exposed in Stage 1: delete, rename and retry":** a group's rename is exposed now
  (item 5). A job's delete, rename and retry, and any group delete, stay unexposed.
- **The M3 amendment, item 1** (`create_group`: "an optional `parent_id`"): `parent_id` becomes
  required (item 3).
- **The M4 amendment, item 7** (the groups refresh): three more tools emit `groups:changed`, the
  event means "the organization changed", and the group pickers listen too (item 9).
- **The M3 amendment, item 3** (what the audit records): the organization writes' rows and their
  policy refusals are added (item 8).
- **The W1-M amendment, item 7** (`list_groups`: "the page stays at `GROUPS_MAX` = 100"): the page
  becomes 50 (item 10).
- **The M4 amendment, item 2 / the W1-M amendment's count** ("sixteen read tools, nineteen tools in
  all"): sixteen reads, **twenty-two** tools (item 12).

1. **What this is, and what stays true.** Organization is metadata (ADR-019 Decision 0; ADR-030 §0). An
   agent that moves a job or renames a group writes no coordinates, charge or multiplicity, gets no new
   source-reference form, and spends nothing, so decisions 3–6 are untouched and **no grant is needed**
   (as for `create_group`, M3 amendment item 1). The new cores are the app's own
   (`commands/groups.rs`: `move_job_conn` `:167`, `rename_group_conn` `:99`, `move_group_conn` `:111`
   with its bounded cycle walk), made `pub(crate)` as `create_group_conn` already is; the Tauri
   commands are unchanged. **No new code path touches a file** (domain rule #3; ADR-030 §0): the units
   state it as a post-condition and grep for it. Why now (measured): the sultone run filed 585 `mcp`
   jobs into 116 groups, and every refile was Anton's hand (research handoff B7, `log.md` 2026-12-05).
2. **Projects stay Anton's (ADR-030 §1, §7).** A project is a root group (`parent_id IS NULL`). No
   agent write creates, removes, renames or dissolves one:
   - `create_group` requires `parent_id` (item 3), so it cannot make a root;
   - `move_group` takes a required, non-null `new_parent_id`, so it cannot make a root; and it refuses
     to move a group that **is** a root, which would turn a project into a folder (item 6);
   - `rename_group` refuses a root (item 5; this reads §7's "projects are Anton's" as covering the name,
     which §7 does not list — the orchestrator's reading, stated for Anton at acceptance);
   - there is no `delete_group`.

   **Post-condition (rule #9), in every write transaction of this amendment and in `create_group`'s:**
   the set of root ids read at the start of the transaction equals the set read just before commit;
   otherwise the transaction rolls back and the tool returns an internal error (no row, no emit). This
   is a tripwire over the cores above, not the guard itself — the guards are the refusals.
3. **`create_group` (changed row).** `parent_id` becomes a **required** string (1–64 bytes, as
   today's bound). Omitted, it is serde's "missing field `parent_id`" from the `Parameters` layer — an
   argument error before anything is read, with no row (M3 amendment, item 3); so the explanation
   lives in the tool description (item 11), and `check_args` keeps refusing an empty one, its message
   changed to "`parent_id` is empty: a group goes under an existing group; projects (top-level groups)
   are Anton's". **A behaviour change of an existing tool:** a client that omitted it to make a
   top-level group gets this error. The research folder's agent prompts are checked for that use when
   U4 lands (the sultone run created its roots by hand; to be confirmed by a grep of the audit:
   `create_group` rows whose `args` has `"parent_id":null`). Everything else of M3b stays (the insert
   and its row in one transaction, the trimmed name, `groups:changed` after commit).

   *Note (2026-12-10, U4 A1).* The audit grep refutes the premise "the sultone run created its roots by
   hand". On a copy of the pre-U3 backup, 5 of the 116 `create_group` rows have `"parent_id":null`. Two
   are live-check groups (rows 10 and 14). Three are sultone stage roots the **agent** created (rows 17,
   687 and 757: "Сультони · Етап 1 / 2 / 4 …"). Anton confirmed the item anyway: projects stay his, and
   `create_group` keeps requiring `parent_id`. An agent files a new stage as a sub-group of an existing
   project; Anton creates new projects in the UI.
4. **`move_jobs(job_ids, group_id)` — new write.**
   - **Arguments.** `job_ids`: 1–100 distinct ids, each 1–64 bytes. `group_id`: **required, nullable**
     — a group id (1–64 bytes), or an explicit `null` for "no group". An omitted `group_id` is an
     argument error, never "ungroup". Mechanism: the tool-args field is `Option<Option<String>>` with
     `#[serde(default, deserialize_with = …)]` (a helper that wraps any present value, `null`
     included, in `Some`), so absent = `None` → refused, `null` = `Some(None)`; the schema gets
     `group_id` into `required` with `type: ["string", "null"]` by a struct-level schemars transform
     (schemars 1.x, rmcp's), and a test asserts the published schema (control: drop the transform →
     `group_id` leaves `required` → red).
   - **Order, all in one `BEGIN IMMEDIATE` transaction** (the `create_group` pattern,
     `mcp/create_group.rs:89`): (a) the target group exists (unless `null`); (b) every job exists —
     the message puts the **missing count first**, then at most 5 missing ids, each cut by `clip` to
     40 bytes, so it fits `ToolError::refused`'s 600-byte cut (`tools/mod.rs:140`) even with 64-byte,
     escape-heavy ids; (c) F2's project check over every job (F1: no origin check); (d) for each
     job whose `group_id` differs from the target, `move_job_conn` and its audit row (F4); a job
     already there is listed `unchanged` and writes nothing; if **every** job is already there, the
     outcome is `"unchanged"` (no row, no emit), otherwise `"moved"`; (e) the post-conditions; (f) commit. **All or
     nothing:** any refusal in (a)–(c), and any error in (d) or (e), moves no job.
   - **Refusals and the result.** (a), (b) and the bounds are argument errors: a tool error, no row
     (M3 amendment, item 3). A **policy refusal** of (c) — the one class this amendment adds — is a
     successful result `{outcome: "refused", reasons}` (`cancel_job`'s precedent, the `Refused`
     variant of `cancel.rs:73`), and writes **one** `refused` row in the same `BEGIN IMMEDIATE`
     transaction, which then commits that row and nothing else (as `cancel_job`'s pre-check,
     `cancel.rs:113`): `job_id` NULL, `args` the whole call (≤ 100 × 67 + 80 ≈ 6.8 k characters, under
     the 8,192-character CHECK), `reasons` one per offending job — `{row: "project", message: "<job id>
     is in project <its root id>; the destination is in <the target's root id>"}`, at most 20 and a
     counted `"more"` (`bounded_reasons`), so jobs from several projects are each named with theirs.
     Anton sees in the audit view that the agent tried.
   - **Post-conditions (rule #9), before commit:** every named job's `group_id` equals the target
     (re-read: it fails if a move was skipped or went elsewhere); the root set (item 2).
   - **Returns** on success: `outcome: "moved"`, `group_id`, `group_path` and `group_path_truncated`
     (item 10's path, of the target; null for `null`), `group_subgroup_count` (the target's direct
     sub-groups — ADR-030 §2.4's warning, as a number: "the jobs sit beside them, not in them"; a
     warning, not a refusal), `moved` (`[{job_id, from_group_id}]`, in argument order), `unchanged`
     (`[job_id]`). Bounded: 100 entries of ≈ 105 bytes ≈ 11 KB, under the cap, tested at 100 ids.
   - **F1 — which jobs (decided by Anton, 2026-12-10: (a)).** (a) **any job, whatever its origin**:
     a move is metadata, reversible, and audited per job with its previous group (F4), and a study's
     leaves mix origins (Anton's own GOAT and re-ranking runs sit beside `mcp` jobs; a filter to `mcp`
     would leave half a leaf unmovable, which is what B7 asked to fix). Rejected: (b) only
     `origin = 'mcp'` jobs, as `cancel_job` — Anton would keep refiling his own jobs by hand. So (c)
     has no origin check.
   - **F2 — across projects (decided by Anton, 2026-12-10: (a)).** (a) **refuse a move that changes
     a filed item's project in one call**: a job (or group, item 6) whose current group lies in project
     A cannot go to a group of project B. Moving a job **from no group into a project**, and **to no
     group** (`null`, ADR-030 §7's "or none": un-filing, which is what `create_job` without `group_id`
     already produces), are allowed. Why: identical leaf names repeat by design (`b SP r2SCAN-3c
     (переранжування)` 16 times); the likeliest agent error is the right name in the wrong project, and
     an agent works inside one study. Rejected: (b) allow any destination and rely on the result's
     `group_path`. A project root is read by a bounded walk; a dangling parent or a cycle is an
     internal error, never a pass.
   - **F5 — the two-call route (decided by Anton, 2026-12-10, after DESIGN round 1: name it).** A job
     can still leave project A for project B in two calls (A → `null`, then `null` → B). F2 is a guard
     against the **one-call mistake**, not a wall: the two-call route is deliberate and leaves two audit
     rows per job, both naming the job. So the project boundary of **groups** is entirely Anton's (item
     2, item 6), and that of **jobs** is guarded against the likely error only. Rejected: refusing `null`
     for a job already in a project (it would narrow ADR-030 §7's "or none").
5. **`rename_group(group_id, name)` — new write.** `name`: `create_group`'s bounds and trimming (at
   most 200 characters as given, not blank after trimming; stored trimmed). Names stay non-unique
   (ADR-019); no duplicate check. In one transaction: the group exists (argument error otherwise); a
   root is a policy refusal (item 2), `{outcome: "refused", reasons}` with its `refused` row as in item
   4; a **trimmed** name equal to the stored one is `{outcome: "unchanged"}` — no write, no row, no
   emit;
   otherwise `rename_group_conn` and one audit row: NULL disposition, `args` = `{"group_id", "name",
   "previous_name"}`, each name cut by `clip` to `AUDIT_NAME_MAX_BYTES` (1,200 serialised bytes — all
   200 characters of any width, so a previous name the MCP bound could have written is kept whole and
   a rename is undoable by hand; a longer name, which the app's own `create_group_conn` /
   `rename_group_conn` allow (no length bound, `commands/groups.rs:69,99`), is clipped and marked
   `…`; the row stays under 8,192 characters; the constant, private today at `create_group.rs:38`,
   becomes `pub(crate)`), `reasons` = `{row: "group", message: "renamed <id>"}`.
   Post-conditions: the stored name equals the trimmed argument; the root set (item 2). Returns
   `outcome: "renamed"` and the group as stored (`group_id`, `name`, `path`, `path_truncated`).
6. **`move_group(group_id, new_parent_id)` — new write.** Both required strings (1–64 bytes); there is
   no `null` (item 2). In one transaction:
   - both exist — argument error otherwise;
   - a root `group_id` is a policy refusal ("<id> is a project; projects are Anton's");
   - a `new_parent_id` in another project is a policy refusal (F2) — both with the item-4 result and
     row;
   - **the cycle check runs in the MCP layer, before the core**: `new_parent_id` equal to `group_id`
     or a descendant of it (the bounded walk up from `new_parent_id`) is an argument error
     (`ToolError::refused`, no row) — not left to `move_group_conn`, whose refusals are
     `AppError::Backend` and would surface as internal errors (`from_app`); a walk that exceeds the
     group count (a corrupt chain) is an internal error;
   - `new_parent_id` equal to the current parent is `{outcome: "unchanged"}` — no write, no row, no
     emit;
   - otherwise `move_group_conn` (its own guard stays, as a second line) and one audit row: NULL
     disposition, `args` = `{"group_id", "new_parent_id", "previous_parent_id"}`, `reasons` =
     `{row: "group", message: "moved <id> from <old parent id> to <new parent id>"}`.

   Post-conditions: the moved group's parent equals `new_parent_id`; a bounded walk from it reaches a
   root; its root is the root it had before (F2); the root set (item 2). Returns `outcome: "moved"` and
   the group with its new `path`.
7. **The audit shape — F4 (decided by Anton, 2026-12-10: (a)).** `mcp_audit.job_id` is one column per
   row (v24), and no schema change is wanted.
   - (a) **one row per moved job**: tool `move_jobs`, NULL disposition, `job_id` = the job, `args` =
     `{"job_id", "group_id", "call_job_count"}` (the part of the call this row records, not the 100
     ids again), `reasons` = `{row: "moved", message: "from <old group id | none> to <new group id |
     none>"}`. So "what did Claude do to this job" stays one query by `job_id`, as for `create_job` and
     `cancel_job`, and every move carries its previous group (undo by hand). Cost: a 100-job move is
     100 rows (two pages of the audit view).
   - Rejected: (b) one row per call: `job_id` NULL, the ids in `args`, the previous groups in
     `reasons` — but `reasons` keeps at most 20 entries (`AUDIT_REASONS_MAX`), so the previous group of
     most jobs in a large move is lost.
   - A policy refusal writes one row per call (item 4); `rename_group` and `move_group` one row per
     change (items 5, 6).
8. **What is audited, and the race.** This **extends M3 item 3's list** of what the audit records:
   the organization writes' change rows (F4, items 5, 6) and their policy refusals (item 4). Argument
   errors, internal errors and `unchanged` outcomes write no row, as before. Every write runs under
   `DbState` like the app's own `move_job`, so an agent's write and Anton's are serialized; whichever
   commits last wins, and both are visible (the audit for the agent's, the UI for Anton's).
9. **`groups:changed` means "the organization changed" (F6, decided by Anton, 2026-12-10, after DESIGN
   round 1).** Each of the four group writes (`create_group` as today, and the three new tools) emits
   the payload-free `groups:changed` once, after its commit and after `DbState` is released, through
   `announce_groups_changed` (M4 amendment, item 7) — and only when it changed a row: a refused call, a
   failed one, or an `unchanged` outcome emits nothing. The event is redefined: no longer "a group was
   created" but **"groups or job membership changed: re-read groups (and jobs, where shown)"**.
   Listeners:
   - **the Jobs screen**, which already re-reads jobs and groups on it
     (`JobsScreen.claude.test.tsx:235`), so a moved job re-renders;
   - **every group picker**: `useGroupPicker` (`src/groups/useGroupPicker.ts:80`, today a mount-only
     load — its five call sites: the Connectivity, Scan profile, 2D surface and NEB band panels and Job
     detail's re-opt, `JobDetailScreen.tsx:173`) and New Job's own group load (`NewJobScreen.tsx:262`)
     subscribe and re-read `list_groups`, so the closed picker's path and the Create confirmation line
     (ADR-030 §2.1) never show a path the agent has since renamed or moved. The pick itself (an id) is
     kept. In New Job, ADR-026's `revalidateGroup` (`NewJobScreen.tsx:268`) runs on the new list as on
     any load; `useGroupPicker` has no revalidation today and gets none here (the agent deletes no
     group, so a held id stays valid). **A re-read triggered by the event that fails keeps the
     previous list** (today both loads set `[]` on error, `useGroupPicker.ts:83`,
     `NewJobScreen.tsx:274`; on a re-read that would blank every path and, in New Job, recompute the
     untouched default over an empty list — against ADR-026 item 9, "a failed list changes nothing"),
     and when events arrive in quick succession **only the latest response is applied**. Controls:
     remove a picker's subscription → after an emitted event the rendered path is stale → red; make
     the event's re-read fail → the list, the paths and New Job's untouched pick are unchanged (control:
     restore today's `[]` on error → red);
   - **ADR-030 U2's project sidebar**, which U4 checks (a group moved by the agent appears under its
     new parent without a click).

   The Molecules screen does not listen until molecules are in the tree (ADR-030 U3) and the agent can
   move them (not in this amendment). An agent move is not a "last-used destination" (ADR-030 §2): it
   records nothing in `recent_group_destinations`.
10. **Reads (changed rows).**
    - **`list_groups`** returns per group, besides today's fields: `project_id` (the root of its chain;
      a root's own id), `path` (the names root → group joined by `" › "`, the separator of
      `src/groups/destination.ts`'s `formatGroupPath`, cut by `clip` to **360** serialised bytes —
      root first, so a cut keeps the project and `name` still carries the leaf) and `path_truncated`.
      The walk runs over the one `list_groups_conn` read, bounded by the group count; a dangling
      parent or a cycle refuses the call ("group hierarchy is corrupt") rather than serve a wrong path
      (rule #9).
    - **New filters**, applied with the existing ones (AND) before paging, so `total_count` counts the
      matches: `project` (a root id, 1–64 bytes; an id that is not a root is refused naming its root;
      an unknown one is refused), and `path_contains` (at most 200 characters).
    - **F3 — the `path_contains` rule (decided by Anton, 2026-12-10: (a)).** (a) **ADR-030 §2.2's
      ordered-token rule**: whitespace tokens, each a substring of a segment after NFKC + lower case,
      segment indices non-decreasing, greedy — a Rust port of `matchesPathQuery` with a **parity test**
      over the cases of `src/groups/destination.test.ts` (`2 03 sol` finds, `sol 03` does not, `k+`
      finds `K⁺`, `dmf)n` finds `(DMF)ₙ`, NFD/NFC `й`). The agent and Anton then get the same hits for
      the same query. NFKC comes from `unicode-normalization`, already in `Cargo.lock` (0.1.26,
      transitive); U4 confirms with `cargo tree -i unicode-normalization` that it is in `src-tauri`'s
      graph and only adds the declaration, as for `flate2` and `sha2`. Limit stated: the WebView's ICU
      and the crate may differ in Unicode version, so parity is claimed on the fixtures only. Rejected:
      (b) a plain substring of the joined path, ASCII case-insensitive like `name_contains` — no new
      declaration, but `k+` does not find `K⁺`, and Cyrillic is case-sensitive.
    - **The page becomes 50** (`GROUPS_MAX` 100 → 50; `GROUPS_DEFAULT` 50 unchanged; a larger `limit`
      is clamped, not refused, and the result's `limit` says so). Why (arithmetic, checked by the
      largest-page test, not assumed; DESIGN round 1 recomputed it): today's worst row is ≈ 290 bytes
      (36-byte ids, a 120-byte name, the date); `project_id` and a 360-byte `path` with its flag add
      ≈ 445, so a row is ≈ 735 bytes: 100 rows ≈ 73.5 KB, over `RESULT_CAP_BYTES` (40,000), and 50
      rows ≈ 36.8 KB, under it with ≈ 3 KB to spare. The W1-M duplicate check is unchanged
      (`name_equals` is one call whatever the page). The largest-page test (`groups_tests`, escape-heavy
      5,000-character names) gains **at least 100 rows whose `path` reaches the 360-byte clip** (a
      depth-10 chain of such names with ≥ 100 leaves under it), so the page cap — not the fixture's
      size — is what keeps it under the cap.
    - The Rust walk refuses a dangling parent, where TS `pathFrom` (`destination.ts:34`) treats it as a
      root: a deliberate divergence on corrupt data only (FK enforcement is on); parity is claimed on
      well-formed fixtures.
    - **`create_job`'s result** gains `group_id`, `group_path`, `group_path_truncated` and
      `group_subgroup_count`, read from the **stored** `jobs.group_id` (not the argument) under the same
      lock, right after step A's commit; absent when no job was created (REFUSED) and null when the job
      has no group (ADR-030 §3: `create_job` without `group_id` stays ungrouped). **That read can never
      stop the job:** if it fails (a DB error, a corrupt-hierarchy walk), `group_path` is null with
      `group_path_error` set (bounded, as `step_c_error`), never a tool error before step B — nothing
      may stop a charged job from reaching steps B and C (`create_job.rs:364`). **Post-condition,
      inside step A's transaction** (in the `insert` closure, `mcp/steps.rs:384-390`, right after the
      `UPDATE`): the stored `group_id` re-read equals the argument, else the closure errs and step A
      rolls back — before any charge commits, so nothing has to stop a charged job between steps B and
      C (`create_job.rs:364`). The path read after the commit is a report, not a check. The result's
      worst case grows by ≈ 450 bytes; the cap post-condition stays.
11. **Tool descriptions** (each ends with the recovery sentence, `recovery_sentence!()`):
    - `move_jobs`: "File jobs under one group (metadata only: no file, coordinate or charge changes;
      spends nothing). job_ids: 1 to 100 ids from list_jobs. group_id: a group id from list_groups,
      or null to take the jobs out of every group; it must be given. Any job can be moved, Anton's
      included. All or nothing: one unknown id, or a job already in another project than the
      destination's, moves no job (a job in no group may go into any project); a move across projects
      is refused with outcome refused and its reasons. A group directly at the top is a project; a job
      may sit in it. The result gives the destination's path and how many sub-groups it has (jobs sit
      beside them, not in them), and each moved job's previous group. Written to the audit log."
    - `rename_group`: "Rename a group (metadata only). group_id from list_groups; name: at most 200
      characters, stored trimmed; names need not be unique. A project (a top-level group) is Anton's
      and cannot be renamed. Written to the audit log with the previous name."
    - `move_group`: "Move a group, with everything under it, under another group (metadata only).
      new_parent_id must be a group: a group cannot be made a project, a project cannot be moved,
      and a group cannot leave its project; a group cannot go under itself or its own
      sub-group. Written to the audit log."
    - `create_group` (changed): "… parent_id: required — an id from list_groups; a new group always
      goes under an existing one. Projects (top-level groups) are Anton's; an omitted parent_id is
      refused. …" (the only place an omitted `parent_id` is explained: serde's missing-field error comes
      first, item 3).
    - `list_groups` (changed): adds the path, `project_id`, `project` and `path_contains` (its rule in
      one sentence), and the page of 50.
    - The server's `INSTRUCTIONS` name the three new tools beside `create_group`.
12. **`TOOL_KINDS`** (`mcp/server/reads.rs:43`): three `ToolKind::Write` rows appended after
    `create_group` — `move_jobs`, `rename_group`, `move_group` — so the table is `[_; 22]` and
    `READ_TOOL_COUNT` stays 16 (writes are audited, never counted; the reads keep the first slots).
    `reads_tests`' parity test, the stale counts ("nineteen" at `reads.rs:56` and `mcp-server.md:1446`,
    "19 tools" at `mcp-server.md:16`) and
    the tool lists in `read_tools.rs`, `server/mod.rs:19` and `service.rs:21,63` are corrected in the
    same change.
13. **Argument-bounds rows** (`mcp-server.md`'s table; refused before anything is read, no row):
    `move_jobs.job_ids` 1–100 distinct, each 1–64 bytes; `move_jobs.group_id` required, null or 1–64
    bytes; `rename_group.group_id` 1–64 bytes; `rename_group.name` 1–200 characters, not blank after
    trimming; `move_group.group_id`, `move_group.new_parent_id` 1–64 bytes each; `create_group.parent_id`
    required, 1–64 bytes; `list_groups.project` 1–64 bytes; `list_groups.path_contains` at most 200
    characters.
14. **Checks the implementation owes (each with a negative control that goes red):**
    - **The project boundary:** `create_group` without `parent_id` refused (control: make it optional
      again → a root is created → red); `move_group` of a root refused and `move_group` to a root
      impossible by schema (control: accept `null` → red); the
      root-set post-condition (control: a test seam that nulls a parent inside the transaction → the
      write rolls back, no row, no emit), and `rename_group` of a root refused (control: drop the root
      check → a project is renamed → red).
    - **`move_jobs`:** all or nothing — the pre-checks (an unknown or cross-project 100th job moves
      none) and, separately, a failure **inside** (d)/(e): a TEMP TRIGGER `BEFORE UPDATE OF group_id ON
      jobs WHEN NEW.id = <the 100th>` that raises (or the re-read seam failing at the 100th) → the
      first 99 are unmoved and no row is written (control: commit per job → the first 99 stay moved →
      red); the missing-id message starts with the count and names at most 5 clipped ids, within 600
      bytes, tested with 64-byte escape-heavy ids; all jobs already in the target → `outcome:
      "unchanged"`, no row, no emit; an
      omitted `group_id` refused, an explicit `null` ungroups (control: plain `Option` → an omitted key
      ungroups → red), and the published schema lists `group_id` in `required` (item 4's control); `unchanged` writes nothing and emits nothing; the
      re-read post-condition (control: skip the update for the last id → red); F2's refusal (control:
      drop the project check → a cross-project move succeeds → red); F1 — a non-`mcp` job moves.
    - **`move_group`:** the cycle refusals surface as argument errors (`refused`, not internal) with no
      row (control: drop the MCP-layer check → the core's `Backend` error surfaces as internal → red);
      F2's refusal across projects (control: drop it → red); same parent → `unchanged`, no row.
    - **`rename_group` / `move_group` post-conditions:** the stored name re-read (control: a seam that
      stores the untrimmed name → red); the stored parent re-read (control: a seam that writes another
      parent → red).
    - **Policy refusals:** the result is `outcome: "refused"` with reasons, and exactly one `refused`
      row commits, nothing else (control: return a tool error instead → no row → red).
    - **Audit:** each change writes its row(s) in the change's transaction (control, as
      `create_group_tests.rs:45`: a TEMP TRIGGER that refuses the audit insert → the move, rename or
      re-parent is rolled back too; writing the row after commit instead → the change survives → red);
      an argument error and an `unchanged` outcome write none.
    - **`groups:changed`:** once per changing call, after commit and release; none on a refusal, a
      failure or an `unchanged` outcome (the M4 item 7 recording seam, `groups_changed()` beside
      `AppEmit`); every picker re-reads on it, and a failed re-read changes nothing (item 9's
      controls).
    - **Reads:** the path of a depth-4 fixture equals `formatGroupPath` of the same groups (parity
      with the TS); a corrupt hierarchy refuses; `project` refuses a non-root; F3's parity test (control:
      drop NFKC → `k+` misses `K⁺` → red); the largest `list_groups` page and the largest `move_jobs` and
      `create_job` results under `RESULT_CAP_BYTES` (control: `GROUPS_MAX` back to 100 → over the cap →
      red).
    - **`create_job`:** the in-transaction group post-condition (control: a seam that stamps another
      group → step A rolls back, no job, no charge, no row → red if it commits); the result's group is
      the stored one (control: return the argument instead and change the stored row → red).
    - **No filesystem:** the new and changed code holds no `std::fs` and no `job_dir` (grep, as
      `commands/groups.rs`' own doc comment states).
    - `TOOL_KINDS` / service-list parity with the three new rows.
15. **Not in this amendment.** `delete_group` and project creation (Anton's, ADR-030 §7); job rename,
    delete or retry; moving **molecules** (ADR-030 U3 gives them a `group_id`; an MCP move for them is a
    later amendment if the research run asks for it); lineage (ADR-031); the allowlist by grant (B8).
16. **Acceptance.** On acceptance decision 7's table and the sentences of M3 items 1 and 3, M4 items 2
    and 7, and W1-M item 7 (and its tool count) carry a pointer here, as does ADR-030 §7; `wiki/log.md` gains a `decision` entry and
    `wiki/index.md`'s ADR-027 line names the amendment; ROADMAP's wave-2 line notes it.
    `wiki/modules/mcp-server.md` is updated by U4 when the code lands (present tense, the current
    state), not now.

## Amendment (2026-12-10) — ADR-031: 2D scan frames and the lineage fields (pointer)

Decided in [ADR-031](adr-031-geometry-lineage.md) §9. Accepted 2026-12-10. This section names the two changes;
the decision-4 and read-tool text above changes when each one lands.

1. **2D scan frames (ADR-031 F2, unit L1) — landed with L1 (2026-12-10); decision 4's scan line above
   now says it.**
   - `job:<id>/scan:<k>` also resolves a point of a 2D relaxed surface, from `read_scan_surface`, point
     `k+1`. This applies only when the `.dat` has exactly three columns, so a 1D scan with no stored profile
     stays refused.
   - `create_job`, `get_geometry`, `measure` and `compare_geometry` gain it alike.
   - The classification is unchanged (`ScanFrame`, `converged: None`). The syntax is unchanged.
   - `SourceRef::parse` does not accept ADR-031's lineage-only `mode:` kind.
2. **Lineage fields (ADR-031 F4, unit L5) — read side landed with L5 (2026-12-11).**
   - `get_job` and `list_jobs` return `source_ref` and `source_note`, as nullable strings, clipped per row
     and passed through `guard.text`. `source_job_id` is not returned.
   - The read-tool output descriptions say what each field means: decision 7's table row for `get_job`
     names both, the tool descriptions (`LIST_JOBS`, `GET_JOB` in `mcp/server/read_tools.rs`) carry
     "source_ref: the source its coordinates were checked equal to, else null; source_note: why a
     claimed source was not recorded, else null", then say that in `list_jobs` either may be cut (ending in
     `…`) and `get_job` gives the full ref. That pushes the two job descriptions (867 and 859 bytes) past
     700, so they keep a 900-byte cap (the others keep 700; `move_jobs` keeps 800).
   - The clip is per tool because of the 40,000-byte page cap: `list_jobs` 80 bytes for each field
     (the largest page, worst row, is 35,946 bytes without the fields and 39,066 with them), `get_job`
     serves the ref whole (Anton, 2026-12-11; bounded at 2,100 serialised bytes, past any valid ref) and
     the note to 500. The module page, "The read tools", has the numbers.
   - `create_job` stamps `source_ref` in step A. It writes `source_job_id` only if the source job still
     exists in step A's transaction.

## Amendment (2026-12-13) — B13: the relay reconnects after an app restart

Post-M5 wave 2, item B13 of the sultone handoff ("after an app restart the client gets `CONNECTION_CLOSED` and needs a new
session"). Measured first: [mcp-relay-reconnect-probe.md](mcp-relay-reconnect-probe.md); the client's behaviour when the
relay exits was measured in M0 ([mcp-transport-probe.md](mcp-transport-probe.md) §5). Direction decided by Anton
2026-12-13 (lean a: the relay reconnects by itself). DESIGN round 1: FAIL (1 HIGH, 6 MED, 9 LOW), applied in this text; round 2:
PASS WITH FINDINGS (1 MED: an idle stateless reconnect could never become "working"; 3 LOW), applied.
**Accepted** by Anton 2026-12-13, with item 8's cap choice (a 55-byte sentence per tool, the full guidance in `INSTRUCTIONS`). Anchors at `278ae4d`.

**What changes.** Decision 2 calls the relay "a **dumb byte relay** … If it cannot connect, it … exits non-zero"; the
lifecycle table says the client sees the server as disconnected when the app exits; the M0 amendment (item 3) makes "a new
client session" the dependable recovery. Today `relay()` (`mcp/server/relay.rs:61-104`) makes one `connect`, runs two
byte pumps, and exits 1 on socket EOF (`RelayEnd`, `:25-46`). From this amendment the relay is **framing-aware and keeps
the client's session across a lost socket**. It still holds **no guard**: no tool logic, no permission, nothing about
jobs, and it **never re-sends a byte it has written** — every check stays on the server.

**Invariants.** (I1) **At most one response per client id, ever.** (I2) **A request is either held (not one byte of it
written to any socket) or in flight (its write started); an in-flight request is never sent again.** (I3) **The first
line on a new connection is always a request.** (I4) **stdout has one writer and receives whole lines only.**

1. **Framing.** Both directions are newline-delimited JSON-RPC (measured). The relay splits on `\n` and parses each line
   only to read `id` (kept as the exact JSON value — `1` and `"1"` differ), `method`, and whether it is a request (`id` +
   `method`), a notification (`method`, no `id`) or a response. Each connection has its own line buffer: a partial
   trailing line from a dying connection is discarded with a stderr note and never forwarded. A server line that does
   not parse, or a response whose id is not tracked (null, unknown), is forwarded as is.
2. **What it remembers.**
   - **In-flight requests** on the current connection: id → method. A request joins the set **before** its write starts
     (I2) and leaves it when its response is forwarded. One the server never answers stays in flight until the next
     loss (bounded by the client's own concurrency).
   - **The handshake mode.** Legacy mode starts when an `initialize` forwarded on a live connection gets a success reply:
     the relay keeps that exact `initialize` line and whether `notifications/initialized` was forwarded after it.
     Otherwise it is in stateless mode — the measured case for Claude Code 2.1.318 (`server/discover`, then `_meta` on
     every request) — and keeps the client's last forwarded `server/discover` line (a read-only request), so an idle
     reconnect has a request to send (item 5). `server/discover` followed by `initialize` (the client's fallback) is
     legacy mode. A held `initialize` is forwarded as an ordinary held request, not replayed as well (a second
     `initialize` is accepted — measured).
3. **When a connection is lost.** Only the **read side** declares the loss: EOF or a read error. A write error only
   shuts the write half; the relay keeps reading **until EOF, at most 5 s**, and forwards every complete response it
   reads (removing it from the in-flight set). Client requests arriving during this drain are held, not written. If the
   5 s bound fires before EOF, the relay closes the socket and drops its buffer **before** writing any error, so nothing
   read later can break I1. (Host fact, measured 2026-12-13 on this laptop with a socketpair and SIGPIPE ignored: after
   `EPIPE` on write, `shutdown(SHUT_WR)` succeeds and everything the peer wrote stays readable, ending in EOF — or in
   `ECONNRESET` if the peer closed with our bytes unread; the item-10 binary test re-measures both endings.) Then, for each request still in flight, it writes one error with that id
   (I1):
   - for a `tools/call`, a **tool error result** (`isError: true`, built as `BUSY` is, `service.rs:241-242`), so the model
     reads it; for any other method, a JSON-RPC error, code `-32000`. The tool result carries `"resultType":"complete"`
     when the request's protocol version (its `_meta.protocolVersion`, or the version agreed at `initialize` in legacy
     mode) is `2026-07-28` or later, and omits it otherwise — byte-for-byte what rmcp does for `BUSY`
     (`handler/server.rs:308-323` in rmcp 3.11.0); a test compares the synthesized line with the real `BUSY` reply in
     both modes, ignoring id and text;
   - the text: "OrcaStudio's MCP connection was lost (the app restarted or MCP was switched off). The outcome of this call
     is unknown: check with list_jobs / get_job before repeating it." — a `create_job` runs as a detached task and may
     have completed (code fact, `create_job_task.rs:13-16`, not run), so it never says "failed".
4. **The gap.** The relay reconnects: it retries `connect` every 500 ms on `ENOENT`, `ECONNREFUSED` (both measured) and
   any other error. **A connection counts as working only once it has delivered a response** (in legacy mode, the replay
   reply). A connection that reaches EOF before any response — `admit()` refusing on the peer check, the slot table or
   the registry (`listener.rs:138-153`), or a dying instance — is a failed attempt, not a reset. The **60 s** run from the
   first loss and reset only on a working connection (the realistic gap is one failed lifecycle step, ≈ 30 s, plus
   start-up; `tauri dev` recompiles are unbounded).
   - **Client requests** in the gap are **held** in order, at most **4** (the server's per-connection permit count,
     `REQUESTS_PER_CONNECTION`; more would only earn "busy, retry"); a fifth is answered at once with the "not sent"
     error (item 6).
   - **Client notifications** are dropped (I3: a notification first closes the connection — measured), except a
     `notifications/cancelled` whose `requestId` names a **held** request: that request is removed from the hold and gets
     no response (the client has given up on it). A cancel for anything else is dropped.
   - An unparseable or batch client line in the gap is answered locally with `-32700` / `-32600` (id null), never sent
     first on a new connection.
5. **On reconnect.**
   - **Legacy mode:** the relay sends the kept `initialize` line with its **own id**, `"relay-replay-<n>"` (`n` a counter
     for the relay process's life; a string id — accepted, measured), and waits up to 10 s for that id's reply, which it
     **swallows**. Then `notifications/initialized` if it had been forwarded before. Only then the held requests. A
     replay that errors or times out **closes that connection** (no late reply can land) and counts as a failed attempt.
     Client lines during the replay wait are held / dropped as in the gap.
   - **Stateless mode** *(order clarified by item 13: the kept `server/discover` is replayed first even when requests
     are held)*: the held requests are forwarded in order (each carries its own `_meta`; a bare reconnect
     suffices — measured). **If none is held** (the common case: the app restarts while the session is idle), the relay
     sends the kept `server/discover` line with its own id `"relay-replay-<n>"` and swallows the reply (measured answered
     in 23 ms) — that reply makes the connection working, and a timeout (10 s) or error closes it and counts as a failed
     attempt, as for the replayed `initialize`. If no `server/discover` was ever kept (a client that never sent one and
     is not in legacy mode), the 60 s clock **stops** while connected and idle and restarts only on the next EOF.
     A notification arriving before the first request is dropped (I3).
   - A held request becomes in flight when its write starts (I2). **A held `create_job` sent after a reconnect is a new
     call, made once**: the new server runs every check on it (grant, classifier, gate, permit). If MCP was off, it runs
     after switch-on under the grant then in force.
6. **Giving up.** If the 60 s pass without a working connection, every held request gets the **"not sent"** error —
   "Not sent: OrcaStudio's MCP connection is down (the app is restarting or MCP is switched off). Nothing was done; try
   again later." (tool error result for `tools/call`, `-32000` otherwise) — the relay writes one stderr line
   ("OrcaStudio is not running, or its MCP server is off") and exits 1, as today. What the client then does is M0's
   measured behaviour (§5): it re-launches the relay lazily on the next call; if the app is still down, it does not retry
   for at least 44 s.
7. **Unchanged:** stdin EOF still closes the socket and exits 0 (also during the gap); the first `connect` at start-up
   still fails fast with exit 2 (`NOT_RUNNING`) — the reconnect covers only a socket that was up and then lost; the
   server, its tools, the socket's modes, the peer check and the lock are untouched. A reconnected client gets **fresh
   per-connection state** (read counts, permits — code fact, `service.rs:99-125`, not run); after a restart the M4 read
   total since app start is lost as before (after a switch-off/on it survives).
8. **The texts.** The per-tool `RECOVERY_SENTENCE` (`service.rs:47-59`), concatenated into every tool description, becomes
   **"After an app restart, the connection resumes by itself."** (55 B against today's 49, recounted from source by the DESIGN
   review: `get_job` 1,089 → 1,095 of `< 1,100` and `move_jobs` 783 → 789 of `< 800` — the two tightest; `list_jobs`
   939 / 1,000, `create_job` 651, `wait_for_jobs` 527, `cancel_job` 521 of 700; the cap tests pin the new lengths). The full guidance — "a call that was
   running then returns 'outcome unknown': check with list_jobs or get_job before repeating it; if the tools stay
   unavailable, start a new session" — goes into `INSTRUCTIONS` (`service.rs:62`) and is already in the relay's error
   text. `m3b_tools.rs:76`'s `CONNECTION_CLOSED` text ("Nobody receives it") is reworded: during a switch-off's drain a
   client the relay keeps alive may receive it.
9. **stderr.** One line on a loss, one on a working reconnect, one on giving up, at most one per dropped notification;
   no line per connect attempt.
10. **Tests.** Module tests in `relay.rs` with an **injected connector and clock** (the 60 s and the 5 s drain without
    waiting), plus binary tests in `tests/mcp_relay_bin.rs` against a scripted Unix-socket server; each counts lines per
    id and checks order, each with a negative control:
    - a stateless session survives a server close + rebind, the next request answered;
    - legacy mode: replayed `initialize` with a relay id, its reply swallowed, then `notifications/initialized`, then
      the held requests, in that order;
    - a response already in the socket buffer when a write fails is forwarded once and not synthesized; every id gets
      exactly one response (I1);
    - a partial server line at EOF never reaches stdout;
    - a request whose write failed is never re-sent; the server sees it at most once (I2);
    - accept-then-close every time → give-up at 60 s (time injected), no reset;
    - a notification in the gap is never the first line on a new connection (I3); a cancel of a held request removes it;
    - 4 held + a fifth refused "not sent"; the give-up answers held requests "not sent", in-flight ones "outcome unknown";
    - stdin EOF in the gap exits 0; an unparseable client line in the gap gets `-32700` locally;
    - stateless and idle: server close + rebind, no client request for > 60 s (time injected) → still connected, no exit
      (control: no `server/discover` replay → gives up → red);
    - the synthesized tool error equals the real `BUSY` reply's shape in stateless and legacy mode.
    Replaced, not deleted: `relay_tests::socket_eof_ends_the_relay_while_stdin_is_still_open` (now: socket EOF starts a
    reconnect) and the "stdout carries exactly the server's bytes" invariant (`relay.rs:8-9`, `relay_tests.rs:~82`; now:
    the server's lines plus the relay's own errors, whole lines).
11. **Open questions (to the live gate).** Does Claude Code show the model a `-32000` JSON-RPC error's text (moot for
    `tools/call`, which gets a tool result)? Does it send `notifications/cancelled` on its own timeout, and does a
    respawned stateless client send `server/discover` again? What does it do with a response to a request it cancelled
    (the relay sends none — item 4)?
12. **Propagation (rides with the unit):** decision 2's relay paragraph and lifecycle table and the M0 amendment item 3
    get a B13 note; `wiki/modules/mcp-server.md` (the relay); `wiki/index.md`'s ADR-027 summary ("a new client session
    after an app restart"); the research workflow note `~/Documents/research/sultones/` (Anton's, outside the repo — the
    orchestrator tells the research session, it is not edited here).
13. **Clarification (2026-12-13, Anton — raised by the implementer).** In stateless mode the relay **always** replays the
    kept `server/discover` first on a new connection — held requests or not — and forwards the held requests only after
    its reply, the same order as legacy's replayed `initialize`. Why: under item 5 as first written, a reconnect whose
    only held request is a long `wait_for_jobs` (up to 600 s) would not count as working until that call answered, so
    the 60 s could expire on a healthy connection and the call be answered "outcome unknown". The discover reply (23 ms,
    measured) makes the connection working at once. A replay that errors or times out (10 s) still closes the connection
    and counts as a failed attempt; the held requests stay held (none was written — I2). With no kept `server/discover`,
    item 5's rule is unchanged. Test: a reconnect with one held long `wait_for_jobs` and no server reply for > 60 s
    (time injected) → no give-up, the call later answered once (control: forward held requests before the replay → gives
    up → red).

## Amendment (2026-12-14) — ADR-032: the `get_profile` read tool (pointer)

Decided in [ADR-032](adr-032-profile-table.md) §9 (accepted 2026-12-15). One read tool,
`get_profile`: caller-declared points (job ids, role solute/solvent, count), relative G with the standard-state
corrections term by term and the linear energetic span. Tool count 22 → 23, read tools 16 → 17. It takes no
coordinates or input text, writes nothing and starts no ORCA run; decision 7's table changes when the unit lands.
Landed with B11 Part B (2026-12-15): the row is in decision 7's table.

## Amendment (2026-12-17) — W3-D: `%DOCKER` brace-list sub-blocks in the header grammar (research item A2)

**Status:** **Accepted** (Anton, 2026-12-17), revision 3, with **item 11** added by Anton on 2026-12-18. Anchors at
`369f7f8`. Unit W3-D: Part A + B verified (CODE, PASS WITH FINDINGS, tree `2e8467c`); live check passed 2026-12-18 (`log.md`).
- DESIGN round 2: **PASS WITH FINDINGS** — 2 MED, 5 LOW, no new fork. All applied in revision 3:
  - MED: `GRIDCENTER` could be dodged by a one-token spelling;
  - MED: the `reconstruct` tripwire test was aimed at a line the tripwire skips;
  - LOW: controls not named for some tests; `GRIDCENTER` mislabelled "not run"; doc-comment list; duplicates after
    range expansion; BIAS letter case and number form pinned.
- **Forks decided by Anton, 2026-12-17, each on the orchestrator's lean:**
  - **F-a:** `GUEST` stays P2, and decision 6 is unchanged.
  - **F-b:** `GRIDCENTER` is R2.
  - **F-c:** `alpha` is refused.
- DESIGN round 1: **FAIL**. Two HIGH findings: the BIAS value count, and a completion-marker control that does not
  bite. Six MED, two LOW. All are applied in revision 1. Revision 2 records Anton's fork decisions (item 4).
- The unit is named **W3-D**. "A2" is the research handoff's letter, and it collides with ROADMAP's A2 (Scan panel)
  and 5.3 A2.

**What this qualifies.**
- Decision 3's closed grammar (clarifications C7, C12): today its only sub-blocks are `%geom` `Constraints`/`Scan`
  (`mcp/header.rs:113`).
- R6 (C10): today it range-checks constraint indices only (`classify.rs:432-443`).
- Decision 4's "no coordinates" rule gains a new R2 case: `%docker GRIDCENTER` (F-b, item 4).
- Decision 6's file-path sentence is unchanged (F-a).

**What it does not change.**
- The agent never writes charge or multiplicity.
- `%docker` and `%solvator` stay **off the allowlist**, so a job using them is PROPOSED (P2) and Anton presses Run.
- Widening the allowlist by a grant stays B8, gated on the M5 metrics.

The change is that such a job can be **proposed** at all. Today it is REFUSED (R1), and Anton rebuilds it by hand.

1. **Why (measured).** Research Stage 4 step 2 (DEC-052/053/054/058, brief S4-23) runs SOLVATOR with a `%DOCKER`
   modifier: `%SOLVATOR NSOLV 4 END` + `%DOCKER GRIDCENTERATOMS {26} END ALLOWMETALCOORD TRUE END`. DEC-058 adds
   `BIAS { B 4 17 } END`.
   - R1 refused both the one-line form ("text after a block's `end`") and the multi-line form.
   - ORCA's behaviour is recorded in [docker.md](../orca/docker.md), from the probes of 2026-12-17.
   - Measured (M) unless marked:
     - a brace-list sub-keyword takes its **own** `END`, before the block's;
     - the one-line and multi-line forms parse identically;
     - two list sub-blocks are accepted in either order;
     - ORCA is strict: a missing inner `END`, an extra `END`, an unknown key, a bad value and a missing block `END`
       are all hard errors.

2. **Grammar.** `sub_block_keywords("docker")` becomes `["gridcenteratoms", "bias"]`, the two list keywords that
   were run. The manual's keyword table shows no other `%docker` key taking a brace list (manual-sourced, not run).
   Every other `%docker` key stays a plain token.
   - **The body of a `%docker` list sub-block is exactly one non-empty `{…}` token**, with at least one token inside
     the braces. Anything else is R1, "a `%docker` list sub-block holds exactly one non-empty `{…}` list":
     - an empty body;
     - two brace tokens;
     - a word inside the sub-block;
     - `{ }`, whose reading by ORCA is unmeasured.

     This rule is the **only** guard for `GRIDCENTERATOMS {26} ALLOWMETALCOORD TRUE END END`. There the user forgot
     the inner `END`, and the extra `END` closes the block, so the block does close. (`… TRUE END` with one `END` is
     already R1 through "block never closes".)
   - **A repeated list sub-block is R1.** `GRIDCENTERATOMS` or `BIAS` written twice in one `%docker` is refused:
     ORCA's reading of a repeat is unmeasured, and the allowlist's "appears twice" check does not run for a
     non-allowlisted block (`allowlist.rs:229`).
   - **Spacing inside the braces.** Every `GRIDCENTERATOMS` list that was run was unspaced (`{0}`, `{0:2 5}`), and
     every `BIAS` list spaced (`{ B 2 4 }`). Our lexer reads both spellings the same, as one `Braced` token split on
     whitespace by `brace_inner`. This amendment treats them as equivalent; that rests on our lexer, not on a run.
   - The `%geom` sub-blocks keep their current rules.
   - Docs:
     - The comment "the sub-block set of `src/scene/geomBlock.ts`" (`header.rs:8-10, :112`) is reworded. The
       `%docker` set is Rust-only, recorded by docker.md.
     - The editor does not parse `%docker`, and nothing in TypeScript changes.

3. **R6 widens from "constraint index" to "atom index list".** `RefusedReason::ConstraintIndex` is renamed
   `AtomIndex`, and the row stays R6. This is safe for stored rows: reasons persist only as `McpReason{row, message}`
   strings (`steps.rs:95-97`, `audit.rs:139`), and the TypeScript side prints `row: message`. The message names the
   list.
   - **`GRIDCENTERATOMS` — every token is an index or a range `a:b`:**
     - Each index, and each end of a range, must pass `parse_index` and `is_recorded_index_form` (no leading zeros:
       `07` and `0:07` are R6, "not an index form recorded by a run").
     - The value must lie in `[0, n)`, where n is the source's atom count.
     - `a < b` is required. `a:a` and `a > b` are R6 (unrun).
     - Duplicate indices are R6 (unrun), checked **after** range expansion: `{0:2 1}` and `{0:2 1:3}` are R6.
     - Any other character (a comma, a sign, a letter) is R6.
     - **n is the source's count in both modes.** The main `* xyz` is the host in plain DOCKER and the solute in
       SOLVATOR mode, for every source kind (`job:`, `molecule:`, `smiles:`).
     - Measured:
       - in SOLVATOR mode `GRIDCENTERATOMS` indexes the solute, 0-based;
       - an index equal to n segfaults in both modes (exit 139). Indices beyond n were not run.
   - **`BIAS` — exactly `{ B i j }` or `{ B i j Rmin E }`** (the forms run: 0 or 2 trailing values, 21 runs):
     - The letter is upper-case `B` (the form run; `b` is R6). `Rmin` and `E` match `\d+(\.\d+)?` (the forms run: no
       sign, no exponent).
     - Any other first letter, 1 or 3 or more trailing values, or a non-numeric `Rmin`/`E` is R6 "not a form recorded
       by a run".
     - The manual's third value `alpha` was never run, so it is refused (fork F-c).
     - Measured: `i` is a guest atom (in SOLVATOR mode, a solvent-molecule atom in the monomer order the output
       prints) and `j` a host/solute atom, both 0-based.
     - **`j` must pass the same index-form test and lie in `[0, n)`.** ORCA does not refuse a `j` in
       `[n, n + n_guest)`:
       - in plain DOCKER it is accepted with exit 0, and names a guest atom (I: inferred from a moved complex, not
         directly established);
       - in SOLVATOR mode (NSOLV 1) `j = n` placed no solvent, with exit 0.
     - **`i` is checked for index form only.** The app does not know the guest or solvent atom count before the run.
       An `i ≥ n_guest` was a clean ORCA error, exit 25, never a segfault, in four runs (o1, o3, o4, sb-oob). The job
       fails visibly.
     - `Rmin` and `E` are model-chosen numbers, so ADR-014 (1a) constants. They need no new row: a `%docker` block
       is always a P2 finding (one block-level finding, `allowlist.rs:229-231`), so Anton sees the whole block
       before Run.

4. **File paths and Cartesian positions in `%docker` — decided by Anton, 2026-12-17.**
   - **F-a: `GUEST "file"` stays P2.** Decision 6 already says "any value that is a file path … → P2". So a draft
     with `GUEST` shows Anton the path, and he decides at Run. No new row, and no code beyond what decision 6
     already does. Stage 4 uses no `GUEST`. A guest given as a geometry source belongs to ADR-029 if the research
     needs it.
     - Rejected: R10 for `GUEST` only, and R10 for every quoted file-path value (`%solvator SOLVENTFILE`, `%moinp`,
       `InHessName`).
   - **F-b: `GRIDCENTER` is R2** ("coordinates in the text"). `GRIDCENTER x, y, z` is a Cartesian position in Å
     that the model would write. It was run (`p3g/f-xyz`, `p3g/g-xyz`: `GRIDCENTER 1.0, 2.0, 3.0`, normal
     termination), and ORCA echoed it in an internal frame (−2.005, −1.132, −3.000; docker.md). So even its meaning in
     the input frame is UNDETERMINED. That position, which decision 4 forbids. `GRIDCENTERATOMS` does the same
     job by reference.
     - **Detection:** a top-level Word of a `%docker` block whose leading `[A-Za-z0-9_]` run, ASCII-case-folded,
       equals `gridcenter`. It is R2 whatever follows. Our lexer splits words only on space, tab and `#`
       (`header.rs:202-209`), and the manual (sourced) allows an optional `=` and an array form (`input.md.txt:79-89`).
       So these must all be caught:
       - `GRIDCENTER 1.0, 2.0, 3.0`;
       - `GRIDCENTER=1.0,2.0,3.0`;
       - `GridCenter[0] 1.0`;
       - `GRIDCENTER,1,2,3`;
       - a bare `GRIDCENTER`.

       `GRIDCENTERATOMS`'s leading run is `gridcenteratoms`, so it is not matched. A `GRIDCENTER` inside a list
       sub-block is already R1 by the shape rule. In another block it is not this rule's concern.
     - `header_rows` emits `RefusedReason::Coordinates { line, excerpt: "%docker GRIDCENTER" }`, beside its
       existing `%coords` rule.
     - Rejected: P2 (Anton would see a number he cannot check without the structure).
   - **F-c: `alpha` is refused.** A third BIAS value is R6 "not a form recorded by a run" (item 3). DEC-058's bias
     uses no values. No probe.

5. **A no-solvent SOLVATOR run is already classified failed (measured with NSOLV 1).** A grid or bias that places
   no solvent (x-k7, x-c3, sb-oob2) produces:
   - `XX` rows;
   - `ORCA-SOLVATOR TERMINATED NORMALLY`, but **not** `ORCA TERMINATED NORMALLY`;
   - exit 0.

   The completion check searches the 5 KiB tail (`TAIL_BYTES`, `local_backend.rs:42`, `remote/classify.rs:267`)
   for the exact substring `ORCA TERMINATED NORMALLY` (`local_backend.rs:44/49`). It never matches, so the job is
   Failed both locally (`detect_completion`) and remotely (row 6, `NoNormalTermination`).

   **Open question:** whether a **partial** placement (molecule k of NSOLV > 1 fails) behaves the same. Every
   SOLVATOR probe used NSOLV 1; the research uses 4. The `j < n` check is conservative either way.
   - *2026-12-18, live check:* the first real NSOLV-4 run through MCP placed all four molecules (docker.md). A
     partial failure has still not been seen, so the question stays open.

6. **Other readers of `parse_header` (they now see `%docker` with no violation).**
   - **The signature, `signature.rs` `of_level_text` and `opt_signature_of` (`resolve.rs:214`, P3).** `%docker` is
     not part of a method signature, as before. A grant level containing `%docker` now parses. That widens nothing:
     any job with `%docker` still gets P2.
     - A SOLVATOR+DOCKER Opt as a P3 source does not arise today: a SOLVATOR job has no results row, so `job:` on it
       is R4.
     - Part A pins both with tests. The level `! XTB ALPB(DMF)` with a `%docker` block parses, and its signature
       equals the one without the block. A `%docker` create is P2 under a grant whose level matches.
   - **The profile** (`profile.rs:854`) still refuses a `%docker` job through `ALLOWED_BLOCKS` (`profile.rs:83`).
     Unchanged, and pinned by a test.
   - **`get_job`'s `reconstruct`.** A non-allowlisted block shows its keys, and **a sub-block renders as a name-only
     marker** (`header_view.rs:172`), so no list values reach the reconstructed header.
     - In `Field::Header`, `coordinate_row` skips a line that starts with `{` (`header_view.rs:363-365`).
     - It would trip on a one-line `BIAS { B 0 8 2.0 200 } END`: `is_label("B")` followed by three numbers, split on
       whitespace (`header_view.rs:369`).
     - The name-only marker is what keeps such a line out.
     - **Part A test:** reconstruct a one-line `%docker … BIAS { B 0 8 2.0 200 } END END` header. The output contains
       no `{`, and no output line trips `coordinate_row`. Control: render the sub-block raw (its tokens joined on one
       line) → `coordinate_row` true → red.

7. **Tests (Part A), each with a negative control that must go red:**
   - **The research forms.** The one-line and multi-line forms, both sub-blocks in either order, and lower-case
     `end` all parse with no violation, and the classifier returns PROPOSED (P2) on a real 27-atom K⁺ source shape.
     Control: remove `docker` from `sub_block_keywords` → R1 → red.
   - **Shape.** `GRIDCENTERATOMS {26} ALLOWMETALCOORD TRUE END END` → exactly `[R1]`. Control: drop the shape rule →
     the rows are no longer `[R1]` → red.
   - **R1 cases.** Each of these is R1:
     - `{ }`;
     - two brace tokens;
     - a repeated `GRIDCENTERATOMS` (control: drop the repeat rule → P2 → red);
     - a missing inner `END` (block never closes);
     - an extra `END` (text after the block's `end`).
   - **GRIDCENTERATOMS ranges:**
     - R6: `{n}`, `{0:n}`, `{3:1}`, `{2:2}`, `{07}`, `{0 0}`, `{0:2 1}`, `{0,1}`;
     - passes: `{0:2 5}` on a 6-atom source.
     - Control: skip the docker lists in R6 → no R6 for `{n}` → red.
   - **BIAS forms:**
     - R6: `{ B 0 n }`, `{ B 0 1 2.0 }`, `{ B 0 1 2.0 200 0.5 }`, `{ A 0 1 }`, `{ b 0 1 }`, `{ B 0 1 x 200 }`,
       `{ B 0 1 -2.0 200 }`, `{ B 0 1 2e0 200 }`;
     - passes: `{ B 0 1 }` and `{ B 2 4 1.0 1000 }`.
     - Control: check only `i` → `{ B 0 n }` passes → red.
   - **Completion marker.** A **synthetic tail** (the last 5 KiB of x-k7 with its `ORCA-SOLVATOR TERMINATED
     NORMALLY` line moved into the window, last line), with exit 0, must be Failed. The real tail of s-k7 (marker at
     line 635) must be Completed. Control: match `TERMINATED NORMALLY` without `ORCA ` → the synthetic tail is
     Completed → red. (Round 1 found that x-k7's real tail does not contain the SOLVATOR banner, so a control on it
     would not bite.)
   - **Other readers** (item 6):
     - The signature with and without `%docker` is equal, and a `%docker` create under a matching grant is P2.
       Control: admit `docker` in `allowlist_findings` → SUBMITTED → red.
     - The profile refuses a `%docker` job. Control: add `docker` to `ALLOWED_BLOCKS` → served → red.
   - **`reconstruct`:** item 6's test and control.
   - **Unchanged:** every existing `%geom` grammar test passes as is.
   - **The forks:**
     - `GRIDCENTER 1.0, 2.0, 3.0`, `gridcenter 1 2 3` and a bare `GRIDCENTER` → R2;
     - `GRIDCENTERATOMS {0} END` → not R2.
     - Control: drop the `GRIDCENTER` rule → P2 → red.
     - Each spelling in item 4's detection list → R2.
     - `GUEST "g.xyz"` → exactly P2 (one block-level finding), not refused. Control: treat a quoted path as R2 → red.

8. **Unit W3-D.**
   - **Part A (pure, with tests and the wiki in the same change):**
     - the code: `header.rs`, `allowlist.rs` (the docker list entries), `classify.rs` (R6 widened, and R2 for
       `%docker GRIDCENTER`);
     - the wiki:
       - `wiki/modules/mcp-server.md`: the R2 row (`%docker GRIDCENTER`), the R6 row :143, the grammar section
         :157-160; the row count stays R1–R9;
       - decision 3's R2 and R6 entries get a pointer here;
       - a `wiki/log.md` entry;
     - the code doc comments:
       - `header.rs:7-10, :24, :50, :112`;
       - `header_view.rs:27-29`;
       - `allowlist.rs:9-11`;
       - `classify.rs:2-3, :145` (R2 is now also `%docker GRIDCENTER`), `classify.rs:338`.
     - The "R1–R9" mentions (`mcp/mod.rs:14`, `steps.rs:75`, `classify_tests.rs:1`) stay as they are, because no row
       is added.
   - **Part B:**
     - `CREATE_JOB_DESCRIPTION` (`create_job_tool.rs:24-33`) gains one sentence. Its cap rises from 700 to
       800 bytes, as `move_jobs` already keeps (793 measured; the sentence is 142 bytes and did not fit under 700,
       found in Part B): "`%docker` takes `GRIDCENTERATOMS {…} END` and `BIAS { B i j } END` lists, 0-based; such a job is
       proposed, not submitted."
     - The live check.
   - **Live check.** From a research session, propose the S4-23 header on a real K⁺ solute through MCP. It must
     come back PROPOSED with the P2 findings for `%solvator` and `%docker`. Anton's Run must start it. Its result
     (NSOLV 4) answers item 5's open question.
   - No schema change. Part A and Part B both touch `src-tauri/`, so `tauri dev` is stopped first.

9. **Propagation outside the repo.** The research workflow note
   (`~/Documents/research/sultones/wiki/tooling/orcastudio-mcp.md`) is Anton's. The orchestrator tells the research
   session; that note is not edited here.

10. **Left open, not refused.** The grammar admits a key, its `{…}` list and its `END` on separate lines. No run used
    that layout. ORCA hard-errors on malformed `%docker` input (measured, docker.md), so a misreading fails loudly at
    Run, never silently. The job is PROPOSED in any case.

11. **A `{…}` at the top level of `%docker` is R1** (added 2026-12-18 on the Part A CODE review; Anton chose option
    (i) over a second leading-run detector).
    - **The gap.** The verifier found that a list which does not become a sub-block skips R6 and is only P2:
      `GRIDCENTERATOMS= {99} END`, `GRIDCENTERATOMS[0] {99} END`, a bare `{99} END`, `NREPEATGUEST {99} END`, and
      `Constraints {C 0 C} end`. Each of these lexes as a plain word followed by a `Braced` token.
    - **The rule.** Any `Braced` token that is a direct item of a `%docker` block, not inside a list sub-block, is R1:
      "a `{…}` list outside a `%docker` list sub-block".
    - **Why it is enough.** No run used such a form. The only brace lists ORCA's `%docker` was seen to take are the two
      sub-blocks. A list behind `=` or `[i]` would need its own record before it is admitted.
    - **Test:** each of the five forms is exactly `[R1]`. Control: drop the rule → P2 → red.

12. **Accepted residual: a brace-less list spelling** (Anton, 2026-12-18, option (a), on the A+B CODE review).
    - **What passes.** `GRIDCENTERATOMS=99 END`, `GRIDCENTERATOMS= 99 END`, `GRIDCENTERATOMS[0]=99 END` and
      `GRIDCENTERATOMS= "{99}" END` lex as plain words or a quoted string, not as a list sub-block. They come back P2,
      with no R6.
    - **What is not known.** No run shows whether ORCA reads any of them as an atom list.
    - **Why it is accepted.** The job is only PROPOSED, so Anton sees the block before Run. Nothing reaches ORCA
      without him.
    - **Rejected:** (b), R1 for any top-level `%docker` word whose leading run is `gridcenteratoms` or `bias`.
      Reopen it if a run shows ORCA accepting such a spelling.

## Amendment (2026-12-18) — M4d: Anton retargets a proposal

**Status:** **Accepted** (Anton, 2026-12-18), revision 2. Anchors at `7b49718`.
- **Forks decided by Anton, 2026-12-18, each on the orchestrator's lean:**
  - **F1 (scope):** any Claude draft that has a stored target may be retargeted, a deleted-profile one
    included, onto any **run target** (item 3).
  - **F2 (reclassification):** only what depends on the target is recomputed: `%maxcore` and P4. The draft
    stays PROPOSED, and no grant is touched (item 4).
  - **F3 (record):** no schema change. `mcp_target` is overwritten, the job's reasons gain a `retarget`
    row, and the audit log gains an `app:retarget` row (item 5).
  - **F4 (UI):** a separate "Change target…" action on the Jobs row, then the ordinary Run (item 7).
  - **F5 (the transition check), decided after DESIGN round 1:** the draft→queued transitions refuse only
    a **mismatch** (item 6, option a). The full check would have stalled an automatic retry of a pre-v25
    MCP job.
- **DESIGN round 1: PASS WITH FINDINGS** — 2 MED, 8 LOW, 1 INFO. All applied in revision 1:
  - MED: the `requested_target` wording did not fit the description caps (item 5);
  - MED: the full re-check in the transitions would stall a legacy automatic retry (F5, item 6);
  - LOW: the local arm reads its input at start, not at queue (item 6);
  - LOW: item 2's pin could not fail (item 2);
  - LOW: two controls had no trigger (items 3, 9);
  - LOW: `run_target`'s phase (item 3, item 12);
  - LOW: Local listed twice (item 7);
  - LOW: the writer count (item 2 of "What this qualifies");
  - LOW: stale pages and refusal texts (items 6, 10);
  - LOW: P4's record lost (item 4);
  - INFO: phase 1 must not hold the lock (item 9).
- **DESIGN round 2 (narrow): PASS WITH FINDINGS** — 1 MED, 4 LOW, no new fork. All applied in revision 2:
  - MED: the meaning macro is shared, so `list_jobs` would cross its cap too (item 5);
  - LOW: long profile names could clip away the `%maxcore` values (item 4);
  - LOW: a mirror control for an audit row without its job write (item 9);
  - LOW: `tauri-core.md`'s quote of the old refusal (item 10);
  - LOW: the phase-1 lock control needs a seam (items 3, 9).

**What this qualifies.**
- **The M4c amendment, item 2** ("Nothing else writes the column"). The automatic retry (ADR-024 o29) is
  already a second writer: it copies its original's value. Anton's retarget (item 3) is the **third**. It is
  the only writer that changes a stored value, and the other two are unchanged.
- **The M4c amendment, item 3** ("No other target is offered"). The row offers the retarget next to Run. The
  ways out (delete, New iteration) remain.
- **The M4c amendment, item 3's backstop** ("`mcp_target` is written once … so a check that passes stays
  true"). This sentence is no longer true. Item 6 adds a mismatch check to each submit arm's own locked
  transition.
- **The M4c refusal text** "Claude assembled this job for <X>; run it there, or delete it" (`steps.rs`,
  `claude.ts`). After a retarget it is false. It becomes "this draft is set to run on <X>; run it there,
  change its target, or delete it" (item 6).
- **Decision 5's "When Anton runs a PROPOSED job"**: the run goes to the stored target, which Anton may now
  have changed.
- **Decision 7's tool table**, the `get_job` / `list_jobs` meaning of `requested_target` (item 5).
- **ADR-024 o28 item 6's description caps**: `get_job` rises from 1,100 to 1,200 bytes, and `list_jobs` from
  1,000 to 1,100 (item 5).

**What it does not change.**
- **M4c's rule: a proposal runs where its `%maxcore` was fitted, or not at all.** A retarget re-fits
  `%maxcore` for the new target in the same transaction that stores it.
- **Until Anton changes it, the stored target is Claude's request, byte for byte.** Nothing automatic
  retargets a draft.
- Legacy drafts (M4c item 4: `mcp_target` NULL) stay unrunnable and cannot be retargeted.
- A user draft is unchanged.
- Nothing about grants, charging or step A/B/C changes.

1. **Why (found live, 2026-12-18).** The W3-D live check, finding 2 (`log.md`, `[2026-12-18] milestone | W3-D
   live check passed`): the research session asked for the S4-23 SOLVATOR job on uni, while uni's connection
   test had failed.
   - The draft came back PROPOSED (P2 ×2, plus P4 because uni's facts were unusable). Its row shows a
     **disabled** "Run on university cluster" (`runSlot`, `src/jobs/remote.ts`: a stored profile that is not
     a run target).
   - The rule "never offer Run on a non-run target" therefore already holds. What is missing is any way to run
     *this* draft elsewhere.
   - The two ways out are a second `create_job` with `target: local`, or New iteration. Both leave the stale
     draft behind. New iteration also turns the job into a user job, losing `origin = 'mcp'`, its reasons, and
     Claude's view of it through `get_job`.
2. **What depends on the target (read from the code at `7b49718`).**
   - **`%maxcore`.** `create_job` fits it through `mcp_maxcore` → `fitted_maxcore_for` (`mcp/preflight.rs`)
     for the resolved `Target` and writes it into the input through `assemble` → `apply_maxcore`
     (`mcp/assemble.rs`, `memory.rs`).
   - **P4.** The verdict `memory_verdict_for` is computed on the assembled input for that `Target`.
   - **P5** (`grant_rows`) reads the target too, but it describes Claude's call against Claude's grant.
     Anton's Run is never charged (decision 5), so after a retarget P5 stays as a record of the request.
   - **Nothing else.**
     - P1–P3 read the header and the source only.
     - `%pal` / `PALn` in Claude's header are refused (`classify.rs`, `signature.rs`).
     - Each backend aligns `%pal` at run time: `local_backend.rs::align_pal_nprocs` at start, and
       `ssh_backend.rs::write_local_dir` → `align_remote_pal` at persist.

     So the stored input's only target-dependent bytes are its single `%maxcore` line.
   - **The pin (rule #9).** **Part A pins this end-to-end**: one `create_job` (through
     `create_job_test_support`) is run for two targets whose fitted `%maxcore` differ, and the two stored
     `input_content`s must differ in exactly that line.
     - The control injects a target-dependent line in `assemble_for` (or `decide_conn`). The pin then goes red.
     - `assemble` alone takes no target, so a pin on it could not fail.
3. **The retarget command.** It is called `retarget_mcp_draft(id, target)`. As in `submit_job`, `target`
   null means this machine and a string is a profile id.
   - **Who may be retargeted.** The job must be a `draft` with `origin = 'mcp'`, `mcp_state` NULL, and
     `mcp_target` non-NULL, and it must not be an automatic retry (`auto_retry = 0`). An automatic retry runs
     where its original ran, under the poller (ADR-024 o29).
     - **Refused** (`Conflict`, nothing written): a user draft, a job in step B (`submitting`), a non-draft, a
       legacy draft, and an automatic-retry draft.
     - **Allowed:** a draft whose stored profile was deleted. That is a case the retarget fixes.
   - **Where it may go.** Only to a **run target**:
     - this machine;
     - a server profile that passes `ssh_backend::run_target` (verified facts, core mask, one slot, a valid
       host), the same check `persist_submit` makes. A retarget never accepts a target the submit would
       refuse for the profile's own reasons.
     - A target equal to the stored one is refused as a no-op. Refreshing a stale `%maxcore` on the same
       target (M4c item 9) is out of scope.
   - **Phase 1: compute, holding no lock.** The preflight cores lock `DbState` themselves (`mcp/preflight.rs`
     module doc), and the mutex is not reentrant.
     - The core reaches the preflight through a `RetargetWorld` seam, with two callbacks: `maxcore(target)` and
       `verdict(input, target)`. The app's world calls `mcp_maxcore` and `memory_verdict_for`. A test world
       records `try_lock` inside each callback, as `step_b_tests.rs` does inside its `SubmitWorld`, so a
       breach turns red instead of deadlocking.
     - Read the job (its own short lock, released).
     - `maxcore = mcp_maxcore(new target)`.
     - `input' = apply_maxcore(input, maxcore)` (through the edit seam below).
     - `verdict = memory_verdict_for(input', new target)`.
     - **Refused** when the stored input does not read exactly one `%maxcore` (`read_maxcore` ≠
       `Ok(Some(_))`). Every assembled MCP input has one, so anything else is not an input this command may
       edit.
   - **The post-condition (rule #9), checked in phase 1 before anything is written.**
     - `read_maxcore(input') == Ok(Some(maxcore))`.
     - `input'` with its `%maxcore` line removed is byte-equal to `input` with its own `%maxcore` line
       removed, at the same line index.
     - It is a pure function `check_maxcore_edit(before, after, maxcore)`. The core calls it on the output of
       an edit function passed in: `apply_maxcore` in the app, a deliberately wrong edit in the test. This is
       the same seam `assemble_with` has for its emitter.
     - A failure is `Internal`, and nothing is written.
   - **Phase 2: write, under the `DbState` lock, in one transaction.**
     - Re-read the row and check that it is still retargetable (as above), that its `mcp_target` is still the
       one phase 1 read, and that its `input_content` is byte-equal to the one phase 1 edited. If not:
       `Conflict` "the draft changed while it was being retargeted; try again", and nothing is written.
     - **Re-read the new profile and re-run `run_target` here**, so an edit between the phases that removed it
       as a run target is refused.
     - Then write `input_content = input'`, `mcp_target = target_text(new)`, and the new reasons (item 4),
       plus the audit row (item 5).
     - Then commit.
   - **What it answers:** the updated `Job`, `from`/`to` (target texts), `maxcore_before`/`maxcore_after`,
     and the new memory verdict.
4. **The reasons (F2).** In the job's `mcp_reasons`:
   - every `P4` row is removed, because it described the old target;
   - one `retarget` row is appended:

     ```
     {"row":"retarget","message":"%maxcore <a> → <b>: Anton moved it from <from> to <to>[; was P4: <old P4 message>]"}
     ```

     - The `%maxcore` values come first, so no clip can lose them.
     - `<from>`/`<to>` are "this machine", or the profile's name followed by its id in parentheses. A deleted
       profile shows its id alone. The id matters because `requested_target` is an id.
     - Profile names have no length bound, so each name is clipped (`clip`) to 60 bytes.
     - The bracketed part carries the removed P4's text (each one, joined by "; "). It records why Claude's
       call was proposed, as P5 stays a record of the request.
     - Only that suffix is clipped (`clip`), so that the whole message fits within
       `REASON_MESSAGE_MAX_BYTES` (400). The audit row and `get_job` then show it unclipped.
   - the new P4 row is appended when the verdict is `Warns` or `Unknown`, with the message
     `ProposedReason::Memory` already gives.

   Every other row is kept in order: P1–P3, P5, and a step-C `submit` or reconciliation `interrupted` row.
   - The disposition stays PROPOSED.
   - The writer follows `reasons_with`'s rule: a stored value that is not a reasons array is an error, never
     overwritten.
   - A second retarget appends a second `retarget` row, so the chain stays readable.
5. **The record (F3).**
   - **Audit.** One `mcp_audit` row, written in phase 2's transaction, so a retarget without its row cannot
     commit:
     - `tool = 'app:retarget'`, following the `app:auto_retry` precedent: an app row, not an MCP call.
       Experiment metrics already filter `tool NOT LIKE 'app:%'`, and the TS `dispositionLabel` already
       labels `app:` rows;
     - `args = {"job_id":…, "from":…, "to":…}`;
     - `disposition` NULL;
     - `reasons` = the appended `retarget` row, then the new P4 row if any;
     - `job_id` = the draft;
     - `grant_id` = the job's own (NULL for an uncharged proposal).

     The table in `mcp/audit.rs`'s module doc and the `src/mcp/audit.ts` doc gain this row.
   - **What Claude sees.** `requested_target` keeps its name, with a new meaning: where the draft will run,
     which is Claude's request unless Anton changed it.
     - The `requested_target_meaning!` text in `mcp/server/read_tools.rs` gains a short clause, such as
       "Anton may change it; a retarget reason then names the original".
     - The clause must not put `). ` before the end of the meaning, because the test's `meaning()` cuts the
       sentence there.
     - The M4c item-7 const controls stay green.
     - The clause goes into the shared `requested_target_meaning!` macro, so it lands in **both**
       descriptions. `get_job` (1,095 bytes against 1,100) and `list_jobs` (939 against 1,000) would both
       cross their caps. **`get_job`'s cap rises to 1,200 and `list_jobs`'s to 1,100.** This qualifies
       ADR-024 o28 item 6, as W3-D raised `create_job`'s cap.
     - The measured lengths (`GET_JOB_LEN`, `LIST_JOBS_LEN`) are re-pinned in Part A. The new values are
       recorded in the Part A report and in `mcp-server.md`.
     - The Rust doc comments in `tools/jobs.rs` follow.
     - No new field, and no new tripwire: the values are still `local` or an app-minted profile id.
6. **The submit arms check for a mismatch in their own transition (F5, option a).** `submit_job`'s check
   (`refuse_off_target_conn`) runs under one lock. Each arm then moves the draft on under **another** lock
   (`local_backend::queue_draft_conn`; `ssh_backend::persist_submit`). These are the only two draft→queued
   writes; DESIGN round 1 checked this by grep, and `mcp-server.md` says the same. With a writer that changes
   the value, a retarget can fall between the check and the transition.
   - **The check.** A new `refuse_target_mismatch_conn(job, requested)` runs in each transition, on the row
     the transition has just read, under its own lock, with its own target: `None` in `queue_draft_conn` and
     `Some(profile_id)` in `persist_submit`. It refuses (`Conflict`, with the reworded text below) only when
     the job is an MCP draft, `mcp_target` is `Some(stored)`, and `stored ≠ requested`.
     - A NULL `mcp_target` (legacy) passes. A stored profile id that no longer exists passes too, which keeps
       the remote arm's own `NotFound`.
     - This is enough to close the race: a retarget writes only a non-NULL value, and only into a row that
       already has one.
     - The legacy and deleted-profile refusals stay in `submit_job`'s full check, where Anton reads them.
   - **Why every interleaving is closed.**
     - **The remote arm** reads `input_content` and writes the local dir in the same locked transaction as
       the transition (`persist_submit` → `write_local_dir`). A retarget either lands before it, and is then
       refused as a mismatch, or after it, and is then refused because the row is no longer a draft.
     - **The local arm** reads the input later, at start (`start_run`). But a retarget needs a `draft`, and
       no writer returns a `queued` row to `draft`. So once the transition has passed the check, the input
       can no longer change before it is read.
   - **The callers are unchanged in effect.**
     - MCP step B queues or persists with its own stored target, so the check passes.
     - An automatic retry persists on its original's profile. That equals its copied `mcp_target`, or it is
       NULL for a pre-v25 original. It passes either way, so ADR-024 o29 is unchanged.
     - A user job is skipped.
   - **`submit_job`'s full check stays.** It is the early, readable refusal.
   - **The refusal text** becomes "this draft is set to run on <X>; run it there, change its target, or
     delete it", in both `refuse_off_target_conn` (`steps.rs`) and `autoRunRefusal` (`claude.ts`). Any test
     that pins the old wording moves with it.
   - **The doc sentence** "never rewritten, so a check that passes stays true" (`steps.rs`, M4c item 3) is
     replaced by a pointer to this item.
7. **The UI (F4).**
   - **The pure helper.** `retargetOptions(job, profiles)` in `src/jobs/remote.ts` returns the run targets a
     draft may move to:
     - the enabled entries of `runTargetOptions`, which already include this machine as `target: null`;
     - minus the stored target, compared through `submitTargetOf(mcp_target)`, so a stored `local` removes
       the `null` entry;
     - empty for anything item 3 refuses, and while the profiles are unread (null).
   - **The Jobs row.** It shows "Change target…" next to the Run slot whenever that list is non-empty. That
     includes the disabled "Run on <name>" row and the deleted-profile note.
     - Choosing a target calls `retarget_mcp_draft`, then the row reloads the job.
     - The reasons badge shows the `retarget` row and any new P4.
     - The Run slot then follows the new `mcp_target` through the unchanged `runSlot`.
     - A refusal is shown as the command's text.
   - **The TS run-target rule.** It does not check `slot_count` or the host the way Rust's `run_target`
     does. That gap already exists for Run, and the Rust refusal is the backstop.
   - **Nothing else in the UI changes.** No combined "retarget and run": F4 keeps the memory verdict visible
     before Run. `runSlot` is not changed. `autoRunRefusal` changes only in its text (item 6).
8. **One unit, M4d.**
   - **Part A** (implementer `opus`: a writer that changes a guarded column, plus a lock-ordering fix):
     - the core (`mcp/retarget.rs`: phase 1, phase 2, the post-condition, the reasons and the audit row) and
       its Tauri command;
     - the two transition checks and the reworded refusal;
     - the read-tool text, the cap and the re-measured lengths, and the doc comments;
     - the TS `retargetOptions` pure helper and the command's TS type (the TS `Job` stays as it is);
     - item 2's pin;
     - the wiki pages in item 10, and the `log.md` entry, in the same change.
   - **Part B:** the Jobs row action and its wiring. Then Anton's live gate.
   - **No schema change**, so no database backup is required. Part A touches `src-tauri/`, so `tauri dev` is
     stopped first.
9. **Controls.** Each must turn its suite red.
   - **The core.**
     - `%maxcore` not re-fitted. The stored input's `%maxcore` must equal `mcp_maxcore(new)`, using a server
       whose facts make `mcp_maxcore(server) ≠ mcp_maxcore(local)`, so the check cannot pass by coincidence.
     - A byte outside the `%maxcore` line changed: the post-condition fed a wrong edit through its seam
       (item 3) must refuse it, and the job must be unchanged.
     - `mcp_target` not written, or written from the old target.
     - P4 not recomputed. Use a pair of targets whose verdicts differ (`Unknown` for a target without facts vs
       `Fits`), in both directions: an old P4 kept, and a needed new P4 missing.
     - The old P4's text missing from the `retarget` row.
     - Any of P1–P3, P5 or a `submit` row dropped or reordered.
     - The `retarget` row missing, or lacking `from`, `to` (names and ids) or both `%maxcore` values.
     - With two 200-byte profile names and a long old P4, the clipped message still holds both `%maxcore`
       values and fits within 400 bytes.
     - Each refusal of item 3 accepted: a user draft, `submitting`, a non-draft, legacy, auto-retry, a
       non-run-target profile, a missing profile, the same target, and an input without exactly one
       `%maxcore`.
     - A deleted-profile draft refused (it must be allowed).
     - Phase 2 writing after the row's `input_content` or `mcp_target` changed since phase 1. The test drives
       the split cores with a mutation between them.
     - Phase 2 accepting a profile that phase 1 saw as a run target but that is no longer one.
     - The audit row missing, or written outside phase 2's transaction. **Trigger:** a test drops
       `mcp_audit` (or installs a `BEFORE INSERT` trigger that `RAISE(ABORT)`s) before phase 2. The
       retarget must then fail and leave the job's input, target and reasons unchanged. (The `args` CHECK
       cannot be the trigger, because `args_column` truncates.)
     - **The mirror:** a trigger that makes the `jobs` UPDATE fail must leave no `app:retarget` row. This
       catches an audit row written first, in a transaction of its own.
     - Phase 1 holding `DbState`: through the `RetargetWorld` seam (item 3), `try_lock` must succeed inside
       both callbacks.
   - **The transitions.**
     - `queue_draft_conn` queuing an MCP draft whose `mcp_target` is a profile.
     - `persist_submit` persisting an MCP draft on a profile other than its `mcp_target`.
     - Each is tested with the check removed: red.
     - **A legacy MCP draft (NULL) passes both transitions**: an automatic retry of a pre-v25 original still
       persists. The control turns the full `refuse_off_target_conn` into the transition check: red.
     - The existing step-B, auto-retry and user-draft tests stay green.
   - **Item 2's pin.** End-to-end through `create_job` for two targets. The control injects a
     target-dependent line: red.
   - **The read tools.** A const test fails if the `requested_target` meaning lacks the Anton/retarget clause.
     The re-pinned lengths fail on any unmeasured wording change. Both new caps are pinned.
   - **The UI.**
     - `retargetOptions` including the stored target (`local` stored → no `null` entry), a disabled profile,
       a duplicate Local, or anything for a user, legacy, submitting or auto-retry draft.
     - The row offering the action while the profiles are unread.
10. **Pages the unit updates.**
    - `wiki/modules/mcp-server.md`: the stored-target paragraph (now with three writers), the target guard,
      the two target fields, the measured description lengths, and the audit table.
    - `wiki/modules/tauri-core.md`: the new command; the v25 entry's "never rewritten"; the transition check;
      the quoted old refusal text in the `submit_job` entry.
    - `wiki/modules/execution-backends.md` and `wiki/modules/remote-jobs.md`: the two transitions, and the M4c
      sentence at the "runs on the target Claude assembled it for" line.
    - `wiki/modules/frontend.md`: the Jobs row's "Change target…".
    - The code docs:
      - `models/job.rs`'s `mcp_target` field doc ("never rewritten");
      - `mcp/steps.rs`'s module doc ("The stored target") and `refuse_off_target_conn`;
      - `mcp/audit.rs`'s table and `src/mcp/audit.ts`;
      - `db.rs`'s v25 note;
      - `src/jobs/claude.ts` / `remote.ts` where they say no other target is offered.
    - **At acceptance**, in the commit that accepts this amendment:
      - `ROADMAP.md` gains the M4d line;
      - `wiki/index.md`'s ADR-027 line names the amendment;
      - pointers here are added at M4c items 2 and 3, decision 5's "When Anton runs a PROPOSED job", and
        decision 7's `get_job` row;
      - `wiki/log.md` gains a `decision` entry.
11. **Live check.**
    - A uni-targeted PROPOSED draft is retargeted to Local while uni's run target is off.
      - Its row shows the `retarget` reason with both `%maxcore` values and the old P4, and P4 recomputed for
        this machine.
      - Run starts it locally.
      - `get_job` from a research session shows `requested_target = "local"` and the `retarget` reason.
      - Settings → MCP shows the `app:retarget` row.
    - The "Change target…" list does not contain the non-run-target profile.
12. **Accepted limits.**
    - **A refreshed `%maxcore` on the same target is not offered** (item 3). M4c item 9's staleness stands.
    - **A profile whose facts change between phase 1 and phase 2** but stays a run target leaves `%maxcore`
      fitted to the facts phase 1 read. This is the same staleness as M4c item 9. A change that removes it as
      a run target is refused (item 3).
    - **The P5 row may name the old target**, because it records Claude's call.
    - **An automatic-retry draft cannot be retargeted.** One that stays a draft after its upload check failed
      is run on its original's target, or deleted.
