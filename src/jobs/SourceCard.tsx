import { useEffect, useState } from "react";

import type { Job } from "../types";
import { shortJobId } from "./job-id";
import {
  getSourceChain,
  listDerivedJobs,
  oneLineNote,
  type DerivedJob,
  type Invoke,
  type SourceChain,
} from "./lineage";
import { chainEnding, chainLinks, describeRef, type RefDescription } from "./lineage-ref";

/**
 * The job card's geometry lineage (ADR-031 §8, unit L4): **"Джерело"** — the walkable chain of where
 * this job's coordinates came from, newest last, each ancestor a link to that job — and **"Похідні
 * (N)"**, the jobs seeded from this one.
 *
 * - **Recorded** (`source_ref` set): the chain is fetched (`get_source_chain`). Each ancestor shows
 *   its short id, its title and — after a "·" — the frame of it that its successor was seeded from
 *   (`describeRef`, the numbering of the source's own panel); the raw canonical ref is that frame's
 *   tooltip. A whole-job ref (`job:<id>`) carries no frame qualifier (Anton, 2026-12-11). The old end
 *   of the chain says what is stored, never a guessed job: a deleted source with its ref, a molecule,
 *   a SMILES, a cycle, the cap, an unreadable ref as raw text, or — for an **Unrecorded ancestor** —
 *   "… (джерело не записано: <причина>)" (`chainEnding`).
 * - **Unrecorded** (`source_note` set, no ref): "Джерело не записано — <note>" in the warning tone.
 * - **None**: no "Джерело" at all (and no read: its chain is itself).
 *
 * Both reads happen **once per job open** (no polling: a stamp never changes after the insert; the
 * effect is keyed on the job's id). A failed read says so in an error line; it never shows an empty
 * chain or an empty list as if it had read nothing.
 */

type Read<T> = { state: "loading" } | { state: "ok"; value: T } | { state: "error"; message: string };

/** One frame as the card writes it after a "·": the label, or — for a ref that is not canonical — the raw text. */
function frameText(d: RefDescription | null): string | null {
  if (d === null) return null;
  return d.canonical ? d.label : d.raw;
}

/** The derived list opens by itself up to this many children; a longer one stays folded under its count. */
export const DERIVED_OPEN_MAX = 8;

export function SourceCard({
  job,
  onOpenJob,
  call,
}: {
  job: Pick<Job, "id" | "source_ref" | "source_note">;
  onOpenJob: (jobId: string) => void;
  /** `invoke`'s shape, injectable for tests; the real one by default. */
  call?: Invoke;
}) {
  const recorded = job.source_ref != null;
  const [chain, setChain] = useState<Read<SourceChain>>({ state: "loading" });
  const [derived, setDerived] = useState<Read<DerivedJob[]>>({ state: "loading" });

  // Once per job open: keyed on the id (and on whether there is a chain to read at all).
  useEffect(() => {
    let live = true;
    setChain({ state: "loading" });
    setDerived({ state: "loading" });
    if (recorded) {
      getSourceChain(job.id, call).then(
        (value) => live && setChain({ state: "ok", value }),
        (e) => live && setChain({ state: "error", message: String(e) }),
      );
    }
    listDerivedJobs(job.id, call).then(
      (value) =>
        live &&
        // A reply that is not a list is not "no children": say so.
        (Array.isArray(value)
          ? setDerived({ state: "ok", value })
          : setDerived({ state: "error", message: "unexpected reply (not a list)" })),
      (e) => live && setDerived({ state: "error", message: String(e) }),
    );
    return () => {
      live = false;
    };
    // `call` is a test seam, constant for a mounted card.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [job.id, recorded]);

  const unrecorded = job.source_ref == null && job.source_note != null;

  return (
    <div className="source-card" data-testid="source-card" style={{ marginTop: 6 }}>
      {unrecorded ? (
        <div className="banner warn" data-testid="source-unrecorded" style={{ marginTop: 6 }}>
          Джерело не записано — {oneLineNote(job.source_note ?? "")}
        </div>
      ) : null}

      {recorded ? <ChainRow read={chain} jobId={job.id} onOpenJob={onOpenJob} /> : null}

      {derived.state === "error" ? (
        <div className="banner err" data-testid="derived-error" style={{ marginTop: 6 }}>
          Не вдалося прочитати похідні задачі: {derived.message}
        </div>
      ) : derived.state === "ok" && derived.value.length > 0 ? (
        <details open={derived.value.length <= DERIVED_OPEN_MAX} data-testid="derived-jobs" style={{ marginTop: 6, fontSize: 12 }}>
          <summary>Похідні ({derived.value.length})</summary>
          <ul style={{ margin: "4px 0 0", paddingLeft: 18 }}>
            {derived.value.map((c) => (
              <li key={c.id}>
                <button type="button" className="linkish" title={c.source_ref ?? c.id} onClick={() => onOpenJob(c.id)}>
                  {shortJobId(c.id)} {c.title}
                </button>
                {c.source_ref != null ? <FrameSuffix d={describeRef(c.source_ref)} /> : null}
              </li>
            ))}
          </ul>
        </details>
      ) : null}
    </div>
  );
}

function FrameSuffix({ d }: { d: RefDescription | null }) {
  const text = frameText(d);
  if (text === null) return null;
  return (
    <span className={d?.canonical ? "muted" : "muted source-frame-raw"} title={d?.raw} data-testid="frame-label">
      {" "}
      · {text}
    </span>
  );
}

function ChainRow({ read, jobId, onOpenJob }: { read: Read<SourceChain>; jobId: string; onOpenJob: (id: string) => void }) {
  if (read.state === "loading") {
    return (
      <div className="muted" data-testid="source-chain-loading" style={{ marginTop: 6 }}>
        Джерело: …
      </div>
    );
  }
  if (read.state === "error") {
    return (
      <div className="banner err" data-testid="source-error" style={{ marginTop: 6 }}>
        Не вдалося прочитати джерело: {read.message}
      </div>
    );
  }
  const links = chainLinks(read.value);
  const ending = chainEnding(read.value);
  return (
    <div data-testid="source-chain" style={{ marginTop: 6, fontSize: 12, display: "flex", flexWrap: "wrap", gap: 4, alignItems: "baseline" }}>
      <span className="muted">Джерело:</span>
      {ending !== null ? (
        <>
          <span data-testid="source-chain-end" style={{ color: "var(--warn)" }}>
            {ending}
          </span>
          <span className="muted">→</span>
        </>
      ) : null}
      {links.map((l, i) => {
        const self = i === links.length - 1 && l.id === jobId;
        return (
          <span key={l.id} data-testid="source-chain-link">
            {self ? (
              <span data-testid="source-chain-self">ця задача</span>
            ) : (
              <>
                <button type="button" className="linkish" title={l.frame?.raw ?? l.id} onClick={() => onOpenJob(l.id)}>
                  {shortJobId(l.id)} {l.title}
                </button>
                <FrameSuffix d={l.frame} />
              </>
            )}
            {i < links.length - 1 ? <span className="muted"> →</span> : null}
          </span>
        );
      })}
    </div>
  );
}
