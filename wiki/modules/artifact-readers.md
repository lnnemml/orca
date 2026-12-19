# Module: Artifact readers (`src-tauri/src/parse/`)

**Status:** the authoritative result-parsing tier of ADR-012 — own Rust parsers over ORCA's
structured artifacts, replacing the abandoned cclib plan: `.property.txt` (unit 3.4/3.5, the
template), `.hess` (unit 3.6, frequencies / IR / normal modes), `_trj.xyz`/`.xyz` (unit 3.7,
trajectory), `orca_2json` (unit 3.7, MO energies/occupancies → HOMO/LUMO), and (Phase 4.5 B1)
`.relaxscanact/.relaxscanscf.dat` (the **fifth reader**, relaxed-scan profile). All are wired into
the job pipeline via `results.rs`: on completion the job is parsed and advanced to `parsed`.

## Why this exists
cclib 1.8.1 crashes on ORCA 6.1.0 output and ORCA 6 is outside its handled matrix
([ADR-012](../architecture/adr-012-output-parsing-ownership.md), `orca/parse-sources.md`). The
sources are stable ORCA files we already own on disk; reading them is plain text-to-struct, so
the tier lives in Rust (no chemistry library; `orca_2json` is a binary spawn → ADR-009).

## The template — every reader is two-layered
`property.rs` is the first reader and the **template** the other three copy. The shape is the
point:

1. **Generic tokenizer** — understands only the file *grammar*, not any block by name.
   `.property.txt`'s is `$Block … $End` with `&prop [&Type …, &Dim …, &Units …]` entries whose
   value is inline (scalar) or on following lines (a coordinate table / indexed array). It keeps
   **every** block it sees, including ones it has no accessor for.
2. **Typed accessors** — interpret known blocks and **convert to canonical units at this one
   boundary**. Raw file numbers do not escape layer 2 uninterpreted.

Not a bag of per-block regexes: that shape breaks silently on the next ORCA version. A grammar
tokenizer bends; unknown constructs surface instead of vanishing.

## Units held by type — the central guard (rule #11)
Measured: `.property.txt`/`.hess` geometry is **Bohr**, the app is **Å** everywhere; a forgotten
×0.529 renders a plausible, 1.889×-too-large molecule (no crash). So the canonical length is a
type, `parse::units::Angstrom`, with a **private** field in its **own** module. `property` is a
*sibling*, so it cannot write `Angstrom(x)` — it must call `from_bohr` (convert) or `from_angstrom`
(already canonical). Choosing wrong is the one remaining bug, and a **post-condition test**
(`missed_bohr_conversion_fails_loudly`) goes red at ≈1.889× when it happens. Canonical set:
length Å, energy Eh, frequency cm⁻¹, IR km/mol.

## Typestate — the post-condition is ON the path, not beside it (rule #9)

An earlier shape had `parse()` return a value-bearing handle and left `verify_*`
as separate methods a caller could simply *not* call — numbers read unchecked, and
it compiled. Rule #9 says the post-condition must be unavoidable. So the reader is a
typestate, the same shape as ADR-010's `parse_output` (uncallable without the
`IndexMap` from a paired `emit_input`):

- `PropertyFile::parse` / `from_path` return an **unverified** handle. It has
  **no value accessors at all** — no `charges()`, `geometries()`, `final_energy()`.
  Only `unknown_block_names()` (rule-#10 diagnostics must work even when verification
  fails) and `verify()`.
- `verify(reference_angstrom)` runs all three post-conditions and, only on success,
  returns `Verified` — the **only** type with value accessors.
- So `PropertyFile::parse(text).charges()` **does not compile**: `charges` exists
  only on `Verified`, which exists only downstream of a passed `verify`. A caller
  cannot read a number without having verified it.
- The **caller supplies the reference** (each job has its own `input.inp`). The
  reader never reads `input.inp` itself — that would be a hidden cross-module
  dependency. `results::parse_and_store` extracts the reference from the job's
  stored `input_content` and passes it in.

## Post-conditions (rule #9 + #11), errors not warnings
- **Geometry** — given a known-Å reference (the input xyz), the reader recomputes the first
  `$Geometry` after conversion and, for the threshold-only readers (`property`/`hess`/`xyz`/
  `relaxscan`), asserts max Δ < 1e-4 Å (their tolerance). A missed Bohr→Å fails here, loudly.
  The `mo` reader refines this into a **Bohr↔Å ratio signature** (below) so it still fails loudly
  on a real unit error while tolerating benign same-unit `.gbw` staleness — see the fourth reader.
- **Charge order** — each population block's `&ATNO` element sequence must equal the geometry's.
  Otherwise charges would render on the wrong atoms (the ADR-010/012 seam).
- **Lengths, measured not trusted** — charges = N, `&ATNO` = N, `&grad` = 3N, `&FREQ` = 3N,
  checked against N from the geometry, never read off `&Dim`.

## Optimization convergence verdict — read BEFORE `.hess`
`parse_and_store` reads `convergence::output_scan_of_file(output.out)` once — the **last** of two
exact markers in the **whole** output, streamed line by line (rule #5), not a bounded tail: the
converged marker of a large Opt+Freq lies ~164 KB before the end (`wiki/orca/convergence-status.md`;
the tail read was parser v6, the stream is v7) — **before** the `.hess` branch and stores it as
`ParsedResults.converged: Option<bool>` (`Some(true)`/`Some(false)`/`None`). The ordering is
load-bearing: an OptTS that **reached max cycles** has a final geometry far from the seed where
`Calc_Hess true` computed the Hessian, so the `.hess` geometry post-condition (above) legitimately
fires a mismatch — the **consequence** of non-convergence, not a parser defect. So on `NotConverged`
the flow **skips `.hess`** (`hess.exists() && !not_converged`), suppressing frequencies and reporting
"did not converge (max cycles)" instead of the misleading `.hess: geometry mismatch` `ParseFailed`.
Energy/geometry/trajectory still parse (the honest partial result). A converged opt (`Some(true)`) and
a non-optimization job (`None` — SP/scan/GOAT, never flagged) take the normal path unchanged.
Rule #6 (completion = marker + exit) is untouched; the job still reaches `parsed`, carrying the flag.
Verified on the **real** DA OptTS + a real converged Opt+Freq (two `#[ignore]` real-data gates). The
equivalence gate `whole_output_verdict_equals_the_old_tail_verdict_where_it_had_one` runs the stream
and the v6 tail read (kept verbatim as a test oracle) over every file in `tests/fixtures`: they agree
wherever the tail held a marker, and the only widening is the dexketoprofen Opt+Freq (`None` → `Some(true)`).
The same pass gives `VerdictScan::earlier_not_converged` — a not-converged marker before a converged
last one — stored as `ParsedResults.earlier_not_converged: Option<bool>` (`None` = not checked: no
readable output, a scan/NEB result, a pre-v7 row; `orca/convergence-status.md`).

**The IRC verdict rides in the same pass (parser v8, ADR-029 §2).** `output_scan_from_reader` feeds
every line to `parse::irc::IrcBannerScan` too, so the output is still read once. For an IRC job
(`commands::si_export::classify::is_irc`: an `IRC` token on a `!` line, or a `%irc` block) it stores
`ParsedResults.irc: Option<IrcSummary { forward, backward }>`, each an `IrcEndVerdict` —
`Converged` / `MaxIterations` / `Absent` / `Unknown` (the rules in the IRC section below). For a v8
parse of an IRC job it is always `Some`: an output with no heading is `Absent` / `Absent`. It is `None`
for a non-IRC job, for an IRC job whose `output.out` could not be read (never a guessed verdict), and
for a row stored before v8 (`#[serde(default)]`). The same pass also feeds `parse::irc::path_summary::
PathSummaryScan`, which reads the `IRC PATH SUMMARY` block (parser v9, ADR-029 §2a): `IrcSummary` then
carries each end's detail beside its verdict (the IRC section below). `PARSER_VERSION` is **9**: every
v8 row reads as stale in the re-parse list (`commands/reparse.rs`) and in the SI export's
`old_parser_version`; re-parse stays manual. `convergence::verdict_scan_from_reader` / `verdict_scan_of_file` remain as
test-only views of the optimization part (their tests are unchanged).

## The `IndexMap` post-condition (unit 1d) — one function per reader, verified not trusted
Unit 1d pairs the readers with the ADR-016 identity core. `verify()` now takes the job's
`IndexMap<OrcaIndex>` (from `orcastudio-core`) alongside the reference, and the element-order
post-condition becomes **the map post-condition**: `parse::check_map_order(artifact_z, map,
reference, block)` asserts *the artifact's element sequence equals the order the map asserts* —
position `p` holds `map.to_atom(OrcaIndex(p))`, whose element the reference fixes **independently of
the map** (its `ids`↔`z` pairing). Each reader has exactly **one** such function — `property`'s
`check_map_order` (over the first `$Geometry`), `hess`'s (over `$atoms`), `xyz`'s (per frame),
`mo`'s (over `Atoms`) — the single seam ADR-016/Phase-3 promised would change; the accessors,
result structs, and stored JSON are byte-for-byte unchanged.

- **Identity ⇒ the pre-1d check.** For the identity map (every job in 1d) the lookup reduces to
  `artifact_z == reference.z`, so green data — and the dashboard — are identical.
- **The map is a REQUIRED argument, CROSS-CHECKED against the artifact — not trusted.** A permuted
  map (two non-equivalent atoms swapped) makes the map's lookup and the reference's independent
  element disagree → loud `OrderMismatch`; a wrong-count map → `LengthMismatch`. Both demonstrated
  to bite (`parse::map_order_controls`, `property::tests`); the decisive control is
  `check_order_ignoring_map`, a map-ignoring twin that goes green on the same permuted input,
  proving the map/artifact cross-check is what holds the permutation red.
- **Typed in-process / verified at the persistence boundary — stated verbatim, no over-reach.** The
  ADR-010 `emit_input`/`parse_output` pair is a *type-level* invariant only **within one process**
  (orcastudio-core on both sides — the compiler sees the `AtomId ↔ OrcaIndex` provenance). The map
  is minted at `create_job`, **serialized into SQLite**, and re-read at parse time — serialization
  **erases the type provenance**, so at this boundary the invariant honestly degrades to *a required
  argument cross-checked against the artifact* (a post-condition, rule #9), NOT a type guarantee.
  Writing "type-level invariant across persistence" would be exactly the over-reach ADR-010's
  empirical addendum warns against. The distinction is written verbatim on `check_map_order`.
- **Minted (unit 1e) vs derived (legacy) map.** `results::resolve_job_mapping` reads
  `jobs.index_map_json`:
  - **`{"minted":…}`** (minted at `create_job` from the text↔scene correspondence) + a readable scene
    → the stored map is used, and the AtomId→element anchor for `check_map_order` comes from the
    **scene** (`scene.atom_order()` read from `scene_json`, **independent of the stored map**). That
    independence is what makes a corrupted stored map bite: because the anchor is not derived from the
    map, a permuted stored map disagrees with the scene at the artifact and fails loudly, rather than
    cancelling itself out. (Negative control `minted_map_is_load_bearing…` in `results.rs`.)
  - **`{"skipped":…}` / NULL / minted-but-scene-gone** → the **derived identity map** from the input
    coordinate block, anchor `0..n` (the unit-1d path), still cross-checked against the artifact.
  An unreadable input coordinate block remains a **loud, named** parse failure (no `* xyz *` block).
  The reference's coords/`z` stay text-sourced; only the AtomId **anchor** switches to the scene for a
  minted job — and only the anchor needs to, because element and coord truth still come from the
  artifact/text, both independent of the stored map.

## Measured facts the code encodes (not comments — structure)
- **`entropyS` is not entropy.** Measured `entropyS == enthalpyH − freeEnergyG`, i.e. **T·S in
  Eh**. The field is named `t_times_s_eh` so it cannot be read as S in J/(mol·K).
- **Scan `$Geometry` blocks are optimization cycles, not scan points** (a 6-point scan has 26).
  `geometries()` documents this; per-point scan data is `.relaxscanact.dat`, a different reader.
- **`$SCF_Nuc_Gradient &grad` is bare positional** — its order is the `$Geometry` with the same
  `&GeometryIndex`, bound in the type (`Gradient.geometry_index` + `geometry_for`), not left as
  two loose fields.
- **Mayer's charge field is `&QA`**, not `&AtomicCharges` (Mulliken/Loewdin) — measured.
- **Absent blocks are normal, not errors** — SP has no thermochemistry/gradient; GOAT has only
  `$Geometry` + `$Single_Point_Data`. Missing → `Option::None`; a reader that crashes on GOAT is
  a bug.
- **Unknown blocks stay visible** — `unknown_block_names()` reports any block not in `KNOWN_BLOCKS`
  so an ORCA 6.2 addition is seen, not dropped (rule #10).

## Second reader — `.hess` (unit 3.6): the template held; one post-condition bent
`parse/hess.rs` copies the whole external contract — two layers, typestate
(`parse → verify(reference) → Verified`), unknown sections surfaced, post-conditions-as-errors,
units by type — so nothing new had to be invented. Two deliberate differences, both recorded:

- **Grammar differs, and that's fine.** `.property.txt` is uniform `$Block`/`&prop`; `.hess` is
  `$section` headers each with its **own** shape (a count then rows; a `3N 3N` dim then
  column-blocks; a bare scalar). The tokenizer is written to *this* grammar (raw lines per
  section) while the accessors/typestate above it are identical. A shared tokenizer would have
  been the wrong kind of reuse.
- **The geometry post-condition is distance-based, not coordinate-based.** Measured: `.hess
  $atoms` is the Freq geometry **rigidly reframed** — a **pure centre-of-mass translation, no
  rotation** (unit-3.12 Kabsch gate: `max|R−I| ≤ 3e-13` on all three jobs, incl. asymmetric
  dexketoprofen; the per-atom shift is identical for every atom — a translation's signature). A
  uniform ~1.10 Å shift on the saddle, 0 on symmetric ethane. A coordinate compare would
  false-alarm on that translation. Interatomic **distances** are translation/rotation invariant,
  so `.hess` compares those: a missed Bohr→Å still fails loudly (6.6 Å on the saddle), a reframe
  passes (4e-8 Å). The caller supplies the **optimized** geometry as the reference (the
  `.property.txt` final `$Geometry`), *not* `input.inp` (the start) — a Freq is computed at the
  minimum, so `$atoms` ≠ the input geometry. **No mode-rotation boundary exists** on the reader:
  the gate proved none is owed, so `$normal_modes` are added to the reference geometry as-is for
  animation (unit 3.12, `src/spectrum/mode.ts`).

Measured facts the `.hess` reader encodes in structure: `$vibrational_frequencies` keeps its
**sign** and `imaginary_count` is an **explicit field** (0 = minimum, 1 = TS, >1 = neither), not
a UI derivation; the 5–6 **exact-zero** trans/rot modes are matched by exact `== 0.0` (no
threshold), and the legal count is a **function of N** (`expected_zero_modes`): N = 1 → 3 (an
atom has only translations — measured on a real K⁺ Freq), N = 2 → 5 (always linear), N ≥ 3 → 5
(linear) or 6 (non-linear) — a distinction, not a failure; any other count, e.g. 3 for a polyatomic,
is `Malformed` and the error names N and the expected set; `is_linear` is true for 5 zeros **and for
a single atom** (3 zeros), matching ORCA's own `&isLinear true` in the K⁺ job's `.property.txt`
(N ≥ 2 unchanged); `$normal_modes` is
**Cartesian** (unit-3.6 gate — see `parse-sources.md`), consumed as-is with **no ÷√m**;
`$ir_spectrum` intensity is column 2 (km/mol); the `$atoms` **mass** column is kept on each
`HessAtom` (`mass_amu`, `NaN` when it does not parse — the row is not dropped): it equals the IUPAC
standard atomic weights (C 12.011, H 1.008, O 15.999; `probes/mode_amplitude.py`), and its one
consumer, the MCP `get_mode` mass-weighted cosine, needs ratios only. `HessFile::masses_for(elements)`
is a witness read on the unverified handle, from the size-capped file at call time, with its own
post-conditions: one mass per atom, each finite and > 0, the `$atoms` element sequence equal to the
stored, already-verified `frequencies.elements`. `$hessian` and `$dipole_derivatives` have
UNDETERMINED units and are **recognized but not read**, so no value is shown with a unit taken on
faith.

## Third & fourth readers — `_trj.xyz` and `orca_2json` (unit 3.7)
- **`_trj.xyz` / `.xyz`** (`parse/xyz.rs`) holds the template unchanged: multi-frame xmol grammar,
  typestate, Å via `from_angstrom` (the identity case — still guarded, and a `missed_conversion`
  test proves the wrong choice fails). The **comment line** was *measured*, not assumed:
  `Coordinates from ORCA-job input E <energy>`, identical on every frame of Opt / GOAT / scan and
  on `.xyz`, so the frame energy is parsed to `Option<f64>`. Post-conditions: natom constant across
  frames, element order per **frame** == reference, ≥ 1 frame, first-frame geometry. Frames are opt
  cycles, **never** "scan points" (26 for a 6-point scan). `.allxyz` / `.relaxscan*.dat` are
  Phase 4.5 and not fed here. Witness reads on the unverified handle: `first_frame`,
  `first_frame_energy`, `first_frame_comment`, `frames_witness` and `frame_comments` (every frame's
  raw comment in file order, for a reader with its own comment convention — the MCP
  `get_goat_ensemble` core reads GOAT's `<Eh> converged=<bool>` through it, so its member k is the
  frame k `job:<id>/goat:<k>` resolves). The tokenizer stops at the first line that is not a count
  line and keeps whatever frames it read; `first_unread_line()` gives the 1-based number of the first
  non-blank line after the last frame read (`None` when only blank lines follow), so a reader whose
  answer is the LAST frame can refuse a file it did not read to its end (the IRC endpoint reader does).
- **`orca_2json`** splits into two things kept apart:
  - **The spawn** (`crate::orca_json`, a top-level module, *not* under `parse/`) — process
    orchestration, so Rust owns it (ADR-009). The ORCA path comes from **settings** (rule #7, not
    hard-coded); `orca_2json` + libs sit beside it (`LD_LIBRARY_PATH`, `.gbw` extension — measured
    requirements). Generation is **lazy + cached** in the job dir (the only writable place, rule
    #3): regenerated only when the JSON is missing or older than the `.gbw`. A non-zero exit / no
    JSON (an xTB gbw) is `Ok(None)`, not a panic.
  - **The reader** (`parse/mo.rs`) — the pure template reader. **Rule #5 is the whole point here**
    (unit-3.7 gate): the JSON is ~52–62% `MOCoefficients` and extrapolates to *tens of MB*, so it
    is **streamed** with `serde_json::from_reader` into a struct that omits `MOCoefficients` —
    serde skips it as `IgnoredAny` (never allocated). Reading it whole into a `Value` would repeat
    the `.out` mistake. Coefficients are **never** stored in the DB (a test asserts they are not in
    the serialized results). Geometry check is distance-invariant (as `.hess`); the reference is
    the **final** geometry (orca_2json's coords are final, not the input).
  - **The geometry post-condition is a three-way ratio classifier** (`classify_geometry`, pure,
    unit-tested), NOT a single 1e-4 threshold. `orca_2json`'s coords come from the `.gbw`, and on a
    **plain `Opt` (no Freq)** the `.gbw` lags the property-final geometry by a small **same-unit**
    amount (measured **0.027 Å** on the MeNH₂+EtI jobs; Opt+Freq masks it — Freq re-solves the
    wavefunction at the exact final geometry). So: (1) Δ < 1e-4 → fast-path pass (Opt+Freq / scan,
    unchanged); (2) median distance ratio ≈ **1.889 or 0.529** → `GeometryUnitError` — a real missed
    Bohr↔Å conversion, loud; (3) Δ < 0.5 Å with ratio ≈ 1 → pass (benign staleness); (4) ratio ≈ 1
    but Δ over 0.5 Å → `GeometryMismatch` (a genuinely different structure, not a unit error). A
    unit error in **either** direction still fails loudly; only benign same-unit lag passes. And an
    MO-pipeline failure is **non-fatal** to the whole parse (`results.rs`: warn + `orbitals = None`)
    — "No MO data is a normal state" (unit 3.7). See `wiki/debugging/019-orca2json-plain-opt-gbw-staleness.md`.

This is the first reader whose input is *produced by spawning a binary* — the boundary is drawn so
the spawn (orchestration, Rust) and the parse (pure) never mix in one function.

## Fifth reader — `.relaxscanact/.relaxscanscf.dat` (Phase 4.5 B1): a runtime unit-confirmation
`parse/relaxscan.rs` reads the relaxed-scan **profile** — the two `.dat` files, **one row per scan
point** (N rows of `coordinate  energy`), NOT the per-cycle `.property.txt`/`_trj.xyz` (26 rows for a
6-point scan — measured 3.3; the property/xyz readers document this, and there is a test on each side).
It holds the template (two layers, `parse → verify → Verified`, post-conditions-as-errors), with two
reader-specific facts:
- **`act` and `scf` are different energies, kept both, labelled.** `act` = the final composite
  (actual) energy — r²SCAN-3c carries gCP+D4 terms; `scf` = the bare SCF energy. They genuinely
  differ (measured) and are **never conflated** to one "energy"; a cross-file post-condition asserts
  the two `.dat` share an identical coordinate column (same geometries).
- **The geometry cross-check is the runtime unit-confirmation (rule #11) — the load-bearing
  post-condition.** A bare 2-column `.dat` has **no unit literal**, so a Bohr coordinate would not
  crash, it would draw a plausible-but-wrong profile. So for a distance (`B`) scan `verify` recomputes
  the scanned distance from each point geometry (`input.NNN.xyz`, Å via the `xyz` reader's
  `pair_distance_angstrom` witness — no re-implemented xyz parsing) and asserts it equals column 1
  within 1e-3 Å. A Bohr coordinate fails ≈1.889×, loudly (a `GeometryMismatch`). This is where the
  coordinate stops being *measured-once* and becomes *confirmed-per-read*. Angle/dihedral (`A`/`D`)
  parse the same but their coordinate cross-check is deferred (the coordinate is degrees).

The scanned atom pair comes from a **minimal** parse of the input's `%geom Scan B a1 a2 = …` line
(`parse_scan_spec`, a regex requiring the `=` that distinguishes a scan line from a brace-wrapped
constraint — NOT the TS `scan.ts` parser), done in `results.rs` and passed in, so the reader never
reads `input.inp`. Absent `.relaxscanact.dat` → `Ok(None)` (an SP/Opt/GOAT job has no scan — the
absent-is-normal pattern). A `.dat` whose first row has 3+ columns (a 2D or larger grid) → `Ok(None)` too:
the 1D reader stands down rather than fail its monotone check (`modules/scan-surface-2d.md`). That column
count is read by one helper, `dat_first_row` (bounded: only up to the first non-empty row), which also
backs `dat_is_2d_surface` — exactly three finite numbers — the gate on MCP's 2D-node fallback (ADR-031 F2).
The stand-down reads `>= 3`, the gate `== 3`, so a 3D `.dat` is stood down from and refused as a node. Rides in `data_json` as `ParsedResults.scan` (no new narrow column, no
migration — like the trajectory, unit 3.7); `parser_version` 3 → 4. Three negative controls
(`relaxscan/tests.rs`) bite red-then-green on real ethane-C–C fixtures: bohr-coordinate,
act/scf-conflated, per-cycle-source (26 rows can't pass the 6-point-file cross-check).

## Sixth reader — `.NEB.log` / `.final.interp` / `_NEB-TS_converged.xyz` (Phase 4.5 E3a-1)
`parse/neb.rs` reads a **NEB-TS band** — three files measured on the real Menshutkin NEB probe
(`wiki/orca/neb.md`), on the same template (pure `parse_neb_log` / `parse_final_interp` grammar
layer → `NebBand::from_path` → `verify(reference, NImages+2) → Verified`). Reader-specific facts:
- **Two energy references, kept apart.** `.NEB.log` per-iteration energies are **ABSOLUTE Eh**
  (−472.768…); `.final.interp` smooth-MEP energies are **RELATIVE** (image 0 = 0). Conflating them
  would be a silent bug — the reader labels each (`iterations` vs `mep`) and never mixes them.
- **Bohr → Å at the boundary (rule #11).** Both the log's arc-length `distance` array and the
  interp's distance column are **Bohr** → `Angstrom::from_bohr`; energies are Eh (canonical).
- **The converged TS reuses the `xyz` reader** (`_NEB-TS_converged.xyz`, Å) — no re-implemented xyz
  parsing; its element order is checked against the reactant/final order.
- **Post-conditions (rule #9):** image count constant across iterations AND `== NImages + 2`
  (`NImages` parsed from the job's own input in `results.rs`, passed in — the reader never reads
  `input.inp`); arc-length distances monotonic non-decreasing per iteration; converged-TS order ==
  reactant order. A truncated/ragged log is a loud error, never a silent partial band.

Absent `.NEB.log` → `Ok(None)` (absent-is-normal). Rides in `data_json` as `ParsedResults.neb`. Eight
controls (`neb/tests.rs`) run against the **real probe artifacts** (fixtures `tests/fixtures/neb/`):
24 iterations × 10 images, climbing image `None`→`Some(5)`, the converged TS recovers N···C 2.353 /
C···I 2.594; bites: ragged log → `LengthMismatch`, wrong image count → `LengthMismatch`, swapped
reference order → `OrderMismatch`.

**The NEB parse ROUTE (E3a-1 completion, `debugging/020`).** A NEB-TS job is **multi-geometry** — its
`.property.txt` holds the BAND (measured 22 `$Geometry` blocks), its `.gbw`/`.xyz` the TS, and the
input `* xyz` is the REACTANT — so the single-geometry reference model (input ≈ property-final) does
NOT fit: `results.rs`'s `PropertyFile::verify(&input_ref)` fired a ~2.45 Å `GeometryMismatch` (reactant
≠ a band image; `r ≈ 1`, not a unit error) and aborted before this reader ran. So `parse_and_store`
detects a NEB job (`input_has_neb`, mirroring `input_is_goat`) and routes it to `parse_and_store_neb`
**before** the fatal `input_ref` verify — the third special-job-type branch beside scan
(`.relaxscanact.dat`) and GOAT. The NEB route parses the band, sets `final_geometry`/`final_energy` =
the **converged TS** (`ParsedResults::from_neb`, single-structure quantities absent like
`from_scan_profile`), and uses the reactant `* xyz` ONLY for the element-ORDER check (the mandatory NEB
precondition) — never the reactant geometry match. The order guard is kept, only the mismatched
geometry-match guard is dropped (rule #11: the guard moved to where its premise holds).

**Three barriers on the band, each named by its zero.** `Verified::final_barrier_eh` is ORCA's
`barrier` of the last iteration, measured from **image 0** (the reactant end).
`barrier_forward_from_min_eh` = E(i_max) − min E(images 0..=i_max) — from the lowest image at or
before the highest; `barrier_reverse_from_min_eh` = E(i_max) − min E(images i_max..=last) — from the
lowest image at or after it (the pure cores in `parse/neb.rs`; `i_max` = the first highest image).
Menshutkin fixture: forward 0.01555 Eh (= ORCA's, image 0 is the lowest before the TS), reverse
0.06765 Eh (from the product end). All three are stored in `ParsedResults.neb` (the two new ones
`#[serde(default)]`, `None` on pre-v7 rows) and served by MCP `get_results` (`wiki/orca/neb.md`).

**The SOLVATOR route.** A job whose input has a `%solvator` block (`input_has_solvator`: any case,
whole word after `%`, outside a `#` comment) returns `NoArtifact` before the readers run, like GOAT:
its `.property.txt` holds the solvated cluster (solute + solvent molecules), not the input `* xyz`, so
the single-structure post-condition would refuse it ("expected 27, got 75"). The job stays
`completed`, no results row, the cluster is stored nowhere (`wiki/orca/solvator.md`). The cluster is
read on demand for display by the SOLVATOR cluster reader below.

## SOLVATOR cluster reader — display only (`parse/solvator.rs`)
Reads a SOLVATOR job's solvated cluster for the job page. **Display only:** nothing is stored, the
cluster is not a result and not a source geometry for another job (that fork is ADR-029's). Two
sources in two unit systems, converted once at the boundary (rule #11):
- `input.solvator.xyz` — Å, read with the shared `XyzFile` tokenizer (`from_angstrom`); exactly one
  frame expected (a multi-frame file is refused — which frame is the cluster would be a guess); the
  comment line is not interpreted (its format is unmeasured). Preferred when present.
- the LAST `$Geometry` of `input.property.txt` — Bohr → Å by its unit literal, through
  `PropertyFile::last_geometry_witness()`: a witness read on the **unverified** handle (like
  `XyzFile::first_frame`), because `verify()`'s single-structure post-condition fails by design on a
  cluster. The only source in the existing SOLVATOR job dirs.

Whether the two agree is UNDETERMINED (no job dir has both — `orca/solvator.md`); the source used is
returned. `find_cluster_file(dir)` picks the file (exactly `input.solvator.xyz`, never
`input.solvator.solventbuild.xyz`); `read_cluster` reads it; the pure `verify_cluster` owns the
post-condition against the input `* xyz` (N atoms, built by `results::input_reference`):
1. at least N rows, every row a known element (`LengthMismatch` / `Malformed`);
2. rows `0..N` are the input elements in order — else the named `ParseError::SolutePrefixMismatch`;
3. the solute's interatomic distances vs the input go through the `mo` reader's
   `classify_geometry` (now `pub(super)`, reused, not copied). The ~1.889× / 0.529× signature is a
   loud `GeometryUnitError`; `Pass` passes; `Mismatch` passes only when the median distance ratio
   (`mo::median_distance_ratio`, extracted from the classifier without changing it) is in the
   classifier's same-unit band, |median − 1| ≤ 0.08, or when no pair qualifies — a MOVED solute
   (`FIXSOLUTE FALSE`: 979d5669, median 0.998, up to 1.13 Å per atom), reported as
   `solute_max_delta_angstrom`, never rejected. Any other uniform scale (a double conversion ×3.57,
   ×10) is the named `SoluteScaleMismatch`;
4. every solvent row's nearest neighbour (over the whole cluster) at a distance / (sum of the two
   Cordero covalent radii, `elements::covalent_radius_angstrom` — a main-group table equal to
   `src/scene/covalent-radii.ts`, pinned by a parity test that reads the TS file; bond perception for
   the MCP `compare_geometry` uses a separate full-table `elements::perception_radius_angstrom`, so
   this check's table and band are untouched) within [0.6, 1.3],
   else the named `SolventBondLengths`. Rows whose element, or whose neighbour's, is not in the table
   are skipped. Measured over the 12 local jobs: 0.857–1.036 correct, 1.620–1.958 with the conversion
   skipped, 0.454–0.548 for a spurious ×0.529. This is the unit guard for a solute too small for
   check 3 (a one-atom solute, a solvated ion, has no pair).

The solvent is not split into molecules — only the counts `solute_atoms` / `solvent_atoms` are
returned.

`results::read_solvator_cluster(input_content, job_dir)` gates on the INPUT (`input_has_solvator`;
a SOLVATOR job has no results row): `Ok(None)` for a non-SOLVATOR input, no dir, or a dir with neither
file; an input without a readable `* xyz` block is a named `MissingField` error. The Tauri command
`read_solvator_cluster(id)` (`commands/jobs.rs`) releases the DB lock before the file read, like
`read_job_ensemble`; TS type `SolvatorCluster` (`src/types.ts`); shown by `SolvatorClusterPanel`
(`results-ui.md`).

Tests (`parse/solvator/tests.rs`, incl. the radius parity `rust_radii_equal_the_frontend_table`, +
three in `results.rs`): the
real b7bf6c4d property file → 75 atoms, 27 + 48, solute Δ 1.8 × 10⁻⁸ Å, the solvent four C₃H₇NO; a
SYNTHETIC `input.solvator.xyz` (`tests/fixtures/solvator_synthetic_xyz/`, the same rows ×
0.529177210903 — not ORCA output) → the same cluster from `solvator_xyz`, preferred when both exist;
the same rows with the conversion skipped → `GeometryUnitError` (ratio 1.8897); a uniform ×3.57 / ×10
cluster → `SoluteScaleMismatch`, and the same for a solvent-free ×3.57 cluster, where the scale
guard is the only guard; a one-atom solute (K⁺ + the four DMF) passes with the solvent in Å
and is refused (`SolventBondLengths`) with it in Bohr or ×0.529; swapped solute labels →
`SolutePrefixMismatch`; too few rows, an unknown element, a multi-frame xyz refused; a solute moved
non-uniformly (three atoms by ~1 Å) passes with its Δ; non-SOLVATOR / no dir / neither file → `None`;
the `%solvator` gate against the shared parity table. An `#[ignore]` sweep reads every local SOLVATOR
job dir (read-only; it fails if it finds none); all 12 pass.

## IRC endpoint reader — `parse/irc.rs` (ADR-029 Part I §2, E5; the end's detail §2a, E11)
The geometry behind the `job:<id>/irc:F|B` sources (`mcp-server.md`). Measured in `orca/irc.md`.
- **The verdict** (`IrcBannerScan`, fed by the streamed pass above; it reads no file). A heading is a
  line that is exactly `*`, `FORWARD IRC` or `BACKWARD IRC` between blanks, `*` — so `Storing full IRC
  trajectory` and `IRC PATH SUMMARY` are not headings. A heading opens its direction as `Unknown`; the
  next banner closes it: `THE IRC HAS CONVERGED` → `Converged`,
  `MAXIMUM NUMBER OF ITERATIONS REACHED - STOPPING IRC RUN` → `MaxIterations`. A banner with no open
  heading is not assigned; a direction whose heading never appears is `Absent`; a heading seen twice is
  judged by its last occurrence. ORCA exits 0 under both banners, so rule #6 cannot tell them apart.
- **The endpoint** (`read_endpoint(dir, direction, ts_elements, ts_xyz)`, pure core `endpoint_of`):
  the **last frame** of `input_IRC_F_trj.xyz` / `input_IRC_B_trj.xyz`, through the shared `XyzFile`
  tokenizer (64 MB cap), Å by the xyz format. The `_IRC_*.property.txt` files are not read: the DFT
  runs do not write them. A missing file is `IrcEndError::Absent`.
- **Post-conditions against the TS** (the IRC job's `final_geometry`, passed in), in order:
  - **the whole file is read** (`Unread { line }`): only blank lines may follow the last frame the
    tokenizer read. Without it a blank line between two frames ends the tokenizer there and an earlier
    frame would be served as the end (one blank line after frame 0 of the HCOH F trajectory did that);
  - **every coordinate is finite**, in every frame and in the TS (`NonFinite { frame, atom }`, `frame`
    `None` for the TS), checked before the ratio: a `NaN` in the last frame would be served, and one in
    the first frame would reach `mo::median`'s sort, which panics on it;
  - every frame has the TS's atom count and element order (`AtomCount` / `Element`); the **first** frame's median
  interatomic-distance ratio to the TS (pairs whose TS distance is > 0.9 Å, through the `mo` reader's
  own `median_distance_ratio`) lies in **[0.92, 1.08]** (`within_same_unit_band`), else
  `IrcEndError::UnitCheck { ratio }`, whose message names ≈1.889 / ≈0.529 as the Bohr↔Å signature. No
  Δ threshold: the first DFT step lies 0.29–0.45 Å from the TS. The last frame cannot be the witness
  (the HCOH B end sits at 1.50 of the TS); first and last share one file and one unit;
  - **the end is not the TS** (ADR-029 E10, `EndIsTs { max_delta }`): a last frame whose interatomic
    distances are all within `END_IS_TS_ANG` = 1e-3 Å of the TS's (max |Δd| over every pair) is
    refused. ORCA's `_trj` does not hold the TS, so this closes a "TS served as an endpoint" path only;
    the six real ends lie 0.455–1.33 Å (max |Δd|) from their TS.

- **The end's detail** (`parse/irc/path_summary.rs`, ADR-029 §2a, decision E11; measured in
  `orca/irc.md` § The IRC PATH SUMMARY block). `IrcSummary` keeps `forward` / `backward` and carries
  `forward_detail` / `backward_detail: Option<IrcEndDetail>` (`#[serde(default)]`, so a v8 row reads with
  both `None`; no `Eq`, the detail holds `f64`). `IrcEndDetail { frames: u32, end_minus_ts_eh: f64,
  max_grad_eh_per_bohr: f64, rms_grad_eh_per_bohr: f64 }`: `frames` = the rows on the end's side of the
  TS row, `end_minus_ts_eh` = E(end) − E(TS) from the `E(Eh)` column (negative: below the TS), the
  gradients = the end row's last two numbers. The TS row's own gradient is never read (the forward-only
  run prints `0.000000` there).
  - **The scan** (`PathSummaryScan`, fed every line by `output_scan_from_reader`) keeps fixed-size state:
    the block count, the `Eh/Bohr` and column-header flags, the first row, the TS row with the tag count,
    the running last row, the row counter and the first `Step` gap. A row is whitespace tokens (an
    unsigned step, four finite numbers, optionally exactly `<=` `TS`): the columns shift when |dE| ≥ 10.
    The block ends at the first line that is not a row; an output that ends while still inside the rows
    is a cut block (`BlockCheck::Unterminated`). `finish` gives `Result<PathBlock, BlockCheck>`, stored
    as `OutputScan::irc_path` (`OutputScan` does not derive `Eq`).
  - **Block-level checks** (`BlockCheck`, in this order; a failure leaves both details `None` and one
    `parse_warnings` entry prefixed `BLOCK_WARNING_PREFIX`): exactly one block; the block terminated —
    the output does not end inside its rows (`Unterminated`: an output cut mid-row can end on a row that
    still parses, `0.000498` read as `0.0004`, and every other check would pass); the literal
    `All gradients are in Eh/Bohr.`; a `Step` header carrying `E(Eh)` and `dE(kcal/mol)` (rule #11: the
    units are the file's); exactly one ` <= TS` row; `Step` 1..N with no gap.
  - **Per-end checks** (`EndCheck`, in this order; a failure leaves that end's detail `None` with an
    entry prefixed `end_warning_prefix(d)`, the verdict kept): the direction ran (not `Absent`; this
    one failure writes **no** warning, ADR-029 E12 — the verdict already says "not run", so a
    forward-only run carries no IRC-detail warning); the TS index `t` is pinned to both trajectories, `t == |B trj|`
    and `N − 1 − t == |F trj|` (a missing file is 0; both hold for either end); the end row is row 0 for B
    only when `t > 0`, row `N − 1` for F only when `N − 1 > t` (`end_row`); the end row's `E(Eh)` equals
    the end's **own** trajectory's last-frame energy after rounding both to 6 decimals; the TS row's dE is
    exactly 0; |dE − (E_end − E_TS) × `ORCA_IRC_DE_FACTOR`| < `DE_CROSS_CHECK_KCAL_MOL` = 1e-3 kcal/mol.
    `ORCA_IRC_DE_FACTOR` = 627.508 is ORCA's print factor, used only by this check; the app's
    `HARTREE_TO_KCAL_MOL` would miss the printed dE by more than 1e-3 above |ΔE| ≈ 0.6 Eh.
  - **The trajectories** (`read_trj` → `TrjRead::{Missing, Frames { count, last_energy_eh }, Unreadable}`)
    are read whole by the shared `XyzFile` under its 64 MB cap (`frame_count`, `last_frame_energy`), only
    for an IRC job whose block passed. A read error, or a file not read to its end (its count would be
    short), is `Unreadable`: both details `None` with a warning naming the file (the pin needs both
    counts), and the parse still succeeds — the Mayer precedent.
  - `parse_and_store` runs `end_details(verdicts, block, b_trj, f_trj)` for an IRC job and appends its
    warnings after the orbital ones.

Tests (`parse/irc/tests.rs`, fixtures `tests/fixtures/irc/`): the five real outputs give their
measured verdicts, and the edges (`Unknown`, `Absent`/`Absent`, a stray banner, a repeated heading)
are honest; the endpoint is the last frame and equals `_IRC_F.xyz` / `_IRC_B.xyz` to ≤ 5e-7 Å; every
real first frame passes (0.9965–1.0053 xTB, 0.9986–1.0022 DFT); the real files scaled ×1.889 and ×0.529
are refused with the ratio; the permuted probe against the other atom order and a short TS are
refused; a missing `_B_trj` is `Absent`; a trajectory cut by a blank line after frame 0, or with a text
line after its last frame, is `Unread` (trailing blank lines pass); `NaN` / `inf` in the first, a middle
or the last frame, and `NaN` in the TS, are `NonFinite`; a one-frame trajectory equal to the TS, and one
5e-4 Å off, are `EndIsTs` (5e-3 Å off passes). Controls: `ctl:heading`, `ctl:last`, `ctl:first`,
`ctl:whole_file`, `ctl:finite`, `ctl:end_is_ts` (named in the tests).

Tests of the end's detail (`parse/irc/path_summary/tests.rs`; the fixture `output.out` excerpts run
through the block): every real end equals its PATH SUMMARY row (`71eb295a` B 20 frames / −1.7033
kcal/mol / 0.003272, F 19 / −8.6143; `a7ae475b` F 6 / −1.377478 / 0.001560 / 0.000473 and B `None`;
`p1c`, `p1e`); the end row comes from the TS row (`ctl:end_row`); the TS row's gradient is not read
(`ctl:ts_grad`); a moved or lost TS row fails the pin (`ctl:ts_pin`), and so do a lost F-side row and
an F trajectory one frame longer than the rows after the TS, which only `N − 1 − t == |F trj|` sees
(`ctl:ts_pin_f`); a block cut mid-row at EOF is refused (`ctl:block_unterminated`); swapped trajectory energies fail
(`ctl:own_trj`); rounding to 6 decimals; a dE off by 2e-3 fails and a 1 Eh end passes at 627.508
(`ctl:de_factor`); a nonzero TS dE; each block-level failure names its check (`ctl:block_header`); a forward-only run gives no IRC-detail warning (`ctl:absent_warn`, E12);
row tokens and the block's end; an unreadable trajectory; a literal v8 row reads (`ctl:v8_shape`). In
`mcp/irc_source_tests.rs`, `a_v9_parse_stores_each_irc_end_detail` runs the real `parse_and_store`.

## Seventh reader — `output.out` Mayer bond orders (Mayer-in-results)
`parse/mayer.rs` is the first reader whose source is the **unbounded `output.out` log**, not a
bounded structured artifact — so it **streams** (domain rule #5): read line-by-line, only ONE
candidate block ever buffered. ORCA prints, near the end of an SCF, a block:
```text
  Mayer bond orders larger than 0.100000
B(  0-C ,  1-N ) :   0.8996 B(  0-C ,  2-H ) :   0.9674 B(  1-N ,  8-C ) :   0.1030 ...
```
`B( i-El , j-El ) : order`, several per line, indices **0-based** (the `final_geometry` order). This
is the **computed, authoritative** bond order — contrast the viewer's *geometric* estimate from bond
length. Reader-specific facts:
- **The LAST block wins** — for an Opt/OptTS that is the final (converged) structure. A run with no
  such block (xTB, an SP that didn't print it) → `Ok(None)` (**absent-is-normal**, like every optional
  reader; a file that won't open is also `Ok(None)`, not a failure).
- **Post-condition (rule #9):** every pair is bounds-checked against the atom count (`natoms` from
  `final_geometry.elements.len()`, passed in — the reader has no geometry of its own); an index ≥
  `natoms` or a non-positive order is a **loud** `Malformed`, never a silently-kept bad pair.
- **Two layers, like the others:** pure `parse_mayer_lines(&[&str], natoms)` (regex over the entries)
  under a streaming `read_mayer(path, natoms)`. Rides in `data_json` as
  `ParsedResults.mayer_bond_orders` (`#[serde(default)]` so pre-existing rows read back `None`);
  `PARSER_VERSION` 4 → 5.

Six controls (`mayer/tests.rs`) run against a **real Menshutkin SN2 excerpt** (`tests/fixtures/
mayer_menshutkin.out`, two blocks): the LAST block wins (C–N 0.9056 not the first block's 0.8996), the
partial TS bonds parse (forming N···C 0.187, breaking C–I 0.568), several-entries-per-line (C=O 2.017);
bites: an out-of-range index → `Malformed`, and the SAME real table green at `natoms=15` / **red** at
`natoms=10` (the bounds check bites). Absent (xTB) → `None`. Consumed by the results viewer as the
**authoritative** label (`wiki/modules/visualization.md`); the geometric estimate (all frames) is the
honest fallback.

## Files
- `parse/mod.rs` — module overview + shared `ParseError` + shared `ReferenceGeometry`.
- `parse/units.rs` — `Angstrom` (canonical length; the type guard).
- `parse/elements.rs` — symbol ↔ Z, fragment-suffix stripping (`C(1)` → `C`).
- `parse/property.rs` — `.property.txt` (energies, geometry, charges, dipole, gradient, thermo).
- `parse/hess.rs` — `.hess` (frequencies, IR, normal modes; distance-based geometry check).
- `parse/xyz.rs` — `_trj.xyz` / `.xyz` (trajectory frames + comment energy).
- `parse/mo.rs` — `orca_2json` JSON (MO energies/occupancies; streamed, coefficients skipped).
- `parse/relaxscan.rs` — `.relaxscanact/.relaxscanscf.dat` (relaxed-scan profile; act+scf both, the
  per-point geometry cross-check confirming Å; Phase 4.5 B1).
- `parse/neb.rs` — `.NEB.log` / `.final.interp` / `_NEB-TS_converged.xyz` (NEB-TS band + smooth MEP +
  converged TS; absolute vs relative energies kept apart; Phase 4.5 E3a-1).
- `parse/solvator.rs` — a SOLVATOR job's solvated cluster for display (`input.solvator.xyz` Å, else
  the last property `$Geometry` Bohr → Å; solute-prefix element, Bohr↔Å ratio / scale and solvent
  covalent-ratio post-conditions).
- `parse/irc.rs` — IRC: the per-direction verdict scan (fed by the streamed `output.out` pass) and the
  endpoint reader (last frame of `_IRC_F|B_trj.xyz`; the whole file read, finite coordinates, atom
  order, the first-frame ratio witness and the end-is-not-the-TS check against the TS);
  `parse/irc/path_summary.rs` — each end's detail from the `IRC PATH SUMMARY` block (same pass),
  checked against both trajectories.
- `parse/mayer.rs` — `output.out` Mayer bond orders (the computed, authoritative order of the final
  structure; **streamed**, last block wins, bounds-checked; absent-is-normal).
- `orca_json.rs` (top level) — the `orca_2json` **spawn** (ADR-009), lazy-cached in the job dir.
- `parse/*/tests.rs` — against real SP / Opt+Freq / GOAT / scan / saddle fixtures in
  `src-tauri/tests/fixtures/` (incl. a 198 KB gbw-json with coefficients, to exercise the skip).

## Rule #5
`.property.txt` is tens–hundreds of KB (measured max ≈ 344 KB), so it is read whole — unlike
`output.out`. `from_path` still caps the size (16 MB) and refuses a pathological file.

## See also
- [ADR-012](../architecture/adr-012-output-parsing-ownership.md) + its unit-3.3 amendment.
- [`orca/parse-sources.md`](../orca/parse-sources.md) — the measured evidence and the units table.
- [`modules/parser.md`](parser.md) — the streaming tier (Tier 1) this sits beside.
