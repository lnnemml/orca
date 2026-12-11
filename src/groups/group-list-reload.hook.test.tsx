// @vitest-environment jsdom
/**
 * `useGroupListReload`'s `reload()` (ADR-030 U3/U4 LOWs): a view's own create or a Retry reads once more
 * THROUGH the same reader, so it obeys the reader's three rules — in particular an older read that
 * answers after it is dropped — and it is not a way to set the list directly.
 */
import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, renderHook, waitFor } from "@testing-library/react";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

import type { Group } from "../types";
import type { Bridge } from "../jobs/live-wiring";
import { useGroupListReload } from "./group-list-reload";
import { resetActiveProjectForTests } from "./active-project";

const g = (id: string, name: string): Group => ({ id, name, parent_id: null, created_at: "" });

interface Deferred {
  resolve: (v: unknown) => void;
  reject: (e: unknown) => void;
}

/** A bridge that attaches at once; the hook's reads are answered one by one by the test. */
const bridge: Pick<Bridge, "listen"> = { listen: async () => () => {} };

function mount() {
  const pending: Deferred[] = [];
  const applied: Group[][] = [];
  const failures: unknown[] = [];
  const read = () =>
    new Promise<readonly [unknown, undefined]>((resolve, reject) => {
      pending.push({ resolve: (v) => resolve([v, undefined]), reject });
    });
  const hook = renderHook(() =>
    useGroupListReload<undefined>(read, (list) => applied.push(list), (e) => failures.push(e), bridge),
  );
  return { hook, pending, applied, failures };
}

beforeEach(() => resetActiveProjectForTests());

describe("useGroupListReload — reload()", () => {
  // CONTROL (NC2): make `reload` call `read().then(apply)` directly, bypassing the reader's generation
  // → the mount read, answering last, is applied over the reload's list → red.
  it("an older read answering after the reload does not win over it", async () => {
    const { hook, pending, applied } = mount();
    await waitFor(() => expect(pending).toHaveLength(1)); // the mount read, in flight
    act(() => hook.result.current());
    expect(pending).toHaveLength(2);
    await act(async () => pending[1]!.resolve([g("A", "Alpha"), g("N", "New")]));
    await act(async () => pending[0]!.resolve([g("A", "Alpha")])); // asked before the reload
    expect(applied.map((l) => l.map((x) => x.id))).toEqual([["A", "N"]]);
  });

  it("a reload that fails reports once and applies nothing", async () => {
    const { hook, pending, applied, failures } = mount();
    await waitFor(() => expect(pending).toHaveLength(1));
    await act(async () => pending[0]!.resolve([g("A", "Alpha")]));
    act(() => hook.result.current());
    await act(async () => pending[1]!.reject(new Error("db locked")));
    expect(applied.map((l) => l.map((x) => x.id))).toEqual([["A"]]);
    expect(failures).toHaveLength(1);
  });

  it("is stable across renders, and asks nothing after unmount", async () => {
    const { hook, pending } = mount();
    await waitFor(() => expect(pending).toHaveLength(1));
    const first = hook.result.current;
    hook.rerender();
    expect(hook.result.current).toBe(first);
    hook.unmount();
    first();
    expect(pending).toHaveLength(1);
  });
});
