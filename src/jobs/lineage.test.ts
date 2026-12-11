import { readdirSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { describe, expect, it } from "vitest";

import { createOptTsJob, unrecordedWarning, unrecordedWarnings, UNRECORDED_NOTE_MAX_CHARS, type SourceFrame } from "./lineage";

/** One frame of every kind, built through the TypeScript type (ADR-031 §4). */
const EVERY_KIND: Record<SourceFrame["kind"], SourceFrame> = {
  final: { kind: "final" },
  scan: { kind: "scan", k: 3 },
  neb_image: { kind: "neb_image", k: 2 },
  neb_ts: { kind: "neb_ts" },
  mode: { kind: "mode", k: 6, delta_ang: -0.5 },
};

describe("SourceFrame and createOptTsJob (ADR-031 §4)", () => {
  // The shapes Rust reads (`source_frames.json`, also read by `lineage/writer_tests.rs`). CONTROL
  // (`ctl:shared_frame_shape`): `deltaAng` in the TypeScript `mode` frame (or in the fixture) → red.
  it("builds exactly the shapes Rust reads, one of every kind", () => {
    const fixture = JSON.parse(
      readFileSync(resolve(process.cwd(), "src-tauri/tests/fixtures/lineage/source_frames.json"), "utf8"),
    ) as { accepted: unknown[] };
    expect(Object.values(EVERY_KIND), "[ctl:shared_frame_shape]").toEqual(fixture.accepted);
  });

  // CONTROL: drop `sourceFrame` from the wrapper's arguments (or send it as `source_frame`) → red.
  it("sends the four arguments create_optts_job takes, the frame as given", async () => {
    for (const frame of Object.values(EVERY_KIND)) {
      const calls: [string, Record<string, unknown> | undefined][] = [];
      const call = async <T,>(cmd: string, args?: Record<string, unknown>): Promise<T> => {
        calls.push([cmd, args]);
        return { id: "child" } as T;
      };
      await createOptTsJob({ sourceJobId: "src", sourceFrame: frame, title: "OptTS — x", inputContent: "! OptTS" }, call);
      expect(calls).toEqual([["create_optts_job", { sourceJobId: "src", sourceFrame: frame, title: "OptTS — x", inputContent: "! OptTS" }]]);
      expect(JSON.stringify(calls[0][1]?.sourceFrame)).toBe(JSON.stringify(frame));
    }
  });
});

describe("the Unrecorded warning (ADR-031 §4)", () => {
  it("is said only for an Unrecorded job, with its reason", () => {
    expect(unrecordedWarning({ source_ref: "job:a/scan:3", source_note: null })).toBeNull();
    expect(unrecordedWarning({ source_ref: null, source_note: null })).toBeNull();
    expect(unrecordedWarning({ source_ref: null, source_note: "atom 9 (I) lies 1.0e-3 Å from `job:react`" })).toBe(
      "створено без джерела: atom 9 (I) lies 1.0e-3 Å from `job:react`",
    );
  });

  // CONTROL: drop the cut → the 500-byte note is shown whole → red.
  it("is one bounded line", () => {
    const long = `first line\n${"ж".repeat(400)}`;
    const w = unrecordedWarning({ source_ref: null, source_note: long })!;
    expect(w).not.toContain("\n");
    const shown = w.slice("створено без джерела: ".length);
    expect(Array.from(shown)).toHaveLength(UNRECORDED_NOTE_MAX_CHARS);
    expect(shown.endsWith("…")).toBe(true);
    expect(shown.startsWith("first line жжж")).toBe(true);
  });

  it("names each child of a fan-out by its title", () => {
    expect(
      unrecordedWarnings([
        { title: "re-opt #1 — g", source_ref: "job:g/goat:0", source_note: null },
        { title: "re-opt #2 — g", source_ref: null, source_note: "atom 0 (C) lies 6.7e-2 Å from `job:g/goat:1`" },
        { title: "re-opt #3 — g", source_ref: null, source_note: null },
      ]),
    ).toEqual(["“re-opt #2 — g” створено без джерела: atom 0 (C) lies 6.7e-2 Å from `job:g/goat:1`"]);
  });
});

/** The code of every `.ts`/`.tsx` file under `dir`, tests excluded, comments stripped. */
function sources(dir: string, out: { file: string; code: string }[] = []) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) sources(path, out);
    else if (/\.tsx?$/.test(entry.name) && !/\.test\.tsx?$/.test(entry.name)) {
      const code = readFileSync(path, "utf8").replace(/\/\*[\s\S]*?\*\//g, "").replace(/(^|[^:])\/\/.*$/gm, "$1");
      out.push({ file: path, code });
    }
  }
  return out;
}

describe("no raw create_optts_job call (ADR-031 §4, source pin)", () => {
  // Every site goes through `createOptTsJob`, so none can forget `sourceFrame`. The command's name as
  // a string literal appears only in the wrapper — and in the test fake that answers it
  // (`fanout-test-fixtures.ts`, a `case` of its command switch, not a call). CONTROL: put back
  // `invoke<Job>("create_optts_job", { … })` in any panel → red, naming the file.
  it("names the command only in the wrapper", () => {
    const root = resolve(process.cwd(), "src");
    const files = sources(root);
    expect(files.length).toBeGreaterThan(50);
    const naming = files
      .filter((f) => /["'`]create_optts_job["'`]/.test(f.code))
      .map((f) => f.file.slice(root.length + 1))
      .sort();
    expect(naming).toEqual(["jobs/fanout-test-fixtures.ts", "jobs/lineage.ts"]);
    const fake = files.find((f) => f.file.endsWith("jobs/fanout-test-fixtures.ts"))!.code;
    expect(fake.match(/["'`]create_optts_job["'`]/g)).toEqual(['"create_optts_job"']);
    expect(fake).toMatch(/case "create_optts_job":/);
  });
});

describe("the warning reaches the Jobs list, and the detail carries none (ADR-031 §4/§8, App source pin)", () => {
  // App has no render harness; what is pinned is that New Job's notice reaches the Jobs list and that
  // no notice rides to the detail (the child's own card says it). CONTROL: drop `createdNotice` from
  // `onCreatedDraft` or from `<JobsScreen>` → red; put it back on `<JobDetailScreen>` or in
  // `openDetail`'s options → the `not` expectations are red.
  it("forwards New Job's notice to the Jobs list and none to the detail", () => {
    const app = readFileSync(resolve(process.cwd(), "src/App.tsx"), "utf8");
    expect(app).toMatch(/onOpenAndRun=\{\(id, target\) => openDetail\(id, true, target, \{ fanoutChild: true \}\)\}/);
    expect(app).toMatch(/onCreatedDraft=\{\(createdNotice\) => setScreen\(\{ kind: "jobs", createdNotice \}\)\}/);
    expect(app).toMatch(/<JobsScreen\b[^>]*createdNotice=\{screen\.createdNotice \?\? null\}/);
    // The detail carries no notice any more: the child's own card says it (ADR-031 §8, L4 Part B).
    expect(app).not.toMatch(/<JobDetailScreen\b[^>]*createdNotice/);
    expect(app).not.toMatch(/createdNotice: opts\.createdNotice/);
  });
});
