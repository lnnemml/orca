// @vitest-environment jsdom
/**
 * ADR-024 o29 item 8 at screen level: a lost job's stored decision line leaves the error banner for the
 * retry card, with the link to its retry. Rendered whole with `invoke` mocked, like the Ran-line test;
 * the heavy children are stubs. How it looks is Anton's live gate.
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
      case "read_retry_links":
        return { retry_of: null, retried_as: { id: "R", title: "water (retry)" } };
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

const LOST = "Lost: the server restarted while the job ran; its files were downloaded as evidence.";
const RETRIED = "Retried automatically as water (retry) (the server restarted since the job started).";

beforeEach(() => {
  invokeMock.mockReset();
});
afterEach(cleanup);

describe("JobDetailScreen: the automatic retry (o29 item 8)", () => {
  // NEGATIVE CONTROL (`ctl:banner_split`): the banner back to the whole `error_message` → the decision
  // line shows twice → red.
  it("moves the decision line from the error banner to the retry card", async () => {
    answer(makeJob({ status: "lost", error_message: `${LOST}\n${RETRIED}` }));
    render(view);
    await screen.findByTestId("auto-retry-retried-as");
    expect(screen.getByTestId("job-error").textContent).toBe(LOST);
    expect(screen.getByTestId("auto-retry-decision").textContent).toBe(`${RETRIED} — open water (retry)`);
    await waitFor(() => expect(invokeMock).toHaveBeenCalledWith("read_retry_links", { id: "j1" }));
  });

  it("keeps a failed job's whole message in the banner and reads no links", async () => {
    answer(makeJob({ status: "failed", error_message: `${LOST}\n${RETRIED}` }));
    render(view);
    await waitFor(() => expect(screen.getByTestId("job-error").textContent).toBe(`${LOST}\n${RETRIED}`));
    expect(screen.queryByTestId("auto-retry")).toBeNull();
    expect(invokeMock).not.toHaveBeenCalledWith("read_retry_links", expect.anything());
  });
});
