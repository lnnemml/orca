// @vitest-environment jsdom
/**
 * Settings → Results parser, rendered with `invoke` and `listen` mocked (live gate 2026-12-05):
 * the progress handler does no IPC, and a rejected `listen` lands in the error banner without
 * leaving the run "busy".
 */
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";

import type { ReparseOutcome, ReparseProgress, StaleScan } from "../types";

const invokeMock = vi.fn<(cmd: string, args?: Record<string, unknown>) => Promise<unknown>>();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (cmd: string, args?: Record<string, unknown>) => invokeMock(cmd, args) }));

type Handler = (e: { payload: ReparseProgress }) => void;
const listenMock = vi.fn<(name: string, handler: Handler) => Promise<() => void>>();
vi.mock("@tauri-apps/api/event", () => ({ listen: (name: string, handler: Handler) => listenMock(name, handler) }));

import { ReparseSection } from "./ReparseSection";

const SCAN: StaleScan = {
  parser_version: 7,
  jobs: [{ job_id: "a", title: "ethane", status: "parsed", reason: "old_parser_version", stored_parser_version: 6, error_message: null, dir_present: true }],
};
const OUTCOME: ReparseOutcome = { job_id: "a", title: "ethane", old_status: "parsed", new_status: "parsed", result: "parsed", error: null };

afterEach(() => {
  cleanup();
  invokeMock.mockReset();
  listenMock.mockReset();
});

async function checkThenRun() {
  render(<ReparseSection />);
  fireEvent.click(screen.getByText("Check for stale results"));
  const run = await screen.findByText("Re-parse 1 job");
  fireEvent.click(run);
  return run;
}

describe("ReparseSection", () => {
  it("a rejected listen shows the error and does not leave the run busy", async () => {
    invokeMock.mockImplementation(async (cmd) => (cmd === "list_stale_parse_jobs" ? SCAN : OUTCOME));
    listenMock.mockRejectedValue(new Error("event bridge down"));
    const run = await checkThenRun();
    expect(await screen.findByText("Error: event bridge down")).toBeTruthy();
    await waitFor(() => expect((run as HTMLButtonElement).disabled).toBe(false));
    expect(invokeMock).not.toHaveBeenCalledWith("reparse_stale_jobs", undefined);
  });

  it("progress events only update the line — no IPC per event — and the listener is dropped after", async () => {
    let handler: Handler | null = null;
    const unlisten = vi.fn();
    listenMock.mockImplementation(async (_name, h) => {
      handler = h;
      return unlisten;
    });
    let finish: (v: ReparseOutcome[]) => void = () => {};
    invokeMock.mockImplementation((cmd) =>
      cmd === "list_stale_parse_jobs" ? Promise.resolve(SCAN) : new Promise<ReparseOutcome[]>((r) => (finish = r)),
    );
    await checkThenRun();
    await waitFor(() => expect(handler).not.toBeNull());
    expect(listenMock).toHaveBeenCalledWith("reparse:progress", expect.any(Function));
    const calls = invokeMock.mock.calls.length;
    for (let k = 1; k <= 50; k++) handler!({ payload: { done: k, total: 50, job_id: "a", title: "ethane" } });
    expect(await screen.findByText("Re-parsing 50 of 50: ethane")).toBeTruthy();
    expect(invokeMock.mock.calls.length).toBe(calls);
    finish([OUTCOME]);
    expect(await screen.findByText("This run: 1 job — 1 parsed.")).toBeTruthy();
    expect(unlisten).toHaveBeenCalledTimes(1);
  });
});
