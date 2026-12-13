/**
 * The automatic retry of a job lost to a server restart, as the job detail shows it (ADR-024 o29
 * item 8). Rust decides and stores everything; this module only reads it.
 *
 * - **The decision line** is stored by Rust at the end of the lost job's `error_message`, after a
 *   newline: "Retried automatically as <title> (the server restarted since the job started)." or "Not
 *   retried automatically: <reason>." (`poller::retry::decision_line`). `splitDecision` takes it off as
 *   its own line, **verbatim** — it never re-derives or rewords it.
 * - **The links** come from `read_retry_links` (`commands::jobs::retry_links_conn`): each partner only
 *   while that job exists — the stored `retry_of_job_id` has no FK, so a deleted original is never
 *   linked from its stale id.
 */
import { invoke } from "@tauri-apps/api/core";

import type { Job } from "../types";
import type { Invoke } from "./lineage";

/** The two openings Rust writes the decision line with. */
export const RETRIED_PREFIX = "Retried automatically as ";
export const NOT_RETRIED_PREFIX = "Not retried automatically: ";

/** A lost job's `error_message`, split: the text before the decision line, and the line itself. */
export interface SplitDecision {
  /** Everything before the decision line; null when nothing is left. */
  rest: string | null;
  /** The stored decision line, verbatim; null when the message carries none. */
  decision: string | null;
}

/**
 * Take the stored decision line off the end of a `lost` job's message. Only the **last** line is
 * considered, and only if it opens with one of Rust's two prefixes; anything else — another status,
 * no line, a line elsewhere — leaves the message whole.
 */
export function splitDecision(job: Pick<Job, "status" | "error_message">): SplitDecision {
  const message = job.error_message;
  if (job.status !== "lost" || message == null) return { rest: message, decision: null };
  const at = message.lastIndexOf("\n");
  const last = at === -1 ? message : message.slice(at + 1);
  if (!last.startsWith(RETRIED_PREFIX) && !last.startsWith(NOT_RETRIED_PREFIX)) return { rest: message, decision: null };
  const rest = at === -1 ? "" : message.slice(0, at);
  return { rest: rest === "" ? null : rest, decision: last };
}

/** Whether the stored line says the job was retried (so a missing retry means it was deleted). */
export function saysRetried(decision: string): boolean {
  return decision.startsWith(RETRIED_PREFIX);
}

/** Mirrors `commands::jobs::RetryPartner`. */
export interface RetryPartner {
  id: string;
  title: string;
}

/** Mirrors `commands::jobs::RetryLinks`: each partner only while that job exists. */
export interface RetryLinks {
  retry_of: RetryPartner | null;
  retried_as: RetryPartner | null;
}

/** Whether the job detail reads the links at all: a `lost` job (it may have a retry) or a retry. */
export function hasRetryLinks(job: Pick<Job, "status" | "auto_retry" | "retry_of_job_id">): boolean {
  return job.status === "lost" || job.auto_retry || job.retry_of_job_id !== null;
}

/** `read_retry_links`: the job's automatic-retry partners, read-only. */
export function readRetryLinks(jobId: string, call: Invoke = invoke): Promise<RetryLinks> {
  return call<RetryLinks>("read_retry_links", { id: jobId });
}
