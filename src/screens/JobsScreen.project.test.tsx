// @vitest-environment jsdom
/**
 * The Jobs screen under an active project (ADR-030 §1, U2 Part B): the table is scoped to the
 * project's subtree, "No project" is independent of it, a switch resets the selection to the new
 * root, a stale project falls back to all projects with the notice, a failed reload keeps the
 * project, and a sub-group created in "Move…" before a failed move is shown at once.
 * Render correctness is Anton's live gate; these pin behaviour only.
 */
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";

import type { Group, Job } from "../types";

const invokeMock = vi.fn<(cmd: string, args?: Record<string, unknown>) => Promise<unknown>>();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (cmd: string, args?: Record<string, unknown>) => invokeMock(cmd, args) }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ confirm: async () => true, message: async () => {}, open: async () => null }));

import { JobsScreen } from "./JobsScreen";
import type { GroupSelection } from "../groups/tree";
import { resetActiveProjectForTests, useActiveProject } from "../groups/active-project";

const g = (id: string, name: string, parent_id: string | null): Group => ({ id, name, parent_id, created_at: "" });
const A = g("A", "Alpha", null);
const A1 = g("A1", "Step 1", "A");
const B = g("B", "Beta", null);
const B1 = g("B1", "Step 1", "B");
let groups: Group[];

const job = (id: string, title: string, group_id: string | null) =>
  ({ id, title, input_content: "! HF", status: "draft", group_id, created_at: "2026-11-23 10:00:00", origin: "user" }) as Job;
const jobs = [job("ja", "job in A", "A"), job("ja1", "job in A1", "A1"), job("jb1", "job in B1", "B1"), job("jn", "job nowhere", null)];

let failGroups = false;
let failMove = false;
/** When set, the NEXT `list_jobs` / `list_groups` call answers with this promise (the test resolves it). */
let holdJobs: Promise<Job[]> | null = null;
let holdGroups: Promise<Group[]> | null = null;
let jobsNow: Job[];
let selections: GroupSelection[];

beforeEach(() => {
  resetActiveProjectForTests();
  groups = [A, A1, B, B1];
  failGroups = false;
  failMove = false;
  holdJobs = null;
  holdGroups = null;
  jobsNow = jobs;
  selections = [];
  invokeMock.mockReset();
  invokeMock.mockImplementation(async (cmd, args) => {
    if (cmd === "list_jobs") {
      const held = holdJobs;
      holdJobs = null;
      return held ?? jobsNow;
    }
    if (cmd === "list_groups") {
      if (failGroups) throw new Error("db locked");
      const held = holdGroups;
      holdGroups = null;
      return held ?? groups;
    }
    if (cmd === "list_server_profiles") return [];
    if (cmd === "remote_job_state") return { seq: 0, state: null };
    if (cmd === "create_group") {
      const created = g("new", String(args?.name), (args?.parentId as string | null) ?? null);
      return created;
    }
    if (cmd === "move_job" && failMove) throw new Error("job vanished");
    return null;
  });
});
afterEach(cleanup);

/** App's role: hold the selection (the single source of truth) and record every change. */
function Host() {
  const [sel, setSel] = useState<GroupSelection>({ kind: "all" });
  return (
    <JobsScreen
      onOpenDetail={() => {}}
      queuePaused={false}
      selection={sel}
      onSelectionChange={(s) => {
        selections.push(s);
        setSel(s);
      }}
    />
  );
}

const titles = () => [...document.querySelectorAll(".jobs-table tbody tr")].map((r) => r.querySelector(".job-title-cell")?.textContent ?? "");
const has = (t: string) => titles().some((x) => x.includes(t));
const switcher = () => screen.getByRole("combobox", { name: "Project" }) as HTMLSelectElement;

async function mountWithStored(stored: string) {
  useActiveProject.setState({ stored, active: stored === "" ? { status: "all" } : { status: "unverified", storedId: stored } });
  render(<Host />);
  await waitFor(() => expect(document.querySelector(".jobs-table, .empty:not(:empty)")).toBeTruthy());
  await waitFor(() => expect(screen.queryByText("Loading…")).toBeNull());
}

describe("JobsScreen — scoped to the active project", () => {
  it("project A: the table is A's subtree only (no B jobs, no NULL jobs); the selection is A's root", async () => {
    await mountWithStored("A");
    await waitFor(() => expect(has("job in A")).toBe(true));
    expect(has("job in A1")).toBe(true);
    expect(has("job in B1")).toBe(false);
    expect(has("job nowhere")).toBe(false);
    expect(selections[selections.length - 1]).toEqual({ kind: "group", id: "A" });
    expect(screen.queryByRole("button", { name: "All jobs" })).toBeNull();
  });

  it("'No project' shows the NULL jobs whatever project is active", async () => {
    await mountWithStored("A");
    await waitFor(() => expect(has("job in A")).toBe(true));
    fireEvent.click(screen.getByRole("button", { name: "No project" }));
    await waitFor(() => expect(titles()).toHaveLength(1));
    expect(has("job nowhere")).toBe(true);
    expect(selections[selections.length - 1]).toEqual({ kind: "ungrouped" });
  });

  it("a switch resets the selection to the new root; All projects → 'All jobs', every job", async () => {
    await mountWithStored("A");
    await waitFor(() => expect(has("job in A")).toBe(true));
    fireEvent.click(screen.getByRole("button", { name: "Step 1" })); // A › Step 1
    await act(async () => {
      fireEvent.change(switcher(), { target: { value: "B" } });
    });
    expect(selections[selections.length - 1]).toEqual({ kind: "group", id: "B" });
    expect(has("job in B1")).toBe(true);
    expect(has("job in A")).toBe(false);
    expect(invokeMock).toHaveBeenCalledWith("set_setting", { key: "active_project", value: "B" });
    await act(async () => {
      fireEvent.change(switcher(), { target: { value: "" } });
    });
    expect(selections[selections.length - 1]).toEqual({ kind: "all" });
    expect(titles()).toHaveLength(4);
    expect(invokeMock).toHaveBeenCalledWith("set_setting", { key: "active_project", value: "" });
  });

  it("all projects: today's behaviour — every job, 'All jobs' shown", async () => {
    await mountWithStored("");
    await waitFor(() => expect(titles()).toHaveLength(4));
    expect(screen.getByRole("button", { name: "All jobs" })).toBeTruthy();
  });
});

describe("JobsScreen — the stale fallback and a failed reload", () => {
  it("the active project moved under another group: all projects, '' written, the notice shown", async () => {
    groups = [A, A1, g("B", "Beta", "A1"), B1];
    await mountWithStored("B");
    await waitFor(() => expect(screen.getByRole("status").textContent).toContain("«Beta» is no longer a project"));
    expect(switcher().value).toBe("");
    expect(titles()).toHaveLength(4);
    expect(invokeMock).toHaveBeenCalledWith("set_setting", { key: "active_project", value: "" });
  });

  it("a failed reload after a good one keeps the project and its scope", async () => {
    await mountWithStored("A");
    await waitFor(() => expect(has("job in A")).toBe(true));
    failGroups = true;
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Refresh" }));
    });
    expect(useActiveProject.getState().active).toEqual({ status: "project", rootId: "A" });
    expect(switcher().value).toBe("A");
    expect(has("job in B1")).toBe(false);
    expect(invokeMock).not.toHaveBeenCalledWith("set_setting", expect.anything());
  });
});

describe("JobsScreen — Move…: a sub-group created before a failed move is shown (U1 LOW)", () => {
  it("the new group is in the sidebar tree without a reload", async () => {
    await mountWithStored("");
    await waitFor(() => expect(titles()).toHaveLength(4));
    failMove = true;
    const row = [...document.querySelectorAll(".jobs-table tbody tr")].find((r) => r.textContent?.includes("job in A1"))!;
    fireEvent.click(within(row as HTMLElement).getByTitle("Move to a group"));
    fireEvent.click(screen.getByRole("button", { name: "New sub-group in «Step 1»…" }));
    fireEvent.change(screen.getByLabelText("New sub-group name"), { target: { value: "a GOAT" } });
    const listCalls = () => invokeMock.mock.calls.filter(([c]) => c === "list_groups").length;
    const before = listCalls();
    await act(async () => {
      fireEvent.keyDown(screen.getByLabelText("New sub-group name"), { key: "Enter" });
    });
    expect(screen.getByText("Error: job vanished")).toBeTruthy();
    expect(listCalls()).toBe(before); // no reload happened…
    // …and the created group is in the tree all the same.
    expect(within(document.querySelector(".group-tree") as HTMLElement).getByRole("button", { name: "a GOAT" })).toBeTruthy();
  });
});

/** A promise the test resolves by hand. */
function later<T>() {
  let resolve!: (v: T) => void;
  const promise = new Promise<T>((r) => (resolve = r));
  return { promise, resolve };
}

describe("JobsScreen — overlapping reloads (verifier round 1, MED-1)", () => {
  it("a superseded load's answer never overwrites the newer jobs", async () => {
    await mountWithStored("");
    await waitFor(() => expect(titles()).toHaveLength(4));
    const old = later<Job[]>();
    holdJobs = old.promise; // L0 hangs
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Refresh" }));
    });
    jobsNow = [...jobs, job("jx", "job added later", null)];
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Refresh" })); // L1 answers at once
    });
    await waitFor(() => expect(has("job added later")).toBe(true));
    await act(async () => old.resolve(jobs)); // L0 answers last, with the older list
    expect(has("job added later")).toBe(true);
    expect(titles()).toHaveLength(5);
  });

  it("'＋ New project' while an older reload is in flight: the late old list does not stale the new project", async () => {
    await mountWithStored("A");
    await waitFor(() => expect(has("job in A")).toBe(true));
    const old = later<Group[]>();
    holdGroups = old.promise; // a job:status-like reload asks before the create commits
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Refresh" }));
    });
    groups = [...groups, g("new", "ISRIB", null)];
    fireEvent.click(screen.getByRole("button", { name: "＋ New project" }));
    fireEvent.change(screen.getByLabelText("New project name"), { target: { value: "ISRIB" } });
    await act(async () => {
      fireEvent.keyDown(screen.getByLabelText("New project name"), { key: "Enter" });
    });
    await waitFor(() => expect(useActiveProject.getState().active).toEqual({ status: "project", rootId: "new" }));
    await act(async () => old.resolve([A, A1, B, B1])); // the pre-create list answers last
    await new Promise((r) => setTimeout(r, 0));
    expect(useActiveProject.getState().active).toEqual({ status: "project", rootId: "new" });
    expect(useActiveProject.getState().notice).toBeNull();
    expect(screen.queryByRole("status")).toBeNull();
    expect(invokeMock).not.toHaveBeenCalledWith("set_setting", { key: "active_project", value: "" });
  });
});
