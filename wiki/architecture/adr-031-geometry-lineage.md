# ADR-031: Geometry lineage — where a job's coordinates came from

**Status:** **Accepted** · 2026-12-10 (Anton) — designed from the Draft of 2026-12-07; DESIGN round 1 FAIL →
revision 1 (F5 by Anton); round 2 PASS WITH FINDINGS → revision 2. Units: L1 ✅ `97bd2ae` (2026-12-10), L2 ✅ `cd94353` (2026-12-11), L3 ✅ `95dc279` (2026-12-11), L4 ✅ `5527e4a` (2026-12-11); L5 in the working tree (2026-12-11), pending verifier CODE and Anton's MCP gate.
**Relates:** [ADR-030](adr-030-organization-workspace.md) (split from its §4 at revision 3; its picker does
not read lineage), [ADR-027](adr-027-mcp-orchestration-server.md) (decision 4, the source grammar,
`mcp/resolve.rs`; the `mcp_audit` row; amended by this ADR in two places, §9),
[ADR-017](adr-017-operation-log.md) (the editor log that New Job lineage will need), ADR-029 (geometry by
operations, wave 3, not yet written — **New Job lineage belongs there**, §10),
[ADR-018](adr-018-reaction-energy-reference.md) (reference jobs: another axis, not lineage).
**Stages:** ROADMAP wave 2, C5 (the source chain on the job).

## Problem

Where a job's geometry came from is invisible in the app (pain item 6 of the research wiki's
`tooling/orcastudio-ux-job-organization.md`):

- UI-derived children carry it only in a title prefix;
- MCP jobs carry it only in the `mcp_audit` row's `source` argument (`mcp/create_job.rs:271`) and, for the
  charge only, an input comment (`mcp/assemble.rs:268`);
- only the DFT re-opt has an FK (`source_ensemble_job_id`, v15).

On 2026-12-02 a SOLVATOR was submitted from the wrong TS, and only a coordinate comparison by the
orchestrator caught it. A lineage record that is not itself checked against the coordinates would have
recorded the wrong TS as the source just as confidently.

## Decisions

Taken by Anton on 2026-12-07 when this ADR was split from ADR-030:

- **D1.** **One geometry source per job** — not the charge, method or reference source. A `job_sources`
  table with roles was rejected. (The rule also holds for molecules; see §11 for why molecules get no column
  in v1.)
- **D2.** **Rust-side writers first; New Job lineage goes with ADR-029.** The derived children
  (`create_optts_job`, `create_reopt_job`, `create_neb_job`) and MCP `create_job` hold their source
  themselves. New Job's seeds, edits, undo and trajectory frames need ADR-029's operation model.
- **D3.** **NEB records the reactant only.** The product's job is not recorded (its xyz stays in
  `aux_files_json` without an id, `jobs.rs:182`).
- **D4.** **A source that does not resolve, or whose coordinates do not match the job's, yields a job
  created without a source**, with the reason shown. It is never a refused create and never an unchecked ref.

Taken by Anton on 2026-12-10, each on the orchestrator's lean:

- **F1.** **`mode:` is in v1, written only by the Connectivity children.** Rust recomputes the displacement
  and compares coordinates (§3). It is a lineage-only kind that MCP's parser cannot produce (§2). A
  mode → molecule export does not exist and is not added.
- **F2.** **A 2D-surface node is `scan:<k>`.** `k` + 1 is the point file `input.NNN.xyz` for a 1D and a 2D
  relaxed scan alike. The resolver falls back from the 1D reader to the 2D reader, only for a 2D surface (§3).
  MCP's resolver accepts 2D nodes as a side effect (ADR-027 amendment, §9).
- **F3.** **The reason a job has no source is stored** in `jobs.source_note`, and the job card shows it.
- **F4.** **MCP `get_job` / `list_jobs` return `source_ref` and `source_note`**, as the last unit (ADR-027
  amendment, §9).

Taken by Anton on 2026-12-10 after DESIGN round 1:

- **F5.** **Existing re-opt children are backfilled by a one-shot checked pass**, not by the migration's SQL
  (§7). Each child goes through the same check as a new create. A match is Recorded; anything else stays
  None. No ref is ever stored unchecked.

## Decision

### 1. What is recorded

Three nullable columns on `jobs`, added by one migration at the **next free schema version**. A10 (real
start/end times) and ADR-030 U3 (molecules in the tree) take versions too; whichever unit lands first takes
the next number.

```sql
ALTER TABLE jobs ADD COLUMN source_ref    TEXT;
ALTER TABLE jobs ADD COLUMN source_job_id TEXT REFERENCES jobs(id)
  CHECK (source_job_id IS NULL OR source_ref IS NOT NULL);
ALTER TABLE jobs ADD COLUMN source_note   TEXT
  CHECK (source_note IS NULL OR (source_ref IS NULL AND length(CAST(source_note AS BLOB)) <= 500));
CREATE INDEX IF NOT EXISTS idx_jobs_source_job ON jobs(source_job_id);
```

**DB-level guards**, because the backfill writes by UPDATE (§7): the two CHECKs above. They follow the
codebase's **v20 form**, in which each CHECK names only its own column and earlier new ones (`db.rs:162`).
Cross-column CHECKs on `ADD COLUMN` already run in this database: v24's `grant_id … origin = 'mcp'`
(`db.rs:142`) and v25's `mcp_target` (`:166`). `source_job_id` (added after `source_ref`) carries "no id
without a ref", and `source_note` (added last) carries "not both" and the 500-byte bound. A negative-control
test writes each violating row and expects the write to fail.

A job is in exactly one of three states:

| State | `source_ref` | `source_job_id` | `source_note` | Meaning |
|---|---|---|---|---|
| **Recorded** | the canonical ref (§2) | `f(source_ref)` or `NULL` | `NULL` | its coordinates were checked equal to the source's (§3) |
| **Unrecorded** | `NULL` | `NULL` | the reason (≤ 500 bytes, cut at a char boundary by `SourceStamp::unrecorded`) | a writer claimed a source, and it did not resolve or did not match (D4) |
| **None** | `NULL` | `NULL` | `NULL` | no writer claimed a source: New Job, older jobs, file imports |

The three states are **one Rust type**, `SourceStamp { Recorded { source_ref, source_job_id }, Unrecorded {
note }, None }`. It is the only value the job insert (§5) and the backfill writer (§7) take, so "ref and note both set"
cannot be represented in Rust. The guards above hold the same rule in the database. A test pins that every
insert path goes through it.

**`source_job_id` is a pure function of the ref.** The writer computes it and no caller supplies it:

- for every job kind (`job:`, `/scan:`, `/neb:`, `/goat:`, `/mode:`), it is the ref's `<id>`;
- for `molecule:` and `smiles:`, it is `NULL`.

The invariant is **`source_job_id ∈ {f(source_ref), NULL}`**. It is `NULL` only for those two kinds, or
after the source job was deleted (§6). In that case the ref stays, and the card shows "джерело видалено"
with the ref.

The FK has **no `ON DELETE` action**, by the codebase's pattern (v15, `delete_job_conn`): the one delete path
nulls the column explicitly, and a path that forgets fails loudly on the enforced FK (SQLite 787). It does
not silently keep a dangling id.

The chain is **acyclic by construction**: `source_job_id` is set once, at the insert, to a job that already
exists, and ids are never reused. The chain reader still caps hops and keeps a visited set (§8).

**Never rewritten.** A job's stamp is written by its insert (or by the backfill, §7) and never updated,
except for the nulling of `source_job_id` on delete. The input is immutable, so its source is too.

### 2. The ref grammar and its canonical form

**MCP's type is unchanged.** `SourceRef` and `SourceRef::parse` (`resolve.rs:69`, `:96`) are MCP's grammar
and stay exactly as they are, apart from F2's resolver change (§3), which changes no syntax.

**Lineage has its own type**, which wraps MCP's:

```rust
pub enum LineageRef {
    Mcp(SourceRef),                              // job:, /scan:, /neb:, /goat:, molecule:, smiles:
    Mode { id: String, k: usize, delta_ang: f64 },  // job:<id>/mode:<k>:<±δ>  — lineage only (F1)
}
```

`create_job` holds only a `SourceRef`, so **MCP cannot accept `mode:` without a code change that is visible
in the types**. Its parser is not touched. A test pins that `SourceRef::parse("job:x/mode:6:+0.3")` is an
error.

**Canonical `Display`** (one function, `LineageRef::fmt`):

| Kind | Canonical text | Notes |
|---|---|---|
| final geometry | `job:<id>` | |
| scan point | `job:<id>/scan:<k>` | `k` 0-based; point file `k+1`; 1D or 2D (F2) |
| NEB image / TS | `job:<id>/neb:<k>`, `job:<id>/neb:ts` | `k` 0-based MEP index |
| GOAT member | `job:<id>/goat:<k>` | `k` 0-based (`source_conformer_index`) |
| mode displacement | `job:<id>/mode:<k>:<δ>` | see below |
| molecule | `molecule:<id>` | MCP only in v1 |
| SMILES | `smiles:<s>` | MCP only |

- **`k`** is printed as a decimal `usize` with no leading zeros. Today `index()` accepts `007`, and the
  canonical form of that input is `7`.
- **The mode index `k`** is the **0-based column of the `.hess` `$normal_modes` matrix**, trans/rot zero
  modes included. It is the same index as `get_mode`'s `mode_index` and `mode_column` (`mcp/tools/mode.rs:99`),
  and the same as `ConnectivityPanel`'s `imagIdx` (`ConnectivityPanel.tsx:111`). It is **not** the frequency
  table's `#` or `i<k>` label (`mode-export.ts:55-64`).
- **`δ`** is the **signed largest single-atom displacement in Å**. It is exactly the `deltaAngstrom` of
  `displaceAlongImaginaryMode` (`mode.ts:286-315`), with the sign carrying the phase: `+δ` for the forward
  child (sin = +1) and `−δ` for the backward child (sin = −1). It is printed as Rust's `format!("{:+}", δ)`:
  - an explicit sign;
  - the shortest decimal that round-trips the `f64` exactly;
  - no exponent.

  For example, `+0.3` and `-0.35`. A δ that is not finite, or is zero, is not recorded (§3).

**The canonical round-trip is a post-condition on our own format (rule #9).** Each writer formats its ref and
asserts `LineageRef::parse_canonical(&text) == Ok(self)`. `parse_canonical` accepts a string only if
re-formatting what it parsed gives back the same string. So `job:a/scan:007` and `job:a/mode:6:0.3` (no sign)
are rejected. A failed assertion is an internal error that refuses the create; it is a bug, not a
non-match.

The tests cover, as a property:

- `parse_canonical(display(r)) == r` over every kind;
- δ round-trips at the edges: `0.1`, `1.5`, the shortest repr of a value like `0.1 + 0.2`, and a negative
  value.

**The TypeScript side** has a display-only parser that turns a stored ref into the card's label (§8). It is
tested against **one shared fixture file** that the Rust round-trip test also reads, the same parity pattern
as the charge locator (ADR-027 decision 4). TypeScript never builds a ref.

### 3. Resolution and the post-condition

Every Rust writer except MCP (which keeps its own check, §9) decides its `SourceStamp` with one function:

```rust
fn stamp_for(conn: &Connection, claimed: &LineageRef, input: &str) -> Result<SourceStamp, AppError>
```

It runs **on the connection its caller already holds**. It does not call `resolve_source`, which takes the
lock again (`resolve.rs:385`). It runs **before the insert** and reads only.

It has two callers: each derived command, on the connection it holds under `db.lock()`; and the startup
backfill pass (§7), on the setup connection before it is managed (`lib.rs:73-77`).

**Step 1 — resolve the claimed ref to atoms.**

- `Mcp(r)` for a job kind calls `resolve_db_conn(conn, r, &text)` (`resolve.rs:314`, `pub(crate)`).
  - `Err(e)` gives **Unrecorded**: "the source `<ref>` does not resolve: `<e>`".
  - `Ok` with an **empty atom list** gives **Unrecorded**: "source job `<id>` did not end in success
    (`<status>`)". The resolver returns an empty list for a source that is not terminal-success
    (`resolve.rs:344`). This covers a 2D scan that failed or is still running: its panel shows anyway
    (`JobDetailScreen.tsx:845`), and a refine from it is created without a source, saying why.
  - The resolver's own element check against the source job's input (`check_elements`, `resolve.rs:238`)
    still runs whenever the source job's charge line reads (`resolve.rs:348`). Step 2's comparison does not
    depend on it.
  - `resolve_db_conn` turns every error into a string, a DB read error included, so any failure inside it
    gives Unrecorded.
- **The scan branch (F2).** `job_geometry`'s `Scan` arm (`resolve.rs:267`) calls `read_scan_geometries`. When
  that returns `Ok(None)`, the arm tries **`read_scan_surface(job.job_dir)`** (`results.rs:1322`). It takes
  `geometries[k]` **only if the `.dat`'s first non-empty row has exactly three numeric tokens** (two scan
  coordinates and the energy; a 1D `.dat` has two, e.g. fixture `scan-ethane-cc/input.relaxscanact.dat`). The
  1D reader stands down on three or more (`dat_is_multicoordinate`, `parse/relaxscan.rs:248-264`). L1 makes
  both read **one shared column-count helper**: the 1D reader keeps `>= 3`, the gate requires `== 3`, so a 3D
  scan is refused by the gate. Otherwise it is the existing
  "not a relaxed scan with stored points" error. `read_scan_surface`'s identity seam is `geometries[NNN-1]` = `input.NNN.xyz`, the same
  file `read_scan_geometries` reads for point `NNN`, so `scan:<k>` means the same file in both. An index
  past the end is the existing "has scan points 0..n, not k" error.
  - Why the gate: `read_scan_surface` is gated on the `.dat` existing (`results.rs:1328`), not on the scan
    being 2D. Without the gate, a 1D scan whose stored profile is missing would also start resolving, and
    MCP refuses such a scan today (R4). A 2D scan legitimately stores no `results.scan`
    (`results.rs:1311-1313`). The UI's 2D gate is the input's two scan coordinates (`JobDetailScreen.tsx:845`);
    the `.dat` column count records the same fact in ORCA's own output, and Rust already reads it.
  - Tests: a 2D node resolves; a 1D scan with no stored profile is still refused.
  - The 2D panel's own count assert (`ScanSurface2dPanel.tsx:122`) stays as it is.
- **`Mode { id, k, delta_ang }` (F1)** is resolved in Rust, independently of the TypeScript that built the
  input:
  1. It calls `resolve_db_conn(conn, &SourceRef::Job { id }, …)`, which gives the base geometry
     (`final_geometry`), the terminal-success gate and the element check against the TS job's input.
  2. It reads `results.frequencies` (`FrequenciesJson`, `results.rs:119`) and calls
     **`mode_column(&f, k)`** (`mcp/tools/mode.rs:99`). That is the one place the `.hess` layout is written
     down, with its post-conditions: n = 3N, n² entries, frequency ≠ 0, Σv² = 1 within 1e-6, and an atom
     cap. A refusal there gives Unrecorded with its text.
  3. It requires `f.elements == final_geometry.elements`, as `get_mode` does, and gives Unrecorded when
     `outside_hess_frame(&job.input_content)` (`mcp/tools/mode.rs:254`) names a reason (a NEB variant,
     `UseSym`).
  4. It computes `x_a = base_a + (δ / vmax) · v_a`, with `vmax = max_a |v_a|`, the largest **atomic
     tri-vector norm** (`mode.ts:125`, `maxAtomicNorm`). A `vmax` of 0, or a δ that is not finite or is
     0, gives Unrecorded.

  This formula is a **deliberate second implementation** of `modeFrameCoords` at phase ¼ or ¾. A
  post-condition must recompute, not call the code it checks (rule #9). The base is `final_geometry` on both
  sides, so the ref truthfully names what the input holds. That the `.hess` frame differs from
  `final_geometry` only by a pure translation is measured for plain jobs (`parse-sources.md`) and not for
  the cases `outside_hess_frame` names, which step 3 therefore excludes.

**Step 2 — compare with what ORCA will run.** The derived commands receive only the input text
(`create_reopt_job` `jobs.rs:681`, `create_optts_job` `:707`, `create_neb_job` `:722`: ids and the input
text only). Its inline `* xyz` block is what ORCA runs, so that is what is compared:
`read_coordinate_block(input)` (`assemble.rs:127`, strict).

- An input with no readable inline block (an `* xyzfile` input, a row that is not an element and three
  numbers) gives **Unrecorded**: "the input has no readable `* xyz` block".
- Otherwise the comparison checks:
  - the same atom count;
  - the same element sequence (`normalise_element`);
  - **max over atoms and components |Δ| ≤ `COORD_TOLERANCE_ANG` (1e-6 Å)**, the constant MCP's assembly
    check already uses (`assemble.rs:31`).

  The first failure names the atom and the distance, for example: "atom 4 (C) lies 1.2e-1 Å from
  `job:6ab7…/scan:3`". The comparison loop is **factored out of `assemble::verify`** (`assemble.rs:170-189`)
  into one shared helper; it is not written a second time.
- **Why 1e-6 Å is the right threshold.** Every builder that feeds these commands emits through the scene
  emitter, which writes `toFixed(8)` (`scene.ts:96`), so a faithful round-trip is off by at most 5e-9 Å.
  Adjacent frames (k±1) of a scan, a NEB band or a GOAT ensemble differ by hundredths of an Å or more, and
  another mode or the opposite sign by about δ. The threshold has more than two orders of magnitude of
  margin on both sides. The comparison is per component, not an RMSD after superposition: the ref claims
  *these* coordinates, not this shape.

**Outcomes.** A match gives `Recorded { source_ref: display(claimed), source_job_id: f(claimed) }`. Anything
else gives `Unrecorded { note }`, and the create **goes on** (D4). This includes a read error inside the
resolver. Exactly one lineage failure refuses the create: the canonical round-trip assertion (§2), which is
a bug in our own format, not a fact about the source. Errors outside lineage (the insert itself) refuse as
any command error does today.
*Clarification (2026-12-11, L3; Anton's decision):* that refusal is the UI derived creates' and the backfill's
(which counts it). MCP's step A does not refuse on it: an MCP source that passed MCP's parse but fails lineage's
own canonical check is written **Unrecorded** with the reason, and the job is created (D4) — see §9.

**No race for the UI writers.** Each derived command holds `db.lock()` from its first read to its last write
(`jobs.rs:688`, `:713`, `:730`), so the source resolved by `stamp_for` cannot be deleted before the insert.

**Negative controls** (in the units; each must go red):

| Writer | Control |
|---|---|
| scan profile | the input built from `geometries[k+1]` with the ref `scan:<k>` |
| 2D node | row ± 1 |
| GOAT re-opt | member ± 1 |
| NEB | the reactant buffer with one atom moved by 1e-3 Å |
| mode | `k ± 1` (another mode); the opposite sign; δ × 1.001 |
| any | an `* xyzfile` input |

The matching green controls:

- the faithful input, which is off only by `toFixed(8)`;
- a 2D node read through the fallback;
- a backward child at `−δ`.

### 4. The writers (v1)

| Command | New or changed argument | Claimed ref | Compared against |
|---|---|---|---|
| `create_optts_job` | **gains `source_frame: SourceFrame`** (required) | built by Rust from `source_job_id` + frame | the resolved frame |
| `create_reopt_job` | none | `job:<source_ensemble_job_id>/goat:<source_conformer_index>` | ensemble member k |
| `create_neb_job` | none | `job:<reactant_job_id>` (D3) | the reactant's `final_geometry` |
| MCP `create_job` | none | the canonical form of the parsed `source` | MCP's own check, §9 |

`SourceFrame` is a tagged serde enum. It is never a free-text ref, so a caller cannot write an arbitrary
string:

```rust
#[serde(tag = "kind", rename_all = "snake_case")]
enum SourceFrame { Final, Scan { k: usize }, NebImage { k: usize }, NebTs, Mode { k: usize, delta_ang: f64 } }
```

*Clarification (2026-12-11, L3):* in the code `Final` and `NebTs` are empty struct variants (`Final {}`,
`NebTs {}`) and the enum carries `deny_unknown_fields`. serde applies that attribute to a struct variant of an
internally tagged enum but not to a unit variant, so with unit variants `{"kind":"final","k":3}` read as
`Final` (measured by the frame test). The JSON shapes are unchanged.

*Clarification (2026-12-11, L3):* a source job that does not exist is a **referential** error: all three
derived commands (`create_optts_job`, `create_reopt_job`, `create_neb_job`) refuse it with `NotFound` before any
stamp is decided, as they did before lineage, and nothing is created. A source job that exists but whose claimed
frame does not resolve (a failed or running source, a missing scan point, a mode `mode_column` refuses) or does
not match the input is **Unrecorded**, and the job is created (D4).

It is **required**. A forgotten argument fails `invoke` at run time (a missing Tauri argument), not at
compile time: `invoke` arguments are untyped, and the vitest mocks (`fanout-test-fixtures.ts:164`) would
not notice. So L3 adds **one typed wrapper**, `createOptTsJob({ sourceJobId, sourceFrame, title, inputContent
})`, used by every site, and a test that no raw `invoke("create_optts_job"` remains outside it. The
`invoke` key is `sourceFrame` (Tauri's camelCase of `source_frame`). The call sites are:

- **Scan profile** (`ScanProfilePanel.tsx:259`): `{kind:"scan", k: tsIndex}`. `seed = geometries[tsIndex]`,
  the same 0-based index; the panel shows it as "point `k+1`" (`:177`).
- **2D node** (`ScanSurface2dPanel.tsx:148`): `{kind:"scan", k: row - 1}`, where `row` is `grid.nodeRow(i1,
  i2)`, the 1-based point-file number, and `seed = geometries[row - 1]` (`:134-135`).
- **NEB band** (`NebBandPanel.tsx:614`): `{kind:"neb_ts"}`. `seed = neb.ts_geometry`.
- **Connectivity** (`ConnectivityPanel.tsx:211`): child 0 gets `{kind:"mode", k: imagIdx, delta_ang:
  +delta}` and child 1 gets `{kind:"mode", k: imagIdx, delta_ang: -delta}`. These match
  `buildConnectivityChildren`'s forward/backward order (`connectivity.ts:83`). The panel keeps `imagIdx`
  next to the vector it already computes (`:109-118`).
- `runOptTsRefine` (`fanout-refine.ts`) passes the frame through to the `create` closure. A
  `{kind:"neb_image", k}` and `{kind:"final"}` have **no v1 caller**. They exist so the frame type covers the
  grammar, and each has a resolver test.

`create_neb_job` from New Job (`NewJobScreen.tsx:1466`) is a Rust writer that holds its source (D2). The
reactant block in its input is the user-editable generated buffer (`pendingNeb` survives typing,
`new-job-draft.ts:313-314`, `nebRouteOf`). That is why only the coordinate comparison keeps the ref honest: an edited buffer
gives Unrecorded ("atom 3 lies … from `job:<reactant>`"), and the NEB job is still created (D4).

**Each command returns the `Job`**, now carrying the three fields. The calling panel shows a one-line warning
when the returned job is Unrecorded ("створено без джерела: …"), so the reason is seen at the click as well as
on the card.
*Clarification (2026-12-11, L3 Part B):* where the click navigates away, the panel is gone by the time the
create returns (a refine opens its child's detail, which is keyed by the job id and remounts; New Job leaves for
the detail or the Jobs list). There the creator passes the line on with the navigation and the screen the click
lands on shows it once: a refine's child detail (`createdNotice` through `onOpenAndRun`), New Job's Create &
Run detail, New Job's Create → the Jobs list's notice. *(The two detail cases are superseded by §8's L4
clarification: the detail's card says it.)* The fan-outs that stay on their page (the DFT re-opt in
Job detail, the Connectivity panel) show one line per Unrecorded child, named by its title, under their report.
The note is shown on one line, cut at 200 characters.

**`create_reopt_job` takes an `i64` index** (`jobs.rs:684`). A negative index gives Unrecorded ("conformer
index `<i>` is not a 0-based index"). The v15 pair is still written as today.

### 5. One insert, so the stamp is atomic by construction

The derived commands today are several auto-committed statements: the INSERT, then UPDATEs for the FK pair,
`aux_files_json`, the pathway and the group (`jobs.rs:80-196`). The stamp does not add another UPDATE. The
insert gains it:

- `create_job_conn` becomes a thin wrapper over **`create_job_with_source_conn(conn, title, input, scene_json,
  scene_log_json, stamp: &SourceStamp)`**, whose one INSERT also writes `source_ref`, `source_job_id` and
  `source_note`.
- The roughly 50 existing call sites, tests included, keep `create_job_conn`, which passes `SourceStamp::None`.

This follows the precedent of `scene_json` + `scene_log_json` ("written by the SAME INSERT — atomic by
construction", `jobs.rs:49-51`). A job therefore never exists with its source still undecided, whatever
happens to the later UPDATEs.

MCP step A calls the same function inside its existing transaction (`steps.rs:385`). MCP resolves its source
before step A, outside the lock (`create_job.rs:338` vs `:347`), so the source job can be deleted in between.
Inside step A's transaction, `source_job_id` is therefore written **only if that job still exists**.
Otherwise it is `NULL` with the ref kept: the deleted-source state of §6, reached early. Without this, the
INSERT would hit the FK (787) and a lineage race would refuse an MCP create. A test deletes the source
between the resolve and step A.

### 6. Deleting a source job

`delete_job_conn` (`jobs.rs:494`), the one delete path, gains in its existing transaction, next to the v15
nulling (`:520-524`):

```sql
UPDATE jobs SET source_job_id = NULL WHERE source_job_id = ?1
```

`source_ref` and `source_note` are kept, so the card can still say what the source was. A test deletes a source
and asserts the child keeps its ref, loses its id, and that the delete succeeds. A control without the nulling
gets the 787 error (the pattern of `jobs.rs:2468`).

### 7. Backfill — one startup pass

The migration adds the schema only. **Both backfills run in one pass, `backfill_sources_conn`**:

- **When it runs.** It runs at app start, between `init_db` and `app.manage(DbState(..))`, beside
  `reconcile_on_startup` (`lib.rs:73-77`), on the plain setup connection.
- **It never fails setup.** It returns `()`. Any `Err` for one job, whether the canonical-format assertion or a
  DB read, is logged and counted, that job stays None, and the pass goes on.
  *Clarification (2026-12-11, L3; L2 verifier LOW-3):* the pass returns a `BackfillReport` (its counts and
  `completed`), not `()`. It still never fails: `completed` is false only when a part could not list its rows,
  and it is what the marker below is set from.
- **When it is marked done.** A settings key (`lineage_backfill`) is set only after a run that completed. It
  is wired in **L3** Part B, once the writers exist, so no re-opt or MCP job created between L2 and L3 can
  fall between the backfill and the writers.
- **How it writes.** It writes only **Recorded** stamps, only where all three columns are `NULL`, and only
  through one writer, `write_backfilled_stamp_conn(conn, job_id, &SourceStamp)` (an UPDATE that takes the
  same type). So it is idempotent, and the DB guards of §1 hold.
- **What it reports.** One stderr line with the counts, each count asserted by a test.

The two parts:

- **Re-opt children: checked now (F5).** For each job with `source_ensemble_job_id IS NOT NULL AND
  source_conformer_index IS NOT NULL` and no stamp:
  - the claimed ref is `job:<source_ensemble_job_id>/goat:<source_conformer_index>` (both 0-based);
  - the child's own `input_content` goes through **`stamp_for`**, the check a new create runs (§3). It
    resolves the ensemble member from the GOAT job's directory and compares coordinates within 1e-6 Å;
  - **Recorded** is written; **anything else leaves the job None**. That covers a missing or remote-only
    directory, a non-match and a negative index. Nothing was claimed and refused at a create, so no note
    is invented.

  The counts are recorded, unreadable, non-match and error. The ensemble text may be read once per GOAT job.
  A re-run finds every Recorded row already stamped and redoes only the rest, so the marker only saves the
  file reads.
- **MCP jobs: from the audit.** For each `job_id` that still exists in
  `jobs`, take the **lowest-id** `mcp_audit` row with:
  - `tool = 'create_job'`;
  - that `job_id`;
  - `disposition IN ('proposed','submitted')`;
  - `args` that is a JSON object with a string `source`.

  This skips:
  - the step-C outcome row, a later duplicate with the same args (`steps.rs:527`);
  - the reconciliation row, whose args are `{"outcome_of":"reconciliation"}` (`steps.rs:599`) and which has
    no `source`.

  The value goes through `SourceRef::parse` and then `LineageRef::Mcp(..)`'s canonical `Display`. `source` was
  bounded at 1024 raw bytes before step A (`create_job.rs:251`). The audit's `clip` (`:271`) counts
  JSON-escaped length (`tools/mod.rs:191`), so a source with escaped characters (a SMILES with `\`) can be
  cut. A cut value ends in `…`, fails to parse, and is counted, not stored. Not-JSON args and refs that do not
  parse are **counted, not stored**. `source_job_id` is
  set only if that job exists; FKs are enforced, and a dangling id would fail that UPDATE with 787.
- **The audit-row control** needs a fixture whose step-A and step-C rows differ in `source`. A fixture where
  they agree cannot tell which row was chosen.

**Every backfilled ref is checked.**

- An MCP ref was coordinate-checked at its create, by the assembly's re-parse against the resolved atoms
  (`assemble.rs:170-189`). The backfill restores the record of a check that already happened. A job is in
  the audit only because step A assembled it.
- A re-opt ref is checked by the pass itself, now, against the files. A re-opt child whose GOAT directory
  is gone stays None: that is honest absence, not a guess.

Titles and input comments are not parsed. Jobs created by New Job, and every other job created before L3
that neither part reaches, stay **None** rather than a guess.

### 8. The job card

- **"Джерело"** is a walkable chain, newest last, each element a link: `6ab71f69 GOAT · конформер 1 →
  d316e31a OptTS → ця задача`.
  - It comes from a new read command, `get_source_chain(job_id)`. The command follows `source_job_id`, caps at
    32 hops, keeps a visited set, and returns `{id, title, status, source_ref, source_note}` per element.
  - The walk stops at a `NULL` `source_job_id`. If that element still has a `source_ref` (a deleted source, a
    `molecule:` or a `smiles:` ref), the chain ends with that ref as text: "джерело видалено (`job:…/goat:0`)",
    "молекула `…`", "SMILES `…`".
- **Unrecorded** shows "Джерело не записано — `<source_note>`" in the warning tone.
- **None** shows nothing.
- **"Похідні (N)"** comes from a new read command, `list_derived_jobs(job_id)`
  (`WHERE source_job_id = ?`, on the index): each child's short id, title and frame label.
- **Labels.**
  - The label of a frame uses the numbering the **source's own panel** shows: scan "точка k+1"
    (`ScanProfilePanel.tsx:177`; for a 2D source this is the point-file / `.dat` row number, and L4 adds
    "точка N" to the 2D panel's node tooltip so the number can be found there), GOAT "конформер k+1" (the re-opt title `#index+1`,
    `JobDetailScreen.tsx:386`), NEB "TS" or "образ k".
  - A mode shows `col k, +0.3 Å`, the `modeLabelOrColumn` fallback form (`mode-export.ts`). The card does not
    load the frequencies, and a table `#` is never guessed.
  - The raw canonical ref is always the tooltip.
- The card fetches the chain once per job open. No polling: a stamp never changes after the insert.

*Clarification (2026-12-11, L4 Part B; Anton's decisions):*
1. **A whole-job ref `job:<id>` shows no frame qualifier.** The element is its id and title only
   (`d316e31a OptTS`); a frame label follows a "·" only for `scan`, `neb`, `goat` and `mode` refs.
2. **An Unrecorded oldest ancestor is shown.** When the walk ends at a job that names no source and that job
   carries a `source_note`, the chain ends with "… (джерело не записано: <причина>)" beside that ancestor (the
   note on one line, cut at 120 characters), so a chain broken by an unrecorded write is not mistaken for a true
   root. A None ancestor ends the chain silently; the asked job's own Unrecorded line stays the card's
   "Джерело не записано — <source_note>".
3. **The card replaces the create-time banner on the detail.** With the card on the detail, the Unrecorded line
   of §8 is the one place a child's missing source is said there. The "створено без джерела" notice that a create
   passed on with its navigation (§4's L3 Part B clarification: `createdNotice` through `onOpenAndRun` and New Job's
   `onOpenDetail`) is no longer carried to the detail. It stays where no card is in view: New Job's Create → the
   Jobs list's notice, the per-child lines of the DFT re-opt and Connectivity fan-outs, and the refine panel's
   failure report when the child was created but not opened.
4. **The end texts** are plain strings: "джерело видалено (<ref>)", "молекула <id>", "SMILES <s>", a cycle or the
   32-hop cap saying the chain is not whole, and a stored ref the display parser cannot read (not canonical) shown
   as it is with "ref не розпізнано" — never labelled.

### 9. MCP

- **`create_job` writes Recorded** through `create_job_with_source_conn` in step A. The ref is the canonical
  `Display` of the parsed `source`.
- **No second resolve.** Its post-condition is the assembly's existing re-parse: count, elements,
  coordinates within 1e-6 Å, charge and multiplicity against the atoms resolved before step A
  (`assemble.rs:170-189`). That check is cited, not repeated.
- MCP never writes Unrecorded. A source that does not resolve is refused (R4), as ADR-027 decision 4 already
  says. D4 governs the UI's derived creates, which used to have no source check at all. It does not change
  MCP's refusal.
  *Clarification (2026-12-11, L3; Anton's decision):* one case is Unrecorded, not refused. A source that passed
  MCP's parse (so it resolved and the assembly's re-parse checked the input against it) but fails lineage's own
  canonical check (§2) is written **Unrecorded** with the reason, and the job is created (D4). The stamp is
  decided inside step A, before the charge, and must not fail (`mcp_source_stamp`). The case is unreachable for a
  source `resolve_source` parsed (pinned by a test); it is a bug in our format, not a fact about the source. A
  source that does not resolve is still refused (R4).
- **ADR-027 amendment 1 (F2).** Decision 4's `job:<id>/scan:<k>` reads "scan frame k: `read_scan_geometries`,
  or for a 2D relaxed surface (a three-column `.dat`), `read_scan_surface` point `k+1`". Its classification
  is unchanged: `ScanFrame`, `converged: None`, so a Freq from it is PROPOSED.
  - Every tool that resolves a source gains 2D frames the same way: `create_job` (through `resolve_source`),
    and the read tools `get_geometry`, `measure` and `compare_geometry`, which go through `resolve_db_conn`
    (`tools/geometry.rs:259`, `tools/compare.rs:240-241`).
  - A 1D scan without a stored profile stays refused (the §3 gate).
  - The syntax and every other kind are unchanged.
- **ADR-027 amendment 2 (F4).** `get_job` and `list_jobs` return `source_ref` and `source_note`, both nullable
  strings. `list_jobs` returns up to 40 rows under a 40 KB page cap (`tools/jobs.rs:40`, `tools/mod.rs:113`),
  and unclipped refs could exceed it. So each field is **clipped per row and passed through the coordinate
  guard (`guard.text`)**, as `title` already is. That is the last unit (L5). L5 measured the budgets: with every row at its worst the page without the two fields is 35,946 of the
  40,000 bytes, so `list_jobs` clips each field to 80 bytes (the page then measures 39,066); `get_job` (no such
  pressure) serves the ref whole (Anton, 2026-12-11) and the note to 500.
- **Where the amendments live.** Both are decided here. When this ADR is accepted, ADR-027 gets one
  pointer section that names them and refers here. The text of ADR-027 itself changes when the behaviour
  lands: L1 edits decision 4's scan line, and L5 edits the read-tool output descriptions.

### 10. Left to ADR-029 — New Job lineage

New Job writes **no source** in v1: its jobs are **None**. ADR-029 starts from what three DESIGN rounds
established:

- **A seed is an event** that sets the ref and the seed point together. Every `seedScene` / `installLog`
  that is not a seed (Replace input, template, Generate — `NewJobScreen.tsx:1025, 1056, 1161`) clears or
  supersedes it.
- **"Edited" is judged on the live log** (`entries[seedPoint..pointer]`; undo below the seed point
  invalidates the ref) and by the seed entry's identity, not by an index alone.
- **"New iteration"** seeds the last trajectory frame of an Opt parent, and the frame can be re-picked
  (`new-job-draft.ts:487-527`). That needs a frame kind (for example `job:<id>/opt:<k>`) in `LineageRef`, or
  proof that it equals `final_geometry`.
- **"Use this conformer"** needs the ref inside `DraftSeed`, which carries no job id or k today
  (`:288-291`; the `replace` branch writes no seed, `:390-392`). The DFT carry's source is the re-opt
  **child** (`JobDetailScreen.tsx:305-335`).
- **A molecule seed** is a `restore-snapshot` through `seedScene(…,"library")` (`new-job-draft.ts:301-311`),
  not `add-fragment`.
- **Unresolvable seeds** were refused in revision 2 and are answered by D4 here: an unresolvable or edited
  seed gives a create without a source, with the reason. ADR-029 reuses `SourceStamp` and `stamp_for`, and
  adds kinds to `LineageRef`, never a second field.

### 11. Molecules — not in v1

D1's rule covers molecules: at most one source each. But **no Rust path creates a molecule from a source it
holds**:

- `create_molecule` is called by an xyz import (`MoleculesScreen.tsx:278`) and by New Job's "Save to library"
  (`NewJobScreen.tsx:1395`), and the latter is ADR-029's seed problem;
- the mode-frame export writes a file, not a molecule (`ModeAnimator.tsx:188`).

So **`molecules` gets no columns now**. They are added by the first unit that has a molecule writer, with the
same `SourceStamp`. File-imported molecules stay without a source. A `molecule:<id>` job source (MCP) ends the
chain at the molecule (§8).

## Units

Every unit runs:

1. implementer Part A (pure and tested);
2. verifier CODE;
3. Part B (wiring and UI);
4. verifier CODE;
5. Anton's live gate where it renders;
6. commit.

The log entry and module pages ride with Part A. **L2 has the schema**: stop Anton's `tauri dev` and back up the
DB first. L1–L3 are opus units (resolvers with chemical consequences, a migration).

- **L1 — the grammar and the resolvers (Rust, no schema).**
  - Part A:
    - `LineageRef`, its canonical `Display` and `parse_canonical`;
    - the shared fixture file and the round-trip property tests;
    - the F2 fallback in `job_geometry`'s scan arm;
    - the `Mode` resolver over `mode_column`;
    - the comparison helper factored out of `assemble::verify`, with assemble's tests still green;
    - the pure `SourceStamp` type (no schema yet) and `stamp_for`;
    - every negative and green control of §3, against real fixtures: a 1D scan, a GOAT ensemble, a NEB, and
      a TS with Freq (the saddle fixture). The repo has a 2D `.dat` (`scan_2d_diels_alder.relaxscanact.dat`)
      but no 2D point files: they are synthesized, as `results.rs:2232` does, or fetched from a real run by
      the prober;
    - the shared `.dat` column-count helper (1D reader `>= 3`, gate `== 3`), with the 1D-reader tests still
      green;
    - the F2 gate tests: a 2D node resolves, a 1D scan with no stored profile is still refused, and an MCP
      read tool resolves a 2D frame;
    - the test that `SourceRef::parse` refuses `mode:`;
    - the edit to ADR-027 decision 4's scan line (amendment 1).
  - Part B: none. The resolver change is live for MCP once merged, and the verifier runs MCP's resolver
    tests.
- **L2 — the schema, the stamp and the backfill.**
  - Part A:
    - the migration (the next free version; schema only), with the §1 CHECKs and their violating-row
      controls;
    - `create_job_with_source_conn` behind `create_job_conn`, and `write_backfilled_stamp_conn`;
    - the `delete_job_conn` nulling, with its 787 control;
    - `backfill_sources_conn`, not yet wired, with tests:
      - MCP part: counts, a deleted source, not-JSON args, an unparsable source, a clipped source, step-A
        and step-C rows that differ in `source`, and the reconciliation row;
      - re-opt part: a matching child is Recorded; a member ± 1 child, a missing directory and a negative
        index stay None;
      - a row whose stamp returns `Err` is counted, and the pass still finishes;
      - a second run changes nothing;
    - the `Job` model fields.
  - Part B: none. L2 and L3 may land apart, because the pass is wired only in L3.
- **L3 — the writers.**
  - Part A (Rust):
    - `SourceFrame`, with `create_optts_job` requiring it;
    - the stamp in `create_optts_job`, `create_reopt_job`, `create_neb_job` and MCP step A;
    - command tests for each writer, Recorded and Unrecorded, and the MCP deleted-between-resolve-and-step-A
      test (§5).
  - Part B (TS): the typed `createOptTsJob` wrapper and its no-raw-invoke test; the four call sites pass
    their frame, and `runOptTsRefine` passes it through; the one-line Unrecorded warning appears at each
    derived-create site; the startup pass wired between `init_db` and `app.manage`, behind `lineage_backfill`
    (Rust, with L3's Part B).
  - Live gate (Anton): one refine of each kind lands Recorded, and an edited NEB buffer lands Unrecorded.
- **L4 — the card.**
  - Part A: `get_source_chain` and `list_derived_jobs` (Rust, tested: hop cap, deleted source, molecule and
    SMILES ends), and the TS display parser against the shared fixtures.
  - Part B: "Джерело", "Похідні (N)" and the Unrecorded line on the job card; "точка N" in the 2D panel's
    node tooltip.
  - Live gate.
- **L5 — MCP reads.**
  - `get_job` / `list_jobs` return the two fields, and ADR-027's read-tool output descriptions are edited
    in the same change (amendment 2, already decided here). Both fields are clipped and pass through
    `guard.text`. Tests: a Recorded, an Unrecorded and a None job, and a 40-row page with maximal refs and
    notes stays under the cap.

**Module pages** updated with each unit, in Part A: `mcp-server.md` (L1, L3, L5), `orcastudio-core.md` and
`tauri-core.md` (L2, L3; schema, commands), `scan-surface-2d.md`, `parser.md` and `artifact-readers.md` (L1, L4), `conformer-reoptimization.md` (L2,
L3), `reactions-ui.md` and `results-ui.md` (L3, L4), `frontend.md` (L3, L4). Each unit's explorer confirms which
of these actually describe the touched code.

The order is **L1 → L2 → L3 → L4 → L5**. L1 is independent of ADR-030's units. L2 takes the next free schema
version at its turn.

## Consequences

- Every derived child and every MCP job states where its coordinates came from, **checked against the
  coordinates** (MCP's check was already there). The SOLVATOR case of 2026-12-02 would show up as either a
  chain to the wrong TS that can be followed, or "Джерело не записано: атом … лежить … від …".
- No create is refused because of what a source is (D4). A lineage bug gives, at worst, a job without a
  source and with the reason shown. The one exception is a bug in our own canonical format, which refuses as
  an internal error (§2, §3).
- MCP's `create_job` and its geometry read tools gain 2D-surface nodes (amendment 1), and `get_job` /
  `list_jobs` gain two fields (amendment 2). MCP cannot accept `mode:`.
- Two new read commands, and one argument added to `create_optts_job`, required at four call sites.
- Re-opt children from before this ADR get a checked source only where the GOAT ensemble is still on disk
  (§7, F5); the rest stay None.
- New Job jobs and molecules have no source until ADR-029 or a later molecule writer.

## Rejected alternatives

- **A `job_sources` table with roles** (D1): charge, method and reference provenance are other axes.
- **New Job lineage in v1** (D2): three DESIGN rounds showed it needs ADR-029's operation model.
- **Refusing a create on a non-match** (revision 2 of ADR-030 §4; D4): this would block work on a lineage bug.
- **Comparing composition only** (revision 2): every frame of one scan, band or ensemble has the same
  composition, so a k±1 passes silently.
- **Storing an unchecked ref** (D4): that is the SOLVATOR failure mode, written down. This includes
  backfilling the v15 pair by SQL (DESIGN round 1, HIGH; F5).
- **Adding `mode:` to MCP's `SourceRef`** (F1): MCP would start accepting it through the shared parser.
- **A separate `surface:` kind** (F2): two spellings for the same point file.
- **The reason only in a banner** (F3): it would be lost when the panel closes.
- **The δ to 6 decimals (`{:+.6}`)**: a δ with more digits would be stored rounded, up to 5e-7 Å off, which
  is half the tolerance. The shortest round-trip repr reproduces the `f64` Rust received. That `f64` may
  already be 1 ULP off the panel's value, because serde_json runs without `float_roundtrip`
  (`Cargo.toml:24`). That is harmless against 1e-6 Å, and the stored text is exactly what Rust recomputed
  with.
- **`ON DELETE SET NULL`**: the codebase nulls in the command and lets the FK catch a forgotten path (v15
  pattern). Mixing the two styles would make the delete behaviour depend on which column is involved.
- **Molecule columns now** (§11): no v1 writer would fill them.

## Draft history (2026-12-07 → 2026-12-10)

The Draft recorded D1–D4, every finding of ADR-030's three lineage rounds, and revision 2's §4 text. This
design answers each finding:

- coordinates are compared, not composition (§3);
- what Rust holds is the input text, parsed with the strict reader (§3);
- `create_optts_job` gains the frame (§4);
- `resolve_db_conn` runs on the held connection, and an empty atom list is a non-match (§3);
- 2D nodes are handled by the F2 fallback (§3);
- NEB from New Job is checked by coordinate comparison (§4);
- `mode:` has a defined `k` and δ, a canonical format, and is kept out of MCP by the type (§2);
- the mode → molecule export is not added (§11);
- MCP's existing re-parse is cited (§9);
- the backfill row selection and FK guards are covered (§7);
- New Job's requirements are carried to ADR-029 (§10);
- migration numbering is "next free" (§1).

One Draft statement is corrected: the builders write **`toFixed(8)`** (`scene.ts:96`), not "full JS
precision". The tolerance argument in §3 rests on the measured form.

## Revision 1 (2026-12-10) — DESIGN round 1 findings applied

Round 1 returned FAIL: 1 HIGH, 4 MED, 10 LOW.

**HIGH.** The SQL backfill of the v15 re-opt pair stored unchecked refs as Recorded, which contradicts D4.
Anton chose **F5**: a one-shot checked pass through `stamp_for`, where a match is Recorded and the rest stay
None (§7).

**MED.**

- **The F2 fallback was too wide.** It is now gated on a three-column `.dat`, so a 1D scan without a stored
  profile stays refused. Amendment 1 now names the MCP read tools that gain 2D frames (§3, §9).
- **An MCP source deleted between the resolve and step A** would have hit the FK. Step A now writes
  `source_job_id` only if the job still exists (§5).
- **`list_jobs` page cap.** Both fields are clipped and guarded per row (§9, L5).
- **`SourceStamp` was used in L1 but defined in L2.** It is now defined in L1.

**LOW.**

- The audit-clip claim is corrected (§7).
- The `check_elements` condition is stated (§3).
- The outcome wording is unified: a resolver error gives Unrecorded, and only the canonical-format assertion
  refuses (§3, Consequences).
- `outside_hess_frame` gives Unrecorded for a mode, and the translation claim is narrowed (§3).
- The δ ULP note is added (rejected alternatives).
- DB-level guards are added, measured CHECK vs trigger (§1).
- A negative re-opt index gives Unrecorded (§4).
- Anchors are corrected: `nebRouteOf`, `jobs.rs:681/707/722`, `:520-524`, `JobDetailScreen.tsx:845`, ~50
  call sites, the `sourceFrame` key.
- 2D point files are synthesized or fetched for L1, and the 2D label is reconciled through the node tooltip
  (§8).
- A typed `createOptTsJob` wrapper with a no-raw-invoke test replaces the false "compile error" claim (§4).
- Module pages are named per unit.

## Revision 2 (2026-12-10) — DESIGN round 2 findings applied

Round 2 returned PASS WITH FINDINGS: 0 HIGH, 1 MED, 5 LOW. Every round-1 finding was confirmed resolved.

**MED.** The startup pass is specified:

- it runs between `init_db` and `app.manage`;
- it returns `()`, and an `Err` for one job is counted while the pass goes on;
- the marker is set only after a completed run;
- a test covers it (§7).

**LOW.**

- The F2 gate and the 1D reader share one column-count helper; the anchor is `relaxscan.rs:248` (§3).
- The read tools are said to go through `resolve_db_conn` (§9).
- The guards are CHECKs in the v20 form, following the v24/v25 precedent; the trigger branch is dropped (§1).
- Both backfills moved into the one startup pass, wired in L3, so no job falls between L2 and L3 (§7).
- `stamp_for` names its two callers (§3).
- `parser.md` and `artifact-readers.md` are added to the module pages.

## Acceptance (2026-12-10)

Anton accepted revision 2. A pointer section was added to ADR-027 (amendments 1 and 2, §9). ADR-027's own
decision-4 and read-tool text changes with L1 and L5.
