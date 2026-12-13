import { describe, it, expect } from "vitest";
import type { Job } from "../types";
import { duplicateTitleRows, shortJobId, withoutSeconds } from "./job-id";

function job(id: string, title: string): Job {
  // Only `id` and `title` are read by these helpers; the rest is a cast-free minimal Job.
  return {
    id,
    title,
    input_content: "",
    status: "draft",
    job_dir: null,
    energy: null,
    wall_time: null,
    error_message: null,
    created_at: "2026-01-01 10:00:00",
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
  };
}

describe("shortJobId", () => {
  it("is the first 8 characters of the id", () => {
    expect(shortJobId("d316e31a-1111-4222-8333-444455556666")).toBe("d316e31a");
  });
  it("returns a shorter id whole", () => {
    expect(shortJobId("abc")).toBe("abc");
  });
});

describe("duplicateTitleRows — which rows get the created-time disambiguator", () => {
  it("flags every row of a title shared by two or more jobs, and only those", () => {
    const jobs = [job("1", "TS C–C"), job("2", "TS C–C"), job("3", "unique"), job("4", "TS C–C")];
    expect([...duplicateTitleRows(jobs)].sort()).toEqual(["1", "2", "4"]);
  });

  it("flags nothing when every title is distinct", () => {
    expect(duplicateTitleRows([job("1", "a"), job("2", "b")]).size).toBe(0);
  });

  it("treats titles that render identically as the same: outer and inner whitespace", () => {
    const jobs = [job("1", "TS  C–C"), job("2", " TS C–C ")];
    expect([...duplicateTitleRows(jobs)].sort()).toEqual(["1", "2"]);
  });

  it("treats a composed and a decomposed accent as the same title (NFC)", () => {
    const jobs = [job("1", "caf\u00e9"), job("2", "cafe\u0301")]; // é vs e + combining acute
    expect([...duplicateTitleRows(jobs)].sort()).toEqual(["1", "2"]);
  });

  it("is case-SENSITIVE: titles that differ only in case look different, so are not flagged", () => {
    expect(duplicateTitleRows([job("1", "TS"), job("2", "ts")]).size).toBe(0);
  });

  it("does not flag empty titles", () => {
    expect(duplicateTitleRows([job("1", ""), job("2", "  ")]).size).toBe(0);
  });

  it("works on the visible list: a title unique among the visible rows is not flagged", () => {
    const all = [job("1", "x"), job("2", "x")];
    expect(duplicateTitleRows(all.slice(0, 1)).size).toBe(0);
  });
});

describe("withoutSeconds", () => {
  it("drops the seconds of the local-time form", () => {
    expect(withoutSeconds("2026-12-06 10:20:30")).toBe("2026-12-06 10:20");
  });
  it("returns any other shape unchanged, never 'Invalid Date'", () => {
    expect(withoutSeconds("not a date")).toBe("not a date");
    expect(withoutSeconds("2026-12-06")).toBe("2026-12-06");
  });
});
