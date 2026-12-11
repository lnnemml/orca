// @vitest-environment jsdom
/**
 * The job card's geometry lineage (ADR-031 §8, L4 Part B): every chain shape, the derived list, the
 * once-per-open read and the honest failure. `invoke` is injected (`call`), so what is under test is
 * the card, not Tauri. How it looks in WebKitGTK is Anton's live gate.
 */
import { afterEach, describe, expect, it } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";

import { SourceCard, DERIVED_OPEN_MAX } from "./SourceCard";
import type { ChainElement, DerivedJob, Invoke, SourceChain } from "./lineage";

afterEach(cleanup);

const GOAT = "6ab71f69-3c2e-4d1a-9b8e-0f1e2d3c4b5a";
const TS = "d316e31a-0000-4000-8000-000000000001";
const ME = "c0ffee00-0000-4000-8000-000000000002";

const el = (id: string, title: string, source_ref: string | null, source_note: string | null = null): ChainElement => ({
  id,
  title,
  status: "completed",
  source_ref,
  source_note,
});

/** A fake `invoke` that answers the two reads and records every call. */
function fake(chain: SourceChain | Error | unknown, derived: DerivedJob[] | Error | unknown = []) {
  const calls: { cmd: string; args?: Record<string, unknown> }[] = [];
  const call: Invoke = async <T,>(cmd: string, args?: Record<string, unknown>) => {
    calls.push({ cmd, args });
    const answer = cmd === "get_source_chain" ? chain : derived;
    if (answer instanceof Error) throw answer;
    return answer as T;
  };
  return { call, calls, of: (cmd: string) => calls.filter((c) => c.cmd === cmd).length };
}

const recorded = (ref: string) => ({ id: ME, source_ref: ref, source_note: null });

describe("the 'Джерело' chain", () => {
  // CONTROL: render a chain for a None job (drop the `recorded` gate) → `get_source_chain` is called → red.
  it("a None job shows nothing, and reads no chain", async () => {
    const f = fake({ elements: [el(ME, "me", null)], end: { kind: "root" } });
    render(<SourceCard job={{ id: ME, source_ref: null, source_note: null }} onOpenJob={() => {}} call={f.call} />);
    await waitFor(() => expect(f.of("list_derived_jobs")).toBe(1));
    expect(screen.queryByTestId("source-chain")).toBeNull();
    expect(screen.queryByTestId("source-unrecorded")).toBeNull();
    expect(screen.queryByTestId("derived-jobs")).toBeNull();
    expect(f.of("get_source_chain")).toBe(0);
    // No "Джерело:" row either — not even the loading placeholder (the render gate, not just the read).
    // CONTROL (`ctl:gate`): render `<ChainRow>` for every job (`{true ? <ChainRow …`) → red.
    expect(screen.queryByTestId("source-chain-loading")).toBeNull();
    expect(screen.getByTestId("source-card").textContent).not.toContain("Джерело:");
  });

  // CONTROL: drop the `unrecorded` line, or read the note from the wrong field → red.
  it("an Unrecorded job says so, in the warning tone, with its reason", async () => {
    const f = fake(null);
    render(<SourceCard job={{ id: ME, source_ref: null, source_note: "atom 3 (C) lies  1.0e-3 Å\nfrom `job:x/scan:2`" }} onOpenJob={() => {}} call={f.call} />);
    const line = screen.getByTestId("source-unrecorded");
    expect(line.textContent).toBe("Джерело не записано — atom 3 (C) lies 1.0e-3 Å from `job:x/scan:2`");
    expect(line.className).toContain("warn");
    expect(f.of("get_source_chain")).toBe(0);
    // Its line is the whole card: no chain row, not even the placeholder (`ctl:gate`).
    expect(screen.queryByTestId("source-chain-loading")).toBeNull();
    expect(screen.queryByTestId("source-chain")).toBeNull();
    expect(screen.getByTestId("source-card").textContent).not.toContain("Джерело:");
  });

  // The §8 example: `6ab71f69 GOAT · конформер 1 → d316e31a OptTS → ця задача`.
  // CONTROL (`ctl:links`): render the elements newest-first, or the frame on the wrong element → red.
  it("a 3-job chain is newest last, each ancestor a link, the frame on the older job, the raw ref the tooltip", async () => {
    const chain: SourceChain = {
      elements: [el(GOAT, "GOAT", null), el(TS, "OptTS", `job:${GOAT}/goat:0`), el(ME, "refine", `job:${TS}`)],
      end: { kind: "root" },
    };
    const f = fake(chain);
    const opened: string[] = [];
    render(<SourceCard job={recorded(`job:${TS}`)} onOpenJob={(id) => opened.push(id)} call={f.call} />);
    const row = await screen.findByTestId("source-chain");
    expect(row.textContent).toBe("Джерело:6ab71f69 GOAT · конформер 1 →d316e31a OptTS →ця задача"); // [ctl:links]
    const buttons = within(row).getAllByRole("button");
    expect(buttons.map((b) => b.textContent)).toEqual(["6ab71f69 GOAT", "d316e31a OptTS"]);
    expect(buttons.map((b) => b.getAttribute("title"))).toEqual([`job:${GOAT}/goat:0`, `job:${TS}`]);
    expect(within(row).getByTestId("frame-label").getAttribute("title")).toBe(`job:${GOAT}/goat:0`);
    // The whole-job ref `job:<id>` has no frame qualifier: one frame label only.
    expect(within(row).getAllByTestId("frame-label")).toHaveLength(1);
    expect(within(row).getByTestId("source-chain-self").tagName).toBe("SPAN"); // not a link
    fireEvent.click(buttons[0]);
    expect(opened).toEqual([GOAT]);
    expect(within(row).queryByTestId("source-chain-end")).toBeNull(); // a true root says nothing more
  });

  // CONTROL: label with a guessed job, or drop the ref text → red.
  it("a deleted source ends the chain with the stored ref, not a guessed job", async () => {
    const chain: SourceChain = { elements: [el(ME, "refine", `job:${GOAT}/goat:0`)], end: { kind: "ref", source_ref: `job:${GOAT}/goat:0` } };
    render(<SourceCard job={recorded(`job:${GOAT}/goat:0`)} onOpenJob={() => {}} call={fake(chain).call} />);
    const end = await screen.findByTestId("source-chain-end");
    expect(end.textContent).toBe(`джерело видалено (job:${GOAT}/goat:0)`);
    expect(screen.getByTestId("source-chain").textContent).toContain("→ця задача");
  });

  it("a molecule and a SMILES end the chain with themselves", async () => {
    for (const [ref, text] of [
      ["molecule:m-7", "молекула m-7"],
      ["smiles:F/C=C/F", "SMILES F/C=C/F"],
    ] as const) {
      const chain: SourceChain = { elements: [el(ME, "from a molecule", ref)], end: { kind: "ref", source_ref: ref } };
      render(<SourceCard job={recorded(ref)} onOpenJob={() => {}} call={fake(chain).call} />);
      expect((await screen.findByTestId("source-chain-end")).textContent).toBe(text);
      cleanup();
    }
  });

  it("a cycle and the hop cap say the chain is not whole", async () => {
    const cyc: SourceChain = { elements: [el(TS, "x", `job:${ME}`), el(ME, "me", `job:${TS}`)], end: { kind: "cycle", job_id: TS } };
    render(<SourceCard job={recorded(`job:${TS}`)} onOpenJob={() => {}} call={fake(cyc).call} />);
    expect((await screen.findByTestId("source-chain-end")).textContent).toContain("зациклений на d316e31a");
    cleanup();
    const cap: SourceChain = { elements: [el(TS, "x", `job:${GOAT}`), el(ME, "me", `job:${TS}`)], end: { kind: "capped" } };
    render(<SourceCard job={recorded(`job:${TS}`)} onOpenJob={() => {}} call={fake(cap).call} />);
    expect((await screen.findByTestId("source-chain-end")).textContent).toContain("довший за 32 переходи");
  });

  // Anton, 2026-12-11: an Unrecorded oldest ancestor is shown, so a chain broken by an unrecorded
  // write is not mistaken for a true root. CONTROL (`ctl:ancestor`): make `chainEnding` return null for
  // `root` → red; drop the cut → the long note is shown whole → red.
  it("an Unrecorded oldest ancestor ends the chain with its reason (bounded)", async () => {
    const long = `atom 9 (I) lies far from the frame ${"x".repeat(400)}`;
    const chain: SourceChain = {
      elements: [el(GOAT, "edited NEB", null, long), el(TS, "OptTS", `job:${GOAT}/neb:ts`), el(ME, "refine", `job:${TS}`)],
      end: { kind: "root" },
    };
    render(<SourceCard job={recorded(`job:${TS}`)} onOpenJob={() => {}} call={fake(chain).call} />);
    const end = await screen.findByTestId("source-chain-end");
    expect(end.textContent?.startsWith("… (джерело не записано: atom 9 (I) lies far from the frame ")).toBe(true); // [ctl:ancestor]
    expect(end.textContent?.endsWith("…)")).toBe(true);
    expect(Array.from(end.textContent ?? "").length).toBeLessThan(160);
    // The ancestor is still a link, its frame labelled.
    expect(screen.getByTestId("source-chain").textContent).toContain("6ab71f69 edited NEB · TS");
  });

  // CONTROL: label a ref the parser refused → red (the card shows the raw text, never a guessed label).
  it("a stored ref that is not canonical is shown raw, never labelled", async () => {
    const chain: SourceChain = {
      elements: [el(GOAT, "GOAT", null), el(ME, "me", `job:${GOAT}/scan:007`)],
      end: { kind: "root" },
    };
    render(<SourceCard job={recorded(`job:${GOAT}/scan:007`)} onOpenJob={() => {}} call={fake(chain).call} />);
    const label = await screen.findByTestId("frame-label");
    expect(label.textContent?.trim()).toBe(`· job:${GOAT}/scan:007`);
    expect(screen.getByTestId("source-chain").textContent).not.toContain("точка");
  });

  it("a mode child's frame reads col<k>, ±δ Å", async () => {
    const chain: SourceChain = { elements: [el(TS, "TS", null), el(ME, "me", `job:${TS}/mode:6:-0.35`)], end: { kind: "root" } };
    render(<SourceCard job={recorded(`job:${TS}/mode:6:-0.35`)} onOpenJob={() => {}} call={fake(chain).call} />);
    expect((await screen.findByTestId("frame-label")).textContent?.trim()).toBe("· col6, -0.35 Å");
  });

  // CONTROL (`ctl:honest`): on a rejected read show an empty chain (or nothing) → red.
  it("a failed read says so — it never shows an empty chain", async () => {
    render(<SourceCard job={recorded(`job:${GOAT}`)} onOpenJob={() => {}} call={fake(new Error("database is locked")).call} />);
    const err = await screen.findByTestId("source-error");
    expect(err.textContent).toBe("Не вдалося прочитати джерело: Error: database is locked"); // [ctl:honest]
    expect(screen.queryByTestId("source-chain")).toBeNull();
  });

  it("shows a placeholder while the chain is being read", async () => {
    const never: Invoke = () => new Promise(() => {});
    render(<SourceCard job={recorded(`job:${GOAT}`)} onOpenJob={() => {}} call={never} />);
    expect(screen.getByTestId("source-chain-loading").textContent).toBe("Джерело: …");
  });
});

describe("'Похідні (N)'", () => {
  const child = (id: string, title: string, source_ref: string | null): DerivedJob => ({ id, title, status: "draft", source_ref });

  // CONTROL (`ctl:derived`): drop the frame label, or build it from `k` instead of `k+1` → red.
  it("lists each child: short id, title, frame label, a link, the raw ref as the tooltip", async () => {
    const kids = [
      child("aaaaaaaa-0000-4000-8000-000000000001", "OptTS — scan", `job:${ME}/scan:11`),
      child("bbbbbbbb-0000-4000-8000-000000000002", "re-opt #1", `job:${ME}/goat:0`),
      child("cccccccc-0000-4000-8000-000000000003", "NEB TS refine", `job:${ME}/neb:ts`),
      child("dddddddd-0000-4000-8000-000000000004", "whole", `job:${ME}`),
    ];
    const opened: string[] = [];
    render(<SourceCard job={{ id: ME, source_ref: null, source_note: null }} onOpenJob={(id) => opened.push(id)} call={fake(null, kids).call} />);
    const box = await screen.findByTestId("derived-jobs");
    expect(within(box).getByText("Похідні (4)")).toBeTruthy();
    const items = within(box).getAllByRole("listitem").map((li) => li.textContent);
    expect(items).toEqual(["aaaaaaaa OptTS — scan · точка 12", "bbbbbbbb re-opt #1 · конформер 1", "cccccccc NEB TS refine · TS", "dddddddd whole"]); // [ctl:derived]
    const first = within(box).getAllByRole("button")[0];
    expect(first.getAttribute("title")).toBe(`job:${ME}/scan:11`);
    fireEvent.click(first);
    expect(opened).toEqual(["aaaaaaaa-0000-4000-8000-000000000001"]);
    expect((box as HTMLDetailsElement).open).toBe(true);
  });

  it("folds a long list under its count; shows nothing for none", async () => {
    const many = Array.from({ length: DERIVED_OPEN_MAX + 1 }, (_, i) => child(`x${i}`, `t${i}`, `job:${ME}/goat:${i}`));
    render(<SourceCard job={{ id: ME, source_ref: null, source_note: null }} onOpenJob={() => {}} call={fake(null, many).call} />);
    const box = (await screen.findByTestId("derived-jobs")) as HTMLDetailsElement;
    expect(box.open).toBe(false);
    expect(within(box).getByText(`Похідні (${DERIVED_OPEN_MAX + 1})`)).toBeTruthy();
    cleanup();
    const f = fake(null, []);
    render(<SourceCard job={{ id: ME, source_ref: null, source_note: null }} onOpenJob={() => {}} call={f.call} />);
    await waitFor(() => expect(f.of("list_derived_jobs")).toBe(1));
    expect(screen.queryByTestId("derived-jobs")).toBeNull();
  });

  // CONTROL: swallow the rejection (`derived` stays an empty list) → red.
  it("a failed read, or a reply that is not a list, says so instead of showing no children", async () => {
    render(<SourceCard job={{ id: ME, source_ref: null, source_note: null }} onOpenJob={() => {}} call={fake(null, new Error("boom")).call} />);
    expect((await screen.findByTestId("derived-error")).textContent).toBe("Не вдалося прочитати похідні задачі: Error: boom");
    cleanup();
    render(<SourceCard job={{ id: ME, source_ref: null, source_note: null }} onOpenJob={() => {}} call={fake(null, null).call} />);
    expect((await screen.findByTestId("derived-error")).textContent).toContain("not a list");
  });
});

describe("one read per job open", () => {
  // CONTROL (`ctl:once`): key the effect on the whole `job` object (or add `job.source_note` etc.), so a
  // re-render with a refreshed row re-reads → red; key it on nothing → the second job is not read → red.
  it("does not read again when the same job re-renders, and reads once for another job", async () => {
    const f = fake({ elements: [el(GOAT, "GOAT", null), el(ME, "me", `job:${GOAT}`)], end: { kind: "root" } }, []);
    const job = recorded(`job:${GOAT}`);
    const { rerender } = render(<SourceCard job={job} onOpenJob={() => {}} call={f.call} />);
    await screen.findByTestId("source-chain");
    rerender(<SourceCard job={{ ...job }} onOpenJob={() => {}} call={f.call} />);
    rerender(<SourceCard job={{ ...job }} onOpenJob={() => {}} call={f.call} />);
    expect([f.of("get_source_chain"), f.of("list_derived_jobs")]).toEqual([1, 1]);
    rerender(<SourceCard job={{ ...job, id: TS }} onOpenJob={() => {}} call={f.call} />);
    await waitFor(() => expect(f.of("get_source_chain")).toBe(2));
    expect(f.calls.filter((c) => c.cmd === "get_source_chain").map((c) => c.args)).toEqual([{ jobId: ME }, { jobId: TS }]);
  });
});

