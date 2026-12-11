// @vitest-environment jsdom
/**
 * ADR-024 o27 at screen level: the DFT re-opt fan-out runs on its "Run on" target (this GOAT job's
 * own preselected), fitted for it, stopping at the first child that is neither queued nor waiting;
 * its aggregate reads a draft child as not submitted; and a navigating refine's child whose server
 * auto-run is refused says it was fitted for that server (o27.12.2). The screen is rendered whole,
 * `invoke` mocked, heavy children stubbed (as `JobDetailScreen.memory.test.tsx`).
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";

const invokeMock = vi.fn<(cmd: string, args?: Record<string, unknown>) => Promise<unknown>>();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (cmd: string, args?: Record<string, unknown>) => invokeMock(cmd, args) }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ confirm: async () => true, message: async () => {}, open: async () => null }));
vi.mock("../viewer/MoleculeViewer", () => ({ MoleculeViewer: () => null }));
vi.mock("./OutputViewer", () => ({ OutputViewer: () => null }));
vi.mock("../convergence/ConvergenceDashboard", () => ({ ConvergenceDashboard: () => null }));

import ENSEMBLE from "../scene/__fixtures__/butane.finalensemble.xyz?raw";
import { JobDetailScreen } from "./JobDetailScreen";
import { fakeTauri, makeJob, UNI_FITTED } from "../jobs/fanout-test-fixtures";
import type { Job } from "../types";

// The GOAT source: the first butane conformer as its `* xyz` block (charge 0, singlet).
const FIRST = ENSEMBLE.split(/\r?\n/).slice(2, 16).join("\n");
const GOAT: Job = makeJob({
  id: "goat",
  title: "butane GOAT",
  status: "parsed",
  input_content: `! XTB GOAT\n* xyz 0 1\n${FIRST}\n*\n`,
  backend_id: "p-uni",
});
const NO_CHILDREN = { source_job_id: "goat", children: [], freq_requested_count: 0, mode_inconsistent: false };
const NOT_ON_SERVER = {
  outcome: { outcome: "not_claimed", step: "prepare", refusal: { kind: "other", detail: "ssh: timed out" } },
  pal: { input_nprocs: null, nprocs: 24, mask_cpus: 24, rewritten: false },
  notice: null,
  memory_notice: null,
  failure: "not submitted",
};

function goatTauri(over: Parameters<typeof fakeTauri>[1] = {}) {
  return fakeTauri(
    { goat: GOAT },
    { read_job_ensemble: () => ENSEMBLE, read_conformer_reoptimization: () => NO_CHILDREN, ...over },
  );
}

const detail = (props: Partial<Parameters<typeof JobDetailScreen>[0]> = {}) => (
  <JobDetailScreen
    jobId="goat"
    autoRun={false}
    runTarget={null}
    onBack={() => {}}
    onIterate={() => {}}
    onUseConformer={() => {}}
    onOpenJob={() => {}}
    onOpenAndRun={() => {}}
    {...props}
  />
);

const runOn = () => screen.getByRole("combobox", { name: "Run the fan-out on" }) as HTMLSelectElement;

beforeEach(() => invokeMock.mockReset());
afterEach(cleanup);

describe("JobDetailScreen — the DFT re-opt fan-out (ADR-024 o27)", () => {
  // CONTROLS: hard-code `target: null` (`readTarget: () => ({ target: null, … })`) or read the select
  // after the run started → the fit and the submits go to Local → red.
  it("fits the children for this job's preselected target and submits each there", async () => {
    const t = goatTauri();
    invokeMock.mockImplementation(t.impl);
    render(detail());
    await waitFor(() => expect(runOn().value).toBe("p-uni"));
    fireEvent.click(screen.getByRole("button", { name: /Re-optimize top 3/ }));
    await waitFor(() => expect(screen.getByTestId("reopt-message").textContent).toContain("runs on uni: 3 queued"));
    expect(t.of("fitted_maxcore")).toEqual([{ target: "p-uni" }]);
    expect(t.of("create_reopt_job")).toHaveLength(3);
    for (const c of t.of("create_reopt_job")) expect(String(c.inputContent)).toContain(`%maxcore ${UNI_FITTED}\n`);
    expect(t.of("submit_job").map((a) => a.target)).toEqual(["p-uni", "p-uni", "p-uni"]);
    expect(t.of("set_setting")).toEqual([]);
  });

  it("stops at the first child that is not on the server, and counts the rest as not created", async () => {
    let n = 0;
    const t = goatTauri({ submit_job: () => ((n += 1), n === 2 ? NOT_ON_SERVER : { ...NOT_ON_SERVER, outcome: { outcome: "enqueued", tsp_id: n }, failure: null }) });
    invokeMock.mockImplementation(t.impl);
    render(detail());
    await waitFor(() => expect(runOn().value).toBe("p-uni"));
    fireEvent.click(screen.getByRole("button", { name: /Re-optimize top 3/ }));
    await waitFor(() =>
      expect(screen.getByTestId("reopt-message").textContent).toContain(
        "1 queued, 1 not on the server (Retry in its detail), 1 not created",
      ),
    );
    expect(t.of("create_reopt_job")).toHaveLength(2);
  });

  it("the aggregate reads a draft child as not submitted (draft)", async () => {
    const draft = makeJob({ id: "c-draft", title: "re-opt #1 — butane GOAT", status: "draft" });
    const t = fakeTauri(
      { goat: GOAT, "c-draft": draft },
      {
        read_job_ensemble: () => ENSEMBLE,
        read_conformer_reoptimization: () => ({
          source_job_id: "goat",
          children: [
            {
              source_conformer_index: 0,
              job_id: "c-draft",
              title: draft.title,
              status: "draft",
              electronic_energy_eh: null,
              gibbs_eh: null,
              imaginary_count: null,
              freq_requested: true,
              method: "r2SCAN-3c",
              element_mismatch: false,
            },
          ],
          freq_requested_count: 1,
          mode_inconsistent: false,
        }),
      },
    );
    invokeMock.mockImplementation(t.impl);
    render(detail());
    await waitFor(() => expect(screen.getByText(/not submitted \(draft\)/)).toBeTruthy());
  });
});

describe("JobDetailScreen — a refine's child refused on a server (o27.12.2)", () => {
  const CHILD: Job = makeJob({
    id: "child",
    title: "OptTS — scan",
    status: "draft",
    input_content: "! r2SCAN-3c OptTS Freq TightSCF\n%maxcore 2300\n%geom Calc_Hess true end\n* xyz 0 1\nN 0 0 0\nC 0 0 2\n*\n",
  });
  const REFUSAL = "backend error: server profile uni is not a run target: the profile has not passed the connection test";
  const refusing = () => fakeTauri({ child: CHILD }, { submit_job: () => Promise.reject(REFUSAL) });

  // CONTROL: drop the fitted-for sentence from the fan-out child's refusal → red.
  it("appends the fitted-for sentence to the refusal once the row is still a draft", async () => {
    const t = refusing();
    invokeMock.mockImplementation(t.impl);
    render(detail({ jobId: "child", autoRun: true, runTarget: "p-uni", fanoutChild: true }));
    await waitFor(() =>
      expect(screen.getByText(new RegExp("fitted for uni \\(%maxcore 2300\\)"))).toBeTruthy(),
    );
    expect(screen.getByText(/re-run the fan-out instead/).textContent).toContain(REFUSAL);
    expect(t.of("submit_job")).toEqual([{ id: "child", target: "p-uni" }]);
  });

  it("an ordinary Create & Run keeps Rust's words; a local fan-out child gets the reason only", async () => {
    const t = refusing();
    invokeMock.mockImplementation(t.impl);
    render(detail({ jobId: "child", autoRun: true, runTarget: "p-uni" }));
    await waitFor(() => expect(screen.getByText(REFUSAL)).toBeTruthy());
    expect(screen.queryByText(/fitted for/)).toBeNull();
    cleanup();

    const local = fakeTauri({ child: CHILD }, { submit_job: () => Promise.reject("io error: disk full") });
    invokeMock.mockImplementation(local.impl);
    render(detail({ jobId: "child", autoRun: true, runTarget: null, fanoutChild: true }));
    await waitFor(() => expect(screen.getByText("io error: disk full")).toBeTruthy());
    expect(screen.queryByText(/fitted for/)).toBeNull();
  });
});

describe("JobDetailScreen — a child created without a recorded source (ADR-031 §4)", () => {
  // CONTROL: drop `unrecorded:` from the re-opt message → the line is gone → red.
  it("names each re-opt child the fan-out created as Unrecorded, one line each", async () => {
    let n = 0;
    const t = goatTauri({
      create_reopt_job: (args) => {
        n += 1;
        const unrecorded = n === 2;
        return makeJob({
          id: `child-${n}`,
          title: String(args.title),
          source_ref: unrecorded ? null : `job:goat/goat:${String(args.sourceConformerIndex)}`,
          source_job_id: unrecorded ? null : "goat",
          source_note: unrecorded ? "atom 0 (C) lies 6.7e-2 Å from `job:goat/goat:1`" : null,
        });
      },
    });
    invokeMock.mockImplementation(t.impl);
    render(detail());
    await waitFor(() => expect(runOn().value).toBe("p-uni"));
    fireEvent.click(screen.getByRole("button", { name: /Re-optimize top 3/ }));
    await waitFor(() => expect(screen.getByTestId("reopt-message").textContent).toContain("3 queued"));
    const lines = screen.getAllByTestId("unrecorded-warning").map((e) => e.textContent);
    expect(lines).toEqual([`“${String(t.of("create_reopt_job")[1].title)}” створено без джерела: atom 0 (C) lies 6.7e-2 Å from \`job:goat/goat:1\``]);
  });

  // ADR-031 §8 (L4 Part B): the detail no longer carries a "створено без джерела" banner from the
  // create — the job's own card says it ("Джерело не записано — …", `source-unrecorded`), once, whether
  // the detail was opened by a create or from the list. CONTROL: put `<UnrecordedWarnings
  // lines={[createdNotice]} />` back in the detail → a second `unrecorded-warning` appears → red;
  // drop `<SourceCard>` → the card line is gone → red.
  it("says an Unrecorded job's missing source once, on its card — no banner", async () => {
    const child = makeJob({
      id: "child",
      title: "OptTS — scan",
      status: "draft",
      input_content: "! r2SCAN-3c OptTS\n* xyz 0 1\nN 0 0 0\n*\n",
      source_note: "the input has no readable `* xyz` block",
    });
    const t = fakeTauri({ child });
    invokeMock.mockImplementation(t.impl);
    render(detail({ jobId: "child" }));
    await waitFor(() => expect(screen.getByTestId("source-unrecorded").textContent).toBe("Джерело не записано — the input has no readable `* xyz` block"));
    expect(screen.queryByTestId("unrecorded-warning")).toBeNull();
    expect(t.of("get_source_chain")).toEqual([]); // no chain to read: it names no source
    cleanup();
    // A job with no source (None) shows no source card line at all.
    const plain = makeJob({ id: "plain", title: "plain", status: "draft", input_content: "! HF\n* xyz 0 1\nN 0 0 0\n*\n" });
    const t2 = fakeTauri({ plain });
    invokeMock.mockImplementation(t2.impl);
    render(detail({ jobId: "plain" }));
    await screen.findByTestId("source-card"); // the card is mounted once the job is loaded
    expect(screen.queryByTestId("source-unrecorded")).toBeNull();
    expect(screen.queryByTestId("source-chain")).toBeNull();
  });

  // Opening an ancestor or a derived job from the card only LOOKS at it (ADR-024 o27.12.1): it goes
  // through `onOpenJob`, never the run path. CONTROL (`ctl:link_open`): `onOpenJob={(id) => onOpenAndRun(id, null)}`
  // on `<SourceCard>` → `onOpenAndRun` is called and the first expectation is red.
  it("opens a chain link and a derived link without running anything", async () => {
    const child = makeJob({ id: "child", title: "OptTS — scan", status: "parsed", source_ref: "job:goat/goat:0", source_job_id: "goat" });
    const t = fakeTauri(
      { child, goat: GOAT },
      {
        get_source_chain: () => ({
          elements: [
            { id: "goat", title: "butane GOAT", status: "parsed", source_ref: null, source_note: null },
            { id: "child", title: "OptTS — scan", status: "parsed", source_ref: "job:goat/goat:0", source_note: null },
          ],
          end: { kind: "root" },
        }),
        list_derived_jobs: () => [{ id: "grand", title: "refine", status: "draft", source_ref: "job:child/scan:2" }],
      },
    );
    invokeMock.mockImplementation(t.impl);
    const onOpenJob = vi.fn();
    const onOpenAndRun = vi.fn();
    render(detail({ jobId: "child", onOpenJob, onOpenAndRun }));
    fireEvent.click(await screen.findByRole("button", { name: "goat butane GOAT" }));
    fireEvent.click(await screen.findByRole("button", { name: "grand refine" }));
    expect(onOpenAndRun).not.toHaveBeenCalled(); // [ctl:link_open]
    expect(onOpenJob.mock.calls).toEqual([["goat"], ["grand"]]); // [ctl:link_open]
    expect(t.of("submit_job")).toEqual([]);
  });
});
