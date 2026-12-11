// @vitest-environment jsdom
/**
 * The Molecules screen in the group tree (ADR-030 §5, "Clarifications at U3"; unit U3 Part B): the
 * same `GroupSidebar` (All molecules / No project, the project's subtree, no export), the table
 * scoped by the verified project, checkboxes + "Move selected…" and a per-row "Move…" through
 * `move_molecules`, the Add Molecule / import destination (§2's default until touched), the delete
 * confirmation's counts from `group_direct_counts`, no last-used write on any molecule path, and the
 * group-list token taken BEFORE `list_groups`. Render correctness is Anton's live gate.
 */
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";

import type { Group, GroupDirectCounts, Molecule } from "../types";

const invokeMock = vi.fn<(cmd: string, args?: Record<string, unknown>) => Promise<unknown>>();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (cmd: string, args?: Record<string, unknown>) => invokeMock(cmd, args) }));
/** The handlers the screen registered, by event name (to fire `groups:changed`). */
const listeners: Record<string, ((e: unknown) => void) | undefined> = {};
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (event: string, handler: (e: unknown) => void) => {
    listeners[event] = handler;
    return () => {
      listeners[event] = undefined;
    };
  },
}));
const confirmMock = vi.fn(async (_text: string, _opts?: unknown) => true);
vi.mock("@tauri-apps/plugin-dialog", () => ({
  confirm: (text: string, opts?: unknown) => confirmMock(text, opts),
  message: async () => {},
  open: async () => null,
}));
vi.mock("../viewer/MoleculeViewer", () => ({ MoleculeViewer: () => null }));
const postSidecarMock = vi.fn();
vi.mock("../sidecar-client", () => ({ postSidecar: (...a: unknown[]) => postSidecarMock(...a) }));

import { MoleculesScreen } from "./MoleculesScreen";
import type { GroupSelection } from "../groups/tree";
import { resetActiveProjectForTests, useActiveProject } from "../groups/active-project";

const g = (id: string, name: string, parent_id: string | null): Group => ({ id, name, parent_id, created_at: "" });
const A = g("A", "Alpha", null);
const A1 = g("A1", "Step 1", "A");
const B = g("B", "Beta", null);
const B1 = g("B1", "Step 1", "B");

const mol = (id: string, name: string, group_id: string | null): Molecule => ({
  id,
  name,
  formula: "H2O",
  xyz: "3\nw\nO 0 0 0\nH 0.96 0 0\nH -0.24 0.93 0\n",
  charge: 0,
  multiplicity: 1,
  tags: "",
  created_at: "2026-12-10 10:00:00",
  is_reagent: false,
  group_id,
});

let groups: Group[];
let molecules: Molecule[];
let counts: GroupDirectCounts[] | "fail";
let settings: Record<string, string>;
let failMove: boolean;
/** When set, the NEXT `list_groups` answers with this promise (the test resolves it). */
let holdGroups: Promise<Group[]> | null;
/** While set, `list_groups` fails (the database is locked). */
let failGroups: boolean;
let calls: { cmd: string; args?: Record<string, unknown> }[];
let selections: GroupSelection[];

beforeEach(() => {
  resetActiveProjectForTests();
  groups = [A, A1, B, B1];
  molecules = [mol("ma", "mol in A", "A"), mol("ma1", "mol in A1", "A1"), mol("mb1", "mol in B1", "B1"), mol("mn", "mol nowhere", null)];
  counts = [
    { group_id: "A", jobs: 4, molecules: 1 },
    { group_id: "A1", jobs: 0, molecules: 1 },
    { group_id: "B", jobs: 0, molecules: 0 },
    { group_id: "B1", jobs: 2, molecules: 1 },
  ];
  settings = {};
  failMove = false;
  holdGroups = null;
  failGroups = false;
  calls = [];
  selections = [];
  confirmMock.mockClear();
  postSidecarMock.mockReset();
  for (const k of Object.keys(listeners)) listeners[k] = undefined;
  invokeMock.mockReset();
  invokeMock.mockImplementation(async (cmd, args) => {
    calls.push({ cmd, args });
    switch (cmd) {
      case "list_molecules":
        return molecules;
      case "list_groups": {
        if (failGroups) throw new Error("database is locked");
        const held = holdGroups;
        holdGroups = null;
        return held ?? groups;
      }
      case "group_direct_counts":
        if (counts === "fail") throw new Error("db locked");
        return counts;
      case "get_settings":
        return settings;
      case "create_group": {
        const created = g("new", String(args?.name), (args?.parentId as string | null) ?? null);
        groups = [...groups, created];
        return created;
      }
      case "move_molecules":
        if (failMove) throw new Error("molecule vanished");
        molecules = molecules.map((m) =>
          (args?.ids as string[]).includes(m.id) ? { ...m, group_id: (args?.groupId as string | null) ?? null } : m,
        );
        return null;
      case "create_molecule":
        return mol("created", String(args?.name), (args?.groupId as string | null) ?? null);
      default:
        return null;
    }
  });
});
afterEach(cleanup);

/** App's role: hold the Molecules selection and record every change. */
function Host({ initial = { kind: "all" } as GroupSelection }) {
  const [sel, setSel] = useState<GroupSelection>(initial);
  return (
    <MoleculesScreen
      onUseMolecule={() => {}}
      selection={sel}
      onSelectionChange={(s) => {
        selections.push(s);
        setSel(s);
      }}
    />
  );
}

const names = () => [...document.querySelectorAll(".jobs-table tbody tr")].map((r) => r.children[1]?.textContent ?? "");
const has = (n: string) => names().includes(n);
const switcher = () => screen.getByRole("combobox", { name: "Project" }) as HTMLSelectElement;
const rowBox = (name: string) => screen.getByRole("checkbox", { name: `Select “${name}”` }) as HTMLInputElement;
/** The open destination picker's rows (its own listbox — the switcher's `<option>`s are options too). */
const pickerRow = (startsWith: string) =>
  within(screen.getByRole("listbox"))
    .getAllByRole("option")
    .find((o) => o.textContent?.startsWith(startsWith));
const recentWrites = () => calls.filter((c) => c.cmd === "set_setting" && c.args?.key === "recent_group_destinations");

/** The sidebar parent of the group named `name` (each node's children render inside its wrapper);
 *  `null` for a root. */
function sidebarParentOf(name: string): string | null {
  const button = [...document.querySelectorAll(".group-sidebar .group-name")].find((b) => b.textContent === name);
  if (!button) throw new Error(`no sidebar row for ${name}`);
  const parentWrapper = button.closest(".group-row")?.parentElement?.parentElement;
  const parentRow = parentWrapper?.firstElementChild;
  if (!parentRow?.classList.contains("group-row")) return null;
  return parentRow.querySelector(".group-name")?.textContent ?? null;
}

async function mountWithStored(stored: string, initial?: GroupSelection) {
  useActiveProject.setState({ stored, active: stored === "" ? { status: "all" } : { status: "unverified", storedId: stored } });
  render(<Host initial={initial} />);
  await waitFor(() => expect(screen.queryByText("Loading…")).toBeNull());
  await waitFor(() => expect(names().length).toBeGreaterThan(0));
}

describe("Molecules — the sidebar (the same GroupSidebar, items=molecules)", () => {
  it("all projects: All molecules + No project, every root, no export action; every molecule listed", async () => {
    await mountWithStored("");
    expect(screen.getByRole("button", { name: "All molecules" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "No project" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Alpha" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Beta" })).toBeTruthy();
    expect(document.querySelector('.group-sidebar [title="Export…"]')).toBeNull();
    expect(names().sort()).toEqual(["mol in A", "mol in A1", "mol in B1", "mol nowhere"]);
  });

  it("reagents are not listed (list_molecules is the library); the screen asks list_molecules, not list_reagents", async () => {
    await mountWithStored("");
    expect(calls.some((c) => c.cmd === "list_reagents")).toBe(false);
  });

  it("a group click is the deep filter (the group and its subtree)", async () => {
    await mountWithStored("");
    fireEvent.click(screen.getByRole("button", { name: "Alpha" }));
    await waitFor(() => expect(names().sort()).toEqual(["mol in A", "mol in A1"]));
  });
});

describe("Molecules — scoped to the verified active project", () => {
  it("project A: A's subtree only (no B molecule, no NULL one); the selection goes to A's root", async () => {
    await mountWithStored("A");
    await waitFor(() => expect(names().sort()).toEqual(["mol in A", "mol in A1"]));
    expect(selections[selections.length - 1]).toEqual({ kind: "group", id: "A" });
    expect(screen.queryByRole("button", { name: "All molecules" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Beta" })).toBeNull();
  });

  it("'No project' shows the NULL molecules whatever project is active", async () => {
    await mountWithStored("A");
    await waitFor(() => expect(has("mol in A")).toBe(true));
    fireEvent.click(screen.getByRole("button", { name: "No project" }));
    await waitFor(() => expect(names()).toEqual(["mol nowhere"]));
  });

  it("the switcher sets the SHARED active project and this screen's selection to the new root", async () => {
    await mountWithStored("A");
    await waitFor(() => expect(has("mol in A")).toBe(true));
    act(() => {
      fireEvent.change(switcher(), { target: { value: "B" } });
    });
    await waitFor(() => expect(names()).toEqual(["mol in B1"]));
    expect(useActiveProject.getState().stored).toBe("B");
    expect(selections[selections.length - 1]).toEqual({ kind: "group", id: "B" });
  });

  it("a failed group list: the error is shown and the stored project stays unverified (a failed list judges nothing)", async () => {
    const base = invokeMock.getMockImplementation()!;
    invokeMock.mockImplementation(async (cmd, args) => {
      if (cmd === "list_groups") throw new Error("db locked");
      return base(cmd, args);
    });
    useActiveProject.setState({ stored: "A", active: { status: "unverified", storedId: "A" } });
    render(<Host />);
    await waitFor(() => expect(screen.getByText(/db locked/)).toBeTruthy());
    expect(useActiveProject.getState().active).toEqual({ status: "unverified", storedId: "A" });
    expect(names()).toEqual([]);
  });
});

describe("Molecules — bulk move (checkboxes + Move selected…)", () => {
  it("moves the whole checked set with one move_molecules, then clears the selection and reloads", async () => {
    await mountWithStored("");
    fireEvent.click(rowBox("mol in A"));
    fireEvent.click(rowBox("mol nowhere"));
    fireEvent.click(screen.getByRole("button", { name: "Move selected (2)…" }));
    await act(async () => {
      fireEvent.click(pickerRow("Beta › Step 1")!);
    });
    expect(calls.filter((c) => c.cmd === "move_molecules").map((c) => c.args)).toEqual([
      { ids: ["ma", "mn"], groupId: "B1" },
    ]);
    await waitFor(() => expect(screen.queryByRole("button", { name: /Move selected/ })).toBeNull());
    expect(rowBox("mol in A").checked).toBe(false);
    // Reloaded: the moved molecules now sit in B1.
    fireEvent.click(screen.getByRole("button", { name: "Beta" }));
    await waitFor(() => expect(names().sort()).toEqual(["mol in A", "mol in B1", "mol nowhere"]));
  });

  it("'No group' moves the selection out (groupId null)", async () => {
    await mountWithStored("");
    fireEvent.click(rowBox("mol in A1"));
    fireEvent.click(screen.getByRole("button", { name: "Move selected (1)…" }));
    await act(async () => {
      fireEvent.click(within(screen.getByRole("listbox")).getByRole("option", { name: "No group" }));
    });
    expect(calls.find((c) => c.cmd === "move_molecules")?.args).toEqual({ ids: ["ma1"], groupId: null });
  });

  it("a failed move shows the error and KEEPS the selection", async () => {
    failMove = true;
    await mountWithStored("");
    fireEvent.click(rowBox("mol in A"));
    fireEvent.click(rowBox("mol in B1"));
    fireEvent.click(screen.getByRole("button", { name: "Move selected (2)…" }));
    await act(async () => {
      fireEvent.click(pickerRow("Alpha › Step 1")!);
    });
    expect(screen.getByText(/molecule vanished/)).toBeTruthy();
    expect(rowBox("mol in A").checked).toBe(true);
    expect(rowBox("mol in B1").checked).toBe(true);
    expect(screen.getByText("Move 2 to:")).toBeTruthy();
  });

  it("select-all-visible adds exactly the visible rows; the selection survives a sidebar change", async () => {
    await mountWithStored("");
    fireEvent.click(screen.getByRole("button", { name: "Alpha" }));
    await waitFor(() => expect(names().sort()).toEqual(["mol in A", "mol in A1"]));
    fireEvent.click(screen.getByTitle("Select all visible"));
    expect(screen.getByRole("button", { name: "Move selected (2)…" })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "No project" }));
    await waitFor(() => expect(names()).toEqual(["mol nowhere"]));
    fireEvent.click(rowBox("mol nowhere"));
    // The hidden two are still selected: the count is the whole set, and the button says how many are hidden.
    expect(screen.getByRole("button", { name: "Move selected (3, 2 hidden)…" })).toBeTruthy();
  });

  const search = () => screen.getByRole("combobox", { name: "Search groups by path" });
  const activeOption = () =>
    within(screen.getByRole("listbox"))
      .queryAllByRole("option")
      .find((o) => o.getAttribute("aria-selected") === "true");

  it("a MIXED selection opens as '(mixed)' with no active row: Enter moves nothing (Clarifications at U3, item 7)", async () => {
    await mountWithStored("");
    fireEvent.click(rowBox("mol in A"));
    fireEvent.click(rowBox("mol in B1"));
    fireEvent.click(screen.getByRole("button", { name: "Move selected (2)…" }));
    expect(screen.getByRole("button", { name: "Move 2 selected molecule(s) to a group" }).textContent).toBe("(mixed)");
    expect(activeOption()).toBeUndefined();
    await act(async () => {
      fireEvent.keyDown(search(), { key: "Enter" });
    });
    expect(calls.filter((c) => c.cmd === "move_molecules")).toEqual([]);
    expect(rowBox("mol in A").checked).toBe(true);
  });

  it("a mixed selection: ↓ then Enter is a deliberate pick and moves", async () => {
    await mountWithStored("");
    fireEvent.click(rowBox("mol in A"));
    fireEvent.click(rowBox("mol in B1"));
    fireEvent.click(screen.getByRole("button", { name: "Move selected (2)…" }));
    fireEvent.keyDown(search(), { key: "ArrowDown" });
    expect(activeOption()?.textContent).toBe("No group");
    await act(async () => {
      fireEvent.keyDown(search(), { key: "Enter" });
    });
    expect(calls.filter((c) => c.cmd === "move_molecules").map((c) => c.args)).toEqual([
      { ids: ["ma", "mb1"], groupId: null },
    ]);
  });

  it("a UNIFORM selection still opens on its common group, highlighted (Enter keeps it)", async () => {
    await mountWithStored("");
    fireEvent.click(rowBox("mol in A1"));
    fireEvent.click(screen.getByRole("button", { name: "Move selected (1)…" }));
    expect(screen.getByRole("button", { name: "Move 1 selected molecule(s) to a group" }).textContent).toBe("Alpha › Step 1");
    expect(activeOption()?.textContent?.startsWith("Alpha › Step 1")).toBe(true);
  });

  it("all ungrouped is uniform too: 'No group', highlighted", async () => {
    await mountWithStored("");
    fireEvent.click(rowBox("mol nowhere"));
    fireEvent.click(screen.getByRole("button", { name: "Move selected (1)…" }));
    expect(screen.getByRole("button", { name: "Move 1 selected molecule(s) to a group" }).textContent).toBe("No group");
    expect(activeOption()?.textContent).toBe("No group");
  });

  it("the sidebar group is offered as a labelled suggestion", async () => {
    await mountWithStored("", { kind: "group", id: "B1" });
    fireEvent.click(rowBox("mol in B1"));
    fireEvent.click(screen.getByRole("button", { name: "Move selected (1)…" }));
    expect(pickerRow("Beta › Step 1")?.textContent).toContain("open in the sidebar");
  });
});

describe("Molecules — per-row Move…", () => {
  it("opens on the molecule's current group and moves only it", async () => {
    await mountWithStored("");
    const row = rowBox("mol in A1").closest("tr")!;
    fireEvent.click(within(row).getByTitle("Move to a group"));
    expect(screen.getByRole("button", { name: "Move “mol in A1” to a group" }).textContent).toBe("Alpha › Step 1");
    await act(async () => {
      // The root row itself (its text has no " › "), not "Beta › Step 1".
      fireEvent.click(
        within(screen.getByRole("listbox"))
          .getAllByRole("option")
          .find((o) => o.textContent?.startsWith("Beta") && !o.textContent.includes("›"))!,
      );
    });
    expect(calls.filter((c) => c.cmd === "move_molecules").map((c) => c.args)).toEqual([{ ids: ["ma1"], groupId: "B" }]);
  });

  it("a sub-group created in the picker before a failed move is still shown", async () => {
    failMove = true;
    await mountWithStored("");
    const row = rowBox("mol in A").closest("tr")!;
    fireEvent.click(within(row).getByTitle("Move to a group"));
    fireEvent.click(within(document.querySelector(".group-picker-panel") as HTMLElement).getByText(/New sub-group/));
    fireEvent.change(screen.getByPlaceholderText(/sub-group name/i), { target: { value: "fresh" } });
    await act(async () => {
      fireEvent.keyDown(screen.getByPlaceholderText(/sub-group name/i), { key: "Enter" });
    });
    expect(calls.find((c) => c.cmd === "create_group")?.args).toEqual({ name: "fresh", parentId: "A" });
    expect(screen.getByText(/molecule vanished/)).toBeTruthy();
    // In the sidebar tree although no reload happened (the move failed).
    expect(screen.getByRole("button", { name: "fresh" })).toBeTruthy();
  });
});

describe("Molecules — Add Molecule / import: the destination the picker shows", () => {
  async function openForm() {
    fireEvent.click(screen.getByRole("button", { name: "Add Molecule" }));
    await waitFor(() => expect(document.getElementById("mol-group")).toBeTruthy());
  }
  const shownGroup = () => document.getElementById("mol-group")!.textContent;
  async function generateAndSave() {
    postSidecarMock.mockResolvedValue({ xyz: "3\nw\nO 0 0 0\nH 0.96 0 0\nH -0.24 0.93 0\n", charge: 0, formula: "H2O" });
    fireEvent.change(screen.getByPlaceholderText("SMILES, e.g. CCO"), { target: { value: "O" } });
    fireEvent.click(screen.getByRole("button", { name: "Generate 3D" }));
    await waitFor(() => expect((screen.getByRole("button", { name: "Save" }) as HTMLButtonElement).disabled).toBe(false));
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Save" }));
    });
  }
  const created = () => calls.filter((c) => c.cmd === "create_molecule").map((c) => c.args?.groupId);

  it("untouched: §2's default — the last-used destination in the active project — and the create files it there", async () => {
    settings = { recent_group_destinations: '["B1","A1"]' };
    await mountWithStored("A");
    await openForm();
    expect(shownGroup()).toBe("Alpha › Step 1");
    await generateAndSave();
    expect(created()).toEqual(["A1"]);
    expect(recentWrites()).toEqual([]);
  });

  it("a project and no last-used in it → the project root", async () => {
    settings = { recent_group_destinations: '["B1"]' };
    await mountWithStored("A");
    await openForm();
    expect(shownGroup()).toBe("Alpha");
    await generateAndSave();
    expect(created()).toEqual(["A"]);
  });

  it("all projects and nothing last-used → No group (null), whatever the sidebar shows", async () => {
    await mountWithStored("", { kind: "group", id: "B1" });
    await openForm();
    expect(shownGroup()).toBe("No group");
    await generateAndSave();
    expect(created()).toEqual([null]);
  });

  it("a touched pick wins and is not recorded as last-used", async () => {
    settings = { recent_group_destinations: '["A1"]' };
    await mountWithStored("");
    await openForm();
    fireEvent.click(document.getElementById("mol-group")!);
    fireEvent.click(pickerRow("Beta › Step 1")!);
    expect(shownGroup()).toBe("Beta › Step 1");
    await generateAndSave();
    expect(created()).toEqual(["B1"]);
    expect(recentWrites()).toEqual([]);
    expect(calls.some((c) => c.cmd === "set_setting")).toBe(false);
  });

  it("a file import is filed the same way (the confirmed import's create carries the picker's group)", async () => {
    settings = { recent_group_destinations: '["A1"]' };
    await mountWithStored("A");
    await openForm();
    const input = document.querySelector('.molecule-form input[type="file"]') as HTMLInputElement;
    fireEvent.change(input, { target: { files: [new File(["3\nwater\nO 0 0 0\nH 0.96 0 0\nH -0.24 0.93 0\n"], "w.xyz")] } });
    await screen.findByRole("group", { name: "Confirm charge and multiplicity" });
    fireEvent.click(within(screen.getByRole("group", { name: "Confirm charge and multiplicity" })).getByRole("checkbox"));
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Save" }));
    });
    expect(created()).toEqual(["A1"]);
    expect(recentWrites()).toEqual([]);
  });

  it("Save waits for the group list: before it answered, a create would file by a default not yet shown", async () => {
    let release!: (v: Group[]) => void;
    holdGroups = new Promise<Group[]>((r) => (release = r));
    useActiveProject.setState({ stored: "", active: { status: "all" } });
    render(<Host />);
    // The molecule list is slow too: nothing renders until both answered — the form opens anyway.
    fireEvent.click(await screen.findByRole("button", { name: "Add Molecule" }));
    postSidecarMock.mockResolvedValue({ xyz: "1\nh\nH 0 0 0\n", charge: 0, formula: "H" });
    fireEvent.change(screen.getByPlaceholderText("SMILES, e.g. CCO"), { target: { value: "[H]" } });
    fireEvent.click(screen.getByRole("button", { name: "Generate 3D" }));
    await waitFor(() => expect(postSidecarMock).toHaveBeenCalled());
    await act(async () => {});
    expect((screen.getByRole("button", { name: "Save" }) as HTMLButtonElement).disabled).toBe(true);
    await act(async () => release(groups));
    await waitFor(() => expect((screen.getByRole("button", { name: "Save" }) as HTMLButtonElement).disabled).toBe(false));
  });
});

describe("Molecules — Add Molecule when the group list failed (U3-A guard, U3-C reason and retry)", () => {
  const saveButton = () => screen.getByRole("button", { name: "Save" }) as HTMLButtonElement;
  /** Run the button's React `onClick` the way a stale call would: a disabled button swallows a DOM click. */
  async function callOnClick(el: HTMLElement) {
    const key = Object.keys(el).find((k) => k.startsWith("__reactProps$"));
    const onClick = (el as unknown as Record<string, { onClick?: () => unknown }>)[key ?? ""]?.onClick;
    if (!onClick) throw new Error("the element has no React onClick");
    await act(async () => {
      await onClick();
    });
  }
  async function mountFailedAndGenerate() {
    failGroups = true;
    useActiveProject.setState({ stored: "", active: { status: "all" } });
    render(<Host />);
    fireEvent.click(await screen.findByRole("button", { name: "Add Molecule" }));
    postSidecarMock.mockResolvedValue({ xyz: "1\nh\nH 0 0 0\n", charge: 0, formula: "H" });
    fireEvent.change(screen.getByPlaceholderText("SMILES, e.g. CCO"), { target: { value: "[H]" } });
    fireEvent.click(screen.getByRole("button", { name: "Generate 3D" }));
    await waitFor(() => expect(postSidecarMock).toHaveBeenCalled());
    await act(async () => {});
  }

  // CONTROL: delete the `!destinationReady` early return in the form's `save` → `create_molecule` is
  // called with a default that never loaded → red.
  it("the Save handler refuses on its own while the destination is not ready", async () => {
    await mountFailedAndGenerate();
    expect(saveButton().disabled).toBe(true);
    await callOnClick(saveButton());
    expect(calls.filter((c) => c.cmd === "create_molecule")).toEqual([]);
    expect(screen.getByText("The group list has not loaded yet — the molecule's destination is not known")).toBeTruthy();
  });

  it("says why Save is disabled; Retry loads the screen again and enables it", async () => {
    await mountFailedAndGenerate();
    expect(screen.getByText("Couldn't load the library.")).toBeTruthy();
    const before = calls.filter((c) => c.cmd === "list_groups").length;
    failGroups = false;
    // CONTROL: leave `onRetryGroups` unwired (a no-op) → no second read, Save stays disabled → red.
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    await waitFor(() => expect(saveButton().disabled).toBe(false));
    expect(calls.filter((c) => c.cmd === "list_groups").length).toBe(before + 1);
    expect(screen.queryByText("Couldn't load the library.")).toBeNull();
  });
});

describe("Molecules — no molecule path writes last-used (Clarifications at U3, item 1)", () => {
  it("a bulk move and a row move leave recent_group_destinations unwritten (creates: the Add Molecule tests)", async () => {
    settings = { recent_group_destinations: '["A1"]' };
    await mountWithStored("");
    fireEvent.click(rowBox("mol in A"));
    fireEvent.click(screen.getByRole("button", { name: "Move selected (1)…" }));
    await act(async () => {
      fireEvent.click(pickerRow("Beta › Step 1")!);
    });
    const row = rowBox("mol nowhere").closest("tr")!;
    fireEvent.click(within(row).getByTitle("Move to a group"));
    await act(async () => {
      fireEvent.click(pickerRow("Alpha › Step 1")!);
    });
    expect(calls.filter((c) => c.cmd === "move_molecules")).toHaveLength(2);
    expect(recentWrites()).toEqual([]);
  });
});

describe("Molecules — the delete confirmation's counts (group_direct_counts)", () => {
  const deleteBtn = (name: string) =>
    screen.getByRole("button", { name }).parentElement!.querySelector<HTMLElement>('[title="Delete project"], [title="Delete group"]')!;

  it("names the jobs and the molecules filed directly in the project", async () => {
    await mountWithStored("");
    await act(async () => {
      fireEvent.click(deleteBtn("Alpha"));
    });
    expect(confirmMock).toHaveBeenCalledWith(
      'Delete the project "Alpha"? Its 1 child group becomes a project: “Step 1”. ' +
        'The 4 jobs and 1 molecule filed directly in it go to "No project". Nothing is deleted.',
      { title: "Delete project", kind: "warning" },
    );
  });

  it("a failed counts read says 'any' — never an invented 0 — and does not fail the list", async () => {
    counts = "fail";
    await mountWithStored("");
    expect(names().length).toBe(4);
    await act(async () => {
      fireEvent.click(deleteBtn("Beta"));
    });
    expect(confirmMock).toHaveBeenCalledWith(
      'Delete the project "Beta"? Its 1 child group becomes a project: “Step 1”. ' +
        'Any jobs and molecules filed directly in it go to "No project". Nothing is deleted.',
      { title: "Delete project", kind: "warning" },
    );
  });

  it("re-reads the counts with every group reload", async () => {
    await mountWithStored("");
    const before = calls.filter((c) => c.cmd === "group_direct_counts").length;
    await act(async () => {
      listeners["groups:changed"]?.({ payload: null });
    });
    await waitFor(() => expect(calls.filter((c) => c.cmd === "group_direct_counts").length).toBe(before + 1));
  });
});

describe("Molecules — the group list load", () => {
  it("groups:changed (Claude made a group) reloads the list while the screen is open", async () => {
    await mountWithStored("");
    groups = [...groups, g("C", "Claude's", null)];
    await act(async () => {
      listeners["groups:changed"]?.({ payload: null });
    });
    await waitFor(() => expect(screen.getByRole("button", { name: "Claude's" })).toBeTruthy());
  });

  // ADR-027 B7 item 9: the agent's `move_group` — the sidebar shows the group under its new parent
  // without a click (it follows from the screen's reload). CONTROL: remove the screen's
  // `groups:changed` subscription → Beta stays a root → red.
  it("a group the agent moved appears under its new parent in the sidebar, without a click", async () => {
    await mountWithStored("");
    expect(sidebarParentOf("Beta")).toBeNull();
    groups = [A, A1, g("B", "Beta", "A"), B1];
    await act(async () => {
      listeners["groups:changed"]?.({ payload: null });
    });
    await waitFor(() => expect(sidebarParentOf("Beta")).toBe("Alpha"));
  });

  // CONTROL: `setGroups([])` before the rethrow in `load`'s list_groups catch → the sidebar empties → red.
  it("a re-read on groups:changed that fails changes nothing: the sidebar and the table stay", async () => {
    await mountWithStored("");
    const base = invokeMock.getMockImplementation()!;
    invokeMock.mockImplementation(async (cmd, args) => {
      if (cmd === "list_groups") throw new Error("db locked");
      return base(cmd, args);
    });
    await act(async () => {
      listeners["groups:changed"]?.({ payload: null });
    });
    await waitFor(() => expect(screen.getByText(/db locked/)).toBeTruthy());
    expect(screen.getByRole("button", { name: "Alpha" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Beta" })).toBeTruthy();
    expect(names().sort()).toEqual(["mol in A", "mol in A1", "mol in B1", "mol nowhere"]);
  });

  // CONTROL: drop the `gen !== loadGen.current` guard → the older answer, settling last, shows "Alpha old" → red.
  it("two events with out-of-order answers: the older answer is not applied", async () => {
    await mountWithStored("");
    let releaseOld!: (v: Group[]) => void;
    holdGroups = new Promise<Group[]>((r) => (releaseOld = r));
    await act(async () => {
      listeners["groups:changed"]?.({ payload: null }); // the older read: held
    });
    groups = [g("A", "Alpha new", null), A1, B, B1];
    await act(async () => {
      listeners["groups:changed"]?.({ payload: null }); // the newer read: answers at once
    });
    await waitFor(() => expect(screen.getByRole("button", { name: "Alpha new" })).toBeTruthy());
    await act(async () => releaseOld([g("A", "Alpha old", null), A1, B, B1]));
    expect(screen.queryByRole("button", { name: "Alpha old" })).toBeNull();
    expect(screen.getByRole("button", { name: "Alpha new" })).toBeTruthy();
  });

  it("takes its token BEFORE asking: a switch while the list is in flight is not judged stale by it (U2 LOW-A)", async () => {
    let release!: (v: Group[]) => void;
    holdGroups = new Promise<Group[]>((r) => (release = r));
    useActiveProject.setState({ stored: "", active: { status: "all" } });
    render(<Host />);
    await waitFor(() => expect(calls.some((c) => c.cmd === "list_groups")).toBe(true));
    // A project made a moment ago ("＋ New project" elsewhere): the list in flight predates it.
    await act(async () => {
      await useActiveProject.getState().setActive("fresh");
    });
    await act(async () => release(groups));
    await waitFor(() => expect(screen.queryByText("Loading…")).toBeNull());
    expect(useActiveProject.getState().active).toEqual({ status: "unverified", storedId: "fresh" });
    expect(useActiveProject.getState().notice).toBeNull();
    expect(calls.filter((c) => c.cmd === "set_setting" && c.args?.key === "active_project").map((c) => c.args?.value)).toEqual([
      "fresh",
    ]);
  });
});

describe("Molecules — verifier round 1 (Refresh, the detail panel)", () => {
  it("Refresh recovers after a failed first load (the table and Save come back)", async () => {
    let fail = true;
    const base = invokeMock.getMockImplementation()!;
    invokeMock.mockImplementation(async (cmd, args) => {
      if (cmd === "list_groups" && fail) throw new Error("db locked");
      return base(cmd, args);
    });
    render(<Host />);
    await waitFor(() => expect(screen.getByText(/db locked/)).toBeTruthy());
    expect(names()).toEqual([]);
    fail = false;
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Refresh" }));
    });
    await waitFor(() => expect(names().length).toBe(4));
    expect(screen.queryByText(/db locked/)).toBeNull();
  });

  it("the detail panel follows a move: its group path is the reloaded one", async () => {
    await mountWithStored("");
    fireEvent.click(screen.getByText("mol in A1"));
    const detail = () => document.querySelector(".molecule-detail")!.textContent ?? "";
    expect(detail()).toContain("Alpha › Step 1");
    const row = rowBox("mol in A1").closest("tr")!;
    fireEvent.click(within(row).getByTitle("Move to a group"));
    await act(async () => {
      fireEvent.click(pickerRow("Beta › Step 1")!);
    });
    await waitFor(() => expect(detail()).toContain("Beta › Step 1"));
    expect(detail()).not.toContain("Alpha › Step 1");
  });
});
