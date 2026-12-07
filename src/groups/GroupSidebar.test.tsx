// @vitest-environment jsdom
/**
 * The sidebar's name filter and "Collapse all" (W1-U, C1). The load-bearing behaviour: the filter
 * shows matches + ancestors (opened), and clearing it brings back the user's OWN collapse state —
 * the filter never writes it. Render correctness is Anton's live gate.
 */
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ confirm: async () => true, message: async () => {}, open: async () => null }));
vi.mock("../export/save", () => ({ exportGroup: vi.fn() }));

import type { Group } from "../types";
import { GroupSidebar } from "./GroupSidebar";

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
  const optionTexts = () => screen.getAllByRole("option").map((o) => o.textContent ?? "");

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
