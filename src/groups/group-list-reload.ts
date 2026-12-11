/**
 * A view's own group list, kept current on `groups:changed` (ADR-027 B7 amendment, item 9).
 *
 * The MCP organization tools (`create_group`, `rename_group`, `move_group`, `move_jobs`) change groups
 * and job membership behind the UI's back and emit the payload-free `groups:changed` after commit.
 * A view that holds a group list — a destination picker's closed path, New Job's "Will be created in"
 * line — re-reads `list_groups` on it. Three rules:
 *
 * - **A failed read changes nothing** (ADR-026 item 9): the previous list stays, so no path blanks and
 *   no untouched default is recomputed over an empty list. An answer that is not a list is a failure.
 * - **Only the latest read applies**: when events arrive in quick succession, an older answer that
 *   arrives last is dropped (a generation counter, like the Jobs/Molecules screens' `loadGen`).
 * - **Every read judges the active project** (ADR-030 §1): its token is taken BEFORE asking
 *   (`beginGroupLoad`) and every answer goes to `revalidate` — the store orders those itself, and a
 *   failure judges nothing.
 *
 * `createGroupListReader` is the pure core (no React); `useGroupListReload` subscribes it to
 * `groups:changed` for a component's life ("listen first, then ask", ADR-024 o16.7) and hands back the
 * same reader's `load` as `reload`: a view's own create (a picker's new sub-group) and a Retry after a
 * failed read go through it, so they bump the generation and supersede a read already in flight — a
 * list asked before the create can no longer answer after it and drop the new group. The Jobs and
 * Molecules screens read their groups together with their rows in one `load()` and keep their own
 * copy of the same three rules.
 */
import { useCallback, useEffect, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";

import type { Group } from "../types";
import { useActiveProject } from "./active-project";
import { subscribeGroupsChanged } from "../jobs/groups-changed";
import { tauriBridge, type Bridge } from "../jobs/live-wiring";

/** What one read returns: the raw `list_groups` answer, and whatever is read alongside it. */
export type GroupListRead<A> = () => Promise<readonly [groups: unknown, alongside: A]>;

export interface GroupListReaderOptions<A> {
  /** Ask `list_groups` (and anything read with it). Called after the token is taken. */
  read: GroupListRead<A>;
  /** The latest read succeeded: hold this list. Not called for a superseded or a disposed read. */
  apply: (groups: Group[], alongside: A) => void;
  /** The latest read failed (the previous list stays). Not called for a superseded or a disposed read. */
  failed?: (error: unknown) => void;
}

export interface GroupListReader {
  /** Read once. A no-op after `dispose` (nothing is asked). */
  load(): Promise<void>;
  /** From now on nothing is asked and no answer applies. */
  dispose(): void;
}

/** `read` for a view that needs the group list only. */
export const readGroupsOnly: GroupListRead<undefined> = async () => [await invoke<unknown>("list_groups"), undefined];

/** The pure core of {@link useGroupListReload}: a reader whose answers apply latest-first, never on failure. */
export function createGroupListReader<A>({ read, apply, failed }: GroupListReaderOptions<A>): GroupListReader {
  let gen = 0;
  let disposed = false;
  const current = (mine: number) => !disposed && mine === gen;
  return {
    load() {
      if (disposed) return Promise.resolve();
      const mine = ++gen;
      const token = useActiveProject.getState().beginGroupLoad();
      return read().then(
        ([answer, alongside]) => {
          if (!Array.isArray(answer)) {
            useActiveProject.getState().revalidate({ ok: false }, token);
            if (current(mine)) failed?.(new Error("list_groups answered something that is not a list"));
            return;
          }
          const groups = answer as Group[]; // a list from `list_groups`; its rows are Rust's `Group`
          useActiveProject.getState().revalidate({ ok: true, items: groups }, token);
          if (current(mine)) apply(groups, alongside);
        },
        (e: unknown) => {
          useActiveProject.getState().revalidate({ ok: false }, token);
          if (current(mine)) failed?.(e);
        },
      );
    },
    dispose() {
      disposed = true;
    },
  };
}

/**
 * Read the group list on mount and again on every `groups:changed`, until unmount. The first read
 * waits for the listener to attach (a change in between is not missed); a registration that fails
 * is logged and the list is read anyway — it then simply does not follow the agent's changes.
 * `read`/`apply`/`failed` may change between renders; the latest ones are used. `bridge` must be stable
 * (module-level, like `tauriBridge`): a new one re-subscribes and reads again.
 *
 * Returns a stable `reload()`: one more read through the same reader, under the same three rules (it
 * is not a way to set the list directly). A no-op before the effect has run and after unmount.
 */
export function useGroupListReload<A>(
  read: GroupListRead<A>,
  apply: (groups: Group[], alongside: A) => void,
  failed?: (error: unknown) => void,
  bridge: Pick<Bridge, "listen"> = tauriBridge,
): () => void {
  const readerRef = useRef<GroupListReader | null>(null);
  const latest = useRef({ read, apply, failed });
  useEffect(() => {
    latest.current = { read, apply, failed };
  });
  useEffect(() => {
    const reader = createGroupListReader<A>({
      read: () => latest.current.read(),
      apply: (groups, alongside) => latest.current.apply(groups, alongside),
      failed: (e) => latest.current.failed?.(e),
    });
    readerRef.current = reader;
    const sub = subscribeGroupsChanged(bridge, () => void reader.load());
    void sub.ready.then(
      (attached) => {
        if (attached) void reader.load();
      },
      (e: unknown) => {
        console.warn("[groups] the groups:changed listener did not attach; the list will not follow agent changes", e);
        void reader.load();
      },
    );
    return () => {
      reader.dispose();
      readerRef.current = null;
      sub.dispose();
    };
  }, [bridge]);
  return useCallback(() => void readerRef.current?.load(), []);
}
