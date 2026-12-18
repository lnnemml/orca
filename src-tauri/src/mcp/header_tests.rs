//! Tests for the header grammar and its depth-tracked block scanner (C7, C12).

use super::header::{parse_header, BlockItem, ParsedHeader, TokenKind, Violation};

fn outside_whys(h: &ParsedHeader) -> Vec<String> {
    h.violations
        .iter()
        .filter_map(|v| match v {
            Violation::OutsideGrammar { why, .. } => Some(why.clone()),
            Violation::Coordinates { .. } => None,
        })
        .collect()
}

fn item_texts(items: &[BlockItem]) -> Vec<String> {
    items
        .iter()
        .map(|i| match i {
            BlockItem::Token(t) => t.text.clone(),
            BlockItem::SubBlock(s) => format!("[{}: {}]", s.name, s.tokens.iter().map(|t| t.text.as_str()).collect::<Vec<_>>().join(" ")),
        })
        .collect()
}

#[test]
fn a_well_formed_header_has_no_violations() {
    let h = parse_header("# Opt+Freq at the study level\n! wB97X-3c CPCM(DMF) Opt Freq\n\n! TightSCF\n");
    assert!(h.violations.is_empty(), "{:?}", h.violations);
    assert_eq!(h.keywords().collect::<Vec<_>>(), ["wB97X-3c", "CPCM(DMF)", "Opt", "Freq", "TightSCF"]);
    assert!(h.blocks.is_empty());
}

#[test]
fn nested_geom_constraints_parse_correctly() {
    let h = parse_header("! Opt\n%geom\n  Constraints\n    {C 0 C}\n    {C 3 C}\n  end\n  MaxIter 200\nend\n");
    assert!(h.violations.is_empty(), "{:?}", h.violations);
    assert_eq!(h.blocks.len(), 1);
    let g = &h.blocks[0];
    assert_eq!((g.name.as_str(), g.closed), ("geom", true));
    assert_eq!(item_texts(&g.items), ["[constraints: {C 0 C} {C 3 C}]", "MaxIter", "200"]);
}

#[test]
fn nested_sub_block_on_one_line() {
    let h = parse_header("%geom Constraints {C 0 C} end end\n");
    assert!(h.violations.is_empty(), "{:?}", h.violations);
    assert_eq!(item_texts(&h.blocks[0].items), ["[constraints: {C 0 C}]"]);
    let h = parse_header("%geom Scan B 0 1 = 1.4, 2.4, 6 end end\n");
    assert!(h.violations.is_empty(), "{:?}", h.violations);
    assert_eq!(item_texts(&h.blocks[0].items), ["[scan: B 0 1 = 1.4, 2.4, 6]"]);
}

#[test]
fn a_one_line_cpcm_block_with_a_quoted_value() {
    let h = parse_header("%cpcm smd true SMDsolvent \"methanol\" end\n");
    assert!(h.violations.is_empty(), "{:?}", h.violations);
    let b = &h.blocks[0];
    assert_eq!((b.name.as_str(), b.closed), ("cpcm", true));
    assert_eq!(item_texts(&b.items), ["smd", "true", "SMDsolvent", "\"methanol\""]);
    assert!(matches!(&b.items[3], BlockItem::Token(t) if t.kind == TokenKind::Quoted));
}

#[test]
fn a_quoted_end_does_not_close_a_block() {
    let h = parse_header("%cpcm SMDsolvent \"end\"\nend\n");
    assert!(h.violations.is_empty(), "{:?}", h.violations);
    assert_eq!(h.blocks.len(), 1);
    assert_eq!(item_texts(&h.blocks[0].items), ["SMDsolvent", "\"end\""]);
}

#[test]
fn a_commented_end_does_not_close_a_block() {
    let h = parse_header("%geom\n  MaxIter 5 # end\n  # end\nend\n");
    assert!(h.violations.is_empty(), "{:?}", h.violations);
    assert_eq!(h.blocks.len(), 1);
    assert_eq!(item_texts(&h.blocks[0].items), ["MaxIter", "5"]);
}

#[test]
fn lines_outside_the_grammar_are_violations() {
    for (text, why) in [
        ("$new_job\n", "a `$` line (a second job)"),
        ("end\n", "a line that is not `!`, a `%` block, a `#` comment or blank"),
        ("Opt\n", "a line that is not `!`, a `%` block, a `#` comment or blank"),
        ("%geom MaxIter 5 end ! Opt\n", "text after a block's `end`"),
        ("%geom MaxIter 5\n", "block %geom never closes"),
        ("%geom\n ! PAL4\nend\n", "a `!` line inside a block"),
        ("%cpcm SMDsolvent \"dmf\n", "an unterminated quoted string"),
        ("%cpcm SMDsolvent \"a#b\" end\n", "a `#` inside a quoted string"),
        ("%geom Constraints {C 0 C end end\n", "an unterminated `{`"),
        ("! Opt\u{a0}Freq\n", "unsupported character U+00A0"),
        ("! Opt\u{b}Freq\n", "unsupported character U+000B"),
        ("! Opt \"x\"\n", "a quoted, braced or second `!` token on a `!` line"),
    ] {
        let h = parse_header(text);
        assert!(outside_whys(&h).iter().any(|w| w == why), "{text:?}: {:?}", h.violations);
    }
}

#[test]
fn a_star_line_is_coordinates_and_outside_the_grammar() {
    let h = parse_header("! SP\n* xyz 0 1\nH 0 0 0\n*\n");
    assert!(h.violations.iter().any(|v| matches!(v, Violation::Coordinates { line: 2, .. })));
    assert!(outside_whys(&h).iter().any(|w| w == "a `*` geometry line"));
    // A `*` line inside a block is still coordinates.
    let h = parse_header("%geom\n* xyz 0 1\nend\n");
    assert!(h.violations.iter().any(|v| matches!(v, Violation::Coordinates { line: 2, .. })));
}

#[test]
fn a_nested_opener_is_recorded_by_name() {
    let h = parse_header("%geom %pal nprocs 4 end end\n");
    assert_eq!(h.nested_openers, vec![(1, "pal".to_string())]);
    assert!(outside_whys(&h).iter().any(|w| w == "a `%` block inside a block"));
}

#[test]
fn crlf_and_case_are_handled() {
    let h = parse_header("! Opt\r\n%GEOM\r\n  CONSTRAINTS\r\n    {C 1 C}\r\n  END\r\nEnd\r\n");
    assert!(h.violations.is_empty(), "{:?}", h.violations);
    assert_eq!(item_texts(&h.blocks[0].items), ["[constraints: {C 1 C}]"]);
}

#[test]
fn a_line_with_two_hashes_is_outside_the_grammar() {
    for text in [
        "! wB97X-3c CPCM(DMF) Opt Freq #x# PAL16\n",
        "%geom MaxIter 5 #x# Recalc_Hess 1\nend\n",
        "# x # %maxcore 99999\n",
        "## a banner\n",
    ] {
        let h = parse_header(text);
        assert!(
            outside_whys(&h).iter().any(|w| w.starts_with("two or more `#` on one line")),
            "{text:?}: {:?}",
            h.violations
        );
    }
    // One `#` is still an ordinary comment.
    assert!(parse_header("! Opt # a note\n").violations.is_empty());
}

#[test]
fn a_non_ascii_character_on_a_bang_line_is_outside_the_grammar() {
    for text in ["! wB97X-3c Opt Freq ſp\n", "! ωB97X-3c Opt\n"] {
        let h = parse_header(text);
        assert!(outside_whys(&h).iter().any(|w| w == "a non-ASCII character on a `!` line"), "{text:?}");
        assert!(h.keyword_lines.is_empty());
    }
}

// --- `%docker` list sub-blocks (ADR-027 W3-D, items 1-2) ------------------------------------------

/// The research's `%docker` headers: DEC-052/053/054/058 (S4-23), measured as ORCA input in
/// `wiki/orca/docker.md`. Each one parses with no violation and reads the lists as sub-blocks.
/// NEGATIVE CONTROL (`ctl:docker_keywords`): remove `docker` from `sub_block_keywords` → the inner
/// `END` closes the block, the rest is "text after a block's `end`" → red.
#[test]
fn the_research_docker_forms_parse() {
    let one_line = "%SOLVATOR NSOLV 4 END\n%DOCKER GRIDCENTERATOMS {26} END ALLOWMETALCOORD TRUE END\n";
    let multi_line = "%solvator NSOLV 4 end\n%docker\n  GRIDCENTERATOMS {26} END\n  BIAS { B 4 17 } END\n  ALLOWMETALCOORD TRUE\nEND\n";
    let bias_first = "%docker BIAS { B 4 17 } end GRIDCENTERATOMS {0:2 5} end end\n";
    let lower = "%docker gridcenteratoms {26} end bias {B 4 17 1.0 1000} end allowmetalcoord true end\n";
    for (text, items) in [
        (one_line, vec!["[gridcenteratoms: {26}]", "ALLOWMETALCOORD", "TRUE"]),
        (multi_line, vec!["[gridcenteratoms: {26}]", "[bias: { B 4 17 }]", "ALLOWMETALCOORD", "TRUE"]),
        (bias_first, vec!["[bias: { B 4 17 }]", "[gridcenteratoms: {0:2 5}]"]),
        (lower, vec!["[gridcenteratoms: {26}]", "[bias: {B 4 17 1.0 1000}]", "allowmetalcoord", "true"]),
    ] {
        let h = parse_header(text);
        assert!(h.violations.is_empty(), "[ctl:docker_keywords] {text:?}: {:?}", h.violations);
        let docker = h.blocks.iter().find(|b| b.name == "docker").expect("a %docker block");
        assert!(docker.closed, "{text:?}");
        assert_eq!(item_texts(&docker.items), items, "[ctl:docker_keywords] {text:?}");
    }
}

/// The only guard for a forgotten inner `END` that leaves an extra `END` to close the block: the
/// sub-block then holds words after its list. NEGATIVE CONTROL (`ctl:docker_shape`): drop the shape
/// rule → no violation at all → red.
#[test]
fn a_docker_list_sub_block_holds_exactly_one_nonempty_list() {
    let shape = "a `%docker` list sub-block holds exactly one non-empty `{…}` list";
    for text in [
        "%docker GRIDCENTERATOMS {26} ALLOWMETALCOORD TRUE END END\n",
        "%docker GRIDCENTERATOMS { } END END\n",
        "%docker GRIDCENTERATOMS {} END END\n",
        "%docker GRIDCENTERATOMS {0} {1} END END\n",
        "%docker BIAS END END\n",
        "%docker BIAS word END END\n",
        "%docker BIAS \"x\" END END\n",
    ] {
        let h = parse_header(text);
        assert_eq!(outside_whys(&h), [shape], "[ctl:docker_shape] {text:?}: {:?}", h.violations);
    }
}

/// A repeated list keyword in one block is refused: ORCA's reading is unmeasured, and the allowlist's
/// "appears twice" check does not run for a non-allowlisted block. NEGATIVE CONTROL
/// (`ctl:docker_repeat`): drop the repeat rule → no violation → red.
#[test]
fn a_repeated_docker_list_sub_block_is_outside_the_grammar() {
    for text in [
        "%docker GRIDCENTERATOMS {0} END GRIDCENTERATOMS {1} END END\n",
        "%docker BIAS { B 0 1 } END GRIDCENTERATOMS {0} END bias { B 0 2 } end END\n",
    ] {
        let h = parse_header(text);
        assert_eq!(outside_whys(&h).len(), 1, "[ctl:docker_repeat] {text:?}: {:?}", h.violations);
        assert!(outside_whys(&h)[0].contains("appears twice"), "{text:?}");
    }
    // Different keywords once each, and the same keyword in two different blocks, are not repeats here.
    assert!(parse_header("%docker GRIDCENTERATOMS {0} END BIAS { B 0 1 } END END\n").violations.is_empty());
}

/// ORCA hard-errors on both (`wiki/orca/docker.md`): a missing inner `END` runs the list parser on
/// to the block's `END`, and an extra `END` puts the rest outside the block. The grammar must not
/// read either as a valid block.
#[test]
fn a_docker_missing_or_extra_end_is_outside_the_grammar() {
    for (text, why) in [
        ("%docker GRIDCENTERATOMS {0} ALLOWMETALCOORD TRUE END\n", "block %docker never closes"),
        ("%docker\n  GRIDCENTERATOMS {0}\n  ALLOWMETALCOORD TRUE\nEND\n", "block %docker never closes"),
        ("%docker GRIDCENTERATOMS {0} END ALLOWMETALCOORD TRUE\n", "block %docker never closes"),
        ("%docker GRIDCENTERATOMS {0} END END ALLOWMETALCOORD TRUE END\n", "text after a block's `end`"),
    ] {
        let h = parse_header(text);
        assert!(outside_whys(&h).iter().any(|w| w == why), "{text:?}: {:?}", h.violations);
    }
}

/// Only `%docker` gains the two keywords: they are plain words in another block, and `%geom`'s
/// sub-blocks keep their rules.
#[test]
fn the_docker_keywords_open_sub_blocks_in_docker_only() {
    let h = parse_header("%geom bias {B 0 1} end\n");
    assert!(h.blocks[0].items.iter().all(|i| matches!(i, BlockItem::Token(_))), "{:?}", h.blocks[0].items);
    let h = parse_header("%docker Constraints {C 0 C} end end\n");
    assert!(h.blocks[0].items.iter().all(|i| matches!(i, BlockItem::Token(_))), "{:?}", h.blocks[0].items);
    assert!(outside_whys(&h).iter().any(|w| w == "text after a block's `end`"), "{:?}", h.violations);
}

/// A `{…}` that is a direct item of `%docker` is outside the grammar: it is not a list sub-block, so
/// R6 would never read it (item 11). Each form lexes as a plain word then a `Braced` token. The same
/// text in `%geom` is untouched (item 11: `%geom` is not changed). NEGATIVE CONTROL
/// (`ctl:docker_toplevel_list`): drop the rule → no violation → red.
#[test]
fn a_braced_list_at_the_top_level_of_docker_is_outside_the_grammar() {
    let why = "a `{…}` list outside a `%docker` list sub-block";
    for text in [
        "%docker GRIDCENTERATOMS= {99} END\n",
        "%docker GRIDCENTERATOMS[0] {99} END\n",
        "%docker {99} END\n",
        "%docker NREPEATGUEST {99} END\n",
        "%docker Constraints {C 0 C} end\n",
    ] {
        let h = parse_header(text);
        assert_eq!(outside_whys(&h), [why], "[ctl:docker_toplevel_list] {text:?}: {:?}", h.violations);
    }
    // A list inside its own sub-block is not top level, and `%geom` keeps its braced entries.
    assert!(parse_header("%docker GRIDCENTERATOMS {0} END BIAS { B 0 1 } END END\n").violations.is_empty());
    assert!(parse_header("%geom Constraints {C 0 C} end end\n").violations.is_empty());
}
