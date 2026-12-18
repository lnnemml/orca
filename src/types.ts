//! Shared TypeScript types mirroring the Rust IPC surface.

export type JobStatus =
  | "draft"
  | "queued"
  | "running"
  /** Remote only (ADR-024 o22.5): a cancel reached the server and some of the job's processes
   *  still run there. Transient, not terminal; only the server's next verdict ends it. */
  | "cancelling"
  | "completed"
  /** Completed AND its .property.txt results were parsed/verified/stored (Phase 3).
   * A `completed` job with an `error_message` ran fine but its results would not
   * parse — distinct from `failed` (the calculation itself failed). */
  | "parsed"
  | "failed"
  | "cancelled"
  /** Remote only, **terminal** (ADR-024 o25.1): the job started on the server and its wrapper is
   *  gone without an exit code (the server restarted under it, or the wrapper died). Its files were
   *  fetched as evidence; nothing restarts it automatically. A failed run for every aggregate. */
  | "lost";

/** Mirrors `src-tauri/src/results.rs::ParsedResults` (the stored JSON). Per-atom
 * arrays carry their own element order — never trust position alone. */
export interface AtomCharges {
  scheme: "mulliken" | "loewdin" | "mayer";
  elements: string[];
  atomic_numbers: number[];
  charges: number[];
}
export interface ParsedResults {
  parser_version: number;
  /** Overall optimization convergence verdict: `true` = converged, `false` = reached the
   * max cycle budget without converging (frequencies suppressed; the .hess mismatch is its
   * expected consequence, not a parse error), `null` = no optimization (SP/scan/GOAT — never
   * flagged). Only `false` drives a UI state; `true`/`null` render as a clean completed job. */
  converged: boolean | null;
  /** The warning beside `converged`: `true` when the last optimization converged but an EARLIER
   * one in the same output did not (a multi-step `%compound` / `$new_job` job); `false` when the
   * output was read and holds none; `null` when not checked (no readable output, a scan/NEB, or
   * results parsed before parser v7). Only `true` drives a UI line. */
  earlier_not_converged: boolean | null;
  final_energy_eh: number | null;
  dipole: { magnitude_au: number; total_au: [number, number, number] } | null;
  charges: AtomCharges[];
  thermochemistry: {
    /** Kelvin. */
    temperature_k: number;
    el_energy_eh: number;
    zpe_eh: number;
    inner_energy_u_eh: number;
    enthalpy_h_eh: number;
    /** T·S in Eh, NOT entropy S. */
    t_times_s_eh: number;
    free_energy_g_eh: number;
  } | null;
  final_geometry: { elements: string[]; xyz_angstrom: [number, number, number][] };
  gradient: { geometry_index: number; order_elements: string[]; grad_eh_per_bohr: number[] } | null;
  /** Vibrational data from .hess, or null (SP/GOAT have no .hess). */
  frequencies: {
    elements: string[];
    frequencies_cm: number[];
    /** 0 = minimum, 1 = transition state, >1 = neither. */
    imaginary_count: number;
    zero_count: number;
    is_linear: boolean;
    ir_intensity_km_mol: number[];
    n_modes: number;
    normal_modes: number[];
    temperature_k: number | null;
    scale_factor: number | null;
    unknown_sections: string[];
  } | null;
  /** Optimization/scan trajectory from _trj.xyz (frames are opt cycles, not scan
   * points), or null for a single-point job. */
  trajectory: {
    n_frames: number;
    elements: string[];
    frames: { energy_eh: number | null; xyz_angstrom: [number, number, number][] }[];
  } | null;
  /** MO energies/occupancies from orca_2json (no coefficients), or null (xTB/GOAT). */
  orbitals: {
    energy_unit: string;
    orbitals: [number, number][];
    homo_lumo: { homo_eh: number; lumo_eh: number; gap_eh: number } | null;
  } | null;
  /** Relaxed-scan profile from .relaxscanact/.relaxscanscf.dat (Phase 4.5 B1),
   * or null when the job is not a scan. One row per scan POINT (not opt cycle);
   * `act` = composite/actual energy, `scf` = bare SCF (both, never conflated). */
  scan: ScanProfileJson | null;
  /** NEB-TS band + MEP + converged TS (Phase 4.5 E3a-1), or null for a non-NEB job.
   * The per-iteration band VIEWER is E3a-2; here the data is parsed and stored. */
  neb: NebResults | null;
  /** Mayer bond orders from output.out — the COMPUTED, authoritative bond order of
   * the final structure (contrast the viewer's geometric estimate from bond length).
   * null when the run printed no table (xTB / an SP that didn't print it — normal). */
  mayer_bond_orders: MayerBond[] | null;
  unknown_blocks: string[];
  /** Non-fatal parse warnings surfaced to the user (mirrors `ParsedResults::parse_warnings`).
   * Populated when an AUXILIARY reader fails but the essential results still parse — currently
   * Mayer bond orders. Empty on a clean parse. This is the honest-or-absent surface (rule #9):
   * when `mayer_bond_orders` is null because the table FAILED (not "wasn't computed"), the reason
   * appears here so the UI can show *why* it is empty. */
  parse_warnings: string[];
}

/** Mirrors `src-tauri/src/parse/mayer.rs::MayerBond`. Indices are 0-based, in the
 * `final_geometry` atom order. `order` is fractional (e.g. a partial TS bond ≈0.68). */
export interface MayerBond {
  i: number;
  j: number;
  order: number;
}

/** Mirrors `src-tauri/src/results.rs::NebResultsJson`. */
export interface NebResults {
  iterations: NebIteration[];
  /** The converged smooth minimum-energy path (relative energies, image 0 = 0). */
  mep: NebImage[];
  /** The final iteration's barrier (Eh) as ORCA prints it — measured from image 0 (the reactant end). */
  final_barrier_eh: number | null;
  /** The final iteration's forward barrier (Eh), measured from the lowest image at or before the
   * highest one (a pre-reactive minimum inside the band, else image 0); null before parser v7. */
  barrier_forward_from_min_eh: number | null;
  /** The final iteration's reverse barrier (Eh), measured from the lowest image at or after the
   * highest one (the product end, or a post-reactive minimum); null before parser v7. */
  barrier_reverse_from_min_eh: number | null;
  /** The converged transition-state geometry (seeds OptTS in E3a-2). */
  ts_geometry: { elements: string[]; xyz_angstrom: [number, number, number][] };
  /** The converged TS energy (Eh) from `_NEB-TS_converged.xyz` — the saddle's energy,
   * used to label the "Saddle (TS)" view in the band viewer (N3). */
  ts_energy_eh: number | null;
}
export interface NebIteration {
  index: number;
  images: NebImage[];
  barrier_eh: number;
  /** 0-based climbing-image index (once climbing is active), else null. */
  climbing_image: number | null;
}
export interface NebImage {
  /** Arc-length distance along the band (Å). */
  distance_angstrom: number;
  /** Eh — ABSOLUTE in `iterations`, RELATIVE (image 0 = 0) in `mep`. */
  energy_eh: number;
}

/** Mirrors `src-tauri/src/results.rs::ScanProfileJson`. */
export interface ScanProfileJson {
  /** "B" (distance), "A" (angle), "D" (dihedral). */
  kind: string;
  /** Scanned atoms, 0-based. */
  atoms: number[];
  /** "Å" for a distance scan (cross-checked), "°" for angle/dihedral. */
  coordinate_unit: string;
  points: { coordinate: number; energy_act_eh: number; energy_scf_eh: number }[];
}

/** Mirrors `src-tauri/src/results.rs::ScanGeometry` — one relaxed-scan point
 * geometry (`input.NNN.xyz`), loaded lazily via `read_scan_geometries`. */
export interface ScanGeometry {
  elements: string[];
  xyz_angstrom: [number, number, number][];
}

/** Mirrors `src-tauri/src/results.rs::ScanSurface2d` — a 2D relaxed-surface scan for
 * the surface viewer (Stage 4b), loaded via `read_scan_surface` (file-gated, NOT
 * `results.scan`). `dat_text` is the raw `input.relaxscanact.dat` (the frontend
 * `parseScanSurface2d` shapes it); `geometries[NNN-1]` is the geometry of `.dat` row NNN. */
export interface ScanSurface2d {
  dat_text: string;
  geometries: ScanGeometry[];
}

/** Mirrors `src-tauri/src/results.rs::NebImageGeometry` — one converged-MEP band
 * image geometry (`input_MEP_trj.xyz` frame), loaded lazily via `read_neb_geometries`.
 * Distinct from {@link NebImage} (a band point: distance+energy, no geometry). */
export interface NebImageGeometry {
  /** 0-based MEP index (im0 = reactant end … imN = product end). */
  index: number;
  /** The frame's `E <Eh>` comment energy, or null. */
  energy_eh: number | null;
  elements: string[];
  xyz_angstrom: [number, number, number][];
}

/** Mirrors `src-tauri/src/parse/solvator.rs::SolvatorCluster` — a SOLVATOR job's solvated
 * cluster, DISPLAY only (W1-S; not a result, not a source — ADR-029), loaded lazily via
 * `read_solvator_cluster` (null for a non-SOLVATOR job or a dir without either file). Rows
 * `0..solute_atoms` are the input solute in input order, the rest the added solvent. */
export interface SolvatorCluster {
  /** `input.solvator.xyz` (Å, preferred) or the last `$Geometry` of `input.property.txt`
   * (Bohr → Å). Whether the two agree is unmeasured (wiki/orca/solvator.md). */
  source: "solvator_xyz" | "property_txt";
  elements: string[];
  xyz_angstrom: [number, number, number][];
  solute_atoms: number;
  solvent_atoms: number;
  /** Largest per-atom displacement (Å) of the solute rows from the input `* xyz` — ≈1e-8 by
   * default, up to ~1 Å with `FIXSOLUTE FALSE` (measured). Reported, never a rejection. */
  solute_max_delta_angstrom: number;
}

/** Mirrors `src-tauri/src/cpu_presets.rs::CpuPresetInfo`. */
export interface CpuPresetInfo {
  id: string;
  label: string;
  mask: string;
  nprocs: number;
  description: string;
}

/** Mirrors `src-tauri/src/secrets.rs::KeySource` (ADR-015). The ONLY key info the
 * frontend receives — never the key itself. `last4` is for recognition only. The
 * fallback trigger is a distinct third state (`unavailable`), not "no key". */
export type KeySource =
  | { state: "stored-in-keyring"; last4: string }
  | { state: "absent" }
  | { state: "from-environment"; last4: string }
  | { state: "unavailable"; reason: string };

/** Mirrors `src-tauri/src/anthropic.rs::ModelInfo` — one model this key may use, from the LIVE
 * `/v1/models` (rule #10: options are measured, not hardcoded). No price: the endpoint doesn't
 * return it, and hardcoding one would be the recalled-constant anti-pattern (ADR-014 (1a)). */
export interface ModelInfo {
  id: string;
  display_name: string | null;
}

/** Mirrors `src-tauri/src/models/job.rs::Job` (serde, lowercase status). */
export interface Job {
  id: string;
  title: string;
  input_content: string;
  status: JobStatus;
  job_dir: string | null;
  energy: number | null;
  wall_time: number | null;
  error_message: string | null;
  created_at: string;
  started_at: string | null;
  completed_at: string | null;
  /** Versioned SceneFragment snapshot (ADR-008 #5), or null for pre-v4 / no-scene
   * jobs. Annotates `input_content`; the text stays authoritative for geometry. */
  scene_json: string | null;
  /** Serialized operation log (ADR-017 / unit 2b), or null for pre-v11 / no-scene
   * jobs. Co-written with `scene_json`; "New iteration" restores it, cross-checked
   * against the snapshot (the log is rejected loudly on a mismatch). */
  scene_log_json: string | null;
  /** Grouping FK into `pathways` (schema v13, Phase 4.5 C1), or null for a standalone
   * job — the normal state for every job today. Set by `attach_job_to_pathway`, nulled
   * by `detach_job_from_pathway` / a reaction-or-pathway deletion (which never delete
   * the job — the jobs-survive invariant). The reaction UI maps a pathway to its job by
   * matching `Job.pathway_id === Pathway.id`. */
  pathway_id: string | null;
  /** Grouping FK into `groups` (schema v16, Phase 4.7.2, ADR-019), or null = ungrouped
   * (the root / "All jobs" view). Set by `move_job`; nulled when its group is deleted
   * (the command promotes jobs to the deleted group's parent — `ON DELETE SET NULL` is
   * the fallback). Orthogonal to `pathway_id` and the re-opt/reference links. */
  group_id: string | null;
  /** The server profile a job runs on (schema v18), or null = local. Names the profile only:
   * nulled when the profile is deleted, so it never decides whether a job is remote. */
  backend_id: string | null;
  /** The remote job's coordinates (schema v20, ADR-024 o item 1): written once at submit, all
   * three set or all null. **A job is remote iff they are set**; a row with some but not all set
   * is corrupt (`coordinateState`, o19.8). */
  remote_host: string | null;
  remote_job_dir: string | null;
  remote_socket: string | null;
  /** A remote job's pending cancel (schema v21, ADR-024 o22.2, o22.14.5): when the user asked (null:
   *  none pending) and when a delivery marked the send (null while Undo is possible). SQLite
   *  `datetime('now')` — **UTC, laptop clock**: shown through `formatLaptopUtc`, never raw. */
  cancel_requested_at: string | null;
  cancel_sent_at: string | null;
  /** A remote job's pending submit (schema v22, ADR-024 o23.5): when a submit the user started was
   *  first refused for the slot (null: none pending). The poller re-checks such a row every status
   *  period and submits it once the slot frees. SQLite `datetime('now')` — **UTC, laptop clock**:
   *  shown through `formatLaptopUtc`, never raw. */
  submit_pending_since: string | null;
  /** Who created the job (schema v24, ADR-027 decision 5): `"user"` (Anton) or `"mcp"` (Claude,
   *  through the MCP server). Only `"mcp"` earns the Claude badge — read `isClaudeJob`
   *  (`src/jobs/claude.ts`), never this field directly. */
  origin: "user" | "mcp";
  /** The JSON **text** of `[{row, message}]` — why a PROPOSED draft was not run (ADR-027 decision
   *  5), or null. Never parse it inline: `parseJobReasons` (`src/jobs/claude.ts`) cannot throw. */
  mcp_reasons: string | null;
  /** The MCP grant that paid for this job, or null. A PROPOSED draft has none. */
  grant_id: string | null;
  /** `"submitting"` while Claude's `create_job` is between its step A and step C (the charged draft
   *  is on its way to a backend), else null. The only value Rust writes. */
  mcp_state: "submitting" | null;
  /** Where an MCP job runs (schema v25, ADR-027 M4c amendment): `"local"` or a server profile id — the
   *  target its `%maxcore` was fitted for; Claude's request unless Anton retargeted the draft (M4d
   *  amendment, `retarget_mcp_draft`). Null for a user job, and for an
   *  MCP job created before targets were stored (such a draft is not runnable). Never map it to
   *  `submit_job`'s `target` inline: `submitTargetOf` (`src/jobs/claude.ts`) turns `"local"` into
   *  null. */
  mcp_target: string | null;
  /** Where the job's coordinates came from (schema v27, ADR-031 §1): the canonical lineage ref
   *  (`job:<id>`, `job:<id>/scan:<k>`, `/neb:<k|ts>`, `/goat:<k>`, `/mode:<k>:<±δ>`, `molecule:<id>`,
   *  `smiles:<s>`), set only when the coordinates were checked equal to the source's (Recorded).
   *  With `source_job_id` and `source_note` it is one of three states: Recorded (`source_ref` set),
   *  Unrecorded (`source_note` set, the other two null) or None (all three null — New Job, older
   *  jobs, file imports). TypeScript never builds a ref. */
  source_ref: string | null;
  /** The source job's id — `f(source_ref)` — or null for a `molecule:`/`smiles:` ref, or after the
   *  source job was deleted (the ref stays). */
  source_job_id: string | null;
  /** Why a claimed source was not recorded (at most 500 bytes), or null. */
  source_note: string | null;
  /** The job's real run (schema v28, ADR-024 o28): its start and end, naive UTC `YYYY-MM-DD HH:MM:SS`,
   *  **both on the host `run_clock` names** — `"server"` (the server's clock, not this computer's; it
   *  drifts) or `"laptop"`. All three null (no pair), a start alone (the end is unknown or was
   *  withheld), or a start and a later end. Written only once the job is terminal. Only the difference
   *  of the two is a duration; never compare either with `created_at`/`started_at`/`completed_at` (the
   *  app's own events, laptop clock). Read through `ranLine` (`src/jobs/run-times.ts`). */
  run_started_at: string | null;
  run_ended_at: string | null;
  run_clock: "laptop" | "server" | null;
  /** The job this one automatically retries (schema v29, ADR-024 o29), or null. **No FK**: the original
   *  may be gone — check before linking (`src/jobs/auto-retry.ts`). */
  retry_of_job_id: string | null;
  /** True on a row the poller created as an automatic retry (a retry is never retried again). */
  auto_retry: boolean;
}

/** Mirrors `src-tauri/src/models/group.rs::Group` (schema v16, Phase 4.7.2, ADR-019).
 * One node in the job-organization tree (UI metaphor: a "folder"). Adjacency list:
 * `parent_id` is the parent node, null = a root-level group. Groups are pure metadata —
 * a job keeps its isolated `job_dir` wherever it sits; moving a job is `move_job`
 * (`UPDATE jobs.group_id`), zero filesystem ops. */
export interface Group {
  id: string;
  name: string;
  parent_id: string | null;
  created_at: string;
}

/** Mirrors `src-tauri/src/models/molecule.rs::Molecule`. */
export interface Molecule {
  id: string;
  name: string;
  formula: string;
  xyz: string;
  charge: number;
  multiplicity: number;
  tags: string;
  created_at: string;
  /** Role flag (schema v12): a user-saved reagent (shown in "My reagents"), not a
   * library molecule. `false` for existing molecules and `create_molecule` saves. */
  is_reagent: boolean;
  /** The group the molecule is filed in (schema v26, ADR-030 §5 — the same tree as jobs);
   * `null` = no project. Always `null` for a reagent. */
  group_id: string | null;
}

/** Mirrors `src-tauri/src/models/group.rs::GroupDirectCounts` (`group_direct_counts`): what is
 * filed DIRECTLY in one group — jobs, and library molecules (`is_reagent = 0`). One row per group. */
export interface GroupDirectCounts {
  group_id: string;
  jobs: number;
  molecules: number;
}

/** Mirrors `src-tauri/src/models/reaction.rs::Reaction` (schema v13, Phase 4.5 C1).
 * The central object of the reaction workstation (ADR-007): a named transformation.
 * A reaction contains one or more pathways; jobs group under a pathway. */
export interface Reaction {
  id: string;
  name: string;
  description: string | null;
  created_at: string;
}

/** Mirrors `src-tauri/src/models/reaction.rs::Pathway`. One approach geometry under
 * a reaction. Lean by design (one source of truth): it does NOT store the scan
 * coordinate/method/profile — those live in the attached job, read by Stage C2.
 * A job carries a nullable `pathway_id` ONLY; its reaction is derived via `pathways`
 * (normalized — no `reaction_id` on jobs). Deleting a reaction/pathway never deletes
 * a job; it nulls the job's `pathway_id`, and the job is standalone again. */
export interface Pathway {
  id: string;
  reaction_id: string;
  label: string;
  created_at: string;
}

/** Mirrors `src-tauri/src/models/reaction.rs::ReferenceJob` (schema v14, Phase 4.5
 * C2b-2a, ADR-018). One reference job of a reaction's summed reactant reference for
 * ABSOLUTE barriers. `final_energy_eh` is read from the authoritative parsed results
 * on demand and is `null` when the job is unparsed / still running / failed — the
 * "honest-or-absent" signal the C2b-2b UI uses to flag which reference job is missing. */
export interface ReferenceJob {
  job_id: string;
  title: string;
  final_energy_eh: number | null;
  /** Parsed Gibbs free energy G (Eh), `null` unless the job ran Freq and its
   * thermochemistry parsed — the honest-or-absent signal for ΔG‡ (Stage E1b). */
  free_energy_g_eh: number | null;
}

/** Mirrors `src-tauri/src/models/reaction.rs::ReferenceEnergy`. A reaction's summed
 * reactant reference: provenance (`jobs`) AND the honest total (`energy_eh`). `energy_eh`
 * is the sum `Σ final_energy_eh` ONLY when the list is non-empty and every job is parsed;
 * otherwise `null` (incomplete or empty) — a partial sum is never presented (ADR-018:
 * a wrong E(ref) would silently poison every absolute barrier). Never cached — computed
 * on demand from live job energies (one source of truth). */
export interface ReferenceEnergy {
  jobs: ReferenceJob[];
  energy_eh: number | null;
  /** Σ Gibbs free energy G (Eh), on the SAME honest-or-absent discipline as `energy_eh`
   * but over `free_energy_g_eh`: non-null ONLY when every reference job ran Freq (has G);
   * a partial ΣG (some references Opt-only) is `null`, never summed (Stage E1b, ADR-018). */
  free_energy_g_eh: number | null;
}

export type SidecarState = "healthy" | "starting" | "stale" | "down";

export interface SidecarStatus {
  status: SidecarState;
  port: number | null;
  /** The sidecar's reported version once /health answered (2.5.2d-1). */
  version?: string | null;
  /** The minimum version this app build expects. */
  expected_version?: string;
}

// --- Server profiles (Phase 5 unit 5.1, ADR-023, ADR-024 n) -----------------------------------

/** Mirrors `commands/server_profiles.rs::RunTargetStatus`. Computed in Rust (`is_run_target`);
 *  the UI never re-derives the rule. `reason` is null exactly when `is_run_target` is true. */
export interface RunTargetStatus {
  is_run_target: boolean;
  reason: string | null;
}

/** Mirrors `ServerProfileView`: the `server_profiles` row (schema v19) plus its run-target status.
 *  The verified_* fields are written only by Rust's connection test; `verified_at` is SQLite
 *  `datetime('now')`, i.e. UTC `YYYY-MM-DD HH:MM:SS`. */
export interface ServerProfile {
  id: string;
  name: string;
  host: string;
  remote_orca_path: string;
  remote_scratch_dir: string;
  core_mask: string | null;
  orca_version: string | null;
  openmpi_version: string | null;
  core_count: number | null;
  verified_at: string | null;
  created_at: string;
  slot_count: number;
  availability_window: string | null;
  /** v23 (ADR-024 o26.6): `MemTotal` at the last full-pass connection test, KiB; null = unread. */
  mem_total_kib: number | null;
  /** v23: free bytes on the root's filesystem at the last full pass; null = unread. */
  disk_avail_bytes: number | null;
  /** v23: when the host facts were read (UTC, laptop clock); null when none was. */
  host_facts_at: string | null;
  /** v29 (ADR-024 o29): retry once, as a new job, a job lost because the server restarted. Not a
   *  target field: changing it keeps the verification stamp. */
  auto_retry_lost: boolean;
  run_target: RunTargetStatus;
}

/** Mirrors `connection_test::Check` (ADR-024 n item 8). */
export type ConnTestCheck = "orca" | "cores" | "core_mask" | "kill_user_processes" | "root";

/** Mirrors `commands/server_profiles.rs::CheckResult`. */
export interface ConnTestCheckResult {
  check: ConnTestCheck;
  passed: boolean;
  reason: string | null;
}

/** Mirrors `connection_test::Warning` (serde `tag = "kind", content = "detail"`). */
export type ConnTestWarning =
  | { kind: "sudo_group" }
  | { kind: "groups_undetermined"; detail: string }
  | { kind: "open_mpi_not_reported"; detail: string };

/** Mirrors `connection_test::VerifiedFacts`: what a full pass stamps. */
export interface VerifiedFacts {
  orca_version: string;
  openmpi_version: string | null;
  core_count: number;
}

/** Mirrors `ConnTestOutcome` (serde `tag = "outcome"`). */
export type ConnTestOutcome =
  | {
      outcome: "verified";
      checks: ConnTestCheckResult[];
      facts: VerifiedFacts;
      warnings: ConnTestWarning[];
    }
  | {
      outcome: "conflict";
      reason: string;
      checks: ConnTestCheckResult[];
      facts: VerifiedFacts;
      warnings: ConnTestWarning[];
    }
  | { outcome: "not_passed"; checks: ConnTestCheckResult[]; warnings: ConnTestWarning[] }
  | { outcome: "failed"; reason: string };

/** Mirrors `ConnTestReport` (the outcome is flattened into it). */
export type ConnTestReport = ConnTestOutcome & { profile: ServerProfile; elapsed_ms: number };

// --- Remote jobs (Phase 5 unit 5.3, ADR-024 o) -------------------------------------------------

/** Mirrors `remote::submit::Label` — the label call's verdict on a remote `queued` job (o 3.4). */
export type Label = "not_on_server" | "submit_interrupted" | "classifier";

/** Mirrors `remote::classify::FailReason` (serde `tag = "reason"`). */
export type FailReason =
  | { reason: "corrupt_started"; detail: string; cancelled: boolean }
  | { reason: "non_zero_exit"; code: number }
  | { reason: "bad_exit_code"; detail: string }
  | { reason: "no_normal_termination" }
  | { reason: "wrapper_never_started" };

/** Mirrors `remote::classify::Outcome` (serde `tag = "outcome"`) — the classifier's verdict. */
export type Outcome =
  | { outcome: "queued" }
  | { outcome: "running" }
  | { outcome: "completed"; late_cancel: boolean }
  | { outcome: "failed"; reason: FailReason }
  /** Row 8 (ADR-024 o25.1): `orphans` still in the job dir (this boot only); `stale_boot` — the
   *  server restarted under the job — or not (its wrapper died in this boot). */
  | { outcome: "lost"; orphans: number[]; stale_boot: boolean }
  | { outcome: "cancelling"; session: number }
  | { outcome: "cancelled"; started: boolean }
  /** Row 10, or a retake whose `.started` reads disagreed (ADR-024 o25.6): `why`. */
  | { outcome: "indeterminate"; why: string }
  | { outcome: "re_enqueue" };

/** Mirrors `poller::remote_state::Known` (serde `tag = "kind", content = "detail"`). `fetching`:
 *  the server reports a fetching outcome and the download is failing (o19.11). */
export type Known = { kind: "labelled"; detail: Label } | { kind: "shown"; detail: Outcome } | { kind: "fetching" };

/** Mirrors `poller::remote_state::FetchState`: `stopped` = automatic fetches stopped until
 *  `retry_remote_fetch` (computed in Rust from the strike counter). */
export interface FetchState {
  strikes: number;
  stopped: boolean;
}

/** Mirrors `remote::contact::Contact` (serde `tag = "kind", content = "detail"`): whether the job's
 *  last guarded ssh/rsync call got an answer (ADR-024 o22.8). `ok` even for a refusal. */
export type Contact = { kind: "ok" } | { kind: "failed"; detail: string };

/** Mirrors `poller::remote_state::CancelSends`: `stopped` = automatic re-sends of a pending cancel
 *  stopped until Cancel is clicked again (o22.4.5; computed in Rust from the failure counter). */
export interface CancelSends {
  failures: number;
  stopped: boolean;
}

/** Mirrors `poller::remote_state::Sweeps`: a `cancelling` job's sweeps without progress this
 *  launch; `stopped` = "processes of the job still run after 3 sweeps", automatic sweeps stopped
 *  until Cancel is clicked again (ADR-024 o22.5, o22.13.3; computed in Rust from the counter). */
export interface Sweeps {
  count: number;
  stopped: boolean;
}

/** Mirrors `poller::remote_state::CheckError` (ADR-024 o22.14.3): why the last check decided
 *  nothing, and whether the server answered — the view prefixes "Server answered: …" or "Server
 *  unreachable: …" from `answered`, never from `last_contact`. */
export interface CheckError {
  text: string;
  answered: boolean;
}

/** Mirrors `poller::remote_state::RemoteState` — the structure of a non-terminal remote job's last
 *  check (ADR-024 o19.1). The words stay in the row's `error_message` (o19.2). `last_contact`:
 *  null before the job's first call this launch (o22.8). */
export interface RemoteState {
  known: Known | null;
  check_error: CheckError | null;
  fetch: FetchState;
  last_contact: Contact | null;
  cancel_sends: CancelSends;
  sweeps: Sweeps;
  /** A pending submit as the last re-check saw it (ADR-024 o23.10); null: no re-check has shown one
   *  this launch (the row's `submit_pending_since` is the truth). */
  pending_submit: PendingSubmit | null;
  /** The `Indeterminate` run from its 3rd consecutive pass (ADR-024 o25.6); null before it. */
  undecided: Undecided | null;
  /** A re-enqueue that waits (ADR-024 o25.4, o25.14.3); null when none waits. Gated on the shown
   *  `re_enqueue` verdict (`known`), never on `pending_submit`. */
  re_enqueue_waiting: ReEnqueueWaiting | null;
}

/** Mirrors `poller::remote_state::Undecided` (ADR-024 o25.6): `passes` consecutive undecidable
 *  checks (≥ 3) and the notice naming the last one's why. */
export interface Undecided {
  passes: number;
  notice: string;
}

/** Mirrors `poller::reenqueue::ReEnqueueWaiting` (ADR-024 o25.4): the transient refusals this launch,
 *  and — from the 3rd, or at once for an unverified profile — the notice. */
export interface ReEnqueueWaiting {
  refusals: number;
  notified: boolean;
  notice: string | null;
  /** The most recent wait: a busy slot's blockers are listed from it. */
  last: ReEnqueueWait;
}

/** Mirrors `poller::reenqueue::ReEnqueueWait` (serde `tag = "kind", content = "detail"`): a transient
 *  refusal of the slot or the account lock (o23's `Wait` kinds), or a profile that is not a run
 *  target (no call made, o25.14.3). */
export type ReEnqueueWait = { kind: "slot"; detail: Wait } | { kind: "unverified"; detail: string };

/** Mirrors `remote::submit::Blocker` (serde `tag = "kind"`): one blocker of the slot check (ADR-024
 *  o23.7). `job_dir` null on a process: its cwd was not readable. */
export type Blocker =
  | { kind: "process"; pid: number; role: "wrapper" | "pinned"; cores: string; job_dir: string | null }
  | { kind: "queued_row"; id: number; socket: string; job_dir: string; mask: string };

/** Mirrors `poller::pending::ShownBlocker`: a blocker with the title of the local job whose recorded
 *  job dir it names (null: no local job — shown by pid and cores, or tsp row and socket). */
export interface ShownBlocker {
  blocker: Blocker;
  title: string | null;
}

/** Mirrors `poller::pending::Wait` (serde `tag = "kind", content = "detail"`): why a pending submit
 *  still waits, counted toward its notice (ADR-024 o23.4, o23.13.1). */
export type Wait =
  | { kind: "slot_busy"; detail: { blockers: ShownBlocker[] } }
  | { kind: "slot_check_failed"; detail: string }
  | { kind: "lock_busy"; detail: { openers: string } }
  | { kind: "unreadable"; detail: string };

/** Mirrors `poller::pending::PendingSubmit`: the record's view of a pending submit (ADR-024 o23.10).
 *  `refusals` this launch; `notice` (and `notified`) from the 3rd refusal, in the words of `last`. */
export interface PendingSubmit {
  since: string;
  refusals: number;
  last: Wait | null;
  notified: boolean;
  notice: string | null;
}

/** Mirrors `poller::pending::Recheck` (serde `tag = "kind", content = "detail"`): what one re-check of
 *  a pending submit did (ADR-024 o23.6). */
export type Recheck =
  | { kind: "enqueued"; detail: { tsp_id: number } }
  | { kind: "waiting"; detail: Wait }
  | { kind: "lost"; detail: string }
  | { kind: "deferred"; detail: string }
  | { kind: "ended"; detail: string };

/** Payload of the `job:remote-state` event (o19.6): change `seq` of one launch-wide sequence; a
 *  null `state` means the record was removed. */
export interface RemoteStateEvent {
  job_id: string;
  seq: number;
  state: RemoteState | null;
}

/** Mirrors `RemoteStateRead`, the reply of `remote_job_state(id)` (o19.6). */
export interface RemoteStateRead {
  seq: number;
  state: RemoteState | null;
}

/** Mirrors `ssh_backend::SubmitStep`. */
export type SubmitStep = "prepare" | "install" | "upload" | "submit";

/** Mirrors `remote::submit::KupEvidence`. */
export interface KupEvidence {
  rc: number;
  stdout: string;
  stderr: string;
}

/** Mirrors `remote::submit::Refusal` (serde `tag = "kind", content = "detail"`): why a submit claimed
 *  nothing (ADR-024 o23.7) — the kinds a caller acts on, and every other refusal as text. */
export type Refusal =
  | { kind: "blocked"; detail: { blockers: Blocker[] } }
  | { kind: "slot_check_failed"; detail: string }
  | { kind: "lock_busy"; detail: { openers: string } }
  | { kind: "upload_mismatch"; detail: { missing: string[]; extra: string[]; differing: string[] } }
  | { kind: "other"; detail: string };

/** Mirrors `ssh_backend::SubmitOutcome` (serde `tag = "outcome"`). */
export type SubmitOutcome =
  | { outcome: "enqueued"; tsp_id: number }
  | { outcome: "not_claimed"; step: SubmitStep; refusal: Refusal }
  | { outcome: "kill_user_processes"; evidence: KupEvidence }
  | { outcome: "failed_after_claim"; reason: string }
  | { outcome: "unknown"; reason: string };

/** Mirrors `ssh_backend::PalAlignment` (ADR-024 o 14.2). */
export interface PalAlignment {
  input_nprocs: number | null;
  nprocs: number;
  mask_cpus: number;
  rewritten: boolean;
}

/** Mirrors `commands/remote_jobs.rs::SubmitResponse` — what `submit_job` to a server and
 *  `retry_remote_submit` return (`submit_job` to this machine returns null). */
export interface SubmitResponse {
  outcome: SubmitOutcome;
  pal: PalAlignment;
  notice: string | null;
  /** The submit-time memory and disk check (ADR-024 o26.6, o26.13.2), beside the `%pal` notice —
   *  a separate field, never a refusal; null when everything fits. */
  memory_notice: string | null;
  failure: string | null;
}

/** Mirrors `poller::Seen` (serde `tag = "kind", content = "detail"`): what a stopped cancel
 *  delivery saw before it declined to send (ADR-024 o22.12.2). */
export type Seen = { kind: "outcome"; detail: Outcome } | { kind: "label"; detail: Label };

/** Mirrors `poller::StatusStep` (serde `tag = "step", content = "detail"`) — what
 *  `retry_remote_fetch` returns; the `cancel_*` / `ended_before_cancel` steps are a cancel's
 *  delivery (ADR-024 o22.4); `swept` is a `cancelling` job's sweep (o22.13.3): `outcome` its
 *  classify's `cancelling` (null when nothing could be classified), `error` its failure, with
 *  whether the last failing call was answered (o22.14.3); `submit_rechecked` is a pending submit's
 *  re-check (o23.6), `since` the flag it read. */
export type StatusStep =
  | { step: "busy" }
  | { step: "not_live" }
  | { step: "fetch_stopped" }
  | { step: "labelled"; detail: Label }
  | { step: "check_failed"; detail: string }
  | { step: "shown"; detail: Outcome }
  | { step: "cancelled" }
  | { step: "fetch_failed"; detail: { strikes: number; reason: string } }
  | { step: "finalised"; detail: { outcome: Outcome; status: JobStatus; drain_error: string | null } }
  | { step: "row_changed" }
  | { step: "cancel_not_sent"; detail: string }
  | { step: "cancel_stopped"; detail: { seen: Seen | null; unready: string | null } }
  | { step: "ended_before_cancel"; detail: Outcome }
  | { step: "cancel_delivered"; detail: Outcome }
  | { step: "swept"; detail: { outcome: Outcome | null; error: CheckError | null } }
  | { step: "submit_rechecked"; detail: { since: string; recheck: Recheck } }
  /** A `Lost` job's orphan sweep (ADR-024 o25.2): orphans left; the job is not ended yet. */
  | { step: "lost_swept"; detail: { outcome: Outcome | null; error: CheckError | null } }
  /** The one automatic re-enqueue reached the queue (o25.4). */
  | { step: "re_enqueued"; detail: { tsp_id: number } }
  /** The re-enqueue waits: a transient refusal or an unverified profile (o25.4, o25.14.3). */
  | { step: "re_enqueue_waiting"; detail: ReEnqueueWait }
  /** A counted refusal of the re-enqueue, below the bound of 3 (o25.14.4). */
  | { step: "re_enqueue_refused"; detail: { refusals: number; why: string } };

/** Mirrors `commands::jobs::CancelResult` (serde `tag = "result"`) — what `cancel_job` returns
 *  (ADR-024 o22.3, o22.14.7): `delivered` ran a delivery now (`step` is what it did); `pending`
 *  recorded it for the poller's next step; `already_on_server` is a `cancelling` job's sweep retry;
 *  `moved_on` recorded nothing (the job had moved on); `dispatched` is a local cancel. */
export type CancelResult =
  | { result: "delivered"; already_pending: boolean; step: StatusStep }
  | { result: "pending"; already_pending: boolean }
  | { result: "already_on_server" }
  | { result: "moved_on"; status: JobStatus }
  | { result: "dispatched" };

/** Mirrors `commands::jobs::UndoResult` — what `undo_cancel` returns (ADR-024 o22.3). */
export type UndoResult = "undone" | "send_marked" | "nothing_pending";

// ── The memory and disk preflight (ADR-024 o26; `src-tauri/src/memory.rs`, `commands/memory.rs`) ──

/** Mirrors `memory::Fact<T>`: a host fact, or why it is unknown — never a stand-in 0. */
export type Fact<T> = { state: "known"; value: T } | { state: "unknown"; reason: string };

/** Mirrors `memory::Estimate` inside `EstimateState::Estimated`: U = n × (m + 100) + 140 MiB. */
export interface MemoryEstimate {
  ranks: number;
  maxcore_mib: number;
  maxcore_from_input: boolean;
  estimate_mib: number;
}

/** Mirrors `memory::EstimateState` (serde `tag = "state"`). */
export type EstimateState =
  | ({ state: "estimated" } & MemoryEstimate)
  | { state: "not_estimated"; reason: string };

/** Mirrors `memory::RamCheck`. `warns` is null without an estimate. */
export type RamCheck =
  | { state: "known"; mem_total_kib: number; threshold_mib: number; warns: boolean | null }
  | { state: "unknown"; reason: string };

/** Mirrors `memory::DiskCheck`. */
export type DiskCheck =
  | { state: "known"; avail_bytes: number; min_free_bytes: number; warns: boolean }
  | { state: "unknown"; reason: string };

/** Mirrors `memory::MemoryCheck`: one target's verdict for the current buffer (o26.7). */
export interface MemoryCheck {
  estimate: EstimateState;
  ram: RamCheck;
  disk: DiskCheck;
  proposal_mib: number | null;
  too_small_for_ranks: boolean;
  /** The server's last connection test (`host_facts_at`); null for this machine (read now). */
  facts_measured_at: string | null;
  warns: boolean;
}

/** Mirrors `commands/memory.rs::ServerMemoryCheck` (the check flattened beside the profile id). */
export type ServerMemoryCheck = MemoryCheck & { profile_id: string };

/** Mirrors `commands/memory.rs::MemoryEstimateReply` — `memory_estimate({ seq, input, target })`. */
export interface MemoryEstimateReply {
  seq: number;
  /** "Create Job": the draft only ever runs on this machine (o26.13.1). */
  local: MemoryCheck;
  /** "Create & Run" on the selected server; null when the selected target is this machine. */
  server: ServerMemoryCheck | null;
}

/** Mirrors `commands/memory.rs::LocalFittedMaxcore` — `local_fitted_maxcore()`. */
export interface LocalFittedMaxcore {
  ranks: number;
  mem_total_kib: Fact<number>;
  proposal_mib: number | null;
  default_maxcore_mib: number;
}

/** Mirrors `commands/memory.rs::MaxcoreSource` (ADR-024 o27.3, o27.12.4). */
export type MaxcoreSource = "local_fitted" | "server_proposal" | "server_default";

/** Mirrors `commands/memory.rs::FittedMaxcore` — `fitted_maxcore(target)`: the `%maxcore` a fan-out
 *  child gets on its run target, MiB. `clamped`: P was below 300 and this is the floor 300. */
export interface FittedMaxcore {
  mib: number;
  source: MaxcoreSource;
  clamped: boolean;
}

/** Mirrors `mcp::classify::MemoryVerdict` (serialised by its variant name): the memory preflight's
 *  three-state verdict on an input for one target (ADR-027 decision 4; C8). */
export type McpMemoryVerdict = "Fits" | "Warns" | "Unknown";

/** Mirrors `mcp::retarget::Retargeted` — `retarget_mcp_draft(id, target)` (ADR-027 M4d amendment,
 *  item 3): Anton moved a Claude draft to another run target. `from`/`to` are stored target texts
 *  (`"local"` or a profile id); `%maxcore` before and after are MiB; `verdict` is the memory verdict on
 *  the new input for the new target (a `Warns`/`Unknown` one also appended a P4 reason). */
export interface RetargetResult {
  job: Job;
  from: string;
  to: string;
  maxcore_before: number;
  maxcore_after: number;
  verdict: McpMemoryVerdict;
}

/** Mirrors `memory::HostResources` — `host_resources()`. */
export interface HostResources {
  mem_total_kib: Fact<number>;
  disk_avail_bytes: Fact<number>;
}

// --- The MCP switch (ADR-027 M2a, M2 amendment item 2) -----------------------------------------

/**
 * Mirrors `mcp::server::lifecycle::McpStatus` — `mcp_status()` / `mcp_set_enabled(on)`. Advisory:
 * a snapshot whose fields may momentarily disagree. `null` where Rust has `None`.
 */
export interface McpStatus {
  /** The DB-wide `mcp_enabled` row; `null` when it could not be read. */
  enabled: boolean | null;
  holds_lock: boolean;
  /** This instance serves. */
  serving: boolean;
  /** While a stop runs: its tracked tasks still running; `null` when no stop runs. */
  stopping_tasks: number | null;
  /** Clients connected to this instance. */
  connections: number;
  socket_path: string | null;
  /** Why this instance does not serve. */
  reason: string | null;
  /** This instance's read count (ADR-027 M4 amendment item 2). */
  reads: McpReads;
}

/** Mirrors `mcp::server::reads::ConnectionState`. */
export type McpConnectionState = "open" | "closing";

/** Mirrors `mcp::server::reads::ConnectionReads` — one live or closing connection's reads. */
export interface McpConnectionReads {
  /** The accept ordinal: stable across polls, unique for the app's process. */
  id: number;
  /** `closing`: its transport has closed (or MCP was switched off) and it is still draining. */
  state: McpConnectionState;
  reads: number;
  /** The non-zero counts, by tool name. */
  by_tool: Record<string, number>;
}

/**
 * Mirrors `mcp::server::reads::McpReads`. Covers **this instance only**: an instance that does not
 * serve counts nothing, so its total is not "Claude read nothing" (`readsLine` says so).
 */
export interface McpReads {
  /** Every read call this instance admitted since the app started (lost when the app exits). */
  total: number;
  connections: McpConnectionReads[];
}

// --- Settings → MCP: the grant, the audit log, "Cancel Claude's jobs" (ADR-027 M4a) ------------

/** Mirrors `commands::mcp::GrantState`. */
export type GrantState = "active" | "expired" | "revoked";

/** Mirrors `commands::mcp::GrantView` — `mcp_create_grant` / `mcp_revoke_grant` / `mcp_get_grant`. */
export interface GrantView {
  id: string;
  state: GrantState;
  /** UTC on the laptop's clock, `YYYY-MM-DD HH:MM:SS`. */
  created_at: string;
  expires_at: string;
  revoked_at: string | null;
  /** `"local"` or a server profile id. */
  targets: string[];
  /** Each granted level's signature, one line each. */
  levels: string[];
  max_jobs: number;
  max_in_flight: number;
  /** Stored: step A adds one, only a refund takes one back. */
  charged_jobs: number;
  /** Every non-terminal job charged to **any** grant (decision 5). */
  in_flight: number;
}

/** Mirrors `mcp::claude_jobs::ClaudeJobsSummary` — `mcp_claude_jobs_summary()`. */
export interface ClaudeJobsSummary {
  /** Claude's jobs in queued, running or cancelling: what the cancel would act on now. */
  to_cancel: number;
  /** Claude's drafts in step B: skipped. */
  submitting: number;
}

/** Mirrors `mcp::claude_jobs::ClaudeJobCancel`: one job's outcome. */
export type ClaudeJobCancel = { job_id: string; result: CancelResult } | { job_id: string; error: string };

/** Mirrors `mcp::claude_jobs::ClaudeCancelReport` — `mcp_cancel_claude_jobs()`. */
export interface ClaudeCancelReport {
  /** One entry per selected job, in the order cancelled (queued first). */
  jobs: ClaudeJobCancel[];
  skipped_submitting: number;
}

/** Mirrors `mcp::steps::McpReason`. */
export interface McpReason {
  row: string;
  message: string;
}

/** Mirrors `mcp::audit_view::AuditReasons` (serde `tag = "kind"`). */
export type AuditReasons =
  | { kind: "read"; list: McpReason[] }
  /** Not a reasons array: the raw text, cut to 1,024 characters. */
  | { kind: "unreadable"; raw: string; raw_clipped: boolean };

/** Mirrors `mcp::audit_view::AuditRowView` — one row of `mcp_list_audit`, or `mcp_audit_row(id)`. */
export interface AuditRowView {
  id: number;
  /** UTC on the laptop's clock, `YYYY-MM-DD HH:MM:SS`. */
  at: string;
  tool: string;
  /** Cut to 1,024 characters on a page (`args_clipped`); whole from `mcp_audit_row`. */
  args: string;
  args_clipped: boolean;
  /** The stored args' full length, in characters. */
  args_chars: number;
  /** `refused` / `proposed` / `submitted`, or `null` for an outcome that is not a disposition. */
  disposition: string | null;
  reasons: AuditReasons;
  job_id: string | null;
  grant_id: string | null;
}

/** Mirrors `mcp::audit_view::AuditPage` — `mcp_list_audit(beforeId, limit)`. */
export interface AuditPage {
  /** Newest first. */
  rows: AuditRowView[];
  /** The `beforeId` of the next (older) page; `null` when no older row exists. */
  next_before_id: number | null;
}

/** Mirrors `src-tauri/src/commands/reparse.rs::StaleJob` — one job a bulk re-parse would touch. */
export interface StaleJob {
  job_id: string;
  title: string;
  status: JobStatus;
  /** `old_parser_version`: its stored results come from an older parser; `parse_failed`: a
   * `completed` job carrying a recorded results-parse failure. */
  reason: "old_parser_version" | "parse_failed";
  stored_parser_version: number | null;
  error_message: string | null;
  /** The job directory exists on this machine; without it the job is skipped. */
  dir_present: boolean;
}

/** Mirrors `StaleScan` — the read-only answer of `list_stale_parse_jobs`. */
export interface StaleScan {
  /** The current parser version the stored rows are compared against. */
  parser_version: number;
  jobs: StaleJob[];
}

/** Mirrors `ReparseResult`. The two `kept_previous_*`: the job was `parsed` and is NOT downgraded,
 * its previous results kept — because the re-parse failed, or because the current parser stores no
 * results for it (a routed-away job type such as GOAT/SOLVATOR, or no `.property.txt`). */
export type ReparseResult =
  | "parsed"
  | "no_artifact"
  | "failed"
  | "kept_previous_parse_failed"
  | "kept_previous_no_result"
  | "skipped"
  | "error";

/** Mirrors `ReparseProgress` — the `reparse:progress` event after each job (1-based `done`). */
export interface ReparseProgress {
  done: number;
  total: number;
  job_id: string;
  title: string;
}

/** Mirrors `ReparseOutcome` — what one job's re-parse did. */
export interface ReparseOutcome {
  job_id: string;
  title: string;
  old_status: JobStatus;
  new_status: JobStatus;
  result: ReparseResult;
  /** The failure, or why the job was skipped / kept; null on `parsed` / `no_artifact`. */
  error: string | null;
}

// --- The SI export (ADR-021 B12 amendment) — each mirrors the Rust struct of the same name ------

/** Mirrors `reparse::StaleReason` (serde snake_case). */
export type StaleReason = "old_parser_version" | "parse_failed";

/** Mirrors `si_codes::HeldPrefix` — a prefix the unit's coded jobs hold, and how many. */
export interface HeldPrefix {
  prefix: string;
  count: number;
}

/** Mirrors `si_codes::Candidate` — a prefix a unit could take. */
export interface SiCandidate {
  prefix: string;
  allowed: boolean;
  /** The existing job outside the unit that holds the prefix, when not allowed. */
  blocked_by_job: string | null;
  /** No `si_codes` row at all has this prefix: taking it starts a new numbering. */
  new: boolean;
}

/** Mirrors `si_codes::ProposalReason` (serde `tag = "kind"`, snake_case). */
export type SiProposalReason =
  | { kind: "most_used"; count: number }
  | { kind: "from_group_name" }
  | { kind: "no_digits_in_name" }
  | { kind: "from_group_name_too_long"; candidate: string }
  | { kind: "from_group_name_not_allowed"; prefix: string; blocked_by_job: string };

/** Mirrors `si_codes::UnitPlan` — one top-level unit of an SI export. */
export interface SiUnitPlan {
  /** The group's id; the exported root's own id for its direct jobs. */
  unit_id: string;
  name: string;
  codable: number;
  coded: number;
  uncoded: number;
  held: HeldPrefix[];
  proposal: SiCandidate | null;
  reason: SiProposalReason;
}

/** Mirrors `si_export_run::SiStaleJob`. */
export interface SiStaleJob {
  job_id: string;
  title: string;
  code: string | null;
  reason: StaleReason;
}

/** Mirrors `si_export_run::SiPlan` — the read-only answer of `si_export_plan`. */
export interface SiPlan {
  group_id: string;
  group_name: string;
  units: SiUnitPlan[];
  stale: SiStaleJob[];
}

/** Mirrors `si_export_run::PrefixHolder`. */
export interface SiPrefixHolder {
  job_id: string;
  code: string;
  /** Group names from its project root down; empty when the job is in no group. */
  group_path: string[];
}

/** Mirrors `si_export_run::PrefixCheck` — the answer of `si_check_prefix`. */
export interface SiPrefixCheck {
  unit_id: string;
  typed: string;
  /** Upper-cased; null when not 1-8 of A-Z 0-9. */
  prefix: string | null;
  allowed: boolean;
  new: boolean;
  /** The export's own refusal text, when not allowed. */
  refusal: string | null;
  holder: SiPrefixHolder | null;
}

/** Mirrors `si_codes::NewCode`. */
export interface SiNewCode {
  job_id: string;
  code: string;
}

/** Mirrors `si_export_run::ExportReport` — what `export_group_si` returns. */
export interface SiExportReport {
  export_dir: string;
  jobs: number;
  coded: number;
  new_codes: SiNewCode[];
  geometries: number;
  skipped_live: number;
  no_job_dir: number;
  drafts: number;
  stale_without_geometry: string[];
}

/** Mirrors `si_codes_store::SeedReport` — what `import_si_codes` returns (or would, dry run). */
export interface SiSeedReport {
  inserted: number;
  unchanged: number;
  reserved_missing_jobs: string[];
  prefixes_spanning_roots: string[];
}
