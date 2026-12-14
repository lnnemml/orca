//! Save plumbing — the native save dialog (user chooses the location; NEVER the job
//! dir — rule #3, enforced again in Rust) + the Rust write commands (ADR-009 owns I/O).
//! Kept thin: the pure builders (`exporters.ts`) make the content, this just persists it.

import { save, open } from "@tauri-apps/plugin-dialog";
import { invoke } from "@tauri-apps/api/core";

import type { SiExportReport, SiPlan, SiPrefixCheck, SiSeedReport } from "../types";

/** A filesystem-safe default filename: `{job}-{what}.{ext}` with spaces/odd chars tamed. */
export function exportName(jobTitle: string, what: string, ext: string): string {
  const base = (jobTitle || "job").trim().replace(/[^\w.-]+/g, "_").replace(/_+/g, "_").slice(0, 60);
  return `${base}-${what}.${ext}`;
}

/** Write text (xyz/CSV) via a save dialog. Returns false if the user cancelled. */
export async function saveText(defaultName: string, content: string, ext: string): Promise<boolean> {
  const path = await save({
    defaultPath: defaultName,
    filters: [{ name: ext.toUpperCase(), extensions: [ext] }],
  });
  if (!path) return false;
  await invoke("write_export_text", { path, content });
  return true;
}

/** Curated = only the pinned scientific-artifact allowlist; Full = the whole job dir. */
export type CopyMode = "curated" | "full";

/**
 * Export a whole job group (and its sub-groups) to a folder the user picks — a
 * self-contained, readable, UUID-traceable projection with a `manifest.json` (ADR-021).
 * The canonical `<UUID>/` dirs are untouched (the Rust command only reads them).
 * Returns the created export path, or `null` if the user cancelled the folder picker.
 */
export async function exportGroup(groupId: string, mode: CopyMode): Promise<string | null> {
  const dir = await open({ directory: true, title: "Choose export destination" });
  if (!dir || typeof dir !== "string") return null;
  return invoke<string>("export_group", { groupId, destParent: dir, copyMode: mode });
}

/**
 * Export a SINGLE open job's folder to a location the user picks — the same projection as
 * {@link exportGroup}, into a directory named after the job (slug of its title) + a
 * `manifest.json` (ADR-021 sibling). The canonical `<UUID>/` dir is untouched. Returns the
 * created export path, or `null` if the user cancelled the folder picker.
 */
export async function exportJob(jobId: string, mode: CopyMode): Promise<string | null> {
  const dir = await open({ directory: true, title: "Choose export destination" });
  if (!dir || typeof dir !== "string") return null;
  return invoke<string>("export_job", { jobId, destParent: dir, copyMode: mode });
}

/**
 * Export an EXPLICIT, possibly cross-group selection of jobs to a folder the user picks — the
 * third projection (ADR-021), into a `selected-jobs-export/` tree + a `manifest.json` whose
 * `source.group` is null (a selection is not a group) and whose per-job `group_path` preserves
 * each job's real provenance. The canonical `<UUID>/` dirs are untouched. Returns the created
 * export path, or `null` if the user cancelled the folder picker.
 */
export async function exportSelection(jobIds: string[], mode: CopyMode): Promise<string | null> {
  const dir = await open({ directory: true, title: "Choose export destination" });
  if (!dir || typeof dir !== "string") return null;
  return invoke<string>("export_selection", { jobIds, destParent: dir, copyMode: mode });
}

// --- The SI export (ADR-021 B12 amendment): typed wrappers over the four commands ---------------

/** The "For SI…" dialog's plan of a group (`si_export_plan`, read-only). */
export function siExportPlan(groupId: string): Promise<SiPlan> {
  return invoke<SiPlan>("si_export_plan", { groupId });
}

/** The export's own per-unit rule on a typed prefix (`si_check_prefix`, read-only, advisory). */
export function siCheckPrefix(groupId: string, unitId: string, typed: string): Promise<SiPrefixCheck> {
  return invoke<SiPrefixCheck>("si_check_prefix", { groupId, unitId, typed });
}

/** What `export_group_si` is asked: the prefixes per unit id, the prefixes confirmed as new
 *  numberings, and whether to export despite stale results. */
export interface SiExportRequest {
  groupId: string;
  destParent: string;
  prefixes: Record<string, string>;
  newPrefixes: string[];
  allowStale: boolean;
}

/** Run the SI export (`export_group_si`, off the IPC thread; refused while another SI run runs). */
export function exportGroupSi(req: SiExportRequest): Promise<SiExportReport> {
  return invoke<SiExportReport>("export_group_si", {
    groupId: req.groupId,
    destParent: req.destParent,
    prefixes: req.prefixes,
    newPrefixes: req.newPrefixes,
    allowStale: req.allowStale,
  });
}

/** Import stable codes from a study's INDEX.csv (`import_si_codes`; `dryRun` writes nothing). */
export function importSiCodes(csvPath: string, dryRun: boolean): Promise<SiSeedReport> {
  return invoke<SiSeedReport>("import_si_codes", { csvPath, dryRun });
}

/** The folder picker of an export. `null` if the user cancelled. */
export async function pickExportFolder(): Promise<string | null> {
  const dir = await open({ directory: true, title: "Choose export destination" });
  return typeof dir === "string" ? dir : null;
}

/** The file picker of a code import: an INDEX.csv. `null` if the user cancelled. */
export async function pickIndexCsv(): Promise<string | null> {
  const file = await open({ title: "Import codes from INDEX.csv", filters: [{ name: "CSV", extensions: ["csv"] }] });
  return typeof file === "string" ? file : null;
}

/** Write binary bytes (PNG) via a save dialog. Returns false if the user cancelled. */
export async function saveBytes(defaultName: string, bytes: Uint8Array): Promise<boolean> {
  const path = await save({
    defaultPath: defaultName,
    filters: [{ name: "PNG", extensions: ["png"] }],
  });
  if (!path) return false;
  await invoke("write_export_bytes", { path, bytes: Array.from(bytes) });
  return true;
}
