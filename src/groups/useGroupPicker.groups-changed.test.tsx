// @vitest-environment jsdom
/**
 * The derived-spawn picker follows the agent's organization writes (ADR-027 B7 amendment, item 9):
 * `useGroupPicker` — the one hook behind the Connectivity, Scan profile, 2D surface and NEB band
 * panels and Job detail's re-opt — re-reads `list_groups` on `groups:changed`, so the closed picker's
 * path follows a rename or a move. A failed re-read changes nothing, only the latest answer applies,
 * the pick (an id) is kept, and the listener goes with the component.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render, screen, waitFor } from "@testing-library/react";

import type { Group } from "../types";

const invokeMock = vi.fn<(cmd: string, args?: Record<string, unknown>) => Promise<unknown>>();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (cmd: string, args?: Record<string, unknown>) => invokeMock(cmd, args) }));
/** Every registered listener, by event, with its unlisten state. */
const listeners: { event: string; handler: (e: { payload: unknown }) => void; unlistened: boolean }[] = [];
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (event: string, handler: (e: { payload: unknown }) => void) => {
    const entry = { event, handler, unlistened: false };
    listeners.push(entry);
    return () => {
      entry.unlistened = true;
    };
  },
}));

import { useGroupPicker } from "./useGroupPicker";
import { GroupPicker } from "./GroupPicker";
import { resetActiveProjectForTests } from "./active-project";

const g = (id: string, name: string, parent_id: string | null): Group => ({ id, name, parent_id, created_at: "" });
const A = g("A", "Alpha", null);
const A1 = g("A1", "Step 1", "A");
const B = g("B", "Beta", null);

let groups: Group[];
/** When set, the NEXT `list_groups` answers with this promise (the test settles it). */
let holdGroups: Promise<unknown> | null;
let failGroups: boolean;
const listCalls = () => invokeMock.mock.calls.filter(([c]) => c === "list_groups").length;

beforeEach(() => {
  resetActiveProjectForTests();
  groups = [A, A1, B];
  holdGroups = null;
  failGroups = false;
  listeners.length = 0;
  invokeMock.mockReset();
  invokeMock.mockImplementation(async (cmd) => {
    switch (cmd) {
      case "list_groups": {
        if (failGroups) throw new Error("db locked");
        const held = holdGroups;
        holdGroups = null;
        return held ?? groups;
      }
      case "get_settings":
        return {};
      default:
        return null;
    }
  });
});
afterEach(cleanup);

/** A spawn panel's destination field, as the five sites wire it. */
function Site({ seed }: { seed: string | null }) {
  const p = useGroupPicker(seed);
  return (
    <GroupPicker
      groups={p.groups}
      value={p.pickedGroupId}
      onChange={p.onChange}
      aria-label="Destination"
      projectRootId={p.projectRootId}
      sourceGroupId={p.sourceGroupId}
      recent={p.recent}
    />
  );
}

const shownPath = () => screen.getByRole("button", { name: "Destination" }).textContent;

function emitGroupsChanged() {
  act(() => {
    listeners.filter((l) => l.event === "groups:changed" && !l.unlistened).forEach((l) => l.handler({ payload: null }));
  });
}

async function mount(seed: string | null = "A1") {
  const view = render(<Site seed={seed} />);
  await waitFor(() => expect(shownPath()).toBe("Alpha › Step 1"));
  return view;
}

describe("useGroupPicker on groups:changed (ADR-027 B7 item 9)", () => {
  // CONTROL: remove the hook's subscription (a mount-only read) → the path stays "Alpha › Step 1" → red.
  it("a group the agent renamed or moved: the closed picker's path follows, without a click", async () => {
    await mount();
    groups = [g("A", "Alpha (renamed)", null), A1, B];
    emitGroupsChanged();
    await waitFor(() => expect(shownPath()).toBe("Alpha (renamed) › Step 1"));
    groups = [A, g("A1", "Step 1", "B"), B];
    emitGroupsChanged();
    await waitFor(() => expect(shownPath()).toBe("Beta › Step 1"));
  });

  it("the pick (an id) is kept across a re-read", async () => {
    await mount("A1");
    groups = [A, g("A1", "Step 1", "B"), B];
    emitGroupsChanged();
    await waitFor(() => expect(shownPath()).toBe("Beta › Step 1"));
    expect(listCalls()).toBe(2);
  });

  // CONTROL: restore `setGroups([])` on a failed read → the field shows the bare id "A1" → red.
  it("a re-read that fails changes nothing: the list and the path stay", async () => {
    await mount();
    failGroups = true;
    emitGroupsChanged();
    await waitFor(() => expect(listCalls()).toBe(2));
    await act(async () => {});
    expect(shownPath()).toBe("Alpha › Step 1");
  });

  // CONTROL: drop the reader's latest-wins guard → the older answer, settling last, shows "old" → red.
  it("two events with out-of-order answers: the older answer is not applied", async () => {
    await mount();
    let releaseOld!: (v: unknown) => void;
    holdGroups = new Promise((r) => (releaseOld = r));
    emitGroupsChanged(); // the older read: held
    await waitFor(() => expect(listCalls()).toBe(2));
    groups = [g("A", "Alpha new", null), A1, B];
    emitGroupsChanged(); // the newer read: answers at once
    await waitFor(() => expect(shownPath()).toBe("Alpha new › Step 1"));
    await act(async () => {
      releaseOld([g("A", "Alpha old", null), A1, B]);
    });
    expect(shownPath()).toBe("Alpha new › Step 1");
  });

  // CONTROL: skip `sub.dispose()` in the hook's cleanup → the listener stays attached → red.
  it("disposes its listener on unmount, and reads nothing after it", async () => {
    const view = await mount();
    view.unmount();
    const mine = listeners.filter((l) => l.event === "groups:changed");
    expect(mine).toHaveLength(1);
    expect(mine[0]!.unlistened).toBe(true);
    emitGroupsChanged();
    // Even the raw handler, fired late, asks nothing.
    mine[0]!.handler({ payload: null });
    expect(listCalls()).toBe(1);
  });
});
