// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { findChange } from "../src/renderer/model/board-model.js";
import type { DecisionOutcome } from "../src/renderer/state/decision.js";
import { createTerminalViewers } from "../src/renderer/terminal/terminal-viewer.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { createFixtureTerminalSource } from "../src/renderer/transport/fixture/fixture-terminal.js";
import { ChangeDetailView } from "../src/renderer/ui/ChangeDetail.js";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
const NOW = Date.UTC(2026, 11, 21, 12, 0);

afterEach(() => vi.restoreAllMocks());

describe("an open change that keeps updating", () => {
  it("shows its decisions and its terminals once", () => {
    const errors = vi.spyOn(console, "error").mockImplementation(() => undefined);
    const controls = { decide: async (): Promise<DecisionOutcome> => ({ kind: "recorded" }), connected: true };
    const terminals = createTerminalViewers(createFixtureTerminalSource());
    const container = document.createElement("div");
    const root = createRoot(container);
    for (let update = 0; update < 5; update += 1) {
      const now = NOW + update * 60_000;
      const snapshot = demoSnapshot(now);
      const project = snapshot.projects.find((value) => value.tasks.some((task) => task.id === "task-refunds"))!;
      const change = findChange(snapshot, project.project.id, "task-refunds")!;
      act(() => root.render(createElement(ChangeDetailView, { change, now, decide: controls, terminals })));
      const headings = [...container.querySelectorAll("h3")].map((heading) => heading.textContent);
      expect(headings.filter((heading) => heading === "Decide by hand")).toHaveLength(1);
      expect(headings.filter((heading) => heading === "Terminals")).toHaveLength(1);
    }
    // React names siblings that share a key.
    expect(errors).not.toHaveBeenCalled();
    act(() => root.unmount());
  });
});
