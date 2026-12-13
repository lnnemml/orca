/** Test-only fixtures for the fan-out core (imported by the vitest files only). */
import type { Job, PalAlignment, RemoteState, ServerProfile, SubmitOutcome, SubmitResponse } from "../types";

/** uni's remote coordinates. */
export const UNI_COORDS = { remote_host: "uni", remote_job_dir: "/home/anton/.orcastudio/jobs/j1", remote_socket: "/tmp/ts-slot-0" };

/** A user job row; local, a draft, unless overridden. */
export function makeJob(over: Partial<Job> = {}): Job {
  return {
    id: "j1",
    title: "child",
    input_content: "! HF",
    status: "draft",
    job_dir: null,
    energy: null,
    wall_time: null,
    error_message: null,
    created_at: "2026-11-26",
    started_at: null,
    completed_at: null,
    scene_json: null,
    scene_log_json: null,
    pathway_id: null,
    group_id: null,
    backend_id: null,
    remote_host: null,
    remote_job_dir: null,
    remote_socket: null,
    cancel_requested_at: null,
    cancel_sent_at: null,
    submit_pending_since: null,
    origin: "user",
    mcp_reasons: null,
    grant_id: null,
    mcp_state: null,
    mcp_target: null,
    source_ref: null,
    source_job_id: null,
    source_note: null,
    run_started_at: null,
    run_ended_at: null,
    run_clock: null,
    retry_of_job_id: null,
    auto_retry: false,
    ...over,
  };
}

/** A remote record with nothing known, as `remote_job_state` returns before a decision. */
export function makeRecord(over: Partial<RemoteState> = {}): RemoteState {
  return {
    known: null,
    check_error: null,
    fetch: { strikes: 0, stopped: false },
    last_contact: null,
    cancel_sends: { failures: 0, stopped: false },
    sweeps: { count: 0, stopped: false },
    pending_submit: null,
    undecided: null,
    re_enqueue_waiting: null,
    ...over,
  };
}

const PAL: PalAlignment = { input_nprocs: null, nprocs: 24, mask_cpus: 24, rewritten: true };

/** A `submit_job` answer from a server with this outcome. */
export function submitResponse(outcome: SubmitOutcome, over: Partial<SubmitResponse> = {}): SubmitResponse {
  return {
    outcome,
    pal: PAL,
    notice: "[OrcaStudio] %pal nprocs aligned to 24 (the server profile's core mask has 24 CPUs; the input had no %pal)",
    memory_notice: null,
    failure: outcome.outcome === "enqueued" ? null : "not submitted",
    ...over,
  };
}

/** One of each `SubmitOutcome`, as Rust serializes it. */
export const OUTCOMES = {
  enqueued: { outcome: "enqueued", tsp_id: 7 },
  blocked: {
    outcome: "not_claimed",
    step: "submit",
    refusal: { kind: "blocked", detail: { blockers: [] } },
  },
  slotCheckFailed: { outcome: "not_claimed", step: "submit", refusal: { kind: "slot_check_failed", detail: "scan timed out" } },
  // A slot check that failed at prepare (step 3's socket state): not pending in Rust (`makes_pending`).
  slotCheckFailedAtPrepare: {
    outcome: "not_claimed",
    step: "prepare",
    refusal: { kind: "slot_check_failed", detail: "socket state: timed out" },
  },
  lockBusy: { outcome: "not_claimed", step: "submit", refusal: { kind: "lock_busy", detail: { openers: "pid 4242" } } },
  unreachable: { outcome: "not_claimed", step: "prepare", refusal: { kind: "other", detail: "ssh: connect to host uni: timed out" } },
  // A refusal whose TEXT names the slot but whose variant is `other`: must not read as pending.
  slotWordsOther: { outcome: "not_claimed", step: "submit", refusal: { kind: "other", detail: "slot busy: the core mask is held" } },
  kup: { outcome: "kill_user_processes", evidence: { rc: 0, stdout: "b true", stderr: "" } },
  failedAfterClaim: { outcome: "failed_after_claim", reason: "tsp exited 1" },
  unknown: { outcome: "unknown", reason: "ssh exit 255" },
} satisfies Record<string, SubmitOutcome>;

/** uni, a run target (the id `p-uni`), and lab, which is not. */
export const FANOUT_PROFILES: ServerProfile[] = [
  {
    id: "p-uni",
    name: "uni",
    host: "uni",
    remote_orca_path: "/opt/orca/orca",
    remote_scratch_dir: "/home/anton/.orcastudio",
    core_mask: "0-23",
    orca_version: "6.1.1",
    openmpi_version: null,
    core_count: 24,
    verified_at: "2026-11-26 09:00:00",
    created_at: "2026-10-03 14:20:01",
    slot_count: 1,
    availability_window: null,
    mem_total_kib: 65795232,
    disk_avail_bytes: 78360924160,
    host_facts_at: "2026-11-26 09:00:00",
    auto_retry_lost: true,
    run_target: { is_run_target: true, reason: null },
  },
  {
    id: "p-lab",
    name: "lab",
    host: "lab",
    remote_orca_path: "/opt/orca/orca",
    remote_scratch_dir: "/home/x/.orcastudio",
    core_mask: null,
    orca_version: null,
    openmpi_version: null,
    core_count: null,
    verified_at: null,
    created_at: "2026-10-03 14:20:01",
    slot_count: 1,
    availability_window: null,
    mem_total_kib: null,
    disk_avail_bytes: null,
    host_facts_at: null,
    auto_retry_lost: true,
    run_target: { is_run_target: false, reason: "the profile has no core mask" },
  },
];

/** The fitted `%maxcore` the fake Rust answers: uni's P, or the laptop's. */
export const UNI_FITTED = 2300;
export const LOCAL_FITTED = 1600;

/** A recording fake of the Tauri commands a fan-out uses. `jobs` answers `get_job`; created
 *  children are added to it, ids `child-1`, `child-2`, …; every call is in `calls`. */
export function fakeTauri(jobs: Record<string, Job>, over: Partial<Record<string, (args: Record<string, unknown>) => unknown>> = {}) {
  const calls: { cmd: string; args: Record<string, unknown> }[] = [];
  let n = 0;
  const impl = async (cmd: string, args: Record<string, unknown> = {}): Promise<unknown> => {
    calls.push({ cmd, args });
    const custom = over[cmd];
    if (custom) return custom(args);
    switch (cmd) {
      case "list_server_profiles":
        return FANOUT_PROFILES;
      case "list_groups":
        return [];
      case "list_derived_jobs":
        return []; // the job card's "Похідні" read (ADR-031 §8): none unless a test says otherwise
      case "fitted_maxcore":
        return args.target == null
          ? { mib: LOCAL_FITTED, source: "local_fitted", clamped: false }
          : { mib: UNI_FITTED, source: "server_proposal", clamped: false };
      case "get_job": {
        const job = jobs[String(args.id)];
        if (!job) throw `not found: job ${String(args.id)}`;
        return job;
      }
      case "create_optts_job":
      case "create_reopt_job": {
        n += 1;
        const job = makeJob({ id: `child-${n}`, title: String(args.title), input_content: String(args.inputContent) });
        jobs[job.id] = job;
        return job;
      }
      case "submit_job":
        return args.target == null ? null : submitResponse(OUTCOMES.enqueued);
      case "remote_job_state":
        return { seq: 0, state: null };
      case "read_job_output":
      case "read_job_convergence":
        return [];
      default:
        return null;
    }
  };
  return { impl, calls, of: (cmd: string) => calls.filter((c) => c.cmd === cmd).map((c) => c.args) };
}
