import { invoke } from "@tauri-apps/api/core";

import { RECENT_DESTINATIONS_KEY, parseRecent, recordRecent, serializeRecent } from "./destination";

/**
 * The last-used destinations (ADR-030 §2 "Last-used"), read and written through the generic
 * `settings` table. Thin I/O over `destination.ts`'s pure parse / record / serialize. Neither
 * direction can block a create: a failed read is an empty list, a failed write is logged.
 */

/** The stored list, or `null` when `get_settings` failed (logged) — distinct from an empty list. */
async function readRecent(): Promise<string[] | null> {
  try {
    const settings = await invoke<Record<string, string> | null>("get_settings");
    return parseRecent(settings?.[RECENT_DESTINATIONS_KEY]);
  } catch (e) {
    console.error("[recent-destinations] read failed", e);
    return null;
  }
}

/** The stored list, newest first; `[]` when unset, unreadable, or not a JSON array of ids. */
export async function loadRecentDestinations(): Promise<string[]> {
  return (await readRecent()) ?? [];
}

/**
 * Record `groupId` as the newest destination: re-read the stored list (another site may have
 * recorded since this one loaded it), prepend, write back. When the read FAILS nothing is written —
 * writing `[groupId]` would overwrite a stored history it could not see. Resolves to the list as
 * written, or as it would have been (the session still sees `groupId` first); never throws.
 */
export async function rememberDestination(groupId: string): Promise<string[]> {
  const stored = await readRecent();
  const next = recordRecent(stored ?? [], groupId);
  if (stored === null) return next;
  try {
    await invoke("set_setting", { key: RECENT_DESTINATIONS_KEY, value: serializeRecent(next) });
  } catch (e) {
    console.error("[recent-destinations] write failed", e);
  }
  return next;
}
