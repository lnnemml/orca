// @vitest-environment jsdom
/**
 * The Jobs screen and its project sidebar follow the agent's organization writes (ADR-027 B7
 * amendment, item 9): on `groups:changed` the screen re-reads jobs, groups and `group_direct_counts`,
 * so a job the agent moved re-renders in its new group and a group the agent moved appears under its
 * new parent in the sidebar without a click. A failed re-read changes nothing; only the latest answer
 * applies. Render correctness is Anton's live gate; these pin behaviour only.
 */
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render, screen, waitFor } from "@testing-library/react";

import type { Group, Job } from "../types";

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
vi.mock("@tauri-apps/plugin-dialog", () => ({ confirm: async () => true, message: async () => {}, open: async () => null }));

import { JobsScreen } from "./JobsScreen";
import type { GroupSelection } from "../groups/tree";
import { resetActiveProjectForTests } from "../groups/active-project";

const g = (id: string, name: string, parent_id: string | null): Group => ({ id, name, parent_id, created_at: "" });
const A = g("A", "Alpha", null);
const A1 = g("A1", "Step 1", "A");
const B = g("B", "Beta", null);
const B1 = g("B1", "Step 2", "B");

const job = (id: string, title: string, group_id: string | null) =>
  ({ id, title, input_content: "! HF", status: "draft", group_id, created_at: "2026-11-23 10:00:00", origin: "user" }) as Job;

let groups: Group[];
let jobs: Job[];
let failGroups: boolean;
/** When set, the NEXT `list_groups` answers with this promise (the test settles it). */
let holdGroups: Promise<Group[]> | null;
const calls = (cmd: string) => invokeMock.mock.calls.filter(([c]) => c === cmd).length;

beforeEach(() => {
  resetActiveProjectForTests();
  groups = [A, A1, B, B1];
  jobs = [job("ja1", "job in A1", "A1"), job("jb1", "job in B1", "B1")];
  failGroups = false;
  holdGroups = null;
  listeners.length = 0;
  invokeMock.mockReset();
  invokeMock.mockImplementation(async (cmd) => {
    switch (cmd) {
      case "list_jobs":
        return jobs;
      case "list_groups": {
        if (failGroups) throw new Error("db locked");
        const held = holdGroups;
        holdGroups = null;
        return held ?? groups;
      }
      case "list_server_profiles":
        return [];
      case "group_direct_counts":
        return groups.map((x) => ({ group_id: x.id, jobs: jobs.filter((j) => j.group_id === x.id).length, molecules: 0 }));
      case "remote_job_state":
        return { seq: 0, state: null };
      default:
        return null;
    }
  });
});
afterEach(cleanup);

function Host({ initial = { kind: "all" } as GroupSelection }) {
  const [sel, setSel] = useState<GroupSelection>(initial);
  return <JobsScreen onOpenDetail={() => {}} queuePaused={false} selection={sel} onSelectionChange={setSel} />;
}

const titles = () => [...document.querySelectorAll(".jobs-table tbody tr")].map((r) => r.textContent ?? "");
const shows = (title: string) => titles().some((t) => t.includes(title));

/** The sidebar parent of the group named `name` (each node's children render inside its wrapper);
 *  `null` for a root. */
function sidebarParentOf(name: string): string | null {
  const button = [...document.querySelectorAll(".group-sidebar .group-name")].find((b) => b.textContent === name);
  if (!button) throw new Error(`no sidebar row for ${name}`);
  const parentWrapper = button.closest(".group-row")?.parentElement?.parentElement;
  const parentRow = parentWrapper?.firstElementChild;
  if (!parentRow?.classList.contains("group-row")) return null;
  return parentRow.querySelector(".group-name")?.textContent ?? null;
}

function emitGroupsChanged() {
  act(() => {
    listeners.filter((l) => l.event === "groups:changed" && !l.unlistened).forEach((l) => l.handler({ payload: null }));
  });
}

async function mount(initial?: GroupSelection) {
  render(<Host initial={initial} />);
  await waitFor(() => expect(titles().length).toBeGreaterThan(0));
}

describe("JobsScreen on groups:changed (ADR-027 B7 item 9)", () => {
  // The project sidebar (ADR-030 U2) follows from the screen's reload. CONTROL: remove the screen's
  // `groups:changed` subscription (in `subscribeJobsReload`) → Beta stays a root → red.
  it("a group the agent moved appears under its new parent in the sidebar, without a click", async () => {
    await mount();
    expect(sidebarParentOf("Beta")).toBeNull();
    groups = [A, A1, g("B", "Beta", "A"), B1];
    emitGroupsChanged();
    await waitFor(() => expect(sidebarParentOf("Beta")).toBe("Alpha"));
    expect(sidebarParentOf("Step 2")).toBe("Beta");
  });

  it("a job the agent moved re-renders in its new group, and the direct counts are re-read", async () => {
    await mount({ kind: "group", id: "A" });
    expect(shows("job in A1")).toBe(true);
    expect(shows("job in B1")).toBe(false);
    const countsBefore = calls("group_direct_counts");
    jobs = [job("ja1", "job in A1", "A1"), job("jb1", "job in B1", "A1")];
    emitGroupsChanged();
    await waitFor(() => expect(shows("job in B1")).toBe(true));
    expect(calls("group_direct_counts")).toBe(countsBefore + 1);
  });

  // CONTROL: `setGroups([])` before the rethrow in `load`'s list_groups catch → the sidebar empties → red.
  it("a re-read that fails changes nothing: the sidebar and the table stay", async () => {
    await mount();
    failGroups = true;
    emitGroupsChanged();
    await waitFor(() => expect(screen.getByText(/db locked/)).toBeTruthy());
    expect(screen.getByRole("button", { name: "Alpha" })).toBeTruthy();
    expect(sidebarParentOf("Step 2")).toBe("Beta");
    expect(shows("job in A1") && shows("job in B1")).toBe(true);
  });

  // CONTROL: drop the `gen !== loadGen.current` guard → the older answer, settling last, shows "Alpha old" → red.
  it("two events with out-of-order answers: the older answer is not applied", async () => {
    await mount();
    let releaseOld!: (v: Group[]) => void;
    holdGroups = new Promise<Group[]>((r) => (releaseOld = r));
    emitGroupsChanged(); // the older read: held
    await waitFor(() => expect(calls("list_groups")).toBe(2));
    groups = [g("A", "Alpha new", null), A1, B, B1];
    emitGroupsChanged(); // the newer read: answers at once
    await waitFor(() => expect(screen.getByRole("button", { name: "Alpha new" })).toBeTruthy());
    await act(async () => releaseOld([g("A", "Alpha old", null), A1, B, B1]));
    expect(screen.queryByRole("button", { name: "Alpha old" })).toBeNull();
    expect(screen.getByRole("button", { name: "Alpha new" })).toBeTruthy();
  });
});
