// @vitest-environment jsdom
/**
 * The derived-spawn picker hook (ADR-030 §2): the source's group is the default, and a child's
 * destination is remembered as last-used only when the picker was TOUCHED and only after its
 * `move_job` succeeded.
 */
import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, renderHook, waitFor } from "@testing-library/react";

const invokeMock = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (cmd: string, args?: Record<string, unknown>) => invokeMock(cmd, args),
}));

import { useGroupPicker } from "./useGroupPicker";
import { resetActiveProjectForTests, useActiveProject } from "./active-project";

let calls: { cmd: string; args?: Record<string, unknown> }[];
let moveFails: boolean;

beforeEach(() => {
  resetActiveProjectForTests();
  calls = [];
  moveFails = false;
  invokeMock.mockReset();
  invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
    calls.push({ cmd, args });
    switch (cmd) {
      case "list_groups":
        return [
          { id: "src", name: "source", parent_id: null, created_at: "" },
          { id: "g2", name: "other", parent_id: null, created_at: "" },
        ];
      case "get_settings":
        return {};
      case "move_job":
        if (moveFails) throw new Error("group gone");
        return null;
      case "create_group":
        return { id: "new", name: String(args?.name), parent_id: args?.parentId ?? null, created_at: "" };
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
