# IRC fixtures — ADR-029 Part I §2 (unit G1)

Real ORCA 6.1.1 IRC runs, copied read-only on 2026-12-18 for the IRC endpoint reader
(`src/parse/irc.rs`), the stored per-direction verdict (`ParsedResults.irc`, parser v8) and the
`job:<id>/irc:F|B|TS` sources (`src/mcp/resolve.rs`). Tests: `parse/irc/tests.rs`,
`mcp/irc_source_tests.rs`. Measurements: `wiki/orca/irc.md`.

On 2026-12-19 (unit G1d, ADR-029 §2a) the `output.out` excerpts of `p1c`, `p1e`, `71eb295a` and
`a7ae475b` were extended, verbatim and contiguous, through the `IRC PATH SUMMARY` block and the
`SUGGESTED CITATIONS FOR THIS RUN` line after it (the ranges below), for the end's detail
(`src/parse/irc/path_summary.rs`, parser v9; tests `parse/irc/path_summary/tests.rs`). The earlier
lines are unchanged. `p1d` is not extended (no test reads its block).

Only the files the tests read were copied. A file named `output.out` here is an **excerpt** (the
contiguous line range below, verbatim), as in `goat/`; the full outputs are not committed. A
`input.property.txt` marked "lines 1–42" is the verbatim head of the file through the end of its one
`$Geometry` block (the TS); the population, energy and Hessian blocks after it are not committed.
Every other file is a whole, byte-identical copy.

## xTB probes — `~/orcastudio-probes/wave3-2026-12-17/` (GFN2-xTB through ORCA, laptop)

| dir | source | what it is | files |
|---|---|---|---|
| `p1c-h2co-irc/` | `p1c-h2co-irc/` | HCOH → H₂ + CO, `! XTB IRC`, default MaxIter 20: **F converged, B stopped at max iterations** | `input.inp`, `ts.xyz`, `input.property.txt`, `input_IRC_F_trj.xyz` (14 frames), `input_IRC_B_trj.xyz` (20), `input_IRC_F.xyz`, `input_IRC_B.xyz`; `output.out` = lines 710–816 |
| `p1d-hcn-permuted/` | `p1d-hcn-permuted/` | HCN ⇌ HNC with the atoms permuted (H, C, N), `%irc MaxIter 100`: both converged | `input.inp`, `ts.xyz`, `input_IRC_F_trj.xyz`, `input_IRC_B_trj.xyz`; `output.out` = lines 700–787 |
| `p1e-hcn-optts-irc/` | `p1e-hcn-optts-irc/` | `! XTB OptTS IRC` in one job (inline `* xyz` guess; `final_geometry` = the optimized TS): both converged | `input.inp`, `input.property.txt` (12 `$Geometry`), `input_IRC_F_trj.xyz` (26), `input_IRC_B_trj.xyz` (26); `output.out` = lines 5180–5533 (the `OPTIMIZATION RUN DONE` marker and the IRC region) |

The probes ran `* xyzfile 0 1 ts.xyz`; `p1c`'s tests inline `ts.xyz` as `* xyz 0 1` (the form the
app writes). `p1d` is used against its own `ts.xyz` only (no property file copied).

## Research DFT jobs — `~/.local/share/orcastudio/jobs/` (job dirs only; the database was never opened)

| dir | source job dir | what it is | files |
|---|---|---|---|
| `dft-71eb295a/` | `71eb295a-63d6-42f1-a509-48737e342c8f` | r2SCAN-3c CPCM(DMF) IRC, 26 atoms, charge −1: **F converged, B max iterations** | `input.inp`, `input_IRC_F_trj.xyz` (19 frames), `input_IRC_B_trj.xyz` (20); `input.property.txt` = lines 1–42; `output.out` = lines 2165–2280 |
| `dft-a7ae475b/` | `a7ae475b-9823-45eb-90a1-96bd87e7d3db` | wB97X-3c CPCM(DMF) IRC, `Direction forward`: **F converged, no BACKWARD heading, no `_B_trj`** | `input.inp`, `input_IRC_F_trj.xyz` (6); `input.property.txt` = lines 1–42; `output.out` = lines 2263–2300 |

Neither DFT dir has an `_IRC_*.property.txt`: ORCA wrote none (ADR-029 E5).

## The unit witness on these files (median distance ratio to the TS, pairs > 0.9 Å)

| case | dir | first frame | last frame |
|---|---|---|---|
| p1c | F | 0.9965 | 0.9559 |
| p1c | B | 1.0053 | **1.5018** |
| p1e | F | 1.0028 | 0.9631 |
| p1e | B | 0.9974 | 0.9456 |
| 71eb295a | F | 0.9986 | 0.9946 |
| 71eb295a | B | 1.0022 | 1.0022 |
| a7ae475b | F | 1.0014 | 1.0010 |

The TS is `final_geometry` (the property file's last `$Geometry`, Bohr → Å). The first frame is the
witness; the last frame of the HCOH B end already sits at 1.50 and cannot be told from a unit error.
