# ADR-029: Geometry by operations — Part I, derived sources

**Status:** **Accepted** (Anton, 2026-12-18), revision 3. Anchors at `7b49718`. Unit G1 ✅ (`19b8609`). Unit G1d ✅: verified (CODE A+B, tree `b9a25a9`); live and chemistry gates passed
 2026-12-19; G2–G3 not started.
- **Forks.** D1–D12 were decided by Anton on 2026-12-18, each on the orchestrator's lean. After DESIGN round 1, Anton
  decided four more: E1–E4. After DESIGN round 2, two more: E5–E6.
- **DESIGN round 1: FAIL** (2 HIGH, 8 MED, 7 LOW). Both HIGHs were confirmed on real files:
  - the IRC endpoint unit check did not separate Bohr from Å;
  - bond perception merges K⁺ with DMF on all ten research K⁺ clusters.

  Revision 1 fixes every finding that belongs to Part I and defers the rest to Part II (E1).
- **DESIGN round 2: FAIL** (1 HIGH, 6 MED, 6 LOW). That was two FAILs in a row, so it was escalated to Anton.
  - The HIGH: the research's DFT IRC jobs (`71eb295a`, r2SCAN-3c; `a7ae475b`, wB97X-3c) have **no**
    `_IRC_F|B.property.txt`, only `_IRC_*_trj.xyz`. The xTB probe layout had been generalised without a DFT run.
  - Anton decided E5 and E6, and allowed revision 2 and a narrow round 3.
- **DESIGN round 3 (narrow): PASS WITH FINDINGS.** Four LOW findings, all wording, all applied in revision 3. The
  verifier recomputed every ratio: real first frames give 0.9965–1.0053 (xTB) and 0.9986–1.0022 (DFT); ×1.889 and
  ×0.529 scalings fail. It also checked that `job_ts_geometry` is the TS on all seven IRC jobs and on `OptTS IRC`.
- **Scope (E1).** This revision decides **Part I only**: the derived sources B2, B3 and B1, units G1–G3. The
  operations engine of B14 (Part II) keeps its accepted direction (D5–D11). Its design — the open decisions listed in
  §8 — is a separate ADR-029 amendment, written after G3, from G1–G3's experience.

**Relates:**
- [ADR-027](adr-027-mcp-orchestration-server.md): decision 4 (the source grammar, `mcp/resolve.rs`), decision 3 (the
  R/P rows), decision 7 (the tools).
- [ADR-031](adr-031-geometry-lineage.md): `LineageRef`, `SourceStamp`, `stamp_for`; §2 is amended here, §8.
- [ADR-014](adr-014-ai-integration-boundary.md) (1a).
- [ADR-017](adr-017-operation-log.md), decision 1 — Part II.

**Stages:** ROADMAP post-M5 wave 3, research items B2, B3 and B1 (the sultone handoff, `log.md` 2026-12-05). B14 is
Part II.

## Problem

In the sultone research run every new geometry the agent needed — a TS displaced along its mode, an IRC endpoint, a
SOLVATOR cluster cut down to the solvent around K⁺ — went the same way. The orchestrator wrote a script, the script
wrote an xyz, and Anton imported it. The resulting job was then P1 (handoff items B1–B3). Anton asked for all of this
to run in the app's code, and for the agent to name operations rather than coordinates (B14). ADR-027 decision 4
stands: the agent never writes coordinates, charge or multiplicity.

There is also a hazard today. `job:<IRC job id>` silently resolves to the **TS**: `results.rs:314` reads the last
`$Geometry`, and an IRC job's `input.property.txt` holds only the TS (measured, [irc.md](../orca/irc.md)).

## Decisions

Anton, 2026-12-18, on the orchestrator's leans:
- **D1. Two layers.** Part I is derived sources — a selection of an existing geometry, with no new number except a
  mode amplitude. Part II is operations (B14). Part I goes first, as units G1 B2 → G2 B3 → G3 B1.
- **D2. B2.** The IRC endpoint comes from the last `$Geometry` of the direction's property file, with a per-direction
  convergence verdict. A non-converged end is a source only for an Opt-family job. The labels are F/B, never
  reactant/product.
- **D3. B3.** SOLVATOR molecules are keyed by fragment tags, with bond perception as the post-condition. The solute is
  always kept. A distance criterion is a read tool, not a source form.
- **D4. B1.** `mode:` is opened to MCP. δ = 0.5 Å behaves like `job:`; any other δ is PROPOSED.
- **D5–D11.** The Part II direction:
  - Rust owns the sequence and the post-conditions, and the sidecar stays the ASE kernel;
  - a built geometry is a `molecules` row with its op journal, through P1;
  - charge comes from fragment bookkeeping;
  - parameter provenance is recorded;
  - deletion is of components only;
  - every op has post-conditions;
  - the v1 op set is the one named in D11.

  Designed in the Part II amendment (§8).
- **D12.** New Job lineage (ADR-031 §10) and the op-journal UI are a later unit.

Anton, 2026-12-18, after DESIGN round 1, on the orchestrator's leans:
- **E1. Narrow this ADR to Part I.** Part II becomes an amendment after G3.
- **E2. Cation contacts are not bonds.** A pair with an s-block end is a cation contact, as in the W1-M F2 rule
  (`is_cation_element`, `compare.rs`). The SOLVATOR split check (§3) excludes those contacts.
- **E3. `irc:TS`, and a bare `job:<IRC id>` refused everywhere.** An explicit `job:<id>/irc:TS` names the IRC job's
  TS: the input TS, or the optimized TS of `! OptTS IRC`. A bare `job:<IRC id>` is refused wherever a source
  resolves, with a hint.
- **E4. A SOLVATOR source behaves like `job:`** (no P1). Its charge and multiplicity come from the SOLVATOR job's own
  input, which Anton has already run, and the electron-parity check runs per block (§3).

Anton, 2026-12-18, after DESIGN round 2, on the orchestrator's leans:
- **E5. The IRC endpoint is the last frame of `_IRC_F|B_trj.xyz`.** That file exists for xTB and DFT alike, and a
  remote collect brings it down. The `_IRC_*.property.txt` files are not used: the DFT runs do not have them.
- **E6. `get_mode` and `mode:` on a job that also ran an IRC use its TS.** The `.hess` modes are the TS's. E3's
  refusal applies to geometry sources, where a frame must be named; it does not apply to a TS's modes.

Anton, 2026-12-18, at the G1 Part B greenlight (from the G1 CODE review), each on the orchestrator's lean:
- **E7. The TypeScript lineage grammar knows `irc:F|B|TS`** (`src/jobs/lineage-ref.ts`, shared fixture
  `lineage_refs.json`), so a job card names the source instead of showing the raw ref.
- **E8. `irc:*` on a multi-step input (`$new_job`) → R4.** ORCA's behaviour there is unmeasured, so `irc:TS` must not
  name the last step's geometry as a TS.
- **E9. The ends of an IRC job whose OptTS did not converge** (`converged = Some(false)`) → R4 `NotConverged`, as
  `irc:TS` already is.
  - *As built (G1 Part B):* the check sits in the resolver (`irc_end_geometry`), so the read tools refuse these
    ends too. That is stricter, and fails closed.
- **E10. An end equal to the TS is refused.** The last trajectory frame within 1e-3 Å (max \|Δd\|) of the TS → R4.
  ORCA's `_trj` excludes the TS (measured), so this only closes a "TS served as an endpoint" path.

Anton, 2026-12-19, from the G1 live check (unit G1d):
- **E11. An IRC end shows its energy relative to the TS, its gradient and its frame count** (§2a), read at parse from
  ORCA's IRC PATH SUMMARY. The `get_geometry` / `measure` descriptions list the `irc:` forms. **Accepted by Anton, 2026-12-19,**
  after a narrow DESIGN review (PASS WITH FINDINGS, all applied).
- **E12. No parse warning for a direction that did not run.** An `Absent` verdict already says "not run". A warning
  would be listed by `get_results` and the results card on every forward-only IRC, as if it were a parse problem.
  Per-end check 1 therefore leaves the detail `None` silently. Anton decided this on 2026-12-19, at G1d Part B.

## Decision

### 1. The grammar

Part I adds forms to ADR-027's `SourceRef` (`mcp/resolve.rs:76`). `LineageRef::Mcp` wraps every `SourceRef`, so
lineage gains them with no second field (ADR-031 §10).

| Form | Resolves to | `SourceKind` (new) |
|---|---|---|
| `job:<id>/irc:F`, `/irc:B` | that direction's endpoint (§2) | `IrcEnd` |
| `job:<id>/irc:TS` | the IRC job's TS (§2) | `IrcTs` |
| `job:<id>/solvator` | the whole SOLVATOR cluster (§3) | `SolvatorCluster` |
| `job:<id>/solvator:<k,…>` | the solute plus the solvent molecules with fragment tags k (§3) | `SolvatorCluster` |
| `job:<id>/mode:<k>:<±δ>` | the TS job's final geometry displaced along `.hess` column k (§4) | `ModeFrame` |

- **All new kinds are job-derived** (`is_job_derived`), so the parent job's terminal-success gate
  (`resolve.rs:356-368`) applies to each.
- **What each kind carries into the classifier.** `resolve.rs:375` sets `converged` and `opt_signature` today, and
  only for `Job`.
  - `IrcTs` takes the job's own values, as `Job` does: a `! OptTS IRC` whose OptTS did not converge is R4
    `NotConverged`.
  - `IrcEnd`, `SolvatorCluster` and `ModeFrame` carry `converged: None` and `opt_signature: None`. None of them is the
    stationary point of the job's optimization, so a Freq from one stays P3 PROPOSED and is never waved through by
    the parent's signature. The new kinds must not copy the `Job` branch.
- **Typed resolver errors.** `resolve_db_conn` returns `Err(String)` today, which the classifier maps to
  `SourceProblem::Unresolved` (`classify.rs:411, :661`). It now returns
  `Err(ResolveError::Problem(SourceProblem) | ResolveError::Other(String))`, so the named R4 reasons reach classify
  as themselves.
  - The same type flows through `resolve_source` (`resolve.rs:404`), `ClassifyInput.source` (`classify.rs:124`) and
    `assemble_for`.
  - Parse and lock errors become `Other`.
  - The read tools (`geometry.rs:259`) render a `Problem` through `RefusedReason::message` (`classify.rs:197`);
    `stamp_for` (`lineage.rs:339`) uses `Display`.
  - `SourceProblem` derives `Eq`, so every new variant holds only `Eq` data. The unit-check ratio is stored as its
    text, formatted `{:.4}`.
- **Canonical text only; the input is not normalised.** A form that is not canonical is refused with the canonical
  spelling as the hint. Two such cases:
  - the kept list must be strictly increasing integers ≥ 2, comma-joined with no spaces. `solvator:3,2`,
    `solvator:2,2` and `solvator:` are all refused;
  - δ carries its sign and decimals as `mode:` already writes them (`lineage.rs:57`, Display). An unsigned δ is
    refused.

  `parse_canonical` round-trips every form (ADR-031 §2). The rule is the same as W3-D's: never guess what a spelling
  meant.
- **`mode:` moves from `LineageRef::Mode` into `SourceRef::Mode`, with the same canonical text,** so every stored v27
  `source_ref` that holds a `mode:` value still parses. The canonical text is `{delta:+}`, the shortest
  round-tripping `f64` (`lineage.rs:57`).
  - `SourceRef` derives `Eq`, so δ is held in a newtype `DeltaAng(f64)` whose `PartialEq` / `Eq` compare
    `to_bits()`. This is bitwise, deterministic, and NaN is refused at parse. `LineageRef::Mode` is removed; `LineageRef` stays the one
  field. This is the ADR-031 §2 amendment (§8). The tests that pin "`mode:` is not MCP's" flip in G3:
  `resolve_tests.rs:382` and `writer_tests.rs:548`.
- **`stamp_for` (`lineage.rs:304`) resolves the new kinds and compares coordinates** (1e-6 Å, `check_same_atoms`),
  as it already does for `mode:`. ADR-031 D4 holds: no ref is stored unchecked.
- **`SourceFrame`** (`lineage.rs:147`, the argument enum of `create_optts_job` and the other Rust writers) is not
  extended in Part I. No UI writer needs the new frames yet. D12's unit adds frames when it does.

### 2. B2 — IRC (measured: [irc.md](../orca/irc.md); xTB probes plus two research DFT jobs)

**What counts as an IRC job.** `is_irc` (`commands/si_export/classify.rs:99`): an `IRC` token on a `!` line, or a
`%irc` block outside a comment.

- **`irc:F` / `irc:B` — the geometry (E5).** The **last frame** of `input_IRC_F_trj.xyz` or `input_IRC_B_trj.xyz`.
  - The files are read by the shared `XyzFile` tokenizer under its 64 MB file cap (`parse/xyz.rs:41`); they are
    bounded by frames × atoms.
  - Å by the xyz format, measured: on the xTB probes the last frame equals `_IRC_F.xyz` to ≤ 5e-7 Å; on the DFT
    research jobs the frames' distance ratios to the TS are 0.995–1.002.
  - Both xTB and DFT runs write these files, and a remote collect brings them down (`*_trj.xyz`). The DFT runs write
    no `_IRC_*.property.txt` and no `_IRC_*.xyz` that the app has.
- **The unit post-condition (rule #11): the first frame against the TS, ratio only.**
  - The TS is the IRC job's `final_geometry`: the input TS for `! IRC`, the optimized TS for `! OptTS IRC`.
  - The trj frames must have the TS's atom count and element order.
  - **The test.** The median ratio of the first frame's interatomic distances to the TS's (pairs > 0.9 Å, the
    `mo`-reader pair rule) must lie in **[0.92, 1.08]**. Outside → refused (R4 `IrcUnitCheck`), naming the ratio; a
    1.889 / 0.529 ratio is named as the Bohr↔Å signature.
  - There is **no Δ threshold.** The first step lies ≤ 0.089 Å from the TS on xTB but 0.29–0.45 Å on the DFT runs, so
    `classify_geometry`'s Δ ≥ 0.5 Å "Mismatch" branch is not used here.
  - Measured first-frame ratios: 0.997–1.005 on the xTB files, 0.999–1.002 on the DFT files. A skipped conversion
    would give about 1.89.
  - The first and last frames come from one file in one format, so the first frame's check covers the last.
- **The convergence verdict is stored at parse.** No schema change.
  - `ParsedResults` gains `irc: Option<IrcSummary { forward: IrcEndVerdict, backward: IrcEndVerdict }>`, where
    `IrcEndVerdict` is one of
    `Converged`, `MaxIterations`, `Absent` or `Unknown`.
  - It is read in the existing single streaming pass over `output.out` (`convergence::output_scan_from_reader`,
    `convergence.rs:337`, run once in `parse_and_store`; rule #5).
  - Under the `FORWARD IRC` heading the direction ends with `THE IRC HAS CONVERGED` or
    `MAXIMUM NUMBER OF ITERATIONS REACHED - STOPPING IRC RUN`; the `BACKWARD IRC` heading works the same way (measured:
    the xTB probes `p1a/c/d/e`, `p1c-h2co-irc/output.out:716-769`, and both research DFT outputs).
  - A heading with neither banner → `Unknown`. A direction whose heading never appears → `Absent`. That is measured:
    `a7ae475b` ran `Direction forward` and has the FORWARD heading and banner only, `F_trj` only, and no `Full_trj`.
  - `PARSER_VERSION` 7 → 8. As with every bump, this marks every v7 row stale in the re-parse list (`reparse.rs:200`)
    and in the SI export's `old_parser_version`. Re-parse stays manual: `reparse_job` and the bulk stale list.
- **Resolving an end reads only stored data and the trj file.** There is no stream of `output.out` at resolve time,
  under the DB lock or otherwise.
  - **For a v8 parse of an IRC job, `irc` is always `Some`.** A run with no heading at all records
    `Absent` / `Absent`, never `None`.
  - **R4 `IrcVerdictMissing`** — an IRC job whose stored `irc` is `None`. Its reason text comes from the stored
    `parser_version`:
    - below 8 → "parsed before v8 — re-parse this job";
    - 8 or more → "its output could not be read at parse".
    - It is checked before any end-specific reason.
  - A missing trj file for a direction → R4 `IrcEndAbsent`.
- **Which ends are sources.**
  - A `Converged` end is a source for any job.
  - A `MaxIterations` or `Unknown` end is a source **only for an Opt-family job** (a header with an `OPT_FAMILY`
    token, `classify.rs:27`). That is what an endpoint is taken for, and the Opt finishes the descent.
  - Any other job → R4 `IrcEndNotConverged`. `ResolvedSource` carries `irc_end: Option<IrcEndStatus { end, verdict }>` (the direction travels with the verdict,
    so a refusal names F or B), and the classifier
    checks it against the header, which only it has.
  - An `Absent` end → R4 `IrcEndAbsent`.
- **`irc:TS` (E3).** The IRC job's `final_geometry`, which is its TS. It is today's behaviour of `job:`, now named.
- **`irc:*` on a job that is not an IRC** (`is_irc` false) → R4 `NotAnIrcJob`, naming the form.
- **A bare `job:<IRC id>` is refused for geometry (E3)** with R4 `IrcNeedsFrame`: "an IRC job has three geometries;
  name one: `job:<id>/irc:F`, `/irc:B` or `/irc:TS`".
  - It is raised in `resolve_db_conn`, so it applies to `create_job`, `get_geometry`, `measure`, `compare_geometry`
    and `stamp_for`.
  - Stored `source_ref` texts are not re-resolved, so an existing ref stays readable in `get_job`.
  - `create_neb_job` from an IRC job therefore records no source, with the reason. That is honest: the NEB's reactant
    must be named.
- **Modes on an IRC job (E6).**
  - **`get_mode`** parses its own `job:<id>` (`mcp/tools/mode.rs:399-405`) and reads the `.hess`, which belongs to the
    TS. It is unchanged, and allowed on an IRC job.
  - **`mode:`** — `lineage::mode_displaced` (`lineage.rs:356`) resolves its base geometry through an **internal**
    TS resolver, `job_ts_geometry`: `final_geometry`, the same value `irc:TS` gives. It does not go through the bare
    `job:` path, so E3 cannot refuse it.
  - This is pinned by a test: a Connectivity child of an `OptTS Freq IRC` job is still Recorded. Control: route the
    base through `SourceRef::Job` → Unrecorded → red.
- **F and B mean nothing chemical.** The sign relative to the `.hess` mode flipped between the two measured xTB TSs.
  Every label, in MCP results and in the UI, is "F" / "B" (ORCA's forward / backward), never "reactant" /
  "product". The read tools report each end's verdict alongside its geometry.

### 2a. The end's detail — unit G1d (E11; measured: [irc.md](../orca/irc.md) § The IRC PATH SUMMARY block)

*(Narrow DESIGN review, 2026-12-19: PASS WITH FINDINGS. Every finding is applied in this text: the TS index is pinned
to the trj counts, the stored shape is additive, the cross-check has its own constant, and the field names carry
their sign.)*

**The stored shape is additive.** The shape is fixed, so v8 rows still read.
- `IrcSummary` keeps `forward` / `backward: IrcEndVerdict` unchanged, and gains two optional fields:
  `forward_detail` / `backward_detail: Option<IrcEndDetail>`, with `#[serde(default)]`.
- `IrcEndDetail { frames: u32, end_minus_ts_eh: f64, max_grad_eh_per_bohr: f64, rms_grad_eh_per_bohr: f64 }`.
- `IrcSummary` stops deriving `Eq` (it now holds `f64`). So does `convergence::OutputScan`, which carries the
  scanned block (as built, G1d Part A). Wherever an `Eq` bound needs it, the verdict-only types keep
  theirs.
- **Test:** a literal v8 JSON row (`{"forward":"converged","backward":"max_iterations"}`) reads back with its verdicts
  intact and both details `None`.
- PARSER_VERSION 8 → 9. The re-parse is the full bulk one, because `reparse_stale_jobs` is keyed on the version.
- **Rejected alternative:** computing the detail at resolve time. That would stream `output.out` on every MCP call
  (rule #5).

**How it is read.** In the existing single streaming pass (`convergence::output_scan_from_reader`, rule #5), the pass
keeps fixed-size state: the header lines, the first row, the TS row (with a count of TS tags), the running last row,
the step counter and the block count. It never holds the whole file.
- **Block-level checks.** A failure leaves **both** details `None` and records a `parse_warnings` entry naming the
  check:
  - exactly one `IRC PATH SUMMARY` block;
  - the literal line `All gradients are in Eh/Bohr.` is present;
  - the column header carries the literals `E(Eh)` and `dE(kcal/mol)`, so the units come from the file (rule #11);
  - exactly one row tagged ` <= TS`;
  - `Step` runs 1..N without a gap;
  - the block is terminated: the scan does not end inside the rows (`BlockCheck::Unterminated`; as built in G1d Part B,
    from the Part A CODE review).
- **Per-end checks, for direction D.** A failure leaves **that** direction's detail `None`, with a `parse_warnings`
  entry. The banner verdict is kept either way, because it has its own source.
  1. `verdict(D) ≠ Absent`. When it fails, **no warning** is written (E12): the verdict already records "not run";
  2. **the TS index is pinned to the trj counts:** t == |B trj| and N − 1 − t == |F trj|. A missing trj file counts as
     0, and both equalities must hold for either detail;
  3. the end row is row 0 for B, only when t > 0, and row N − 1 for F, only when N − 1 > t. It is never located by
     position alone;
  4. `round(E_trj_last(D), 6)` equals the end row's `E(Eh)`, where `E_trj_last(D)` comes from **D's own** trj file.
     The comparison is made after rounding, never as float equality;
  5. the TS row's dE is exactly `0.000000`;
  6. **the cross-check:** |dE_row − (E_end − E_TS) × 627.508| < 1e-3 kcal/mol.
     - 627.508 is **ORCA's print factor**, named as its own constant (`ORCA_IRC_DE_FACTOR`), used only here, and never
       used to display a value.
     - Worst case at |ΔE| = 0.12 Eh: 6.40e-4 kcal. Measured residual: at most 6.21e-4.
     - The app's `HARTREE_TO_KCAL_MOL` (627.5094740631) would go red above about 0.6 Eh, which is why it is not used.
- **What the fields hold.**
  - `frames` = t for B, and N − 1 − t for F.
  - `end_minus_ts_eh` = E_end − E_TS, from the `E(Eh)` column: Eh, the canonical unit.
  - The gradients are the end row's last two numbers, in Eh/Bohr.
  - The TS row's own gradient is never read as data. Measured: it printed `0.000000` in the forward-only run.
- **Parsing.** Rows are whitespace-split, because the columns shift when |dE| ≥ 10 (measured). The block ends at the
  first line that is not a row.
- **Errors.** A trj read error during parse gives `detail = None` with a warning. It never fails the parse; the Mayer
  reader set the precedent.

**How it is shown.**
- The read tools' `irc_end` gains `frames`, `end_minus_ts_eh`, `end_minus_ts_kcal_mol`, `max_grad_eh_per_bohr` and
  `rms_grad_eh_per_bohr`, always beside `verdict`.
- The sign is "the end minus the TS": negative means the end lies below the TS.
- kcal/mol is computed once, at display, with `parse::units::HARTREE_TO_KCAL_MOL`. It differs from ORCA's printed
  column by at most 1.8e-4 kcal at 74 kcal/mol.
- An absent detail is **omitted** from `irc_end`, and a `detail_absent` reason says why:
  - "parsed before v9 — re-parse this job" (`parser_version` < 9);
  - or the failed check named by the parse warning.
- The values of a `max_iterations` end are those of a point on the path, not of a stationary point. The verdict
  beside them says so.
- Size: up to about 550 bytes per `irc_end` (a quoted warning is capped at 400), far inside `RESULT_CAP_BYTES`
  (40 000).

**Descriptions.** `get_geometry` lists `/irc:F|B|TS` (629 bytes as built, inside its 700-byte cap) and names the sign of
`end_minus_ts`. `measure` and `compare_geometry` inherit this through "as in get_geometry".

**Not in G1d:**
- `get_results.converged` for an IRC job. Deriving it from the verdicts would change P3 for job sources, so it is
  decided separately.
- E8 for `mode:` / `get_mode` on a multi-step IRC job (§7).

### 3. B3 — SOLVATOR (measured: [solvator.md](../orca/solvator.md))

- **The geometry.** `parse/solvator.rs` `read_cluster`. It prefers `input.solvator.xyz`, falls back to the property
  `$Geometry`, and the two are equal to ≤ 3.3e-8 Å on the measured single points. Its post-conditions stay: the
  solute prefix against the input `* xyz`, the Bohr↔Å signature, and the covalent-ratio band.
- **One cluster only.** The property file must hold **exactly one `$Geometry`**. Every measured SOLVATOR job (13 of
  13, all single points) does. More than one (a SOLVATOR + Opt) → R4 `SolvatorNotSinglePoint`: the built cluster and
  the optimized one would be two geometries behind one reference.
- **The tags and the coordinates must agree.** The tagged rows of the property `$Geometry` must equal the cluster
  `read_cluster` returns in count, element order and coordinates: ≤ 1e-6 Å per component after Bohr → Å, against a
  measured 3.3e-8. A mismatch → R4.
- **`check_elements`** (`resolve.rs:247`) requires the atom count to equal the input `* xyz`. It would refuse every
  cluster, so it does not run for `SolvatorCluster`. `read_cluster`'s solute-prefix check takes its place: the first N
  rows must be the input elements in order.
- **The molecule key is the fragment tag.** `input.property.txt` tags every row: `C(1)` is the solute, `O(2)`, `O(3)`
  … are each added molecule, in order (measured on both probe runs and the 13 research jobs).
  - A new witness, `PropertyFile::last_geometry_with_fragment_tags`, keeps the tag. `elements.rs` strips it today.
  - The property file of a SOLVATOR job is bounded (one `$Geometry`) and is read whole, under its cap (rule #5).
  - **The tags are required.** A cluster with no property file, or with untagged rows → R4 `SolvatorNoTags`. There is
    no fallback to a block layout guessed from the monomer size.
- **Post-condition (rule #9, E2).** The named perception is the Rust one: `parse::elements::perception_radius_angstrom`
  × 1.2 with `is_cation_element`, the rule of `compare.rs`. It holds no sidecar. Three checks:
  1. every solvent block (tag ≥ 2) is **exactly one connected component**, after excluding cation contacts;
  2. **no non-cation bond crosses a tag boundary;**
  3. **every pair is perceived.** An element with no perception radius → refused. `compare.rs:173` skips such a pair,
     so a crossing bond could otherwise go unseen.

  The verifier recomputed this on all ten 75-atom and three 51-atom research clusters plus p2a/p2b: all pass, and all
  74 ±1 boundary shifts fail.

  The solute may be several components: a salt such as K⁺ + an anion is two. A failure → R4 `SolvatorSplitMismatch`,
  naming the blocks and the crossing bonds. A G2 Part A test pins this on the ten 75-atom research K⁺ clusters, where
  K⁺–O(DMF) at 2.23–2.34 Å is a cation contact (they must pass), and on a ±1 tag-boundary shift (it must fail).
- **`solvator:<k,…>` — selection.** Rows kept are tag 1 plus every row whose tag is in the list, in the cluster's
  order. Each k must be an existing tag ≥ 2, else R4.
- **Charge and multiplicity (E4).** Taken from the SOLVATOR job's own `* xyz` line (the solute's), by the existing
  locator. The added solvent counts as neutral and closed-shell.
  - **Post-condition:** every kept solvent block has an even electron count (Σ Z). An odd block → R4
    `SolventNotClosedShell`.
  - The R5 parity check then runs on the whole selection, as for any source.
- **`job:<SOLVATOR id>` stays R4**, as today: the job has no results row. The cluster is reached only through
  `/solvator`.
- **A new read tool, `solvent_shell(job, atom)` (D3).** For each solvent molecule (tag) it returns the minimum distance
  of the molecule's atoms to the named solute atom, plus the nearest atom's index and element. It also returns the
  cation contacts among them. The agent picks tags by measurement, never by a model-chosen radius (ADR-014 (1a)).

### 4. B1 — displacement along a normal mode

- **`job:<id>/mode:<k>:<±δ>` resolves through `lineage::mode_displaced`** (`lineage.rs:354`): the TS job's final
  geometry plus (δ / v_max) · v along `.hess` column k.
  - The `.hess` is checked against `final_geometry` at parse, so the two cannot belong to different geometries.
  - The job must have a parsed `.hess`, else R4. A trans/rot column → R4. The `outside_hess_frame` guard applies.
- **δ = ±0.5 Å** is the measured Connectivity default (`wiki/orca/connectivity.md`, "δ = 0.5 Å is measured, not
  assumed"). With it the source behaves like any `job:`.
- **Any other |δ| is a model-chosen constant** (ADR-014 (1a)). New row **P6**: "a mode amplitude other than the
  measured 0.5 Å". The job is PROPOSED.

### 5. MCP surface

- **`create_job.source`** gains `irc:F|B|TS`, `solvator[:k,…]` and `mode:k:±δ`. The read tools that resolve through
  `resolve_db_conn` — `get_geometry`, `measure`, `compare_geometry` — gain them too, and report the IRC verdict
  alongside. `get_mode` keeps its own `job:<id>` parse (§2, E6).
- **New read tool `solvent_shell` (G2).** Tools 23 → 24, read tools 17 → 18.
- **Description sizes.** Each changed description stays under its cap, as the code pins them:
  - `get_job` 1,200 and `list_jobs` 1,100 (`read_tools_tests.rs:266,276`);
  - `create_job` **900**, raised from 800 for the `irc:` forms in G1 (806 measured);
  - `move_jobs` 800;
  - 700 for the others. Each unit pins its new lengths, or names the cap it raises, in its log entry.
- **Row tables.**
  - New R4 reasons, carried by `ResolveError::Problem` (§1):
    - IRC: `IrcEndNotConverged`, `IrcEndAbsent`, `IrcNeedsFrame`, `IrcUnitCheck`, `IrcVerdictMissing`, `NotAnIrcJob`;
    - SOLVATOR: `SolvatorNoTags`, `SolvatorNotSinglePoint`, `SolvatorSplitMismatch`, `SolventNotClosedShell`.
  - New row **P6**. The classify.rs module doc "P1–P5" becomes "P1–P6".

### 6. Units

Every unit runs the CLAUDE.md loop:
1. implementer Part A, pure and tested, with its wiki and log in the same change;
2. verifier CODE;
3. Anton's greenlight;
4. Part B;
5. verifier CODE;
6. the chemistry gate on a real geometry;
7. the commit, bound to the tree hash.

G1 and G2 are parsers with chemical consequences, so their implementer runs on **opus**.

- **G1 = B2, IRC (opus).**
  - Part A:
    - the trj endpoint reader with its first-frame ratio check;
    - `ParsedResults.irc`, PARSER_VERSION 8;
    - `irc:F|B|TS` in `SourceRef`, and `ResolveError`;
    - the R4 reasons, and the bare-IRC refusal in `resolve_db_conn`;
    - the internal `job_ts_geometry` for `mode_displaced` (E6);
    - minimal fixtures copied from the xTB probes (`p1*`, including `p1e`, `OptTS IRC`) **and from both research DFT
      IRC jobs** (`71eb295a`, both directions; `a7ae475b`, forward only). They are copied read-only from
      `~/.local/share/orcastudio/jobs/` job dirs; the DB is never opened.
  - Part B: the read tools report the verdict; the `create_job` description.
  - No schema change.
  - Chemistry gate: Anton opens an endpoint of a real research or probe IRC. Live: the research session uses `irc:F`
    as the source of an Opt.
- **G2 = B3, SOLVATOR (opus).**
  - Part A:
    - the tag witness;
    - `solvator[:k,…]`;
    - the split check (E2) and the electron-count check;
    - the `check_elements` bypass;
    - fixtures from `p2a`/`p2b` plus one 75-atom research K⁺ cluster.
  - Part B: `solvent_shell`, the descriptions.
  - No schema change.
  - Chemistry gate: Anton picks the DMF on K⁺ in a research cluster through `solvent_shell` → `solvator:<k>`.
- **G3 = B1, mode (sonnet).**
  - `SourceRef::Mode` with `DeltaAng`, `LineageRef::Mode` removed, and the ADR-031 §2 amendment.
  - The pin flips.
  - P6.
  - A test that stored v27 `mode:` refs still parse.
  - No schema change.

### 7. Open questions

- **F/B direction.** Is there a sign rule? Two TSs disagree. It stays UNDETERMINED, and the labels stay neutral.
- **Why DFT IRC runs write no `_IRC_*.property.txt`** while xTB runs do. Inferred: an xTB sub-job artifact. E5 does
  not depend on it. A charged or open-shell IRC is unmeasured.
- **Multi-step inputs and a leftover `%irc` with `! Opt`.** ORCA's behaviour there is unmeasured. E8 refuses the
  `$new_job` case. A plain `! Opt` input with a stray `%irc` block is still `is_irc`: its `irc:TS` would be the
  Opt's geometry, and its ends are `Absent` (no trj), so they are refused.
- **Whether ORCA runs the IRC after an OptTS that did not converge** is unmeasured. E9 refuses the ends either way.
- **`mode:` / `get_mode` on a multi-step IRC job** are not refused by E8: `job_ts_geometry` does not check for a
  second job. Which step's `.hess` that is remains unmeasured. A follow-up decides whether E8 extends to them.
- **The `get_geometry` / `measure` descriptions** do not yet list the `irc:` forms; the tools accept them. This is a
  follow-up, inside the 700-byte cap.
- **Partial SOLVATOR placement** (NSOLV > 1): unseen. The split check refuses a broken cluster.
- **The tag-versus-cluster check (§3) is vacuous on 12 of the 13 research jobs.** They have no
  `input.solvator.xyz`, so `read_cluster` reads the same property file. It bites only where both files exist, as on
  every job collected after `24c3b0e`.
- **Perception × 1.2 on a tightly packed cluster:** H-bonds stayed above the cutoff in the probes. A real non-cation
  merge is refused (§3), not mis-split.

### 8. Part II and amendments (rides with the units)

- **Part II (an ADR-029 amendment after G3)** designs D5–D11 and decides the questions DESIGN round 1 raised:
  1. what a built molecule's `SourceStamp` means, given that a built xyz differs from its base, against ADR-031 D4;
  2. `molecules.source_job_id` in ADR-031 §6's delete path (FK);
  3. `build_geometry` against decision 5 and the B7 write rules: the cap and its window, the refused-audit row, an
     ops bound within the audit CHECK, and the result size;
  4. the placement planner (Rust plan executed through sidecar set-internal, not a second kernel);
  5. deleting a component of unknown charge;
  6. the clash factor (a probe on research structures);
  7. where a built molecule lands in the tree;
  8. what a "fragment" is;
  9. re-deriving the sidecar's target and `max_static_displacement` in Rust.
- **ADR-027 pointers (with G1–G3):**
  - decision 3: the new R4 reasons and P6;
  - decision 4: the new source forms;
  - decision 7: `solvent_shell` and the tool counts.
- **ADR-031 §2 amendment (with G3):** `mode:` moves into `SourceRef`, with the same canonical text. `LineageRef` is
  `Mcp(SourceRef)` only.
- **`wiki/orca/irc.md`** was corrected with this revision (the endpoint-to-TS distances, and the first-block witness
  table).
