// @vitest-environment jsdom
/**
 * The job detail's automatic-retry card (ADR-024 o29 item 8): the stored decision line on its own, the
 * links only to partners that exist, and the honest failure. `invoke` is injected (`call`). How it
 * looks in WebKitGTK is Anton's live gate.
 */
import { afterEach, describe, expect, it } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";

import { AutoRetryCard } from "./AutoRetryCard";
import type { RetryLinks } from "./auto-retry";
import type { Invoke } from "./lineage";
import type { Job } from "../types";

afterEach(cleanup);

const LOST_TEXT = "Lost: the server restarted while the job ran; its files were downloaded as evidence.";
const RETRIED = "Retried automatically as water (retry) (the server restarted since the job started).";

type CardJob = Pick<Job, "id" | "status" | "error_message" | "auto_retry" | "retry_of_job_id">;
const lost = (decision: string): CardJob => ({ id: "L", status: "lost", error_message: `${LOST_TEXT}\n${decision}`, auto_retry: false, retry_of_job_id: null });
const retry: CardJob = { id: "R", status: "queued", error_message: null, auto_retry: true, retry_of_job_id: "L" };

function fake(answer: RetryLinks | Error) {
  const calls: { cmd: string; args?: Record<string, unknown> }[] = [];
  const call: Invoke = async <T,>(cmd: string, args?: Record<string, unknown>) => {
    calls.push({ cmd, args });
    if (answer instanceof Error) throw answer;
    return answer as T;
  };
  return { call, calls };
}

describe("AutoRetryCard on a lost job", () => {
  // NEGATIVE CONTROL (`ctl:decision_line`): render nothing for the decision (drop `{decision}`) → red.
  it("shows the stored decision line verbatim and links its retry", async () => {
    const f = fake({ retry_of: null, retried_as: { id: "R", title: "water (retry)" } });
    const opened: string[] = [];
    render(<AutoRetryCard job={lost(RETRIED)} onOpenJob={(id) => opened.push(id)} call={f.call} />);
    const link = await screen.findByTestId("auto-retry-retried-as");
    expect(screen.getByTestId("auto-retry-decision").textContent).toBe(`${RETRIED} — open water (retry)`);
    fireEvent.click(link);
    expect(opened).toEqual(["R"]);
    expect(f.calls).toEqual([{ cmd: "read_retry_links", args: { id: "L" } }]);
  });

  it("says the retry was deleted instead of linking to nothing", async () => {
    render(<AutoRetryCard job={lost(RETRIED)} onOpenJob={() => {}} call={fake({ retry_of: null, retried_as: null }).call} />);
    expect((await screen.findByTestId("auto-retry-gone")).textContent).toBe(" (the retry was deleted)");
    expect(screen.queryByTestId("auto-retry-retried-as")).toBeNull();
  });

  it("shows a refusal with no link", async () => {
    const f = fake({ retry_of: null, retried_as: null });
    render(<AutoRetryCard job={lost("Not retried automatically: you cancelled it.")} onOpenJob={() => {}} call={f.call} />);
    await waitFor(() => expect(f.calls.length).toBe(1));
    expect(screen.getByTestId("auto-retry-decision").textContent).toBe("Not retried automatically: you cancelled it.");
    expect(screen.queryByTestId("auto-retry-gone")).toBeNull();
  });

  it("says when the links cannot be read", async () => {
    render(<AutoRetryCard job={lost(RETRIED)} onOpenJob={() => {}} call={fake(new Error("db locked")).call} />);
    expect((await screen.findByTestId("auto-retry-error")).textContent).toContain("db locked");
  });
});

describe("AutoRetryCard on a retry", () => {
  it("links the original while it exists", async () => {
    const opened: string[] = [];
    render(<AutoRetryCard job={retry} onOpenJob={(id) => opened.push(id)} call={fake({ retry_of: { id: "L", title: "water" }, retried_as: null }).call} />);
    fireEvent.click(await screen.findByTestId("auto-retry-original"));
    expect(screen.getByTestId("auto-retry-of").textContent).toBe("Automatic retry of water");
    expect(opened).toEqual(["L"]);
  });

  // NEGATIVE CONTROL (`ctl:gone_original`): link from the stored `retry_of_job_id` when the read has
  // no original → a link to a gone job is rendered → red.
  it("says the original no longer exists, with no link", async () => {
    render(<AutoRetryCard job={retry} onOpenJob={() => {}} call={fake({ retry_of: null, retried_as: null }).call} />);
    expect((await screen.findByTestId("auto-retry-original-gone")).textContent).toBe("a job that no longer exists");
    expect(screen.queryByTestId("auto-retry-original")).toBeNull();
  });
});

describe("AutoRetryCard elsewhere", () => {
  it("reads nothing and shows nothing for a job with no retry links", async () => {
    const f = fake({ retry_of: null, retried_as: null });
    render(<AutoRetryCard job={{ id: "J", status: "parsed", error_message: null, auto_retry: false, retry_of_job_id: null }} onOpenJob={() => {}} call={f.call} />);
    expect(screen.queryByTestId("auto-retry")).toBeNull();
    expect(f.calls).toEqual([]);
  });
});
