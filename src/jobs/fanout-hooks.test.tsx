// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));

import { runsOnText, useFanoutTarget } from "./fanout-hooks";
import { fanoutChildRefusal } from "./fanout";
import { FANOUT_PROFILES, makeJob } from "./fanout-test-fixtures";
import type { ServerProfile } from "../types";

/** A bridge whose `list_server_profiles` answers when released; every call recorded. */
function bridge(answer: () => Promise<ServerProfile[]>) {
  const calls: string[] = [];
  return {
    calls,
    bridge: {
      invoke: async <T,>(cmd: string): Promise<T> => {
        calls.push(cmd);
        if (cmd === "list_server_profiles") return (await answer()) as T;
        throw new Error(`unexpected ${cmd}`);
      },
    },
  };
}

afterEach(cleanup);

describe("useFanoutTarget (ADR-024 o27.2)", () => {
  // CONTROL: preselect with `resolveSourceTarget` replaced by the raw `backendId` → the disabled case
  // preselects lab → red.
  it("preselects the source's target while it is an enabled option, else Local, and writes nothing", async () => {
    const b = bridge(async () => FANOUT_PROFILES);
    const uni = renderHook(() => useFanoutTarget("p-uni", b.bridge));
    await waitFor(() => expect(uni.result.current.value).toBe("p-uni"));
    expect(uni.result.current.read()).toEqual({ target: "p-uni", name: "uni" });
    expect(runsOnText(uni.result.current.read())).toBe("runs on uni");

    const lab = renderHook(() => useFanoutTarget("p-lab", b.bridge));
    await waitFor(() => expect(lab.result.current.options).toHaveLength(3));
    expect(lab.result.current.value, "disabled → Local").toBeNull();
    const none = renderHook(() => useFanoutTarget(null, b.bridge));
    await waitFor(() => expect(none.result.current.options).toHaveLength(3));
    expect(none.result.current.read()).toEqual({ target: null, name: "this machine" });
    expect(runsOnText(none.result.current.read())).toBe("runs locally on this machine");
    expect(b.calls.every((c) => c === "list_server_profiles"), "no setting written").toBe(true);
  });

  // CONTROL: drop the `touched` check → the late preselect overwrites the user's Local → red.
  it("a choice made while the profiles load wins over the preselect", async () => {
    let release: (list: ServerProfile[]) => void = () => {};
    const b = bridge(() => new Promise((r) => (release = r)));
    const h = renderHook(() => useFanoutTarget("p-uni", b.bridge));
    act(() => h.result.current.choose(null));
    await act(async () => release(FANOUT_PROFILES));
    await waitFor(() => expect(h.result.current.options).toHaveLength(3));
    expect(h.result.current.value).toBeNull();
  });

  it("a failed load leaves Local with the error shown", async () => {
    const b = bridge(() => Promise.reject("ipc down"));
    const h = renderHook(() => useFanoutTarget("p-uni", b.bridge));
    await waitFor(() => expect(h.result.current.error).toBe("Could not list the server profiles: ipc down"));
    expect(h.result.current.value).toBeNull();
    expect(h.result.current.options.map((o) => o.target)).toEqual([null]);
  });
});

describe("fanoutChildRefusal (o27.12.2, o27.12.9)", () => {
  const draft = makeJob({ status: "draft", input_content: "! HF\n%maxcore 2300\n* xyz 0 1\nH 0 0 0\n*\n" });
  const deps = (job = draft) => ({ getJob: async () => job, profileName: async () => "uni" });

  it("a server child still a draft gets the fitted-for sentence with its own %maxcore", async () => {
    expect(await fanoutChildRefusal("not a run target", "p-uni", deps())).toBe(
      "not a run target. The job is left as a draft. It was fitted for uni (%maxcore 2300) — the Jobs table can only run it " +
        "locally, where 2300 may not fit; re-run the fan-out instead",
    );
  });

  it("a local child gets the reason only; a row that moved on gets its status", async () => {
    expect(await fanoutChildRefusal("disk full", null, deps())).toBe("disk full");
    expect(await fanoutChildRefusal("database is locked", "p-uni", deps(makeJob({ status: "queued" })))).toBe(
      "database is locked (the job is now queued)",
    );
  });
});
