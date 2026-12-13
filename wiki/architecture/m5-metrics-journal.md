# M5 metrics journal

The plain metrics journal that ROADMAP's **M5** (ADR-027, the live research gate) asks for: human
interventions, compute cost from the audit log and the jobs, false acceptances marked by Anton at the
chemistry gate, recoveries. It is the measured ground for two later decisions, neither taken here:

- **ADR-028, the Scientific Validator** — designed right after M5, shaped by where Claude actually erred
  (`wiki/log.md`, 2026-11-24).
- **Any widening of the grant** (allowlist, CPU-hours, molecule size) — its own ADR, justified by these
  numbers, not by impression (ROADMAP, "Autonomy only on measured grounds").

The research run is the sultone cyclisation study (`~/Documents/research/sultones`, read-only for this
repository). Entries are append-only, newest last. Each entry names who counted, from what, and what it
does **not** cover.

## Entry 1 — 2026-12-05: Stages 1, 2, 4 (steps 1–2), 609 jobs

**Counted by** the research orchestrator from a copy of `orcastudio.db` taken 2026-12-05, jobs of the
Stage 1, 2 and 4 groups only. Source: the research folder's
`notes/handoff-orcastudio-2026-12-05.md`; the dated observations behind it are in its
`wiki/tooling/orcastudio-mcp.md`, `wiki/tooling/orcastudio-ux-job-organization.md` and
`notes/journal.md` (2026-11-23 … 2026-12-05). Not recounted by this repository.

**Chain covered.** GOAT → Opt+Freq → SP (the M5 definition), and beyond it: scans, OptTS, IRC, NEB-TS,
SOLVATOR, K⁺(DMF)ₙ clusters. Anton passed the chemistry gates of these stages.

### Jobs by origin

| origin | jobs | by type |
|---|---:|---|
| `mcp` | 585 | 446 SP, 82 Opt(+Freq), 30 OptTS, 19 GOAT, 2 scans, 2 IRC, 2 SOLVATOR, 1 Freq |
| `user` | 24 | 13 Opt(+Freq), 10 SOLVATOR, 2 NEB(-TS) |
| total | 609 | |

The `user` jobs are what the agent could not submit itself: NEB (by ADR-027's rule), `%DOCKER` (the
header grammar, A2 below), and SOLVATOR clusters (no SOLVATOR source, A1/B3).

### PROPOSED (the job carries `mcp_reasons`)

57 jobs. A job can carry several reasons, so the counts overlap:

| reason | jobs | what triggered it |
|---|---:|---|
| P1 | 43 | a new species (`molecule:` source) |
| P2 | 34 | a block outside the allowlist: `{B … C}` constraints, `%solvator` |
| P3 | 1 | the source check (a Freq/IRC from a converged OptTS; suspected `converged = null`, A4) |
| P5 | 1 | the 100 in-flight ceiling |

### Parse failures after a normal ORCA termination

- **13 jobs** ORCA finished normally but the app's parse failed:
  - SOLVATOR, `length mismatch in geometry` — 9 × "expected 27, got 75", 3 × "expected 39, got 51";
  - the `.hess` of the single atom K⁺ — 1 (trans/rot mode count, A6).
- **22 further `mcp` jobs** are `completed`, not `parsed`: GOAT, whose ensemble is not parsed (A3).

### Losses and recoveries

| outcome | jobs | note |
|---|---:|---|
| `lost` | 1 | `9d9f775b…`, uni restarted mid-run; resubmitted by hand (no automatic retry then; since ADR-024 o29, A8, a job lost to a server restart is retried once automatically as a new job) |
| `failed` | 1 | an ORCA failure |
| `cancelled` | 1 | |

### Human interventions outside MCP

**Not counted exactly — regular.** Anton's hand work:

- importing molecules the agent cannot reference: IRC endpoints, ± displacements along a mode,
  SOLVATOR clusters;
- submitting NEB and `%DOCKER` jobs;
- moving jobs between groups and renaming groups.

The research orchestrator's scripts outside the app:

- displacement along a normal mode;
- a mode's composition by fragment, and |cos| between the modes of two jobs;
- cutting clusters out of `input.property.txt` (Bohr → Å);
- comparing the coordinates of two sources (this caught a job built on the wrong source,
  `6bd3659a…` instead of `d316e31a…`);
- 1 atm → 1 M and the other standard-state corrections, the effective barrier;
- an SI archive with the job codes.

### Not measured in this entry

- **Compute cost** from `mcp_audit` and the jobs' times. Note that `started_at_utc` is null for jobs
  finished while the app was down, and `completed_at` is the collect time — those are the app's own
  events, not the run. The real run is `get_job`'s `run_started_at_utc` / `run_ended_at_utc` / `run_s`
  (both ends on the clock `run_clock` names) and `list_jobs`' `run_s` (ADR-024 o28, A10). Experiment
  metrics from `mcp_audit` filter `tool NOT LIKE 'app:%'`: since ADR-024 o29 (A8) the app writes its own
  rows there (`app:auto_retry`, an automatic retry of a lost job — no grant, not an agent's call).
- **False acceptances** — Anton's to mark at the chemistry gate. Known candidates from the research notes:
  the missed MeO–S bond in the TS C–O/H·K⁺ (found by a script, not by the app), and the wrong-source
  job above.
- **An exact count of hand interventions.**

The bug and gap letters (A1–A12, B1–B13, C) refer to the handoff's list; their status against the code
is in `wiki/log.md`, the 2026-12-05 session entry.
