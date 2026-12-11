// @vitest-environment jsdom
/**
 * New Job's destination follows the agent's organization writes (ADR-027 B7 amendment, item 9): its
 * own group load re-reads `list_groups` on `groups:changed`, so the closed picker and the "Will be
 * created in" line never show a path the agent has since renamed or moved. A failed re-read keeps the
 * previous list and the untouched default (ADR-026 item 9), only the latest answer applies, the pick
 * is kept, `revalidateGroup` runs on the new list, and the listener goes with the screen.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";

const invokeMock = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (cmd: string, args?: Record<string, unknown>) => invokeMock(cmd, args),
}));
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
vi.mock("@tauri-apps/plugin-dialog", () => ({ confirm: vi.fn(), message: vi.fn() }));
vi.mock("../sidecar-client", () => ({ postSidecar: vi.fn(() => new Promise(() => {})) }));
vi.mock("../editor/InputEditor", () => ({
  InputEditor: ({ value, onChange }: { value: string; onChange: (v: string) => void }) => (
    <textarea aria-label="input editor" value={value} onChange={(e) => onChange(e.currentTarget.value)} />
  ),
}));
vi.mock("../viewer/MoleculeViewer", () => ({ MoleculeViewer: () => <div data-testid="viewer" /> }));
vi.mock("../viewer/import-file", () => ({ IMPORT_ACCEPT: ".xyz", importStructureFile: vi.fn() }));

import { NewJobScreen } from "./NewJobScreen";
import { initialPreferences, initialWork, useNewJobDraft } from "./new-job-draft";
import { useSceneStore } from "../scene/store";
import { emptyLog } from "../scene/oplog";
import { setLocalMaxcore } from "../memory/local-maxcore";
import { resetActiveProjectForTests } from "../groups/active-project";
import type { Group } from "../types";

const g = (id: string, name: string, parent_id: string | null): Group => ({ id, name, parent_id, created_at: "" });
const P = g("P", "Project", null);
const S1 = g("S1", "Step 1", "P");
const Q = g("Q", "Other", null);

let settings: Record<string, string>;
let groups: Group[];
let failGroups: boolean;
/** When set, the NEXT `list_groups` answers with this promise (the test settles it). */
let holdGroups: Promise<unknown> | null;
/** When set, `create_group` commits at once but answers only when this settles (the IPC in flight). */
let holdCreate: Promise<void> | null;
const listCalls = () => invokeMock.mock.calls.filter(([c]) => c === "list_groups").length;

beforeEach(() => {
  settings = { recent_group_destinations: '["S1"]' };
  groups = [P, S1, Q];
  failGroups = false;
  holdGroups = null;
  holdCreate = null;
  listeners.length = 0;
  invokeMock.mockReset();
  invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
    switch (cmd) {
      case "list_server_profiles":
        return [];
      case "get_settings":
        return settings;
      case "list_groups": {
        if (failGroups) throw new Error("database is locked");
        const held = holdGroups;
        holdGroups = null;
        return held ?? groups;
      }
      case "create_group": {
        const created = g("N", String(args?.name), (args?.parentId as string | null) ?? null);
        groups = [...groups, created];
        await holdCreate;
        return created;
      }
      case "list_jobs":
      case "list_molecules":
      case "list_reagents":
        return [];
      case "set_setting":
        return null;
      default:
        return new Promise(() => {}); // memory_estimate & co.: never answered here
    }
  });
  useNewJobDraft.setState({ ...initialWork(), ...initialPreferences(), generation: 0, consumedSeedId: 0, groupPickRev: 0 });
  useSceneStore.setState({ log: emptyLog(), scene: null });
  resetActiveProjectForTests();
});

afterEach(() => {
  cleanup();
  setLocalMaxcore(null);
});

async function flush() {
  await act(async () => {
    await new Promise((r) => setTimeout(r, 0));
  });
}

async function mount() {
  const view = render(<NewJobScreen onCreatedDraft={vi.fn()} onOpenDetail={vi.fn()} activeGroupId={null} />);
  await flush();
  return view;
}

/** The destination picker's closed field: its text is the chosen group's path. */
const shownGroup = () => document.getElementById("job-group")?.textContent;
const createLine = () => document.querySelector(".new-job-destination")?.textContent;

function emitGroupsChanged() {
  act(() => {
    listeners.filter((l) => l.event === "groups:changed" && !l.unlistened).forEach((l) => l.handler({ payload: null }));
  });
}

describe("New Job on groups:changed (ADR-027 B7 item 9)", () => {
  // CONTROL: remove New Job's subscription (a mount-only read) → both lines keep "Project › Step 1" → red.
  it("a group the agent renamed or moved: the picker and the Create line follow, without a click", async () => {
    await mount();
    expect(shownGroup()).toBe("Project › Step 1");
    expect(createLine()).toBe("Will be created in: Project › Step 1");
    groups = [g("P", "Project (renamed)", null), S1, Q];
    emitGroupsChanged();
    await flush();
    expect(shownGroup()).toBe("Project (renamed) › Step 1");
    expect(createLine()).toBe("Will be created in: Project (renamed) › Step 1");
    groups = [P, g("S1", "Step 1", "Q"), Q];
    emitGroupsChanged();
    await flush();
    expect(shownGroup()).toBe("Other › Step 1");
  });

  it("a touched pick (an id) is kept across a re-read", async () => {
    await mount();
    useNewJobDraft.setState({ pickedGroupId: "Q", groupTouched: true });
    await flush();
    groups = [P, S1, g("Q", "Other (renamed)", null)];
    emitGroupsChanged();
    await flush();
    expect(shownGroup()).toBe("Other (renamed)");
    expect(useNewJobDraft.getState()).toMatchObject({ pickedGroupId: "Q", groupTouched: true });
  });

  it("revalidateGroup runs on the new list: a touched pick whose group is gone goes back to the default", async () => {
    await mount();
    useNewJobDraft.setState({ pickedGroupId: "Q", groupTouched: true });
    await flush();
    groups = [P, S1];
    emitGroupsChanged();
    await flush();
    expect(useNewJobDraft.getState()).toMatchObject({ pickedGroupId: "S1", groupTouched: false });
    expect(shownGroup()).toBe("Project › Step 1");
  });

  // CONTROL: restore today's `setGroups([])` on a failed read → the untouched default is recomputed
  // over an empty list ("No group") and the path blanks → red.
  it("a re-read that fails changes nothing: the list, the paths and the untouched default stay", async () => {
    await mount();
    expect(useNewJobDraft.getState()).toMatchObject({ pickedGroupId: "S1", groupTouched: false });
    failGroups = true;
    emitGroupsChanged();
    await flush();
    expect(listCalls()).toBe(2);
    expect(shownGroup()).toBe("Project › Step 1");
    expect(createLine()).toBe("Will be created in: Project › Step 1");
    expect(useNewJobDraft.getState()).toMatchObject({ pickedGroupId: "S1", groupTouched: false });
  });

  // CONTROL: drop the reader's latest-wins guard → the older answer, settling last, shows "old" → red.
  it("two events with out-of-order answers: the older answer is not applied", async () => {
    await mount();
    let releaseOld!: (v: unknown) => void;
    holdGroups = new Promise((r) => (releaseOld = r));
    emitGroupsChanged(); // the older read: held
    groups = [g("P", "Project new", null), S1, Q];
    emitGroupsChanged(); // the newer read: answers at once
    await flush();
    expect(shownGroup()).toBe("Project new › Step 1");
    await act(async () => {
      releaseOld([g("P", "Project old", null), S1, Q]);
    });
    await flush();
    expect(shownGroup()).toBe("Project new › Step 1");
  });

  // The last-used destinations are read with the first list only: a re-read keeps the held ones (a
  // re-read in flight across this screen's own create must not put back the list from before it).
  // CONTROL: `setRecent(rec)` with a fresh `loadRecentDestinations()` on every read → the untouched
  // default follows the re-read settings to "Other" → red.
  it("a re-read keeps the held last-used destinations: the untouched default does not move", async () => {
    await mount();
    expect(shownGroup()).toBe("Project › Step 1");
    settings = { recent_group_destinations: '["Q"]' };
    emitGroupsChanged();
    await flush();
    expect(listCalls()).toBe(2);
    expect(shownGroup()).toBe("Project › Step 1");
  });

  it("an agent change records nothing as last-used", async () => {
    await mount();
    groups = [g("P", "Project (renamed)", null), S1, Q];
    emitGroupsChanged();
    await flush();
    const writes = invokeMock.mock.calls.filter(([c, a]) => c === "set_setting" && a?.key === "recent_group_destinations");
    expect(writes).toEqual([]);
  });

  // CONTROL: skip `sub.dispose()` in the hook's cleanup → the listener stays attached → red.
  it("disposes its listener on unmount, and reads nothing after it", async () => {
    const view = await mount();
    view.unmount();
    const mine = listeners.filter((l) => l.event === "groups:changed");
    expect(mine).toHaveLength(1);
    expect(mine[0]!.unlistened).toBe(true);
    emitGroupsChanged();
    expect(listCalls()).toBe(1);
  });
});

describe("New Job's picker creates a sub-group while a re-read is in flight (U4-A)", () => {
  // CONTROL: drop `reloadGroups()` from the picker's `onCreateSubgroup` → the list asked before the
  // create answers after it without "N": `revalidateGroup` calls the fresh pick deleted and resets it → red.
  it("the stale answer does not drop the new group, and the fresh pick is not reset as deleted", async () => {
    await mount();
    let releaseStale!: (v: unknown) => void;
    holdGroups = new Promise((r) => (releaseStale = r));
    emitGroupsChanged(); // a read asked before the create: held
    expect(listCalls()).toBe(2);
    fireEvent.click(document.getElementById("job-group")!);
    fireEvent.click(screen.getByRole("button", { name: "New sub-group in «Step 1»…" }));
    fireEvent.change(screen.getByLabelText("New sub-group name"), { target: { value: "a GOAT" } });
    await act(async () => {
      fireEvent.keyDown(screen.getByLabelText("New sub-group name"), { key: "Enter" });
    });
    await flush();
    expect(listCalls()).toBe(3); // the fresh read the create started
    await act(async () => {
      releaseStale([P, S1, Q]); // the list from before the create
    });
    await flush();
    expect(useNewJobDraft.getState()).toMatchObject({ pickedGroupId: "N", groupTouched: true });
    expect(shownGroup()).toBe("Project › Step 1 › a GOAT");
  });

  // CONTROL: restore `[...prev, g]` without the id check → a read that already holds "N" answers before
  // `create_group` resolves, the append duplicates it, and the failed reload keeps both → red.
  it("a read that already holds the new group, answered before the create resolves, does not duplicate it", async () => {
    await mount();
    let releaseCreate!: () => void;
    holdCreate = new Promise<void>((r) => (releaseCreate = r));
    fireEvent.click(document.getElementById("job-group")!);
    fireEvent.click(screen.getByRole("button", { name: "New sub-group in «Step 1»…" }));
    fireEvent.change(screen.getByLabelText("New sub-group name"), { target: { value: "a GOAT" } });
    await act(async () => {
      fireEvent.keyDown(screen.getByLabelText("New sub-group name"), { key: "Enter" });
    });
    expect(invokeMock.mock.calls.some(([c]) => c === "create_group")).toBe(true); // committed, answer held
    emitGroupsChanged(); // a groups:changed read: it already holds "N"
    await flush();
    failGroups = true; // the reload after the create fails
    await act(async () => {
      releaseCreate();
    });
    await flush();
    fireEvent.click(document.getElementById("job-group")!); // reopen: the list the picker holds
    const rows = screen.getAllByRole("option").filter((o) => o.textContent?.includes("a GOAT"));
    expect(rows).toHaveLength(1);
  });
});
