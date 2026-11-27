/**
 * A fan-out's children on its own page (ADR-024 o27.6, o27.12.3, o27.12.8): when a child is at rest,
 * how it reads, and whether the fan-out may be reset. Pure; the pages render them.
 *
 * A remote child's words come from the detail's own derivation, `remoteView` (o19) — never a
 * re-derivation — so the page and the detail can never disagree about "waiting for the slot", "not
 * on the server", "cancelling" or "lost".
 */

import type { Job, RemoteState } from "../types";
import { isLiveStatus, remoteView } from "./remote";

/** How a child that was created and never submitted reads. */
export const DRAFT_CHILD_LABEL = "not submitted (draft)";

/**
 * Whether a connectivity child is at rest, so polling may stop: `parsed`, `failed`, `cancelled`,
 * `lost` (o25.1, now that a child can be remote), `completed` with an `error_message` (ran, its
 * results would not parse — it rests there), and `draft` (o27.5: a refused or unsubmitted child).
 * A plain `completed` is on its way to `parsed`.
 */
export function isConnectivityChildTerminal(job: Pick<Job, "status" | "error_message"> | null | undefined): boolean {
  if (!job) return false;
  switch (job.status) {
    case "parsed":
    case "failed":
    case "cancelled":
    case "lost":
    case "draft":
      return true;
    case "completed":
      return job.error_message != null;
    default:
      return false;
  }
}

/**
 * A child's label: a draft reads {@link DRAFT_CHILD_LABEL}; a remote child still live (or with
 * corrupt coordinates) reads its `remoteView` badges, with "open the job to Retry" when the view
 * offers Retry submit; anything else reads its status.
 */
export function childLabel(job: Job, record: RemoteState | null | undefined): string {
  if (job.status === "draft") return DRAFT_CHILD_LABEL;
  const view = remoteView(job, record);
  if (view.kind !== "live" && view.kind !== "corrupt") return job.status;
  const labels = view.badges.map((b) => b.label);
  if (labels.length === 0) return job.status;
  const retry = view.actions.some((a) => a.action === "retry_submit");
  return `${labels.join(" · ")}${retry ? " — open the job to Retry" : ""}`;
}

/**
 * What the page knows of one child (o27.14.1): its row (`read`), nothing yet (`unread` — the first
 * poll has not answered), or that it no longer exists (`gone` — a `NotFound` read, e.g. a deleted draft).
 */
export type ChildRead<J = Pick<Job, "status">> = { kind: "read"; job: J } | { kind: "unread" } | { kind: "gone" };

/** Why Reset is refused (o27.12.8, o27.14.1). */
export const RESET_REFUSED_LIVE =
  "a child is still queued, running, waiting for the slot or cancelling — cancel it or let it finish first";
export const RESET_REFUSED_UNREAD = "a child's state is not read yet — try again in a moment";

/**
 * Whether the fan-out's children may be forgotten (Reset, o27.12.8, o27.14.1): never while one is
 * live — `queued` (a pending submit is `queued` too), `running` or `cancelling` — so a new run can
 * never create a third and fourth child while two are live; briefly not while one is not read yet; a
 * **gone** child allows it, so a deleted child can never trap the panel. Null when allowed, else the
 * reason.
 */
export function resetRefusal(children: readonly ChildRead[]): string | null {
  if (children.some((c) => c.kind === "read" && isLiveStatus(c.job.status))) return RESET_REFUSED_LIVE;
  if (children.some((c) => c.kind === "unread")) return RESET_REFUSED_UNREAD;
  return null;
}

/** {@link resetRefusal} as a predicate. */
export function resetAllowed(children: readonly ChildRead[]): boolean {
  return resetRefusal(children) === null;
}

/**
 * Whether a failed read says the row does not exist: Rust's `AppError::NotFound` crosses the IPC as
 * its Display text, `"not found: …"` (`error.rs`) — the only form it has on this side.
 */
export function isNotFound(e: unknown): boolean {
  return String(e).startsWith("not found: ");
}
