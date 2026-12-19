# ORCA IRC — what an `! IRC` run writes and what its endpoints are (rule #10, measured)

**Status:** measured 2026-12-17 by the wave-3 prober, ORCA **6.1.1** at `/opt/orca/orca` on the laptop,
GFN2-xTB (`! XTB`, through `/opt/orca/otool_xtb`), pinned per domain rule #8. Two real TSs: **HCN ⇌ HNC**
(3 atoms, imaginary −1426 cm⁻¹) and **HCOH → H₂ + CO** (4 atoms, −2157 cm⁻¹), each from an `! XTB OptTS Freq`
with exactly one imaginary frequency. Evidence: `~/orcastudio-probes/wave3-2026-12-17/p1*` (one dir per run,
`analysis.txt` in each). M = measured, I = inferred. Serves ADR-029 (B2, IRC endpoints as a geometry source).
No 7-atom case (the vinyl-alcohol OptTS did not converge), no DFT, no charged/open-shell system.

## Inputs that ran

```text
! XTB IRC
%pal nprocs 1 end
* xyzfile 0 1 ts.xyz
```

With no `%irc` block ORCA computes the initial Hessian numerically (`Initial displacement Hessian type ....
Compute numerically`). The longer variant added `%irc MaxIter 100  InitHess read  Hess_Filename "ts.hess" end`
(the OptTS `.hess`). `! XTB OptTS IRC` in one job was also run.

## Files (basename `input`) (M)

| File | Content |
|---|---|
| `input_IRC_F.xyz`, `input_IRC_B.xyz` | the endpoint of each direction, one frame, Å, 14 decimals |
| `input_IRC_F_trj.xyz`, `input_IRC_B_trj.xyz` | one frame per IRC iteration, Å, 6 decimals; **the TS frame is not in them** |
| `input_IRC_Full_trj.xyz` | reversed(`B_trj`) + TS + `F_trj` (exact) |
| `input_IRC_F.property.txt`, `input_IRC_B.property.txt` | **not in the manual**; many `$Geometry` blocks (Bohr), the **last** one is the endpoint |
| `input.property.txt` | the ordinary property file — see below |
| also | `input_IRC_F/B.gbw`, `.xtbrestart`; `input.hess` only when ORCA computed the Hessian |

- Every xyz frame's comment line is `Coordinates from ORCA-job input_IRC_F E  <energy>`, the energy in Eh (it
  equals the iteration table's `E(Eh)`).
- **Length unit is Å** (file format, and cross-checked: first F frame vs the TS, median distance ratio 1.003;
  a Bohr file would show 1.889).
- **Atom order equals the TS input order** in every file, including a run with the atoms permuted.
- `input_IRC_F.xyz` equals the last frame of `input_IRC_F_trj.xyz` to ≤ 5 × 10⁻⁷ Å (the trj's 6-decimal
  truncation); the same for B. The last `$Geometry` of `input_IRC_F.property.txt` equals `input_IRC_F.xyz` to
  4.7 × 10⁻⁷ Å after Bohr → Å.
- The `_IRC_*.property.txt` block count is **not** the trj frame count (52–405 blocks vs 14–100 frames: extra
  line-search geometries), so "frame k = block k" does not hold.

## `final_geometry` of an IRC job is the TS (M)

`input.property.txt` of a plain `! IRC` run holds **one** `$Geometry` — the input TS (0.0 Å at 6 decimals,
`&Units "Bohr"`). It is 1.11 Å from the F end and 1.33 Å from the B end (max \|Δd\|, HCOH case; recomputed in ADR-029 DESIGN round 2). With `! OptTS IRC` it holds the
optimization cycles (12 blocks) and the last is the optimized TS. So the app's `final_geometry` (last `$Geometry`
of `input.property.txt`) is **the TS, never an endpoint**; the endpoints exist only in the `_IRC_*` files.

## Endpoints are not guaranteed minima — and ORCA still exits 0 (M)

Each direction ends with one of two banners in `output.out`:

- `THE IRC HAS CONVERGED`
- `MAXIMUM NUMBER OF ITERATIONS REACHED - STOPPING IRC RUN`

The default is **`MaxIter 20`**. In both cases the run ends `****ORCA TERMINATED NORMALLY****` with process exit
code 0, so domain rule #6 (marker + normal termination) **cannot** tell a converged endpoint from a stopped one; the
per-direction banner is the only text signal. Each endpoint was then optimized (`! XTB Opt`) as the determiner:

| Case | Direction | Banner | Endpoint → its minimum |
|---|---|---|---|
| HCN, MaxIter 20 | F, B | max iterations | ΔE −1.7 × 10⁻⁴ / −7 × 10⁻⁵ Eh; max \|Δd\| 0.002 / 0.001 Å |
| HCOH, MaxIter 20 | F | converged | ΔE −7 × 10⁻⁶ Eh; 0.010 Å |
| HCOH, MaxIter 20 | **B** | **max iterations** | **ΔE −4.6 × 10⁻³ Eh (2.9 kcal/mol); 0.72 Å** |
| HCOH, MaxIter 100 + read Hessian | **B** | **max iterations** | ΔE −1.1 × 10⁻³ Eh; **0.24 Å** (a barrierless H₂ + CO tail) |
| HCN, MaxIter 100 + read Hessian | F, B | converged | ≤ 10⁻⁵ Eh; ≤ 0.0004 Å |

Bond connectivity (covalent radii × 1.2) did not change between an endpoint and its minimum in any case.

## The IRC PATH SUMMARY block (M, 8 outputs, read 2026-12-19, G1d probe)

One block per `output.out`, printed **after both directions finish** (not per direction), immediately before the
`SUGGESTED CITATIONS` list. Read from 8 IRC outputs: the six xTB probes (`p1a`, `p1a-m100`, `p1c`, `p1c-m100`, `p1d`,
`p1e` = `! OptTS IRC`) and the two research DFT jobs (`71eb295a` r2SCAN-3c both directions, `a7ae475b` wB97X-3c
forward only). Layout is identical in all of them (no DFT/xTB/OptTS difference, no scientific notation, no extra columns):

```text
---------------------------------------------------------------
                       IRC PATH SUMMARY
---------------------------------------------------------------
All gradients are in Eh/Bohr.

Step        E(Eh)      dE(kcal/mol)  max(|G|)   RMS(G)
   1        -5.503996   -73.181350    0.002811  0.001412
   ...
  21        -5.387374    0.000000    0.000060  0.000034 <= TS
   ...
  41        -5.471992   -53.098755    0.002554  0.001419

--------------------------------
SUGGESTED CITATIONS FOR THIS RUN
```

- **Rows.** `Step` runs 1..N. Order is **B reversed (B end first), the TS, then F (F end last)**; `N = nB + 1 + nF`, the
  TS row is step `nB + 1` and is marked with the suffix ` <= TS` (once per block). `nB`/`nF` equal the frame counts of
  `input_IRC_B_trj.xyz`/`input_IRC_F_trj.xyz` (`Full_trj` has N frames). Every non-TS row equals, digit for digit, the row of the
  direction's own iteration table (iteration 0 = the first displaced point; the B table runs outward from the TS).
- **A forward-only run** (`Direction forward`) has the TS as **row 1**, then F: the first row is not a B end. Locate the
  ends relative to the `<= TS` row, never by "first row = B". A backward-only run was not run (UNDETERMINED).
- **`dE` is relative to the TS row**: `dE = (E - E_TS) * 627.508` kcal/mol (max residual 6.21e-4 kcal with 627.508 (6.6e-4 with 627.5095) against the 6-decimal `E`, 8/8;
  not relative to the lowest point or the first row). Against the 12-decimal `Full_trj` energies the best constant is 627.508(1),
  not 627.5095 (a 2e-6 relative difference). The TS row's `dE` is exactly `0.000000`. dE is almost always negative but not always:
  `a7ae475b` step 2 (the first displaced F point) is **+0.974562**.
- **`E` agrees with the trj files**: `round(E_trj, 6) == E(Eh)` for every frame of every `_F_trj`/`_B_trj` (the comments hold 11-12 decimals);
  the end rows equal the last trj frames, and the TS row equals the `Full_trj` frame `nB` and the run's `FINAL SINGLE POINT ENERGY`.
- **Gradients** are in Eh/Bohr (file literal; the TS row equals the SCF `MAX gradient`/`RMS gradient` printed for the TS to the
  printed precision). They are the per-iteration values. A direction prints `THE IRC HAS CONVERGED` **iff its last iteration has
  max|G| < 0.002 and RMS < 0.0005 (Eh/Bohr)** (15/15 directions; `p1c-m100` B met max but not RMS and stopped at MaxIter).
  The TS row's own gradient is not data: it is small (3e-6 .. 1.8e-4) except in the forward-only run, where it printed `0.000000`
  although the SCF gradient at the TS was 5e-5.
- **Parsing.** Columns are not fixed width after `E`: a dE with a 2-digit integer part shifts the last two columns one place.
  Split on whitespace; stop at the first line that is not a row (the blank line before the 32-dash terminator). Rows are
  55-56 characters, 61 with the tag. One block per output; a restart is UNDETERMINED.
- The block does not mark which end is converged: the per-direction banner above it is the only text signal (see
  "Endpoints are not guaranteed minima"). A max-iterations end has the same row shape.

## F / B is not reactant / product (UNDETERMINED as a rule)

In all four observations the F end was the higher-energy one (HCN: F = HNC; HCOH: F = HCOH, B = H₂ + CO), but
**the sign relative to the stored `.hess` imaginary mode flips between the two TSs** (HCN: F along +mode, cos +1.000;
HCOH: F along −mode, cos −1.000). Two TSs cannot settle a rule. The app must not label F/B as reactant/product;
identify the ends by comparison with known geometries (connectivity, energy).

## Artifact collection (M, `src-tauri/src/artifacts.rs` patterns evaluated on the produced names)

- Pulled: `input_IRC_F/B/Full_trj.xyz` (by `*_trj.xyz`), `input_IRC_F/B.property.txt` (by `*.property.txt`).
- **Missed: `input_IRC_F.xyz`, `input_IRC_B.xyz`** (no pattern). No information is lost — the last trj frame and the
  last property `$Geometry` carry the same endpoint — but a reader looking for `_IRC_F.xyz` in a remote job dir will
  not find it.
- `results.rs` reads the trajectory only by the exact name `input_trj.xyz`, so the IRC trj files do not collide with
  the optimization-trajectory reader (with `! OptTS IRC`, `input_trj.xyz` is the OptTS trajectory).

## Negative controls (M)

- Unit check: the TS scaled ×1.889 gives the 1.889 ratio signature. The real **first** frames and blocks give
  0.997–1.005. The **last** ones give 0.95–1.50 (table below), which is why the witness is the first.
- Identity tolerance: F vs B ends differ by 1.20 / 1.65 Å (max \|Δd\|) against the 10⁻⁶ Å "identical" tolerance.
  Each end lies **0.9–1.9 Å** (max \|Δd\|) from the TS. For HCOH the F end lies 1.11 Å from it, and the B end 1.33 Å (MaxIter 20) or 1.89 Å (MaxIter 100).

## The first `$Geometry` of an `_IRC_*.property.txt` is the unit witness (M, DESIGN round 1 of ADR-029, 2026-12-18)

*(The app takes the same principle from the trj file, not this property file: DFT runs do not write it. See the
next section and ADR-029 E5.)*

Recomputed over all 14 direction files of the probe runs (pure Python over `p1*`; pairs > 0.9 Å, the `mo`-reader rule):

| Block | max \|Δd\| from the TS | Median distance ratio to the TS |
|---|---|---|
| The **last** block (the endpoint) | 0.9–1.9 Å | **0.95–1.50** (HCOH B: 1.50; m100 run: 1.48) |
| The **first** block | **≤ 0.089 Å** (0.066–0.089) | **0.997–1.005** |

So an endpoint compared with the TS cannot tell Bohr from Å. A skipped conversion of the HCOH B end gives
1.50 × 1.889 = 2.84, while the real end already sits at 1.50. The first block of the same file can: it is close to
the TS, and it shares the file's unit literal. ADR-029 §2 uses it.
- The unconverged-endpoint row above is the "plausible-but-wrong frame" case: 0.72 Å off a minimum with exit 0.

## DFT IRC runs: no `_IRC_*.property.txt` (M, the two research jobs, read 2026-12-18)

The layout above is that of **xTB** runs. The two research DFT IRC job dirs hold only:
- `input_IRC_F_trj.xyz` (and `_B_trj.xyz` when both directions ran);
- `input_IRC_Full_trj.xyz` (when both directions ran);
- `input.property.txt` (one `$Geometry`, the TS);
- `input_atom*.property.txt`.

There is **no `input_IRC_F|B.property.txt`**. The absence of `_IRC_F|B.xyz` is explained by the collect filter
(§ Artifact collection), not by ORCA. The jobs:
- `71eb295a` — r2SCAN-3c, both directions;
- `a7ae475b` — wB97X-3c, `Direction forward`.

The `*.property.txt` pattern did pull other property files into the same dirs, so the IRC ones were most likely
never written (I: an xTB sub-job artifact). Measured from the trj files against the TS (`input.inp`'s `* xyz`; pairs
> 0.9 Å):

| Job | Direction | Frames | First frame: max \|Δd\|, median ratio | Last frame: max \|Δd\|, median ratio |
|---|---|---|---|---|
| `71eb295a` | F | 19 | 0.294 Å, 0.9986 | 0.675 Å, 0.9946 |
| `71eb295a` | B | 20 | 0.294 Å, 1.0022 | 0.455 Å, 1.0022 |
| `a7ae475b` | F | 6 | 0.453 Å, 1.0014 | 0.457 Å, 1.0010 |

- **The first DFT step is larger than xTB's:** 0.29–0.45 Å, against ≤ 0.089 Å. So a unit witness must be
  **ratio-only**. A Δ threshold would refuse a real DFT run.
- **A one-direction IRC** (`Direction forward`, `a7ae475b`) writes the `FORWARD IRC` heading and its banner only,
  `F_trj` only, and no `Full_trj`.
- **The banners and headings** (`FORWARD IRC` / `BACKWARD IRC`, then `THE IRC HAS CONVERGED` or
  `MAXIMUM NUMBER OF ITERATIONS REACHED`) are the same on both DFT outputs as on xTB.
- **So the trj last frame is the one endpoint source present for xTB and DFT alike** (ADR-029 E5).

## "Converged" is ORCA's gradient criterion, not a minimum (M, the research DFT runs, read 2026-12-19, G1 live check)

- **`a7ae475b` F** (wB97X-3c, `Direction forward`) prints `THE IRC HAS CONVERGED` after 6 frames.
  - In its IRC PATH SUMMARY the first step after the displacement went **up** by 0.974562 kcal/mol. The whole descent
    is only −1.377478 kcal/mol.
  - The criterion met is the IRC gradient: max|G| 0.001560 < 0.002, RMS 0.000473 < 0.0005.
  - The structure is still on the flat region next to the TS: it is 0.457 Å (max |Δd|) from the TS.
- **`71eb295a`** (r2SCAN-3c): F converged at its own iteration 18 (row 40 of the combined PATH SUMMARY, which lists B reversed, then the TS,
  then F), 8.61 kcal/mol below the TS. B stopped at its 20th frame,
  −1.70 kcal/mol, with max|G| 0.003272.
- **An Opt from the non-converged `71eb295a` B end** reached the same reactant, but in a different, unfolded
  conformer: 8.05 kcal/mol below the TS, RMSD 1.25 Å from the end. On a flat surface the Opt does not stay in the
  conformer basin connected to the TS.

So a "converged" end is a geometry on the reaction path, not a stationary point. A Freq from it needs an Opt first;
the app makes such a Freq P3 PROPOSED. The values come from each run's IRC PATH SUMMARY in `output.out`, as read by
the research session on 2026-12-19.

## Contradictions with the manual

The manual (`resources/manual/6.1/contents/structurereactivity/irc.md.txt:130-137`) names the xyz/trj files
correctly but not `_IRC_F/B.property.txt`, does not say the TS is only in `_Full_trj`, and does not warn that the
default `MaxIter 20` can leave an endpoint unconverged under a normal termination.
