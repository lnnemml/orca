import { describe, it, expect } from "vitest";
import type { Group, Job, Molecule } from "../types";
import {
  ACTIVE_PROJECT_KEY,
  deleteGroupConfirmation,
  directCountsOf,
  filterInProject,
  filterJobsInProject,
  isProjectRoot,
  newGroupParent,
  projectNotice,
  projectRoots,
  resolveActiveProject,
  selectionInProject,
} from "./projects";

function g(id: string, name: string, parent_id: string | null, created_at = "2026-01-01"): Group {
  return { id, name, parent_id, created_at };
}

/** Minimal Job carrying only what the filter reads (same cast style as the draft tests). */
function j(id: string, group_id: string | null): Job {
  return { id, title: `job ${id}`, group_id } as Job;
}

// Two projects (A, B), a sub-group tree under each, and an orphan (dangling parent).
const A = g("A", "Alpha", null);
const A1 = g("A1", "Step 1", "A");
const A11 = g("A11", "Leaf", "A1");
const B = g("B", "Beta", null);
const B1 = g("B1", "Step 1", "B"); // same name as A1 on purpose
const ORPHAN = g("O", "Orphan", "gone-parent");
const groups: Group[] = [A, A1, A11, B, B1, ORPHAN];

describe("ACTIVE_PROJECT_KEY", () => {
  it("is the settings key the ADR names", () => {
    expect(ACTIVE_PROJECT_KEY).toBe("active_project");
  });
});

describe("isProjectRoot / projectRoots — the one definition of root", () => {
  it("a parentless group is a root; a child is not; an unknown id is not", () => {
    expect(isProjectRoot(groups, "A")).toBe(true);
    expect(isProjectRoot(groups, "A1")).toBe(false);
    expect(isProjectRoot(groups, "A11")).toBe(false);
    expect(isProjectRoot(groups, "nope")).toBe(false);
  });

  it("an orphan (dangling parent_id) IS a root — same as projectRootOf / buildGroupTree", () => {
    // A hand-rolled `parent_id === null` would say false here.
    expect(isProjectRoot(groups, "O")).toBe(true);
  });

  it("a cycle terminates and its members are not roots", () => {
    const cyc = [g("x", "x", "y"), g("y", "y", "x")];
    expect(isProjectRoot(cyc, "x")).toBe(false);
    expect(isProjectRoot(cyc, "y")).toBe(false);
  });

  it("projectRoots lists every root (orphan included) ordered by compareGroups", () => {
    expect(projectRoots(groups).map((r) => r.id)).toEqual(["A", "B", "O"]);
    const shuffled = [ORPHAN, B1, B, A11, A1, A];
    expect(projectRoots(shuffled).map((r) => r.id)).toEqual(["A", "B", "O"]);
  });
});

describe("resolveActiveProject — the stale-id fallback", () => {
  const loaded = { ok: true as const, items: groups };

  it("absent or empty → all projects, not stale (first launch changes nothing)", () => {
    expect(resolveActiveProject(undefined, loaded)).toEqual({ status: "all" });
    expect(resolveActiveProject("", loaded)).toEqual({ status: "all" });
    // ...even when the list is unloaded: there is nothing stored to judge.
    expect(resolveActiveProject(undefined, { ok: false })).toEqual({ status: "all" });
    expect(resolveActiveProject("", { ok: false })).toEqual({ status: "all" });
  });

  it("a stored id that is a root → that project", () => {
    expect(resolveActiveProject("A", loaded)).toEqual({ status: "project", rootId: "A" });
    expect(resolveActiveProject("O", loaded)).toEqual({ status: "project", rootId: "O" });
  });

  it("a deleted project → all projects + stale 'deleted' (never another root)", () => {
    const r = resolveActiveProject("gone", loaded);
    expect(r).toEqual({ status: "stale", stale: { kind: "deleted" } });
  });

  it("a project moved under a group → all projects + stale 'not-a-root' with its name and where it went", () => {
    const moved = [...groups.filter((x) => x.id !== "B"), g("B", "Beta", "A1")];
    const r = resolveActiveProject("B", { ok: true, items: moved });
    expect(r).toEqual({
      status: "stale",
      stale: { kind: "not-a-root", name: "Beta", inside: "Alpha › Step 1" },
    });
  });

  it("an UNLOADED or FAILED list is never judged stale: unverified, the stored id kept", () => {
    const r = resolveActiveProject("A", { ok: false });
    expect(r).toEqual({ status: "unverified", storedId: "A" });
    // A failed ListResult is assignable (it carries an extra `error`).
    const failed = { ok: false as const, error: "db locked" };
    expect(resolveActiveProject("gone", failed)).toEqual({ status: "unverified", storedId: "gone" });
  });

  it("a LOADED but empty list is a verdict (everything is gone), unlike an unloaded one", () => {
    expect(resolveActiveProject("A", { ok: true, items: [] })).toEqual({
      status: "stale",
      stale: { kind: "deleted" },
    });
  });
});

describe("projectNotice", () => {
  it("deleted", () => {
    expect(projectNotice({ kind: "deleted" })).toBe(
      "The active project no longer exists — showing all projects.",
    );
  });
  it("not-a-root names the group and where it went", () => {
    expect(projectNotice({ kind: "not-a-root", name: "Beta", inside: "Alpha › Step 1" })).toBe(
      "«Beta» is no longer a project (it is now inside ‹Alpha › Step 1›) — showing all projects.",
    );
  });
});

describe("selectionInProject", () => {
  it("project active: all → the root (the project's deep filter)", () => {
    expect(selectionInProject({ kind: "all" }, "A", groups)).toEqual({ kind: "group", id: "A" });
  });

  it("project active: a group inside the subtree is kept", () => {
    expect(selectionInProject({ kind: "group", id: "A11" }, "A", groups)).toEqual({
      kind: "group",
      id: "A11",
    });
    expect(selectionInProject({ kind: "group", id: "A" }, "A", groups)).toEqual({
      kind: "group",
      id: "A",
    });
  });

  it("project active: a group of ANOTHER project (or an unknown id) → the root", () => {
    expect(selectionInProject({ kind: "group", id: "B1" }, "A", groups)).toEqual({
      kind: "group",
      id: "A",
    });
    expect(selectionInProject({ kind: "group", id: "vanished" }, "A", groups)).toEqual({
      kind: "group",
      id: "A",
    });
  });

  it("project active: ungrouped ('No project') stays", () => {
    expect(selectionInProject({ kind: "ungrouped" }, "A", groups)).toEqual({ kind: "ungrouped" });
  });

  it("all projects: a group missing from the list → all; anything else unchanged", () => {
    expect(selectionInProject({ kind: "group", id: "vanished" }, null, groups)).toEqual({ kind: "all" });
    expect(selectionInProject({ kind: "group", id: "B1" }, null, groups)).toEqual({
      kind: "group",
      id: "B1",
    });
    expect(selectionInProject({ kind: "all" }, null, groups)).toEqual({ kind: "all" });
    expect(selectionInProject({ kind: "ungrouped" }, null, groups)).toEqual({ kind: "ungrouped" });
  });

  it("a root id the list does not contain scopes nothing (never a project invented from an id)", () => {
    expect(selectionInProject({ kind: "all" }, "gone", groups)).toEqual({ kind: "all" });
    expect(selectionInProject({ kind: "all" }, "A", [])).toEqual({ kind: "all" });
  });

  it("a rootId that is in the list but NOT a root (a child folder) scopes nothing", () => {
    // A1 is a folder inside A: it is not a project, so it never scopes — {all} stays {all}.
    expect(selectionInProject({ kind: "all" }, "A1", groups)).toEqual({ kind: "all" });
    // A selection elsewhere is not pushed into the folder either.
    expect(selectionInProject({ kind: "group", id: "B1" }, "A1", groups)).toEqual({
      kind: "group",
      id: "B1",
    });
  });

  it("a root selection is never pushed down to a child folder passed as rootId", () => {
    expect(selectionInProject({ kind: "group", id: "A" }, "A1", groups)).toEqual({
      kind: "group",
      id: "A",
    });
  });
});

describe("filterJobsInProject — composed from selectionInProject + filterJobsByGroup", () => {
  const jobs = [
    j("ja", "A"), // directly in project A's root
    j("ja1", "A1"),
    j("ja11", "A11"),
    j("jb", "B"),
    j("jb1", "B1"),
    j("jnull1", null),
    j("jnull2", null),
  ];
  const ids = (xs: Job[]) => xs.map((x) => x.id);

  it("project A, root selected → A's whole subtree only: no B jobs, no NULL jobs", () => {
    const sel = selectionInProject({ kind: "all" }, "A", groups);
    expect(ids(filterJobsInProject(jobs, sel, "A", groups))).toEqual(["ja", "ja1", "ja11"]);
    // The same through the helper with a raw {all}: the project scope is applied, not bypassed.
    expect(ids(filterJobsInProject(jobs, { kind: "all" }, "A", groups))).toEqual(["ja", "ja1", "ja11"]);
  });

  it("project A, a sub-group → its deep subtree only", () => {
    expect(ids(filterJobsInProject(jobs, { kind: "group", id: "A1" }, "A", groups))).toEqual([
      "ja1",
      "ja11",
    ]);
  });

  it("project A, a stale selection in B → falls to A's root, never B's jobs", () => {
    expect(ids(filterJobsInProject(jobs, { kind: "group", id: "B1" }, "A", groups))).toEqual([
      "ja",
      "ja1",
      "ja11",
    ]);
  });

  it("'No project' (ungrouped) → the NULL jobs, whichever project is active", () => {
    for (const root of ["A", "B", null]) {
      expect(ids(filterJobsInProject(jobs, { kind: "ungrouped" }, root, groups))).toEqual([
        "jnull1",
        "jnull2",
      ]);
    }
  });

  it("all projects, all → every job (today's behaviour)", () => {
    expect(filterJobsInProject(jobs, { kind: "all" }, null, groups)).toEqual(jobs);
  });

  it("a non-root rootId (a child folder) is unscoped: the same jobs as the all-projects view", () => {
    for (const sel of [{ kind: "all" as const }, { kind: "group" as const, id: "B1" }, { kind: "group" as const, id: "A" }]) {
      expect(filterJobsInProject(jobs, sel, "A1", groups)).toEqual(filterJobsInProject(jobs, sel, null, groups));
    }
    expect(filterJobsInProject(jobs, { kind: "all" }, "A1", groups)).toEqual(jobs);
  });
});

describe("newGroupParent", () => {
  it("a selected group is the parent", () => {
    expect(newGroupParent({ kind: "group", id: "A1" }, "A")).toBe("A1");
    expect(newGroupParent({ kind: "group", id: "A1" }, null)).toBe("A1");
  });
  it("no selected group → the active project root", () => {
    expect(newGroupParent({ kind: "ungrouped" }, "A")).toBe("A");
    expect(newGroupParent({ kind: "all" }, "A")).toBe("A");
  });
  it("neither → null: a new root, i.e. a new project", () => {
    expect(newGroupParent({ kind: "all" }, null)).toBeNull();
    expect(newGroupParent({ kind: "ungrouped" }, null)).toBeNull();
  });
});

describe("filterInProject over molecules (ADR-030 §5) — the same filter, any filed item", () => {
  /** Minimal Molecule carrying only what the filter reads. */
  const m = (id: string, group_id: string | null): Molecule => ({ id, name: id, group_id }) as Molecule;
  const molecules = [m("ma", "A"), m("ma11", "A11"), m("mb1", "B1"), m("mnull", null)];
  const ids = (xs: Molecule[]) => xs.map((x) => x.id);

  // NEGATIVE CONTROL (`ctl:filter_leak`): make `filterByGroup`'s "group" case return every item
  // with a non-null group_id → mb1 (project B) shows under project A → red.
  it("project A → A's molecules only; never another project's, never the NULL ones", () => {
    expect(ids(filterInProject(molecules, { kind: "all" }, "A", groups))).toEqual(["ma", "ma11"]);
    expect(ids(filterInProject(molecules, { kind: "group", id: "B1" }, "A", groups))).toEqual(["ma", "ma11"]);
  });

  it("'No project' → the NULL molecules; all projects → every molecule", () => {
    expect(ids(filterInProject(molecules, { kind: "ungrouped" }, "B", groups))).toEqual(["mnull"]);
    expect(filterInProject(molecules, { kind: "all" }, null, groups)).toEqual(molecules);
  });

  it("the job name is the same function", () => {
    expect(filterJobsInProject).toBe(filterInProject);
  });
});

describe("directCountsOf — a count is the backend's, never an invented 0", () => {
  const counts = [
    { group_id: "A", jobs: 3, molecules: 2 },
    { group_id: "B", jobs: 0, molecules: 0 },
  ];

  it("a listed group: its two counts, zeros included", () => {
    expect(directCountsOf(counts, "A")).toEqual({ jobs: 3, molecules: 2 });
    expect(directCountsOf(counts, "B")).toEqual({ jobs: 0, molecules: 0 });
  });

  it("a failed or unanswered read (null) → both unknown", () => {
    expect(directCountsOf(null, "A")).toEqual({ jobs: null, molecules: null });
  });

  it("a group the answer does not list (created after the read) → both unknown, not 0", () => {
    expect(directCountsOf(counts, "new")).toEqual({ jobs: null, molecules: null });
  });
});

describe("deleteGroupConfirmation", () => {
  it("a non-root: its sub-groups, jobs and molecules move up to the parent", () => {
    expect(deleteGroupConfirmation(groups, A1, { jobs: 4, molecules: 2 })).toEqual({
      title: "Delete group",
      message:
        'Delete "Step 1"? Its sub-groups, jobs and molecules move up to the parent — nothing is deleted.',
    });
  });

  it("a project: names it, lists its child groups by name (compareGroups order), counts direct jobs and molecules", () => {
    const tree = [
      g("P", "Сультони", null),
      g("c2", "Етап 2", "P"),
      g("c1", "Етап 1", "P"),
      g("deep", "Under Етап 1", "c1"), // not a direct child: not listed
    ];
    const { title, message } = deleteGroupConfirmation(tree, tree[0], { jobs: 3, molecules: 2 });
    expect(title).toBe("Delete project");
    // NEGATIVE CONTROL (`ctl:confirm_molecules`): drop the molecule kind from `directSentences`
    // → "The 3 jobs filed directly …" without "and 2 molecules" → red.
    expect(message).toBe(
      'Delete the project "Сультони"? Its 2 child groups become projects: “Етап 1”, “Етап 2”. ' +
        'The 3 jobs and 2 molecules filed directly in it go to "No project". Nothing is deleted.',
    );
    expect(message).not.toContain("Under Етап 1");
  });

  it("singular forms: one child, one job, no molecules", () => {
    const tree = [g("P", "P", null), g("c", "Only", "P")];
    expect(deleteGroupConfirmation(tree, tree[0], { jobs: 1, molecules: 0 }).message).toBe(
      'Delete the project "P"? Its 1 child group becomes a project: “Only”. ' +
        'The 1 job filed directly in it goes to "No project". No molecules are filed directly in it. ' +
        "Nothing is deleted.",
    );
  });

  it("one molecule and no jobs", () => {
    const tree = [g("P", "P", null)];
    expect(deleteGroupConfirmation(tree, tree[0], { jobs: 0, molecules: 1 }).message).toBe(
      'Delete the project "P"? It has no child groups. ' +
        'The 1 molecule filed directly in it goes to "No project". No jobs are filed directly in it. ' +
        "Nothing is deleted.",
    );
  });

  it("one job and one molecule: two items, so 'go'", () => {
    const tree = [g("P", "P", null)];
    expect(deleteGroupConfirmation(tree, tree[0], { jobs: 1, molecules: 1 }).message).toContain(
      'The 1 job and 1 molecule filed directly in it go to "No project".',
    );
  });

  it("nothing filed directly reads sensibly", () => {
    const tree = [g("P", "Empty", null)];
    expect(deleteGroupConfirmation(tree, tree[0], { jobs: 0, molecules: 0 }).message).toBe(
      'Delete the project "Empty"? It has no child groups. No jobs or molecules are filed directly in it. ' +
        "Nothing is deleted.",
    );
  });

  it("an unknown count says 'any', never a number it does not have", () => {
    const tree = [g("P", "P", null)];
    expect(deleteGroupConfirmation(tree, tree[0], { jobs: 2, molecules: null }).message).toBe(
      'Delete the project "P"? It has no child groups. The 2 jobs filed directly in it go to "No project". ' +
        'Any molecules filed directly in it go to "No project". Nothing is deleted.',
    );
    const both = deleteGroupConfirmation(tree, tree[0], { jobs: null, molecules: null }).message;
    expect(both).toContain('Any jobs and molecules filed directly in it go to "No project".');
    expect(both).not.toMatch(/\d/);
  });

  it("the child list is capped at 10 with '…and K more'", () => {
    const kids = Array.from({ length: 13 }, (_, i) =>
      g(`k${i}`, `K${String(i).padStart(2, "0")}`, "P"),
    );
    const tree = [g("P", "P", null), ...kids];
    const { message } = deleteGroupConfirmation(tree, tree[0], { jobs: 0, molecules: 0 });
    expect(message).toContain("Its 13 child groups become projects:");
    expect(message).toContain("“K09”, …and 3 more.");
    expect(message).not.toContain("K10");
  });

  it("an orphan is a root: it is deleted as a project", () => {
    expect(deleteGroupConfirmation(groups, ORPHAN, { jobs: 0, molecules: 0 }).title).toBe("Delete project");
  });
});
