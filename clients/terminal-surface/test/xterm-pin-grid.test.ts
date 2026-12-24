import { afterEach, describe, expect, it, vi } from "vitest";

const pane = { rows: 30, cols: 100 };
let terminal: { rows: number; cols: number; resize(cols: number, rows: number): void };

vi.mock("@xterm/xterm", () => ({
  Terminal: class {
    rows = 24;
    cols = 80;
    #listeners: Array<(size: { rows: number; cols: number }) => void> = [];
    constructor() { terminal = this; }
    loadAddon = vi.fn();
    attachCustomKeyEventHandler = vi.fn();
    attachCustomWheelEventHandler = vi.fn();
    onData = vi.fn();
    onResize(listener: (size: { rows: number; cols: number }) => void) { this.#listeners.push(listener); }
    parser = { registerOscHandler: vi.fn() };
    resize(cols: number, rows: number) {
      if (cols === this.cols && rows === this.rows) return;
      this.cols = cols;
      this.rows = rows;
      for (const listener of this.#listeners) listener({ rows, cols });
    }
  },
}));
vi.mock("@xterm/addon-fit", () => ({ FitAddon: class { fit() { terminal.resize(pane.cols, pane.rows); } } }));
vi.mock("@xterm/addon-webgl", () => ({ WebglAddon: class {} }));

afterEach(() => {
  vi.unstubAllGlobals();
  vi.resetModules();
});

async function createSurface() {
  vi.stubGlobal("document", {
    createElement: () => ({ addEventListener: vi.fn(), isConnected: true, clientWidth: 800, clientHeight: 600 }),
  });
  const { XtermSurface } = await import("../src/renderer/terminal/xterm/xterm-surface.js");
  const onResize = vi.fn();
  return { surface: new XtermSurface(vi.fn(), onResize, vi.fn()), onResize };
}

describe("xterm pinned grid", () => {
  it("renders at the pinned grid without reporting it as the pane's size", async () => {
    const { surface, onResize } = await createSurface();
    surface.pinGrid({ rows: 40, cols: 120 });
    expect([terminal.rows, terminal.cols]).toEqual([40, 120]);
    expect(onResize).not.toHaveBeenCalled();

    surface.pinGrid(undefined);
    expect([terminal.rows, terminal.cols]).toEqual([30, 100]);
    expect(onResize).toHaveBeenCalledTimes(1);
    expect(onResize).toHaveBeenLastCalledWith(30, 100);
  });

  it("reports the pane grid on release even when it matches the pinned one", async () => {
    const { surface, onResize } = await createSurface();
    surface.pinGrid({ rows: 30, cols: 100 });
    surface.pinGrid(undefined);
    expect(onResize).toHaveBeenCalledTimes(1);
    expect(onResize).toHaveBeenLastCalledWith(30, 100);
  });
});
