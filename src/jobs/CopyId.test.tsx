// @vitest-environment jsdom
/**
 * The copy button of the job id (W1-U). `navigator.clipboard` is mocked in the three states the
 * webview can be in: it writes, it rejects, it does not exist. Whether the real WebKitGTK webview
 * writes is Anton's live gate (domain rule #10) — these pin the behaviour around it.
 */
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";

import { CopyId } from "./CopyId";

const ID = "d316e31a-1111-4222-8333-444455556666";

function setClipboard(value: unknown) {
  Object.defineProperty(navigator, "clipboard", { value, configurable: true });
}

/** Ctrl+C copies what is selected in the focused element: both must hold. */
function expectFocusedAndSelected(input: HTMLInputElement) {
  expect(document.activeElement).toBe(input);
  expect(input.selectionStart).toBe(0);
  expect(input.selectionEnd).toBe(ID.length);
}

afterEach(() => {
  cleanup();
  setClipboard(undefined);
});

describe("CopyId", () => {
  it("shows the 8-character id, with the full id as its tooltip", () => {
    setClipboard({ writeText: vi.fn() });
    render(<CopyId id={ID} />);
    const short = screen.getByText("d316e31a");
    expect(short.getAttribute("title")).toBe(ID);
    expect(screen.queryByText(ID)).toBeNull();
  });

  it("copies the FULL id, not the shown 8 characters", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    setClipboard({ writeText });
    render(<CopyId id={ID} />);
    fireEvent.click(screen.getByRole("button", { name: "Copy job id" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "Copy job id" }).textContent).toBe("✓"));
    expect(writeText).toHaveBeenCalledWith(ID);
    expect(screen.queryByLabelText("Full job id")).toBeNull();
  });

  it("when the clipboard rejects, shows the full id selected with a Ctrl+C hint", async () => {
    setClipboard({ writeText: vi.fn().mockRejectedValue(new Error("denied")) });
    render(<CopyId id={ID} />);
    fireEvent.click(screen.getByRole("button", { name: "Copy job id" }));
    const input = (await screen.findByLabelText("Full job id")) as HTMLInputElement;
    expect(input.value).toBe(ID);
    expectFocusedAndSelected(input);
    expect(screen.getByText("press Ctrl+C")).toBeTruthy();
  });

  it("when there is no clipboard API at all, takes the same fallback", async () => {
    setClipboard(undefined);
    render(<CopyId id={ID} />);
    fireEvent.click(screen.getByRole("button", { name: "Copy job id" }));
    const input = (await screen.findByLabelText("Full job id")) as HTMLInputElement;
    expect(input.value).toBe(ID);
    expectFocusedAndSelected(input);
    expect(screen.getByText("press Ctrl+C")).toBeTruthy();
  });

  it("a click on it does not reach a clickable row around it", async () => {
    setClipboard({ writeText: vi.fn().mockResolvedValue(undefined) });
    const onRow = vi.fn();
    render(
      <div onClick={onRow}>
        <CopyId id={ID} />
      </div>,
    );
    fireEvent.click(screen.getByRole("button", { name: "Copy job id" }));
    fireEvent.click(screen.getByText("d316e31a"));
    expect(onRow).not.toHaveBeenCalled();
  });
});
