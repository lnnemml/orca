// @vitest-environment jsdom
/**
 * ADR-024 o27 at panel level: the connectivity check runs on the target chosen beside its button (the
 * TS's own preselected), fitted for it, both children recorded before any submit, backward held back
 * after a bad forward, the badges only OPEN a child, Reset refused while a child is live.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";

const invokeMock = vi.fn<(cmd: string, args?: Record<string, unknown>) => Promise<unknown>>();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (cmd: string, args?: Record<string, unknown>) => invokeMock(cmd, args) }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));

import { ConnectivityPanel } from "./ConnectivityPanel";
import { fakeTauri, makeJob, UNI_COORDS, UNI_FITTED } from "../jobs/fanout-test-fixtures";
import type { Job, ParsedResults } from "../types";

const TS_INPUT = "! r2SCAN-3c OptTS Freq\n* xyz 0 1\nN 0 0 0\nC 2 0 0\n*\n";
const TS: Job = makeJob({ id: "ts", title: "TS", status: "parsed", input_content: TS_INPUT, backend_id: "p-uni" });
const IDENTITY6 = Array.from({ length: 36 }, (_, i) => (i % 7 === 0 ? 1 : 0));

// Only the fields the panel reads: a located TS (one imaginary mode) and its geometry.
const RESULTS = {
  final_energy_eh: -1,
  final_geometry: { elements: ["N", "C"], xyz_angstrom: [[0, 0, 0], [2, 0, 0]] },
  frequencies: { imaginary_count: 1, frequencies_cm: [-500, 0, 0, 0, 0, 0], normal_modes: IDENTITY6, n_modes: 6 },
} as unknown as ParsedResults; // a partial fixture: the panel reads only these fields

const KEY = "orcastudio.connectivity.ts";

function panel(onOpenJob: (id: string) => void = () => {}) {
  return <ConnectivityPanel tsJobId="ts" tsJobTitle="TS" results={RESULTS} sourceBackendId="p-uni" onOpenJob={onOpenJob} />;
}

const runOn = () => screen.getByRole("combobox", { name: "Run the fan-out on" }) as HTMLSelectElement;

beforeEach(() => {
  invokeMock.mockReset();
  localStorage.clear();
});
afterEach(cleanup);

describe("ConnectivityPanel — the run target (ADR-024 o27.2, o27.4)", () => {
  // CONTROLS: hard-code `target: null` (or read the select after the TS read's await) in the panel's
  // click → the fit and the submits go to Local → red.
  it("preselects the TS's target, fits for it and submits both children there", async () => {
    const t = fakeTauri({ ts: TS });
    invokeMock.mockImplementation(t.impl);
    render(panel());
    await waitFor(() => expect(runOn().value).toBe("p-uni"));
    expect(screen.getByTestId("fanout-runs-on").textContent).toBe("runs on uni");
    fireEvent.click(screen.getByRole("button", { name: /Verify connectivity/ }));
    await waitFor(() => expect(t.of("submit_job")).toHaveLength(2));
    expect(t.of("fitted_maxcore")).toEqual([{ target: "p-uni" }]);
    for (const create of t.of("create_optts_job")) expect(String(create.inputContent)).toContain(`%maxcore ${UNI_FITTED}\n`);
    expect(t.of("submit_job")).toEqual([
      { id: "child-1", target: "p-uni" },
      { id: "child-2", target: "p-uni" },
    ]);
    expect(t.of("set_setting"), "a fan-out writes no setting").toEqual([]);
    expect(JSON.parse(localStorage.getItem(KEY) ?? "null")).toMatchObject({ forwardId: "child-1", backwardId: "child-2" });
    await waitFor(() => expect(screen.getByTestId("connectivity-message").textContent).toContain("runs on uni: 2 queued"));
  });

  it("uses the target selected at the click, not one chosen while the TS is read", async () => {
    let releaseTs: (job: Job) => void = () => {};
    const t = fakeTauri({ ts: TS }, { get_job: (args) => (args.id === "ts" ? new Promise<Job>((r) => (releaseTs = r)) : null) });
    invokeMock.mockImplementation(t.impl);
    render(panel());
    await waitFor(() => expect(runOn().value).toBe("p-uni"));
    fireEvent.click(screen.getByRole("button", { name: /Verify connectivity/ }));
    await waitFor(() => expect(t.of("get_job").some((a) => a.id === "ts")).toBe(true));
    fireEvent.change(runOn(), { target: { value: "" } }); // the user switches to Local mid-flight
    await act(async () => releaseTs(TS));
    await waitFor(() => expect(t.of("submit_job")).toHaveLength(2));
    expect(t.of("fitted_maxcore")).toEqual([{ target: "p-uni" }]);
    expect(t.of("submit_job").map((a) => a.target)).toEqual(["p-uni", "p-uni"]);
  });

  it("a server that is not a run target refuses at the fit, with no job created", async () => {
    const t = fakeTauri({ ts: TS }, { fitted_maxcore: () => Promise.reject("backend error: server profile uni is not a run target: not verified") });
    invokeMock.mockImplementation(t.impl);
    render(panel());
    await waitFor(() => expect(runOn().value).toBe("p-uni"));
    fireEvent.click(screen.getByRole("button", { name: /Verify connectivity/ }));
    await waitFor(() => expect(screen.getByTestId("connectivity-error").textContent).toContain("could not prepare a job for uni"));
    expect(screen.getByTestId("connectivity-error").textContent).toContain("no job was created");
    expect(t.of("create_optts_job")).toEqual([]);
  });

  it("holds backward back after a forward that is not on the server, and names it", async () => {
    const notClaimed = {
      outcome: { outcome: "not_claimed", step: "prepare", refusal: { kind: "other", detail: "ssh: timed out" } },
      pal: { input_nprocs: null, nprocs: 24, mask_cpus: 24, rewritten: false },
      notice: null,
      memory_notice: null,
      failure: "not submitted",
    };
    const t = fakeTauri({ ts: TS }, { submit_job: () => notClaimed });
    invokeMock.mockImplementation(t.impl);
    render(panel());
    await waitFor(() => expect(runOn().value).toBe("p-uni"));
    fireEvent.click(screen.getByRole("button", { name: /Verify connectivity/ }));
    await waitFor(() => expect(screen.getByTestId("connectivity-message").textContent).toContain("left as a draft"));
    expect(t.of("submit_job")).toEqual([{ id: "child-1", target: "p-uni" }]);
    const text = screen.getByTestId("connectivity-message").textContent ?? "";
    expect(text).toContain('"Connectivity ← backward — TS" left as a draft');
    expect(text).toContain(`It was fitted for uni (%maxcore ${UNI_FITTED})`);
    expect(text).not.toMatch(/no jobs? (was |were )?created/i);
  });
});

describe("ConnectivityPanel — the children (o27.6, o27.12.1, o27.12.8, o27.14.1)", () => {
  const stored = (forward: Job, backward: Job) => {
    localStorage.setItem(KEY, JSON.stringify({ forwardId: forward.id, backwardId: backward.id }));
    return { [forward.id]: forward, [backward.id]: backward, ts: TS };
  };

  // CONTROL: make the badge auto-run (call `submit_job` before opening) → red.
  it("a badge click only opens the child — the view-only prop, nothing submitted", async () => {
    const t = fakeTauri(stored(makeJob({ id: "f", title: "fwd", status: "running" }), makeJob({ id: "b", title: "bwd", status: "queued" })));
    invokeMock.mockImplementation(t.impl);
    const opened: string[] = [];
    render(panel((id) => opened.push(id)));
    fireEvent.click(await screen.findByRole("button", { name: "Open the forward → child" }));
    expect(opened).toEqual(["f"]);
    expect(t.of("submit_job")).toEqual([]);
  });

  it("labels a remote child from the detail's view, and a draft as not submitted", async () => {
    const remote = makeJob({ id: "f", title: "fwd", status: "queued", backend_id: "p-uni", ...UNI_COORDS });
    const t = fakeTauri(stored(remote, makeJob({ id: "b", title: "bwd", status: "draft" })), {
      remote_job_state: (args) =>
        args.id === "f"
          ? {
              seq: 1,
              state: {
                known: { kind: "labelled", detail: "not_on_server" },
                check_error: null,
                fetch: { strikes: 0, stopped: false },
                last_contact: null,
                cancel_sends: { failures: 0, stopped: false },
                sweeps: { count: 0, stopped: false },
                pending_submit: null,
                undecided: null,
                re_enqueue_waiting: null,
              },
            }
          : { seq: 0, state: null },
    });
    invokeMock.mockImplementation(t.impl);
    render(panel());
    await waitFor(() => expect(screen.getByText("Not on the server — open the job to Retry")).toBeTruthy());
    expect(screen.getByText("not submitted (draft)")).toBeTruthy();
  });

  // CONTROL: drop `lost` from the banner → red.
  it("shows a failed or lost child's own message in the banner", async () => {
    const t = fakeTauri(
      stored(
        makeJob({ id: "f", title: "fwd", status: "lost", error_message: "interrupted without an exit code" }),
        makeJob({ id: "b", title: "bwd", status: "failed", error_message: "SCF did not converge" }),
      ),
    );
    invokeMock.mockImplementation(t.impl);
    render(panel());
    const banner = await screen.findByTestId("connectivity-failed");
    expect(banner.textContent).toContain("“fwd” was lost on the server — connectivity is undetermined: interrupted without an exit code");
    expect(banner.textContent).toContain("“bwd” failed — connectivity is undetermined: SCF did not converge");
  });

  it("refuses Reset while a child is live and says why; a deleted child allows it", async () => {
    const t = fakeTauri(stored(makeJob({ id: "f", title: "fwd", status: "running" }), makeJob({ id: "b", title: "bwd", status: "parsed" })));
    invokeMock.mockImplementation(t.impl);
    render(panel());
    await screen.findByRole("button", { name: "Open the forward → child" });
    fireEvent.click(screen.getByRole("button", { name: "reset" }));
    expect(screen.getByTestId("connectivity-message").textContent).toContain("Reset refused: a child is still queued, running");
    expect(localStorage.getItem(KEY)).not.toBeNull();
    cleanup();

    // The forward child was deleted: its read is NotFound → gone → Reset is allowed.
    localStorage.setItem(KEY, JSON.stringify({ forwardId: "deleted", backwardId: "b" }));
    const g = fakeTauri({ b: makeJob({ id: "b", title: "bwd", status: "parsed" }), ts: TS });
    invokeMock.mockImplementation(g.impl);
    render(panel());
    await waitFor(() => expect(screen.getAllByText("deleted").length).toBeGreaterThan(0));
    fireEvent.click(screen.getByRole("button", { name: "reset" }));
    expect(localStorage.getItem(KEY)).toBeNull();
    expect(screen.getByRole("button", { name: /Verify connectivity/ })).toBeTruthy();
  });
});

describe("ConnectivityPanel — the children's source (ADR-031 §4)", () => {
  // The imaginary mode at `.hess` column 3 (not 0, so the index is seen): with the identity modes its
  // vector moves atom 1 (C) along x, so the forward child has C at x = 2 + δ, the backward at 2 − δ.
  const AT3 = {
    ...RESULTS,
    frequencies: { imaginary_count: 1, frequencies_cm: [0, 0, 0, -500, 0, 0], normal_modes: IDENTITY6, n_modes: 6 },
  } as unknown as ParsedResults; // a partial fixture: the panel reads only these fields

  // CONTROLS: swap the signs in `connectivityFrames`, claim `k: 0`, or index the frames by the
  // sibling's `i` → red.
  it("sends child 0 the +δ frame with the forward input and child 1 the −δ frame with the backward input", async () => {
    const t = fakeTauri({ ts: TS });
    invokeMock.mockImplementation(t.impl);
    render(<ConnectivityPanel tsJobId="ts" tsJobTitle="TS" results={AT3} sourceBackendId="p-uni" onOpenJob={() => {}} />);
    await waitFor(() => expect(runOn().value).toBe("p-uni"));
    fireEvent.change(screen.getByRole("spinbutton"), { target: { value: "0.4" } });
    fireEvent.click(screen.getByRole("button", { name: /Verify connectivity/ }));
    await waitFor(() => expect(t.of("create_optts_job")).toHaveLength(2));
    const [fwd, bwd] = t.of("create_optts_job");
    expect(fwd.sourceJobId).toBe("ts");
    expect(fwd.sourceFrame).toEqual({ kind: "mode", k: 3, delta_ang: 0.4 });
    expect(String(fwd.title)).toContain("forward");
    expect(String(fwd.inputContent)).toMatch(/\nC +2\.40000000 +0\.00000000 +0\.00000000\n/);
    expect(bwd.sourceFrame).toEqual({ kind: "mode", k: 3, delta_ang: -0.4 });
    expect(String(bwd.title)).toContain("backward");
    expect(String(bwd.inputContent)).toMatch(/\nC +1\.60000000 +0\.00000000 +0\.00000000\n/);
  });

  // CONTROL: drop `unrecorded:` from the panel's message → red.
  it("says which child was created without a recorded source", async () => {
    let n = 0;
    const t = fakeTauri(
      { ts: TS },
      {
        create_optts_job: (args) => {
          n += 1;
          return makeJob({
            id: `child-${n}`,
            title: String(args.title),
            ...(n === 1
              ? { source_ref: "job:ts/mode:0:+0.5", source_job_id: "ts" }
              : { source_note: "source job `ts` did not end in success (`failed`)" }),
          });
        },
      },
    );
    invokeMock.mockImplementation(t.impl);
    render(panel());
    await waitFor(() => expect(runOn().value).toBe("p-uni"));
    fireEvent.click(screen.getByRole("button", { name: /Verify connectivity/ }));
    await waitFor(() => expect(screen.getByTestId("connectivity-message").textContent).toContain("2 queued"));
    expect(screen.getAllByTestId("unrecorded-warning").map((e) => e.textContent)).toEqual([
      "“Connectivity ← backward — TS” створено без джерела: source job `ts` did not end in success (`failed`)",
    ]);
  });
});
