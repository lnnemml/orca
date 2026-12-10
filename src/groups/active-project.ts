//! The active project — one app-level state (ADR-030 §1, unit U2 Part B).
//!
//! A thin Zustand store over the pure cores of `projects.ts`. It holds the raw `settings` value
//! (`active_project`: a root group id, or `""` for all projects), the last group list that loaded
//! **successfully**, and what the one resolves to against the other. Three timings must never wipe
//! or fake the setting:
//!
//! - (a) the settings read answers **after** a group list loaded → the stored id is judged against
//!   that list (`load` re-resolves against `list`);
//! - (b) the user switches project **before** the settings read answers → the read is discarded
//!   (`rev`, bumped by every `setActive`);
//! - (c) a group reload **fails** → nothing changes (`revalidate` ignores `ok: false`): an unloaded
//!   list is never a verdict;
//! - (d) group lists answer **out of order** → each load takes a token (`beginGroupLoad`) before it asks.
//!   A list older than the remembered one changes nothing; a list whose load began before the last
//!   `setActive` may verify the chosen id but never declare it stale (it may predate the project —
//!   "＋ New project" switches right after its create).
//!
//! Only a successfully loaded list may declare the id stale; then the state is all projects, `""` is
//! written, and `notice` says why (`projectNotice`) — never another root. Every write goes through
//! one promise chain (so a stale `""` and a later switch reach the table in order); a failed write
//! is logged and never thrown — it must not block the UI.

import { invoke } from "@tauri-apps/api/core";
import { create } from "zustand";

import {
  ACTIVE_PROJECT_KEY,
  projectNotice,
  resolveActiveProject,
  type ActiveProject,
  type GroupListState,
} from "./projects";

type LoadedList = Extract<GroupListState, { ok: true }>;

/** Taken by a group-list load before it asks (`beginGroupLoad`), handed back with the answer. */
export interface GroupLoadToken {
  /** The switch revision when the load began. */
  rev: number;
  /** The load's place in the order the loads began. */
  seq: number;
}

export interface ActiveProjectStore {
  /** The raw `settings` value; `undefined` until `load` has answered (a failed read counts as `""`). */
  stored: string | undefined;
  /** The last group list that loaded successfully; `null` until one has. */
  list: LoadedList | null;
  /** `stored` resolved against `list`. */
  active: ActiveProject;
  /** Why the stored project was dropped (a stale id); cleared by a switch or a dismiss. */
  notice: string | null;
  /** Bumped by every `setActive`: a settings read that started before it is discarded. */
  rev: number;
  /** The last token handed out by `beginGroupLoad`, and the token's `seq` of the remembered `list`. */
  loadSeq: number;
  listSeq: number;

  /** Read `active_project` once at start. */
  load: () => Promise<void>;
  /** Called by a group-list load before it asks; the token goes back with the answer. */
  beginGroupLoad: () => GroupLoadToken;
  /** Called on every load of the group list (`{ ok: false }` when it failed), with its token. */
  revalidate: (list: GroupListState, token: GroupLoadToken) => void;
  /** The user's switch: `null` = all projects. Applied at once; the write is awaited by tests only. */
  setActive: (rootId: string | null) => Promise<void>;
  dismissNotice: () => void;
}

const INITIAL = {
  stored: undefined,
  list: null,
  active: { status: "all" } as ActiveProject,
  notice: null,
  rev: 0,
  loadSeq: 0,
  listSeq: 0,
} satisfies Partial<ActiveProjectStore>;

/** Writes `active_project` in call order; a failure is logged, never thrown. */
let writeChain: Promise<void> = Promise.resolve();
function persist(value: string): Promise<void> {
  writeChain = writeChain.then(async () => {
    try {
      await invoke("set_setting", { key: ACTIVE_PROJECT_KEY, value });
    } catch (e) {
      console.error("[active-project] write failed", e);
    }
  });
  return writeChain;
}

export const useActiveProject = create<ActiveProjectStore>((set, get) => {
  /**
   * Resolve `stored` against the last loaded list and apply it. A stale id (only a LOADED list can
   * say so) becomes all projects: `""` is written and the notice is set.
   */
  const judge = (stored: string | undefined, list: LoadedList | null): void => {
    const active = resolveActiveProject(stored, list ?? { ok: false });
    if (active.status === "stale") {
      set({ stored: "", active, notice: projectNotice(active.stale) });
      void persist("");
      return;
    }
    set({ stored, active });
  };

  return {
    ...INITIAL,

    load: async () => {
      const rev = get().rev;
      let stored: string;
      try {
        const settings = await invoke<Record<string, string> | null>("get_settings");
        stored = settings?.[ACTIVE_PROJECT_KEY] ?? "";
      } catch (e) {
        // A failed read: all projects, no write (the stored value is unknown, not empty), no notice.
        console.error("[active-project] read failed", e);
        if (get().rev !== rev) return;
        set({ stored: "", active: { status: "all" } });
        return;
      }
      if (get().rev !== rev) return; // (b) the user switched meanwhile: their choice stands
      judge(stored, get().list); // (a) judged against a list that loaded before the read answered
    },

    beginGroupLoad: () => {
      const seq = get().loadSeq + 1;
      set({ loadSeq: seq });
      return { rev: get().rev, seq };
    },

    revalidate: (list, token) => {
      if (!list.ok) return; // (c) a failed or unloaded list is never a verdict
      if (token.seq < get().listSeq) return; // (d) older than the list we hold: superseded
      const loaded: LoadedList = { ok: true, items: list.items };
      set({ list: loaded, listSeq: token.seq });
      if (token.rev === get().rev) {
        judge(get().stored, loaded);
        return;
      }
      // (d) The load began before the last switch: it may confirm the chosen id, never stale it out.
      const active = resolveActiveProject(get().stored, loaded);
      if (active.status !== "stale") set({ active });
    },

    setActive: (rootId) => {
      const stored = rootId ?? "";
      const resolved = resolveActiveProject(stored, get().list ?? { ok: false });
      // The user's own choice is never "stale": an id the last list does not show as a root yet (a
      // project created a moment ago, a list that failed to reload) is kept unverified until the
      // next successful load judges it.
      const active: ActiveProject =
        resolved.status === "stale" ? { status: "unverified", storedId: stored } : resolved;
      set((s) => ({ stored, active, notice: null, rev: s.rev + 1 }));
      return persist(stored);
    },

    dismissNotice: () => set({ notice: null }),
  };
});

/** The verified root the UI scopes by: a project the last loaded list confirmed, else `null`. */
export function verifiedRootId(active: ActiveProject): string | null {
  return active.status === "project" ? active.rootId : null;
}

/** Hook form of {@link verifiedRootId}: never an unverified or stale id (an absent root would make
 *  `searchGroupsByPath` drop every group). */
export function useActiveProjectRootId(): string | null {
  return useActiveProject((s) => verifiedRootId(s.active));
}

/** Test seam: the store back to its first-launch state (and an empty write chain). */
export function resetActiveProjectForTests(): void {
  writeChain = Promise.resolve();
  useActiveProject.setState({ ...INITIAL });
}
