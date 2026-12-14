//! Tests for the pure SI-code core (`commands::si_codes`): the code type, the prefix rule, the
//! numbering and the plan. Each refusal has a test whose named assertion goes red when its check is
//! removed (the controls are listed on each test).

use std::collections::BTreeMap;

use super::*;

fn unit(unit_id: &str, name: &str, jobs: &[(&str, &str)]) -> SiUnit {
    SiUnit {
        unit_id: unit_id.to_string(),
        name: name.to_string(),
        jobs: jobs.iter().map(|(id, status)| SiUnitJob { job_id: id.to_string(), status: status.to_string() }).collect(),
    }
}

fn row(job_id: &str, code: &str, job_exists: bool) -> StoredCode {
    StoredCode { job_id: job_id.to_string(), code: SiCode::parse_canonical(code).unwrap(), job_exists }
}

fn prefixes(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs.iter().map(|(u, p)| (u.to_string(), p.to_string())).collect()
}

fn new(list: &[&str]) -> Vec<String> {
    list.iter().map(|p| p.to_string()).collect()
}

fn pairs(codes: &[NewCode]) -> Vec<(&str, &str)> {
    codes.iter().map(|c| (c.job_id.as_str(), c.code.as_str())).collect()
}

fn prefix(p: &str) -> Prefix {
    Prefix::exact(p).unwrap()
}

// --- the code ---------------------------------------------------------------------------------

#[test]
fn a_code_renders_three_digits_and_wider_above_999() {
    assert_eq!(SiCode::new(prefix("E1"), 1).unwrap().to_string(), "E1-001");
    assert_eq!(SiCode::new(prefix("E4"), 261).unwrap().to_string(), "E4-261");
    assert_eq!(SiCode::new(prefix("E1"), 1000).unwrap().to_string(), "E1-1000");
    assert_eq!(SiCode::new(prefix("ABCDEFGH"), MAX_NUMBER).unwrap().to_string(), "ABCDEFGH-999999999");
    assert_eq!(SiCode::new(prefix("E1"), 0), None);
    assert_eq!(SiCode::new(prefix("E1"), MAX_NUMBER + 1), None);
}

/// Item 2: only the canonical spelling parses, so a cited code is never re-rendered differently.
/// NEGATIVE CONTROL: drop the `to_string() == text` comparison → `E1-0001` parses → red at
/// `[ctl:code_canonical]`.
#[test]
fn only_a_canonical_code_parses() {
    for good in ["E1-001", "E4-261", "E1-1000", "X-999", "ABCDEFGH-999999999", "7-010"] {
        let code = SiCode::parse_canonical(good).unwrap_or_else(|| panic!("{good} is canonical"));
        assert_eq!(code.to_string(), good);
    }
    for bad in [
        "E1-01", "E1-0001", "E1-000", "e1-001", "E1001", "E1-", "-001", "E1-00a", "E1-001 ", " E1-001", "E1--001", "E1-0-01",
        "ABCDEFGHI-001", "E1-1000000000", "E1-0000000001", "Е1-001", "E1-+01", "E1-٠٠١",
    ] {
        assert_eq!(SiCode::parse_canonical(bad), None, "[ctl:code_canonical] {bad:?} must be refused");
    }
}

#[test]
fn a_typed_prefix_is_upper_cased_then_checked() {
    assert_eq!(Prefix::normalise("e1"), Some(prefix("E1")));
    assert_eq!(Prefix::normalise("abcdefgh"), Some(prefix("ABCDEFGH")));
    for bad in ["", "E-1", "E 1", "abcdefghi", "Е1", "ß1", "E_1"] {
        assert_eq!(Prefix::normalise(bad), None, "{bad:?}");
    }
    assert_eq!(Prefix::exact("e1"), None, "a stored or cited prefix is not case-folded");
}

// --- the refusals -----------------------------------------------------------------------------

/// NEGATIVE CONTROL: remove the unknown-unit check → the export proceeds → red at
/// `[ctl:rule_unknown_unit]`.
#[test]
fn an_unknown_unit_is_refused() {
    let units = [unit("g1", "Stage 1", &[("a", "parsed")])];
    let got = plan_new_codes(&units, &[], &prefixes(&[("g1", "E1"), ("nope", "E9")]), &new(&["E1", "E9"]));
    assert_eq!(got, Err(SiRefusal::UnknownUnit { unit_id: "nope".into() }), "[ctl:rule_unknown_unit]");
}

/// NEGATIVE CONTROL: skip a unit without a prefix instead of refusing → red at
/// `[ctl:rule_missing_prefix]`.
#[test]
fn a_unit_with_uncoded_jobs_needs_a_prefix() {
    let units = [unit("g1", "Stage 1", &[("a", "parsed")]), unit("g2", "Stage 2", &[("b", "failed"), ("c", "running")])];
    let got = plan_new_codes(&units, &[], &prefixes(&[("g1", "E1")]), &new(&["E1"]));
    assert_eq!(
        got,
        Err(SiRefusal::MissingPrefix { unit_id: "g2".into(), unit_name: "Stage 2".into(), uncoded: 2 }),
        "[ctl:rule_missing_prefix]"
    );
}

/// NEGATIVE CONTROL: take the typed text as the prefix unchecked → red at `[ctl:rule_malformed]`.
#[test]
fn a_malformed_prefix_is_refused() {
    let units = [unit("g1", "Stage 1", &[("a", "parsed")])];
    for typed in ["E-1", "", "Е1", "TOOLONG99"] {
        let got = plan_new_codes(&units, &[], &prefixes(&[("g1", typed)]), &new(&[typed]));
        assert_eq!(
            got,
            Err(SiRefusal::MalformedPrefix { unit_id: "g1".into(), unit_name: "Stage 1".into(), given: typed.into() }),
            "[ctl:rule_malformed] {typed:?}"
        );
    }
}

/// N-MED-1 (option i): a fully coded sibling holds `E3`; a new unit in the same export asks `E3` and
/// is refused — the sibling is outside its subtree, and it holds no `E3` itself. NEGATIVE CONTROL:
/// make the per-unit rule always pass → the export proceeds → red at `[ctl:rule_per_unit]`.
#[test]
fn a_new_unit_cannot_take_a_fully_coded_siblings_prefix() {
    let units = [unit("s1", "Stage 3", &[("a", "parsed"), ("b", "parsed")]), unit("s2", "Stage 3b", &[("c", "parsed")])];
    let stored = [row("a", "E3-001", true), row("b", "E3-002", true)];
    let got = plan_new_codes(&units, &stored, &prefixes(&[("s2", "E3")]), &[]);
    assert_eq!(
        got,
        Err(SiRefusal::PrefixHeldOutside {
            unit_id: "s2".into(),
            unit_name: "Stage 3b".into(),
            prefix: prefix("E3"),
            holder_job_id: "a".into(),
            holder_code: SiCode::parse_canonical("E3-001").unwrap()
        }),
        "[ctl:rule_per_unit]"
    );
}

/// M7, subsumed by the per-unit rule: a job outside the exported subtree holds `E1`, so a unit of
/// this export holding none cannot take it (control: `[ctl:rule_per_unit]`, as above).
#[test]
fn a_prefix_held_outside_the_export_is_refused() {
    let units = [unit("g", "Other study 1", &[("a", "parsed")])];
    let stored = [row("elsewhere", "E1-001", true)];
    let got = plan_new_codes(&units, &stored, &prefixes(&[("g", "e1")]), &[]);
    assert!(matches!(got, Err(SiRefusal::PrefixHeldOutside { ref holder_job_id, .. }) if holder_job_id == "elsewhere"), "[ctl:rule_per_unit] {got:?}");
}

/// MED-1 (a): a stage exported alone, every sub-group already coded `E4`. Each sub-group continues
/// `E4` (it holds it), and the shared-prefix rule passes (every taker holds it); numbering continues
/// in folder order — the first unit's new jobs, then the second's.
#[test]
fn sub_groups_of_a_coded_stage_each_continue_its_prefix() {
    let units = [
        unit("k", "K salts", &[("k1", "parsed"), ("k2", "parsed"), ("knew", "parsed")]),
        unit("s", "Solvent", &[("s1", "parsed"), ("snew1", "completed"), ("snew2", "failed")]),
    ];
    let stored = [row("k1", "E4-001", true), row("k2", "E4-002", true), row("s1", "E4-003", true)];
    let got = plan_new_codes(&units, &stored, &prefixes(&[("k", "E4"), ("s", "E4")]), &[]).unwrap();
    assert_eq!(pairs(&got), [("knew", "E4-004"), ("snew1", "E4-005"), ("snew2", "E4-006")]);
}

/// A new sub-group inside a coded stage: exported from the stage (the new sub-group is a unit, the
/// coded sub-group a sibling) its `E4` is refused; exported from the project root (the stage is the
/// unit and holds `E4`) it is allowed and continues the stage's numbering.
#[test]
fn a_new_sub_group_continues_its_stages_prefix_only_when_the_stage_is_the_unit() {
    let stored = [row("k1", "E4-001", true), row("k2", "E4-002", true)];
    let from_stage = [unit("stage", "E4 stage", &[]), unit("k", "K salts", &[("k1", "parsed"), ("k2", "parsed")]), unit("new", "New", &[("n1", "parsed")])];
    let refused = plan_new_codes(&from_stage, &stored, &prefixes(&[("new", "E4")]), &[]);
    assert!(matches!(refused, Err(SiRefusal::PrefixHeldOutside { ref unit_id, .. }) if unit_id == "new"), "[ctl:rule_per_unit] {refused:?}");

    let from_root = [unit("root", "Sultones", &[]), unit("stage", "E4 stage", &[("k1", "parsed"), ("k2", "parsed"), ("n1", "parsed")])];
    let allowed = plan_new_codes(&from_root, &stored, &prefixes(&[("stage", "E4")]), &[]).unwrap();
    assert_eq!(pairs(&allowed), [("n1", "E4-003")]);
}

/// A reserved row (its job deleted) holds no prefix for the rule — a unit holding nothing may take
/// its prefix — but its number still counts: the next code skips past it, and the prefix is not new.
/// NEGATIVE CONTROLS: count reserved rows as holders → red at `[ctl:rule_reserved_blocks]`; take the
/// maximum over existing jobs' rows only → red at `[ctl:numbering_reserved]`.
#[test]
fn a_reserved_row_does_not_block_but_its_number_is_never_reissued() {
    let units = [unit("g", "Stage 1", &[("a", "parsed"), ("b", "parsed")])];
    let stored = [row("gone-1", "E1-007", false)];
    let got = plan_new_codes(&units, &stored, &prefixes(&[("g", "E1")]), &[]);
    assert!(got.is_ok(), "[ctl:rule_reserved_blocks] {got:?}");
    assert_eq!(pairs(&got.unwrap()), [("a", "E1-008"), ("b", "E1-009")], "[ctl:numbering_reserved] not new, and numbering continues past it");

    let units = [unit("h", "Stage 2", &[("c", "parsed"), ("d", "parsed")])];
    let stored = [row("gone-2", "E2-009", false), row("c", "E2-003", true)];
    let got = plan_new_codes(&units, &stored, &prefixes(&[("h", "E2")]), &[]).unwrap();
    assert_eq!(pairs(&got), [("d", "E2-010")], "[ctl:numbering_reserved] the maximum counts the reserved row");
}

/// Two units asking one prefix that neither holds (nothing else does either, and it is confirmed new):
/// refused. NEGATIVE CONTROL: remove the shared-prefix check → red at `[ctl:rule_shared]`.
#[test]
fn two_units_cannot_share_a_prefix_unless_both_hold_it() {
    let units = [unit("a", "Stage 5", &[("x", "parsed")]), unit("b", "Stage 5b", &[("y", "parsed")])];
    let got = plan_new_codes(&units, &[], &prefixes(&[("a", "E5"), ("b", "E5")]), &new(&["E5"]));
    assert_eq!(got, Err(SiRefusal::PrefixShared { prefix: prefix("E5"), unit_ids: vec!["a".into(), "b".into()] }), "[ctl:rule_shared]");
}

/// HIGH-1: a prefix with no row at all needs the explicit yes; listed (in any case) it starts at
/// `-001`; a listed prefix that already has rows changes nothing. NEGATIVE CONTROL: remove the
/// new-prefix check → red at `[ctl:rule_new_prefix]`.
#[test]
fn a_new_numbering_needs_confirmation() {
    let units = [unit("g", "Stage 1", &[("a", "parsed"), ("b", "parsed")])];
    let got = plan_new_codes(&units, &[], &prefixes(&[("g", "E1")]), &[]);
    assert_eq!(got, Err(SiRefusal::NewPrefixNotConfirmed { prefix: prefix("E1") }), "[ctl:rule_new_prefix]");
    let got = plan_new_codes(&units, &[], &prefixes(&[("g", "E1")]), &new(&["E7"]));
    assert_eq!(got, Err(SiRefusal::NewPrefixNotConfirmed { prefix: prefix("E1") }), "[ctl:rule_new_prefix] another prefix's tick");

    let got = plan_new_codes(&units, &[], &prefixes(&[("g", "E1")]), &new(&["e1"])).unwrap();
    assert_eq!(pairs(&got), [("a", "E1-001"), ("b", "E1-002")]);

    let stored = [row("a", "E1-001", true)];
    let got = plan_new_codes(&units, &stored, &prefixes(&[("g", "E1")]), &new(&["E1"])).unwrap();
    assert_eq!(pairs(&got), [("b", "E1-002")], "a listed prefix that has rows is ignored");
}

/// A prefix given for a unit with no uncoded job is ignored — even one that is malformed or that the
/// rule would refuse.
#[test]
fn a_prefix_for_a_unit_with_nothing_to_code_is_ignored() {
    let units = [unit("done", "Coded", &[("a", "parsed"), ("d", "draft")]), unit("todo", "Stage 2", &[("b", "parsed")])];
    let stored = [row("a", "E1-001", true), row("z", "E2-001", true)];
    let got = plan_new_codes(&units, &stored, &prefixes(&[("done", "bad-prefix"), ("todo", "E9")]), &new(&["E9"])).unwrap();
    assert_eq!(pairs(&got), [("b", "E9-001")]);
    let got = plan_new_codes(&units[..1], &stored, &prefixes(&[("done", "E2")]), &[]).unwrap();
    assert_eq!(got, vec![], "E2 is held outside, but `done` needs no prefix");
}

/// Drafts never get a code; already coded jobs keep theirs; the rest are numbered in the order given
/// (folder order), not by id. NEGATIVE CONTROL: treat a draft as codable → red at `[ctl:draft_skipped]`.
#[test]
fn drafts_are_skipped_and_folder_order_is_kept() {
    let units = [unit("g", "Stage 1", &[("zeta", "parsed"), ("draft", "draft"), ("coded", "parsed"), ("alpha", "queued")])];
    let stored = [row("coded", "E1-001", true)];
    let got = plan_new_codes(&units, &stored, &prefixes(&[("g", "E1")]), &[]).unwrap();
    assert_eq!(pairs(&got), [("zeta", "E1-002"), ("alpha", "E1-003")], "[ctl:draft_skipped]");
}

#[test]
fn a_prefix_out_of_numbers_is_refused() {
    let units = [unit("g", "Stage 1", &[("a", "parsed")])];
    let stored = [row("z", "E1-999999999", false)];
    let got = plan_new_codes(&units, &stored, &prefixes(&[("g", "E1")]), &[]);
    assert_eq!(got, Err(SiRefusal::NumbersExhausted { prefix: prefix("E1") }));
}

/// The refusals reach the UI as `AppError::Invalid`, naming the unit and the prefix.
#[test]
fn a_refusal_names_the_unit_and_the_prefix() {
    let refusal = SiRefusal::PrefixHeldOutside {
        unit_id: "s2".into(),
        unit_name: "Stage 3b".into(),
        prefix: prefix("E3"),
        holder_job_id: "a".into(),
        holder_code: SiCode::parse_canonical("E3-007").unwrap(),
    };
    let message = AppError::from(refusal).to_string();
    assert!(message.starts_with("invalid input:") && message.contains("Stage 3b") && message.contains("E3") && message.contains("s2"), "{message}");
    assert!(message.contains("job a (E3-007)"), "[ctl:refusal_names_code] the refusal names the holder's code too: {message}");
}

// --- the plan ---------------------------------------------------------------------------------

/// The proposal: the most used prefix of the unit's coded jobs, a tie going to the lexicographically
/// smallest (`E10` < `E2` by code point). NEGATIVE CONTROL: let a later equal count win the fold →
/// red at `[ctl:proposal_tie]`.
#[test]
fn the_proposal_is_the_most_used_prefix_ties_to_the_smallest() {
    let units = [unit("g", "Stage 9", &[("a", "parsed"), ("b", "parsed"), ("c", "parsed"), ("d", "parsed"), ("e", "parsed"), ("f", "draft")])];
    let stored = [row("a", "E2-001", true), row("b", "E10-001", true), row("c", "E2-002", true), row("d", "E10-002", true)];
    let plan = &plan_units(&units, &stored)[0];
    assert_eq!((plan.codable, plan.coded, plan.uncoded), (5, 4, 1));
    assert_eq!(plan.held, [HeldPrefix { prefix: prefix("E10"), count: 2 }, HeldPrefix { prefix: prefix("E2"), count: 2 }]);
    assert_eq!(plan.proposal, Some(Candidate { prefix: prefix("E10"), allowed: true, blocked_by_job: None, new: false }), "[ctl:proposal_tie]");
    assert_eq!(plan.reason, ProposalReason::MostUsed { count: 2 });
}

/// With no coded job: `"E"` + the name's first ASCII digit run, if it fits in 8 and the rule allows
/// it; else no proposal, with the reason.
#[test]
fn the_proposal_from_the_group_name_respects_the_rule() {
    let units = [
        unit("a", "Stage 3 — TS, run 7", &[("a1", "parsed")]),
        unit("b", "Без номера", &[("b1", "parsed")]),
        unit("c", "Run 1234567890", &[("c1", "parsed")]),
        unit("d", "E1 minima", &[("d1", "parsed")]),
    ];
    let stored = [row("outside", "E1-001", true)];
    let plans = plan_units(&units, &stored);
    assert_eq!(plans[0].proposal, Some(Candidate { prefix: prefix("E3"), allowed: true, blocked_by_job: None, new: true }));
    assert_eq!(plans[0].reason, ProposalReason::FromGroupName);
    assert_eq!((plans[1].proposal.as_ref(), &plans[1].reason), (None, &ProposalReason::NoDigitsInName));
    assert_eq!((plans[2].proposal.as_ref(), &plans[2].reason), (None, &ProposalReason::FromGroupNameTooLong { candidate: "E1234567890".into() }));
    assert_eq!(
        (plans[3].proposal.as_ref(), &plans[3].reason),
        (None, &ProposalReason::FromGroupNameNotAllowed { prefix: prefix("E1"), blocked_by_job: "outside".into() })
    );
}

#[test]
fn a_typed_candidate_is_checked_against_the_rule() {
    let units = [unit("s1", "Stage 3", &[("a", "parsed")]), unit("s2", "Stage 3b", &[("c", "parsed")])];
    let stored = [row("a", "E3-001", true), row("gone", "E8-004", false)];
    let check = |u: &str, p: &str| check_candidate(&units, &stored, u, p);
    assert_eq!(check("s2", "e3").unwrap(), Candidate { prefix: prefix("E3"), allowed: false, blocked_by_job: Some("a".into()), new: false });
    assert_eq!(check("s1", "E3").unwrap(), Candidate { prefix: prefix("E3"), allowed: true, blocked_by_job: None, new: false });
    assert_eq!(check("s2", "E8").unwrap(), Candidate { prefix: prefix("E8"), allowed: true, blocked_by_job: None, new: false });
    assert_eq!(check("s2", "E9").unwrap(), Candidate { prefix: prefix("E9"), allowed: true, blocked_by_job: None, new: true });
    assert!(matches!(check("s3", "E9"), Err(SiRefusal::UnknownUnit { .. })));
    assert!(matches!(check("s2", "E-9"), Err(SiRefusal::MalformedPrefix { .. })));
}

/// LOW-1 (A1 verifier): a job listed in two units is refused before anything is planned — otherwise
/// the root unit, given its whole subtree, would "hold" every sub-group's prefix. NEGATIVE CONTROL:
/// remove the `check_disjoint` call from `plan_new_codes` → the plan proceeds → red at
/// `[ctl:units_disjoint]`.
#[test]
fn overlapping_units_are_refused() {
    let units = [unit("root", "Root", &[("a", "parsed"), ("b", "parsed")]), unit("e1", "E1", &[("b", "parsed")])];
    let got = plan_new_codes(&units, &[], &prefixes(&[("root", "E0"), ("e1", "E1")]), &new(&["E0", "E1"]));
    assert_eq!(
        got,
        Err(SiRefusal::JobInTwoUnits { job_id: "b".into(), first_unit_id: "root".into(), second_unit_id: "e1".into() }),
        "[ctl:units_disjoint]"
    );
    assert_eq!(check_disjoint(&units[..1]), Ok(()));
}
