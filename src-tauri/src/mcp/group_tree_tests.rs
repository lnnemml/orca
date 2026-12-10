//! Tests for the group tree (ADR-027 B7 amendment, items 10 and 14): parity with the TS picker's
//! `groupPath` / `formatGroupPath` / `projectRootOf` / `childCount` / `matchesPathQuery` over the
//! fixtures of `src/groups/destination.test.ts` (each expected value is the TS test's own), and the
//! refusals where the Rust walk deliberately diverges (a dangling parent, a cycle).

use super::group_tree::*;
use crate::models::group::Group;

fn g(id: &str, name: &str, parent: Option<&str>) -> Group {
    Group { id: id.into(), name: name.into(), parent_id: parent.map(str::to_string), created_at: "2026-01-01".into() }
}

const SP: &str = "b SP r2SCAN-3c (переранжування)";
const STEP2: &str = "Крок 2 · K⁺(DMF)ₙ";

/// `destination.test.ts`' `tree`: a slice of the sultone study, the leaf `SP` under three parents.
fn tree() -> Vec<Group> {
    vec![
        g("root", "Сультони", None),
        g("e4", "Етап 4", Some("root")),
        g("k2", STEP2, Some("e4")),
        g("ts", "03 TS C–C", Some("k2")),
        g("sol", "a SOLVATOR xTB", Some("ts")),
        g("sp1", SP, Some("ts")),
        g("k3", "Крок 3", Some("e4")),
        g("sp2", SP, Some("k3")),
        g("e2", "Етап 2", Some("root")),
        g("sp3", SP, Some("e2")),
        g("isrib", "ISRIB", None),
        g("isrib-a", "a GOAT xTB", Some("isrib")),
    ]
}

fn ids(groups: &[Group], chain: &[usize]) -> Vec<String> {
    chain.iter().map(|&i| groups[i].id.clone()).collect()
}

/// PARITY with `groupPath` / `formatGroupPath`: the depth-4 group `sol` (five segments, root
/// first) formats exactly as the TS test expects; duplicate leaves format apart.
#[test]
fn the_path_matches_format_group_path() {
    let groups = tree();
    let index = GroupIndex::new(&groups);
    let chain = index.chain("sol").unwrap();
    assert_eq!(ids(&groups, &chain), ["root", "e4", "k2", "ts", "sol"]);
    assert_eq!(ids(&groups, &index.chain("root").unwrap()), ["root"]);
    assert_eq!(index.path_text(&chain), ("Сультони › Етап 4 › Крок 2 · K⁺(DMF)ₙ › 03 TS C–C › a SOLVATOR xTB".to_string(), false));
    let path = |id: &str| index.path_text(&index.chain(id).unwrap()).0;
    assert_ne!(path("sp1"), path("sp2"));
    assert!(path("sp2").contains("Крок 3") && path("sp3").contains("Етап 2"));
}

/// PARITY with `projectRootOf` and `childCount`.
#[test]
fn the_project_and_the_subgroup_count_match_the_ts() {
    let groups = tree();
    let index = GroupIndex::new(&groups);
    let project = |id: &str| index.project_id(&index.chain(id).unwrap()).to_string();
    assert_eq!((project("sol"), project("root"), project("isrib-a")), ("root".into(), "root".into(), "isrib".into()));
    assert_eq!(index.chain("nope"), Err(TreeError::Unknown { group: "nope".into() }));
    let counts: Vec<usize> = ["ts", "e4", "sol", "nope"].iter().map(|id| index.child_count(id)).collect();
    assert_eq!(counts, [2, 2, 0, 0]);
}

/// The path is cut to 360 serialised bytes, root first, and says so.
#[test]
fn a_long_path_is_cut_root_first() {
    let groups = vec![g("r", &"\"".repeat(100), None), g("a", &"\u{1}".repeat(100), Some("r"))];
    let index = GroupIndex::new(&groups);
    let (path, cut) = index.path_text(&index.chain("a").unwrap());
    let served = serde_json::to_string(&path).unwrap();
    assert!(cut && served.len() - 2 <= GROUP_PATH_MAX_BYTES, "{} bytes", served.len());
    assert!(path.starts_with(&"\"".repeat(100)) && path.ends_with('…'), "the project is kept: {path}");
}

/// The walk refuses what the TS `pathFrom` forgives (a dangling parent is a root there; a cycle
/// ends there): a wrong path or project is never served.
#[test]
fn a_dangling_parent_or_a_cycle_is_corrupt() {
    let orphan = vec![g("o", "Orphan", Some("gone")), g("c", "Child", Some("o"))];
    let index = GroupIndex::new(&orphan);
    let err = index.chain("c").unwrap_err();
    assert_eq!(err, TreeError::DanglingParent { group: "o".into(), parent: "gone".into() });
    assert!(err.to_string().starts_with("group hierarchy is corrupt"), "{err}");

    let cycle = vec![g("a", "A", Some("b")), g("b", "B", Some("a")), g("x", "X", None)];
    let index = GroupIndex::new(&cycle);
    let err = index.chain("a").unwrap_err();
    assert_eq!(err, TreeError::Cycle { group: "a".into(), bound: 3 });
    assert!(err.to_string().starts_with("group hierarchy is corrupt"), "{err}");
    let self_parent = vec![g("s", "S", Some("s"))];
    assert!(matches!(GroupIndex::new(&self_parent).chain("s"), Err(TreeError::Cycle { .. })));
}

const SEGS: [&str; 4] = ["Етап 4", STEP2, "03 TS C–C", "a SOLVATOR xTB"];

/// F3 PARITY with `matchesPathQuery` — every case of `destination.test.ts`' "ordered tokens"
/// block, with the TS test's expected value. NEGATIVE CONTROL (`ctl:nfkc`): drop `.nfkc()` from
/// `search_form` → `k+` misses `K⁺`, `dmf)n` misses `(DMF)ₙ` and NFD `й` misses NFC `й` → red.
#[test]
fn path_query_parity_with_the_ts_fixtures() {
    let cases: [(&[&str], &str, bool); 11] = [
        (&SEGS, "", true),
        (&SEGS, "   ", true),
        (&[], "", true),
        (&SEGS, "2 03 sol", true),
        (&SEGS, "sol 03", false),
        (&SEGS, "03 2", false),
        (&SEGS, "ЕТАП крок", true),
        (&SEGS, "k⁺(dmf)ₙ", true),
        (&["03 TS C–C"], "c–c 03", true),
        (&["abcd"], "abc bcd", true),
        (&SEGS, "2 zzz", false),
    ];
    for (segments, query, expected) in cases {
        assert_eq!(matches_path_query(segments, query), expected, "{query:?} over {segments:?}");
    }
    assert!(matches_path_query(&SEGS, "k+"), "[ctl:nfkc] 'k+' finds K⁺");
    assert!(matches_path_query(&SEGS, "dmf)n"), "[ctl:nfkc] 'dmf)n' finds (DMF)ₙ");

    let nfc = "й"; // U+0439
    let nfd = "и\u{306}"; // U+0438 U+0306
    assert_ne!(nfc, nfd, "the two really are different code points");
    assert!(matches_path_query(&["Крок й"], nfd), "[ctl:nfkc] NFD й finds NFC й");
    assert!(matches_path_query(&["Крок и\u{306}"], nfc), "[ctl:nfkc] NFC й finds NFD й");
}

/// PARITY with `searchGroupsByPath`'s filter (the order is the TS's concern, not `list_groups`'):
/// the matching set for an ordered query, a duplicate leaf, and a project scope.
#[test]
fn the_matching_set_matches_search_groups_by_path() {
    let groups = tree();
    let index = GroupIndex::new(&groups);
    let hits = |query: &str, project: Option<&str>| -> Vec<String> {
        let tokens = query_tokens(query);
        let mut out: Vec<String> = (0..groups.len())
            .filter(|&i| {
                let chain = index.chain_at(i).unwrap();
                let forms: Vec<String> = chain.iter().map(|&s| search_form(&groups[s].name)).collect();
                project.is_none_or(|p| index.project_id(&chain) == p) && matches_tokens(&forms, &tokens)
            })
            .map(|i| groups[i].id.clone())
            .collect();
        out.sort();
        out
    };
    assert_eq!(hits("2 03 sol", None), ["sol"]);
    assert!(hits("sol 03", None).is_empty());
    assert_eq!(hits("переранж", None), ["sp1", "sp2", "sp3"]);
    assert_eq!(hits("xtb", Some("isrib")), ["isrib-a"]);
    assert_eq!(hits("xtb", None), ["isrib-a", "sol"]);
    assert_eq!(hits("03", None), ["sol", "sp1", "ts"]);
}
