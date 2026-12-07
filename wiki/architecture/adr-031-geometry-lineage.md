# ADR-031: Geometry lineage — where a job's and a molecule's coordinates came from

**Status:** Draft · 2026-12-07 — **not designed, not under review.** Split off from
[ADR-030](adr-030-organization-workspace.md) §4 at its revision 3 (Anton, 2026-12-07), after three DESIGN
rounds failed only on lineage. This page records the decisions already taken and every review finding, so
the design starts from them; it is redesigned and reviewed on its own before any unit.
**Relates:** [ADR-030](adr-030-organization-workspace.md) (organization; its §2 picker does not depend on
this), [ADR-027](adr-027-mcp-orchestration-server.md) (the MCP source grammar, `mcp/resolve.rs`; the
`mcp_audit` row), [ADR-017](adr-017-operation-log.md) (the editor log New Job lineage will need), ADR-029
(geometry by operations, wave 3, not yet written — New Job lineage belongs with it),
[ADR-018](adr-018-reaction-energy-reference.md) (reference jobs: another axis, not lineage).
**Stages:** ROADMAP wave 2, C5 (the source chain on the job).

## Problem

Where a job's geometry came from is invisible in the app (pain item 6 of the research wiki's
`tooling/orcastudio-ux-job-organization.md`): UI-derived children carry it only in a title prefix, MCP jobs
in the `mcp_audit` row's `source` argument (`mcp/create_job.rs:271`) and, for the charge only, an input
comment (`mcp/assemble.rs:268`); only DFT re-opt has an FK (`source_ensemble_job_id`, v15). On 2026-12-02 a
SOLVATOR was submitted from the wrong TS and only a coordinate comparison by the orchestrator caught it.

## Decisions already taken (Anton, 2026-12-07)

1. **One geometry source per job and per molecule** (ADR-030 F4) — not the charge, method or reference
   source. A `job_sources` table with roles was rejected.
2. **Rust-side writers first; New Job lineage goes with ADR-029.** The derived children
   (`create_optts_job`, `create_reopt_job`, `create_neb_job`) and MCP `create_job` hold their source
   themselves; New Job's seeds, edits, undo and trajectory frames need ADR-029's operation model.
3. **NEB records the reactant only**; the product's job is not recorded (its xyz stays in
   `aux_files_json` without an id, `jobs.rs:182`).
4. **A source that does not resolve, or whose coordinates do not match the job's, yields a job created
   without a source** (the reason shown), never a refused create and never an unchecked ref.

## Requirements found in review (all three ADR-030 rounds)

- **Compare coordinates, not only atom count and element order.** Every frame of one scan, GOAT ensemble or
  NEB band has the same composition, so a frame off-by-one (k±1; the scan UI shows 1-based "point k+1",
  `ScanProfilePanel.tsx:177`, refs are 0-based) passes a composition check silently. Compare max |Δ| ≤ ~1e-6 Å
  against the resolved geometry; negative control: k±1 goes red. For a mode displacement, check that the
  largest single-atom displacement from the base geometry equals |δ| (`mode.ts:286-291`).
- **What Rust holds.** The derived commands receive only `input_content` (`jobs.rs:715-753`); their builders
  write an inline `* xyz` block at full JS precision (`optts.ts:145-148`, `neb.ts:122-123`, `buildReoptInput`);
  parse that block (`read_coordinate_block`, `assemble.rs:127`) — it is what ORCA runs. `create_optts_job`
  lacks the frame argument (`jobs.rs:707-715`) and cannot carry a δ as designed in revision 2.
- **Resolvers.** Use `resolve_db_conn` on the held connection (`resolve_source` locks again,
  `resolve.rs:385`); it is `pub(crate)` and callable from `commands/jobs.rs`. A source job that did not end
  in success resolves to an **empty atom list** (`resolve.rs:344`) — a non-match. **2D-surface nodes** do
  not resolve through the scan kind (`read_scan_geometries` needs `results.scan`, `results.rs:1277`); they
  need their own branch over `read_scan_surface` (`results.rs:1322`), and the 2D panel shows for failed or
  running scans too (`JobDetailScreen.tsx:841`).
- **NEB from New Job.** The reactant block is the user-editable generated buffer; `pendingNeb` survives
  typing (`NewJobScreen.tsx:258-261`, gate `:1422`), so only a coordinate comparison with the reactant's
  `final_geometry` (`NebBuilderSection.tsx:91`) keeps the ref honest; on a mismatch, decision 4 applies.
- **The `mode:` kind** needs: `k` defined (0-based `.hess` column vs the table label `#`/`i<k>`,
  `mode-export.ts:55-64`); δ defined (the largest single-atom displacement in Å, sign = phase), formatted
  canonically (e.g. `{:+.6}`) with a round-trip test. **MCP must not start accepting it**: `SourceRef::parse`
  is MCP's parser (`resolve.rs:96`), so `create_job` refuses `mode:` unless an ADR-027 amendment says
  otherwise. A canonical `Display` for `SourceRef` is needed (today `label` is the raw string and `index()`
  accepts `007`).
- **A mode frame saved as a molecule does not exist** (ed6fbb8 writes an `.xyz` file, `ModeAnimator.tsx:188`);
  if added, it is a new action with its own unit, and whether Rust recomputes the displacement (a second copy
  of `modeFrameCoords`) or receives and checks the xyz must be decided. File-imported molecules stay
  sourceless.
- **MCP.** Resolution happens before step A's transaction (`create_job.rs:338` vs `:347`); the assembly
  already re-parses its output against the resolved atoms (`assemble.rs:169`) — cite that check rather than
  adding one.
- **Backfill.** re-opt: `job:<ens>/goat:<k>` from the v15 pair (both 0-based), `WHERE source_ensemble_job_id
  IS NOT NULL` (deleting a GOAT job nulls it, `jobs.rs:518-522`). MCP: the lowest-id `mcp_audit` row with
  `tool = 'create_job'`, that `job_id`, `disposition IN ('proposed','submitted')` and a `source` key (skips
  the step-C duplicate, `steps.rs:527/533`, and the reconciliation row `{"outcome_of":"reconciliation"}`,
  `:584/599`); args that are not JSON or do not parse are counted, not stored; `source_job_id` only if that
  job exists (FKs are enforced — a dangling id aborts the migration, error 787); the "step-C row chosen"
  control needs a fixture whose rows differ in `source`.
- **New Job (for ADR-029).** A seed is an **event** that sets the ref and the seed point together; every
  `seedScene` / `installLog` that is not a seed (Replace input, template, Generate —
  `NewJobScreen.tsx:1025, 1056, 1161`) clears or supersedes it; "edited" is judged on the live log
  (`entries[seedPoint..pointer]`; undo below the seed point invalidates the ref) and by the seed entry's
  identity; "New iteration" seeds the **last trajectory frame** of an Opt parent and the frame can be
  re-picked (`new-job-draft.ts:487-527`), needing a frame kind (e.g. `job:<id>/opt:<k>`); "Use this
  conformer" needs the ref inside `DraftSeed` (none today, `:288-291`; the `replace` branch writes no seed,
  `:390-392`), and the DFT carry's source is the re-opt **child** (`JobDetailScreen.tsx:305-335`). A
  molecule seed is a `restore-snapshot` via `seedScene(…,"library")` (`new-job-draft.ts:301-311`), not
  `add-fragment`.
- **Migration numbering** shares the next free version with A10 (v26) and ADR-030 U3.

## Revision-2 text of ADR-030 §4 (the last full design, kept for reference)

Where it conflicts with the decisions and requirements above, they win — notably it **refuses** a create
on a non-match (decision 4 replaces that) and compares composition only (the requirements replace that).

> **Each job and each molecule records at most one geometry source**: where the coordinates it was created
> from came from. Not where its charge, its method or its reference came from. **In v1 the source is
> written only by create paths that hold the source themselves, in Rust** (Anton, 2026-12-07, after DESIGN
> round 2): the derived children, MCP `create_job`, and molecules exported from a normal mode. **New Job
> writes no source in v1** — its lineage (seeds, edits, undo, trajectory frames) is ADR-029's, with the
> requirements found in review recorded below.

**Schema** (one migration, the next free version — v26 if it lands before A10, else v27):

```sql
ALTER TABLE jobs      ADD COLUMN source_ref    TEXT;
ALTER TABLE jobs      ADD COLUMN source_job_id TEXT REFERENCES jobs(id) ON DELETE SET NULL;
ALTER TABLE molecules ADD COLUMN source_ref    TEXT;
ALTER TABLE molecules ADD COLUMN source_job_id TEXT REFERENCES jobs(id) ON DELETE SET NULL;
CREATE INDEX idx_jobs_source_job      ON jobs(source_job_id);
CREATE INDEX idx_molecules_source_job ON molecules(source_job_id);
```

**The ref grammar** — the MCP source grammar (`mcp/resolve.rs`) plus one kind, one parser in Rust (TS gets a
display-only parser for the card, tested against the same cases). A kind outside the grammar is rejected,
never stored as free text. ADR-029 will add kinds (operations, New Job seeds) to the same grammar, not a
second field.

| Kind | Meaning | Written by (v1) | Post-condition compares against |
|---|---|---|---|
| `job:<id>` | the job's final geometry | MCP `create_job`; NEB (`job:<reactant>`) | the resolved final geometry |
| `job:<id>/goat:<k>`, `/scan:<k>`, `/neb:<k>`, `/neb:ts` | a frame (`k` 0-based) | MCP; re-opt (`goat:<k>`); the OptTS refines (scan profile `scan:<k>`, 2D node `scan:<row>`, NEB band `neb:<k>` / `neb:ts`) | the resolved frame |
| `job:<id>/mode:<k>:<signed δ Å>` (new) | the base job's final geometry displaced along mode k | Connectivity children (`create_optts_job`); the mode-frame export to a molecule | atom count and element order of the base `job:<id>` geometry (a displacement preserves both) |
| `molecule:<id>` | a saved molecule | MCP | the molecule's xyz |
| `smiles:<s>` | an embedding | MCP | the atoms MCP resolved in the same transaction |

**`source_job_id`** is a pure function of the ref, computed by the writer, never supplied by a caller: the
`<id>` of a `job:` ref; for `molecule:<id>`, that molecule's own `source_job_id` (fixed at the molecule's
create, so the function is acyclic and job → molecule → job stays walkable); `NULL` for `smiles:` or a
sourceless molecule. Invariant: **`source_job_id ∈ {f(source_ref), NULL}`**, `NULL` only for those kinds or
after the source job was deleted (`ON DELETE SET NULL`; the card then shows "source deleted" from the ref).

**Who writes, and how** — at create, in the create's transaction, never later, never cleared:

- **`create_optts_job`** gains the source frame it lacks today (`jobs.rs:707-715`: it takes only
  `source_job_id`) — the caller passes the ref kind and index, Rust builds the ref. **`create_reopt_job`**
  builds `job:<ens>/goat:<k>` from the arguments it already has. **`create_neb_job`** writes
  `job:<reactant>`; the product's job is **not** recorded (Anton, 2026-12-07; the product xyz stays in
  `aux_files_json` without an id, `jobs.rs:182`).
- **MCP `create_job`** writes the resolver's normalised ref.
- **The mode-frame export** writes `job:<id>/mode:<k>:<±δ>` on the molecule, through a command that takes
  the job id, mode index and δ (not a free-text ref).

**Post-condition (rule #9)** — at create, in Rust, inside the create's transaction, through
`resolve_db_conn` on the connection the command already holds (not `resolve_source`, which locks again,
`resolve.rs:385`): the geometry the create path **assembled** (the seed geometry it was handed — not a
re-parse of the input text, which for `* xyzfile` inputs has no atoms, `jobs.rs:218`) must have the **same
atom count and element order** as the resolved source; else the create is **refused** with both counts and
the first differing element. A resolve that fails, **or returns an empty atom list** (a source job that did
not end in success, `resolve.rs:~343`), also refuses. MCP compares the assembled input against the atoms it
resolved in the same transaction (no second resolve, no re-embedding). A SOLVATOR job's input is the
solute, which is what its ref describes, so the check applies to it unchanged.

**Backfill** (same migration; each counted by a migration test):

- **re-opt children**: `job:<source_ensemble_job_id>/goat:<source_conformer_index>` (both 0-based);
- **MCP jobs**: from `mcp_audit`, the **lowest-id** row with `tool = 'create_job'`, that `job_id`,
  `disposition IN ('proposed','submitted')` and a `source` key in its args (this skips the step-C duplicate,
  `steps.rs:527`, and the `{"outcome_of":"reconciliation"}` row, `:584`), **parsed through the grammar**; a
  value that does not parse is left `NULL` and counted;
- in both, `source_job_id` is set **only if that job still exists** (FKs are enforced; a dangling id would
  abort the migration with SQLite error 787) — a migration test includes a deleted source.

Titles and input comments are not parsed; UI jobs created before U3 and New Job jobs show no source rather
than a guess.

**UI**: the job card shows "Джерело" as a walkable chain of short ids with labels
(`6ab71f69 GOAT · frame 0 → d316e31a OptTS → this job`, each a link) and "Похідні (N)" from the reverse
lookup; a job with no source shows nothing. The molecule row shows its source and "used in N jobs"
(`jobs.source_ref = 'molecule:<id>'`). **MCP**: `get_job` / `list_jobs` return `source_ref`.

**Handed to ADR-029 — New Job lineage.** Two DESIGN rounds established what it needs, so ADR-029 starts from
it: a seed is an **event** that sets the ref and the seed point together, and every `seedScene` /
`installLog` that is not a seed (Replace input, template, Generate — `NewJobScreen.tsx:1025, 1056, 1161`)
clears or supersedes it; "edited" must be judged on the **live** log (`entries[seedPoint..pointer]`, undo
below the seed point invalidates the ref) and by the seed entry's identity, not an index alone; "New
iteration" seeds the **last trajectory frame** of an Opt parent (`new-job-draft.ts:487-527`), which needs a
frame kind (e.g. `job:<id>/opt:<k>`) or proof it equals `final_geometry`; "Use this conformer" needs the
ref inside `DraftSeed` (today it carries no job id or k, `:288-291`) and the DFT carry's ref is the
re-opt **child** (`JobDetailScreen.tsx:305-335`); and whether an unresolvable seed blocks a create is a fork
for Anton (refuse / refuse with "create without source" / store unchecked).