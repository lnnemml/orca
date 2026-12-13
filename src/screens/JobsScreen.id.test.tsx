// @vitest-environment jsdom
/**
 * W1-U at screen level: the Jobs table shows each job's short id (copy takes the full one), tells
 * identical visible titles apart by created time, and finds a job by an id prefix.
 *
 * Render correctness is Anton's live gate; these pin behaviour only.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";

import type { Job } from "../types";

const invokeMock = vi.fn<(cmd: string, args?: Record<string, unknown>) => Promise<unknown>>();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (cmd: string, args?: Record<string, unknown>) => invokeMock(cmd, args) }));

/** Every registered listener, by event, with its unlisten state. */
const listeners: { event: string; handler: (e: { payload: unknown }) => void; unlistened: boolean }[] = [];
/** When set, a `listen` registration waits for it: the listeners are "not attached yet". */
let hold: Promise<void> | null = null;
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (event: string, handler: (e: { payload: unknown }) => void) => {
    if (hold) await hold;
    const entry = { event, handler, unlistened: false };
    listeners.push(entry);
    return () => {
      entry.unlistened = true;
    };
  },
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ confirm: async () => true, message: async () => {}, open: async () => null }));

import { JobsScreen } from "./JobsScreen";

function job(over: Partial<Job> = {}): Job {
  return {
    id: "j1",
    title: "a job",
    input_content: "! HF",
    status: "draft",
    job_dir: null,
    energy: null,
    wall_time: null,
    error_message: null,
    created_at: "2026-11-23 10:00:00",
    started_at: null,
    completed_at: null,
    scene_json: null,
    scene_log_json: null,
    pathway_id: null,
    group_id: null,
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
    ...over,
  };
}

let rows: Job[] = [];
const onOpenDetail = vi.fn<(jobId: string, autoRun: boolean, runTarget?: string | null) => void>();

function mount() {
  return render(<JobsScreen onOpenDetail={onOpenDetail} queuePaused={false} selection={{ kind: "all" }} onSelectionChange={() => {}} />);
}

beforeEach(() => {
  rows = [];
  onOpenDetail.mockReset();
  hold = null;
  listeners.length = 0;
  invokeMock.mockReset();
  invokeMock.mockImplementation(async (cmd) => {
    if (cmd === "list_jobs") return rows;
    if (cmd === "list_groups") return [];
    if (cmd === "list_server_profiles") return [];
    if (cmd === "remote_job_state") return { seq: 0, state: null };
    return null;
  });
});
afterEach(cleanup);

const ID_A = "d316e31a-1111-4222-8333-444455556666";
const ID_B = "6bd3659a-aaaa-4bbb-8ccc-ddddeeeeffff";
const ID_C = "ed7ce005-1234-4234-8234-123412341234";

describe("JobsScreen: the job id", () => {
  it("shows the 8-character id beside each title", async () => {
    rows = [job({ id: ID_A, title: "TS C-C" }), job({ id: ID_B, title: "other" })];
    mount();
    await waitFor(() => expect(screen.getByText("TS C-C")).toBeTruthy());
    expect(screen.getByText("d316e31a").closest("tr")!.textContent).toContain("TS C-C");
    expect(screen.getByText("6bd3659a").closest("tr")!.textContent).toContain("other");
  });

  it("copying an id does not open the job", async () => {
    rows = [job({ id: ID_A, title: "TS C-C" })];
    Object.defineProperty(navigator, "clipboard", { value: { writeText: vi.fn().mockResolvedValue(undefined) }, configurable: true });
    mount();
    await waitFor(() => expect(screen.getByText("TS C-C")).toBeTruthy());
    fireEvent.click(screen.getByRole("button", { name: "Copy job id" }));
    expect(onOpenDetail).not.toHaveBeenCalled();
  });

  it("finds a job by an id prefix of 4 or more characters", async () => {
    rows = [job({ id: ID_A, title: "alpha" }), job({ id: ID_B, title: "beta" })];
    mount();
    await waitFor(() => expect(screen.getByText("alpha")).toBeTruthy());
    const box = screen.getByPlaceholderText("Search title, method or job id…");
    fireEvent.change(box, { target: { value: "6bd3" } });
    expect(screen.queryByText("alpha")).toBeNull();
    expect(screen.getByText("beta")).toBeTruthy();
  });
});

describe("JobsScreen: identical titles are told apart by created time", () => {
  it("shows the created time on rows that share a visible title, and only on them", async () => {
    rows = [
      job({ id: ID_A, title: "same", created_at: "2026-12-02 08:15:00" }),
      job({ id: ID_B, title: "same", created_at: "2026-12-02 09:40:00" }),
      job({ id: ID_C, title: "unique", created_at: "2026-12-02 10:00:00" }),
    ];
    mount();
    await waitFor(() => expect(screen.getByText("unique")).toBeTruthy());
    expect(document.querySelectorAll(".job-title-created")).toHaveLength(2);
    const unique = screen.getByText("unique").closest("tr")!;
    expect(unique.querySelector(".job-title-created")).toBeNull();
    const sameRows = screen.getAllByText("same").map((e) => e.closest("tr")!);
    expect(sameRows.every((r) => r.querySelector(".job-title-created") !== null)).toBe(true);
    // two different minutes shown (local time, so compare the two, not a clock literal)
    const shown = sameRows.map((r) => r.querySelector(".job-title-created")!.textContent);
    expect(shown[0]).not.toBe(shown[1]);
    expect(shown[0]).toMatch(/^\d{4}-\d{2}-\d{2} \d{2}:\d{2}$/);
  });

  it("a title that is unique among the VISIBLE rows is not annotated", async () => {
    rows = [
      job({ id: ID_A, title: "same", input_content: "! HF" }),
      job({ id: ID_B, title: "same", input_content: "! BP86" }),
      job({ id: ID_C, title: "other" }),
    ];
    mount();
    await waitFor(() => expect(screen.getByText("other")).toBeTruthy());
    expect(document.querySelectorAll(".job-title-created")).toHaveLength(2);
    const box = screen.getByPlaceholderText("Search title, method or job id…");
    fireEvent.change(box, { target: { value: "bp86" } }); // only one "same" is left in view
    expect(screen.getAllByText("same")).toHaveLength(1);
    expect(document.querySelectorAll(".job-title-created")).toHaveLength(0);
    fireEvent.change(box, { target: { value: "" } });
    expect(document.querySelectorAll(".job-title-created")).toHaveLength(2);
  });
});

describe("JobsScreen: arriving from a Create without a recorded source (ADR-031 §4)", () => {
  // CONTROL: start `notice` at null instead of `createdNotice` → red.
  it("shows the created job's one-line warning, and nothing without one", async () => {
    render(
      <JobsScreen
        onOpenDetail={onOpenDetail}
        queuePaused={false}
        selection={{ kind: "all" }}
        onSelectionChange={() => {}}
        createdNotice="створено без джерела: atom 1 (H) lies 1.0e-3 Å from `job:r`"
      />,
    );
    await waitFor(() => expect(screen.getByText("створено без джерела: atom 1 (H) lies 1.0e-3 Å from `job:r`")).toBeTruthy());
    cleanup();
    mount();
    await waitFor(() => expect(invokeMock.mock.calls.some(([cmd]) => cmd === "list_jobs")).toBe(true));
    expect(screen.queryByText(/створено без джерела/)).toBeNull();
  });
});
