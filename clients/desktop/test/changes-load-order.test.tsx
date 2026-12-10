// @vitest-environment jsdom

import { act, useSyncExternalStore } from "react";
import { webcrypto } from "node:crypto";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { TaskWorktreeChangeEntryDto } from "@termloop/contract/current";
import { FileEditor } from "../src/renderer/file-editor.js";
import type { LocalDiffResult, LocalPreImageResult } from "../src/renderer/changes-local-recovery.js";
import { ChangesOverlay, type ChangesOverlayProps } from "../src/renderer/ui/ChangesOverlay.js";
import { fakeMonaco } from "./monaco-fixture.js";

const fake = vi.hoisted(() => ({ current: undefined as ReturnType<typeof import("./monaco-fixture.js").fakeMonaco> | undefined }));
vi.mock("../src/renderer/monaco-editor.js", () => ({ get monaco() { return fake.current!.monaco; } }));

function entry(entryId: string, side: TaskWorktreeChangeEntryDto["side"] = "unstaged"): TaskWorktreeChangeEntryDto {
  return { entry_id: entryId, display_path: `src/${entryId}.ts`, original_display_path: null, path_encoding: "utf8", side, kind: "modified", render_state: "available" };
}

const patch = "--- a/a\n+++ b/a\n@@ -1,2 +1,2 @@\n-x\n+y\n line 2\n";

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => { resolve = done; });
  return { promise, resolve };
}

function props(overrides: Partial<ChangesOverlayProps>): ChangesOverlayProps {
  return {
    subject: { id: "task-1", title: "Load order", kind: "task", hasWorktree: true, hasBranch: true },
    initialSource: { kind: "local" },
    close: () => {},
    list: async () => ({ task_id: "task-1", observation_id: "local-1", worktree_generation: 1, entries: [entry("alpha", "staged"), entry("bravo", "staged"), entry("charlie", "staged")], truncated: false }),
    diff: async (taskId, observationId, entryId) => ({ task_id: taskId, observation_id: observationId, entry_id: entryId, state: "patch", patch }),
    preImage: async (taskId, observationId, entryId) => ({ task_id: taskId, observation_id: observationId, entry_id: entryId, state: "content", revision: "index", content: "x\nline 2\n" }),
    listCommits: async (taskId) => ({ task_id: taskId, observation_id: "commits-1", branch_id: "primary", branch_name: "feature/task", branch_role: "primary", held_by_task_id: null, base_ref: "main", base_oid: null, base_evidence: null, commits: [], truncated: false }),
    listCommitChanges: async () => { throw new Error("unused"); },
    commitDiff: async () => { throw new Error("unused"); },
    commitPreImage: async () => { throw new Error("unused"); },
    gitHostProjection: undefined,
    listPullRequestChanges: async () => { throw new Error("unused"); },
    pullRequestDiff: async () => { throw new Error("unused"); },
    agentSessions: [],
    sendReviewNotes: async () => undefined,
    ...overrides,
  };
}

describe("Changes load order", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    vi.stubGlobal("crypto", webcrypto);
    vi.stubGlobal("CSS", { escape: (value: string) => value });
    fake.current = fakeMonaco();
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  });
  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
    window.localStorage.clear();
    vi.unstubAllGlobals();
  });
  const settle = async () => { for (let i = 0; i < 6; i++) await act(async () => { await new Promise((done) => setTimeout(done, 0)); }); };

  it("reads the opened file before reading ahead or listing commits", async () => {
    const opened = deferred<LocalDiffResult>();
    const diff = vi.fn<ChangesOverlayProps["diff"]>(async (taskId, observationId, entryId) => entryId === "alpha"
      ? opened.promise
      : { task_id: taskId, observation_id: observationId, entry_id: entryId, state: "patch", patch });
    const listCommits = vi.fn(props({}).listCommits);
    await act(async () => root.render(<ChangesOverlay {...props({ diff, listCommits })} />));
    await settle();
    expect(diff.mock.calls.map((call) => call[2])).toEqual(["alpha"]);
    expect(listCommits).not.toHaveBeenCalled();

    await act(async () => opened.resolve({ task_id: "task-1", observation_id: "local-1", entry_id: "alpha", state: "patch", patch }));
    await settle();
    expect(listCommits).toHaveBeenCalledTimes(1);
    await vi.waitFor(() => expect(diff.mock.calls.map((call) => call[2]).sort()).toEqual(["alpha", "bravo", "charlie"]));
    await vi.waitFor(() => {
      const counts = [...container.querySelectorAll<HTMLElement>(".changes-file-entry .changes-file-meta")].map((node) => node.textContent);
      expect(counts).toEqual(["+1−1", "+1−1", "+1−1"]);
    });
  });

  it("opens the working-tree file while its pre-image is still being read", async () => {
    const preImage = deferred<LocalPreImageResult>();
    const read = vi.fn(async (path: string) => ({ path, state: "text" as const, content: "y\nline 2\n", version: "1".repeat(64) }));
    const editor = new FileEditor({ read, write: async (path) => ({ path, state: "written", version: "2".repeat(64) }) });
    function Harness() {
      const snapshot = useSyncExternalStore(editor.subscribe, editor.getSnapshot);
      return <ChangesOverlay {...props({
        subject: { id: "task-1", title: "Load order", kind: "task", hasWorktree: true, hasBranch: false },
        list: async () => ({ task_id: "task-1", observation_id: "local-1", worktree_generation: 1, entries: [entry("alpha")], truncated: false }),
        preImage: () => preImage.promise,
        editing: { editor, snapshot, readOnly: false },
      })} />;
    }
    await act(async () => root.render(<Harness />));
    await settle();
    expect(read).toHaveBeenCalledWith("src/alpha.ts");
    expect(fake.current!.state.diff).toBeUndefined();

    await act(async () => preImage.resolve({ task_id: "task-1", observation_id: "local-1", entry_id: "alpha", state: "content", revision: "index", content: "x\nline 2\n" }));
    await settle();
    expect(read).toHaveBeenCalledTimes(1);
    expect(fake.current!.state.diff?.original.model?.value).toBe("x\nline 2\n");
    expect(fake.current!.state.diff?.modified.model?.value).toBe("y\nline 2\n");
  });

  it("closes a file opened for a pre-image that is then refused", async () => {
    const read = vi.fn(async (path: string) => ({ path, state: "text" as const, content: "y\nline 2\n", version: "1".repeat(64) }));
    const editor = new FileEditor({ read, write: async (path) => ({ path, state: "written", version: "2".repeat(64) }) });
    function Harness() {
      const snapshot = useSyncExternalStore(editor.subscribe, editor.getSnapshot);
      return <ChangesOverlay {...props({
        subject: { id: "task-1", title: "Load order", kind: "task", hasWorktree: true, hasBranch: false },
        list: async () => ({ task_id: "task-1", observation_id: "local-1", worktree_generation: 1, entries: [entry("alpha")], truncated: false }),
        preImage: async (taskId, observationId, entryId) => ({ task_id: taskId, observation_id: observationId, entry_id: entryId, state: "truncated", revision: "index", content: null }),
        editing: { editor, snapshot, readOnly: false },
      })} />;
    }
    await act(async () => root.render(<Harness />));
    await settle();
    expect(container.querySelector(".changes-full-file-status")?.textContent).toMatch(/^Read-only here:/);
    expect(editor.tab("src/alpha.ts")).toBeUndefined();
  });
});
