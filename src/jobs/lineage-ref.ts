/**
 * The display parser of a stored lineage ref (ADR-031 §2/§8, unit L4): a canonical ref → its parts →
 * the label the job card shows. **Display only** — TypeScript never builds a ref (Rust's
 * `LineageRef::fmt` is the one formatter), and it never accepts a ref Rust would not.
 *
 * **Strict by construction.** Rust's `LineageRef::parse_canonical` accepts a text only if formatting
 * what it parsed gives the same text back. This parser accepts exactly the canonical texts directly:
 * an index is `0` or digits without a leading zero; a mode displacement is a signed, non-zero,
 * finite, no-exponent, shortest-round-trip decimal. Everything else is refused (`null`), and
 * {@link describeRef} then returns **no label** — the card shows the raw text, it never labels a
 * ref it could not read. Both suites read one fixture,
 * `src-tauri/tests/fixtures/lineage/lineage_refs.json` (`canonical` / `notCanonical` / `invalid`).
 *
 * **Labels use the numbering of the source's own panel** (§8), so the number on the card can be found
 * where it came from:
 * - scan: "точка k+1" — `ScanProfilePanel.tsx` shows `point {clamped + 1} / N` and exports
 *   `scan-point-${clamped + 1}` (the point file number; for a 2D source, the point-file / `.dat`
 *   row number);
 * - GOAT: "конформер k+1" — the re-opt child's title is `re-opt #${confs[i].index + 1}`
 *   (`JobDetailScreen.tsx`);
 * - NEB: "TS" for the converged TS; "образ k" with `k` as it stands — `NebBandPanel.tsx` shows
 *   `Image {clampedImage} / {nImages - 1}` and exports `neb-image-${clampedImage}`, 0-based, so `k`
 *   is **not** shifted;
 * - mode: `col<k>, <±δ> Å` — the `modeLabelOrColumn` fallback form (`col<k>`, the raw `.hess`
 *   column), then the stored signed δ. The card does not load the frequencies and never guesses a
 *   frequency table `#`;
 * - IRC (ADR-029 E7): "IRC F", "IRC B", "IRC TS" — ORCA's forward / backward direction and the IRC
 *   job's TS. Never "reactant" / "product": F and B carry no chemical meaning (ADR-029 §2).
 */

import { modeLabelOrColumn } from "../spectrum/mode-export";
import { oneLineNote, type ChainEnd, type ChainElement, type SourceChain } from "./lineage";
import { shortJobId } from "./job-id";

/** A canonical ref, parsed. Every `k` is the 0-based index Rust stores. */
export type ParsedLineageRef =
  | { kind: "job"; id: string }
  | { kind: "scan"; id: string; k: number }
  | { kind: "neb"; id: string; k: number }
  | { kind: "neb_ts"; id: string }
  | { kind: "goat"; id: string; k: number }
  /** `delta_text` is the δ as stored (`+0.3`, `-0.35`): the label uses it verbatim, never a re-format of the number. */
  | { kind: "mode"; id: string; k: number; delta_ang: number; delta_text: string }
  /** `job:<id>/irc:F|B|TS` (ADR-029 §1): an IRC direction's endpoint, or the IRC job's TS. */
  | { kind: "irc"; id: string; end: IrcEnd }
  | { kind: "molecule"; id: string }
  | { kind: "smiles"; smiles: string };

/** The three geometries of an IRC job, in Rust's canonical text (`IrcFrame::text`, `mcp/resolve.rs`). */
export type IrcEnd = "F" | "B" | "TS";
const IRC_ENDS: readonly IrcEnd[] = ["F", "B", "TS"];

/** Rust's `MAX_SMILES_CHARS` (`mcp/resolve.rs`). */
const MAX_SMILES_CHARS = 1000;

/** `ident` (`mcp/resolve.rs`): non-empty printable ASCII, no `/`, no whitespace. */
const IDENT = /^[\x21-\x2e\x30-\x7e]+$/;

/** An index in canonical form: `0`, or digits with no leading zero. Beyond 2^53 it is refused: a label of an unsafe integer could be off by one. */
function canonicalIndex(s: string): number | null {
  if (!/^(0|[1-9][0-9]*)$/.test(s)) return null;
  const n = Number(s);
  return Number.isSafeInteger(n) ? n : null;
}

/**
 * δ in canonical form (`{:+}` of a Rust `f64`): an explicit sign, then a no-exponent decimal with no
 * leading zero and no trailing fractional zero; finite and non-zero; and the shortest decimal that
 * round-trips (JavaScript's `String(x)` is that, in the range where it does not use an exponent). A δ
 * whose shortest form needs an exponent in JavaScript is refused: no writer records one (δ is a
 * displacement in Å) and its canonical text cannot be checked here.
 *
 * **Where JavaScript and Rust differ.** Both print the shortest decimal that round-trips, but for a
 * 17-digit δ at |δ| ≥ ~1.3e13 the two may pick a different last digit, so a Rust-canonical text could
 * fail the `String(abs)` comparison. The TS parser then refuses it (`null`), and
 * {@link chainEndText} shows such a stored ref as "ref не розпізнано" with the raw text — never a
 * label. No writer records a displacement that large (δ is the largest single-atom shift, in Å).
 */
function canonicalDelta(s: string): number | null {
  const m = /^([+-])((?:0|[1-9][0-9]*)(?:\.[0-9]*[1-9])?)$/.exec(s);
  if (!m) return null;
  const abs = Number(m[2]);
  if (!Number.isFinite(abs) || abs === 0) return null;
  if (String(abs) !== m[2]) return null;
  return m[1] === "-" ? -abs : abs;
}

/**
 * Parse a stored ref **only if it is canonical**. `null` for anything else — a ref Rust's
 * `parse_canonical` refuses (`scan:007`, an unsigned or `+0.30` δ, an exponent, `irc:ts`, an unknown
 * prefix), and one it would accept but this display cannot check.
 */
export function parseCanonicalRef(text: string): ParsedLineageRef | null {
  // A SMILES may contain `/` and `/mode:`, so it is matched first and whole.
  if (text.startsWith("smiles:")) {
    const smiles = text.slice("smiles:".length);
    if (smiles.length === 0 || Array.from(smiles).length > MAX_SMILES_CHARS || !/^[\x21-\x7e]+$/.test(smiles)) return null;
    return { kind: "smiles", smiles };
  }
  if (text.startsWith("molecule:")) {
    const id = text.slice("molecule:".length);
    return IDENT.test(id) ? { kind: "molecule", id } : null;
  }
  if (!text.startsWith("job:")) return null;
  const rest = text.slice("job:".length);
  const slash = rest.indexOf("/");
  if (slash < 0) return IDENT.test(rest) ? { kind: "job", id: rest } : null;
  const id = rest.slice(0, slash);
  const frame = rest.slice(slash + 1);
  if (!IDENT.test(id)) return null;
  if (frame.startsWith("scan:")) {
    const k = canonicalIndex(frame.slice("scan:".length));
    return k === null ? null : { kind: "scan", id, k };
  }
  if (frame.startsWith("goat:")) {
    const k = canonicalIndex(frame.slice("goat:".length));
    return k === null ? null : { kind: "goat", id, k };
  }
  if (frame.startsWith("neb:")) {
    const arg = frame.slice("neb:".length);
    if (arg === "ts") return { kind: "neb_ts", id };
    const k = canonicalIndex(arg);
    return k === null ? null : { kind: "neb", id, k };
  }
  if (frame.startsWith("mode:")) {
    const arg = frame.slice("mode:".length);
    const colon = arg.indexOf(":");
    if (colon < 0) return null;
    const k = canonicalIndex(arg.slice(0, colon));
    const delta_text = arg.slice(colon + 1);
    const delta_ang = canonicalDelta(delta_text);
    return k === null || delta_ang === null ? null : { kind: "mode", id, k, delta_ang, delta_text };
  }
  if (frame.startsWith("irc:")) {
    // Exactly `F`, `B` or `TS`: Rust refuses every other spelling (`irc:ts`, `irc:f`) and never normalises it.
    const end = IRC_ENDS.find((e) => e === frame.slice("irc:".length));
    return end === undefined ? null : { kind: "irc", id, end };
  }
  return null;
}

/**
 * What the card shows for a stored ref. `raw` is always the tooltip. A canonical ref gets `label`
 * (the frame's own-panel name, or null for a whole-job ref `job:<id>` — the job's final geometry,
 * which the chain shows with no frame qualifier); a ref that is **not canonical gets no label**
 * (`canonical: false`), and the card shows `raw` as it is.
 */
export type RefDescription =
  | { canonical: true; ref: ParsedLineageRef; label: string | null; raw: string }
  | { canonical: false; label: null; raw: string };

/**
 * "точка N" for the 0-based scan point `k` (the point file `N = k + 1`; for a 2D surface the `.dat`
 * row). **One function** for the card's frame label and the 2D panel's node tooltip
 * (`ScanSurface2dPanel`, `grid.nodeRow(i1, i2) − 1`), so the number on a child's card is the number
 * on the source's panel by construction.
 */
export function scanPointLabel(k: number): string {
  return `точка ${k + 1}`;
}

/** The frame label of a parsed ref (see the module docs for the numbering each one matches). */
export function frameLabel(ref: ParsedLineageRef): string | null {
  switch (ref.kind) {
    case "job":
    case "molecule":
    case "smiles":
      return null;
    case "scan":
      return scanPointLabel(ref.k);
    case "goat":
      return `конформер ${ref.k + 1}`;
    case "neb":
      return `образ ${ref.k}`;
    case "neb_ts":
      return "TS";
    case "mode":
      // No frequencies are loaded here: an empty table makes `modeLabelOrColumn` take its `col<k>` form.
      return `${modeLabelOrColumn(ref.k, [])}, ${ref.delta_text} Å`;
    case "irc":
      return `IRC ${ref.end}`;
  }
}

/** Describe a stored ref for the card; a text that is not canonical is not labelled. */
export function describeRef(raw: string): RefDescription {
  const ref = parseCanonicalRef(raw);
  return ref === null ? { canonical: false, label: null, raw } : { canonical: true, ref, label: frameLabel(ref), raw };
}

/** One chain element as the card shows it: the job, and the frame of it that the NEXT element was seeded from. */
export interface ChainLink extends ChainElement {
  /** The frame of this job its successor was seeded from; null for the last element (the job itself). */
  frame: RefDescription | null;
}

/**
 * The chain's links, **newest last**. Element `i`'s frame is the stored `source_ref` of element `i+1`
 * (a job records the frame of its source, not of itself): `6ab71f69 GOAT · конформер 1 → d316e31a
 * OptTS → ця задача` is `[{frame: "конформер 1"}, {frame: null (final geometry)}, {frame: null}]`
 * once the whole-job ref `job:<id>` is mapped to no qualifier.
 */
export function chainLinks(chain: SourceChain): ChainLink[] {
  return chain.elements.map((el, i) => {
    const next = chain.elements[i + 1];
    return { ...el, frame: next?.source_ref != null ? describeRef(next.source_ref) : null };
  });
}

/**
 * The text a chain ends with, or null when it ends at a job that names no source (a None or an
 * Unrecorded job — the latter is the card's own warning line, from the element's `source_note`).
 * What is shown is exactly what is stored, never a guessed job:
 * - a job-kind ref with no job behind it → "джерело видалено (`<ref>`)";
 * - `molecule:` → "молекула <id>"; `smiles:` → "SMILES <smiles>";
 * - a stored ref that is not canonical → "джерело <raw> (ref не розпізнано)";
 * - a cycle or a cap → says the chain is not complete.
 */
export function chainEndText(end: ChainEnd): string | null {
  switch (end.kind) {
    case "root":
      return null;
    case "cycle":
      return `ланцюг зациклений на ${shortJobId(end.job_id)} — далі не показано`;
    case "capped":
      return "ланцюг довший за 32 переходи — показано лише останні";
    case "ref": {
      const ref = parseCanonicalRef(end.source_ref);
      if (ref === null) return `джерело ${end.source_ref} (ref не розпізнано)`;
      if (ref.kind === "molecule") return `молекула ${ref.id}`;
      if (ref.kind === "smiles") return `SMILES ${ref.smiles}`;
      return `джерело видалено (${end.source_ref})`;
    }
  }
}

/** The longest ancestor note the chain shows, in characters (the stored note is at most 500 bytes). */
export const ANCESTOR_NOTE_MAX_CHARS = 120;

/**
 * What the OLD end of a chain says (ADR-031 §8, clarified 2026-12-11): {@link chainEndText} for a
 * walk that ended on a stored ref, a cycle or a cap; and, for a walk that ended at `root`, the
 * reason when that oldest ancestor is **Unrecorded** — "… (джерело не записано: <причина>)", the
 * note on one line and cut at {@link ANCESTOR_NOTE_MAX_CHARS} — so a chain broken by an unrecorded
 * write is not mistaken for a true root. `null` for a true root (a None job), and for a chain of the
 * asked job alone (its own Unrecorded line is the card's, not the chain's).
 */
export function chainEnding(chain: SourceChain): string | null {
  if (chain.end.kind !== "root") return chainEndText(chain.end);
  const oldest = chain.elements[0];
  if (chain.elements.length < 2 || oldest === undefined || oldest.source_ref != null || oldest.source_note == null) return null;
  return `… (джерело не записано: ${oneLineNote(oldest.source_note, ANCESTOR_NOTE_MAX_CHARS)})`;
}
