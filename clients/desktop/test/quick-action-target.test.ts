// @vitest-environment jsdom

import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { rememberQuickActionRun } from "../src/renderer/quick-action-memory.js";
import { QuickActionComposer } from "../src/renderer/ui/QuickActionComposer.js";
import { matchesQuickActionProjectShortcut } from "../src/renderer/ui/QuickActionProjectPicker.js";
import { fullAgentCapability } from "./agent-capability-fixture.js";

const NUCLEUS = { id: "project-nucleus", name: "Nucleus", folder_path: "/tmp/nucleus" };
const TERMLOOP = { id: "project-termloop", name: "TermLoop", folder_path: "/tmp/termloop" };

const composerProps = (selectedProject: typeof NUCLEUS | undefined) => ({
  projects: [NUCLEUS, TERMLOOP],
  selectedProject,
  capabilities: [fullAgentCapability("codex")],
  profiles: [],
  pasteImage: vi.fn(),
  restoreImage: vi.fn(),
  discardImage: vi.fn(),
  preview: vi.fn(),
  launch: vi.fn(),
  close: vi.fn(),
});

const runTarget = (container: HTMLElement) =>
  container.querySelector<HTMLSelectElement>('select[aria-label="Run in Project"]')?.value;

describe("Quick Action run target", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    window.localStorage.clear();
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
    vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => {
      callback(0);
      return 1;
    });
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
    vi.unstubAllGlobals();
    delete (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT;
  });

  it("targets the selected Project even after a run in another Project", async () => {
    rememberQuickActionRun(TERMLOOP.id, "codex", { model: "default", permission: "default", reasoning: "default" });

    await act(async () => root.render(createElement(QuickActionComposer, composerProps(NUCLEUS))));

    expect(runTarget(container)).toBe(NUCLEUS.id);
    expect(container.querySelector<HTMLElement>(".quick-action-project")?.title).toContain(NUCLEUS.folder_path);
  });

  it("falls back to the last run Project when no Project is selected", async () => {
    rememberQuickActionRun(TERMLOOP.id, "codex", { model: "default", permission: "default", reasoning: "default" });

    await act(async () => root.render(createElement(QuickActionComposer, composerProps(undefined))));

    expect(runTarget(container)).toBe(TERMLOOP.id);
  });

  it("targets a Task worktree of the selected Project in Worktree mode", async () => {
    vi.useFakeTimers();
    const task = (id: string, projectId: string, worktree: string | null) => ({
      id, project_id: projectId, title: `Task ${id}`, branch: { repository_root: "/repo", name: `feature/${id}` },
      worktree: worktree ? { path: worktree } : null, archived_at_epoch_ms: null,
    });
    const preview = vi.fn().mockReturnValue(new Promise(() => undefined));
    const props = {
      ...composerProps(NUCLEUS),
      preview,
      tasks: [task("a", NUCLEUS.id, "/tmp/wt-a"), task("b", NUCLEUS.id, null), task("c", TERMLOOP.id, "/tmp/wt-c")],
    };

    await act(async () => root.render(createElement(QuickActionComposer, props as never)));
    const worktreeButton = [...container.querySelectorAll("button")].find((button) => button.textContent === "Worktree")!;
    expect(worktreeButton.disabled).toBe(false);
    await act(async () => worktreeButton.click());

    const choices = container.querySelector<HTMLSelectElement>('select[aria-label="Task worktree"]')!;
    expect([...choices.options].map((option) => option.value)).toEqual(["a"]);
    expect(container.querySelector<HTMLElement>(".quick-action-project")?.title).toContain("/tmp/wt-a");

    const textarea = container.querySelector<HTMLTextAreaElement>("#quick-action-prompt")!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(textarea, "do it");
      textarea.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => { vi.advanceTimersByTime(200); });
    expect(preview).toHaveBeenLastCalledWith(NUCLEUS.id, "codex", expect.any(String), expect.any(String), expect.any(String), expect.any(String), "do it", [], undefined, "a", undefined);
    vi.useRealTimers();
  });

  it("shows the Project as a chip and asks to check it when opened over every Project", async () => {
    await act(async () => root.render(createElement(QuickActionComposer, { ...composerProps(NUCLEUS), confirmProject: true })));

    const chip = container.querySelector<HTMLElement>(".quick-action-project")!;
    expect(chip.querySelector("strong")?.textContent).toBe(NUCLEUS.name);
    expect(chip.dataset.quickActionProjectConfirm).toBe("true");
    // Only the name: no folder, connection, or shortcut text competing for its width.
    expect(chip.querySelector("svg.project-avatar path")).not.toBeNull();
    expect(chip.textContent).toBe(`${NUCLEUS.name}${NUCLEUS.name}${TERMLOOP.name}`);

    const select = container.querySelector<HTMLSelectElement>('select[aria-label="Run in Project"]')!;
    await act(async () => {
      select.value = TERMLOOP.id;
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });

    expect(runTarget(container)).toBe(TERMLOOP.id);
    expect(chip.querySelector("strong")?.textContent).toBe(TERMLOOP.name);
    expect(chip.dataset.quickActionProjectConfirm).toBeUndefined();
  });

  it("does not ask to check the Project when opened from one Project", async () => {
    await act(async () => root.render(createElement(QuickActionComposer, composerProps(NUCLEUS))));

    expect(container.querySelector<HTMLElement>(".quick-action-project")!.dataset.quickActionProjectConfirm).toBeUndefined();
  });

  it("focuses the Project picker on the platform's Project shortcut", async () => {
    await act(async () => root.render(createElement(QuickActionComposer, composerProps(NUCLEUS))));
    const select = container.querySelector<HTMLSelectElement>('select[aria-label="Run in Project"]')!;
    const showPicker = vi.fn();
    Object.defineProperty(select, "showPicker", { value: showPicker, configurable: true });
    const textarea = container.querySelector<HTMLTextAreaElement>("#quick-action-prompt")!;
    const mac = /mac os x|macintosh/iu.test(navigator.userAgent);

    await act(async () => {
      textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "p", code: "KeyP", metaKey: mac, ctrlKey: !mac, bubbles: true }));
    });

    expect(document.activeElement).toBe(select);
    expect(showPicker).toHaveBeenCalledOnce();
  });

  it("matches only the bare primary-modifier P as the Project shortcut", () => {
    const key = (overrides: Partial<{ metaKey: boolean; ctrlKey: boolean; altKey: boolean; shiftKey: boolean }>) => ({
      key: "p", code: "KeyP", metaKey: false, ctrlKey: false, altKey: false, shiftKey: false, ...overrides,
    });
    expect(matchesQuickActionProjectShortcut(key({ metaKey: true }), "mac")).toBe(true);
    expect(matchesQuickActionProjectShortcut(key({ ctrlKey: true }), "mac")).toBe(false);
    expect(matchesQuickActionProjectShortcut(key({ metaKey: true, shiftKey: true }), "mac")).toBe(false);
    expect(matchesQuickActionProjectShortcut(key({ ctrlKey: true }), "windows")).toBe(true);
    expect(matchesQuickActionProjectShortcut(key({ metaKey: true }), "linux")).toBe(false);
  });

  it("loads Task worktrees of a Project chosen other than the selected one", async () => {
    const task = (id: string, projectId: string, worktree: string | null) => ({
      id, project_id: projectId, title: `Task ${id}`, branch: { repository_root: "/repo", name: `feature/${id}` },
      worktree: worktree ? { path: worktree } : null, archived_at_epoch_ms: null,
    });
    let resolveTasks!: (tasks: unknown[]) => void;
    const loadTasks = vi.fn(() => new Promise<unknown[]>((resolve) => { resolveTasks = resolve; }));
    const props = { ...composerProps(NUCLEUS), tasks: [task("a", NUCLEUS.id, "/tmp/wt-a")], loadTasks };

    await act(async () => root.render(createElement(QuickActionComposer, props as never)));
    expect(loadTasks).not.toHaveBeenCalled();

    const select = container.querySelector<HTMLSelectElement>('select[aria-label="Run in Project"]')!;
    await act(async () => {
      select.value = TERMLOOP.id;
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    const worktreeButton = [...container.querySelectorAll("button")].find((button) => button.textContent === "Worktree")!;
    await act(async () => worktreeButton.click());

    expect(loadTasks).toHaveBeenCalledWith(TERMLOOP.id);
    expect(container.querySelector(".quick-action-worktree-empty")?.textContent).toBe("Loading Task worktrees…");

    await act(async () => resolveTasks([task("c", TERMLOOP.id, "/tmp/wt-c")]));

    const choices = container.querySelector<HTMLSelectElement>('select[aria-label="Task worktree"]')!;
    expect([...choices.options].map((option) => option.value)).toEqual(["c"]);
  });

});
