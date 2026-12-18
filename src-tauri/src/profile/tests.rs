//! Tests of the profile core (ADR-032, B11 Part A). Every gate carries a `[ctl:…]` tag in the
//! assertion that goes red when the gate is removed from `profile.rs` (the controls are listed in
//! `wiki/log.md`, B11 Part A).
//!
//! The members are hand-built: an input text (the research's `! wB97X-3c Opt Freq CPCM(DMF)` header,
//! `%pal` and the app's `%maxcore`), the stored facts, a head with ORCA's banner line, and as the tail
//! the real `output.out` tail of the cross-version fixture `xver/opt_freq_water` (ORCA 6.1.1; 6.1.0 for
//! the version test), whose THERMOCHEMISTRY section is the measured default — its `Final Gibbs free
//! energy` line rewritten to print each member's own G (`printing_g`), which the core ties to the
//! stored G.

use std::collections::HashMap;

use super::*;
use crate::mcp::header::parse_header;
use crate::mcp::resolve::header_of_input;

const TAIL_611: &str = include_str!("../../tests/fixtures/xver/opt_freq_water/v611/mayer_tail.out");
const TAIL_610: &str = include_str!("../../tests/fixtures/xver/opt_freq_water/v610/mayer_tail.out");

/// The fixture tails' `Final Gibbs free energy` line and its G (identical in v610 and v611).
const FIXTURE_G_LINE: &str = "Final Gibbs free energy         ...    -76.41517088 Eh";
const FIXTURE_G_EH: f64 = -76.41517088;

/// `tail` with its `Final Gibbs free energy` printing `g_eh` as ORCA does (8 decimals).
fn printing_g(tail: &str, g_eh: f64) -> String {
    assert_eq!(tail.matches(FIXTURE_G_LINE).count(), 1, "the fixture prints one G line");
    tail.replacen(FIXTURE_G_LINE, &format!("Final Gibbs free energy         ...    {g_eh:.8} Eh"), 1)
}

/// ORCA's banner line, in the shape of `connection_test.rs`'s banner fixture.
fn head(version: &str) -> String {
    format!(
        "\n                                 *****************\n                                 * O   R   C   A *\n                                 *****************\n\n                         Program Version {version}  -  RELEASE   -\n"
    )
}

const OPT: &str = "! wB97X-3c Opt Freq CPCM(DMF)\n%pal nprocs 4 end\n%maxcore 3000";
const OPTTS: &str = "! wB97X-3c OptTS Freq CPCM(DMF)\n%pal nprocs 4 end\n%maxcore 3000\n%geom Calc_Hess true end";

fn input(header: &str, charge: i64, elements: &[&str]) -> String {
    let mut s = format!("{header}\n* xyz {charge} 1\n");
    for (i, e) in elements.iter().enumerate() {
        s.push_str(&format!("{e}   0.000000   0.000000   {i}.000000\n"));
    }
    s.push_str("*\n");
    s
}

fn facts(header: &str, charge: i64, elements: &[&str], g_eh: f64, imaginary: u32) -> MemberFacts {
    MemberFacts {
        title: Some("a job".into()),
        status: Some(JobStatus::Parsed),
        input_content: input(header, charge, elements),
        free_energy_g_eh: Some(g_eh),
        imaginary_count: Some(imaginary),
        final_geometry_elements: Some(elements.iter().map(|e| e.to_string()).collect()),
        converged: Some(true),
        earlier_not_converged: Some(false),
        scale_factor: Some(1.0),
        temperature_k: Some(298.15),
        output_head: Some(head("6.1.1")),
        output_tail: Some(printing_g(TAIL_611, g_eh)),
    }
}

/// A formula as an element list, e.g. `&[("C", 4), ("H", 10), ("O", 1)]`.
fn els(formula: &[(&'static str, usize)]) -> Vec<&'static str> {
    formula.iter().flat_map(|(e, n)| std::iter::repeat(*e).take(*n)).collect()
}

// Stoichiometry consistent with the research's reactions (the real formulas are irrelevant to the
// arithmetic; the balances only need them consistent): the ester = anion + H, the enolate = anion − MeOH.
fn anion() -> Vec<&'static str> {
    els(&[("C", 7), ("H", 11), ("O", 4), ("S", 1)])
}
fn ester() -> Vec<&'static str> {
    els(&[("C", 7), ("H", 12), ("O", 4), ("S", 1)])
}
fn enolate() -> Vec<&'static str> {
    els(&[("C", 6), ("H", 7), ("O", 3), ("S", 1)])
}
fn tbuo() -> Vec<&'static str> {
    els(&[("C", 4), ("H", 9), ("O", 1)])
}
fn tbuoh() -> Vec<&'static str> {
    els(&[("C", 4), ("H", 10), ("O", 1)])
}
fn meoh() -> Vec<&'static str> {
    els(&[("C", 1), ("H", 4), ("O", 1)])
}
fn with_k(mut e: Vec<&'static str>) -> Vec<&'static str> {
    e.push("K");
    e
}

fn solute(job: &str) -> MemberSpec {
    MemberSpec { job_id: job.into(), role: Role::Solute, count: 1 }
}

fn point(label: &str, kind: PointKind, members: Vec<MemberSpec>) -> PointSpec {
    PointSpec { label: label.into(), kind, members }
}

// G values (Eh) as printed in `~/Documents/research/sultones/notes/results.md` (`get_results`):
// the ester c73 `5c15c358…` (:5), t-BuO⁻·K⁺ c06 `a9d5d4d7…` (:1017), t-BuOH `67fb3651…` (:33),
// MeOH `39ebb23f…` (:35), anion·K⁺ `5a349f0d…` (:1248), TS C–C·K⁺ `d316e31a…` (:1225), TI·K⁺ c00
// `acd38294…` (:1057), TS C–O/H·K⁺ A `299e40d7…` (:963), enolate·K⁺·MeOH `e166a1b1…` (:1077),
// enolate·K⁺ c01 `4a559c71…` (:402); free anion: t-BuO⁻ `1a539dcc…` (:32), anion c046 `36799f86…`
// (:6), TS C–C A1 `252caa95…` (:59), TI c0 `76fbd636…` (:12), TS C–O/H F1 `2f3561ad…` (:60),
// enolate·MeOH `af67933b…` (:62), enolate `ea76fb7a…` (:31).
const G_ESTER: f64 = -138.663971632046;
const G_TBUOK: f64 = -72.47120887343239;
const G_TBUOH: f64 = -44.79973749819754;
const G_MEOH: f64 = -24.137198891853924;
const G_ANK: f64 = -166.34466613047414;
const G_TSCCK: f64 = -166.31730071541864;
const G_TIK: f64 = -166.3379190168654;
const G_TSCOK: f64 = -166.31795300074202;
const G_ENKMEOH: f64 = -166.35572394876138;
const G_ENK: f64 = -142.215451324;
const G_TBUO: f64 = -44.292547805321874;
const G_AN: f64 = -138.166231104921;
const G_TSCC: f64 = -138.1456098620955;
const G_TI: f64 = -138.16366350266;
const G_TSCO: f64 = -138.13432802383403;
const G_ENMEOH: f64 = -138.17659847413665;
const G_EN: f64 = -114.05086456044994;

const K_LABELS: [&str; 7] = [
    "ester + t-BuO-·K+",
    "anion·K+ + t-BuOH",
    "TS C–C·K+ + t-BuOH",
    "TI·K+ + t-BuOH",
    "TS C–O/H·K+ A + t-BuOH",
    "enolate·K+·MeOH + t-BuOH",
    "enolate·K+ + MeOH + t-BuOH",
];

/// The K⁺ profile of `results.md:1296-1325`.
fn k_profile() -> (ProfileRequest, HashMap<String, MemberFacts>) {
    let mut f = HashMap::new();
    f.insert("ester".to_string(), facts(OPT, 0, &ester(), G_ESTER, 0));
    f.insert("tbuok".to_string(), facts(OPT, 0, &with_k(tbuo()), G_TBUOK, 0));
    f.insert("tbuoh".to_string(), facts(OPT, 0, &tbuoh(), G_TBUOH, 0));
    f.insert("meoh".to_string(), facts(OPT, 0, &meoh(), G_MEOH, 0));
    f.insert("ank".to_string(), facts(OPT, 0, &with_k(anion()), G_ANK, 0));
    f.insert("tscck".to_string(), facts(OPTTS, 0, &with_k(anion()), G_TSCCK, 1));
    f.insert("tik".to_string(), facts(OPT, 0, &with_k(anion()), G_TIK, 0));
    f.insert("tscok".to_string(), facts(OPTTS, 0, &with_k(anion()), G_TSCOK, 1));
    f.insert("enkmeoh".to_string(), facts(OPT, 0, &with_k(anion()), G_ENKMEOH, 0));
    f.insert("enk".to_string(), facts(OPT, 0, &with_k(enolate()), G_ENK, 0));
    use PointKind::{Min, Ts};
    let req = ProfileRequest {
        points: vec![
            point(K_LABELS[0], Min, vec![solute("ester"), solute("tbuok")]),
            point(K_LABELS[1], Min, vec![solute("ank"), solute("tbuoh")]),
            point(K_LABELS[2], Ts, vec![solute("tscck"), solute("tbuoh")]),
            point(K_LABELS[3], Min, vec![solute("tik"), solute("tbuoh")]),
            point(K_LABELS[4], Ts, vec![solute("tscok"), solute("tbuoh")]),
            point(K_LABELS[5], Min, vec![solute("enkmeoh"), solute("tbuoh")]),
            point(K_LABELS[6], Min, vec![solute("enk"), solute("meoh"), solute("tbuoh")]),
        ],
        zero: None,
        solvent_concentration_m: None,
    };
    (req, f)
}

/// The free-anion profile (the same table's last column).
fn free_anion_profile() -> (ProfileRequest, HashMap<String, MemberFacts>) {
    let mut f = HashMap::new();
    f.insert("ester".to_string(), facts(OPT, 0, &ester(), G_ESTER, 0));
    f.insert("tbuo".to_string(), facts(OPT, -1, &tbuo(), G_TBUO, 0));
    f.insert("tbuoh".to_string(), facts(OPT, 0, &tbuoh(), G_TBUOH, 0));
    f.insert("meoh".to_string(), facts(OPT, 0, &meoh(), G_MEOH, 0));
    f.insert("an".to_string(), facts(OPT, -1, &anion(), G_AN, 0));
    f.insert("tscc".to_string(), facts(OPTTS, -1, &anion(), G_TSCC, 1));
    f.insert("ti".to_string(), facts(OPT, -1, &anion(), G_TI, 0));
    f.insert("tsco".to_string(), facts(OPTTS, -1, &anion(), G_TSCO, 1));
    f.insert("enmeoh".to_string(), facts(OPT, -1, &anion(), G_ENMEOH, 0));
    f.insert("en".to_string(), facts(OPT, -1, &enolate(), G_EN, 0));
    use PointKind::{Min, Ts};
    let req = ProfileRequest {
        points: vec![
            point("ester + t-BuO-", Min, vec![solute("ester"), solute("tbuo")]),
            point("anion + t-BuOH", Min, vec![solute("an"), solute("tbuoh")]),
            point("TS C–C + t-BuOH", Ts, vec![solute("tscc"), solute("tbuoh")]),
            point("TI + t-BuOH", Min, vec![solute("ti"), solute("tbuoh")]),
            point("TS C–O/H + t-BuOH", Ts, vec![solute("tsco"), solute("tbuoh")]),
            point("enolate·MeOH + t-BuOH", Min, vec![solute("enmeoh"), solute("tbuoh")]),
            point("enolate + MeOH + t-BuOH", Min, vec![solute("en"), solute("meoh"), solute("tbuoh")]),
        ],
        zero: None,
        solvent_concentration_m: None,
    };
    (req, f)
}

/// The first two points of the K⁺ profile: the base every qualification test breaks one fact of.
fn pair() -> (ProfileRequest, HashMap<String, MemberFacts>) {
    let (mut req, f) = k_profile();
    req.points.truncate(2);
    (req, f)
}

/// Every member problem of `job` in a refusal (empty when the profile was computed).
fn problems_of(res: &Result<Profile, ProfileError>, job: &str) -> Vec<MemberProblem> {
    match res {
        Err(ProfileError::Refused(r)) => r
            .iter()
            .filter_map(|x| match x {
                Refusal::Member { job_id, problem, .. } if job_id == job => Some(problem.clone()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn refusals(res: &Result<Profile, ProfileError>) -> Vec<Refusal> {
    match res {
        Err(ProfileError::Refused(r)) => r.clone(),
        _ => Vec::new(),
    }
}

fn input_problems(res: &Result<Profile, ProfileError>) -> Vec<InputProblem> {
    match res {
        Err(ProfileError::Input(p)) => p.clone(),
        _ => Vec::new(),
    }
}

/// `pair()` with job `job`'s facts changed by `edit`.
fn pair_with(job: &str, edit: impl FnOnce(&mut MemberFacts)) -> Result<Profile, ProfileError> {
    let (req, mut f) = pair();
    edit(f.get_mut(job).expect("the pair has this job"));
    compute_profile(&req, &f)
}

fn near(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

// ---------------------------------------------------------------------------------------------
// Constants and the lexer fact the allowlist depends on
// ---------------------------------------------------------------------------------------------

#[test]
fn molar_volume_is_the_measured_one_atmosphere() {
    let vm = molar_volume_l_mol(STANDARD_TEMPERATURE_K);
    assert!(near(vm, 24.4654, 1e-4), "[ctl:vm_pin] V_m = {vm} L/mol, not 24.4654 (R·298.15 K / 101325 Pa)");
}

#[test]
fn the_si_gas_constant_is_the_kcal_one_times_4184() {
    assert!(
        near(GAS_CONSTANT_KCAL_MOL_K * 4184.0, GAS_CONSTANT_J_MOL_K, 1e-8),
        "R in J and R in kcal must be the same constant"
    );
}

#[test]
fn the_research_corrections_reproduce() {
    let t = STANDARD_TEMPERATURE_K;
    // RT ln 24.46 = 1.894 (results.md:76), with V_m = 24.4654 (0.00013 kcal/mol higher).
    assert!(near(rt_ln_vm_kcal(t), 1.894, 1e-3), "RT ln V_m = {}", rt_ln_vm_kcal(t));
    // DMF 12.92 M: RT ln [S] = 1.516; a released DMF = 1.894 + 1.516 = +3.41.
    assert!(near(rt_ln_s_kcal(t, 12.92), 1.516, 1e-3), "RT ln 12.92 = {}", rt_ln_s_kcal(t, 12.92));
    assert!(near(rt_ln_vm_kcal(t) + rt_ln_s_kcal(t, 12.92), 3.41, 0.01));
}

/// How the header lexer sees the app's `%maxcore N` and a `%pal … end` (the brief's first check):
/// `header_of_input` sets `%maxcore N` aside (the memory preflight's locator), so it never reaches
/// the header as a block; on its own, the lexer would read it as a `%maxcore` block that never
/// closes (a violation). `%pal nprocs 4 end` is an ordinary closed block named `pal`.
#[test]
fn header_lexer_sets_maxcore_aside_and_keeps_pal_a_block() {
    let text = input(OPT, 0, &["O", "H", "H"]);
    let outside = header_of_input(&text).expect("the research header separates");
    let h = parse_header(&outside);
    let names: Vec<&str> = h.blocks.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(names, vec!["pal"], "only %pal is a block; %maxcore was set aside");
    assert!(h.blocks[0].closed && h.violations.is_empty());
    assert!(!outside.to_ascii_lowercase().contains("%maxcore"));

    let raw = parse_header("%maxcore 3000");
    assert_eq!(raw.blocks.len(), 1);
    assert_eq!(raw.blocks[0].name, "maxcore");
    assert!(!raw.blocks[0].closed, "unset aside, %maxcore N reads as a block that never closes");
    assert!(!raw.violations.is_empty());
}

// ---------------------------------------------------------------------------------------------
// The research's arithmetic (|Δ| ≤ 0.01 against the published columns)
// ---------------------------------------------------------------------------------------------

#[test]
fn the_k_profile_reproduces_the_published_columns_and_span() {
    let (req, f) = k_profile();
    let p = compute_profile(&req, &f).expect("the K+ profile qualifies");
    let published_1atm = [0.00, -5.79, 11.38, -1.55, 10.98, -12.73, -10.80];
    let published_1m = [0.00, -5.79, 11.38, -1.55, 10.98, -12.73, -8.90];
    let dn = [0, 0, 0, 0, 0, 0, 1];
    for (i, row) in p.points.iter().enumerate() {
        assert_eq!(row.label, K_LABELS[i]);
        assert_eq!(row.dn, dn[i], "Δn of `{}`", row.label);
        assert!(near(row.dg_1atm_kcal, published_1atm[i], 0.01), "ΔG(1 atm) of `{}`: {}", row.label, row.dg_1atm_kcal);
        assert!(
            near(row.dg_kcal, published_1m[i], 0.01),
            "[ctl:dn_term] ΔG(1 M) of `{}`: {} vs published {}",
            row.label,
            row.dg_kcal,
            published_1m[i]
        );
        assert_eq!(row.dn_solv, 0);
        assert_eq!(row.corr_solv_kcal, 0.0);
    }
    let s = p.span.span.clone().expect("a span");
    assert!(near(s.span_kcal, 17.17, 0.01), "span {}", s.span_kcal);
    assert_eq!(s.tdts, K_LABELS[2]);
    assert_eq!(s.tdi, K_LABELS[1]);
    assert!(s.tied_tdts.is_empty() && s.tied_tdi.is_empty(), "TS C–O/H is 0.41 lower, not a tie");
    assert_eq!(p.zero, K_LABELS[0]);
    assert_eq!(p.basis, BASIS_SENTENCE);
    assert_eq!(p.span.definition, SPAN_DEFINITION);
    assert!(p.constants.rt_ln_s_kcal.is_none() && p.constants.solvent_concentration_m.is_none());
    assert!(p.points.iter().all(|r| r.warnings.is_empty()), "every TS has 1 imaginary mode and an OptTS member");
    assert!(serde_json::to_string(&p).is_ok());
}

#[test]
fn the_free_anion_profile_reproduces_its_span() {
    let (req, f) = free_anion_profile();
    let p = compute_profile(&req, &f).expect("the free-anion profile qualifies");
    let published_1m = [0.00, -5.93, 7.01, -4.32, 14.09, -12.44, -17.74];
    for (row, want) in p.points.iter().zip(published_1m) {
        assert!(near(row.dg_kcal, want, 0.01), "ΔG(1 M) of `{}`: {} vs {want}", row.label, row.dg_kcal);
    }
    let s = p.span.span.expect("a span");
    assert!(near(s.span_kcal, 20.02, 0.01), "span {}", s.span_kcal);
    assert_eq!(s.tdts, "TS C–O/H + t-BuOH");
    assert_eq!(s.tdi, "anion + t-BuOH");
    let cc = &p.span.per_ts[0];
    assert!(near(cc.delta_kcal.expect("δ"), 12.94, 0.01), "TS C–C δ {:?}", cc.delta_kcal);
}

#[test]
fn the_span_does_not_depend_on_the_zero() {
    for (req, f) in [k_profile(), free_anion_profile()] {
        let base = compute_profile(&req, &f).expect("qualifies").span.span.expect("a span");
        for zero in req.points.iter().map(|p| p.label.clone()) {
            let mut moved = req.clone();
            moved.zero = Some(zero.clone());
            let s = compute_profile(&moved, &f).expect("qualifies").span.span.expect("a span");
            assert!(
                near(s.span_kcal, base.span_kcal, 1e-9) && s.tdts == base.tdts && s.tdi == base.tdi,
                "[ctl:zero_invariance] zero `{zero}`: span {} ({} / {}) vs {} ({} / {})",
                s.span_kcal,
                s.tdts,
                s.tdi,
                base.span_kcal,
                base.tdts,
                base.tdi
            );
        }
    }
}

/// X·DMF → X + DMF (a released solvent molecule): +1.894 + 1.516 = +3.41 on a zero ΔG(1 atm); two
/// equivalents (`count` 2, K⁺(DMF)₂ → K⁺ + 2 DMF) give twice that.
#[test]
fn a_released_solvent_gets_both_terms_and_count_multiplies() {
    let dmf = els(&[("C", 3), ("H", 7), ("N", 1), ("O", 1)]);
    let k_dmf: Vec<&str> = std::iter::once("K").chain(dmf.iter().copied()).collect();
    let k_dmf2: Vec<&str> = std::iter::once("K").chain(dmf.iter().copied()).chain(dmf.iter().copied()).collect();
    let (g_k, g_dmf) = (-28.14981153, -248.0);
    let mut f = HashMap::new();
    f.insert("kdmf".to_string(), facts(OPT, 1, &k_dmf, g_k + g_dmf, 0));
    f.insert("kdmf2".to_string(), facts(OPT, 1, &k_dmf2, g_k + 2.0 * g_dmf, 0));
    f.insert("k".to_string(), facts(OPT, 1, &["K"], g_k, 0));
    f.insert("dmf".to_string(), facts(OPT, 0, &dmf, g_dmf, 0));
    let solvent = |count| MemberSpec { job_id: "dmf".into(), role: Role::Solvent, count };
    let req = ProfileRequest {
        points: vec![
            point("K+·DMF", PointKind::Min, vec![solute("kdmf")]),
            point("K+ + DMF", PointKind::Min, vec![solute("k"), solvent(1)]),
        ],
        zero: None,
        solvent_concentration_m: Some(12.92),
    };
    let p = compute_profile(&req, &f).expect("qualifies");
    let r = &p.points[1];
    assert!(near(r.dg_1atm_kcal, 0.0, 1e-6));
    assert_eq!((r.dn, r.dn_solv), (1, 1));
    assert!(near(r.corr_1m_kcal, 1.894, 1e-3), "1 atm → 1 M: {}", r.corr_1m_kcal);
    assert!(near(r.corr_solv_kcal, 1.516, 1e-3), "[ctl:solv_term] RT ln [S]: {}", r.corr_solv_kcal);
    assert!(near(r.dg_kcal, 3.41, 0.01), "[ctl:solv_term] a released DMF: {}", r.dg_kcal);
    assert_eq!(p.constants.solvent_concentration_m, Some(12.92));

    let req2 = ProfileRequest {
        points: vec![
            point("K+(DMF)2", PointKind::Min, vec![solute("kdmf2")]),
            point("K+ + 2 DMF", PointKind::Min, vec![solute("k"), solvent(2)]),
        ],
        zero: None,
        solvent_concentration_m: Some(12.92),
    };
    let p2 = compute_profile(&req2, &f).expect("qualifies with count 2");
    let r2 = &p2.points[1];
    assert!(near(r2.dg_1atm_kcal, 0.0, 1e-6), "count multiplies G: {}", r2.dg_1atm_kcal);
    assert_eq!((r2.dn, r2.dn_solv), (2, 2));
    assert!(near(r2.dg_kcal, 6.82, 0.01), "two released DMF: {}", r2.dg_kcal);
    assert!(near(r2.g_point_eh, g_k + 2.0 * g_dmf, 1e-9));
}

/// K⁺·DMF·MeOH, and K⁺ + DMF (the solvent) + MeOH (a solute): Δn = 2 but Δn_solv = 1, so the
/// point gets `2·RT ln V_m` and **one** `RT ln [S]` (verifier MED-1). The cluster's G is 0.01 Eh
/// below the sum, so ΔG(1 atm) is not zero.
fn released_solvent_and_solute() -> (ProfileRequest, HashMap<String, MemberFacts>) {
    let dmf = els(&[("C", 3), ("H", 7), ("N", 1), ("O", 1)]);
    let cluster: Vec<&str> = std::iter::once("K").chain(dmf.iter().copied()).chain(meoh()).collect();
    let (g_k, g_dmf) = (-28.14981153, -248.0);
    let mut f = HashMap::new();
    f.insert("cluster".to_string(), facts(OPT, 1, &cluster, g_k + g_dmf + G_MEOH - 0.01, 0));
    f.insert("k".to_string(), facts(OPT, 1, &["K"], g_k, 0));
    f.insert("dmf".to_string(), facts(OPT, 0, &dmf, g_dmf, 0));
    f.insert("meoh".to_string(), facts(OPT, 0, &meoh(), G_MEOH, 0));
    let req = ProfileRequest {
        points: vec![
            point("K+·DMF·MeOH", PointKind::Min, vec![solute("cluster")]),
            point(
                "K+ + DMF + MeOH",
                PointKind::Min,
                vec![solute("k"), MemberSpec { job_id: "dmf".into(), role: Role::Solvent, count: 1 }, solute("meoh")],
            ),
        ],
        zero: None,
        solvent_concentration_m: Some(12.92),
    };
    (req, f)
}

#[test]
fn a_released_solvent_and_solute_get_two_volume_terms_and_one_solvent_term() {
    let (req, f) = released_solvent_and_solute();
    let p = compute_profile(&req, &f).expect("qualifies");
    let t = STANDARD_TEMPERATURE_K;
    let r = &p.points[1];
    assert!(near(r.dg_1atm_kcal, 0.01 * HARTREE_TO_KCAL_MOL, 1e-6), "ΔG(1 atm) {}", r.dg_1atm_kcal);
    assert_eq!((r.dn, r.dn_solv), (2, 1));
    assert!(near(r.corr_1m_kcal, 2.0 * rt_ln_vm_kcal(t), 1e-12), "2·RT ln V_m: {}", r.corr_1m_kcal);
    assert!(
        near(r.corr_solv_kcal, rt_ln_s_kcal(t, 12.92), 1e-12),
        "[ctl:solv_dn] one released solvent molecule, one RT ln [S]: {} vs {}",
        r.corr_solv_kcal,
        rt_ln_s_kcal(t, 12.92)
    );
    assert!(near(r.dg_kcal, r.dg_1atm_kcal + 2.0 * 1.8943 + 1.5160, 1e-3), "ΔG {}", r.dg_kcal);
    let z = &p.points[0];
    assert_eq!((z.dn, z.dn_solv, z.corr_1m_kcal, z.corr_solv_kcal), (0, 0, 0.0, 0.0));
}

/// The same pair with the zero on the released side (it holds the solvent): the cluster gets the
/// negated terms, `Δn_solv = 0 − 1` (the zero's solvent counts).
#[test]
fn a_zero_holding_the_solvent_negates_both_terms() {
    let (mut req, f) = released_solvent_and_solute();
    req.zero = Some("K+ + DMF + MeOH".into());
    let p = compute_profile(&req, &f).expect("qualifies");
    let t = STANDARD_TEMPERATURE_K;
    let c = &p.points[0];
    assert_eq!((c.dn, c.dn_solv), (-2, -1), "[ctl:solv_zero] Δn_solv against a zero that holds the solvent");
    assert!(near(c.corr_1m_kcal, -2.0 * rt_ln_vm_kcal(t), 1e-12), "−2·RT ln V_m: {}", c.corr_1m_kcal);
    assert!(near(c.corr_solv_kcal, -rt_ln_s_kcal(t, 12.92), 1e-12), "[ctl:solv_zero] −RT ln [S]: {}", c.corr_solv_kcal);
    assert!(near(c.dg_kcal, c.dg_1atm_kcal - 2.0 * rt_ln_vm_kcal(t) - rt_ln_s_kcal(t, 12.92), 1e-12));
    let z = &p.points[1];
    assert_eq!((z.dn, z.dn_solv, z.corr_1m_kcal, z.corr_solv_kcal, z.dg_kcal), (0, 0, 0.0, 0.0, 0.0));
}

// ---------------------------------------------------------------------------------------------
// Member qualification (ADR-032 §2): each check removed → the bad member is admitted → red
// ---------------------------------------------------------------------------------------------

#[test]
fn the_unbroken_pair_qualifies() {
    let (req, f) = pair();
    let p = compute_profile(&req, &f).expect("the base of every qualification test qualifies");
    assert!(near(p.points[1].dg_kcal, -5.79, 0.01));
}

#[test]
fn a_member_whose_status_is_not_parsed_is_refused() {
    let r = pair_with("ank", |m| m.status = Some(JobStatus::Completed));
    assert_eq!(problems_of(&r, "ank"), vec![MemberProblem::Status(Some("completed".into()))], "[ctl:status]");
    assert_eq!(MemberProblem::Status(Some("completed".into())).to_string(), "status completed, not `parsed`");
    assert_eq!(MemberProblem::Status(None).to_string(), "status unknown, not `parsed`");
}

#[test]
fn an_unknown_job_is_refused() {
    let (req, mut f) = pair();
    f.remove("ank");
    let r = compute_profile(&req, &f);
    assert_eq!(problems_of(&r, "ank"), vec![MemberProblem::UnknownJob]);
}

#[test]
fn a_member_that_is_not_known_converged_is_refused() {
    for c in [None, Some(false)] {
        let r = pair_with("ank", |m| m.converged = c);
        assert_eq!(problems_of(&r, "ank"), vec![MemberProblem::NotConverged(c)], "[ctl:converged] converged = {c:?}");
    }
}

#[test]
fn a_member_with_an_unchecked_earlier_optimisation_is_refused() {
    for e in [None, Some(true)] {
        let r = pair_with("ank", |m| m.earlier_not_converged = e);
        assert_eq!(
            problems_of(&r, "ank"),
            vec![MemberProblem::EarlierNotConverged(e)],
            "[ctl:earlier_not_converged] earlier_not_converged = {e:?}"
        );
    }
}

#[test]
fn a_frequency_only_or_optimisation_only_member_is_refused() {
    let freq_only = "! wB97X-3c Freq CPCM(DMF)\n%pal nprocs 4 end";
    let r = pair_with("ank", |m| m.input_content = input(freq_only, 0, &with_k(anion())));
    assert_eq!(problems_of(&r, "ank"), vec![MemberProblem::NotOptimisation], "[ctl:opt_family]");
    let opt_only = "! wB97X-3c Opt CPCM(DMF)\n%pal nprocs 4 end";
    let r = pair_with("ank", |m| m.input_content = input(opt_only, 0, &with_k(anion())));
    assert_eq!(problems_of(&r, "ank"), vec![MemberProblem::NoFrequencies], "[ctl:freq_type]");
    for opt in ["TightOpt", "VeryTightOpt", "LooseOpt"] {
        let h = format!("! wB97X-3c {opt} Freq CPCM(DMF)");
        let r = pair_with("ank", |m| m.input_content = input(&h, 0, &with_k(anion())));
        assert!(r.is_ok(), "{opt} is of the Opt family (F9): {r:?}");
    }
}

#[test]
fn a_constrained_or_partial_optimisation_is_refused() {
    for geom in [
        "%geom OptimizeHydrogens true end",
        "%geom Constraints {B 0 1 C} end end",
        "%geom inhessname \"x.hess\" end",
    ] {
        let h = format!("{OPT}\n{geom}");
        let r = pair_with("ank", |m| m.input_content = input(&h, 0, &with_k(anion())));
        assert_eq!(problems_of(&r, "ank"), vec![MemberProblem::GeomNotStationary], "[ctl:geom_stationary] `{geom}`");
    }
    let ok = format!("{OPT}\n%geom Calc_Hess true Recalc_Hess 5 MaxIter 200 end");
    assert!(pair_with("ank", |m| m.input_content = input(&ok, 0, &with_k(anion()))).is_ok());
}

#[test]
fn a_freq_block_is_refused() {
    let h = format!("{OPT}\n%freq Temp 310 end");
    let r = pair_with("ank", |m| m.input_content = input(&h, 0, &with_k(anion())));
    assert_eq!(problems_of(&r, "ank"), vec![MemberProblem::FreqBlock], "[ctl:freq_block]");
}

#[test]
fn a_block_outside_the_allowlist_is_refused() {
    for (block, name) in [
        ("%method Functional wB97X end", "method"),
        ("%basis Basis \"def2-SVP\" end", "basis"),
        ("%compound \"x.cmp\" end", "compound"),
    ] {
        let h = format!("{OPT}\n{block}");
        let r = pair_with("ank", |m| m.input_content = input(&h, 0, &with_k(anion())));
        assert_eq!(
            problems_of(&r, "ank"),
            vec![MemberProblem::BlockNotAllowed(name.into())],
            "[ctl:block_allowlist] `{block}`"
        );
    }
    let ok = format!("{OPT}\n%scf MaxIter 300 end\n%cpcm epsilon 38.25 end");
    let (req, mut f) = pair();
    for m in f.values_mut() {
        let els = m.final_geometry_elements.clone().expect("elements");
        let els: Vec<&str> = els.iter().map(String::as_str).collect();
        let charge = locate_charge_mult(&m.input_content).expect("charge").charge;
        m.input_content = input(&ok, charge, &els);
    }
    assert!(compute_profile(&req, &f).is_ok(), "%scf and %cpcm are allowed (on every member: %cpcm is in the signature)");
}

#[test]
fn a_mass_keyword_is_refused() {
    let h = "! wB97X-3c Opt Freq CPCM(DMF) Mass2016\n%pal nprocs 4 end";
    let (req, mut f) = pair();
    // On every member, so the signatures stay equal and only the mass check can refuse.
    for m in f.values_mut() {
        let els = m.final_geometry_elements.clone().expect("elements");
        let els: Vec<&str> = els.iter().map(String::as_str).collect();
        m.input_content = input(h, 0, &els);
    }
    let r = compute_profile(&req, &f);
    assert_eq!(problems_of(&r, "ank"), vec![MemberProblem::MassKeyword("Mass2016".into())], "[ctl:mass_keyword]");
    assert!(refusals(&r).iter().all(|x| matches!(x, Refusal::Member { problem: MemberProblem::MassKeyword(_), .. })));
}

#[test]
fn a_scaled_frequency_set_is_refused_and_an_absent_scale_factor_is_not() {
    let r = pair_with("ank", |m| m.scale_factor = Some(0.97));
    assert_eq!(problems_of(&r, "ank"), vec![MemberProblem::ScaleFactor(0.97)], "[ctl:scale_factor]");
    assert!(pair_with("ank", |m| m.scale_factor = None).is_ok());
}

#[test]
fn another_temperature_is_refused() {
    let r = pair_with("ank", |m| m.temperature_k = Some(310.0));
    assert_eq!(problems_of(&r, "ank"), vec![MemberProblem::Temperature(Some(310.0))], "[ctl:temperature]");
    let r = pair_with("ank", |m| m.temperature_k = None);
    assert_eq!(problems_of(&r, "ank"), vec![MemberProblem::Temperature(None)]);
    assert!(pair_with("ank", |m| m.temperature_k = Some(298.15 + 5e-7)).is_ok());
}

#[test]
fn missing_g_imaginary_count_or_geometry_is_refused() {
    assert_eq!(problems_of(&pair_with("ank", |m| m.free_energy_g_eh = None), "ank"), vec![MemberProblem::MissingFreeEnergy]);
    assert_eq!(
        problems_of(&pair_with("ank", |m| m.free_energy_g_eh = Some(f64::NAN)), "ank"),
        vec![MemberProblem::MissingFreeEnergy]
    );
    assert_eq!(problems_of(&pair_with("ank", |m| m.imaginary_count = None), "ank"), vec![MemberProblem::MissingImaginaryCount]);
    assert_eq!(problems_of(&pair_with("ank", |m| m.final_geometry_elements = None), "ank"), vec![MemberProblem::Geometry]);
}

#[test]
fn a_glued_tag_ghost_or_point_charge_atom_is_refused() {
    for tag in ["N(1)", "H:", "Q"] {
        let r = pair_with("ank", |m| {
            let mut e = with_k(anion());
            e[3] = tag;
            m.input_content = input(OPT, 0, &e);
        });
        assert_eq!(problems_of(&r, "ank"), vec![MemberProblem::AtomToken { atom: 3 }], "[ctl:plain_atom] `{tag}`");
    }
    // A lowercase element is an element.
    let r = pair_with("ank", |m| {
        let mut e = with_k(anion());
        e[0] = "c";
        m.input_content = input(OPT, 0, &e);
    });
    assert!(r.is_ok(), "{r:?}");
}

#[test]
fn an_unmeasured_or_missing_version_is_refused() {
    let r = pair_with("ank", |m| m.output_head = Some(head("6.1.10")));
    assert_eq!(problems_of(&r, "ank"), vec![MemberProblem::UnmeasuredVersion("6.1.10".into())], "[ctl:version_exact]");
    let r = pair_with("ank", |m| m.output_head = Some("no banner here\n".into()));
    assert_eq!(problems_of(&r, "ank"), vec![MemberProblem::NoVersion], "[ctl:version_missing]");
    let r = pair_with("ank", |m| m.output_head = None);
    assert_eq!(problems_of(&r, "ank"), vec![MemberProblem::NoOutputHead]);
    // 6.1.0 (the cross-version fixture's tail) qualifies; the first `Program Version` decides.
    assert!(pair_with("ank", |m| {
        m.output_head = Some(head("6.1.0"));
        m.output_tail = Some(printing_g(TAIL_610, G_ANK));
    })
    .is_ok());
    let first_wins = format!("{}\n# Program Version 7.0.0 in an echoed comment\n", head("6.1.1"));
    assert!(pair_with("ank", |m| m.output_head = Some(first_wins)).is_ok());
    let echoed_first = format!("Program Version 7.0.0\n{}", head("6.1.1"));
    assert_eq!(
        problems_of(&pair_with("ank", |m| m.output_head = Some(echoed_first)), "ank"),
        vec![MemberProblem::UnmeasuredVersion("7.0.0".into())]
    );
}

/// The atom count of the fixture tails' molecule (water), for the checks the linear line does not
/// reach.
const WATER_ATOMS: Option<usize> = Some(3);

fn tail_with(from: &str, to: &str) -> String {
    assert!(TAIL_611.contains(from), "the fixture prints `{from}`");
    TAIL_611.replacen(from, to, 1)
}

#[test]
fn the_fixture_tails_print_the_measured_defaults() {
    assert_eq!(check_printed_thermochemistry(TAIL_611, WATER_ATOMS), Ok(FIXTURE_G_EH));
    assert_eq!(check_printed_thermochemistry(TAIL_610, WATER_ATOMS), Ok(FIXTURE_G_EH));
}

#[test]
fn a_tail_printing_other_thermochemistry_is_refused() {
    let p2 = tail_with("Pressure            ...     1.00 atm", "Pressure            ...     2.00 atm");
    let r = pair_with("ank", |m| m.output_tail = Some(p2));
    assert_eq!(
        problems_of(&r, "ank"),
        vec![MemberProblem::PrintedThermo(PrintedThermoProblem::Value {
            key: "Pressure".into(),
            want: "1.00 atm".into(),
            found: Some("2.00 atm".into()),
        })],
        "[ctl:printed_thermo] Pressure 2.00 atm"
    );

    // An RRHO run prints `False` and no Cut-Off line (thermochemistry.md §a, r2_rrho).
    let rrho = tail_with("Quasi RRHO          ...     True\nCut-Off Frequency   ...     1.00 cm^-1\n", "Quasi RRHO          ...     False\n");
    let r = pair_with("ank", |m| m.output_tail = Some(rrho));
    assert_eq!(
        problems_of(&r, "ank"),
        vec![MemberProblem::PrintedThermo(PrintedThermoProblem::Value {
            key: "Quasi RRHO".into(),
            want: "True".into(),
            found: Some("False".into()),
        })],
        "[ctl:printed_thermo] Quasi RRHO False"
    );

    let none = TAIL_611.replace("THERMOCHEMISTRY AT", "THERMO-CHEMISTRY");
    let r = pair_with("ank", |m| m.output_tail = Some(none));
    assert_eq!(
        problems_of(&r, "ank"),
        vec![MemberProblem::PrintedThermo(PrintedThermoProblem::NoSection)],
        "[ctl:printed_thermo] no section"
    );
    let r = pair_with("ank", |m| m.output_tail = None);
    assert_eq!(problems_of(&r, "ank"), vec![MemberProblem::NoOutputTail]);

    // The other measured keys, one at a time.
    let cut = tail_with("Cut-Off Frequency   ...     1.00 cm^-1", "Cut-Off Frequency   ...     30.00 cm^-1");
    assert!(matches!(check_printed_thermochemistry(&cut, WATER_ATOMS), Err(PrintedThermoProblem::Value { key, .. }) if key == "Cut-Off Frequency"));
    let t = tail_with("Temperature         ...   298.15 K", "Temperature         ...   310.00 K");
    assert!(matches!(check_printed_thermochemistry(&t, WATER_ATOMS), Err(PrintedThermoProblem::Value { key, .. }) if key == "Temperature"));
    let title = tail_with("THERMOCHEMISTRY AT 298.15K", "THERMOCHEMISTRY AT 310.00K");
    assert_eq!(check_printed_thermochemistry(&title, WATER_ATOMS), Err(PrintedThermoProblem::SectionTemperature("310.00K".into())));
    let extra = tail_with("Total Mass          ...    18.02 AMU\n", "Total Mass          ...    18.02 AMU\nIsotopes            ...     custom\n");
    assert_eq!(check_printed_thermochemistry(&extra, WATER_ATOMS), Err(PrintedThermoProblem::UnknownKey("Isotopes".into())));
    let no_end = TAIL_611.replace("Final Gibbs free energy", "Final free energy");
    assert_eq!(check_printed_thermochemistry(&no_end, WATER_ATOMS), Err(PrintedThermoProblem::NoEnd));
}

#[test]
fn another_reference_frequency_is_refused() {
    let r50 = tail_with("using a reference frequency of 100.0 cm-1", "using a reference frequency of 50.0 cm-1");
    assert_eq!(
        check_printed_thermochemistry(&r50, WATER_ATOMS),
        Err(PrintedThermoProblem::ReferenceFrequency { found: vec!["50.0 cm-1".into()] }),
        "[ctl:reference_frequency]"
    );
    let missing = tail_with("using a reference frequency of 100.0 cm-1", "");
    assert_eq!(
        check_printed_thermochemistry(&missing, WATER_ATOMS),
        Err(PrintedThermoProblem::ReferenceFrequency { found: vec![] }),
        "[ctl:reference_frequency] missing"
    );
}

/// A multi-value `%freq` run prints one section per (T, P); the LAST one is what the stored G is.
#[test]
fn the_last_thermochemistry_section_decides() {
    let start = TAIL_611.find("--------------------------\nTHERMOCHEMISTRY AT").expect("section");
    let end = TAIL_611.find("G-E(el)").expect("section end");
    let section = &TAIL_611[start..end];
    let hot = section
        .replace("THERMOCHEMISTRY AT 298.15K", "THERMOCHEMISTRY AT 320.00K")
        .replace("Temperature         ...   298.15 K", "Temperature         ...   320.00 K");
    let default_then_hot = format!("{}{}{}", &TAIL_611[..end], hot, &TAIL_611[end..]);
    assert_eq!(
        check_printed_thermochemistry(&default_then_hot, WATER_ATOMS),
        Err(PrintedThermoProblem::SectionTemperature("320.00K".into())),
        "[ctl:last_section] a later 320 K section must decide"
    );
    let hot_then_default = format!("{}{}{}", &TAIL_611[..start], hot, &TAIL_611[start..]);
    assert_eq!(check_printed_thermochemistry(&hot_then_default, WATER_ATOMS), Ok(FIXTURE_G_EH));
}

#[test]
fn an_unreadable_charge_is_refused_as_such() {
    let r = pair_with("ank", |m| m.input_content = m.input_content.replace("* xyz 0 1", "* xyz 0"));
    let p = problems_of(&r, "ank");
    assert!(
        p.iter().any(|x| matches!(x, MemberProblem::Charge(_))),
        "[ctl:charge_readable] the refusal names the charge: {p:?}"
    );
    let r = pair_with("ank", |m| m.input_content = m.input_content.replace("* xyz 0 1", "* xyzfile 0 1 geom.xyz"));
    assert!(problems_of(&r, "ank").iter().any(|x| matches!(x, MemberProblem::Charge(_))), "xyzfile");
}

#[test]
fn a_mixed_method_is_refused() {
    let r = pair_with("ank", |m| m.input_content = input("! r2SCAN-3c Opt Freq CPCM(DMF)", 0, &with_k(anion())));
    let mixed: Vec<Refusal> = refusals(&r).into_iter().filter(|x| matches!(x, Refusal::MixedMethod { .. })).collect();
    assert_eq!(mixed.len(), 1, "[ctl:same_method] ωB97X-3c vs r2SCAN-3c: {r:?}");
    assert!(matches!(&mixed[0], Refusal::MixedMethod { job_id, point, .. } if job_id == "ank" && point == K_LABELS[1]));

    // SMD(DMF) vs SMD(THF): the strict signature keeps the %cpcm block's text (the TS one does not).
    let smd = |solvent: &str| format!("! wB97X-3c Opt Freq CPCM(DMF)\n%cpcm smd true SMDsolvent \"{solvent}\" end");
    let (req, mut f) = pair();
    for (job, m) in f.iter_mut() {
        let els = m.final_geometry_elements.clone().expect("elements");
        let els: Vec<&str> = els.iter().map(String::as_str).collect();
        m.input_content = input(&smd(if job == "ank" { "THF" } else { "DMF" }), 0, &els);
    }
    let r = compute_profile(&req, &f);
    assert!(
        refusals(&r).iter().any(|x| matches!(x, Refusal::MixedMethod { job_id, .. } if job_id == "ank")),
        "[ctl:same_method] SMD(DMF) vs SMD(THF): {r:?}"
    );
    assert!(problems_of(&r, "ank").is_empty(), "each member qualifies on its own");
}

/// A monatomic species (the free K⁺ `b432ad63`, ORCA 6.1.1) prints `The molecule is recognized as
/// being linear` directly under `Cut-Off Frequency`, no blank line (`orca/thermochemistry.md`). That
/// exact line is admitted once, and only for a member of one atom (Anton's narrowing: a linear
/// polyatomic is UNDETERMINED); a second copy, any other line in its place, or the line on a member
/// that is not one atom is refused.
#[test]
fn the_monatomic_linear_line_is_admitted_once_and_nothing_else_is() {
    const CUT: &str = "Cut-Off Frequency   ...     1.00 cm^-1\n";
    let under_cut = |extra: &str| tail_with(CUT, &format!("{CUT}{extra}"));
    let linear = under_cut("The molecule is recognized as being linear\n");
    assert_eq!(check_printed_thermochemistry(&linear, Some(1)), Ok(FIXTURE_G_EH), "[ctl:linear_line] the monatomic line");
    let spaced = under_cut("  The molecule   is recognized as being linear \n");
    assert_eq!(check_printed_thermochemistry(&spaced, Some(1)), Ok(FIXTURE_G_EH), "whitespace-normalised");

    let twice = under_cut("The molecule is recognized as being linear\nThe molecule is recognized as being linear\n");
    assert_eq!(
        check_printed_thermochemistry(&twice, Some(1)),
        Err(PrintedThermoProblem::DuplicateKey("The molecule is recognized as being linear".into()))
    );
    let other_key = under_cut("Symmetry Number     ...     2\n");
    assert_eq!(check_printed_thermochemistry(&other_key, Some(1)), Err(PrintedThermoProblem::UnknownKey("Symmetry Number".into())));
    let other_prose = under_cut("The molecule is recognized as being nonlinear\n");
    assert_eq!(
        check_printed_thermochemistry(&other_prose, Some(1)),
        Err(PrintedThermoProblem::HeaderShape("The molecule is recognized as being nonlinear".into()))
    );
}

/// The linear line is admitted only when the member's stored final geometry is exactly one atom; it
/// fails closed — a polyatomic member, a member whose geometry was not read, are refused by name.
#[test]
fn the_linear_line_is_admitted_only_for_a_single_atom_member() {
    const CUT: &str = "Cut-Off Frequency   ...     1.00 cm^-1\n";
    let linear = tail_with(CUT, &format!("{CUT}The molecule is recognized as being linear\n"));
    let refused = |atoms| Err(PrintedThermoProblem::LinearLineNotSingleAtom { atoms });
    assert_eq!(check_printed_thermochemistry(&linear, Some(3)), refused(Some(3)), "[ctl:linear_single_atom] water");
    assert_eq!(check_printed_thermochemistry(&linear, Some(2)), refused(Some(2)), "[ctl:linear_single_atom] a diatomic");
    assert_eq!(check_printed_thermochemistry(&linear, None), refused(None), "[ctl:linear_single_atom] unread geometry");

    // Through `assess`: a free K⁺ (one atom) printing it qualifies; a water member printing it is
    // refused, with a reason naming the linear line on a polyatomic member.
    let g_k = -599.0;
    let mut k = facts(OPT, 1, &["K"], g_k, 0);
    k.output_tail = Some(printing_g(&linear, g_k));
    assert_eq!(assess(Some(&k)).problems, vec![], "[ctl:linear_line] a one-atom member printing it qualifies");

    let g_w = FIXTURE_G_EH;
    let mut water = facts(OPT, 0, &["O", "H", "H"], g_w, 0);
    water.output_tail = Some(printing_g(&linear, g_w));
    let problems = assess(Some(&water)).problems;
    assert_eq!(
        problems,
        vec![MemberProblem::PrintedThermo(PrintedThermoProblem::LinearLineNotSingleAtom { atoms: Some(3) })],
        "[ctl:linear_single_atom] a water member printing the linear line is refused"
    );
    assert_eq!(
        problems[0].to_string(),
        "the last THERMOCHEMISTRY section prints `The molecule is recognized as being linear` for a member of 3 atoms; \
         that line is admitted only for a single atom"
    );
    // And through the whole core: a polyatomic member of the pair printing it refuses the profile.
    let r = pair_with("ank", |m| m.output_tail = Some(printing_g(&linear, G_ANK)));
    assert!(
        matches!(problems_of(&r, "ank").as_slice(), [MemberProblem::PrintedThermo(PrintedThermoProblem::LinearLineNotSingleAtom { atoms: Some(n) })] if *n > 1),
        "[ctl:linear_single_atom] {r:?}"
    );
}

/// Rule #9: the checked section's `Final Gibbs free energy` is the stored G (|Δ| ≤ 1e-8 Eh).
#[test]
fn the_printed_g_is_the_stored_g() {
    let printed: f64 = format!("{G_ANK:.8}").parse().expect("a number");
    let r = pair_with("ank", |m| m.free_energy_g_eh = Some(G_ANK + 1e-4));
    assert_eq!(
        problems_of(&r, "ank"),
        vec![MemberProblem::PrintedGibbsMismatch { printed, stored: G_ANK + 1e-4 }],
        "[ctl:g_tie] a stored G 1e-4 Eh off the printed one"
    );
    // The 8-decimal rounding of the printed line is inside the tolerance.
    assert!(pair_with("ank", |m| m.free_energy_g_eh = Some(printed + 4e-9)).is_ok());

    let kcal = tail_with(FIXTURE_G_LINE, "Final Gibbs free energy         ...    -76.41517088 kcal/mol");
    assert_eq!(
        check_printed_thermochemistry(&kcal, WATER_ATOMS),
        Err(PrintedThermoProblem::FinalGibbsUnreadable("Final Gibbs free energy         ...    -76.41517088 kcal/mol".into())),
        "[ctl:g_unreadable] a G line not in Eh"
    );
    let r = pair_with("ank", |m| m.output_tail = Some(tail_with(FIXTURE_G_LINE, "Final Gibbs free energy         ...    n/a Eh")));
    assert!(
        matches!(problems_of(&r, "ank").as_slice(), [MemberProblem::PrintedThermo(PrintedThermoProblem::FinalGibbsUnreadable(_))]),
        "an unparseable G is refused: {r:?}"
    );
}

/// Rule #9: the stored final geometry is the input's molecule, atom for atom in order.
#[test]
fn a_stored_geometry_that_is_not_the_inputs_molecule_is_refused() {
    let n = with_k(anion()).len();
    let r = pair_with("ank", |m| {
        let els = m.final_geometry_elements.as_mut().expect("elements");
        let last = els.len() - 1;
        els.swap(0, last); // C … K → K … C: the same atoms, another order
    });
    assert_eq!(
        problems_of(&r, "ank"),
        vec![MemberProblem::ElementSequence { index: 0, input_atoms: n, stored_atoms: n }],
        "[ctl:element_sequence] swapped elements"
    );
    let r = pair_with("ank", |m| m.final_geometry_elements.as_mut().expect("elements").push("H".into()));
    assert_eq!(problems_of(&r, "ank"), vec![MemberProblem::ElementSequence { index: n, input_atoms: n, stored_atoms: n + 1 }]);
}

// ---------------------------------------------------------------------------------------------
// Balances and the declaration's own rules
// ---------------------------------------------------------------------------------------------

#[test]
fn an_atom_imbalance_is_refused_with_the_element_difference() {
    let (mut req, f) = pair();
    req.points[1].members.retain(|m| m.job_id != "tbuoh");
    let r = compute_profile(&req, &f);
    let atoms: Vec<Refusal> = refusals(&r).into_iter().filter(|x| matches!(x, Refusal::AtomBalance { .. })).collect();
    assert_eq!(
        atoms,
        vec![Refusal::AtomBalance {
            point: K_LABELS[1].into(),
            zero: K_LABELS[0].into(),
            difference: vec![
                ElementDelta { element: "C".into(), delta: -4 },
                ElementDelta { element: "H".into(), delta: -10 },
                ElementDelta { element: "O".into(), delta: -1 },
            ],
        }],
        "[ctl:atom_balance]"
    );
}

#[test]
fn a_charge_imbalance_is_refused() {
    let r = pair_with("ank", |m| m.input_content = m.input_content.replace("* xyz 0 1", "* xyz -1 1"));
    assert_eq!(
        refusals(&r),
        vec![Refusal::ChargeBalance { point: K_LABELS[1].into(), zero: K_LABELS[0].into(), charge: -1, zero_charge: 0 }],
        "[ctl:charge_balance]"
    );
}

/// A refusal's reason is apart from its identity (ADR-032 Part B amendment): `reason` quotes no label
/// and no job id, `point_labels` and `job_ids` carry them in the entry's order.
#[test]
fn a_refusal_reason_quotes_no_label_and_no_job() {
    let charge = Refusal::ChargeBalance { point: K_LABELS[1].into(), zero: K_LABELS[0].into(), charge: -1, zero_charge: 0 };
    assert_eq!(charge.reason(), "the point has total charge -1, the zero has 0");
    assert_eq!((charge.point_labels(), charge.job_ids()), (vec![K_LABELS[1], K_LABELS[0]], Vec::<&str>::new()));
    let atoms = Refusal::AtomBalance {
        point: K_LABELS[1].into(),
        zero: K_LABELS[0].into(),
        difference: vec![ElementDelta { element: "C".into(), delta: -4 }, ElementDelta { element: "O".into(), delta: 1 }],
    };
    assert_eq!(atoms.reason(), "the point does not balance the zero in atoms: C -4, O +1");
    let mixed = Refusal::MixedMethod {
        point: K_LABELS[2].into(),
        job_id: "tscck".into(),
        signature: "R2SCAN-3C".into(),
        reference_point: K_LABELS[0].into(),
        reference_job_id: "ester".into(),
        reference_signature: "WB97X-3C".into(),
    };
    assert_eq!(mixed.reason(), "method `R2SCAN-3C` differs from the reference's `WB97X-3C`");
    assert_eq!((mixed.point_labels(), mixed.job_ids()), (vec![K_LABELS[2], K_LABELS[0]], vec!["tscck", "ester"]));
    let solvents = Refusal::SolventFormulas { formulas: vec![("dmf".into(), "C3H7NO".into()), ("dmso".into(), "C2H6OS".into())] };
    assert_eq!(solvents.reason(), "the solvent members have more than one formula (in job order: C3H7NO, C2H6OS); one [S] serves one solvent");
    assert_eq!((solvents.point_labels(), solvents.job_ids()), (Vec::<&str>::new(), vec!["dmf", "dmso"]));
    let member = Refusal::Member { points: vec![K_LABELS[1].into(), K_LABELS[2].into()], job_id: "tbuoh".into(), problem: MemberProblem::NoVersion };
    assert_eq!(member.reason(), MemberProblem::NoVersion.to_string());
    for r in [&charge, &atoms, &mixed, &solvents, &member] {
        let reason = r.reason();
        assert!(K_LABELS.iter().all(|l| !reason.contains(l)) && r.job_ids().iter().all(|j| !reason.contains(j)), "{reason}");
    }
}

#[test]
fn two_solvent_formulas_are_refused() {
    let dmf = els(&[("C", 3), ("H", 7), ("N", 1), ("O", 1)]);
    let dmso = els(&[("C", 2), ("H", 6), ("O", 1), ("S", 1)]);
    let k_both: Vec<&str> = std::iter::once("K").chain(dmf.iter().copied()).chain(dmso.iter().copied()).collect();
    let mut f = HashMap::new();
    f.insert("kboth".to_string(), facts(OPT, 1, &k_both, -500.0, 0));
    f.insert("k".to_string(), facts(OPT, 1, &["K"], -28.0, 0));
    f.insert("dmf".to_string(), facts(OPT, 0, &dmf, -248.0, 0));
    f.insert("dmso".to_string(), facts(OPT, 0, &dmso, -224.0, 0));
    let solvent = |job: &str| MemberSpec { job_id: job.into(), role: Role::Solvent, count: 1 };
    let req = ProfileRequest {
        points: vec![
            point("K+·DMF·DMSO", PointKind::Min, vec![solute("kboth")]),
            point("K+ + DMF + DMSO", PointKind::Min, vec![solute("k"), solvent("dmf"), solvent("dmso")]),
        ],
        zero: None,
        solvent_concentration_m: Some(12.92),
    };
    let r = compute_profile(&req, &f);
    assert_eq!(
        refusals(&r),
        vec![Refusal::SolventFormulas {
            formulas: vec![("dmf".into(), "C3H7NO".into()), ("dmso".into(), "C2H6OS".into())]
        }],
        "[ctl:solvent_formula]"
    );
}

#[test]
fn a_concentration_without_a_solvent_is_refused() {
    let (mut req, f) = pair();
    req.solvent_concentration_m = Some(12.92);
    assert_eq!(
        input_problems(&compute_profile(&req, &f)),
        vec![InputProblem::ConcentrationUnused],
        "[ctl:concentration_unused]"
    );
}

#[test]
fn a_solvent_needs_a_concentration_in_range() {
    let (mut req, f) = pair();
    req.points[1].members[1].role = Role::Solvent;
    assert_eq!(input_problems(&compute_profile(&req, &f)), vec![InputProblem::ConcentrationMissing]);
    for bad in [0.0, -1.0, 60.5, f64::NAN, f64::INFINITY] {
        req.solvent_concentration_m = Some(bad);
        let p = input_problems(&compute_profile(&req, &f));
        assert!(matches!(p.as_slice(), [InputProblem::ConcentrationRange(_)]), "{bad}: {p:?}");
    }
}

#[test]
fn a_job_with_two_roles_is_refused() {
    let (mut req, f) = k_profile();
    req.points[2].members[1].role = Role::Solvent; // t-BuOH: a solute elsewhere
    req.solvent_concentration_m = Some(12.92);
    assert_eq!(
        input_problems(&compute_profile(&req, &f)),
        vec![InputProblem::JobTwoRoles { index: 2, job_id: "tbuoh".into() }],
        "[ctl:one_role]"
    );
}

#[test]
fn a_job_twice_in_one_point_is_refused() {
    let (mut req, f) = pair();
    req.points[1].members.push(solute("tbuoh"));
    assert_eq!(
        input_problems(&compute_profile(&req, &f)),
        vec![InputProblem::JobTwiceInPoint { index: 1, job_id: "tbuoh".into() }],
        "[ctl:job_twice]"
    );
}

#[test]
fn the_declaration_limits_hold() {
    let (req, f) = pair();
    let check = |edit: &dyn Fn(&mut ProfileRequest), want: InputProblem| {
        let mut r = req.clone();
        edit(&mut r);
        let got = input_problems(&compute_profile(&r, &f));
        assert!(got.contains(&want), "want {want:?}, got {got:?}");
    };
    check(&|r| r.points.truncate(1), InputProblem::PointCount(1));
    check(&|r| r.points = (0..41).map(|i| point(&format!("p{i}"), PointKind::Min, vec![solute("ester")])).collect(), InputProblem::PointCount(41));
    check(&|r| r.points[0].label = String::new(), InputProblem::LabelLength { index: 0 });
    check(&|r| r.points[0].label = "x".repeat(81), InputProblem::LabelLength { index: 0 });
    check(&|r| r.points[1].label = r.points[0].label.clone(), InputProblem::DuplicateLabel { index: 1, first: 0 });
    check(&|r| r.points[1].members.clear(), InputProblem::MemberCount { index: 1, count: 0 });
    check(
        &|r| r.points[1].members = (0..9).map(|i| solute(&format!("j{i}"))).collect(),
        InputProblem::MemberCount { index: 1, count: 9 },
    );
    check(&|r| r.points[1].members[0].count = 0, InputProblem::Count { index: 1, job_id: "ank".into(), count: 0 });
    check(&|r| r.points[1].members[0].count = 5, InputProblem::Count { index: 1, job_id: "ank".into(), count: 5 });
    check(&|r| r.zero = Some("nowhere".into()), InputProblem::UnknownZero);
    let mut r = req.clone();
    r.points[1].members[0].job_id = "a/b".into();
    assert_eq!(input_problems(&compute_profile(&r, &f)), vec![InputProblem::JobId { index: 1, member: 0 }]);
    // 80 characters (not bytes) is the limit: 80 Cyrillic letters pass.
    let mut r = req.clone();
    r.points[0].label = "ж".repeat(80);
    assert!(compute_profile(&r, &f).is_ok());
}

#[test]
fn the_request_deserialises_with_count_defaulting_to_one() {
    let json = r#"{"points":[{"label":"a","kind":"min","members":[{"job_id":"j","role":"solute"}]},
                   {"label":"b","kind":"ts","members":[{"job_id":"k","role":"solvent","count":2}]}],
                   "solvent_concentration_m": 12.92}"#;
    let req: ProfileRequest = serde_json::from_str(json).expect("parses");
    assert_eq!(req.points[0].members[0].count, 1);
    assert_eq!(req.points[1].members[0].count, 2);
    assert_eq!(req.points[1].kind, PointKind::Ts);
    assert_eq!(req.zero, None);
}

#[test]
fn a_spectator_job_is_assessed_once_and_its_refusal_names_every_point() {
    let (req, mut f) = k_profile();
    f.get_mut("tbuoh").expect("t-BuOH").converged = None;
    let r = compute_profile(&req, &f);
    let names: Vec<Vec<String>> = refusals(&r)
        .into_iter()
        .filter_map(|x| match x {
            Refusal::Member { job_id, points, .. } if job_id == "tbuoh" => Some(points),
            _ => None,
        })
        .collect();
    assert_eq!(names, vec![K_LABELS[1..].iter().map(|s| s.to_string()).collect::<Vec<_>>()]);
}

// ---------------------------------------------------------------------------------------------
// Warnings (not refusals)
// ---------------------------------------------------------------------------------------------

#[test]
fn imaginary_mode_totals_and_a_ts_without_optts_are_warnings() {
    let (req, mut f) = k_profile();
    f.get_mut("tik").expect("TI").imaginary_count = Some(1);
    let ts = f.get_mut("tscck").expect("TS");
    ts.imaginary_count = Some(0);
    ts.input_content = input(OPT, 0, &with_k(anion()));
    let p = compute_profile(&req, &f).expect("warnings do not refuse");
    assert_eq!(p.points[2].imaginary_modes, 0);
    assert_eq!(
        p.points[2].warnings,
        vec!["a ts point with 0 imaginary modes in total (expected 1)".to_string(), "a ts point with no OptTS member".to_string()]
    );
    assert_eq!(p.points[3].warnings, vec!["a min point with 1 imaginary modes in total (expected 0)".to_string()]);
    assert!(p.points[4].warnings.is_empty());
}

// ---------------------------------------------------------------------------------------------
// The span on its own
// ---------------------------------------------------------------------------------------------

fn sp(label: &'static str, kind: PointKind, dg_kcal: f64) -> SpanPoint<'static> {
    SpanPoint { label, kind, dg_kcal }
}

#[test]
fn a_ts_with_no_preceding_min_has_no_delta() {
    use PointKind::{Min, Ts};
    let r = linear_span(&[sp("t0", Ts, 30.0), sp("t1", Ts, 5.0), sp("m", Min, 0.0), sp("t2", Ts, 10.0)]);
    assert_eq!(r.per_ts.len(), 3);
    for t in &r.per_ts[..2] {
        assert_eq!(t.delta_kcal, None, "[ctl:span_no_preceding_min] `{}` is preceded by no min: {t:?}", t.label);
        assert!(t.reason.is_some() && t.tdi.is_none());
    }
    let s = r.span.expect("t2 has a δ");
    assert_eq!((s.tdts.as_str(), s.tdi.as_str()), ("t2", "m"));
    assert!(near(s.span_kcal, 10.0, 1e-12));

    let none = linear_span(&[sp("t0", Ts, 1.0), sp("m", Min, 0.0)]);
    assert!(none.span.is_none() && none.reason.as_deref() == Some("no ts point has a preceding min point"));
    let no_ts = linear_span(&[sp("a", Min, 0.0), sp("b", Min, 1.0)]);
    assert!(no_ts.span.is_none() && no_ts.reason.as_deref() == Some("the profile has no ts point"));
}

#[test]
fn ties_within_0_005_are_listed_for_the_tdts_and_the_tdi() {
    use PointKind::{Min, Ts};
    let r = linear_span(&[
        sp("a", Min, 0.0),
        sp("b", Min, -5.0),
        sp("c", Min, -4.996),  // 0.004 above b: a TDI tie
        sp("d", Min, -4.994),  // 0.006 above b: not a tie
        sp("t1", Ts, 15.0),    // δ 20.000
        sp("t2", Ts, 14.997),  // δ 19.997: a TDTS tie
        sp("t3", Ts, 14.994),  // δ 19.994: not a tie
    ]);
    let s = r.span.expect("a span");
    assert_eq!((s.tdts.as_str(), s.tdi.as_str()), ("t1", "b"));
    assert_eq!(s.tied_tdts, vec!["t2".to_string()], "[ctl:span_tie] TDTS ties");
    assert_eq!(s.tied_tdi, vec!["c".to_string()], "[ctl:span_tie] TDI ties");
}

#[test]
fn linear_span_is_invariant_under_a_shift() {
    use PointKind::{Min, Ts};
    let pts = [sp("a", Min, 0.0), sp("b", Min, -5.79), sp("t", Ts, 11.38), sp("c", Min, -1.55), sp("u", Ts, 10.98)];
    let base = linear_span(&pts).span.expect("a span");
    for shift in [-30.0, 12.73, 100.0] {
        let moved: Vec<SpanPoint> = pts.iter().map(|p| SpanPoint { dg_kcal: p.dg_kcal + shift, ..*p }).collect();
        let s = linear_span(&moved).span.expect("a span");
        assert!(near(s.span_kcal, base.span_kcal, 1e-9) && s.tdts == base.tdts && s.tdi == base.tdi, "[ctl:zero_invariance] shift {shift}");
    }
}

/// A `%docker` job is refused by the profile table through `ALLOWED_BLOCKS`, whether or not its list
/// sub-blocks parse (ADR-027 W3-D, item 6). NEGATIVE CONTROL (`ctl:docker_profile`): add `docker` to
/// `ALLOWED_BLOCKS` → the member is served → red.
#[test]
fn a_docker_block_with_list_sub_blocks_is_still_refused() {
    let h = format!("{OPT}\n%docker GRIDCENTERATOMS {{0}} END BIAS {{ B 0 1 }} END ALLOWMETALCOORD TRUE END");
    let r = pair_with("ank", |m| m.input_content = input(&h, 0, &with_k(anion())));
    assert_eq!(problems_of(&r, "ank"), vec![MemberProblem::BlockNotAllowed("docker".into())], "[ctl:docker_profile]");
}
