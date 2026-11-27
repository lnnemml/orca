//! The fan-out builders' `%maxcore` post-condition (ADR-024 o27.3). A fan-out child's `%maxcore` is
//! a **required** argument of its builder — the value Rust's `fitted_maxcore(target)` fitted for the
//! chosen run target — and each builder proves, after the input is built and before anything is
//! created, that the input carries exactly that value once (rule #9, like the charge check). A
//! builder that ignored its argument, or emitted a second line, would otherwise hand ORCA a
//! `%maxcore` fitted for nothing, accepted silently.
//!
//! The line locator mirrors Rust's `memory::maxcore_lines` (o26.13.5): a line whose first token,
//! `#` comment stripped, begins with `%maxcore` (any case). MiB throughout (ORCA's "MB" is MiB).

/** The `%maxcore` lines of `input`, as Rust's `maxcore_lines` finds them. */
function maxcoreLines(input: string): string[] {
  return input.split(/\r?\n/).filter((line) => {
    const first = line.split("#")[0].trim().split(/\s+/)[0] ?? "";
    return first.toLowerCase().startsWith("%maxcore");
  });
}

/**
 * Throw unless `maxcoreMib` is a positive whole number of MiB — a builder never emits `NaN` or a
 * fraction that ORCA would read differently. Called on entry, before anything is built.
 */
export function requireMaxcoreArgument(maxcoreMib: number, who: string): void {
  if (!Number.isInteger(maxcoreMib) || maxcoreMib < 1) {
    throw new Error(`${who}: %maxcore must be a positive whole number of MiB, got ${maxcoreMib} — refusing to build`);
  }
}

/**
 * The post-condition: `input` holds **exactly one** `%maxcore` line, and it states `maxcoreMib`.
 * Otherwise throw, so the child never reaches the create boundary.
 */
export function assertFanoutMaxcore(input: string, maxcoreMib: number, who: string): void {
  const lines = maxcoreLines(input);
  const tokens = lines.length === 1 ? lines[0].split("#")[0].trim().split(/\s+/) : [];
  const ok = tokens.length === 2 && tokens[0].toLowerCase() === "%maxcore" && tokens[1] === String(maxcoreMib);
  if (!ok) {
    throw new Error(
      `${who}: the built input must set %maxcore ${maxcoreMib} exactly once, but it has ` +
        `${lines.length === 0 ? "none" : lines.map((l) => JSON.stringify(l.trim())).join(", ")} — refusing to create the job`,
    );
  }
}

/** The `%maxcore` an input states, MiB, when it has exactly one readable line; else null. */
export function readMaxcoreMib(input: string): number | null {
  const lines = maxcoreLines(input);
  if (lines.length !== 1) return null;
  const tokens = lines[0].split("#")[0].trim().split(/\s+/);
  if (tokens.length !== 2 || tokens[0].toLowerCase() !== "%maxcore" || !/^[0-9]+$/.test(tokens[1])) return null;
  const mib = Number(tokens[1]);
  return mib >= 1 ? mib : null;
}
