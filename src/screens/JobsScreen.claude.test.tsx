// @vitest-environment jsdom
/**
 * ADR-027 M4b Part B at screen level: the Jobs table's Claude marks and its reloads. The badge, a
 * PROPOSED draft's first reason, "Claude is submitting" in Run's place with no Delete, and the two
 * events that re-read the list (`job:status`, which carries no `mcp_state`; `groups:changed`). The
 * screen is rendered whole with `invoke` and `listen` mocked.
 *
 * Render correctness (placement, spacing, colour) is Anton's live gate; these pin behaviour only.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";

import type { Job, ServerProfile } from "../types";
import { DELETED_PROFILE_NOTE, LEGACY_DRAFT_NOTE } from "../jobs/claude";
import { PROFILES_UNREAD_REASON } from "../jobs/remote";

const invokeMock = vi.fn<(cmd: string, args?: Record<string, unknown>) => Promise<unknown>>();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (cmd: string, args?: Record<string, unknown>) => invokeMock(cmd, args) }));

/** Every registered listener, by event, with its unlisten state. */
const listeners: { event: string; handler: (e: { payload: unknown }) => void; unlistened: boolean }[] = [];
/** When set, a `listen` registration waits for it: the listeners are "not attached yet". */
let hold: Promise<void> | null = null;
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (event: string, handler: (e: { payload: unknown }) => void) => {
    if (hold) await hold;
    const entry = { event, handler, unlistened: false };
    listeners.push(entry);
    return () => {
      entry.unlistened = true;
    };
  },
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ confirm: async () => true, message: async () => {}, open: async () => null }));

import { JobsScreen } from "./JobsScreen";

function job(over: Partial<Job> = {}): Job {
  return {
    id: "j1",
    title: "a job",
    input_content: "! HF",
    status: "draft",
    job_dir: null,
    energy: null,
    wall_time: null,
    error_message: null,
    created_at: "2026-11-23 10:00:00",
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

const REASONS = JSON.stringify([
  { row: "P5", message: "memory is over the limit" },
  { row: "P7", message: "server is full" },
]);

function profile(over: Partial<ServerProfile> = {}): ServerProfile {
  return {
    id: "p-uni",
    name: "uni",
    host: "uni.example",
    remote_orca_path: "/opt/orca/orca",
    remote_scratch_dir: "/scratch",
    core_mask: "0-23",
    orca_version: "6.1.1",
    openmpi_version: "4.1.8",
    core_count: 24,
    verified_at: "2026-11-20 10:00:00",
    created_at: "2026-11-19 10:00:00",
    slot_count: 1,
    availability_window: null,
    mem_total_kib: 100_000_000,
    disk_avail_bytes: 1_000_000_000,
    host_facts_at: "2026-11-20 10:00:00",
    auto_retry_lost: true,
    run_target: { is_run_target: true, reason: null },
    ...over,
  };
}

let rows: Job[] = [];
/** What `list_server_profiles` answers; null makes it fail (the profiles are "not read"). */
let profiles: ServerProfile[] | null = [];
const onOpenDetail = vi.fn<(jobId: string, autoRun: boolean, runTarget?: string | null) => void>();
const calls = (cmd: string) => invokeMock.mock.calls.filter(([c]) => c === cmd).length;

function mount() {
  return render(<JobsScreen onOpenDetail={onOpenDetail} queuePaused={false} selection={{ kind: "all" }} onSelectionChange={() => {}} />);
}

/** Emit an event to every listener of it that is still attached. */
function emit(event: string, payload: unknown = null) {
  act(() => {
    listeners.filter((l) => l.event === event && !l.unlistened).forEach((l) => l.handler({ payload }));
  });
}

beforeEach(() => {
  rows = [];
  profiles = [];
  onOpenDetail.mockReset();
  hold = null;
  listeners.length = 0;
  invokeMock.mockReset();
  invokeMock.mockImplementation(async (cmd) => {
    if (cmd === "list_jobs") return rows;
    if (cmd === "list_groups") return [];
    if (cmd === "list_server_profiles") {
      if (profiles === null) throw new Error("profiles unavailable");
      return profiles;
    }
    if (cmd === "remote_job_state") return { seq: 0, state: null };
    return null;
  });
});
afterEach(cleanup);

describe("JobsScreen: Claude's marks", () => {
  // CONTROL: `isClaudeJob` true for every job → the user row gets the badge → red.
  it("badges Claude's jobs and no others", async () => {
    rows = [job({ id: "c", title: "from claude", origin: "mcp" }), job({ id: "u", title: "from anton" })];
    mount();
    await waitFor(() => expect(screen.getByText("from claude")).toBeTruthy());
    const badges = screen.getAllByTestId("claude-badge");
    expect(badges).toHaveLength(1);
    expect(badges[0]!.closest("tr")!.textContent).toContain("from claude");
  });

  it("shows a PROPOSED draft's first reason in its row, and none for others", async () => {
    rows = [
      job({ id: "p", title: "proposed", origin: "mcp", mcp_reasons: REASONS }),
      job({ id: "s", title: "submitting", origin: "mcp", grant_id: "g1", mcp_state: "submitting", mcp_reasons: REASONS }),
      job({ id: "u", title: "user", mcp_reasons: REASONS }),
    ];
    mount();
    await waitFor(() => expect(screen.getByText("proposed")).toBeTruthy());
    const reasons = screen.getAllByTestId("claude-reason");
    expect(reasons).toHaveLength(1);
    expect(reasons[0]!.textContent).toBe("P5: memory is over the limit (+1)");
    expect(reasons[0]!.closest("tr")!.textContent).toContain("proposed");
  });

  // CONTROL: let `parseJobReasons` throw → the whole table fails to render → red.
  it("renders the table when a row's reasons are malformed", async () => {
    rows = [job({ id: "p", title: "bad reasons", origin: "mcp", mcp_reasons: "not json {" }), job({ id: "q", title: "fine" })];
    mount();
    await waitFor(() => expect(screen.getByText("fine")).toBeTruthy());
    expect(screen.getByTestId("claude-reason").textContent).toBe("reasons unreadable");
  });
});

describe("JobsScreen: Run and Delete for a draft Claude is submitting (Anton, 2026-11-23)", () => {
  const rowOf = (title: string) => screen.getByText(title).closest("tr")!;
  const buttonsOf = (title: string) => Array.from(rowOf(title).querySelectorAll("button")).map((b) => b.textContent);

  // CONTROL: make `rowActions` offer the plain draft's actions for a submitting one → Run and Delete are back → red.
  it("replaces Run with a disabled 'Claude is submitting' and offers no Delete", async () => {
    rows = [
      job({ id: "s", title: "submitting", origin: "mcp", grant_id: "g1", mcp_state: "submitting" }),
      job({ id: "d", title: "ordinary draft" }),
    ];
    mount();
    await waitFor(() => expect(screen.getByText("ordinary draft")).toBeTruthy());

    const sub = buttonsOf("submitting");
    expect(sub).toContain("Claude is submitting");
    expect(sub).not.toContain("Run locally");
    expect(sub).not.toContain("Delete");
    const button = screen.getByTestId("claude-submitting") as HTMLButtonElement;
    expect(button.disabled).toBe(true);

    const plain = buttonsOf("ordinary draft");
    expect(plain).toContain("Run locally");
    expect(plain).toContain("Delete");
    expect(plain).not.toContain("Claude is submitting");
  });

  // A terminal row a crash left flagged (Anton chose (b)): Open stays, no Delete, a muted note instead.
  // CONTROL: let `rowActions` keep `delete` on a flagged terminal row -> the Delete button is back -> red.
  it("holds Delete back on a terminal job that still carries mcp_state, with a note", async () => {
    rows = [
      job({ id: "stuck-id", title: "stuck", status: "completed", origin: "mcp", grant_id: "g1", mcp_state: "submitting" }),
      job({ id: "done-id", title: "done", status: "completed" }),
    ];
    mount();
    await waitFor(() => expect(screen.getByText("done")).toBeTruthy());
    expect(buttonsOf("stuck")).toContain("Open");
    expect(buttonsOf("stuck")).not.toContain("Delete");
    expect(rowOf("stuck").querySelector("[data-testid='delete-held']")).not.toBeNull();
    expect(buttonsOf("done")).toContain("Delete");
    expect(rowOf("done").querySelector("[data-testid='delete-held']")).toBeNull();
  });

  // The PROPOSED draft (no grant, no state) is an ordinary draft: Run and Delete as any.
  it("offers a PROPOSED draft Run and Delete", async () => {
    // It runs on its stored target (a draft without one has no Run, M4c item 4).
    rows = [job({ id: "p", title: "proposed", origin: "mcp", mcp_reasons: REASONS, mcp_target: "local" })];
    mount();
    await waitFor(() => expect(screen.getByText("proposed")).toBeTruthy());
    expect(buttonsOf("proposed")).toEqual(expect.arrayContaining(["Run locally", "Delete"]));
  });

  // The event carries no mcp_state: the row changes only because the list is read again.
  // CONTROL: drop the `job:status` subscription → the row stays "Claude is submitting" → red.
  it("lets 'Claude is submitting' clear on the next job:status, by re-reading the list", async () => {
    rows = [job({ id: "s", title: "submitting", origin: "mcp", grant_id: "g1", mcp_state: "submitting" })];
    mount();
    await waitFor(() => expect(screen.getByTestId("claude-submitting")).toBeTruthy());
    rows = [job({ id: "s", title: "submitting", origin: "mcp", grant_id: null, mcp_state: null, status: "queued" })];
    emit("job:status", { job_id: "s", status: "queued" });
    await waitFor(() => expect(screen.queryByTestId("claude-submitting")).toBeNull());
  });
});

describe("JobsScreen: the reloads", () => {
  // CONTROL: remove the `groups:changed` subscription → `list_groups` is not read again → red.
  it("re-reads jobs and groups on groups:changed", async () => {
    mount();
    await waitFor(() => expect(calls("list_groups")).toBe(1));
    emit("groups:changed");
    await waitFor(() => expect(calls("list_groups")).toBe(2));
    expect(calls("list_jobs")).toBe(2);
  });

  it("re-reads on job:status", async () => {
    mount();
    await waitFor(() => expect(calls("list_jobs")).toBe(1));
    emit("job:status", { job_id: "x", status: "running" });
    await waitFor(() => expect(calls("list_jobs")).toBe(2));
  });

  // CONTROL: skip `sub.dispose()` in the effect's cleanup → the listeners stay attached → red.
  it("detaches both listeners on unmount, and reads nothing after it", async () => {
    const view = mount();
    await waitFor(() => expect(calls("list_jobs")).toBe(1));
    view.unmount();
    const mine = listeners.filter((l) => l.event === "groups:changed" || l.event === "job:status");
    expect(mine.map((l) => l.event).sort()).toEqual(["groups:changed", "job:status"]);
    expect(mine.every((l) => l.unlistened)).toBe(true);
    emit("groups:changed");
    emit("job:status");
    expect(calls("list_jobs")).toBe(1);
  });

  // CONTROL: call `load()` at once instead of after `sub.ready` -> the list is read while the listeners are
  // still pending, and a change in that gap is lost -> red.
  it("reads its list only once the listeners are attached (listen first, then ask)", async () => {
    let release: () => void = () => {};
    hold = new Promise<void>((resolve) => {
      release = resolve;
    });
    mount();
    await act(async () => {
      await new Promise((r) => setTimeout(r, 30));
    });
    expect(listeners).toEqual([]);
    expect(calls("list_jobs")).toBe(0);
    release();
    await waitFor(() => expect(calls("list_jobs")).toBe(1));
    expect(listeners.some((l) => l.event === "groups:changed")).toBe(true);
    expect(listeners.some((l) => l.event === "job:status")).toBe(true);
  });
});

describe("JobsScreen: a Claude draft's Run goes to its stored target (ADR-027 M4c amendment, item 3)", () => {
  const rowOf = (title: string) => screen.getByText(title).closest("tr")!;
  const buttonsOf = (title: string) => Array.from(rowOf(title).querySelectorAll("button")).map((b) => b.textContent);
  const runButton = (title: string) => Array.from(rowOf(title).querySelectorAll("button")).find((b) => /^Run/.test(b.textContent ?? ""));
  const claude = (over: Partial<Job>) => job({ origin: "mcp", grant_id: null, mcp_state: null, ...over });

  // CONTROL (ctl:ui_row_target): pass a target other than `mcp_target` (null, or a constant) to onOpenDetail -> red.
  it("labels a uni-targeted draft 'Run on uni', and its click opens the detail to auto-run on that profile id", async () => {
    profiles = [profile()];
    rows = [claude({ id: "u1", title: "uni draft", mcp_target: "p-uni" })];
    mount();
    await waitFor(() => expect(runButton("uni draft")).toBeTruthy());
    expect(runButton("uni draft")!.textContent).toBe("Run on uni");
    expect(buttonsOf("uni draft")).not.toContain("Run locally");
    fireEvent.click(runButton("uni draft")!);
    expect(onOpenDetail).toHaveBeenCalledTimes(1);
    expect(onOpenDetail.mock.calls[0], "[ctl:ui_row_target]").toEqual(["u1", true, "p-uni"]);
  });

  // CONTROL (ctl:ui_row_local_null): pass "local" through (skip `submitTargetOf`) -> Rust would look for a profile named "local" -> red.
  it("labels a local-targeted draft 'Run locally', and its click passes null (never the text 'local')", async () => {
    profiles = [profile()];
    rows = [claude({ id: "l1", title: "local draft", mcp_target: "local" })];
    mount();
    await waitFor(() => expect(runButton("local draft")).toBeTruthy());
    expect(runButton("local draft")!.textContent).toBe("Run locally");
    fireEvent.click(runButton("local draft")!);
    expect(onOpenDetail.mock.calls[0], "[ctl:ui_row_local_null]").toEqual(["l1", true, null]);
  });

  // The local target needs no profile: it runs even when the profile read failed.
  it("lets a local-targeted draft run while the profiles are not read", async () => {
    profiles = null;
    rows = [claude({ id: "l1", title: "local draft", mcp_target: "local" })];
    mount();
    await waitFor(() => expect(runButton("local draft")).toBeTruthy());
    expect((runButton("local draft") as HTMLButtonElement).disabled).toBe(false);
  });

  // CONTROL (ctl:ui_row_uni_local): label a uni-targeted draft "Run locally" and pass null -> red.
  it("never offers 'Run locally' for a draft targeted at a profile", async () => {
    profiles = [profile()];
    rows = [claude({ id: "u1", title: "uni draft", mcp_target: "p-uni" })];
    mount();
    await waitFor(() => expect(runButton("uni draft")).toBeTruthy());
    expect(buttonsOf("uni draft"), "[ctl:ui_row_uni_local]").not.toContain("Run locally");
  });

  // CONTROL (ctl:ui_row_legacy): let a null mcp_target fall through to a Run button -> red.
  it("shows the note and no Run on a legacy draft, and keeps Delete", async () => {
    profiles = [profile()];
    rows = [claude({ id: "o1", title: "legacy draft", mcp_target: null })];
    mount();
    await waitFor(() => expect(screen.getByText("legacy draft")).toBeTruthy());
    expect(runButton("legacy draft"), "[ctl:ui_row_legacy]").toBeUndefined();
    expect(rowOf("legacy draft").querySelector("[data-testid='draft-run-note']")!.textContent).toBe(LEGACY_DRAFT_NOTE);
    expect(buttonsOf("legacy draft")).toContain("Delete");
  });

  // CONTROL (ctl:ui_row_deleted): offer Run when the stored profile is not among the profiles -> red.
  it("shows the deleted-profile note and no Run when the stored profile is gone", async () => {
    profiles = [profile()];
    rows = [claude({ id: "g1", title: "gone draft", mcp_target: "p-gone" })];
    mount();
    await waitFor(() => expect(screen.getByText("gone draft")).toBeTruthy());
    expect(runButton("gone draft"), "[ctl:ui_row_deleted]").toBeUndefined();
    expect(rowOf("gone draft").querySelector("[data-testid='draft-run-note']")!.textContent).toBe(DELETED_PROFILE_NOTE);
  });

  // CONTROL (ctl:ui_row_not_run_target): ignore `enabled` -> the unverified profile's Run is clickable -> red.
  it("shows Run disabled with Rust's reason for a profile that is not a run target, and a click does nothing", async () => {
    profiles = [profile({ id: "p-lab", name: "lab", run_target: { is_run_target: false, reason: "the profile has no core mask" } })];
    rows = [claude({ id: "b1", title: "lab draft", mcp_target: "p-lab" })];
    mount();
    await waitFor(() => expect(screen.getByText("lab draft")).toBeTruthy());
    const button = runButton("lab draft") as HTMLButtonElement;
    expect(button.textContent).toBe("Run on lab");
    expect(button.disabled, "[ctl:ui_row_not_run_target]").toBe(true);
    expect(rowOf("lab draft").querySelector("[data-testid='draft-run-reason']")!.textContent).toBe("the profile has no core mask");
    fireEvent.click(button);
    expect(onOpenDetail).not.toHaveBeenCalled();
  });

  // CONTROL (ctl:ui_row_unread): while the profiles are unread, offer Run on the stored id -> red.
  it("shows a server-targeted draft's Run disabled while the profiles are not read, never the deleted note", async () => {
    profiles = null;
    rows = [claude({ id: "u1", title: "uni draft", mcp_target: "p-uni" })];
    mount();
    await waitFor(() => expect(screen.getByText("uni draft")).toBeTruthy());
    const button = runButton("uni draft") as HTMLButtonElement;
    expect(button.disabled, "[ctl:ui_row_unread]").toBe(true);
    expect(rowOf("uni draft").querySelector("[data-testid='draft-run-reason']")!.textContent).toBe(PROFILES_UNREAD_REASON);
    expect(rowOf("uni draft").querySelector("[data-testid='draft-run-note']")).toBeNull();
  });

  // The profile read is not the job list: a failing read leaves the list drawn.
  it("still draws the job list when the profile read fails", async () => {
    profiles = null;
    rows = [claude({ id: "u1", title: "uni draft", mcp_target: "p-uni" }), job({ id: "x", title: "a user draft" })];
    mount();
    await waitFor(() => expect(screen.getByText("a user draft")).toBeTruthy());
    expect(screen.queryByText(/profiles unavailable/)).toBeNull();
  });

  // The profiles are read again with the list, so a profile edited meanwhile changes the row.
  it("re-reads the profiles with the list: a profile that becomes a run target enables the row", async () => {
    profiles = [profile({ run_target: { is_run_target: false, reason: "not verified" } })];
    rows = [claude({ id: "u1", title: "uni draft", mcp_target: "p-uni" })];
    mount();
    await waitFor(() => expect(rowOf("uni draft").querySelector("[data-testid='draft-run-disabled']")).not.toBeNull());
    profiles = [profile()];
    emit("job:status", { job_id: "x", status: "running" });
    await waitFor(() => expect(runButton("uni draft")).toBeTruthy());
    expect((runButton("uni draft") as HTMLButtonElement).disabled).toBe(false);
  });

  // CONTROL (ctl:ui_row_user): give a user draft the Claude rule (a note / no Run) or a target -> red.
  it("leaves a user draft as it was: Run locally, opening the detail on this machine", async () => {
    profiles = null;
    rows = [job({ id: "d1", title: "user draft", mcp_target: null })];
    mount();
    await waitFor(() => expect(runButton("user draft")).toBeTruthy());
    expect(runButton("user draft")!.textContent).toBe("Run locally");
    expect(buttonsOf("user draft")).toContain("Delete");
    fireEvent.click(runButton("user draft")!);
    expect(onOpenDetail.mock.calls[0], "[ctl:ui_row_user]").toEqual(["d1", true, null]);
  });

  it("leaves a non-draft row's Open opening the detail without a run", async () => {
    rows = [job({ id: "c1", title: "done", status: "completed" })];
    mount();
    await waitFor(() => expect(screen.getByText("done")).toBeTruthy());
    fireEvent.click(Array.from(rowOf("done").querySelectorAll("button")).find((b) => b.textContent === "Open")!);
    expect(onOpenDetail.mock.calls[0]).toEqual(["c1", false]);
  });
});

describe("JobsScreen: 'Change target…' on a Claude draft (ADR-027 M4d amendment, item 7)", () => {
  const rowOf = (title: string) => screen.getByText(title).closest("tr")!;
  const selectOf = (title: string) => rowOf(title).querySelector<HTMLSelectElement>("[data-testid='retarget-select']");
  const runButton = (title: string) => Array.from(rowOf(title).querySelectorAll("button")).find((b) => /^Run/.test(b.textContent ?? ""));
  const claude = (over: Partial<Job>) => job({ origin: "mcp", grant_id: null, mcp_state: null, ...over });
  /** The select's choices after its resting label, as drawn. */
  const choices = (title: string) => Array.from(selectOf(title)!.options).map((o) => o.textContent);
  /** Choose `label` in the row's select, as the user does (the option's own value). */
  const pick = (title: string, label: string) => {
    const select = selectOf(title)!;
    const option = Array.from(select.options).find((o) => o.textContent === label);
    expect(option, `the option ${label}`).toBeTruthy();
    fireEvent.change(select, { target: { value: option!.value } });
  };
  /** Answer `retarget_mcp_draft` with `answer`, everything else as the default mock does. */
  function onRetarget(answer: (args: Record<string, unknown>) => Promise<unknown>) {
    const base = invokeMock.getMockImplementation()!;
    invokeMock.mockImplementation(async (cmd, args) => (cmd === "retarget_mcp_draft" ? answer(args ?? {}) : base(cmd, args)));
  }
  const retargetCalls = () => invokeMock.mock.calls.filter(([c]) => c === "retarget_mcp_draft").map(([, a]) => a);

  const UNI = profile();
  const DARK = profile({ id: "p-dark", name: "dark" });
  const LAB = profile({ id: "p-lab", name: "lab", run_target: { is_run_target: false, reason: "the profile has no core mask" } });

  // CONTROL (ctl:ui_cta_shown): never draw the select -> red.
  it("offers the action on a uni-targeted draft whose profile is not a run target (the live-check case)", async () => {
    profiles = [LAB, DARK];
    rows = [claude({ id: "u1", title: "lab draft", mcp_target: "p-lab" })];
    mount();
    await waitFor(() => expect(screen.getByText("lab draft")).toBeTruthy());
    expect(selectOf("lab draft"), "[ctl:ui_cta_shown]").not.toBeNull();
    // The disabled Run stays beside it, and "Change target…" is the select's resting text.
    expect((runButton("lab draft") as HTMLButtonElement).disabled).toBe(true);
    expect(choices("lab draft")).toEqual(["Change target…", "Local", "dark"]);
    expect(selectOf("lab draft")!.value).toBe("");
  });

  it("offers the action on a deleted-profile draft, beside the note", async () => {
    profiles = [DARK];
    rows = [claude({ id: "g1", title: "gone draft", mcp_target: "p-gone" })];
    mount();
    await waitFor(() => expect(screen.getByText("gone draft")).toBeTruthy());
    expect(rowOf("gone draft").querySelector("[data-testid='draft-run-note']")).not.toBeNull();
    expect(choices("gone draft")).toEqual(["Change target…", "Local", "dark"]);
  });

  // CONTROL (ctl:ui_cta_bypass): list `runTargetOptions` unfiltered instead of `retargetOptions` -> the
  // user, legacy, submitting and auto-retry rows get the select -> red.
  it("draws no action on a user draft, a legacy draft, a draft Claude is submitting, or an automatic retry", async () => {
    profiles = [UNI, DARK];
    rows = [
      job({ id: "d1", title: "user draft", mcp_target: null }),
      claude({ id: "o1", title: "legacy draft", mcp_target: null }),
      claude({ id: "s1", title: "submitting draft", grant_id: "g1", mcp_state: "submitting", mcp_target: "p-uni" }),
      claude({ id: "r1", title: "retry draft", mcp_target: "p-uni", auto_retry: true }),
      claude({ id: "c1", title: "control draft", mcp_target: "p-uni" }),
    ];
    mount();
    await waitFor(() => expect(screen.getByText("control draft")).toBeTruthy());
    expect(selectOf("control draft"), "the one retargetable draft has it").not.toBeNull();
    for (const title of ["user draft", "legacy draft", "submitting draft", "retry draft"]) {
      expect(selectOf(title), `[ctl:ui_cta_bypass] ${title}`).toBeNull();
    }
  });

  // CONTROL (ctl:ui_cta_unread): pass `profiles ?? []` to the helper -> Local is offered blind -> red.
  it("draws no action while the profiles are not read", async () => {
    profiles = null;
    rows = [claude({ id: "u1", title: "uni draft", mcp_target: "p-uni" }), claude({ id: "l1", title: "local draft", mcp_target: "local" })];
    mount();
    await waitFor(() => expect(screen.getByText("uni draft")).toBeTruthy());
    expect(selectOf("uni draft"), "[ctl:ui_cta_unread]").toBeNull();
    expect(selectOf("local draft"), "[ctl:ui_cta_unread]").toBeNull();
  });

  it("draws no action on a non-draft Claude row", async () => {
    profiles = [UNI, DARK];
    rows = [claude({ id: "q1", title: "queued claude", status: "queued", mcp_target: "p-uni" })];
    mount();
    await waitFor(() => expect(screen.getByText("queued claude")).toBeTruthy());
    expect(selectOf("queued claude")).toBeNull();
  });

  // CONTROL (ctl:ui_cta_stored): drop the "minus the stored target" filter -> the stored one is listed -> red.
  // CONTROL (ctl:ui_cta_disabled): drop the `enabled` filter -> the profile that is not a run target is listed -> red.
  it("never lists the stored target or a profile that is not a run target", async () => {
    profiles = [UNI, DARK, LAB];
    rows = [
      claude({ id: "u1", title: "uni draft", mcp_target: "p-uni" }),
      claude({ id: "l1", title: "local draft", mcp_target: "local" }),
    ];
    mount();
    await waitFor(() => expect(screen.getByText("uni draft")).toBeTruthy());
    expect(choices("uni draft"), "[ctl:ui_cta_stored][ctl:ui_cta_disabled]").toEqual(["Change target…", "Local", "dark"]);
    expect(choices("local draft"), "[ctl:ui_cta_stored][ctl:ui_cta_disabled]").toEqual(["Change target…", "uni", "dark"]);
  });

  // CONTROL (ctl:ui_cta_local_null): send `target ?? "local"` -> Rust would look for a profile named "local" -> red.
  it("sends null for Local (never the text 'local') and the profile's id for a profile", async () => {
    profiles = [UNI, DARK];
    rows = [claude({ id: "u1", title: "uni draft", mcp_target: "p-uni" }), claude({ id: "l1", title: "local draft", mcp_target: "local" })];
    onRetarget(async () => null);
    mount();
    await waitFor(() => expect(screen.getByText("uni draft")).toBeTruthy());

    pick("uni draft", "Local");
    await waitFor(() => expect(retargetCalls()).toHaveLength(1));
    expect(retargetCalls()[0], "[ctl:ui_cta_local_null]").toEqual({ id: "u1", target: null });

    pick("local draft", "dark");
    await waitFor(() => expect(retargetCalls()).toHaveLength(2));
    expect(retargetCalls()[1]).toEqual({ id: "l1", target: "p-dark" });
  });

  // CONTROL (ctl:ui_cta_reload): skip the reload after success -> the row keeps the old Run -> red.
  it("shows the new Run slot after a retarget, from the reloaded job", async () => {
    profiles = [UNI, DARK];
    rows = [claude({ id: "u1", title: "uni draft", mcp_target: "p-uni" })];
    // What Rust does: it rewrites the stored target, and the list is read again.
    onRetarget(async (args) => {
      rows = [claude({ id: String(args.id), title: "uni draft", mcp_target: args.target === null ? "local" : String(args.target) })];
      return null;
    });
    mount();
    await waitFor(() => expect(runButton("uni draft")?.textContent).toBe("Run on uni"));

    pick("uni draft", "Local");
    await waitFor(() => expect(runButton("uni draft")?.textContent, "[ctl:ui_cta_reload]").toBe("Run locally"));
    // The old target is now on offer, the new one is not.
    expect(choices("uni draft")).toEqual(["Change target…", "uni", "dark"]);

    pick("uni draft", "dark");
    await waitFor(() => expect(runButton("uni draft")?.textContent, "[ctl:ui_cta_reload]").toBe("Run on dark"));
    // The retarget never ran anything: Run is a separate click.
    expect(onOpenDetail).not.toHaveBeenCalled();
  });

  // CONTROL (ctl:ui_cta_refusal): swallow the error (no `setError`) -> the text is not shown -> red.
  it("shows the command's refusal text", async () => {
    profiles = [UNI, DARK];
    rows = [claude({ id: "u1", title: "uni draft", mcp_target: "p-uni" })];
    onRetarget(async () => {
      throw new Error("conflict: the draft changed while it was being retargeted; try again");
    });
    mount();
    await waitFor(() => expect(screen.getByText("uni draft")).toBeTruthy());
    pick("uni draft", "Local");
    await waitFor(() => expect(document.querySelector(".banner.err")?.textContent, "[ctl:ui_cta_refusal]").toContain("the draft changed while it was being retargeted; try again"));
    // Nothing moved: the row still runs on uni, and the select is usable again.
    expect(runButton("uni draft")!.textContent).toBe("Run on uni");
    expect(selectOf("uni draft")!.disabled).toBe(false);
  });

  // CONTROL (ctl:ui_cta_busy): drop the in-flight guard -> a second pick before the answer is sent too -> red.
  it("sends one retarget while one is in flight", async () => {
    profiles = [UNI, DARK];
    rows = [claude({ id: "u1", title: "uni draft", mcp_target: "p-uni" })];
    let release: () => void = () => {};
    onRetarget(
      () =>
        new Promise<null>((resolve) => {
          release = () => resolve(null);
        }),
    );
    mount();
    await waitFor(() => expect(screen.getByText("uni draft")).toBeTruthy());
    pick("uni draft", "Local");
    await waitFor(() => expect(selectOf("uni draft")!.disabled).toBe(true));
    pick("uni draft", "dark");
    expect(retargetCalls(), "[ctl:ui_cta_busy]").toHaveLength(1);
    release();
    await waitFor(() => expect(selectOf("uni draft")!.disabled).toBe(false));
  });

  // CONTROL (ctl:ui_cta_busy_all): `busy={retargetingId === job.id}` (per row) -> the other row's select stays
  // enabled and a pick on it is silently dropped -> red.
  it("disables every row's select while one retarget is in flight", async () => {
    profiles = [UNI, DARK];
    rows = [claude({ id: "u1", title: "first draft", mcp_target: "p-uni" }), claude({ id: "u2", title: "second draft", mcp_target: "p-uni" })];
    let release: () => void = () => {};
    onRetarget(
      () =>
        new Promise<null>((resolve) => {
          release = () => resolve(null);
        }),
    );
    mount();
    await waitFor(() => expect(screen.getByText("second draft")).toBeTruthy());
    expect(selectOf("second draft")!.disabled).toBe(false);
    pick("first draft", "Local");
    await waitFor(() => expect(selectOf("first draft")!.disabled).toBe(true));
    expect(selectOf("second draft")!.disabled, "[ctl:ui_cta_busy_all]").toBe(true);
    release();
    await waitFor(() => expect(selectOf("second draft")!.disabled).toBe(false));
    expect(selectOf("first draft")!.disabled).toBe(false);
  });

  it("does not open the row when the select is clicked", async () => {
    profiles = [UNI, DARK];
    rows = [claude({ id: "u1", title: "uni draft", mcp_target: "p-uni" })];
    mount();
    await waitFor(() => expect(screen.getByText("uni draft")).toBeTruthy());
    fireEvent.click(selectOf("uni draft")!);
    expect(onOpenDetail).not.toHaveBeenCalled();
  });
});
