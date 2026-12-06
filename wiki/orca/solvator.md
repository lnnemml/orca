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
  1.8 × 10⁻⁸ Å — SOLVATOR did not move or re-center the solute.
- **Rows 28–75 are 4 blocks of 12 atoms**, each C₃H₇NO (DMF): 27 + 4 × 12 = 75.

So the single-structure post-condition (`property.rs` atom count vs the input `* xyz`) rightly
refuses it: `length mismatch in geometry: expected 27, got 75`.

## How the app handles it

- `results::parse_and_store` routes a job whose input has a `%solvator` block
  (`input_has_solvator`: case-insensitive, the whole word after `%`, not inside a `#` comment) past
  the single-structure readers, like GOAT: `NoArtifact`, the job stays `completed`, no results row,
  no false "parse failed". The cluster is stored nowhere.
- `artifacts::ARTIFACT_PATTERNS` includes `input.solvator*.xyz`, so a remote SOLVATOR job brings
  `input.solvator.xyz` and `input.solvator.solventbuild.xyz` down and a curated export includes them.
- **Not decided:** whether the cluster becomes a result, a source geometry for a follow-up job, or
  both. That is a design fork for a later ADR (wave 3 of the post-M5 plan, `log.md` 2026-12-05).
