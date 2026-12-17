# ADR-032: The profile table — relative free energies with declared standard-state corrections

**Status:** **Accepted** · 2026-12-15 (Anton, revision 2) — forks F1–F4 decided by Anton on the orchestrator's leans; DESIGN
round 1 **FAIL** (H1: the `%freq` refusal was a denylist of the probed keys, so anything untested passed — fail-open
against rule #9; M1–M6, L1–L8) → revision 1 with forks F5–F7 by Anton → DESIGN round 2 **PASS WITH FINDINGS**
(MED-1 the stationarity predicate was a one-item denylist; MED-2 the thermochemistry can change without `%freq`;
MED-3 "plain atoms" missed glued tags; LOW-1..11) → revision 2 with forks F8–F9 by Anton → accepted 2026-12-15. Units: Part A (the pure core), Part B (the MCP tool). **Amended 2026-12-15 (Part B):** the
response size (an over-cap answer refused whole) and a refused profile as an ordinary result with a bounded refusal
list — DESIGN r1 FAIL, r2 FAIL → Anton → r3 PASS WITH FINDINGS (see the Amendment at the end).
**Relates:** [ADR-018](adr-018-reaction-energy-reference.md) (Fork A, "the standard state is named, not auto-applied" —
**amended by this ADR**, §8), [ADR-027](adr-027-mcp-orchestration-server.md) (§6 method signature, §7 the read-tool
surface — **amended by this ADR**, §9), [ADR-021](adr-021-group-export-projection.md) (B12 left qRRHO / pressure to this
ADR's prober; its `G_SENTENCE`, §11), [`orca/thermochemistry.md`](../orca/thermochemistry.md) (the rule-#10 record this
ADR rests on).
**Stages:** ROADMAP wave 2, B11 (research handoff `notes/handoff-orcastudio-2026-12-05.md` §B.11).

## Problem

The research agent builds every reaction profile by hand (`notes/results.md`, the K⁺ profile and its energetic span,
:1296-1325): it reads each job's G through `get_results`, sums the members of each point, subtracts the zero, adds
`Δn · RT ln 24.46` for the change in the number of free species, adds `RT ln [S]` for an explicit solvent molecule
(research `wiki/chemistry/cluster-continuum.md`: DMF 12.92 M), and takes the span from the deepest preceding
intermediate. Each step is a slip waiting to happen (a copied energy, a wrong Δn, a wrong charge state, a mixed level),
and none of it is checked against the jobs.

What the app knows today (explorer map `side-session-notes/…/b11-explorer-map.md`, HEAD `f679cf9`):

- the stored G is ORCA's `&freeEnergyG` of the **last** `$THERMOCHEMISTRY_Energies` block, with T, in
  `results.free_energy_g_eh` and `results.data_json` → `thermochemistry` (`parse/property.rs:303-305, :493-506`,
  `results.rs:102-112`); pressure and the qRRHO settings are not stored;
- the claim "raw ORCA G = ideal-gas RRHO, 1 atm" exists only as comments, UI labels and two wiki pages — and it is
  **wrong** about RRHO (below; §11 lists every place);
- no code computes RT ln 24.46, RT ln [S], qRRHO or a span; the reaction ΣG (`commands/reactions.rs:276-331`) and the
  composite G (`compare.ts:479-541`) are the nearest relatives.

Settled by run (rule #10, `orca/thermochemistry.md`, **ORCA 6.1.1**, 2026-12-14; 6.1.0 by the
cross-version fixture `tests/fixtures/xver/opt_freq_water`, whose v610 and v611 `$THERMOCHEMISTRY` blocks are
identical):

- with **no `%freq` block**, ORCA's G is **quasi-RRHO** (Grimme, reference 100 cm⁻¹, cut-off 1 cm⁻¹), **298.15 K,
  1 atm** (`Pressure … 1.00 atm`; the absolute T·S_trans lies on the 1 atm Sackur–Tetrode value, 250× closer than 1 bar);
- `.property.txt` records **neither** pressure's unit **nor** which entropy variant produced G — only the input's
  `%freq` block (or its absence) and the `.out` header do;
- each `%freq` key probed (`Temp`/`T`, `Pressure`/`P`, `QuasiRRHO`, `QRRHORefFreq`, `CutOffFreq`) changes G; several
  values produce a Cartesian product of blocks, T outer / P inner, and the parser keeps the last;
- `elEnergy` is the CPCM total when a solvation model is on, so a CPCM job's G includes the solvation energy;
- RT ln 24.46 with ORCA's T reproduces the research's 1.894 kcal/mol (24.465 L/mol = RT / 1 atm at 298.15 K).

**Not settled by any run** (UNDETERMINED in `orca/thermochemistry.md`): every other `%freq` key; other routes to the
thermochemistry (e.g. `! Mass2016`, which changes the atomic masses, manual `frequencies.md.txt:109-110`; `!
PrintThermoChem` with `%geom inhessname`, `thermochemistry.md.txt:364-377`); isotopic masses; a rotational symmetry
number > 1; any ORCA version other than 6.1.0 / 6.1.1. §2 does not claim to enumerate these routes: it refuses what
it cannot positively establish (allowlisted blocks, no `Mass…` keyword, plain atoms, a measured version) and **checks
the printed result** (§2.6, F8), so a route that changes T, P or the qRRHO settings fails closed whatever it is. Masses
that leave those printed lines unchanged stay a stated residual (§2.6).

## Decisions (Anton, 2026-12-14, on the orchestrator's leans)

- **F1 — surface.** A pure **Rust core** plus one **MCP read tool, `get_profile`**. No UI in the first unit; a profile
  table in the app (the Compare screen) is a later unit on the same core.
- **F2 — ADR-018 Fork A.** The profile **applies** the standard-state corrections, **explicitly and term by term**:
  every point shows ΔG at 1 atm (ORCA's), each correction term and the corrected ΔG. Corrections apply **only to what
  the caller declared** (F3). The Compare screen's barriers stay as they are — named, not applied (§8).
- **F3 — composition.** The **caller declares** each point: jobs, each with a role `solute` or `solvent`. The app sums,
  computes Δn against the zero, checks atom and charge balance, and refuses an unbalanced point. [S] is a caller input;
  the app carries no table of solvent concentrations.
- **F4 — span.** **Linear**, as the research computes it: for each TS point, `G_TS − min(G of the intermediates before
  it)`; the span is the maximum, TDTS and TDI named. No cyclic `+ΔG_r` branch (Kozuch–Shaik); the result says so.
- **F5 — `%freq` (after DESIGN r1 H1).** A member whose input has **any `%freq` block** is refused. A key may be allowed
  only after a run shows it leaves G unchanged; none is allowed today.
- **F6 — members (M1).** **Optimised jobs only in v1**: an Opt or OptTS with Freq, converged, unconstrained (§2). A
  Freq-only job (no optimisation in the same job, `converged` unknown) is refused; it returns with the composite profile.
- **F7 — equivalents (M6).** A member carries a **`count`** (1–4) that multiplies its G and enters n and the balances
  (K⁺(DMF)₂ → K⁺ + 2 DMF, two MeOH).
- **F8 — the printed thermochemistry (after DESIGN r2 MED-2).** Each member's `output.out` is checked, by a bounded
  tail read, to print the measured defaults in its last THERMOCHEMISTRY section (§2.6); plus a block allowlist and no
  `Mass…` keyword. Masses stay UNDETERMINED.
- **F9 — the optimisation family (r2 LOW-10).** Any optimisation keyword of P3's `OPT_FAMILY` (`Opt`, `OptTS`,
  `TightOpt`, `VeryTightOpt`, `LooseOpt`) qualifies; the other conditions of §2.1 are unchanged.

## Design

### 1. Input

`get_profile(points, zero?, solvent_concentration_m?)`:

- `points`: an ordered list (the reaction-coordinate order the span uses), 2–40 points; each
  `{ label, kind: "min" | "ts", members: [{ job_id, role: "solute" | "solvent", count?: 1..=4 (default 1) }] }`,
  1–8 members per point. Labels are unique (1–80 chars). A job may appear in several points (a spectator such as
  t-BuOH) but at most once per point (equivalents use `count`), and **with one role everywhere** (refused otherwise).
- `zero`: the label of the reference point (default: the first point). Its `kind` does not matter for ΔG; for the span
  it is a point like any other.
- `solvent_concentration_m`: required when any member has role `solvent`, `0 < [S] ≤ 60` mol/L; **refused if given
  while no member is a solvent** (an unused number in the response would look applied). All `solvent` members must have
  the same Hill formula of their final geometry (one [S] serves one solvent).

### 2. Members: qualification and settings (every refusal before any number; each names the point and the job)

Read under the `DbState` lock, in one statement per member set (§5): `jobs.status`, `jobs.input_content`,
`jobs.job_dir`, `results.free_energy_g_eh`, `results.imaginary_count`, and from `results.data_json` via
`json_extract` (not the whole blob, which holds the mode matrices): `$.final_geometry` whole (`StoredView` needs it;
`xyz_angstrom` has no serde default), `$.converged`, `$.earlier_not_converged`, `$.frequencies.scale_factor`,
`$.thermochemistry.temperature_k`. **No schema change.**

A member qualifies only if **all** hold (fail closed — anything not positively established is refused):

1. **Optimised and stationary (F6, F9).** `status = parsed`; on the member's `ParsedHeader` (item 2), a `!` keyword of
   `mcp::classify::OPT_FAMILY` **and** one of `FREQ_TYPE` (`has_keyword`, one tokenizer for every keyword test);
   `converged = Some(true)`; `earlier_not_converged = Some(false)` (`None` = not checked — a row from before parser v7 or
   with no readable output — is refused: a re-parse sets it); every `%geom` block passes the fail-closed allowlist
   `mcp::resolve::geom_leaves_a_stationary_point` (only `Calc_Hess` / `Recalc_Hess` / `MaxIter`; it refuses
   `Constraints`, `OptimizeHydrogens`, `inhessname`, any sub-block — made `pub(crate)`, not copied);
   `free_energy_g_eh`, `temperature_k` and `imaginary_count` present.
2. **Same method.** The member's input header is parsed with `resolve::header_of_input(&input_content)` and its level
   with the strict `MethodSignature::of_level_text` — the path `level_from_job_conn` uses (`commands/mcp.rs:189-205`);
   a parse failure refuses the member. Every member's signature must be identical. Limit (ADR-027 §6): the signature
   covers the `!` keywords and every `%cpcm` block, not other blocks (`%basis`, `%method`, …).
3. **Default thermochemistry (F5, F8).** The same `ParsedHeader` has **no `%freq` block** (its lexer already handles
   `#`, `end`, quotes and nesting; no second block scanner) and **only allowlisted blocks** — `pal`, `maxcore`, `scf`,
   `cpcm`, `geom` (item 1's allowlist); any other block name (`%compound`, `%method`, `%basis`, `%freq`, …) refuses the
   member, which also covers the signature's limit (item 2). No `!` token begins with `mass` (case-insensitive; e.g.
   `Mass2016`). `frequencies.scale_factor` is absent or exactly 1.0. `|temperature_k − 298.15| ≤ 1e-6`.
4. **Plain atoms.** The input's coordinates are an inline `* xyz` block (`header_of_input` and `locate_charge_mult`
   already refuse `* xyzfile` — `charge_mult.rs:101-104` — and the app never writes one), its rows already have four
   tokens (`read_coordinate_block`, `assemble.rs:135-138`), and the element token must itself be a plain element:
   `parse::elements::z_of(normalise_element(tok))` is `Some` — so a glued fragment tag (`N(1)`), a ghost (`H:`) or a
   point charge refuses the member. The app's and MCP's generators write `element x y z` only (`scene.ts:100-108`,
   `build-input.ts:294-306`, `assemble.rs:164`).
5. **Measured ORCA version.** The first 64 KB of the member's `output.out` (bounded read, rule #5; the banner is at
   ~3.7 KB) hold the **first** match of `Program Version\s+(\d+\.\d+\.\d+)` (the regex of
   `connection_test.rs:66`; first match only, since an echoed input comment comes later), compared **exactly** with
   `6.1.1` or `6.1.0` (not a substring: `6.1.10` must fail). Evidence for 6.1.0: the cross-version fixture
   `tests/fixtures/xver/opt_freq_water` (v610 and v611 carry identical `$THERMOCHEMISTRY` blocks). Otherwise refused
   ("thermochemistry basis measured for 6.1.0/6.1.1 only").
6. **The printed thermochemistry (F8, rule #9).** A bounded tail read of `output.out` (the `read_tail` precedent; the
   last 256 KB) finds the **last** `THERMOCHEMISTRY AT` section and asserts it prints, as measured in
   `orca/thermochemistry.md` §a, `Temperature ... 298.15 K`, `Pressure ... 1.00 atm`, `Quasi RRHO ... True`,
   `Cut-Off Frequency ... 1.00 cm^-1` and `reference frequency of 100.0 cm-1`; a missing section or any other value
   refuses the member. This closes every route that changes T, P or the entropy treatment, known or not. **Residual,
   stated:** a change of atomic masses that leaves these lines unchanged (isotopes; UNDETERMINED) is not detected beyond
   items 3 and 4.

Balances, per point, against the zero:

- **atoms**: the multiset `Σ count · elements(final_geometry)` must equal the zero's; the refusal names the element
  difference;
- **charge**: `Σ count · charge`, the charge read from each member's own `* xyz` line by
  `mcp::charge_mult::locate_charge_mult` (strict); an unreadable charge refuses the member, never guesses.

Not refused, reported per point: `imaginary_modes = Σ count · imaginary_count`, with a warning when a `ts` point's total
is not exactly 1 or a `min` point's is not 0 (research profiles do use a minimum with a small imaginary mode; the
reader decides), and a warning when a `ts` point holds no member with `OptTS`. The rotational symmetry number is ORCA's own and is not checked (UNDETERMINED for σ > 1; stated in
the basis sentence, §4).

### 3. Arithmetic (rule #11: Eh in, kcal/mol out, converted once)

- `G_point = Σ count · G_member` (Eh); `ΔG_1atm = (G_point − G_zero) · HARTREE_TO_KCAL_MOL` (627.5094740631,
  `parse/units.rs:23`).
- `R = GAS_CONSTANT_KCAL_MOL_K` (1.987204259e-3 = 8.314462618 / 4184, `mcp/tools/goat.rs:47`, already pinned equal to
  `ensemble.ts`); `T = 298.15 K` (checked, §2.3); `V_m = R_SI · T / 101325 Pa · 1000 L m⁻³` = **24.4654 L/mol**
  (pinned in a test — the measured "1 atm", not a truncated 24.46).
- `n(point) = Σ count`; `n_solv(point) = Σ count` over `solvent` members; `Δn = n(point) − n(zero)`,
  `Δn_solv = n_solv(point) − n_solv(zero)` (a zero that itself holds solvent is handled by the difference).
- `corr_1M = Δn · RT ln(V_m / 1 L mol⁻¹)` (1 atm → 1 M for every species);
  `corr_solv = Δn_solv · RT ln([S] / 1 M)` (1 M → the neat-solvent standard state, for the explicit solvent molecules;
  a released DMF gets 1.894 + 1.516 = +3.41 kcal/mol, the research's value);
  `ΔG_corr = ΔG_1atm + corr_1M + corr_solv`.
- **Span (F4)** over `ΔG_corr`: for each `ts` point j, `δ_j = ΔG_corr(j) − min{ΔG_corr(i) : i < j, kind(i) = min}`, or
  `null` with a reason when no `min` precedes it; `span = max δ_j`, TDTS = its point, TDI = its minimising
  intermediate. A **tie** = `|a − b| ≤ 0.005` kcal/mol, applied to the TDTS (competing δ_j) and to the TDI (competing
minima for one TS); all tied points are listed. The span does not depend
  on the zero (the corrections cancel in a difference) — a test changes the zero and asserts the same span.

### 4. Output

Per point: label, kind, members (job_id, title, role, count, `G_eh`, imaginary count), `G_point_eh`, `dG_1atm_kcal`,
`dn`, `dn_solv`, `corr_1M_kcal`, `corr_solv_kcal`, `dG_kcal`, `imaginary_modes`, warnings. Once: the zero, the method
signature, the constants used (`T`, `R`, `V_m`, `RT ln V_m`, `[S]` and `RT ln [S]` when used), the **basis sentence**
("ORCA 6.1.x default thermochemistry — quasi-RRHO, reference 100 cm⁻¹, cut-off 1 cm⁻¹, 298.15 K, 1 atm, the
rotational symmetry number as ORCA determined it — measured in `wiki/orca/thermochemistry.md`; standard-state
corrections applied as declared; isotopic masses not checked"), the span (value, TDTS, TDI, ties, per-TS δ, definition sentence "linear: highest
TS minus the deepest preceding intermediate; no cyclic ΔG_r term") or `null` with the reason. Eh with Rust's shortest
round-trip `{}`, kcal/mol to 2 decimals in text, full precision in the structured part. The response stays within
the 40,000-byte result cap (`RESULT_CAP_BYTES`, `mcp/tools/mod.rs:115`, `within_cap`): member titles are clipped to 60
bytes, and a response that would still exceed the cap is refused with the size, never cut mid-table; the limits of §1
are sized against it in a test (40 points × 8 members, worst-case row). *(Measured false in Part B — see the 2026-12-15 Amendment: over the cap the answer is refused whole; members are rendered as one `jobs` list referenced by a 0-based `job_index`; a refused profile is an ordinary result carrying the refusal list (cut at an entry boundary at the cap, `refusals_truncated`, the full `refusal_count`).)*

### 5. Read-only

`get_profile` reads the rows of all members under **one** hold of the `DbState` lock (`with_db`,
`mcp/server/read_tools.rs:524` — a mutex, so no re-parse writes between the rows), then **releases it** and reads the
bounded `output.out` head and tail of §2.5–2.6 (the `output` / `mode` tools' pattern, `read_tools.rs:534-560`; the job
dir exists locally for remote jobs after the fetch, `poller.rs:640-651`). It starts no ORCA run (a re-analysis at another T, P or qRRHO setting is an ORCA run, not a read) and **writes nothing**.

### 6. Post-conditions (rule #9) and acceptance

- §2's qualification, settings and balance refusals are the post-conditions that make the corrections meaningful; each
  has a negative control (remove the check → a constructed bad member passes → red), as do the span definition, the
  zero-invariance and the `V_m` pin.
- **Reproduction gate (chemistry, Anton), on a copy of the database:** the K⁺ profile and the free-anion profile of
  `notes/results.md:1296-1325`. The full job ids are assembled beforehand from the research's tables (results.md gives
  8-character prefixes; the Stage-1 table :30-66 and the K⁺ list carry the rest). Pass: |computed − published| ≤ 0.01
  kcal/mol for the ΔG (1 M) column and the spans **+17.17** (TDTS TS C–C·K⁺, TDI anion·K⁺) and **+20.02** (TDTS TS
  C–O/H, TDI anion c046), or each difference explained (the research's 24.46 differs from `V_m` by 0.00013 kcal/mol per
  Δn). A **refusal** on a research job (a `%freq` block, a header token outside `NON_METHOD` differing between members,
  an unreadable charge) is a gate result to bring to Anton, not a chemistry failure.

### 7. Where it lives, and the wiki it touches

- `src-tauri/src/profile.rs` (+ `profile/tests.rs`): the pure core — input types, qualification given already-read
  rows, balances, arithmetic, span. No DB, no MCP types.
- `src-tauri/src/mcp/tools/profile.rs`: reads the rows (§2, §5), runs the core, renders the response; registered in
  `mcp/server/read_tools.rs` like `get_goat_ensemble` (description ≤ 700 bytes, `read_tools_tests.rs:251-260`),
  `reads.rs` `TOOL_KINDS` / `READ_TOOL_COUNT` and the parity tests.
- Wiki in the same change: a new `wiki/modules/profile.md`; `wiki/modules/mcp-server.md` (the tool counts at :16,
  :1287, :1784 and the read-tool section); `wiki/index.md`; the log.

### 8. Amendment to ADR-018 (Fork A)

Fork A ("the standard state is named, not auto-applied") stands for the Compare screen's barriers and ΣG. The profile
table is the one place that **applies** a standard-state correction, and only as declared by the caller and shown term
by term next to the uncorrected value; a reader can always recover ORCA's 1 atm number from the same row. A pointer
block in ADR-018 names this.

### 9. Amendment to ADR-027 (§7 read tools)

One read tool, `get_profile` (§1–§5): tool count 22 → 23, read tools 16 → 17. It takes job ids, roles, counts and
labels only (no coordinates, no input text), returns derived numbers, and keeps ADR-027's invariants: the agent writes
no coordinates, sets no charge or multiplicity, starts nothing. A pointer block in ADR-027 names this; §7's table
changes when the unit lands.

### 10. Not in scope

- The composite profile (`E_SP` at one level + `G_corr` from a Freq at another, plan.md:297) and Freq-only members (F6):
  a member would be a pair of jobs and "same signature" would become per level. A later amendment, when Stage 6 runs.
- Boltzmann-averaged ensemble points and Curtin–Hammett (results.md:293).
- The cyclic energetic span.
- The app UI table (F1: a later unit on this core).
- Re-analysis at another T, P or qRRHO setting; allowing any `%freq` key (each needs its own run first, F5).

### 11. Found on the way (not fixed by this ADR; proposed as their own small units)

- **The TS method signature cannot tell `SMD(DMF)` from `SMD(THF)`** (`compare.ts:678-701` vs Rust
  `signature.rs:134-151`; no test pins them equal): the Compare screen could subtract a DMF reference from a THF
  pathway. A correctness fix to the UI gate.
- **"ideal-gas RRHO" is wrong** — ORCA's default G is quasi-RRHO (measured): `compare.ts:185-187`,
  `CompareView.tsx:679, :708, :732-733`, `OptTsStudyView.tsx:20, :139, :162`, `wiki/modules/reactions-ui.md:207`,
  `wiki/chemistry/reaction-barriers.md:116, :162`.
- **The SI README's `G_SENTENCE`** (`commands/si_export/text.rs:189`, ADR-021 item 8) makes no qRRHO or pressure claim;
  it could now state the measured basis for jobs without a `%freq` block. Left to an ADR-021 amendment.
- **A multi-value `%freq Temp/Pressure` job stores the last (T, P) block** without its pressure
  (`property.rs:303-305`): harmless while no profile member has a `%freq` block (F5), recorded for the parser's owner.

## Consequences

- The research agent gets the profile and the span from one read, with the method, the thermochemistry settings, the
  stationary-point status and the atom and charge balance checked — the slips of today become refusals.
- The 1 atm / qRRHO basis of every number is a measured fact tied to fail-closed refusals, not a comment.
- The first standard-state correction in the app is visible term by term; Compare is unchanged.
- One more MCP tool (ADR-027 §7), read-only.

## Amendment (2026-12-15) — Part B: the response size and the refusal list (Anton, on the orchestrator's leans; revision 2 after DESIGN rounds 1–2)

Part B measured two things §4 got wrong. Both are decided by Anton. (DESIGN round 1 FAILed revision 0 of this block:
an `isError` list collides with the three 600-byte error-text cuts every tool relies on — `ToolError::refused`,
`error_text`, `bound_errors` — and the client's handling of a long error result is unmeasured; Anton then chose to serve
the list as an ordinary result, item 2. DESIGN round 2 FAILed revision 1 — the `problem` text led with the labels, so
the 600-byte clip could cut the reason away; request problems carried labels, not indices — escalated to Anton, who
authorised revision 2 and a third round, which PASSED WITH FINDINGS (MED-1 the request side of "the reason
alone" had no control → (j); LOW-1..7 folded in). Accepted by Anton 2026-12-15.)

**1. The §1 limits do not fit the cap at their worst — option (A): keep the limits, refuse by size.** §4's sentence
"the limits of §1 are sized against it in a test (40 points × 8 members, worst-case row)" does not hold: 40 × 8 with
320 distinct jobs and 80-character labels of 4-byte characters renders 133,891 bytes, and 40 × 3 with the same labels
66,726 bytes, against the 40,000-byte cap (each distinct job ≈ 190 bytes; a label appears in its point, the table and
the span). The §1 limits stay. The rule: **an answer over the cap is refused whole with its size (`TooLarge`), never
cut.** Tests pin that a large realistic profile is served and ≤ `RESULT_CAP_BYTES` with all 40 points (40 × 3 members,
42 distinct jobs, 140-byte titles clipped to 60, 80-character ASCII labels, every warning; measured 37,851 bytes —
recorded, not asserted), and that both worst cases above are `TooLarge`. The research profiles' sizes are recorded at
the reproduction gate. §4's per-point member fields are rendered as a `jobs` list (each distinct job once: `job_id`,
title, role, `g_eh`, imaginary count) and per point `members: [{job_index (0-based into jobs), count}]` — no field lost.

**2. A refused profile is an ordinary result carrying the refusal list — not a tool error.** §2 promises "every
refusal before any number"; one tool error cut at 600 bytes shows two or three of them. So, like `create_job`'s
`disposition: refused` with `reasons` (ADR-027 B7), a refusal is served as a **successful** result through the same
path as the table (`served_text`, `RESULT_CAP_BYTES`; a successful result up to 49,000 characters reaches the model
inline — `mcp-transport-probe.md` §3, measured), with **no profile number in it**:

- **shapes:** refused — `{ "refused": "profile" | "request", "profile": null, "refusal_count": N, "refusals":
  [entry…], "refusals_truncated": bool }`; served — the profile view (§4 as amended in item 1) plus `"refused": null`,
  with no `profile` key. A reader tests `refused`;
- **an entry:** `{ "point_indices": [0-based], "job_ids": [≤ 8, each through `echo`], "job_id_count": n,
  "problem": "<the reason>" }`, arrays empty where none applies. **Identity lives only in the arrays; `problem` is the
  reason alone and quotes no label:** for `Refusal::Member` the `MemberProblem`'s Display; for `MixedMethod` the two
  signatures (its two points and two jobs in the arrays); for `AtomBalance` the element deltas and for `ChargeBalance`
  the two charges (`point_indices` = `[point, zero]`, no job); for `SolventFormulas` the formulas (its jobs in
  `job_ids`, no point); `MixedMethod`'s arrays are `[point, reference point]` and `[job, reference job]`, each
  signature clipped to 280 bytes so both survive the 600-byte cut; for a request problem the core's reason text,
  which after the type change quotes no label, zero or id (`JobId` does not carry `ident`'s message, which quotes the
  id — `resolve.rs:98`). A core refusal's labels map to their single index (labels are unique once `validate`
  passes). `problem` is cut by `clip` to
  `REFUSAL_MAX_BYTES` (600 serialised bytes, escapes counted). Points are identified by index, so two labels that clip
  alike stay distinguishable;
- **request problems name the point where they were found:** the core's `InputProblem` carries that point's 0-based
  index (a core type change in `profile.rs`, made with this unit) and a label is never mapped back to indices, so a
  request entry holds at most 2 indices (`DuplicateLabel`: the repeat and its first occurrence; `UnknownZero`: none),
  however many points the request has (the schema's 40 is advisory). A `JobId` problem (an id that is not an id)
  names its point and member position and quotes no id; `Count`, `JobTwiceInPoint` and `JobTwoRoles` carry the id in
  `job_ids` through `echo`;
- **`check_echo_bounds` runs first; if it finds any over-long field, its entries are the whole `refused: "request"`
  list and `validate` does not run.** It reports every over-long field (not only the first) by position (point index,
  member index, or "zero"), quoting nothing — the member index and `zero` are named in `problem`;
- **bounds:** a named constant `REFUSAL_ENTRY_MAX_BYTES` = 2,400 — one core entry is at most 40 indices + 8 echoed ids
  (≤ 200 serialised bytes each) + a 600-byte `problem` + keys ≈ 2,397 bytes, and a request entry less — so the first
  entry always fits. Entries are taken in the core's order while the next one keeps the serialised result — with its final
  `refusals_truncated` and `refusal_count` — ≤ `RESULT_CAP_BYTES`;
  the cut is **at an entry boundary** and **maximal** (the next entry would not have fitted), with
  `refusals_truncated: true` and the full `refusal_count`. `within_cap` / `served_text` stay the post-condition on the
  whole result;
- **stays a tool error, unchanged** (600-byte cut, 200-byte argument echo, `bound_errors`): rmcp argument errors,
  `TooLarge`, `App`/`ProfileError::Internal`. Nothing in `ToolError`, `error_text` or `bound_errors` changes.

A refusal entry may quote numbers (a printed vs stored G, charges, a temperature) — it is a statement of why; the
result has `profile: null` and no ΔG, so it cannot be read as the profile.

**Negative controls (each red, then restored):**
(a) drop `within_cap` from the core → the 40 × 8 case is `Ok` → red.
(b) a render that drops points to fit → the served 40 × 3 case's 40-point assertion red, and both worst cases'
`TooLarge` assertions red.
(c) cut the refusal list back to 600 bytes (or serve it as a tool error) → an end-to-end `call_tool` test with ≥ 10
refusals (> 600 bytes) asserting every entry present → red.
(d) cut mid-entry, or `refusals_truncated` false while fewer entries than `refusal_count`, or stop at a fixed count →
a test asserting whole entries, the flag, and maximality (adding the next entry would exceed `RESULT_CAP_BYTES`) → red.
(e) remove the per-entry `problem` clip or the 8-id cap → a pathological entry (`ReferenceFrequency` with many found
lines; `SolventFormulas` over 320 jobs) exceeds `REFUSAL_ENTRY_MAX_BYTES` → red.
(f) remove `echo` on `job_ids` → a 200-byte id of `"` (valid for `ident`, 400 serialised bytes) is an `UnknownJob`
entry whose `job_ids[0]` is over 200 serialised bytes → red.
(g) the existing over-long-`job_id` case of `ctl:error_quotes_input` moves to a `refused: "request"` result test (no
input quoted: the longest run of the input in the result is 0); `ctl:error_quotes_input`'s `get_profile` case becomes
an unknown 10,000-byte argument field, still a tool error ≤ 600 bytes with ≤ 200 bytes of echo — break: route
`get_profile`'s argument error through the refusal shape → red.
(h) build `problem` from the `Refusal` Display (labels first) → a `Member` entry for a job in 40 points with
80-character labels no longer contains its `MemberProblem` text → red.
(i) map a request problem's label back to every point with that label → a request with 1,000 duplicate labels yields
an entry over 2 indices → red.
(j) build a request entry's `problem` from today's `InputProblem` Display → a request whose labels are 80 × U+0001,
with a 200-byte U+0001 job id (`JobId`) and a 200-byte `"` id with `count: 9` (`Count`), yields an entry whose
`problem` lacks its reason text or quotes a run of the input → red.

**Propagation (same change):** `mcp-server.md` — the `get_profile` section (Order, Refusals, the answer shape), its caps-table
row, the `tools/profile.rs` file-table row (`refusal_of`), and the sentence near the caps table that "every refusal
message is cut to 600" (it names this one exception: a refused profile is a result, not a refusal message);
`profile.md`'s Part B paragraph (the refusal and the "is refused" over-long id/label sentences); `tools/mod.rs`'s
module docs ("every refusal message is cut to `REFUSAL_MAX_BYTES`" — the same exception); `tools/profile.rs`'s module,
`check_echo_bounds` and `refusal_of` docs; the `GET_PROFILE` description in `read_tools.rs` (how a refusal arrives, still ≤ 700 bytes);
ADR-027 §7's `get_profile` row; this ADR's Status line and `wiki/index.md`'s ADR-032 entry (name this amendment).
`bound_errors`' and `error_text`'s statements stay true (tool errors are unchanged).
