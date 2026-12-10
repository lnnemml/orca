/**
 * The active-project store (ADR-030 §1, U2 Part B): the three timings that must never wipe or fake
 * `active_project` — (a) the settings read answers after a list loaded, (b) a switch before the read
 * answers, (c) a failed reload — and the stale fallback (all projects, `""` written, a notice).
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const invokeMock = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (cmd: string, args?: Record<string, unknown>) => invokeMock(cmd, args),
}));

import type { Group } from "../types";
import {
  resetActiveProjectForTests,
  useActiveProject,
  verifiedRootId,
  type ActiveProjectStore,
} from "./active-project";
import { ACTIVE_PROJECT_KEY } from "./projects";

function g(id: string, name: string, parent_id: string | null): Group {
  return { id, name, parent_id, created_at: "2026-01-01" };
}
const A = g("A", "Alpha", null);
const A1 = g("A1", "Step 1", "A");
const B = g("B", "Beta", null);
const groups = [A, A1, B];
const ok = (items: Group[]) => ({ ok: true as const, items });

/** A `get_settings` the test answers by hand (to order it against the other events). */
function deferredSettings() {
  let answer!: (s: Record<string, string>) => void;
  let fail!: (e: unknown) => void;
  const p = new Promise<Record<string, string>>((res, rej) => {
    answer = res;
    fail = rej;
  });
  return { p, answer, fail };
}

const st = () => useActiveProject.getState();
/** A group-list load that begins now and answers at once (its token taken before it asks). */
const rv = (list: Parameters<ActiveProjectStore["revalidate"]>[0]) => st().revalidate(list, st().beginGroupLoad());
/** Let the write chain run (a write is issued from a promise continuation). */
const settle = () => new Promise((r) => setTimeout(r, 0));
const writes = () =>
  invokeMock.mock.calls.filter(([cmd]) => cmd === "set_setting").map(([, args]) => args);

beforeEach(() => {
  resetActiveProjectForTests();
  invokeMock.mockReset();
  invokeMock.mockResolvedValue(null);
  vi.spyOn(console, "error").mockImplementation(() => {});
});
afterEach(() => vi.restoreAllMocks());

describe("load", () => {
  it("a stored root, list already loaded → that project, no write, no notice", async () => {
    invokeMock.mockResolvedValueOnce({ [ACTIVE_PROJECT_KEY]: "A" });
    rv(ok(groups));
    await st().load();
    await settle();
    expect(st().active).toEqual({ status: "project", rootId: "A" });
    expect(verifiedRootId(st().active)).toBe("A");
    expect(writes()).toEqual([]);
    expect(st().notice).toBeNull();
  });

  it("absent → all projects (first launch changes nothing)", async () => {
    invokeMock.mockResolvedValueOnce({});
    await st().load();
    await settle();
    expect(st().active).toEqual({ status: "all" });
    expect(writes()).toEqual([]);
  });

  it("before any list → unverified (kept), not judged", async () => {
    invokeMock.mockResolvedValueOnce({ [ACTIVE_PROJECT_KEY]: "A" });
    await st().load();
    expect(st().active).toEqual({ status: "unverified", storedId: "A" });
    expect(verifiedRootId(st().active)).toBeNull();
    // ...and the first good list verifies it.
    rv(ok(groups));
    expect(st().active).toEqual({ status: "project", rootId: "A" });
  });

  it("a failed read → all projects, no write, no notice", async () => {
    invokeMock.mockRejectedValueOnce(new Error("db locked"));
    rv(ok(groups));
    await st().load();
    await settle();
    expect(st().active).toEqual({ status: "all" });
    expect(writes()).toEqual([]);
    expect(st().notice).toBeNull();
  });
});

describe("race (a): the settings read answers after a list loaded", () => {
  it("the stored id is judged against that list — a stale id is caught", async () => {
    const d = deferredSettings();
    invokeMock.mockReturnValueOnce(d.p);
    const loading = st().load();
    // The list loads while the read is in flight; the stored value is not known yet.
    rv(ok(groups));
    expect(st().active).toEqual({ status: "all" });
    d.answer({ [ACTIVE_PROJECT_KEY]: "gone" });
    await loading;
    await settle();
    expect(st().active).toEqual({ status: "stale", stale: { kind: "deleted" } });
    expect(st().notice).toBe("The active project no longer exists — showing all projects.");
    expect(writes()).toEqual([{ key: ACTIVE_PROJECT_KEY, value: "" }]);
  });

  it("a valid id becomes the verified project without another list load", async () => {
    const d = deferredSettings();
    invokeMock.mockReturnValueOnce(d.p);
    const loading = st().load();
    rv(ok(groups));
    d.answer({ [ACTIVE_PROJECT_KEY]: "B" });
    await loading;
    expect(st().active).toEqual({ status: "project", rootId: "B" });
  });
});

describe("race (b): the user switches before the settings read answers", () => {
  it("the late read is discarded — the switch stands", async () => {
    const d = deferredSettings();
    invokeMock.mockReturnValueOnce(d.p);
    rv(ok(groups));
    const loading = st().load();
    await st().setActive("B");
    d.answer({ [ACTIVE_PROJECT_KEY]: "A" });
    await loading;
    expect(st().active).toEqual({ status: "project", rootId: "B" });
    expect(st().stored).toBe("B");
  });

  it("a late FAILED read does not reset the switch either", async () => {
    const d = deferredSettings();
    invokeMock.mockReturnValueOnce(d.p);
    rv(ok(groups));
    const loading = st().load();
    await st().setActive("A");
    d.fail(new Error("db locked"));
    await loading;
    expect(st().active).toEqual({ status: "project", rootId: "A" });
  });
});

describe("race (c): a failed reload changes nothing", () => {
  it("a failed reload after a good one keeps the project, writes nothing", async () => {
    invokeMock.mockResolvedValueOnce({ [ACTIVE_PROJECT_KEY]: "A" });
    rv(ok(groups));
    await st().load();
    rv({ ok: false });
    await settle();
    expect(st().active).toEqual({ status: "project", rootId: "A" });
    expect(st().list).toEqual(ok(groups));
    expect(writes()).toEqual([]);
    expect(st().notice).toBeNull();
  });

  it("a failed first load leaves the stored id unverified (never stale)", async () => {
    invokeMock.mockResolvedValueOnce({ [ACTIVE_PROJECT_KEY]: "A" });
    await st().load();
    rv({ ok: false });
    await settle();
    expect(st().active).toEqual({ status: "unverified", storedId: "A" });
    expect(writes()).toEqual([]);
  });
});

describe("revalidate: the stale fallback", () => {
  it("the project moved under another group → all projects, '' written, a not-a-root notice", async () => {
    invokeMock.mockResolvedValueOnce({ [ACTIVE_PROJECT_KEY]: "B" });
    rv(ok(groups));
    await st().load();
    rv(ok([A, A1, g("B", "Beta", "A1")]));
    await settle();
    expect(verifiedRootId(st().active)).toBeNull();
    expect(st().stored).toBe("");
    expect(st().notice).toBe(
      "«Beta» is no longer a project (it is now inside ‹Alpha › Step 1›) — showing all projects.",
    );
    expect(writes()).toEqual([{ key: ACTIVE_PROJECT_KEY, value: "" }]);
    // A later reload neither repeats the write nor clears the notice; dismiss does.
    rv(ok(groups));
    await settle();
    expect(writes()).toHaveLength(1);
    expect(st().notice).not.toBeNull();
    st().dismissNotice();
    expect(st().notice).toBeNull();
  });

  it("never another root: a deleted project falls to all projects, not to B", async () => {
    invokeMock.mockResolvedValueOnce({ [ACTIVE_PROJECT_KEY]: "A" });
    rv(ok(groups));
    await st().load();
    rv(ok([B]));
    expect(st().active).toEqual({ status: "stale", stale: { kind: "deleted" } });
    expect(verifiedRootId(st().active)).toBeNull();
  });
});

describe("setActive", () => {
  it("persists the root id, applies it at once, clears the notice", async () => {
    rv(ok(groups));
    useActiveProject.setState({ notice: "old" });
    const w = st().setActive("A");
    expect(st().active).toEqual({ status: "project", rootId: "A" });
    expect(st().notice).toBeNull();
    await w;
    expect(writes()).toEqual([{ key: ACTIVE_PROJECT_KEY, value: "A" }]);
  });

  it("all projects persists ''", async () => {
    rv(ok(groups));
    await st().setActive("A");
    await st().setActive(null);
    expect(st().active).toEqual({ status: "all" });
    expect(writes()).toEqual([
      { key: ACTIVE_PROJECT_KEY, value: "A" },
      { key: ACTIVE_PROJECT_KEY, value: "" },
    ]);
  });

  it("an id the last list does not show yet (a just-created project) is unverified, not stale; the next load verifies it", async () => {
    rv(ok(groups));
    await st().setActive("NEW");
    expect(st().active).toEqual({ status: "unverified", storedId: "NEW" });
    expect(st().notice).toBeNull();
    rv(ok([...groups, g("NEW", "New", null)]));
    expect(st().active).toEqual({ status: "project", rootId: "NEW" });
  });

  it("a failed write is logged, never thrown, and the switch stands", async () => {
    rv(ok(groups));
    invokeMock.mockRejectedValueOnce(new Error("disk full"));
    await expect(st().setActive("B")).resolves.toBeUndefined();
    expect(st().active).toEqual({ status: "project", rootId: "B" });
    expect(console.error).toHaveBeenCalled();
  });
});

describe("race (d): group lists answering out of order", () => {
  const NEW = g("NEW", "New project", null);

  /** Stored "A", verified by a first list. */
  async function startOnA() {
    invokeMock.mockResolvedValueOnce({ [ACTIVE_PROJECT_KEY]: "A" });
    rv(ok(groups));
    await st().load();
  }

  it("a list read before '＋ New project' committed, answering after the switch, does not stale the new project", async () => {
    await startOnA();
    const t0 = st().beginGroupLoad(); // a job:status reload asks just before create_group commits
    const t1 = st().beginGroupLoad(); // the reload after the create
    st().revalidate(ok([...groups, NEW]), t1);
    await st().setActive("NEW");
    st().revalidate(ok(groups), t0); // the old answer arrives last
    await settle();
    expect(st().active).toEqual({ status: "project", rootId: "NEW" });
    expect(st().notice).toBeNull();
    expect(writes()).toEqual([{ key: ACTIVE_PROJECT_KEY, value: "NEW" }]);
    expect(st().list?.items).toContainEqual(NEW); // the newer remembered list is kept
  });

  it("with no newer list: the old answer leaves the switch unverified (no '' write, no notice); a fresh load verifies it", async () => {
    await startOnA();
    const t0 = st().beginGroupLoad();
    await st().setActive("NEW");
    st().revalidate(ok(groups), t0);
    await settle();
    expect(st().active).toEqual({ status: "unverified", storedId: "NEW" });
    expect(st().notice).toBeNull();
    expect(writes()).toEqual([{ key: ACTIVE_PROJECT_KEY, value: "NEW" }]);
    rv(ok([...groups, NEW]));
    expect(st().active).toEqual({ status: "project", rootId: "NEW" });
  });

  it("an old answer may still confirm the chosen id", async () => {
    await startOnA();
    const t0 = st().beginGroupLoad();
    useActiveProject.setState({ list: null, listSeq: 0 }); // nothing remembered yet
    await st().setActive("B");
    expect(st().active).toEqual({ status: "unverified", storedId: "B" });
    st().revalidate(ok(groups), t0);
    expect(st().active).toEqual({ status: "project", rootId: "B" });
  });

  it("a list that BEGAN after the switch still declares it stale (the guard is about order, not a blanket pass)", async () => {
    await startOnA();
    await st().setActive("B");
    rv(ok([A, A1])); // B deleted elsewhere, read after the switch
    await settle();
    expect(st().active).toEqual({ status: "stale", stale: { kind: "deleted" } });
    expect(writes()).toEqual([
      { key: ACTIVE_PROJECT_KEY, value: "B" },
      { key: ACTIVE_PROJECT_KEY, value: "" },
    ]);
  });
});
