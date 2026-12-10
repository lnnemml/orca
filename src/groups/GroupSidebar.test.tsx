// @vitest-environment jsdom
/**
 * The sidebar's name filter and "Collapse all" (W1-U, C1). The load-bearing behaviour: the filter
 * shows matches + ancestors (opened), and clearing it brings back the user's OWN collapse state —
 * the filter never writes it. Render correctness is Anton's live gate.
 */
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import { confirm } from "@tauri-apps/plugin-dialog";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ confirm: vi.fn(async () => true), message: async () => {}, open: async () => null }));
vi.mock("../export/save", () => ({ exportGroup: vi.fn() }));

import type { Group, GroupDirectCounts } from "../types";
import { GroupPicker } from "./GroupPicker";
import { GroupSidebar } from "./GroupSidebar";
import type { GroupSelection } from "./tree";

function g(id: string, name: string, parent_id: string | null): Group {
  return { id, name, parent_id, created_at: "2026-01-01" };
}

// 04 Stage ▸ 02 Step ▸ 00 DMF ▸ {a, b};  05 Stage ▸ 01 Other
const groups = [
  g("s4", "04 Stage", null),
  g("s4k", "02 Step", "s4"),
  g("s4kd", "00 DMF", "s4k"),
  g("s4kda", "alpha", "s4kd"),
  g("s4kdb", "beta", "s4kd"),
  g("s5", "05 Stage", null),
  g("s5k", "01 Other", "s5"),
];

function mount() {
  return render(
    <GroupSidebar
      groups={groups}
      selection={{ kind: "all" }}
      onSelect={() => {}}
      onChanged={() => {}}
      onError={() => {}}
      projectRootId={null}
      onSwitchProject={() => {}}
    />,
  );
}

const has = (name: string) => screen.queryByRole("button", { name }) !== null;
const filterBox = () => screen.getByLabelText("Filter groups") as HTMLInputElement;
const twisty = (groupName: string) =>
  screen.getByRole("button", { name: groupName }).parentElement!.querySelector(".group-twisty") as HTMLElement;

afterEach(cleanup);

describe("GroupSidebar — name filter", () => {
  it("shows a match with all its ancestors, opened, and hides the rest", () => {
    mount();
    fireEvent.change(filterBox(), { target: { value: "alpha" } });
    // alpha's chain is rendered and open although every node started expanded or not
    expect(has("04 Stage")).toBe(true);
    expect(has("02 Step")).toBe(true);
    expect(has("00 DMF")).toBe(true);
    expect(has("alpha")).toBe(true);
    expect(has("beta")).toBe(false);
    expect(has("05 Stage")).toBe(false);
    expect(has("01 Other")).toBe(false);
  });

  it("is case-insensitive", () => {
    mount();
    fireEvent.change(filterBox(), { target: { value: "ALPHA" } });
    expect(has("alpha")).toBe(true);
  });

  it("says so when nothing matches", () => {
    mount();
    fireEvent.change(filterBox(), { target: { value: "zzz" } });
    expect(screen.getByText("No groups match")).toBeTruthy();
    expect(has("04 Stage")).toBe(false);
  });

  it("forces ancestors open for a match even if the user had collapsed them", () => {
    mount();
    fireEvent.click(screen.getByRole("button", { name: "Collapse all" }));
    expect(has("02 Step")).toBe(false);
    fireEvent.change(filterBox(), { target: { value: "alpha" } });
    expect(has("alpha")).toBe(true);
  });

  it("clearing the filter restores the user's own collapse state (the filter never writes it)", () => {
    mount();
    // The user collapses "04 Stage" by hand.
    fireEvent.click(twisty("04 Stage"));
    expect(has("02 Step")).toBe(false);
    expect(has("05 Stage")).toBe(true);
    // A filter opens the chain to alpha …
    fireEvent.change(filterBox(), { target: { value: "alpha" } });
    expect(has("alpha")).toBe(true);
    // … and clearing it brings back exactly the user's state: 04 collapsed, 05 expanded.
    fireEvent.change(filterBox(), { target: { value: "" } });
    expect(has("04 Stage")).toBe(true);
    expect(has("02 Step")).toBe(false);
    expect(has("05 Stage")).toBe(true);
    expect(has("01 Other")).toBe(true);
  });

  it("a twisty click while filtering does not change the collapse state either", () => {
    mount();
    fireEvent.change(filterBox(), { target: { value: "alpha" } });
    fireEvent.click(twisty("04 Stage"));
    fireEvent.change(filterBox(), { target: { value: "" } });
    expect(has("02 Step")).toBe(true); // still expanded as the user left it
  });

  it("the clear button and Escape empty the box", () => {
    mount();
    fireEvent.change(filterBox(), { target: { value: "alpha" } });
    fireEvent.click(screen.getByTitle("Clear the filter"));
    expect(filterBox().value).toBe("");
    fireEvent.change(filterBox(), { target: { value: "alpha" } });
    fireEvent.keyDown(filterBox(), { key: "Escape" });
    expect(filterBox().value).toBe("");
  });
});

describe("GroupSidebar — Collapse all", () => {
  it("collapses every group that has children, leaving the top level visible", () => {
    mount();
    expect(has("alpha")).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "Collapse all" }));
    expect(has("04 Stage")).toBe(true);
    expect(has("05 Stage")).toBe(true);
    expect(has("02 Step")).toBe(false);
    expect(has("01 Other")).toBe(false);
  });

  it("is disabled while a filter is active (it would change a state the filter hides)", () => {
    mount();
    fireEvent.change(filterBox(), { target: { value: "alpha" } });
    expect((screen.getByRole("button", { name: "Collapse all" }) as HTMLButtonElement).disabled).toBe(true);
  });
});

describe("GroupSidebar — Move to (the destination picker, ADR-030 §2)", () => {
  const openMove = (groupName: string) =>
    fireEvent.click(
      screen.getByRole("button", { name: groupName }).parentElement!.querySelector('[title="Move to…"]')!,
    );
  // The picker's options (the switcher's <option>s are options too since U2).
  const optionTexts = () => within(screen.getByRole("listbox")).getAllByRole("option").map((o) => o.textContent ?? "");

  it("opens on the group's current location, never offers the group or its descendants, and names the root (new project)", () => {
    mount();
    openMove("02 Step");
    expect(screen.getByRole("button", { name: "Move “02 Step” to" }).textContent).toBe("04 Stage");
    const texts = optionTexts();
    expect(texts[0]).toBe("(new project)");
    expect(texts.some((t) => t.includes("02 Step"))).toBe(false);
    expect(texts.some((t) => t.includes("00 DMF"))).toBe(false);
    expect(texts.some((t) => t.includes("05 Stage › 01 Other"))).toBe(true);
    // A parent is a normal target for a group: no sub-group warning.
    expect(screen.queryByRole("note")).toBeNull();
  });

  it("(new project) moves the group to the root (move_group with a null parent)", async () => {
    vi.mocked(invoke).mockResolvedValue(null);
    mount();
    openMove("02 Step");
    await act(async () => {
      fireEvent.click(screen.getByRole("option", { name: "(new project)" }));
    });
    expect(vi.mocked(invoke)).toHaveBeenCalledWith("move_group", { id: "s4k", newParentId: null });
  });
});

describe("GroupSidebar — Move to lists in tree order (U2 follow-up)", () => {
  // Anton's live case: a root `Sultones` with ONE child `Етап 1` holding many leaves; the group being
  // moved is the other root `Етап 2` (with a child of its own, which is excluded as a descendant).
  const leaves = Array.from({ length: 6 }, (_, i) => g(`l${i}`, `b SP ${i}`, "e1"));
  const fixture: Group[] = [
    g("sul", "Sultones", null),
    g("e1", "Етап 1", "sul"),
    ...leaves,
    g("e2", "Етап 2", null),
    g("e2a", "inner", "e2"),
    g("zeta", "Zeta", null),
    g("zl", "z leaf", "zeta"),
  ];
  const optionTexts = () => within(screen.getByRole("listbox")).getAllByRole("option").map((o) => o.textContent ?? "");
  // A row's text is the path followed by the "N sub-group(s)" meta, so match on the path prefix.
  const isSultonesRow = (t: string) => t.startsWith("Sultones") && !t.includes("›");

  function mountMove() {
    render(
      <GroupSidebar
        groups={fixture}
        selection={{ kind: "all" }}
        onSelect={() => {}}
        onChanged={() => {}}
        onError={() => {}}
        projectRootId={null}
        onSwitchProject={() => {}}
      />,
    );
    fireEvent.click(
      screen.getByRole("button", { name: "Етап 2" }).parentElement!.querySelector('[title="Move to…"]')!,
    );
  }

  it("the empty-query list shows `Sultones` before its leaves", () => {
    mountMove();
    const texts = optionTexts();
    expect(texts[0]).toBe("(new project)");
    expect(isSultonesRow(texts[1])).toBe(true); // right after the root option, before every leaf
    expect(texts[2].startsWith("Sultones › Етап 1")).toBe(true);
    expect(texts[3].startsWith("Sultones › Етап 1 › b SP 0")).toBe(true);
    // The moved group and its descendants stay excluded.
    expect(texts.some((t) => t.includes("Етап 2") || t.includes("inner"))).toBe(false);
  });

  it("the query `sult` puts `Sultones` first, ahead of its descendants", () => {
    mountMove();
    fireEvent.change(screen.getByRole("combobox", { name: "Search groups by path" }), { target: { value: "sult" } });
    const texts = optionTexts();
    expect(isSultonesRow(texts[0])).toBe(true);
    expect(texts.slice(0, 3).every((t) => t.startsWith("Sultones"))).toBe(true);
  });

  it("a job-filing picker over the same groups still lists the leaves first", () => {
    render(<GroupPicker groups={fixture} value={null} onChange={() => {}} aria-label="Group" autoOpen />);
    const texts = optionTexts();
    const sultonesAt = texts.findIndex(isSultonesRow);
    expect(sultonesAt).toBeGreaterThan(texts.findIndex((t) => t.startsWith("Sultones › Етап 1 › b SP 5")));
    // The first group rows are childless leaves.
    expect(texts[1]).not.toMatch(/sub-group/);
  });
});

// ── Projects (ADR-030 §1 + "Clarifications at U2") ─────────────────────────────────────────────

function mountP(
  opts: {
    projectRootId?: string | null;
    selection?: GroupSelection;
    notice?: string | null;
    counts?: GroupDirectCounts[] | null;
    items?: "jobs" | "molecules";
  } = {},
) {
  const log: string[] = [];
  const onSwitchProject = vi.fn((id: string | null) => void log.push(`switch:${id}`));
  const onSelect = vi.fn((sel: GroupSelection) => void log.push(`select:${sel.kind}`));
  const onChanged = vi.fn(async () => void log.push("changed"));
  const onDismissProjectNotice = vi.fn();
  render(
    <GroupSidebar
      groups={groups}
      selection={opts.selection ?? { kind: "all" }}
      onSelect={onSelect}
      onChanged={onChanged}
      onError={() => {}}
      projectRootId={opts.projectRootId ?? null}
      onSwitchProject={onSwitchProject}
      projectNotice={opts.notice ?? null}
      onDismissProjectNotice={onDismissProjectNotice}
      directCounts={opts.counts}
      items={opts.items}
    />,
  );
  return { log, onSwitchProject, onSelect, onChanged, onDismissProjectNotice };
}

const switcher = () => screen.getByRole("combobox", { name: "Project" }) as HTMLSelectElement;
const rowOf = (name: string) => screen.getByRole("button", { name }).parentElement!;

describe("GroupSidebar — the project switcher", () => {
  it("offers All projects first, then every root (compareGroups order); All projects is the null state", () => {
    mountP();
    expect([...switcher().options].map((o) => [o.value, o.textContent])).toEqual([
      ["", "All projects"],
      ["s4", "04 Stage"],
      ["s5", "05 Stage"],
    ]);
    expect(switcher().value).toBe("");
  });

  it("shows the active project and switches through the host (null for All projects)", () => {
    const { onSwitchProject } = mountP({ projectRootId: "s4", selection: { kind: "group", id: "s4" } });
    expect(switcher().value).toBe("s4");
    fireEvent.change(switcher(), { target: { value: "s5" } });
    expect(onSwitchProject).toHaveBeenLastCalledWith("s5");
    fireEvent.change(switcher(), { target: { value: "" } });
    expect(onSwitchProject).toHaveBeenLastCalledWith(null);
  });

  it("＋ New project creates a root, reloads, THEN makes it active", async () => {
    vi.mocked(invoke).mockReset();
    vi.mocked(invoke).mockResolvedValue(g("new", "ISRIB", null));
    const { log, onSwitchProject } = mountP();
    fireEvent.click(screen.getByRole("button", { name: "＋ New project" }));
    fireEvent.change(screen.getByLabelText("New project name"), { target: { value: " ISRIB " } });
    await act(async () => {
      fireEvent.keyDown(screen.getByLabelText("New project name"), { key: "Enter" });
    });
    expect(vi.mocked(invoke)).toHaveBeenCalledWith("create_group", { name: "ISRIB", parentId: null });
    expect(onSwitchProject).toHaveBeenCalledWith("new");
    expect(log).toEqual(["changed", "switch:new"]);
  });

  it("a blur while the create is in flight does not create a second project", async () => {
    vi.mocked(invoke).mockReset();
    let answer!: (g: Group) => void;
    vi.mocked(invoke).mockReturnValueOnce(new Promise<Group>((res) => (answer = res)));
    mountP();
    fireEvent.click(screen.getByRole("button", { name: "＋ New project" }));
    const name = screen.getByLabelText("New project name");
    fireEvent.change(name, { target: { value: "ISRIB" } });
    fireEvent.keyDown(name, { key: "Enter" });
    fireEvent.blur(name); // the click elsewhere that follows Enter
    await act(async () => answer(g("new", "ISRIB", null)));
    expect(vi.mocked(invoke).mock.calls.filter(([c]) => c === "create_group")).toHaveLength(1);
  });
});

describe("GroupSidebar — the scoped tree and the fixed entries", () => {
  it("a project active: the root is the single top node, other projects are absent, no 'All jobs'", () => {
    mountP({ projectRootId: "s4", selection: { kind: "group", id: "s4" } });
    expect(has("04 Stage")).toBe(true);
    expect(has("alpha")).toBe(true);
    expect(has("05 Stage")).toBe(false);
    expect(has("01 Other")).toBe(false);
    expect(has("All jobs")).toBe(false);
    expect(has("No project")).toBe(true);
    const top = screen.getByRole("button", { name: "04 Stage" }).closest(".group-tree")!;
    expect(top.children).toHaveLength(1); // one top node
  });

  it("clicking the root selects it (the project's deep filter)", () => {
    const { onSelect } = mountP({ projectRootId: "s4", selection: { kind: "ungrouped" } });
    fireEvent.click(screen.getByRole("button", { name: "04 Stage" }));
    expect(onSelect).toHaveBeenLastCalledWith({ kind: "group", id: "s4" });
  });

  it("all projects: today's tree with 'All jobs' and 'No project'", () => {
    const { onSelect } = mountP();
    expect(has("04 Stage")).toBe(true);
    expect(has("05 Stage")).toBe(true);
    expect(has("All jobs")).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "No project" }));
    expect(onSelect).toHaveBeenLastCalledWith({ kind: "ungrouped" });
    expect(has("Ungrouped")).toBe(false);
  });

  it("the filter and Collapse all work on the project's tree only", () => {
    mountP({ projectRootId: "s4", selection: { kind: "group", id: "s4" } });
    fireEvent.change(filterBox(), { target: { value: "other" } });
    expect(screen.getByText("No groups match")).toBeTruthy();
    fireEvent.change(filterBox(), { target: { value: "" } });
    fireEvent.click(screen.getByRole("button", { name: "Collapse all" }));
    expect(has("04 Stage")).toBe(true);
    expect(has("02 Step")).toBe(false);
  });
});

describe("GroupSidebar — ＋ New group (newGroupParent)", () => {
  const newGroupButton = () => screen.queryByRole("button", { name: /^＋ New group/ });

  it("a project, nothing selected inside it → under the root, labelled with it", async () => {
    vi.mocked(invoke).mockReset();
    vi.mocked(invoke).mockResolvedValue(g("x", "x", "s4"));
    mountP({ projectRootId: "s4", selection: { kind: "ungrouped" } });
    expect(newGroupButton()?.textContent).toBe("＋ New group in «04 Stage»");
    fireEvent.click(newGroupButton()!);
    fireEvent.change(screen.getByLabelText("New group name"), { target: { value: "c" } });
    await act(async () => {
      fireEvent.keyDown(screen.getByLabelText("New group name"), { key: "Enter" });
    });
    expect(vi.mocked(invoke)).toHaveBeenCalledWith("create_group", { name: "c", parentId: "s4" });
  });

  it("a selected group is the parent", () => {
    mountP({ projectRootId: "s4", selection: { kind: "group", id: "s4k" } });
    expect(newGroupButton()?.textContent).toBe("＋ New group in «02 Step»");
    cleanup();
    mountP({ selection: { kind: "group", id: "s5" } });
    expect(newGroupButton()?.textContent).toBe("＋ New group in «05 Stage»");
  });

  it("all projects and no group selected → hidden (a new root is '＋ New project')", () => {
    mountP({ selection: { kind: "all" } });
    expect(newGroupButton()).toBeNull();
    cleanup();
    mountP({ selection: { kind: "ungrouped" } });
    expect(newGroupButton()).toBeNull();
  });
});

describe("GroupSidebar — deleting a project", () => {
  const deleteBtn = (name: string) => rowOf(name).querySelector<HTMLElement>('[title="Delete project"], [title="Delete group"]')!;

  it("the confirmation names the project, its child groups and the direct jobs and molecules", async () => {
    vi.mocked(confirm).mockClear();
    vi.mocked(invoke).mockReset();
    vi.mocked(invoke).mockResolvedValue(null);
    mountP({
      counts: [
        { group_id: "s4", jobs: 2, molecules: 3 },
        { group_id: "s4k", jobs: 7, molecules: 0 },
      ],
    });
    expect(deleteBtn("04 Stage").getAttribute("title")).toBe("Delete project");
    await act(async () => {
      fireEvent.click(deleteBtn("04 Stage"));
    });
    expect(vi.mocked(confirm)).toHaveBeenCalledWith(
      'Delete the project "04 Stage"? Its 1 child group becomes a project: “02 Step”. ' +
        'The 2 jobs and 3 molecules filed directly in it go to "No project". Nothing is deleted.',
      { title: "Delete project", kind: "warning" },
    );
  });

  it("a failed counts read (null) says 'any' for both kinds — never an invented 0", async () => {
    vi.mocked(confirm).mockClear();
    vi.mocked(invoke).mockReset();
    vi.mocked(invoke).mockResolvedValue(null);
    mountP({ counts: null });
    await act(async () => {
      fireEvent.click(deleteBtn("04 Stage"));
    });
    expect(vi.mocked(confirm)).toHaveBeenCalledWith(
      'Delete the project "04 Stage"? Its 1 child group becomes a project: “02 Step”. ' +
        'Any jobs and molecules filed directly in it go to "No project". Nothing is deleted.',
      { title: "Delete project", kind: "warning" },
    );
  });

  it("a non-root: sub-groups, jobs and molecules move up", async () => {
    vi.mocked(confirm).mockClear();
    mountP();
    await act(async () => {
      fireEvent.click(deleteBtn("02 Step"));
    });
    expect(vi.mocked(confirm)).toHaveBeenCalledWith(
      'Delete "02 Step"? Its sub-groups, jobs and molecules move up to the parent — nothing is deleted.',
      { title: "Delete group", kind: "warning" },
    );
  });

  it("deleting the ACTIVE project switches to all projects before the reload (no notice path)", async () => {
    vi.mocked(invoke).mockReset();
    vi.mocked(invoke).mockResolvedValue(null);
    const { log } = mountP({ projectRootId: "s4", selection: { kind: "group", id: "s4k" } });
    await act(async () => {
      fireEvent.click(deleteBtn("04 Stage"));
    });
    expect(vi.mocked(invoke)).toHaveBeenCalledWith("delete_group", { id: "s4" });
    expect(log).toEqual(["switch:null", "changed"]);
  });

  it("a declined confirmation deletes nothing and keeps the project", async () => {
    vi.mocked(invoke).mockReset();
    vi.mocked(confirm).mockResolvedValueOnce(false);
    const { log } = mountP({ projectRootId: "s4", selection: { kind: "group", id: "s4" } });
    await act(async () => {
      fireEvent.click(deleteBtn("04 Stage"));
    });
    expect(vi.mocked(invoke)).not.toHaveBeenCalledWith("delete_group", expect.anything());
    expect(log).toEqual([]);
  });
});

describe("GroupSidebar — the stale-project notice", () => {
  it("renders under the switcher and dismisses", () => {
    const { onDismissProjectNotice } = mountP({ notice: "The active project no longer exists — showing all projects." });
    expect(screen.getByRole("status").textContent).toContain("The active project no longer exists");
    fireEvent.click(screen.getByTitle("Dismiss"));
    expect(onDismissProjectNotice).toHaveBeenCalledTimes(1);
  });

  it("is absent without a notice", () => {
    mountP();
    expect(screen.queryByRole("status")).toBeNull();
  });
});

describe("GroupSidebar — on the Molecules screen (items=\"molecules\", ADR-030 Clarifications at U3)", () => {
  it("names its fixed entries for molecules: All molecules (all projects) and No project", () => {
    mountP({ items: "molecules" });
    expect(screen.getByRole("button", { name: "All molecules" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "All jobs" })).toBeNull();
    expect(screen.getByRole("button", { name: "No project" }).getAttribute("title")).toMatch(/^Molecules filed in no group/);
  });

  it("with a project: no All molecules, the project's subtree only", () => {
    mountP({ items: "molecules", projectRootId: "s4", selection: { kind: "group", id: "s4" } });
    expect(screen.queryByRole("button", { name: "All molecules" })).toBeNull();
    expect(screen.getByRole("button", { name: "No project" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "05 Stage" })).toBeNull();
    expect(screen.getByRole("button", { name: "04 Stage" })).toBeTruthy();
  });

  it("offers no export action; every other group action stays", () => {
    mountP({ items: "molecules" });
    const row = rowOf("04 Stage");
    expect(row.querySelector('[title="Export…"]')).toBeNull();
    for (const t of ["New subgroup", "Rename", "Move to…", "Delete project"]) {
      expect(row.querySelector(`[title="${t}"]`)).not.toBeNull();
    }
  });

  it("the Jobs default keeps the export action", () => {
    mountP();
    expect(rowOf("04 Stage").querySelector('[title="Export…"]')).not.toBeNull();
  });
});
