# ORCA geometry-optimization convergence verdict (rule #10, measured)

Two exact markers ORCA prints in `output.out` decide whether a geometry optimization converged. Both
measured from real runs on the dev machine — the manual is not the source.

## The two markers

| Verdict | Exact marker (substring) | Measured in |
|---|---|---|
| **Converged** | `*** OPTIMIZATION RUN DONE ***` | `dexketoprofen_output_tail.out:1061` (a converged r2SCAN-3c Opt+Freq) |
| **Not converged** | `The optimization did not converge but reached the maximum` | the Diels-Alder OptTS job `e710c8b8…`, `output.out:44735` |
| **Not applicable** | *(neither present)* | a single point / Freq-only / GOAT — no optimization to judge |

- **Where they sit — not always near the end.** The not-converged marker sits ~115 lines before
  `****ORCA TERMINATED NORMALLY****` (the failed optimization is the last thing that runs). The
  converged marker of an **Opt+Freq** precedes the whole frequency section: on the 33-atom
  dexketoprofen it is ~164 KB before the end (line 1061 of 3527). So no bounded tail is safe for the
  converged case; the verdict is read over the **whole** output, streamed line by line (rule #5 — the
  log is never loaded whole). A 64 KB tail (parser v6) stored `converged = null` for such jobs
  (2026-12-05 audit: 24 of 28 converged Opt/Opt+Freq research jobs; 102 of the local job outputs).
- **Several markers in one output.** A relaxed scan prints one `*** OPTIMIZATION RUN DONE ***` per
  scan step (measured: 6, 15, 19, 144 on real scans; a scan is routed to its own profile parse and
  never uses this verdict). Compound jobs or chained optimizations can print more than one. The rule:
  the **last marker in the file decides** — the last optimization to finish. Over every local real
  output (695 `output.out` files, 2026-12-05) no output holds both markers, and wherever the old 64 KB
  tail held a marker (114 outputs) the last-marker verdict equals it.
- **An earlier optimization that did not converge.** The verdict stays the last marker's, and the
  same streamed pass records a warning beside it: `earlier_not_converged` is true when a not-converged
  marker comes **before** a converged last marker (a multi-step `%compound` / `$new_job` output whose
  final optimization converged after an earlier one ran out of cycles). It is a guard — 0 of the 695
  outputs hold both markers. Stored as `ParsedResults.earlier_not_converged: Option<bool>`: `None` when
  not checked (no readable output, a scan/NEB, or a row from parser v6 or earlier), never a guessed
  `false`. The Results card shows a one-line warning when it is true beside a converged verdict, and
  MCP `get_results` serves it next to `converged` (Anton, 2026-12-05).
- The not-converged sentence is **wrapped** by ORCA (`… reached the maximum \n number of
  optimization cycles.`), so we match only the stable **leading prefix** — verified byte-for-byte
  against the real line (which even has a trailing space after `maximum `, correctly ignored). The
  prefix is on one line, so a per-line match sees it.
- **Exact-substring** — never fuzzy. A single point prints `SCF CONVERGED` (a *different*
  convergence), which must NOT be read as an optimization verdict; keying on the exact optimization
  markers is what keeps an SP `NotApplicable` and never flagged.

## Why this is a first-class verdict: TERMINATED NORMALLY ≠ converged

The measured trap (the whole reason for this unit): the Diels-Alder OptTS **exhausted its 50-cycle
budget without converging**, yet ORCA still printed `****ORCA TERMINATED NORMALLY****` and **exited
0**. So the completion detector (domain rule #6 — marker + exit code) correctly marked the job
`Completed`, and it read as a clean success. The optimization verdict is the **quality flag** the
completion status alone cannot carry.

## The `.hess` mismatch is a CONSEQUENCE, not a separate bug

The DA OptTS was `! r2SCAN-3c OptTS Freq TightSCF` with `%geom Calc_Hess true end` — ORCA computes
the Freq Hessian **at the seed** at the START. When the optimization then runs 50 cycles without
converging, the **final** geometry is many steps from the seed, so the `.hess`-vs-final-geometry
post-condition (`artifact-readers.md`, the distance-based rule #9 check) legitimately fires a
geometry mismatch. That mismatch is the **expected downstream consequence of non-convergence**, not
an independent parser defect — so when the verdict is `NotConverged`, the parse flow **skips `.hess`**
(frequencies off a non-stationary point are meaningless anyway) and reports "did not converge"
instead of the misleading `.hess: geometry mismatch`.

## How the app uses it

`optimization_verdict_of_file(path) -> io::Result<OptVerdict>` (`{Converged, NotConverged,
NotApplicable}`, `src-tauri/src/convergence.rs`; the pure core is `optimization_verdict_from_reader`
over any `BufRead`) is read in `results::parse_and_store` **before** the `.hess` branch (an unreadable
output is `NotApplicable`, never a guessed verdict),
stored as `ParsedResults.converged: Option<bool>` (`Some(true)` / `Some(false)` / `None`). Only
`Some(false)` drives a UI state — a "did not converge (max cycles)" banner on the results card; a
converged opt (`Some(true)`) and a non-optimization job (`None`) render as a clean completed job.
See `modules/artifact-readers.md` (the parse-flow ordering) and `wiki/orca/optts.md`.

**Not fixed here (named, separate concern):** *why* the r2SCAN-3c OptTS did not find the TS from the
XTB Diels-Alder seed is a **chemistry** question (seed quality / the TS search), not a status-honesty
one. This unit makes the tool tell the truth about the run; it does not change the OptTS recipe.
