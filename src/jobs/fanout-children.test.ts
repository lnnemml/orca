import { describe, expect, it } from "vitest";

import {
  childLabel,
  DRAFT_CHILD_LABEL,
  isConnectivityChildTerminal,
  RESET_REFUSED_LIVE,
  RESET_REFUSED_UNREAD,
  resetAllowed,
  resetRefusal,
} from "./fanout-children";
import { makeJob, makeRecord, UNI_COORDS } from "./fanout-test-fixtures";
import type { JobStatus } from "../types";

describe("isConnectivityChildTerminal (o27.6)", () => {
  // CONTROL: remove `lost` (or `draft`, or the `completed` + error case) → that row goes red.
  it("rests on parsed, failed, cancelled, lost, draft, and completed with an error", () => {
    const rests: [JobStatus, string | null][] = [
      ["parsed", null],
      ["failed", "exit 1"],
      ["cancelled", null],
      ["lost", "interrupted without an exit code"],
      ["draft", null],
      ["completed", "results would not parse"],
    ];
    for (const [status, error_message] of rests) {
      expect(isConnectivityChildTerminal(makeJob({ status, error_message })), status).toBe(true);
    }
  });

  it("keeps polling a live child, a plain completed (on its way to parsed), and one not read yet", () => {
    for (const status of ["queued", "running", "cancelling", "completed"] as JobStatus[]) {
      expect(isConnectivityChildTerminal(makeJob({ status })), status).toBe(false);
    }
    expect(isConnectivityChildTerminal(null)).toBe(false);
    expect(isConnectivityChildTerminal(undefined)).toBe(false);
  });
});

describe("childLabel: the detail's own remote view, never re-derived (o27.6, o27.12.3)", () => {
  const remote = (status: JobStatus, over = {}) => makeJob({ status, backend_id: "uni", ...UNI_COORDS, ...over });

  it("a draft reads 'not submitted (draft)'", () => {
    expect(childLabel(makeJob({ status: "draft" }), null)).toBe(DRAFT_CHILD_LABEL);
    expect(DRAFT_CHILD_LABEL).toBe("not submitted (draft)");
  });

  it("a remote child not on the server reads so, and points to Retry in its detail", () => {
    const record = makeRecord({ known: { kind: "labelled", detail: "not_on_server" } });
    expect(childLabel(remote("queued"), record)).toBe("Not on the server — open the job to Retry");
  });

  it("a remote child waiting for the slot reads its pending badge, without Retry", () => {
    const label = childLabel(remote("queued", { submit_pending_since: "2026-11-26 09:00:00" }), makeRecord());
    expect(label).toMatch(/^Waiting for the slot since /);
    expect(label).not.toContain("Retry");
  });

  it("a remote child the server reports reads the server's word; a lost one reads lost", () => {
    expect(childLabel(remote("running"), makeRecord({ known: { kind: "shown", detail: { outcome: "running" } } }))).toBe("Server: running");
    expect(childLabel(remote("lost"), makeRecord())).toBe("lost");
  });

  it("a local child reads its status", () => {
    expect(childLabel(makeJob({ status: "running" }), null)).toBe("running");
  });
});

describe("resetRefusal (o27.12.8, o27.14.1)", () => {
  const read = (status: JobStatus, over = {}) => ({ kind: "read", job: makeJob({ status, ...over }) }) as const;
  const UNREAD = { kind: "unread" } as const;
  const GONE = { kind: "gone" } as const;

  // CONTROL: allow Reset regardless (drop the live check) → the live cases go red.
  it("refuses while a child is queued, running, waiting for the slot or cancelling", () => {
    for (const status of ["queued", "running", "cancelling"] as JobStatus[]) {
      expect(resetRefusal([read("parsed"), read(status)]), status).toBe(RESET_REFUSED_LIVE);
    }
    const pending = read("queued", { submit_pending_since: "2026-11-26 09:00:00" });
    expect(resetAllowed([pending, read("draft")])).toBe(false);
    expect(resetRefusal([read("running"), GONE]), "a live sibling still refuses").toBe(RESET_REFUSED_LIVE);
  });

  // CONTROL (F1): read `gone` as not read yet → the deleted-child case is refused → red.
  it("refuses briefly while a child is not read yet; a gone (deleted) child allows Reset", () => {
    expect(resetRefusal([read("parsed"), UNREAD])).toBe(RESET_REFUSED_UNREAD);
    expect(resetRefusal([read("parsed"), GONE]), "a deleted draft never traps the panel").toBeNull();
    expect(resetRefusal([GONE, GONE])).toBeNull();
    expect(resetRefusal([read("parsed"), read("draft")])).toBeNull();
    expect(resetAllowed([read("failed"), read("lost")])).toBe(true);
  });
});
