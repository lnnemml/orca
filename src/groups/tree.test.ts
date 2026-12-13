import { describe, it, expect } from "vitest";
import type { Group, Job } from "../types";
import {
  buildGroupTree,
  collapsibleGroupIds,
  descendantGroupIds,
  filterGroupTree,
  filterJobsByGroup,
  moveTargetsFor,
} from "./tree";

/** Minimal Group with sane defaults; created_at kept distinct so ordering is testable. */
function g(id: string, name: string, parent_id: string | null, created_at = "2026-01-01"): Group {
  return { id, name, parent_id, created_at };
}

/** Minimal Job carrying only what the filter reads. */
function j(id: string, group_id: string | null): Job {
  return {
    id,
    title: `job ${id}`,
    input_content: "",
    status: "draft",
    job_dir: null,
    energy: null,
    wall_time: null,
    error_message: null,
    created_at: "2026-01-01",
    started_at: null,
    completed_at: null,
    scene_json: null,
    scene_log_json: null,
    pathway_id: null,
    group_id,
    backend_id: null,
    remote_host: null,
    remote_job_dir: null,
    remote_socket: null,
    cancel_requested_at: null,
    cancel_sent_at: null,
    submit_pending_since: null,
    origin: "user",
    mcp_reasons: null,
    grant_id: null,
    mcp_state: null,
    mcp_target: null,
    source_ref: null,
    source_job_id: null,
    source_note: null,
    run_started_at: null,
    run_ended_at: null,
    run_clock: null,
    retry_of_job_id: null,
    auto_retry: false,
  };
}

describe("buildGroupTree — flat adjacency list → nested tree", () => {
  it("nests children under parents", () => {
    const tree = buildGroupTree([g("r", "root", null), g("s", "sub", "r"), g("t", "leaf", "s")]);
    expect(tree.length).toBe(1);
    expect(tree[0].group.id).toBe("r");
    expect(tree[0].children.length).toBe(1);
    expect(tree[0].children[0].group.id).toBe("s");
    expect(tree[0].children[0].children[0].group.id).toBe("t");
  });

  it("sorts siblings by name (deterministic), regardless of input order", () => {
    const tree = buildGroupTree([g("b", "Bravo", null), g("a", "Alpha", null), g("c", "Charlie", null)]);
    expect(tree.map((n) => n.group.name)).toEqual(["Alpha", "Bravo", "Charlie"]);
  });

  it("treats an orphan (parent_id points at a missing group) as a ROOT — nothing vanishes", () => {
    const tree = buildGroupTree([g("x", "orphan", "ghost"), g("r", "root", null)]);
    const ids = tree.map((n) => n.group.id).sort();
    expect(ids).toEqual(["r", "x"]);
    // every input group is represented somewhere
    expect(tree.length).toBe(2);
  });
});

describe("descendantGroupIds — deep subtree set", () => {
  const groups = [g("r", "root", null), g("s", "sub", "r"), g("t", "leaf", "s"), g("o", "other", null)];

  it("includes the root itself and all transitive descendants", () => {
    expect([...descendantGroupIds(groups, "r")].sort()).toEqual(["r", "s", "t"]);
    expect([...descendantGroupIds(groups, "s")].sort()).toEqual(["s", "t"]);
    expect([...descendantGroupIds(groups, "t")].sort()).toEqual(["t"]);
  });

  it("excludes unrelated groups", () => {
    expect(descendantGroupIds(groups, "r").has("o")).toBe(false);
  });

  it("is cycle-safe (terminates on corrupt cyclic data)", () => {
    // a↔b cycle plus a self-loop — must not hang, and returns exactly the reachable set.
    const cyclic = [g("a", "a", "b"), g("b", "b", "a"), g("c", "c", "c")];
    expect([...descendantGroupIds(cyclic, "a")].sort()).toEqual(["a", "b"]);
    expect([...descendantGroupIds(cyclic, "c")].sort()).toEqual(["c"]);
  });
});

describe("filterJobsByGroup — the three modes", () => {
  const groups = [g("r", "root", null), g("s", "sub", "r"), g("o", "other", null)];
  const jobs = [j("j1", "r"), j("j2", "s"), j("j3", "o"), j("j4", null)];

  it("'all' returns every job", () => {
    expect(filterJobsByGroup(jobs, { kind: "all" }, groups).map((x) => x.id)).toEqual([
      "j1",
      "j2",
      "j3",
      "j4",
    ]);
  });

  it("'ungrouped' returns only group_id === null", () => {
    expect(filterJobsByGroup(jobs, { kind: "ungrouped" }, groups).map((x) => x.id)).toEqual(["j4"]);
  });

  it("'group' is DEEP — jobs in the group OR any descendant", () => {
    // selecting r shows j1 (in r) AND j2 (in the descendant s), but NOT j3/j4.
    expect(filterJobsByGroup(jobs, { kind: "group", id: "r" }, groups).map((x) => x.id)).toEqual([
      "j1",
      "j2",
    ]);
    // selecting the leaf s shows only j2.
    expect(filterJobsByGroup(jobs, { kind: "group", id: "s" }, groups).map((x) => x.id)).toEqual([
      "j2",
    ]);
  });
});

describe("moveTargetsFor — excludes self + descendants (no cycle offered)", () => {
  const groups = [g("r", "root", null), g("s", "sub", "r"), g("t", "leaf", "s"), g("o", "other", null)];

  it("moving 'r' offers only 'o' (not r, s, or t)", () => {
    expect(moveTargetsFor(groups, "r").map((x) => x.id)).toEqual(["o"]);
  });

  it("moving 's' offers r and o (not s or its descendant t)", () => {
    expect(moveTargetsFor(groups, "s").map((x) => x.id).sort()).toEqual(["o", "r"]);
  });

  it("moving a leaf offers every other group", () => {
    expect(moveTargetsFor(groups, "t").map((x) => x.id).sort()).toEqual(["o", "r", "s"]);
  });
});

describe("filterGroupTree — the sidebar name filter (W1-U, C1)", () => {
  // stage ▸ step ▸ kind ▸ {a, b}; a second stage with an unrelated chain.
  const groups = [
    g("s4", "04 Stage 4", null),
    g("s4k", "02 Step", "s4"),
    g("s4kd", "00 DMF", "s4k"),
    g("s4kda", "a", "s4kd"),
    g("s4kdb", "b", "s4kd"),
    g("s5", "05 Stage 5", null),
    g("s5k", "01 Other", "s5"),
  ];

  it("an empty or whitespace query is null — no filter, the user's collapse state stands", () => {
    expect(filterGroupTree(groups, "")).toBeNull();
    expect(filterGroupTree(groups, "   ")).toBeNull();
  });

  it("a match is shown together with ALL its ancestors, and the ancestors are force-expanded", () => {
    const f = filterGroupTree(groups, "dmf")!;
    expect([...f.visible].sort()).toEqual(["s4", "s4k", "s4kd"]);
    expect([...f.expand].sort()).toEqual(["s4", "s4k"]);
  });

  it("a deep match pulls in the whole chain above it, and nothing from other branches", () => {
    const f = filterGroupTree(groups, "a")!; // "Stage 4/5", "a", "Other"… every name containing "a"
    expect(f.visible.has("s4kda")).toBe(true);
    expect(f.visible.has("s4kd")).toBe(true); // ancestor of the match "a"
    expect(f.visible.has("s4kdb")).toBe(false); // sibling "b" does not match
    const g2 = filterGroupTree(groups, "other")!;
    expect([...g2.visible].sort()).toEqual(["s5", "s5k"]);
  });

  it("matches case-insensitively, as a substring", () => {
    expect([...filterGroupTree(groups, "STAGE")!.visible].sort()).toEqual(["s4", "s5"]);
  });

  it("a query nothing matches is empty sets, not null", () => {
    const f = filterGroupTree(groups, "zzz")!;
    expect(f.visible.size).toBe(0);
    expect(f.expand.size).toBe(0);
  });

  it("an orphan (dangling parent) ends the walk; a cycle cannot loop it", () => {
    const orphan = [g("o", "lost", "missing")];
    expect([...filterGroupTree(orphan, "lost")!.visible]).toEqual(["o"]);
    const cyc = [g("x", "cx", "y"), g("y", "cy", "x")];
    const f = filterGroupTree(cyc, "cx")!;
    expect([...f.visible].sort()).toEqual(["x", "y"]);
  });
});

describe("collapsibleGroupIds (the set collapse-all collapses)", () => {
  it("is exactly the groups with a child; leaves and orphans' missing parents are not in it", () => {
    const groups = [g("r", "r", null), g("c", "c", "r"), g("l", "l", "c"), g("o", "o", "missing")];
    expect([...collapsibleGroupIds(groups)].sort()).toEqual(["c", "r"]);
  });
  it("is empty for a flat list", () => {
    expect(collapsibleGroupIds([g("a", "a", null), g("b", "b", null)]).size).toBe(0);
  });
});
