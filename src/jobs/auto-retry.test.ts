// The automatic retry's display helpers (ADR-024 o29 item 8): the stored decision line taken off
// verbatim, and when the links are read at all.
import { describe, expect, it } from "vitest";

import { hasRetryLinks, saysRetried, splitDecision } from "./auto-retry";

const LOST = "Lost: the server restarted while the job ran; its files were downloaded as evidence.";
const RETRIED = "Retried automatically as water (retry) (the server restarted since the job started).";
const NOT = "Not retried automatically: you cancelled it.";

describe("splitDecision", () => {
  it("takes the stored decision line off a lost job's message, verbatim", () => {
    expect(splitDecision({ status: "lost", error_message: `${LOST}\n${RETRIED}` })).toEqual({ rest: LOST, decision: RETRIED });
    expect(splitDecision({ status: "lost", error_message: `${LOST}\n${NOT}` })).toEqual({ rest: LOST, decision: NOT });
    expect(splitDecision({ status: "lost", error_message: NOT })).toEqual({ rest: null, decision: NOT });
  });

  // Verifier LOW-3: only the LAST line is the decision; a multi-line rest stays whole. NEGATIVE CONTROL
  // (`ctl:last_line`): `lastIndexOf` → `indexOf` → red.
  it("takes only the last line, keeping a multi-line rest whole", () => {
    expect(splitDecision({ status: "lost", error_message: `${LOST}\nline2\n${RETRIED}` })).toEqual({ rest: `${LOST}\nline2`, decision: RETRIED });
  });

  it("leaves every other message whole", () => {
    expect(splitDecision({ status: "lost", error_message: LOST })).toEqual({ rest: LOST, decision: null });
    expect(splitDecision({ status: "failed", error_message: `${LOST}\n${NOT}` })).toEqual({ rest: `${LOST}\n${NOT}`, decision: null });
    expect(splitDecision({ status: "lost", error_message: `${NOT}\nmore text` })).toEqual({ rest: `${NOT}\nmore text`, decision: null });
    expect(splitDecision({ status: "lost", error_message: null })).toEqual({ rest: null, decision: null });
  });

  it("tells a retried line from a refusal", () => {
    expect(saysRetried(RETRIED)).toBe(true);
    expect(saysRetried(NOT)).toBe(false);
  });
});

describe("hasRetryLinks", () => {
  it("reads the links only for a lost job or a retry", () => {
    expect(hasRetryLinks({ status: "lost", auto_retry: false, retry_of_job_id: null })).toBe(true);
    expect(hasRetryLinks({ status: "queued", auto_retry: true, retry_of_job_id: "x" })).toBe(true);
    expect(hasRetryLinks({ status: "parsed", auto_retry: false, retry_of_job_id: null })).toBe(false);
  });
});
