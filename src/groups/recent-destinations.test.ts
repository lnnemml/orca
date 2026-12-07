import { beforeEach, describe, expect, it, vi } from "vitest";

const invokeMock = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (cmd: string, args?: Record<string, unknown>) => invokeMock(cmd, args),
}));

import { loadRecentDestinations, rememberDestination } from "./recent-destinations";
import { RECENT_DESTINATIONS_KEY } from "./destination";

beforeEach(() => {
  invokeMock.mockReset();
  vi.spyOn(console, "error").mockImplementation(() => {});
});

describe("recent destinations I/O", () => {
  it("reads the settings key", async () => {
    invokeMock.mockResolvedValue({ [RECENT_DESTINATIONS_KEY]: '["a","b"]' });
    expect(await loadRecentDestinations()).toEqual(["a", "b"]);
  });

  it("a failed read is an empty list, never a throw", async () => {
    invokeMock.mockRejectedValue(new Error("database is locked"));
    expect(await loadRecentDestinations()).toEqual([]);
  });

  it("records newest first over the stored list and writes it back", async () => {
    invokeMock.mockImplementation(async (cmd: string) =>
      cmd === "get_settings" ? { [RECENT_DESTINATIONS_KEY]: '["a","b"]' } : null,
    );
    expect(await rememberDestination("b")).toEqual(["b", "a"]);
    expect(invokeMock).toHaveBeenLastCalledWith("set_setting", {
      key: RECENT_DESTINATIONS_KEY,
      value: '["b","a"]',
    });
  });

  it("a failed write is logged and resolves (it never blocks a create)", async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "set_setting") throw new Error("disk full");
      return {};
    });
    await expect(rememberDestination("a")).resolves.toEqual(["a"]);
    expect(console.error).toHaveBeenCalled();
  });

  it("a failed read skips the write (a stored history it could not see is not overwritten)", async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "get_settings") throw new Error("database is locked");
      return null;
    });
    await expect(rememberDestination("a")).resolves.toEqual(["a"]);
    expect(invokeMock).not.toHaveBeenCalledWith("set_setting", expect.anything());
  });
});
