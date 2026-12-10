/**
 * The group-list reader behind every picker's `groups:changed` re-read (ADR-027 B7 amendment, item 9):
 * a failed read keeps the previous list, only the latest read applies, nothing is asked or applied
 * after dispose, and every read takes its active-project token BEFORE asking.
 */
import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

import type { Group } from "../types";
import { createGroupListReader } from "./group-list-reload";
import { resetActiveProjectForTests, useActiveProject } from "./active-project";

const g = (id: string, name: string, parent_id: string | null = null): Group => ({ id, name, parent_id, created_at: "" });

interface Deferred {
  resolve: (v: unknown) => void;
  reject: (e: unknown) => void;
}

/** A reader whose reads the test answers one by one, holding what it applied. */
function harness() {
  const pending: Deferred[] = [];
  let held: Group[] = [g("A", "Alpha")];
  const failures: unknown[] = [];
  const reader = createGroupListReader<undefined>({
    read: () =>
      new Promise<readonly [unknown, undefined]>((resolve, reject) => {
        pending.push({ resolve: (v) => resolve([v, undefined]), reject });
      }),
    apply: (groups) => {
      held = groups;
    },
    failed: (e) => failures.push(e),
  });
  return { reader, pending, held: () => held, failures };
}

beforeEach(() => resetActiveProjectForTests());

describe("createGroupListReader", () => {
  // CONTROL: `apply([])` in the failure branch (today's `setGroups([])`) → the held list empties → red.
  it("a failed read keeps the previous list and reports the failure", async () => {
    const h = harness();
    const done = h.reader.load();
    h.pending[0]!.reject(new Error("db locked"));
    await done;
    expect(h.held().map((x) => x.id)).toEqual(["A"]);
    expect(h.failures).toHaveLength(1);
  });

  it("an answer that is not a list is a failure: the previous list stays", async () => {
    const h = harness();
    const done = h.reader.load();
    h.pending[0]!.resolve(null);
    await done;
    expect(h.held().map((x) => x.id)).toEqual(["A"]);
    expect(h.failures).toHaveLength(1);
  });

  // CONTROL: drop the `mine === gen` guard → the older answer, arriving last, wins → red.
  it("two reads answered out of order: the older answer is not applied", async () => {
    const h = harness();
    const first = h.reader.load();
    const second = h.reader.load();
    h.pending[1]!.resolve([g("A", "Alpha renamed")]);
    await second;
    h.pending[0]!.resolve([g("A", "Alpha")]);
    await first;
    expect(h.held().map((x) => x.name)).toEqual(["Alpha renamed"]);
  });

  it("an older read that fails after a newer success reports nothing and changes nothing", async () => {
    const h = harness();
    const first = h.reader.load();
    const second = h.reader.load();
    h.pending[1]!.resolve([g("B", "Beta")]);
    await second;
    h.pending[0]!.reject(new Error("late"));
    await first;
    expect(h.held().map((x) => x.id)).toEqual(["B"]);
    expect(h.failures).toEqual([]);
  });

  // CONTROL: make `dispose` a no-op → the in-flight answer applies and a later load asks → red.
  it("after dispose nothing applies and nothing is asked", async () => {
    const h = harness();
    const first = h.reader.load();
    h.reader.dispose();
    h.pending[0]!.resolve([g("Z", "late")]);
    await first;
    void h.reader.load(); // asks nothing: no read is pending for it
    expect(h.held().map((x) => x.id)).toEqual(["A"]);
    expect(h.pending).toHaveLength(1);
  });

  it("takes its active-project token before asking, and a failure judges nothing", async () => {
    useActiveProject.setState({ stored: "A", active: { status: "unverified", storedId: "A" } });
    const h = harness();
    const first = h.reader.load();
    expect(useActiveProject.getState().loadSeq).toBe(1); // taken synchronously, before any answer
    h.pending[0]!.reject(new Error("db locked"));
    await first;
    expect(useActiveProject.getState().active).toEqual({ status: "unverified", storedId: "A" });
    const second = h.reader.load();
    h.pending[1]!.resolve([g("A", "Alpha")]);
    await second;
    expect(useActiveProject.getState().active).toEqual({ status: "project", rootId: "A" });
  });
});
