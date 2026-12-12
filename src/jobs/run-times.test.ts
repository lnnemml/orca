// The "Ran" line (ADR-024 o28 item 6). Pinned under a non-UTC zone (Europe/Kyiv: UTC+2 in December), so
// the shown times are a time-zone display while the duration — a difference of two UTC values — is not
// shifted. The zone is restored in `afterAll`, as in `src/format.test.ts`.
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { makeJob } from "./fanout-test-fixtures";
import { CLOCK_LABELS, formatRanLine, formatRunDuration, ranLine } from "./run-times";
import { isTerminalStatus } from "./status";
import type { JobStatus } from "../types";

let outerTz: string | undefined;
beforeAll(() => {
  outerTz = process.env.TZ;
  process.env.TZ = "Europe/Kyiv";
});
afterAll(() => {
  if (outerTz === undefined) delete process.env.TZ;
  else process.env.TZ = outerTz;
  expect(process.env.TZ).toBe(outerTz);
});
afterEach(() => {
  vi.useRealTimers();
});

/** A finished remote job whose run took 1 h 01 min 05 s on the server, finalised by the app 40 min later
 *  on the laptop's clock (2 min 24 s behind the server): every laptop time is deliberately unlike the pair. */
const FINISHED = makeJob({
  status: "parsed",
  created_at: "2026-12-11 07:00:00",
  started_at: "2026-12-11 08:30:00",
  completed_at: "2026-12-11 09:41:00",
  run_started_at: "2026-12-11 08:00:00",
  run_ended_at: "2026-12-11 09:01:05",
  run_clock: "server",
});

describe("ranLine", () => {
  it("runs under a zone that is not UTC", () => {
    expect(new Date("2026-12-11T08:00:00Z").getHours()).toBe(10);
  });

  // CONTROL (`ctl:ran_from_pair`): compute the duration from `completed_at` (or `started_at`) instead of
  // the pair → 1 h 41 min / 1 h 11 min, red.
  it("shows both ends and the duration computed from the pair only", () => {
    const line = ranLine(FINISHED);
    expect(line).toEqual({ start: "2026-12-11 10:00:00", end: "2026-12-11 11:01:05", durationS: 3665, clockLabel: "server clock" });
    expect(formatRanLine(line!)).toBe("ran 2026-12-11 10:00:00 → 2026-12-11 11:01:05 · 1h 01m 05s · server clock");
  });

  it("never reads the clock of this computer", () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2030-01-01T00:00:00Z"));
    expect(ranLine(FINISHED)?.durationS).toBe(3665);
    expect(ranLine({ ...FINISHED, run_ended_at: null })?.durationS).toBeNull();
  });

  it("says end unknown for a start alone", () => {
    const line = ranLine({ ...FINISHED, status: "cancelled", run_ended_at: null });
    expect(line).toEqual({ start: "2026-12-11 10:00:00", end: null, durationS: null, clockLabel: "server clock" });
    expect(formatRanLine(line!)).toBe("ran 2026-12-11 10:00:00 → end unknown · server clock");
  });

  it("names the laptop's clock as this computer's", () => {
    const line = ranLine({ ...FINISHED, run_clock: "laptop" });
    expect(line?.clockLabel).toBe("this computer's clock");
    expect(CLOCK_LABELS).toEqual({ server: "server clock", laptop: "this computer's clock" });
  });

  it("shows nothing without a pair, or with a clock it does not know", () => {
    expect(ranLine(makeJob({ status: "completed" }))).toBeNull();
    expect(ranLine({ ...FINISHED, run_clock: null })).toBeNull();
    expect(ranLine({ ...FINISHED, run_clock: "uni" as unknown as "server" })).toBeNull();
  });

  // CONTROL (`ctl:ran_running`): drop the terminal check (and show now − start for a running job) → a
  // line for a live job, red.
  it("shows nothing for a job that is not terminal, even with a start stored", () => {
    const live: JobStatus[] = ["draft", "queued", "running", "cancelling"];
    for (const status of live) {
      expect(ranLine({ ...FINISHED, status, run_ended_at: null }), status).toBeNull();
      expect(ranLine({ ...FINISHED, status }), status).toBeNull();
    }
  });
});

describe("formatRunDuration", () => {
  it("writes whole seconds as s, m s or h m s", () => {
    expect(formatRunDuration(0)).toBe("0s");
    expect(formatRunDuration(45)).toBe("45s");
    expect(formatRunDuration(725)).toBe("12m 05s");
    expect(formatRunDuration(3600)).toBe("1h 00m 00s");
    expect(formatRunDuration(11045)).toBe("3h 04m 05s");
    expect(formatRunDuration(100 * 3600 + 1)).toBe("100h 00m 01s");
  });
});

describe("isTerminalStatus", () => {
  it("is the Rust JobStatus::is_terminal", () => {
    const all: JobStatus[] = ["draft", "queued", "running", "cancelling", "completed", "parsed", "failed", "cancelled", "lost"];
    expect(all.filter(isTerminalStatus)).toEqual(["completed", "parsed", "failed", "cancelled", "lost"]);
  });
});
