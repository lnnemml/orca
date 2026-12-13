import { useEffect, useState } from "react";

import type { Job } from "../types";
import type { Invoke } from "./lineage";
import { hasRetryLinks, readRetryLinks, saysRetried, splitDecision, type RetryLinks } from "./auto-retry";

type Read = { state: "loading" } | { state: "ok"; value: RetryLinks } | { state: "error"; message: string };

/**
 * The job detail's automatic-retry card (ADR-024 o29 item 8):
 * - a **lost** job shows its stored decision line on its own (`splitDecision`, verbatim) and, when its
 *   retry exists, a link to it; a line that says "Retried" whose retry is gone says the retry was
 *   deleted — never a link to nothing;
 * - an **automatic retry** shows "Automatic retry of <title>", the title a link to the original while
 *   it exists; once the original is gone it says so, with no link.
 *
 * The links are read once per job open (`read_retry_links`), and only for a job that can have them. A
 * failed read says so. The error banner above shows the rest of the message (`JobDetailScreen`).
 */
export function AutoRetryCard({
  job,
  onOpenJob,
  call,
}: {
  job: Pick<Job, "id" | "status" | "error_message" | "auto_retry" | "retry_of_job_id">;
  onOpenJob: (jobId: string) => void;
  /** `invoke`'s shape, injectable for tests; the real one by default. */
  call?: Invoke;
}) {
  const wanted = hasRetryLinks(job);
  const [links, setLinks] = useState<Read>({ state: "loading" });

  useEffect(() => {
    if (!wanted) return;
    let live = true;
    setLinks({ state: "loading" });
    readRetryLinks(job.id, call).then(
      (value) =>
        live &&
        // A reply that is not the links object is not "no links": say so.
        (value !== null && typeof value === "object"
          ? setLinks({ state: "ok", value })
          : setLinks({ state: "error", message: "unexpected reply (not the links)" })),
      (e) => live && setLinks({ state: "error", message: String(e) }),
    );
    return () => {
      live = false;
    };
    // `call` is a test seam, constant for a mounted card; a status change (a job turning lost) re-reads.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [job.id, job.status, wanted]);

  if (!wanted) return null;
  const { decision } = splitDecision(job);
  const isRetry = job.auto_retry || job.retry_of_job_id !== null;
  if (decision === null && !isRetry) return null;
  const value = links.state === "ok" ? links.value : null;

  const link = (id: string, title: string, testId: string) => (
    <button type="button" className="linkish" data-testid={testId} onClick={() => onOpenJob(id)}>
      {title}
    </button>
  );

  return (
    <div className="banner" data-testid="auto-retry" style={{ marginBottom: 10, fontSize: 13 }}>
      {decision !== null ? (
        <div data-testid="auto-retry-decision">
          {decision}
          {value?.retried_as ? <> — {link(value.retried_as.id, `open ${value.retried_as.title}`, "auto-retry-retried-as")}</> : null}
          {value && !value.retried_as && saysRetried(decision) ? (
            <span data-testid="auto-retry-gone"> (the retry was deleted)</span>
          ) : null}
        </div>
      ) : null}
      {isRetry ? (
        <div data-testid="auto-retry-of">
          Automatic retry of{" "}
          {value?.retry_of ? (
            link(value.retry_of.id, value.retry_of.title, "auto-retry-original")
          ) : value ? (
            <span data-testid="auto-retry-original-gone">a job that no longer exists</span>
          ) : (
            "…"
          )}
        </div>
      ) : null}
      {links.state === "error" ? (
        <div className="banner err" data-testid="auto-retry-error" style={{ marginTop: 6 }}>
          The retry links could not be read: {links.message}
        </div>
      ) : null}
    </div>
  );
}
