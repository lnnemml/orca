// @vitest-environment jsdom
/**
 * Jobs "Move…" through the destination picker (ADR-030 §2): it opens on the job's current group,
 * a pick moves the job (`move_job`) without opening it, and "No group" moves it out.
 * Render correctness is Anton's live gate; these pin behaviour only.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";

import type { Group, Job } from "../types";

const invokeMock = vi.fn<(cmd: string, args?: Record<string, unknown>) => Promise<unknown>>();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (cmd: string, args?: Record<string, unknown>) => invokeMock(cmd, args) }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ confirm: async () => true, message: async () => {}, open: async () => null }));

import { JobsScreen } from "./JobsScreen";

const groups: Group[] = [
  { id: "e4", name: "Етап 4", parent_id: null, created_at: "" },
  { id: "k2", name: "Крок 2", parent_id: "e4", created_at: "" },
  { id: "sp", name: "b SP", parent_id: "k2", created_at: "" },
];
const row = { id: "j1", title: "TS C-C", input_content: "! HF", status: "draft", group_id: "k2", created_at: "2026-11-23 10:00:00", origin: "user" } as Job;

const onOpenDetail = vi.fn();
let calls: { cmd: string; args?: Record<string, unknown> }[];

beforeEach(() => {
  calls = [];
  onOpenDetail.mockReset();
  invokeMock.mockReset();
  invokeMock.mockImplementation(async (cmd, args) => {
    calls.push({ cmd, args });
    if (cmd === "list_jobs") return [row];
    if (cmd === "list_groups") return groups;
    if (cmd === "list_server_profiles") return [];
    if (cmd === "remote_job_state") return { seq: 0, state: null };
    return null;
  });
});
afterEach(cleanup);

async function openMove() {
  render(<JobsScreen onOpenDetail={onOpenDetail} queuePaused={false} selection={{ kind: "all" }} onSelectionChange={() => {}} />);
  await waitFor(() => expect(screen.getByText("TS C-C")).toBeTruthy());
  fireEvent.click(screen.getByTitle("Move to a group"));
}

describe("JobsScreen: Move… through the destination picker", () => {
  it("opens on the job's current group, shown as its path, with the sub-group warning", async () => {
    await openMove();
    expect(screen.getByRole("button", { name: "Move “TS C-C” to a group" }).textContent).toBe("Етап 4 › Крок 2");
    expect(screen.getByRole("note").textContent).toMatch(/1 sub-group/);
    expect(screen.getByRole("combobox", { name: "Search groups by path" })).toBeTruthy();
  });

  it("a picked row moves the job and does not open it", async () => {
    await openMove();
    await act(async () => {
      fireEvent.click(screen.getAllByRole("option").find((o) => o.textContent?.startsWith("Етап 4 › Крок 2 › b SP"))!);
    });
    expect(calls.find((c) => c.cmd === "move_job")?.args).toEqual({ jobId: "j1", groupId: "sp" });
    expect(onOpenDetail).not.toHaveBeenCalled();
  });

  it("No group moves the job out", async () => {
    await openMove();
    await act(async () => {
      fireEvent.click(screen.getByRole("option", { name: "No group" }));
    });
    expect(calls.find((c) => c.cmd === "move_job")?.args).toEqual({ jobId: "j1", groupId: null });
  });
});
