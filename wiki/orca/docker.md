# ORCA DOCKER — the `%DOCKER` block syntax and its outputs (rule #10, measured)

**Status:** measured 2026-12-17 by the wave-3 prober, ORCA **6.1.1** at `/opt/orca/orca` on the laptop, GFN2-xTB,
pinned per domain rule #8. Host methanol (6 atoms), guest water (`guest.xyz`), `! XTB QUICKDOCK`; the quick
comparisons added `SWARMMAXITER 2 SWARMMINITER 1 NOPT 1`. Evidence: `~/orcastudio-probes/wave3-2026-12-17/p3*`.
M = measured, I = inferred. Serves the ADR-027 W3-D amendment (the header grammar's nested sub-block `END`) — research
item A2 (`%DOCKER GRIDCENTERATOMS {26} END ALLOWMETALCOORD TRUE END` was refused by R1).

## A brace-list sub-keyword takes its own `END` (M)

```text
%DOCKER GUEST "guest.xyz" GRIDCENTERATOMS {0} END ALLOWMETALCOORD TRUE END
```

```text
%DOCKER
  GUEST "guest.xyz"
  GRIDCENTERATOMS {0} END
  ALLOWMETALCOORD TRUE
END
```

- The one-line and the multi-line form **parse identically**: the same echo `Grid Center (x,y,z) -0.730, -0.012,
  -0.000 Angs`, `****ORCA-DOCKER TERMINATED NORMALLY****`, `****ORCA TERMINATED NORMALLY****`, exit 0.
- The inner `END` closes the brace list only; the block needs its own final `END`. `{0:2 5} end` (lower case, a range
  plus a list) is accepted too.
- **ORCA is strict inside `%DOCKER`** — every malformed variant is a hard error, none is ignored:

| Variant | ORCA's reaction |
|---|---|
| inner `END` missing (one-line or multi-line) | `Error in [DOCKER] block - Scan_GridAtoms - Line N (ALLOWMETALCOORD)`, `Unknown error in DOCKER block - check syntax!`, exit 126 — the list parser consumes tokens until the first `END` |
| an extra `END`, so `ALLOWMETALCOORD TRUE END` falls outside the block | `ERROR: expect a '$', '!', '%', '*' or '[' in the input  Line 3 of input.inp (ALLOWMETALCOORD)` |
| unknown key `BOGUSKEY TRUE` | `Unknown identifier in DOCKER block line 3: Last token : BOGUSKEY` |
| bad value `ALLOWMETALCOORD MAYBE` | `Invalid assignment in DOCKER block line 3: Last token : MAYBE` |

`ALLOWMETALCOORD` has no echo in `output.out`; the `MAYBE` rejection is what shows it is parsed.

(I) A header grammar that ends the `%DOCKER` block at its first `END` mis-splits every valid input with a brace list.

## `GRIDCENTERATOMS` is 0-based, and an out-of-range index crashes ORCA (M)

`{0}` and `{1}` give grid centres 1.421 Å apart — the input's C–O bond — and their distances to the centroid-run centre
equal |C − centroid| and |O − centroid|; so `{0}` is the first atom (the same base as `%geom`,
`wiki/orca/constraints.md`). **`{6}` on a 6-atom host segfaults** (exit 139, a core dump, no message; only index = n was run). The printed
`Grid Center` is in an internal frame, not the input frame (an explicit `GRIDCENTER 1.0, 2.0, 3.0` prints
(−2.005, −1.132, −3.000)); the frame is UNDETERMINED, so never compare it with input coordinates.

## `BIAS { B i j [Rmin E] } END` — which atom, which base (M, follow-up probe 2026-12-17)

Evidence: `~/orcastudio-probes/wave3-2026-12-17/p4-docker-indices/` (about 30 runs; host HC5N, 7 atoms, linear; guest
HCN; `FIXHOST TRUE`).

Forms run: `B i j` and `B i j Rmin E` (0 or 2 trailing values, 21 runs). The manual's third value `alpha` was never run.

In plain DOCKER, `i` is a **guest** atom and `j` a **host** atom. Both are **0-based**, each counted within its own
structure; the manual says "the first atom numbers from GUEST and HOST in that order". The echo is
`Bond bias added atom1 atom2: i j`.

- **Determiners.** Under the wrong base, and with the roles swapped, the predicted pair stays far apart in the same
  file:

  | Bias | Measured pair distance | 1-based pair | Roles swapped | Unbiased |
  |---|---|---|---|---|
  | `B 2 4 1.0 1000` (guest N to host C4) | **1.23 Å** | 2.65 Å | — | 4.60 Å |
  | `B 1 2 1.0 1000` | **1.29 Å** | 2.48 Å | 2.67 / 2.73 Å | — |

  Guest index 0 is accepted, which a 1-based reading cannot be.
- **Out of range — no segfault, but not all of it is refused:**
  - a guest index ≥ n_guest → `WARNING: Atoms chosen for bond bias do not exist.`, exit 25;
  - **a host index in [n_host, n_host + n_guest) is silently accepted**, exit 0. It is checked against the complex,
    so it names a guest atom (I). The app must range-check the host index against n_host itself.
  - `B 0 7` with 7 host atoms (guest atom 0 paired with itself) fails the docking, exit 1.

## `%DOCKER` as a SOLVATOR modifier (M)

The research's use: `%SOLVATOR NSOLV n END` + `%DOCKER … END`, with no `GUEST` (SOLVATOR supplies the solvent).
Measured on the solute HC5N–K⁺ (8 atoms) with one water, `ALPB(Water)`:

- **`GRIDCENTERATOMS {k}` indexes the solute, 0-based.** `{8}` on the 8-atom solute segfaults (exit 139), although the
  complex has 11 atoms, so it is not a complex index. There is no `Grid Center` echo in this mode.
- **It does not by itself put the solvent at atom k.** With `{7}` (K) and the default grid extent the water sat 5.6 Å
  from K; with `GRIDEXTENT 6`, 2.53 Å. With no `GRIDCENTERATOMS` it sat at the H end, 12.6 Å away.
- **`BIAS { B i j }`: `i` = a solvent-molecule atom**, in the monomer order printed under "Coordinates of solvent"
  (water O, H, H); **`j` = a solute atom**. Both are 0-based.
  - `B 1 7 2.0 200`: water H 2.12 Å from K, against 3.20 Å unbiased; the 1-based pair stays at 3.14 Å.
  - `B 0 6`: O 2.30 Å from N, against 9.80 Å unbiased.
  - A solvent index of 3 (water has 3 atoms) gives exit 25.
- **A silent failure with exit 0 (rule #9; measured with NSOLV 1 only).** Two inputs place no solvent at all:
  - a too-small `GRIDEXTENT 3` around a mid-chain atom or K;
  - a solute BIAS index equal to n_solute (`B 0 8`).

  What ORCA then does:
  - the docking table shows `0.000000  11908.966228`;
  - `input.solvator.xyz` gets `XX` rows, and xtb fails with `Could not parse coordinates`;
  - `output.out` prints `****ORCA-SOLVATOR TERMINATED NORMALLY****` but **not** `****ORCA TERMINATED NORMALLY****`;
  - the exit code is 0.

  The app's completion check matches the exact substring `ORCA TERMINATED NORMALLY` (`local_backend.rs:44`;
  `remote/classify.rs` row 6), which `ORCA-SOLVATOR TERMINATED NORMALLY` does not contain. So rule #6 marks such a
  job failed. The cluster reader's post-condition (`parse/solvator.rs`, known elements) would also refuse the `XX`
  rows.
- `GRIDCENTERATOMS` with index = n (the count) segfaults in both modes; larger indices were not run. `BIAS` out of
  range never segfaulted (4 runs). A partial placement (one molecule of NSOLV > 1 failing) has not been seen. The
  research's NSOLV-4 run below placed all four molecules, so the failure mode of a partial placement stays
  UNDETERMINED.
- `ALLOWMETALCOORD TRUE` had no observable effect in these runs (UNDETERMINED). Non-default `CLUSTERMODE` was not run.

## Several sub-blocks (M)

`GRIDCENTERATOMS {…} END` and `BIAS {…} END` may both appear, in either order, with scalar keys before or after them.
Each brace list has its own `END`, and the block has one more. Both orders give the same `Grid Center` echo in plain
DOCKER and an identical SOLVATOR geometry (`diff` empty). A forgotten block `END` gives
`Unrecognized symbol in DOCKER block … Last token : *`, exit 50.

## Outputs (M)

| File | Content |
|---|---|
| `input.docker.xyz` | the best structure, one frame, **host rows first, then guest rows**; comment = its energy (Eh) |
| `input.docker.struc1.all.optimized.xyz` | the optimized candidates sorted by interaction energy; comment `k Eopt=<Eh> (Eh) Einter=<kcal/mol>`; frame 0 = `input.docker.xyz` |
| `input.docker.struc1.all.preoptimized.xyz`, `…all.swarm.xyz` | the earlier stages (42 frames each here) |
| `input.property.txt` | **307 bytes, `&Status "Running"`, no `$Geometry`** |

- The job ends after docking; nothing else runs. The host is re-optimized unless `FIXHOST TRUE` (0.015 Å moves
  without it, 10⁻⁷ Å with it).
- ORCA contradicts itself in the summary: "The lowest energy structure was 1" while the table labels the same energy
  structure 2. The file is authoritative, not the label.
- **Consequence:** the app's final-geometry reader (last `$Geometry` of `input.property.txt`) has nothing to read on a
  DOCKER job. A docked structure as a geometry source needs its own reader of `input.docker.xyz`.

## Contradictions with the manual

- `%DOCK DOCKLEVEL COMPLETE END` (a manual tip) → `ERROR: Unknown identifier % DOCK`; the block is `%DOCKER`.
- The keyword table's `RAMDOMSEED` is a typo: it is rejected, `RANDOMSEED TRUE` works.

## Other brace-list sub-keywords (candidates from the manual, NOT MEASURED)

`%geom Hybrid_Hess {…} end`, `%scf ROHF_REF {…} end`, `%goat` atom lists, `%qmmm QMAtoms {…} end` (and
`QMCoreAtoms`, `ActiveCoreAtoms`, `HFLayerAtoms`), fragment lists `1 {0:12} end`, `GhostFrags {1} end`,
`%mdci Covalent {0 4} {8 12} end`, `%scf rotate {…} end`, `%irc Monitor_Internals {B 0 1} … end`. Each needs its own
run before the app's grammar admits it.

The app's use of these facts (grammar, R6 ranges, the forks on `GUEST` and `GRIDCENTER`) is the ADR-027 W3-D
amendment ([adr-027](../architecture/adr-027-mcp-orchestration-server.md)).

## A real NSOLV-4 run through MCP (M, 2026-12-18, the W3-D live check)

Job `b40ce1af…`, Local, 8 ranks, `%maxcore 1600`:
- **Source:** the research TS C–C·K⁺ (`job:d316e31a…`, 27 atoms, atom 26 = K⁺).
- **Header:** `! XTB ALPB(DMF)`, `%SOLVATOR NSOLV 4 END`,
  `%DOCKER GRIDCENTERATOMS {26} END ALLOWMETALCOORD TRUE END`.
- **The `%DOCKER` line reached ORCA unchanged.**

Results:
- `output.out` adds 4 molecules: the four docking rows have Einter −6.16 / −16.33 / −8.00 / −8.92 kcal/mol.
- Both terminators are present: `ORCA-SOLVATOR TERMINATED NORMALLY` and `ORCA TERMINATED NORMALLY`. `.exit_code` 0,
  446 s.
- `input.solvator.xyz` has 75 atoms = 27 + 4 × 12, with no `XX` rows.

**Reproducibility.** It matches the 2026-12-02 uni run of the same input (`5029c937…`, built by hand then): the same
four Einter and the same final energy, −113.53787257065 Eh.

**A warning.** ORCA prints `WARNING: DOCKER requires XTB acc parameter to be at most 0.2!` (`output.out` line 195).
The numbers above are unaffected; what the warning changes is UNDETERMINED.
