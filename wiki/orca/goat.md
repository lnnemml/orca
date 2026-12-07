# GOAT — conformer search (`! XTB GOAT`)

Domain knowledge gained **by running it**, not from memory (gotchas.md rule).
Source run: n-butane (C₄H₁₀, 14 atoms), **ORCA 6.1.0**, 2026-07-28, isolated job
dir, full-path `/opt/orca/orca`. GOAT = *Global Optimizer for Atomistic Topology*;
it explores the conformational space from one starting geometry and writes an
energy-sorted ensemble. Chemistry background: `wiki/chemistry/conformers.md`.

## What appears in the job directory

A GOAT run litters the dir (~40 files for butane): per-candidate scratch
(`<name>.goat.<block>.<iter>.*`), intermediate ensembles
(`<name>.finalensemble.globaliter.<N>.xyz`), and the usual ORCA files
(`.gbw`, `.out`, `.property.txt`, …). **Only two output files matter** for us:

- **`<name>.finalensemble.xyz`** — the conformer ensemble (multi-frame xyz).
- **`<name>.globalminimum.xyz`** — the single lowest-energy conformer.

Completion is the usual `****ORCA TERMINATED NORMALLY****` (domain rule #6).

**A GOAT `.property.txt` must NOT be parsed as a single structure.** A GOAT run writes a
`.property.txt` (and `_trj.xyz`) like any ORCA job, but its content is the internal optimization
**cycles** of one candidate, not a meaningful single result — measured: a butanone GOAT has **17
`$Geometry` blocks**, and the first `$Geometry` ≈ the input, so the single-structure readers would
happily accept it and drive the job to `parsed`, surfacing a misleading "17 optimization cycles"
trajectory and hiding the ensemble. So a GOAT job's authoritative result is the **ensemble**, and
`results.rs::parse_and_store` **routes a GOAT input past the single-structure readers** (returns
`NoArtifact` → the job stays `completed`), exactly as it routes a relaxed scan to profile-only. See
`wiki/debugging/017-goat-parsed-hid-ensemble.md`.

## Comment-line format (verified — do not assume)

**Ensemble** (`finalensemble.xyz`), per structure:

```
14
-13.6651277570 converged=true
C   1.939391853645...  0.077374061521...  0.243041820526...
... (14 atom rows, ~20-decimal coordinates)
```

- The comment is **`<energy> converged=<bool>`**. Energy is the **leading
  whitespace token**, in **Hartree (Eh)**. **No structure index** in the comment.
- **The Eh unit is measured (probe 2026-12-06, rule #11):** in all 28 stored xTB-level GOAT dirs
  (9 `! XTB GOAT`, 19 `! XTB GOAT ALPB(DMF)`), E₀ equals the `output.out` literal
  `Lowest energy conformer    : <E> Eh` (6 decimals) within 4.6e-7 Eh (ratio 1.0000000), and
  ΔE = (E_k − E₀) × 627.5094740631 reproduces the "Final ensemble info" table's
  `Energy (kcal/mol)` column (3 decimals) for every row, max |difference| 0.0005 kcal/mol (the print
  rounding). Example `c6a2c1b4…`: (−7.5832080456 − −7.5871830108) × 627.5094740631 = 2.4943 against
  ORCA's 2.494. Members are sorted ascending (lowest first); xyz frame k is ORCA's conformer k (same
  count, indices 0…n−1). Cross-checks must use the print precision as their tolerance (the comment
  has 10 decimals). **DFT-level GOAT: UNDETERMINED** (none stored).
- **The block to stream for a per-call check** (never read `output.out` whole, rule #5): header
  `^\s*#\s*Final ensemble info\s*#\s*$`; rows (tab-indented)
  `^\s+(\d+)\s+(-?\d+\.\d+)\s+(\d+)\s+(\d+\.\d+)\s+(\d+\.\d+)\s*$` = k, ΔE (kcal/mol), degeneracy,
  % total, % cumulative; terminator and Eh literal `^\s*Lowest energy conformer\s*:\s*(-?\d+\.\d+)\s*Eh`.
  The per-candidate `FINAL SINGLE POINT ENERGY` lines belong to the iteration optimizations, not
  to the ensemble.
- **ORCA's `% total` column is its own Boltzmann population at 298.15 K** (measured 2026-12-06 over
  the same 28 dirs, 793 rows): weights from the comment energies (627.5094740631 kcal/mol per Eh,
  R = 1.987204259e-3 kcal/(mol·K), 298.15 K) match it within 0.00498 percentage points (print
  rounding 0.005). Every `Degen.` value was 1, so how ORCA folds degeneracy in is UNDETERMINED.
- **Global minimum** (`globalminimum.xyz`) uses a *different* comment: just the
  **energy, no `converged=` flag**. (Its geometry == the ensemble's first frame.)

`parseEnsemble` (`src/scene/ensemble.ts`) reads the leading token as the energy and
leaves it `NaN` if it isn't a finite number — it never invents one.

## Count, ordering, and the "below 3 kcal/mol" gotcha

- n-butane → **5 structures in `finalensemble.xyz`**, **sorted ascending by
  energy** (global minimum first): −13.66513, −13.66418, −13.66104, −13.66041,
  −13.65725 Eh.
- **The file count = the table-row count ≠ the summary count** (measured on 28 dirs, e.g. `04aeca22…`: 29 frames, 29 rows, "below 3 kcal/mol: 19").
  **The file count ≠ the summary count.** The output log says *"Conformers below
  3 kcal/mol: 4"* — but the file holds **5** (the 5th sits at ~4.9 kcal/mol, above
  the 3 kcal/mol window). So trust the file, not the log summary, for how many
  structures you actually get. (Butane has 3 physical conformers — anti + two
  degenerate gauche; GOAT's xTB-level ensemble lists 5 before dedup/Boltzmann.)

## ⚠️ Atom order is PRESERVED — verified on every structure

**On the n-butane run, the element order in every one of the 5 ensemble
structures is identical to the input** (`C C C C H H H H H H H H H H`). This is
the load-bearing fact: `replaceFragmentAtoms` (ADR-008 index-space invariant)
throws if composition changes, so order-preservation means a chosen conformer can
be dropped straight back into a fragment **without any atom mapping**. If a future
ORCA version reorders atoms, 2.5.1b's substitution breaks — re-verify on upgrade.

## Cost and `%pal` — GOAT reacts strongly (queue-relevant)

GOAT runs **many independent optimizations**, so it is embarrassingly parallel —
and it **honours `%pal`**, but *across candidates*, not within one:

| run | wall time (ORCA `TOTAL RUN TIME`) |
|---|---|
| no `%pal` (1 core) | **4 min 20 s** |
| `%pal nprocs 4 end` | **1 min 13 s** (~3.5×) |

The GOAT iteration table shows **`NProcs 1` per iteration even with `%pal 4`**, and
iterations **complete out of order** (0, 2, 3, 1…) — i.e. `%pal N` runs N candidate
optimizations concurrently, each single-threaded. **Implication for OrcaStudio:**
GOAT is *slow* (minutes even for butane; much longer for real substrates) and the
queue runs concurrency = 1 (domain rule #4), so a GOAT job **blocks the queue for
its whole duration**. Give GOAT jobs a `%pal` (near-linear speedup) and treat them
as long-running — the UI (2.5.1b) must not imply it's instant.

## Charge and multiplicity

The neutral butane run used the plain **`* xyz 0 1`** header — **no GOAT-specific
keyword for charge**. The `* xyz charge mult` header is ORCA's universal charge
mechanism and xTB/GOAT read it, so a charged fragment (e.g. BH₄⁻, `* xyz -1 1`)
uses the same header (mechanism is standard; a charged-fragment GOAT run would be a
belt-and-braces confirmation, not yet done). `goatInputForFragment` uses
`fragment.charge` (GOAT runs on **one fragment in isolation**, so the fragment's
own charge, not the scene's `totalCharge`) and multiplicity 1 — safe for the
closed-shell library fragments (all even electron count); an open-shell fragment
would need it set.

## Convergence panel on a GOAT job (2.5.2a)

The live convergence dashboard parses SCF/opt cycles out of the output. On a GOAT
run those cycles are **the inner geometry optimisation of one candidate conformer**,
not the search itself — GOAT optimises many candidates in sequence, and the output's
"cycle N, m/5 criteria met" belongs to whichever one is currently being refined. So
the per-cycle **progress bar is actively misleading**: it fills to 100 % as *this*
candidate's opt converges while the overall search still has minutes and many more
candidates to go.

Fix: `isGoatInput` (in `scene/ensemble.ts`, scans only `!` lines for the `GOAT`
token) tells `JobDetailScreen` to pass `variant="goat"` to `ConvergenceDashboard`.
That variant relabels the head *"Conformer search · inner optimisation, cycle N ·
m/5 criteria met"*, adds a grey *"one candidate of many — overall GOAT progress is
not shown"*, and **hides the bar** (the criteria chips stay — they're honestly the
inner opt's state). GOAT does not emit an overall "candidate k of K" progress signal
we can parse, so we show none rather than a fake one. (Details:
`wiki/modules/frontend.md`, `wiki/modules/scene.md`.)

## Not done here (2.5.1b / Phase 4.5)

Running GOAT from the app, substituting a conformer back into the scene (2.5.1b);
Boltzmann weighting + DFT re-optimisation of the lowest 3–4 (Phase 4.5). This page
covers only the observed primitive: run → ensemble file → parse.

## Run through the app's input (2.5.1b, same machine)

Re-ran GOAT on butane using the **exact `goatInputForFragment` format** the app
produces (`! XTB GOAT` + `* xyz 0 1` + rows), written as `input.inp` with
`%pal nprocs 4 end` (as the backend's `align_pal_nprocs` inserts at submit). ORCA
6.1.0, **TERMINATED NORMALLY, 1 min 13 s** (matches the earlier `%pal 4` run). The
ensemble landed at **`input.finalensemble.xyz`** — the path `read_job_ensemble`
reads. `parseEnsemble` + `deltaEKcal` on it gave **4 conformers**, ΔE **0.00 /
0.596 / 2.567 / 2.607 kcal/mol** (the 0.596 anti→gauche gap is chemically sensible
and matches the unit fixture), **atom order preserved** in all four. So the whole
path — app input → GOAT → ensemble file → parse → ΔE — is verified on real data.
(This run gave 4 structures; the 2.5.1a run gave 5 — GOAT's retained-count varies
slightly; the parser and count-from-file handle either.)
