/**
 * The SI run of this window — an SI export, a code import, or the re-parse the "For SI…" dialog
 * started — held in a small Zustand store, so it outlives the dialog (ADR-021 B12 amendment, Part B
 * additions). Closing the dialog never cancels a run (an `invoke` cannot be cancelled, and the
 * backend command runs on its own task); reopening it shows the run as busy until it ends, and the
 * outcome when it has.
 *
 * The **backend** is what enforces one SI run at a time (`claim_si_run`, the shared flag): this store
 * only keeps this window from offering a second start. After a webview reload the store is empty
 * while a backend run may still hold the flag — then the next start is refused by the backend with
 * `SI_RUN_REFUSAL`, shown verbatim; no command exists to ask for the flag (none is needed).
 */
import { message } from "@tauri-apps/plugin-dialog";
import { create } from "zustand";

import { SI_RUN_REFUSAL } from "./si-dialog";

/** What runs. */
export type SiRunKind = "export" | "import" | "reparse";

/** The outcome of the last export or real import of a group: the text shown, verbatim on failure. */
export interface SiOutcome {
  groupId: string;
  ok: boolean;
  text: string;
}

interface SiRunStore {
  running: { kind: SiRunKind; groupId: string } | null;
  last: SiOutcome | null;
  /** How many "For SI…" dialogs are open: with none, an outcome is shown in a native message. */
  openDialogs: number;
  dialogOpened: () => void;
  dialogClosed: () => void;
  clearLast: () => void;
}

export const useSiRun = create<SiRunStore>((set) => ({
  running: null,
  last: null,
  openDialogs: 0,
  dialogOpened: () => set((s) => ({ openDialogs: s.openDialogs + 1 })),
  dialogClosed: () => set((s) => ({ openDialogs: Math.max(0, s.openDialogs - 1) })),
  clearLast: () => set({ last: null }),
}));

/** The busy line of a running kind. */
export function runningText(kind: SiRunKind): string {
  switch (kind) {
    case "export":
      return "An SI export is running. Closing this dialog does not cancel it.";
    case "import":
      return "A code import is running.";
    case "reparse":
      return "The re-parse started here is running.";
  }
}

/**
 * Run `task` as this window's SI run of `groupId`. Refused when one is already running here: the
 * refusal (`SI_RUN_REFUSAL`, the backend's own wording) is recorded as `last` — the shape a backend
 * refusal gets, shown by the dialog — and thrown; the run already going is left untouched.
 * With `describe`, its outcome — `describe(result)`, or the error verbatim — is recorded as `last`
 * and, when no dialog is open to show it, put in a native message; without (a dry run, a re-parse)
 * only the error is recorded. Resolves with the result or rethrows the error.
 */
export async function runSi<T>(kind: SiRunKind, groupId: string, task: () => Promise<T>, describe?: (r: T) => string): Promise<T> {
  if (useSiRun.getState().running !== null) {
    useSiRun.setState({ last: { groupId, ok: false, text: SI_RUN_REFUSAL } });
    throw new Error(SI_RUN_REFUSAL);
  }
  useSiRun.setState({ running: { kind, groupId } });
  let outcome: SiOutcome | null = null;
  try {
    const result = await task();
    if (describe) outcome = { groupId, ok: true, text: describe(result) };
    return result;
  } catch (e) {
    outcome = { groupId, ok: false, text: String(e) };
    throw e;
  } finally {
    useSiRun.setState({ running: null, ...(outcome ? { last: outcome } : {}) });
    if (outcome && kind !== "reparse" && useSiRun.getState().openDialogs === 0) {
      void message(outcome.text, { title: outcome.ok ? "SI export" : "SI export failed", kind: outcome.ok ? "info" : "error" });
    }
  }
}
