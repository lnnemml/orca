/**
 * A job's real run (ADR-024 o28 item 6), as the job view's "Ran" line shows it.
 *
 * `run_started_at` / `run_ended_at` are both on the host `run_clock` names — `"server"` (the server's
 * clock: not this computer's, and it drifts) or `"laptop"`. So the duration is computed **only from the
 * pair**, never from `Date.now()` nor from `created_at` / `started_at` / `completed_at` (the app's own
 * events on the laptop's clock; Decision j). For the same reason a job that is not terminal shows no
 * line at all, even if a start were stored: "now − a server start" would cross clocks. Rust writes the
 * pair only at a terminal write, so this is a second line of defence, not the only one.
 *
 * The times are shown through `formatLaptopUtc`: that is a **time-zone** display of a UTC value (the
 * stored form is UTC on whichever clock), not a clock conversion — the label names the clock.
 */
import { formatLaptopUtc } from "../format";
import type { Job } from "../types";
import { isTerminalStatus } from "./status";

/** What the "Ran" line says. `end` and `durationS` are null for a start-only pair ("end unknown"). */
export interface RanLine {
  start: string;
  end: string | null;
  durationS: number | null;
  clockLabel: string;
}

/** The label of each clock a pair can be on. */
export const CLOCK_LABELS = { server: "server clock", laptop: "this computer's clock" } as const;

/** SQLite's `datetime(…)` form, exactly: `YYYY-MM-DD HH:MM:SS`. */
const SQLITE_DATETIME = /^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}$/;

/** Epoch milliseconds of a stored UTC value (parsed explicitly as UTC), or null. */
function utcMillis(ts: string): number | null {
  if (!SQLITE_DATETIME.test(ts)) return null;
  const ms = Date.parse(`${ts.replace(" ", "T")}Z`);
  return Number.isNaN(ms) ? null : ms;
}

/**
 * The "Ran" line of `job`, or null when there is none: the job is not terminal, has no pair, or its
 * clock is not one we know (honest-or-absent: never a guessed clock).
 */
export function ranLine(
  job: Pick<Job, "status" | "run_started_at" | "run_ended_at" | "run_clock">,
): RanLine | null {
  if (!isTerminalStatus(job.status)) return null;
  const start = job.run_started_at;
  const clock = job.run_clock;
  if (start == null || (clock !== "server" && clock !== "laptop")) return null;
  const clockLabel = CLOCK_LABELS[clock];
  const end = job.run_ended_at;
  if (end == null) return { start: formatLaptopUtc(start), end: null, durationS: null, clockLabel };
  const [a, b] = [utcMillis(start), utcMillis(end)];
  const durationS = a != null && b != null && b >= a ? Math.round((b - a) / 1000) : null;
  return { start: formatLaptopUtc(start), end: formatLaptopUtc(end), durationS, clockLabel };
}

/** Whole seconds as `45s`, `12m 05s` or `3h 04m 05s`. */
export function formatRunDuration(seconds: number): string {
  const two = (n: number) => String(n).padStart(2, "0");
  const h = Math.floor(seconds / 3600);
  const m = Math.floor((seconds % 3600) / 60);
  const s = seconds % 60;
  if (h > 0) return `${h}h ${two(m)}m ${two(s)}s`;
  if (m > 0) return `${m}m ${two(s)}s`;
  return `${s}s`;
}

/** The line as text: `ran <start> → <end> · <duration> · <clock>`, or `ran <start> → end unknown · <clock>`. */
export function formatRanLine(line: RanLine): string {
  if (line.end == null) return `ran ${line.start} → end unknown · ${line.clockLabel}`;
  const duration = line.durationS == null ? "" : ` · ${formatRunDuration(line.durationS)}`;
  return `ran ${line.start} → ${line.end}${duration} · ${line.clockLabel}`;
}
