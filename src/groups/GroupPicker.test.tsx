// @vitest-environment jsdom
/**
 * `<GroupPicker>` (ADR-030 §2): the closed field shows the full path, the keyboard picks the
 * highlighted row, and a parent shows the "has sub-groups" warning. What it looks like in the
 * WebKitGTK window (the panel's position, focus, scrolling) is Anton's live gate.
 */
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";

import type { Group } from "../types";
import { GroupPicker, panelPosition, type GroupPickerProps } from "./GroupPicker";

function g(id: string, name: string, parent_id: string | null): Group {
  return { id, name, parent_id, created_at: "2026-01-01" };
}

// The leaf `b SP` repeats under two steps (the sultone misfiling shape, ADR-030 Context).
const groups: Group[] = [
  g("root", "Сультони", null),
  g("e4", "Етап 4", "root"),
  g("k2", "Крок 2", "e4"),
  g("sp1", "b SP", "k2"),
  g("k3", "Крок 3", "e4"),
  g("sp2", "b SP", "k3"),
  g("isrib", "ISRIB", null),
];

function mount(props: Partial<GroupPickerProps> = {}) {
  const onChange = vi.fn();
  const view = render(
    <GroupPicker groups={groups} value={null} onChange={onChange} aria-label="Group" {...props} />,
  );
  return { onChange, view };
}

const trigger = () => screen.getByRole("button", { name: "Group" });
const search = () => screen.getByRole("combobox", { name: "Search groups by path" });
const key = (k: string) => fireEvent.keyDown(search(), { key: k });

afterEach(cleanup);

describe("GroupPicker — closed: the full path, never the leaf alone", () => {
  it("a duplicate leaf is shown with its parents", () => {
    mount({ value: "sp2" });
    expect(trigger().textContent).toBe("Сультони › Етап 4 › Крок 3 › b SP");
    cleanup();
    mount({ value: "sp1" });
    expect(trigger().textContent).toBe("Сультони › Етап 4 › Крок 2 › b SP");
  });

  it("null shows the null choice's label", () => {
    mount({ value: null });
    expect(trigger().textContent).toBe("No group");
    cleanup();
    mount({ value: null, rootOptionLabel: "(new project)" });
    expect(trigger().textContent).toBe("(new project)");
  });

  it("a value missing from a list that is not loaded is shown as itself", () => {
    mount({ value: "g9", listLoaded: false, groups: [] });
    expect(trigger().textContent).toBe("g9 — group list not loaded");
  });
});

describe("GroupPicker — open: search, keyboard, click", () => {
  it("Enter picks the HIGHLIGHTED row, not the first", () => {
    const { onChange } = mount();
    fireEvent.click(trigger());
    fireEvent.change(search(), { target: { value: "b sp" } });
    // Matches: Крок 2 › b SP, then Крок 3 › b SP (by path), then "No group".
    key("ArrowDown");
    key("Enter");
    expect(onChange).toHaveBeenCalledTimes(1);
    expect(onChange).toHaveBeenLastCalledWith("sp2");
    expect(screen.queryByRole("combobox")).toBeNull(); // closed after the pick
  });

  it("ArrowUp moves back; Enter on the first match picks it", () => {
    const { onChange } = mount();
    fireEvent.click(trigger());
    fireEvent.change(search(), { target: { value: "b sp" } });
    key("ArrowDown");
    key("ArrowUp");
    key("Enter");
    expect(onChange).toHaveBeenLastCalledWith("sp1");
  });

  it("the search is by ordered path tokens", () => {
    mount();
    fireEvent.click(trigger());
    fireEvent.change(search(), { target: { value: "3 sp" } });
    const options = screen.getAllByRole("option").map((o) => o.textContent);
    expect(options[0]).toContain("Крок 3 › b SP");
    expect(options.some((t) => t?.includes("Крок 2 › b SP"))).toBe(false);
  });

  it("Esc closes without a pick and reports a dismiss", () => {
    const onDismiss = vi.fn();
    const { onChange } = mount({ onDismiss });
    fireEvent.click(trigger());
    key("Escape");
    expect(screen.queryByRole("combobox")).toBeNull();
    expect(onChange).not.toHaveBeenCalled();
    expect(onDismiss).toHaveBeenCalledTimes(1);
  });

  it("a click on a row picks it; the explicit null choice gives null", () => {
    const { onChange } = mount({ value: "sp1" });
    fireEvent.click(trigger());
    fireEvent.click(screen.getByRole("option", { name: "No group" }));
    expect(onChange).toHaveBeenLastCalledWith(null);
  });

  it("allowUngrouped=false offers no null choice", () => {
    mount({ value: "sp1", allowUngrouped: false });
    fireEvent.click(trigger());
    expect(screen.queryByRole("option", { name: "No group" })).toBeNull();
  });

  it("the empty query lists the labelled suggestions first, then every group", () => {
    mount({ sourceGroupId: "k3", recent: ["sp1"], sidebarGroupId: "e4" });
    fireEvent.click(trigger());
    const options = screen.getAllByRole("option").map((o) => o.textContent ?? "");
    expect(options[0]).toBe("No group");
    expect(options[1]).toContain("source job's group");
    expect(options[1]).toContain("Крок 3");
    expect(options[2]).toContain("recently used");
    expect(options[3]).toContain("open in the sidebar");
    expect(screen.getByText("Suggested")).toBeTruthy();
    expect(screen.getByText("All groups")).toBeTruthy();
  });

  it("excluded groups are never offered (the sidebar's group move)", () => {
    mount({ excludeIds: ["e4", "k2", "sp1", "k3", "sp2"] });
    fireEvent.click(trigger());
    const options = screen.getAllByRole("option").map((o) => o.textContent ?? "");
    expect(options.some((t) => t.includes("Етап 4"))).toBe(false);
    expect(options.some((t) => t.includes("ISRIB"))).toBe(true);
  });

  it("NFKC: a typed 'k+' finds a K⁺ group", () => {
    const { onChange } = mount({ groups: [g("kp", "TS · K⁺(DMF)ₙ", null)] });
    fireEvent.click(trigger());
    fireEvent.change(search(), { target: { value: "k+ dmf)n" } });
    key("Enter");
    expect(onChange).toHaveBeenLastCalledWith("kp");
  });
});

describe("GroupPicker — the open panel lives in document.body (no ancestor can clip it)", () => {
  it("is portalled out of the trigger's container and positioned fixed", () => {
    const { view } = mount();
    fireEvent.click(trigger());
    const panel = search().closest(".group-picker-panel") as HTMLElement;
    expect(panel.parentElement).toBe(document.body);
    expect(view.container.contains(panel)).toBe(false);
    expect(panel.style.left).not.toBe(""); // placed from the trigger's rect
  });

  it("a click inside the portalled panel does not count as outside; a click elsewhere closes", () => {
    const onDismiss = vi.fn();
    mount({ onDismiss });
    fireEvent.click(trigger());
    fireEvent.mouseDown(search());
    expect(screen.queryByRole("combobox")).not.toBeNull();
    fireEvent.mouseDown(document.body);
    expect(screen.queryByRole("combobox")).toBeNull();
    expect(onDismiss).toHaveBeenCalledTimes(1);
  });
});

describe("GroupPicker — the sub-group warning (the check that would have caught the misfilings)", () => {
  const warning = () => screen.queryByRole("note");

  it("a parent with sub-groups is warned about", () => {
    mount({ value: "e4" });
    expect(warning()?.textContent).toBe(
      "This group has 2 sub-groups — the job will sit beside them, not in them.",
    );
  });

  it("a leaf is not", () => {
    mount({ value: "sp1" });
    expect(warning()).toBeNull();
  });

  it("warnOnSubgroups=false hides it (moving a group into a parent is normal)", () => {
    mount({ value: "e4", warnOnSubgroups: false });
    expect(warning()).toBeNull();
  });
});

describe("GroupPicker — a new sub-group from the picker", () => {
  it("creates under the current choice and makes the new group the value", async () => {
    const onCreateSubgroup = vi.fn(async () => "new-id");
    const { onChange } = mount({ value: "k2", onCreateSubgroup });
    fireEvent.click(trigger());
    fireEvent.click(screen.getByRole("button", { name: "New sub-group in «Крок 2»…" }));
    fireEvent.change(screen.getByLabelText("New sub-group name"), { target: { value: " a GOAT " } });
    await act(async () => {
      fireEvent.keyDown(screen.getByLabelText("New sub-group name"), { key: "Enter" });
    });
    expect(onCreateSubgroup).toHaveBeenCalledWith("k2", "a GOAT");
    expect(onChange).toHaveBeenLastCalledWith("new-id");
  });

  it("after Create the focus returns to the trigger, not <body> (U1 LOW)", async () => {
    const onCreateSubgroup = vi.fn(async () => "new-id");
    mount({ value: "k2", onCreateSubgroup });
    fireEvent.click(trigger());
    fireEvent.click(screen.getByRole("button", { name: "New sub-group in «Крок 2»…" }));
    fireEvent.change(screen.getByLabelText("New sub-group name"), { target: { value: "a" } });
    screen.getByLabelText("New sub-group name").focus();
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Create" }));
    });
    expect(screen.queryByRole("combobox")).toBeNull();
    expect(document.activeElement).toBe(trigger());
  });

  it("a failed create is shown and picks nothing", async () => {
    const onCreateSubgroup = vi.fn(async () => {
      throw new Error("name taken");
    });
    const { onChange } = mount({ value: "k2", onCreateSubgroup });
    fireEvent.click(trigger());
    fireEvent.click(screen.getByRole("button", { name: "New sub-group in «Крок 2»…" }));
    fireEvent.change(screen.getByLabelText("New sub-group name"), { target: { value: "x" } });
    await act(async () => {
      fireEvent.keyDown(screen.getByLabelText("New sub-group name"), { key: "Enter" });
    });
    expect(onChange).not.toHaveBeenCalled();
    expect(screen.getByText(/name taken/)).toBeTruthy();
  });

  it("no create affordance without a chosen group or without the callback", () => {
    mount({ value: null, onCreateSubgroup: async () => "x" });
    fireEvent.click(trigger());
    expect(screen.queryByText(/New sub-group/)).toBeNull();
    cleanup();
    mount({ value: "k2" });
    fireEvent.click(screen.getByRole("button", { name: "Group" }));
    expect(screen.queryByText(/New sub-group/)).toBeNull();
  });
});

describe("GroupPicker — Search all projects (ADR-030 §2.2, U2)", () => {
  const optionTexts = () => screen.getAllByRole("option").map((o) => o.textContent ?? "");
  const toggle = () => screen.queryByRole("checkbox", { name: "Search all projects" }) as HTMLInputElement | null;

  it("with a project: search and 'All groups' are scoped; the box widens both", () => {
    mount({ projectRootId: "isrib" });
    fireEvent.click(trigger());
    expect(toggle()?.checked).toBe(false);
    expect(optionTexts().some((t) => t.includes("Сультони"))).toBe(false);
    fireEvent.change(search(), { target: { value: "b sp" } });
    expect(optionTexts()).toEqual(["No group"]);
    fireEvent.click(toggle()!);
    expect(optionTexts().filter((t) => t.includes("b SP"))).toHaveLength(2);
    fireEvent.change(search(), { target: { value: "" } });
    expect(optionTexts().some((t) => t.includes("Сультони › Етап 4 › Крок 2 › b SP"))).toBe(true);
  });

  it("after a click on the box the search field keeps the keys: ↓/Enter pick from the widened list", () => {
    const { onChange } = mount({ projectRootId: "isrib" });
    fireEvent.click(trigger());
    fireEvent.click(toggle()!);
    expect(document.activeElement).toBe(search());
    fireEvent.change(search(), { target: { value: "b sp" } });
    key("ArrowDown");
    key("Enter");
    expect(onChange).toHaveBeenLastCalledWith("sp2");
  });

  it("is hidden without an active project", () => {
    mount({ projectRootId: null });
    fireEvent.click(trigger());
    expect(toggle()).toBeNull();
  });

  it("is not persisted: unchecked again on every open", () => {
    mount({ projectRootId: "isrib" });
    fireEvent.click(trigger());
    fireEvent.click(toggle()!);
    expect(toggle()!.checked).toBe(true);
    key("Escape");
    fireEvent.click(trigger());
    expect(toggle()!.checked).toBe(false);
    expect(optionTexts().some((t) => t.includes("Сультони"))).toBe(false);
  });

  it("suggestions stay as they are (recents filtered by project, the sidebar group kept)", () => {
    mount({ projectRootId: "isrib", recent: ["sp1"], sidebarGroupId: "k3" });
    fireEvent.click(trigger());
    const texts = optionTexts();
    expect(texts.some((t) => t.includes("Крок 2 › b SP"))).toBe(false); // recent outside the project
    expect(texts.some((t) => t.startsWith("Сультони › Етап 4 › Крок 3") && t.includes("open in the sidebar"))).toBe(true);
  });
});

describe("GroupPicker — panel placement in a short window (U1 LOW)", () => {
  const rect = (top: number, bottom: number) =>
    ({ top, bottom, left: 10, right: 210, width: 200, height: bottom - top }) as DOMRect;

  it("a normal window is unchanged: below the trigger, height to the edge", () => {
    expect(panelPosition(rect(100, 130), 1200, 800)).toEqual({ top: 134, left: 10, width: 380, maxHeight: 420 });
  });

  it("a < 260 px window: the height never reaches ≤ 0 and the panel stays inside the viewport", () => {
    for (const [top, bottom, vh] of [
      [100, 130, 150],
      [20, 50, 120],
      [190, 220, 230],
      [5, 25, 40],
    ]) {
      const p = panelPosition(rect(top, bottom), 1200, vh);
      const h = p.maxHeight as number;
      expect(h).toBeGreaterThan(0);
      expect(h).toBeGreaterThanOrEqual(Math.min(140, vh - 16));
      if (p.top !== undefined) expect((p.top as number) + h).toBeLessThanOrEqual(vh - 8);
      else expect((p.bottom as number) + h).toBeLessThanOrEqual(vh - 8);
    }
  });
});

describe("GroupPicker — a scroll inside the panel's own list does not re-place it (U1 LOW)", () => {
  it("only a scroll outside the panel calls the trigger's rect", () => {
    mount();
    const spy = vi.spyOn(trigger(), "getBoundingClientRect");
    fireEvent.click(trigger());
    const list = screen.getByRole("listbox");
    spy.mockClear();
    fireEvent.scroll(list);
    expect(spy).not.toHaveBeenCalled();
    fireEvent.scroll(document);
    expect(spy).toHaveBeenCalled();
  });
});

describe("GroupPicker — Tab leaves the open panel closed (U1 LOW)", () => {
  function mountBetween(props: Partial<GroupPickerProps> = {}) {
    const onChange = vi.fn();
    const onDismiss = vi.fn();
    render(
      <div>
        <button>before</button>
        <GroupPicker groups={groups} value={null} onChange={onChange} onDismiss={onDismiss} aria-label="Group" {...props} />
        <button>after</button>
      </div>,
    );
    return { onChange, onDismiss };
  }

  it("Tab off the last control closes the panel, picks nothing, and focuses the element after the trigger", () => {
    const { onChange, onDismiss } = mountBetween();
    fireEvent.click(trigger());
    search().focus(); // the only focusable control of this panel: first and last
    fireEvent.keyDown(search(), { key: "Tab" });
    expect(screen.queryByRole("combobox")).toBeNull();
    expect(onChange).not.toHaveBeenCalled();
    expect(onDismiss).toHaveBeenCalledTimes(1);
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "after" }));
  });

  it("Shift+Tab off the search field closes it and focuses the element before the trigger", () => {
    mountBetween();
    fireEvent.click(trigger());
    search().focus();
    fireEvent.keyDown(search(), { key: "Tab", shiftKey: true });
    expect(screen.queryByRole("combobox")).toBeNull();
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "before" }));
  });

  it("Tab between the panel's own controls keeps it open (search → Search all projects)", () => {
    mountBetween({ projectRootId: "isrib" });
    fireEvent.click(trigger());
    search().focus();
    fireEvent.keyDown(search(), { key: "Tab" });
    expect(screen.queryByRole("combobox")).not.toBeNull();
  });
});

describe("GroupPicker — mixed (items in different groups; ADR-030 Clarifications at U3, item 7)", () => {
  const selectedRow = () => screen.queryAllByRole("option").find((o) => o.getAttribute("aria-selected") === "true");

  it("the closed field says (mixed); open, no row is active and Enter picks nothing", () => {
    const { onChange } = mount({ mixed: true, autoOpen: true });
    expect(trigger().textContent).toBe("(mixed)");
    expect(selectedRow()).toBeUndefined();
    key("Enter");
    expect(onChange).not.toHaveBeenCalled();
  });

  it("↓ makes the first row active; then Enter picks it", () => {
    const { onChange } = mount({ mixed: true, autoOpen: true });
    key("ArrowDown");
    expect(selectedRow()?.textContent).toBe("No group");
    key("Enter");
    expect(onChange).toHaveBeenCalledWith(null);
  });

  it("typing is navigating: the first match is active", () => {
    const { onChange } = mount({ mixed: true, autoOpen: true });
    fireEvent.change(search(), { target: { value: "isrib" } });
    key("Enter");
    expect(onChange).toHaveBeenCalledWith("isrib");
  });

  it("without mixed, a null value still opens with 'No group' active (unchanged)", () => {
    const { onChange } = mount({ autoOpen: true });
    expect(selectedRow()?.textContent).toBe("No group");
    key("Enter");
    expect(onChange).toHaveBeenCalledWith(null);
  });
});
