// @vitest-environment jsdom
/**
 * `<GroupPicker>` (ADR-030 §2): the closed field shows the full path, the keyboard picks the
 * highlighted row, and a parent shows the "has sub-groups" warning. What it looks like in the
 * WebKitGTK window (the panel's position, focus, scrolling) is Anton's live gate.
 */
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";

import type { Group } from "../types";
import { GroupPicker, type GroupPickerProps } from "./GroupPicker";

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
