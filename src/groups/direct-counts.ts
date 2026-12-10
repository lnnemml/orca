import { invoke } from "@tauri-apps/api/core";

import type { GroupDirectCounts } from "../types";

/**
 * What is filed directly in each group (`group_direct_counts`, ADR-030 U3) — the delete
 * confirmation's counts on the Jobs and the Molecules screen alike. Read with every reload of the
 * group list. `null` when the read failed or answered something that is not a list (logged): the
 * confirmation then says "any" (`directCountsOf`), never a fabricated 0. Never throws — a failed
 * count must not fail the screen's list.
 */
export async function readDirectCounts(): Promise<GroupDirectCounts[] | null> {
  try {
    const counts = await invoke<GroupDirectCounts[]>("group_direct_counts");
    return Array.isArray(counts) ? counts : null;
  } catch (e) {
    console.error("[direct-counts] read failed", e);
    return null;
  }
}
