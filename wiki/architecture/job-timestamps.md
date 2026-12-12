# Job timestamps — what each time is, measured (rule #10 record under ADR-024 j / o28)

Measured 2026-12-11 by a prober on the uni host (alias `uni`, user `anton`, read-only; one `/tmp` scratch
dir created and removed) and on a read-only backup copy of the real DB (`sqlite3` backup API from a
`mode=ro` connection). Serves ADR-024 Decision j and amendment o28 (A10).

## Clocks

| Fact | Value | How |
|---|---|---|
| uni vs laptop | uni **144.4 s ahead** (2026-12-11) | 5 + 3 samples of `date +%s.%N` on both sides, skew against the midpoint of the laptop reads; RTT ≈ 0.1 s |
| History | 172 s (2026-10-03, ADR-024 j); 126–148 s per day through November (from `.started` − DB `started_at` medians, i.e. skew minus observation lag) | per-day medians over 381 remote jobs |
| Sync | uni `NTPSynchronized=no`; laptop `System clock synchronized: yes` | `timedatectl` |
| Zones | uni `Etc/UTC`; laptop `Europe/Kiev` | `timedatectl` |

The offset drifts, so no per-job skew can be subtracted after the fact. Times are compared only with times
from the same host (Decision j).

## What the DB holds today (laptop clock)

- `created_at`, `started_at`, `completed_at` are naive-UTC strings `YYYY-MM-DD HH:MM:SS`, written by
  laptop code with `datetime('now')`.
- **Local jobs:** `started_at` is the spawn time — equal to `input.inp`'s mtime on 97/97 job dirs;
  `completed_at` equals the laptop-written `.exit_code`'s mtime on 95/95. Both exact.
  `(completed_at − started_at) − wall_time` (ORCA's `TOTAL RUN TIME`, seconds) on the 89 local rows that have all
  three: min −0.81, median −0.02, max +0.95 s — on whole-second stored times (orchestrator, same DB copy).
- **Remote jobs:** both are the app's observation times. 222 of 603 remote rows have `started_at` NULL
  (218 `parsed`, 2 `completed`, 2 `cancelled` that never started); the NULLs cluster on 2026-11-24 (95) and
  2026-11-27 (99) — jobs that ended between polls or while the app was down. Where set, the lag behind the
  real start (skew removed): ≤ 30 s on 365 of 381, 30 s–5 min on 3, 5 min–1 h on 9, > 1 h on 4, worst
  2 h 7 min. `completed_at` lags the real end by 1–15 s typically, worst ≈ 17 h.

## Server markers (server clock)

- **`.started`** (written by `remote/scripts/wrapper.sh`, six `key=value` lines) — its `started_at` is the
  server epoch from bash's `printf -v now '%(%s)T' -1`. It equals the file's mtime and birth time on 631 of
  631 server dirs. `printf '%(%s)T'` works in uni's `/bin/bash` 5.2.21 and fails in `dash`
  (`printf: %(: invalid directive`); the wrapper is bash.
- **`.exit_code`'s mtime is the real end.** Written by temp file + rename, so the mtime is the write time.
  Against `output.out`'s mtime: n = 619, min 0, median 0, max 1 s. `mtime − started_at` against ORCA's
  `TOTAL RUN TIME`: within ±1.12 s (min −0.877, median +0.12) on 596 jobs; 2 jobs have no `TOTAL RUN TIME`
  (a failed or cancelled ORCA).
- There is no end-time marker; a `.finished` would add nothing measurable over `.exit_code`'s mtime.

## Availability for a backfill

- **Server:** job dirs are not cleaned — 649 dirs, every one of the 603 remote DB rows has one; 631 with
  `.started`, 619 with `.exit_code`.
- **Laptop copies:** `.started` and `.exit_code` come down through `MARKERS` (`remote/sync.rs:42`), not
  `ARTIFACT_PATTERNS`, with `rsync -a --checksum` (`:167`), so mtimes are preserved: local equals server on
  601/601 `.started` and 597/597 `.exit_code`. A backfill can run from the laptop alone. Any new marker
  would have to join `MARKERS` and the server LIST together, or the fetch post-condition fails.
- Local jobs: no `.started` exists; nothing to backfill beyond copying the already exact times.
