// @vitest-environment jsdom
/**
 * The Jobs screen's delete confirmation counts (ADR-030 "Clarifications at U3", item 2): read from
 * `group_direct_counts` with every reload of the group list — the jobs AND the molecules filed
 * directly in the group — and a failed read says "any", never an invented 0.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";

import type { Group, GroupDirectCounts, Job } from "../types";

const invokeMock = vi.fn<(cmd: string, args?: Record<string, unknown>) => Promise<unknown>>();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (cmd: string, args?: Record<string, unknown>) => invokeMock(cmd, args) }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
const confirmMock = vi.fn(async (_text: string, _opts?: unknown) => false);
vi.mock("@tauri-apps/plugin-dialog", () => ({
  confirm: (text: string, opts?: unknown) => confirmMock(text, opts),
  message: async () => {},
  open: async () => null,
}));

import { JobsScreen } from "./JobsScreen";
import { resetActiveProjectForTests } from "../groups/active-project";

const groups: Group[] = [
  { id: "P", name: "Project", parent_id: null, created_at: "" },
  { id: "P1", name: "Step", parent_id: "P", created_at: "" },
];
const job = { id: "j1", title: "job in P", input_content: "! HF", status: "draft", group_id: "P", created_at: "2026-12-10 10:00:00", origin: "user" } as Job;
let counts: GroupDirectCounts[] | "fail";
let calls: string[];

beforeEach(() => {
  resetActiveProjectForTests();
  confirmMock.mockClear();
  counts = [
    { group_id: "P", jobs: 1, molecules: 2 },
    { group_id: "P1", jobs: 0, molecules: 0 },
  ];
  calls = [];
  invokeMock.mockReset();
  invokeMock.mockImplementation(async (cmd) => {
    calls.push(cmd);
    if (cmd === "list_jobs") return [job];
    if (cmd === "list_groups") return groups;
    if (cmd === "group_direct_counts") {
      if (counts === "fail") throw new Error("db locked");
      return counts;
    }
    if (cmd === "list_server_profiles") return [];
    if (cmd === "remote_job_state") return { seq: 0, state: null };
    return null;
  });
});
afterEach(cleanup);

async function deleteProject() {
  render(<JobsScreen onOpenDetail={() => {}} queuePaused={false} selection={{ kind: "all" }} onSelectionChange={() => {}} />);
  await waitFor(() => expect(screen.getByText("job in P")).toBeTruthy());
  const btn = screen.getByRole("button", { name: "Project" }).parentElement!.querySelector<HTMLElement>('[title="Delete project"]')!;
  await act(async () => {
    fireEvent.click(btn);
  });
}

describe("JobsScreen — the delete confirmation's counts come from group_direct_counts", () => {
  it("names the direct jobs AND molecules", async () => {
    await deleteProject();
    expect(calls).toContain("group_direct_counts");
    expect(confirmMock).toHaveBeenCalledWith(
      'Delete the project "Project"? Its 1 child group becomes a project: “Step”. ' +
        'The 1 job and 2 molecules filed directly in it go to "No project". Nothing is deleted.',
      { title: "Delete project", kind: "warning" },
    );
  });

  it("a failed read: 'any' for both kinds, and the job list still loads", async () => {
    counts = "fail";
    await deleteProject();
    expect(confirmMock).toHaveBeenCalledWith(
      'Delete the project "Project"? Its 1 child group becomes a project: “Step”. ' +
        'Any jobs and molecules filed directly in it go to "No project". Nothing is deleted.',
      { title: "Delete project", kind: "warning" },
    );
  });
});
