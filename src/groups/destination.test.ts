import { describe, it, expect } from "vitest";
import type { Group } from "../types";
import {
  RECENT_CAP,
  RECENT_DESTINATIONS_KEY,
  childCount,
  formatGroupPath,
  groupPath,
  liveRecent,
  matchesPathQuery,
  parseRecent,
  projectRootOf,
  recentInProject,
  recordRecent,
  resolveDefaultDestination,
  searchGroupsByPath,
  serializeRecent,
  shouldRecordRecent,
  resolveGroupAssignment,
  suggestDestinations,
} from "./destination";

function g(id: string, name: string, parent_id: string | null, created_at = "2026-01-01"): Group {
  return { id, name, parent_id, created_at };
}

// A slice of the sultone study (ADR-030 Context): the leaf `b SP …` repeats under two steps.
const SP = "b SP r2SCAN-3c (переранжування)";
const STEP2 = "Крок 2 · K⁺(DMF)ₙ";
const tree: Group[] = [
  g("root", "Сультони", null),
  g("e4", "Етап 4", "root"),
  g("k2", STEP2, "e4"),
  g("ts", "03 TS C–C", "k2"),
  g("sol", "a SOLVATOR xTB", "ts"),
  g("sp1", SP, "ts"),
  g("k3", "Крок 3", "e4"),
  g("sp2", SP, "k3"), // the same leaf name under another step
  g("e2", "Етап 2", "root"),
  g("sp3", SP, "e2"),
  g("isrib", "ISRIB", null),
  g("isrib-a", "a GOAT xTB", "isrib"),
];
const path = (id: string) => groupPath(tree, id);

describe("groupPath / formatGroupPath", () => {
  it("is root → … → the group, the group last", () => {
    expect(path("sol").map((x) => x.id)).toEqual(["root", "e4", "k2", "ts", "sol"]);
    expect(path("root").map((x) => x.id)).toEqual(["root"]);
  });

  it("an unknown id gives []", () => {
    expect(groupPath(tree, "nope")).toEqual([]);
  });

  it("an orphan (dangling parent) is a root", () => {
    const orphan = [g("o", "Orphan", "gone"), g("c", "Child", "o")];
    expect(groupPath(orphan, "c").map((x) => x.id)).toEqual(["o", "c"]);
  });

  it("a cycle terminates", () => {
    const cyc = [g("a", "A", "b"), g("b", "B", "a")];
    expect(groupPath(cyc, "a")).toHaveLength(2);
  });

  it("formats the FULL path, never the leaf alone", () => {
    expect(formatGroupPath(path("sol"))).toBe(
      "Сультони › Етап 4 › Крок 2 · K⁺(DMF)ₙ › 03 TS C–C › a SOLVATOR xTB",
    );
    expect(formatGroupPath([])).toBe("");
  });

  it("two identical leaf names format differently (the misfiling cause)", () => {
    expect(formatGroupPath(path("sp1"))).not.toBe(formatGroupPath(path("sp2")));
    expect(formatGroupPath(path("sp2"))).toContain("Крок 3");
    expect(formatGroupPath(path("sp3"))).toContain("Етап 2");
  });
});

describe("projectRootOf / childCount", () => {
  it("the project is the root of the parent chain", () => {
    expect(projectRootOf(tree, "sol")).toBe("root");
    expect(projectRootOf(tree, "root")).toBe("root");
    expect(projectRootOf(tree, "isrib-a")).toBe("isrib");
    expect(projectRootOf(tree, "nope")).toBeNull();
  });

  it("counts direct sub-groups only", () => {
    expect(childCount(tree, "ts")).toBe(2);
    expect(childCount(tree, "e4")).toBe(2); // k2, k3 — not their descendants
    expect(childCount(tree, "sol")).toBe(0);
    expect(childCount(tree, "nope")).toBe(0);
  });
});

describe("matchesPathQuery — ordered tokens (ADR-030 §2.2)", () => {
  const segs = ["Етап 4", STEP2, "03 TS C–C", "a SOLVATOR xTB"];

  it("an empty / whitespace query matches everything", () => {
    expect(matchesPathQuery(segs, "")).toBe(true);
    expect(matchesPathQuery(segs, "   ")).toBe(true);
    expect(matchesPathQuery([], "")).toBe(true);
  });

  it("tokens in path order match", () => {
    expect(matchesPathQuery(segs, "2 03 sol")).toBe(true);
  });

  it("the same tokens out of path order do NOT match (the order bite)", () => {
    expect(matchesPathQuery(segs, "sol 03")).toBe(false);
    expect(matchesPathQuery(segs, "03 2")).toBe(false);
  });

  it("is case-insensitive, including Cyrillic; a query with the same super/subscripts matches", () => {
    expect(matchesPathQuery(segs, "ЕТАП крок")).toBe(true);
    expect(matchesPathQuery(segs, "k⁺(dmf)ₙ")).toBe(true);
  });

  // NFKC (Anton, 2026-12-07): the query and the segments are compared in NFKC + lower case, so
  // what a keyboard types finds what a name was written with. Display is unchanged.
  it("NFKC: 'k+' finds K⁺ (a superscript plus is typed as '+')", () => {
    expect(matchesPathQuery(segs, "k+")).toBe(true);
  });

  it("NFKC: 'dmf)n' finds (DMF)ₙ (a subscript n is typed as 'n')", () => {
    expect(matchesPathQuery(segs, "dmf)n")).toBe(true);
  });

  it("NFKC: a decomposed (NFD) 'й' and a precomposed (NFC) 'й' match each other", () => {
    const nfc = "Крок й".normalize("NFC");
    const nfd = "й".normalize("NFD");
    expect(nfd).not.toBe("й".normalize("NFC")); // the two really are different code points
    expect(matchesPathQuery([nfc], nfd)).toBe(true);
    expect(matchesPathQuery(["Крок й".normalize("NFD")], "й".normalize("NFC"))).toBe(true);
  });

  it("two tokens may share a segment, in any order and overlapping", () => {
    expect(matchesPathQuery(["03 TS C–C"], "c–c 03")).toBe(true);
    expect(matchesPathQuery(["abcd"], "abc bcd")).toBe(true);
  });

  it("a token found nowhere fails", () => {
    expect(matchesPathQuery(segs, "2 zzz")).toBe(false);
  });
});

describe("searchGroupsByPath", () => {
  it("finds the group by an ordered path query and returns its full path", () => {
    const r = searchGroupsByPath(tree, "2 03 sol", { projectRootId: null });
    expect(r.map((x) => x.group.id)).toEqual(["sol"]);
    expect(r[0].path.map((p) => p.id)).toEqual(["root", "e4", "k2", "ts", "sol"]);
    expect(searchGroupsByPath(tree, "sol 03", { projectRootId: null })).toEqual([]);
  });

  it("a duplicate leaf name yields one result per group, each with a distinct path", () => {
    const r = searchGroupsByPath(tree, "переранж", { projectRootId: null });
    expect(r.map((x) => x.group.id).sort()).toEqual(["sp1", "sp2", "sp3"]);
    expect(new Set(r.map((x) => formatGroupPath(x.path))).size).toBe(3);
  });

  it("scopes to a project root when one is given, and covers all when null", () => {
    const inIsrib = searchGroupsByPath(tree, "xtb", { projectRootId: "isrib" });
    expect(inIsrib.map((x) => x.group.id)).toEqual(["isrib-a"]);
    const all = searchGroupsByPath(tree, "xtb", { projectRootId: null });
    expect(all.map((x) => x.group.id).sort()).toEqual(["isrib-a", "sol"]);
  });

  it("lists childless groups before groups with children, with their counts", () => {
    // "03" matches the folder `ts` (2 children) and, via the path, both of its children.
    const r = searchGroupsByPath(tree, "03", { projectRootId: null });
    expect(r.map((x) => x.group.id)).toEqual(["sol", "sp1", "ts"]);
    expect(r.map((x) => x.childCount)).toEqual([0, 0, 2]);
  });

  it('order "tree": a parent comes immediately before its descendants, not after the leaves', () => {
    const ids = (order?: "leaves-first" | "tree") =>
      searchGroupsByPath(tree, "", { projectRootId: null, order }).map((x) => x.group.id);
    // Path order, segment by segment: ISRIB < Сультони; under it Етап 2 < Етап 4; under Етап 4 Крок 2 < Крок 3.
    expect(ids("tree")).toEqual([
      "isrib", "isrib-a", "root", "e2", "sp3", "e4", "k2", "ts", "sol", "sp1", "k3", "sp2",
    ]);
    const t = ids("tree");
    // `root` (a parent) precedes every group beneath it, including leaves that sort later by path.
    for (const d of ["e2", "sp3", "e4", "sol", "sp1", "sp2"]) {
      expect(t.indexOf("root")).toBeLessThan(t.indexOf(d));
    }
    // The default (and an explicit "leaves-first") is unchanged: the childless groups first, `root` among the last.
    expect(ids()).toEqual(ids("leaves-first"));
    expect(ids().indexOf("root")).toBeGreaterThan(ids().indexOf("sp2"));
    // "tree" is a permutation of the same matches — only the order differs.
    expect([...t].sort()).toEqual([...ids()].sort());
  });

  it('order "tree" over a query: the parent matching the first segment leads its own descendants', () => {
    const r = searchGroupsByPath(tree, "сульт", { projectRootId: null, order: "tree" });
    expect(r[0].group.id).toBe("root");
    expect(r.map((x) => x.group.id)).toEqual([
      "root", "e2", "sp3", "e4", "k2", "ts", "sol", "sp1", "k3", "sp2",
    ]);
  });

  it("is deterministic regardless of input order", () => {
    const a = searchGroupsByPath(tree, "", { projectRootId: null }).map((x) => x.group.id);
    const b = searchGroupsByPath([...tree].reverse(), "", { projectRootId: null }).map(
      (x) => x.group.id,
    );
    expect(b).toEqual(a);
  });
});

describe("recents", () => {
  it("exposes the settings key and cap", () => {
    expect(RECENT_DESTINATIONS_KEY).toBe("recent_group_destinations");
    expect(RECENT_CAP).toBe(50);
  });

  it("parseRecent never throws and keeps only strings", () => {
    expect(parseRecent(undefined)).toEqual([]);
    expect(parseRecent(null)).toEqual([]);
    expect(parseRecent("")).toEqual([]);
    expect(parseRecent("{not json")).toEqual([]);
    expect(parseRecent('{"a":1}')).toEqual([]);
    expect(parseRecent('["a",1,null,"b"]')).toEqual(["a", "b"]);
  });

  it("serialize → parse round-trips", () => {
    expect(parseRecent(serializeRecent(["a", "b"]))).toEqual(["a", "b"]);
  });

  it("recordRecent prepends and de-duplicates", () => {
    expect(recordRecent(["a", "b", "c"], "b")).toEqual(["b", "a", "c"]);
    expect(recordRecent([], "x")).toEqual(["x"]);
  });

  it("recordRecent caps at 50, dropping the oldest", () => {
    const full = Array.from({ length: RECENT_CAP }, (_, i) => `id${i}`);
    const next = recordRecent(full, "fresh");
    expect(next).toHaveLength(RECENT_CAP);
    expect(next[0]).toBe("fresh");
    expect(next).not.toContain(`id${RECENT_CAP - 1}`);
  });

  it("liveRecent drops ids not in the groups", () => {
    expect(liveRecent(["sol", "gone", "ts"], tree)).toEqual(["sol", "ts"]);
  });

  it("recentInProject filters by root; null keeps every live recent", () => {
    const list = ["isrib-a", "sol", "gone", "sp3"];
    expect(recentInProject(list, tree, "root")).toEqual(["sol", "sp3"]);
    expect(recentInProject(list, tree, "isrib")).toEqual(["isrib-a"]);
    expect(recentInProject(list, tree, null)).toEqual(["isrib-a", "sol", "sp3"]);
  });
});

describe("resolveDefaultDestination — tiers fall through when a group is gone", () => {
  const base = { recent: [] as string[], groups: tree, activeProjectRootId: null };

  it("blank: first live recent; a deleted newest recent is skipped", () => {
    expect(resolveDefaultDestination({ ...base, context: "blank", recent: ["gone", "sol"] })).toBe(
      "sol",
    );
  });

  it("blank with nothing at all → null (no group)", () => {
    expect(resolveDefaultDestination({ ...base, context: "blank" })).toBeNull();
    expect(resolveDefaultDestination({ ...base, context: "blank", recent: ["gone"] })).toBeNull();
  });

  it("molecule and conformer take the blank tiers", () => {
    for (const context of ["molecule", "conformer"] as const) {
      expect(resolveDefaultDestination({ ...base, context, recent: ["ts"] })).toBe("ts");
    }
  });

  it("iteration: the iterated job's group wins over recents", () => {
    expect(
      resolveDefaultDestination({
        ...base,
        context: "iteration",
        iterationGroupId: "k3",
        recent: ["sol"],
      }),
    ).toBe("k3");
  });

  it("iteration: a DELETED iterated group falls through to recent (the stale-tier bite)", () => {
    expect(
      resolveDefaultDestination({
        ...base,
        context: "iteration",
        iterationGroupId: "deleted",
        recent: ["sol"],
      }),
    ).toBe("sol");
  });

  it("iteration with a null iterated group falls through too", () => {
    expect(
      resolveDefaultDestination({ ...base, context: "iteration", iterationGroupId: null, recent: ["ts"] }),
    ).toBe("ts");
  });

  it("neb: the reactant's group is displayed; a deleted one → null, NOT the blank tiers (what Rust stamps)", () => {
    expect(
      resolveDefaultDestination({ ...base, context: "neb", nebReactantGroupId: "k3", recent: ["sol"] }),
    ).toBe("k3");
    expect(
      resolveDefaultDestination({ ...base, context: "neb", nebReactantGroupId: "deleted", recent: ["sol"] }),
    ).toBeNull();
  });

  it("neb: an ungrouped reactant → No group (null), not last-used", () => {
    expect(
      resolveDefaultDestination({ ...base, context: "neb", nebReactantGroupId: null, recent: ["sol"] }),
    ).toBeNull();
  });

  it("an iteration group is not used by other contexts", () => {
    expect(
      resolveDefaultDestination({ ...base, context: "blank", iterationGroupId: "k3", recent: ["sol"] }),
    ).toBe("sol");
  });

  it("with an active project: its recent first, then its root, then a global recent", () => {
    const withProject = { ...base, context: "blank" as const, activeProjectRootId: "root" };
    // the newest recent is in another project → the in-project one wins
    expect(resolveDefaultDestination({ ...withProject, recent: ["isrib-a", "sol"] })).toBe("sol");
    // none in the project → the project root, not the foreign recent
    expect(resolveDefaultDestination({ ...withProject, recent: ["isrib-a"] })).toBe("root");
    // the project root itself is gone → the global recent
    expect(
      resolveDefaultDestination({ ...withProject, activeProjectRootId: "gone-root", recent: ["isrib-a"] }),
    ).toBe("isrib-a");
    // the project root is gone and nothing else → null
    expect(
      resolveDefaultDestination({ ...withProject, activeProjectRootId: "gone-root", recent: [] }),
    ).toBeNull();
  });
});

// Moved verbatim from GroupSelect.test.tsx when `<GroupSelect>` was replaced by `<GroupPicker>`
// (ADR-030 U1 Part B) — the function moved here with them.
describe("resolveGroupAssignment — the New Job assign decision", () => {
  it("untouched + no default group (null) → NO-OP (don't clobber a create-path default)", () => {
    // e.g. a NEB-TS's reactant-inherited group (Unit 1) must survive an untouched picker.
    expect(resolveGroupAssignment(false, null)).toEqual({ assign: false });
  });

  it("untouched + a default group (the picker's displayed default) → assign it", () => {
    expect(resolveGroupAssignment(false, "g1")).toEqual({ assign: true, groupId: "g1" });
  });

  it("explicit pick of a group → assign that group (picker wins)", () => {
    expect(resolveGroupAssignment(true, "g2")).toEqual({ assign: true, groupId: "g2" });
  });

  it("explicit pick of (ungrouped) → assign null, overriding any default (the override bite)", () => {
    // A touched null must FORCE ungrouped — not fall through to the untouched no-op.
    expect(resolveGroupAssignment(true, null)).toEqual({ assign: true, groupId: null });
  });
});

describe("resolveGroupAssignment — NEB case", () => {
  it("untouched NEB is a no-op whatever the picker displays (the Rust stamp stands)", () => {
    expect(resolveGroupAssignment(false, "k3", { neb: true })).toEqual({ assign: false });
    expect(resolveGroupAssignment(false, null, { neb: true })).toEqual({ assign: false });
  });

  it("a touched NEB pick still wins, including (ungrouped)", () => {
    expect(resolveGroupAssignment(true, "k3", { neb: true })).toEqual({ assign: true, groupId: "k3" });
    expect(resolveGroupAssignment(true, null, { neb: true })).toEqual({ assign: true, groupId: null });
  });

  it("without the option nothing changes (untouched + a group still assigns)", () => {
    expect(resolveGroupAssignment(false, "k3")).toEqual({ assign: true, groupId: "k3" });
    expect(resolveGroupAssignment(false, "k3", {})).toEqual({ assign: true, groupId: "k3" });
    expect(resolveGroupAssignment(false, "k3", { neb: false })).toEqual({
      assign: true,
      groupId: "k3",
    });
  });
});

describe("suggestDestinations", () => {
  const base = { groups: tree, activeProjectRootId: null };

  it("orders source, recents, sidebar", () => {
    expect(
      suggestDestinations({ ...base, sourceGroupId: "ts", recent: ["sol", "sp1"], sidebarGroupId: "k2" }),
    ).toEqual([
      { groupId: "ts", reason: "source" },
      { groupId: "sol", reason: "recent" },
      { groupId: "sp1", reason: "recent" },
      { groupId: "k2", reason: "sidebar" },
    ]);
  });

  it("de-duplicates keeping the first reason", () => {
    expect(
      suggestDestinations({ ...base, sourceGroupId: "ts", recent: ["ts", "sol"], sidebarGroupId: "sol" }),
    ).toEqual([
      { groupId: "ts", reason: "source" },
      { groupId: "sol", reason: "recent" },
    ]);
  });

  it("drops missing ids and takes at most 5 recents", () => {
    const recent = ["gone", "sol", "sp1", "sp2", "sp3", "ts", "k2", "k3"];
    const out = suggestDestinations({ ...base, sourceGroupId: "gone", recent, sidebarGroupId: null });
    expect(out.map((s) => s.groupId)).toEqual(["sol", "sp1", "sp2", "sp3", "ts"]);
  });

  it("the source never eats a recent slot (de-dup before the 5-cap)", () => {
    // 7 live recents, the newest being the source itself: 5 OTHER recents still show.
    const recent = ["ts", "sol", "sp1", "sp2", "sp3", "k2", "k3"];
    const out = suggestDestinations({ ...base, sourceGroupId: "ts", recent, sidebarGroupId: null });
    expect(out).toEqual([
      { groupId: "ts", reason: "source" },
      { groupId: "sol", reason: "recent" },
      { groupId: "sp1", reason: "recent" },
      { groupId: "sp2", reason: "recent" },
      { groupId: "sp3", reason: "recent" },
      { groupId: "k2", reason: "recent" },
    ]);
  });

  it("a molecule seed's group is suggestion #1 with its own reason (ADR-030 Clarifications at U3, item 6)", () => {
    const out = suggestDestinations({
      ...base,
      sourceGroupId: "ts",
      sourceKind: "molecule",
      recent: ["ts", "sol"],
      sidebarGroupId: "k2",
    });
    expect(out).toEqual([
      { groupId: "ts", reason: "molecule" },
      { groupId: "sol", reason: "recent" },
      { groupId: "k2", reason: "sidebar" },
    ]);
    // `sourceKind: "job"` and an absent kind are the source job's group, as before.
    expect(suggestDestinations({ ...base, sourceGroupId: "ts", sourceKind: "job", recent: [] })[0]).toEqual({
      groupId: "ts",
      reason: "source",
    });
  });

  it("filters recents by the active project, but keeps source and sidebar", () => {
    const out = suggestDestinations({
      groups: tree,
      activeProjectRootId: "root",
      sourceGroupId: null,
      recent: ["isrib-a", "sol"],
      sidebarGroupId: "isrib",
    });
    expect(out).toEqual([
      { groupId: "sol", reason: "recent" },
      { groupId: "isrib", reason: "sidebar" },
    ]);
  });
});

describe("shouldRecordRecent (ADR-030 §2 Last-used)", () => {
  it("never records no group", () => {
    expect(shouldRecordRecent({ site: "new-job", context: "blank", touched: true, groupId: null })).toBe(false);
    expect(shouldRecordRecent({ site: "derived", touched: true, groupId: null })).toBe(false);
  });

  it("a derived spawn records only when touched", () => {
    expect(shouldRecordRecent({ site: "derived", touched: true, groupId: "ts" })).toBe(true);
    expect(shouldRecordRecent({ site: "derived", touched: false, groupId: "ts" })).toBe(false);
  });

  it("New Job blank / molecule / conformer records touched or default", () => {
    for (const context of ["blank", "molecule", "conformer"] as const) {
      expect(shouldRecordRecent({ site: "new-job", context, touched: false, groupId: "ts" })).toBe(true);
      expect(shouldRecordRecent({ site: "new-job", context, touched: true, groupId: "ts" })).toBe(true);
    }
    expect(shouldRecordRecent({ site: "new-job", touched: false, groupId: "ts" })).toBe(true);
  });

  it("an untouched iteration or NEB is not a choice to remember; a touched one is", () => {
    for (const context of ["iteration", "neb"] as const) {
      expect(shouldRecordRecent({ site: "new-job", context, touched: false, groupId: "ts" })).toBe(false);
      expect(shouldRecordRecent({ site: "new-job", context, touched: true, groupId: "ts" })).toBe(true);
    }
  });
});
