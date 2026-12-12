// @vitest-environment jsdom
/**
 * ADR-024 o28 item 6 at screen level: the job view's "Ran" line and the app's own times. Rendered whole
 * with `invoke` mocked, like `JobDetailScreen.claude.test.tsx`; the heavy children are stubs. How the
 * lines look is Anton's live gate; these pin what they say and when they appear.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen, waitFor } from "@testing-library/react";

import type { Job } from "../types";
import { makeJob } from "../jobs/fanout-test-fixtures";

const invokeMock = vi.fn<(cmd: string, args?: Record<string, unknown>) => Promise<unknown>>();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (cmd: string, args?: Record<string, unknown>) => invokeMock(cmd, args) }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ confirm: async () => true, message: async () => {}, open: async () => null }));
vi.mock("../viewer/MoleculeViewer", () => ({ MoleculeViewer: () => null }));
vi.mock("./OutputViewer", () => ({ OutputViewer: () => null }));
vi.mock("../convergence/ConvergenceDashboard", () => ({ ConvergenceDashboard: () => null }));

import { JobDetailScreen } from "./JobDetailScreen";

function answer(row: Job) {
  invokeMock.mockImplementation(async (cmd) => {
    switch (cmd) {
      case "get_job":
        return row;
      case "remote_job_state":
        return { seq: 0, state: null };
      case "read_job_output":
      case "read_job_convergence":
        return [];
      default:
        return null;
    }
  });
}

const view = (
  <JobDetailScreen
    jobId="j1"
    autoRun={false}
    runTarget={null}
    onBack={() => {}}
    onIterate={() => {}}
    onUseConformer={() => {}}
    onOpenJob={() => {}}
    onOpenAndRun={() => {}}
  />
);

const PAIR = { run_started_at: "2026-12-11 08:00:00", run_ended_at: "2026-12-11 09:01:05", run_clock: "server" } as const;

beforeEach(() => {
  invokeMock.mockReset();
});
afterEach(cleanup);

describe("JobDetailScreen: the Ran line (o28 item 6)", () => {
  // CONTROL (`ctl:ran_line_wired`): drop the line from the screen → red.
  it("shows the run of a finished job with its duration and clock", async () => {
    answer(makeJob({ status: "parsed", created_at: "2026-12-11 07:00:00", completed_at: "2026-12-11 09:41:00", ...PAIR }));
    render(view);
    const line = await screen.findByTestId("ran-line");
    expect(line.textContent).toMatch(/^ran .+ → .+ · 1h 01m 05s · server clock$/);
    expect(screen.getByTestId("app-times").textContent).toMatch(/^app: created /);
  });

  it("says end unknown for a start alone", async () => {
    answer(makeJob({ status: "lost", ...PAIR, run_ended_at: null }));
    render(view);
    expect((await screen.findByTestId("ran-line")).textContent).toMatch(/→ end unknown · server clock$/);
  });

  it("shows no Ran line without a pair", async () => {
    answer(makeJob({ status: "completed", completed_at: "2026-12-11 09:41:00" }));
    render(view);
    await waitFor(() => expect(screen.getByTestId("app-times")).toBeTruthy());
    expect(screen.queryByTestId("ran-line")).toBeNull();
  });

  it("shows no elapsed time for a running job; its Started line stays", async () => {
    answer(makeJob({ status: "running", started_at: "2026-12-11 08:30:00", ...PAIR, run_ended_at: null }));
    render(view);
    await waitFor(() => expect(screen.getByTestId("app-times").textContent).toContain("started "));
    expect(screen.queryByTestId("ran-line")).toBeNull();
  });
});
