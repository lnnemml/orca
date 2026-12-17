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
`&Units "Bohr"`). It is 0.72 Å from the F end and 0.57 Å from the B end (HCOH case). With `! OptTS IRC` it holds the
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

- Unit check: the TS scaled ×1.889 gives the 1.889 ratio signature; the real files give 0.94–1.07.
- Identity tolerance: F vs B ends differ by 1.20 / 1.65 Å (max \|Δd\|) against the 10⁻⁶ Å "identical" tolerance;
  each end is 0.9–1.0 Å from the TS.
- The unconverged-endpoint row above is the "plausible-but-wrong frame" case: 0.72 Å off a minimum with exit 0.

## Contradictions with the manual

The manual (`resources/manual/6.1/contents/structurereactivity/irc.md.txt:130-137`) names the xyz/trj files
correctly but not `_IRC_F/B.property.txt`, does not say the TS is only in `_Full_trj`, and does not warn that the
default `MaxIter 20` can leave an endpoint unconverged under a normal termination.
