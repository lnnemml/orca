# Conformer re-optimization fan-out (Stage D, DFT re-opt)

The scientific-rigor layer over a GOAT conformer search (ADR-007): xTB ensemble energies
are coarse, so the lowest-energy conformers are re-optimized at DFT before any reaction
center is built on them. This page describes the **create side** (unit D2a — landed
2026-08-08); the aggregate read + DFT re-rank/re-weight display is D2b (next). See
`wiki/log.md` for history.

## Data model — two FKs, no table (Fork 1)

A re-opt child is a normal `jobs` row tagged back to where it came from, via two nullable
columns added in **migration v15**:

- `jobs.source_ensemble_job_id TEXT` — the GOAT ensemble job it was fanned out from;
- `jobs.source_conformer_index INTEGER` — which conformer of that ensemble (0-based).

There is **no `reopt_batch` table**: the conformer set of one fan-out is *derived* by
`GROUP BY source_ensemble_job_id` in D2b, never stored (one source of truth). Both columns
are NULL on every non-child job. **Jobs-survive** (as v13/v14): deleting the source GOAT job
nulls these links in the commands, it never cascades to delete the children.

**Geometry lineage (ADR-031).** The v15 pair is a *claim*, not a checked source: it says which
member the child was fanned out from, not that the child's coordinates are that member's. The checked
record is the v27 `source_ref` / `source_job_id` stamp (`job:<ensemble>/goat:<index>`, both 0-based),
written only after the child's own `* xyz` block was compared with the ensemble member within 1e-6 Å.
`create_reopt_job` makes that check at create time (the claim from `lineage::reopt_claim`, the check
`stamp_for`) and writes the stamp in the child's one INSERT: a match is Recorded; a member that does not
resolve (the GOAT directory gone, an index past the ensemble) or does not match (member ± 1), or a
negative index, is **Unrecorded** with the reason, and the child is still created (ADR-031 D4) with its
v15 pair. For children created before the writers existed, `lineage::backfill::backfill_sources_conn`
runs the same check from the GOAT job's directory: a match is Recorded, while a missing (or
remote-only) directory, a non-match and a negative index leave the child with no source (None, no note
— nothing was claimed at a create) — never a ref copied from the v15 pair by SQL (F5). The pass runs
once at app start, behind the `lineage_backfill` marker (`modules/tauri-core.md`, "Startup sequence").
The fan-out in Job detail shows one warn line per child created without a recorded source, named by its
title ("створено без джерела: …"). Deleting the GOAT job nulls the child's
`source_job_id` beside the v15 pair and keeps its `source_ref` (`modules/tauri-core.md`, "Deleting a
job").

## The child-input builder — `src/scene/reopt.ts`

`buildReoptInput(sourceInputText, conformer, opts)` emits one child's ORCA input, PURE and
TS-only. It REUSES the existing scene→input machinery — `sceneFromOrcaInput` (extract the
source's charge/multiplicity — **the existing parser, never a new charge regex**),
`sceneFromAtomLines` (the conformer's own atoms, order preserved), and `buildOrcaInput` (the
same `!`-line / SMD / `* xyz` emit as the New Job form). Because it emits a *proposal* input
by reuse — not an order-bearing scan golden pair — there is deliberately **no
`orcastudio-core` Rust mirror** (unlike `emit_scan_block`); the reason is stated in the file
header so a future reader doesn't "fix" it by adding one.

- `opts.method` — DFT method keyword, default `r2SCAN-3c` (`DEFAULT_REOPT_METHOD`).
- `opts.freq` — emit `Freq` (the defensible ΔG path), default `true`. `false` → `Opt` only.
- `opts.solvation` — `{ model: "cpcm" | "smd", solvent }` → the keyword-line
  `CPCM(<solvent>)` / `SMD(<solvent>)` emit (model token upper-cased at the emit boundary).
  Both forms are **verified in ORCA 6.1.0** by a rule-#10 determiner run: SMD carries the
  Cramer–Truhlar CDS term, CPCM(water) gives `Epsilon 80.1510` with no CDS
  (`wiki/orca/solvation.md`). Omitted → gas phase.

### The charge footgun (rule #9) — the load-bearing invariant

Charge and multiplicity live ONLY in the input text's `* xyz <c> <m>` line — never a jobs
column, never a builder default. Each child MUST inherit (c, m) from the SOURCE GOAT job; a
BH₄⁻ child (`* xyz -1 1`) that silently became `* xyz 0 1` would terminate normally and be
garbage (the exact class that made CREST QCG useless on the anion). The builder therefore:

1. throws if the source has no inline `* xyz` block (no silent fall-back to charge 0);
2. propagates the extracted (c, m) into the emitted child;
3. **post-condition (rule #9, in our terms):** re-parses the EMITTED child and asserts its
   (c, m) equals the source's AND its atoms are exactly the conformer's — same count and
   element order. Any mismatch throws, so a wrong-charge or wrong-geometry child is never
   handed to the create boundary.

## The trigger UI + wiring — `JobDetailScreen`

The ensemble panel carries a **"Re-optimize top-k at DFT"** form: `k` (default 4, with the
D1 cumulative-% at k shown beside it so the user SEES how much xTB population those k cover —
Fork 3), method (default `r2SCAN-3c`), a **mode toggle** (Opt+Freq default = the ΔG path /
Opt-only = an explicit quick screen), a three-way **solvation `<select>`** ({None (gas phase), CPCM,
SMD} — default None) with a solvent field (disabled while None), a **destination-group `<GroupPicker>`**
(ADR-030 §2 — via `useGroupPicker`, defaulting to **this GOAT job's own group** `job.group_id`, NOT the
active sidebar group; one picker moves **all k** fan-out children via `assignPicked(child.id)`), and an
honest "creates k jobs" note. **Mode lives in the child input** (`! … Opt` vs `! … Opt Freq`); D2b
auto-detects it from the input rather than a stored flag.

On trigger (`reoptTopK`): the k lowest-energy conformers' inputs are **built + charge-checked
FIRST**; if any `buildReoptInput` throws, the whole fan-out aborts having created nothing (the
create boundary refuses). The fan-out runs through the shared `runFanout` core (ADR-024 o27) on the
**Run on** select beside the button (this GOAT job's own target preselected): `%maxcore` is fitted
for that target first (`fitted_maxcore`; a server that is not a run target refuses, nothing
created), then each child is created via the `create_reopt_job` command (status `draft`, tagged with
the two FKs), moved to the picked group and submitted (`submitChild`) on that target — **stopping at
the first child that is neither queued nor waiting for the slot**; the rest are not created. The
message counts by outcome ("2 queued, 1 waiting for the slot, 1 not on the server (Retry in its
detail), 2 not created") and names every draft, with "fitted for <server>" for a server child. All k
share one mode — no mixing within a fan-out. The aggregate gets each child's full row and remote
record (`trackRemoteStates`): a draft child reads "not submitted (draft)", a remote one the detail's
own label (`childLabel`).

`create_reopt_job` (Rust, `commands/jobs.rs`) inserts through `create_job_with_source_conn` with its
checked source stamp (so the child mints its OWN `index_map` from its OWN input, and its source rides in
the same INSERT) then stamps the two linkage FKs; its create-boundary
post-condition is **referential integrity** — the source ensemble job must still exist, else a
clean `NotFound` and no child is created. No scene snapshot: the child is a normal DFT job whose
input fully defines it (ADR-008 #5).

## The read/aggregate side — `read_conformer_reoptimization` + `reopt-aggregate.ts` (D2b)

The comparison view over the SAME GOAT job's detail. The set is DERIVED, never stored:
`read_conformer_reoptimization(source_job_id)` (Rust, `commands/jobs.rs`) is
`SELECT … FROM jobs WHERE source_ensemble_job_id = ?1 ORDER BY source_conformer_index`
LEFT JOIN `results` — so a child that hasn't parsed yet still appears (with `None` energies,
never dropped). Per child it returns raw facts only: status, DFT electronic energy
(`results.final_energy_eh`), Gibbs G (`results.free_energy_g_eh`, `None` unless Freq ran),
`imaginary_count`, whether the input requested Freq, and an `element_mismatch` flag. **No
weighting in this command.** The Boltzmann weighting has **two implementations held equal by a
parity test**: `ensemble.ts` (`deltaEKcal` / `boltzmannWeights`, the panel and this view) and its
Rust port in `mcp/tools/goat.rs` (`delta_e_kcal` / `boltzmann_weights`, the MCP
`get_goat_ensemble` read). Both assert against one golden file written by the TS functions on a real
108-member ensemble (`src-tauri/tests/fixtures/goat/boltzmann_parity.json`;
`src/scene/ensemble.parity.test.ts`, `goat_tests.rs`), and the Hartree→kcal factor, R and 298.15 K
are parity-tested against `src/units.ts` / `ensemble.ts` (ADR-027 W1-M amendment, item 5, F3).

**Mode auto-detect (derived, not stored).** A child "intended ΔG" iff its input requested
`Freq` (`input_requested_freq`, scanning `!` lines). The set is ΔG-mode iff *every* child
requested Freq, ΔE-mode iff none did, and **`mode_inconsistent`** iff mixed (D2a shouldn't
produce a mixed set; the TS side then refuses to pick a single mode and weights on electronic
E with a warning). **Element-list post-condition (rule #9):** each child's `* xyz` composition
is compared to the source ensemble job's; a mismatch is flagged, never silently ranked across.

`aggregateReopt(raw, ensemble)` (TS, `src/scene/reopt-aggregate.ts`) reuses `boltzmannWeights`
/ `deltaEKcal` and applies **honest-or-absent**: a child that is not a terminal success, has a
composition mismatch, optimized to a saddle (`imaginary_count > 0` — a saddle is NOT a
minimum), or lacks the mode's usable energy is EXCLUDED from the weighting and returned in
`excluded` with a reason — never a fabricated weight. xTB and DFT populations are computed over
the SAME included subset (same conformers, same normalization; only the energy LEVEL differs),
so the columns are comparable and are never combined by arithmetic. Ranks are within that
subset; a conformer whose xTB rank ≠ DFT rank is flagged (`rankChanged`) — the teaching moment.

**The comparison UI** sits on the GOAT `JobDetail`, below the D1 populations panel and the D2a
trigger, recomputed on open (read-time). It shows per conformer `xTB #/ΔE/pop | DFT #/ΔG-or-ΔE/pop`,
the DFT column **labelled by the detected mode** (never unlabelled, never `ΔG` on a set where a
contributing child lacks G), highlights reordered rows, lists excluded children with reasons,
carries a **"n of k complete — provisional, not for decisions"** banner until every child is
terminal, and a **"not frequency-validated as minima"** caveat in ΔE-mode. Nothing is stored.

## Carrying the DFT winner downstream + the tie-aware caption (D3)

**Minimum-changed vs tail-reorder (caption honesty).** `reordered` (any xTB rank ≠ DFT rank) is
too weak to claim "the xTB minimum is not the DFT minimum" — that is false when the minimum holds
and only the tail reorders. `aggregateReopt` derives two tie-aware flags over the included subset,
using `CO_MINIMUM_TIE_KCAL` (0.05 kcal/mol — practically degenerate; display-only, weighting uses
exact energies):

- **`minimumChanged`** — no xTB-best conformer is among the DFT co-minima → the strong "you'd have
  built on the wrong conformer" case;
- **`dismissedRoseToTop`** — a DFT co-minimum that was NOT an xTB best → a conformer xTB ranked
  lower joined the DFT top (the minimum may still have held).

The caption picks exactly one: `minimumChanged` → "the xTB minimum is NOT the DFT minimum"; else
`dismissedRoseToTop` → "the minimum held, but a lower-ranked conformer is a DFT co-minimum"; else a
plain "re-ranked below the top". The claim matches what happened — no generic over-statement.

**Use the DFT winner downstream.** Each D2b comparison row carries a "Use (DFT)" action ("Use best
(DFT)" on the DFT rank-1). It carries the child job's **parsed FINAL DFT geometry**
(`results.final_geometry`, Phase 3), NOT the raw xTB frame — so the user advances the higher-level
structure. It reuses the 2.5.1b conformer-substitution path (`planConformerApply` → replace in
place / new scene / refuse); that path's composition refusal (atom count + element order) IS the
rule-#9 post-condition. The op-log records `level: "DFT"` + the method (`FragmentGeometryVia`'s
`conformer` variant gained optional `level`/`method`), so the log never confuses the DFT geometry
with the xTB one. Only completed clean children (the `included` rows) are offered.

## Status

**Stage D COMPLETE (D1 + D2a + D2b + D3).** The full loop — populations → fan out k DFT re-opts →
read them back re-ranked/re-weighted → carry the DFT winner downstream — is in. D2b/D3 are
read-only over parsed results: no job creation, no migration, no cached weight/rank. Not part of
Stage D (a separate later unit): the C2b-2b reference convergence in the reactions domain.
