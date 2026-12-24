import { beforeEach, describe, expect, it, vi } from "vitest";

const readKind = vi.hoisted(() => vi.fn());
vi.mock("../src/renderer/transport/desktop-api.js", () => ({ desktopApi: { terminalRendererKind: readKind } }));

async function loadRendererKind() {
  // The kind is module state, so each test needs a module that was never initialized.
  vi.resetModules();
  return import("../src/renderer/terminal/renderer-kind.js");
}

describe("terminal renderer kind", () => {
  beforeEach(() => {
    readKind.mockReset();
  });

  it("is xterm before init and does not ask the desktop API", async () => {
    const { terminalRendererKind } = await loadRendererKind();

    expect(terminalRendererKind()).toBe("xterm");
    expect(readKind).not.toHaveBeenCalled();
  });

  it.each(["xterm", "ghostty", "windows-terminal"] as const)("is %s after init when the desktop API reports it", async (kind) => {
    readKind.mockResolvedValue(kind);
    const { initTerminalRendererKind, terminalRendererKind } = await loadRendererKind();

    await initTerminalRendererKind();

    expect(terminalRendererKind()).toBe(kind);
    expect(readKind).toHaveBeenCalledOnce();
  });

  it("stays xterm until the desktop API answers", async () => {
    let answer!: (kind: "ghostty") => void;
    readKind.mockReturnValue(new Promise((resolve) => { answer = resolve; }));
    const { initTerminalRendererKind, terminalRendererKind } = await loadRendererKind();

    const initialized = initTerminalRendererKind();
    expect(terminalRendererKind()).toBe("xterm");

    answer("ghostty");
    await initialized;
    expect(terminalRendererKind()).toBe("ghostty");
  });

  it("resolves init and stays xterm when the desktop API fails", async () => {
    readKind.mockRejectedValue(new Error("unavailable"));
    const { initTerminalRendererKind, terminalRendererKind } = await loadRendererKind();

    await expect(initTerminalRendererKind()).resolves.toBeUndefined();

    expect(terminalRendererKind()).toBe("xterm");
  });

  it("falls back to xterm when a later init fails", async () => {
    readKind.mockResolvedValueOnce("ghostty").mockRejectedValueOnce(new Error("unavailable"));
    const { initTerminalRendererKind, terminalRendererKind } = await loadRendererKind();

    await initTerminalRendererKind();
    expect(terminalRendererKind()).toBe("ghostty");

    await initTerminalRendererKind();
    expect(terminalRendererKind()).toBe("xterm");
  });
});
