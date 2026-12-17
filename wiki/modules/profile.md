# Module: profile (the reaction-profile table's core)

**Status:** built (unit B11 Parts A and B, `wiki/log.md` 2026-12-15): the pure core and its caller, the MCP
read tool `get_profile`.
**Files:** the core `src-tauri/src/profile.rs` (tests in `src-tauri/src/profile/tests.rs`); the tool
`src-tauri/src/mcp/tools/profile.rs` (tests in `mcp/tools/profile_tests.rs`), registered in
`mcp/server/read_tools.rs`.
**Decision records:** [ADR-032](../architecture/adr-032-profile-table.md) (the spec, revision 2); the measured basis
is [`orca/thermochemistry.md`](../orca/thermochemistry.md).

## What it does

`compute_profile(&ProfileRequest, &HashMap<job_id, MemberFacts>) -> Result<Profile, ProfileError>` turns a profile the
caller declares into relative free energies, applies the standard-state corrections term by term and computes the
linear energetic span. A number is **right or refused**: every member condition is a positive check, and every refusal
is gathered **before any number is computed**.

The core is pure: no database, no file reads, no MCP server types. Its caller, `get_profile`
(`mcp/tools/profile.rs`, below), reads each member's row and the bounded head and tail of its `output.out` into a
`MemberFacts` and hands them in.

## Input (ADR-032 §1)

- `ProfileRequest { points, zero?, solvent_concentration_m? }`, deserialisable from JSON (`count` defaults to 1).
- `points`: 2–40 (`MIN_POINTS`/`MAX_POINTS`), in reaction-coordinate order. Each is `{ label, kind: min|ts, members }`.
  Labels are unique and 1–80 characters (not bytes). Each point has 1–8 members.
- A member is `{ job_id, role: solute|solvent, count: 1..=4 }`. The job id is checked by `mcp::resolve::ident`.
- A job appears at most once per point (use `count` for equivalents) and has one role everywhere.
- `zero` is a point label; the first point when absent.
- `solvent_concentration_m` is required when any member is a solvent and lies in (0, 60] mol/L. It is **refused when
  no member is a solvent**, because an unused number in the response would look applied.

A malformed request returns `ProfileError::Input(Vec<InputProblem>)` with every problem, before any member is looked
at. An `InputProblem` names the point where it was found by its 0-based index (`index`; a repeated label also names
its first occurrence, `first`), carries a job id as a field where it has one (`Count`, `JobTwiceInPoint`,
`JobTwoRoles`), and its Display is the **reason alone**: it quotes no label, zero or job id. `JobId` (an id that is not
an id) names its member position and does not carry the id, since `ident`'s message quotes it; `Count`,
`JobTwiceInPoint` and `JobTwoRoles` carry the caller's id as given, which need not be an id (`get_profile` echoes it
in `job_ids` through `echo`, ≤ 200 serialised bytes). An over-long id (> 200 bytes) never reaches `validate`:
`get_profile`'s `check_echo_bounds` refuses it first, by position, with no id. `point_indices()` (at most two) and
`job_id()` expose the identity (ADR-032 Part B amendment).

## `MemberFacts`: what `get_profile` fills

| Field | Source |
|---|---|
| `title` | `jobs.title` (shown only) |
| `status` | `jobs.status` |
| `input_content` | `jobs.input_content` |
| `free_energy_g_eh`, `imaginary_count` | `results` columns (Eh) |
| `final_geometry_elements` | `data_json` → `$.final_geometry.elements` |
| `converged`, `earlier_not_converged` | `$.converged`, `$.earlier_not_converged` |
| `scale_factor` | `$.frequencies.scale_factor` |
| `temperature_k` | `$.thermochemistry.temperature_k` |
| `output_head` | the first ≤ `OUTPUT_HEAD_MAX_BYTES` (64 KB) of `output.out` |
| `output_tail` | the last ≤ `OUTPUT_TAIL_MAX_BYTES` (256 KB) of `output.out` |

A job id with no entry in the map is refused as `UnknownJob`.

## Qualification (ADR-032 §2)

Each distinct job is checked once, in order of first appearance. Every failing condition becomes one
`Refusal::Member { points, job_id, problem }`. `points` lists every point that holds the job, so a spectator such as
t-BuOH that fails is named in every point it appears in. A member is admitted only when **every** condition holds:

| Condition | `MemberProblem` when it fails |
|---|---|
| `status = parsed` | `Status` (prints the status plainly: "status completed, not \`parsed\`"; absent → "status unknown, not \`parsed\`") |
| the `* xyz <charge> <mult>` line reads strictly (`mcp::charge_mult::locate_charge_mult`; also refuses `* xyzfile`) | `Charge` |
| the header separates from the coordinates (`mcp::resolve::header_of_input`) | `Header` |
| the level reads strictly (`MethodSignature::of_level_text`, the `level_from_job_conn` path) | `Level` |
| a `!` keyword of `OPT_FAMILY` (Opt, OptTS, TightOpt, VeryTightOpt, LooseOpt) | `NotOptimisation` |
| a `!` keyword of `FREQ_TYPE` (Freq, NumFreq, AnFreq) | `NoFrequencies` |
| every `%geom` block passes `mcp::resolve::geom_leaves_a_stationary_point` (only Calc_Hess / Recalc_Hess / MaxIter) | `GeomNotStationary` |
| no `%freq` block | `FreqBlock` |
| every other block is in `ALLOWED_BLOCKS` (pal, maxcore, scf, cpcm, geom) | `BlockNotAllowed(name)` |
| no `!` token begins with `mass` (case-insensitive) | `MassKeyword` |
| every coordinate row's element token is itself an element (`z_of(normalise_element(tok))`) | `AtomToken { atom }` (0-based; never the row text) |
| `converged = Some(true)` | `NotConverged` |
| `earlier_not_converged = Some(false)` (`None` = not checked; a re-parse sets it) | `EarlierNotConverged` |
| G present and finite | `MissingFreeEnergy` |
| `|T − 298.15| ≤ 1e-6` K | `Temperature` |
| imaginary count present | `MissingImaginaryCount` |
| `scale_factor` absent or exactly 1.0 | `ScaleFactor` |
| a stored final geometry whose every element is a plain element | `Geometry` |
| the input's coordinate element sequence (normalised, in order) equals the stored final geometry's (rule #9; the comparison of `mcp::resolve::check_elements`, whose signature takes a `Job` and `SourceAtom`s, so it is not reused) | `ElementSequence { index, input_atoms, stored_atoms }` (the first differing 0-based index; a length difference counts at the shorter one's end) |
| the head's **first** `Program Version x.y.z` (`connection_test::parse_orca_version`) is exactly 6.1.1 or 6.1.0 | `NoOutputHead`, `NoVersion`, `UnmeasuredVersion` |
| the tail's **last** `THERMOCHEMISTRY AT` section prints the measured defaults (below) | `NoOutputTail`, `PrintedThermo(..)` |
| that section's `Final Gibbs free energy ... <G> Eh` is the stored G within `PRINTED_G_TOL_EH` = 1e-8 Eh (rule #9: the checked section is the stored number's; ORCA prints 8 decimals, so rounding alone is ≤ 5e-9) | `PrintedThermo(FinalGibbsUnreadable)` (missing number or not `Eh`), `PrintedGibbsMismatch { printed, stored }` |

The charge is checked as its own refusal **before** the header, although `header_of_input` reads the same `* xyz` line
and would also refuse it. That way the refusal names the charge.

**How the header lexer sees `%maxcore` and `%pal`** (pinned by `header_lexer_sets_maxcore_aside_and_keeps_pal_a_block`):

- `header_of_input` sets the app's `%maxcore <n>` line aside, using the memory preflight's locator, so it never reaches
  the header as a block. On its own the lexer would read it as a `%maxcore` block that never closes, which is a
  violation.
- `%pal nprocs N end` is an ordinary closed block named `pal`.

So `maxcore` in `ALLOWED_BLOCKS` is listed as the ADR names it and is never reached in practice.

**The printed thermochemistry** (`check_printed_thermochemistry`, ADR-032 §2.6, F8). In the tail, the last line that
starts with `THERMOCHEMISTRY AT` opens the section, and the first `Final Gibbs free energy` line after it closes the
section (no such line → `NoEnd`). Inside the section:

- the title must be `298.15K`;
- the header block is the lines after the dashes, up to the first blank line. It must hold exactly:
  - `Temperature ... 298.15 K`
  - `Pressure ... 1.00 atm`
  - `Quasi RRHO ... True`
  - `Cut-Off Frequency ... 1.00 cm^-1`
  - `Total Mass` (any value)
  - and at most once the non-key line `The molecule is recognized as being linear` (whitespace-normalised),
    which ORCA 6.1.1 prints for a monatomic species directly under `Cut-Off Frequency`
    (`orca/thermochemistry.md`, "A monatomic species prints an extra header line"; Anton, option (b)). It
    reports a geometric classification; the settings are still checked on their own lines. It is admitted
    **only for a single-atom member**: `check_printed_thermochemistry(tail, atoms)` takes the stored final
    geometry's atom count (`None` when it did not read) and refuses the line unless it is exactly one —
    fail-closed — as `LinearLineNotSingleAtom { atoms }` ("… for a member of 3 atoms; that line is admitted
    only for a single atom"). A linear polyatomic stays UNDETERMINED (Anton's narrowing, `wiki/log.md`
    2026-12-15).

  Any other key → `UnknownKey`; any other line without `...` → `HeaderShape`; a key (or the linear line)
  printed twice → `DuplicateKey`; a missing key or another value → `Value`;
- exactly one line holds `using a reference frequency of 100.0 cm-1`;
- the closing `Final Gibbs free energy ... <G> Eh` line reads as a finite number in Eh, which
  `check_printed_thermochemistry` returns for the tie to the stored G.

Whitespace in a value is normalised before the comparison. The line shapes are those of the real ORCA 6.1.1 and 6.1.0
tails `tests/fixtures/xver/opt_freq_water/v61{1,0}/mayer_tail.out`, which match the probe's `r6_gas` run
(`orca/thermochemistry.md` §a). An RRHO run prints `Quasi RRHO ... False` and no `Cut-Off` line, so it is refused. A
multi-value `%freq` run's last section is its last (T, P) pair, and that is what the stored G is.

## Cross-member checks

These are gathered together with the member refusals:

- **Same method.** Every member whose signature reads must have the signature of the first such member (in point
  order). Otherwise `Refusal::MixedMethod`, which names both points, both jobs and both signatures. The strict signature
  keeps each `%cpcm` block's text, so SMD(DMF) and SMD(THF) differ.
- **One solvent.** All `solvent` members must have one Hill formula (`mcp::tools::molecules::hill_formula`).
  Otherwise `Refusal::SolventFormulas`.
- **Atom balance.** For every point, `Σ count · elements` must equal the zero's. Otherwise `Refusal::AtomBalance` with
  the per-element difference (`ElementDelta`).
- **Charge balance.** For every point, `Σ count · charge` must equal the zero's. Otherwise `Refusal::ChargeBalance`.

A point is balanced only when the elements and charges of its members (and of the zero's members) were readable. A
point that could not be balanced is already refused through its members.

Every `Refusal` keeps its identity apart from its reason: `point_labels()` (a member's every point; `[point, reference
point]`; `[point, zero]`; none for the solvent formulas), `job_ids()` (the member's job; `[job, reference job]`; every
solvent job; none for a balance) and `reason()` — the `MemberProblem`, the two signatures each cut to
`SIGNATURE_MAX_BYTES` (280), the formulas in job order, the element deltas, the two charges — which quotes no label
and no job id. The Display (points first, reason last) stays for the core's own `ProfileError` text; `get_profile`
serves `reason()`.

## Arithmetic (ADR-032 §3; rule #11)

| Constant | Value | Source |
|---|---|---|
| `HARTREE_TO_KCAL_MOL` | 627.5094740631 | `parse/units.rs` (reused) |
| `GAS_CONSTANT_KCAL_MOL_K` | 1.987204259e-3 | `mcp/tools/goat.rs` (reused) |
| `GAS_CONSTANT_J_MOL_K` | 8.314462618 | pinned to the kcal value · 4184 within 1e-8 |
| `STANDARD_TEMPERATURE_K` | 298.15 | checked on every member |
| `STANDARD_PRESSURE_PA` | 101,325 (1 atm, ORCA's unit, measured) | `orca/thermochemistry.md` §b |
| `V_m = R·T / P · 1000` | 24.4654 L/mol (pinned to 1e-4) | — |
| `TIE_KCAL_MOL` | 0.005 | ADR-032 §3 |

Per point:

- `G_point = Σ count · G` (Eh).
- `ΔG_1atm = (G_point − G_zero) · 627.509…`, converted once.
- `n = Σ count` and `n_solv = Σ count` over the solvent members, giving `Δn` and `Δn_solv` against the zero.
- `corr_1M = Δn · RT ln V_m`, where `RT ln V_m` = 1.8943 kcal/mol.
- `corr_solv = Δn_solv · RT ln [S]` (0 when no member is a solvent; `RT ln 12.92` = 1.5160).
- `ΔG = ΔG_1atm + corr_1M + corr_solv`. A released DMF gets +3.41.

**The span** (`linear_span`, F4) runs over `ΔG`:

- For each `ts` point j, `δ_j = ΔG(j) − min ΔG(i)` over the **`min` points before it**. When no `min` point precedes
  it, δ is `None` with a reason.
- The span is the largest δ. TDTS is the TS that gives it; TDI is that TS's deepest preceding intermediate. On equal
  values, the first point wins.
- The other TS points within 0.005 of the span are listed (`tied_tdts`), and so are the other minima within 0.005 of
  the TDI (`tied_tdi`).
- When no point has a δ, the span is `None` with a reason ("the profile has no ts point" / "no ts point has a preceding
  min point").
- The span does not depend on the zero: the corrections are differences, and every δ is a difference.

**Warnings** (not refusals):

- a `ts` point whose imaginary-mode total (`Σ count · imaginary_count`) is not 1;
- a `min` point whose total is not 0;
- a `ts` point with no member that has `OptTS`.

## Output (ADR-032 §4)

`Profile` (serde-serialisable) holds:

- `zero` and `method_signature` (the display form);
- `constants`: T, both R, P, the Eh→kcal factor, `V_m`, RT, `RT ln V_m`, and `[S]` / `RT ln [S]` only when used;
- `basis` = `BASIS_SENTENCE`;
- `points`: one `PointRow` each, with its members, `g_point_eh`, `dg_1atm_kcal`, `dn`, `dn_solv`, `corr_1m_kcal`,
  `corr_solv_kcal`, `dg_kcal`, `imaginary_modes` and warnings;
- `span`: a `SpanResult` with the value, TDTS, TDI, the ties, the per-TS δ, `definition` = `SPAN_DEFINITION`, and the
  reason when there is no span.

Every number is at full precision. `get_profile` renders it (below): Eh as `serde_json` writes it (the shortest
round-trip), kcal/mol to 2 decimals in its text table, titles clipped to 60 bytes, and the 40,000-byte result cap.

## Reused, not copied

- `mcp::resolve`: `header_of_input`, `geom_leaves_a_stationary_point` (widened to `pub(crate)` for this module) and
  `ident`.
- `MethodSignature::of_level_text` and `has_keyword`.
- `mcp::classify`: `OPT_FAMILY`, `FREQ_TYPE` and `normalise_element`.
- `mcp::assemble::read_coordinate_block` and `mcp::charge_mult::locate_charge_mult`.
- `parse::elements::z_of`.
- `connection_test::parse_orca_version` (the `Program Version\s+(\d+\.\d+\.\d+)` regex).
- `mcp::tools::molecules::hill_formula`.
- `HARTREE_TO_KCAL_MOL` and `GAS_CONSTANT_KCAL_MOL_K`.

## The MCP tool `get_profile` (ADR-032 §4, §5, §7)

`mcp/tools/profile.rs`, registered in `mcp/server/read_tools.rs`; the full description is in
[`mcp-server.md`](mcp-server.md) ("`get_profile`"). In short:

- the arguments are a schema'd mirror of `ProfileRequest` (`ProfileArgs`, `deny_unknown_fields`;
  `count` defaults to 1); every over-long job id (> 200 bytes), label or zero (> 80 characters) is
  reported first by position, never quoted, and those entries are the whole `refused: "request"` list;
  otherwise `validate` runs before any read;
- every member's row is read in **one** statement under **one** hold of `DbState`, the guard is
  dropped, then each `output.out` head (≤ 64 KB, a capped forward read) and tail (≤ 256 KB,
  `local_backend::read_tail`) is read; an unreadable file is `None`, refused by the core;
- the answer is a text table (kcal/mol to 2 decimals) plus the structured profile at full precision,
  each distinct job listed once with its title cut to 60 bytes, and `refused: null`; over 40,000 bytes
  it is a `TooLarge` tool error with the size, never cut;
- a refused request or profile is a **successful result**, not a tool error: `{refused: "request" |
  "profile", profile: null, refusal_count, refusals, refusals_truncated}`, each entry `{point_indices,
  job_ids (≤ 8, echoed), job_id_count, problem}` with the reason alone in `problem` (≤ 600 bytes); the
  list is cut only at an entry boundary, maximally, under the 40,000-byte cap (ADR-032 Part B amendment).

The reproduction gate (ADR-032 §6) runs on a copy of the database, not in the tests. The app has no data-dir
override, so the gate's harness is an `#[ignore]` test, `reproduction_gate_get_profile_on_a_db_copy`
(`mcp/tools/profile_tests.rs`), not run by a plain `cargo test`:

```bash
# from src-tauri/; the copy must be a file named orcastudio.db outside the live data directory
ORCASTUDIO_PROFILE_DB_COPY=/scratch/gate/orcastudio.db \
ORCASTUDIO_PROFILE_REQUEST=/scratch/gate/request.json \
cargo test reproduction_gate -- --ignored --nocapture
```

`request.json` holds `get_profile`'s arguments, deserialised as the tool does (`ProfileArgs`, `deny_unknown_fields`).
The harness refuses — panics with the reason, before anything is opened — when either variable is unset or the
database path lies under the live data directory (`dirs::data_dir()/orcastudio` or `~/.local/share/orcastudio`):
first lexically (`.`/`..` folded, no filesystem access; `live_db_refusal`, tested with constructed strings only,
control `ctl:gate_live_path`), then on the resolved path (symlinks). It also refuses a path that is not a file named
`orcastudio.db`. It opens the copy as `lib.rs` opens the live one (`db::init_db` on its directory, which migrates — fine
on a copy), wraps it in `DbState`, calls `get_profile_with` and prints the served answer or the refusal list as JSON
(`--nocapture`). It asserts nothing about the chemistry; the gate is Anton's. The members' `output.out` head and tail
are read from the `jobs.job_dir` the copy's rows hold — read-only, bounded, as `get_profile` always reads them.

## Known residuals

- **The linear line's placement.** The single-atom condition is checked where ORCA 6.1.1 prints the line for an atom —
  inside the THERMOCHEMISTRY header block. A polyatomic member printing the exact line elsewhere in the section (after
  the first blank line) is not refused. Linear polyatomics are UNDETERMINED in
  [`orca/thermochemistry.md`](../orca/thermochemistry.md); a real CO₂/HCN Opt+Freq run settles where (and whether) the
  line appears. Accepted by Anton 2026-12-17 (verifier LOW-A).
- **The gate harness's live-path guard** compares paths: it canonicalises the live directory's parent, not
  `~/.local/share/orcastudio` itself, so a symlinked live directory (or a hard link to the live database) would pass.
  The real live directory is a plain directory; the harness is run by the orchestrator on a known copy (verifier LOW-B).
- `MixedMethod`'s refusal compares each member with the first readable one; when that member is the odd one, the
  others are named as differing (wording only; still refused).
