/**
 * What the Jobs screen and the job detail draw for Claude's jobs (ADR-027 M4 amendment, items 6 and
 * 8): the badge, a PROPOSED job's reasons, and the disabled "Claude is submitting" in Run's place.
 * Each only arranges what `claude.ts` decides; none reads `origin`, `mcp_state` or `mcp_reasons`
 * itself, and none can throw on malformed reasons (`parseJobReasons` never does).
 */
import type { Job } from "../types";
import type { RunSlot, RunTargetOption } from "./remote";
import { CLAUDE_BADGE, firstReason, isClaudeJob, reasonsList, SUBMITTING_LABEL } from "./claude";

/** "Claude" for a job Claude created (`origin = 'mcp'`); nothing for any other job. */
export function ClaudeBadge({ job }: { job: Pick<Job, "origin"> }) {
  if (!isClaudeJob(job)) return null;
  return (
    <span className="badge tone-info claude-badge" title="Created by Claude over MCP" data-testid="claude-badge">
      {CLAUDE_BADGE}
    </span>
  );
}

/** A PROPOSED job's first reason, one line, under its status in the Jobs table; nothing otherwise. */
export function RowReason({ job }: { job: Job }) {
  const text = firstReason(job);
  if (text === null) return null;
  return (
    <div className="muted claude-reason" data-testid="claude-reason" title="Why Claude's draft was not submitted">
      {text}
    </div>
  );
}

/** A PROPOSED job's whole list of reasons (or the unreadable text) in its detail; nothing otherwise. */
export function DetailReasons({ job }: { job: Job }) {
  const list = reasonsList(job);
  if (list === null) return null;
  return (
    <div className="banner warn" style={{ marginBottom: 10 }} data-testid="proposed-reasons">
      <div>Claude proposed this job but did not submit it. Why:</div>
      {list.kind === "read" ? (
        <ul style={{ margin: "4px 0 0 18px", padding: 0 }}>
          {list.lines.map((line, i) => (
            <li key={i}>{line}</li>
          ))}
        </ul>
      ) : (
        <div className="mono" style={{ marginTop: 4, whiteSpace: "pre-wrap", wordBreak: "break-all" }}>
          {list.text}
        </div>
      )}
    </div>
  );
}

/**
 * The muted note that stands where Delete would, on a row `rowActions` answers `delete_held` for: a
 * terminal job a crash left with `mcp_state` set. No button; the title says how it ends.
 */
export function DeleteHeldNote() {
  return (
    <span
      className="muted"
      title="Claude's create_job still holds this job, so it cannot be deleted yet. It can be deleted once Claude's create_job ends, or once MCP is on and reconciles it."
      data-testid="delete-held"
    >
      held by Claude
    </span>
  );
}

/** Run's replacement while Claude is submitting the draft: disabled, no click. */
export function SubmittingButton() {
  return (
    <button className="btn btn-sm" disabled title="Claude's create_job is still submitting this draft" data-testid="claude-submitting">
      {SUBMITTING_LABEL}
    </button>
  );
}

/**
 * A draft's Run on the Jobs row, as `runSlot` decided it (ADR-027 M4c amendment, item 3): a Run
 * button (`run`), a disabled Run that carries Rust's reason (`disabled`), or a muted note and no Run
 * (`note`: a Claude draft that cannot be run). `submitting` and `none` draw nothing here: the row
 * draws "Claude is submitting" through `rowActions` and a non-draft has no Run. Clicking Run hands
 * the slot's own target on, never a value of its own.
 */
export function DraftRunSlot({ slot, onRun }: { slot: RunSlot; onRun: (target: string | null) => void }) {
  switch (slot.kind) {
    case "run":
      return (
        <button
          className="btn btn-primary btn-sm"
          data-testid="draft-run"
          onClick={(e) => {
            e.stopPropagation();
            onRun(slot.target);
          }}
        >
          {slot.label}
        </button>
      );
    case "disabled":
      return (
        // A click on the disabled button or its reason does not open the row (as `SubmittingButton`'s).
        <span className="row" style={{ gap: 8 }} onClick={(e) => e.stopPropagation()}>
          <button className="btn btn-primary btn-sm" disabled title={slot.reason} data-testid="draft-run-disabled">
            {slot.label}
          </button>
          <span className="muted" data-testid="draft-run-reason">
            {slot.reason}
          </span>
        </span>
      );
    case "note":
      return (
        <span className="muted" title="Claude's draft cannot be run" data-testid="draft-run-note">
          {slot.text}
        </span>
      );
    case "submitting":
    case "none":
      return null;
    default: {
      const unhandled: never = slot;
      return unhandled;
    }
  }
}

/** The select's resting text. It is the placeholder option's label, so the control reads as a button. */
export const CHANGE_TARGET_LABEL = "Change target…";

/**
 * "Change target…" next to a Claude draft's Run (ADR-027 M4d amendment, item 7): a select that rests on
 * its label and lists `options` — the run targets `retargetOptions` returned, which the caller decides
 * and passes whole. This draws a list and reports the pick; it decides nothing about eligibility, and
 * it never offers a target of its own. Choosing hands the option's own `target` on (`null` = this
 * machine, as `submit_job`'s `target`; never the text "local"), then the select rests on its label
 * again, so the row shows no stale choice: the target in force is the Run slot's, read from the job.
 * Not drawn when `options` is empty. No combined "retarget and run": Run stays a separate click, after
 * the new memory verdict is on the row.
 */
export function RetargetSelect({
  options,
  busy,
  onPick,
}: {
  options: readonly RunTargetOption[];
  /** A retarget is in flight (on any row: the screen runs one at a time): the select is disabled meanwhile. */
  busy: boolean;
  onPick: (target: string | null) => void;
}) {
  if (options.length === 0) return null;
  return (
    <select
      className="select"
      data-testid="retarget-select"
      aria-label={CHANGE_TARGET_LABEL}
      title="Move this draft to another run target; its %maxcore is re-fitted for it"
      value=""
      disabled={busy}
      onClick={(e) => e.stopPropagation()}
      onChange={(e) => {
        // The option's index, so Local (`target: null`) needs no value of its own.
        const picked = options[Number(e.currentTarget.value)];
        if (picked !== undefined) onPick(picked.target);
      }}
    >
      <option value="" disabled>
        {CHANGE_TARGET_LABEL}
      </option>
      {options.map((o, i) => (
        <option key={o.target ?? ""} value={String(i)}>
          {o.label}
        </option>
      ))}
    </select>
  );
}
