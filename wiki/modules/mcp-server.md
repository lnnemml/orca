# MCP server — the job classifier, input assembly, grant core, transport, read tools and the write tools (`src-tauri/src/mcp/`)

[ADR-027](../architecture/adr-027-mcp-orchestration-server.md), units M1a, M1b, M2a, M2b, M3a, M3b and M4a. This module is the
guard that decides whether an AI model may spend compute. A `create_job` call ends in exactly one
of three dispositions: **REFUSED** (nothing is created), **PROPOSED** (a draft Anton runs by hand)
or **SUBMITTED** (charged to the active grant). The module also assembles the job's input, so the
model never writes a coordinate, a charge or a multiplicity (ADR-014 (1)).

The module has six layers. The **pure core** (M1a) is the classifier, the header grammar, the method
signature, the allowlist, the charge/multiplicity locator and the input assembly. The **DB-level
cores** (M1b) are schema v24, the grant core, steps A and C, the crash reconciliation, the
`submit_job` guard, the source resolver and the memory preflight; each is a `*_conn` function or
takes `&DbState`. The **app wiring** (M1b Part B) is the grant's Tauri commands (`commands/mcp.rs`),
the guard in the two commands that submit a job by hand, and `SidecarSmiles`, the resolver's SMILES
call over HTTP. The **transport** (M2a, `server/`) is the lock, the socket, the `rmcp` server with
23 tools (`get_grant`, the fifteen read tools below, `create_job`, `cancel_job`, `create_group`,
`wait_for_jobs`, `move_jobs`, `rename_group` and `move_group`), the admission gate, the lifecycle that switches it on and off, and the
`orcastudio --mcp` relay. The **read tools** (M2b; W1-M; ADR-032) are the ten read tools of decision 7, the
W1-M amendment's four (`compare_geometry`, `get_mode`, `list_molecules`, `get_goat_ensemble`) and ADR-032's
`get_profile` (its core over the pure `profile` module, [`profile.md`](profile.md)): each core in
`tools/` is a function over a `&Connection` (or `&DbState`) with its character cap, and
`server/read_tools.rs` registers it in the server with typed arguments, its lock and the mapping to
what the client receives. `server/wiring.rs` connects the transport to the app: `lib.rs` setup and
`ExitRequested`, the `main.rs` relay branch, and the switch's commands `mcp_status`/`mcp_set_enabled`,
which Settings → MCP calls. **`create_job`** (M3a) is the whole call as one pipeline (`create_job.rs`)
run as one task admitted through the gate (`server/create_job_task.rs`), with step A classifying
inside its transaction (`steps::decide_conn`), the real step B over the app's own submit paths
(`step_b.rs`) and the audit log (`audit.rs`); `server/create_job_tool.rs` registers it in the server,
and `server/wiring.rs` builds its seams over the app. **The M3b tools** are `cancel_job` (`cancel.rs`),
`create_group` (`create_group.rs`) and `wait_for_jobs` (`tools/wait.rs`), registered by
`server/m3b_tools.rs`; see "The M3b tools" below. **The organization writes** (ADR-027's B7
amendment; ADR-030 U4) are `move_jobs`, `rename_group` and `move_group` (`organize.rs`), registered by
`server/organize_tools.rs`; see "The organization writes" below. **Settings → MCP's cores** (M4a) are the read
count (`server/reads.rs`: every admitted read call counted per connection, and a total since app start
in `McpStatus.reads`), "Cancel Claude's jobs" (`claude_jobs.rs`) and the audit view (`audit_view.rs`),
with their commands in `commands/mcp.rs`; see "Settings → MCP's commands" below. The module stays
registered in `lib.rs` under a scoped `#[allow(dead_code)]`: a few items still have no non-test caller
(`audit_rows_conn`, test-only by design; `active_grant_conn`; test accessors).

**It fails closed.** A line outside the grammar is REFUSED (R1); a block, key or value outside the
allowlist is PROPOSED (P2); a source whose terminal state is unknown is REFUSED (R4); a memory
verdict that is not `Fits` is PROPOSED (P4); a grant that cannot be shown to cover the job is
PROPOSED (P5). Nothing reaches SUBMITTED by default.

## Files

| File | Contents |
|---|---|
| `mod.rs` | module docs and the submodule list |
| `header.rs` | `parse_header` → `ParsedHeader { keyword_lines, blocks, nested_openers, violations }`; `Block`, `SubBlock`, `BlockItem`, `Token` (`Word`/`Quoted`/`Braced`), `Violation` (`OutsideGrammar`, `Coordinates`); `sub_block_keywords` (`%geom`: `Constraints`, `Scan`; `%docker`: `GRIDCENTERATOMS`, `BIAS`) |
| `signature.rs` | `MethodSignature { keywords, solvation }` with `of_input` and `display`; `method_signature`; `NON_METHOD`; `is_pal_token` |
| `allowlist.rs` | `allowlist_findings` → `Vec<P2Finding { block, key, detail }>`; `constraint_entries` → `Vec<ConstraintEntry { text, index_tokens }>`; `docker_list_entries` → `Vec<DockerListEntry { list, text, items }>` (the `%docker` `GRIDCENTERATOMS` and `BIAS` lists, as written); `parse_index` (ASCII digits within `u32`); `is_recorded_index_form` |
| `charge_mult.rs` | `locate_charge_mult` → `Result<ChargeMult, ChargeMultError>` |
| `classify.rs` | `classify_mcp_job(&ClassifyInput) -> Disposition`; the input types and the typed reasons (below); `MAX_OPEN_PROPOSALS = 50`, `OPT_FAMILY`, `FREQ_TYPE`, `NEB_FAMILY` |
| `assemble.rs` | `assemble(header, maxcore_mib, atoms, charge_mult, source_label) -> Result<Assembled, AssemblyError>`; `comment_safe_label`; `AppSet`; `COORD_TOLERANCE_ANG = 1e-6`; `read_coordinate_block`, the strict `* xyz` block reader shared with the resolver; `check_same_atoms` → `AtomsMismatch`, the atom comparison shared with `lineage::stamp_for` (ADR-031) |
| `grant.rs` | `create_grant_conn`, `revoke_grant_conn`, `get_grant_conn`, `active_grant_conn`, `grant_snapshot_conn -> Option<CurrentGrant { id, snapshot }>`, `in_flight_conn`; `Grant` (with `status_at(now)`), `NewGrant`; `target_text`/`target_of` (`"local"` or a profile id); `begin_immediate`, `now_utc_conn`, `check_utc_text`; `get_grant`'s time helpers `rfc3339_of_utc_text` (`YYYY-MM-DDTHH:MM:SSZ`), `epoch_seconds_of_utc_text`, `expires_in_s(expires_at, now, status)` (`None` unless `Active`) |
| `steps.rs` | `create_job`'s step A `decide_conn(conn, StepAInput) -> Decided` (`Refused`/`Proposed`/`Charged`; its insert writes the ADR-031 source stamp, "The geometry source" below), `open_proposals_conn` (R8's count), its step C `finish_submit_audited_conn -> StepC` and `step_c_audit`; M1b's P5-only step A `charge_and_insert_conn -> StepA` (with `charge_and_insert_with`, `McpJobDraft`) and unaudited `finish_submit_conn`, **test-only** (`#[cfg(test)]`: no app code can charge or refund without an audit row), which share the charge and finish bodies (`charge_in_tx`, `finish_in_tx`) and the stored target's write (`stamp_mcp_target`); `reconcile_submitting_conn -> Reconciled` (with its outcome rows; `RECONCILIATION_ARGS`), `submit_refusal_for_mcp_state`, `refuse_while_mcp_submitting`, `submit_job`'s target guard `refuse_off_target_conn(conn, &Job, requested)` with `LEGACY_DRAFT_NOTE` and `DELETED_PROFILE_NOTE`, the transitions' mismatch check `refuse_target_mismatch_conn(conn, &Job, requested)` and the shared `requested_target`; `McpReason { row, message }` and its constructors, `stored_reasons` / `reasons_json`; `SUBMITTING` |
| `retarget.rs` | Anton's retarget of a Claude draft (M4d amendment): `retargetable(&Job)`, `check_run_target_conn`, the pure `check_maxcore_edit(before, after, maxcore)`, `target_words_conn`, `retarget_message`, `retarget_reasons(&[McpReason], &RetargetRecord) -> (all, appended)`, phase 1 `plan_retarget_with(&dyn RetargetWorld, id, target, edit) -> RetargetPlan`, phase 2 `commit_retarget_conn(conn, &RetargetPlan) -> Retargeted`, `retarget_with` / `retarget_mcp_draft_core`, and `retarget_and_announce(world, sink, id, target)` (the core, then `job:status` through a `PollerSink`); the `RetargetWorld` seam and `AppRetargetWorld`; `RETARGET_TOOL` (`app:retarget`), `RETARGET_ROW`, `NAME_MAX_BYTES`, `CHANGED_WHILE_RETARGETING`. Tests in `retarget_tests.rs` |
| `audit.rs` | the audit log: `append_audit_conn(conn, &AuditEntry)`, `audit_rows_conn -> Vec<AuditRow>` (test-only; a `reasons` that does not parse is its error), `bounded_reasons`, `AuditDisposition`; `CREATE_JOB`, `AUDIT_REASONS_MAX` (20), `REASON_MESSAGE_MAX_BYTES` (400) |
| `audit_view.rs` | the audit view's reader: `list_audit_conn(conn, before_id, limit) -> AuditPage { rows, next_before_id }`, `audit_row_conn(conn, id) -> AuditRowView` (`NotFound` for an unknown id), `page_limit`, `read_reasons -> AuditReasons` (`Read { list }` / `Unreadable { raw, raw_clipped }`); `AuditRowView { id, at, tool, args, args_clipped, args_chars, disposition, reasons, job_id, grant_id }`; `AUDIT_PAGE_DEFAULT` (50), `AUDIT_PAGE_MAX` (200), `AUDIT_ARGS_PAGE_CHARS` (1,024), `AUDIT_REASONS_RAW_CHARS` (1,024). Tests in `audit_view_tests.rs` |
| `claude_jobs.rs` | "Cancel Claude's jobs": `select_claude_jobs_conn -> ClaudeJobsSelection { to_cancel, submitting }` over the one statement `CLAUDE_JOBS_SQL`, `claude_jobs_summary_conn -> ClaudeJobsSummary { to_cancel, submitting }`, `selection_of_rows(Vec<SelectedRow>)` (the rule-#9 post-condition over the statement's rows), `cancel_claude_jobs(&DbState, cancel_one) -> ClaudeCancelReport { jobs, skipped_submitting }`; `ClaudeJobCancel { job_id, outcome }`, `ClaudeJobOutcome` (`Result`/`Error`). Tests in `claude_jobs_tests.rs` |
| `create_job.rs` | the `create_job` pipeline: `run_create_job(&CreateJobEnv, CreateJobArgs) -> CreateJobResult`, its halves `decide -> Decision` (`Done`/`Charged`) and `submit_charged` (over `submit_charged_with`, whose step C transaction and waits are seams); `audit_args`; the seams `CreateJobEnv { db, smiles, host, step_b, emit }`, `StepB` (→ `StepBOutcome`), `StatusEmit`; the result types `Outcome`, `SetByApp`, `SubmitReport`; the bounds `HEADER_MAX_BYTES`, `SOURCE_MAX_BYTES`, `TARGET_MAX_BYTES`, `GROUP_ID_MAX_BYTES`, `TITLE_MAX_BYTES`, `AUDIT_HEADER_MAX_BYTES`, `STEP_B_MESSAGE_MAX_BYTES`; `STEP_C_RETRY_WAITS` (250 ms, 1 s) |
| `cancel.rs` | `cancel_job`'s core: `run_cancel_job(&Poller, &CancelJobArgs, dispatch) -> CancelJobResult` (`Refused`/`Requested`/`Failed`), `precheck_conn -> Precheck` (`Refused`/`Proceed`), `outcome_row_conn`, `outcome_reasons`, `requested_reason`, `result_tag`, `audit_args`; `CANCEL_JOB`, `JOB_ID_MAX_BYTES` (64), `NOT_CLAUDES`, `DRAFT_REFUSED`, `SUBMITTING_REFUSED`. Tests in `cancel_tests.rs` |
| `create_group.rs` | `create_group`'s core: `run_create_group(conn, &CreateGroupArgs { name, parent_id: String }) -> CreateGroupResult`, `check_args` (→ the trimmed name), `create_group_audited_conn`, `audit_args`; the root-set post-condition `root_ids_conn` + `check_roots_unchanged` (`pub(crate)`, for every organization write); `CREATE_GROUP`, `GROUP_NAME_MAX_CHARS` (200), `PARENT_ID_MAX_BYTES` (64), `PARENT_ID_EMPTY`. Tests in `create_group_tests.rs` |
| `organize.rs` | The organization writes' cores: `run_move_jobs(conn, &MoveJobsArgs { job_ids, group_id: Option<Option<String>> }) -> MoveJobsResult` (`Moved { destination, moved, unchanged }` / `Unchanged` / `Refused(Refusal)`), `run_rename_group(conn, &RenameGroupArgs) -> RenameGroupResult` (`Renamed` / `Unchanged` / `Refused`), `run_move_group(conn, &MoveGroupArgs) -> MoveGroupResult` (`Moved` / `Unchanged` / `Refused`); `missing_jobs_message`, `move_jobs_audit_args`; `MOVE_JOBS`, `RENAME_GROUP`, `MOVE_GROUP`, `MOVE_JOBS_MAX` (100), `ID_MAX_BYTES` (64), `MISSING_SHOWN` (5), `MISSING_ID_ECHO_BYTES` (40), `UNDER_ITSELF`. Tests in `organize_tests.rs` |
| `group_tree.rs` | The group tree as the tools read it (pure): `GroupIndex::new(&[Group])` with `chain_at`/`chain` (the bounded walk root → group; `TreeError::DanglingParent`/`Cycle` "group hierarchy is corrupt", `Unknown`), `project_id(chain)`, `path_text(chain)` (joined by `PATH_SEPARATOR` `" › "`, cut to `GROUP_PATH_MAX_BYTES` 360), `child_count`; the path search `search_form` (NFKC + lower case), `query_tokens`, `matches_tokens`, `matches_path_query`. Tests (parity with `src/groups/destination.test.ts`) in `group_tree_tests.rs` |
| `step_b.rs` | the real step B: `RealStepB<W: SubmitWorld>` (`StepB`), `local_step_b`, `remote_step_b` over `RemoteParts { db, in_flight, remote, memory, sink, data_dir, runner }`, the pure `closing_reason(exiting, gate_open)`; `APP_CLOSING`, `MCP_SWITCHING_OFF` |
| `create_job_tests.rs`, `step_a_tests.rs`, `step_b_tests.rs`, `create_job_test_support.rs` | the pipeline's tests, step A's and the audit's, the real step B's (over a scratch `SubmitWorld` and the `ssh_backend` fake runners), and their shared world (a profile with known memory facts, a grant on it, a converged source job, `FakeStepB`, `RecordingEmit`) |
| `resolve.rs` | `SourceRef::parse` (with `IrcFrame`), `resolve_source(&DbState, reference, &dyn SmilesTo3d)`, `resolve_db_conn`, `job_ts_geometry` (E6), `ResolveError`, `header_of_input`; the `SmilesTo3d` seam and `SmilesStructure` |
| `irc_source_tests.rs` | the IRC sources (ADR-029 G1) on real parsed IRC jobs (`tests/fixtures/irc/`): the grammar, the stored verdict, each R4 reason (E8 multi-step, E9 non-converged OptTS, E10 end = TS included), the reader's refusals through the resolver, P3, the bare-IRC refusal through `create_job` and `get_geometry`, the E6 mode base, the verdict in the read tools, and each end's detail in them (ADR-029 §2a, G1d): the values beside the verdict with their sign and kcal/mol factor, and an absent detail omitted with its reason |
| `sidecar_smiles.rs` | `SidecarSmiles: SmilesTo3d` (`from_status(&SidecarStatus)`), `check_reply`; `SMILES_CONNECT_TIMEOUT` (5 s), `SMILES_TIMEOUT` (30 s) |
| `preflight.rs` | `mcp_maxcore(db, meminfo, data_dir, target) -> McpMaxcore` (= the shared `FittedMaxcore { mib, source, clamped }`), `memory_verdict_for -> MemoryVerdict`, the pure `verdict_of` |
| `tools/mod.rs` | the read tools' shared core: `ToolError` (`Refused`, `Measure`, `TooLarge`, `App`; `from_app` reads `NotFound` as a refusal), `ToolError::refused` (message ≤ 600 bytes), `echo` (echoed input ≤ 200 bytes), `CLIENT_SPILL_CHARS` (50,000), `RESULT_CAP_BYTES` (40,000), `size_of_text` (UTF-8 bytes), `result_text`, `within_cap` (the size post-condition), `clip` (serialised bytes, escapes counted), `page_limit` |
| `tools/jobs.rs` | `list_jobs(conn, &JobFilter, offset, limit) -> JobsPage`, `get_job(conn, id) -> JobView`; `JobSummary`, `ChargeMultView`, `ReasonView`; `lineage_fields` (`source_ref`, `source_note`: guarded, then cut to `SOURCE_REF_LIST_BYTES`/`SOURCE_NOTE_LIST_BYTES` or `…_VIEW_BYTES`); the field-level guard (`WITHHELD`, `withheld_fields`) and `tripwire`, the backstop on the serialised view |
| `tools/header_view.rs` | `reconstruct(input)`: `get_job`'s header built from `parse_header`, the allowlist and the display-only list, never raw text; `coordinate_row(line, Field)` (the tripwire's detector; `Field::Header`/`Text`); `GEOMETRY_BLOCKS`, `DISPLAY_INTEGER_KEYS`, `hides_bang_token` (`is_numeric_token` or `has_decimal_number`), `HIDDEN_TOKEN`, `is_identifier` |
| `tools/results.rs` | `get_results(conn, id) -> ResultsSummary`; `FrequencySummary`, `ScanSummary`/`ScanPointView`, `NebSummary`/`MepPointView` |
| `tools/geometry.rs` | `get_geometry(conn, reference) -> GeometryView`, `measure(conn, reference, indices) -> MeasureView`, the pure `measure_atoms -> Result<Measured, MeasureRefusal>`, `ase_dihedral`; an IRC end as shown: the pure `IrcEndView::of(IrcEndStatus, &ParsedResults) -> IrcEndView { status, detail: IrcEndDetailView::{Shown, Absent} }` and `irc_end_of(conn, ref, src)` (shared with `compare_geometry`); `GEOMETRY_MAX_ATOMS` (600), `COINCIDENT_ANG`, `COLLINEAR_SIN` (both 1e-6), `SOURCE_MAX_BYTES` (200), `IRC_DETAIL_PARSER_VERSION` (9), `DETAIL_ABSENT_MAX_BYTES` (400) |
| `tools/output.rs` | `output_path(conn, id)` (the DB read), `read_output_at(job_id, path, &OutputRequest) -> OutputView` (`Tail`/`Search`/`NoOutput`, no lock) |
| `tools/manual.rs` | `search_manual(conn, query, limit) -> ManualResults` over `manual::index::search_manual` |
| `tools/targets.rs` | `list_run_targets(conn)`, `list_run_targets_at(conn, local_time, now_min)`, the pure `window_state(window, now_min) -> WindowState`, `local_now`; the `target` resolver `resolve_target(text, &[ProfileName { id, name }]) -> Result<Target, TargetRefusal>` and `resolve_target_conn(conn, text)` |
| `tools/superpose.rs` | the pure superposition (Horn's quaternion, unweighted): `superpose(mobile, target) -> Result<Superposition, SuperposeError>` (`apply`, `rotate`), `check_rotation`, `checked_rmsd` (the RMSD post-condition); `ROTATION_TOL` (1e-9), `RMSD_TOL_ANG` (1e-8), `COLLINEAR_ANG` (1e-6), `DEGENERATE_REL` (1e-9). Tests in `tools/superpose_tests.rs` |
| `tools/compare.rs` | `compare_geometry(conn, a, b, atoms) -> CompareView` (the resolver's sources, without `get_geometry`'s whole-source cap) over the pure `compare_atoms(a, b, atoms) -> Comparison`, `compared_indices`; `PairChange`; `PERCEPTION_FACTOR` (1.2), `CHANGE_LIST_MAX` (50). Tests in `tools/compare_tests.rs` |
| `tools/mode.rs` | `get_mode`'s core: the DB read `mode_job_conn -> ModeJob`, the file read `hess_masses`, `get_mode_of(ReadModeJob, …, compare) -> GetModeView`; the pure `mode_column`, `mode_view(freq, mode_index, groups, include_vector) -> ModeView`, `compare_modes(ModeSide { frequencies, final_geometry, mode_index, masses }, …, atoms) -> ModeComparison` (mass-weighted), `check_mass_weighted_orthogonality`, `outside_hess_frame(input)` (NEB / UseSym), `imaginary_mode_indices`; `MASS_WEIGHTED_ORTHOGONALITY_TOL` (1e-6), `MODE_NORM_TOL` (1e-6), `ATOM_SHARE_FLOOR` (0.001), `ATOM_SHARES_MAX` (100), `GROUPS_MAX` (20), `VECTOR_DECIMALS` (6). Tests in `tools/mode_tests.rs` |
| `tools/goat.rs` | `get_goat_ensemble`'s core: `goat_job_conn` (the DB read), `goat_ensemble_at(job_id, dir, input, offset, limit)` (no lock) over `goat_ensemble_view`; `comment_members`, `scan_final_ensemble_block`, `check_against_block -> PopulationCheck`, the ports `delta_e_kcal` / `boltzmann_weights`, `named_unit_ratio`; `GoatRefusal`; `GOAT_MEMBERS_MAX` (200), `GAS_CONSTANT_KCAL_MOL_K`, `ROOM_TEMPERATURE_K`, the tolerances. Tests in `tools/goat_tests.rs` |
| `tools/profile.rs` | `get_profile`'s core (ADR-032): `get_profile_with(db, &ProfileRequest, before_read) -> ProfileAnswer` (`Served(ProfileView)` or `Refused(RefusedView)`; `check_echo_bounds` — every over-long field, by position — and the core's `validate` first; the member rows in one statement under one hold, `member_rows_conn`; the guard dropped; `output_ends` reads each `output.out` head (`read_head`, capped forward read) and tail (`local_backend::read_tail`); `crate::profile::compute_profile`; `render` and `within_cap`); `refusal_of` (a `ProfileError` as a successful `RefusedView`: one `RefusalEntry` per problem, identity in `point_indices`/`job_ids` (≤ 8, `echo`), the reason alone in `problem` (≤ 600); `Internal` stays an app error), `refused_view` (the entry-boundary, maximal cut against the served envelope), `RefusedKind`, `REFUSAL_JOB_IDS_MAX` (8), `REFUSAL_ENTRY_MAX_BYTES` (2,400); `ProfileView` (with `refused: null`), `JobView`, `PointView`, `MemberRef`, `TABLE_HEADER`, `TITLE_MAX_BYTES` (60). Tests in `tools/profile_tests.rs` |
| `tools/memory.rs` | `memory_estimate(db, meminfo, data_dir, header, target) -> MemoryEstimateView` (takes no lock of its own) |
| `tools/groups.rs` | `list_groups(conn, &GroupsQuery { name_contains, name_equals, project, path_contains, offset, limit }) -> GroupsPage` over `list_groups_conn` and `group_tree`; `group_place_conn(conn, id) -> GroupPlace { path, path_truncated, subgroup_count }` (`create_job`'s report); `GROUPS_MAX` (50), `PROJECT_ID_MAX_BYTES` (64), `PATH_FILTER_MAX_CHARS` (200) |
| `tools/molecules.rs` | `list_molecules(conn, name_contains, offset, limit) -> MoleculesPage`, `like_substring`, `hill_formula`; `MOLECULES_DEFAULT` (50), `MOLECULES_MAX` (80), `MOLECULE_NAME_MAX_BYTES` (120), `FORMULA_MAX_BYTES` (32). Tests in `tools/molecules_tests.rs` |
| `tools/wait.rs` | `wait_for_jobs(&WaitArgs, closed, &dyn StatusReader, &dyn WaitClock, tick) -> WaitEnd` (`Answered(WaitResult)`/`ConnectionClosed`), `check_args -> WaitRequest`, the pure `changes`, `read_statuses_conn`; the seams `StatusReader` (the app's `DbStatusReader`) and `WaitClock` (the app's `TokioClock`), `SeamFuture`; `WaitResult`, `StatusChange`; `WAIT_MAX_S` (600), `WAIT_TICK` (2 s), `KNOWN_MAX` (50), `JOB_ID_MAX_BYTES` (64), `GONE`. Tests in `tools/wait_tests.rs` |
| `tools/*_tests.rs`, `tools/test_support.rs` | one test file per tool file plus `budget_tests.rs`; `test_support` (`pub(crate)`) has the unit-name walk (`unitless_numeric_keys`), `assert_fits`, row builders, and the fixtures that drive each core to its cap (`largest_get_job`, `largest_list_jobs`, `results_json`, `grid_molecule`, `output_job`, `largest_tail_lines`/`largest_search_lines`, `index_manual`/`largest_manual`, `largest_profiles`, `largest_groups`), shared with the end-to-end tests |
| `*_tests.rs`, `test_db.rs` | one test file per submodule, plus `submit_guard_tests.rs` for the guard's wiring; `test_db.rs` builds a migrated scratch database per test |
| `../commands/mcp.rs` | the grant commands `mcp_create_grant`, `mcp_revoke_grant`, `mcp_get_grant`, `mcp_level_from_job` and their `*_core`/`*_conn` bodies; `GrantView`, `GrantState`; `get_grant`'s `current_grant_for_mcp_conn -> McpGrantView` (RFC 3339 times, `expires_in_s`); the switch's `async` commands `mcp_status`, `mcp_set_enabled(on)` over `mcp_status_core`/`mcp_set_enabled_core`; Settings → MCP's `mcp_claude_jobs_summary`, `mcp_cancel_claude_jobs` (over `cancel_claude_jobs_off_thread`), `mcp_list_audit`, `mcp_audit_row`. Tests in `commands/mcp_tests.rs` |
| `switch.rs` | the switch's row: `MCP_ENABLED_KEY` (`mcp_enabled`), `read_enabled_conn`, `write_enabled_conn`, `is_reserved_setting` |
| `server/mod.rs` | the transport's submodule list; `CONNECTIONS = 4`, `REQUESTS_PER_CONNECTION = 4`; the `DbSource` seam (`impl DbSource for DbState`) |
| `server/paths.rs` | `resolve(runtime_dir, app_data_dir) -> Result<McpPaths, PathRefusal>`, `resolve_for_this_user`, `sun_path_max` (107); `McpPaths { dir, lock, socket, base }` |
| `server/lock.rs` | `try_acquire(path) -> Result<Acquire, LockError>` (`Acquired(McpLock)` / `HeldElsewhere`), `has_cloexec` |
| `server/socket.rs` | `prepare_dir`, `bind(paths, own_uid, after_bind) -> BoundSocket { listener, identity }`, `check_modes`, `unlink_if_same(identity) -> Unlinked`; `DIR_MODE = 0o700`, `SOCKET_MODE = 0o600` |
| `server/listener.rs` | `accept_loop`, the peer check (`PeerUid`, `kernel_peer_uid`, `own_uid`, `peer_allowed`), the per-start `Registry`, the read ledger's enter (at admission) and fold (after the drain), the `Transport` stream wrapper |
| `server/reads.rs` | the read count: `TOOL_KINDS` (every tool, `Read`/`Write`), `READ_TOOL_COUNT` (17; the W1-M reads and `get_profile` take read slots), `kind_of`; `ReadCounts` (a connection's atomics: `count`, `total`, `by_tool`); `ReadLedger` (`enter`, `fold`, `snapshot`); `McpReads { total, connections }`, `ConnectionReads { id, state, reads, by_tool }`, `ConnectionState` (`Open`/`Closing`). Tests in `server/reads_tests.rs` |
| `server/service.rs` | `McpService` (the `rmcp` `ServerHandler`: `get_grant`, the permit in `call_tool`, one router of `get_grant`, the read tools, `create_job` and the M3b tools), `ConnState { closed, permits, reads }`, `HostPaths { meminfo, data_dir }` (`production(data_dir)`); `OWN_PERMIT_TOOLS`, `takes_own_permit`; `bound_errors`/`bounded_error_text`, `ARGUMENT_ERROR_PREFIX`; `RECOVERY_SENTENCE`, `INSTRUCTIONS`, `BUSY` |
| `server/read_tools.rs` | the fifteen read tools registered (`#[tool_router(router = read_tools_router)]`): their descriptions, argument structs (`ListJobsArgs`, `JobIdArgs`, `GeometryArgs`, `MeasureArgs`, `ReadOutputArgs`, `SearchManualArgs`, `MemoryEstimateArgs`, `ListGroupsArgs`, `CompareGeometryArgs`, `GetModeArgs` with `CompareToArgs`, `ListMoleculesArgs`, `GoatEnsembleArgs`, `ProfileArgs` with `ProfilePointArgs` / `ProfileMemberArgs` / `ProfileKindArg` / `ProfileRoleArg` (`into_request` → the core's `ProfileRequest`), `NoArgs`; all `deny_unknown_fields`), `output_request`; `McpService::mode` / `goat` / `profile` (the lock for the DB read only); the mapping `respond` → `served_text` (the cap at the boundary) / `error_text`; `on_blocking_pool`, `McpService::with_db` |
| `server/gate.rs` | `AdmissionGate` (`open`, `close`, `spawn`, `task_count`, `wait_all`), `GateClosed` ("MCP is shutting down") |
| `server/create_job_task.rs` | `create_job_call(&ConnState, &AdmissionGate, Arc<CreateJobEnv>, CreateJobArgs)`: the handler's side — the permit, the gated spawn of the one task, the await; `WriteSeams { smiles, step_b, emit, cancel }` (the write tools' seams, what the lifecycle environment carries) and `WriteWiring { gate, env, cancel }` (what each connection's service gets). Tests in `server/create_job_task_tests.rs` |
| `server/create_job_tool.rs` | `create_job` registered (`#[tool_router(router = create_job_router)]`): `CREATE_JOB_DESCRIPTION`, `CreateJobToolArgs` (`deny_unknown_fields`). Tests in `server/create_job_tool_tests.rs` |
| `server/organize_tools.rs` | `move_jobs`, `rename_group` and `move_group` registered (`#[tool_router(router = organize_tools_router)]`): `MOVE_JOBS_DESCRIPTION`, `RENAME_GROUP_DESCRIPTION`, `MOVE_GROUP_DESCRIPTION`, the argument structs (`MoveJobsToolArgs` with the `present` deserializer and the `group_id_required_nullable` schema transform, `RenameGroupToolArgs`, `MoveGroupToolArgs`). Tests in `server/organize_tools_tests.rs` |
| `server/m3b_tools.rs` | `cancel_job`, `create_group` and `wait_for_jobs` registered (`#[tool_router(router = m3b_tools_router)]`): `CANCEL_JOB_DESCRIPTION`, `CREATE_GROUP_DESCRIPTION`, `WAIT_FOR_JOBS_DESCRIPTION`, the argument structs (`CancelJobToolArgs`, `CreateGroupToolArgs`, `WaitForJobsToolArgs`; `deny_unknown_fields`); the seam `CancelWorld` (`run(CancelCall)`), `Dispatch`, `cancel_in`, `wait_answer`, `CONNECTION_CLOSED`. Tests in `server/m3b_tools_tests.rs` |
| `server/lifecycle.rs` | `McpLifecycle` (`tick_step`, `set_enabled`, `status`, `on_exit_requested`, `gate`, `is_exiting`), the pure `decide` and `pass_through`; `LifecycleEnv` (`production(db, host, write_seams)`, `production_at(db, paths, host, write_seams)`; its `host` reaches every connection's service, and with `db` and `write_seams` it makes the one `CreateJobEnv`), `Hooks`, `Observed`, `Action`, `Why`, `McpStatus` (with `reads`), `ExitDecision`, `Executor` (`BlockingPool`), `ExitSteps`, `StopHandle`; `with_busy_timeout`, `RECONCILE_BUSY_TIMEOUT` (250 ms) |
| `server/wiring.rs` | the app's side: `ManagedDb` (the `DbSource` over the managed `DbState`), `wired_lifecycle(db, paths, host, write_seams)`, `app_lifecycle(app, data_dir)`, `start_ticks`; the write tools' app seams `app_write_seams(app)`: `AppSubmitWorld` (`SubmitWorld`), `AppEmit` (`StatusEmit`: `job:status` and `groups:changed`, `GROUPS_CHANGED`), `AppSmiles` (`SmilesTo3d`), `APP_NOT_READY`; `cancel_job`'s world `AppCancelWorld` (`CancelWorld`: `poller_is_managed`, then `with_poller` + `commands::jobs::dispatch_cancel`), `CANCEL_NOT_READY`; `exit_requested`, `handle_exit_request`, the pure `prevents_exit`, `guarded_steps`, `backstop`/`run_backstop`/`backstop_steps` → `Backstop` (`Hung`/`Died`/`StillAlive`), `hard_end` (`libc::_exit(1)`), `BackstopTimings`, `EXIT_FLOW_DEADLINE` (60 s), `EXIT_GRACE` (10 s), `BACKSTOP_STEPS_DEADLINE` (20 s); `is_relay_invocation`, `relay_main` |
| `server/tick.rs` | `run_ticks(lifecycle, interval)`, `Interval`, `Every`, `TICK = 30 s` |
| `server/relay.rs` | `relay(stdin, stdout, stderr, socket_path) -> RelayEnd` over `relay_with(stdin, stdout, stderr, connector, clock)`; `Connector` (`SocketPath`), `Clock` (`SystemClock`); `RelayEnd` (`ClientClosed` 0, `GaveUp` 1, `NotRunning` 2, `Failed` 1; `From<RelayEnd> for ExitCode`); `NOT_RUNNING`, `OUTCOME_UNKNOWN`, `NOT_SENT`, `LOST`, `RECONNECTED`, `RETRY_EVERY` (500 ms), `GIVE_UP_AFTER` (60 s), `DRAIN_AT_MOST` (5 s), `REPLAY_TIMEOUT` (10 s), `HELD_AT_MOST` (= `REQUESTS_PER_CONNECTION`), `REPLAY_ID_PREFIX` |
| `server/relay_wire.rs` | the relay's pure view of a line: `LineSplitter`, `read_client` → `ClientLine` (`Request(Request)` / `Notification { method, cancels }` / `Response` / `Invalid(code)`), `read_server` → `ServerLine`, `id_key`; the lines it writes itself: `tool_error_line(id, text, protocol_version)`, `rpc_error_line`, `answer(request, text, legacy_version)`, `invalid_line`, `with_id`, `carries_result_type`; the method and code constants. Tests in `server/relay_wire_tests.rs` |
| `server/*_tests.rs`, `server/test_support.rs` | one test file per submodule plus `server_tests.rs` (the server end to end over a real socket), `read_tools_tests.rs` (the read tools end to end, over a recording `DbSource`) and `create_job_tool_tests.rs` (`create_job` end to end); `test_support` has the scratch dir and DB, a counting environment, `no_write_seams()` (seams for a test that does not exercise a write tool) and a raw NDJSON MCP client (`call`, `call_and_wait`) |
| `../../tests/mcp_relay_bin.rs` | the built `orcastudio --mcp` run as a real process (an integration test): the start-up exit 2, a refused path, relaying and staying after a server close, a stateless session surviving an unlink and rebind, the drain's two endings (EOF / `ECONNRESET`) with the host facts they rest on, a partial line at EOF |

## The classifier's input and output

`ClassifyInput` is plain data that M1b assembles before step A:

- `header: &ParsedHeader`;
- `source: &Result<ResolvedSource, ResolveError>`. `ResolveError` is `Problem(SourceProblem)` — a
  named R4 reason, reported as itself — or `Other(String)` (a parse, lock or read error), reported as
  `SourceProblem::Unresolved`. A `ResolvedSource` holds:
  - `kind` (`Job`, `ScanFrame`, `NebImage`, `GoatMember`, `IrcEnd`, `IrcTs`, `Molecule`, `Smiles`) and
    `label`;
  - `atoms: Vec<SourceAtom>` (element and Å coordinates, rule #11);
  - `charge_mult: Result<ChargeMult, ChargeMultError>`;
  - `terminal_success: Option<bool>`, `converged: Option<bool>`;
  - `opt_signature: Option<MethodSignature>`;
  - `irc_end: Option<IrcEndStatus { end: F | B, verdict }>` — set only for an `irc:F|B` source;
- `target: &Target` (`Local` or `Server { profile_id }`);
- `memory: MemoryVerdict` (`Fits`, `Warns`, `Unknown`);
- `grant: Option<&GrantSnapshot>` (status, targets, levels, `charged_jobs`, `max_jobs`, `in_flight`,
  `max_in_flight`);
- `open_proposals: u32`.

`Disposition` is `Refused(Vec<RefusedReason>)`, `Proposed(Vec<ProposedReason>)` or `Submitted`.
Every reason has `row()` (`"R1"` … `"P5"`) and `message()`. The REFUSED rows are checked first and
every matching one is listed; only if none matches are the PROPOSED rows checked, again all listed.

## The rows in code

| Row | Where | Rule |
|---|---|---|
| R1 | `header.rs` `Violation::OutsideGrammar` → `RefusedReason::OutsideGrammar` | a line that is not `!`, a `%…end` block, a `#` comment or blank; text after a block's `end`; a block that never closes; a `%` block, `!` line or `$` line inside a block; an unterminated quote or brace, a `#` inside one, a control character or non-ASCII whitespace; **any line with two or more `#`**; **any non-ASCII character on a `!` line**; **a `%docker` list sub-block whose body is not exactly one non-empty `{…}` list, and a `GRIDCENTERATOMS` or `BIAS` written twice in one `%docker`; a `{…}` that is a direct item of a `%docker` block, not inside a list sub-block** (see the grammar section). The first line is quoted and the rest counted |
| R2 | `Violation::Coordinates`, a `%coords` block anywhere, and `classify.rs` `header_rows` | any `*` line, inside a block or not; **a `%docker` top-level word whose leading `[A-Za-z0-9_]` run, ASCII case-folded, is `gridcenter`** (`GRIDCENTER 1.0, 2.0, 3.0`, `GRIDCENTER=1,2,3`, `GridCenter[0] 1.0`, `GRIDCENTER,1,2,3`, a bare `GRIDCENTER`), a Cartesian position the model would write, whatever follows. `GRIDCENTERATOMS` (run `gridcenteratoms`) is not matched, and `GUEST "file"` is not R2 (it stays P2). The excerpt is `%docker GRIDCENTER` |
| R3 | `classify.rs` `header_rows` | a `%pal` or `%maxcore` opener anywhere, or a `!` token matching `^PAL\d*$` in any case |
| R4 | `source_rows` | unresolved; `terminal_success == Some(false)`; a job-derived source with `terminal_success == None`; `converged == Some(false)`; no atoms; charge/multiplicity unreadable — that reason is `ChargeMultError::kind_and_line`, a kind and a line, never the source's `* xyz` text (it reaches the model and the audit log). **IRC (ADR-029 §2):** any named problem the resolver returns (`NotAnIrcJob`, `IrcMultiStep`, `IrcNeedsFrame`, `NotConverged` for an end of a non-converged OptTS, `IrcVerdictMissing`, `IrcEndAbsent`, `IrcUnitCheck`, `IrcEndIsTs` — see the resolver below); and, here, an `irc_end` whose verdict is `MaxIterations` or `Unknown` under a header with no `OPT_FAMILY` token → `IrcEndNotConverged`, an `Absent` one → `IrcEndAbsent` |
| R5 | `source_rows` | an element unknown after case normalisation; or, with electrons = Σ Z − charge, multiplicity < 1, electrons < 0, odd (electrons + multiplicity − 1), or multiplicity − 1 > electrons. The arithmetic is checked: a charge or multiplicity that overflows the count is R5 (`ChargeMultOutOfRange`), never a wrapped number |
| R6 | `source_rows` + `allowlist::constraint_entries` + `allowlist::docker_list_entries` | an **atom index list** that does not hold. `RefusedReason::AtomIndex { list, entry, bad, atom_count }` names the list (`constraint`, `%docker GRIDCENTERATOMS list`, `%docker BIAS list`); `AtomListForm { list, entry, why }` is the same row for a form no run recorded. n is the source's atom count (the main `* xyz` is the host in plain DOCKER and the solute in SOLVATOR mode). **Constraints:** an index token of any entry (B/A/D/C) that `parse_index` cannot read as a `u32`, or that lies outside `[0, n)`; no index token is ever dropped (`{C 99999999999999999999 C}` is R6). **`GRIDCENTERATOMS`:** every token an index or a range `a:b` with `a < b`, each end a `parse_index` index written `0` or without a leading zero, all in `[0, n)` (an index equal to n segfaults ORCA), no index twice after the ranges are expanded; a comma, sign, letter or third `:` is R6. **`BIAS`:** exactly `{ B i j }` or `{ B i j Rmin E }` with an upper-case `B`, `i` and `j` in an index form, **`j` in `[0, n)`** (ORCA accepts a `j` in `[n, n + n_guest)`: plain DOCKER silently, SOLVATOR placing no solvent with exit 0), `Rmin` and `E` matching `\d+(\.\d+)?`; `i` is checked for form only (the guest's atom count is unknown before the run; an `i` past it is a clean ORCA error, exit 25); the manual's third value `alpha` was never run and is refused. Record: `orca/docker.md` |
| R7 | `has_scan` | a `%geom Scan` without an `OPT_FAMILY` token |
| R8 | `classify_mcp_job` | `open_proposals >= 50`; the count is `steps::open_proposals_conn` (`origin = 'mcp'`, `draft`, `grant_id IS NULL`), read inside step A's transaction |
| R9 | `header_rows` | a `!` token in `NEB_FAMILY` (`NEB`, `NEB-TS`, `NEB-CI`), any case |
| P1 | `classify_mcp_job` | a `Molecule` or `Smiles` source; the reason carries the charge, the multiplicity and where they came from (a SMILES always gives multiplicity 1) |
| P2 | `allowlist.rs` | see the allowlist below |
| P3 | `classify_mcp_job` | a `FREQ_TYPE` token with no `OPT_FAMILY` token, unless the source's kind `takes_job_verdict()` (`Job` or `IrcTs`: the job's own final geometry) with `converged == Some(true)` and `opt_signature` equal to this job's signature. An IRC end, a scan frame, a NEB image or a GOAT member never does |
| P4 | `classify_mcp_job` | `memory != Fits`. The `Unknown` message reads for either target: a server's facts come from its connection test, this machine's from `/proc/meminfo` and the data directory |
| P5 | `grant_rows` | an empty method signature ("no method level stated", e.g. `! Opt Freq`, whatever the grant holds); no grant; expired; revoked; target not granted; signature not a granted level; `charged_jobs >= max_jobs`; `in_flight >= max_in_flight` |

## The header grammar and the scanner

`parse_header` lexes each line on its own. A `#` starts a comment. A `"…"` string and a `{…}`
constraint entry are single tokens, so a quoted `"end"` and a `# end` comment never close a block.
Inside `%geom`, `Constraints` and `Scan` open a sub-block that its own `end` closes, the `%geom` set
of `src/scene/geomBlock.ts`. Inside `%docker`, `GRIDCENTERATOMS` and `BIAS` do the same (the two brace-list
keywords a run recorded, `orca/docker.md`; the `%docker` set is Rust-only, the editor does not parse
`%docker`). So `%geom … Constraints … end … end`, `%docker GRIDCENTERATOMS {26} END ALLOWMETALCOORD TRUE END`
and the one-line `%cpcm smd true SMDsolvent "methanol" end` all parse. Other blocks have no sub-blocks
here: a sub-block of an unknown block leaves a stray `end`, which is R1 (fail closed, never SUBMITTED).

**A `%docker` list sub-block is strict (R1).** Its body is exactly one non-empty `{…}` token with at
least one token inside the braces: an empty body, `{ }`, two brace tokens or a word inside it is "a
`%docker` list sub-block holds exactly one non-empty `{…}` list". That rule is the only guard for
`GRIDCENTERATOMS {26} ALLOWMETALCOORD TRUE END END`, where the forgotten inner `END` leaves the extra
`END` to close the block. A missing inner `END` leaves the block unclosed ("block never closes") and an
extra `END` leaves text after the block's `end`. **A repeated `GRIDCENTERATOMS` or `BIAS` in one `%docker` is R1**:
ORCA's reading of a repeat is unmeasured, and the allowlist's "appears twice" check does not run for a
non-allowlisted block. **A `{…}` at the top level of `%docker` is R1** ("a `{…}` list outside a `%docker`
list sub-block"): `GRIDCENTERATOMS= {99} END`, `GRIDCENTERATOMS[0] {99} END`, a bare `{99} END`,
`NREPEATGUEST {99} END` and `Constraints {C 0 C} end` each lex as a plain word then a `Braced` token, never a
sub-block, so R6 would not range-check them, and an out-of-range `GRIDCENTERATOMS` index segfaults ORCA. No run
used such a form; a list behind `=` or `[i]` would need its own record before it is admitted. `%geom` is
untouched. Spacing inside the braces (`{26}`, `{ B 4 17 }`) is read the same, as one `Braced`
token split on whitespace; that rests on our lexer, not on a run. A key, its list and its `END` on
separate lines are admitted (no run used that layout; ORCA hard-errors on malformed `%docker` input, so a
misreading fails loudly at Run, never silently). The job is PROPOSED in any case: `%docker` and `%solvator`
stay off the allowlist (P2), so the list sub-blocks are range-checked (R6) but never SUBMITTED.

The parser never fails. It returns what it recognised and every violation, so the classifier can list
all REFUSED reasons at once.

**Two `#` on one line are refused (R1), wherever the line is.** The ORCA manual says a comment "can
also be closed by a second `#`" (`resources/manual/6.1/contents/essentialelements/input.md.txt`, the
`TolE=1e-5; #Energy conv.# TolMaxP=1e-6;` example). That is a source, not a run, so how ORCA 6.1.1
reads such a line is unmeasured (rule #10). Reading only up to the first `#` would hide
`! … Opt Freq #x# PAL16` from R3. Every comment-stripping reader in the module refuses the line
instead of guessing (`header::has_unmeasured_comment`):

- the lexer (R1);
- the charge/multiplicity locator, for every line it reads up to and including the header (R4);
- the assembly post-condition.

**A `!` line must be ASCII (R1).** The signature folds ASCII case only, as `NON_METHOD` does, so a
Unicode fold (`ſp` → `SP`) cannot drop a token. ORCA's keyword is `wB97X-3c`; the spelling
`ωB97X-3c` is refused.

## The method signature

The signature is the ASCII case-folded (upper-cased), sorted, de-duplicated union of every `!` token,
minus `NON_METHOD` and minus `^PAL\d*$`. Each `%cpcm` block's normalised text is added: `%cpcm`, then
its tokens ASCII-lowercased and joined by one space (quotes kept), then `end`. So SMD(DMF) and SMD(THF)
differ. An inline `CPCM(DMF)` is a `!` token and is kept as written, case-folded.

**A grant level is read strictly.** `MethodSignature::of_level_text` refuses a level whose text has
any grammar violation (`LevelError::OutsideGrammar` or `Coordinates`, naming the first line), so a
refused line is never silently left out of the signature. It also refuses a level with no method token
(`NoMethodTokens`: `! Opt Freq`, a lone `%cpcm` block). The lenient `of_input` exists only in test
builds.

`NON_METHOD` is a copy of the set in `src/reactions/compare.ts`. `signature_tests::non_method_matches_compare_ts`
extracts the TS literal by regex and requires the two to be equal. This is **not** the ΔΔ table's
`methodSignature`, which adds only `SMD` for a `%cpcm` block. A divergence between the two can only
send a job to Anton.

## The allowlist (ADR-027 decision 6)

| block | admitted | record |
|---|---|---|
| `%geom` | `Calc_Hess true` | `orca/optts.md` |
| `%geom` | `MaxIter <positive integer>` (no upper cap) | `orca/gotchas.md` |
| `%geom` | `Constraints` holding only `{C n C}` entries (upper-case `C`; an index `parse_index` reads, ASCII digits within `u32`, written `0` or without a leading zero) | `orca/constraints.md` |
| `%cpcm` | `smd true`; `SMDsolvent "<name>"` (quoted; letters, digits, space, `-`, `,`, `(`, `)`, `'`) | `orca/solvation.md` (form 2) |

Everything else is a P2 finding that names the block and the key (`%docker` is one block-level finding
whatever it holds, `GUEST "file"` included: decision 6's file-path rule shows Anton the path): another block, key or sub-block
(any `Scan`), another value (`Calc_Hess false`, `MaxIter 0`, an unquoted or path-like solvent), a
constraint with a value, a B/A/D constraint, and a key or block given twice. Two layouts no run
recorded are P2 too:

- an index with a leading zero (`{C 007 C}`, `00`): "index form not recorded". R6 still checks its
  numeric value, so `{C 008 C}` on 8 atoms is REFUSED;
- a key whose value is not on the same line (`Calc_Hess` then `true` on the next line): "key and
  value on separate lines (not recorded)".

## Charge and multiplicity from a source job

`locate_charge_mult` is a **strict** port of the locator in `sceneFromOrcaInput`. `#` comments are
masked first. The first `*` line with a keyword must be exactly `* xyz <int> <int>` (`xyz` in any
case, an optional sign, digits only). `* xyzfile`, `* int`, `* gzmt`, no such line, a non-integer, a
third value, a value hidden by a comment, or a line with two or more `#` before the header are each an
error, and the classifier refuses (R4).

TypeScript falls back to (0, 1) or returns null on those inputs. That suits the human path, which
shows the values before a run. The divergence is deliberate. Both locators read the shared cases file
`src-tauri/tests/fixtures/mcp/charge_mult_cases.json`:

- `charge_mult_tests.rs` requires Rust to match on `wellFormed` and to refuse every `malformed` case;
- `src/scene/charge-mult-parity.test.ts` requires TS to match on `wellFormed` and pins what TS gives
  on `malformed`.

## Assembly and its post-condition

`assemble` writes, in order:

1. the header (CRLF normalised to LF);
2. `%maxcore <value>`, through `memory::apply_maxcore`, which inserts it after the first `!` line;
3. `# charge/mult from <source label>`. The label goes through `comment_safe_label` first: ASCII
   letters and digits, space and `:_-./()=[]@+` are kept, and anything else becomes `?`. So
   `smiles:C#N` is written `smiles:C?N`, and the line holds exactly one `#`. `AppSet` still names the
   source as given;
4. the coordinate block of `orcastudio_core::emit::emit_coordinate_block`.

The block is built from a one-fragment `Scene` with ids 0..n, the charge on the fragment and the
multiplicity on the scene. `assemble` refuses before emitting if:

- the header already sets `%maxcore`;
- there are no atoms;
- an element is unknown;
- a coordinate is not finite.

**The post-condition (rule #9)** re-parses the text with its own strict reader. No line may hold two
or more `#`, and there must be exactly two `*` lines. The header is read by the charge/multiplicity locator, and every row must be
an element and three finite numbers up to a closing `*`. The result must match the source's atom
count, element order, coordinates (within 1e-6 Å), charge and multiplicity, and `%maxcore` must
read back. The atom comparison is `check_same_atoms` (count, then per atom in order the element and every
component within `COORD_TOLERANCE_ANG`, returning the first `AtomsMismatch`; a NaN on either side is a
mismatch — the max propagates it and the test is `!(off <= tol)`); ADR-031's lineage check
(`lineage::stamp_for`) calls the same function, so the two cannot drift apart. Elements are compared as
given: the assembly compares the emitted element with the normalised source element, and lineage
normalises both sides first. The emitter's `parse_coordinate_rows` is not used, because it skips a row it cannot read.
A mismatch is `AssemblyError::PostCondition`, and every `AssemblyError` becomes
`RefusedReason::Internal` through `as_refusal`.

The emitter is a seam (`assemble_with`). The tests hand it faulty emitters: a reordered block, a
dropped row, a changed element, a NaN row, an extra column, Bohr-scaled coordinates, a changed
`* xyz` line, a doubled block and a line with two `#`. The post-condition refuses each one.

## Schema v24

`db.rs` migrates to v24 additively (full text in `modules/tauri-core.md`):

- `jobs.origin` (`'user'` or `'mcp'`, default `'user'`), `jobs.mcp_reasons` (a JSON array of
  `McpReason { row, message }`), `jobs.grant_id` (FK to `mcp_grants`, only on an MCP job) and
  `jobs.mcp_state` (only `'submitting'`, only on a charged job). `Job` carries all four;
  `JobOrigin` is `User` or `Mcp`.
- `mcp_grants`: `id`, `created_at`, `expires_at`, `revoked_at`, `targets` (JSON strings: `"local"` or a
  profile id), `levels` (JSON `MethodSignature`s), `max_jobs`, `max_in_flight` (both ≥ 1) and the
  stored `charged_jobs` (`0..=max_jobs`, a CHECK). The **expression** index
  `mcp_grants_one_unrevoked ON mcp_grants((revoked_at IS NULL)) WHERE revoked_at IS NULL` keeps at most
  one grant unrevoked.
- `mcp_audit`: `id`, `at`, `tool`, `args` (≤ 8192 characters, a CHECK), `disposition` (`refused`,
  `proposed`, `submitted` or NULL), `reasons`, `job_id`, `grant_id`. `audit.rs` writes it (below, "The
  audit log").

Times are `datetime('now')` text, UTC on the laptop's clock. `expires_at` is compared as text, so every
writer checks the exact `YYYY-MM-DD HH:MM:SS` form first (`check_utc_text`).

## The grant core (`grant.rs`)

Every write is a `BEGIN IMMEDIATE` transaction (`begin_immediate`), so two app instances on one file
are ordered by SQLite's write lock. A grant is created only by Anton, through the grant commands below;
no MCP tool can create one.

- **`create_grant_conn(conn, &NewGrant, now)`** checks everything before writing: each level through
  `of_level_text`, at least one level and one target, `max_jobs` and `max_in_flight` ≥ 1, `expires_at`
  in the exact form and after `now`, each server target an existing profile (and none spelled
  `local`). Then, in one transaction, it revokes whatever grant is unrevoked and inserts the new one.
  A refused create writes nothing, and the previous grant stays active.
- **`revoke_grant_conn(conn, id, now)`** is idempotent: the first `revoked_at` is kept.
- **`active_grant_conn(conn, now)`** is the unrevoked grant with `expires_at > now`.
- **`grant_snapshot_conn(conn, now)`** returns the newest grant (the unrevoked one, else the most recent
  revoked one) as `CurrentGrant { id, snapshot }`. The status is `Grant::status_at(now)`: `Revoked`,
  `Expired` (`expires_at <= now`) or `Active`. The Settings view reads the same function.
- **The counters.** `charged_jobs` is stored: step A increments it and only a refund decrements it, so
  deleting a job never re-opens the budget. `in_flight` (`in_flight_conn`) is derived: every job with a
  non-null `grant_id` whose status is not terminal, under **any** grant, a draft in step B included.
  The terminal list comes from `JobStatus::is_terminal` (completed, parsed, failed, cancelled, lost).

## Steps A and C (`steps.rs`)

Only `decide_conn` and the test-only `charge_and_insert_conn` write `origin = 'mcp'`. Each inserts
through the app's own job insert (`decide_conn` through `commands::jobs::create_job_with_source_conn`,
the test-only one through `create_job_conn`), so an MCP job mints its index map like any job, and stamps
the MCP columns in the same transaction.

**The geometry source** (ADR-031 §5, §9). `decide_conn`'s insert writes the job's source stamp **in the
INSERT itself** (schema v27; no later UPDATE): `lineage::mcp_source_stamp(&source.label)` — **Recorded**
with the canonical form of the `source` the model wrote (`job:x/scan:007` is stored `job:x/scan:7`), and
`source_job_id` the ref's job id (NULL for `molecule:` and `smiles:`). There is no second resolve: the
check is the assembly's re-parse against the resolved atoms (count, elements, coordinates within 1e-6 Å,
charge and multiplicity), and a source that does not resolve is refused (R4) before any job exists. The
stamp is decided inside step A's transaction, before the charge, and **cannot fail**: a text the parser
refuses or a ref whose canonical round-trip fails — both unreachable for a source `resolve_source`
parsed, pinned by `the_mcp_stamp_is_the_canonical_form_of_the_parsed_source` — becomes Unrecorded with the
reason rather than an error. **The deleted-source race:** the source is resolved before step A, outside the
lock, so its job can be deleted in between; the insert writes `source_job_id` through `(SELECT id FROM
jobs WHERE id = ?)` inside step A's transaction, so such a job is created and charged with the ref kept and
a NULL id (the deleted-source state of ADR-031 §6), never a 787 that would refuse the create
(`a_source_deleted_between_the_resolve_and_step_a_keeps_its_ref`, a real resolve and `delete_job_conn` in
the `before_begin` seam). `get_job` / `list_jobs` return the stamp as `source_ref` and `source_note` (ADR-031 L5; "The read tools").

**The stored target** (schema v25; ADR-027 M4c amendment, item 2; M4d amendment). A Claude job keeps
the target its `%maxcore` was fitted for in `jobs.mcp_target`: `local` or a server profile id. Three
writers store it, and each keeps that pairing:
- **Step A** writes the `target_text` of the `Target` that `create_job` handed to `assemble_for`
  (`%maxcore`) and `memory_verdict_for`, and that the classifier judged: `stamp_mcp_target` writes
  `origin = 'mcp'` and `mcp_target` in one statement (the v25 CHECK admits a target only on an MCP
  row), right after the insert, inside step A's `BEGIN IMMEDIATE` — so before the audit row, and for a
  PROPOSED and a SUBMITTED job alike. A REFUSED call inserts no job and stores nothing.
- **An automatic retry** copies its original's value (ADR-024 o29), so it runs where the original ran.
- **Anton's retarget** (`mcp/retarget.rs`, "Anton's retarget" below) is the one writer that changes a
  stored value: it re-fits `%maxcore` for the new target in the transaction that stores it.

Step C's refund and keep and the reconciliation never touch the column, so a refunded draft still runs
on its stored target. Until Anton changes it, the stored target is Claude's request byte for byte;
nothing automatic retargets a draft. An MCP draft from before v25 has it NULL (no backfill), is not
runnable and cannot be retargeted. The rule this serves: a proposal runs where its `%maxcore` was
fitted, or not at all — `%maxcore` is a per-rank budget fitted for that target's rank count and
memory, so a uni-fitted 2300 MiB on the laptop's 8–12 ranks would ask for 18–27 GiB of a 15 GB machine.
`submit_job` enforces it (`refuse_off_target_conn`, "The `submit_job` guard" below), and each
draft→queued transition re-checks a mismatch (`refuse_target_mismatch_conn`, "The transitions' target
check" below). The stored input's only target-dependent bytes are its one `%maxcore` line (`%pal` is
refused in Claude's header and aligned by each backend at run time), pinned end to end by
`two_targets_store_inputs_that_differ_only_in_maxcore` (`create_job_tests.rs`: one call for uni and for
this machine, the two inputs pass the retarget's own `check_maxcore_edit`).

**Anton's retarget** (ADR-027 M4d amendment; `mcp/retarget.rs`, the command
`commands::mcp::retarget_mcp_draft(id, target)` — `target` null is this machine, a string a profile id,
as in `submit_job`). It answers the updated `Job`, `from`/`to` (target texts), `maxcore_before` /
`maxcore_after` and the new memory verdict.
- **Who may be retargeted** (`retargetable`): a `draft` with `origin = 'mcp'`, `mcp_state` NULL, a
  non-NULL `mcp_target`, and `auto_retry = 0`. A user draft, a draft in step B, a non-draft, a legacy
  draft and an automatic-retry draft are refused (`Conflict`). A draft whose stored profile was deleted
  is allowed — that is a case the retarget fixes.
- **Where it may go** (`check_run_target_conn`): this machine, or a profile that exists (`NotFound`
  otherwise) and passes `ssh_backend::run_target`, the check `persist_submit` makes. The stored target
  itself is refused as a no-op (`Invalid`); refreshing a stale `%maxcore` on the same target is not
  offered.
- **Phase 1** (`plan_retarget_with`) computes holding **no** `DbState` lock after one short read: the
  preflight cores lock it themselves and the mutex is not reentrant. They are reached through the
  `RetargetWorld` seam (`maxcore(target)`, `verdict(input, target)`; the app's `AppRetargetWorld` calls
  `mcp_maxcore` and `memory_verdict_for`). An input that does not read exactly one `%maxcore` is refused
  (`Conflict`). The edit (`apply_maxcore` in the app, injected) must pass the pure post-condition
  `check_maxcore_edit(before, after, maxcore)` — `after` reads exactly that `%maxcore`, and with its one
  `%maxcore` line removed is byte-equal to `before` with its own removed, at the same line index, the
  line's ending included — else `Internal` and nothing is written.
- **Phase 2** (`commit_retarget_conn`) is one `BEGIN IMMEDIATE` transaction under the lock: the row is
  re-read and must still be retargetable with the `mcp_target` and `input_content` phase 1 read (else
  "the draft changed while it was being retargeted; try again"); the new profile is re-read and
  `run_target` re-run; then the input, the target and the reasons are written (a compare-and-swap on
  both read columns), the `app:retarget` audit row is appended, the row is re-read as the post-condition,
  and the transaction commits. A profile whose facts change between the phases but stays a run target
  leaves `%maxcore` fitted to the facts phase 1 read (the M4c staleness).
- **The reasons** (`retarget_reasons`): every `P4` row is removed; one `retarget` row is appended,
  `%maxcore <a> → <b>: Anton moved it from <from> to <to>[; was P4: <removed P4 messages joined by "; ">]`
  — `<from>`/`<to>` are "this machine", a profile's name (clipped to 60 bytes) with its id in
  parentheses, or a deleted profile's id alone; the `%maxcore` values come first and only the `; was
  P4` suffix is clipped, so the message fits `REASON_MESSAGE_MAX_BYTES` (400) and the audit row and
  `get_job` show it uncut; a new `P4` row follows when the new verdict is `Warns` or `Unknown`. Every
  other row keeps its place (P1–P3, P5, a step-C `submit`, a reconciliation `interrupted`); P5 keeps
  naming Claude's request, since Anton's Run is never charged. A stored value that is not a reasons array
  is an error, never overwritten (`steps::stored_reasons`, shared with `reasons_with`). The draft stays
  PROPOSED; no grant is touched. A second retarget appends a second `retarget` row.
- **The announcement** (`retarget_and_announce`, the command's body): once the core has returned — the
  commit is done and phase 2's guard dropped — it emits `job:status` for the job with its unchanged status.
  A retarget changes none of `status`, so nothing else would tell an open Jobs list or job detail to
  re-read the row. A refused retarget emits nothing. The command runs all of it on the blocking pool
  (`modules/tauri-core.md`).

Tests (`mcp/retarget_tests.rs`, 19): the re-fit and the stored target over a fixture whose three
fitted values differ (`ctl:rt_refit`, `ctl:rt_target`), P4 in both directions (`ctl:rt_p4_kept`,
`ctl:rt_p4_missing`, `ctl:rt_p4_text`), the kept order (`ctl:rt_order`), the row's words
(`ctl:rt_row`), two 200-byte names and a long P4 (`ctl:rt_clip`), every refusal with nothing written and its own words
(`ctl:rt_refusals`; the `origin` test pure on an in-memory row, `ctl:rt_origin`, since the v25 CHECK keeps a
targeted user row out of the database), the deleted-profile draft allowed (`ctl:rt_deleted`), the edit post-condition pure
and through the seam (`ctl:rt_postcondition`), phase 2's compare-and-swap with a mutation between the
split cores (`ctl:rt_cas`) and its run-target re-check (`ctl:rt_runtarget2`), the audit row
(`ctl:rt_audit`), a failing `mcp_audit` insert rolling the job back (`ctl:rt_audit_tx`) and its mirror, a
failing `jobs` update leaving no audit row (`ctl:rt_audit_mirror`), phase 1's callbacks seeing the
lock free (`ctl:rt_lock`), and the announcement — a sink that looks at the database when the event arrives
sees the lock free and the new target already stored, once (`ctl:rt_emit_missing`, `ctl:rt_emit_early`,
`ctl:rt_emit_locked`), and nothing after a refusal (`ctl:rt_emit_refused`). The command's own shape (`async`,
off the caller's thread, through `retarget_and_announce`) is a source pin in `commands/mcp_tests.rs`.

- **`create_job`'s step A, `decide_conn(conn, StepAInput)`.** One `BEGIN IMMEDIATE` transaction. After
  the write lock is granted it reads the time (`datetime('now')`), the grant snapshot with its counters
  (`grant_snapshot_conn`) and R8's open-proposal count (`open_proposals_conn`), runs the whole
  classifier (`classify_mcp_job`) on them and on the inputs computed before it (the parsed header, the
  resolved source, the target, the memory verdict), and folds in the assembly: a classifier REFUSED
  stands; otherwise an input that failed its post-condition, or was never assembled, is REFUSED
  internal (decision 4). Then it writes the disposition **and its audit row** in the same transaction:
  REFUSED → the row only; PROPOSED → an uncharged MCP `draft` with its reasons, and the row; SUBMITTED
  → a `draft` charged to the grant through `charge_in_tx` (below), and the row with the job and the
  grant. An unknown `group_id` is an error before any write (an argument error: no row). **The group
  post-condition** (rule #9; B7 amendment, item 10): the insert files the job (`UPDATE jobs SET
  group_id`) and at once re-reads the stored `group_id` (`check_stored_group`); one that is not the
  argument (`None` ↔ NULL) is an internal error and step A rolls back — no job, no charge, no row —
  so nothing has to stop a charged job between steps B and C. So two step
  As are ordered by the write lock in one process and across instances: with `max_in_flight = 1` the
  second is PROPOSED; at 49 proposals the second PROPOSED call reads 50 and is REFUSED (R8); a revoke
  that commits first is seen. A step-C refund may take the count above 50; that only makes the next
  call R8.
- **M1b's P5-only step A, `charge_and_insert_conn(conn, McpJobDraft { title, input_content, target, signature })`.**
  In one `BEGIN IMMEDIATE` transaction it reads the time (`datetime('now')`, after the write lock is
  granted, never from the caller, so a grant that expired while step A waited on the lock is
  PROPOSED), re-reads the grant snapshot and re-runs the P5 rows
  (`classify::grant_problems`, the classifier's own code). If the grant still covers the job, it is
  charged (`StepA::Charged`); otherwise it is inserted as PROPOSED with the reasons and no grant
  (`StepA::Proposed`). It writes no audit row; `create_job` uses `decide_conn`.
- **The charge, `charge_in_tx`**, shared by both step As: the job becomes a `draft` with
  `origin = 'mcp'`, `grant_id` and `mcp_state = 'submitting'`, and `charged_jobs` is incremented. Its
  post-condition: exactly one grant row was charged and `in_flight` is still within `max_in_flight`; a
  breach rolls the whole step back.
- **Step C, `finish_submit_conn(conn, job_id, grant_id, outcome_message)`.** In one transaction it
  re-reads the row and always clears `mcp_state`. A row still in `draft` and charged to `grant_id` is
  refunded: `grant_id` set to NULL, `charged_jobs` decremented, and the reason `submit refused: …`
  appended (`StepC::Refunded`). Any other row keeps its charge (`StepC::Kept { status }`); a missing row
  is `StepC::Gone`. Step C is idempotent: a refund clears the row's `grant_id`, so a second call on the
  same job finds it no longer charged to the grant and refunds nothing.
- **`create_job`'s step C, `finish_submit_audited_conn(conn, job_id, grant_id, step_b_message, audit_args)`**,
  is the same body (`finish_in_tx`) and step C's outcome row (`step_c_audit`) in **one** transaction,
  so a refund never commits without its row.

## The reconciliation

`reconcile_submitting_conn(conn)` turns every `draft` with `mcp_state` set into PROPOSED: refunded,
with the reason `interrupted before submit`. Every other row with the flag only has it cleared. Each
row it touches gets the outcome row step C would have written, in the same transaction (`args`
`RECONCILIATION_ARGS`; the encoding below). It returns the counts (`Reconciled { refunded, cleared }`). Its one caller is the transport's lifecycle
(`server/lifecycle.rs`, injected as `LifecycleEnv::reconcile`): only the instance holding the
`mcp.lock` `flock` runs it, once per acquisition, before the first bind (below).

## `create_job` (`create_job.rs`, `server/create_job_task.rs`; M3a)

The whole call is **one task** (ADR-027 M0 amendment, item 6; M3 amendment, item 1), with every seam
injected (`CreateJobEnv`), registered in the `rmcp` service as the `create_job` tool.

**The handler** (`create_job_call(conn, gate, env, args)`) does three things and nothing else:
1. takes one of the connection's request permits (`try_permit`; none free → `BUSY` at once);
2. spawns the task through the gate (`AdmissionGate::spawn`: the check and the spawn under one mutex;
   a closed gate → "MCP is shutting down", nothing read or written, the permit back at once);
3. awaits the task's result.

The task runs the pipeline on Tauri's blocking pool, and the **permit lives inside that blocking
closure**, so it returns when step C has ended — not when the handler returns. Dropping the handler
(a service cancel on switch-off or exit) detaches the task, it does not abort it; the pipeline never
reads `closed`. So a hang-up, a service cancel, a switch-off and exit each leave the task running to
step C, and switch-off and exit wait for it (the gate's `wait_all`) before the unlink and the lock
release. A crash between step A's and step C's commits leaves `mcp_state = 'submitting'`; the next lock
holder's reconciliation finishes it. `call_tool` takes no permit for `create_job`
(`OWN_PERMIT_TOOLS`): the handler takes its own, to move it into the task, so each call holds exactly
one.

**The pipeline** (`run_create_job`, in two halves so the order is visible):
1. **`decide`**:
   - the argument bounds (below) — over a bound is a tool error, before anything is read;
   - the source, through `resolve_source` (the database locked only for a DB-backed reference; a
     SMILES through `env.smiles`, the `SidecarSmiles` seam, with no lock); a reference that does not
     resolve goes on as R4;
   - for a source that resolved with atoms, charge and multiplicity: the app's `%maxcore`
     (`mcp_maxcore`) and the assembly (`assemble`, with its post-condition);
   - the **memory verdict** (`memory_verdict_for`) on the assembled input (`Unknown` when nothing was
     assembled; the classifier refuses that source anyway);
   - **step A** (`decide_conn`, above) under one `DbState` lock;
   - the `job:status` emit (`env.emit`) for a job step A created (`draft`).
2. **`submit_charged`**, for a SUBMITTED job only:
   - **step B** (`env.step_b.submit(job_id, target)`) with **no lock held**; a panic in it is caught and
     is a refusal (`"step B panicked"`), so step C always runs;
   - **step C** (`finish_submit_audited_conn`) under one `DbState` lock per attempt, **retried** (below);
   - the `job:status` emit with the status step C read (`draft` after a refund).

Nothing in the pipeline locks `DbState` across a step: `mcp_maxcore` and `memory_verdict_for` lock it
themselves, and steps A and C each hold it for their one transaction.

**Nothing after step A's commit can stop steps B and C.** Besides the task (above), every call into
foreign code after `decide_conn` is isolated from a panic: each `job:status` emit runs under
`catch_unwind` (`emit`: one stderr line, and the call goes on), a panicking step B is a refusal, and a
panicking step C attempt is a failed attempt. Without it, a panic in step A's emit would skip steps B
and C and leave a charged job `submitting` until the next reconciliation.

**Step C's retry** (decided by Anton, M3a; `STEP_C_RETRY_WAITS`). A failed attempt — an error such as
`SQLITE_BUSY` from another instance, or a panic — rolled its own transaction back, so step C runs
again on the same row: at most **three attempts**, the second after 250 ms and the third after 1 s
more. Only the first success writes, so a refund or a kept charge happens once, with one outcome row
and one final emit (safe because a failed COMMIT rolls back and the commit is the last fallible
operation in `finish_submit_audited_conn`). Each attempt waits at most one busy timeout (the app connection's 5 s, `init_db`'s) at
`BEGIN IMMEDIATE` and one more at `COMMIT`: under the rollback journal (no `journal_mode` pragma is set
anywhere) a `COMMIT` waits its own full busy timeout while another connection holds a read transaction,
then fails `SQLITE_BUSY` and rolls back. So step C's **SQLite lock waits** total ≈ **31.25 s**
(nominal 3 × (5 s + 5 s) + 0.25 s + 1 s), derived from per-statement waits measured under rule #10
(each ≈ the busy timeout + ~10–15 ms, so ≈ 31.3 s strictly): [sqlite-commit-wait.md](../architecture/sqlite-commit-wait.md).
- **Two waits per attempt assumes no wait inside the transaction.** A mid-transaction cache spill would
  need EXCLUSIVE and could wait on a reader. Step C's transaction is a few rows (`finish_in_tx` plus one
  audit row), far below the cache, and the probe's INSERT took ≤ 0.3 ms.
- **Lock waits, not wall time.** fsync and journal I/O on a loaded disk come on top.
- **SQLite only, not the `DbState` mutex.** The figure does not cover the wait for the in-process
  mutex before each attempt. No timeout bounds that wait (it is another holder's one transaction or
  read, normally milliseconds).
- **The exit budget.** The exit flow waits for step C inside the backstop's 60 s, which also holds
  `terminate_on_exit` (≈ 14.5 s worst) and the sidecar stop (≈ 0.3 s): 31.25 + 14.5 + 0.3 ≈ 46 s,
  leaving ≈ 14 s for step B and the mutex waits.
- **Pins.** `create_job_tests::step_c_retry_fits_inside_the_exit_wait` reads `busy_timeout` (5000) and
  `journal_mode` (`delete`) off the app's connection and pins the nominal `31_250` ms (a switch to WAL turns it red:
  the bound must then be re-measured). `a_commit_waits_its_own_busy_timeout_under_the_rollback_journal`
  reproduces the COMMIT wait on the bundled SQLite (300 ms timeout, a reader holding SHARED, COMMIT busy,
  the row absent).

Every attempt failing is the crash case:
`submit.step_c_error` says why, the job keeps `mcp_state = 'submitting'` and its charge, and the lock
holder's reconciliation recovers it (a `draft` refunded, any other row only its flag cleared).

**The seams** (`CreateJobEnv`): `db` (`DbSource`), `smiles` (`SmilesTo3d`), `host` (`HostPaths`:
`/proc/meminfo` and the data dir), `step_b` (`StepB`: submit a charged draft through the app's existing
path and answer `StepBOutcome::Handed(msg)` or `Refused(msg)`; step C reads the row, not this), and
`emit` (`StatusEmit`: `job_status` for `create_job`, `groups_changed` for `create_group`). The lifecycle builds the one `CreateJobEnv` from its own `db` and `host` and the
environment's `WriteSeams`, and hands it, with its gate, to every connection's service
(`WriteWiring`). The app's seams (`wiring::app_write_seams`) are `RealStepB` over `AppSubmitWorld`
(below, "Step B"), `AppEmit` (`local_backend::emit_status`, the app's one `job:status` emitter) and
`AppSmiles` (`SidecarSmiles::from_status` over `SidecarManager::get_status()` read **at the moment of
the call**, so a sidecar that started, restarted or went down since setup is seen as it is now). Each
looks up the app's managed state with `try_state` when it runs: the tick thread can serve before setup
has managed everything, and a state not managed yet is a refusal (`APP_NOT_READY`, "the app is still
starting; not submitted"), never a panic. `host` is `HostPaths::production(data_dir)`, the same one
`memory_estimate` reads.

### Step B (`step_b.rs`)

`RealStepB<W: SubmitWorld>` picks the path by the target and runs the app's **existing** submit steps
with no database lock held. Neither path checks `mcp_state`: the guard is in the commands, and step B
submits this very job (decision 5, "the window").

- **This machine** (`local_step_b`): `local_backend::submit`'s steps — `queue_draft_conn` (the draft
  becomes `queued`, the database step `submit` itself now runs through), then the world's
  `after_local_queue`, which in the app is `submit`'s tail: the `job:status` emit and
  `try_start_next`. The message is "queued on this machine".
- **A server profile** (`remote_step_b`): `submit_to_server`'s guarded path — the job's in-flight
  guard (`InFlight::acquire`: a job with another remote operation in flight is refused), then
  `announcing_change` (the body `run_guarded` runs: read the job, act, emit `job:status` if the row
  changed) around `attempt_with_contact` (the last contact written to the job's remote record) around
  `submit_remote` (`persist_submit`, prepare, upload, submit, record). `submit_to_server` is async and
  spawns its own blocking task; step B already runs on the blocking pool inside the tracked task, so it
  runs the same pieces in the same order on its own thread. `AppSubmitWorld::with_remote` gives it what
  `attempt_in_app` and `SshBackend::submit_attempt` give that path: the managed `DbState`, `InFlight`,
  `RemoteStates` and `PollerMemory`, `AppSink`, `JobRunner::data_dir()` and the real `SystemRunner`.
  The message is the attempt's outcome in words ("enqueued on server profile <id>", or
  `SubmitOutcome::failure()`), then its memory notice and its `%pal` notice.
- **What step B reports.** `Handed` once the path took the job (local `queued`; on a server every
  outcome after the persist step: enqueued, pending, "not on the server", unknown), `Refused` for an
  error. Step C does not read the type: an error after `persist_submit` leaves a `queued` row, which
  keeps its charge.

**Exit and switch-off (decided by Anton, M3a).** Once the exit flow has begun **or** the admission gate
has closed, step B refuses — "the app is closing; not submitted" (`APP_CLOSING`) or "MCP is switching
off; not submitted" (`MCP_SWITCHING_OFF`) — **before** the draft is queued, and on the remote path
before `persist_submit`. The job stays a charged `draft`, step C refunds it to PROPOSED with the
reason, and no ssh starts for it (but see the residual window below). The app's check (`AppSubmitWorld::closing`) is the pure
`closing_reason(lifecycle.is_exiting(), lifecycle.gate().is_open())`; `is_exiting` is set by the first
`ExitRequested`, before the flow's first step. After `persist_submit` has committed `queued` (before
any ssh) the job is never refunded: a forced end mid-ssh is the crash case, and the reconciliation only
clears the flag of a row that left `draft`. **The residual window:** the check is a read, not a lock
shared with the exit flow, so an exit (or switch-off) that begins after it is not seen. On the remote
path the window is the wait for the `DbState` mutex plus `persist_submit`'s own work (its transaction,
the local job dir's file writes and the upload listing, `ssh_backend.rs` `persist_submit`); an exit
that begins inside it **does** get its ssh calls started during the exit, and its job is `queued` and
kept, as for an exit that begins during the ssh calls. On the local path the window is the lock wait
plus the queueing transaction.

**The result** (`CreateJobResult`): `disposition` (`refused`, `proposed` or `submitted`: the **final**
one, so a SUBMITTED call step C refunded is `proposed`), `job_id`, `reasons` (at most 20, each cut to
400 bytes, a last `"more"` reason counting the rest) and `reasons_count`, `set_by_app` (`maxcore_mib`,
`maxcore_source`, `charge`, `multiplicity`, `charge_mult_from`, `atom_count`: decision 4's "set by the
app"; absent on a REFUSED call), and `submit` (`step_b`'s message cut to 600 bytes, `refunded`,
`job_status`, `step_c_error`), and the job's group as stored (`JobGroupReport`, flattened into the
result; B7 amendment, item 10): `group_id` (the **stored** `jobs.group_id`, not the argument),
`group_path` (root → group joined by `" › "`, cut to 360 bytes), `group_path_truncated`,
`group_subgroup_count` (the group's direct sub-groups: the job sits beside them, not in them) and
`group_path_error`. The fields are absent on a REFUSED call (no job) and null for an ungrouped job.
`stored_group_report` reads them under step A's lock right after its commit, over `group_place_conn`;
it cannot fail and cannot panic out (a caught panic re-reads the stored `group_id` on its own,
`report_after_panic`, so the id is still named): a failing read (a DB error, a corrupt hierarchy) is a null
`group_path` with `group_path_error` (cut to 600 bytes), never a tool error, because nothing may stop a
charged job from reaching steps B and C. The check is step A's; this read is a report. A step C that fails (for example `SQLITE_BUSY` from another instance
after the 5 s busy timeout) is reported in `step_c_error`, and the job stays `submitting` until the
next lock holder's reconciliation. The result is bounded by construction and checked against the
40,000-byte cap as its post-condition; a breach is refused with the disposition and the job id.

**Argument bounds** (M3 amendment, item 1; refused before anything is read or written, with no audit
row; sizes only, never the text):

| argument | bound |
|---|---|
| `header` | 1–20,000 bytes |
| `source` | 1–1,024 bytes (`smiles:` plus the resolver's 1000-character ASCII SMILES) |
| `target` | 1–64 bytes (`local`, a profile id — ids are 36-byte UUIDs — or a profile name matching exactly one profile; resolved once, below) |
| `group_id` | optional, 1–64 bytes; it must exist (checked in step A, an error with no row) |
| `title` | optional, 1–200 bytes; absent → `Claude: <the source, cut to 100 bytes>` |

**The target is resolved once, at argument parsing** (W1-M amendment, item 7; `resolve_target_conn`
under a brief lock): `local`, then an exact profile id, then a byte-exact name matching exactly one
profile. A text that is `local` or an id and also another profile's name, a name matching no profile
or several, is a tool error naming the conflict (no audit row, nothing written). Nothing downstream
sees the name: `mcp_target` stores the resolved id, the result's `target` names it, and the audit row's
`args` keep the raw argument. Step A stores the target on the job (`jobs.mcp_target`, "The stored target"
above), PROPOSED or SUBMITTED: a proposed draft runs on that target or not at all, and the audit row's
`args` records what was asked as well.

## The audit log (`audit.rs`)

`mcp_audit` records **dispositions, not tool errors** (M3 amendment, item 3):
- each classifier disposition, a REFUSED internal error included — written **inside step A's
  transaction**, so a charge without its row cannot commit;
- step C's outcome — inside step C's transaction;
- the reconciliation's outcome for each row it touches — inside its transaction;
- `cancel_job`'s pre-check row (a refusal or the pre-row) — inside the pre-check's transaction — and
  its outcome row, in its own transaction after the cancel core;
- `create_group`'s row — inside the transaction that inserts the group;
- the organization writes' rows (B7 amendment, items 7 and 8) — inside the change's transaction: one
  row per moved job (`move_jobs`, F4), one per rename or re-parent, and one `refused` row for a policy
  refusal (a project renamed or moved, a move across projects);
- **the app's own rows** (`tool` starting `app:`, never an MCP call): an automatic retry of a job lost
  to a server restart (ADR-024 o29 item 6; `poller::retry`, `tool = 'app:auto_retry'`, no grant,
  `disposition` NULL, `job_id` = the retry) writes a pre-row in the Lost transaction that creates it —
  `[{"row":"auto_retry","message":"retry of <id>: the server restarted since the job started"}]`, `args`
  `{"retry_of","profile_id"}` — and an outcome row after its submit in step C's encoding (`state`, then
  `step_b`: the attempt's outcome with its memory and `%pal` notices). No MCP tool reads `mcp_audit`;
  Settings → MCP lists these rows like any other; experiment metrics filter `tool NOT LIKE 'app:%'`
  (`architecture/m5-metrics-journal.md`). Anton's retarget of a Claude draft (ADR-027 M4d amendment;
  `mcp::retarget`, `tool = 'app:retarget'`) writes one row in the transaction that rewrites the draft:
  `args` `{"job_id","from","to"}` (target texts), `disposition` NULL, `reasons` the appended `retarget`
  row and then the new `P4` if any, `job_id` the draft, `grant_id` the job's own (NULL for an uncharged
  proposal).

A call that ends before classification (or, for the M3b tools, before the pre-check or the insert) has
no row: a busy refusal, "MCP is shutting down", an argument error, an unknown group, job or parent,
`SQLITE_BUSY` at step A, a failure of the memory preflight. `wait_for_jobs` is a read and has no row. An
organization write's argument error, internal error or `unchanged` outcome has no row either.

Every row has `tool` (`create_job`, `cancel_job`, `create_group`, `move_jobs`, `rename_group` or
`move_group`), `args` (the call's argument text,
a JSON object, so it stays below the 8192-character CHECK; a text over the CHECK is cut and marked,
never refused): for `create_job` the five arguments, each cut to its bound in serialised bytes and the
header to 6,000 with `header_bytes` and `header_cut`; for `cancel_job` `{"job_id"}`; for
`create_group` `{"name","parent_id"}` as given. Then `reasons` (a JSON array of `McpReason`, bounded
like the result's), `job_id` and `grant_id`. **How each row is encoded:**

| row | `disposition` | `reasons` | `job_id` / `grant_id` |
|---|---|---|---|
| REFUSED | `refused` | the R rows (`"R1"` … `"R9"`, `"internal"`) | — / — |
| PROPOSED | `proposed` | the P rows (`"P1"` … `"P5"`) | the draft / — |
| SUBMITTED | `submitted` | `[]` | the job / the grant |
| step C refunded | `proposed` | `[{"row":"submit","message":"submit refused: <step B's message>"}]`, the reason appended to the job | the job / the grant |
| step C kept the charge | NULL | `[{"row":"state","message":"<status>"},{"row":"step_b","message":"<step B's message>"}]` | the job / the grant |
| step C found the row gone | NULL | `[{"row":"state","message":"gone"},{"row":"step_b",…}]` | the job / the grant |
| reconciliation refund | `proposed` | `[{"row":"interrupted","message":"interrupted before submit"}]` | the job / the grant |
| reconciliation clear | NULL | `[{"row":"state","message":"<status>"},{"row":"interrupted","message":"…the charge is kept"}]` | the job / its grant |
| `cancel_job` refused: not Claude's | `refused` | `[{"row":"origin","message":"not Claude's job (origin = user)"}]` | the job / its grant (NULL here) |
| `cancel_job` refused: a PROPOSED `Draft` | `refused` | `[{"row":"draft","message":"a PROPOSED draft cannot be cancelled; Anton deletes it"}]` | the job / — |
| `cancel_job` refused: a `Draft` in step B | `refused` | `[{"row":"submitting","message":"being submitted (step B); retry once it is queued"}]` | the job / its grant |
| `cancel_job` pre-row | NULL | `[{"row":"cancel","message":"requested (job was <status>)"}]` | the job / its grant, if any |
| `cancel_job` outcome | NULL | `[{"row":"cancel","message":"<CancelResult tag>"},{"row":"detail","message":"<the CancelResult as compact JSON>"}]` | the job / its grant, if any |
| `cancel_job` core error | NULL | `[{"row":"cancel_error","message":"<the error>"}]` | the job / its grant, if any |
| `create_group` | NULL | `[{"row":"group","message":"created <group id>"}]` | — / — |
| `move_jobs`, one per moved job | NULL | `[{"row":"moved","message":"from <old group id \| none> to <new group id \| none>"}]`; `args` `{"job_id","group_id","call_job_count"}` | the job / — |
| `rename_group` | NULL | `[{"row":"group","message":"renamed <id>"}]`; `args` `{"group_id","name","previous_name"}`, each name cut to 1,200 bytes | — / — |
| `move_group` | NULL | `[{"row":"group","message":"moved <id> from <old parent> to <new parent>"}]`; `args` `{"group_id","new_parent_id","previous_parent_id"}` | — / — |
| an organization write's policy refusal | `refused` | `[{"row":"project","message":"<id> is in project <root>; the destination is in <root>"}]` or `"<id> is a project; projects are Anton's"`, at most 20 and a counted `"more"`; `args` the whole call | — / — |

`<status>` is `JobStatus::as_str` (`queued`, `running`, …). The finer state of a remote submit — waiting
for the server's slot ("pending"), "not on the server", `Unknown`, `FailedAfterClaim`, the
`KillUserProcesses` refusal — is in step B's message, the backend's own outcome text. The
reconciliation's rows carry `args` `{"outcome_of":"reconciliation"}`. The `CancelResult` tag is
`dispatched`, `delivered`, `pending`, `already_on_server` or `moved_on`; each message is cut to 400
bytes. A `cancel_job` grant id is informational: no M3b tool needs or spends a grant. `audit_rows_conn`
reads the log back (the tests; M4's view).

## The M3b tools (`cancel.rs`, `create_group.rs`, `tools/wait.rs`; registered by `server/m3b_tools.rs`)

ADR-027 decisions 5, 7 and 8; M3 amendment, items 1 and 3; the details decided by Anton on 2026-11-21.
None of them needs a grant. How each is registered is at the end of this section.

**`cancel_job`** (`run_cancel_job(&Poller, &CancelJobArgs, dispatch)`, blocking: the cancel core may
make ssh calls). It cancels only Claude's jobs, never a `Draft`, and never without an audit row:
1. **The bound.** `job_id` must be non-empty and at most 64 bytes. Otherwise it is refused with no row.
2. **The pre-check** (`precheck_conn`). One `BEGIN IMMEDIATE` transaction, under the `DbState` lock for
   that transaction only, reads `origin`, `status`, `grant_id` and `mcp_state`, and writes exactly
   one row:
   - if `origin` is not `mcp`, a `refused` row, and the call returns `{"outcome":"refused"}`;
   - if the job is a charged `Draft` still in step B (`mcp_state = 'submitting'`), a `refused` row of
     its own kind, `submitting`: "being submitted (step B); retry once it is queued" (it is about to
     leave `Draft` and become cancellable);
   - if the job is any other `Draft` (PROPOSED), a `refused` row, `draft`: "a PROPOSED draft cannot be
     cancelled; Anton deletes it";
   - otherwise the NULL pre-row "requested (job was <status>)".

   An unknown job id rolls the transaction back and is an argument error ("does not exist"), with
   no row. Checking `origin` before the core is race-free because `origin` is immutable once the
   job's creating transaction has committed: `'mcp'` is written only inside the transaction that
   inserts the row (`steps::stamp_proposed`, `steps::charge_in_tx`). An unknown stored origin or status
   is an error (rule #9).
3. **The cancel.** `commands::jobs::cancel_job_core`, the same core as Anton's Cancel, runs with **no
   lock held** and with the backend's cancel injected as `dispatch`: in the app,
   `commands::jobs::dispatch_cancel` (`Backend::for_job(..).cancel`), the function Anton's Cancel
   command uses too. A remote job is recorded, then delivered or left pending; a local one is
   dispatched.
4. **The outcome row**, in its own transaction: the `CancelResult` tag and its compact JSON, or the
   core's error as `cancel_error`. A crash between 3 and 4 leaves only the pre-row, which still records
   that a cancel was asked for (accepted by Anton). A failed outcome-row write is returned as
   `audit_error` and is not hidden.

The result is `{"outcome":"requested", job_id, status_before, result, detail, audit_error}`, or
`"failed"` with `error` instead of `result`/`detail`, or `"refused"` with `reasons`. Every text in it is
cut to 400 bytes, and it is checked against `RESULT_CAP_BYTES`. A PROPOSED job that Anton ran keeps
`origin = 'mcp'`, so Claude may cancel it (decision 5); its rows carry no grant.

**`create_group`** (`run_create_group(conn, &CreateGroupArgs)`, over a connection the caller has
locked):
- **Projects are Anton's** (ADR-030 §1, §7; B7 amendment, items 2 and 3). A project is a top-level
  group, and `create_group` never makes one: `parent_id` is **required**. Omitted, it is serde's
  "missing field `parent_id`" from the `Parameters` layer; an explicit `null` is serde's "invalid type:
  null, expected a string". Either is an argument error before anything is read, with no row and no
  emit; the tool description is where the client learns why.
- **The bounds.** `name` is at most **200 characters**, counted on the name as given. It must not be
  empty after trimming, and it is stored trimmed. `parent_id` is 1–64 bytes; an empty one is refused
  with `PARENT_ID_EMPTY` ("a group goes under an existing group; projects (top-level groups) are
  Anton's").
- **One transaction.** One `BEGIN IMMEDIATE` (`create_group_audited_conn`) reads the project ids,
  runs the insert through `commands::groups::create_group_conn` (`pub(crate)` for this; the same core as
  the Groups panel), writes the audit row, and runs the **root-set post-condition** (rule #9): the
  project ids read again just before the commit equal the first read, else an internal error and the
  whole transaction rolls back — no group, no row, no emit. It is a tripwire over the core, not the
  guard (the guard is the required parent). So a group without its row cannot commit. A `parent_id`
  that does not exist is the core's `NotFound`: the transaction rolls back, and the call is refused
  with no row. No filesystem.

**`wait_for_jobs`** (`wait_for_jobs(&WaitArgs, closed, &dyn StatusReader, &dyn WaitClock, tick)`,
async). It is decision 8's one bounded long-poll. It reads **any** job (not only Claude's), writes
nothing, and has no audit row.
- **Arguments.** These are refused before any read:
  - `known` must not be empty and may hold at most **50** entries;
  - each job id must be non-empty and at most 64 bytes;
  - each status must be a job status (`draft`, `queued`, `running`, `cancelling`, `completed`,
    `parsed`, `failed`, `cancelled`, `lost`). `"gone"` is an answer, never an argument;
  - `timeout_s` omitted means 600. Above 600 it is clamped to 600, and `timeout_clamped` and
    `effective_timeout_s` say so. `0` is a one-shot check.
- **Each tick**, in this order:
  1. if the connection's `closed` flag is set, the wait ends;
  2. it reads the statuses;
  3. it compares them with `known`;
  4. it sleeps one tick (`WAIT_TICK`, 2 s; the last sleep is cut so it never passes the deadline).

  The first read comes before any sleep, so a status that already differs is answered at once. A job
  that no longer exists counts as changed, with `current_status` `"gone"`. At the deadline the answer
  is `timed_out: true` with no changes.
- **The answer.** `WaitEnd::Answered(WaitResult { changed: [{job_id, known_status, current_status}],
  timed_out, effective_timeout_s, timeout_clamped, watched_count, waited_s })`. When `closed` is set it
  is `WaitEnd::ConnectionClosed`: the client has gone, so there is no one to answer. The handler then
  returns, and with it the connection's permit (M0 amendment, items 5 and 6); see the registration
  below, which a test over the socket pins.
- **No lock is held while it sleeps, by construction.** The core never sees `DbState` or a
  `Connection`. It gets a `StatusReader` whose answer, `StatusReading` (a map of job id to
  `JobStatus`), is owned data, and whose future is `Send + 'static`. The reader is `Send + Sync`. A
  `std::sync::MutexGuard` over the connection is neither. So an awaited guard does not compile
  (`COMPILE-GUARD`), and a leaked guard is caught at run time (`LOCK-ACROSS-SLEEP`). The app's reader, `DbStatusReader`, locks `DbState` for one
  `SELECT id, status FROM jobs WHERE id IN (…)` on the blocking pool (`on_blocking_pool`), and the
  guard drops when that closure returns. A stored status outside the known set is an error, never
  read as gone. The clock is the `WaitClock` seam: `TokioClock` in the app, a fake that advances on
  each sleep in the tests.

**Registration** (`server/m3b_tools.rs`, router `m3b_tools_router`). Each tool takes one argument
struct with `deny_unknown_fields`. The schema carries the core's bounds: `job_id` at most 64,
`create_group.parent_id` **required**, 1–64 bytes, `name` at most 200, `known` 1–50 properties whose names are 1–64 characters and whose
values are the nine job statuses (an enum pinned to `JobStatus::ALL`). `timeout_s` has no maximum,
because a larger value is capped, not refused. Each description carries the recovery sentence. `wait_for_jobs`'
description says three things: a mistyped id is answered at once as `"gone"`, `timeout_s` is capped
at 600, and it re-reads every 2 s. Every answer goes through `respond`, so the 40,000-byte cap is
checked as it leaves. **No sync mutex on the async runtime:** each tool's work runs on Tauri's blocking
pool (`cancel_job`'s world, `create_group`'s database work, every read of `wait_for_jobs`' reader),
which `m3b_tools_tests::every_m3b_tools_work_runs_on_the_blocking_pool` checks through the shared
`test_support::where_am_i` and `RecordingDb`, as the read tools' test does.
- **`cancel_job`** runs `cancel_in(world, args)` on the blocking pool.
  - **The world.** A `CancelWorld` (`run(call)`: the call gets a `Poller` and the dispatch), carried
    with the write tools' seams (`WriteSeams.cancel`, `WriteWiring.cancel`).
  - **The app's world**, `wiring::AppCancelWorld`, first checks `poller::app::poller_is_managed`: the
    MCP tick starts before setup manages the poller's state, and `with_poller` panics on a missing
    one. A source test (`wiring_tests::poller_is_managed_checks_every_state_with_poller_reads`) pins
    that the check covers every `app.state::<T>()` in `with_poller`. It then runs `poller::app::with_poller` with `commands::jobs::dispatch_cancel`, the same
    poller and dispatch as the app's `cancel_job` command.
  - **The `job:status` emits are therefore the command's own:** the poller's `AppSink` for a server
    job (the record write, the delivery), and `local_backend::cancel` for a local one (`emit_status`
    for a queued job; `drive_job` when a running one exits).
- **`create_group`** runs its core under `DbState`, locked once on the blocking pool
  (`McpService::with_db`). Once the core has returned `Ok`, so the transaction is committed and the
  guard is dropped, the tool emits the payload-free **`groups:changed`** so an open Jobs screen reloads
  its groups (M4 amendment, item 7).
  - **The path.** The service has no `AppHandle`, so the event goes through the emit seam the
    environment already carries: `StatusEmit::groups_changed()`, beside `job_status`
    (`create_job.rs`), read as `self.write_wiring.env.emit`. The app's `AppEmit` sends the event named
    by `wiring::GROUPS_CHANGED` (`"groups:changed"`) with no payload (`app.emit(GROUPS_CHANGED, ())`,
    best effort like `emit_status`). The tool's call is `announce_groups_changed`, which runs the emit
    under `catch_unwind`: the group is already committed, so a panicking emit costs one stderr line,
    never the answer.
  - **When.** After `with_db` returns, on the handler's task. Nothing is emitted for a refused name, an
    unknown parent, or an insert that fails (its transaction rolled back with its audit row).
  - **What stays.** The app's own `create_group` command is unchanged and emits nothing: its caller
    already reloads.
  - **Tests.** `m3b_tools_tests` serves the tool over the socket with a recording emit
    (`GroupsRecorder`) that observes, from inside the emit, whether `DbState` can be locked and what a
    second connection sees committed: `create_group_announces_a_created_group_after_the_commit_and_the_lock`,
    `create_group_announces_nothing_for_a_refused_or_failed_insert` (a blank name, an unknown parent, and
    an insert a trigger aborts), `a_panicking_groups_emit_is_contained`. The app's emitter, which needs
    an `AppHandle`, is pinned in `wiring_tests::the_app_emits_groups_changed_with_no_payload`.
- **`wait_for_jobs`** awaits its core on the handler's task with `&self.conn.closed`, a
  `DbStatusReader` over the service's `DbSource`, a `TokioClock` and `WAIT_TICK`.
  - **The permit.** `call_tool` holds the call's permit until the handler returns. Once the client
    hangs up, the wait ends at its next tick, the permit returns, and the connection's slot can free.
    The answer (an error naming the closed connection) goes nowhere.
  - **The read count.** `wait_for_jobs` is a read: each admitted call counts once in the
    connection's read count (below, "The read count"), however long it waits.

## The organization writes (`organize.rs`; registered by `server/organize_tools.rs`)

ADR-027's B7 amendment (items 1–9); ADR-030 §7; unit U4. Organization is metadata (ADR-019 Decision 0):
these tools write no coordinates, charge or multiplicity, spend nothing and need no grant. **No
filesystem:** each is an update of `groups` or `jobs.group_id` through the app's own cores
(`commands::groups::move_job_conn`, `rename_group_conn`, `move_group_conn`; `pub(crate)` for this, the
Tauri commands unchanged). Each runs under `DbState`, locked once on the blocking pool, as one
`BEGIN IMMEDIATE` transaction, so an agent's write and Anton's are serialized and the last commit wins.

**Projects stay Anton's** (item 2). A project is a top-level group.
- `rename_group` and `move_group` refuse a project.
- `move_group`'s `new_parent_id` is a required string (no `null`), so it cannot make a project.
- A job or a group cannot change project in one call (F2).
- Every write transaction — a change's and a policy refusal's (`refuse_with_row`) alike — ends with the
  **root-set post-condition** (`check_roots_unchanged`, shared with `create_group`): the project ids read
  at its start are re-read just before the commit, else an internal error and a rollback.

**Three kinds of "no".**
- **Argument error**: a bound, an unknown id, `move_group`'s cycle. It is a tool error, with no row.
- **Policy refusal**: a project renamed or moved, or a move across projects. The result is successful:
  `{outcome: "refused", reasons, reasons_count}`. Its transaction commits **one** `refused` audit row
  (`job_id` NULL, `args` the whole call) and nothing else.
- **Internal error**: a corrupt hierarchy, a failed post-condition, a core's error. It is a tool error;
  the transaction rolls back and no row is written.

`unchanged` writes nothing. The result is checked against the 40,000-byte cap **before** the commit:
an oversized result rolls back, so a change never commits without its answer.

**`move_jobs(job_ids, group_id)`** (item 4).
- **Arguments.** `job_ids` holds 1–100 distinct ids, each 1–64 bytes. `group_id` is required and
  nullable. The tool field is `Option<Option<String>>` with `#[serde(default, deserialize_with =
  "present")]`, so an omitted key is `None` and is refused ("`group_id` must be given"), while an
  explicit `null` is `Some(None)` and takes the jobs out of every group. A struct-level schemars
  transform puts `group_id` in the schema's `required` with `type: ["string", "null"]`.
- **One transaction, in order**:
  - (a) the destination exists;
  - (b) every job exists. A missing id is refused with the **count first**, then at most 5 ids, each cut
    to 40 bytes, then "and N more; no job was moved", which fits the 600-byte refusal cut;
  - (c) F2. A job filed in another project than the destination's is a policy refusal, one reason per
    offending job naming its project. A job in no group may go anywhere, and `null` is always allowed
    (F5: the two-call route A → `null` → B is deliberate and leaves two rows per job). F1: there is no
    origin check, so Anton's jobs move too;
  - (d) for each job not already there, in argument order, `move_job_conn` and its row (F4);
  - (e) the post-conditions: every named job's `group_id` is re-read and must equal the destination,
    the root set is unchanged, and the result fits the cap;
  - (f) commit.
- **All or nothing.** Any refusal in (a)–(c) or any error in (d)–(e) moves no job.
- **The result.**
  - `outcome: "moved"` gives `group_id`, `group_path` and `group_path_truncated` (the destination's
    path, cut to 360 bytes), `group_subgroup_count` (its direct sub-groups: the jobs sit beside them,
    not in them), `moved` (`[{job_id, from_group_id}]`) and `unchanged` (`[job_id]`). The destination
    fields are null for `null`.
  - `outcome: "unchanged"`, when every job was already there, gives the same destination fields
    (`group_id`, `group_path`, `group_path_truncated`, `group_subgroup_count`) and `unchanged`, without
    `moved`; it writes no row and emits nothing.

**`rename_group(group_id, name)`** (item 5).
- The name is bounded like `create_group`'s (`checked_name`: at most 200 characters as given, not
  blank) and stored trimmed. Names need not be unique.
- In one transaction:
  - the group exists, otherwise an argument error;
  - a project is a policy refusal;
  - a trimmed name equal to the stored one is `unchanged`;
  - otherwise `rename_group_conn` and its row. The row's `args` keep `previous_name`, so a rename can be
    undone by hand.
- Post-conditions: the stored name, re-read, equals the trimmed argument; the root set.
- The result is `outcome: "renamed"` with `group_id`, `name`, `path` and `path_truncated`; `outcome:
  "unchanged"` carries the same four (ADR-030 U4 carried LOW C).

**`move_group(group_id, new_parent_id)`** (item 6).
- In one transaction, in this order:
  - both exist, otherwise an argument error;
  - a project `group_id` is a policy refusal;
  - a `new_parent_id` in another project is a policy refusal (F2);
  - **the cycle check runs here, before the core**: a new parent equal to the group, or beneath it (the
    group is on the new parent's bounded chain), is an argument error that names the moved group first —
    "group `<id>` cannot go under `<new_parent_id>`: a group cannot go under itself or its own
    sub-group" (ADR-030 U4 carried LOW C). It is not left to `move_group_conn`, whose `Backend` error would
    surface as an internal error. The core's own guard stays as a second line;
  - the current parent is `unchanged`;
  - otherwise `move_group_conn` and its row.
- Post-conditions: the stored parent is the new one; a bounded walk from the group reaches a project,
  the one it had before; the root set.
- The result is `outcome: "moved"` with `group_id`, `parent_id`, `previous_parent_id`, `project_id`,
  `path` and `path_truncated`; `outcome: "unchanged"` carries `group_id`, `parent_id`, `project_id`,
  `path` and `path_truncated` (no `previous_parent_id`, which would repeat `parent_id`).
- A corrupt chain is an internal error, never a pass.

**`groups:changed` means "the organization changed"** (item 9, F6). Each of `create_group`,
`move_jobs`, `rename_group` and `move_group` emits the payload-free event once, after its commit and with
`DbState` released, through `announce_groups_changed`. It does so only when it changed a row (`moved`,
`renamed`, a created group); a policy refusal, an `unchanged` outcome and any error emit nothing. The
frontend side (ADR-030 U4 Part B) re-reads on it: the Jobs and Molecules screens (and so the project
sidebar), `useGroupPicker`'s five spawn sites and New Job — a failed re-read keeps the previous list and
only the latest answer applies (`modules/groups-ui.md` §The pickers' `groups:changed` re-read).

**Registration** (`server/organize_tools.rs`, router `organize_tools_router`).
- Arguments use `deny_unknown_fields`. The schema bounds are: `move_jobs.job_ids` 1–100, `uniqueItems`,
  items 1–64; `move_jobs.group_id` required, string 1–64 or `null`; `rename_group.group_id` 1–64;
  `rename_group.name` 1–200; `move_group.group_id` and `move_group.new_parent_id` 1–64 each, both
  required strings.
- The descriptions are the amendment's item 11, word for word, each with the recovery sentence.
  `move_jobs`' is 783 bytes, longer than the ~700 the other tools keep. The server's `INSTRUCTIONS`
  name the three tools beside `create_group`.

## The grant commands (`commands/mcp.rs`)

Settings → MCP (M4) calls these, and they are the **only** way a grant is created. Each is a
synchronous command over a short `BEGIN IMMEDIATE` transaction, like the other short database
commands. Each body is a `*_core`/`*_conn` function that reads `now` from SQLite (`now_utc_conn`) and
wraps the grant core.

| command | returns | what it does |
|---|---|---|
| `mcp_create_grant(targets: Vec<String>, levels: Vec<String>, max_jobs: u32, max_in_flight: u32, expires_at: String)` | `GrantView` | `create_grant_conn`; a target is `"local"` or a profile id (`target_of`); each level is pasted text |
| `mcp_revoke_grant(id)` | `GrantView` | `revoke_grant_conn`; idempotent, `NotFound` for an unknown id |
| `mcp_get_grant()` | `Option<GrantView>` | the grant `grant_snapshot_conn` reads (the unrevoked one, else the newest revoked one); `null` before any grant |
| `mcp_level_from_job(job_id)` | `String` | "this job's level": the job header's signature (`header_of_input` + `of_level_text`), written back with `MethodSignature::level_text` |

`GrantView` holds `id`, `state` (`"active"`, `"expired"`, `"revoked"`, from `Grant::status_at`),
`created_at`, `expires_at`, `revoked_at`, `targets` (`"local"` or a profile id), `levels` (each
`MethodSignature::display`), `max_jobs`, `max_in_flight`, `charged_jobs` and `in_flight`. Times are UTC
on the laptop's clock in the `YYYY-MM-DD HH:MM:SS` form; `expires_at` must be in that form (M4
converts).

**Errors.** Every refusal is the grant core's `AppError`, and nothing is written:
- a level outside the grammar or with no method token is `Invalid("level <n>: …")`;
- a count below 1 or an `expires_at` not after now, or not in the exact form, is `Invalid`;
- a server target with no profile is `NotFound`.

**"This job's level".** The header is the input outside its coordinate block, with the app's
`%maxcore` line set aside. It is read strictly, so a header with an unrecorded directive (`%moinp`) or
no method token is `Invalid`, and so is a job whose input has no `* xyz` block. The text is one `!` line
of the method tokens (upper-cased, sorted), then each normalised `%cpcm` block on its own line. **Its
post-condition (rule #9):** the text read back through `of_level_text` must give the same signature,
else `Internal`. Run-type, SCF and print tokens are not part of a level (`NON_METHOD`).

## The `submit_job` guard

`submit_refusal_for_mcp_state(&Job)` returns `AppError::Conflict` for a job whose `mcp_state` is set
(any value; the CHECK admits only `submitting`), and `None` otherwise. `refuse_while_mcp_submitting`
is the same check as a `Result`.

**Where it sits: in the two commands that submit a job by hand, not in the backends.** Step B calls
the backends on the very job the guard refuses, so a guard there would refuse Claude's own submit
(ADR-027 decision 5).

| entry point | how it reaches a submit | guard |
|---|---|---|
| `submit_job` (Run, Create & Run, every "run all" in the views: `ConnectivityPanel`, `ScanProfilePanel`, `ScanSurface2dPanel`, `NebBandPanel`, `JobDetailScreen`) | local arm: `LocalBackend::submit` → `local_backend::submit` (`draft` → `queued`); remote arm: `submit_to_server` → `SshBackend::submit_attempt` → `ssh_backend::submit_remote` → `persist_submit` | the job is read through `commands::jobs::submittable_job_conn` **before** `Backend::for_submit`, so both arms are covered |
| `retry_remote_submit` (Retry) | `SshBackend::retry` → `ssh_backend::resubmit_remote` | `refuse_while_mcp_submitting(job)` on the row `run_guarded` read under the job's in-flight guard, before the backend is built; no ssh call runs and the record is left as it was |
| the poller's pending-submit re-check (ADR-024 o23, `poller/pending.rs` → `pending_plan`) | not an entry point: it continues the one submit step B started (step B's slot refusal made the job pending) | none needed: it never moves a `draft`, and step C judges the row, which stays out of `draft` |
| the re-enqueue (ADR-024 o25, `poller/reenqueue.rs` → `reenqueue_plan`) | not an entry point: it re-sends a job already enqueued on the server | none needed, as above |
| `try_start_next` (the local queue) | not an entry point: it starts a job already `queued` | none needed |

Every frontend path that submits calls one of the two commands; no Rust code outside them moves a
`draft` to `queued` except `local_backend::submit` and `persist_submit`, which only these commands and
step B reach.

**Why one read outside the job's lock is enough.** `mcp_state` is set only by step A, in the
transaction that inserts the row, and only ever cleared after that. A job read with `mcp_state` NULL can
never become `submitting` later, so the check stays true for the rest of the command. The remote arm's
row is read again under the in-flight guard by `submit_to_server`, unchanged.

**The target guard** (ADR-027 M4c amendment, items 3 and 4). Under the same lock as its guarded read,
`submit_job` calls `steps::refuse_off_target_conn(&conn, &job, target)`. A user job, and any job that
is not a draft, passes. An `origin = 'mcp'` draft is refused (`AppError::Conflict`), in this order:
1. `mcp_target` NULL (a draft from before v25): "Claude's draft <id>: assembled before targets were
   stored — delete it and ask Claude again" (`LEGACY_DRAFT_NOTE`);
2. its stored profile no longer exists: "Claude's draft <id>: its target profile was deleted — delete
   it and ask Claude again" (`DELETED_PROFILE_NOTE`). This is checked before the match, because "run it
   there" is false advice for a target that is gone;
3. the requested target differs from the stored one: "this draft is set to run on <this machine |
   the server profile "<name>">; run it there, change its target, or delete it" (the stored target may be
   Anton's own retarget, so the words do not say Claude chose it).

The request is read as `Backend::for_submit` reads it (`steps::requested_target`): `None` is this
machine, `Some(x)` is the profile `x`, so `Some("local")` never matches a stored `local` (it would look
for a profile named "local"). This is the early, readable refusal; a profile deleted after it is the
remote submit's own `NotFound`.

**The transitions' target check** (ADR-027 M4d amendment, item 6, option a — Anton's F5). Because a
retarget can land between `submit_job`'s check and the arm's own transition (a different lock), the only
two draft→queued writes — `local_backend::queue_draft_conn` and `ssh_backend::persist_submit` — each call
`steps::refuse_target_mismatch_conn(conn, &job, requested)` on the row they have just read, under their
own lock, with their own target (`None`; `Some(profile_id)`). It refuses (`Conflict`, the words above;
a deleted stored profile is named by its id) **only a mismatch**: an MCP draft whose `mcp_target` is
`Some(stored)` with `stored ≠ requested`. A NULL target passes — so an automatic retry of a pre-v25
original, which copied the NULL, still persists (ADR-024 o29 unchanged); the legacy and deleted-profile
refusals stay in `submit_job`'s full check, where Anton reads them. A stored profile id that no longer
exists, requested as itself, passes, keeping the remote arm's `NotFound`. Every interleaving is closed: a
retarget writes only a non-NULL value into a `draft` that already has one; the remote arm reads the input
and writes the local dir in the same transaction as its check, and the local arm reads the input at
start, but no writer returns a `queued` row to `draft`. MCP step B and an automatic retry pass their own
stored target, and a user job is skipped. Tests: `queue_draft_conn_refuses_only_a_claude_draft_stored_for_another_target`
(`ctl:queue_mismatch`, `ctl:transition_legacy`) and `the_transition_check_refuses_only_a_mismatch`
(`submit_guard_tests.rs`); `persist_submit_refuses_a_claude_draft_stored_for_another_target`
(`ctl:persist_mismatch`) and `persist_submit_passes_a_legacy_claude_draft_such_as_a_pre_v25_retry`
(`ctl:transition_legacy`) (`ssh_backend/tests.rs`).

Only `submit_job` carries the full guard: fan-out child submits act on fresh **user** jobs — on any run target since ADR-024 o27, with
`%maxcore` fitted by the same core as `mcp_maxcore`, and never an `mcp_target` (the schema's `CHECK
(mcp_target IS NULL OR origin = 'mcp')`) — and Retry and the re-enqueue act on jobs that are no longer
drafts. The Jobs screen's pure helpers mirror it on the UI side (`frontend.md`): `autoRunRefusal`
declines the legacy and mismatch cases; a deleted profile is caught by Rust only on that path (the
detail's auto-run reads no profile list before it submits).

Tests (`mcp/submit_guard_tests.rs`): the guarded read refuses a `submitting` job and passes a user
draft; the job submits by hand once step C has cleared the flag; the retry's guard; the place of each
guard in `submit_job` and `retry_remote_submit`, pinned in the source (these commands need an
`AppHandle`, as `cancel_job`'s test does); and `the_backends_carry_no_mcp_guard`. The target guard:
`an_mcp_draft_is_refused_on_any_target_but_its_own`, `a_legacy_draft_and_a_deleted_profiles_draft_are_refused`,
`a_user_draft_submits_on_any_target_as_before`, and the pin
`submit_job_checks_the_target_under_the_reads_lock_before_either_arm`. Step A's write is tested in
`step_a_tests.rs` (`step_a_stores_the_target_inside_its_transaction_before_the_audit_row`, a trigger
refusing an audit row whose job has no target yet), `create_job_tests.rs`
(`the_stored_target_is_the_one_maxcore_was_fitted_for`, on a fixture where uni's fitted `%maxcore`
differs from local's) and `steps_tests.rs` (`refunds_and_the_reconciliation_keep_the_stored_target`).
The existing submit tests (`a_submit_with_no_target_never_reaches_the_ssh_path` and the remote-command
pins in `commands::remote_jobs`) are unchanged.

**The delete guard (M4b).** `delete_refusal_for_mcp_state(&Job)` / `refuse_delete_while_mcp_submitting`
(`steps.rs`) are the same predicate with delete's words ("Claude is submitting job …; it can be deleted
once Claude's create_job ends, or once MCP is on and reconciles it"); `delete_job_conn` calls the second
first thing, under the caller's `DbState` lock (`modules/tauri-core.md`, "Deleting a job"). It is the only
function that deletes a `jobs` row, so it is the one place to guard, and `job_delete_pin_tests` fails on a
second delete or a `REPLACE INTO jobs`. A job stuck in `submitting` by a crash is deletable once the
reconciliation clears it (next MCP lock acquisition, so only with MCP on); the Jobs screen holds Delete
back for it meanwhile. Tests in `commands::jobs::tests` (`delete_job_conn_refuses_a_job_claude_is_submitting`,
`delete_job_guarded_refuses_a_job_claude_is_submitting_and_keeps_its_state`) and the pin.

## The source resolver (`resolve.rs`)

`resolve_source(db, reference, sidecar)` parses the reference (`SourceRef::parse`) and resolves it. It
locks the database only for a DB-backed reference, never for a SMILES. `Err` is a `ResolveError`:
`Problem(SourceProblem)` for a named R4 reason, `Other(String)` for anything else (a parse or lock
error, a reader's error); the classifier turns it into R4. `ResolveError`'s `Display` renders a
`Problem` through `RefusedReason::message`, so the read tools and `stamp_for` show the same text.

| reference | geometry | charge / multiplicity |
|---|---|---|
| `job:<id>` | `results.final_geometry` | the job's `* xyz` line, strict (`locate_charge_mult`) |
| `job:<id>/scan:<k>` | scan point k (`read_scan_geometries`); for a 2D relaxed surface, point file `k+1` (`read_scan_surface`) | the same |
| `job:<id>/neb:<k>` | MEP image k (`read_neb_geometries`) | the same |
| `job:<id>/neb:ts` | the converged TS (`results.neb.ts_geometry`) | the same |
| `job:<id>/goat:<k>` | ensemble member k (`commands::jobs::read_ensemble_text`, shared with `read_job_ensemble`) | the same |
| `job:<id>/irc:F`, `job:<id>/irc:B` | the last frame of `input_IRC_F_trj.xyz` / `input_IRC_B_trj.xyz` (`parse::irc::read_endpoint`), kind `IrcEnd` | the same |
| `job:<id>/irc:TS` | the IRC job's `results.final_geometry` — its TS (the input TS of `! IRC`, the optimized TS of `! OptTS IRC`), kind `IrcTs` | the same |
| `molecule:<id>` | the molecule's xyz | its `charge` and `multiplicity` columns |
| `smiles:<s>` | the `SmilesTo3d` seam (the sidecar's `/smiles-to-3d`) | the sidecar's |

**Every `k` is 0-based**, like the atom indices: `scan:0` is ORCA's `input.001.xyz`, `neb:0` the
reactant end of the MEP, and `goat:0` the ensemble's first member (the `source_conformer_index`
convention). An id is printable ASCII with no `/`. A SMILES is 1 to 1000 printable ASCII characters
with no space; it may contain `/`. The grammar has no `mode:` kind: ADR-031's lineage-only
`job:<id>/mode:<k>:<±δ>` is refused by `SourceRef::parse` (pinned by a test), so `create_job` cannot take
one without a change visible in the types. `index` and `ident` (the `k` and id rules) are `pub(crate)`:
`lineage::LineageRef::parse_canonical` reads the same rules.

**IRC sources (ADR-029 Part I §2, E3/E5–E10).** An IRC job (`is_irc`: an `IRC` token on a `!` line, or a
`%irc` block, outside a comment) has three geometries, and a source names one.
- **Canonical text only:** `irc:F`, `irc:B`, `irc:TS` exactly; `irc:f`, `irc:ts`, `irc:`, `irc:FB` … are
  refused at parse with the canonical spelling as the hint (`IrcFrame::parse`). The lineage `Display`
  writes the same text, so `parse_canonical` round-trips it.
- **A bare `job:<IRC id>` is R4 `IrcNeedsFrame`** ("an IRC job has three geometries; name one:
  `job:<id>/irc:F`, `job:<id>/irc:B` or `job:<id>/irc:TS`"), raised in `resolve_db_conn`, so
  `create_job`, `get_geometry`, `measure`, `compare_geometry` and `stamp_for` all refuse it. A stored
  `source_ref` is not re-resolved.
- **`irc:*` on a job that is not an IRC** is R4 `NotAnIrcJob`, naming the form.
- **A multi-step IRC job names no geometry (E8).** An IRC job whose input holds a second job — a line
  starting with `$` (`$new_job`) after leading blanks, `si_export::classify::second_job_line`, the rule
  `get_job`'s header view also cuts at — is R4 `IrcMultiStep` for `irc:F`, `irc:B`, `irc:TS` and the bare
  `job:` alike, naming the line: which step the stored TS and trajectories belong to is unmeasured. A
  `# $new_job` comment is not a second job. Checked after `NotAnIrcJob`, before `IrcNeedsFrame`.
- **`irc:TS`** is `final_geometry` with the job's own `converged` and `opt_signature`, exactly as `job:`
  (`SourceKind::takes_job_verdict`); a `! OptTS IRC` whose OptTS did not converge is R4 `NotConverged`.
- **`irc:F|B`** reads only stored data and the trajectory (never `output.out`), in order: the job's
  own stored `converged == Some(false)` (an OptTS that did not converge) → R4 `NotConverged` (E9) — in
  the resolver, so the read tools refuse such an end too, while `irc:TS` of that job is refused by the
  classifier only; no stored `ParsedResults.irc` → R4 `IrcVerdictMissing` (stored `parser_version` < 8:
  "parsed before v8 — re-parse this job"; else "its output could not be read at parse"), checked
  before any end-specific reason; a stored `Absent` verdict → `IrcEndAbsent` (the direction did not
  run); no trajectory file → `IrcEndAbsent`; the reader's first-frame unit witness → `IrcUnitCheck` (the
  ratio as text, `{:.4}`); a last frame within 1e-3 Å of the TS in every interatomic distance →
  `IrcEndIsTs` (E10, the max |Δd| as text, `{:.2e}`). A trajectory not read to its end (a non-blank line
  after the last frame the tokenizer read), a coordinate that is not finite in any frame or in the TS,
  or a frame whose atoms differ from the TS's → unresolved, the reader's named error as the text (a
  reader failure; no `NaN` reaches the ratio's sort). The source carries
  `converged: None`, `opt_signature: None` and `irc_end: Some(…)`, so a Freq from an end is always P3
  PROPOSED, and the classifier refuses a `MaxIterations` / `Unknown` end for a header with no
  `OPT_FAMILY` token (`IrcEndNotConverged`): the Opt finishes the descent.
- **F and B mean nothing chemical** (`orca/irc.md`): the labels are ORCA's forward / backward, never
  reactant / product.
- **The read tools report the verdict and the end's detail** (ADR-029 §2, §2a). `get_geometry`
  (`GeometryView.irc_end`), `measure` (`MeasureView.irc_end`) and `compare_geometry`
  (`CompareView.a_irc_end` / `b_irc_end`) carry, for an `irc:F|B` source, an `IrcEndView`: `end`
  (`F` / `B`) and `verdict` (`converged`, `max_iterations`, `unknown`), and beside the verdict either
  - the stored detail: `frames`, `end_minus_ts_eh`, `end_minus_ts_kcal_mol`, `max_grad_eh_per_bohr`,
    `rms_grad_eh_per_bohr`. The sign is the end minus the TS: negative means the end lies below the TS.
    kcal/mol is `end_minus_ts_eh × parse::units::HARTREE_TO_KCAL_MOL`, computed once in `IrcEndView::of`
    (rule #11), never with `ORCA_IRC_DE_FACTOR` (the parse cross-check's own factor); it differs from
    ORCA's printed dE by at most ~1.8e-4 kcal at 74 kcal/mol. Of a `max_iterations` end the values describe
    a point on the path, not a stationary point; the verdict beside them says so; or
  - no numbers and `detail_absent`, the reason: `parser_version` < 9 → "the end's detail is not stored
    (parser v8): parsed before v9 — re-parse this job"; else the stored parse warning for that end (its
    own `end_warning_prefix(d)` entry, else the block-level `BLOCK_WARNING_PREFIX` one), verbatim, cut to
    `DETAIL_ABSENT_MAX_BYTES` (400); a v9 row with neither says that no parse warning names why.

  The type makes "a number without its verdict" and "an omission without a reason" unrepresentable:
  `IrcEndDetailView` is `Shown { … }` or `Absent { detail_absent }`, flattened beside the status. A
  direction that did not run is never an `irc_end`: the resolver refuses the source (`IrcEndAbsent`,
  "the IRC job ran no B direction …"), and the parse stores no warning for it (ADR-029 E12), so neither
  `get_results` nor the results card shows "not run" as a parse problem. The resolver carries only the verdict; `irc_end_of`
  reads the same job's stored results again, on the caller's connection, under the same lock. The field
  is absent (`skip_serializing_if`) for `irc:TS` and every other source, so no other result changes size;
  an `irc_end` is ≈ 200–550 bytes, inside `RESULT_CAP_BYTES`, which `within_cap` still checks.
- **The `get_geometry` description lists the IRC forms and the sign** (`job:<id>/irc:F|B|TS`; the
  `irc_end` fields; "(end_minus_ts < 0 means the end lies below the TS)"): 629 bytes of `< 700`.
  `measure` ("source and irc_end as in get_geometry", 466) and `compare_geometry` ("sources, and
  a_/b_irc_end, as in get_geometry", 631) point to it. Pinned by
  `get_geometry_describes_the_irc_ends_and_their_sign` (`ctl:desc_geom_irc`).
- **The `create_job` description lists the IRC forms** (`/goat:<k>, /irc:F|B|TS`): 806 bytes, its cap raised
  800 → 900 for them (ADR-029 G1); the job reads keep their own caps.
- **The mode base (E6).** `job_ts_geometry(conn, id, label)` is the job's `final_geometry` as a `job:`
  source — the terminal-success gate, the element check, `converged`, `opt_signature` — without the
  bare-IRC refusal. `lineage::mode_displaced` takes its base from it, so a `mode:` child of an
  `OptTS Freq IRC` job stays Recorded; `get_mode` keeps its own `job:<id>` parse and is allowed on an IRC
  job. It is internal, never a source form.

**A 2D-surface node is `scan:<k>` too (ADR-031 F2, ADR-027 amendment 1).** A 2D relaxed surface stores no
1D profile (`results.scan` is `None`, measured — `orca/scan.md`), so `read_scan_geometries` gives `None`
for it. The scan arm then falls back to `read_scan_surface`, whose `geometries[k]` is `input.<k+1>.xyz` —
the same point file a 1D `scan:<k>` names. The fallback is **gated on the `.dat`'s first row being
exactly three finite numbers** (`parse::relaxscan::dat_is_2d_surface`, the column helper the 1D reader's
stand-down shares). `read_scan_surface` alone is gated only on the `.dat` existing, so without the gate a 1D
scan whose stored profile is missing would start resolving; with it, a 1D scan with no stored profile and
a 3D (4-column) `.dat` stay refused ("not a relaxed scan with stored points"). An index past the end is
the usual "has scan points 0..n, not k". The classification is unchanged (`ScanFrame`, `converged:
None`, so a Freq from a 2D node is P3), and every tool that goes through `resolve_db_conn` gains 2D nodes
alike: `create_job`, `get_geometry`, `measure`, `compare_geometry`. Tests (`resolve_tests.rs`): a 2D node
resolves (the real 10×10 Diels-Alder `.dat`, synthesized point files), a 1D scan with no stored profile
and a 3D `.dat` are refused, and `get_geometry` reads a 2D node.

**Per-source decisions:**

- **`terminal_success`** is the parent job's status for every job-derived source: `Some(true)` for
  `completed` or `parsed`, `Some(false)` for `failed`, `cancelled` or `lost`, and `None` while the job is
  not terminal. Both of the last two are R4. No geometry is read from a job that did not end in success.
- **`converged`**: `job:<id>` and `job:<id>/irc:TS` take `ParsedResults.converged`, so a non-converged
  optimization is R4. A scan frame, a NEB image or TS, a GOAT member and an IRC end are `None`: none is a
  converged optimization for P3, so a Freq from one is PROPOSED.
- **`opt_signature`**: for `job:<id>` (and `irc:TS`) whose header has an Opt-family token, the signature of the header
  (the input outside its coordinate block), read strictly by `of_level_text`. The app's own
  `%maxcore <n>` directive, which has no `end`, is set aside first by the memory preflight's locator,
  and only when it reads cleanly. A header the grammar refuses gives `None`, so P3 fails closed. Every
  frame source is `None`.
- **A constrained optimization is not a stationary point** (Anton, 2026-11-19). A `job:<id>` whose
  `%geom` holds a `Constraints` or `Scan` sub-block, or any key beyond `Calc_Hess`, `Recalc_Hess` and
  `MaxIter` (with `true`/`false`/integer values), has `opt_signature = None`, so a Freq from it is P3
  PROPOSED (`geom_leaves_a_stationary_point`). Any doubt about the `%geom` block makes the source
  ineligible. The predicate is `pub(crate)`: the profile core (`profile.rs`, ADR-032 §2.1) uses the same
  allowlist to qualify a member.
- A molecule and a SMILES have `terminal_success`, `converged` and `opt_signature` all `None`; P1 sends
  them to Anton.

**Post-conditions (rule #9).** A job-derived geometry's element sequence must equal the source job's own
`* xyz` block, element for element; otherwise the source does not resolve. Every reader keeps the
input's atom order (measured for GOAT in `orca/goat.md`; asserted for NEB in `parse/neb.rs`; the scan
points and the final geometry are verified at parse time). The check is skipped only when the charge line
itself is unreadable, which R4 refuses anyway. A SMILES reply's atom count must equal its `num_atoms`.

The SMILES seam is a trait, so the resolver's tests use a stub and need no sidecar. The app's
implementation is `SidecarSmiles` (below).

## The SMILES call (`sidecar_smiles.rs`)

`SidecarSmiles` is the first Rust → sidecar call. It posts `{"smiles": "<s>"}` to
`http://127.0.0.1:<port>/smiles-to-3d` (`sidecar/app/smiles.py`, `SmilesToXyzRequest`) with `ureq`, 5 s
to connect and 30 s for the whole request. It is built from the sidecar's status
(`SidecarSmiles::from_status(&SidecarManager::get_status()?)`). A sidecar never started (no port) or
`down` is an `Err` with no request made; any other health is called.

An HTTP error status, a 2xx other than 200, a transport failure or a timeout is an `Err` naming the
cause. The call blocks, so its caller runs it off the main thread: `create_job` reaches it through
`wiring::AppSmiles` inside its task on the blocking pool, and the resolver never holds the database lock
across it. No Tauri command calls it.

**The post-condition (rule #9), `check_reply`.** A reply that is "200 OK" with nonsense is an `Err`,
never a geometry:
- the body is JSON with `xyz` text and `charge`, `multiplicity`, `num_atoms` as JSON integers (a `1.0`,
  a string or a `null` is refused); unknown fields are ignored;
- `num_atoms > 0`;
- `multiplicity == 1`. The sidecar's contract says so, and so does P1's message ("the SMILES sidecar,
  which always gives multiplicity 1"); any other value would make that message false;
- `xyz` is exactly one frame: a count line equal to `num_atoms`, a comment line, `num_atoms` rows of
  exactly `element x y z`, then only blank lines (a fragment suffix like `O(1)` is refused);
- every element is known to `z_of` after case normalisation (C6);
- every coordinate is finite (Rust's `f64` parser accepts `NaN` and `inf`).

The coordinates are Å (the xyz format's unit) and pass on as text; `resolve_smiles` reads them with
the app's xyz reader and checks the count again. The tests serve canned HTTP responses from a
throwaway `TcpListener` on `127.0.0.1:0`, so no sidecar runs.

## The memory preflight (`preflight.rs`)

Both functions are computed before step A and take **no lock of their own**: `memory_estimate_with`
and `local_fitted_maxcore_with` lock `DbState` themselves.

- **`mcp_maxcore(db, meminfo, data_dir, target)`** is the app's one `%maxcore` rule, the shared core
  `commands::memory::fitted_maxcore_for` ([execution-backends.md](execution-backends.md); ADR-024
  o27.3, o27.12.4, o27.13), which the fan-outs' `fitted_maxcore` command calls too. For Local it is
  `local_fitted_maxcore_with`'s default (`LocalFitted`). For a server it is P from the stored RAM at n =
  the distinct CPUs of the core mask (`ServerProposal`); **P below 300 is 300**, `ServerProposal` with
  `clamped: true`; `SERVER_DEFAULT_MAXCORE_MIB` (`ServerDefault`) only for unknown RAM or no usable
  mask. It is ungated: an unverified profile still gets its value.
  - **It takes no input header** (o27.13.1). n is the mask's count whatever the header says, so the
    `memory_estimate` tool, given a header with `%pal` or `PALn`, reports the mask-count P (smaller,
    so more conservative); `create_job` refuses such a header anyway (R3).
  - **`McpMaxcore` is the shared `FittedMaxcore { mib, source, clamped }`** (o27.13.2): the
    `memory_estimate` output's `app_maxcore` carries `clamped`.
  - Test: `mcp_and_the_fan_out_core_agree_and_a_tight_server_gets_300` (`preflight_tests.rs`) —
    `mcp_maxcore` equals the core for uni, an unknown-RAM server, a no-mask server, a tight one and
    Local, and the tight one is `{ 300, ServerProposal, clamped }`. Control: giving MCP its own P < 300
    rule (2000, `ServerDefault`) turns it red.
- **`memory_verdict_for(db, meminfo, data_dir, input, target)`**, on the assembled input. A RAM or disk
  warning gives `Warns`; a missing RAM fact, disk fact or estimate gives `Unknown`; only all known and
  quiet gives `Fits`.

## Settings → MCP's commands (`commands/mcp.rs`, M4a)

ADR-027 M4 amendment, items 3 and 4. Anton's actions; no MCP tool calls them.

| command | returns | what it does |
|---|---|---|
| `mcp_claude_jobs_summary()` | `ClaudeJobsSummary { to_cancel, submitting }` | synchronous; the confirm's numbers: `claude_jobs_summary_conn`, the cancel's own selection counted |
| `mcp_cancel_claude_jobs()` | `ClaudeCancelReport { jobs, skipped_submitting }` | `async`; the selection and every per-job cancel on the blocking pool (`cancel_claude_jobs_off_thread`) |
| `mcp_list_audit(before_id: Option<i64>, limit: Option<u32>)` | `AuditPage { rows, next_before_id }` | synchronous; one page of `mcp_audit`, newest first |
| `mcp_audit_row(id: i64)` | `AuditRowView` | synchronous; one row whole; `NotFound` for an unknown id |

**"Cancel Claude's jobs"** (`claude_jobs.rs`).
- **The selection** is one statement (`CLAUDE_JOBS_SQL`), read under one `DbState` lock: every
  `origin = 'mcp'` job in `queued`, `running` or `cancelling`, plus Claude's drafts in step B
  (`status = 'draft'` and `mcp_state = 'submitting'`), which are counted and never cancelled. No
  `user` job, no other draft and no terminal job is selected. The post-condition (rule #9,
  `selection_of_rows`) re-checks both predicates on the rows the statement returns: any row whose
  `origin` is not `mcp`, and any non-step-B row not in `queued`/`running`/`cancelling`, is an internal
  error, so a statement edited wrongly cannot cancel what is not Claude's. A `queued` job whose
  `mcp_state` still reads `submitting` (inside step C's window) is **not** a skipped draft: it is
  queued, and it is cancelled. The confirm's sentence says "drafts Claude is still submitting (not yet
  queued)" for that reason (wording made precise in M4a Part B).
- **The order** is `queued`, then `running`, then `cancelling`: a running job cancelled first would
  free a local slot, and the queue would start a queued `mcp` job only for the loop to kill it.
- **The summary is the selection counted**, so the confirm's number and the cancel cannot use
  different predicates; TypeScript does not re-implement the filter.
- **Each job** goes through `commands::jobs::cancel_one_job`, the per-job body Anton's `cancel_job`
  runs (`with_poller` + `cancel_job_core` + `dispatch_cancel`), extracted so the two cannot drift. The
  lock is released before the first cancel; the core takes it itself.
- **The report.** One entry per selected job, in order: `{"job_id", "result": <CancelResult>}` or
  `{"job_id", "error": "<message>"}` (`ClaudeJobOutcome`, not serde's `Ok`/`Err`). A failure does not
  stop the loop. `skipped_submitting` is the number of step-B drafts skipped.
- **No audit row**: it is Anton's action; the audit records Claude's dispositions.

**The audit view** (`audit_view.rs`).
- **Keyset paging on `id`**: `id < before_id` (or the newest), `ORDER BY id DESC`, one row past the
  limit to know whether an older page exists (`next_before_id` is then the last row's id, else `null`).
  `mcp_audit.id` is an `INTEGER PRIMARY KEY` and no code deletes an audit row, so ids only grow: no row
  is skipped or repeated at a boundary, rows appended meanwhile included. (A future purge would need
  `AUTOINCREMENT`.)
- **The limit**: `None` → 50; 0 → 1; above 200 → 200 (`page_limit`).
- **`args`** on a page is cut to 1,024 **characters** and marked: `args_clipped`, with the stored
  length in `args_chars`. `mcp_audit_row` returns it whole (≤ 8,192 characters, the v24 CHECK).
- **`reasons`** is `{"kind": "read", "list": [{row, message}]}` (a NULL column is an empty list), or,
  when it does not parse as a reasons array, `{"kind": "unreadable", "raw", "raw_clipped"}` with the raw
  text cut to 1,024 characters. An unreadable value **never fails the page**; this deliberately differs
  from `audit_rows_conn`'s rule-#9 error, which stays test-only.
- **A page's worst case** is ≈ 3.2 MB of JSON (200 rows × 1,024 characters of args at up to 6 bytes
  each, plus 20 reasons of ≤ 440 B): accepted for IPC (the M4 amendment, item 4).

## The transport (`server/`, M2a)

The MCP server (ADR-027 decision 2 and the M2 amendment, items 1–6). The app reaches it through
`wiring.rs` (below, "The wiring"). Every async piece runs on Tauri's runtime
(`tauri::async_runtime`), never on a runtime of its own.

**Paths.** The directory is `$XDG_RUNTIME_DIR/orcastudio/`, holding `mcp.lock` and `mcp.sock`. When
`XDG_RUNTIME_DIR` is unset or not absolute it is `<app data dir>/mcp/`, with the same modes (a
subdirectory, so the data dir's own mode is never changed). A socket path over `sun_path_max()` (107
bytes, re-measured by the tests) is refused with `PathRefusal::SocketPathTooLong` before anything is
created; the status shows the reason.

**The lock** (`lock.rs`). An exclusive non-blocking `flock` on `mcp.lock`, opened `0600` and
`O_CLOEXEC`. Before the `flock` is taken, `FD_CLOEXEC` is read back with `fcntl(F_GETFD)`, and a fd
without it is refused (`LockError::NoCloexec`): a child that inherited the fd would keep the lock after
the app died (M0). std's `File::open` already sets `O_CLOEXEC` (measured by a run,
`mcp-transport-probe.md`, "M2a facts" 2), so the assertion is what guards. The lock is held while the
`McpLock` lives: from the first acquisition until the exit flow releases it, never on switch-off.

**The socket** (`socket.rs`). `prepare_dir` creates the directory `0700` or adopts an existing one,
which must be a real directory (not a symlink) owned by this uid, and `chmod`s it `0700`. `bind`
removes a stale socket (never a file of another type), binds, `chmod`s the socket `0600`, and then
`stat`s both as its post-condition (rule #9): a mode, owner or file type that differs refuses, and the
socket just bound is removed. Modes are set explicitly, never through the umask. A bound socket's
identity is its `(dev, ino)`; `unlink_if_same` removes the path only while it is still that inode, so
an old stop can never remove a newer socket.

**Accepting** (`listener.rs`). On every accept:
1. **the peer check** — the peer's uid (`SO_PEERCRED` through `UnixStream::peer_cred`, injected as
   `PeerUid` so a test can play a foreign uid) must be known and equal to ours, else the stream is
   dropped;
2. **a slot** — one of `CONNECTIONS` (4), held by the lifecycle and shared by every start; a fifth
   connection is closed at once;
3. **registration** in the start's `Registry`, which switch-off shuts;
4. **the read ledger**: the connection enters it (`ReadLedger::enter`, which hands out its id, the
   accept ordinal), before its service is spawned.

Each connection then runs one `McpService` over a `Transport` wrapper of its stream. The wrapper sets
the connection's `closed` flag at the stream's read EOF: `rmcp`'s own end comes up to 5 s later, after
its response drain ("M2a facts" 4). When the service ends, the connection waits for its last request
permit (`ConnState::drain`), is folded into the ledger's total, and only then returns its slot.

**The service** (`service.rs`). The `rmcp` `ServerHandler` of one connection.
- **The request cap.** Every `tools/call` takes one of the connection's `REQUESTS_PER_CONNECTION` (4)
  permits with `try_acquire`. With none free it gets the tool error `BUSY` ("busy, retry: …") at once
  and never queues. The permit returns when the call's work ends. `create_job` is the one exception
  (`OWN_PERMIT_TOOLS`, `takes_own_permit`): its handler takes its own permit and moves it into its task
  (above, "`create_job`"), so `call_tool` takes none for it and each call holds exactly one (pinned by
  four concurrent calls on one connection, all reaching step B, with a fifth request refused busy).
- **The read count.** Once a call holds its permit, `call_tool` counts it in `ConnState.reads` if
  `reads::TOOL_KINDS` classifies it a read (below, "The read count").
- **Unknown methods.** `rmcp` answers them itself and keeps the connection: `server/discover` before
  `initialize` without the 2026-07-28 `_meta` gets −32602, with it a `DiscoverResult`; an unknown
  method after `initialize` gets −32601 ("M2a facts" 3).
- **The recovery sentence.** `RECOVERY_SENTENCE` ("After an app restart, the connection resumes by
  itself.", 55 bytes) is one `macro_rules!` literal, `concat!`ed into `INSTRUCTIONS` (the
  `initialize` result) and into every tool description. `INSTRUCTIONS` adds the full guidance: a call
  running when the connection dropped returns "outcome unknown" — check with `list_jobs` or `get_job`
  before repeating it — and if the tools stay unavailable, start a new client session (ADR-027 B13
  amendment, item 8). The description caps are pinned at the measured lengths (`get_job` 1,170 of
  `< 1,200` and `list_jobs` 1,014 of `< 1,100` since the M4d retarget clause, `move_jobs` 789 of `< 800`, `create_job` 806 of `≤ 900` (651 before the `%docker` sentence, 793 before the ADR-029 G1 IRC forms), `wait_for_jobs` 527,
  `cancel_job` 521).
- **`get_grant`** returns `{"grant": <GrantView or null>}`, read by `commands::mcp::current_grant_core`
  in `spawn_blocking` with `DbState` locked for that one read. A failure is a tool error with its
  message.
- **The read tools** are registered by `read_tools.rs` (below, "The read tools") and `create_job` by
  `create_job_tool.rs` (below, "Registration"). `get_grant`'s router, theirs and `create_job`'s are
  one, which `#[tool_handler(router = self.tool_router)]` lists and calls (the macro's default,
  `Self::tool_router()`, would list `get_grant` alone). `INSTRUCTIONS` says the server gives read
  access and `create_job`, which spends compute only under a grant Anton made.
- **Every tool error's text is bounded** on its way out (`bound_errors`, in `call_tool`): `rmcp`
  answers arguments that do not deserialise with `failed to deserialize parameters:` and
  `serde_json`'s message, which quotes the input (an unknown field's name, a string given for a
  number); that message keeps its prefix and at most 200 bytes after it, and any error text is cut to
  600 bytes. `BUSY` and a successful result pass unchanged.

**The admission gate** (`gate.rs`). `TaskTracker::close` does not stop spawns ("M2a facts" 7), so the
refusal is the gate's: one mutex holds `open` across both the check and the tracked spawn, and `close`
takes the same mutex. Once `close` has returned, `spawn` refuses with `GateClosed` ("MCP is shutting
down"). Opening after a close starts a fresh tracker generation, and every closed generation is kept
until its tasks end; `wait_all` waits on all of them. A test hook sits between the check and the
spawn. Its one spawner is `create_job_call` (the `create_job` tool).

**The lifecycle** (`lifecycle.rs`). One owner, `McpLifecycle`, and **one lifecycle mutex** around
every transition: a tick step, `set_enabled` (its row write included), and the exit flow's
switch-off. A transition reads the row, asks the pure `decide`, and acts, all under one hold:

| observed | action |
|---|---|
| `exiting` | nothing |
| the row read failed | nothing, not even the status (retried on the next tick) |
| "on", serving | nothing |
| "on", a stop still running | nothing; the status says `stopping …` |
| "on", holder | `Start`: reconcile if this acquisition has not, then bind and serve |
| "on", not holder | `Acquire`: try the lock; taken → `Start`; held elsewhere → "another OrcaStudio instance holds the MCP lock" |
| "off", serving | `Stop` (the `flock` is kept) |
| "off", not serving | nothing |

- **The lock passes only on the holder's exit.** `mcp_enabled` is one shared row, so switching MCP off in
  either instance turns it off for both: the holder stops serving but keeps the `flock`, and a second
  instance stays a non-holder. A second instance takes the lock, and then the socket, only after the
  holder exits (measured live: 27 s after the first exited, one tick).
- **Acquisition.** Taking the lock begins one, and `reconcile_submitting_conn` runs once per
  acquisition, before the first bind. The acquisition counts as done only when it commits: a failure
  (`SQLITE_BUSY` from another instance) binds nothing, shows the reason, and the next tick retries.
  The reconciliation runs under `with_busy_timeout(RECONCILE_BUSY_TIMEOUT)`: it waits at most
  **250 ms** on another instance's write transaction (not `rusqlite`'s 5 s, "M2a facts" 6), because it
  holds `DbState` meanwhile and every synchronous UI command waits with it (decided by Anton). The
  connection's own timeout, read with `PRAGMA busy_timeout`, is restored by a drop guard on every
  path: success, error and panic.
- **Switch-on**: bind, `stat`, open the gate, start the accept loop.
- **Switch-off**, under the mutex: close the gate, shut the registry (every `closed` flag set), cancel
  the start's token (the accept loop and every service). Then a task on Tauri's runtime, outside the
  mutex: wait for the accept loop and every tracked task of every generation, unlink the socket this
  start bound (by inode), and mark the `StopHandle` complete. While a stop runs, "on" is a no-op.
- **Lock order.** lifecycle → gate, lifecycle → `DbState`, lifecycle → the status facts. Nothing takes
  the lifecycle mutex while holding one of those; handlers never take it.
- **`set_enabled(on)`** writes the row (its only writer: the generic `set_setting` refuses
  `mcp_enabled`) and runs one step at once. Once exit has begun it writes nothing and the status says
  `exiting`.
- **`McpStatus`** (`enabled`, `holds_lock`, `serving`, `stopping_tasks`, `connections`,
  `socket_path`, `reason`, `reads`) is advisory: `status()` takes the facts' leaf mutex (a clone,
  released at once), then `DbState` for the row, then the read ledger's leaf mutex, each alone; never
  the lifecycle mutex, and the gate's mutex only while a stop runs (a closed gate refuses at once, so
  no spawn holds it long). `enabled` is `None` when the row cannot be read; `stopping_tasks` is `None`
  when no stop runs.

**The read count** (`reads.rs`; ADR-027 M4 amendment, item 2).
- **What counts.** A call `call_tool` admits — after its permit is taken — to one of the seventeen read
  tools: `get_grant`, the fifteen read tools and `wait_for_jobs`. A call that then fails argument parsing
  still counts. A busy refusal, an unknown tool and the six write tools (`create_job`, `cancel_job`,
  `create_group`, `move_jobs`, `rename_group`, `move_group`; audited instead) do not. `TOOL_KINDS` has 23
  rows, the reads first (`READ_TOOL_COUNT` 17). One table, `TOOL_KINDS`, classifies every tool; a parity
  test pins it equal to the service's tool list.
- **Per connection**, `ReadCounts` in `ConnState`: a total and one counter per read tool, all atomics.
  Counting takes no lock on the call path.
- **The ledger** (`ReadLedger`) is the lifecycle's, outside the per-start `Registry`, behind one leaf
  mutex holding the live connections' handles and the folded total. A connection enters it at
  admission (right after `Registry::register`, before its service is spawned) and is folded after its
  `drain()`, when no permit can be taken and its counts are final. The fold (add to the folded total,
  remove the live entry) and the status snapshot take the same mutex, so each count is seen exactly
  once. Nothing else is locked while it is held, and no holder awaits.
- **`McpStatus.reads`** is `{ total, connections }`: the total since app start (folded + live), and one
  `{ id, state, reads, by_tool }` entry per live or closing connection. `state` is `"closing"` once the
  transport has closed (or MCP was switched off) while the connection still drains. The total survives
  a switch-off and switch-on and is lost when the process ends (decision 9).
- **This instance only.** An instance that does not serve counts nothing; the display (`readsLine`,
  `src/mcp/status.ts`) then says so and shows no 0 as a fact.

**The exit flow.** `on_exit_requested(executor, steps)` is what `ExitRequested` calls on the main
thread (through `wiring::exit_requested`), and it takes no mutex:
1. `exit_ready` set → `PassThrough` (the pure `pass_through`; a programmatic `app.exit()` re-enters
   `ExitRequested` with `prevent_exit` honoured, "M2a facts" 1);
2. else one `compare_exchange` on the terminal `exiting` flag: the winner hands the flow to the
   executor (`Started`), and any later request is `Absorbed`. The caller calls `prevent_exit` unless
   `PassThrough`.

The flow, off the caller's thread (`BlockingPool`: Tauri's blocking pool):
0. run `pause_queue`, which sets the local queue's terminal exit flag (`JobRunner::pause_for_exit`):
   nothing is claimed from here on, and a Resume click cannot clear it;
1. take the lifecycle mutex, switch off (or adopt a stop that began before exit), release it;
2. wait for **stop complete** (every generation ended, the unlink done);
3. run `terminate`, then `sidecar_stop`;
4. release the lock, set `exit_ready`, call `exit` — `exit_ready` **before** `exit`, so the
   `ExitRequested` that `exit` raises passes through (`lifecycle_tests::the_flows_own_exit_passes_through`).

Every step is injected (`ExitSteps`), so the tests drive it without a `RunEvent`.

**The tick** (`tick.rs`). `run_ticks` runs one step at once and then one per `Interval` (`Every(TICK)`,
30 s) until exit begins. A step that changes nothing is retried on the next tick: the driver never
gives up while the app runs. Setup starts it on the `mcp-tick` thread.

**The relay** (`relay.rs`, `relay_wire.rs`; ADR-027 decision 2 and the B13 amendment). `orcastudio
--mcp` carries newline-delimited JSON-RPC between stdin/stdout and the socket, and **keeps the
client's session across a lost socket**. It reads a line only as far as its `id` (the exact JSON
value, so `1` and `"1"` differ), its `method`, and whether it is a request, a notification or a
response. It holds no guard: no tool logic, no permission, nothing about jobs, and it never sends a
written request again — every check stays on the server.

- **Four invariants.** (I1) at most one response per client id; (I2) a request is either *held* (not
  one byte written) or *in flight* (its write started — it joins the set before the first byte), and
  an in-flight request is never sent again; (I3) the first line on a new connection is a request (a
  notification first closes a connection — measured), so a notification is written only after a
  request on that connection; (I4) stdout has one writer, the event loop, which writes whole lines.
- **One event loop.** A reader thread per stream (stdin, each connection) cuts lines and sends them
  to the loop over one channel; the loop owns all state and is the only writer to the socket and to
  stdout. A line from a connection already closed is dropped with it.
- **The loss.** Only the read side declares it (EOF or a read error). A write error shuts the write
  half (`Phase::Draining`) and the loop keeps reading until EOF, at most `DRAIN_AT_MOST` (5 s),
  forwarding every complete response; client requests meanwhile are held. A partial trailing line is
  discarded with a stderr note. On the loss the socket is closed **first**, then every request still
  in flight gets `OUTCOME_UNKNOWN` ("… The outcome of this call is unknown: check with list_jobs /
  get_job before repeating it.").
- **The gap.** `connect` is retried every `RETRY_EVERY` (500 ms), whatever the error. Requests are
  held in order, at most `HELD_AT_MOST` (4, the server's per-connection permits); a fifth gets
  `NOT_SENT` at once. Notifications are dropped (one stderr line each), except a
  `notifications/cancelled` naming a held request, which removes it with no response. A line that is
  not a message is answered locally: `-32700` (not JSON) or `-32600` (a batch, a bare value), id null.
- **Working, and the 60 s.** A connection is *working* once it has delivered a response. The
  `GIVE_UP_AFTER` window (60 s) opens at the first loss and resets only on a working connection, so a
  server that accepts and closes every time (`admit()` refusing, a dying instance) is a failed
  attempt, not a reset. Once connected and idle with nothing to replay (a stateless client that never
  sent `server/discover`), the window pauses and stays paused — a request sent later does not resume
  it — until the next EOF, where it resumes with the time it had already run, or a working connection
  resets it.
- **The handshake mode.** *Legacy* starts when an `initialize` forwarded on a live connection gets a
  success reply: that request and the version the server agreed are kept, and whether
  `notifications/initialized` followed it. Otherwise *stateless* (Claude Code 2.1.318, measured): the
  client's last `server/discover` is kept.
- **On reconnect.** The kept handshake goes first, held requests or not, with the relay's own id
  (`relay-replay-<n>`) and its reply swallowed; that reply makes the connection working at once, even
  when a held request is a long `wait_for_jobs` (B13 item 13). Legacy: the kept `initialize`, then
  `notifications/initialized` (if it was sent), then the held requests. Stateless: the kept
  `server/discover`, then the held requests in order; with no kept `server/discover`, the held
  requests go at once. A replay that errors or does not answer within `REPLAY_TIMEOUT` (10 s) closes
  the connection — a failed attempt — and the held requests stay held (none was written). A held
  `create_job` sent after a reconnect is a new call, made once, and the new server runs every check
  on it.
- **The answers it writes itself.** For a `tools/call`, a tool error result built as `BUSY` is
  (`CallToolResult::error`), `resultType: "complete"` kept for protocol `2026-07-28` and later (the
  request's `_meta` version, else the version agreed at `initialize`) and stripped before, by the same
  `rmcp` calls the server's handler makes; for any other method a JSON-RPC error `-32000`. A test
  compares it with the server's real `BUSY` reply in both modes.
- **Giving up.** Without a working connection for 60 s: the connection (if any) is closed, in-flight
  requests get `OUTCOME_UNKNOWN`, held ones `NOT_SENT` ("Not sent: … Nothing was done; try again
  later."), stderr gets `NOT_RUNNING`, and the relay exits 1 (`GaveUp`).
- **Unchanged.** stdin EOF closes the socket and exits 0, also in the gap (`ClientClosed`). The first
  `connect` at start-up fails fast: exactly `NOT_RUNNING` and a newline on stderr, exit 2
  (`NotRunning`). stderr carries at most one line per loss (`LOST`), per working reconnect
  (`RECONNECTED`), per give-up and per dropped message — never one per attempt; stdout carries the
  server's lines and the relay's own answers only.
- **Tests.** `relay_tests.rs` runs `relay_with` over an injected connector (each connection a
  `UnixStream::pair`, the test holding the server end) and an injected clock the test advances, so the
  60 s, the 5 s drain and the retries run without waiting; `relay_wire_tests.rs` the pure reading and
  writing; `server_tests::the_relays_tool_error_has_the_shape_of_the_real_busy_reply_in_both_modes`
  the comparison with the real server; `tests/mcp_relay_bin.rs` the built binary. Each test counts
  responses per id; the negative controls are in the B13 log entry (2026-12-13).
- **Open (the live gate, B13 item 11).** Whether Claude Code shows the model a `-32000` error's text,
  whether it sends `notifications/cancelled` on its own timeout, whether a respawned stateless client
  sends `server/discover` again, and what it does with a response to a request it cancelled.

### The wiring (`wiring.rs`)

**Setup** (`lib.rs`, right after `DbState` is managed): `app_lifecycle(app, &data_dir)` builds the one
`McpLifecycle` over `LifecycleEnv::production` — this user's paths, the real reconciliation,
`SO_PEERCRED`, and `HostPaths::production(data_dir)` (the real `/proc/meminfo` and the data dir
`JobRunner` is built over, for `memory_estimate` and `create_job`) and the write tools' app seams
(`app_write_seams`, above) — with `ManagedDb`, a `DbSource` that reaches the managed `DbState` through
the app handle. It is managed as
`Arc<McpLifecycle>`, and `start_ticks` starts the `mcp-tick` thread, whose first step runs at once, so
a switch left on serves from app start. A path refusal (`sun_path`) or no base dir never fails setup:
it stays in the environment and becomes the status reason once the switch is on.

**The commands.** `mcp_status()` and `mcp_set_enabled(on)` are `async` and run their work through
`spawn_blocking` (as `test_server_profile`), so the GTK main thread never takes the lifecycle mutex or
waits on a reconciliation, a bind or the row write. Both return `McpStatus`; an unmanaged lifecycle is
`AppError::Internal`.

**`ExitRequested`** is the hand-off and nothing else: `wiring::exit_requested(app)` builds the four
steps (the queue pause, `terminate_on_exit`, the sidecar stop, `app.exit(0)`), asks
`on_exit_requested(&BlockingPool, steps)`, and returns `prevents_exit(decision)` — true exactly when
the decision is not `PassThrough` — and `lib.rs` calls `api.prevent_exit()` on it. So the order is the
flow's: queue paused → MCP wait → `terminate_on_exit` → sidecar stop → lock release → `exit_ready` →
`app.exit(0)`, all off the main thread, each step once; the flow's own `app.exit(0)` comes back as an
`ExitRequested` that passes through. With MCP never switched on (no lock, no start) the same flow
runs: its stop has nothing to wait for, so the kill, the sidecar stop and `exit` follow at once.

**The queue pause** (`JobRunner::pause_for_exit`, decided by Anton) comes first because the job
`terminate_on_exit` kills frees its slot, and its drive thread's `try_start_next` would otherwise start
the next queued ORCA job during the kill's 2 s grace; that mpirun would outlive the app, since the
SIGKILL sweep matches only the old job dir. It sets a **separate, terminal exit flag**
(`JobRunner.exiting`, ADR-027 M3 amendment, item 4), not the user's `paused`: the claim
(`JobRunner::claim_next`) refuses while either is set, under the `running` lock, and Resume
(`set_paused(false)` → `set_user_paused`) clears only `paused`. So a Resume click during the exit wait
(the window can stay open up to the backstop's 60 s) starts nothing. A `create_job` step B refuses
once exit has begun (above, "Step B"), and a job a local step B queued just before claims no slot. `terminate_on_exit` is safe off the
main thread: it touches managed state, the `JobRunner`'s `running` mutex, signals, `/proc` and sleeps,
and no window, GTK or event.

**Nothing can leave the app un-exitable.** Each step runs under `catch_unwind` (`guarded_steps`), so a
panicking step is reported on stderr and the steps after it still run. When the flow starts, a
backstop thread (`backstop` over `run_backstop`, `BackstopTimings::PRODUCTION`) waits for the `exit`
step and ends the process in every case where it is still running:
- `exit` not reached within `EXIT_FLOW_DEADLINE` (60 s; the M2a flow takes the kill's ≤14 s) →
  `Hung`, or the flow ended without reaching it (its steps dropped) → `Died`: the backstop first runs
  its own steps (`backstop_steps`: the queue pause — idempotent, and in `Died` the flow's may never
  have run — then the kill, then the sidecar stop) for at most `BACKSTOP_STEPS_DEADLINE` (20 s);
- `exit` reached but the process still alive `EXIT_GRACE` (10 s) later → `StillAlive` (the flow has
  run the kill and the sidecar stop already).

The end is `hard_end`: one stderr line, then `libc::_exit(1)`, which skips atexit handlers that could
deadlock against the GTK/WebKit loop. It is injected, so the tests record it instead. A hard end is a
crash in the reconciliation's terms: the next holder's `reconcile_submitting_conn` refunds a job still a
`draft` at `submitting`, and only clears the flag of one that left `draft`. **The 60 s is kept against a
remote step B** (decided by Anton, ADR-027 M3 amendment, item 1): a remote step B's worst case is 300 s
+ ⌊bytes / 256 KiB⌋ s and is not bounded at all once the per-host permit waits count, but a forced end
never refunds a job any ssh call reached — `persist_submit` commits `queued` before any ssh, and step B
refuses before `persist_submit` once exit has begun.

**`orcastudio --mcp`.** `main.rs` asks `is_mcp_relay(args_os().nth(1))` before `run()` — so the relay
opens no window, initialises no GTK, and prints nothing — and exits with `relay_main()`'s code: the
`RelayEnd` code over the process's stdin/stdout/stderr and `resolve_for_this_user()`'s socket, or 2
with one stderr line (`orcastudio --mcp: <the refusal>`) when the path is refused. The argument is
compared as an `OsStr`, so a non-UTF-8 argument cannot panic `args()`.

**Settings → MCP** (`src/mcp/Mcp*.tsx`, `modules/frontend.md`): the switch, decision 9's data line, the
status line and the read count from `McpStatus` (re-read on mount, after a toggle and every 5 s), the
grant card and editor over `mcp_get_grant`/`mcp_create_grant`/`mcp_revoke_grant`/`mcp_level_from_job`,
"Cancel Claude's jobs" over `mcp_claude_jobs_summary`/`mcp_cancel_claude_jobs`, and the audit table over
`mcp_list_audit`/`mcp_audit_row`. The card re-reads the grant on the 5 s poll and on `job:status`; Create
and Revoke read it afresh at the click.

## The read tools (`tools/`, M2b)

The ten read tools of decision 7 (M2 amendment, items 1, 7 and 8) and the W1-M amendment's four. Each core in `tools/` is a function
over a `&Connection`; `memory_estimate` takes `&DbState` because the cores it reuses lock it
themselves, and `read_output` splits into a DB read (`output_path`) and a file read without the lock
(`read_output_at`). A refusal is `ToolError::Refused` (or `Measure`) with the reason in words; an
unknown id is a refusal, not an app error. `server/read_tools.rs` registers each core in the server
(below, "Registration").

**Units (rule #11).** Every number names its unit in its field: `_eh`, `_ang`, `_deg`, `_cm1`,
`_km_mol`, `_kcal_mol`, `_k`, `_s`, `_mib`, `_kib`, `_bytes`; a count ends in `_count` and an index in `_index` or
`_indices`. A time ends in `_utc` and is UTC; it is on the laptop's clock (SQLite's `datetime('now')`)
**unless it is a `run_*` time whose `run_clock` is `"server"`** (ADR-024 o28: the job's real run,
both ends on the server's clock, which is not the laptop's and drifts).
`test_support::unitless_numeric_keys` walks a serialised result and lists every numeric key without
a suffix; the `get_results`, job and `measure` tests require it empty.

**Size (item 7).** The client spills a result over 50,000 characters to a file (M0, measured on
ASCII text only). Each core's caps (the table below) are sized so that its largest tested result
stays under **40,000 UTF-8 bytes**, and the result says when it pages or cuts. The guarantee is
the post-condition, not the caps: every core checks its serialised result (`within_cap`), and a
result over 40,000 bytes is `TooLarge`, never served. **The unit is the byte** because what the client counts for
non-ASCII text is unmeasured; a UTF-8 byte count is at least every candidate (characters, UTF-16
units), so it is the conservative bound. Every field budget below is in serialised bytes too:
`clip` counts each character as it serialises (`\u00XX` is 6 bytes), so a field full of control
characters is cut, not refused. A Cyrillic title therefore keeps about half as many characters as an
ASCII one. **Field budgets stay in UTF-8 bytes** (decided by Anton, 2026-11-20).

**Refusals** quote caller input cut to 200 bytes (`echo`), and every refusal message is cut to 600
bytes (`ToolError::refused`), including a reused reader's error that quotes the input. One exception is
not a refusal message: a refused `get_profile` is a **result** carrying the refusal list (each entry's
`problem` cut to 600, each id echoed, the list cut at an entry boundary under the result cap; the
`get_profile` section below). A source
reference (`get_geometry`, `measure`) longer than 200 bytes is refused before it is read, because the
resolver's messages quote it whole; so no refusal quotes more than 200 bytes of one input.

| tool | caps (all stated in the result) |
|---|---|
| `list_jobs` | page 20 by default, at most 40; title cut to 120 bytes, error excerpt to 240, `source_ref` and `source_note` to 80 each (a cut value ends in `…`); `run_s` null above 9,999,999; worst page 39,906 bytes; `total_count`, `next_offset` |
| `get_job` | header cut to 6,000, error to 4,000; at most 20 MCP reasons of 400 (`mcp_reasons_note` counts the rest); `source_ref` served whole (bounded at 2,100 serialised bytes, past any valid ref), `source_note` to 500; `run_s` null above 9,999,999 |
| `get_results` | at most 20 imaginary modes (with their `imaginary_mode_indices`), 200 scan points, 100 MEP points, 10 warnings of 300; each list beside its full count |
| `get_geometry` | refused above 600 atoms, with a pointer to `measure` |
| `read_output` | tail: last 256 KiB of the file, 100 lines by default, at most 400, each cut to 400 bytes, stopped at 36,000 bytes of line text; search: 20 matches by default, at most 50, context at most 3 lines, stopped at 36,000 bytes, `next_offset`; query at most 200 characters |
| `search_manual` | 10 hits by default, at most 20; snippet 400, title/file/anchor 160, at most 6 breadcrumb entries of 80; query at most 500 |
| `list_run_targets` | at most 50 profiles (newest first), names cut to 120 |
| `list_groups` | page 50 by default, at most 50 (a larger `limit` is clamped, and `limit` says so); names cut to 120, paths to 360 serialised bytes; the filters apply before paging |
| `compare_geometry` | at most 600 **compared** atoms (a larger source compares through `atoms`); each changed-pair list at most 50, with its `_count` |
| `get_mode` | the source refused above 600 atoms; at most 100 per-atom shares, 20 groups; the vector at 6 decimals on request |
| `list_molecules` | 50 by default, at most 80; names cut to 120, formulas to 32 |
| `get_goat_ensemble` | 200 members by default and at most; method level cut to 120; no coordinates |
| `get_profile` | ADR-032 §1 limits (2–40 points, 1–8 members, `count` 1–4, labels 1–80 characters); each distinct job listed once; titles cut to 60 serialised bytes (`title_truncated`); over the cap → a `TooLarge` tool error with the size, never cut (measured with `refused: null`: 40 points × 3 members, 42 jobs, 80-character ASCII labels = 37,866 bytes, served; the same with 4-byte labels = 66,741, and 40 × 8 distinct jobs = 133,906, `TooLarge`); a refusal list: whole entries (≤ 2,400 bytes each) while the served envelope stays ≤ 40,000, `refusals_truncated` and the full `refusal_count` |
| `memory_estimate` | fixed shape; header at most 20,000 characters |

**`list_jobs`** is a filtered, paged query over `Job::COLUMNS` / `Job::from_row` (`status`, `origin`,
`group_id`; all given must match), newest first (`created_at DESC, id DESC`). A filter value outside
its set is refused with the set. Paging is by offset: a job created between two calls can repeat a
row, and a deleted one can skip one. `energy_eh` is `jobs.energy` (Eh: the parsed
`final_energy_eh`, or the tail regex's estimate while unparsed). Each row's `title` and
`error_excerpt`, `source_ref` and `source_note` pass the field-level tripwire below, checked on the whole
text before the excerpt is cut, and `withheld_fields` names any replaced.

**The lineage fields** (both job tools; ADR-031 L5, ADR-027 amendment 2). `source_ref` is the job's
canonical lineage ref (`jobs.source_ref`: `job:<id>`, `job:<id>/scan:<k>`, `…/neb:<k|ts>`,
`…/goat:<k>`, `…/mode:<k>:<±δ>`, `molecule:<id>`, `smiles:<…>`), set only when the job's coordinates
were checked equal to the source's (Recorded). `source_note` is why a claimed source was not recorded
(Unrecorded), at most 500 bytes stored. A row holds a ref **or** a note, never both (the v27 CHECKs),
and a job with neither (None: New Job, older jobs, file imports) reads both `null`; the keys are
always served. `source_job_id` is not served. Each field passes `guard.opt` (the same rule-#9 field
guard as `title`, `Field::Text`, checked whole before any cut; `withheld_fields` names it) and is then
`clip`ped to a serialised-byte budget. The budgets differ per tool because of the page cap:
`list_jobs` serves a ref and a note to **80** bytes (`SOURCE_REF_LIST_BYTES`,
`SOURCE_NOTE_LIST_BYTES`), because the largest page with neither (and `run_s` null) is 36,666 of the
40,000 bytes (`RESULT_CAP_BYTES`; the worst row: status `cancelling`, a title of exactly 120 bytes and
an error of exactly 240 so neither is flagged cut, a 24-character energy — the longest an `f64`
serialises to) and 40 rows with an 80-byte note or ref and a 7-digit `run_s` measure **39,906**, a
margin of 94 bytes (no `*_truncated` flag fits in it; pinned by
`the_largest_list_jobs_page_with_lineage_fits_under_the_cap`). **`get_job` serves the ref
whole** (decided by Anton, 2026-12-11): `SOURCE_REF_VIEW_BYTES` is 2,100, past the 2,007 serialised
bytes of the longest valid ref (a 1,000-character SMILES, `"` and `\` two bytes each; the `smiles:`
prefix is not escaped), so it only bounds a tampered column; the note is cut to 500, the column's maximum. A value cut in `list_jobs` ends in `…`
and a cut ref no longer parses as a ref; both job descriptions say so and say `get_job` gives the full
ref. The guard does not touch a ref (a single
token, never a label followed by three numbers) or the app's own note shapes (`atom 3 lies 1.234e-3 Å
from its source`, `3 atoms, source 5`, …); a field with a coordinate row on its own line (a tampered
row) reads `withheld: coordinate-like content (rule #9)`. In `get_job` the whole-view backstop covers
the two fields as it covers every string. The guard runs **before** the clip: a coordinate row that
straddles the 80-byte cut is withheld whole, never served as its first bytes
(`the_list_guard_runs_before_the_clip`).

**The run times** (ADR-024 o28 item 6). `get_job` serves `run_started_at_utc`, `run_ended_at_utc`,
`run_clock` (`"laptop"` | `"server"` | null) and `run_s`; `list_jobs` rows serve `run_s` only. They are
`jobs.run_started_at` / `run_ended_at` / `run_clock` (`modules/tauri-core.md` "Run times"): the job's
real run, both ends on the host `run_clock` names, set only once the job is terminal — all null with no
pair, a start alone when the end is unknown or withheld. `run_s` is `end − start` in whole seconds
(`run_times::run_s_conn`), null unless both ends are known and null above 9,999,999 (`RUN_S_SHOWN_MAX`:
a bogus epoch on a job with no `TOTAL RUN TIME` cross-check cannot push a page over its cap). It is
not `wall_time_s` (ORCA's own `TOTAL RUN TIME`, absent for a failed ORCA): `run_s` is the wrapper's
start to exit on one clock. The keys are always served. Both descriptions say it: `GET_JOB` "run_started_at_utc
/ run_ended_at_utc / run_s are the job's real run, both ends on the clock named by run_clock (laptop or
server); never subtract them from any other time.", `LIST_JOBS` "run_s: the real run time in seconds
(start to exit on one clock)." (`the_job_descriptions_say_what_the_run_times_are`, `the_job_tools_serve_the_run_times`,
and the `_s` suffix in `job_tool_numbers_carry_their_units`).

**The automatic-retry links** (ADR-024 o29 item 7). `get_job` serves `retry_of` — the id of the job
this one automatically retries, while that job exists — and `retried_as` — the id of its automatic
retry, one probe on the `jobs_one_retry` index — both read by `commands::jobs::retry_links_conn` (the
job detail's `read_retry_links` reads the same, with titles); each null otherwise, and null for a link whose job is
gone (`jobs.retry_of_job_id` has no FK). The keys are always served. `GET_JOB` says "retry_of /
retried_as: automatic-retry links, else null." (57 bytes with its trailing space; the description is
1,089 bytes under its 1,100 cap, pinned by `get_job_describes_the_retry_links`). `list_jobs` is not
extended (its page margin is 94 B): a retry is its own row there. `wait_for_jobs` is unchanged — it
reports the `lost` change, and that job's `get_job` already carries `retried_as` (the retry is created
in the Lost write's transaction), so an agent never sees a window to resubmit by hand. Tests:
`get_job_links_a_lost_job_and_its_automatic_retry`, `the_largest_get_job_with_retry_links_fits_under_the_cap`.

**The two target fields** (both job tools; ADR-027 M4c amendment, item 5; M4d amendment, item 5).
`requested_target` is the stored `jobs.mcp_target`: where the job will run, `local` or a profile id —
Claude's request unless Anton retargeted the draft, in which case a `retarget` reason names the
original; null for a job Claude did not create, or an MCP job created before targets were stored (which
cannot be run).
`target_profile_id` is `jobs.backend_id`, which only a remote submit writes: the profile the job was
submitted to; null means not submitted, or ran on this machine (`get_job`'s `remote_host` tells them
apart). So an unsubmitted uni draft reads `requested_target = "uni-id"`, `target_profile_id = null`.
`JobSummary` and `JobView` derive only `Serialize`, so their Rust doc comments never reach the client:
both meanings are written into the tool descriptions `LIST_JOBS` and `GET_JOB`
(`server/read_tools.rs`, from the shared `requested_target_meaning!` and `target_profile_id_meaning!`
macros), under the caps the two job tools keep — 1,200 bytes for `get_job` and 1,100 for `list_jobs` (ADR-024
o28, raised by the ADR-027 M4d amendment for the retarget clause; the other tools keep 700, `move_jobs` 800 and
`create_job` 900); `the_job_descriptions_say_what_each_null_target_means` pins both meanings in both,
`the_job_descriptions_say_anton_may_retarget` the retarget clause inside the `requested_target` meaning
(`ctl:desc_retarget`), and `the_job_tools_caps_are_the_amendments` the two caps (`ctl:desc_caps`). The
measured lengths are `get_job` 1,170 and `list_jobs` 1,014 bytes (`GET_JOB_LEN`, `LIST_JOBS_LEN`). `list_jobs` has no `remote_host`, so its description points at `get_job`'s.

**`get_job`** builds its projection field by field; no field carries `input_content` or the scene
(ADR-014 invariant 1). **Its header is built, never filtered** (decided by Anton after two verifier
FAILs on filtering raw text, M2b; ADR-027's M2 amendment, item 8). `header_view::reconstruct` takes
the input with its main `* xyz` block and the app's `%maxcore` blanked (`header_of_input_in_place`,
so line numbers are the input's), parses it with M1a's `parse_header`, and emits only parsed parts:

| construct | shown as |
|---|---|
| a `!` line | `! ` and its parsed keyword tokens; each **numeric-looking** token becomes `[value not shown]`: a token that starts with a digit, sign or `.` and holds only digits, signs, `.`, `e`/`E`/`d`/`D`, `,`, `;` (`is_numeric_token`), or a token that holds a decimal number anywhere, `\d*\.\d+` (`has_decimal_number`: `(0.000000,0.000000,0.117790)`, `x=0.117790`). Method, basis and job type stay (`D3`, `def2-SVP`, `6-31G*`, `PAL8` hold no decimal number) |
| the app's `%maxcore N` | from the strict reader (`memory::read_maxcore`), at its line |
| an allowlisted key with an admitted value (`allowlist::value_rule`: `%geom Calc_Hess`, `MaxIter`; `%cpcm smd`, `SMDsolvent`) | the key and the value |
| an allowlisted key with another value | the key, `# value not shown` |
| a key on the **display-only list** (`DISPLAY_INTEGER_KEYS`: `%pal nprocs`, `%scf MaxIter`, `%neb NImages`, `%geom Recalc_Hess`) with exactly one value of 1–9 digits | the key and the value; any other value: `# value not shown` |
| a `%geom Constraints` entry `{T i … [v] [C]}` (T = B/A/D/C with its index count, ASCII-digit indices, an optional plain number, an optional `C`) | re-emitted from its parsed parts, the value as written |
| any other key, in any block | its name only (an identifier), `# values not shown` |
| any other entry or sub-block (`Scan`, a `%docker` `GRIDCENTERATOMS` or `BIAS` list, …) | `# a <name> sub-block at line N, values not shown`, a name-only marker with its line; no list value, and no `{`, reaches the output |
| `%coords`, `%pointcharges`, a block holding a nested `%` opener, a `*` line | a marker naming the kind and the line |
| a `$…` line (a second job) | a marker; nothing after it is read |
| a line the parser refuses | a marker with the parser's reason kind and the line (a run of lines with one reason is one marker), never the line |

The display-only list is **separate from M1a's SUBMITTED allowlist**, which is unchanged: showing a
value admits nothing (Anton, round 4). The constraint entries are shown although M1a's allowlist
admits only `{C n C}`: they are indices, a type letter, an optional target and `C`, never a
coordinate (Anton). An app-built constrained Opt (`! B3LYP D3BJ def2-SVP Opt`, `%maxcore 2000`,
`%pal nprocs 8 end`, a `%geom Constraints` block) gives:

```
! B3LYP D3BJ def2-SVP Opt
%maxcore 2000
%pal
  nprocs 8
end
%geom
  Constraints
    {B 0 1 1.234 C}
    {A 0 1 2 C}
    {D 0 1 2 3 90.0 C}
  end
end
```

**Known limitation.** The shared grammar knows only `Constraints` and `Scan` as `%geom` sub-blocks (and
`GRIDCENTERATOMS` and `BIAS` as `%docker` ones),
so `TS_Mode {B 0 1} end` closes `%geom` at that `end`: `TS_Mode` is named without its value and the
later `end` becomes a refused-line marker. Safe, but the rest of that `%geom` is shown as markers.
M1a's grammar is not changed for display.

The main block is never shown: `atom_count` is its rows, and charge and multiplicity come from the
strict locator with their source ("the `* xyz` line of job <id>'s input"). **Every error the view
builds is a kind and a line, never source text** — the header's, the charge and multiplicity's, and
a coordinate row's — fixed at the source: `read_coordinate_block` returns
`CoordinateBlockError` (`line N: a coordinate row is not an element and three numbers`, …),
`header_of_input` returns `HeaderOfInputError`, and `charge_mult.error` is
`ChargeMultError::kind_and_line` (its `Display` quotes the line and is not used here); each is cut
to 200 bytes. The job's `error` field is not built by the view: it is ORCA's stored text, served
under the tripwire below.

**The rule-#9 tripwire works per field** (Anton, round 4). Every text field (`title`, `header`,
`header_withheld`, `charge_mult.source`/`error`, `notices`, each MCP reason's `row` and `message`,
`mcp_reasons_note`, `error`, `remote_host`, `source_ref`, `source_note`) is checked whole, before any cut. A field holding a
coordinate-like row is replaced by `"withheld: coordinate-like content (rule #9)"`, named in
`withheld_fields`, and the rest of the view is served. A failed job's stored `error` is a line with
the exit code plus the tail of its stderr when stderr is non-empty, else the last 20 lines of
`output.out` (`local_backend::detect_completion`). It is served unless it holds a
coordinate-like row, for example an echoed `|  4> * xyz 0 1`; ORCA's `***` banners alone do not
withhold it (Anton, round 5). A **coordinate-like row** (`header_view::coordinate_row`) is either:
- a geometry line. In text fields (`Field::Text`) this is only a real geometry opener: `* xyz`,
  `* int`, `* gzmt` or `* xyzfile`, in any case and with any spacing (`*xyz`), also after ORCA's
  input-echo prefix (`|  4> * xyz 0 1`). In the built header (`Field::Header`) it is any line
  starting with `*`;
- or an element-or-label token (a **label**: a token with a letter that is not a number: `O`, `O(1)`,
  `H:`, `geometry:`) followed by at least three finite **numbers** (tokens that parse as finite
  floats) **at any position on the line**, a lone `:` token skipped.
ORCA's input echo `|  6> C     4.10220628   -0.56008055    0.58413357` (measured in a real
`output.out`) matches; SCF iteration rows (numbers only) do not. A line starting with `{` (a
constraint entry) or holding `=` (a scan or parameter definition) is skipped **in the built header
only** (`Field::Header`); titles, errors and reasons skip nothing (`Field::Text`). Behind the
guards, `jobs::tripwire` walks the serialised view with the same detector and refuses it if a row
escaped every guard. ID fields (`id`, `group_id`, `target_profile_id`, `requested_target`,
`grant_id`) and timestamps are not guarded individually: in `get_job` a coordinate-like ID field
trips the backstop, which refuses the whole view. `list_jobs` guards each row's `title`,
`error_excerpt`, `source_ref` and `source_note` and has **no** backstop; its ID fields (`id`, `group_id`, `target_profile_id`,
`requested_target`) are v4 UUIDs the app mints (`Uuid::new_v4` in `create_job_conn`, the group and
profile commands) or the literal `local`, and its timestamps are SQLite's.

**Notices** are the job's pending states in words: a cancel requested or sent, a submit waiting for
the server's slot, Claude submitting it.

**`get_results`** summarises `read_job_results` with no per-atom array: `final_energy_eh`,
`converged` and beside it `earlier_not_converged` (an earlier optimization in the same output did not
converge; `null` when not checked), `atom_count`, the imaginary modes (`imaginary_freqs_cm1` most negative first, their
`imaginary_ir_km_mol`, the parser's `imaginary_count`, a warning if the two disagree), the
thermochemistry (`ThermoJson`, every field already suffixed), the scan profile and the NEB summary
(`relative_energy_eh` along `distance_ang`; three barriers named by their zero — `final_barrier_eh`
from image 0, `barrier_forward_from_min_eh` from the lowest image before the highest,
`barrier_reverse_from_min_eh` from the lowest image after it; the last two `null` on pre-v7 rows). A scan coordinate is `coordinate_ang` or
`coordinate_deg` by the stored `coordinate_unit` literal (`Å`/`°`); any other unit gives no
coordinate and a warning. No results: `parsed: false` with the reason.

**`get_geometry` and `measure`** read a DB source through `resolve_db_conn` (`job:`, its `scan:`,
`neb:`, `goat:` frames, `molecule:`). A `smiles:` reference is refused (the read tools do not call
the sidecar), and so is a job-derived source whose job has not ended in success. `get_geometry` gives
xyz text (`xyz_ang`, 8 decimals) with charge, multiplicity and their source; its post-condition reads
the text back with the app's xyz reader (same elements in order, within 1e-8 Å).

`measure` takes 2, 3 or 4 0-based indices (distance, angle with the middle index as the vertex,
dihedral) and answers `distance_ang`, `angle_deg` (`[0, 180]`) or `dihedral_deg` (`[0, 360)`), in
ASE's convention. Distance and angle are `xtb::distance` and `xtb::angle`. **The dihedral is not
`xtb::dihedral`**, which gives 360° − ASE's value; it is `ase_dihedral`, a line-for-line port of ASE's
`get_dihedrals` (as `measure.ts` has). The ASE cross-check uses the butane fixtures of
`sidecar/tests/test_geometry.py`, whose values are recorded in
[mcp-transport-probe.md](../architecture/mcp-transport-probe.md), "M2b facts". It refuses, never
panics and never returns a number, for:
- a count other than 2–4, an index out of range, a repeated index, a non-finite coordinate;
- coincident atoms in a distance (closer than `COINCIDENT_ANG` = 1e-6 Å, the app's coordinate
  round-trip tolerance);
- a zero-length arm in an angle (an end atom within 1e-6 Å of the vertex);
- a zero axis in a dihedral (within 1e-6 Å), or a collinear inner triple: `|sin θ|` at either middle
  atom below `COLLINEAR_SIN` = 1e-6 (θ within about 5.7e-5° of 0° or 180°), or an arm under 1e-6 Å.
  Stricter than `measure.ts` (1e-9) and ASE (exact zero): at 1e-6 the projection that sets the
  dihedral's direction is about the size of the app's coordinate tolerance. Both tolerances are
  accepted by Anton (2026-11-20). So in a narrow band (`|sin θ|` between 1e-9 and 1e-6, or a pair
  between 1e-12 and 1e-6 Å apart) the scene's panel shows a number where MCP refuses.

A value outside its range after these checks is `OutOfRange`, an internal error, never served.

**Lock span.** For a `scan:`, `neb:`, `goat:` or `irc:F|B` source, `resolve_db_conn` reads files in the
job directory (`read_scan_geometries`, `read_neb_geometries`, `read_ensemble_text`, the IRC trajectory)
on the caller's connection, so `get_geometry` and `measure` hold `DbState` across those bounded,
size-capped reads (and across the stored-results read of an `irc:F|B` end's detail),
as the existing commands that read them do. That is allowed (only an `.await` under the lock is
forbidden), and it stays inside the tool's one blocking task.

**`read_output`** never reads the whole `output.out` (rule #5). The tail reads at most the last
256 KiB through `local_backend::read_tail_window`, the core `read_tail_lines` (the log console's
reader) also goes through, and reports `file_bytes`, `window_start_byte` and `read_bytes`. The
rule-#5 gate checks `read_bytes` (what was actually read), not only the reported offset. The search streams the
file through `output_search::search_output`, which counts every match and keeps a window of at most
500 starting at the page's `offset` (`SearchOptions.skip`; the UI sends none, the first 500), so a match
past the 500th is reachable. `kept_match_count` is the matches kept from `offset` on, and `next_offset`
is present iff a match follows the page.
A regular expression that does not compile is checked first (`check_regex`) and refused with the
pattern through `echo` (at most 200 bytes, though the query bound counts 200 *characters*) and the
`regex` error's kind ("unclosed group"); `search_output`'s own message, which quotes the whole
pattern, is not passed on.

**`search_manual`** keeps each hit's section id (`section_id`, the `manual_sections` row) and turns
the index's private-use match marks into `«` `»`. `bm25_score` is dimensionless; lower is better.

**`list_run_targets`** lists this machine (`"local"`) and each profile with `is_run_target` and its
reason (`RunTargetStatus::of`), the window and `window_state`: `no_window`, `inside`, `outside` or
`unreadable`. The pure `window_state(window, now_min)` is inside from the start minute **included**
to the end minute **excluded**, wrapping midnight when the end is before the start (`22:00-08:00`
holds 23:00 and 07:59, not 08:00). Production reads `now` from SQLite's
`datetime('now','localtime')`, the measured route to the laptop's local time. `reachability` is
`"unknown"` for every profile (no per-profile contact exists in Stage 1) and `"this_machine"` for
local.

**`memory_estimate`** estimates the header **with the app's `%maxcore`** (`mcp_maxcore`, inserted by
`apply_maxcore`, the assembly's route), checks it with `memory_estimate_with`, and gives the
classifier's verdict (`verdict_of`). A header with its own `%maxcore` is refused: the app sets it.
`app_maxcore` is `{ mib, source, clamped }`; for a header with `%pal`/`PALn` its `mib` is the
mask-count P, not one fitted to the header's ranks (ADR-024 o27.13.1).

**`list_groups`** pages `list_groups_conn` (`created_at, id`) through `group_tree` (B7 amendment,
item 10):
- **Per group**, besides `id`, `name`, `parent_id` and `created_at_utc`: `project_id` (the root of its
  chain; a project's own id), `path` (the names root → group joined by `" › "`, `formatGroupPath`'s
  separator, cut by `clip` to 360 serialised bytes — root first, so a cut keeps the project, and `name`
  still carries the leaf) and `path_truncated`.
- **The walk** runs over the one read, bounded by the group count. A dangling parent or a cycle anywhere
  refuses the call ("group hierarchy is corrupt", an internal error naming the group) rather than serve a
  wrong path. The TS `pathFrom` treats a dangling parent as a root: a deliberate divergence on corrupt
  data only (FK enforcement is on).
- **Filters**, ANDed before paging, so `total_count` counts the matches: `name_contains` and
  `name_equals` (below), `project` (1–64 bytes; a project's id; an id that is not a project is refused
  naming its project, an unknown one is refused), and `path_contains` (at most 200 characters; F3, the
  picker's rule — a port of `matchesPathQuery`: whitespace tokens, each a substring of a segment after
  NFKC + lower case, segment indices non-decreasing, greedy; an empty query matches everything). Parity
  with the TS is claimed on `destination.test.ts`' fixtures only (`group_tree_tests`): the WebView's ICU
  and `unicode-normalization` may differ in Unicode version, and the whitespace sets differ (measured
  with `node` and `rustc`): JS `\s` splits on U+FEFF and Rust's `split_whitespace` does not; Rust splits
  on U+0085 (NEL) and JS `\s` does not.
- **The page is 50** (`GROUPS_MAX`): a row with its 360-byte path is ≈ 735 bytes, so 100 rows would be
  ≈ 73 KB, over the cap. `the_largest_list_groups_page_fits_under_the_cap` serves 300 leaves under a
  depth-10 chain of 5,000-control-character names (every path at its cut) and measures 100 rows at
  72,671 bytes.

### The W1-M reads (ADR-027 W1-M amendment)

`compare_geometry`, `get_mode`, `list_molecules` and `get_goat_ensemble` are registered in
`read_tools.rs` and take the read slots of `TOOL_KINDS` (seventeen reads with ADR-032's `get_profile`; twenty-three tools with the B7 writes); `get_results`,
`read_output`, `get_grant`, `list_groups`, `create_job.target` and `memory_estimate.target` are the
changed rows. Every result passes `within_cap` in its core and `served_text` at the boundary; the
end-to-end tests read each at its cap with 36-byte ids (`the_largest_result_of_every_tool_fits_as_the_client_receives_it`).

- **Locks and files.** `compare_geometry` runs under the lock like `measure` (the resolver's bounded
  reads). `get_mode` reads both jobs' stored results under the lock (`mode_job_conn`: `job:<id>`, a
  terminal success, parsed results with normal modes), releases it, then — only with `compare_to` —
  refuses a job `outside_hess_frame` names and reads each job's `<job_dir>/input.hess` masses
  (`hess_masses` → `HessFile::from_path` + `masses_for`; no file → `None` → the comparison is refused by
  name). `get_goat_ensemble` reads the job row under the lock (`goat_job_conn`: a terminal success with
  a directory), then the ensemble and the streamed `output.out` without it.
- **`get_grant`** serves `commands::mcp::current_grant_for_mcp_conn`: the Settings view's fields with
  `created_at`, `expires_at`, `revoked_at` as RFC 3339 UTC (`…Z`) and `expires_in_s` from the same `now`
  (null unless active). The UI's `GrantView` is unchanged.
- **`list_molecules`** (`molecules.rs`): reagents included, newest first; `atom_count` and the Hill
  formula derived from the stored xyz (`null` with `xyz_readable: false` when it does not read);
  `multiplicity_source` "stored default 1 (a reagent …)" for a reagent; `name_contains` through `LIKE`
  with `\`, `%`, `_` escaped.
- **`list_groups`**: `name_contains` (ASCII case-insensitive substring) and `name_equals` (byte-exact),
  both before paging.
- **`get_results`**: `imaginary_mode_indices`, zipped with `imaginary_freqs_cm1` (the most negative
  first, ties by index), cut with them at 20.

- **Superposition (`superpose.rs`).** Unweighted, by index, Horn's closed form: the unit eigenvector of
  the top eigenvalue of the 4×4 matrix built from the centred cross-covariance (cyclic Jacobi) is the
  quaternion of `R`, so `R` is a proper rotation by construction and a mirror image is never superposed.
  Post-conditions (rule #9), each an internal error: `RᵀR = I` and `det R = +1` within 1e-9; the RMSD
  recomputed from the applied transform (the served value) equals the closed form within 1e-8 Å **plus
  the closed form's round-off floor** `√(64 ε (Σ|p|² + Σ|q|²) / n)`, `p` and `q` centred on each
  structure's compared-atom centroid and summed over both (`checked_rmsd`), because the closed form
  subtracts two numbers of size `Σ|p|²` (≈ 5e-8 Å of cancellation on an exact 20-atom copy). The floor is
  ≈ 1.2e-7 × rms; a rotation 0.01 rad off the optimum fails it, on the real pair and on an exact copy. `rotation_determined`
  is false, with the reason, for fewer than 3 points, a collinear set (every point within 1e-6 Å of a
  line) or a top eigenvalue within 1e-9 of the second (relative to `Σ|p|² + Σ|q|²`). Matched against
  numpy (`sidecar/probes/hess_frame_kabsch.py::kabsch`) on a real pair, GOAT members 107 and 0 of
  `26716472`, rotated and moved: R within 1e-9, RMSD 1.953234961625 Å.
- **Compare (`compare.rs`).** Without `atoms`, the same count and element sequence (the refusal names the
  first mismatch and suggests `atoms`); with `atoms`, distinct indices in range in both, the elements
  agreeing. Refused above 600 **compared** atoms. Every pair's distance goes through `measure_atoms`, so
  a non-finite or coincident coordinate is `measure`'s refusal, naming the source. `b` is superposed on
  `a`. The cap counts **compared** atoms only: the core takes the source atoms as given, without
  `get_geometry`'s whole-source cap, so a source above 600 atoms (a big SOLVATOR cluster) compares
  through `atoms`, and an `atoms` list longer than 600 is refused before any work. Perception: bonded iff d < 1.2 (r_i + r_j) with `parse::elements::perception_radius_angstrom`
  (every entry of the TS single-bond table, a parity test over all 118 symbols both ways), separate from
  `covalent_radius_angstrom` (SOLVATOR check 4 unchanged). A pair with an end in
  `parse::elements::CATION_ELEMENTS` (a Rust copy of `bond-display.ts`'s set, parity-tested) goes to
  `cation_contacts_formed` / `_broken`; a pair with an element outside the table is counted in
  `unperceived_pair_count`. Entries `{atom_a_index, atom_b_index, distance_a_ang, distance_b_ang,
  threshold_ang}` (4 decimals), ordered by |Δd| descending then by index, at most 50 per list with its
  `_count`; four full lists at 600 atoms fit the cap.
- **Mode (`mode.rs`).** Column `mode_index` of the row-major `normal_modes` (`v[a][c] =
  normal_modes[(3a + c) n + k]`, the layout `mode.ts` uses), the index counting the trans/rot zero
  modes. Refused: a matrix that is not `n²`, `n ≠ 3 · atoms`, a frequency count ≠ `n`, more than 600
  atoms, an index out of range, a frequency of exactly 0, Σ v² off 1 by more than 1e-6. Per-atom shares
  of the squared norm (their sum asserted 1): those ≥ 0.001, largest first, at most 100, with
  `omitted_share`; `group_shares` `{group_index, share}` for up to 20 groups (distinct in-range
  indices, overlap allowed); `displacement` at 6 decimals on request. `compare_modes` asserts each job's
  `frequencies.elements == final_geometry.elements`, applies the compare rules to the two final
  geometries, superposes the second on the first, rotates the second mode by the same `R`, and gives
  `abs_cos` (sign ignored) in the **mass-weighted** metric (F1, re-decided by Anton; amendment rev. 1):
  each component times √m of its atom, the masses ORCA's own from each job's `.hess` `$atoms`
  (`HessFile::masses_for`, read at call time; `ModeSide.masses: None` — no `.hess` — refuses by name).
  Raw Cartesian, two different modes of one job are not orthogonal (saddle modes 6/7: 0.239; max 0.618),
  because `.hess` columns are `x_k ∝ M^-½ l_k`; mass-weighted they are (≤ 1.2e-11). **Post-condition,
  for each job** (`check_mass_weighted_orthogonality`): its mode against every other non-zero-frequency
  mode below 1e-6 |cos| — refused otherwise (unit or permuted masses fail it), and refused with fewer
  than two vibrational modes. `share_on_atoms` is in the same mass-weighted metric (V3); `mode_view`'s
  per-atom and group shares stay Cartesian. The cosine is withheld (`abs_cos_withheld`) when the
  rotation is not determined or a mode has no displacement on the compared atoms.
  `outside_hess_frame(input)` names a job outside the measured `.hess` frame from the input's own
  tokens: any NEB variant (`results::input_has_neb`) or `UseSym` as a case-insensitive whole token on
  any line outside a `#` comment — no `%` block is parsed, so a nested `end` cannot hide it (it may
  over-flag, never miss; the verifier's Part A LOW-1) — `get_mode` refuses
  `compare_to` with it. `imaginary_mode_indices` lists the negative-frequency indices most negative
  first, ties by index — `get_results`' order, so the two zip.
- **GOAT ensemble (`goat.rs`).** Members from `read_ensemble_text` + `XyzFile::frame_comments` (member k
  = the frame `job:<id>/goat:<k>` resolves): the leading token Eh (non-finite → `NaN` → refused), the
  `converged=` flag. `output.out` is streamed (`read_until`, lossy UTF-8) for the first "Final ensemble
  info" block with the `goat.md` regexes; the scan returns at `Lowest energy conformer … Eh` and never
  reads further (rule #5). Checks in order, each a named `GoatRefusal`: rows = frames; `k` contiguous from
  0; every energy finite; |E₀ − lowest| ≤ 1e-6 Eh; every |ΔE_comment − ΔE_table| ≤ 0.001 kcal/mol (a
  ratio within 1 % of 627.5, 1/627.5, 2625.5 or 27.21 names the unit); non-decreasing energies; with every
  degeneracy 1, each weight within 0.01 pp of ORCA's `% total` (`population_check:
  matched_orca_percent_total`), else `skipped_degeneracy_above_one`. No block, no terminator, no
  `output.out` → refused. ΔE and weights over the whole ensemble, then a page (default and max 200,
  `next_offset`); `method_level` is the input's `!` lines, clipped to 120 bytes; `unit_check` states
  what was compared. All 28 stored GOAT dirs (793 members, the 240-member one included) are served by it
  (a one-off run, 2026-12-06).
- **`target` (`targets.rs`).** `resolve_target` is pure over `(id, name)` pairs (`resolve_target_conn`
  reads them from `server_profiles`; `create_job` and `memory_estimate` call it): `"local"`, then an exact
  id, then a byte-exact name matching one profile. Refused by name: a text that is `"local"` or an id
  and also **another** profile's name (ambiguous, never settled by precedence; the refusal names the
  conflicting profile id and says to rename it, so a profile named `local` blocks the `local` target
  until renamed), a name matching no profile or several (the ids listed, at most 5).
- **`get_grant` times (`grant.rs`).** `rfc3339_of_utc_text` and `expires_in_s` (the epoch seconds by
  `days_from_civil`, no date crate), `None` unless the status is `Active`.

### `get_profile` (ADR-032; ADR-027 §7 amendment)

The reaction-profile read (`tools/profile.rs`) over the pure core [`profile.md`](profile.md). It takes
job ids, roles, counts and labels only — no coordinates, no input text — and keeps ADR-027's
invariants: it writes nothing, sets no charge or multiplicity and starts nothing.

- **Order.** `check_echo_bounds` first: **every** job id over 200 bytes and every label or zero over 80
  characters is reported by position (point index in `point_indices`, member index or `zero` in
  `problem`), none quoted; if it finds any, its entries are the whole `refused: "request"` list and
  `validate` does not run. Then the core's `validate`, whose problems name the point where they were
  found (at most two indices per entry). A malformed request is refused before anything is read.
- **One hold, then the files (ADR-032 §5).** `member_rows_conn` reads every distinct member in **one**
  statement under **one** hold of `DbState` (`jobs LEFT JOIN results`, `WHERE id IN (…)`), so no re-parse
  writes between rows; the guard is dropped; then `output_ends` reads each `<job_dir>/output.out` — the
  first ≤ 64 KB by a capped forward read (`read_head`, `File::take`) and the last ≤ 256 KB by
  `local_backend::read_tail` (seek from the end), both lossy UTF-8. The job dir is `jobs.job_dir`, as
  `read_output` takes it (a remote job's local copy after the fetch). A file that does not read is
  `None`, which the core refuses as `NoOutputHead` / `NoOutputTail`, never `""`.
- **The row, fail closed.** `jobs.title`, `status` (`JobStatus::from_db`; an unknown string is `None`),
  `input_content`, `job_dir`; `results.free_energy_g_eh`, `imaginary_count`; from `data_json` by
  `json_extract` (guarded by `json_valid`, so a corrupt blob reads as absent facts, each refusing the
  member by name): `$.final_geometry.elements`, `$.converged`, `$.earlier_not_converged`,
  `$.frequencies.scale_factor`, `$.thermochemistry.temperature_k` (the keys of
  `results::ParsedResults`). A flag other than 1/0 is `None`; a scale factor that is not a number is
  `NaN` (refused), never "absent" (admitted).
- **The answer (`ProfileAnswer`, untagged).** A reader tests `refused`. A served profile is the
  `ProfileView` with `refused: null` and no `profile` key; a refusal is the `RefusedView` below.
  `ProfileView`: `table`: a header and one line per point with kcal/mol to 2 decimals,
  then the span line; then the structured part at full precision: `zero`, `method_signature`, `basis`,
  `constants`, `jobs` (each distinct job once: `job_id`, `title` cut to 60 serialised bytes with
  `title_truncated`, `role`, `g_eh`, `imaginary_count`), `points` (label, kind, `members` as
  `{job_index, count}`, `g_point_eh`, `dg_1atm_kcal`, `dn`, `dn_solv`, `corr_1m_kcal`, `corr_solv_kcal`,
  `dg_kcal`, `imaginary_modes`, warnings) and `span` (the core's `SpanResult`). The `_kcal` names are
  ADR-032 §4's (kcal/mol).
- **Size.** `within_cap` in the core and `served_text` at the boundary: over 40,000 bytes the call is a
  `TooLarge` tool error with the size, never cut mid-table (sizes measured in the caps table above). The
  §1 limits do not bound the answer under the cap at their worst (labels of 4-byte characters, many
  distinct jobs); that case is the `TooLarge` error (ADR-032 Part B amendment, item 1).
- **Refusals (ADR-032 Part B amendment, item 2).** A refused request or profile is an ordinary
  **successful** result through `served_text`, like `create_job`'s `disposition: refused`:
  `{refused: "request" | "profile", profile: null, refusal_count, refusals: [entry…], refusals_truncated}`,
  no profile number in it (`refusal_of`). An entry (`RefusalEntry`) is `{point_indices (0-based),
  job_ids (≤ 8, each through echo), job_id_count, problem}`, arrays empty where none applies. `problem` is
  the **reason alone** — it quotes no label, zero or job id — cut to 600 serialised bytes: a member's
  `MemberProblem`; `MixedMethod`'s two signatures, each cut to 280 bytes (`[point, reference point]`,
  `[job, reference job]`); the element deltas or the two charges of a balance (`[point, zero]`, no job);
  the solvent formulas (their jobs in `job_ids`, no point); a request problem's reason (`JobId` names its
  member position and carries no id; `Count`, `JobTwiceInPoint`, `JobTwoRoles` carry theirs in
  `job_ids`). A core refusal's labels map to their single index (labels are unique once `validate`
  passes); a request problem is never mapped back from a label. `refused_view` takes the entries in the
  core's order while the next one keeps the served envelope — with its final `refusals_truncated` and
  `refusal_count` — within 40,000 bytes: the cut is at an entry boundary and maximal, with
  `refusals_truncated: true` and the full count. One entry is at most `REFUSAL_ENTRY_MAX_BYTES` (2,400;
  measured worst 2,395), so the first always fits. **Tool errors are unchanged:** `rmcp`'s argument
  errors, `TooLarge` and `ProfileError::Internal` (an app error) keep the 600-byte cut and the 200-byte
  echo.

### Registration (`server/read_tools.rs`)

Each tool is a thin shell: typed arguments, the core's call with its lock, and the mapping.

| tool | arguments (schema bounds) |
|---|---|
| `list_jobs` | `status`, `origin`, `group_id` (each optional), `offset`, `limit` (1–40) |
| `get_job`, `get_results` | `job_id` |
| `get_geometry` | `source` (≤ 200 bytes) |
| `measure` | `source`, `atom_indices` (2–4, 0-based) |
| `read_output` | `job_id`; the tail: `lines` (1–400); a search: `query` (1–200), `regex`, `case_sensitive` (both default false), `context_lines` (≤ 3), `offset`, `limit` (1–50) |
| `search_manual` | `query` (≤ 500), `limit` (1–20) |
| `list_run_targets` | none |
| `memory_estimate` | `header` (≤ 20,000), `target` (`"local"`, a profile id or a unique profile name, ≤ 200) |
| `list_groups` | `name_contains`, `name_equals`, `path_contains` (each ≤ 200), `project` (1–64), `offset`, `limit` (1–50; a larger one is clamped by the core) |
| `compare_geometry` | `a`, `b` (each ≤ 200, sources as in `get_geometry`), `atoms` (1–600 0-based indices, optional) |
| `get_mode` | `source` (`job:<id>`, ≤ 200), `mode_index`, `groups` (≤ 20 lists of 0-based indices), `include_vector` (default false), `compare_to` `{source (≤ 200), mode_index, atoms (1–600)}` |
| `list_molecules` | `name_contains` (≤ 200), `offset`, `limit` (1–80) |
| `get_goat_ensemble` | `job_id` (≤ 200), `offset`, `limit` (1–200) |
| `get_profile` | `points` (2–40) of `{label (1–80), kind min/ts, members (1–8) of {job_id (≤ 200), role solute/solvent, count (1–4, default 1)}}`, `zero` (1–80, optional), `solvent_concentration_m` (0–60, optional) |
| `create_job` (`create_job_tool.rs`) | `header` (1–20,000), `source` (1–1,024), `target` (1–64), `group_id` (1–64), `title` (1–200): the core's bounds |

- **Arguments.** Every argument struct has `deny_unknown_fields`, so its schema has
  `additionalProperties: false` and an unknown argument is a tool error (`unknown field …`), never
  ignored; `list_run_targets` takes the empty `NoArgs`. The schema's bounds are advice to the
  client; the cores clamp or refuse on their own. `read_output` without `query` is the tail and
  refuses a search-only argument; with `query` it is a search and refuses `lines`.
- **Descriptions.** Each carries `RECOVERY_SENTENCE` (pinned for every listed tool), names the units
  it returns, and stays under 700 bytes (1,100 for `get_job` and 1,000 for `list_jobs`, which also carry
  the target, lineage and run-time meanings: `GET_JOB` 1,032 bytes and `LIST_JOBS` 933, pinned by
  `the_job_descriptions_say_what_the_run_times_are`; `lineage_meaning!` pinned by `ctl:desc_lineage`). `get_geometry` and `measure` say indices are 0-based;
  `get_job` says its header is rebuilt from the parsed input, values outside the display
  allowlist are not shown, and geometry appears only as markers, "never the coordinate block"
  (pinned by `the_job_descriptions_say_what_each_null_target_means`); `read_output` says it is a bounded tail or search.
- **The mapping** (`respond`). A result is the core's value as compact JSON (`result_text`), every
  field kept, `withheld_fields` and the truncation flags included, and `served_text` checks it
  against `RESULT_CAP_BYTES` once more as it leaves: over it, a tool error, never served. A
  `ToolError` is a tool error whose text is the error's own message (an app fault as
  `<tool> failed: …`), cut to 600 bytes (`error_text`); the mapping never adds the arguments.
- **Threads and the lock.** Every core runs on Tauri's blocking pool (`on_blocking_pool`), never on an
  async worker. `with_db` locks `DbState` once for the read, inside that blocking task, so no guard
  lives across an `.await`. `memory_estimate` takes no lock in the service (its core locks itself).
  `read_output` locks only for `output_path` and drops the guard before `read_output_at` reads the
  file. Each call takes one of the connection's 4 permits in `call_tool`, like `get_grant`.
- **`create_job`** is the same thin shell over `create_job_call`, with two differences: `call_tool`
  takes no permit for it (the handler takes one and moves it into the task), and its work runs in the
  tracked task, not `on_blocking_pool`. Its description (`CREATE_JOB_DESCRIPTION`, 806 bytes, cap 900 since ADR-029 G1) says
  the app assembles the input from the source, names the source forms (`/irc:F|B|TS` among them), no coordinates are accepted, the result is SUBMITTED,
  PROPOSED or REFUSED with its reasons, a grant Anton made governs spending, and `%docker` takes
  `GRIDCENTERATOMS {…} END` and `BIAS { B i j } END` lists, 0-based over the source's atoms, such a job being
  proposed, not submitted; it carries the recovery sentence. An unknown argument (`coordinates`, `charge`) is a tool error, and nothing is
  written. The result goes through `respond`.

## Clarifications (orchestrator, within ADR-027)

- **C1** — the charge/multiplicity locator is strict, as above. Its parity with TS covers
  well-formed cases only; the malformed cases are a documented divergence.
- **C2** — `NON_METHOD` parity: the regex extraction from `compare.ts`, with no TS change.
- **C3** — the method signature as above. The `%cpcm` text is added for **every** `%cpcm` block, not
  only an admitted one. A non-admitted one is P2 anyway, and adding it can only make signatures
  differ.
- **C4** — the Opt family is exactly `RELAXED_SCAN_OPT_KEYWORDS` of `src/scene/scan.ts`; `NormalOpt`,
  `COpt` and `OptH` are not Opt.
- **C5** — R3 covers `%pal`, `%maxcore` and `! PAL\d*`, with bare `PAL` and `PAL0` included.
- **C6** — element symbols are case-normalised before `z_of`; an unknown symbol is REFUSED.
- **C7** — the depth-tracked scanner with comments and quotes masked.
- **C8** — the memory verdict is the three-state `MemoryVerdict`; `Warns` and `Unknown` are both P4.
  `SERVER_DEFAULT_MAXCORE_MIB = 2000` mirrors `REMOTE_DEFAULT_MAXCORE_MIB`.
- **C9** — the assembly post-condition as above.
- **C10** — R6 checks the indices of every constraint entry, including those P2 would propose.
- **C11** — R9 is the `NEB_FAMILY` set.
- **C12** — R1 is the closed grammar, including text after `end` on the same line.

Two choices go beyond the clarifications, and each can only move a job toward Anton:

- **P3 counts `AnFreq`** as a frequency token, alongside `Freq` and `NumFreq`.
- **A `GoatMember` source never satisfies P3**: only a `Job` source that is a converged optimization
  does.

## Decided by Anton

- **P3's same-level rule** is confirmed (2026-11-19). A deliberate exception, such as a cheaper
  Hessian for an OptTS, goes through PROPOSED.
- **A constrained optimization is not a stationary point** (2026-11-19). A source optimization with
  `%geom` constraints or a scan never satisfies P3 (see the resolver).
- **The `MaxIter` cap** is deferred to M5 and the core-hour budget (2026-11-19). Until then a large
  value is admitted and SUBMITTED under a grant; the grant bounds job count and concurrency, not
  iterations.
- **`measure` keeps the `ase_dihedral` port** (2026-11-20). It does not reuse `xtb::dihedral`, because
  `xtb::dihedral` returns 360° − ASE (the M2 amendment, item 8, records it).
- **The read tools refuse `smiles:` sources** (2026-11-20): they do not call the sidecar.
- **`get_job`'s header is built from the parsed structure, never filtered from raw text** (2026-11-20,
  after two verifier FAILs on filtering). See the read tools, `get_job`.
- **Round 4** (2026-11-20, after the verifier's PASS WITH FINDINGS): numeric-looking `!` tokens are
  hidden; the tripwire withholds a field, not the view, and also guards `list_jobs`' title and error
  excerpt; the detector looks at every token position; the `{`/`=` skips hold for the header only; a
  display-only list of integer keys and `%maxcore` are shown, separate from the SUBMITTED allowlist.
- **Round 5** (2026-11-20): in text fields `*` means only a geometry opener (`* xyz`/`int`/`gzmt`/
  `xyzfile`, also echoed), so a failed job's `***` banners no longer withhold its error.
- **Field budgets stay in UTF-8 bytes** (2026-11-20).
- **A `!` token holding a decimal number is hidden** (2026-11-21, the M2b Part A verifier's F1):
  `\d*\.\d+` anywhere in the token, so `(0.000000,0.000000,0.117790)` and `x=0.117790` are hidden,
  while `D3`, `def2-SVP` and `6-31G*` stay.
- **`COINCIDENT_ANG` and `COLLINEAR_SIN` stay at 1e-6** (2026-11-20), knowing `measure.ts` uses 1e-9,
  so in a narrow band the panel shows a number where MCP refuses.
- **The exit backstop stays at 60 s** against a remote step B (2026-11-21; ADR-027 M3 amendment,
  item 1), and **step B refuses before `persist_submit`** once the exit flow has begun or the gate has
  closed.
- **Step C is retried a bounded number of times** (2026-11-21): three attempts, 250 ms and 1 s apart;
  every attempt failing is the crash case.
- **A draft in step B gets its own `cancel_job` refusal** (2026-11-21, M3b Part B, the verifier's
  LOW-1): row `submitting`, "being submitted (step B); retry once it is queued", read from `mcp_state`
  in the pre-check's transaction.
- **The M3b details** (2026-11-21; ADR-027 M3 amendment, item 1). `cancel_job` writes two rows:
  a pre-row (or a refusal) in one transaction with the origin and status check, then the outcome
  row. A `Draft` is refused in that pre-check. `wait_for_jobs` answers at once with `"gone"` for a
  deleted job, refuses an empty `known` or an unknown status, and clamps `timeout_s` to 600.
  The bounds are a group name of at most 200 characters (stored trimmed) and `known` of at most 50
  entries.

## Open (for Anton)

- **Unbraced constraint entries** (`C 0 C` inside `Constraints`) are P2 and are **not**
  range-checked by R6. A proposed draft could carry an out-of-range index to Anton's Run.
- **`Scan` atom indices** are P2 and are **not** range-checked by R6, with the same consequence.
- **How ORCA 6.1.1 reads a second `#`** on a line is unmeasured (a prober run). Until then, such a
  line is R1.

- **Atomic-number rows** (the M2b Part A verifier's F2, INFO). The tripwire's detector needs a
  label (a token with a letter), so a row written with an atomic number for the element
  (`8 0.0 0.0 0.117790`) is not caught in a text field. Whether ORCA 6.1.1 accepts atomic numbers in
  a `* xyz` block is unmeasured (rule #10: a prober run). The detector is unchanged until then.

- **Source headers with other one-line directives** (`%moinp "x.gbw"`, `%base`) give no
  `opt_signature`, so a Freq from such a job is PROPOSED. Only `%maxcore` is set aside.

- **`xtb::dihedral`'s sign outside MCP.** It returns 360° − ASE's value on the butane fixtures (its
  doc comment now says so; until M2b it claimed ASE parity). It sets xtb's default dihedral target ("freeze as is") and
  `check_held`'s dihedral check. Whether xtb's own `$constrain` dihedral uses the same sign is
  unmeasured (rule #10: a prober run). If xtb's sign is ASE's, an explicit target other than 0° or
  180° is reported as not held; if it is `xtb::dihedral`'s, an explicit target taken in ASE's
  convention (the scene's `measure.ts`) is held at its mirror image. Not changed here.

## Not yet wired

Nothing in M4: the code of M4a and M4b is complete, pending M4b's live gate (the Jobs screen's
badge, a PROPOSED job's reasons, "Claude is submitting" with no Delete, and the `groups:changed`
refresh).

## Tests

`cargo test -p orcastudio --lib mcp::` runs the module's tests (`create_job`'s pipeline
`mcp::create_job_tests`, its step A, step C and audit `mcp::step_a_tests`, its real step B
`mcp::step_b_tests`, its task `mcp::server::create_job_task_tests`, the tool end to end
`mcp::server::create_job_tool_tests`; the M3b tools' cores `mcp::cancel_tests`, `mcp::create_group_tests`, the organization writes'
`mcp::organize_tests` and, end to end, `mcp::server::organize_tools_tests`, and the group tree's
`mcp::group_tree_tests` (the parity with `destination.test.ts`) and
`mcp::tools::wait_tests`, and the M3b tools end to end `mcp::server::m3b_tools_tests` (with
`every_m3b_tool_answers_through_respond`; the app's cancel world is pinned in `wiring_tests`); the exit flag's are `local_backend::tests`; the transport's are
`mcp::server::`, the wiring's `mcp::server::wiring_tests`, the read tools' cores `mcp::tools::` and
their registration end to end `mcp::server::read_tools_tests`, where `every_tool_answers_through_respond`
pins that each of the fifteen tools is served as compact JSON (no whitespace outside string literals; the length comparison it used before broke on `get_mode`'s unrounded floats, which `serde_json` without `float_roundtrip` may re-print one ulp longer), the shape only `respond` writes), `cargo test -p orcastudio --lib commands::mcp`
the grant, switch and Settings → MCP commands' tests (the read count's are `mcp::server::reads_tests`,
"Cancel Claude's jobs"' `mcp::claude_jobs_tests`, the audit view's `mcp::audit_view_tests`),
`npx vitest run src/mcp` the Settings → MCP pure logic (the expiry under `TZ=Europe/Kyiv`, across both
DST changes) and its components (`McpSection.panels.test.tsx`: the read count, the grant card and editor,
Revoke, "Cancel Claude's jobs", the audit table; `invoke`, `listen` and the dialog mocked), `cargo test -p orcastudio --test mcp_relay_bin` the built
binary's relay, `npx vitest run src/screens/SettingsScreen.mcp.test.tsx` the switch row, and
`npx vitest run src/scene/charge-mult-parity.test.ts` the TS half of the C1 parity, and
`npx vitest run src/scene/ensemble.parity.test.ts` the TS half of the ensemble-weighting parity (W1-M). The schema tests are
`cargo test -p orcastudio --lib db::tests::` (v24 names in `modules/tauri-core.md`). The negative
controls are recorded in `log.md`: one per row plus the ADR's M1a list in the M1a entry, and the M1b
list in the M1b Part A entry, the Part B list in the M1b Part B entry, and the M2a Part A and Part B
lists in their entries (all 2026-11-19), the M2b Part A list in its entry (2026-11-20), and the M2b
Part B list and the follow-up's in their entries (2026-11-21), and the M3a Part A and Part B lists in
their entries (2026-11-21; the scripts that re-run them are named there), and the M3b Part A and
Part B lists in their entries (2026-11-21), the M4a Part A list in its entry (2026-11-21; script
`m4a_parta_controls.py`) and the M4a Part B list in its entry (2026-11-21; script
`m4a_partb_controls.py`) and the M4b Part A list in its entry (2026-11-22; script
`m4b_parta_controls.py`), and the W1-M Part A list in its entry (2026-12-06), and the ADR-030 U4 A1 and A2 lists in their entries
(2026-12-10), and the ADR-029 G1 Part A list in its entry (2026-12-18). The ASE pin is `pytest sidecar/tests/test_geometry.py` (in the sidecar venv).
