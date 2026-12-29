// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { useRailGroups } from "../src/renderer/ui/rail-groups.js";

type RailGroups = ReturnType<typeof useRailGroups>;

let root: Root;
beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  root = createRoot(document.createElement("div"));
});
afterEach(() => {
  act(() => root.unmount());
  delete (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT;
});

/// Renders the hook and exposes its latest value.
function renderRailGroups(): { current: RailGroups } {
  const result = { current: undefined as unknown as RailGroups };
  function Probe() { result.current = useRailGroups(); return null; }
  act(() => root.render(<Probe />));
  return result;
}

describe("Rail groups", () => {
  it("starts every group in the state the rail gives as its default", () => {
    const groups = renderRailGroups();
    expect(groups.current.collapsed("project", true)).toBe(true);
    expect(groups.current.collapsed("project", false)).toBe(false);
  });

  it("collapses a group that starts open and opens it again", () => {
    const groups = renderRailGroups();
    act(() => groups.current.toggle("project"));
    expect(groups.current.collapsed("project", false)).toBe(true);

    act(() => groups.current.toggle("project"));
    expect(groups.current.collapsed("project", false)).toBe(false);
  });

  it("opens a group that starts collapsed and collapses it again", () => {
    const groups = renderRailGroups();
    act(() => groups.current.toggle("plugin"));
    expect(groups.current.collapsed("plugin", true)).toBe(false);

    act(() => groups.current.toggle("plugin"));
    expect(groups.current.collapsed("plugin", true)).toBe(true);
  });

  it("toggles each group on its own", () => {
    const groups = renderRailGroups();
    act(() => groups.current.toggle("project"));
    expect(groups.current.collapsed("plugin", false)).toBe(false);

    act(() => groups.current.toggle("plugin"));
    act(() => groups.current.toggle("project"));
    expect(groups.current.collapsed("project", false)).toBe(false);
    expect(groups.current.collapsed("plugin", false)).toBe(true);
  });

  it("keeps a toggled group opposite to its default when the default changes", () => {
    const groups = renderRailGroups();
    act(() => groups.current.toggle("plugin"));
    expect(groups.current.collapsed("plugin", true)).toBe(false);
    expect(groups.current.collapsed("plugin", false)).toBe(true);
  });

  it("applies every toggle made before the next render", () => {
    const groups = renderRailGroups();
    act(() => {
      groups.current.toggle("project");
      groups.current.toggle("project");
      groups.current.toggle("plugin");
    });
    expect(groups.current.collapsed("project", false)).toBe(false);
    expect(groups.current.collapsed("plugin", false)).toBe(true);
  });
});
