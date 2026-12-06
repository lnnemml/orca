//! The job id as the researcher sees it (W1-U, C2/C4). Pure — no React, no `invoke`.
//!
//! The orchestrator, the log and the briefs name a job by its id (`d316e31a…`); the Jobs list and the
//! job detail header show the same short form and copy the FULL id, so a reference from the wiki can be
//! found by eye or by search.

import type { Job } from "../types";

/** Characters of the id shown in the UI (and the length of the references in the wiki / log). */
export const SHORT_JOB_ID_LENGTH = 8;

/**
 * The short id shown beside a title: the first {@link SHORT_JOB_ID_LENGTH} characters of the id
 * (a UUID — its first 8 characters are hex, before the first dash). An id shorter than that is
 * returned whole; the full id is what the copy action puts on the clipboard, never this.
 */
export function shortJobId(id: string): string {
  return id.slice(0, SHORT_JOB_ID_LENGTH);
}

/**
 * The comparison key of a title for "do these two rows look the same?": NFC-normalised, outer
 * whitespace trimmed and inner whitespace runs collapsed (the browser collapses them too, so such
 * titles render identically). **Case-SENSITIVE**: `TS` and `ts` look different in the list, so they
 * are already told apart and are not flagged.
 */
function titleKey(title: string): string {
  return title.normalize("NFC").trim().replace(/\s+/g, " ");
}

/**
 * The ids of the rows that need the created-time disambiguator: every job whose title (by
 * {@link titleKey}) is shared with at least one OTHER job in `jobs`. Pass the VISIBLE list, so a
 * title that is unique among the visible rows is not annotated just because a filtered-out job
 * shares it. A row with an empty title is not flagged (nothing to confuse).
 */
export function duplicateTitleRows(jobs: readonly Job[]): Set<string> {
  const idsByKey = new Map<string, string[]>();
  for (const job of jobs) {
    const key = titleKey(job.title);
    if (key === "") continue;
    const ids = idsByKey.get(key);
    if (ids) ids.push(job.id);
    else idsByKey.set(key, [job.id]);
  }
  const out = new Set<string>();
  for (const ids of idsByKey.values()) {
    if (ids.length >= 2) for (const id of ids) out.add(id);
  }
  return out;
}

/**
 * A local timestamp in `formatLaptopUtc`'s form (`YYYY-MM-DD HH:MM:SS`) to the minute,
 * `YYYY-MM-DD HH:MM`. Any other shape (`formatLaptopUtc` returns an unparseable value raw) is
 * returned unchanged — never "Invalid Date". The screens call it on `formatLaptopUtc(created_at)`,
 * so the stored UTC time is converted in one place.
 */
export function withoutSeconds(local: string): string {
  return /^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}$/.test(local) ? local.slice(0, 16) : local;
}
