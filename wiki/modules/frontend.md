# Module: Frontend (src/)

**Status:** current through **Phase 4.2 Stage 3** — the frontend builds, views, persists and iterates
multi-fragment scenes and drives the whole geometry editor: a Zustand scene store (`src/scene/store.ts`,
a fold over the operation log) synced two-way with Monaco (the coordinate block a **read-only projection**
since 2d), an Add-Fragment panel + `FragmentList` sidebar, atom picking + d/θ/φ measurement
(AtomId-native, 2c2), edit mode (set distance/angle/dihedral from the viewer, inter- and intra-fragment),
**Move-mode rigid drag (3.1)**, **Rotate-about-axis (3.3/3.3b)**, the **vdW clash warning (3.2)**, a
constraint panel over the input text, and an xTB pre-optimize button. Phase 2 (jobs, editor,
templates, molecule library, input builder, convergence dashboard, output search, multi-format
import) is complete. **This page covers the editor/job frontend**; the Phase-3 **results** frontend
(summary card, trajectory/spectra/orbitals/export) is complete and documented in
[results-ui.md](results-ui.md).

## Responsibilities & boundaries

Rendering, editing, user interaction. **No filesystem or process access** — everything goes through
Tauri commands and events. Deep 3D/geometry mechanics live in `modules/visualization.md`
(`MoleculeViewer`) and `modules/scene.md` (the Scene model + pure functions); this page covers the
screens, the store wiring, and the UI-level quirks.

## App shell & navigation (`App.tsx`)

`App.tsx` is a shell: a topbar with tabs + a bottom status bar, rendering one screen at a time by a
local `Screen` union (**no router**). The union is `{kind:"new-job", seed?, seedId?}` | `{kind:"jobs"}` |
`{kind:"molecules"}` | `{kind:"settings"}` |
`{kind:"job-detail", jobId, autoRun, runTarget}` (Jobs stays highlighted while drilled into a detail;
`<JobDetailScreen key={jobId}>`, so opening another job from inside a job view remounts it and
nothing of the previous job carries over). Only the
active screen is mounted — switching to Jobs remounts it (→ a fresh `list_jobs`). New Job unmounts on a
tab switch too, but its **draft survives**: the work and the preferences live in the draft store and
the geometry in the scene store (ADR-026; "New Job draft store" below). A seeding navigation carries a
`DraftSeed` (Molecules "Use" → `molecule`, "New iteration" → `iteration`, "Use this conformer" `new`
branch → `conformer-scene`) and a fresh `mintSeedId()`; the New Job tab button carries no seed and
shows the draft as it was left.

- **Bottom status bar:** the sidecar dot (`get_sidecar_status`, polled every 5 s) + the configured
  ORCA path, always visible. It also hosts the **queue control** (below).
- **Styling:** `src/styles/app.css` — a monochrome dark palette + one accent (`--accent`), monospace
  in editor/inputs. Screens reuse `.jobs-table` / `.card` / `.viewer-panel` / `.field` / `.input` /
  `.label` / `.select`.

## Screens

- **`NewJobScreen`** — the geometry + input workbench (detailed under Scene store & geometry editor
  below). Title input; a collapsible **accordion** with mutually-exclusive sections
  (`openSection: "builder" | "templates" | "add" | null`, default `null` → editor + viewer visible).
  Two create buttons: **Create Job** (draft → Jobs) and **Create & Run** (create → open detail with
  `autoRun`). It does **not** submit itself — the detail screen submits after attaching listeners.
  A **Run on** select beside them (ADR-024 o5; the shared `RunTargetSelect`, `src/jobs/RunTargetSelect.tsx`,
  which the fan-outs render too) lists `runTargetOptions(list_server_profiles)`:
  `Local` (the default) and every server profile, a profile disabled with Rust's reason in its text
  unless it is a run target. Only **Create & Run** uses the choice — it travels to the detail screen
  as `runTarget` and becomes `submit_job`'s `target`; a draft created with **Create Job** and run
  later from the Jobs table runs locally (ADR-024 o20.2). The target of the last Create & Run is
  remembered app-wide in the setting `last_run_target` (a profile id, `""` = Local; o20.1): on mount
  `loadRunTarget` reads `list_server_profiles` and `get_settings` and preselects the stored id only
  while that profile is still an enabled option (`resolveRunTarget`; gone, disabled, `""`, or a
  failed read → Local; a failed profile list also shows its error). The load **never writes** the
  setting, and a choice the user made while it was pending wins. Create & Run writes it through
  `set_setting` whatever the submit's outcome; changing the select or "Create Job" writes nothing.
  Accepts `seed?` + `seedId?` (ADR-026): on mount `applySeed` writes the seed into an empty draft,
  asks with an inline *Replace* / *Keep draft* prompt when the draft has work, and ignores an id already
  consumed. A **New draft** button beside the create buttons clears the work slice and the scene (it
  asks first when the draft has work); the builder, Run on and group are kept. Picking a template or
  hitting **Generate Input** collapses the accordion (`setOpenSection(null)`); the builder keeps its
  settings (they are draft preferences).
  The **memory and disk warning row** sits under the create bar (see "Memory and disk preflight"
  below); it never disables Create or Create & Run (`createAllowed` lists the reply and never reads
  it).
- **`JobsScreen`** — reads `list_jobs`, `list_groups` and `list_server_profiles` (the profiles name a
  Claude draft's target; a failed or non-list read is `null` = unread, and never fails the list)
  **after its `job:status` and `groups:changed`
  listeners are attached** (`subscribeJobsReload`), and again on every such event, into a
  `.jobs-table`: Title / Status badge (plus the **Claude** badge for `origin = 'mcp'` and, for a
  PROPOSED draft, its first reason as a muted line under the status; §Claude's jobs) / Energy (Eh) /
  Time / Created (in the laptop's time, `formatLaptopUtc`), a Refresh button, empty + loading states.
  Rows are clickable (→ detail); the
  actions column renders `rowActions(job, record)` (`src/jobs/remote.ts`, ADR-024 o22.14.8): a live
  job — local `queued`/`running`, remote `queued`/`running`/`cancelling` — offers its cancel family
  only, never Delete: `CancelButtons` draws **Cancel** (a remote job's first), **Retry cancel** (a
  `cancelling` row, or a pending one whose re-sends stopped) and **Undo cancel** (a pending cancel
  whose send is not marked — including a pending, unsent, not-stopped row, which therefore always has
  a working button), each labelled by its own offer; every other row the
  primary action (a draft's **Run slot**, `runSlot`, below: "Run locally" for a user draft, "Run on
  <name>" / "Run locally" / a note / a disabled Run for a Claude draft; **Open** otherwise) **plus a `Delete`** button
  (`.btn-danger`), matching the backend's terminal-states-only refusal ("cancel it first"), **except
  a job Claude holds** (`mcp_state` set, ADR-027 M4 item 6): a submitting draft gets a disabled
  **Claude is submitting** in Run's place and no Delete, and a terminal job a crash left flagged keeps
  **Open** and gets a muted "held by Claude" note where Delete would be (`rowActions` answers
  `submitting` / `delete_held`; §Claude's jobs). A click
  goes through `clickCancelFamily` (below, "The wiring") with the job id and the in-flight callback
  only, and the screen shows the returned notice in a dismissible `.banner.warn` above the table, then
  reloads the list. The banner is dismissed by hand (✕) and **replaced by the next answer**
  (`bannerAfterClick`): a click that produced no answer (a declined dialog, nothing offered) leaves
  it, and an error (a failed call or read) clears it, since the error banner then speaks. The row's
  buttons are disabled from the click on ("Sending cancel…" / "Undoing…"). The status chips come from `STATUS_CHIPS` (`src/jobs/status.ts`) and include
  `cancelling` and `lost`; `cancelling`'s badge has its own style (`.badge.cancelling`, an amber
  outline on no fill — apart from the filled `cancelled`), and `lost`'s (`.badge.lost`, ADR-024 o25.1)
  is the error tone, the same red on dark fill as `.badge.failed`. A `lost` row is terminal: it
  offers **Open** and **Delete** like any finished row. Delete → `confirm`
  (`@tauri-apps/plugin-dialog`, `{ title: "Delete job", kind: "warning" }`, message states it
  permanently removes the job **and its files**) → `invoke("delete_job", { id })` → reload; errors
  route to the existing `setError` banner. **Delete selected (N)…** (`.btn-danger`) sits next to **Export selected**
  in the selection toolbar and acts on the **whole** selection `Set` — including selected jobs the
  search/status/group filter hides. A click closes the export chooser, plans with `planBulkDelete`
  over the same `remoteHeld` records the rows use (so the skip decision equals the visible Delete
  buttons) and hands the plan to `bulkDeleteFlow` (`src/jobs/bulk-delete.ts`, below): **one**
  `confirm` (title "Delete selected jobs"), then the existing `delete_job` once per job,
  sequentially, then the list reload, then **one summary** in the plugin's `message` dialog ("Delete
  selected"; `warning` if any job failed, else `info`); the summary never goes to `setError`, but the
  reload is the screen's `load`, which catches its own error into `setError` and never throws — so a
  failed reload shows in the error banner, and the summary still appears. With nothing deletable
  there is no confirm, only a message. A ref guard makes a second click during a run a no-op and the
  button reads "Deleting…" (disabled). Deleted ids leave the selection; skipped and failed ones stay
  (`selectionAfterBulkDelete`). Both action buttons `stopPropagation` so the row-click
  (→ detail) doesn't also fire (the ReactionsScreen confirm pattern). Energy/Time via the shared
  formatters (`formatEnergy`, `formatWallTime`). Takes `queuePaused` from `App`: a `queued` job's badge reads **`queued (paused)`** with
  a "Queue is paused" tooltip while paused, so a stalled job shows why. **Phase 4.7.3 — group
  sidebar:** the Jobs view is now **two-pane** — a `GroupSidebar` (the project switcher, then "All jobs"
  (all projects only) / "No project" and the tree of folders — the active project's subtree, its root the
  single top node) beside the table. The table renders `filterJobsInProject(jobs, selection, projectRootId,
  groups)` (**deep**: a selected group shows its jobs + all descendants'; scoped to the active project,
  ADR-030 §1 — `modules/groups-ui.md`), and each row gains a **"Move…"**
  picker → `move_job`. The active `GroupSelection` is **lifted to `App`** (single source of truth —
  New Job's destination picker offers it as a suggestion, ADR-030 §2). Sidebar mutations compose the 4.7.2 commands; **no drag-and-drop**
  (explicit Move-to picker only). Full contract: `modules/groups-ui.md`. `Job` now carries
  **`group_id`** (v16 FK, null = ungrouped). **Phase 4.7.4 — search/status filter:** a search box
  (case-insensitive substring over **title OR the `!`-line method**, parsed client-side) + seven
  status **chips** (nine, `cancelling` and `lost` among them) + Clear, **local** to `JobsScreen`. Composed AFTER the group filter — the rendered
  rows are `filterJobsBySearch(filterJobsInProject(...))`, so search narrows within the selected group's
  subtree. Three-way empty-state: "No jobs yet" / "No jobs in this group" / "No jobs match this
  filter". Frontend-only (no backend/FTS5). **Remote jobs:** the Status cell adds the job's
  `@host` and, for a live remote job or a row with corrupt coordinates, the badges `remoteView`
  derives from its remote record (`RemoteJobBadges`). The screen keeps one `job:remote-state`
  listener for its life (`trackRemoteStates`) and, after each reload of the list, reads
  `remote_job_state` for the live remote jobs — only once that listener has resolved, every value
  merged by `seq`. A refused cancel (a busy local job) shows the backend's text in the error banner.
- **`JobDetailScreen`** — opens through `openJobView` (`src/jobs/live-wiring.ts`, ADR-024 o16.7):
  **attaches `job:log` / `job:convergence` / `job:log-reset` / `job:status` FIRST, then calls
  `watch_job_log(id, open: true)`** (every backend; a local job's open costs no ssh; not if the view
  closed meanwhile), then reads the row (`get_job` — after `job:status` is attached, so no status
  change falls between the read and the listener), then backfills `read_job_output` / `read_job_convergence` when `backfillsLog(job)` admits it —
  never for a remote `queued`/`running` job, whose whole log the poller re-streams from offset 0 —
  and only then (if `autoRun`, and unless `autoRunRefusal(row, runTarget)` declines — Claude is still
  submitting the draft, or a Claude draft is not on its stored target: then it shows that notice and
  calls nothing) calls `submit_job({ id, target: runTarget })`,
  so no early lines are missed (a `didSubmit` ref neutralises React StrictMode's dev double-submit; the backend slot mutex
  is the real guard). Unmount drops every listener, including one whose `listen` resolves after it,
  and closes the watch only if this view opened it. `job:log` appends (capped 5000 lines,
  auto-scroll); `job:log-reset` drops the held lines and convergence points; `job:status` updates the
  badge and reloads the full record (a terminal state brings `error_message`/`completed_at`; a
  remote check changes only `error_message`). A remote submit's `SubmitResponse` shows its
  `failure` in the error banner, its `%pal` `notice` in an ok banner and, **beside it**, its
  `memory_notice` (ADR-024 o26.6) in a warn banner — `submitNotices` splits the answer and
  `SubmitNoticeBanners` draws the two, so neither overwrites the other; the same on **Retry submit**. **Remote part:** the view
  holds the job's remote record via `trackRemoteStates` (the `job:remote-state` listener first, then
  `remote_job_state`, merged by `seq`) and renders `RemotePanel` from `remoteView(job, record)`:
  the badges, the row's `error_message` as the text (prefixed "From the last check:" while the record
  holds no decided state; for a live remote job it replaces the red error banner), and the offered
  retry buttons **Retry submit** (`retry_remote_submit`; its `SubmitResponse` shown like a submit's)
  and **Retry fetch** (`retry_remote_fetch`), each disabled with its reason while the last contact
  failed. The cancel family — **Cancel**, **Retry cancel**, **Undo cancel**, drawn by `CancelButtons`
  from the same offers — sits in the `RemotePanel` for a remote job (only there) and in the header for a
  local one; a Retry in flight disables the panel's cancel buttons too (`locked`). A click goes through
  `clickCancelFamily` with the job id and the in-flight callback, nothing else: the helper reads the
  row and record itself, a remote job's first Cancel asks first (the plugin's own `confirm`, title
  "Cancel job"), and is sent only if the backend's row — read again after the dialog — still offers it
  (o20.3); the in-flight label is **"Sending cancel…"** ("Undoing…" for Undo), shown from the click —
  before the helper's first read, so a double click cannot send twice (o22.14.14.6) — also while the
  confirm dialog is open; it ends when the click came to nothing (declined, nothing offered, a failed
  read), and for a remote job when `cancel_job` has returned and the row and record are reloaded; a
  local job's answered cancel keeps it until the terminal `job:status` (o22.14.8). The answer is worded by `cancelNotice` /
  `undoNotice` into the notice banner beside the run (`.banner.warn`; a submit's `%pal` notice stays
  `.banner.ok`). A refusal (the in-flight guard) shows Rust's text in the error banner. The header's
  `app: created / started / finished` line (`data-testid="app-times"`, a tooltip saying these are the
  app's own events on this computer's clock) goes through `formatLaptopUtc`. Beneath it, **the "Ran"
  line** (ADR-024 o28 item 6; `data-testid="ran-line"`) shows the job's real run from `ranLine` /
  `formatRanLine` (`src/jobs/run-times.ts`): `ran <start> → <end> · <duration> · <clock>`, or `ran <start>
  → end unknown · <clock>` for a start-only pair, the clock labelled "server clock" or "this computer's
  clock" (`CLOCK_LABELS`). It appears only for a terminal job (`isTerminalStatus`, the Rust
  `is_terminal`) with a pair and a known clock; a running job shows **no elapsed time** (now − a server
  start would cross clocks, Decision j) and keeps its `started` value. The duration is computed only from
  `run_started_at`/`run_ended_at` (both parsed as UTC), never from `Date.now()` or the app's times; the
  two times are a time-zone display of UTC values (`formatLaptopUtc`), not a clock conversion. The
  `time` value (`wall_time`, ORCA's `TOTAL RUN TIME`) and the Jobs list column are unchanged. Tests:
  `src/jobs/run-times.test.ts`, `src/screens/JobDetailScreen.runtimes.test.tsx`; the dashboard is open by
  default while the job is live (`isLiveStatus`: `cancelling` included). **The auto-run** (Create &
  Run, a Claude draft's Run, a refine's child) goes through `autoRunRefusal`, then `submitChild` — one
  submit-and-notices path (ADR-024 o27.4.4); a refusal shows Rust's text, and for a **fan-out child**
  (`fanoutChild`, set by `onOpenAndRun`) on a server, once the re-read row is still a draft, the
  "fitted for <server> (`%maxcore` P) … re-run the fan-out instead" sentence is appended
  (`fanoutChildRefusal`, o27.12.2). Props: the view-only `onOpenJob(id)` and the required
  `onOpenAndRun(id, target)` (`openDetail(id, true, target, { fanoutChild: true })`), threaded to
  `ResultsCard` and the refine panels with `sourceBackendId` (o27.12.1). Every fan-out (the DFT
  re-opt here, the 1D-scan / NEB / 2D-surface refines, the connectivity check) has a **Run on** select
  beside its trigger (`FanoutRunOn` over `useFanoutTarget`, the source's target preselected) and
  names the target in its wording ("runs on uni" / "runs locally on this machine") — see "The
  fan-out core" below.
  Also hosts the convergence dashboard, the output console/search, the ensemble panel, **New
  iteration**, and Open Folder — all below.
- **`MoleculesScreen`** — **two-pane**, like Jobs (ADR-030 §5, "Clarifications at U3"): the same
  `GroupSidebar` (`items="molecules"`: the project switcher, "All molecules" (all projects only) / "No
  project", the active project's tree, every group action but export) beside a `.jobs-table` (a checkbox /
  Name / Formula / Charge / Tags / Created (`formatLaptopUtc`) / Use + Move… + Delete) of the library molecules
  filtered by `filterInProject(molecules, selection, projectRootId, groups)`; reagents are not listed. Its
  `GroupSelection` is **lifted to `App`** (`moleculeSelection` — the screen remounts on navigation),
  separate from the Jobs one; the active project is shared. `load()` reads `list_molecules`, `list_groups`
  (token taken before asking, `revalidate`, a generation counter) and `group_direct_counts` (the delete
  confirmation), once the `groups:changed` listener is attached and again on every `groups:changed`; a
  guard keeps the selection inside the project (`selectionInProject`). **Checkboxes** (header =
  select-all-visible; a local `Set` that survives sidebar changes) + **"Move selected (N)…"** ("(N, K
  hidden)…" when the view hides K of them) → a `<GroupPicker>` (opened on the selection's common group; a
  mixed selection opens as "(mixed)" with no active row; the sidebar group a suggestion) → one `move_molecules(ids, groupId)`, then the selection clears and the list reloads; a failed
  move shows its error and keeps the selection. **Refresh** re-runs `load()` (the way back after a failed
  load). Per-row **"Move…"** → the picker on the molecule's group →
  `move_molecules([id], …)`. A sub-group created in either picker joins the list at once. Row-click toggles a
  detail panel — held by id, so it follows a move — with a `MoleculeViewer` of the stored xyz and an info line ending in the molecule's group path or
  "No project". An inline `AddMoleculeForm` (Name, Charge/Mult, the shared Import-file / SMILES→Generate 3D
  row, **Group** — a `<GroupPicker>` holding `resolveDefaultDestination({ context: "molecule", … })` until
  touched, Save disabled until the group list and last-used have loaded — Tags, a live preview, Save →
  `create_molecule(…, groupId)` with the picker's value). No molecule path writes last-used. Delete →
  `delete_molecule` + reload; **Use** → `onUseMolecule`
  bubbles to `App`, which opens New Job carrying the molecule. Contract: `modules/molecules.md`,
  `modules/groups-ui.md`. **Deliberately not Scene-backed** — it
  manages library molecules as stored xyz *strings* (the DB format), so it keeps `atomLinesToXyz` +
  `MoleculeViewer xyzData`; migrating it to a Scene would be churn with regression risk and remove no
  duplication.
- **`SettingsScreen` layout** — two independent vertical stacks (`.settings-columns` in `app.css`, a
  two-column grid with `align-items: start`, max 1600 px, 12/20 px gaps): the left stack holds every
  section but MCP in their order (ORCA path, xtb, CPU, API key, Servers, Results parser), the right stack the tall MCP
  card. Stacks, not a row grid, so the MCP card does not leave an empty cell beside it. A card fills its
  column (the global 560 px `.card` cap is lifted inside `.settings-columns`). Below 1100 px of window
  width it falls into one 560 px column in the same order (left stack, then MCP).
- **`SettingsScreen`** — the ORCA path editor (`get_settings` / `set_setting`), the CPU-preset
  section, the xtb path field + **Check** button (`xtb_version`, same pattern as ORCA), and the
  **Anthropic API key** card (ADR-015). The key card holds only the input value (a `type=password`
  field **cleared immediately after Save** — the secret is not kept in React state longer than
  needed) and the `KeySource` **state** from `api_key_status` — never the key. `Save`/`Delete`/
  `Check` map to `set_api_key`/`delete_api_key`/`verify_api_key`. The source is shown explicitly
  ("system keyring, ends …wxyz" / "using `ANTHROPIC_API_KEY`" / the `unavailable` reason), so the
  env fallback is visible, not silent. **Check is disabled in the `absent`/`unavailable` states** —
  a network call there would report a misleading "could not reach Anthropic" when the real problem
  is that there is no key to check (different causes, different messages). With a usable key the card
  also shows a **model picker** whose options come from the **live** `list_anthropic_models`
  (`/v1/models`) — not a hardcoded menu (so the options are only ever models this key can reach, and no
  wrong belief about the model lineup can reach them, since the source is the run, not our memory).
  The choice saves to `settings` (`anthropic_model`, default `claude-sonnet-4-6` — a price/sufficiency
  decision, not a UI preference). If the key can't reach the saved model, Settings says so
  **immediately** (compared against the live list), not as a surprise on the first Explain. **No price is
  shown** — `/v1/models` doesn't return it and hardcoding one is the recalled-constant anti-pattern
  (ADR-014 (1a)).
- **Settings → Results parser** (`src/jobs/ReparseSection.tsx`, under Servers) — the bulk re-parse of
  existing jobs (`modules/parser.md`). Nothing runs on mount: **Check for stale results** calls the
  read-only `list_stale_parse_jobs` and shows the count by reason (older parser / parse failure / no
  job directory) with a collapsible list; **Re-parse N jobs** calls `reparse_stale_jobs`, shows
  "Re-parsing k of N: <title>" from the `reparse:progress` event while it runs (listened before the
  invoke, inside the `try` so a rejected `listen` shows the error and clears `busy`; dropped after; the
  handler only sets local state — no IPC), with the buttons disabled while busy (the backend also
  refuses a second concurrent run), then the run's OWN total ("This run: N jobs", naming the check's count when it
  differs — the run re-lists) with per-result counts, plus every job that did not end cleanly with its
  reason (a kept parsed job is listed, never hidden; a routed-away one reads "current parser stores none
  for this job", not "failed"). Text from the pure `src/jobs/reparse.ts` (tests: `reparse.test.ts`).
  Local state, no store; the look is Anton's live WebKitGTK gate.
- **Settings → MCP** (`src/mcp/McpSection.tsx`, the last card; ADR-027 M2 amendment item 2) — the switch row first:
  the switch (a checkbox, checked only when `McpStatus.enabled === true`), decision 9's data line beside
  it (`MCP_DATA_LINE`: research data — geometries, input headers, energies, output excerpts — goes to the
  AI model's provider when MCP is on), and a status line from the pure `mcpStatusLine`
  (`src/mcp/status.ts`): "This instance serves on `<socket>` — N clients connected." **only** when
  `serving`, otherwise "This instance does not serve: `<reason>`." (the other instance's lock, `MCP is
  off`, `exiting`, a path refusal, …) with "Stopping (N tasks)." while a stop runs. An unreadable row
  (`enabled: null`) is said, not shown as "off". The toggle calls `mcp_set_enabled({ on })`; the status
  (advisory; the 30 s tick can change it) is re-read on mount, after every toggle (failed or not) and
  every 5 s (`MCP_STATUS_POLL_MS`) while Settings is open. A failed read shows the error and drops the
  status rather than showing a stale one; a failed toggle shows "The switch failed: …". Local state, as
  the other Settings cards (no store). Test: `src/screens/SettingsScreen.mcp.test.tsx` (the screen
  whole, `invoke` mocked). The look is Anton's live WebKitGTK gate.
  - **M4a's panels** (ADR-027 M4 amendment items 2–5), under the switch row in the same card, over the
    pure logic below. Local state, no store; the look is Anton's live WebKitGTK gate.
    - **The read count** (`McpSection.tsx`): `readsLine(status)`, then one line per live or closing
      connection (`connectionReadsText`). When this instance does not serve it says so and shows no total
      as how much Claude read.
    - **The grant card and editor** (`McpGrantPanel.tsx`, `McpGrantEditor.tsx`). The card shows the state,
      "N of M jobs charged", "N of M in flight (all grants)", the local expiry, the targets (profile names)
      and the levels, with "read at HH:MM:SS". It re-reads `mcp_get_grant` on every tick of the section's 5 s
      poll (`pollTick`) and on `job:status`; a failed read drops the card and shows the error; a read
      overtaken by a later one is discarded (Revoke's fresh read and the editor's grant count as newer too).
      **Revoke** reads the grant afresh at the click, confirms with
      `revokeConfirmText`, and revokes that grant's id. The editor: target checkboxes ("local" plus each
      `list_server_profiles` entry, none checked at first), a levels list (paste a `!` line and an optional
      block, or "this job's level" from a select of the newest 30 `completed`/`parsed` jobs through
      `mcp_level_from_job`, disabled while it answers so a double-click adds one level; a failed `list_jobs` read
      empties the picker and says "Could not read the jobs, so the picker offers none"; the core's refusal is
      shown as returned, the grammar is not re-implemented),
      `max_jobs`/`max_in_flight` (whole numbers ≥ 1, 5 and 1), and the expiry (preset buttons, 8 h pressed;
      or a custom time: a text date field "date (local)" with the placeholder `YYYY-MM-DD`, an hour select 00-23
      and a minute select 00-55 in steps of 5, not a `datetime-local` input, whose native picker hangs in
      WebKitGTK. `composeExpiryChoice` joins them as `YYYY-MM-DD HH:MM` for `customExpiry`, the one strict
      parser; an empty date is no custom time and the preset rules, any typed date is a custom time that
      un-presses the presets, and pressing a preset clears the date; all three inputs are the editor's own state, so the poll
      does not reset them) with its line before Create ("8 h from Create — about … (UTC+02:00)", the
      DST refusal inline, "this hour occurs twice" in the fall-back hour). Create is disabled for a bad count
      or an expiry that is refused, and runs `createGrantFlow` (a fresh read, the replace confirm only if that
      read shows an active grant, then `mcp_create_grant`); a declined replace creates nothing.
    - **"Cancel Claude's jobs"** (`McpClaudeJobs.tsx`): `cancelClaudeJobsFlow` (the count from
      `mcp_claude_jobs_summary` at the click, the confirm, then `mcp_cancel_claude_jobs`); the button reads
      "Cancelling N…" while the call runs; the report lists each job's outcome (a failure with Rust's
      message) and the skipped drafts. Nothing to cancel: no confirm, no call.
    - **The audit view** (`McpAudit.tsx`): a table of time (local), tool, disposition, job, reasons and
      args, newest first, loaded on mount. Args are collapsed; expanding a clipped row (a late answer only fills a row still loading, so a row hidden or dropped by
      Refresh meanwhile stays closed) fetches the whole
      text with `mcp_audit_row`, an unclipped row makes no call. Unreadable reasons show as "reasons
      unreadable: `<raw>`". "Load older" pages with `next_before_id`; "Refresh" reloads the newest page.
      The disposition column (`dispositionLabel`, `src/mcp/audit.ts`) is Rust's word, or for a row
      with none "app event" when the app wrote it on its own (`tool` starting `app:` — the automatic
      retry's `app:auto_retry` rows, ADR-024 o29) and "outcome" otherwise.
    - Tests: `src/mcp/McpSection.panels.test.tsx` (under `TZ=Europe/Kyiv`).
  - **M4a's pure logic** (ADR-027 M4 amendment items 2–5):
    `src/mcp/expiry.ts` (the grant's expiry: presets 1 h / 8 h / 24 h / 7 d from an injected "now", a
    custom local time split by a strict regex and built with `new Date(y, m-1, d, h, min)` — never
    `new Date(string)` — refused "does not exist — DST" when it does not read back, flagged and shown
    with its UTC offset in the repeated fall-back hour, sent as UTC `YYYY-MM-DD HH:MM:SS`);
    `src/mcp/grant.ts` (the card's labels, "in flight (all grants)", and `createGrantFlow`, which decides
    the replace confirm from a fresh `mcp_get_grant` read at the click); `src/mcp/claudeJobs.ts` ("Cancel
    Claude's jobs": the confirm with item 3's sentence, "Cancelling N…", the report's summary);
    `src/mcp/audit.ts` (the audit table's cells and "Load older"); `readsLine` and
    `connectionReadsText` in `src/mcp/status.ts` (the read count, this instance only, no 0 shown as a
    fact when it does not serve). Each flow takes its commands as injected deps (the `bulk-delete.ts`
    pattern). Tests: `src/mcp/*.test.ts`, the time ones under `TZ=Europe/Kyiv` across both DST changes.

## Editor & templates (`src/editor/`, `src/templates/`)

- **`orca-language.ts`** — a Monarch grammar `orca-inp` highlighting the structural bits: the `!`
  directive line, `%block`/`end`, `#` comments, `* xyz … *` delimiters, numbers
  (int/float/scientific/signed), quoted strings; `ignoreCase` (ORCA is case-insensitive).
  Deliberately structural, not a full keyword list. `InputEditor.tsx` wraps `@monaco-editor/react`
  (vs-dark, full height), registering the language on `beforeMount`. **The `* xyz … *` coordinate
  block is a read-only PROJECTION of the Scene (unit 2d):** the editor stays a plain controlled
  component, and `NewJobScreen`'s Monaco→Scene effect **reverts** any hand-edit of the block (the
  `!`/`%` keyword edits outside it are kept) — the enforcement is at the effect, not a Monaco
  read-only range, so there is no second `* xyz` locator (one: `sceneFromOrcaInput`/
  `injectSceneIntoInput`). See the sync + two-doors detail in `modules/scene.md`.
- **Hover wiring (`orca-hover.ts`, `editor-options.ts`).** `registerOrcaHover` registers the
  keyword→manual hover **provider first** (mandatory), then the "open in drawer" command in a
  `try/catch` (optional — its failure must not vanish the hover), and flips its `registered` guard
  only after the provider registration succeeds. Editor options are pinned in `editor-options.ts`
  (a type-only module, so a wiring test can import it without dragging `monaco-setup`); the
  load-bearing one is **`fixedOverflowWidgets: true`** — without it a hover on the top `!` line
  (line 1) renders inside the editor's `overflow:hidden` guard and is clipped to nothing
  (`debugging/010`). Covered by `orca-hover-wiring.test.ts` (fake monaco, no jsdom): provider
  registered for the same language id `<Editor>` uses, survives the command throwing, flag pinned.
- **`monaco-setup.ts` — critical for offline.** `@monaco-editor/react` defaults to a CDN loader
  (fatal for a desktop app); we pin the bundled package via `loader.config({ monaco })` + Vite's
  base editor worker. The worker import path is **`monaco-editor/editor/editor.worker.js?worker`**,
  **not** `esm/vs/...`: the package `exports` map rewrites `monaco-editor/*` → `esm/vs/*`, so the
  prefixed path double-maps and Rollup can't resolve it (`debugging/001`).
- **`templates/orca-templates.ts`** — 8 hardcoded `OrcaTemplate`s across 4 categories
  (SP / Opt / Freq / Opt+Freq × r²SCAN-3c and B3LYP-D4/def2-SVP), each a complete runnable `.inp`
  with `%maxcore 2000` and an H₂ placeholder — **no `%pal`**: the backend that runs the job supplies
  the rank count (ADR-025; pinned by `orca-templates.test.ts`). **ORCA-correctness:** `%maxcore` is a
  simple directive and takes **no `end`** (unlike the `%pal` block) — the task spec said `%maxcore
  2000 end`; we emit the correct `%maxcore 2000`.
- **Bundle note:** the full `monaco-editor` import pulls all built-in languages (~4 MB / ~1 MB gz),
  and `3dmol` adds ~4 MB. Acceptable for a local desktop app; code-split later (import only
  `editor.api`, split the viewer).

## Input builder form (`src/input-builder/`)

Dropdowns → a valid `.inp`, still hand-editable in Monaco (`form → text` one-way, per ROADMAP; the
`!` line is never parsed back).

- **`orca-options.ts`** (data only, no React) — keyword catalogs: `JOB_TYPES`, `COMPOSITE_METHODS`,
  `FUNCTIONAL_GROUPS` (optgroup'd by rung), `BASIS_SETS`, `DISPERSION`, `RI_METHODS`,
  `SOLVATION_MODELS`, `SOLVENTS` (curated 20), `SCF_CONV`. `OrcaOption = {keyword, label,
  description?, builtInDispersion?}`; an empty `keyword` = "no keyword". Keywords checked vs ORCA 6.1.
- **`build-input.ts`** (pure, unit-tested) — `buildKeywordLine(state)` and `buildOrcaInput(state,
  geometry)`. Encodes the domain rules (`orca/input-format.md`): composite methods emit **only** their
  name (no basis/dispersion/RI — disabled in the UI); RI auto-adds the aux basis (`def2/J` for
  RIJCOSX/RI-J, `def2/JK` for RI-JK) on a def2 basis; canonical order
  `method basis auxbasis RI dispersion solvation jobtype scfconv`; `%maxcore` no `end`, `%pal` with
  `end` — and `%pal` is emitted **only for an explicit `nprocs`** (`!== null`, never truthiness; auto
  emits none, ADR-025); solvation `MODEL(solvent)`. **`functionalHasBuiltInDispersion`** looks a functional up in
  `FUNCTIONAL_GROUPS` and skips the standalone dispersion token for functionals that bake it in
  (`wB97X-D4` — `-D4`; `wB97M-V` — VV10 `-V`), so `! wB97X-D4 … D4` can't double-count; the form
  disables the Dispersion dropdown with "Included in the functional" for those.
  - `geometry` is a **`Scene | null`**: a Scene supplies canonical merged coordinates and
    **overrides** the header charge (`totalCharge`) and multiplicity (`scene.multiplicity`); null →
    placeholder. `DEFAULT_BUILDER_STATE`: r²SCAN-3c composite, Opt+Freq, TightSCF, gas phase, 0/1,
    **nprocs `null` (auto — no `%pal`)**, maxcore 2000. `BuilderState.nprocs` is `number | null`
    (a required key). `parseNprocsText(raw)` turns the form's raw text into `{kind:"auto"}` (trimmed
    blank), `{kind:"explicit", nprocs}` (ASCII digits, a safe integer > 0) or `{kind:"invalid"}`
    (0, a sign, a decimal point, an exponent, other text). The derived producers (OptTS, GOAT/IRC
    re-opt, CREST re-opt) spread the defaults, so they are auto and never inherit a source's `%pal`;
    their `%maxcore` is **not** the default's 2000. The fan-out builders (`buildReoptInput`, so
    `buildConnectivityChildren`, and both paths of `buildOptTSInput`) take it as a **required
    argument**, `maxcoreMib`, and assert it back (ADR-024 o27.3, "The fan-out core"); only the CREST
    cluster buffer reads the local accessor (`localMaxcore()`, o26.13.4).
- **`InputBuilderForm.tsx`** — collapsible, **Scene-driven**: it derives a (single-fragment) Scene
  from the current buffer via `sceneFromOrcaInput`. With a Scene present, **Charge is read-only**
  (`totalCharge(scene)`, a "Σ of N fragments" caption), **Multiplicity stays editable** (written into
  the Scene before generate), and an inline **electron-parity warning** (`checkElectronParity`)
  appears under the numeric row — informational, Generate still works. The composite-vs-functional
  radio disables the basis/dispersion/RI selects; the solvent select is disabled in gas phase. A
  **live `!`-line preview** (`buildKeywordLine`) is the learning element. Generate → `onGenerate(
  buildOrcaInput(state, scene))`. The **nprocs field** keeps its raw text (`nprocsText`;
  `type="text" inputMode="numeric"`, placeholder "auto", a one-line hint); `state.nprocs` is set only
  from a valid `parseNprocsText` (blank → `null`, a positive integer → that number). Invalid text shows a
  `role="alert"` line (the parity warning stays `role="status"` and never blocks) and **disables both
  Generate controls** — "Generate Input" and, for `NEB-TS`, `NebBuilderSection`'s "Generate NEB input"
  (its `canGenerate` takes the form's `nprocsValid` prop); `generate` also refuses while invalid. An
  invalid value is never emitted and never becomes auto. The **`%maxcore` field's default** follows
  the New Job screen's Run On target (prop `runTarget`, ADR-024 o26.5, o26.13.1):
  `builderMaxcoreDefault` — this machine → the fan-out accessor's local fitted value
  (`useLocalMaxcore()`, 2000 until it loads), a server → 2000 — and only **while the user has not
  touched the field** (`maxcoreTouched`); a typed value is never overridden, by a target change or a
  late cache load. NEB-TS builds from the same form state, so it takes the field's value. The method-family selector + per-family controls are the reusable
  **`<MethodPicker>`** (the form consumes it via a `leading` slot for Job type — a no-behaviour-change
  extraction pinned byte-for-byte by `InputBuilderForm.test.tsx`); the same control gains an "Inherit
  from source" default at the OptTS-refine sites. See [method-picker.md](method-picker.md).

## Scene store & the geometry-editor UI

Geometry flows through `useSceneStore` (Zustand, `src/scene/store.ts` — the app's first store, ADR-008
#10), **not** the raw `content` string. The store contract and the two-way Scene↔Monaco sync are in
`modules/scene.md`; here is how `NewJobScreen` and the rail wire to it.

- **`NewJobScreen`** selects `scene` / `resetNotice` (+ actions) from the store and runs the two
  ADR-008 #6 sync effects: Scene→content injection (`injectSceneIntoInput`, guarded against echo) and
  a 500 ms content→Scene debounce (`xyzMatchesScene`, float compare). Loading paths build fragments:
  Import → an `import` fragment; SMILES → a `smiles` fragment (`sceneFromXyz`, charge from RDKit); Use
  a library molecule → a `library` fragment (on mount); each goes through `placeFragment` +
  `addFragment` (one road — `placeFragment` on an empty scene is the identity, so the first molecule
  and later reagents share code). **The mount never resets the scene store**: it only consumes a seed
  (`applySeed`, in a `useLayoutEffect` so an applied seed is in place before paint), so a tab return
  shows the scene and its history as they were. SMILES and structure-file import capture the draft
  generation before their `await` and drop a result that arrives after a reset or seed, with a notice.
  `formula` is a draft field apart from the scene (RDKit metadata for the library record, orthogonal
  to Scene geometry). **Save to Library** stores
  the canonical `mergeToXyz(scene)` + charge/mult read from the live `* xyz` header, filed in the
  destination picker's current value (`pickedGroupId`; the button waits until the destination is ready), and
  the banner names the path ("Saved to library in
  ‹path›" / "— No project"); it neither records last-used nor releases the pick (ADR-030 "Clarifications at
  U3", item 1).
- **Reset notice** — a `.banner.warn` with Undo (`undoReset`) / Dismiss (`dismissResetNotice`), shown
  **only** when a manual coordinate edit merged **>1** fragment (a single-fragment collapse is a
  geometric no-op, so it stays silent).
- **`FragmentList.tsx`** (sidebar, below the 3D view) — one row per fragment: the shared
  `fragmentColor(index)` swatch (fragment 0 → a neutral swatch + "CPK" label, honestly flagged),
  an inline-editable name (uncontrolled, commits on blur/Enter → `renameFragment`, no per-keystroke
  store write), atom count + signed charge, a remove button; a totals line, and a note that removing
  fragment 0 recolours the next. Per-fragment **"Find conformers"** (`onFindConformers`) — see GOAT.
- **Add-Fragment panel** (`openSection: "add"`) — sources: **Reagents** (`FRAGMENT_LIBRARY`
  chips, `title` = provenance), **Import file**, **SMILES**, **Paste xyz** (unit 2d — a textarea →
  `sceneFromXyz` → add; soft failure on unparseable xyz), **From library** (`list_molecules`, lazy).
  All run `addFragmentToScene(f) = placeFragment(currentScene, f) → addFragment` — including **Paste
  xyz**, which is door 1 of the read-only coordinate block (the typical way coordinate hand-editing
  survives, as a fresh fragment). **Replace input** (door 2, a button by *Save to Library*) is the
  one-shot escape: a confirm → *Unlock editor* → paste a different calculation → *Adopt input*
  (`seedScene(text-adopt)`, fresh log); the block re-locks after. Both doors are detailed under the
  Scene↔Monaco sync in `modules/scene.md`.
- **`AtomInspector.tsx`** (viewer column / rail, under the viewer, above `FragmentList`) — for the
  **last** picked atom: `atom N of <fragment> (<element>)` via `describeAtom`, x/y/z to 4 dp, and
  `local index N · global index N (both 0-based)` (0-based is the settled `%geom` constraint base —
  `wiki/orca/constraints.md`). At ≥2 picks, a readout line: the atom chain in **click order** with
  the value — `H···B  1.234 Å`, `104.5°`, `dihedral 178.9°` (distance uses `···`, angle/dihedral use
  `–`), a prominent **`inter-fragment`** badge when the two atoms are in different fragments (the
  future reaction coordinate), the angle vertex being the **middle pick**. A click-ordered chip row
  with fragment-colour swatches; a `Clear` button; **Esc** clears too. Also hosts **"Constrain
  selection"** (below). **Selection state lives in `NewJobScreen`**, not the store (the store stays a
  pure geometry wrapper): picks are stable **`AtomId`s** (2c2), go through `toggleAtom`, and on every
  scene change the pick list is pruned by `filterSelection` (per-atom, id-based — keeps every id
  still present). Removing an UNRELATED fragment leaves the selection intact; the old positional
  guards (`selectionSurvives`/`validateSelection`, which had to clear on any composition change) are
  gone — the preservation dividend of the AtomId pipeline (see `modules/scene.md`).
- **Viewer toolbar** (an overlay in the viewer's top-right, so it travels into fullscreen): a
  **"Numbers"** checkbox (drives `showAtomNumbers`, local `showNumbers` state, shown only when a scene
  is present), a **Theme `<select>`** (Dark/Black/Light/White → `changeTheme` sets `themeId` and
  persists `set_setting("viewer_theme", id)`; loaded on mount from `get_settings`; passes
  `viewerTheme(themeId)` to `MoleculeViewer`), and an **Expand/Exit** button (toggles `fullscreen`,
  which only adds a fixed-position class — no remount; see `modules/visualization.md`).
- **Esc precedence** — ONE keydown handler with an explicit branch read from a `fullscreenRef`: in
  fullscreen Esc exits fullscreen and leaves the selection alone; otherwise it clears the selection.
  One Esc = one action, a code branch (not a race between two mounted keydown effects).
- **Fullscreen rail** — the `.viewer-column` (viewer panel + a `.viewer-rail` holding AtomInspector +
  FragmentList + EditPanel + ConstraintPanel) is one shared DOM structure; a **Hide/Panel** button
  collapses the rail in fullscreen (not persisted). Layout detail in `modules/visualization.md`.

### Edit mode (`EditPanel.tsx`)
In the Atom section of the rail; all decision logic is in the pure `scene/edit-plan.ts`
(`modules/scene.md`), the panel does only `fetch` + state.

- **The mask is VISIBLE before Apply** — whenever `planEdit` is `ready`, `NewJobScreen` passes
  `plan.mask` to `MoleculeViewer` and the moving fragment glows. The panel names the rotation pivot:
  `Set angle · moving BH₄⁻ · vertex C #12` / `… · axis C#12–O#14` (`pivotLabel`). A calm **"chain read
  in reverse so the reagent moves"** line when `plan.reversed`, and a **"Move X instead"** button when
  `plan.alternative` exists (flips `NewJobScreen`'s `preferAlternative` → `swapToAlternative` → the
  other fragment glows and moves; resets on selection/scene change).
- **Fields:** `ready` → the op, current value, a target `<input>` (pre-filled with the current
  value), the unit, Preview / Apply; `unavailable` → the reason as calm text, no buttons;
  `needs-split` → the wait state below.
- **Preview touches ONLY the viewer** — it POSTs to `/geometry/set-internal` and hands the result up
  as `previewScene`, which the viewer renders (`scene={previewScene ?? scene}`). The store Scene and
  Monaco are untouched until Apply, so a keystroke in the target field never runs the Scene↔Monaco
  sync + collapse. Preview resets on selection change, scene change, or Cancel.
- **Apply** validates on our side (`applyResponseIssue`: static atoms unmoved `< 1e-6`, count matches
  — else refuse with a message), builds the new Scene (`applyResponseToScene` → `replaceFragmentAtoms`),
  then `setScene` (the normal Scene→Monaco injection). A one-step **Undo** notice restores the
  pre-edit scene.
- **Intra-fragment (`needs-split`)** — the one place the panel isn't purely local. **`NewJobScreen`
  owns the resolution** (it already orchestrates preview/undo/mask): a **race-guarded** effect (keyed
  on op+indices, cleanup sets `cancelled`) POSTs `plan.cut`/`plan.moving`/`plan.within` to
  `/geometry/rotatable-mask`; **a stale response (selection changed mid-fetch) is dropped**. The one
  resolved mask drives BOTH the glow and `set-internal`. `EditPanel` takes it as
  `splitMask`/`splitResolving`/`splitError`, shows `Internal edit · rotating about C#12–C#14`
  (`bondLabel`) + "finding the rotatable atoms…" while waiting, and surfaces a **422** (ring bond,
  cut/moving outside `within`) in the sidecar's own words via `.edit-error-severe`.
- **Errors, human-readable:** sidecar not ready, 422 (the detail text), 500 (a real post-condition
  breach — `.edit-error-severe`). Direct sidecar `fetch` to `http://127.0.0.1:{port}` from
  `get_sidecar_status` (SMILES and convert go the same way; the shared `src/sidecar-client.ts`
  `postSidecar` + `describeSidecarError` translate 404/422/5xx/network so no caller shows a bare "Not
  Found").

### Constraint panel (`ConstraintPanel.tsx`)
A section in the rail; its **only source is `parseConstraintsBlock(content)`** — no local constraint
state, so a block hand-edited in Monaco shows up verbatim. Each row: the type badge (B/A/D/C), the
atoms in our terms (`describeAtom`, "C#12 (Ibuprofen) ··· B#33 (BH₄⁻)"), the set value **and** the
current measured value (`measureSelection` / `formatMeasurementValue` — a set-vs-now divergence is
information, not an error), and a `×` that deletes the row by re-`injectConstraints`-ing the rest.

- **"Constrain selection"** (in `AtomInspector`, active for a 2/3/4-atom pick, kind by length via
  `constraintFromSelection`) adds a constraint **without a value** (freeze as-is), with an optional
  value field. It calls `NewJobScreen`'s `constrainSelection`, which parses the text, appends (dedupe
  via `sameConstraint`), and writes through `injectConstraints` — **one data path**; the panel
  re-reads the text.
- **Range guard.** `constraintIndexIssues(cs, atomCount)` marks bad rows red (bad indices named) and
  `NewJobScreen` **blocks Create and Create & Run** on a non-empty result (`canCreate` false, and
  `create()` refuses even if called) — **the one place the app refuses to run on input content**,
  because ORCA does not range-check a constraint index and **segfaults** on a bad one, and the job's
  input is immutable once created. The message names the count, the valid range, and that ORCA
  segfaults.
- **Composition guard.** Using the existing `compositionSignature` (no second notion), a ref tracks
  the last signature; when it moves while the text has constraints, a warning above the panel lists
  what each constraint names **now** (element + fragment, or "out of range"). We do **not** rewrite
  or remap — "the same atom after a removal" has no operational definition (the same call the
  selection's `filterSelection` makes). Clears on Dismiss or when no constraints remain.
- **Non-destructive rewrite.** The panel reads `inspectConstraintsBlock` → `absent` / `parsed` /
  `unrecognised`; on `unrecognised` (a `#` comment inside the block, or an unparseable token) it goes
  **read-only**, disables add + delete + "Constrain selection" + the xtb button, and never calls
  `injectConstraints` — so nothing is rewritten. Numbers are preserved as typed (`90.0`) via
  `valueText`.

### xTB pre-optimize button
In the rail, below the constraint panel. Relaxes the whole scene with GFN2-xTB while holding the
text's constraints, then replaces all coordinates.

- Constraints come from the text (the `parsed` cs passed straight to the Rust `xtb_optimize`); on an
  `unrecognised` block the button is **disabled with a reason**.
- **Running state + cancel:** the button shows "Pre-optimizing…" and a **Cancel** (`xtb_cancel` →
  killpg + sweep); `xtb-progress.ts` `formatXtbProgress` renders the `xtb:progress` cycle + a ticking
  clock, so a pre-cycle stall is visible at once.
- **Applying the result:** `replaceAllAtoms(scene, parseAtomLines(result.xyz))` (count + element
  order invariant), then `applyEdit` — so **Undo rides the exact same one-step mechanism as edit
  mode** (the "Edit applied · Undo" notice). A success line reports the wall time and the held
  deviations ("held distance ±0.011 Å"). A **stale-result race** (a result arriving after the scene
  changed) is guarded by `xtbResultApplies` — the launch scene is captured and the result applied
  only to that exact reference, else discarded.

### SOLVATOR cluster panel
- `src/solvator/solvatorCluster.ts` (pure): `inputHasSolvator` (the TS twin of Rust's
  `input_has_solvator`, pinned by the shared `input_has_solvator_cases.json`), `clusterScene` (solute =
  fragment 0, solvent = fragment 1), `clusterHeader`, `clusterXyzText`.
- `src/solvator/SolvatorClusterPanel.tsx` — on `JobDetailScreen` beside the GOAT ensemble panel; reads
  `read_solvator_cluster` once on a terminal-success SOLVATOR job, hides on `null`, shows a refusal as
  an error banner, renders `MoleculeViewer`, offers "Save .xyz". Display only (`results-ui.md`).

### GOAT conformer search
- **"Find conformers"** (per-fragment, in `FragmentList`) creates + runs a normal job:
  `input_content = goatInputForFragment(fragment)` (`%pal` inserted by the backend's
  `align_pal_nprocs` at submit, uniform with every job), `scene_json` = a **single-fragment** scene of
  that fragment (`modules/scene.md`), title `Conformer search — <name>`. An honest cost caption sits
  under the list (GOAT is slow, holds the queue).
- **Ensemble panel** (`JobDetailScreen`) — on a *completed* GOAT job it lazily calls `read_job_ensemble`
  (`input.finalensemble.xyz`) + `parseEnsemble`; non-GOAT jobs show nothing. Lists conformers with
  **ΔE in kcal/mol** (`deltaEKcal`; `NaN` → a dash) + **Population** (`boltzmannWeights`, xTB/GFN2-level,
  298.15 K) and a **Cumulative** running total down the energy-sorted list + the absolute Eh secondary;
  the selected one renders in a memoised `MoleculeViewer`. Populations are **derived at render, never
  stored** (a cached scalar drifts); a `NaN` weight shows a dash. The cumulative is what D2's k-selection
  ("how many conformers to DFT re-optimise") reads. Count comes from the *file*, not the log summary
  (`goat.md`). Stage D unit D1 — see `log.md` [2026-08-08].
- **"Re-optimize top-k at DFT"** (same panel, Stage D unit D2a) — fans out `k` queued DFT re-opt
  children over the lowest-energy conformers (`buildReoptInput` → `create_reopt_job` → `submit_job`);
  each child claims `job:<goat>/goat:<index>` and one created without a recorded source gets a warn line
  under the report.
  Controls: k (with the cumulative-% at k shown), method, an Opt+Freq/Opt-only mode toggle, and an SMD
  toggle+solvent. Each child inherits the source's charge/multiplicity (the anion footgun, rule #9);
  a mismatch aborts the whole fan-out before any job is created. Owner page:
  `modules/conformer-reoptimization.md`.
- **"Use this conformer"** (and the D3 DFT carry) — `planConformerApply` decides and `handOffConformer`
  acts: **replace** the draft's own fragment in place (a logged, undoable op; the scene store survives
  the New Job → detail nav) → New Job with no seed; **new** → nothing is written in Job detail, the
  single-fragment scene goes to New Job as a `conformer-scene` seed (a draft with work gets the
  prompt); **refuse** → a banner, no throw, on a composition mismatch.

### Job iteration
**New iteration** (a `JobDetailScreen` button, shown whenever a job is loaded — cloning a running job
is fine, only its input is taken) → `onIterate(job)` → `App` navigates with an `iteration` seed. Applying
it sets the title `${job.title} (iteration)` and `content = job.input_content`, installs the scene log
via **`restoreSceneLog`** (`modules/scene.md`), and leaves the frame seed `pending`. The frame-seed
effect runs on every mount while it is `pending` (debugging/022) and lets the draft module land the
last frame, refuse, or keep a genuine single point; a frame that cannot be built is refused with a
banner naming it.
A `snapshotRejected` state drives a `.banner.warn` **only** when a snapshot was present but discarded
(didn't match the input); a plain `scene_json = NULL` job shows **no** note. `create_job` is the one
write path: `NewJobScreen.create()` passes `sceneJson: scene ? serializeScene(scene) : null`.

**Invariant — carry-forward ≡ the parent's converged OUTPUT (`debugging/021`).** `content =
job.input_content` and the `restoreScene` snapshot are the parent's creation-time **SEED**, NOT its
converged output (for an OptTS they differ: seed forming C–C 2.364 Å vs converged 2.289 Å). So the sync
restore is only a **fast placeholder**: an async effect fetches `read_job_results(parent)` and, via the
pure `src/scene/carryForward.ts`, **resolves** the carry-forward:
- a **converged optimization** → a **fresh** scene from `results.final_geometry` (the same source the
  viewer / `finalGeometryXyz` use ≡ `input.xyz` ≡ last `_trj.xyz` frame), the parent's edit log NOT
  carried (variant a — it produced the seed, not the output), a green banner + a `# geometry: converged
  output of job <id>` provenance comment in `content`;
- a **scan / NEB / non-converged / no-result** source → an **honest refusal** (`.banner.warn`), never a
  silent seed (reuses `results.converged`, the convergence verdict);
- a **single point** → no change (its final geometry is its input).
`geometryMatchesFinal` is the **defense-in-depth guard**: the carried geometry must bit-match the parsed
final frame; the seed (2.364) is rejected. Only New iteration leaked — Export geometry / "Use best
(DFT)" / every derived spawn already read `results.final_geometry`.

## New Job draft store (`src/screens/new-job-draft.ts`) — ADR-026

The draft store holds what New Job keeps across a tab switch. Its Zustand store is `useNewJobDraft`,
session-only and never persisted. It sits beside `NewJobScreen` because it is that screen's state
lifted out of the component. `NewJobScreen` reads and writes every draft field through
`useDraftField(key)` (a `useState`-shaped pair over `setField`); `InputBuilderForm` keeps `builder`,
`maxcoreTouched` and `nprocsText` there, and `NebBuilderSection` its endpoint picks. Transient view
state (selection, previews, dock and accordion, busy flags, notices) stays local. When the generation
changes (a cleared draft, an applied seed), one layout effect clears the previous job's selection, edit
preview, rotate preview and axis, guided placement, the coordinate and drag-fallback notices, the
Replace-input confirm, the "Saved to library" banner, the xtb note and error, and the error banner. The dock and
accordion, busy flags and the draft notice are not touched.

- **The draft is a pair.** The draft is this store plus `useSceneStore`. The store holds **no scene
  and no log** (ADR-017: one source of truth). The module's functions are the only places that
  change both stores together.
- **Two slices, cleared differently.**
  - The **work slice** (`DraftWork`, `initialWork()`) holds:
    - `title`, `content`, `selectedTemplateId`, `pendingNeb`, `smiles`, `formula`;
    - the NEB endpoint picks `nebReactantId`/`nebProductId`;
    - `sourceGroupId` + `sourceKind`: the group of what the draft was seeded from — an iteration's job, a
      conformer seed's GOAT job or re-opt child (`"job"`: "source job's group"), or a library molecule filed in
      a group (`"molecule"`: "the molecule's group", ADR-030 "Clarifications at U3", item 6) — the destination
      picker's suggestion #1, never the default; null for an ungrouped molecule or no seed;
    - the iteration context: `iterSource` (the job), `iterFrames`, `selectedFrame`,
      `iterFrameSeed`, `carryBanner`, `carryRefusal`, `snapshotRejected`, `logRejected`;
    - `replaceMode` + `replaceSnapshot`;
    - `constraintCompWarn` + `lastConstraintSig` (ЗАХИСТ 2);
    - `formalCharges`, `hiddenBonds`, `showCationBonds`.
  - The **preferences slice** (`DraftPreferences`) holds `builder` (`BuilderState`),
    `maxcoreTouched`, `nprocsText`, `runTarget` + `runTargetTouched`, and `pickedGroupId` +
    `groupTouched`. The group pick is the one preference that does **not** survive everything: a seed
    and a successful create release it (below).
  - `setField(key, valueOrUpdater)` sets one field of either slice. A no-op update keeps the state
    reference.
- **`resetDraft()` is the only clearing path.** It sets the work slice to `initialWork()` (fresh
  `Map`/`Set`), clears the scene store with `seedScene(null, …)` and bumps `generation`. It keeps the
  preferences with their touched flags, and it keeps `consumedSeedId`. An untouched preference keeps
  following its live default through the screen's effects, so nothing derived is reset to a
  constant.
- **`isDraftEmpty(draft, sceneState)`** counts as work a non-blank (trimmed) title or text, a
  non-null scene, or a non-empty log (a scene undone to nothing still has history). Preferences never
  count.
- **Seeds.**
  - `DraftSeed` is one of `molecule` / `iteration` / `conformer-scene`. `mintSeedId()` is a
    module-level monotonic counter.
  - `applySeed(seed, seedId)` returns one of three outcomes:
    - `"ignored"`: the id is at or below `consumedSeedId` (StrictMode's second mount, a tab return).
    - `"applied"`: the draft was empty. The draft is reset, then the seed is written.
    - `"ask"`: the draft has work. **Nothing is touched.**
  - `resolveSeedPrompt(seed, seedId, "replace" | "keep")` answers the prompt. Both choices consume the
    id.
  - Writing a seed is the former mount effect. Every kind first **releases the group pick**
    (`groupTouched = false`, `pickedGroupId = null` until the screen resolves the default, `groupPickRev`
    bumped — ADR-030 "Sticky picks"); "Keep draft" writes nothing and so keeps the pick.
    - molecule → a `library` fragment plus its title and formula;
    - iteration → `restoreSceneLog` installed, the title `… (iteration)`, the job's input,
      `iterFrameSeed = "pending"`, `sourceGroupId = job.group_id`;
    - conformer-scene → `seedScene(scene, "new-iteration")`, `sourceGroupId` from the seed's optional
      `sourceGroupId` (Job detail fills it with the GOAT job's group, or the re-opt child's for the DFT
      carry).
  - `seedLabel(seed)` names the seed in the prompt.
- **The iteration frame seed is a state** (`none | pending | landed | refused`), not a once-per-mount
  event. This guards against debugging/022 coming back.
  - `iterFrameSeedTask()` returns `{gen, job}` only while the state is `pending`. It is read-only, so
    an unmount before the result leaves the state `pending`, and the next mount runs the task again.
  - `resolveIterFrameSeed(task, results)` moves the state on:
    - a trajectory → the last frame is seeded with its banner and provenance comment → `landed`;
    - a genuine single point → `landed` silently;
    - an optimization with no trajectory, or a scan / NEB / no result → `refused` with
      `carryRefusal`;
    - an older generation, or a state no longer `pending` → `stale`, and nothing changes.
    - a last frame that cannot be built into a geometry (`finalGeometryXyz` throws, or `sceneFromXyz`
      returns null) → `refused`, with a `carryRefusal` naming the frame and saying the geometry shown
      is the INPUT SEED. `iterFrames`/`selectedFrame` are written only after the frame was built.
  - `selectIterationFrame(i)` is the picker's re-pick. The state stays `landed`; a frame that cannot
    be built leaves `selectedFrame` unchanged and returns its refusal for a notice.
- **Generation guard.** An async path calls `captureGeneration()` before its `await` and
  `isCurrent(gen)` before writing. A mismatch means a reset or seed happened in between, and the
  result is dropped.
- **The destination group** (ADR-030 §2; the picker itself is `modules/groups-ui.md`).
  - `pickGroup(id)` is the user's pick: the value, touched, `groupPickRev + 1`.
  - `nebRouteOf(d)` is the NEB route of a create (a pending payload AND a NEB keyword); `create()` and
    `draftDestinationContext(d)` (`neb` | `iteration` | `blank`) both use it, so the route and the
    picker's context cannot disagree. `draftDefaultInput(d, recent, activeProjectRootId)` builds
    `resolveDefaultDestination`'s input short of the group list (the iterated job's group,
    `pendingNeb.reactantGroupId`, the recents, and the **verified** active project's root from
    `useActiveProjectRootId()` — `null` for all projects). While untouched, a screen effect writes the
    resolved default into `pickedGroupId` once `list_groups` and the recents have loaded, and again when the
    active project switches (the root is in the effect's inputs); a touched pick is not rewritten.
  - `releaseGroupPickAfterCreate(start)` runs after a create that **clears the draft** (Create / Create &
    Run — not "Find conformers", which keeps the draft and the pick) **and its group assignment**
    succeeded: it
    clears `groupTouched` only when `groupPickRev` still equals the start's — a pick made, or a seed
    applied, while the create was awaited is newer and is kept. The value stays (it is now the newest
    last-used destination). It is bound to `groupPickRev`, not to the generation, because the create's
    own `clearAfterCreate` bumps the generation.
- **Create.**
  - `captureCreateStart()` reads everything `create()` uses: the generation, title, content,
    `pendingNeb`, scene/log, Run On, the group pick, `groupPickRev`, and whether the draft is an
    iteration (`iterating`). "Find conformers" captures it at its click too.
  - `clearAfterCreate(start)` resets only if the generation and the `title`/`content`/`scene`
    **references** are unchanged. Otherwise it keeps the draft and returns the reason for a notice.
  - `create()` captures at its start, clears right after the create call returns (a failed create
    keeps the draft), then files the job (`fileCreatedJob`: `resolveGroupAssignment` with `{ neb }` →
    `move_job`; then `shouldRecordRecent` → `rememberDestination`; then `releaseGroupPickAfterCreate`)
    and opens the detail with the captured Run on. A failed `move_job` still leaves the draft cleared but
    records and releases nothing; its error names the job and, for Create & Run, says it was not run.
- **Re-validation on mount.** Both helpers act only on a **successful** list (`ListResult`; a failed
  read is never an empty list) and only on a **touched** pick. They return a patch plus a notice, or
  `{changed:false}`. The group list is read through `useGroupListReload` (`modules/groups-ui.md`), so it is
  re-read on every `groups:changed` (the agent renamed or moved a group: the closed picker and "Will be
  created in" follow) and `revalidateGroup` runs on each new list; a failed re-read keeps the previous
  list and the untouched default, only the latest answer applies, and the pick (an id) is kept.
  - `revalidateRunTarget(prefs, profiles, settings)`: a gone or disabled target is replaced by
    `resolveRunTarget`, and touched is reset. It never writes `last_run_target`. An untouched target
    stays `loadRunTarget`'s job and follows its preselect silently. New Job calls it from
    `loadRunTarget`'s `profiles(list, error, settings)` callback, which runs before the touched check,
    so an un-touched choice is preselected in the same load.
  - `revalidateGroup(prefs, groups, defaults)`: a deleted group makes the pick untouched again, holding
    `resolveDefaultDestination({ ...defaults, groups })` (the last-used list and the iterated job's group
    are among `defaults`, each tier checked against the loaded list), with the notice "…the destination
    is back to its default".
  - **A kept pick is shown as itself while its list is not loaded** (`unlistedPick`, Anton). While
    `list_server_profiles` is loading or after it failed, a non-null `runTarget` missing from the
    options gets its own option "‹id› — profile list not loaded", so the select never shows Local for a
    job that will go to a server. The group picker does the same through `<GroupPicker listLoaded>`
    ("‹id› — group list not loaded"). Nothing is blocked; once a list loads, re-validation owns the
    case.
- **`builderStateOnOpen(remembered, content)`** keeps every remembered builder field except charge
  and multiplicity. Those are re-read from the `* xyz c m` header, falling back to the defaults when
  there is no header. Rule #9: a remembered multiplicity is never applied to a changed geometry. The
  form computes its opened state once (an untouched `%maxcore` takes the Run on default in it, so the
  remembered value never shows) and writes it to the draft before paint.
- **`handOffConformer(plan, provenance, multiplicity, label, sourceGroupId)`** is the Job detail side of
  "Use this conformer" (above); `sourceGroupId` rides on the `new` branch's `conformer-scene` seed.
- Tests: `new-job-draft.test.ts` covers the pure gates of ADR-026 item 12 and
  `NewJobScreen.draft.test.tsx` the component gates (Monaco, 3Dmol, the Tauri bridge and the sidecar
  mocked; unmount → remount field by field, create, New draft, the seed prompt, `<StrictMode>`). Each
  gate has a negative control shown to go red (`wiki/log.md`, 2026-11-19). The live WebKitGTK gate is
  Anton's.

## Convergence dashboard (`src/convergence/`)

A learning instrument on Job detail: watch energy per cycle and the criteria live instead of reading
the log. `types.ts` mirrors `src-tauri/src/convergence.rs` (`ScfPoint` / `Criterion` / `OptPoint`,
the `ConvergenceEvent` union on `kind: "scf" | "opt"`, `ConvergencePayload`).

- **`ConvergenceDashboard.tsx`** (props `events`, `status`, `variant`) — three sections, each shown
  only with data:
  - **A. Progress indicator** (real state, not a fake %): Opt → `Optimization cycle N · M/T criteria
    met` + a bar + a ✓/✗ chip per criterion; single point → `SCF iteration K`; Freq → nothing.
  - **B. Energy per cycle** (recharts `LineChart`, ≥2 points) — Y auto-domain, ticks 6 dp; tooltip
    adds ΔE-from-previous in kcal/mol (×627.509).
  - **C. Criteria vs tolerance** (recharts, **log Y**) — a line per gradient/step criterion with a
    dashed `ReferenceLine` at its tolerance; `Energy change` excluded (signed, different scale — it
    lives in the progress indicator).
  - **GOAT `variant: "goat"`** — the head reads `Conformer search · inner optimisation, cycle N · m/5
    criteria met` with a grey "one candidate of many — overall GOAT progress is not shown", and **the
    progress bar is hidden** (a full bar with minutes of search still ahead was misleading); the chips
    stay. `JobDetailScreen` passes `isGoatInput(job.input_content) ? "goat" : "standard"`. The unused
    `status` prop is left alone (one prop, one meaning).
- **WebKitGTK / recharts:** `ResponsiveContainer` measures **0×0** in WebKitGTK, so a
  `useContainerWidth` ResizeObserver passes an **explicit pixel `width`** (+ fixed height) to each
  `LineChart`; no `ResponsiveContainer`.
- **Integration:** the `job:convergence` listener is attached before submit (listeners-first);
  `read_job_convergence` backfills after listeners attach, seeding only if live events haven't arrived
  (same order/guard as the log). The dashboard sits in a collapsible accordion above the log console,
  expanded while the job is active, collapsed once finished; its body is `max-height: 58vh; overflow-y:
  auto` so it never crushes the log below.

## Output console, viewer & search

Two output modes on Job detail (toggled by a `Live log | Browse file` control; any successful search
with hits auto-switches to Browse):

- **Live** (default) — the streaming `<pre className="log-console">`. Appending 50 lines / 100 ms to a
  `<pre>` is cheaper than to a Monaco model, and its autoscroll is already tuned. **Backfill:** for a
  non-draft job, `read_job_output(id)` seeds the console after listeners attach, guarded
  `setLines(prev => prev.length ? prev : existing)` so live events win (a running job can briefly
  duplicate a few lines — accepted). Shows an `energy … Eh · time …` line once results exist, and an
  **Open Folder** button (`open_job_folder`) when `job_dir` is set.
- **Browse** — `OutputViewer.tsx` (`@monaco-editor/react`, offline via `editor/monaco-setup`):
  `plaintext` (no ORCA grammar), `readOnly`, `wordWrap:"off"` (ORCA output is columnar), minimap on.
  **Absolute line numbers when truncated:** `lineNumbers: n => n + firstLineNo - 1`.
  `forwardRef` + `useImperativeHandle` expose `revealFileLine(fileLineNo, colStart?, colEnd?)` and
  `setHits([])`; mapping `monacoLine = fileLineNo - firstLineNo + 1`, and `< 1` (a hit above the
  loaded tail window) returns `false` with the panel noting "above the loaded window". Decorations via
  `createDecorationsCollection()` (not the deprecated `deltaDecorations`): `.hit-all` for all hits,
  `.hit-current` (inline) + `.hit-current-line` (whole line) for the current one. Calls made before
  `onMount` are buffered and flushed on mount. **Lazy:** `read_job_output_for_viewer` runs only on the
  **first** Browse entry (not on opening a job); a running job's Browse shows a **Reload** button +
  `snapshot at HH:MM:SS`. Both modes stay mounted after the first Browse and switch via `display` so
  Monaco isn't rebuilt.
- **`OutputSearchPanel.tsx`** — a box, `regex` / `Aa` toggles, and preset chips (fill + flag + search
  in one click). A search runs with `context_lines: 0` (no excerpt payload), stores the hit list,
  triggers Browse, and drives the viewer via effects keyed on the viewer handle (no mount-timing
  race). `Prev`/`Next` step **cyclically**; a `i+1 / total` counter (`i+1 / 500 of 637` when
  truncated) + the current `line N`. **Keyboard:** `Enter` searches (or steps to the next hit if the
  query is unchanged), `Shift+Enter` previous, `F3`/`Shift+F3` next/prev whether focus is in the panel
  (container `onKeyDown`) or the viewer (Monaco `addCommand` → a `navRef`).
- **Coordination:** `JobDetailScreen` owns `mode`, the lazily-loaded `viewerContent`, the viewer
  handle (`viewerApi`, set via a callback `ref`), and the `navRef`; `resetToken` (bumped on Reload)
  clears stale hits since line numbers can shift.

### Job id chip (`src/jobs/CopyId.tsx`) — W1-U

`<CopyId id>` shows the 8-character job id (monospace, the full id as tooltip) and a ⧉ button that copies
the FULL id with `navigator.clipboard.writeText`; no clipboard plugin is installed. It sits in each Jobs
row's title cell and in the job-detail header, and stops click propagation. If the API is absent or the
write rejects, the full id appears in a read-only field, focused and selected, with "press Ctrl+C".
**Live gate passed (Anton, 2026-12-06).** `navigator.clipboard.writeText` works in this app's WebKitGTK
webview: the ⧉ button turned ✓ and the full 36-character id pasted (measured live, 2026-12-06); the Ctrl+C
field is the fallback for a webview where it does not. Logic: [groups-ui.md](groups-ui.md).

## Multi-format import (`src/viewer/import-file.ts`)

The "Import file" button on **both** New Job and Molecules accepts `.xyz,.pdb,.cif,.mol,.sdf,.gen`.
Shared `importStructureFile(file)` + `IMPORT_ACCEPT`: `.xyz` is parsed locally (`xyzToAtomLines`,
no round-trip); other formats send `from_format` from the extension to the sidecar `/convert`
(`to_format: "xyz"`, port via `get_sidecar_status`), then the same `xyzToAtomLines` path. Throws
`Error(message)` on any failure, shown in each screen's existing banner; the editor/draft is only
touched on success. On New Job the result becomes a fragment added via the scene store; on Molecules
a standard xyz via `atomLinesToXyz`.

**Charge and multiplicity of an imported file** (`src/viewer/import-charge.ts`, W1-U). An xyz file
carries neither, so the import step asks for them instead of saving 0 / 1 silently.
`validateChargeMultiplicity(elements, charge, multiplicity)` returns `{ ok: true, electrons }` or
`{ ok: false, reason, message }` with a named reason: `no-atoms`, `charge-not-integer` (`NaN` and
fractions), `multiplicity-not-positive-integer`, then `unknown-element` (with `unknownElements`, the
distinct symbols the table does not know, in file order), `negative-electron-count`, `parity-mismatch`,
`multiplicity-too-high` (> electrons + 1). The two whole-number checks run BEFORE the element table, so
an unrecognised element can never mask them. Electrons = Σ Z − charge with the scene's `atomicNumber`
table (H–Rn); the parity rule is `electronParityIssue` in `src/scene/parity.ts`, the same function
`checkElectronParity` calls for a scene. Arithmetic only: it says a pair is impossible, never that it
is the right ground state. `elementsOfAtomLines` takes the element column of the atom lines.

On **Molecules**, an imported file puts the add-form in a confirm step: the charge and multiplicity
fields (0 / 1 visible) plus a "confirm charge and multiplicity" checkbox and a line with the electron
count, the warning, or the refusal message. **Save is disabled** until the box is ticked at the current
values and the pair is confirmable; editing either field, or importing another file, clears the tick.
The form's number inputs read an emptied field as 0 (`Number("")`), so a blank field is shown as "0" and
named in the confirm label, not left undefined; the confirm tick is what makes that value deliberate.
**Unknown elements warn, they do not block** (Anton, 2026-12-06): a dummy `X`, a numbered label (`C1`),
Z > 86 or an atomic number in the element column makes the electron count unknown, so the block shows
"electron count unknown (unrecognised element(s): …) — the parity of charge and multiplicity is not
checked" and the user may tick the confirm and save. Every other refusal (not a whole number, negative
electron count, parity mismatch, multiplicity too high, no atoms) still blocks, and the box is disabled
for them — except that with an unknown element the negative-electron-count, parity and multiplicity-too-high
checks cannot run (the electron count is unknown), so e.g. H + X with charge +5, multiplicity 1 is
confirmable; the warning says the parity is not checked. SMILES generation (RDKit supplies the charge) and library molecules are not gated; an import
after a SMILES generation is. **New Job's import** is unchanged: it adds a charge-0 / multiplicity-1
fragment and relies on the scene's parity banner (a confirm there is a possible follow-up).
(`MoleculesScreen.import.test.tsx`; `AddMoleculeForm` is exported for it.)

## Manual panel (`src/manual/`, `src/screens/ManualScreen.tsx`) — Phase 4.4

The first **real consumer** of the manual index (ADR-013 / [manual-index.md](manual-index.md)). A tab
in the shell; two columns — debounced FTS search on the left, the full **page** on the right.

- **A section indexes, a page shows.** Search is section-grained (bm25 needs it) but reading is not —
  from a lone section the author could not see *why* a keyword sat where it did. So a result opens the
  **whole page** and scrolls to the found section (see [manual-index.md](manual-index.md)). The section
  stays the search unit; it is no longer the display screen.
- **`ManualScreen`** — the host. On mount `manual_index_status`: **null → a "Build index" state**
  (a card + button running `build_manual_index`, then the `IngestReport` tallies), **not** an empty
  result list (which reads as "nothing found" — the failure this guards). With an index: a search box
  → `search_manual` (250 ms debounce; **empty query → empty list**, the command's contract, never an
  error), results as `breadcrumb › **title**` + a highlighted snippet (rank hidden). Click →
  `get_manual_page(hit.file)` → `PageView` with `targetSectionId = hit.id` (scroll + highlight).
- **`PageView` is the ONE display component** (`src/manual/PageView.tsx`), shared by `ManualScreen` and
  `ManualDrawer` — there is no second render path (the pattern was collapsing four times over). It takes
  a `ManualPage` + an optional `targetSectionId`. `SectionView` is **gone**, folded into `PageView`.
  - Splits `page.text` into line-owned segments — the preamble, then each section `[line_start,
    line_end]`. Sections tile the file by line (the sectioner's line-conservation), so **a section's DOM
    node spans exactly its indexed bounds**: highlighting the bounds is just adding `.target` to that
    node. Scrolls the target into view (`scrollIntoView`) on target/page change.
  - **In-page ToC**: the file's headings (`level`+`title`) as a collapsible list (`<details>`, open
    only on ≤20-section pages) — how the reader moves on a **209 KB / 162-section** page (measured max;
    4 pages carry >50 sections). No `<select>`, so the WebKitGTK select gotcha does not apply.
  - Body rendering still goes through `renderManualBody` → the pure, tested `parseManualBody`
    (`render.ts`) — the block rules are unchanged, and the preservation test (below) stays green after
    moving `renderManualBody` from `SectionView` into `PageView`.
  - **Fences SCROLL, they don't clip (4.14, `wiki/debugging/011`).** A ` ```orca ` fence keeps
    `white-space: pre` (indentation is significant) + `overflow-x: auto`, but the scroll only engages
    when the container item is bounded. The flex/grid **automatic minimum size** (`min-width: auto` =
    min-content) grew the item to the fence's content width and killed the scroll — **one defect, two
    layouts**: `.manual-view-col` (the `1fr` GRID track of `ManualScreen`) and `.manual-drawer-body`
    (the column-FLEX item of `ManualDrawer`). Fix: **`min-width: 0` on both items** (the horizontal twin
    of the `min-height: 0` already there). A non-obvious trap that returns elsewhere — recorded as a rule
    in debugging/011: a scroll container that won't scroll → look UP the flex/grid chain, not at it.
- **`ManualDrawer` is a fixed-position side overlay with a RESIZABLE left edge (4.14).** A 6 px
  `col-resize` strip (`.manual-drawer-resize`) drags the left edge; width is clamped to **[320 px, 85 %
  viewport]**. The drag is the app's **second continuous interaction** (after fragment-drag, Phase 4.2):
  it moves **only the width, via direct DOM** (`asideRef.style.width` on `pointermove`) and commits +
  persists on `pointerup` — **no `setState` during the drag**, so `PageView` (a page reaches 209 KB) is
  **not** re-rendered per mouse move. Pure width math + clamp is in `drawer-width.ts` (unit-tested).
  - **Width persistence lives in `localStorage`, a DELIBERATE exception to ADR-004** ("persistence is
    Rust-owned SQLite"). Reason: it is a pure UI preference (not data), and a **synchronous** read on
    first render gives the correct width immediately — a SQLite read is async and would flash the default
    width first (`viewer_theme`, the one UI pref that DOES use `set_setting`, accepts that flash; a
    resizing drawer should not). No new dependency; the exception is named here so it is not a silent
    drift from ADR-004.
- **Render rule — three categories, each source char in EXACTLY ONE (`src/manual/render.ts`,
  4.11), the display analogue of the sectioner's line-conservation (rule #9).** The invariant is
  **two-directional: nothing disappears unnoticed AND nothing appears unnoticed.** Both halves are
  real: a naive renderer *drops* what it doesn't understand (the quiet loss), and `{literalinclude}`
  (category 5, below) *injects* a marker string that was never in the source — so the corpus gate
  accounts BOTH the declared-removed and the declared-injected chars (`render.corpus.test.ts` (R)),
  not just "no source char lost". Section bodies are MyST; every char is one of:
  - **(1) recognized & TRANSFORMED**, each with its OWN test (a char-preservation test cannot cover a
    transform — it *changes* the text): **inline code** `` `…` `` → `<code>` (backticks gone, content
    kept — the largest surface, 11.77 % of corpus); **math** `$…$`/`$$…$$` → **KaTeX** (the corpus is
    dollar-only — `\(…\)` and `{math}` are **0** measured — so exactly two delimiters, no more);
    **cross-references** `{ref}`/`{numref}` roles + `[..](sec:/tab:)` links → a link, **but only when
    the anchor map resolves** — an unresolved target stays category 2 (verbatim text, never a dead
    click; same posture as a NULL anchor and hover silence); **citations** `{cite}`/`{cite:t}`keys`` →
    **`[keys]`** (4.15). A citation is VISIBLE in Sphinx (rendered `[n]`), so the census-era verbatim
    `{cite}`barone1998`` was a DISTORTION — the loudest construct (1002×) shown as raw syntax. We keep
    the **keys, not a number**, and this is the BETTER form, not a fallback for the missing bibliography:
    `[n]` is order-dependent and re-flows on any reprint, whereas a bibkey (`barone1998`) stably
    identifies the work and is directly **searchable** — for a chemist chasing the paper, the key is more
    useful than the number. (So a future "add the bibliography → switch to `[n]`" unit would be a
    REGRESSION, not progress.) **Equation refs** `{eq}`label`` → **`[label]`** (4.16) — the SAME fix,
    one construct later: an eq ref is VISIBLE in Sphinx (a number), the verbatim `Eq. {eq}`eqn:gcp` is`
    broke the sentence with raw syntax, and we keep the **label** (stable) not the number (re-flows) —
    the {cite} reasoning, applied. **Still open (flagged, not done):** `:::{table} <caption>` shows the
    caption verbatim WITH its `:::{table}`/`:::` delimiters, though the caption is VISIBLE in Sphinx and
    the syntax is not. This is category-1 *incompleteness* (like {cite}/{eq} were), but it is the first
    **directive** whose opener must split into hidden syntax + visible caption — a new axis in the block
    renderer AND the corpus classifier, unlike an inline role. Left to its own unit (harder than {cite}).
  - **(2) UNRECOGNIZED → verbatim.** The preservation test lives HERE, **unweakened** — split off so
    it stays a pure char-for-char check over samples with NO category-1 construct (else a transform
    would force it green while silently dropping text). Code fences, pipe tables, prose, and every
    VISIBLE directive (`{note}`/`{table}`/…) are category 2.
  - **(3) recognized & DELIBERATELY HIDDEN — a NAMED whitelist, EXACTLY FOUR**, each measured invisible
    in the published Furo HTML (4.15 source-vs-HTML gate; the census refuted "hide anything
    directive-shaped": 13.6 % of corpus is under a directive fence but almost all is VISIBLE content):
    - `{index}` (321×) — index markers, INVISIBLE in the real Sphinx render;
    - `{tabularcolumns}` (76×) — a LaTeX column spec, INVISIBLE in HTML (gate: 0/3 visible);
    - **`({raw}, latex)` (176×) — the KEY IS THE PAIR, not the name `{raw}`.** `{raw}` is output aimed
      at a *different* builder; the `latex` variant is invisible in the HTML we reproduce. "The arg is
      always `latex`" is measured **on this corpus**, not a property of MyST — a 6.2 refresh could add
      `{raw} html`, and a name-only list would swallow it. A test pins `{raw} html` → **shown
      verbatim**; another pins that a directive outside the list (`{note}`) is **not** hidden.
    - **`(name)=` MyST anchor label (1438×, 4.15) — a LINE, not a directive.** The 4.12 census listed
      construct TYPES and a label is none, so it was rendered as visible junk (`(sec:…)=` before a
      heading) until the author saw it in the window. INVISIBLE in HTML (gate: 2/186, the 2 = substring
      noise, hand-checked 0/60). **Boundary (checkable, `isAnchorLabelLine`):** a WHOLE trimmed prose
      line `^\([^()]+\)=$` — exactly the sectioner's `parse_label` rule (rule #9: hide precisely what the
      index calls a label, no wider). A `(x)= …` mid-line (67× in corpus) and a `(x)=` inside a code
      fence (10×, kept as code — the safe side) are NOT hidden; both are tested.
    Directive names compare **case-insensitively** (`isHiddenDirective`), because admonitions arrive as
    `{Note}`/`{note}`/`{NOTE}`; the label is a separate line-level predicate (`isAnchorLabelLine`).

  **Post-conditions (`render.test.ts`, split three ways):** category 2 preserves every non-whitespace
  char (`reactText` mirrors DOM `textContent` without jsdom); category 1 asserts each transform
  explicitly (`tokenizeInline` is pure, so tokens are checked directly); category 3 asserts the
  whitelist hides and nothing outside it does. **We still do NOT parse MyST** — no markdown library,
  no MyST parser; "unrecognized → verbatim" is the base, and this unit only adds **named** exceptions.
- **Corpus preservation gate — the sample tests, run over all 126 real leaves (`render.corpus.test.ts`,
  4.12).** The sample tests cover the hazards *by construction*; a render change could still drop text
  on some real page they don't resemble (inline code alone is 11.77 % of corpus chars, so a page with
  **no** category-1 construct barely exists). So this reads `resources/manual/` and checks, **per file**,
  a **sum over categories** — not "rendered == source" (a transform changes the text): **(S)** the
  parser+tokenizer PARTITION every source char into a category (`cat1 ⊎ cat2 ⊎ cat3 ⊎ cat5 ==` source,
  as a char multiset — nothing unclassified), and **(R)** the actual React render emits exactly the
  declared-visible chars (`cat2` + code contents + resolved-xref texts + `{cite}` → `[keys]` +
  `{eq}` → `[label]` + `{literalinclude}` markers; math → nothing, hidden directives AND `(name)=` labels
  → nothing). Every
  legitimate transform is **accounted**, so an undeclared loss unbalances the sum on the offending file
  (failure names the file + the char diff). A committed **negative control** proves the new 4.15 branches
  bite — a render that eats cite keys, or that shows a hidden label, unbalances (R) (CLAUDE.md convention:
  a gate whose ability to fail is undemonstrated is green for an unknown reason).
  Every xref is resolved by a stub so each takes the lossy transform path — the strictest check, and
  DB-free. Corpus is gitignored, so on a machine without it the suite **SKIPS with an explicit message**
  (never a silent pass); `ORCA_MANUAL_ROOT` overrides the path. (This is the FIRST corpus-level check of
  the *render* path — the earlier "0 loss on 126 leaves" wording conflated it with the Rust *storage*
  byte-for-byte post-condition, which checks `body_md` survives SQLite, not the render.)
- **KaTeX — the FIRST visual dependency of the project (precedent).** Chosen over MathJax because it
  is **fully offline** (fonts bundled, **0 network `url()` in the built CSS** — verified; keeps the
  no-extra-network posture of `overview.md`), renders synchronously, and covers the LaTeX subset
  Sphinx emits. `throwOnError: false`, so an unknown macro renders its **source verbatim** (falls into
  category 2) instead of breaking the page — pinned by a test. Bundle cost, measured before/after
  `npm run build`: main JS **6 254 → 6 557 KB (+303 KB raw / +82 KB gz)**, CSS **187 → 217 KB
  (+30 KB)**, whole `dist/` **16.5 → 17.9 MB (+1.41 MB)** — the delta is the 59 bundled KaTeX font
  files (loaded by the browser only for glyphs actually used). CSS imported once in `main.tsx`, out of
  the test import chain.
- **Cross-reference resolution — via the EXISTING anchor map, no second normalization.** A label
  (`sec:…`/`tab:…`) resolves through the new **read-only** `resolve_manual_anchors` command, which
  slugifies with the sectioner's `predict_anchor` (rule #9 — the same transform that built the stored
  `anchor`, reused) and looks it up in `manual_sections.anchor`. PageView batches every label on a
  page into one call on load, then renders synchronously; a same-page target scrolls internally, a
  cross-page target calls the host's `onNavigate` (ManualScreen loads the file; ManualDrawer loads it
  in place). Measured (`xref_resolution_measure`): **1364 / 1722 (79.2 %) resolve** — `{ref}` 98.8 %
  and `[..](sec:/tab:)` links 98.5 %, while `{numref}` is only 32.8 % because it targets numbered
  tables/figures/equations, most of which are not section anchors; those **stay verbatim**, correctly.
- **`{literalinclude}` (255×) — a visible ABSENCE MARKER, not verbatim (category 5).** The directive
  references an external `.inp` the manifest fetch never took (`_sources/*.md.txt` only), so verbatim
  would show a **path where the manual gave an input example** — silent emptiness exactly where input
  examples are most valuable. `render.ts` `isMissingInclude` → “input example not loaded (`<path>`)”,
  turning 255 silent gaps into a measured, named hole. This is one face of a single **absent-content
  gap** (255 input examples + 175 `_images/` figures = 430, one cause, one cure) — collected, with its
  `{numref}`-resolution forecast, in [manual-sources.md](../orca/manual-sources.md) "External content
  the fetch skipped".
- **Snippet highlighting** — `search_manual`'s `snippet()` wraps matches in **PUA codepoints
  `U+E000`/`U+E001`**, not `[`/`]`. Measured: `[`/`]` occur **1905 / 1903** times in the 4 MB corpus
  (every `[link](…)` / MyST role), the PUA pair **0** — so `<mark>` splitting on them can't paint a
  phantom highlight on literal brackets. `SNIP_OPEN`/`SNIP_CLOSE` are shared with Rust.
- **`manual_root()` debt closed** — the corpus path now resolves honestly for source *and* bundled runs
  (page display reads the corpus off disk, so it could no longer stay a source-only path). Detail in
  [manual-index.md](manual-index.md).
- **Pipe tables render monospace (4.4 Part B).** `render.ts` now groups a run of `^\s*\|` rows into a
  `<pre>` (like a fence) so table columns align — measured 110 sections (7.1 %) carried a pipe-table
  that was rendering as misaligned proportional prose. Same linear per-line check as the fence, **no
  table parsing** — a font choice only, so the preservation test stays green unchanged.

## Manual lookup BY SELECTION in the editor (`src/manual/selection-lookup.ts`, `src/editor/selection-panel.ts`, `ManualDrawer.tsx`) — 4.13

The editor's consumer of `keywords.json`. **The trigger is a SELECTION, not a hover (4.13 replaced the
hover — it is gone, not kept alongside).** Three reasons, in order of weight:
1. **Hover interrupted edits** — it fired with a delay and popped up unbidden while typing; and its
   markdown `command:` "Open" link **silently failed** to open the drawer (a Monaco quirk a `try/catch`
   masked). Selection is deliberate, so the panel is a request, not an interruption.
2. **Hover gave exactly ONE `wordPattern` token** — which we patched twice; ORCA keywords are often not
   one token (`NEB-TS`, `DLPNO-CCSD(T)`, `def2/J`, `%geom Constraints`). A selection lets the author
   **name the boundary himself**, removing a whole class of future `wordPattern` patches.
3. **Help as a request, not an interruption** — a deliberate selection matches the "learning instrument"
   mission better than a passive hover.

- **`resolveSelection` ([selection-lookup.ts](../../src/manual/selection-lookup.ts)) — the MEASURED
  normalization** (numbers in [manual-sources.md](../orca/manual-sources.md) "Selection normalization"):
  the input is arbitrary text, so silence-vs-answer is decided by a rule, not a guess. Multi-line or
  internal-whitespace → malformed (0 keys carry a space); a **boundary guard** rejects a selection that
  cuts a token (16 simple keys are substrings of a longer simple key — `opt`⊂`optts` — so a mid-token
  cut would answer about the neighbour; the guard's measured **false-reject rate is 0/2877**, so it is a
  guard, not a muffler); then **whole-first exact lookup, strip one trailing `(…)`, retry** (`CPCM(water)`
  → `CPCM`); then the unchanged position qualifier ([keyword-lookup.ts](../../src/manual/keyword-lookup.ts):
  `!`-line → simple, `%name` → block, inside a block → block-option via `enclosingBlock`; an argument
  token → silence). The lookup stays **type- and block-aware** (a wrong-type match is a miss),
  consulting `aliases[]`.
- **Two outcomes for a non-hit, deliberately distinct (the learning-instrument's job):** a **qualified
  miss** (well-formed but not in the map, or an argument token like the `water` in `CPCM(water)`) → the
  panel **does not appear** (silence, the boundary of our data — the manual-keywords.md contract still
  holds: no bare-name / FTS fall-back). A **malformed selection** (internal space or a mid-token cut) →
  the panel appears with a **format hint** ("Select one keyword whole") — a *correctable user action*,
  not an answer. Without the split the author can't tell "select differently" from "we don't document
  this."
- **The panel (`selection-panel.ts`)** — a Monaco **content widget** over the settled selection (a short
  debounce after the selection changes, so it does not flicker mid-drag). It is an **overflow widget
  (`allowEditorOverflow`)**, so `editor-options.ts`'s `fixedOverflowWidgets: true` un-clips it on the top
  line — the **same path** debugging/010 fixed for the hover. Content: `word — type (owning block)` + an
  **Open in manual** button (several targets → *"Open (N) →"*); and the **Explain with Claude** action
  (ADR-014 T1, 4.16) filling the slot that 4.13 reserved. The wire is split from the DOM: the pure,
  DOM-free `createSelectionController` (selection → resolve → show/hide + Open + Explain) is tested with a
  fake editor (`selection-panel.test.ts`, no jsdom — the debugging/010 lesson: test the wiring, not only
  the pure functions).
- **The Open action calls the `manual-open.ts` channel directly** (`openManualSection` → the handler
  `ManualDrawer` registered via `setManualOpenHandler`) — **not** a Monaco markdown command (the one
  that failed silently). `ManualDrawer` is a fixed-position side overlay: it resolves the descriptor via
  `resolve_manual_section` (the keywords.json→DB bridge, version-checked) to a section, loads its **whole
  page** via `get_manual_page`, and renders it in the **SAME `PageView`** as `ManualScreen`.
- **Explain with Claude (`explain-open.ts` channel; ADR-014 T1).** Appears only when `canExplain` (pure,
  tested) holds — a **usable key** (`stored-in-keyring`/`from-environment`, from `api_key_status`) AND a
  **resolved section**; no key → the button is **absent**, not an error on click. On click the controller
  hands the drawer **exactly** `{ word, line, descriptor }` (the three ADR-015 (3) fields — a wiring test
  asserts those keys and *only* those, and that the editor is never mutated: **tier-zero**, advice not
  insertion). `ManualDrawer` resolves the section, opens its page, and calls `explain_selection(word,
  line, section.body_md)`. The answer renders in the **same drawer**, in a **bordered, labelled band**
  ("Explained by Claude — not ORCA manual text") ABOVE the page — the reader always sees the border
  between the ORCA source and the model's interpretation. Errors arrive pre-worded from Rust (no key /
  offline / model-not-available / API error — different messages, TASK-5 posture); the band clears on
  Open, cross-ref navigate, and Close.
- **Kept from the hover unit:** the pure lookup (`hoverContext`, `resolveHover`, `enclosingBlock`,
  `isArgumentToken`) — only the trigger and input normalization changed, not the logic — and the
  `manual-open.ts` channel (Monaco-decoupled, survived the trigger change unedited; was `orca-hover.ts`).

## Memory and disk preflight (`src/memory/`) — ADR-024 o26

The view of Rust's one estimator (`commands/memory.rs`; the shapes in
[execution-backends.md](execution-backends.md#the-memory-and-disk-preflight-adr-024-o26)). Every
number is Rust's; the view only words it. **Warn, never block.**

- **`useMemoryEstimate(input, target)`** (`MemoryPreflightRow.tsx`) calls `memory_estimate({ seq,
  input, target })` 400 ms after each buffer edit or Run On change; every request takes the next
  sequence number and a reply is applied only when `isLatestReply` (its `seq` is the latest,
  o26.13.6), so a slow older answer never overwrites a newer one. An empty buffer asks nothing; a
  failed call is shown as "Memory check unavailable: …".
- **`MemoryPreflightRow`** — a `role="status"` row (`.memory-preflight`) under New Job's create bar,
  non-blocking like the parity warning, **collapsed by default** (Anton, after the 5.5 live gate:
  the long lines only got in the way). Closed, it is one compact line — a `<button type="button"
  aria-expanded aria-controls>` (`memory-summary`, ellipsis when too long, a ▸/▾ caret) — worded by
  `memorySummary(reply, serverName)` (pure): `⚠ Memory: Create (local) ≈32.9 GiB > 13.7 GiB · Create &
  Run (uni) ≈98.5 GiB > 56.5 GiB`, i.e. per warning target its name, U and the 0.9 × threshold; an
  unread RAM is `uni: memory unknown` (no U); a low disk, an unread disk or a missing estimate
  follow in words; the ⚠ and the warn tone only when a verdict warns. A click on the summary — a
  native button, so Enter and Space too — opens the lines below; the open state is per New Job visit,
  not persisted. The row still hides when nothing warns and every fact is known; the request failure
  and a failed apply stay visible beside the summary. `verdictLines(reply, serverName)` (`preflight.ts`, pure)
  gives **one line** for this machine ("This machine (Create and Create & Run)") or, with a server
  selected, **two** (o26.13.1): "Create (runs locally)" — a Create Job draft only ever runs here — and
  "Create & Run on <server>". Each line: U with how it was made ("estimate ≈ 98.5 GiB (24 ranks ×
  (%maxcore 4096 + 100) + 140 MiB, ORCA's default %maxcore; from the cap, not an upper bound)"), the
  target's RAM and its 0.9 × line, for a server "measured at the last connection test, <date>", the
  free disk (and "below 10.0 GiB" when it warns), and, when the RAM warns and P exists, the button
  **"Set %maxcore to P"** → `apply_maxcore({ input, maxcoreMib })` → the returned text **replaces**
  the editor buffer (Rust's locator; never an append). Unknown RAM → Rust's "server memory unknown —
  re-run the connection test" and **no U** (o26.14.3); no estimate → its reason ("cannot read the
  input's memory setting: …"); `too_small_for_ranks` → "this target is too small for n ranks at any
  useful %maxcore", no button. The row **hides** when nothing warns and every fact is known.
- **The local accessor** (`local-maxcore.ts`, o26.13.4) — a module cache of
  `local_fitted_maxcore().default_maxcore_mib`, loaded at app start (`App.tsx`) and re-read when
  Settings saves the CPU preset; **2000 before it loads** or after a failed load (no regression).
  Its readers are `crest/reopt.ts` (the cluster re-opt buffer, not a fan-out) through
  `localMaxcore()`, and the New Job form through `useLocalMaxcore()` (`useSyncExternalStore`). The
  five fan-outs never read it: each passes its builders the value Rust's `fitted_maxcore` fits for
  the fan-out's chosen target (ADR-024 o27.3). They get the fitted value but no memory warning of
  their own (o26.8).
- **The fan-out `%maxcore` post-condition** (`src/memory/fanout-maxcore.ts`, ADR-024 o27.3) —
  `requireMaxcoreArgument` refuses an argument that is not a positive whole number of MiB before
  building; `assertFanoutMaxcore(input, mib, who)`, run by each fan-out builder after the charge and
  geometry checks, throws unless the built input has **exactly one** `%maxcore` line (Rust's
  `maxcore_lines` locator) stating `mib`. Nothing is created after a throw.
- **Settings → Servers** shows a verified profile's stored facts after its versions
  (`hostFactsSuffix`: " · RAM 62.7 GiB · 73.0 GiB free (measured <date>)"; a NULL fact is "unknown —
  re-run the connection test").
- **Tests** (`src/memory/*.test.ts(x)`, `InputBuilderForm.maxcore.test.tsx`, and the screen-level
  `src/screens/{NewJob,JobDetail,Settings}Screen.memory.test.tsx`, which render each screen whole
  over a mocked `invoke` with the Monaco editor, the 3Dmol viewer and the charts stubbed), each gate
  with a negative control — the mutation named in the test's comment, run red and restored
  byte-identical: NULL facts → "unknown", no U (pure and DOM); Create never disabled, on the
  screen too; two lines with a server, one without; an older reply — and an older request's failure —
  not applied; the button replaces the buffer and exists only when the RAM warns; the row closed by
  default, its summary naming each warning target with U and threshold, the toggle; the builder
  default (Local's value, 2000 for a server, a touched field kept); every fan-out builder emits its
  argument exactly once (2300, with the accessor set to 1600) and the post-condition throws for an
  ignored argument, two lines or none (controls: a builder on `DEFAULT_BUILDER_STATE.maxcore`, a second
  `%maxcore` line in OptTS, the check made a no-op); the CREST buffer still emits the accessor's value; both submit notices shown after Create & Run and Retry; Settings re-reads the
  local default after a preset save; the stored facts in Settings → Servers.

## Remote job view logic (`src/jobs/remote.ts`) — ADR-024 o19

Pure functions over Rust's values, called by the Jobs and job-detail screens (above).
`coordinateState(job)` reads `Job.remote_host` / `remote_job_dir` / `remote_socket` (mirrored in
`types.ts` with `backend_id`): none set → local, all three → remote, some → corrupt (shown, never
acted on). `mergeRemoteState` / `applyRemoteStateEvent` keep, per job, whichever of the
`remote_job_state` read and the `job:remote-state` events has the greatest `seq`, so arrival order
does not matter. `remoteView(job, record)` gives a remote **live** job — `queued`, `running` or
`cancelling` (`isLiveStatus`; `cancelling` is never terminal, o22.14.8) — its badges and its offers,
each `{ action, confirm, disabled }` (ADR-024 o22.14):
- **the cancel family**: a `queued`/`running` job without a pending cancel → **Cancel** (`confirm:
  true` — the one confirmed action, o20.3/o22.14.2); a `cancelling` job → **Retry cancel** (no
  confirm: the cancel is on the server, the click restarts the sweeps); a pending cancel by
  `cancel_sent_at` and the record's `cancel_sends.stopped` (o22.14.1): not sent → **Undo cancel**,
  plus **Retry cancel** once stopped; sent → nothing (delivery re-sends by itself), or **Retry
  cancel** once stopped. Retry cancel and Undo never confirm;
- **the retries**: "not on the server" → retry submit, `fetch.stopped` → retry fetch — **hidden while
  a cancel is pending** (o22.14.4), **disabled** with "server unreachable — retry when it answers"
  while `last_contact` is `failed` (o22.8). Cancel stays enabled while unreachable. **Retry submit
  is also withheld while a submit is pending** (below);
- **the badges**: "not on the server" / "submit interrupted", the last outcome (stale while a check
  error stands), `known: fetching` → "fetching results" with the failed attempts so far (no count at 0
  strikes), "Cancel pending since <laptop time>" (`formatLaptopUtc(cancel_requested_at)`) or, once
  the send is marked, "Cancel pending — the cancel may already be on the server", the check error
  prefixed **"Server answered: …" / "Server unreachable: …" by its own `answered` flag**, never by
  `last_contact` (`checkErrorLabel`, o22.14.3), "Automatic fetches stopped", "Cancel re-sends stopped
  — Retry cancel to send again" while pending, "Sweeps stopped — processes still run; Retry cancel to
  sweep again" on a `cancelling` job; no counters before a bound is reached; no record → "checking";
- **a pending submit** (ADR-024 o23.15): a job whose **row** has `submit_pending_since` set shows the
  badge **"Waiting for the slot since <laptop time>"** (`formatLaptopUtc`), tone `info` (blue-grey,
  `.badge.tone-info` — neither error red nor the cancel ambers), in the Jobs row and the detail's
  panel. The flag decides, not the record, so the badge is there after a restart while the record is
  still empty. While it is set: **Retry submit is not offered** (and the stale "Not on the server"
  label is not drawn), the first **Cancel** is, with its confirm; the row's `error_message` — the
  first refused attempt's "not submitted (Submit step …): slot busy …" — is **not** the panel's text
  (the badge and the notice replace it); a pending cancel still decides the actions by
  o22.14.1's table and both badges show. Once the record says `pending_submit.notified` (the 3rd
  refusal) **and** the flag is still set, `remoteView.waiting` carries `pending_submit.notice` (Rust's
  words, never re-worded here — a test reads the source) and, for a `slot_busy` wait, the blockers:
  `blockerLine` gives a blocker's local-job title, else "pid <pid> (cores <cores>)" or "tsp row <id>
  on <socket>" from the `Blocker` fields (a blank title is none). The panel draws the notice as a warn
  line (`.remote-notice`) with the blockers as a list of **text** (a title is the user's, never
  markup); the Jobs row draws the badge only. When the flag is NULL (the pending state ended) the view
  is what it was before: "Not on the server", the refusal, Retry submit;
- **a waiting re-enqueue** (ADR-024 o25.4, o25.14.3, o25.14.6): while the shown verdict is
  `re_enqueue` **and** the record's `re_enqueue_waiting.notified` is true — from the 3rd transient
  refusal (slot busy, slot check error, lock busy), or at once for a profile that is not a run target
  ("… re-test the server profile to continue") — `remoteView.reEnqueueWaiting` carries Rust's notice
  and, for a busy slot, its blockers by `blockerLine` (o23's display). Keyed on the record field and
  the shown verdict, never on `pending_submit` (a first submit's). The panel draws it as a
  `.remote-notice` (`data-testid="re-enqueue-notice"`); the badge reads "Server: never started";
- **the never-start awaiting its confirmation** (o25.15): a record whose `known` is
  `failed`/`wrapper_never_started` while the row is still `queued` is **not** a failure yet — the
  poller confirms it 45 s later — so its badge reads "Server: never started — confirming"
  (`UNCONFIRMED_NEVER_START`, `isUnconfirmedNeverStart`), tone `warn`, never "failed"/`err`, and the
  job keeps its Cancel;
- **undecided** (o25.6): from the 3rd consecutive check the server's state could not be decided, the
  record's `undecided.notice` ("… could not be decided 3 times in a row: <why>") is
  `remoteView.undecided`, drawn as a `.remote-notice` (`data-testid="undecided-notice"`) beside the
  check-error badge.

The row's `error_message` is the text, labelled "from the last check" while the record holds no
decided state, and no action comes from it. `rowActions(job, record)` is the Jobs table's row
(above); `cancelSendOf` picks the action a Cancel button sends; `cancelConfirmText(job)` is the first
Cancel's dialog text ('Cancel "<name>" on <host>? The server stops it; files already written stay on
the server and are downloaded for viewing. You can undo until the cancel is sent.').
`cancelNotice(result, row, checkError)` / `undoNotice(result)` word what `cancel_job` / `undo_cancel`
answered (o22.14.7, an exhaustive switch over `CancelResult` and `StatusStep`): "Cancel sent" only for
a step that delivered (`cancel_delivered` — but a late cancel's "the job completed before the cancel
took effect; its result is kept" — `cancelled`, `finalised`); a `check_failed` by the reloaded row's
`cancel_sent_at` and the reloaded record's check-error flag ("no answer after the cancel was sent; it
may already be on the server …" / "server unreachable — … sent when it answers" / "the server's answer
could not be read: <why> …"; with no record, "the cancel stays pending: <why>"); no notice for a step
delivery never returns. `formatLaptopUtc(ts)` (`src/format.ts`) shows SQLite's `datetime('now')` —
UTC on the laptop's clock (measured, o22.14.6) — in local time, parsed as `ts.replace(" ", "T") + "Z"`,
an unparsable value raw (its test sets `TZ=Europe/Kyiv` in `beforeAll` and restores it in `afterAll`,
so it cannot leak into a reused worker). It renders **every** stored time — the Jobs, Molecules and
Reactions tables' `created_at`, the detail's `created` / `started` / `finished`, the "cancel pending
since" badge; `formatTimestamp` is gone, and a source pin keeps it gone and keeps the four screens'
`created_at` / `started_at` / `completed_at` from being shown raw. The module copies none
of Rust's outcome texts (a test reads the source to hold that). `runTargetOptions(profiles)` is the
"Run on" list: `Local` plus every profile, enabled iff `run_target.is_run_target`, a disabled one with
Rust's reason. `backfillsLog(job)` says whether the job view reads the log already on disk: not
for a draft, not for a remote live job — `cancelling` included, whose log the poller re-streams too
(o16.7, o22.14.8). The remote IPC shapes (`Outcome`, `Label`, `RemoteState` with its `CheckError {
text, answered }` and its `pending_submit`, `SubmitResponse` with the typed `Refusal`, `StatusStep`
with `submit_rechecked`, `CancelResult`, `UndoResult`, …) live in `types.ts`; `Job` carries
`cancel_requested_at` / `cancel_sent_at` (o22.14.5), `submit_pending_since` (o23.5) and the four MCP
fields `origin` (`"user" | "mcp"`), `mcp_reasons` (the JSON **text** of `[{row, message}]`), `grant_id`
and `mcp_state` (`"submitting" | null`), all required (every `Job` comes from `Job::COLUMNS`);
`deliveredNotice` maps `submit_rechecked` and the 5.4b steps `lost_swept`, `re_enqueued`,
`re_enqueue_waiting`, `re_enqueue_refused` (never a delivery's) to no notice — case by case, no
default. `JobStatus` includes `cancelling` (a remote job whose cancel reached the server while
processes still run, ADR-024 o22.5); it is live everywhere: the pure logic (`isLiveStatus`), the
status chips (`STATUS_CHIPS`), the status bar's active count (`queueCounts`) and the detail's
dashboard default. It also includes **`lost`** (ADR-024 o25.1: a remote job that started and stopped
without an exit code; terminal — one lost to a server restart is retried once automatically as a new
job, ADR-024 o29, shown by the job detail's retry card): live nowhere (`isLiveStatus` false, not counted
by `queueCounts`), a chip of its own, a failed child for the re-opt comparison (`reopt-aggregate`:
"job failed (lost on the server)"), no success for the ensemble (`isTerminalSuccessStatus`), and not
among `ConnectivityPanel`'s terminal states (its children are local, so never `lost`; a comment
says so). The `Outcome` mirror carries `lost.stale_boot` and `indeterminate.why`; `RemoteState`
carries `undecided` and `re_enqueue_waiting` (with its `last` wait). `cancelButtons(actions, busy)`
turns any list of offered actions into the family's buttons — `{ action, label, disabled }` in the
order offered, each labelled by its own offer ("Cancel" / "Retry cancel" / "Undo cancel"; "Sending
cancel…" / "Undoing…" for the click in flight, all disabled meanwhile). A source-scanning test (`text-guard.test.ts`)
keeps "withdraw", an unlettered "unit 5.4", "unit 5.4b" (o25.9) and "Cancel sweeps again" out of the
app's code.

**The wiring** (`src/jobs/live-wiring.ts`) takes the Tauri bridge as an argument (`Bridge`;
the screens pass `tauriBridge`) so its order is tested without a WebView (`live-wiring.test.ts`,
a fake bridge that holds every `listen` and `invoke` until released). `createListenerScope`: a set
of listeners disposed together, a late-resolving one unlistened on arrival. `trackRemoteStates`:
one `job:remote-state` listener, `read(ids)` only after it resolved, every read and event through
`mergeRemoteState`. `openJobView`: the job view's sequence above. `src/jobs/RemotePanel.tsx`
renders `remoteView`'s values (`RemotePanel`, `RemoteJobBadges`, `RemoteBadgeChip` with the
`.badge.tone-*` colours; `RemotePanel.test.tsx` renders the panel and the row for a pending submit).
`resolveRunTarget` / `LAST_RUN_TARGET_SETTING` (in `remote.ts`) decide
the remembered "Run on" choice; `loadRunTarget` (in `live-wiring.ts`, bridge-injected) is New Job's
read-only load with the load-race guard. **Cancel** (o22.14.10): `confirmThenCancel({ offer,
confirm, currentActions, send })` asks only when the offer says `confirm`, counts a failing dialog as
a decline, and re-checks after the dialog that the view still offers the same action.
`sendCancel({ id, sending })` is **the one place that invokes `cancel_job`**, and **it trusts nothing a
screen hands it** (ADR-024 o22.14.14.1): it takes the job id and the in-flight callback, reads
`get_job` and `remote_job_state` itself, derives the offer with `cancelSendOf(rowActions(row,
record))` — the offers the buttons are drawn from — and asks with the Tauri plugin's `confirm`,
**imported inside `live-wiring.ts`**. A screen cannot supply a job that looks local or `cancelling`, a
record, an offer, a `confirm` flag, a bridge or a dialog that always agrees: those arguments do not
exist (a forged one is a `tsc` error, and the test file pins each with a `@ts-expect-error`). The
re-check after the dialog (o20.3) reads both again from the backend and re-derives. A failed read —
before or after the dialog — throws and nothing is sent (a test pins the one after). `sending(true)`
runs before the first read and ends on every path. After the call it reloads `get_job` and `remote_job_state` and returns
`{ result, job, notice }` with `cancelNotice(result, reloadedRow, reloadedRecord.check_error)` — a read
that fails gives a neutral notice, never "sent"; a remote job's in-flight state ends after that reload
(a local `dispatched` has no notice and no reload; its state lasts until the terminal `job:status`).
`sendUndo({ id, sending })` is the one `invoke("undo_cancel")`: it reads the row and record itself,
sends only while they offer Undo, asks nothing, reloads and returns `undoNotice`.
`clickCancelFamily(action, { id, sending })` is the screens' single entry — Undo to `sendUndo`, the
others to `sendCancel` — returning `{ job, notice }` or null (nothing sent). The tests mock
`@tauri-apps/api/core` and `@tauri-apps/plugin-dialog` at the module. A source pin keeps both
screens, `RemotePanel` and `CancelButtons` free of the command names, of a `confirm:` literal and of
any offer, and scans **every** non-test `src/**/*.{ts,tsx}` except `live-wiring.ts` for the `"cancel_job"`
literal and for any call with `"undo_cancel"` as its first argument (an aliased `invoke` included);
checks that each screen's `clickCancelFamily` call has exactly the keys `id` and
`sending`; and that the detail screen imports no `confirm` at all (the Jobs screen's is the delete's). `src/jobs/CancelButtons.tsx` draws the family (used by the Jobs
row, the panel, and the header of a local job).

### Claude's jobs (`src/jobs/claude.ts`, `ClaudeMarks.tsx`, `groups-changed.ts`, `jobs-reload.ts`) — ADR-027 M4 amendment, items 6–8

The pure logic behind the Jobs screen's Claude badge, a PROPOSED job's reasons, "Claude is submitting"
in place of Run, and the reloads, plus the small components that draw it. `claude.ts` has no React and
no Tauri; the screens render what it decides and none reads `origin`, `mcp_state` or `mcp_reasons`
itself. Every predicate is exact (rule #9): a job the
payload does not positively name as Claude's is not Claude's, and a missing field never matches.

- `isClaudeJob(job)`: `origin === "mcp"`. The badge (`CLAUDE_BADGE`, "Claude") is for these only.
- `isProposed(job)`: `status = 'draft'` ∧ `origin = 'mcp'` ∧ `grant_id === null` ∧ `mcp_state === null`.
  A charged draft in step B is also a `draft` with `origin = 'mcp'` but is *submitting*, not PROPOSED;
  a draft whose step B was refused is refunded (Rust clears `grant_id` and `mcp_state`, writes
  `mcp_reasons`) and so becomes PROPOSED.
- `isSubmitting(job)`: `mcp_state === 'submitting'`.
- `parseJobReasons(job)` → `{kind: "none"} | {kind: "read", list} | {kind: "unreadable", raw, raw_clipped}`,
  the audit view's `AuditReasons` plus `none`, so `firstReasonText` / `reasonsText` (`src/mcp/audit.ts`)
  are reused. It never throws: anything but a JSON array of `{row: string, message: string}` is
  `unreadable`, with the raw text cut to 1,024 characters. `firstReason(job)` (the row's one line) and
  `reasonsList(job)` (the detail's lines) answer only for a PROPOSED job with reasons, else `null`.
- `runAction(job)` → `{kind: "run"}` (the screen's own Run), `{kind: "submitting", label: "Claude is
  submitting", disabled: true}` (a draft with `mcp_state = 'submitting'`), or `{kind: "none"}` (not a
  draft). The `submit_job` refusal in Rust stays as the backstop.
- **A Claude draft runs on its stored target, or not at all** (ADR-027 M4c amendment; the rule
  is Rust's `submit_job` target guard, `modules/mcp-server.md`; the stored target is Claude's request
  unless Anton retargeted the draft, M4d amendment). The `Job` carries `mcp_target`
  (`"local"`, a profile id, or null: a user job, or a Claude draft from before targets were stored).
  `claude.ts` holds the pieces: `LOCAL_MCP_TARGET`; `submitTargetOf(mcpTarget)` — `submit_job`'s
  `target`, `"local"` → `null` (this machine), a profile id → itself (never `"local"`:
  `Backend::for_submit` would read it as a profile name); `LEGACY_DRAFT_NOTE` and
  `DELETED_PROFILE_NOTE`, the same words as Rust's refusals; and `autoRunRefusal(job, runTarget)`,
  the text that stops an auto-run submit, or `null`: Claude still submitting it; a Claude draft with
  no stored target (a payload without the field reads as one, failing closed); a Claude draft whose
  `submitTargetOf(mcp_target)` is not `runTarget` — "Not run: this draft is set to run on <this machine
  | the server profile <id>>; run it there, change its target, or delete it." (Rust's words). A user
  draft is unchanged. A deleted profile is caught by Rust only on that path (the detail loads no
  profiles).
- **The row's Run slot** is `runSlot(job, profiles)` (`remote.ts`), in this order: not a draft →
  `none`; Claude submitting → `submitting`; a user draft → `run` "Run locally" (`target: null`); a
  Claude draft with no stored target → `note` (`LEGACY_DRAFT_NOTE`); stored `local` → `run` "Run
  locally"; the profiles not read (`null`) → `disabled` "Run" (`PROFILES_UNREAD_REASON`, never the
  deleted note); its profile gone → `note` (`DELETED_PROFILE_NOTE`); not a run target → `disabled`
  "Run on <name>" with Rust's reason, from New Job's own `runTargetOptions`; else `run` "Run on
  <name>" with the profile id as `target`; both `run` targets come from `submitTargetOf`. The slot
  runs only the stored target. `runSlot` is pure and tested.
- **Where a Claude draft may be moved** is `retargetOptions(job, profiles)` (`remote.ts`, ADR-027 M4d
  amendment, item 7; pure and tested): the **enabled** entries of `runTargetOptions` (this machine once,
  as `target: null`) minus the stored target through `submitTargetOf` (a stored `local` removes the
  `null` entry); none for a draft Rust's `retarget_mcp_draft` refuses (a user, legacy, submitting or
  automatic-retry draft — `auto_retry === false` exactly, so a payload without the field offers none)
  and none while the profiles are unread (`null`). A deleted stored profile is not an option, so every
  run target is offered. Like Run, it does not check `slot_count` or the host; Rust's refusal is the
  backstop. The command's answer is the TS `RetargetResult` (`types.ts`).
- **"Change target…" on the Jobs row** (`RetargetSelect`, `ClaudeMarks.tsx`; `JobsScreen`'s `retarget`): a
  small select beside the Run slot (the same `select` class as New Job's "Run on"), resting on the label
  "Change target…" and listing exactly `retargetOptions(job, profiles)` — nothing is drawn when that list is
  empty, so the control is present on a draft whose profile is not a run target (beside the disabled "Run on
  <name>") and on a deleted-profile draft (beside the note), and absent on a user, legacy, submitting or
  automatic-retry draft, on a non-draft, and while the profiles are unread. The component holds no rule about
  eligibility or targets: it draws the list it is given and reports the chosen option's own `target` (an
  option's index is its value, so Local needs no text of its own — `null` goes out, never `"local"`).
  Choosing a target calls `retarget_mcp_draft` with `{ id, target }`; every row's select is disabled while a
  call is in flight (one retarget at a time on the screen), and a second pick in that window is ignored (a ref guard). Whatever the answer, the screen's own
  `load()` then re-reads the list and the profiles, so after a success the reasons badge shows the `retarget`
  row (and any new P4) and the Run slot follows the new `mcp_target` through the unchanged `runSlot`; after a
  refusal the command's text is the screen's error banner (`setError(String(e))`, as every other command here)
  and the offered list is read again. There is no combined "retarget and run": Run stays a separate click, so
  the memory verdict is on the row before it. Rust also emits `job:status` after the commit, which re-reads an
  open Jobs list or job detail (`modules/tauri-core.md`). Render placement is Anton's live gate.
- **The Jobs row draws that slot** (`DraftRunSlot`, `ClaudeMarks.tsx`) wherever `rowActions` offers a
  draft its `run` action: a `run` slot is a Run button labelled by the slot whose click calls
  `onOpenDetail(job.id, true, slot.target)` (App's `openDetail(jobId, autoRun, runTarget)`, so the
  detail's auto-run submits `target: slot.target` — `null` for this machine, else the profile id; the
  row has no target of its own); a `disabled` slot is a disabled Run with the reason beside it (a click
  there does not open the row); a `note` slot is the muted note and **no Run**, Delete stays. The
  profiles are re-read with every reload of the list (`job:status`, `groups:changed`) and on each
  mount, so a profile edited in Settings changes the row the next time it is drawn. A user draft is
  `run` "Run locally" with `target: null`, whether or not the profiles were read.
- `isHeldByClaude(job)`: `mcp_state != null` — **any** set value, the predicate of Rust's
  `delete_refusal_for_mcp_state` (which fails closed on any non-NULL). Wider than `isSubmitting` on
  purpose: that words Run's slot, this holds Delete back.
- **Run and Delete are composed in `rowActions`** (`remote.ts`), the one place both are decided
  (Anton, 2026-11-23): a draft whose `runAction` is `submitting` gets `[{action: "submitting"}]` — no
  `run`, no `delete`; every other draft gets `run` (its slot exists; `runSlot` words it and names its
  target) and `delete`. Then, for
  **any** job with `isHeldByClaude`, a `delete` in the answer becomes `{action: "delete_held"}`: a
  terminal row a crash left flagged (MCP off, before step C) offers `open` and `delete_held`, and the
  Jobs row draws a muted "held by Claude" note (`DeleteHeldNote`; its title says it can be deleted once
  Claude's `create_job` ends or once MCP is on and reconciles it). A live row never offered Delete. The
  Jobs row, `planBulkDelete` and the detail's toolbar all read that one answer; Rust refuses the delete
  as well (`modules/tauri-core.md`).
- `subscribeGroupsChanged(bridge, onChanged)` (`groups-changed.ts`) listens for the payload-free
  `groups:changed` that Claude's organization tools emit (`create_group`, `move_jobs`, `rename_group`,
  `move_group`; ADR-027 B7 amendment item 9: "groups or job membership changed: re-read groups (and jobs,
  where shown)"; `GROUPS_CHANGED_EVENT`, pinned against Rust's constant) through `createListenerScope`, so
  a registration that resolves after `dispose()` is dropped at once. It returns `{ready, dispose}`;
  `ready` resolves once the listener is attached, for a view that reads its groups after it ("listen
  first, then ask", o16.7). **Who listens:** the Jobs screen (`subscribeJobsReload`, jobs + groups +
  counts), the Molecules screen (its own `load()`), and every group picker that holds its own list —
  `useGroupPicker` (the five spawn sites) and New Job — through `useGroupListReload`
  (`src/groups/group-list-reload.ts`, `modules/groups-ui.md`). Everywhere a failed re-read keeps the
  previous list, only the latest answer applies, and the listener is disposed on unmount. The project
  sidebar follows from its host screen's reload.
- `subscribeJobsReload(bridge, reload, onError)` (`jobs-reload.ts`) is what the Jobs screen subscribes
  with: `reload` on every `job:status` and every `groups:changed` (through `subscribeGroupsChanged`),
  until `dispose()`. `job:status` carries no `mcp_state`, so "Claude is submitting" clears only because
  the row is read again. `ready` settles once both registrations are done and **never rejects**: a
  failed registration goes to `onError` (the screen's error banner). The screen reads its list after
  `ready` ("listen first, then ask") and disposes on unmount.
- **Components** (`ClaudeMarks.tsx`): `ClaudeBadge` ("Claude", `badge tone-info`, `origin = 'mcp'`
  only), `RowReason` (a PROPOSED draft's `firstReason` under its status), `DetailReasons` (a banner on
  the job detail: one `<li>` per reason, or "reasons unreadable: …" with the raw text; nothing for a
  job that is not PROPOSED), `DeleteHeldNote` (the muted "held by Claude" where Delete would be on a flagged terminal row),
  `SubmittingButton` (the disabled "Claude is submitting" in Run's place;
  the Jobs row draws it where `rowActions` answers `submitting`), `DraftRunSlot` (a draft's Run slot
  as `runSlot` decided it; draws nothing for `submitting` / `none`).
- **The detail's auto-run.** `openJobView` hands the row it read to the `afterOpen` submit; the detail's
  submit asks `autoRunRefusal(row, runTarget)` and, for a submitting draft or a Claude draft off its
  stored target, shows the notice instead of calling `submit_job`.

The vitest config excludes `.claude/**`, so a plain `npm test` in the main checkout no
longer collects the tests of every agent worktree under `.claude/worktrees/*/src/`.

### Bulk delete (`src/jobs/bulk-delete.ts`)

The pure logic behind **Delete selected (N)…** on the Jobs screen; a wrapper over the existing
`delete_job`, no new command and no new semantics (so no ADR).
- `planBulkDelete(selected, jobs, visibleIds, recordOf)` → `{ deletable, skipped, skippedNoCancel,
  skippedCancelUnderway, skippedSubmitting, missing, hiddenDeletable }`, in `jobs` order. It calls `rowActions(job, record)` once per selected
  job; a job is **deletable iff those actions offer `delete`** — the predicate that draws the row's
  Delete button, reused rather than a second status list (a spy test pins the call and that its
  answer is obeyed): drafts and terminal rows (completed/parsed/failed/cancelled/lost, also with
  corrupt coordinates) qualify; local `queued`/`running`, remote `queued`/`running`/`cancelling` and a
  live row with corrupt coordinates (`[]`) are `skipped` and never sent. `skipped` is the superset; it is split,
  again from the `rowActions` answer and never a status list, into three kinds of live row: the row
  offers a first **`cancel`** (the rest of `skipped`: local `queued`/`running`, a remote live row with
  no cancel pending) — "cancel them first"; it offers only **Retry / Undo cancel**
  (`skippedCancelUnderway`: `cancelling`, or a pending cancel) — a cancel is already under way, so
  "wait for it to finish"; it offers **nothing** (`skippedNoCancel`: corrupt coordinates, or a sent
  cancel whose re-sends run) — "see the job". "Cancel them first" is wrong advice for the last two,
  so each is worded apart; a fourth kind, a job Claude holds (`rowActions` answers `submitting` for a
  draft, `delete_held` for a flagged terminal row), is `skippedSubmitting`: "N jobs held by Claude will be skipped — they can be deleted once
  Claude's create_job ends or MCP reconciles them" (the summary says "skipped N (held by Claude)";
  Rust refuses them too). `missing` = selected ids no longer among the jobs; `hiddenDeletable` = deletable jobs
  outside `visibleIds`.
- `runBulkDelete(jobs, del)` awaits `del(id)` **one job at a time**, catches per job
  (`String(e)`) and goes on; it never throws and never stops early. A job that turned live between
  the plan and the call is refused by Rust's `delete_job` (its in-flight / live guards stay the
  final authority) and appears in `failed` with Rust's message.
- `bulkDeleteConfirmText(plan)` is `null` when nothing is deletable (then `bulkDeleteNothingText`
  says "None of the selected jobs can be deleted." plus the skip lines, or that the jobs no longer
  exist). Otherwise: the count "and their local files … cannot be undone", then — each only when
  non-zero — "N of them are hidden by the current filter", "N jobs are still live and will be skipped —
  cancel them first", "N jobs have a cancel already under way and will be skipped — wait for it to
  finish", "N jobs are live with no cancel available and will be skipped — see the jobs" (full
  sentences; verb and object agree with the count: "1 job is … cancel it first", "1 job has …").
- `bulkDeleteSummary(plan, result)` is `Deleted N; skipped M (still live — cancel them first);
  skipped U (cancel already under way — wait for it to finish); skipped K (live, no cancel available
  — see the job); failed F` (zero clauses omitted; "N already
  gone" for `missing`) followed by one `title: error` line per failure.
- `selectionAfterBulkDelete(selected, plan, result)` returns a new `Set` without the deleted and
  `missing` ids; skipped and failed ids stay selected.
- `bulkDeleteFlow(plan, deps)` is the click's sequence with the screen's effects injected
  (`ask`, `notify`, `del`, `reload`, `setSelection`; `ask` not `confirm`, because a source pin keeps
  the literal `confirm:` out of the screens): nothing deletable → `notify`, no `ask`; declined →
  nothing; confirmed → loop, selection update (functional), **reload, then the summary** (a failed
  reload is appended to the summary, never hides it — but on the screen `reload` is `load`, which
  never throws, so that line appears only if `reload` throws; a failed reload shows in the error
  banner). The Jobs screen's source pin (`live-wiring.test.ts`) counts exactly two `confirm(` calls
  there and checks their titles, one each: "Delete job" (the row's) and "Delete selected jobs".
- Files on disk are whatever `delete_job` does: a local job's directory is removed, a server-side job
  directory is left (as with the single Delete).

Tests (`bulk-delete.test.ts`) pin each status's side of the predicate (corrupt coordinates
included), the `rowActions` call and obedience, the three-way skipped split (cancellable / cancel under way / nothing offered) and its wording, the
order, hidden/missing, the mid-list failure, the sequential start order, the selection rule and the
flow's order (declined → nothing; summary after the reload). The screen's own JSX is not unit-tested.

## The fan-out core (`src/jobs/fanout.ts`, `src/jobs/fanout-children.ts`) — ADR-024 o27

The pure-plus-thin layer the five fan-outs (connectivity, DFT re-opt, and the scan-profile, NEB-band
and 2D-surface OptTS refines) share, so each guarantee is held and tested once.

- **The choice** (`fanout-hooks.tsx`) — `useFanoutTarget(sourceBackendId)` loads
  `list_server_profiles`, builds `runTargetOptions`, preselects `resolveSourceTarget(options,
  backendId)`; a choice made during the load wins; a failed (or non-list) load leaves Local with the
  error; it writes nothing. `read()` gives the choice **now** as `{ target, name }` (refs, never a
  render's closure). `FanoutRunOn` renders `RunTargetSelect` + "runs on …" + the error beside the
  trigger (above the grid on the 2D surface). `useRemoteRecords(ids)` holds the children's records
  through `trackRemoteStates`. `tauriFanoutDeps(assignGroup)` supplies the gated fit (`fittedMaxcore`),
  `submitChild` and `get_job`.
- **The refines** (`fanout-refine.ts`) — `runOptTsRefine` reads the target first, then the source job
  (`get_job`), then `runFanout` in `open` mode with `onOpenAndRun`; it returns null when the child was
  opened, else the banner's text. Each panel passes its seed **and the frame the seed is**
  (`sourceFrame`, ADR-031 §4: scan profile `{scan, k: tsIndex}`, 2D node `{scan, k: row-1}` via
  `surfaceNodeSeed`, NEB band `{neb_ts}`); the refine hands the frame to its `create` closure
  (`createOptTsJob`), and opens the child with `OpenAndRun(id, target)` — a child Rust created without a
  recorded source says so on its own card (`SourceCard`, below). When the child is created but not opened
  (its group or its open failed), the warning is appended to the report the panel shows.
- **The panels.** Re-opt (`JobDetailScreen`) and connectivity (`ConnectivityPanel`) call `runFanout`
  directly (`submitEach` / `createAllThenSubmit`), read the target at the click, and show
  `fanoutReport` in their banners; connectivity persists `{ forwardId, backwardId, target }` through
  `onCreated`, polls each child's full row (NotFound → gone), labels it with `childLabel`, shows a
  `failed`/`lost` child's `error_message`, and refuses Reset by `resetRefusal`. The re-opt aggregate
  gets the children's rows and records. Both show one warn line per child created without a recorded
  source under their report (`unrecordedWarnings` + `UnrecordedWarnings`).
- **Geometry lineage at the create sites** (`jobs/lineage.ts`, ADR-031 §4) — `SourceFrame` mirrors Rust's
  tagged enum (`{kind:"final"} | {kind:"scan",k} | {kind:"neb_image",k} | {kind:"neb_ts"} |
  {kind:"mode",k,delta_ang}`; the shapes are the shared `src-tauri/tests/fixtures/lineage/source_frames.json`).
  `createOptTsJob({ sourceJobId, sourceFrame, title, inputContent })` is the **only** caller of
  `create_optts_job` (a source-scan test fails on any other string literal naming the command), so no site
  can forget the required frame. `unrecordedWarning(job)` is "створено без джерела: <note>" for an
  Unrecorded job (note on one line, cut at 200 characters), else null; `unrecordedWarnings(jobs)` names
  each by its title. **Where it shows:** where the panel stays — the per-child lines of the re-opt and
  Connectivity fan-outs and a refine's failure report — and, because New Job leaves for the Jobs list, as
  New Job's `onCreatedDraft(createdNotice)` → the Jobs list's notice (App's `jobs` screen state). **Not on
  the detail**: a navigating create no longer carries a notice there (`OpenAndRun`, `onOpenDetail` and the
  `job-detail` screen state have no `createdNotice`); the job's own card says it ("Джерело не записано —
  …"), ADR-031 §8.
- **Geometry lineage on the card — the reads and the display parser** (`jobs/lineage.ts`, `jobs/lineage-ref.ts`,
  ADR-031 §8, L4; the card that shows them is `jobs/SourceCard.tsx`, below). `getSourceChain(jobId)` and
  `listDerivedJobs(jobId)` are the typed wrappers of `get_source_chain` / `list_derived_jobs` (the only
  names of the two commands in `src/`, source-scanned); their types mirror Rust's `ChainElement`, `ChainEnd`
  (`root | ref | cycle | capped`), `SourceChain`, `DerivedJob`. `parseCanonicalRef(text)` parses a stored
  ref **only if it is canonical** (the accept set of Rust's `parse_canonical`, checked against the shared
  `lineage_refs.json` — `canonical` / `notCanonical` / `invalid`); anything else is `null`.
  `describeRef(raw)` → `{canonical, label, raw}`: **a ref that is not canonical gets no label** and the card
  shows `raw`; `raw` is always the tooltip. The labels use the numbering of the source's own panel:
  scan "точка k+1" (`ScanProfilePanel` `point {clamped + 1}`), GOAT "конформер k+1" (the re-opt title
  `#index+1`), NEB "TS" / "образ k" (the NEB panel's 0-based `Image k`), mode `col<k>, ±δ Å`
  (`modeLabelOrColumn(k, [])` — the raw `.hess` column, never a table `#` — and the stored δ verbatim),
  IRC "IRC F" / "IRC B" / "IRC TS" (`job:<id>/irc:F|B|TS`, kind `irc` with `end`; ADR-029 E7 — ORCA's
  direction or the IRC job's TS, never "reactant" / "product"; only Rust's exact spelling, so `irc:ts`
  is not canonical and is shown raw); a whole-job ref (`job:<id>`), `molecule:` and `smiles:` carry no
  frame label. `chainLinks(chain)` gives
  each element the frame its successor was seeded from; `chainEndText(end)` is the end of the chain as
  stored ("джерело видалено (<ref>)", "молекула <id>", "SMILES <s>", a cycle or cap saying the chain is not
  whole, an unreadable ref shown raw), `null` for a root. `chainEnding(chain)` is the old end of the
  chain: `chainEndText`, and — for a walk that ended at a root whose oldest ancestor is **Unrecorded** — "…
  (джерело не записано: <причина>)" (note on one line, cut at 120 characters), so a chain broken by an
  unrecorded write is not read as a true root. `scanPointLabel(k)` ("точка k+1") is the one function of the
  card's scan label and the 2D panel's node tooltip.
- **The source card** (`jobs/SourceCard.tsx`, ADR-031 §8, L4 Part B) — mounted by `JobDetailScreen` under
  the title block, for the loaded job. **Recorded** (`source_ref` set): "Джерело:" reads `get_source_chain`
  and shows the chain **newest last**, each ancestor a `linkish` button (`onOpenJob`; short id + title),
  the frame of it its successor was seeded from after a "·" (`describeRef`; a whole-job ref has none; a
  stored ref that is not canonical is shown **raw**, never labelled), the raw canonical ref as the tooltip,
  and "ця задача" (not a link) last; the old end (`chainEnding`) comes first, before an arrow.
  **Unrecorded** (`source_note` set, no ref): a `banner warn` "Джерело не записано — <note>" (note on one
  line), no chain read. **None**: no "Джерело" line and no chain read. "Похідні (N)" reads
  `list_derived_jobs` (every job) and lists each child (short id, title, frame label, raw ref tooltip, a
  link) in a `<details>` that is open up to `DERIVED_OPEN_MAX` = 8 children and folded under its count
  beyond; none shows nothing. **Both reads once per job open** (the effect is keyed on the job id and on
  whether it has a ref — a refreshed row does not re-read; no polling). A **failed read** shows an error
  banner ("Не вдалося прочитати джерело: …" / "…похідні задачі: …", a reply that is not a list included),
  never an empty chain or list.
- **The automatic-retry card** (`jobs/AutoRetryCard.tsx`, pure helpers in `jobs/auto-retry.ts`; ADR-024
  o29 item 8) — mounted by `JobDetailScreen` under the source card, only for a job that can have retry
  links (`hasRetryLinks`: a `lost` job, or `auto_retry` / `retry_of_job_id` set). A **lost** job shows its
  **stored decision line verbatim** (`splitDecision` takes the last line of `error_message` when it opens
  with "Retried automatically as " or "Not retried automatically: " — never re-derived), and the error
  banner (`data-testid="job-error"`) shows the rest of the message; while its retry exists, "— open
  <title>" links it (`onOpenJob`); a line that says "Retried" whose retry is gone adds "(the retry was
  deleted)" instead of a link. An **automatic retry** shows "Automatic retry of <title>", the title a link
  to the original while it exists, else "a job that no longer exists" with no link (the stored
  `retry_of_job_id` has no FK and is never linked by itself). Both partners come from one read per job
  open, `read_retry_links` (`RetryLinks { retry_of, retried_as }`, each `{ id, title }` or null); a failed
  read, or a reply that is not that object, shows an error line. Tests: `jobs/auto-retry.test.ts`,
  `jobs/AutoRetryCard.test.tsx`, `screens/JobDetailScreen.autoretry.test.tsx`.
- **`resolveSourceTarget(options, backendId)`** (`remote.ts`, beside `resolveRunTarget`) — the
  preselect: the source job's `backend_id` while it is among `runTargetOptions` **and** enabled; else
  Local (`null`). A NULL `backend_id` (a local source, a deleted profile) is Local.
- **`fittedMaxcore(target)`** — `invoke("fitted_maxcore")`, Rust's gated `%maxcore` for the target
  ([execution-backends.md](execution-backends.md)); `FittedMaxcore { mib, source, clamped }` in
  `types.ts`.
- **`classifySubmit(response)`** — `SubmitResponse` → `ChildOutcome`: `enqueued`; `pending`
  (`not_claimed` at `step: "submit"` with refusal kind `blocked` or `slot_check_failed` — Rust's
  `makes_pending`, o27.14.3); `notOnServer` (any other
  `not_claimed`); `killUserProcesses`; `interrupted` (`failed_after_claim`); `unknown`; `local` (a null
  answer). Decided on the refusal's variant, never its text. `keepsGoing`: `enqueued`, `pending`,
  `local`.
- **`submitChild(id, target, submit?)`** — `submit_job`, returning `{ outcome, notices }`
  (`submitNotices`' three texts); a refusal is **thrown raw**, no message composed (o27.12.5).
- **`runFanout(plan, deps)`** — fit → build → create → assign the group → submit or open, with every
  effect injected (`fit`, `create`, `assignGroup`, `submit`, `getJob`). It never throws and calls
  nothing else (no setting is written; not `last_run_target`).
  - `plan.readTarget()` is called **once**; that value reaches both `fit` and the submit or open.
  - A failed fit → `notCreated` with "could not prepare a job for <name>: …"; a failed build (a
    post-condition) → `notCreated`; nothing is created in either.
  - `run.kind`: `submitEach` (re-opt: create, assign, submit, child by child; the **stop rule** — go on
    only while `keepsGoing`; the rest are not created); `createAllThenSubmit` (connectivity: create
    every child, `onCreated(jobs)` **before any submit** — also with the forward child alone when the
    backward create fails (o27.14.4) — assign, then submit in order under the stop rule — a later
    child stays a draft); `open` (the refines: create, assign, `openAndRun(id, target)`).
  - When `submit` throws, the row is **re-read** (`getJob`) before it is called a draft; a non-draft
    status is named as it is, a failed re-read says the state is unknown.
- **Messages** — `fanoutSummary` counts by outcome ("2 queued, 1 waiting for the slot, 1 not on the
  server (Retry in its detail), 2 not created"); `refusedChildMessage` gives a server draft its title,
  the reason and `fittedForSentence` ("It was fitted for <server> (%maxcore P) — the Jobs table can
  only run it locally, where P may not fit; re-run the fan-out instead"), a local draft the reason
  only; `leftChildMessages` names **every** child left as a draft by its title — refused, held back
  by the stop rule, a failed group assignment, a sibling's failed create (o27.14.2);
  `fanoutReport` joins the summary, those names and the failure, and says "no job was created" only
  for `notCreated`.
- **Children on the page** (`fanout-children.ts`) — `isConnectivityChildTerminal` (parsed, failed,
  cancelled, `lost`, `draft`, and `completed` with an `error_message`); `childLabel(job, record)`: a
  draft reads "not submitted (draft)", a live remote child its `remoteView` badges (with "— open the
  job to Retry" when the view offers Retry submit), anything else its status; `resetRefusal` /
  `resetAllowed` over each child's `ChildRead` (`read` / `unread` / `gone`, o27.14.1): refused while a
  child is queued (a pending submit included), running or cancelling, briefly while one is unread;
  a gone (deleted) child allows it. `isNotFound(e)` reads Rust's `"not found: …"`. The re-opt aggregate (`aggregateReopt(raw, ensemble, childRows?)`) gives a draft
  child "not submitted (draft)" and, given the rows and remote records, a remote child its
  `childLabel`; without them, "still running".
- **Tests** (`fanout.test.ts`, `fanout-children.test.ts`, `reopt-aggregate.test.ts`,
  `remote.test.ts`), each control run red and restored: the enabled check dropped from
  `resolveSourceTarget`; pending read off the refusal's text; `target: null` hard-coded in the submit;
  the select re-read after the fit; the stop rule ignored; backward submitted after a refused forward;
  the re-read dropped; the ids reported after the submits; a `last_run_target` write; the fitted-for
  sentence on a local child; the old "no jobs created" text on a created run; `lost` removed from
  `isConnectivityChildTerminal`; the draft reason reverted to "still running"; Reset allowed while
  live; the Retry pointer dropped from `childLabel`; the prepare-step slot check read as pending
  (o27.14.3); a gone child read as unread (o27.14.1); drafts counted but not named (o27.14.2); no
  `onCreated` when the backward create fails (o27.14.4).
- **Panel and screen tests** (jsdom, `invoke` faked by `fakeTauri`): `ConnectivityPanel.fanout.test.tsx`
  (the TS's target preselected, fitted and submitted twice there; the target captured at the click
  against a change during the TS read; a refused fit creates nothing; backward held back and named; a
  badge only opens; remote and draft labels; the failed/lost banner; Reset refused while live and
  allowed for a deleted child), `refine-panels.fanout.test.tsx` (the 2D surface — the contour stubbed
  to one clickable node —, the NEB band and the 1D profile: preselect, fit, `onOpenAndRun(child,
  target)` with no submit of their own, the click's target against a change during the source read,
  a refused fit), `JobDetailScreen.fanout.test.tsx` (re-opt on its target, the stop rule's counts, a
  draft child in the aggregate; a fan-out child's server refusal with the fitted-for sentence, Create &
  Run's and a local child's without), `fanout-hooks.test.tsx` (preselect, a choice during the load
  wins, a failed load, `fanoutChildRefusal`). Their controls are listed in the log entry.

## Queue control (status bar)

- The **Pause/Resume button always renders** (you can pause *ahead* of stacking jobs, and the
  `paused` state stays visible once the queue drains). Adaptive `queueLabel`: activity → `1 running,
  2 waiting`; empty + not paused → `idle`; empty + paused → `paused`. A `.queue-paused` class
  (`var(--warn)`) highlights the indicator whenever paused. `togglePause` flips `queue.paused`
  optimistically right after the successful `invoke` (label updates immediately; `refreshQueue` still
  runs in `finally` to reconcile counts). The backend
  (`pause_queue`/`resume_queue`/`is_queue_paused`) is untouched. The counts come from `queueCounts`
  (`src/jobs/status.ts`): a `cancelling` job counts as running, since the server is still busy with it;
  a `lost` job is terminal and counts as neither.

## Quirks

- **Offline Monaco** — the worker path double-map (see Editor); `debugging/001`.
- **WebKitGTK `<select>`** — native GTK selects ignore the inherited `.input` colour and render
  dark-on-dark. The fix (`-webkit-appearance:none` + explicit colour/background + an inline-SVG
  chevron) lives on the **`select` element selector** (`.select` kept as an alias), so **every**
  `<select>` is covered by default (a new class silently missed the fix once — that's why it's on the
  element). `.select:disabled` and `.input[type=number]` are pinned dark too; the `option` popup is a
  native GTK menu, so its styling is best-effort. `debugging/003`.
- **recharts** `ResponsiveContainer` mismeasures 0×0 in WebKitGTK — pass explicit pixel widths.
- **StrictMode double-submit** — a `didSubmit` ref neutralises the dev double-mount; the backend slot
  mutex is the real guard.
- **Listeners-first** — attach event listeners before the action that produces events (submit,
  backfill), so no early output/status/convergence is lost.
- **`NewJobScreen` remounts on every nav, and its mount resets nothing** (ADR-026). State that must
  survive a tab switch goes in the draft store, never in `useState`; a mount effect that writes the
  draft must be idempotent under StrictMode's double run (the `seedId` check) or run "while a state
  holds" rather than "once per mount" (the frame seed).
- **Round swatches** — `.fragment-swatch` is `border-radius: 50%` (one rule, `FragmentList` +
  `AtomInspector`); a hollow square swatch beside the "Numbers" checkbox read as an unchecked checkbox.

## The "For SI…" dialog (`src/export/SiExportDialog.tsx`) — ADR-021 B12

The sidebar's per-group export chooser (`GroupSidebar.tsx`) offers **For SI…** beside Curated… / Full…; it
opens a modal (`.si-dialog`, a fixed overlay) for that group. The pure logic is `src/export/si-dialog.ts`
(the prefix fields — only for units with an uncoded job, pre-filled with the proposal, upper-cased ASCII —,
`exportGate` with every reason it is closed, the new-numbering ticks, the equal-prefix warning that is
**never** part of the gate (fork P3), the code-import report and its reserved-rows confirmation); the typed
wrappers are in `src/export/save.ts` and the types, mirroring the Rust structs, in `src/types.ts`. A typed
prefix is checked by `si_check_prefix` 300 ms after the last keystroke; every backend refusal is shown
verbatim and the plan reloaded. **State:** the run (an SI export, a code import, or the re-parse the dialog
started) lives in the small Zustand store `useSiRun` (`src/export/si-run.ts`, `runSi`), so it outlives the
dialog: closing does not cancel it, reopening shows it as running, and an outcome with no dialog open goes to
a native message. The backend's shared run flag is what enforces one run at a time; a second start in this
window is recorded as a refused outcome, not thrown unseen. Behaviour and texts:
[group-export.md](group-export.md) "The "For SI…" dialog". Tests: `src/export/si-dialog.test.ts` (pure, the
gates), `src/export/si-run.test.ts` (the store) and `src/export/SiExportDialog.test.tsx` (wired, commands mocked). Render is Anton's live gate.

## Screens (later phases)

- **Results** (summary card, trajectory player, IR spectrum + mode animation, orbital isosurfaces,
  export) — **done** (Phase 3); the results-frontend detail lives in
  [results-ui.md](results-ui.md) (`src/screens/ResultsCard.tsx`, `src/spectrum/`, `src/trajectory/`,
  `src/orbitals/`, `src/export/`).
- **Manual** (FTS search panel) — **done** (Phase 4.4, below).
- **Server profiles** in Settings and the **"Run on"** select in New Job — Phase 5 (above).

## State (current & planned)

Current: two Zustand stores for New Job — the scene store (`useSceneStore`) for its geometry and the
draft store (`useNewJobDraft`, ADR-026) for the rest of the draft and the builder/Run on/group
preferences; the SI run store (`useSiRun`, above); everything else is local `useState` + `invoke` wrappers over SQLite reads. Planned, as pain appears: a `jobsStore` (job list +
live statuses), `settingsStore`. Don't reach for react-query until it hurts.

## Conventions

TypeScript strict; functional components + hooks; no `any` without a comment. 3Dmol.js instances must
be explicitly destroyed on unmount (WebGL context leaks). Log console appends via event batching
(100 ms flush), capped at 5000 lines.
