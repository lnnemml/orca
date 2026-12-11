// @vitest-environment jsdom
/**
 * The derived-spawn picker hook (ADR-030 §2): the source's group is the default, and a child's
 * destination is remembered as last-used only when the picker was TOUCHED and only after its
 * `move_job` succeeded. A sub-group created in the picker starts a fresh read, so a read asked before
 * it cannot answer after it and drop it; a `groups:changed` listener that fails to register leaves
 * the picker on its mount read.
 */
import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, renderHook, waitFor } from "@testing-library/react";

import type { Group } from "../types";

const invokeMock = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (cmd: string, args?: Record<string, unknown>) => invokeMock(cmd, args),
}));

/** The `groups:changed` handlers the hook registered, and the `listen` they went through. */
const handlers: ((e: { payload: unknown }) => void)[] = [];
const listenMock = vi.fn(async (_event: string, handler: (e: { payload: unknown }) => void) => {
  handlers.push(handler);
  return () => {};
});
vi.mock("@tauri-apps/api/event", () => ({
  listen: (event: string, handler: (e: { payload: unknown }) => void) => listenMock(event, handler),
}));

import { useGroupPicker } from "./useGroupPicker";
import { resetActiveProjectForTests, useActiveProject } from "./active-project";

const g = (id: string, name: string): Group => ({ id, name, parent_id: null, created_at: "" });

let calls: { cmd: string; args?: Record<string, unknown> }[];
let moveFails: boolean;
/** What `list_groups` answers (`create_group` adds to it, as the database would). */
let serverGroups: Group[];
/** When set, the NEXT `list_groups` answers with this promise (the test settles it). */
let holdGroups: Promise<unknown> | null;
/** When set, `create_group` commits at once but answers only when this settles (the IPC in flight). */
let holdCreate: Promise<void> | null;

beforeEach(() => {
  resetActiveProjectForTests();
  calls = [];
  moveFails = false;
  serverGroups = [g("src", "source"), g("g2", "other")];
  holdGroups = null;
  holdCreate = null;
  handlers.length = 0;
  listenMock.mockClear();
  invokeMock.mockReset();
  invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
    calls.push({ cmd, args });
    switch (cmd) {
      case "list_groups": {
        const held = holdGroups;
        holdGroups = null;
        return held ?? serverGroups;
      }
      case "get_settings":
        return {};
      case "move_job":
        if (moveFails) throw new Error("group gone");
        return null;
      case "create_group": {
        const created = { id: "new", name: String(args?.name), parent_id: (args?.parentId as string | null) ?? null, created_at: "" };
        serverGroups = [...serverGroups, created];
        await holdCreate;
        return created;
      }
      default:
        return null;
    }
  });
});

const recentWrites = () => calls.filter((c) => c.cmd === "set_setting");

async function mountHook() {
  const hook = renderHook(() => useGroupPicker("src"));
  await waitFor(() => expect(hook.result.current.groups).toHaveLength(2));
  return hook;
}

describe("useGroupPicker — last-used only for a touched pick, after the move", () => {
  it("untouched: the child goes to the source's group, and nothing is remembered", async () => {
    const { result } = await mountHook();
    expect(result.current.pickedGroupId).toBe("src");
    expect(result.current.sourceGroupId).toBe("src");
    await act(() => result.current.assignPicked("child-1"));
    expect(calls.filter((c) => c.cmd === "move_job").map((c) => c.args)).toEqual([
      { jobId: "child-1", groupId: "src" },
    ]);
    expect(recentWrites()).toEqual([]);
  });

  it("touched: the child goes to the pick, which is remembered", async () => {
    const { result } = await mountHook();
    act(() => result.current.onChange("g2"));
    await act(() => result.current.assignPicked("child-1"));
    expect(calls.filter((c) => c.cmd === "move_job").map((c) => c.args)).toEqual([
      { jobId: "child-1", groupId: "g2" },
    ]);
    expect(recentWrites().map((c) => c.args)).toEqual([
      { key: "recent_group_destinations", value: '["g2"]' },
    ]);
    expect(result.current.recent).toEqual(["g2"]);
  });

  it("a touched explicit 'No group' moves the child out and is not remembered", async () => {
    const { result } = await mountHook();
    act(() => result.current.onChange(null));
    await act(() => result.current.assignPicked("child-1"));
    expect(calls.find((c) => c.cmd === "move_job")?.args).toEqual({ jobId: "child-1", groupId: null });
    expect(recentWrites()).toEqual([]);
  });

  it("a failed move throws and remembers nothing", async () => {
    moveFails = true;
    const { result } = await mountHook();
    act(() => result.current.onChange("g2"));
    await expect(result.current.assignPicked("child-1")).rejects.toThrow("group gone");
    expect(recentWrites()).toEqual([]);
  });

  it("a new sub-group is created under the parent and added to the list", async () => {
    const { result } = await mountHook();
    let id = "";
    await act(async () => {
      id = await result.current.onCreateSubgroup("src", "a GOAT");
    });
    expect(id).toBe("new");
    expect(calls.find((c) => c.cmd === "create_group")?.args).toEqual({ name: "a GOAT", parentId: "src" });
    expect(result.current.groups.map((g) => g.id)).toContain("new");
  });

  // CONTROL: make `onCreateSubgroup` not call `reloadGroups()` (NC1), or let the reload read bypass
  // the reader's generation (NC2: `read().then(apply)` directly) → the stale list, answering last,
  // replaces `groups` without "new" → red.
  it("a list asked BEFORE a create and answered AFTER it does not drop the new sub-group", async () => {
    const { result } = await mountHook();
    let releaseStale!: (v: unknown) => void;
    holdGroups = new Promise((r) => (releaseStale = r));
    act(() => handlers.forEach((h) => h({ payload: null }))); // a groups:changed → the stale read, held
    await waitFor(() => expect(calls.filter((c) => c.cmd === "list_groups")).toHaveLength(2));
    await act(async () => {
      await result.current.onCreateSubgroup("src", "a GOAT");
    });
    await waitFor(() => expect(calls.filter((c) => c.cmd === "list_groups")).toHaveLength(3)); // the fresh read
    await act(async () => {
      releaseStale([g("src", "source"), g("g2", "other")]); // from before the create
    });
    expect(result.current.groups.map((x) => x.id)).toEqual(["src", "g2", "new"]);
  });

  // CONTROL: restore `[...prev, g]` without the id check → a read that already holds "new" answers
  // before `create_group` resolves, the append duplicates it, and the failed reload keeps both → red.
  it("a read that already holds the new group, answered before the create resolves, does not duplicate it", async () => {
    const { result } = await mountHook();
    let releaseCreate!: () => void;
    holdCreate = new Promise<void>((r) => (releaseCreate = r));
    const base = invokeMock.getMockImplementation()!;
    let creating!: Promise<string>;
    act(() => {
      creating = result.current.onCreateSubgroup("src", "a GOAT");
    });
    await waitFor(() => expect(calls.some((c) => c.cmd === "create_group")).toBe(true)); // committed, answer held
    act(() => handlers.forEach((h) => h({ payload: null }))); // a groups:changed read: it already holds "new"
    await waitFor(() => expect(result.current.groups.map((x) => x.id)).toEqual(["src", "g2", "new"]));
    invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === "list_groups") throw new Error("db locked"); // the reload after the create fails
      return base(cmd, args);
    });
    await act(async () => {
      releaseCreate();
      await creating;
    });
    expect(result.current.groups.map((x) => x.id)).toEqual(["src", "g2", "new"]);
  });

  it("a fresh read that fails after a create keeps the group shown at once", async () => {
    const { result } = await mountHook();
    const base = invokeMock.getMockImplementation()!;
    invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === "list_groups") throw new Error("db locked");
      return base(cmd, args);
    });
    await act(async () => {
      await result.current.onCreateSubgroup("src", "a GOAT");
    });
    expect(result.current.groups.map((x) => x.id)).toEqual(["src", "g2", "new"]);
  });
});

describe("useGroupPicker — the groups:changed subscription", () => {
  // The contract (`useGroupListReload`): a registration that fails is logged and the list is read
  // anyway; it then does not follow the agent's changes. CONTROL: skip the read in the rejection
  // branch → `groups` never fills → red.
  it("a failed listener registration leaves the picker on its mount read", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    try {
      listenMock.mockRejectedValueOnce(new Error("no event bridge"));
      const { result } = await mountHook();
      expect(result.current.groups.map((x) => x.id)).toEqual(["src", "g2"]);
      expect(warn).toHaveBeenCalledTimes(1);
      expect(String(warn.mock.calls[0]![0])).toContain("groups:changed listener did not attach");
      expect(calls.filter((c) => c.cmd === "list_groups")).toHaveLength(1);
      // Nothing was registered, so nothing follows a change.
      expect(handlers).toEqual([]);
    } finally {
      warn.mockRestore();
    }
  });
});

describe("useGroupPicker — the active project (ADR-030 §1, U2)", () => {
  it("its group-list load verifies the stored project and exposes the verified root", async () => {
    useActiveProject.setState({ stored: "g2", active: { status: "unverified", storedId: "g2" } });
    const hook = await mountHook();
    await waitFor(() => expect(hook.result.current.projectRootId).toBe("g2"));
    expect(useActiveProject.getState().active).toEqual({ status: "project", rootId: "g2" });
  });

  it("takes its group-list token BEFORE asking: a switch while the list is in flight is not judged stale by it (U2 LOW-A)", async () => {
    let release!: (v: unknown) => void;
    const held = new Promise((r) => (release = r));
    const base = invokeMock.getMockImplementation()!;
    invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === "list_groups") {
        calls.push({ cmd, args });
        return held;
      }
      return base(cmd, args);
    });
    renderHook(() => useGroupPicker("src"));
    await waitFor(() => expect(calls.some((c) => c.cmd === "list_groups")).toBe(true));
    // A project made a moment ago: the list in flight predates it.
    await act(async () => {
      await useActiveProject.getState().setActive("fresh");
    });
    await act(async () => {
      release([{ id: "src", name: "source", parent_id: null, created_at: "" }]);
    });
    expect(useActiveProject.getState().active).toEqual({ status: "unverified", storedId: "fresh" });
    expect(useActiveProject.getState().notice).toBeNull();
    expect(calls.filter((c) => c.cmd === "set_setting" && c.args?.key === "active_project").map((c) => c.args?.value)).toEqual([
      "fresh",
    ]);
  });

  it("a failed list judges nothing: the stored project stays unverified and scopes nothing", async () => {
    const base = invokeMock.getMockImplementation()!;
    invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === "list_groups") {
        calls.push({ cmd, args });
        throw new Error("db locked");
      }
      return base(cmd, args);
    });
    useActiveProject.setState({ stored: "g2", active: { status: "unverified", storedId: "g2" } });
    const hook = renderHook(() => useGroupPicker("src"));
    await waitFor(() => expect(calls.some((c) => c.cmd === "list_groups")).toBe(true));
    await act(async () => {});
    expect(useActiveProject.getState().active).toEqual({ status: "unverified", storedId: "g2" });
    expect(hook.result.current.projectRootId).toBeNull();
  });
});
