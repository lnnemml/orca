import { readdirSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { describe, expect, it } from "vitest";

import { modeLabelOrColumn } from "../spectrum/mode-export";
import { getSourceChain, listDerivedJobs, oneLineNote, type ChainElement, type SourceChain } from "./lineage";
import { ANCESTOR_NOTE_MAX_CHARS, chainEnding, chainEndText, chainLinks, describeRef, parseCanonicalRef, scanPointLabel } from "./lineage-ref";

/** The shared fixture `lineage/tests.rs` reads: what is canonical, what only parses, what is invalid. */
interface Fixture {
  canonical: ({ text: string; kind: string; id?: string; k?: number; delta_ang?: number; smiles?: string; end?: string })[];
  notCanonical: { text: string; canonical: string }[];
  invalid: string[];
}
const FIXTURE = JSON.parse(
  readFileSync(resolve(process.cwd(), "src-tauri/tests/fixtures/lineage/lineage_refs.json"), "utf8"),
) as Fixture;

describe("the display parser agrees with Rust's parse_canonical (shared fixture)", () => {
  // Every canonical text parses to the fields the fixture gives (the fixture is what the Rust test
  // compares its own parse to).
  it("parses every canonical text to the fixture's fields", () => {
    expect(FIXTURE.canonical.length).toBeGreaterThanOrEqual(15);
    for (const c of FIXTURE.canonical) {
      const got = parseCanonicalRef(c.text) as Record<string, unknown> | null;
      expect(got, c.text).not.toBeNull();
      const want: Record<string, unknown> = { kind: c.kind };
      for (const key of ["id", "k", "delta_ang", "smiles", "end"] as const) if (c[key] !== undefined) want[key] = c[key];
      expect(got, c.text).toMatchObject(want);
      // Nothing beyond the fixture's fields and the verbatim δ text.
      expect(Object.keys(got!).filter((k) => !(k in want) && k !== "delta_text"), c.text).toEqual([]);
    }
  });

  // CONTROL (`ctl:ts_canonical`): let `canonicalIndex` accept a leading zero, or `canonicalDelta` an
  // unsigned / `+0.30` / exponent text → this goes red naming the text.
  it("refuses what Rust's parse_canonical refuses: non-canonical texts and invalid ones", () => {
    expect(FIXTURE.notCanonical.length).toBeGreaterThanOrEqual(10);
    for (const c of FIXTURE.notCanonical) {
      expect(parseCanonicalRef(c.text), `[ctl:ts_canonical] ${c.text}`).toBeNull();
      expect(parseCanonicalRef(c.canonical), c.canonical).not.toBeNull();
    }
    expect(FIXTURE.invalid.length).toBeGreaterThanOrEqual(14);
    for (const text of FIXTURE.invalid) expect(parseCanonicalRef(text), `[ctl:ts_canonical] ${text}`).toBeNull();
  });

  it("refuses the edges of the grammar beyond the fixture", () => {
    for (const text of ["", "job:a b", "job:a/scan:1 ", " job:a", "molecule:", "molecule:a/b", "job:a/neb:TS", "job:a/neb:", "job:a/scan:9007199254740993", "job:a/mode:6:+1e21", "job:a/mode:6:+0.30000000000000001"]) {
      expect(parseCanonicalRef(text), JSON.stringify(text)).toBeNull();
    }
    // A SMILES holds `/` and even `/mode:` whole; a job id never holds `/`.
    expect(parseCanonicalRef("smiles:C/mode:1:+1")).toEqual({ kind: "smiles", smiles: "C/mode:1:+1" });
  });
});

describe("the frame labels (ADR-031 §8) use the numbering of the source's own panel", () => {
  const label = (text: string) => {
    const d = describeRef(text);
    expect(d.canonical, text).toBe(true);
    return d.label;
  };

  // CONTROL (`ctl:label_scan`): print `k` instead of `k + 1` → red.
  it("scan: 'точка k+1' (the point file number)", () => {
    expect(label("job:a/scan:0")).toBe("точка 1");
    expect(label("job:a/scan:99")).toBe("точка 100"); // [ctl:label_scan]
  });

  // CONTROL (`ctl:label_goat`): print `k` → red.
  it("GOAT: 'конформер k+1' (the re-opt title's #index+1)", () => {
    expect(label("job:a/goat:0")).toBe("конформер 1");
    expect(label("job:a/goat:12")).toBe("конформер 13"); // [ctl:label_goat]
  });

  // CONTROL (`ctl:label_neb`): print `k + 1` → red (the NEB panel's image numbers are 0-based).
  it("NEB: 'TS' for the converged TS, 'образ k' as the panel counts it (0-based)", () => {
    expect(label("job:a/neb:ts")).toBe("TS");
    expect(label("job:a/neb:3")).toBe("образ 3"); // [ctl:label_neb]
    expect(label("job:a/neb:0")).toBe("образ 0");
  });

  // CONTROL (`ctl:label_mode`): re-implement the `col` form or print an unsigned / reformatted δ → red.
  it("mode: the modeLabelOrColumn fallback form, then the stored signed δ verbatim", () => {
    expect(label("job:a/mode:6:+0.3")).toBe("col6, +0.3 Å");
    expect(label("job:a/mode:6:-0.35")).toBe("col6, -0.35 Å");
    expect(label("job:a/mode:0:+1")).toBe("col0, +1 Å");
    expect(label("job:a/mode:6:+0.30000000000000004")).toBe("col6, +0.30000000000000004 Å");
    // The form is `modeLabelOrColumn`'s own with no frequencies loaded (never a table `#`).
    expect(label("job:a/mode:6:+0.3")).toBe(`${modeLabelOrColumn(6, [])}, +0.3 Å`);
  });

  // CONTROL (`ctl:ts_irc`): drop the `irc:` branch of `parseCanonicalRef` → the three canonical IRC
  // texts of the shared fixture parse to null → the parity test above and this one are red.
  it("IRC (ADR-029 E7): 'IRC F', 'IRC B', 'IRC TS' — ORCA's direction or the TS, never reactant/product", () => {
    expect(label("job:a/irc:F")).toBe("IRC F"); // [ctl:ts_irc]
    expect(label("job:a/irc:B")).toBe("IRC B");
    expect(label("job:a/irc:TS")).toBe("IRC TS");
    expect(parseCanonicalRef("job:a/irc:TS")).toEqual({ kind: "irc", id: "a", end: "TS" });
    // Only Rust's canonical spelling: no case folding, no other word.
    for (const text of ["job:a/irc:ts", "job:a/irc:f", "job:a/irc:", "job:a/irc:FB", "job:a/irc:F ", "job:a/irc:forward"]) {
      expect(describeRef(text), text).toEqual({ canonical: false, label: null, raw: text });
    }
  });

  it("a whole job, a molecule and a SMILES have no frame label; the raw ref is always kept", () => {
    for (const text of ["job:6ab71f69-3c2e-4d1a-9b8e-0f1e2d3c4b5a", "molecule:m-7", "smiles:F/C=C/F"]) {
      const d = describeRef(text);
      expect(d).toMatchObject({ canonical: true, label: null, raw: text });
    }
    for (const c of FIXTURE.canonical) expect(describeRef(c.text).raw).toBe(c.text);
  });

  // CONTROL (`ctl:no_label`): make `describeRef` label a ref `parseCanonicalRef` refused → red. A
  // non-canonical ref gets no label and keeps its raw text for the card to show.
  it("a ref that is not canonical gets no label — the raw text is shown instead", () => {
    for (const text of [...FIXTURE.notCanonical.map((c) => c.text), ...FIXTURE.invalid]) {
      expect(describeRef(text), `[ctl:no_label] ${text}`).toEqual({ canonical: false, label: null, raw: text });
    }
  });

  // The numbering each label matches is the source panel's own: pinned to the panel's source, so a
  // panel that changes its count makes this red instead of leaving the card off by one.
  it("pins each label to the panel line it matches", () => {
    const read = (p: string) => readFileSync(resolve(process.cwd(), p), "utf8");
    expect(read("src/scan/ScanProfilePanel.tsx")).toContain("point {clamped + 1} / {points.length}"); // :178 → 'точка k+1'
    expect(read("src/scan/ScanProfilePanel.tsx")).toContain("`scan-point-${clamped + 1}`"); // :215
    expect(read("src/screens/JobDetailScreen.tsx")).toContain("`re-opt #${confs[i].index + 1} — ${job.title}`"); // :395 → 'конформер k+1'
    expect(read("src/reactions/NebBandPanel.tsx")).toContain("Image {clampedImage} / {nImages - 1}"); // :474 → 'образ k' (0-based)
    expect(read("src/reactions/NebBandPanel.tsx")).toContain("`neb-image-${clampedImage}`"); // :520
    expect(read("src/spectrum/mode-export.ts")).toContain("`col${modeIndex}`"); // the fallback → 'col k'
  });
});

// ───────────────────────────── the chain ─────────────────────────────

const el = (id: string, title: string, source_ref: string | null, source_note: string | null = null): ChainElement => ({
  id,
  title,
  status: "completed",
  source_ref,
  source_note,
});

describe("chainLinks — each element carries the frame its successor was seeded from", () => {
  const goat = "6ab71f69-3c2e-4d1a-9b8e-0f1e2d3c4b5a";
  const ts = "d316e31a-0000-4000-8000-000000000001";
  const chain: SourceChain = {
    elements: [el(goat, "GOAT", null), el(ts, "OptTS", `job:${goat}/goat:0`), el("c3", "refine", `job:${ts}`)],
    end: { kind: "root" },
  };

  it("labels the frame of the OLDER job on the older job (§8: '6ab71f69 GOAT · конформер 1 → d316e31a OptTS → ця задача')", () => {
    const links = chainLinks(chain);
    expect(links.map((l) => l.id)).toEqual([goat, ts, "c3"]);
    expect(links.map((l) => l.frame?.label ?? null)).toEqual(["конформер 1", null, null]);
    // The raw canonical ref is the tooltip of the frame.
    expect(links[0].frame?.raw).toBe(`job:${goat}/goat:0`);
    expect(links[1].frame?.raw).toBe(`job:${ts}`);
    expect(links[2].frame).toBeNull();
  });

  it("does not label a stored ref it cannot read", () => {
    const bad: SourceChain = { elements: [el("a", "A", null), el("b", "B", "job:a/scan:007")], end: { kind: "root" } };
    expect(chainLinks(bad)[0].frame).toEqual({ canonical: false, label: null, raw: "job:a/scan:007" });
  });
});

describe("chainEndText — exactly what is stored, never a guessed job", () => {
  it("a deleted source shows the ref; a molecule and a SMILES show themselves", () => {
    expect(chainEndText({ kind: "ref", source_ref: "job:6ab71f69-0000-4000-8000-000000000000/goat:0" })).toBe(
      "джерело видалено (job:6ab71f69-0000-4000-8000-000000000000/goat:0)",
    );
    expect(chainEndText({ kind: "ref", source_ref: "job:a/mode:6:+0.3" })).toBe("джерело видалено (job:a/mode:6:+0.3)");
    expect(chainEndText({ kind: "ref", source_ref: "molecule:m-7" })).toBe("молекула m-7");
    expect(chainEndText({ kind: "ref", source_ref: "smiles:F/C=C/F" })).toBe("SMILES F/C=C/F");
  });

  it("a root says nothing; a cycle and a cap say the chain is not whole; an unreadable ref is shown raw", () => {
    expect(chainEndText({ kind: "root" })).toBeNull();
    expect(chainEndText({ kind: "cycle", job_id: "13d5bd2b-362c-4ff7-87b8-35c9fa45745d" })).toContain("13d5bd2b");
    expect(chainEndText({ kind: "capped" })).toContain("32");
    // A source with no job and a ref this parser refuses is not called "deleted": it is shown as stored.
    expect(chainEndText({ kind: "ref", source_ref: "job:a/scan:007" })).toBe("джерело job:a/scan:007 (ref не розпізнано)");
  });
});

describe("chainEnding — the old end of the chain (ADR-031 §8, clarified 2026-12-11)", () => {
  const goat = "6ab71f69-3c2e-4d1a-9b8e-0f1e2d3c4b5a";
  const root = (elements: ChainElement[]): SourceChain => ({ elements, end: { kind: "root" } });

  // CONTROL (`ctl:ancestor`): return null for every `root` → the Unrecorded ancestor looks like a true root → red.
  it("an Unrecorded oldest ancestor is named with its reason, on one line, bounded", () => {
    const c = root([el(goat, "edited", null, "atom 1\n(H) lies  far"), el("c", "child", `job:${goat}`)]);
    expect(chainEnding(c)).toBe("… (джерело не записано: atom 1 (H) lies far)");
    const long = root([el(goat, "edited", null, "y".repeat(500)), el("c", "child", `job:${goat}`)]);
    const text = chainEnding(long)!;
    expect(Array.from(text).length).toBe("… (джерело не записано: )".length + ANCESTOR_NOTE_MAX_CHARS);
    expect(text.endsWith("…)")).toBe(true);
  });

  it("a true root (None), and the asked job's own Unrecorded line, add nothing", () => {
    expect(chainEnding(root([el(goat, "plain", null), el("c", "child", `job:${goat}`)]))).toBeNull();
    // A chain of the asked job alone: its Unrecorded line is the card's own, not the chain's.
    expect(chainEnding(root([el("c", "child", null, "the edit moved atom 3")]))).toBeNull();
  });

  it("every other end is chainEndText's", () => {
    const c: SourceChain = { elements: [el("c", "child", "molecule:m-7")], end: { kind: "ref", source_ref: "molecule:m-7" } };
    expect(chainEnding(c)).toBe("молекула m-7");
    expect(chainEnding({ elements: [el("c", "child", `job:${goat}`)], end: { kind: "capped" } })).toBe(chainEndText({ kind: "capped" }));
  });
});

describe("scanPointLabel and oneLineNote", () => {
  it("'точка k+1' is the one label of the card and the 2D tooltip", () => {
    expect(scanPointLabel(0)).toBe("точка 1");
    expect(scanPointLabel(99)).toBe("точка 100");
  });

  it("puts a note on one line and cuts it at a character count", () => {
    expect(oneLineNote("a\n  b\t c ")).toBe("a b c");
    expect(oneLineNote("абвгд", 3)).toBe("аб…");
    expect(oneLineNote("абв", 3)).toBe("абв");
  });
});

// ───────────────────────────── the wrappers ─────────────────────────────

describe("getSourceChain / listDerivedJobs", () => {
  // CONTROL: send `job_id` (or an extra key) → red: Tauri maps the camelCase `jobId` to Rust's `job_id`.
  it("send the one argument each command takes and return what Rust returned", async () => {
    const calls: [string, Record<string, unknown> | undefined][] = [];
    const answers: Record<string, unknown> = {
      get_source_chain: { elements: [el("a", "A", null)], end: { kind: "root" } },
      list_derived_jobs: [{ id: "b", title: "B", status: "draft", source_ref: "job:a/scan:3" }],
    };
    const call = async <T,>(cmd: string, args?: Record<string, unknown>): Promise<T> => {
      calls.push([cmd, args]);
      return answers[cmd] as T;
    };
    expect(await getSourceChain("a", call)).toEqual(answers.get_source_chain);
    expect(await listDerivedJobs("a", call)).toEqual(answers.list_derived_jobs);
    expect(calls).toEqual([
      ["get_source_chain", { jobId: "a" }],
      ["list_derived_jobs", { jobId: "a" }],
    ]);
  });
});

describe("no raw call of the two reads (source pin)", () => {
  /** The code of every non-test `.ts`/`.tsx` file under `dir`, comments stripped. */
  function code(dir: string, out: { file: string; code: string }[] = []) {
    for (const e of readdirSync(dir, { withFileTypes: true })) {
      const p = join(dir, e.name);
      if (e.isDirectory()) code(p, out);
      else if (/\.tsx?$/.test(e.name) && !/\.test\.tsx?$/.test(e.name)) {
        out.push({ file: p, code: readFileSync(p, "utf8").replace(/\/\*[\s\S]*?\*\//g, "").replace(/(^|[^:])\/\/.*$/gm, "$1") });
      }
    }
    return out;
  }

  // CONTROL: `invoke("get_source_chain", …)` in any component → red, naming the file.
  it("names each command only in the wrapper", () => {
    const root = resolve(process.cwd(), "src");
    // `list_derived_jobs` also appears as a `case` of the fan-out tests' fake Tauri (`fanout-test-fixtures.ts`),
    // an answer, not a call — the same exemption `create_optts_job` has above.
    const expected: Record<string, string[]> = {
      get_source_chain: ["jobs/lineage.ts"],
      list_derived_jobs: ["jobs/fanout-test-fixtures.ts", "jobs/lineage.ts"],
    };
    for (const cmd of Object.keys(expected)) {
      const files = code(root)
        .filter((f) => new RegExp(`["'\`]${cmd}["'\`]`).test(f.code))
        .map((f) => f.file.slice(root.length + 1));
      expect(files.sort(), cmd).toEqual(expected[cmd]);
    }
  });
});

