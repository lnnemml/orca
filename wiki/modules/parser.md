# Module: Result parsing

**Status:** both tiers are built. The **streaming tier** (minimal result extraction + the
incremental convergence parser) is described in full on this page. The **authoritative tier is
COMPLETE** — all four Rust artifact readers (`.property.txt`, `.hess`, `_trj.xyz`/`.xyz`,
`orca_2json`) are built, tested, and wired end-to-end into the job pipeline via `results.rs` (job →
`parsed`). That tier has its own page — **[artifact-readers.md](artifact-readers.md)** — and is not
re-described here beyond the boundary below. Per
[ADR-012](../architecture/adr-012-output-parsing-ownership.md) it is **Rust over ORCA's structured
artifacts**, not a sidecar/cclib parse (cclib crashes on ORCA 6.1.0 output — see
[parse-sources.md](../orca/parse-sources.md)).

## Responsibilities & boundaries

Turn ORCA output into structured data. Two tiers, by design:

1. **Streaming tier (Rust, during a run)** — lightweight, tolerant regexes over incoming log
   lines for live UI only: SCF iteration energies, per-cycle geometry energy, gradient norms vs
   convergence criteria. Tolerant to partial lines; **never authoritative**.
2. **Authoritative tier (Rust, over structured artifacts — ADR-012) — COMPLETE.** After a run, own
   parsers read `.property.txt` (energies, geometry, charges, dipole, thermochemistry), `.hess`
   (signed frequencies, normal modes, IR), `_trj.xyz`/`.xyz` (trajectory, final geometry), and
   `orca_2json` over `.gbw` (MO energies/occupations) → SQLite `results`. **All four built, tested,
   wired** — the detail lives in **[artifact-readers.md](artifact-readers.md)**. Everything the
   Results screen shows comes from here. `output.out` is **not** an authoritative source (rule #5 —
   the multi-MB *log* is never parsed whole; the small structured artifacts are read whole and
   capped). cclib is **not** used. Part A of the parse-sources probe verified every artifact's atom
   order equals the input order, so each artifact's position→`AtomId` map is the identity today; the
   readers enforce that with per-block/per-frame order + Bohr→Å post-conditions.

Formats and the ORCA-6 output gotchas these parsers rely on are documented in
`wiki/orca/output-files.md`.

## Streaming convergence parser (`src-tauri/src/convergence.rs`)

Tier 1, feeding the live convergence dashboard. A `ConvergenceParser` is fed the **same** stdout
stream `local_backend::drive_job` already tails, one line at a time, so `output.out` is never
re-read while running (domain rule #5). `feed(line)` returns `Option<ConvergenceEvent>`
(`Scf(ScfPoint)` | `Opt(OptPoint)`, internally tagged on `kind` for the frontend). `drive_job`
batches events on the same cadence as logs and emits `job:convergence`; the `read_job_convergence`
command replays a finished/running job's `output.out` (via `BufReader`, line by line) through a
fresh parser for backfill.

What it parses:

- **SCF iterations** — tolerant row parse (int iter, negative-decimal energy, ≥3 numeric fields),
  **gated to inside an `Iteration … Energy (Eh)` table**. The gate is essential: Freq normal-mode
  eigenvector rows have the *identical* shape and would otherwise leak in as bogus SCF points
  (verified against a real Opt+Freq run — the ignored `real_full_outputs_parse_sanely` test
  asserts no near-zero "SCF" energy leaks). `cycle` = current opt cycle (0 for a single point),
  read from `GEOMETRY OPTIMIZATION CYCLE N` markers.
- **Geometry convergence** — a state machine over the `|Geometry convergence|` block; each
  `name value tolerance YES|NO` row → a `Criterion`; the closing dashed rule (after ≥1 criterion)
  emits an `OptPoint { cycle, energy, criteria }`. Criterion count is **not** hardcoded (cycle 1
  has 4, later cycles 5, OptTS more).
- **Per-cycle energy** — reuses `result_extraction::extract_final_energy` on the
  `FINAL SINGLE POINT ENERGY` line (one line at a time), attached to the cycle's `OptPoint`.

**Not in SQLite** — convergence data is derived on demand from `output.out` (cheap to re-parse,
avoids schema churn and a write path during the hot streaming loop). Fixture:
`src-tauri/tests/fixtures/opt_output_excerpt.txt` (two real C₂H₆ cycles). The frontend mirror +
dashboard live in `src/convergence/` (see `modules/frontend.md`).

## Result extraction (`src-tauri/src/result_extraction.rs`)

Minimal Rust extraction, run once when a job completes (in `local_backend::drive_job`, **before**
the terminal `job:status` event) over a 64 KB tail of `output.out` (`RESULT_TAIL_BYTES`).
Persisted via `set_job_results_conn` into `jobs.energy` / `jobs.wall_time`.

- **`extract_final_energy(tail) -> Option<f64>`** — regex `FINAL SINGLE POINT ENERGY\s+(-?[\d.]+)`,
  takes the **last** match (optimizations reprint it each cycle; the last is the converged value).
  Hartree.
- **`extract_wall_time(tail) -> Option<f64>`** — regex over
  `TOTAL RUN TIME: <d> days <h> hours <m> minutes <s> seconds <ms> msec`, returns total seconds.

Both regexes compiled once via `std::sync::LazyLock`. Unit-tested with fixture strings; also
asserted against genuine ORCA output in the ignored `real_orca_water_single_point_completes` e2e
(energy ≈ −76.419 Eh).

**Why a 64 KB tail, not the 5 KB completion tail:** a Freq / Opt+Freq run prints the final energy
well before EOF (normal modes + thermochemistry follow), so a small tail can miss it.

**Deliberately minimal** — only the two numbers the job list needs *during/right after* a run. The
rich, authoritative parse (geometries, frequencies, spectra, MOs) is the **Rust artifact-reader
tier** (ADR-012, [artifact-readers.md](artifact-readers.md)), which runs on completion and is what
the header energy is re-sourced from (`jobs.energy` is overwritten from `results` — a 64 KB tail can
miss the final energy on a large molecule; see [debugging/007](../debugging/007-phase1-decisions-phase3-outgrew.md)).

## Mayer bond orders (`src-tauri/src/parse/mayer.rs`) — the seventh reader

The **computed, authoritative** bond order of the final structure (contrast the editor's *geometric*
estimate from bond length). Source is the **unbounded `output.out` log**, so it is **streamed** (rule
#5): one candidate block at a time, keep the LAST (for an Opt/OptTS the converged structure). Format:
`B( i-El , j-El ) : order`, several per line, indices **0-based**, keyed by the same order as
`final_geometry`. Post-condition (rule #9): every pair's index is bounds-checked against the atom
count — an index ≥ `natoms` is a **loud** `Malformed`, never a silently-kept bad pair.

**A negative bond order is VALID data, not malformed.** ORCA prints *every* pair with `|BO| >
threshold`; a through-space, non-bonded pair is legitimately negative (real codeine-cation re-opt:
`B( 10-O , 18-C ) : -0.1016`). Stored EXACTLY — no `abs()`, no flip, no drop (honest-or-absent). An
earlier `!(order > 0.0) → Malformed` guard held that premise falsely and rejected a valid, converged
job's *whole* results-parse; removed in [debugging/023](../debugging/023-mayer-negative-bond-order-and-fatal-auxiliary.md).

## Fatal vs auxiliary readers

Not every reader failure is fatal. An **essential** reader failing aborts the whole parse (the result
would be meaningless without it); an **auxiliary** reader failing must NOT hold the essential results
hostage — it goes `None`, the essential result still stores, and the job still reaches `parsed`.

| Reader | Class | On failure |
|---|---|---|
| `.property.txt` (energy/geometry/charges/dipole/thermo) | **essential** | `ParseFailed` — abort |
| `.hess` (frequencies) when present + converged | **essential** | `ParseFailed` — abort |
| `_trj.xyz` (trajectory) + cycle-energy cross-check | **essential** | `ParseFailed` — abort |
| `orca_2json` (orbitals) | **auxiliary** | `None`, `eprintln!` **+ a visible `parse_warnings` entry** |
| **Mayer** bond orders | **auxiliary** | `None`, `eprintln!` **+ a visible `parse_warnings` entry** |
| **dipole** (`.property.txt $SCF_Dipole_Moment`) | **auxiliary** | `None` **+ a visible `parse_warnings` entry** (present-but-malformed only) |

Both auxiliary readers surface the SAME way now: a caught `Err` pushes a `parse_warnings` string
("Mayer bond orders not parsed: …" / "Orbitals not parsed: …"), rendered VISIBLY in `ResultsCard`, so
the UI says *why* the property is empty (it FAILED, not "wasn't computed") — the honest-or-absent
surface (rule #9). Orbitals joined this convention on 2026-09-10 via the exact Mayer mechanism (no
second visibility path): the orbital pipeline computes before `results` is assembled, so its two caught-
`Err` arms (`ensure_gbw_json` spawn error, and the reader/geometry `verify` error) buffer into a local
`orbital_warnings` that is `append`ed onto `results.parse_warnings` right after the results are built —
same sink, evaluation order and `None` semantics unchanged. **With that, the caught-`Err` auxiliary
class is CLOSED**: every silent-degrading, caught-`Err` auxiliary reader (Mayer + orbitals) now carries
a visible reason.

Not warned (correctly): the orbital pipeline's two non-`Err` absences — `None` (no configured ORCA
path) and `Ok(None)` (no `.gbw`) — are **absent-is-normal**, not failures, and push nothing.

**The absent-vs-malformed class — `dipole()` now honest (2026-09-10).** A related concern is the
**absent-is-normal accessor that silently defaults** instead of distinguishing absent from malformed.
`dipole()` was the tracked instance: a present-but-malformed `dipoleTotal` block fabricated `(0,0,0)`
(indistinguishable from a valid zero dipole; feeds ECD rotatory strength → a plausible WRONG spectrum).
It is now `Result<Option<Dipole>, ParseError>`: block **absent → `Ok(None)`** (quiet, absent-is-normal
— probe: 26/117 files carry no block), block **present but malformed → `Err`** routed into
`parse_warnings` (the same visible sink, seeded in `from_verified` since dipole is computed before the
struct literal exists). A probe (141 blocks / 91 files, ORCA 6.1.0) established `&dipoleMagnitude` +
`&dipoleTotal` are always co-present, so both are mandatory-when-present — the block is valid
COMPLETELY or malformed COMPLETELY, never half-fabricated. Negative control:
`dipole_present_but_total_truncated_is_malformed` +
`malformed_dipole_is_non_fatal_and_leaves_a_visible_warning` go red if `unwrap_or(&0.0)` is restored.
See [debugging/024](../debugging/024-dipole-total-silent-zero-default.md) (FIXED).

**Remaining known-benign default (honest completeness).** `hess.rs` `ir_spectrum` returns
`t_au` (transition-dipole magnitude) defaulted for a legitimately-short IR row format; that column is
**unconsumed** downstream, so a default there animates nothing wrong. It is left as-is intentionally —
recorded here so the matrix is complete and honest, not silently omitted.

**Re-parse of existing jobs — `commands/reparse.rs`.** One per-job core, `reparse_one_conn`, serves
both the job detail's **"Re-parse results"** button (`reparse_job` → `reparse_job_conn`, offered for
`completed && error_message` jobs) and the **bulk** pair `list_stale_parse_jobs` (read-only dry run)
/ `reparse_stale_jobs` (Settings → Results parser). Stale = a `parsed`/`completed` job whose results
row has `parser_version < PARSER_VERSION`, or a `completed` job whose `error_message` has a LINE
starting with `RESULTS_PARSE_FAILED_PREFIX` (`results parse failed: `, the one spelling the poller and
the re-parse write; `results_parse_failed_message` always writes it as one line). The transition is the
post-completion parse's (`Parsed` → `parsed` + the authoritative energy; `ParseFailed` → stays
`completed`, reason recorded; `NoArtifact` → `completed`), plus retiring a recorded results-parse
failure on `Parsed`/`NoArtifact` — so a SOLVATOR job ends `completed` without its old "27 vs 75" error
and a K⁺ Freq ends `parsed`. **Only that line is the re-parse's:** `error_message_with_parse_failure`
removes it (success, `NoArtifact`) or replaces it in place (a new failure; first when there was none,
the poller's order) and keeps every other line byte for byte — the remote poller's ended-first note
(`poller::ENDED_FIRST_NOTE`) survives. **No downgrade:** a `parsed` job keeps its row, status, energy
and message untouched and is reported `kept_previous_parse_failed` ("parse failed: …; previous results
kept") or `kept_previous_no_result` (the current parser stores no results for its job type — GOAT,
SOLVATOR — or its `input.property.txt` is gone; not a failure). Each job runs in its own transaction (a
failure after the row is written rolls it back — the previous row is never lost); the bulk run takes the
DB lock per job, runs off the IPC thread and emits only `reparse:progress` (k of N) after each job —
**never a per-job `job:status`** (`emit_after_job`; ~640 of them froze the window at the live gate,
each making two screens re-read over IPC; no listener needs the terminal-to-terminal move); one run
at a time (`BulkRunGuard`, a second is refused with `Conflict`); a lock
that fails mid-run stops the run — that job `error`, the rest `skipped`, the outcomes so far returned;
a job without its directory on this machine is `skipped`; a `failed`/`cancelled`/`lost` job is never
re-parsed. Never automatic (no pass at startup) — Anton triggers it. Tests: `commands/reparse_tests.rs`.

## Notes

- Keep a fixtures library of real artifacts (per ORCA version, per job type) — `.property.txt`,
  `.hess`, `_trj.xyz`, `orca_2json` output — as regression safety when ORCA formatting shifts
  between versions. Format stability across ORCA versions is **unmeasured** (ADR-012 caveat);
  `sidecar/probes/parse_sources.py` re-runs on every ORCA upgrade to catch a format change
  before the parsers silently misread it.
