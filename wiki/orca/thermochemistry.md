# ORCA 6.1.1 thermochemistry: pressure, quasi-RRHO, keys, solvation — measured

Rule #10 record for B11 (the profile table). Every fact below comes from a **real ORCA run** on the dev laptop, not
from the manual. Where the manual and the run agree it is still the run that is cited.

**Environment (2026-12-14):** `/opt/orca/orca` → `Program Version 6.1.1 - RELEASE`, laptop (i5-12500H), each run in its
own directory, `OMPI_MCA_hwloc_base_binding_policy=none taskset -c 8 /opt/orca/orca job.inp` (E-core; the first run
used `-c 8,9` with `%pal nprocs 2`, see "Side facts"). Scratch (not in the repo):
`/tmp/claude-1000/-home-laptop-Documents-orca-studio/3c4766be-5abf-4241-a6ef-8223dc744bd2/scratchpad/b11-probe/<run>/`.

**Molecule and method:** a water dimer (Cs), 6 atoms, 36.03 AMU, `! HF-3c`. `r1_default` = `! HF-3c Opt Freq`
(`%pal nprocs 2`); its final `job.xyz` is copied to every other run as `geom.xyz` and each of those is a `! HF-3c Freq`
at that **same** geometry (`* xyzfile 0 1 geom.xyz`), so differences between runs r2–r11 come from the keyword alone.
The lowest real mode is 126 cm-1 (HF-3c), so the quasi-RRHO effect measured here is small; a molecule with modes below
100 cm-1 was **not** run (see UNDETERMINED).

Baseline for r2–r11 = `r6_gas` (`! HF-3c Freq`, no `%freq`): `elEnergy` -151.03465369 Eh, `H` -150.97686120, `T*S`
0.03257429, `G` -151.00943549 Eh (`.property.txt`: `&freeEnergyG -1.5100943548502164e+02`).

## a. Defaults (6.1.1)

Quasi-RRHO is **on by default**, reference frequency **100.0 cm-1**, cut-off **1.00 cm-1**, T = 298.15 K, P = 1.00 atm.
Run `r6_gas` (no `%freq` block), `job.out`:

```
THERMOCHEMISTRY AT 298.15K
Temperature         ...   298.15 K
Pressure            ...     1.00 atm
Total Mass          ...    36.03 AMU
Quasi RRHO          ...     True
Cut-Off Frequency   ...     1.00 cm^-1
...
Vibrational entropy computed according to the QRRHO of S. Grimme
Chem.Eur.J. 2012 18 9955 using a reference frequency of 100.0 cm-1
```

(The same lines are in `r1_default`.) With `QuasiRRHO false` the **`Cut-Off Frequency` line is not printed at all** and
neither is the "Vibrational entropy computed according to the QRRHO" line (`r2_rrho` lines 1108-1114: `Quasi RRHO ... False`
is the last header line); the `.out` therefore does not show the effective cut-off of an RRHO run. Measured: with
`QuasiRRHO false` the default behaves exactly like an explicit `CutOffFreq 1` (`r2_rrho` vs `r11_rrho_cut1`: both
`Vibrational entropy 0.00517944 Eh`, `Final Gibbs free energy -151.00948678 Eh`). The manual
(`resources/manual/6.1/contents/structurereactivity/thermochemistry.md.txt:23`) says the default CutOffFreq is 1 cm⁻¹
"when Quasi-RRHO is on"; in this run RRHO off behaves the same as cut-off 1.

## b. Pressure

- The `.out` prints `Pressure ... 1.00 atm` -> unit **atm**.
- `.property.txt` carries `&pressure [&Type "Double"] 1.0000000000000000e+00` -- **no unit literal** in the file; the unit
  is established by the following two numeric checks (rule #11, option 2 / 3).
- The keyword is `Pressure` (alias `P` also accepted, `rx_P_2_0`: `Pressure ... 2.00 atm`) in the `%freq` block.

**Decisive check 1 (shift).** `r3_p2` (`%freq Pressure 2.0 end`) vs `r6_gas`:

```
r6_gas : Translational entropy ... 0.01742549 Eh     &qTrans 1.7425486386588328e-02   &pressure 1.0
r3_p2  : Translational entropy ... 0.01677103 Eh     &qTrans 1.6771030023394945e-02   &pressure 2.0
```

Delta T*S_trans = 6.5446e-4 Eh; Delta G (r3 minus r6, from `&freeEnergyG`) = +6.5446e-4 Eh; ORCA's own kT (see f) times
ln 2 = 6.5448e-4 Eh (RT ln 2 with R/kB from ORCA). **Only T*S_trans moves**: `Vibrational`, `Rotational` entropy, `U`, `H`,
ZPE are identical to r6. So P enters G only through S_trans, with `S_trans(P) = S_trans(1) - R ln P`.

**Decisive check 2 (absolute unit).** Sackur-Tetrode `T*S_trans = kT (ln[(2 pi m kT/h^2)^1.5 kT/P] + 5/2)`, `m` =
`&totalMass` 36.03 AMU, T = 298.15 K, CODATA constants, probe script `b11-probe/st.py` (scratch):

```
TS_trans  P = 1 atm (101325 Pa) = 0.01742554 Eh     ORCA r6_gas: 0.0174254864 Eh   (|diff| 5e-8)
TS_trans  P = 1 bar (100000 Pa) = 0.01743797 Eh     (|diff| to ORCA 1.24e-5; the atm/bar gap predicted 1.2e-5)
```

ORCA's number lies on the **1 atm** value, 250x closer than the 1 bar value. **Settled: ORCA's `Pressure` and `&pressure`
are in atm** (a value of 1.0 means 101325 Pa; `Pressure 0.986923` would be 1 bar).

## c. qRRHO vs RRHO

Keyword: `%freq QuasiRRHO false end` (found by run; `r2_rrho`). `QuasiRRHO 0` is also accepted and gives
`Quasi RRHO ... False` (`rx_QuasiRRHO_0`), while the short form `QRRHO false` is **rejected** (below).
`r6_gas` (qRRHO on) vs `r2_rrho` (RRHO), same geometry:

| term | qRRHO (r6) | RRHO (r2) |
|---|---|---|
| Thermal vibrational correction (U_vib) | 0.00284385 Eh | 0.00284385 Eh (identical) |
| Zero point energy | 0.05117189 | 0.05117189 (identical) |
| Total Enthalpy H | -150.97686120 | -150.97686120 (identical) |
| Vibrational entropy T*S_vib (`&qVib`) | 0.00512815 | 0.00517944 |
| T*S total (`&entropyS`) | 0.03257429 | 0.03262558 |
| G (`&freeEnergyG`) | -151.00943549 | -151.00948678 |

Delta G = G(RRHO) - G(qRRHO) = -5.129e-5 Eh = -0.0322 kcal/mol (this molecule; lowest mode 126 cm-1). **Only the
vibrational entropy changes**; U_vib, ZPE, H are identical, so `&enthalpyH` is the same under both variants.

**Can the app tell from `.property.txt` which variant produced a stored G? No.** Diff of the whole
`$THERMOCHEMISTRY_Energies` block of `r6_gas` and `r2_rrho`: only `&qVib`, `&entropyS`, `&freeEnergyG` differ (3 lines);
no key records qRRHO, ref-freq or cut-off (`grep -i rrho|cutoff` on both `.property.txt` and `.hess` finds nothing). The
only records are the **input** (`%freq` block / absence of one = defaults of section a) and the `.out` header
(`Quasi RRHO ... True|False`, `Cut-Off Frequency`, `reference frequency of N cm-1`). A stored G from a job whose
input has no `QuasiRRHO` key is qRRHO with ref 100 / cut-off 1.

## d. Keys in `%freq`

Accepted (each run printed the value back):

| key | run | `.out` evidence |
|---|---|---|
| `Temp 298.15, 310` / `T 310.0` | r4, r8 | `THERMOCHEMISTRY AT 310.00K`, `Temperature ... 310.00 K` |
| `Pressure 2.0` / `P 2.0` | r3, rx | `Pressure ... 2.00 atm` |
| `QuasiRRHO false` / `QuasiRRHO 0` | r2, rx | `Quasi RRHO ... False` |
| `QRRHORefFreq 50` | r5 | `using a reference frequency of 50.0 cm-1` |
| `CutOffFreq 30` / `200` | r5, r9 | `Cut-Off Frequency ... 30.00 cm^-1` / `200.00 cm^-1` |

Unknown keys are a **hard failure, not ignored**: `%freq Presure 2.0 end` and `%freq QRRHO false end` give
`Unknown identifier in FREQ block line 2` / `Last token : PRESURE` and a non-zero exit code (`rc=11` for the latter).

**`CutOffFreq` really bites and is not an entropy-only filter:** `r9_cut200` (`CutOffFreq 200`, qRRHO on) drops the modes
below 200 cm-1 from the whole analysis -- ZPE 0.05117189 -> 0.05049291, U_vib 0.00284385 -> 0.00155194, H
-150.97686120 -> -150.97883209, G -151.00943549 -> -151.00888807. (Whereas ref-freq 50 / cut-off 30 with no mode below 30
changes only `S_vib`: r5 `G -151.00948240`, H and ZPE identical to r6.)

**Multiple values -> a Cartesian product of blocks.** `r4_multi`: `%freq Temp 280, 298.15, 320  Pressure 1.0, 2.0 end` ->
**6** `THERMOCHEMISTRY AT ...` sections in `job.out` and **6** `$THERMOCHEMISTRY_Energies` blocks in
`job.property.txt` (all `&GeometryIndex 1`), order **T outer, P inner**:

```
(280,1) (280,2) (298.15,1) (298.15,2) (320,1) (320,2)         [&temperature / &pressure of blocks 1..6]
G:  -151.00748069  -151.00686607  -151.00943549  -151.00878103  -151.01182917  -151.01112675
```

Blocks 3 and 4 equal `r6_gas` and `r3_p2` bit for bit in the printed G. **The last block is the last (T, P) pair
(320 K, 2 atm here), not the 298.15 K / 1 atm one**; `parse/property.rs:303-305` (takes the LAST block) would store
`temperature_k = 320` and G(320 K, 2 atm) and would not store the pressure. A single `Temp 310` gives one block
(`r8_T`: `&temperature` 3.10e+02, P 1.0). The manual allows at most 16 temperatures (`resources/manual/6.1/contents/structurereactivity/frequencies.md.txt:289`, "max 16 temperatures"; a manual claim, not tested at 16).

## e. Solvation (CPCM)

`r7_cpcm`: `! HF-3c Freq CPCM(water)` at the same gas geometry (a non-stationary geometry for CPCM: the printed
frequencies include `-101.44` and `-76.07 cm**-1 ***imaginary mode***`; only the **bookkeeping** is the point here).

| | gas (r6) | CPCM(water) (r7) |
|---|---|---|
| `FINAL SINGLE POINT ENERGY` | -151.034653689474 | -151.050383712498 |
| `&elEnergy` (property) | -1.5103465368947377e+02 | -1.5105038371249844e+02 |
| `CPCM Dielectric` line | (absent) | `-0.01637123099041 Eh` |
| `Total Enthalpy` | -150.97686120 | -150.99501239 |
| `Final Gibbs free energy` | -151.00943549 | -151.02527131 |
| `G-E(el)` | 0.02521820 | 0.02511240 |

`&elEnergy` **is** the CPCM single-point energy (`FINAL SINGLE POINT ENERGY`, equal to the printed `Electronic energy`
of the thermochemistry section), so `freeEnergyG = elEnergy + (G - E(el))` **includes the CPCM energy** in G. Delta
`elEnergy` (CPCM - gas) = -0.015730 Eh; Delta G = -0.015836 Eh; the printed `CPCM Dielectric` term (-0.016371 Eh) is
**not** equal to the `elEnergy` shift (difference 6.4e-4 Eh) -- ORCA's decomposition is not reproduced by that line alone.
Thermal terms come from a CPCM Hessian (ZPE 0.04992895 vs 0.05117189). Whether the CPCM contribution should be
treated as a standard-state-consistent solvation free energy is chemistry (Anton's); nothing here settles it.

## f. The research numbers (arithmetic, plus what ORCA prints)

- ORCA prints no R or kB. It is recoverable from the file: `H - U = kB*T` ("The enthalpy is H = U + kB*T"), `r1_default`
  `.property.txt`: `&enthalpyH -1.5097686907626633e+02`, `&innerEnergyU -1.5097781328530857e+02`, T = 298.15 ->
  `kT = 9.442090e-4 Eh`, **kB(ORCA) = 3.16689265e-6 Eh/K** (CODATA 2018: 3.166811563e-6; ORCA is 2.6e-5 relative higher).
- With ORCA's kB and 627.5094740631 kcal/mol/Eh: **RT = 0.59250 kcal/mol** (CODATA 0.59248).
- **24.46:** RT/P = R T / (1 atm) = 0.082057366 L atm/(mol K) x 298.15 K = **24.465 L/mol** (24.46 as 24.465 truncated;
  rounds to 24.47). 1 bar: 8.314462618 x 298.15 / 1e5 x 1000 = **24.790 L/mol** (not 24.79 exactly: 24.7896).
- **RT ln 24.46 = 1.8943 kcal/mol** (ORCA kB; 1.8942 CODATA) -> the research's **1.894 is reproduced**. With 24.465:
  1.8944; with the 1 bar volume 24.790: RT ln 24.790 = **1.9022** (+0.0079 kcal/mol). (`exp(1.894/RT) = 24.45`.)
- RT ln 2 = 6.5448e-4 Eh = 0.4107 kcal/mol, which matches the measured pressure shift of check b to 3e-8 Eh.
- This section is **arithmetic on measured constants**, not a separate run. Whether 24.46 is the right standard-state
  conversion for the reaction (and the free-solvent terms of cluster-continuum) is chemistry, out of scope.

## Side facts (measured while probing)

- ORCA's `Rotational constants in cm-1:` and `Point Group:  Cs, Symmetry Number: 1` are only in `job.out`
  (`r1_default` lines 12452-12453); `.property.txt` has neither (the keys seen: `&totalMass`, `&spinDegeneracy`,
  `&qEl/&qRot/&qVib/&qTrans`, `&entropyS`, ...).
- `r1_default` with `%pal nprocs 2` took 2 min 32 s (real) with 52 s `sys`; the six-atom serial `! HF-3c Freq` runs
  took 1-2 s. For tiny jobs `%pal` costs more than it saves (not investigated further).
- `r1_default` G (-151.00947960, Opt+Freq) differs from `r6_gas` (-151.00943549) by 4.4e-5 Eh because r6 re-runs the
  Freq at the 6-decimal `job.xyz` (a different Hessian point): compare variants only within the same geometry set.

## A monatomic species prints an extra header line (measured 2026-12-15)

Evidence: the research's free K⁺ Freq job `b432ad63` (`! wB97X-3c CPCM(DMF) Freq`, `* xyz 1 1`, one K atom; ORCA
**6.1.1**, `Program Version 6.1.1` at `output.out:54`), found by the B11 Part A verifier
(`export_test/.../E4-231_k-vilnyi-freq-omegab97x-3c-cpcm-dmf_b432ad63/output.out`).

- The header block of `THERMOCHEMISTRY AT 298.15K` holds the usual five lines and then, **with no blank line before
  it**, `The molecule is recognized as being linear` (`output.out:1228`), directly under `Cut-Off Frequency`.
- `.property.txt` carries `&isLinear [&Type "Boolean"] true` (`input.property.txt:227`).
- The rest of the section has the usual shape: `Point Group:  Kh, Symmetry Number:   1`, the
  `using a reference frequency of 100.0 cm-1` line (`:1291`), `Rotational entropy ... 0.00000000 Eh`, and
  `Final Gibbs free energy ... -28.14981153 Eh` (`:1323`). `The total number of vibrations considered is 0`.
- So ORCA 6.1.1 classifies a single atom as "linear". The line reports a geometric classification; the settings
  (T, P, qRRHO, cut-off, reference frequency) are still printed on their own lines. ADR-032's printed-section check
  admits exactly this one line as a known non-key line, **only for a single-atom member** — the measured case
  (Anton, 2026-12-15, option (b), narrowed after the CODE verifier's LOW-2).

## UNDETERMINED (no run settled it)

- The **size** of the qRRHO-vs-RRHO difference for a molecule with modes below ~100 cm-1 (the dimer's lowest is 126 cm-1,
  Delta G only 0.032 kcal/mol; the Grimme interpolation weight at 126 cm-1 is partial but a molecule with soft modes
  was not run).
- What a **16-value** `Temp` list does, and whether `Pressure` lists longer than 3 values behave the same (only 3x2 run).
- Whether `PrintThermoChem` / re-analysis from an existing `.hess` reproduces the same numbers (item e of the explorer map:
  **not run**; only fresh `Freq` jobs were measured).
- CPCM vs SMD: only `CPCM(water)` was run, not SMD (the `.property.txt` for SMD is not covered); no DMF run.
- The reason `CPCM Dielectric` != `elEnergy` shift (decomposition of the CPCM energy) -- chemistry/Anton.
- Behaviour on a **linear polyatomic** molecule (CO₂, HCN, …) or a molecule with symmetry number > 1 (the sn=1..12 table
  is printed in `.out`); only the Cs (sn = 1) water dimer and the monatomic K⁺ (section above: prints the "linear"
  line, `&isLinear true`) were seen. Whether a linear polyatomic prints the same single line in the same place is not
  run.
- **Any `%freq` key other than** `Temp`/`T`, `Pressure`/`P`, `QuasiRRHO`, `QRRHORefFreq`, `CutOffFreq` (e.g. a frequency
  scaling factor, a partial Hessian) — not run; ADR-032 therefore refuses a profile member with any `%freq` block.
- **Other routes to the thermochemistry without `%freq`** — e.g. `! Mass2016` (the manual, `frequencies.md.txt:109-110`, says it switches the atomic masses) and `! PrintThermoChem` with `%geom inhessname` (`thermochemistry.md.txt:364-377`); not run. ADR-032 refuses `Mass…` keywords and `inhessname`, and checks the printed THERMOCHEMISTRY header of each member's `.out` (§2.6).
- **Isotopic masses** in the coordinate block — not run; the element balance cannot see them (ADR-032 §2.4 refuses
  atom lines with extra tokens).
- **ORCA versions other than 6.1.1** (6.1.0 only through CLAUDE.md rule #1's bit-identity record) — the basis above is
  stated for these versions only.
