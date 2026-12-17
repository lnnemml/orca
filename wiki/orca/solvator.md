# ORCA SOLVATOR — explicit solvent cluster around a solute (rule #10, measured)

Recorded from **one real run**, not the manual: job `b7bf6c4d-76f9-4291-9658-cb3899b18fec`, ORCA
**6.1.1** on the uni server (task-spooler slot 0), 2026-12-01, from the sultone research run. The job
dir on the laptop holds only what the remote download brought down (`input.inp`, `output.out`,
`input.property.txt`, the markers). The `input.solvator*.xyz` files were **not** collected because no
artifact pattern named them at the time; the facts below come from `output.out` and
`input.property.txt`.

## The input form that ran

```text
! XTB ALPB(DMF)
%pal nprocs 24 end
%maxcore 2300
%SOLVATOR NSOLV 4 END
* xyz 0 1
…27 atoms (a sultone + K⁺)…
*
```

A one-line `%SOLVATOR … END` block (upper case). `NSOLV 4` = four solvent molecules. The solvent is
taken from the implicit-solvent keyword (`ALPB(DMF)` here): `output.out` prints `Solvent chosen:
N,N-DIMETHYLFORMAMIDE`.

## What ORCA does (from `output.out`)

1. **SOLVATOR stage** (`* ORCA Solvator *` banner, `output.out` ~line 245 on):
   `Number of solvent molecules to be added: 4`, `Method used to add the solvent: docking`,
   `Number of atoms of solvent molecule: 12 atoms`, the DMF monomer coordinates in Å, a solute
   radius (5.65 Å) and an ellipsoid. Then one docking iteration per added molecule (Energy in Eh,
   Einter and dE in kcal/mol); here 4 iterations, ~404 s in total.
2. Line 285: `Final structured saved to        :             input.solvator.xyz`
   (sic — "structured"), then `****ORCA-SOLVATOR TERMINATED NORMALLY****`.
3. **The requested calculation then runs on the CLUSTER**, not on the input solute: the `!` line
   asks for no job type, so it is a `* Single Point Calculation *` with xTB (`otool_xtb … --alpb DMF`)
   on the 75-atom cluster. The job ends with the ordinary `****ORCA TERMINATED NORMALLY****`.

A second file, `input.solvator.solventbuild.xyz`, was seen in the job dir on the server by the
research run; its content is measured below (§ The xyz files and the solvent split).

## What `input.property.txt` holds — the cluster

One `$Geometry` block, `&NAtoms 75`, coordinates in **Bohr** (the file literal, as for every
`.property.txt` — `parse-sources.md`). Checked numerically against the input:

- **Rows 1–27 are the solute, in input order**, and equal the input `* xyz` after Bohr→Å to
  1.8 × 10⁻⁸ Å — with the default settings SOLVATOR did not move or re-center the solute.
- **Rows 28–75 are 4 blocks of 12 atoms**, each C₃H₇NO (DMF): 27 + 4 × 12 = 75.
- **Every row carries a fragment tag**: `C(1)`, …, `H(5)` — fragment 1 is the 27 solute rows,
  fragments 2–5 are the four DMF (12 rows each). The readers strip the tag (`elements.rs`); nothing
  uses it yet.

So the single-structure post-condition (`property.rs` atom count vs the input `* xyz`) rightly
refuses it: `length mismatch in geometry: expected 27, got 75`.

### Across all 12 local SOLVATOR jobs (2026-12-06, W1-S sweep, read-only)

All are `! XTB ALPB(DMF)` single points with one `$Geometry`: nine 27-atom solutes + `NSOLV 4`
(75 atoms), three 39-atom solutes + `NSOLV 1` (51 atoms). In every one the first N rows are the
input solute in input order. The solute's largest per-atom displacement from the input:

- **default settings (11 jobs): ≤ 3.8 × 10⁻⁸ Å** — the solute is kept fixed;
- **`FIXSOLUTE FALSE` (job 979d5669, the only one): up to 1.13 Å** (row 27, K⁺; the next largest an O
  row, 1.12 Å) — SOLVATOR moves the solute too. Same element order.

Measured by `results::tests::real_solvator_dirs_all_yield_a_verified_cluster` (`#[ignore]`, reads
`~/.local/share/orcastudio/jobs`).

### The solvent covalent-ratio band (W1-S Part B, same 12 jobs)

For each solvent row: the distance to its nearest neighbour anywhere in the cluster, divided by the
sum of the two atoms' Cordero 2008 covalent radii. Over all solvent rows of the 12 jobs (property
`$Geometry`, Bohr → Å):

| Coordinates | Ratio range |
|---|---|
| correct (Å) | **0.857–1.036** |
| Bohr→Å skipped (×1.889) | 1.620–1.958 |
| spurious ×0.529 | 0.454–0.548 |

(The W1-S verifier, over a wider row set, measured 0.830–1.036 and 1.569–1.958.) The reader's band
[0.6, 1.3] sits between them with margin on both sides; it is the unit guard for a one-atom solute,
which has no interatomic pair for the ratio classifier. The solute's median distance ratio vs the
input is 0.998 even in 979d5669 (moved solute; range 0.843–1.115, verifier).

## The two cluster sources

| Source | Unit | Status |
|---|---|---|
| `input.solvator.xyz` (xmol xyz, "Final structured saved to") | Å (xyz format) | measured 2026-12-17 (two local probe runs, below) |
| last `$Geometry` of `input.property.txt` | Bohr (unit literal) | in all 12 local research jobs and both probe runs |

The two hold the same cluster: same atom count and element order, max |Δ| after Bohr→Å
1.7 × 10⁻⁸ Å and 3.3 × 10⁻⁸ Å (probe runs below). (The 12 research jobs still have no `.xyz`; they
ran before the artifact pattern.)

## The xyz files and the solvent split (measured 2026-12-17)

Two local runs by the wave-3 prober, ORCA 6.1.1, GFN2-xTB, `%pal nprocs 4`: **methanol in
`ALPB(water)`, `NSOLV 3`** (6 + 3 × 3 = 15 atoms, ~3 min) and **acetate (charge −1) in `ALPB(DMF)`,
`NSOLV 2`** (7 + 2 × 12 = 31 atoms, ~2.5 min). Evidence:
`~/orcastudio-probes/wave3-2026-12-17/p2a-methanol-water/`, `p2b-acetate-dmf/` (`analysis.txt`).
Serves ADR-029 (B3, a SOLVATOR cluster with a chosen solvent subset as a geometry source).

- **Files at the end:** `input.solvator.xyz`, `input.solvator.solventbuild.xyz`, `input.property.txt`,
  plus `.gbw`, `.xtbrestart`, `.bibtex`. Transient `input.solvator.struc<k>.preopt16.*` files exist
  only during the run.
- **`input.solvator.xyz`:** one frame, N = n_solute + NSOLV × n_monomer; the comment line is only the
  last docking iteration's energy in Eh (`-23.499404`), no charge or multiplicity; 20 decimals.
- **`input.solvator.solventbuild.xyz`:** the growth sequence — frame k is the solute plus k solvent
  molecules (comment `Energy <Eh>`, equal to the docking table's energy for that iteration). Its last
  frame equals `input.solvator.xyz` exactly. **Earlier frames are not prefixes of the final cluster:**
  solvent molecules placed earlier move when later ones are added (0.32–1.03 Å); the solute rows do not.
- **Layout:** rows 0..n−1 are the solute in input order, unchanged (≤ 4.4 × 10⁻¹⁶ Å, default
  `FIXSOLUTE`). The solvent follows as **contiguous blocks of exactly n_monomer atoms**, each in the
  monomer's element order as `output.out` prints it under "Coordinates of solvent in Angstroem"
  (water O H H; DMF C N C C O H×7).
- **The molecule key is the fragment tag** in `input.property.txt` (`C(1)`, `O(2)`, …): the solute is
  fragment 1, the added molecules 2, 3, … in order, and the tags equal the block layout in both runs
  (`[1]×6 [2]×3 [3]×3 [4]×3`; `[1]×7 [2]×12 [3]×12`). `output.out` prints no per-molecule atom list —
  only the `Iter Energy(Eh) Einter dE Time(min)` table.
- **Bond perception agrees** (covalent radii × 1.2): the connected components of the cluster are exactly
  [solute][block 1]…[block N], and no bond crosses a block boundary. **Negative control:** shifting the
  block boundary by ±1 atom makes the check fail in both systems (3–8 crossing bonds). H-bonds seen
  (O···H 1.6–2.0 Å) stay well above the 1.16 Å cutoff; a tightly packed cluster could in principle join
  two molecules under × 1.2, so the fragment tag is the primary key and bond perception the
  post-condition.

## How the app handles it

- `results::parse_and_store` routes a job whose input has a `%solvator` block
  (`input_has_solvator`: case-insensitive, the whole word after `%`, not inside a `#` comment) past
  the single-structure readers, like GOAT: `NoArtifact`, the job stays `completed`, no results row,
  no false "parse failed". The cluster is stored nowhere.
- The job page reads the cluster **for display only** with the `read_solvator_cluster` command
  (`parse/solvator.rs`, `wiki/modules/artifact-readers.md`): `input.solvator.xyz` when present,
  else the property `$Geometry`, Bohr → Å once at the reader boundary, the source returned with the
  cluster. Post-condition: the first N rows must be the input elements in order; the solute's
  interatomic distances must not show the Bohr↔Å ratio signature (the `mo` reader's classifier) nor
  any other uniform scale (median distance ratio outside 1 ± 0.08); and every solvent row's
  nearest-neighbour distance / covalent-radius sum must lie in [0.6, 1.3] (the band below). A moved
  solute (`FIXSOLUTE FALSE`, median ratio 0.998) is reported as `solute_max_delta_angstrom`, not
  rejected. The job page shows it in `SolvatorClusterPanel` (solute in element colours, solvent in one
  colour, "Save .xyz"; `modules/results-ui.md`).
- `artifacts::ARTIFACT_PATTERNS` includes `input.solvator*.xyz`, so a remote SOLVATOR job brings
  `input.solvator.xyz` and `input.solvator.solventbuild.xyz` down and a curated export includes them.
  The cluster reader takes only `input.solvator.xyz`.
- **Not decided:** whether the cluster becomes a result, a source geometry for a follow-up job, or
  both (and choosing a solvent subset, B3). That is a design fork for ADR-029 (wave 3 of the post-M5
  plan, `log.md` 2026-12-05 and 2026-12-06).
