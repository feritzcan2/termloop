// @vitest-environment jsdom

import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useSettingsLibrary } from "../src/renderer/ui/settings-library.js";

describe("settings library", () => {
  let container: HTMLDivElement;
  let root: Root;
  let library: ReturnType<typeof useSettingsLibrary<string>>;

  function Harness({ load, active }: { load: () => Promise<string>; active: boolean }) {
    library = useSettingsLibrary(load, active);
    return null;
  }

  async function render(load: () => Promise<string>, active: boolean) {
    await act(async () => root.render(createElement(Harness, { load, active })));
  }

  beforeEach(() => {
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
    delete (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT;
  });

  it("reports loading until the catalog arrives", async () => {
    let resolve!: (value: string) => void;
    const load = vi.fn(() => new Promise<string>((done) => { resolve = done; }));

    await render(load, true);
    expect(load).toHaveBeenCalledOnce();
    expect(library).toMatchObject({ value: undefined, error: undefined, loading: true });

    await act(async () => resolve("catalog"));
    expect(library).toMatchObject({ value: "catalog", error: undefined, loading: false });
    expect(load).toHaveBeenCalledOnce();
  });

  it("reports a failed load and clears the error when a reload succeeds", async () => {
    const load = vi.fn(async () => "catalog");
    load.mockRejectedValueOnce(new Error("Daemon unavailable"));

    await render(load, true);
    expect(library).toMatchObject({ value: undefined, error: "Daemon unavailable", loading: false });

    await act(async () => library.reload());
    expect(load).toHaveBeenCalledTimes(2);
    expect(library).toMatchObject({ value: "catalog", error: undefined, loading: false });
  });

  it("reports a rejection that is not an Error as text", async () => {
    await render(vi.fn().mockRejectedValue("offline"), true);
    expect(library).toMatchObject({ value: undefined, error: "offline", loading: false });
  });

  it("does not load while inactive, even on reload, and loads once activated", async () => {
    const load = vi.fn(async () => "catalog");

    await render(load, false);
    await act(async () => library.reload());
    expect(load).not.toHaveBeenCalled();
    expect(library).toMatchObject({ value: undefined, error: undefined, loading: false });

    await render(load, true);
    expect(load).toHaveBeenCalledOnce();
    expect(library).toMatchObject({ value: "catalog", error: undefined, loading: false });
  });
});
