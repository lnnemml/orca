# OrcaStudio — Roadmap

Status markers: `[ ]` not started · `[~]` in progress · `[x]` done.
Keep this file current (see CLAUDE.md → session workflow).

**Guiding principle:** every phase ends with something the author actually uses for real
calculations. No phase is "infrastructure only".

---

## Phase 0 — Foundation (≈ 2–3 days)

**Goal:** working environment + repo skeleton + wiki discipline from day one.

- [x] Install ORCA 6.x (FAccTs academic registration), matching OpenMPI version — ORCA 6.1.0 at `/opt/orca`, system OpenMPI 4.1.6
- [x] Verify from terminal: water single-point + geometry opt with `%pal nprocs 4`, full-path invocation — `water_optfreq` (r²SCAN-3c Opt+Freq) converged, minimum confirmed, `ORCA TERMINATED NORMALLY`
- [x] Record the verified install path, versions, and any install pain in `wiki/orca/orca-basics.md`
- [x] Scaffold Tauri 2 + React + TS (Vite), runs with `npm run tauri dev` — window verified (React 19 per current template)
- [x] Scaffold Python sidecar (FastAPI, `/health` endpoint), spawned by Tauri on startup, killed on exit — dynamic port, venv python, `sidecar.log`
- [x] SQLite opened/migrated by Rust core (single `orcastudio.db` in user data dir) — migration v1 `settings` table, seeded `orca_path`
- [x] Git repo initialized; first `log.md` entry written

**Done when:** `npm run tauri dev` opens a window that shows sidecar status = healthy and
ORCA path = configured; a water optimization ran successfully from the terminal.

---

## Phase 1 — MVP: run a calculation from the GUI (≈ 1–2 weeks)

**Goal:** the terminal is no longer needed for a basic ORCA run. This is the moment the
project mission becomes real.

- [x] Job model + state machine in SQLite: `draft → running → completed | failed`
      (the `parsed` state is deferred until result extraction lands — Phase 1 later step)
- [x] Monaco editor for `.inp` with ORCA syntax highlighting (custom Monarch grammar, basic)
- [x] Template library (hardcoded to start): SP, Opt, Freq, Opt+Freq on r²SCAN-3c / B3LYP D4 def2-SVP
- [x] `LocalBackend`: isolated job dir, full-path spawn, stdout → `output.out`, `.exit_code` marker
- [x] Live log view: Rust tails `output.out`, streams lines to frontend via Tauri events
- [x] Completion detection (marker + `ORCA TERMINATED NORMALLY`), status surfaced in UI
- [x] Minimal result extraction: final SCF energy, wall time (regex in Rust is fine for now)
- [x] Job list screen: history of all runs with status, energy, open-folder button

**Done when:** author creates a job from a template, edits it, hits Run, watches the log live,
and sees the final energy in the job list — without touching a terminal.

---

## Phase 2 — Molecules & input UX (≈ 2–3 weeks) — ✅ COMPLETE

**Goal:** working with structures and building inputs becomes visual.

> **Note on labels:** the "Phase 2.6" / "Phase 2.7" tags inside the completed items below are
> *historical* — they mark the order work landed within Phase 2, not future phases. (The former
> `## Phase 2.6 — Geometry-editor backlog` **section** was renamed and moved to
> `## Phase 4.2 — Geometry editor completion`, after Phase 4.)

- [x] 3Dmol.js viewer component: load xyz, ball-and-stick — **done** (Phase 2.1: `MoleculeViewer`
      + live xyz preview on New Job, WebKitGTK WebGL fix). Licorice toggle + atom picking → Phase 3.
- [x] Import: xyz file, SMILES → 3D via sidecar (RDKit ETKDG + MMFF cleanup) — **done**
      (Phase 2.2: `.xyz` file import + `/smiles-to-3d` endpoint, both inject coords into the
      editor). MMFF conformer only; conformer choice / protonation states later.
- [x] Molecule library in SQLite (name, formula, xyz, tags) — **done** (Phase 2.3: `molecules`
      table + CRUD commands, Molecules screen with add/list/detail/use/delete, "Save to Library"
      + "Use" ↔ New Job integration). NOT yet linked to jobs (`molecule_id` FK deferred to
      Phase 4.5, reaction modeling).
- [x] Input builder form: method/functional, basis, RI approximations, dispersion,
      solvation (CPCM/SMD + solvent), job type, charge/multiplicity, `%pal`/`%maxcore`
      → generates `.inp`, still hand-editable in Monaco (form ↔ text one-way is fine) — **done**
      (Phase 2.4: `src/input-builder/`, composite vs functional modes, auto RI aux basis, live
      `!`-line preview). Double-hybrids (AuxC) deferred; form→text one-way as planned.
- [x] Live convergence dashboard for Opt jobs: energy per cycle, gradient norm vs criteria
      (parse incrementally from the streamed log) — **done** (Phase 2 step 5). Incremental
      Rust parser (`src-tauri/src/convergence.rs`) feeds off the same stdout stream as the
      log, emits batched `job:convergence` events; `read_job_convergence` backfills on open.
      Frontend `src/convergence/` dashboard: progress indicator (N/M criteria met), energy-
      per-cycle chart (ΔE in kcal/mol tooltip), criteria-vs-tolerance chart (log Y). recharts;
      explicit chart width (WebKitGTK ResponsiveContainer 0×0 mitigation). Not in SQLite —
      parsed on demand.
- [x] Sidecar endpoint: xyz ↔ common format conversions (**ASE**, not Open Babel) — **done**
      (Phase 2.6: `POST /convert` + `GET /formats` in `sidecar/app/convert.py`). ASE chosen over
      Open Babel: already a sidecar dep (ADR-007 geometry kernel), pure-Python wheel (no system
      binary), covers xyz/pdb/cif/mol/sdf/gen/turbomole/vasp/... Whitelisted read/write formats
      (security: ASE's full registry includes code-executing calc-package readers). Frontend:
      the New Job + Molecules "Import file" button now accepts `.pdb/.cif/.mol/.sdf/.gen` too —
      `.xyz` parsed locally, the rest converted to xyz via the sidecar (shared
      `src/viewer/import-file.ts`). Open Babel remains the fallback only for formats ASE lacks
      (e.g. mol2) — but **per ADR-009** that means the Open Babel *library* (`pybel`) inside the
      sidecar; shelling out to the `obabel` *binary* would belong in Rust, not the sidecar.
      Export to other formats from the UI is Phase 3.
- [x] Sequential job queue: `queued` status, worker loop picks next job when current
      completes (concurrency 1) — **done**. `submit` enqueues instead of erroring on a busy
      slot; the queue lives in SQLite (`status='queued'`, oldest first), pulled by
      `try_start_next` after each finish. Pause/resume (queue-only). Plus, beyond scope:
      **CPU core pinning presets** (taskset + `%pal` alignment, domain rule #8),
      **job cancellation** (killpg the ORCA process group **+ sweep escaped MPI ranks by cwd**),
      and **startup reconciliation** of jobs left `running` by a crash. See
      `wiki/modules/execution-backends.md`.
- [x] Output search (addition beyond the original plan) — **done** (Phase 2.7:
      `src-tauri/src/output_search.rs`, `commands::jobs::read_job_output_for_viewer`,
      `src/screens/OutputSearchPanel.tsx` + `OutputViewer.tsx`). Streaming line-by-line search over
      `output.out` (never loads it whole, domain rule #5), a 500-match cap that still reports the
      true total, hit column ranges, and **chemistry-aware presets** (Warnings / Errors /
      SCF-not-converged / Imaginary modes / Final energies / Geometry convergence / Timings / Basis)
      verified against real ORCA 6.1 output. **In-file navigation:** search reveals hits in a
      read-only **Monaco viewer** (Browse mode, loaded lazily, absolute line numbers, decorations)
      with prev/next + `i / N` counter and F3/Enter keybindings; the live streaming console stays on
      `<pre>`. (Supersedes the initial atomised-excerpt list — jump-to-line is now done, not
      deferred.)

**Done when:** author pastes a SMILES, gets a 3D structure, configures an optimization in the
form, runs it, and watches the energy curve descend in real time.

---

## Phase 2.5 — Geometry editor (≈ 3–4 weeks)

**Goal:** precise geometric control over molecular structures — the foundation for
reaction mechanism research. See ADR-007.

**2.5.0 — Scene / fragment foundation** (≈ 4 sessions, prerequisite for
everything below — see ADR-008)

- [x] a. Scene/SceneFragment model: types + pure functions (merge, index
      mapping, immutable updates, serialization, float-tolerant comparison)
- [x] b. Scene ↔ input builder: total charge from fragments, coordinate
      injection, electron-parity validation
- [x] c. MoleculeViewer: multi-fragment rendering (one model, index-range
      styling, per-fragment colours)
- d. Store + Add Fragment UI + persistence — split into three (scope; see ADR-008
      note in the log):
  - [x] d-1. Zustand scene store + Scene↔Monaco two-way sync + New Job on the
        store; parser consolidation closed
  - d-2. Add Fragment: pure foundation, then UI
    - [x] a. Curated reagent library + bounding-box placement (pure, no UI)
    - [x] b. Add-Fragment panel + fragment sidebar (shared palette)
  - [x] d-3. `jobs.scene_json` persistence (schema v4) + "New iteration" action
        that restores it (`restoreScene`: snapshot annotates, input decides)

**✅ 2.5.0 — Scene / fragment foundation is COMPLETE.** Multi-fragment scenes can be
built, viewed, persisted, and iterated on. Next in Phase 2.5 is **2.5.1** (conformer
search / GOAT), then the geometry editor (**2.5.2**), which builds on `locateAtom` /
`fragmentAtomIndices`.

Deferred (needs Phase 3 output parsing): **"continue from the result"** — iterate
from the *optimised* geometry instead of the starting one. The fragment snapshot
already supports it (atom count/order invariant after Opt), see the ADR-008
amendment.

**2.5.1 — Conformer search (GOAT)** (ADR-007's mandatory first step, pulled up from
Phase 4.5 — SMILES fragments arrive as an arbitrary ETKDG conformer, so every scene
may stand on the wrong one)

- [x] a. GOAT primitive, pure (`src/scene/ensemble.ts`): `parseEnsemble` (against a
      real ORCA 6.1.0 run — see `wiki/orca/goat.md`), `conformerMatchesFragment`,
      `goatInputForFragment`. **Verified: GOAT preserves atom count + order**, so a
      conformer drops back into a fragment via `replaceFragmentAtoms` with no mapping.
- [x] b. Run GOAT from the app on a fragment → parse the ensemble → let the user pick
      a conformer → substitute it back into the scene. "Find conformers" per fragment,
      an ensemble panel (ΔE kcal/mol) on Job detail, "Use this conformer" (replace in
      place / new scene / refuse). Verified end-to-end on a real butane run.

**✅ 2.5.1 — Conformer search (GOAT) is COMPLETE.** Boltzmann weighting + DFT
re-optimisation of the lowest 3–4 stay in Phase 4.5 (the scientific pipeline);
2.5.1 delivered the primitive + the run/pick UI. **Next: 2.5.2 — geometry editor**
(the d/θ/φ sequential-apply acceptance test is already recorded — see the log).

**2.5.2 — Geometry editor** (builds on the foundation)

- [x] Atom picking in 3Dmol.js: click → highlight, show atom info (element, index, coordinates)
      — uses `locateAtom(globalIndex)` to report "atom N of <fragment>" **(2.5.2a — pick path
      WebKitGTK-verified; `selection.ts` + atom panel; also the GOAT convergence-label fix)**
- [x] Measurement mode: pick 2/3/4 atoms → display distance / angle / dihedral angle
      — fragment boundaries make inter- vs intra-fragment distances distinguishable
      **(2.5.2b — `measure.ts`, ASE conventions pinned to source; readout + viewer
      labels; also the `selectionSurvives` review fix)**
- [x] Geometry kernel in sidecar (ASE-based): `atoms.set_distance()`, `set_angle()`,
      `set_dihedral()` with mask arrays — recalculate Cartesian coordinates; move
      single atom or rigid fragment. No custom trigonometry.
      — `fragmentAtomIndices()` **is** the mask argument
      **(2.5.2c — `POST /geometry/set-internal`; ASE 3.29 `indices=`; reference-atom rule +
      in-endpoint post-conditions; sequential d/θ/φ acceptance test passes)**
- [x] Edit mode in viewer: pick atoms → enter target value → preview → apply →
      coordinates update in editor
      — pick substrate + reagent atom ⇒ mask = reagent fragment, so the reagent moves
      **(2.5.2d — `edit-plan.ts` + `EditPanel`; visible mask glow; preview view-only;
      Apply → replaceFragmentAtoms; one-step Undo. INTER-fragment only.)**
- [x] **2.5.3** — bond-graph mask split (intra-fragment edits, ring detection):
      rotate a torsion of one molecule's own substrate by splitting the bond graph
      at the picked bond and detecting rings (so a ring bond is refused, not mis-split)
      — the mask becomes a graph-derived subset of ONE fragment, not the whole fragment
      - [x] **2.5.3a** — sidecar `POST /geometry/rotatable-mask`: perception (explicit
        multiplier 1.2, valence-tested), graph split, ring/unbonded/off-cut refusals,
        which-bond-to-cut rule; acceptance = rigid intra-dihedral through set-internal
      - [x] **2.5.3b** — planEdit → `needs-split`; the UI resolves the mask (race-guarded)
        and drives glow + set-internal from it; `within` restricts perception to one
        fragment (metal–ligand trap); smaller fragment moves by default
- [x] Fragment library: common reagents (BH₄⁻, H₂O, common ligands), place at position
      with specified distance/angle
      — placement = set_distance/angle/dihedral with the mask on the newly added fragment
      — **Done (Phase 4.2 tail-1):** the reagent library (`src/scene/fragment-library.ts`) +
        bounding-box `placeFragment` add a fragment, and the **guided placement panel** then drives
        it to a target d/θ/φ in ONE flow (`src/scene/guided-placement.ts` + `GuidedPlacementPanel`),
        reusing the `set-internal` edit path — the add-at-geometry action that was missing.
- [x] Constraint manager: list of active constraints, delete, export to
      ORCA `%geom Constraints ... end` block in the input
      — constraints reference cross-fragment atom pairs
      - [x] **2.5.4a** — pure `constraints.ts` (generate/parse/inject); **index base
            0-based settled by a real ORCA 6.1.0 run** (`wiki/orca/constraints.md`);
            input text is the source of truth. Also closed a 2.5.3b hole: the
            reference-atom rule re-runs on the resolved split mask.
      - [x] **2.5.4b** — the panel as a view over the input text (`ConstraintPanel`),
            "Constrain selection" in the Atom section, and two guards: range-check
            blocks Run (ORCA segfaults on a bad index), composition-change warning
            (no auto-remap). "Toggle on/off" not built — delete + re-add covers it.
- [x] **2.5.5** xTB pre-optimization — **in RUST, not the sidecar** (logged decision:
      Rust owns process spawn + isolation + settings). `xtb_optimize` command: merged xyz
      in, optimised xyz out; fragment boundaries preserved (order + count invariant via
      `replaceAllAtoms`); isolated dir + killpg/sweep (`debugging/004`); post-conditions in
      the command. **xtb `$constrain` is 1-based — settled by a real xtb 6.6.1 run** (≠ ORCA's
      0-based; `wiki/orca/xtb.md`). xtb path + Check button in Settings. Also fixed a 2.5.4b
      data-loss bug: the constraint panel now rewrites only a fully-recognised block.

**Phase 2.5 — COMPLETE.** The scene/fragment model (2.5.0), conformer search (2.5.1), the
geometry editor with d/θ/φ set from the viewer and bond-graph torsion splits (2.5.2–2.5.3),
the constraint manager over the input text with range + composition guards (2.5.4), and xTB
pre-optimization (2.5.5) together make OrcaStudio a reaction-geometry workstation: build a
substrate + reagent, place the reagent with geometric control, constrain the approach
coordinate, and get a physically reasonable GFN2 starting geometry — all inside the app, all
restorable on a job clone. **Done-when met:** the author can build a TS guess (BH₄⁻ at a
Bürgi-Dunitz approach to a carbonyl), constrain the distance, xTB pre-optimize, and iterate
the angle on a cloned job without rebuilding the scene by hand.

**Deferred out of 2.5, now DONE in `Phase 4.2 tail-1`:** *guided fragment placement* — adding a
reagent *at a specified distance/angle/dihedral* in one flow. The pieces (reagent library +
bounding-box placement + the `set-internal` edit path) are now composed into a single guided
add-at-geometry action (`src/scene/guided-placement.ts` + `GuidedPlacementPanel`). See the
now-`[x]` "Fragment library" item above.

---

## Phase 3 — Results dashboard (≈ 3–4 weeks)

**Goal:** post-calculation analysis without any external tools.

- [x] **Authoritative parsers in Rust, over structured artifacts** — all four built (units 3.4–3.7). ([ADR-012](wiki/architecture/adr-012-output-parsing-ownership.md);
      **no cclib**, `output.out` not authoritative). One per source, results → SQLite per job:
  - [x] `.property.txt` reader → energies, geometry, atomic charges (Mulliken/Loewdin/Mayer),
        dipole, thermochemistry (ZPE/H/S/G) — **done** (unit 3.4, `src-tauri/src/parse/property.rs`,
        the template for the other three): two-layer tokenizer, canonical units held by the
        `Angstrom` type (Bohr→Å at the boundary, rule #11), order + geometry post-conditions,
        unknown blocks surfaced. **Wired end-to-end in unit 3.5**: typestate (`verify()` → `Verified`,
        accessors only after post-conditions pass), `results` table (v5, per-atom data with element
        order in JSON), completion hook → `parsed` state, `ResultsCard`. Real Opt+Freq proven
        (`real_optfreq_job_parses_stores_and_reads_back`).
  - [x] `.hess` reader → signed frequencies (3N), normal modes (3N×3N), IR intensities — **done**
        (unit 3.6, `src-tauri/src/parse/hess.rs`): same template, distance-based geometry
        post-condition (`.hess $atoms` is rigidly reframed — measured). Normal modes settled
        **Cartesian** by a determiner run (pltvib÷raw = 2.0 for every atom, H/C = 1.0 not √12), so
        no ÷√m. `imaginary_count` is an explicit field; exact-zero trans/rot (5 linear / 6 not).
        Wired via `results.rs` (v6, `imaginary_count` column) + shown in the card.
  - [x] `_trj.xyz` / `.xyz` reader → trajectory frames / final geometry — **done** (unit 3.7,
        `src-tauri/src/parse/xyz.rs`): multi-frame, comment energy (measured, uniform across job
        types), frames = opt cycles not scan points. Stored in `data_json` (v7).
  - [x] `orca_2json` over `.gbw` (Rust spawns the binary, ADR-009) → MO energies + occupations,
        HOMO/LUMO — **done** (unit 3.7): spawn (`orca_json.rs`, path from settings, lazy-cached)
        separate from the reader (`parse/mo.rs`, **streamed** — `MOCoefficients` skipped, never in
        memory or DB; rule #5 gate measured). `homo_lumo_gap_eh` narrow column (v7).
- [x] **The per-atom seam — parsing side done** (Part A of the parse-sources probe measured it).
      Every per-atom array is read with its order verified: `.property.txt` charges are
      element-labelled (`&ATNO`, order == input); `$Geometry` / `.hess $atoms` / `_trj` / `.xyz` /
      `orca_2json Atoms` all carry the element column, order == input; the one bare positional
      atom-ordered array (`$SCF_Nuc_Gradient &grad`) takes its order from the co-located `$Geometry`
      block — **that assumption is named, not hidden** (readers enforce it via post-conditions). The
      mapping is the **identity** today, so the dashboard is correct. *Not yet done:* extracting this
      into the typed `AtomId`/`IndexMap` — that is **Phase 4.2 Stage 1** (and if `! UseSym` reorders,
      the open Phase-4.5 probe), where **only that one function changes**, not the dashboard.
- [ ] **Unfixed-stereocenter flag on SMILES import.** RDKit's ETKDG picks an enantiomer
      arbitrarily for a SMILES with no stereo descriptors; for stereoselectivity work that is a
      *silent substitution of the compound*, so the import must mark undefined stereocenters
      rather than hide the choice. Small, and it does **not** wait for Phase 4.2 — it belongs
      wherever an imported structure is first shown.
- [x] **"No MO data" is a normal state, not an error.** — **done** (unit 3.7): `orca_json::ensure_gbw_json`
      returns `Ok(None)` for an xTB/GOAT `.gbw` (converter produces no JSON), `orbitals` is `None`,
      and the card simply omits the HOMO/LUMO row — no crash, no error.
- [x] Results screen per job: summary card. **Done (units 3.5–3.7)**: final energy, dipole, HOMO/LUMO
      gap (Eh + eV), trajectory frame count, three
      charge schemes (atom→value), thermochemistry (T·S labelled as T·S, plus a *derived* S in
      J/(mol·K)), and a **vibrational table with IR intensities + a prominent minimum/TS/neither
      verdict from `imaginary_count`** (the teaching moment). Absent sections hidden (SP/GOAT
      render without crashing). The summary card is now feature-complete for parsed data; richer
      views (trajectory playback, isosurfaces, spectra) are the visualization items below.
- [x] Optimization trajectory playback in 3Dmol.js (multiframe xyz) — **done** (unit 3.8, Part A;
      `src/trajectory/`). Transport + slider + speed + an energy-per-cycle chart (click to jump).
      **The current frame number and the play timer are application state (`TrajectoryPlayer`), NOT
      3Dmol's frame apparatus** — the viewer is fed one frame (ADR-011). Frames are labelled honestly
      as optimization **cycles** (not scan points, measured). Empty states: 1 frame → static, no
      controls; no trajectory (SP) → hidden. Element-order identity checked at the UI boundary. See
      `wiki/modules/results-ui.md`. **Extended by the 2026-08-26 geometry-analysis units** (distinct from
      Stage F microsolvation F1a–F2): **F1** — pick 2/3/4 atoms on a parsed-job trajectory geometry →
      distance/angle/dihedral (`measureByCoords`, ASE conventions shared with the editor); **F1c** — that
      measurement drawn ON the molecule (the xyz overlay reuses the editor's drawing primitives).
      energies and occupations — **done** (unit 3.15). Gated first (measured, `wiki/orca/orca-plot.md`):
      `orca_plot`'s advertised `plot-inputfile` batch mode was unusable (undocumented "state density"
      field → FATAL, no cube), so generation drives its interactive menu over **stdin**; cube sizes
      40³–100³ = 0.9–13.5 MB, sub-second (rule #5's 80³ default = 6.9 MB verified by number, read capped
      at 32 MB); and the real unknown — WebKitGTK rendering a 3Dmol **isosurface** — PASSES (MiniBrowser
      screenshot, debugging/002 technique). Generation is **lazy + cached** in the job dir keyed by
      MO+grid (`orca_plot.rs`, mirrors `orca_json.rs`, ADR-009), **never in the DB**. Picker marks
      HOMO/LUMO (default HOMO); **isovalue is a display-choice slider**; +/− colours are the ψ **phase,
      not charge** (labelled). State (orbital/isovalue/visibility) is app-owned (ADR-011);
      `MoleculeViewer` gained an `orbitalCube`/`orbitalIsoValue` path. **Density** cubes / the MO-coeff
      route are not done — only canonical MOs from the gbw. (Also: the frequency table now flows into
      three columns.) **Extended by the 2026-08-27 orbital-overlap units** (distinct from Stage F
      microsolvation F1a–F2): **F2** — simultaneous MOs (`orbitalCubes` array + capped multi-select
      picker with colour pairs, for HOMO–LUMO overlap); **F2b** — wireframe-mesh option so overlapping
      isosurfaces don't occlude (default mesh at ≥2). See `wiki/log.md` + `modules/visualization.md`.
- [ ] **Multi-fragment frontier-orbital labeling (teaching moment).** For a scene with ≥2
      fragments, the results card labels the gap as the SYSTEM gap and shows per-fragment
      localization of HOMO/LUMO (e.g. "HOMO 99.7% on Butylamine · LUMO 93.1% on Acetaldehyde"),
      derived from MO coefficient weights in the cached orca_2json. HONESTY CAVEAT (rule #11
      spirit): coefficient-squared weight without the overlap matrix is approximate
      (Mulliken-like sans S) — label the method, or use Loewdin per-MO populations if a
      determiner run shows ORCA prints them. Genuinely useful for Phase 4.5 (identifying
      donor/acceptor orbitals when building approach geometries) — do not gold-plate before then.
- [x] IR spectrum: Lorentzian broadening of freq/intensity list, interactive recharts plot — **done**
      (unit 3.8, Part B; `src/spectrum/`). Area-normalized Lorentzian (∫ peak = km/mol intensity,
      tested), FWHM slider + explicit grid (plot choices, not molecule properties), trans/rot excluded
      by exact-zero and imaginary excluded by sign (both surfaced: imaginary shown separately as a
      transition-state diagnosis). Peak ↔ frequency-row click both ways. Cross-checked against
      `orca_mapspc` (14.0%, cause = its wing truncation — reported, not fudged; `parse-sources.md`).
      **`click a peak → animate that normal mode` is now `[x]` (unit 3.12).** Its Kabsch determiner
      cleared the last `.hess` uncertainty: the `$atoms` frame is a **pure translation** of the
      reference geometry (`max|R−I| ≤ 3e-13` on ethane / saddle / dexketoprofen — the asymmetric 33-atom
      case is the decisive witness), so `$normal_modes` are added **as-is**, no mode rotation. Animation
      is `x_eq + A·sin(2π·phase)·v`; phase/amplitude/timer are **application state** (`ModeAnimator`,
      ADR-011), the viewer gets one frame. Amplitude is a display choice (default 2.0 = measured
      `orca_pltvib` multiplier) with a collapse guard (<0.5 Å → warn, measured). Imaginary modes are
      animatable and labelled as the **reaction coordinate**. Pure math + gate in `src/spectrum/mode.ts`
      (+ `probes/hess_frame_kabsch.py`); teaching page `chemistry/normal-modes.md`. (Unit 3.9 turned out to be a defect-fix unit:
      the results screen was made reachable and the header energy re-sourced from the parsed artifact —
      see `wiki/debugging/007`; Kabsch + mode animation did not start.) **Unit 3.10** (first chemist
      review) made the presentation honest: on-curve markers replaced by **sticks** (km/mol, right
      axis) under the broadened curve (km/mol·cm⁻¹, left axis) — two labelled axes, not one; the
      two-series tooltip that mixed a label from one x with a value from another replaced by a
      **single-source** custom tooltip (`irPresentation.ts`, tested); a **display scale factor** slider
      (default 1.00, no method-specific number baked in — `$frequency_scale_factor` measured 1.0 = none)
      and an **inverted view** toggle (labelled a *conventional depiction, not transmittance* — no
      Beer–Lambert, no invented %T). `$actual_temperature` (measured 0.0) confirmed never used as a
      temperature. Teaching page `chemistry/ir-spectrum.md` gained "why the computed spectrum differs
      from experiment" (measured dexketoprofen numbers).
- [x] Imaginary-frequency detection surfaced prominently (saddle point vs minimum — teaching
      moment) — **done** (unit 3.6): `imaginary_count` explicit field + the card's verdict banner
      (0 = minimum, 1 = transition state, >1 = neither → re-optimize).
- [x] Export: xyz of final geometry, CSV of parsed data, PNG of plots — **done** (unit 3.16).
      Built from already-parsed `results` (no re-parse, ADR-012), saved via the native dialog to a
      user-chosen location — **never the job dir** (rule #3, enforced in Rust). xyz (Å, post-condition
      lines == atoms + 2); CSV per set (frequencies with a derived scaled column when scale ≠ 1; charges;
      MOs; thermochemistry — units in every header, `entropyS` exported as **T·S**, derived S separate).
      **PNG gated first** (both paths measured under webkit2gtk-4.1 — `wiki/debugging/009`): charts via
      recharts-SVG→canvas→PNG (`SVG_OK 6237`), 3D scene via 3Dmol `pngURI()` (`PNG_OK 17388`) — both PASS,
      nothing dropped. Absent data → the button is disabled, never an empty file. Also this unit: **core
      orbitals marked** (derived per-element table + energy-gap cross-check, not "1s per heavy atom"), and
      a **ball-and-stick / lines** representation toggle (to see a core 1s that hides inside the sphere).

**Phase 3 (the results dashboard) is complete** — for an Opt+Freq job the author can watch the
trajectory, spin the HOMO isosurface, click IR peaks to see the vibrations, and export geometry /
data / plots — all inside OrcaStudio. Two `[ ]` items above are carried forward independently, neither
a core dashboard feature: the **unfixed-stereocenter flag on SMILES import** (a small cross-cutting
import-time TODO — it belongs wherever an imported structure is first shown), and **multi-fragment
frontier-orbital labeling** (a teaching moment that becomes genuinely useful for Phase 4.5 donor/
acceptor identification — explicitly *not* to be gold-plated before then).

---

## Phase 4 — ORCA manual integration (≈ 1–2 weeks)

**Goal:** the app teaches ORCA while you use it. Key differentiator.

> **Ownership settled before the phase:** [ADR-013](wiki/architecture/adr-013-manual-indexing-ownership.md)
> — indexing runs in **Rust** (not the sidecar), over the raw **Markdown** `_sources/*.md.txt`
> (ATX headings, no HTML parser), writing the Rust-owned SQLite; the app never fetches the manual
> over the network (an out-of-band per-version author script does); `keywords.json` is seeded from
> the manual's own Keywords/genindex and curated on top. Narrows ADR-006. (Statuses below unchanged.)

- [x] One-off indexing pipeline (Rust, not sidecar — ADR-013): raw Markdown `_sources/*.md.txt`
      (ATX headings, no HTML parser) → sections → SQLite FTS5 (stored locally; never redistributed).
      Fetch is an out-of-band per-version author script. **Done (units 4.1–4.3):** fetch
      (`scripts/fetch-manual.py`), sectioner + `objects.inv` anchor map (`src/manual/`, line
      conservation), and the v9 schema (`manual_sections` + external-content `manual_fts` +
      provenance) with `build_manual_index` ingest (byte-for-byte read-back post-conditions). 1586
      sections, 1068 verified anchors.
- [x] Manual panel: full-text search with keyword highlighting, **full-page rendering**. Backend (4.3):
      `search_manual` → `bm25`-ranked hits; **UI (4.4):** `ManualScreen` (debounced search, results as
      breadcrumb › title + highlighted snippet). **A section indexes, a page shows** — a result opens the
      whole page via `get_manual_page` and scrolls to / highlights the found section (`PageView`, the one
      display component, shared with the hover drawer; `SectionView` folded in). Render is **minimal +
      loss-free** — fences as monospace, all else verbatim; a preservation test asserts every
      non-whitespace char of `body_md` survives. Page reads the **file on disk** with a post-condition
      that disk matches the index (line count + heading identity), so a stale corpus fails loudly.
      `manual_root()` debt closed (source + bundled). Snippet markers moved off `[`/`]` (1905/1903 in the
      corpus) to PUA codepoints (0). See [manual-index.md](wiki/modules/manual-index.md).
- [~] `keywords.json`: input keywords (`!` line + `%` blocks) → manual sections; **seeded** from the
      manual's own native "Keywords" sections + genindex, then curated on top (ADR-013 narrows
      ADR-006's "by hand"); grow it organically, starting with everything the template library uses.
      **Seed done (4.4 B):** `src/manual/keywords.json` seeded from the structured pool (home only);
      stable key `(file, breadcrumb, title, nth)`; ambiguous keywords carry `targets[]`. **Coverage
      gated against an explicit, named inventory** (`keyword-inventory.json`, builder+domain+workflow;
      one home, both gates). **Type now from the manual, not our builder** (`type_of` dropped
      `app_simple`; no-owner tokens are `undetermined`, a value, not a dumpster block-option; the
      builder's knowledge moved to a `provenance:"curated"` channel). **47 of 53 inventory words
      resolve — 9 via SEED, 38 via CURATION**. Argument rule added (`CPCM(water)` → `water` gets no
      hover; a positive line-check). **BUT the inventory is our builder's vocabulary; measured against
      the manual's OWN `!` vocabulary the map covers only 10 % (42 of 424 tokens).** So the **curated
      layer is OPEN — a plan, not a list** (curation is demand-driven: only `XTB` was hit by a real
      run). Remaining declared gaps: `%maxcore` (a); `IRC`/`ScanTS`/`NEB-CI` (b); `TightOpt`/
      `Constraints`-in-%geom (c). Table + denominator in
      [manual-keywords.md](wiki/modules/manual-keywords.md) and `orca/manual-sources.md` Part I.
- [x] Monaco hover provider: hover a keyword → keyword/type/owning-block + Open → a **side drawer**
      showing the section's page (reusing `PageView`, author stays in the editor). Fed by `keywords.json`,
      **NOT** FTS; qualified type/block-aware lookup (`enclosingBlock` + `wordPattern`), `aliases[]`
      consulted. **On a miss the hover does not appear at all** (silence), never a bare-name/FTS
      fall-back — hovering `%maxcore` shows nothing (rule #11: silence beats plausible-but-wrong).
      keywords.json→DB bridge (`resolve_manual_section`) verified: 317/317 descriptors → exactly one
      row. Coverage gate rewritten in consumer form (44/46 type-aware; `%maxcore`/`CPCM` named gaps the
      old string gate hid). See [manual-keywords.md](wiki/modules/manual-keywords.md).
- [x] "Explain with Claude": select a keyword → its line + resolved manual section →
      Anthropic API (user's own key) → plain-language explanation in the drawer. **Layer 1 of 3**
      (ADR-014 T1 amendment): selection + section → one answer; no chat, no history, no input box.
      Storage + live model list in [ADR-015](wiki/architecture/adr-015-api-key-storage.md); the key
      never enters the webview (Rust makes the call); wire payload bounded to word+line+section by the
      command's type; the explanation writes nothing to the editor (tier-zero). Layers 2 (follow-up in
      the same grounded context) and 3 (chat with `search_manual` as a tool) are later units.

**Done when:** hovering `RIJCOSX` in the editor explains what it is, and the manual panel
answers "how do I set up CPCM for water" in one search.

---

## Phase 4.2 — Geometry editor completion ✅ COMPLETE

**Goal:** finish the geometry editor on the identity and state model of
[ADR-010](wiki/architecture/adr-010-editor-identity-state.md) — not as a list of ergonomic
gaps, but as a small set of typed operations over one authoritative core. The renderer stays
3Dmol (a dumb renderer) until the [ADR-011](wiki/architecture/adr-011-editor-graphics-stack.md)
spike passes; this phase touches no pixels of its own except where 3Dmol is fed a new table.
Estimate deferred until stage 1 is scoped.

**Stage 1 — identity core** (the largest part of the win; touches no pixels). Broken into units
1a–1e once [ADR-016](wiki/architecture/adr-016-emit-input-ownership.md) fixed that `emit_input`
(the order-bearing part) moves to a Rust `orcastudio-core` crate so the ADR-010 `emit`/`parse` pair
is same-language and compiler-enforced. **Only the order-bearing emit moves** — the Scene store,
editor UI, method/basis form, and the geometry↔sidecar seam stay TS until Stage 2/3.

- [x] **1a — UseSym probe + ingest.** Measured whether `! UseSym` reorders atoms in ORCA 6.1.0
      output artifacts (gate for the whole IndexMap design): **no observable reorder** in the
      measured scope (`wiki/orca/usesym-atom-order.md`) → the `parse_output` map is the **identity**,
      carried as a **post-condition** (element-seq + fingerprint on real output), not trusted.
      Ingested ADR-016 (emit ownership), ADR-010 correction-(i) refinement, and the ADR-014
      charge/multiplicity amendment (pending review).
- [x] **1b — `AtomId` in the TS Scene.** Branded `AtomId` (`ids.ts`), `RawAtom`/`SceneAtom` +
      `RawFragment`/`SceneFragment` split (identity minted only at the Scene boundary), pure
      allocation via `nextAtomId`, positional id-carry across every replace (`carryIds`, never
      re-minted — negative-control tested), scene JSON **v2** with **v1 migrated on read** (no SQL
      migration; real-fixture + collapse-guard tests). No Rust, no pipeline rebrand.
- [x] **1c — the `orcastudio-core` crate.** Workspace (`src-tauri` + `orcastudio-core`, std-only,
      WASM-ready). `AtomId` / `OrcaIndex` / `AseIndex` / `IndexMap` (mixing does not compile —
      `compile_fail` doctests); v2 deserialization (same validation as TS; **v1 → loud named Err**,
      migration stays in TS); `emit_input → (text, IndexMap)` for the coordinate block + `%geom
      Constraints`, **byte-identical** to the TS emit (golden vs committed TS-emitted fixtures). The
      byte-identity rests on two measured formatters — `fmt_coord` (odd/512 ties + signed zero) and
      `fmt_value` (17-digit ties absorbed by `value_text`) — see
      [float-formatting-parity.md](wiki/architecture/float-formatting-parity.md). Dead code until
      1d/1e wire it. Desktop-window build (`tauri dev`/`build`) left for the author (workspace target
      dir); `cargo build/test --workspace` verified.
- [x] **1d — parse pairing.** The ADR-012 readers (`property`/`hess`/`xyz`/`mo`) take the job's
      `IndexMap<OrcaIndex>` in the `verify()` path: the former element-order post-condition is
      rephrased as "artifact order == the order the map asserts" (`parse::check_map_order`), for the
      identity map the same check as before, so the dashboard numbers are unchanged. Schema **v10**
      adds nullable `jobs.index_map_json`; every row is NULL in 1d, so the parser derives an identity
      map from the input coordinate block (`results::job_index_map`), cross-checked against the
      artifact. Round-trip property test in core (`set(AtomId) → emit → parse → set(AtomId)` = identity,
      2000 seeded scenes). Negative controls demonstrably bite (permuted map / wrong count refuse;
      disabling the map check turns the permutation green). **Claim corrected:** the pair is a
      *type-level* invariant only *in-process* (same crate on both sides); across SQLite the provenance
      is serialized away, so the map is a **required, artifact-cross-checked argument** (post-condition,
      rule #9), NOT a type invariant — stated verbatim in code and on the module page.
- [x] **1e — wiring.** `create_job` mints the `IndexMap` from the **submitted text verified against
      the scene** (`orcastudio_core::mint_index_map`; never from the scene alone — a scene/text drift
      SKIPS, `{"skipped":…}`), stored in `jobs.index_map_json`. `results::resolve_job_mapping` uses a
      minted map with a **scene-sourced anchor** (independent of the stored map, so a corrupted stored
      map is caught), else the derived identity map (1d). The xtb constraint serde boundary is
      **branded** — `SceneIndex` (0-based, no `Display`) → `XtbIndex` (1-based) via one `to_xtb()`, so
      the `$constrain` `+1` flip is a single typed conversion (a bare index is a compile error). The
      display-vs-authoritative tension is resolved in the **ADR-016 amendment**: display emit stays TS,
      authoritative mint at `create_job`, and NO runtime byte-check (it cannot tell a legal edit from a
      drift). Negative controls (a)–(d) all demonstrably bite.

**Stage 1 is COMPLETE** — the identity core (ADR-016) is authored in Rust (`orcastudio-core`),
emit-input is byte-identical to the TS source, the parsers are paired with the `IndexMap` and
verify it against the artifact, the map is minted at `create_job` from verified text, and the xtb
index-base seam is branded. Stage 2 (operation log) is **complete**; Stage 3 (operations over the
core) is **complete** (rigid drag 3.1, vdW clash 3.2, rotation 3.3/3.3b; manual ring torsions cut —
GOAT owns ring conformations). (Scene→Rust/WASM is ADR-011, deferred behind a spike — it is
**not** what Stage 3 means; Stage 3 = operations over the core.)

**Stage 2 — operation log** ✅ **COMPLETE** (units 2a–2d, once [ADR-017](wiki/architecture/adr-017-operation-log.md)
fixed the log design: each entry **materializes** its resultant snapshot — provenance, not a
recompile recipe, so history can't be rewritten by an ASE bump. The ephemeral drag layer moved to
Stage 3, where it is actually needed.) **Stage 3 is now COMPLETE (see below).**

- [x] **2a — operation log: pure types + ingest.** `src/scene/oplog.ts` — pure, no store/viewer/
      Monaco/DB/Rust: the tagged-union `Op` (one variant per Scene mutator — checklist in ADR-017,
      so 2b finds no hole), `describe(op)` (a human lab-journal line per variant already at the type
      layer), `LogEntry {op, scene}` with the snapshot **deep-frozen** and materialized, `SceneLog
      {entries, pointer}`, `append` (truncates the redo tail), `undo`/`redo`/`current`, and log
      format **v1** serialization (scenes embedded as v2 via the existing `serializeScene`, versioned
      independently). Pointer invariant `-1 ≤ pointer < len` (`-1` = empty scene). Negative controls
      demonstrably bite: **(a)** breaking tail-truncation reddens "redo after append impossible";
      **(b)** neutering the deep-freeze reddens the immutability gate. Sizes **measured** (38-atom
      reaction scene: ~2.9 KB/snapshot, ~3.5 KB/entry, ~345 KiB per 100-op session) → **no length cap
      yet** (deferred with numbers, not chosen blind). Ingested ADR-017.
- [x] **2b — the store folds over the log.** `scene` is now **derived** (`scene === current(log)`,
      always), so there is **no `setScene`** — the only doors are `commit(op, resultScene)` and
      `installLog(log)`; the mutator-bypasses-the-log defect is *impossible by construction* (control
      (a) proves it red). Deep undo/redo/`jumpTo` (superseding the one-step `previous`/`undoReset`);
      a **read-only history panel** (`describe()` lines, click = pointer jump, Undo/Redo + Ctrl/Cmd+Z).
      `scene_log_json` persisted (schema **v11**, guarded ALTER) **co-written with `scene_json` in the
      one INSERT**; "New iteration" restores the log **cross-checked against the snapshot** — a
      diverged log is **rejected loudly, the snapshot wins** (the map-minting contract, unit 1e, is
      untouched; control (b)). The collapse↔undo loop is **dead** (collapse is a logged op; undo
      re-injects, no second collapse — control (c)). `jobs.scene_json` stays the v2 snapshot (ADR-017
      decision 3). Three `scene: null` consumers defined (sync / input builder / minting). Sizes: no
      cap (ADR-017 decision 4).
- [x] **2b-ux — the editor workspace: viewer-first right dock, fullscreen as workspace.** Pure
      layout (zero model changes — `scene`/`oplog`/`store`/`constraints` untouched): the 3Dmol canvas
      becomes the primary surface and the panels move from a stack **below** the viewer into a **right
      dock** — a thin always-visible icon rail that expands per section (Selection · Edit · Fragments ·
      Constraints · History · Actions, in use-order), each toggling independently (session state). The
      **same dock lives inside fullscreen** (the workspace mode), so Add Fragment / measure / History /
      constraints are all reachable without leaving it. Resize uses the **one existing mechanism** —
      `MoleculeViewer`'s `ResizeObserver` fires `viewer.resize()` on the container box change (dock
      toggle + fullscreen), same as the split-panel resize; no per-toggle call. *Why before 2c:*
      viewer-first is the frame the AtomId-picking work (2c) plugs into, and a usable workspace makes
      testing the rest of Stage 2 far easier. See `wiki/modules/editor-ui.md`.
- [x] **2c1 — 3Dmol becomes a dumb renderer.** It is handed geometry + an `AtomId → viewer index`
      table and is never a source of truth (ADR-010 / ADR-011); picking resolves through the table to
      an `AtomId`. `buildViewerFeed(scene)` returns geometry **and** table from one pass (they cannot
      drift); `onAtomPick` returns an `AtomId` (raw `atom.index` kept only as a diagnostic
      `viewerIndex`); reads-from-3Dmol audit clean (one import site, two sanctioned reads). Consumers
      stay positional behind one named `2c1→2c2` adapter. See `wiki/modules/editor-ui.md`.
- [x] **2c2 — the pipeline moves onto `AtomId` + the removal dividend.** `selection` / `measure` input
      / `planEdit` input / `constraintFromSelection` input / the viewer highlight key on `AtomId`.
      `selectionSurvives`/`validateSelection` are **removed**; `filterSelection` keeps every picked id
      still in the scene, so removing an *unrelated* fragment no longer clears the selection — the
      **conscious behaviour change** this unit exists for (the old clearing was correct for the
      positional space). Two things stay positional at their emit seams: the **ASE mask** (`EditPlan`)
      and the **`%geom` constraint** (`Constraint` atoms are ORCA indices); `AtomId → index` conversion
      happens at exactly those two seams via `globalIndexOfAtom`. History panel shows the global index
      of each record (`describeInScene`, `describe` stays pure). UI labels the index space per panel
      (global for the inspector, ORCA for constraints). Negative controls (a)–(d) demonstrated red. See
      `wiki/modules/scene.md`, `editor-ui.md`.
- [x] **2d — the Monaco xyz projection (Stage 2 closed).** The `* xyz … *` block in Monaco is a
      **generated read-only projection** of the Scene (ADR-010 authority split: text owns chemistry
      `!`/`%`, the Scene owns geometry). The Monaco→Scene effect **reverts** a block hand-edit (keeping
      keyword edits), so no path adopts hand-typed coordinates into geometry — the pre-2d
      `collapseFromText` store mutator + Monaco-collapse reaction are **removed**, and
      `collapse-from-text` survives only as a **legacy** op type for deserializing pre-2d logs
      (ADR-017 amendment). **Capability replaced, not deleted, by two doors:** *Paste xyz* (import as a
      fragment — the typical path) and *Replace input* (a one-shot conscious escape: unlock the buffer,
      paste a different calculation, Adopt it as a fresh `text-adopt` scene). Pure gates: **c1** (import
      builds an `add-fragment` preserving atom count+order), **c2** (Replace re-seed installs a fresh
      log, no lineage leak), plus the revert/keep/seed decision — each with a proven-biting negative
      control. Manual gates **m1–m4** verified live (WebKitGTK dev server): a coordinate edit reverts
      and the scene stays multi-fragment; a `!`/`%` edit passes through; Paste xyz adds a fragment
      (journal "Add fragment …"); Replace input adopts a fresh scene and re-locks the block. See
      `wiki/modules/scene.md`, `editor-ui.md`, `frontend.md`.

**Stage 3 — operations over the core** ✅ **COMPLETE** (each item is an `Op`, not new state)

- [x] **Rigid-body drag of a fragment (unit 3.1).** **The ephemeral layer landed here** (ADR-010):
      during the drag only the viewer moves (60 fps, **not** logged) via the frozen-topology
      coordinate-update path; the Scene and the input text update **once on release**, as a single
      `translate-fragment` op with a single Undo. Move mode is a toggle in the Edit dock section; the
      grab intercepts 3Dmol's canvas mousedown in the capture phase so the camera doesn't rotate for
      the drag (empty-space drag still rotates; a click still picks). Screen→world is 3Dmol's
      `screenOffsetToModel` at the grabbed atom's depth — measured **pixel-exact** (`debugging/013`, the
      mandatory probe). Post-condition (rule #9): every mover atom shifts by the same delta, internal
      pairwise distances + count/order/AtomId invariant, other fragments untouched. Pure gates **c1**
      (translate commit), **c2** (one op / summed delta), **c3** (Scene untouched mid-drag), each with a
      proven-biting negative control; manual gates **m1–m4** verified live (drag moves one fragment /
      camera held; one history entry + one Undo; rotate+pick outside Move mode; ~1.3 ms/frame at 38
      atoms). See `wiki/modules/visualization.md`, `editor-ui.md`, `debugging/013`.
  - [x] **Stage 3.x — a drag moves the dragged atom's perceived connected component, not the whole
        fragment.** After a bond is broken the two pieces drag independently (the HCN→HNC case). New
        sidecar `POST /geometry/connected-component` (reuses `_components`; a fully-broken atom →
        singleton) resolved **once on mousedown**; commit is one `translate-atoms` op over the
        component's AtomIds (count/order invariant via `translateAtomsInScene`, one Undo). Fully-bonded
        fragment → component == whole fragment (backward-compat). Sidecar-fail → whole-fragment move +
        honest banner. No stored connectivity (perception each drag). pytest +4, vitest +7. **Author
        m1–m3 live gate pending.**
  - [x] **Geometric-editor completion — geometric bond order (set + analyze + display) + formal-charge
        bookkeeping.** HONEST FRAME: ORCA reads geometry + total charge + mult + method only — bond order
        and per-atom charge are NOT inputs. **Set:** EditPanel Form → single/double/triple = a shorter
        geometric target (`bondingDistance(...,order)`, Pyykkö double/triple radii added to the ONE
        `covalent-radii.ts` table; perception unchanged, Cordero-single × 1.2). **Analyze:**
        `bondOrderEstimate` = nearest single/double/triple sum → honest "≈ double · 1.34 Å (geometric
        estimate)" on a bonded 2-atom selection. **Display:** `applyGeometricBondOrders` re-derives 3Dmol
        `bondOrder` from geometry each render → 2/3 sticks (nothing stored). **Formal charge:** per-atom
        `+/−` (annotation keyed by AtomId, not in the Scene) + a Σ-formal-vs-total indicator
        (`formalChargeConsistency`; bookkeeping, ORCA still uses total). vitest +20 (tsc clean; cargo +
        sidecar untouched). **Author m1–m4 live gate pending.**
  - [x] **Bond multiplicity in the RESULTS context + Mayer bond order (Mayer-in-results).** (1) The
        results/trajectory viewer's xyzData/frame paths now call `applyGeometricBondOrders` too (reuse —
        no second impl), so a result draws 1/2/3 geometric lines re-derived per frame (butadiene → two
        C=C). (2) New seventh reader `parse/mayer.rs` streams `output.out` (rule #5), keeps the LAST block
        (final structure), bounds-checks each pair (rule #9), absent → `None`; wired to
        `ParsedResults.mayer_bond_orders` (`PARSER_VERSION` 4→5). Selecting a bond in a results viewer
        shows `"Mayer <order> (authoritative)"` when computed, else the geometric `"≈ … (geometric
        estimate)"` — the honest split (`bondReadout.ts`). cargo +6, vitest +6, tsc clean; no editor/
        sidecar/CREST changes. **Author m1–m3 live gate pending.**
  - [x] **Unified moving set — Fragment | Selection toggle, and edits/bonds across disconnected pieces
        of one fragment.** THE ONE RULE (`resolveMovingSet`, `scene/moving-set.ts`): the moving set for
        any drag or single-side edit = an explicit atom **selection** if present, else the rail toggle —
        **Fragment** (whole grabbed fragment) or **Selection** (the grabbed atom's perceived connected
        component). (BUG) a **distance / form-bond** between two atoms of ONE fragment that sit in
        DIFFERENT connected components (Diels-Alder: diene + dienophile in one xyz) no longer refuses
        "not bonded": `planEdit` (given injected `/geometry/connected-component` connectivity) returns a
        new **`needs-component-move`** plan that rigidly translates the smaller component toward the other
        via `translateAtoms` (count+order invariant, ADR-008; one Undo), with "move the other piece
        instead"; components are injected on BOTH the set-distance and form-bond `planEdit` sites. Bonded
        intra pair → `needs-split` (unchanged); inter-fragment → unchanged. Drag wired through
        `resolveMovingSet` (Fragment = synchronous, no sidecar; Selection = component resolve, the
        drag-fix). vitest +13, tsc clean; **cargo + sidecar untouched** (`connected-component` already
        existed). See `wiki/modules/editor-ui.md`, `visualization.md`. **Author m1–m4 live gate pending.**
- [x] **Rotation of a fragment about its approach axis (unit 3.3).** A rigid whole-fragment spin about
      the axis two picked atoms define — P (pivot, on the rotating fragment) and Q (direction, typically
      the substrate contact atom). **Pure TS, a sibling of — not routed through — the sidecar set-internal
      edit** (`rotateFragment`/`rotateFragmentInScene` in `scene.ts`, Rodrigues; rigid transform vs
      internal-coordinate solve). A **numeric** angle (reproducible; spin-drag deferred) drives a live
      **ephemeral preview** through the same frozen-topology coordinate-update path as the drag (viewer
      only, Scene untouched); **one** `rotate-fragment` op commits on Apply (the op stores the two axis
      ATOMS + angle, so the journal reads "Rotate BH₄⁻ 30° about O→C"), Cancel drops the preview with
      zero ops. Post-condition (rule #9): rigid (internal pairwise distances invariant), P and every
      on-axis point fixed, other fragments untouched, ids/order invariant. Pure gates **c1** (rigid),
      **c2** (Rodrigues — closed-form + round-trip + identity + on-axis), **c3** (one op on Apply; preview
      never commits), **c4** (axis P→Q / pivot P), **c5** (degenerate axis → no-op), each with a
      demonstrated-biting negative control. See `wiki/modules/scene.md`, `visualization.md`, `editor-ui.md`,
      ADR-017. **Manual gates m1–m5 pending live verification in the Tauri window.**
  - **Polish 3.3b — axis/distance overlay toggle.** The axis cylinder (3.3) and the measurement distance
    line drew on the same two atoms at once (two overlapping objects that read as one wrong line). Now a
    toggle shows **exactly one** overlay for the pair — Axis (cylinder + Å on the axis midpoint) or
    Distance (measurement line + label), never both; the Å number is the same in both (single source:
    `measure` distance). Pure decision `chooseRotateOverlay` (`viewer/rotate-overlay.ts`), gates **c1**
    (default/flip) + **c2** (never both — demonstrated-biting). App-owned `rotateOverlay`, reset with the
    axis; the measure tool outside Rotate is untouched. **3.3b-fix (mandatory live gate):** the toggle was
    imperceptible for TWO measured reasons — (1) the axis borrowed the green `haloColor`, indistinguishable
    from the green measurement line → gave it a distinct **azure `theme.axisColor`** (hue-distinctness +
    contrast locked in `theme.test.ts`); (2) a **render loop** (`rotationAxis`'s fresh object in an effect's
    deps → `setRotateAxis` every render → "Maximum update depth", and the `[rotateAxis]` reset snapped the
    toggle back to Axis) → memoized `axis` + split the panel effect. **m1–m3 confirmed live** (WebKitGTK):
    Axis → azure cylinder, Distance → green line (visible change), back to Axis → cylinder returns, Å
    identical; console clean (was 92 loop errors/min). **DONE.**
- [x] **vdW-overlap detection after a move (unit 3.2).** After any geometry change, **inter-fragment**
      atoms closer than `k·(rᵢ+rⱼ)` of their cited vdW sum (Bondi/Mantina/Alvarez — `scene/vdw-radii.ts`,
      **B** and **Pd/Pt** covered; uncovered → UNDETERMINED, skipped + surfaced, never guessed) are
      flagged as a **warning, not a block**: a banner + a distinct **magenta danger glow** (apart from
      the halo/mask). `k` is a **labeled heuristic slider** (default ≈0.65, app-owned, not in Scene).
      **Pairs with an active distance constraint are excluded** (intentional contacts — read via the
      existing `constraints.ts` parser), so a Bürgi–Dunitz reactive approach never false-alarms (mission
      gate m4, confirmed live: 0 clashes at C···B ≈ 2.8 Å under default k; a constraint on the forming
      pair drops the count while genuine peripheral clashes remain). Pure `detectClashes`; controls
      c1–c5 (found pair / no false positive / UNDETERMINED / constraint-exclusion / k-monotone) each
      demonstrated red; manual m1–m5 verified live. See `scene.md`, `editor-ui.md`, `chemistry/vdw-steric.md`.
- [x] **Undo deeper than one step** — done in unit 2b: undo/redo/`jumpTo` fold over the whole
      operation log (superseding the old one-step `previous`/`undoReset`), so every op (drag included)
      is a full history step.
- **Cut (2026-08-06):** manual ring torsions. Ring conformations (chair/boat/twist, ring flip) belong
      to **GOAT** (Find conformers, unit 2.5.1) — the correct tool, which samples ring puckering without
      deforming bonds. A manual ring-bond rotation would break the ring (an unphysical intermediate),
      contradicting the "no plausible-but-wrong physics" ethos, and would duplicate GOAT. The 2.5.3
      ring-bond **refusal stays** (it is correct) and now *points at GOAT* (`sidecar/app/geometry.py`).

**Carried from Phase 2.5** (unchanged, still open)

- [x] **Guided fragment placement (tail-1):** add a reagent *at a specified distance/angle/dihedral*
      in one flow — pick a reagent (rough `placeFragment` + `add-fragment` op, unchanged), then the
      **guided approach-geometry panel** (Fragments section): pick the reagent atom + 1–3 substrate
      anchors, enter d (required) / θ / φ (each optional — an empty field is a SKIP, not a 0),
      Preview → Apply. Reuses the edit-mode `set-internal` path VERBATIM: each given coordinate is one
      `planEdit`/`applyResponseToScene` step masking the reagent fragment, committed as its own
      `replace-fragment-atoms` op (Undo unwinds d/θ/φ one at a time). `src/scene/guided-placement.ts`
      (pure planner + DI driver) + `GuidedPlacementPanel.tsx`; c1–c4 negative controls proven-biting.
      Z-matrix nesting (d then θ then φ) so each edit preserves the earlier coordinate.
- [x] **User-extensible reagent catalog + seed cations (tail-2):** the curated `FRAGMENT_LIBRARY`
      gains monatomic cations (Na⁺/Li⁺/K⁺ +1, Mg²⁺ +2 — closed-shell, no internal geometry), and a
      user can **save their own reagents** — a `molecules` row with a role flag (`is_reagent`,
      schema **v12**) reusing the existing table (`charge` was already there). `create_reagent` /
      `list_reagents` commands (charge **mandatory** at save, never a silent 0 — ADR-014);
      `list_molecules` filters role 0 so the molecule library and its screen are unchanged. The
      palette shows **Built-in** (reference-contract, curated) and **My reagents** (user provenance,
      no reference) as visually distinct groups; a user reagent's charge flows into the scene total
      by the same path as a built-in. `src/scene/reagent-catalog.ts` + cargo/vitest c1–c4
      proven-biting. **This closes Phase 4.2.**
- ~~Constraint "toggle on/off"~~ — **cut (decision 2026-08-07).** Delete + re-add already covers it
      (the 2.5.4b note); a persistent enabled/disabled state would add a second source of truth over
      the constraint text (the very drift `constraints.ts` was built to avoid) for marginal
      ergonomics. Not worth the complication — the same reasoning as the manual ring-cut refusal.

**Done when:** the editor's state is a fold over a typed operation log, 3Dmol is a dumb renderer
fed an `AtomId` table, a fragment can be dragged rigidly with one Undo, and no bare integer
crosses a boundary the app owns. **✅ MET — Phase 4.2 is COMPLETE** (Stages 1–3 + tails 1–2).

- [x] **Bond display control (viewer polish, post-completion).** 3Dmol draws bonds by distance, so an
      s-block cation (Na⁺/K⁺/Mg²⁺…) coordinated to O/N/π gets a spurious covalent stick — **excluded by
      default** (a "show cation bonds" toggle reveals them) — plus a general **manual hide/show** of any
      bond, keyed by the **AtomId pair** (survives drag/rotate/re-perception). **DISPLAY-ONLY**: filters
      the perception 3Dmol already did (no second pass, like `frozenTopology`), changes no geometry —
      Scene / Monaco xyz / total charge / generated `.inp` are byte-identical. `src/viewer/bond-display.ts`
      + c1–c4 proven-biting. Builds on the tail-2 cation catalog (the elements that need it).

---

## Phase 4.5 — Reaction modeling (staged) — ✅ CORE COMPLETE (spine + N-series closed)

> **Spine + the N-series (input builder → NEB → compare) are done** (2026-08-12, N4 closed Phase 4.5).
> The remaining open items in this phase are **Stage F — Microsolvation** (probe done; design/build
> pending) — the next phase target — and the N1b-follow-on correlated-tier probes noted under Phase 6.

**Goal:** OrcaStudio becomes a reaction mechanism workstation. The researcher defines a
reaction, explores pathways via native ORCA scans, and compares electronic energy
barriers — the full computational experiment lifecycle. See ADR-007.

**Depends on Phase 4.2 (✅ COMPLETE) + Phase 3 result parsing (✅ COMPLETE)** — the
reaction-center / scan-setup UIs build on the finished geometry editor (typed operations,
one authoritative core); the profile/frequency artifacts this phase reads (relaxed-scan
`.dat`, `.hess`) are the Phase 3 authoritative-parsing tier; product-from-reactant derivation
is ADR-010's `ReactionPath` (`fold(reactant, transform)`, atom mapping by construction).

**Staging principle** (as everywhere in this project): probe/measure before build; least
risk first; every stage ends with something the author actually uses; the Reaction object
appears in the stage where grouping/comparison first needs it, not as infrastructure ahead.
The **scan spine (Stages A–C) is already de-risked** — a real relaxed scan was measured in
unit 3.3 (`.relaxscanact.dat`/`.relaxscanscf.dat`, 2 cols coordinate Å + energy Eh; a relaxed
scan needs `! Opt` or ORCA silently does a single point — `wiki/orca/parse-sources.md`). The
**unmeasured** work (TS methods, CREST) carries its own probe at the head of its stage.

### Standing gates (not stages — apply throughout)

- [ ] **Symmetry re-probe (per system, before trusting `! UseSym`).** Measured NO reorder for
      the common groups (`wiki/orca/usesym-atom-order.md`), but D-/cubic groups, explicit
      `%Symmetry PointGroup`, and large systems are unmeasured; permutations of equivalent atoms
      are unobservable in principle. Re-run the probe on a specific reaction system before relying
      on symmetry there (domain rule #10); the `parse_output` post-condition catches a reorder at
      the boundary (ADR-016) before scans are trusted.
- [ ] **Unfixed-stereocenter flag on SMILES import** (carried from Phase 3). RDKit's ETKDG picks
      an enantiomer arbitrarily for a SMILES with no stereo descriptors — a *silent substitution of
      the compound* for stereoselectivity work. Cheap prerequisite for si/re work; land it before
      Stage C.

---

### Stage A — Scan input generation from a picked coordinate (spine, part 1)

- [x] **A1 — scan-coordinate emit (pure + Rust golden + real ORCA; no manual gate).**
      `ScanCoordinate` (kind B/A/D, atoms [2|3|4], start/end as exact user text, npoints int),
      0-based app index space (same as `Constraint`). `emit_scan_block` in
      `orcastudio-core/src/emit.rs` (sibling of `emit_constraints_block`, same `to_orca_index`),
      TS mirror `scanBlock` in a new `src/scene/scan.ts` — **byte-identical Rust/TS pair**
      (ADR-016). `injectScan` **composes into the existing `%geom`** (Scan + Constraints as sibling
      sub-blocks under one `end…end`), never a second `%geom`. `parseScanBlock`/`inspectScanBlock`
      (read-back for A2). `! Opt`-requirement guard (else silent single-point — measured).
      Verified by a real app-generated ethane C–C scan (mirrors 3.3): `.relaxscanact.dat` has
      npoints rows + `ORCA TERMINATED NORMALLY`.
- [x] **A2 — Scan panel + define-coordinate-from-selection (UI → manual gate).** Pick 2/3/4 atoms
      via existing `selection`/`measure` → a Scan panel that is a **view over the input text**
      (mirror `ConstraintPanel`): start/end/npoints inputs → `injectScan`. Run-guard surfaced
      (no measured opt keyword → loud, blocks Create & Run, like the constraint range-check).
      **Code + tests complete** (`ScanPanel.tsx`, `scanFromSelection`, `hasOptKeyword` broadened to
      the measured set `{opt, optts, tightopt, verytightopt, looseopt}` — probe recorded in
      `wiki/orca/scan.md`; three negative controls green). **Manual gate (author) PASSED** — g1–g4
      in the real Tauri window.

**Stage A done when:** the author picks an approach coordinate, sets start/end/steps, generates a
relaxed-scan input, and runs it — no hand-editing of `%geom`. *(A1 ✅; A2 ✅ — author g1–g4 gate
passed. **Stage A complete.**)*

- [x] **Stage 4a — two-coordinate (2D) relaxed surface scan INPUT.** A `Scan` block holds 1..N
      coordinates → a native nested N₁×N₂ relaxed grid, so a **concerted reaction (Diels-Alder)** is
      mapped as a 2D PES (the Diels-Alder unblock). Probe-verified shape (rule #10, real XTB run: two
      `B` lines in one `Scan`, `end`/`end`, `output.out` = "There are 2 parameter to be scanned").
      Frontend scene only: `injectScan`/`scanBlock`/`scanSubBlock` widened to a coordinate **list**
      (1-coord byte-identical; the single-`%geom` invariant holds — geomBlock **unchanged**, a Scan
      `end` is never the `%geom` end, pinned by a bite), a new N-aware `parseScanCoordinates`, and
      `ScanPanel` gains an optional 2nd bond coordinate + the N₁×N₂ point-count readout. 0-based indices
      verbatim; the coordinate list ORDER is the grid's outer→inner axis order (load-bearing for 4b).
      `src/scene/scan.ts` (+6 vitest bites), `ScanPanel.tsx`. No backend/run/migration; the Rust twin
      `emit_scan_block` stays 1-coord golden-only (frontend owns the 2D emit; divergence documented).
      `wiki/orca/scan.md`. **Next (Stage 4b):** parse the N₁×N₂ act table → a heatmap + an
      OptTS-from-a-grid-saddle handoff (the `.dat`/point-file layout is **pinned** in `scan.md`:
      act.dat row-major outer=coord1/inner=coord2, scf.dat zeros for XTB, point-file `NNN` ↔ row `NNN`).
- [x] **Stage 4b — 2D PES contour viewer + node→OptTS handoff (the Diels-Alder unblock).** Parse the
      N₁×N₂ `relaxscanact.dat` into a grid (`parseScanSurface2d`, row-major OUTER=coord1/INNER=coord2;
      `nodeRow(i1,i2)=i1*N2+i2+1` = point-file NNN = `geometries[row-1]` — the identity seam, pinned by a
      bite against the REAL 10×10 Diels-Alder fixture). **Measured (rule #10):** `read_scan_geometries`
      returns None for a 2D scan (gated on `results.scan`=None — the B1 monotone guard rejects the 3-col
      .dat; the 10×10 job is `completed`, no results row). So a **file-gated sibling `read_scan_surface`**
      returns `{dat_text, geometries}`, and the **B1 reader stands down** on a 3-col .dat (`Ok(None)`, not
      malformed — a good 2D scan finishes clean; the 2-col 1D guard is unchanged). Neither touches
      `read_scan_geometries`. `ScanSurface2dPanel` (routed when `parseScanCoordinates===2`, a **branch** —
      1D → ScanProfilePanel unchanged) draws a filled contour via the isolated `ContourPlot.tsx`
      (`plotly.js-cartesian-dist-min` — SVG, not WebGL; recharts has no contour), **no auto-pick** (global
      max is a stepwise corner), a **count-assert** gates the handoff off a partial run, clickable nodes →
      the **verbatim OptTS handoff** (2b group picker rides along). +3 cargo + 6 vitest bites; tsc + vite
      build pass. **Runtime plotly render = the m0 live gate** (`ContourPlot` isolates the d3 fallback). No
      change to `read_scan_geometries` / `create_optts_job` / `buildOptTSInput` / the 1D panel; no migration.
      `modules/scan-surface-2d.md`. **The Diels-Alder concerted-TS validation is now unblocked.**
      **Handoff fix (m2):** the contour click now **snaps to the nearest grid node** (`nearestIndex`,
      x=coord2/y=coord1, not swapped) — the whole surface is clickable; the earlier marker-only hit-test
      silently dropped any click that wasn't pixel-exact on a node. `src/scan/ContourPlot.tsx` +
      `nearestIndex.ts` (+6 vitest); no panel/handoff/parser change.
      **Parse fix (2026-08-15):** a 2D scan was reaching `ParseFailed("relaxscan: … no scan profile
      parsed")` even though it completed and its contour rendered — `parse_and_store_scan`'s `Ok(None)`
      arm treated the B1 reader's (correct) 3-column stand-down as a failure. Now `Ok(None)` (present
      `.dat` + 1D reader stood down = **2D**) → `ParsedResults::from_2d_scan()` (`scan: None`, surface via
      `read_scan_surface`) → `parsed`; `Ok(Some)` (1D) and `Err` (malformed → ParseFailed) unchanged.
      +3 cargo bites (real 10×10 DA `.dat` fixture; the 2D bite verified red on the old arm); no
      migration; B1 reader / routing / `read_scan_surface` untouched. `orca/parse-sources.md`.

### Stage B — Scan output parser + single energy profile (spine, part 2)

- [x] **B1 — scan reader (Rust, over structured artifacts).** `src-tauri/src/parse/relaxscan.rs`
      over `.relaxscanact.dat`/`.relaxscanscf.dat` (2 cols coordinate Å + energy Eh, measured 3.3),
      artifact-reader template + post-conditions (act/scf same N + identical coordinate column, N≥2,
      energies finite, coordinate strictly monotone). **The coordinate's Å is confirmed per-read** by
      a geometry cross-check vs each `input.NNN.xyz` (rule #11; Bohr fails ≈1.889×) — the load-bearing
      post-condition. `act`/`scf` both stored, labelled, never conflated. Wired into `results.rs`
      (`ParsedResults.scan`, `data_json`, `parser_version` 3→4). Three negative controls green on real
      ethane fixtures. No manual gate (Rust reader).
      **B1 fix (scan jobs parse profile-only)** — the B2 manual gate caught a real bug: the full
      `parse_and_store` on a completed scan failed the single-structure `property.rs` geometry
      post-condition (first `$Geometry` = scan point 1, not the input — a false-Bohr `0.056 Å`). A
      multi-point scan `.property.txt` does not fit the single-structure readers, so `parse_and_store`
      now routes a scan (detected by `input.relaxscanact.dat`) to **profile-only**: parse the profile,
      skip property/`_trj`/hess/mo, header energy + final geometry from the profile's last point. No
      tolerance loosened; the units guard is the profile's coordinate cross-check. Full-pipeline test
      on the real `scan-ethane-cc/` dir (RED→GREEN) closes the test gap. See
      `wiki/debugging/015-scan-property-post-condition.md`.
- [x] **B2 — energy-profile view (React → manual gate).** Reaction coordinate (Å) vs **ΔE kcal/mol**
      (relative, labelled reference: point 1 / minimum; `act`/`scf` both, labelled). recharts +
      `useContainerWidth`; click a scan point → app-owned index → load `input.NNN.xyz` of that point
      into the viewer (one frame, ADR-011), element-order checked at the boundary. Maximum marked
      **"approximate TS (scan maximum)"** — a ΔE‡ estimate, never the TS / ΔG‡. New Rust command
      `read_scan_geometries` (reads point files, writes nothing). **Code + tests complete**
      (`ScanProfilePanel` + `scanProfile.ts`; three negative controls green; `read_scan_geometries`
      read-only; cargo tests green). Two fixes landed against the manual gate before it passed:
      **B1 fix** (scan jobs parse profile-only — `debugging/015`) and **B2 fix** (recharts-v3
      chart-click via a shared, tested `resolveClickedIndex` — `debugging/016`). **Manual gate
      (author) PASSED** — h1–h4 in the real window.

**Stage B done when:** run a scan → see the profile → click the maximum → see that geometry. The
single-pathway relaxed scan is fully usable end-to-end. *(B1 ✅; B2 ✅ — author h1–h4 gate passed.
**Stage B complete.**)*

### Stage C — Reaction as a first-class object + comparative ΔΔE‡ (data model earns its place here)

- [x] **C1 — data model (migration v13).** `reactions` + `pathways` tables + a **nullable
      `jobs.pathway_id` only** (migration v13, guarded like v10/v11). **Normalized deviation from
      ADR-007's both-FKs sketch:** a job carries `pathway_id` only; its reaction is derived by
      joining `pathways` — no `reaction_id` on jobs (one source of truth). `reaction_centers` is
      **not** built here (it belongs with the reaction-center editor, later); a pathway stays lean
      (`{ id, reaction_id, label }` — no coordinate/method/profile; C2 reads those from the job).
      **Jobs-survive invariant:** deleting a reaction/pathway nulls the attached jobs' `pathway_id`
      and never deletes a job (enforced in the Rust commands; app-level referential integrity, this
      DB leaves SQLite FK enforcement off). Nullable FK = standalone jobs (`pathway_id = NULL`, every
      job today) fully functional and unchanged. Commands: `create_reaction`/`list_reactions`/
      `rename_reaction`/`delete_reaction`, `create_pathway`/`list_pathways`/`delete_pathway`,
      `attach_job_to_pathway`/`detach_job_from_pathway`. Four cargo controls green (migration
      preservation; delete-keeps-jobs, bite-verified; referential integrity; standalone-unaffected).
      **No manual gate** (schema + Rust). See ADR-007 amendment + `modules/tauri-core.md`.
- [x] **C2a — reaction/pathway management UI.** `ReactionsScreen.tsx` (new "Reactions" tab): create a
      reaction, attach unattached completed **scan jobs** as labelled pathways, detach, rename, delete
      — a thin view over the C1 commands (no energy/coordinate/ΔΔE‡ logic). The picker marks/warns
      scan vs non-scan via `isScanJob` (attach stays permissive — C1). **Jobs-survive made visible:**
      every delete/detach only un-groups (Tauri-dialog `confirm` copy says so; a pathway's job title
      opens the still-standalone job). Exposes `jobs.pathway_id` on the `Job` model (14th column) so
      the UI maps pathway→job (one source of truth; survives reload). Extracted logic
      (`src/reactions/pathway.ts`) unit-tested: **C-scan-detection** (bite-verified) + **C-empty-label**.
      `tsc` 0, `vitest` 638 (+6), `vite build` clean, `cargo` 207 (Job column additive). **Manual gate
      (author) PASSED** — m1–m4 in the real window (plus an attach-form overflow fix: `flexWrap: wrap` +
      `minWidth: 0` on the select field so Attach stays inside the card). **Stage C2a complete.** See
      `modules/reactions-ui.md`.
- [x] **C2b-1 — comparative overlay + ΔΔE‡ (reference-free).** A "Compare" view in the reaction detail
      (shown when ≥ 2 pathways carry a scan profile; < 2 → a clear empty state). Overlays the pathways'
      profiles on one recharts chart on a **shared zero** (global minimum), one colour + legend label
      each (explicit width, no `ResponsiveContainer`). Per-pathway **intrinsic barrier** = E(max) −
      E(scan min); **ΔΔE‡** = E(max_A) − E(max_B), **reference-free** (ADR-018). The **comparability
      guard** (`reactions/compare.ts`) parses the `!`-line method signature (+ `%cpcm smd true`) and the
      scan coordinate; on a method/coordinate mismatch it **shows the curves but replaces ΔΔE‡ with the
      reason** — never a faked number. Maxima labelled **approximate TS (screening)**; a note that
      absolute barriers need a reactant reference (C2b-2). Pure logic unit-tested: **C-symmetry-zero**
      (ΔΔE‡ ≈ 0 on identical/mirror profiles), **C-guard-refuses** (method/coordinate mismatch →
      reason), **C-intrinsic** (both bite-verified). **Code + tests complete**: `tsc` 0, `vitest` 650
      (+12), `vite build` clean, `cargo` 207 unaffected. **Manual gate (author) PENDING** — c1–c4 in the
      real window (incl. the symmetry ≈ 0 sanity); C2b-1 closes when it passes. See `modules/reactions-ui.md`.
- [x] **C2b-2 — reactant reference + absolute barriers.** Split into a data half and a UI half (both done):
  - [x] **C2b-2a — reference jobs (data touch).** `reaction_reference_jobs` (migration **v14**) + the
        Rust commands `add_reference_job`/`remove_reference_job`/`list_reference_jobs`/
        `reaction_reference_energy` — the last computing `E(ref) = Σ` on demand from parsed results with
        **honest-or-absent** semantics (incomplete → `None`, jobs listed). Jobs-survive extended to
        `delete_reaction`; no `delete_job` exists yet (noted future integrity point). Four cargo controls,
        incomplete-not-summed + delete-keeps-jobs bite-verified. **No manual gate** (cargo-verifiable).
  - [x] **C2b-2b — absolute barriers in the overlay.** *(r1–r4 manual gate PASSED live 2026-08-09 —
        author, real Tauri window, on the Menshutkin SN2: methylamine + ethyl iodide, DMF/SMD — after
        the four gate-surfaced defect fixes below landed.)* The reference-management UI
        (`ReferenceJobsSection`: add/remove reactant jobs, jobs-survive like C1) + a **"separated
        reactants" zero** option in the overlay + the **absolute** barrier E(max) − Σ E(reference jobs)
        as a barriers-table column. Guard extended: `referenceComparable` refuses the number on a
        reference-vs-pathway method mismatch; honest-or-absent refuses it when E(ref) is incomplete
        (shows the reason, never a partial sum). Pure logic (`absoluteBarrierKcal`,
        `referenceComparable`, `absoluteBarrierCell`) unit-tested in `compare.ts`; controls
        C-absolute-barrier / C-ref-method-mismatch / C-incomplete-no-number, the last two bite-verified.
        **Manual gate (r1–r4).**
      - **Gate-driven fix landed 2026-08-09** (the r1–r4 gate on a real single-pathway exothermic SN2 —
        Menshutkin, DMF/SMD — surfaced two overlay defects; both fixed, C2b-2b stays open until r1–r4
        passes on top): **(1)** the per-pathway barriers (intrinsic + absolute) now render at **≥ 1
        pathway** (was gated behind ≥ 2 with ΔΔE‡ — a single-pathway reaction's absolute barrier, the
        point of C2b-2b, was unreachable); ΔΔE‡ still needs ≥ 2 (a note at 1, never a NaN). **(2)** the
        intrinsic barrier is measured from the **reactant-side** minimum (`points[0..argmax]`), not the
        global scan minimum — for an exothermic scan past the barrier the global min is the product,
        which gave the reverse barrier (~30 vs the forward ~7.87 kcal/mol). Pure fix in
        `compare.ts` (`reactantSideMinEh`); exothermic headline test pins the forward value.
      - **Guard-completeness fix landed 2026-08-09** (r1 gate, same real LooseOpt scan): the
        comparability `NON_METHOD` drop-set was missing `LOOSEOPT`/`NORMALOPT` (beside the present
        `TIGHTOPT`/`VERYTIGHTOPT`), so a `! … LooseOpt` scan vs `! … Opt` references spuriously refused
        as "method differs" and the absolute barrier was withheld. Added both, completing the
        {Loose,Normal,Tight,VeryTight}Opt convergence-preset family; a real functional/basis difference
        still refuses (bite test). Pure fix in `compare.ts`.
      - **Stoichiometry guard landed 2026-08-09** (r2 gate — the most serious defect): the absolute
        barrier E(max) − Σ E(ref) had **no composition/charge check**, so a wrong reference set produced
        confident garbage — dropping one of the two SN2 references (EtI alone, 8 atoms) subtracted it
        from the 15-atom E(max) and displayed **−60127 kcal/mol** (≈ −E(methylamine)). New pure
        `referenceStoichiometryOk` (reuses `sceneFromOrcaInput`, NOT a regex) refuses unless Σ(reference
        atoms + charge) = the reacting complex's; both valid shapes pass (two-reactant sum OR a single
        whole-complex reference). Honest-or-absent restored (refuse with a reason, never a number).
      - **r1–r4 PASSED 2026-08-09** on the Menshutkin SN2 after all four fixes. The gate surfaced four
        hidden-assumption defects — all invisible to the prior endothermic/symmetric fixtures — and each
        was fixed before it passed: **(i)** intrinsic used the GLOBAL scan min → the reverse barrier on
        an exothermic scan; fixed to the reactant-side min (`9ea3ace`); **(ii)** per-pathway barriers
        were gated behind ≥ 2 pathways → a single-pathway absolute barrier was unreachable; decoupled to
        render at ≥ 1 (ΔΔE‡ still ≥ 2) (`9ea3ace`); **(iii)** `NON_METHOD` missed `LooseOpt`/`NormalOpt`
        → the comparability guard spuriously refused the absolute barrier under a LooseOpt scan;
        Opt-preset family completed (`2ed1473`); **(iv)** no stoichiometry guard → a composition-
        mismatched reference produced confident garbage (−60127 kcal/mol) instead of an honest refusal;
        composition + charge balance guard added (`39b39e7`). **Screening result** (approximate-TS ΔE‡
        on the relaxed surface, **not** ΔG‡ — a located TS + Freq is Stage E): intrinsic ≈ **+7.87
        kcal/mol**, absolute vs separated reactants ≈ **+6.23 kcal/mol**. **C2b-1's c1–c4** (ΔΔE‡) stays
        **PENDING** — it needs a **two-pathway (si/re) stereochemical** case, which this SN2 does not
        provide.
      *Ratified 2026-08-07 ([ADR-018](wiki/architecture/adr-018-reaction-energy-reference.md)
      + [chemistry/reaction-barriers.md](wiki/chemistry/reaction-barriers.md)):* a relaxed scan yields
      **three barriers** — **ΔΔE‡** (si/re) is **reference-free** (the shared reactant reference cancels),
      **intrinsic** = E(max) − reactant-side minimum (RC captured for free when the scan starts far
      enough; reactant-side, not global — corrected 2026-08-09, see the gate-driven fix above), and
      **absolute vs separated reactants** = E(max) − Σ E(reactant jobs). So C2b **ships ΔΔE‡ + intrinsic
      barriers with the reactant reference OPTIONAL** (no reference → a note that absolute barriers need
      one). The reference is a **summed, optional list of reference-job references** — `reaction_reference_jobs`
      (reaction_id, job_id), **migration v14 when this data touch lands** — normalized and jobs-survive
      like C1 (not a single FK, not a cached scalar). The comparability guard extends to the reference
      jobs (shared method/basis/dispersion/solvation; SMD-not-ALPB for the ionic BH₄⁻). Full experimental
      ΔG‡ comparison (OptTS+Freq+thermochemistry, association entropy, standard state) is **Stage E+**.

**Stage C done when (= mission "done-when"):** author defines si vs re facial attack on a ketone,
runs two native scans, and sees two profiles side by side with ΔΔE‡ — a computational
stereoselectivity screen. *(C2b-1 code delivers exactly this overlay + ΔΔE‡; C2b-2b adds the reactant
reference + absolute barriers vs separated reactants on top. **Phase 4.5 ΔΔE‡ story code-complete** —
screening ΔΔE‡ + intrinsic + absolute-vs-separated-reactants barriers — pending the author's c1–c4 and
r1–r4 manual gates. Next per the ratified reorder: CREST probe → Stage D → E/F for ΔG‡.)*

### Stage D — Conformer → reaction-center scientific-rigor layer

- [x] Boltzmann-weight the GOAT ensemble (primitive from 2.5.1) + **re-optimise the lowest 3–4 at
      DFT** → build reaction centers on those (ADR-007: mandatory for valid science). Upgrades the
      inputs to Stages A–C so ΔΔE‡ is defensible, not merely mechanically produced. No new probe
      (GOAT measured); the DFT re-opt orchestration is the new code.
      **D1 landed (2026-08-08):** Boltzmann populations + cumulative column in the ensemble panel
      (`boltzmannWeights`, xTB/GFN2-level, 298.15 K, derived-not-stored) — the cumulative is the
      k-selection signal.
      **D2a landed (2026-08-08):** DFT re-opt fan-out **CREATE side** — migration v15 (two nullable
      `jobs` FKs `source_ensemble_job_id`/`source_conformer_index`, no table), the pure charge-safe
      `buildReoptInput` (`src/scene/reopt.ts`, reuses `buildOrcaInput`; the anion `* xyz -1 1`
      footgun guarded by a rule-#9 post-condition), the "Re-optimize top-k at DFT" trigger UI
      (k + cumulative-%, method, Opt+Freq/Opt-only mode, SMD toggle), and `create_reopt_job` (queued
      children). SMD emit verified real via a rule-#10 determiner run (`wiki/orca/solvation.md`).
      Manual gate on real BH₄⁻ anion (`-1 1` carried) + real k=3 fan-out.
      **D2b landed (2026-08-08):** the READ/aggregate side — `read_conformer_reoptimization` (derived
      set by GROUP BY source_ensemble_job_id, LEFT JOIN results — never drops a child), **mode
      auto-detect** (ΔG iff every child ran Freq, else ΔE, else mixed), element-list post-condition,
      and `aggregateReopt` (`src/scene/reopt-aggregate.ts`, reuses `boltzmannWeights`) with
      **honest-or-absent** (running/failed/saddle/no-G excluded + listed with reason) + xTB-vs-DFT
      re-ranking over the same subset; comparison UI on the GOAT JobDetail (provisional banner,
      ΔG/ΔE label, reordering highlight). Manual gate on real butane DFT (r2SCAN-3c Opt+Freq G).
      **D3 landed (2026-08-08) — Stage D COMPLETE:** (1) "Use best (DFT)" carries a re-opt child's
      parsed FINAL DFT geometry (`results.final_geometry`) downstream via the existing
      conformer-substitution path (the atom count/element-order refusal is the post-condition),
      op-log records `level: "DFT"` + method; (2) caption scope-fix — split `reordered` into tie-aware
      `minimumChanged` (strong "wrong minimum") vs `dismissedRoseToTop` (minimum held, a dismissed
      conformer rose to a DFT co-minimum) so the claim matches what happened. Real butane gate:
      minimum held, conf #3 (xTB rank 3) rose to DFT co-minimum; DFT geometry ≠ xTB frame.
      xTB- vs DFT-level populations sit in labelled columns, never conflated. **Next (separate unit):**
      the C2b-2b reference convergence (reactions domain — not part of Stage D).

### Stage E — Transition-state methods (each probe-first, rule #10)

- [~] **OptTS** (`! OptTS`) — probe (block, artifacts, cost) → then the scan-max → OptTS → Freq →
      one imaginary → **IRC** connectivity check → ΔG‡ pipeline (the *application* of these methods
      in the scan spine — the natural continuation of Stage B's "click the maximum").
      *Seam ready (2026-08-09):* the scan-max geometry is now **exportable** from the scan-profile
      panel (default = approx-TS max; `scanPointExportXyz`, `debugging/018`) — the OptTS-refine seed
      the E1 child job reuses.
  - [x] **E1a — OptTS create side landed as a SOURCE-AGNOSTIC engine** (2026-08-09, ADR-020):
        `buildOptTSInput` (pure, charge-safe, method+solvation inherited, no Scan/opt leak) +
        `create_optts_job` (generic `source_job_id`, joins the source's pathway, no lineage column),
        wired to the scan maximum's "Refine with OptTS (Stage E)" button. Probe run recorded:
        `wiki/orca/optts.md` (Menshutkin SN2, one imaginary −385.31 cm⁻¹). The engine is generic by
        construction so **E3's NEB entry point reuses it unchanged**. Manual gate m1–m3 pending.
  - [x] **E1b — consume the located TS** (2026-08-09, ADR-018 amended): a pathway's located TS (an
        OptTS child parsed with Freq → G) yields a real **ΔG‡ = G(TS) − ΣG(ref)** + a located ΔE‡ in
        the compare view, and **ΔΔG‡ = G(TS_A) − G(TS_B)** (reference-free, standard-state cancels) as
        the two-face headline; the "approximate TS" label is retired where a TS exists. Honest-or-absent:
        a missing G anywhere (TS or any reference lacks Freq) → ΔG‡ refused with a named reason, never a
        partial sum; raw ORCA G, the 1 atm→1 M correction named not auto-applied (Fork A). ΣG on the same
        discipline as Σ E. Pure fns + tests: `compare.ts`; ΣG partial-is-None: `reactions.rs`. **Live
        gate:** g1/g2 pass on the Menshutkin TS; g3 (ΔΔG‡) unit-tested now, awaits a real 2-face si/re case.
  - [x] **E2 — connectivity check (displaced-endpoint method)** (2026-08-10): the located TS is
        displaced ±δ along its single imaginary mode (δ=0.5 Å measured) into TWO plain-Opt children
        (`buildConnectivityChildren` → `buildReoptInput({freq:false})`, method/solvation/charge
        inherited + asserted; the app generates BOTH geometries, no manual mix-up). When both relax,
        `connectivityVerdict` reports whether they reached two distinct basins (rotation/translation-
        invariant max-interatomic-distance metric — no Kabsch), and `reactionCoordinateChanges` shows
        each endpoint's key bond distances so the chemist reads reactant vs product. Children created
        via the GENERIC `create_optts_job` path (source = TS job, join its pathway) — reused unchanged
        by E3's NEB. Validated on the real MeNH₂+EtI TS (forward → product, backward → reactant).
        `wiki/orca/connectivity.md`. Honest-pending until both parse. Manual gate m1–m3 pending.
  - [x] **F3 — OptTS-origin reaction study landed** (2026-08-15): a THIRD pathway origin (alongside
        scan B1 / NEB N4) — a study built FROM a located TS + its two E2 connectivity children, giving
        a **located ΔE‡/ΔG‡ vs the user-designated reactant basin** (an associated complex, NOT
        separated fragments — labelled so on the number). Pure `optTsStudy` (`reactions/compare.ts`,
        reuses `locatedBarrierEKcal`/`deltaGDoubleDaggerKcal`, reactant ref = a Σ of one; +4 bites);
        `ComparePathway.origin` explicit discriminator + a **sibling `OptTsStudyView`** (scan/NEB
        overlay byte-identical); seed **"Study from this OptTS"** (`ConnectivityPanel`) creates a fresh
        isolated reaction, attaches TS + both children, adds the designated reactant (higher-energy
        hint default, swappable) as the reference — **no new command, no migration, no role table**.
        ΔG‡ honest-or-absent (children are plain Opt → re-run the reactant with Freq for ΔG‡). The DA
        workflow (2D scan → OptTS → connectivity → study) is now a first-class reaction study.
        vitest +4, no cargo. `chemistry/reaction-barriers.md` §"Барʼєр 5", `modules/reactions-ui.md`.
  - [x] **F3+1 — standalone OptTS TS → ABSOLUTE located ΔE‡/ΔG‡ vs separated reactants** (2026-08-15):
        a FOURTH `ComparePathway.origin` (`"located-ts"`) — a standalone OptTS TS attached directly to a
        reaction (no scan/NEB, no children) shows its absolute located barrier vs the reaction's
        **separated-reactant** references (Σ E(ref)/Σ G(ref)) — the **benchmark** number (literature
        reports vs separated reactants). Distinct from F3's connectivity-**basin** barrier; both
        labelled. **Probe-confirmed:** `reaction_reference_energy` already sums Σ G(ref) honest-absent
        (`Sum<Option>`) → ΔG‡ vs refs live when refs have Freq, else absent — no Σ G machinery. Pure
        `locatedTsBarrierVsRefs` reuses the located converters (+3 bites); attach recognises
        `isLocatedTsInput` ("✓ located TS", reuses `create_pathway`/`attach_job_to_pathway`); rendered
        in the **existing** located-TS ΔΔ table (not the overlay chart — an additive `origin` split in
        CompareView; scan/NEB/F3 byte-identical). +3 vitest, **no cargo, no migration**. This is the
        literature-comparison barrier (m1: Diels-Alder ethylene+butadiene vs Σ = −234.778).
  - [x] **F4 — SP on an OptTS geometry as the TS arm → high-accuracy ΔE‡ (CCSD(T)//DFT)** (2026-08-26):
        a FIFTH energy source for a `located-ts` TS arm — a standalone **single-point (SPE)** on an OptTS
        geometry (cheap DFT geometry, accurate SP energy). The SP electronic energy replaces the OptTS's
        own for the TS-arm ΔE‡ vs the separated-reactant refs; same `origin: "located-ts"`, same located
        ΔΔ table, same `locatedBarrierEKcal`. Honest differences: **ΔG‡ structurally absent** (an SP has
        no Freq — the builder `locatedTsBarrierFromSp(spEnergyEh, sumEEh)` takes **only** `sumEEh`,
        `deltaGKcal` a typed `null`, never 0) and the "(SP energy)" label. **Geometry provenance shown,
        not enforced (Variant B):** the SP's `final_geometry` is bit-matched **at render (no migration)**
        with `geometryMatchesFinal` (the carry-forward guard, reused) against every OptTS in the reaction
        → "on “`<OptTS>`” geometry ✓" (job name shown) / "⚠ matches no OptTS here", as **visible text on
        the barrier**. Method-comparability reuses `referenceComparable` (a DLPNO arm vs r2SCAN-3c refs
        withholds the number). `isSinglePoint` = a soft picker hint ("✓ SP → TS arm"), not a gate. +5
        vitest (931), **no cargo, no migration**. Scan/NEB/F3/OptTS-native-TS-arm unchanged. **Follow-up:
        composite ΔG‡** (SP electronic + OptTS thermal correction: G ≈ E_SP + (G_OptTS − E_OptTS)).
  - [x] **F5 — composite ΔG‡ (DLPNO//r²SCAN-3c): high-level E + low-level thermal, three tiers on one
        geometry** (2026-08-26): the CCSD(T)//DFT+thermal benchmark barrier on the SP TS arm —
        `ΔG‡ = ΔE‡_high(DLPNO SP) + Δ(G−E)`, each `(G−E)` from an r²SCAN-3c OptFreq, per-species
        `G = E_high + (G−E)_low`. Computed ONLY when the **three-tier one-geometry invariant** holds per
        species (`compositeGuardTier`): tier 1a OptFreq `converged === true` (`null`→blocked, the
        post-GOAT lesson); tier 1b `imaginary_count === 1` TS / `0` reactant (2-imaginary "TS" → reject,
        the DA seed-Hessian lesson); tier 2 `geometryMatchesFinal(sp, optFreq)`. Absent-with-named-reason
        (species/tier) otherwise; never partial. `buildCompositeGibbs` pairs each species' SP to its
        OptFreq thermal **by geometry** from all parsed Freq jobs — zero → absent (named), multiple → the
        first + a `note` (never silent). **Verifiable-vs-disclosed split:** the tiers are enforced; the
        `//`-validity limit (r²SCAN-3c stationary point ≈ DLPNO minimum, uncheckable without a CCSD(T)
        gradient) is a **disclosed caveat VISIBLE on the number** + the standard-state caveat. Rendered
        only inside the non-`locatedReason` branch (a mixed-method reference withholds it too, same
        `referenceComparable` gate). Naming ≠ the "energy: actual (composite)" dropdown. +6 vitest (943),
        **no cargo, no migration**; reuses `geometryMatchesFinal` + the verdict + `thermochemistry`.
        **Next:** the publication energy-level diagram (Stage 6.x) consumes these composite barriers.
- [ ] **IRC** (`! IRC`) — the RIGOROUS alternative to E2's displaced-endpoint check: probe → the
      post-condition that a found TS connects the intended reactant/product along the true steepest-
      descent path. A possible later mode; the E2 displaced-endpoint method covers the common case.
- **NEB / NEB-TS / NEB-CI** (`! NEB-TS`) — the alternative path-finder when there is no clean scan
  coordinate (the concerted case). Probe-first (rule #10), decomposed:
  - [x] **E3a-1 — NEB-TS core** (2026-08-10): `buildNebInput(reactantInput, reactantGeom, productGeom)`
        (the `buildOptTSInput` sibling — inherit+assert charge/method, multi-line `%neb`, the HARD
        same-order guard) → the two-file Rust child `create_neb_job` (product.xyz as an `aux_files_json`
        image materialized at run, v17; generic pathway attach) → the sixth band reader `parse/neb.rs`
        (`.NEB.log`/`.final.interp`/`_NEB-TS_converged.xyz`; Bohr→Å; absolute vs relative energies kept
        apart; post-conditions). Wired into `results.rs` (`ParsedResults.neb`) + a minimal `NebSetupPanel`.
        **Probe recovered the KNOWN Menshutkin TS** (N···C 2.353 / C···I 2.594, Δ 0.002 vs OptTS) from the
        two endpoints alone, 24 iterations, CI #5, ≈12 min. `wiki/orca/neb.md`. Manual gate m1–m3 pending.
  - [x] **E3a-2 — the band viewer + Refine-with-OptTS** (2026-08-10): the per-iteration ΔE / MEP
        energy-profile viewer (`reactions/NebBandPanel.tsx` + pure `reactions/nebBand.ts`, recharts over
        `ParsedResults.neb.iterations` / `.mep`; the `TrajectoryPlayer` transport idiom for the iteration
        slider; climbing image marked; barrier-convergence line) and a "Refine TS with OptTS" action
        seeding the **generic** `create_optts_job` from the converged `neb.ts_geometry` via
        `buildOptTSInput` (charge inherit+assert; the source-agnostic engine's second entry point,
        ADR-020) — closing NEB → located TS → ΔG‡ (E1b) with no new code. The absolute (`.NEB.log`) vs
        relative (`.final.interp`) energies are reconciled in `iterationSeries` (each iteration
        relativized to its own image-0), never plotted as one absolute quantity (rule #11). **Stage E3a
        (NEB) COMPLETE.** Manual gate m1–m3 pending.
  - [x] **E3b — Form bond / Break bond in the edit mode** (2026-08-10): derive a product geometry FROM a
        reactant by geometric bond-editing — `planFormBond`/`planBreakBond` (`src/scene/bond-edit.ts`)
        = `planEdit(op="distance")` with a covalent-radius target (`covalent-radii.ts`, Cordero: form =
        rA+rB so perception draws the bond; break = ×2 past the perception window). Buttons in
        `EditPanel` (two-atom distance edit) drive the **existing** preview→apply path; Apply goes
        through `replaceFragmentAtoms` (count+order invariant, ADR-008), so the derived product keeps the
        reactant's atom order — the NEB same-order assert accepts `(reactant, derived product)` with **no
        new stored connectivity / lineage** (geometric-only; perception follows the distance). Closes the
        product-derivation → NEB loop for a new reaction. **Stage E (NEB + bond-editing) COMPLETE.**
        Manual gate m1–m3 pending.
  - [x] **OptTS method override landed** (2026-08-15, Phase 4.7) — a scan→OptTS refine can now run at a
        **chosen** level, not only the inherited source method. Fixes the **XTB scan → XTB OptTS** trap
        (the XTB Diels-Alder seed can now be refined at DFT). `buildOptTSInput`'s `OptTSOptions` gains
        `methodState?: MethodSlice` built through `buildOrcaInput`'s family logic (a DFT override keeps
        its **paired** RI aux — never flattened); default = **inherit = pass nothing**, byte-identical to
        before (snapshot bite). Reusable `<MethodPicker>` extracted from `InputBuilderForm` (no-behaviour-
        change, pinned by the first component test) + `OptTSMethodPicker` mounted at the three
        `buildOptTSInput` sites (1D/2D scan + NEB band); `ConnectivityPanel` excluded (plain-Opt children
        stay at the TS method). +9 vitest; `wiki/modules/method-picker.md`. **m5 DFT-refine convergence =
        the live validation (pending).**
        - [x] **Fix (2026-08-15): picking a method now turns inherit off** — `OptTSMethodPicker` emitted
              with the STALE `inherit` (still true on a pick) → `{}` → the source's method, so m2 picked
              r2SCAN-3c but ran XTB. The pick handler now `setInherit(false)` + `emit(false, next)`;
              +3 vitest bites (`picking_a_family_emits_the_override` verified red on the stale impl).
              Isolated to the picker — engine/site/New Job untouched.
  - [x] **Convergence-status guard landed** (2026-08-15) — a non-converged optimization no longer reads
        as a clean COMPLETED. The DA OptTS exhausted its 50-cycle budget, printed `ORCA TERMINATED
        NORMALLY` + exit 0, and its seed-computed `.hess` mismatched the moved final geometry →
        previously a misleading COMPLETED + `.hess: geometry mismatch` ParseFailed. Now
        `convergence::optimization_verdict(tail)` (two measured markers, `wiki/orca/convergence-status.md`)
        is read **before** `.hess`; on NotConverged the `.hess` is skipped, frequencies suppressed, and
        `ParsedResults.converged: Option<bool>` drives a "did not converge (max cycles)" banner (energy/
        geometry still parsed). No new JobStatus; rule #6 + the OptTS recipe untouched. +4 reader bites
        (real fixtures) + 2 real-data gates. **This unblocks the real question: why r2SCAN-3c OptTS does
        not find the TS from the XTB Diels-Alder seed (a chemistry/seed-quality concern, next).**
  - [x] **Geometry carry-forward resolves to the converged OUTPUT, not the input seed** (2026-08-15,
        `debugging/021`) — the most critical data-corruption fix after the convergence guard. **New
        iteration** seeded a downstream job from the parent's `input_content` (`* xyz` SEED) + `scene_json`
        (creation-time snapshot), NOT its converged output — **silent** (washed out by any downstream
        relaxation, invisible on minima), biting only on **TS single-points** (no relaxation, seed far
        from the saddle) → a wrong barrier on a non-stationary geometry. Confirmed on the real DA OptTS
        `661a60a5`: forming C0–C10 seed **2.364** vs converged **2.289**. Fix (TS-only, no migration):
        pure `src/scene/carryForward.ts` `resolveCarryForwardGeometry` reads `results.final_geometry`
        (same source as the viewer/`finalGeometryXyz`) for a converged opt, else an **honest refusal**
        (scan/NEB/non-converged, reusing `results.converged`); `NewJobScreen` seeds a fresh scene from the
        output (variant a — parent edit log dropped) + a green banner + a `# geometry:` provenance
        comment; the `geometryMatchesFinal` **guard** bit-matches the final frame and rejects the seed
        (the negative control). +8 vitest bites. **Deferred:** a structured `source_geometry_job_id`
        jobs-column + manifest field (needs a migration; the input-comment provenance already makes the
        swap non-silent + exported). **This closes the silent TS-barrier corruption that was poisoning
        the benchmarks.**
  - [x] **Explicit geometry-frame picker at New iteration — default is the optimized output, not the
        seed** (2026-08-26, `debugging/022`) — the SECOND HALF of `021`. `resolveCarryForwardGeometry`
        classified the carry by the convergence **verdict**, but a **post-GOAT `! Opt`** whose
        `OPTIMIZATION RUN DONE` marker sits **beyond the bounded output tail** parses `converged === null`
        → misread as **single-point** → early-return → New iteration silently seeded the **INITIAL**
        geometry again. The verdict answers *stationarity*, not *is-this-an-optimization* (`null` =
        unknown). Fix: pure `iterationFrames(job, results)` keys on **`results.trajectory.frames`** (checked
        BEFORE the verdict) → a frame picker, **default = the LAST (optimized) frame**, geometry sourced
        directly from the trajectory (never `input_content`); the verdict drives the last frame's **label
        only** (`null` → "final frame (optimized output)", no false claim; `false` → "not stationary",
        still selectable). `NewJobScreen` seeds the default **unconditionally** (kills the "maybe override"
        race) + a `<select>` frame picker (re-pick reseeds a real frame) + provenance. Honest edges: a
        `no-trajectory` refusal keeps the seed silently **only** for a genuine single point
        (`isSinglePoint`), else an Opt with an unparsed trajectory is **warned**; scan/NEB keep their
        refusal. +4 vitest bites, **no cargo, no migration**. **Next:** frame choice on ALL derived spawns
        (scan→OptTS / reopt / connectivity / F3 — they already default to `final_geometry` correctly).

### Stage F — Microsolvation (explicit solvent shell), probe-first

- [x] **CREST installed + QCG probed** (2026-08-08, measure-only — `wiki/orca/crest.md`). **CREST
      3.0.2** (`/opt/crest/crest`, GNU static, commit af7eb99). **Rule #2 linkage confirmed:** QCG
      shells out to `/usr/bin/xtb` **6.6.1** (quoted program-call + version banner), `-alpb <solvent>`
      reaches the cluster opt. `-grow` is cheap + clean (benzoic+water 10 s; **BH₄⁻+methanol 8.7 s**).
      **Two blocking findings for the ionic case:** (1) **QCG grows/optimizes the anion cluster as
      NEUTRAL** — `-chrg -1` reaches only the solute preopt; the grow docking + cluster opt run at
      total charge 0 (rule #9 "terminated normally, wrong charge"); (2) **`-ensemble` crashes**
      (reproducible CREGEN segfault; `-enslvl gfn2` → MTD non-convergence). ALPB/GBSA only — **no SMD**
      at this level (that is the later ORCA refinement). **This is a probe, NOT the feature** — Stage F
      stays open below.
- [x] **Design/build Stage F** on the probe — **v1 COMPLETE (2026-08-12)** (F1a–F2; ensemble + quasi-RRHO
      remain a deferred spike). The chosen path (from the probe): take QCG's neutral grown shell as a
      **geometry seed only**, then re-optimize the cluster **in ORCA at the correct charge with SMD**
      (SMD-over-ALPB for ions). Staged:
      - [x] **F1a — grow PARSE + COMPLETION** (2026-08-12). `src-tauri/src/crest.rs`: `CrestCompletion`
        + `classify_crest_completion` (sentinel `CREST terminated normally.` **and** cluster present —
        NOT `normal termination of xtb`, which is xtb stderr CREST does not keep), `parse_crest_energy_comment`
        (CREST `energy:` form, kept apart from ORCA's `E`; +`XyzFile::first_frame_comment`),
        `parse_crest_grow` → `CrestGrowResult { cluster, seed_energy_eh, intended_charge, n_atoms }` —
        the SEED reader: `seed_energy_eh` is xtb-level (never solvated), `intended_charge` from
        `crest.out` (the solute's — nonzero ⇒ wrong-charge seed to warn on later), `Ok(None)` on an
        absent cluster. +5 cargo bites vs real `crest_grow_neutral`/`crest_grow_anion` fixtures.
        `wiki/modules/crest-microsolvation.md`.
      - [x] **F1b — the ephemeral runner** (2026-08-12). `crest.rs`: `CrestRunner` (single-slot mutex +
        cancel) + `crest_grow`/`crest_cancel` commands + `run_crest_in_dir` — a byte-for-byte mirror of
        `XtbRunner` (off-thread starter, isolated dir, killpg cancel, keep-on-genuine-failure). The arg
        vector `build_crest_args` (**always `-grow`, never `-ensemble`/`-keepdir`; `-chrg`/`-uhf` only
        when nonzero**) + `parse_qcg_energy` (display growth table). Emits `crest:done`
        (`CrestGrowDone { result, growth }` — the F1a seed) / `crest:error`. `crest_path` user setting
        (default `/opt/crest/crest`, never bundled). K3: no jobs row, no persistence. +5 cargo bites
        (arg-vector invariants + the real `qcg_energy.dat`). Links F1a → the module `#![allow(dead_code)]`
        is gone.
      - [x] **F1c — the setup form + solvent library + transient panel** (2026-08-12). `src/crest/`:
        `SOLVENT_LIBRARY` (the two probed monomers water/methanol, verbatim geometries),
        `crestSeedNote(intendedCharge)` (ALWAYS-on charge-aware label — nonzero → a loud "grown-neutral,
        seed only, refine at charge C with SMD" warning; neutral → a coarse-seed note), `CrestPanel.tsx`
        (mounted in NewJobScreen's Actions dock beside the xtb pre-opt): solvent select + nsolv +
        **scene-derived charge (ADR-014, no silent 0)** + auto `-fixsolute`, `crest_grow`/`crest_cancel`,
        the transient cluster viewer + growth table + the seed banner reading CREST's OWN parsed
        `intended_charge`. **No persistence** — a disabled "Refine in ORCA (next)" marks the F2 accept
        action. +3 vitest bites. (NOT a persistent job/migration — that reframing is F2, below.)
      - [x] **F2 — the ORCA re-opt handoff** (2026-08-12) — **Stage F v1 COMPLETE**. `src/crest/reopt.ts`
        `buildClusterReoptInput(cluster, charge, multiplicity, { solvent })` — the grown cluster → an
        ORCA `! r2SCAN-3c SMD(<solvent>) Opt Freq` at the **SOLUTE charge** (passed EXPLICITLY — CREST's
        parsed `intended_charge`, never 0/never the cluster's) + the launched multiplicity, with a `#`
        provenance header and a rule-#9 (c,m)+atom-order post-condition. `CrestPanel`'s "Refine in ORCA"
        button → `onRefine` → `NewJobScreen.adoptWholeInput` (into the editor, `pendingNeb` cleared) → the
        normal Create & Run. **K3: no migration, no jobs column** — provenance rides the input comment +
        the job title; the re-opt is a normal ORCA job whose result feeds the existing ΔG machinery.
        +6 vitest bites. The seed (xtb-ALPB) vs the re-opt (real SMD DFT) are clearly different numbers —
        the seed was never the answer.
      - **Deferred spike:** the `-ensemble` path (segfaults at v3.0.2) and QCG **quasi-RRHO**
        thermochemistry (soft on the floppy shell). Not needed for v1 (a single grown cluster → SMD re-opt
        is a defensible solvated point); revisit on demand when conformer-averaged microsolvation matters.

**Phase 4.5 done when:** author defines two stereofacial attacks on a ketone (si vs re), runs two
native ORCA scans, and sees two energy profiles side by side with ΔΔE‡ — a computational
screening of stereoselectivity (Stage C). Stages D–F deepen it toward publication-quality ΔG‡.

---

## Phase 4.7 — Job organization & lifecycle ✅ COMPLETE

**Five units done** (4.7.1 job deletion · 4.7.2 groups data layer · 4.7.3 group navigation UI ·
4.7.4 filter/search · 4.7.5 group export). The Jobs view is a two-pane tree of folders (unlimited nesting,
delete-with-promotion, jobs-survive) with assign-on-create, a frontend search/status filter composed on the
group filter, and a first-class **Export…** action that projects a group onto a readable directory tree.
Disk is never touched by any grouping op, and export only ever READS the canonical dirs (rule #3 preserved).

**Model:** [ADR-019](wiki/architecture/adr-019-job-organization.md) — job groups are a **tree of
metadata in SQLite, never a filesystem hierarchy**. A job keeps its isolated `job_dir` (domain rule
#3) wherever it sits in the tree; moving a job is `UPDATE jobs.group_id`, zero filesystem ops.
Group-delete **promotes** children (never a destructive cascade); jobs orphan to root via
`ON DELETE SET NULL` (jobs-survive). Adjacency list (`parent_id`) at this scale.

- [x] **4.7.1 — job deletion.** DB+files: the row plus, **guarded by `path_is_within(data_dir/jobs)`**
      (rule #9), its isolated `job_dir` (exactly one `remove_dir_all`, best-effort). **Terminal-states-
      only** — a running/queued job is refused ("cancel it first"), no killpg in the delete path (the
      ratified simplification over the original running-guard sketch). FK cleanup in one transaction:
      re-opt children `source_ensemble_job_id`/`source_conformer_index` **NULLed**,
      `reaction_reference_jobs` rows **DELETEd**, `results` removed by **CASCADE** — jobs-survive both
      ways. Negative control proves the RESTRICT FKs bite. No schema change (all FKs exist at v15).
- [x] **4.7.2 — groups schema + model (ADR-019).** Migration **v16** (`groups` adjacency-list table +
      `jobs.group_id ON DELETE SET NULL`; `parent_id` NOT cascade); Rust CRUD (`commands/groups.rs`:
      create / list / rename / move / move_job / delete-with-**promotion**). Two load-bearing rules:
      **cycle guard** on `move_group` (bounded parent-walk refuses a self/descendant reparent) and
      **promotion-to-parent** on `delete_group` (child groups + jobs re-parented to the deleted
      group's parent in one transaction, count conserved, no `job_dir` touched — explicit, NOT the
      `SET NULL` drop-to-root). Both negative controls bite (cycle move errors; raw group-delete trips
      the RESTRICT FK). Zero filesystem access in the module. `modules/groups.md`.
- [x] **4.7.3 — group navigation UI.** A `GroupSidebar` tree (folder metaphor) beside the jobs table
      (two-pane Jobs view); create/rename/**Move-to picker**/delete compose the 4.7.2 commands; **deep
      subtree filter** (a group shows its jobs + all descendants'); "All jobs" / "Ungrouped" roots;
      **assign-on-create** (a new job inherits the active group via `move_job`, NULL if none). One
      `GroupSelection` lifted to `App` drives filter + assign + Move-to exclusion; pure
      `src/groups/tree.ts` (orphan-as-root, cycle-safe descendants, deep filter, self+descendant
      exclusion) vitest-tested. **No drag-and-drop.** Only Rust touch: surfacing `Job.group_id` (no
      command/migration). `modules/groups-ui.md`. Live WebKitGTK render is Anton's eyeball gate.
- [x] **4.7.4 — filter / search over the job list.** A search box (case-insensitive **substring** over
      title OR the `!`-line **method**, parsed client-side) + seven status **chips** + Clear, **local**
      to `JobsScreen`. Composed AFTER the group filter — rendered rows are
      `filterJobsBySearch(filterJobsByGroup(...))`, so search narrows within the selected group's
      subtree (a `search.test.ts` composition test pins it; empty query+status = identity). Three-way
      empty-state ("no jobs yet" / "none in this group" / "none match this filter"). **Frontend-only** —
      no backend/command/SQL, **NOT** the manual's FTS5. `src/groups/search.ts`, `modules/groups-ui.md`.
- [x] **4.7.5 — group export ([ADR-021](wiki/architecture/adr-021-group-export-projection.md)).** A first-class
      **Export…** action **projects** a group + all its sub-groups onto a self-contained, human-readable,
      `created_at`-ordered (`01_hcn-opt`), UUID-traceable directory tree + `manifest.json`. The canonical
      `<UUID>/` dirs and SQLite rows are the source of truth and are **never touched** — projection only: **no
      migration, no new column, no canonical-dir write**. Removes the manual-rename step that silently swapped
      `HCN-opt` ↔ `HNC-opt`. **Pure core** (`commands/export_group.rs`): `slugify` (a title can't escape its
      leaf — `a/b→c`→`a-b-c`), `numbered_prefix` (lexical sort == creation order), `curated_match` (a
      **probe-pinned** scientific-artifact allowlist, rule #10), `build_manifest`. **Wiring**
      (`commands/export.rs`): descendant walk, dir listing, copy, **inverted `path_is_within` guard** (refuse a
      dest inside `data_dir/jobs`), fresh never-clobber dir, **rule-#9 post-condition** (re-read the written
      manifest: each job once / dirs unique+on-disk / uuids resolve). **Honest-or-absent:** curated records
      omitted `.gbw`/`.densities`/cubes in `files.omitted`; a draft job (`job_dir` NULL) gets a manifest entry
      but no dir; `results`/`computed_identity`/`job_type` are null (not fabricated) in v1. Frontend: a per-group
      Curated/Full chooser in `GroupSidebar` → folder picker → toast. **Deferred:** `.zip` packaging, the
      connectivity-based `computed_identity` stamp. `modules/group-export.md`.
  - [x] **Single-job export landed** (2026-08-15) — the sibling of group export for ONE open job. `export_job`
        (+ testable `export_job_conn`) reuses the SAME machinery (`reject_if_in_data_dir`/`path_is_within` guard,
        `fresh_export_dir`, the shared `copy_manifest_job_dirs` loop, `verify_export_postcondition`), minus the
        group tree. Exports to a dir **named after the job** (`{slug(title)}-export/{slug(title)}/`, NO numeric
        prefix) + `manifest.json` via the pure `build_single_job_manifest` (shares `manifest_job_entry`). An
        ungrouped job → `source.group = null` (never fabricated; `ManifestSource` group fields made
        `Option<String>`, group manifests byte-identical). UI: **"Export Folder…"** beside "Open Folder"
        (Curated/Full + path toast). +3 pure bites + 5 integration bites (round-trip, data-dir refused, curated
        omitted, ungrouped-null, draft, NotFound); no migration; group export untouched.
  - [x] **Multi-job selection export landed** (2026-08-26) — the THIRD projection ([ADR-021](wiki/architecture/adr-021-group-export-projection.md)
        amendment): an explicit, possibly **cross-group** set of hand-picked jobs. `export_selection`
        (+ testable `export_selection_conn`) + the pure `build_selection_manifest` reuse the SAME machinery
        (inverted rule-#3 guard, `fresh_export_dir`, `copy_manifest_job_dirs`, `verify_export_postcondition`)
        via the extracted `ordered_manifest_jobs` helper. A selection is **not a group**, so `source.group` is
        **null by design** + a second `SELECTION_NOTE` in the manifest; each job's `group_path` resolves against
        **ALL** groups (`all_group_nodes`), so a cross-group job keeps its full provenance. Empty selection
        refused, ids deduped on ingest, unknown id fails loudly (`NotFound`). UI: a Jobs-view multi-select
        (`selected: Set<string>`, select-all-visible, persists across filters) → "Export selected (N)…". No
        struct/schema/migration change. `modules/group-export.md`, `modules/groups-ui.md`.
- [x] **group-inheritance default (Unit 1).** A result-derived child job — **OptTS** / **NEB-TS** /
      **DFT re-opt** (and connectivity, via OptTS) — **defaults its `group_id` to the source job's current
      group**, stamped verbatim right after the pathway inherit, so a refined child lands in the source's
      folder with zero manual re-filing. Ungrouped source → ungrouped child (never a fabricated root);
      orthogonal to `pathway_id` (ADR-019 Decision 5). Rust-only, no migration/column, no UI — the New Job
      path stays `group_id NULL` at insert. `commands/jobs.rs` (+5 bites). **Next:** the explicit group
      **picker / override** at spawn time (Unit 2). `modules/groups.md`.
- [x] **explicit group picker on New Job (Unit 2a).** A reusable **`<GroupSelect>`** (pure presentational
      controlled `<select>`: existing groups + "(ungrouped)"; the `ROOT_OPTION` sentinel **never escapes** —
      `onChange` emits a clean `string | null`; the two duplicate `ROOT_OPTION` copies in
      `JobsScreen`/`GroupSidebar` consolidated onto its export) mounted in the New Job form. The picker
      **defaults to the active sidebar group and follows it until touched** (a `groupTouched` flag, not a
      naive init), then an explicit pick **wins** (incl. "(ungrouped)"). Assign via
      `resolveGroupAssignment(groupTouched, pickedGroupId)` → `move_job`, across **all three** create paths
      (`create_job` + GOAT + builder `create_neb_job`) — untouched-no-active-group is a NO-OP so it never
      clobbers a NEB-TS's Unit-1 reactant-inherited group. Frontend-only: no Rust/migration/column.
      `src/groups/GroupSelect.tsx` (+11 vitest bites). **Next (Unit 2b):** an override picker at the 4
      derived-spawn sites. `modules/groups-ui.md`.
- [x] **explicit group picker on the derived-spawn sites (Unit 2b) — the explicit picker COMPLETE.** The
      same `<GroupSelect>` mounted at all **four** result-derived spawn sites (Scan `Refine with OptTS`,
      NEB `Refine TS`, Connectivity `Verify` → **both** children, JobDetail `Re-optimize top-k` → **all
      k**), so a refined/re-opt child's destination is overridable at spawn — **seeded from the SOURCE
      job's group**, NOT the active sidebar group (the derived mirror of Unit-1's Rust inherit). Factored
      into a thin `useGroupPicker(seedGroupId)` hook (+ `useJobGroupId` seed fetch) composing the *proven*
      `resolveGroupAssignment` + `move_job`; an untouched picker on an ungrouped source is a no-op (keeps
      the Rust default), an explicit "(ungrouped)" force-moves. Frontend-only: no Rust/command/param/
      migration, `GroupSelect`/`resolveGroupAssignment` reused not forked. `src/groups/useGroupPicker.ts`
      (vitest unchanged — glue over the tested pure core; tsc clean). `modules/groups-ui.md`.
- [x] **job rename in the UI (Unit 3).** A job's **display title** is renamable in place from BOTH the
      Jobs-list row and the job-detail header, via a new **authoritative `rename_job(id, title) -> Job`**
      Rust command: **NotFound-first**, stores the **trimmed** title, and **REFUSES** an empty/whitespace
      result at the Rust boundary (`AppError::Backend` — a frontend guard is bypassable; an empty title
      breaks the row render + export `slugify`). **State-agnostic** (a running job renames fine — no
      `job_dir`/queue touch) and **non-retroactive** (a derived child's baked-in `— <old title>` is a
      create-time snapshot). Frontend: a pure `sanitizeRenameInput` (the UX echo of the guard, same
      `trim` contract) + a reusable `<InlineRename>` (Enter commits / Esc cancels / blur commits, Esc-blur
      disambiguated; `stopPropagation` in the clickable row). No migration/column (`jobs.title` since v2),
      no `job_dir`/fs, no `input_content`. `commands/jobs.rs` (+4 cargo bites), `src/jobs/*` (+4 vitest).
      `modules/tauri-core.md`, `modules/groups-ui.md`, `modules/results-ui.md`.

---

## Phase 5 — Remote execution over SSH (≈ 2–3 weeks)

**Goal:** heavy jobs run on a server; the laptop stays free. The app becomes disconnect-proof.
**This is a requirement, not a convenience** — a full mechanism study is 300–800 jobs
and the dev laptop is a development machine, not a compute node. See
`wiki/orca/performance.md`.

- [x] Formalize `ExecutionBackend` trait (submit / **poll_log** / status / fetch_results / cancel);
      refactor `LocalBackend` onto it (the seam exists since Phase 1 — this makes it explicit).
      **Unit 5.0 (2026-08-27):** trait + `JobHandle`/`LogChunk`/`FetchPolicy` in `execution_backend.rs`,
      `LocalBackend` delegates to the existing helpers, Tauri commands dispatch through it byte-identically.
      Dispatch stays a single concrete backend (`enum` deferred to `SshBackend`, ADR-023); `poll_log`'s
      offset-pull is additive at the backend layer; the UI stays push (ADR-024 o16: a remote job's log
      reaches the view as the same `job:log`/`job:convergence` events, emitted by the poller). ADR-023 records the server-agnostic model (one `SshBackend` per `ServerProfile`).
**Unit numbering (fixed 2026-10-03 by Anton — use these numbers, do not re-derive):**
5.0 trait ✅ · **5.1** ✅ server profiles · **5.2** ✅ wrapper + cancel script +
reconciliation classifier, pure and tested on synthetic job dirs · **5.3** `SshBackend` wiring ·
**5.4** cancel / pending cancel + reconnect loop + `Lost`/`Cancelling` in `JobStatus` · **5.5**
preflight. The remaining items (remote `orca_plot`, pause) moved to Phase 6 on 2026-11-18.

- [x] **Unit 5.1 — server profiles** in settings: host alias (reuses `~/.ssh/config`), remote ORCA path,
      remote scratch dir; connection test button. **Part A ✅ 2026-08-27** (schema v18
      `server_profiles`, pure connection-test parsers, `set_profile_verified`). **Part B ✅ 2026-10-05** (`9801597`): the
      settings UI + the real SSH connection test; verifier CODE PASS + Anton's live WebKitGTK gate. `SshBackend` + `enum Backend`, which ADR-023's
      amendment had put in Part B, move to 5.3. **Scope per ADR-024 (n):** schema v19 (`slot_count` fixed
      at 1, `availability_window`); `remote_scratch_dir` is the root; edits and failed re-tests clear
      `verified_at`; run target = verified + valid `core_mask`. The mandatory checks are ORCA version,
      `nproc` and `core_mask` within `0..nproc-1`, `KillUserProcesses`, and the root on a local FS
      (allow-list `{ext4}`). OpenMPI is recorded,
      not matched; sudo is a warning; tsp and a reader self-test are not checked. Connection-test checks
      first added on 2026-10-03 (ADR-024 Consequences + k):
      - **`KillUserProcesses=false`** on the host — **mandatory**; without it, detached jobs die at
        logout;
      - the profile user is **not in the `sudo` group** — a **warning, not a block**
        (dedicated-account rule);
      - ORCA at the **profile's path is readable and executable by that user**, checked by actually
        running it, not just by `ls`.
- [x] **Server probe unit (before `SshBackend`)** — done for what blocks implementation; the tsp
      reboot facts of b stay open (see below): task-spooler on `uni-server` — does the `tsp`
      daemon survive the launching ssh session exiting, how does it behave after a server restart,
      and the process-group kill of an MPI job (ADR-024 Open questions a–c). Measure first (rule #10).
      **Done 2026-10-03** ([task-spooler-uni-probe.md](wiki/architecture/task-spooler-uni-probe.md)):
      a ✅ survives logout (via `KillUserProcesses=false`), c ✅ `tsp -k` + SID sweep (running-cancel later revised by ADR-024 l: TERM to the verified wrapper's group + a cwd-filtered sweep), slot masks ✅.
      **b (restart) is covered by simulation** (ADR-024 Open question b, amended 2026-10-03): `tsp -K`
      plus a substituted `boot_id` in `.started`, exercised in 5.2. No deliberate reboot; a real one is
      recorded at the first natural occasion. The third-party tsp facts of b (daemon
      auto-restart, socket survival, partial dirs) stay ADR-024 Open question b.
- [x] **Unit 5.2 — wrapper + cancel script + reconciliation classifier** (ADR-024 b, d, d′, i, k, l).
      The classifier is a **pure function** over a job-dir snapshot. It is tested on **synthetic job
      dirs**: restart simulations (stale `boot_id` → `lost`, `tsp -K` → `never-started`), the
      re-enqueue limit of 1 (then `failed`), and the cancel/start race of d′. No server needed.
      High-risk → implementer on `opus`.
      **Done 2026-10-03:** Part A = the pure classifier; Part B = the embedded `wrapper.sh` /
      `cancel.sh` / `collect.sh`, the length-prefixed snapshot wire format and its strict parser,
      run for real on the laptop (stub `tsp`/ORCA, fixtures (a)–(e), d′ orders) —
      [modules/remote-jobs.md](wiki/modules/remote-jobs.md).
- [ ] **Unit 5.3 — `SshBackend` wiring** (**A1 ✅ 2026-10-05** `d47623d`: v20, artifact list, LogChunk, pure parsers; **A2 ✅ 2026-10-05** `ff0b5e1`: server scripts submit/label/poll_log/list, ADR-024 o13; **B1 ✅ 2026-10-06** `e6211f0`; **B2 ✅ 2026-10-06** (poller core + wiring, ADR-024 o17/o18); **B3 ✅ 2026-10-17** `fbea751` (remote record + screens, ADR-024 o19/o20; live gate passed); **next: B4** — steps 0–1 done 2026-11-17, G1a 2026-11-18) via system `ssh`/`rsync`: rsync job dir up → the 5.2
      wrapper via task-spooler (per-slot `TS_SOCKET`) → byte-offset `poll_log` of output → selective
      rsync down (the shared artifact-pattern list + markers + `.tsp-out/`; gbw opt-in, ADR-024 o6); `enum Backend` (ADR-023). Also per
      ADR-024 (m)/(n)/(o):
      - `TMPDIR=<job>/.tsp-out` on every enqueue;
      - re-check `KillUserProcesses` on every submit;
      - the slot check scans the server (o9: every own-uid wrapper/pinned process + live queues,
        accounted by this slot's running rows), inside the submit call's per-account `flock` (o3.3, o9);
      - the ssh-stdin script shape (n item 11);
      - schema v20: each job stores its own job dir, socket and host (o1); local queries filter them out;
      - refuse host/root edits, cancel/delete and profile delete while jobs are non-terminal; the one
        exit is **withdraw** of a job not (fully) on the server (o2, o3.4);
      - submit = upload `--checksum` → **one atomic server call** under `flock -w` (expected sha256 in
        the NUL list, slot scan, then the `.submitting` claim, enqueue with `9>&-`) (o3.3); a read-only
        label call per queued job (o3.4); withdraw status from the classifier (o2);
      - one poller, resumed at launch: offset `poll_log` (`LogChunk` → bytes + `reset`) and
        collector/classifier; fetching outcomes download + sha256-verify (o4, o6, o7);
      - one shared artifact-pattern list for `curated_match` and the rsync filter (o6);
      - run-target dropdown next to Submit (o5). Probes 5.3a–c done (o12).
      - **Part B decomposition** (2026-10-05; anchors from an explorer pass, `wiki/log.md` same date):
        - [x] **B0 — probe on uni** (✅ 2026-10-05: every fact confirmed, no script change; only an other-uid slot socket stays unmeasured — `wiki/orca/remote-sync-probe.md` § B0) (prober, as `anton`): the A2 facts deferred to the server — real
              `tsp <cmd>` enqueue output (submit.sh accepts `^[0-9]+\n?$`), lock fd 9 with a real daemon,
              `tsp -l` on a stale socket inside the lock, `timeout -k` on a hung client, real `busctl`
              output, the coreutils `cannot statx` ENOENT text, slot-scan cost, pinned zombie. First,
              because a mismatch changes the scripts before anything is wired.
        - [x] **B1 — `enum Backend` + `SshBackend` submit path** (**Part A ✅ 2026-10-05** `b0c2d0c`: core + scripts + ADR-024 o14; **Part B ✅ 2026-10-06** `e6211f0`: commands, in-flight guard, ADR-024 o15) (implementer `opus`; Part A pure with an
              injected `CommandRunner` → STOP → wiring into `commands/jobs.rs`): the 3.2 pre-upload
              read-only call (realpath incl. `<root>/bin`, wrapper "already hashes right") + wrapper
              upload (temp + rename, o13.1); coordinates persisted `Queued` before any ssh (o3.1); rsync
              upload; submit call → `SubmitReply` handling (`RefusedKup` alone clears `verified_at`);
              label call + withdraw; refusals of cancel/delete and profile edit/delete while
              non-terminal (o2).
        - [x] **B2 — the poller** (**Part A ✅ 2026-10-06** `1bd4dfe`: `poller/` core over the fake runner, ADR-024 o17; **Part B ✅ 2026-10-06**: `remote-poller` loop thread, `watch_job_log`, `retry_remote_fetch`, `job:log-reset`, `delete_job` guard, ADR-024 o18) (implementer `opus`): one loop started in `lib.rs` setup, resumed at
              launch; in-flight guard per job (`InFlight::try_acquire`, skip; `delete_job` joins the guard,
              ADR-024 o15.2, with a negative control); label → collect (recorded + `.enqueued` socket) →
              `classify`; fetching outcomes → download + `LIST` post-condition + `detect_completion`
              on the downloaded files; 3-strike fetch retries; remote `poll_log` into the live view;
              Full-mode rsync temp-name skip. **Live log: push** (Anton, ADR-024 o16) — the poller emits
              `job:log`/`job:convergence` for watched remote jobs (`watch_job_log`, refcounted, every open
              re-streams from 0, `job:log-reset`), the log poll unguarded and sequenced with the status
              step per job, the tail drained from the verified local copy before the terminal status.
        - [x] **B3 — UI** (**Part A ✅ 2026-10-06**: `RemoteState` record + `job:remote-state` + `remote_job_state`, TS types and pure view logic, ADR-024 o19/o19.11; **Part B ✅ 2026-10-17** `fbea751` (Anton's live WebKitGTK gate passed): "Run on" select, `openJobView` / `trackRemoteStates` listener order, `RemotePanel` + Jobs-table badges; ADR-024 o20: the last Create & Run's target remembered app-wide (`last_run_target`, the load never writes), a run target only via Create & Run — the table's "Run locally" and every fan-out (re-opt, scan/2D/NEB refines, connectivity) stay local and say so (choosing there not built in 5.3; *since ADR-024 o27 each fan-out has its own Run on — see the o27 item below*), a plugin-dialog confirm + re-check before Withdraw) (implementer `sonnet`): TS `Job` gains `backend_id`, `remote_host`,
              `remote_job_dir`, `remote_socket`; run-target dropdown (n2 predicate, disabled reasons,
              last choice per project *(amended by o20: app-wide)*); "not on the server" / "submit interrupted" / "handled in 5.4"
              states with retry/withdraw; refusal messages; the live view per o16.7 (`watch_job_log`
              only after the three listeners resolve, close only if opened, handle `job:log-reset`, no
              backfill for a remote non-terminal job); a row with partial remote coordinates (skipped
              by the poller, logged once — B2 F-3) is shown as "corrupt coordinates" (Anton). **ADR-024 o19**
              (Anton): the poller's per-job `RemoteState` (in memory, written under the in-flight guard,
              strikes re-read from `PollerMemory`) reaches the view via `job:remote-state` (seq) +
              `remote_job_state`; words from the row's `error_message`, structure from the record;
              `Indeterminate` is a check error and no longer rewrites the row. Part A (implementer
              `opus`: Rust record + TS pure logic) → STOP → Part B (screens). Anton's
              live WebKitGTK gate.
        - [ ] **B4 — live run on uni** + Anton's gate (**steps 0–1 ✅ 2026-11-17**: post-outage snapshot, first
              install, Retry of both rows; **G1a ✅ 2026-11-18**: quit + power off mid-run, picked up and
              fetched byte-identical on boot; **M1, M6 raw, M7 ✅ 2026-11-18**; M2–M5 and M8 waived by Anton
              (ADR-024 o24.9); **M6 in the app and the B4-fixes checks: live checks passed 2026-11-19**; G1b (the overnight suspend) is still open): submit → close laptop → reopen → result. Plan and
              results: `wiki/architecture/remote-live-run-b4.md` (step 0: post-outage snapshot first). Also
              measure (rule #10, from B2): the rsync-down / LIST timeouts (300 s; 1800 s with `.gbw`),
              rsync exit codes on a dropped link, the `poll_log` 10 s bound and catch-up, that an emit
              under the live-log mutex returns promptly; quit mid-fetch → do orphaned ssh/rsync survive,
              how long they hang, and the local dir byte-identical to the listing after both rsyncs
              (o18; then decide `ServerAliveInterval` / `rsync --timeout`) *(2026-11-18: these dropped-link,
              poll_log, live-log and quit-mid-fetch items are waived and the keepalive decided —
              ADR-024 o24.5, o24.9)*; ~15 queued jobs on one host
              → spurious check failures from synchronized status steps (F-2, sshd `MaxStartups`; *stagger rejected, cap per host — ADR-024 o24.2, o24.11*;
              Anton: measure first, stagger only if it bites); kill ORCA's main process mid-run →
              does `output.out` keep growing after `.exit_code` (o18 finality residual).
- [ ] **Unit 5.4 — cancel, pending cancel, reconnect loop, new states.** Split by ADR-024 o22.1:
      - [x] **5.4a — remote cancel, the pending cancel, `Cancelling`** (ADR-024 o22). One Cancel for a
            remote job (Withdraw goes; o20.3's confirm moves to it); the cancel is recorded in the DB
            without the guard and delivered under it (by the click when the guard is free, else first
            in the job's next status step); Undo until the send is marked; delivery readies the server,
            classifies before cancelling (a job that already ended keeps its result), then `cancel.sh`;
            `Cancelling` joins `JobStatus` with l row 3's sweep bound; a cancelled job that ran is
            fetched as evidence (o17 closed); Retry disabled while the last contact failed. **Schema
            v21** = `cancel_requested_at`, `cancel_sent_at` (+ CHECKs). Part A proves `cancel.sh`
            idempotent (Lab harness).
            *Status:* Parts A1, A2a, A2b and **B1** (the `cancel_job` / `undo_cancel` commands, the
            column emits, Withdraw removed, the view's pure logic — ADR-024 o22.14.10) and **B2** (the
            screens: Undo / Retry cancel buttons in the row and the panel, notices, the `cancelling`
            chip and count, laptop time everywhere; `sendCancel` derives its own offer) built. Anton's
            live gate (WebKitGTK) **passed 2026-10-18 for the offline-server part** (dialog, decline,
            double click, pending badge + Undo, unreachable notice, panel placement, hidden retries,
            local times, chip). **Live on uni ✅ 2026-11-17** (Anton): a running job (`e900980b`)
            cancelled mid-Freq — delivered, `.cancelled` on the server, evidence fetched, row
            `cancelled` (`wiki/architecture/remote-live-run-b4.md` § 5.4a live). Ticked 2026-11-18 by
            Anton; Retry cancel / stopped re-sends (a cancel that cannot reach the server) stay a hand check
            (Cancel on a throwaway job with the network off, then on; o24.9). **Retry cancel with the link
            down: live check passed 2026-11-19** (`wiki/architecture/remote-live-run-b4.md` § Live checks of 5.4b, 5.4c, 5.4a, M6 and 5.5); not ticked before G1b.
      - [ ] **5.4b — `Lost`, re-enqueue, `Indeterminate` count** *(live checks passed: wrapper killed → `lost` 2026-11-18, `tsp -K` → re-enqueued once 2026-11-19; not ticked before G1b)* (Decisions d, e, l): `Lost` (terminal)
            joins `JobStatus`; row 8's orphan sweep; the re-enqueue counter (incremented **before**
            the re-enqueue, ADR-024 l) and acting on `ReEnqueue`; l row 10's counter. Its own schema
            version. *(ADR-024 o25, 2026-11-18: the counter is the server's `.reenqueue-1` claim, made
            under the flock before the enqueue — no schema version; `Lost` terminal with sweep +
            evidence, no automatic restart (Anton); re-enqueue bound to the current mask's
            derivation; ready on a not-installed collect.)* **Built 2026-11-18** (Parts A + B, ADR-024
            o25 with o25.14–15): `lost` (terminal, swept then fetched as evidence), `cancel.sh sweep`,
            `submit.sh reenqueue` with the `.reenqueue-1` claim, the second never-start confirmed 45 s
            later before `failed`, the `Indeterminate` notice, ready on a not-installed collect, and the
            view (the `lost` chip and badge, the waiting re-enqueue and undecided notices). **Open:**
            Anton's live WebKitGTK gate, then o25.10's two uni live checks (a `kill -9` of a throwaway
            running wrapper → `lost`; `tsp -K` with a running and a queued throwaway job → the queued one
            re-enqueued, waiting `blocked` until the survivor ends). A real reboot stays simulation-only.
      - [ ] **5.4c — the pending submit** *(live check passed 2026-11-19; not ticked before G1b)* with its refusal counter (ADR-024 m2, o23), re-checked from
            the poller loop; schema v22. **Part A built 2026-10-19** (Rust, tested):
            v22 `submit_pending_since` with its CHECK; `submit.sh`'s typed reply kinds (`blocked`,
            `slot-check-error`, `lock-busy`, `upload-mismatch`) and the typed `Refusal`; the poller's
            re-check (the submit itself, after the pending cancel, before the label) with its
            per-launch counter and the 3rd-refusal notice in the record; Retry refused on a pending
            row; the first Create & Run through the `ContactRunner`. **Part B built 2026-10-19**
            (frontend only, ADR-024 o23.15): the "Waiting for the slot since <time>" badge keyed on
            the row's flag (Jobs row and detail panel), the notice with its blockers once notified,
            no Retry submit while pending, the interim refusal not shown as an error, a pending
            cancel still deciding the actions. **Open: Anton's live gate and the uni run** (a pending
            row exists only after uni answers "slot busy").
- [ ] **B4 fixes** (decided by Anton 2026-11-18 from the B4 measurements; one ADR-024 amendment +
      one unit, ADR-024 o24): **M6** — cap concurrent ssh/rsync per host at 8, one FIFO queue shared
      with user commands (~8; a cold burst of 15 lost 13–27 % to sshd `MaxStartups`, 10 lost none); **M7** — the wrapper waits
      for its session to empty before publishing `.exit_code` (a driver killed alone leaves MPI ranks
      writing `output.out` on cores tsp already counts free); an app-owned ssh keepalive
      (`ServerAliveInterval=30`, `CountMax=4`). `FETCH_TIMEOUT` stays 300 s (M1). **Built 2026-11-18**
      (`remote/gate.rs` + `SystemRunner::run`, `ssh_options`, `wrapper.sh` session wait + TERM trap;
      `wiki/modules/remote-jobs.md`); **open: the uni live check** — a healthy real job's `.tsp-out`
      shows "session empty at ORCA's return", and M6 in the app (≥ 11 jobs queued, cold restart, no
      "Server unreachable" from the burst). **Live checks passed 2026-11-19** (M6: at most 8 concurrent ssh, no
      "Server unreachable"; not ticked before G1b).
- [ ] **Unit 5.5 — preflight** *(ADR-024 o26, 2026-11-18: a warning, never a block, before Create — local jobs
      too — with a one-click `%maxcore` fix; the cores bullet dropped; the local default lowered)*: `nprocs`/`%maxcore` vs the profile (cores + RAM budget) and free disk
      space in the profile working dir; no-`%maxcore` → warn-and-propose, never silent-insert
      (ADR-024 h). **Part A built 2026-11-18 (Rust):** the one estimator (`memory.rs`), the four
      commands (`memory_estimate`, `apply_maxcore`, `host_resources`, `local_fitted_maxcore`), the
      connection test's recorded RAM/disk (schema **v23**), prepare's fresh facts and the
      `memory_notice` beside the `%pal` notice (`wiki/modules/execution-backends.md`). **Part B built
      2026-11-19 (view):** the New Job warning row (two verdicts, the "Set `%maxcore` to P" button), the
      builder's local default, the fan-out accessor (*since ADR-024 o27 only the New Job form and the CREST buffer read it; a fan-out child's `%maxcore` is fitted for its target*), both submit notices (`wiki/modules/frontend.md`).
      **Built, pending Anton's live gate after the commit** (stop `tauri dev` and back up the DB first:
      v22 → v23). **Live gate passed 2026-11-19** (v22 → v23 clean; Anton: everything works); not ticked before G1b.
- [~] **A run target for the five fan-outs** *(ADR-024 o27, 2026-11-25; Anton: a TS that ran on uni
      could not have its connectivity checked there)*: connectivity, DFT re-opt and the scan / NEB / 2D
      refines get a Run on select with the source job's target preselected; a server child gets that
      server's fitted `%maxcore` from one Rust core shared with MCP (P < 300 → 300, unknown RAM →
      2000); the target is pre-checked before anything is created; a still-refused submit leaves an
      honest draft; re-opt stops at the first child neither queued nor waiting. **Part A built
      2026-11-26:** Rust `fitted_maxcore_for` + the gated `fitted_maxcore` command (`mcp_maxcore`
      rewired, no header, o27.13); TS builders take `%maxcore` as a required argument with a
      post-condition, `resolveSourceTarget`, `submitChild`/`classifySubmit`, `runFanout`, the messages
      and the child-state helpers (`wiki/modules/frontend.md`). **Part B built 2026-11-26:** the
      `RunTargetSelect` (extracted from New Job), `useFanoutTarget` + the select beside each fan-out,
      the five fan-outs on `runFanout` (the refines through `runOptTsRefine` + `onOpenAndRun`), the
      detail's auto-run on `submitChild` with the fan-out-child sentence, connectivity's rows / labels /
      banner / Reset, the re-opt aggregate's rows and records, the wording; the Part A verifier findings
      (o27.14). **Open: Anton's live gate.**
- [x] **New Job draft survives a tab switch** *(ADR-026, 2026-11-19; New Job UX, not remote work — found
      while testing 5.5 and done in Phase 5's window)*: a session-only Zustand draft store
      (`src/screens/new-job-draft.ts`) holds the work (title, input, iteration context, …) and the
      preferences (builder, Run on, group); the mount no longer clears the scene; seeds ask before
      replacing a draft with work; "New draft"; a create clears only the work. **Part A (pure store)
      and Part B (wiring) built 2026-11-19; committed `1d36673`; Anton's live WebKitGTK gate passed 2026-11-19.** Frontend only, no
      schema change.

5.4b and 5.5 stay in Phase 5 (Anton, 2026-11-18). Moved to Phase 6 the same day: remote `orca_plot`,
local job pause, the `uploading`/`syncing` transient states.

**Done when:** author submits a job to the server, closes the laptop, reopens it hours later,
and OrcaStudio picks the job up, syncs results, and parses them — no terminal, no lost state.

---

## Phase 6 — Power features (ongoing, pick by research needs)

- [ ] Remote `orca_plot` option: generate cubes server-side, download only `.cube` *(from Phase 5,
      2026-11-18)*
- [ ] Job pause (local only; remote cancel is unit 5.4) *(from Phase 5, 2026-11-18)*
- [ ] `uploading`/`syncing` transient states for remote jobs *(from Phase 5, 2026-11-18)*

- [ ] **UV-Vis (TD-DFT)** — *early Phase 6.* The broadening machinery already exists (shared with the
      IR spectrum), but UV-Vis is **not** a copy: broaden with a **Gaussian** (not Lorentzian); the
      x-axis is usually **nm** (a non-uniform reciprocal of a uniform-in-eV grid — plot in eV, label
      in nm, or resample); and **oscillator strength → absorbance needs an assumed band width** (yet
      another labelled display choice, like FWHM). A state table (energy, fosc, dominant transitions)
      accompanies the plot.
      - **Prerequisites (both measured, rule #10):** (1) a **probe for where excited states live** —
        `.property.txt` vs only the `.out` text — this gap is **already flagged open** (parse-sources
        "Gaps": no TD-DFT job exists yet); and (2) a **real TD-DFT run** to read from.
      - **Methodological caveat (record it in the UI):** **r²SCAN-3c is not suitable for excited
        states** — semilocal/composite functionals systematically underestimate charge-transfer
        states. A **hybrid or range-separated** functional (e.g. ωB97X-D4, CAM-B3LYP) is required;
        the app should steer the user there, not silently accept the ground-state method.
- [ ] **Stage 6.x — Publication-grade reaction energy-level diagram** — *a publication tier, deferred.*
      A connected **energy-level (reaction-coordinate) diagram** renderer — the publication genre
      (horizontal state levels + sloped connectors + energy/label annotations), **distinct** from the
      scan/NEB overlay (a coordinate *curve*). It consumes the **located-TS / SP stationary energies the
      ΔΔ table already has** (no new physics — a rendering of the existing numbers).
      - **Deferred rationale:** a publication tier, **NOT** needed for pipeline-validation / benchmarking
        (the ΔΔ table suffices there). Sequenced **after** the tool's core mechanistic capability is
        proven on benchmark reactions — the diagram makes proven numbers *presentable*, it does not make
        them *correct*.
      - **Open design forks (resolve when the stage begins, not now):**
        - **The "reaction profile as ordered states" data model** — derive the state order from **job
          lineage** vs an **explicit ordered-states model**. The ΔΔ table only knows *TS-vs-reference*; a
          diagram needs an ordered sequence (reactants → complex → TS → product …), which that pairwise
          view does not carry.
        - **MVP vs full** — MVP = **one path** (levels + connectors + energies); full = competing paths,
          ΔΔ annotations, **SVG export**, embedded structures / MOs on the levels.
        - **ΔG vs ΔE labeling + the standard-state caveat** carried onto the diagram — **never draw ΔG
          levels when ΔG is absent** (honest-or-absent, the same rule the ΔΔ table already enforces); the
          1 atm→1 M caveat rides onto the figure, not silently applied.
        - **Mixed-provenance levels** — the renderer is **genre-agnostic** and accepts **hand-entered**
          energies (e.g. ISC / excited-state values the ground-state pipeline **cannot** compute; see the
          computational-boundary note in `architecture/overview.md`), **LABELED** pipeline-computed vs
          user-entered so the figure never implies the tool computed a level it did not.
- [ ] **NMR (shielding → chemical shift)** — *after Phase 4.5, and here is why.* ORCA computes an
      **absolute shielding σ**, but a spectrum needs the **shift δ = σ_reference − σ_sample**, i.e. a
      **second calculation** (the reference, e.g. TMS) **with the exact same method/basis** — so a
      single job is never enough. On top of that: **Boltzmann averaging over conformers** (the GOAT
      primitive already exists, 2.5.1) and **averaging chemically-equivalent nuclei**. This is the
      **same structural need as ΔΔG‡** — aggregating **several jobs into one result** — which is why
      NMR waits until **Reaction is a first-class object** (Phase 4.5's data model), not before: the
      multi-job aggregation must exist first.
- [x] NEB: path setup UI + energy profile visualization per iteration — **done in Phase 4.5
  Stage E3a** (the reaction workstation, not Phase 6): setup UI + core reader in **E3a-1**
  (`NebSetupPanel`, `create_neb_job`, `parse/neb.rs`); the per-iteration energy-profile viewer +
  Refine-with-OptTS in **E3a-2** (`NebBandPanel`, `nebBand.ts`; see Stage E above). The 3D MEP-path
  viewer (`_MEP_trj.xyz`) remains a deferred follow-up.
- [ ] Job comparison view: N jobs side by side (energies, geometries overlay, spectra)
- [ ] **3D PES from a 2D relaxed scan** — a two-coordinate `%geom Scan` (two B/A/D coordinates) →
      a surface (energy over a grid) rather than a 1-D profile: the natural extension of the Phase-4.5
      scan/compare machinery to a 2-D reaction coordinate (e.g. a concerted bond-forming/breaking pair).
      Needs a grid-scan parser + a surface/contour viewer; the located-TS refine seeds from a saddle of
      the surface. (Recorded here so the idea from the N-series isn't lost.)
- [ ] Batch/parametric runs: same molecule × list of functionals or basis sets
- [ ] SLURM backend (third `ExecutionBackend` implementation)
- [ ] Markdown notes attached to jobs/projects → the app becomes a lab journal
- [ ] Multi-step mechanism support: Mechanism = ordered sequence of Reactions (catalytic
      cycles like Sonogashira: oxidative addition → transmetalation → reductive elimination)
- [ ] AI-assisted reaction setup: describe reaction → AI proposes reaction center, approach
      geometry, pathways (Anthropic API, user's key). **Authority boundary fixed by
      [ADR-014](wiki/architecture/adr-014-ai-integration-boundary.md)** (T2 draft: text the author
      reads before Run; geometric constants retrieved, never recalled).
- [ ] MCP server over the Tauri command layer (T3 of
      [ADR-014](wiki/architecture/adr-014-ai-integration-boundary.md)) — **Stage 1 designed in
      [ADR-027](wiki/architecture/adr-027-mcp-orchestration-server.md)** (Phase 4.5 core-complete; Stage 1
      orchestrates job chains, reaction-level orchestration is Stage 2). Units:
      - [x] **M0** probe (2026-11-19) — [mcp-transport-probe.md](wiki/architecture/mcp-transport-probe.md):
            7 items measured, no contradiction (open: a foreign uid, the retry schedule, the auto
            classifier on spend tools, the manual `/mcp` reconnect, loading `.mcp.json` interactively); ADR-027's M0 amendment, items 1–10
      - [x] **M1a** classifier (R1–R9 / P1–P5), method signature, block key allowlist, Rust
            charge/mult locator, input assembly (pure Rust) — committed `78aedd7` (2026-11-19):
            `src-tauri/src/mcp/`, [mcp-server.md](wiki/modules/mcp-server.md)
      - [x] **M1b** source resolver, memory verdict before step A, schema v24, grant create/revoke,
            `submit_job` `mcp_state` guard, reconciliation in the lock holder — committed `09fe80b` +
            `642d1af` (2026-11-19). Part A: schema v24, the grant core, steps A/C, the reconciliation,
            the guard as a pure check, the resolver, the memory preflight. Part B: the grant commands
            (`commands/mcp.rs`), the guard in `submit_job` and `retry_remote_submit`, and
            `SidecarSmiles` (the SMILES HTTP call, not yet called: M3)
      - [x] **M2a** transport: `flock`, `0600` socket, `SO_PEERCRED`, `orcastudio --mcp` relay, 4×4 caps,
            the admission gate, the `mcp_enabled` switch + 30 s tick, `get_grant`; a Settings → MCP switch row
            (ADR-027 M2 amendment) — committed `f0c3962` + `3098f6c` (2026-11-19); live gate passed
            2026-11-19; quit with MCP off not run live (tests cover it). `lib.rs` setup and the tick
            thread, `ExitRequested` off the main thread (with a backstop), the `main.rs` relay branch,
            `mcp_status`/`mcp_set_enabled`, the reconcile's 250 ms busy timeout, and the Settings → MCP
            switch row
      - [x] **M2b** the read tools (projections, character caps, `measure` with ASE cross-check,
            `list_run_targets` window) — committed `16d53fc` (Part A, the ten cores in
            `src-tauri/src/mcp/tools/`) + `8683d66` (Part B, the ten tools registered in
            `server/read_tools.rs`, checked end to end over the socket) (2026-11-21); end-to-end check
            passed (11 tools via `orcastudio --mcp` and `claude -p`)
      - [x] **M3a** `create_job` — steps A/B/C as one tracked task, grant charging, the audit log,
            R8, `job:status`; the terminal exit flag (ADR-027 M3 amendment) — committed `03b14fd`
            (Part A, the cores, 25 controls) + `f980804` (Part B: `create_job` registered, the real
            step B, step C retried, 15 controls; the 60 s kept by Anton); live check of the SUBMITTED
            and PROPOSED paths passed 2026-11-21
      - [x] **M3b** `cancel_job` (mcp only), `create_group`, `wait_for_jobs` (≤600 s), their audit rows
            — committed `5cbd272` (Part A, the three cores; Anton's D1–D4) + Part B (the three tools
            registered in `server/m3b_tools.rs`, the cancel through the app's own `with_poller` +
            `dispatch_cancel`, a draft in step B refused with its own reason); live check passed
      - [x] **M4** UI (live gate), split by the ADR-027 M4 amendment:
        - [x] **M4a** Settings → MCP — grant editor, revoke, "Cancel Claude's jobs", audit view,
              the per-connection read count with its display (decision 9; M4 amendment items 2–5)
              — committed `ec85ac0` (Part A) + Part B (components, two-column Settings, the
              date + hour/minute expiry); live gate passed 2026-11-22
        - [x] **M4b** Jobs — Claude badge, proposal reasons, "Claude is submitting", the
              `groups:changed` refresh (M4 amendment items 6–7) — committed `1c15ca2` (Part A) +
              Part B (the Jobs screen, the job-delete backstop and its source pin); live gate
              passed 2026-11-23
      - [x] **M4c** a proposal keeps its target (ADR-027 M4c amendment, accepted 2026-11-23): schema
            v25 `jobs.mcp_target` written by step A; the row's Run goes to the stored target ("Run on
            <name>"), `submit_job` refuses any other and pre-v25 MCP drafts; `requested_target` in the
            read tools. Part A (migration, step A, refusals, read tools, pure helpers) + Part B (the row,
            notes, profile read) + live gate — committed `7e07871` (Part A) + Part B; live gate passed
            2026-11-24
      - [x] **M4d** Anton retargets a proposal (ADR-027 M4d amendment, accepted 2026-12-18; W3-D live
            check finding 2): "Change target…" on a Claude draft's row re-fits `%maxcore` and P4 for another
            run target, a `retarget` reason and an `app:retarget` audit row; the draft→queued transitions
            refuse a mismatch. Part A (core, command, transition checks, read-tool text) + Part B (the row)
            + live gate (a uni-targeted draft run on Local while uni is down) — committed `73e8eec`; live gate
            passed 2026-12-18
      - [ ] **M5** live research gate (precondition done 2026-11-23: Anton added this repository's
            `.claude/settings.json` deny rule on `mcp__orcastudio__*`, M4 amendment item 1; M4c done) — a real GOAT → Opt+Freq → SP chain driven from a research folder; keep a plain
            metrics journal through it (human interventions, compute cost from the audit log and
            jobs, false acceptances marked by Anton at the chemistry gate, recoveries) — journal: `wiki/architecture/m5-metrics-journal.md`
            (entry 1, 2026-12-05: the sultone study, 609 jobs)
      - **Post-M5 research fixes** (audit of the sultone handoff, 2026-12-05; order decided by Anton the
        same day, `wiki/log.md`). Letters are the handoff's (A bugs, B MCP gaps, C job-organization UI).
        - [ ] **Wave 1 — simple fixes:** SOLVATOR cluster display (W1-S; display only, not a result or
              a source — ADR-029) ✅ `ec94afa` (live gate 2026-12-06); parsers
              (A4, A6, A1 route + collect, A5 additive) ✅ `24c3b0e`; remote collect A7 (live gate on
              uni, with B10 live remote output); MCP reads W1-M — B4/B5/B6/B9/A11/A12 (ADR-027 W1-M
              amendment, accepted 2026-12-06, rev. 1 mass-weighted cosine) ✅ `7972883` (live gate
              2026-12-07 from a research session);
              UI: job id shown/copyable, identical names told apart, tree search, charge after xyz import (W1-U ✅ `998fe20`, live gate 2026-12-06)
        - [x] **Wave 2 — job organization, design first:** (complete 2026-12-17) projects (C1), placement (C3) + MCP
              move/rename (B7), molecules in the tree — **ADR-030 accepted 2026-12-07** (units U1 picker
              ✅ `ef33e27` (live gate 2026-12-07), U2 projects ✅ `3995bbb` (live gate 2026-12-10), U3 molecules ✅ `3c5ea7e` (live gate 2026-12-10), U4 MCP B7 ✅ `93e39bd` (live gate 2026-12-10; its **ADR-027 B7 amendment accepted 2026-12-10**) — ADR-030 complete); source chain (C5) → **ADR-031 accepted 2026-12-10** (units L1
              grammar + resolvers ✅ `97bd2ae`, L2 schema ✅ `cd94353`, L3 writers + backfill ✅ `95dc279`, L4 card ✅ `5527e4a`, L5 MCP reads ✅ `f0090ab` — ADR-031 complete); real start/end times (A10) ✅ `b219fe2` (ADR-024 o28, schema v28; live gate 2026-12-12), SI export (B12) ✅ `2869290` (ADR-021 B12 amendment, schema v30; live + chemistry gate 2026-12-14), profile table (B11) ✅ `7680f1c` (ADR-032 + Part B amendment, MCP `get_profile`, schema unchanged; chemistry gate 2026-12-17); A8 auto-retry ✅ `ec0fd01` (ADR-024 o29, schema v29; live gate 2026-12-13),
              B13 relay reconnect ✅ `c1587a8` (ADR-027 B13 amendment; live gate 2026-12-13); carried LOWs of U3/U4/L5 ✅ `aaa8351` + `b219fe2`
        - [ ] **Wave 3 — geometry:** ADR-029 geometry by operations (B14) — **Part I accepted 2026-12-18** (derived sources: units G1 B2 ✅ 2026-12-19 → G1d irc_end detail ✅ 2026-12-19 → G2 B3 → G3 B1;
              Part II operations engine = a later amendment);
              A2 `%DOCKER` nested `END` (probe ✅ 2026-12-17 `wiki/orca/docker.md`; ADR-027 **W3-D amendment accepted
              2026-12-17**; unit W3-D ✅ — live check 2026-12-18, NSOLV 4 through MCP); A9 memory model (probe, before DLPNO); probes IRC + SOLVATOR split ✅ 2026-12-17
              (`wiki/orca/irc.md`, `solvator.md`)
        - B8 (allowlist widened by a grant) only on the M5 journal's metrics
      - **Candidates after M5** (from the external review of 2026-11-24, `wiki/log.md`; ideas only,
        no code taken). Pick by what M5 actually shows; each design fork gets its ADR first.
        - [ ] **Scientific Validator — ADR-028, designed right after M5** (order: Anton, 2026-11-24;
              rule #9 for the agent; the failure modes El Agente Quntur reports, arXiv 2602.04850).
              Proposed scope (the orchestrator's, not yet accepted): a layer of its own above execution
              validity (rule #6) and numerical validity, returning structured evidence, not a pass/fail
              bit. Proposed P0 set: **structure equivalence** (fixed order + bond graph first, symmetric
              permutations later — the base of the IRC/conformer/NEB checks), **stationary point**
              (`get_results` already gives `imaginary_count`), **energy comparability** (over the method
              signature, `src-tauri/src/mcp/signature.rs` / `src/reactions/compare.ts`), **reaction
              balance** (atoms, charge), **NEB endpoint readiness**, **reaction mode** (the imaginary mode
              against expected bond changes from a reaction definition the app stores — **to be built**,
              today `reactions` holds only a name; never supplied by the agent). The `.hess` mode
              convention is already settled (Cartesian, not mass-weighted, `$atoms` in Bohr —
              `wiki/orca/parse-sources.md`); the overlap metric itself is new. Reuse, not rebuild: the
              displaced-endpoint connectivity check `connectivityVerdict` and `reactionCoordinateChanges`
              (`src/spectrum/mode.ts`), `buildConnectivityChildren` (`src/scene/connectivity.ts`),
              `wiki/orca/connectivity.md`. Proposed P1: IRC connectivity (no reader of ORCA's IRC output
              yet, probe first), spin contamination, thermochemistry (qRRHO), conformer uniqueness
        - [ ] **The hypothesis as an entity** (after ARCHE / Arche-Harness, non-commercial licence —
              the idea only): standalone, many-to-many with jobs/groups; text, prediction (e.g.
              ΔG‡(A) < ΔG‡(B)), status `untested | supported | contradicted | inconclusive` (never
              "proven" — evidence holds within a model); its evidence is a validator verdict with the
              validator's version, so "why do we believe A wins" is hypothesis → evidence → verified
              result. The full research graph (question → conclusion) is not built yet
        - [ ] **Autonomy only on measured grounds**: any widening of the grant (CPU-hours, method
              allowlist, molecule size) is its own ADR, justified by the metrics kept from M5
              (interventions, false acceptance rate), not by impression
        - [ ] **The screening cascade as a protocol** (OpenEvolve's cascade evaluation): xtb/GOAT →
              r²SCAN-3c → DFT, a cheap tier gating the expensive one; written as guidance for the
              research session (a skill from `wiki/orca/`), not as new code
- [ ] TS refinement automation: scan maximum → OptTS → Freq → ΔG‡ pipeline
      (if not completed in Phase 4.5)

### Input-builder method expansion (N-series)

Broadening what the New-Job form can express, unit by unit (each probe-first where a new binary
behaviour is involved, rule #10).

- [x] **N1a — method families + basis expansion + xTB tier** (2026-08-12). The builder's binary
      `useComposite` toggle became a **method-family selector** `composite | dft | xtb`
      (`build-input.ts` `MethodFamily`). Basis catalog grouped into `BASIS_GROUPS` (Karlsruhe def2
      incl. `ma-def2-*` / Dunning `cc-pV*Z`,`aug-cc-pV*Z` / Pople `6-31G*`…`6-311++G**`; flat
      `BASIS_SETS` kept). **GFN2-xTB** shipped as a self-contained method (`! XTB <jobtype>` only —
      no basis/RI/disp/SCFConv/solvation; the emit guards the whole basis block *and* the
      solvation+scfConv tail for the xtb family). `auxBasisFor`: non-def2 basis under RI → `AutoAux`
      (def2→`def2/J`|`def2/JK` unchanged). Form: 3-way family radio, per-family Row 2, xtb disables
      Solvation/SCF. +4 bite tests. Probe facts + rule #10 in `wiki/orca/xtb-method.md`
      (ORCA's `! XTB` = GFN2-xTB via bundled `otool_xtb` 6.7.1). **Only GFN2 verified** — GFN1/0/FF
      not offered.
- [x] **N1b — correlated wave-function tier** (2026-08-12). A `wavefunction` family — MP2 / RI-MP2 /
      DLPNO-MP2 / CCSD / CCSD(T) / DLPNO-CCSD(T) / DLPNO-CCSD(T1). **Probe** (rule #10, ORCA 6.1, HCN
      SP): `! DLPNO-CCSD(T) def2-TZVP def2-TZVP/C def2/J RIJCOSX` terminated normally, both aux used.
      The measured emit: **RI/DLPNO → `<basis>/C <Coulomb-aux> RIJCOSX`; canonical MP2/CCSD/CCSD(T) →
      no aux** (`methodNeedsCorrelationAux` off the per-method `needsCorrelationAux`); **no dispersion**
      (correlation is the dispersion); def2 → native `/C` (`correlationAux`), non-def2 → bare `AutoAux`
      (consistent with N1a, the unmeasured mixed `/C AutoAux` form deliberately NOT shipped — a future
      refinement `cc-*/C def2/J` pending its own probe). WF keeps the solvation+SCF tail (not xtb). Form
      gains a 4th family (Dispersion/RI hidden, solvation/SCF kept). +6 bite tests.
      `wiki/orca/correlated-methods.md`. **N-series → N2 next.**
- [x] **N2 — NEB-TS creation in the builder** (2026-08-12). Job type **NEB-TS** in `JOB_TYPES` reveals
      a reactant/product picker (`reactions/NebBuilderSection.tsx`); **Generate builds the `.inp` +
      `product.xyz` INTO the editor** for review/edit; the ordinary Create / Create & Run then routes to
      `create_neb_job` (**deferred run** — Generate never submits), gated `pendingNeb && hasNebKeyword`.
      `buildNebInput` now takes a **`BuilderState`** — the builder's method/basis drives the NEB level
      (**NEB-on-xtb** from DFT endpoints), charge/mult still inherited from the reactant (the footgun);
      `%neb` splice re-anchored on the family-independent `* xyz`; +`hasNebKeyword`. The old
      `NebSetupPanel` (immediate-submit New-Job section) is retired. No Rust change (reuses
      `create_neb_job`). **N-series → N3 next.**
- [x] **N3 — NEB band geometry viewer** (2026-08-12). The band/MEP/barrier parsing already landed in
      E3a-1/E3a-2; N3 adds the **3D band geometry viewer** to `NebBandPanel`, mirroring
      `ScanProfilePanel`. New `read_neb_geometries` command (sibling of `read_scan_geometries`) reads
      `input_MEP_trj.xyz` **on demand** via a new `xyz.rs` `frames_witness` unverified read → the 10 MEP
      images im0…im9 with per-frame `E <Eh>` energy, in MEP order; `Ok(None)` for a non-NEB job or an
      absent MEP file (no fabricated band); **`PARSER_VERSION` unchanged** (on-demand read, not a stored
      field). Viewer: image stepper + a "Saddle (TS)" toggle (both app state, ADR-011), labelled by
      **geometry + energy only** (the interior-max image "≈ saddle", the TS by `ts_energy_eh`) — never a
      source job title (the HCN/HNC mislabel lesson). Export honest-or-absent. +2 cargo bites (real
      HCN⇌HNC `neb_mep` fixture: argmax==im4 + endpoint energies; non-NEB/absent → None), +5 vitest
      (`bandMaxIndex`/`imageGeometryXyz`/`imageExportXyz`). **N-series → N4 next.**
- [x] **N4 — NEB pathways in the compare view** (2026-08-12) — **Phase 4.5 CLOSED**. A NEB-backed
      pathway is comparable: `ComparePathway` carries one of `scan?`/`nebMep?`; `comparePathways`
      accepts scan **OR** NEB (`isNebJob`). Its located ΔE‡ (and ΔG‡ once refined) join the same
      **located-TS + `methodSignature`-guarded** ΔΔ table as a scan (coordinate-agnostic; `NEB-TS` is a
      dropped job-control token, so xtb-NEB vs DFT-scan is flagged not-comparable). Its MEP joins the
      overlay on a **normalized 0→1 illustrative axis** (`nebMepCurve`/`normalizedScanCurve`); the
      all-scan physical-axis + `coordinateSignature` path is unchanged. **Decision G1:** an unrefined
      NEB pathway uses its converged `ts_energy_eh` as a first-pass ΔE‡ estimate, **ΔG‡ refused**
      (gEh null), labelled "NEB TS (unrefined estimate)"; an OptTS refine upgrades it. +6 vitest bites.
      See [ADR-018 §N4](wiki/architecture/adr-018-reaction-energy-reference.md).

---

## Explicit non-goals (for now)

- Windows/macOS support (Linux first; Tauri keeps the door open)
- Multi-user / collaboration features
- Bundling ORCA or its manual (licensing)
- Full-featured molecular drawing from scratch (symmetry-aware bond drawing, ring
  perception, etc.) — structure creation uses import + fragment placement + geometric
  manipulation (Phase 2.5), not free-hand sketching
