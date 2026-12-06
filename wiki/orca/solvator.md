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
research run; its content has not been read yet (UNDETERMINED).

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
| `input.solvator.xyz` (xmol xyz, "Final structured saved to") | Å (xyz format) | **not seen yet** — no local job dir has it |
| last `$Geometry` of `input.property.txt` | Bohr (unit literal) | in all 12 local jobs |

**UNDETERMINED:** whether the two hold the same coordinates, and the `.xyz` comment-line format.
No job dir has both files (the `.xyz` was not collected before the artifact pattern below, and the
uni server is down). The first remote SOLVATOR job run after `24c3b0e` brings both down; compare
them then (same atom count and order, max |Δ| after Bohr→Å) and record the result here.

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
