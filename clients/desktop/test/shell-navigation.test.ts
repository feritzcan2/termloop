import { describe, expect, it, vi } from "vitest";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import {
  AssistantTerminalHost,
  assistantPageKeepsStageFor,
  assistantTerminalKeepsSurfaceMounted,
  dismissChangesBeforeNavigation,
  openImproverSession,
  openWorkspaceSession,
  sessionRecoveryMessage,
  sessionShowsRecoveryStrip,
  rightSidebarToggle,
  shellAssistantStageVisible,
  shellNativeOverlayOpen,
  shellTerminalOccluded,
  stagePageAfterProjectChange,
} from "../src/renderer/ui/Shell.js";
import { clampSidebarWidth } from "../src/renderer/sidebar-width.js";
import type { Session } from "../src/renderer/model.js";

describe("Shell navigation from the changes editor", () => {
  it("closes project-scoped settings pages when the Project changes", () => {
    expect(stagePageAfterProjectChange({ kind: "skill", id: "skill-a" })).toBeUndefined();
    expect(stagePageAfterProjectChange({ kind: "contextFile", id: "context-a" })).toBeUndefined();
    expect(stagePageAfterProjectChange({ kind: "workflow", id: "workflow-a" })).toBeUndefined();
    expect(stagePageAfterProjectChange({ kind: "taskSettings" })).toBeUndefined();
    expect(stagePageAfterProjectChange({ kind: "prompt", id: "runtime.steward.instructions" })).toBeUndefined();
    expect(stagePageAfterProjectChange({ kind: "prompt", id: "runtime.routine.a.instructions" })).toBeUndefined();
    expect(stagePageAfterProjectChange({ kind: "mcpTool", id: "tool-a" }))
      .toEqual({ kind: "mcpTool", id: "tool-a" });
    expect(stagePageAfterProjectChange({ kind: "prompt", id: "prompt-a" }))
      .toEqual({ kind: "prompt", id: "prompt-a" });
  });

  it("dismisses the editor before selecting an agent Session", () => {
    const events: string[] = [];
    const dismissChanges = vi.fn(() => events.push("dismiss"));
    const selectSession = vi.fn((sessionId: string) => events.push(`select:${sessionId}`));

    dismissChangesBeforeNavigation(dismissChanges, selectSession, "agent-session-1");

    expect(events).toEqual(["dismiss", "select:agent-session-1"]);
    expect(dismissChanges).toHaveBeenCalledOnce();
    expect(selectSession).toHaveBeenCalledWith("agent-session-1");
  });

  it("dismisses Steward details before opening an agent terminal", () => {
    const events: string[] = [];

    openWorkspaceSession(
      () => events.push("dismiss-changes"),
      () => events.push("dismiss-assistant"),
      (sessionId) => events.push(`select:${sessionId}`),
      "agent-session-1",
    );

    expect(events).toEqual([
      "dismiss-changes",
      "dismiss-assistant",
      "select:agent-session-1",
    ]);
  });

  it("keeps an assistant page open when Workspace selects its already-visible Agent", () => {
    const events: string[] = [];

    openWorkspaceSession(
      () => events.push("dismiss-changes"),
      () => events.push("dismiss-assistant"),
      (sessionId) => events.push(`select:${sessionId}`),
      "builder-session",
      true,
    );

    expect(events).toEqual([
      "dismiss-changes",
      "select:builder-session",
    ]);
  });

  it("dismisses a Steward page for an already-selected Task agent so a Playbook Task click opens it", () => {
    const sessionWith = (id: string, templateRef: string | null) =>
      ({ id, kind: "Agent", process: { template_ref: templateRef } } as unknown as Session);
    const taskAgent = sessionWith("task-agent", null);
    const steward = sessionWith("steward-executor", "builtin.steward.executor");
    const builder = sessionWith("builder-session", "builtin.builder.playbook");
    const chat = { kind: "steward", initialView: "chat" } as const;

    // The Task's agent was selected before the Steward chat covered the stage:
    // opening it again must replace the page, or the click shows nothing.
    expect(assistantPageKeepsStageFor(chat, "task-agent", taskAgent, "builder-session")).toBe(false);
    const events: string[] = [];
    openWorkspaceSession(
      () => events.push("dismiss-changes"),
      () => events.push("dismiss-assistant"),
      (sessionId) => events.push(`select:${sessionId}`),
      "task-agent",
      assistantPageKeepsStageFor(chat, "task-agent", taskAgent, "builder-session"),
    );
    expect(events).toEqual(["dismiss-changes", "dismiss-assistant", "select:task-agent"]);

    // Sessions the page shows itself keep it.
    expect(assistantPageKeepsStageFor(chat, "steward-executor", steward, "builder-session")).toBe(true);
    expect(assistantPageKeepsStageFor({ kind: "steward", initialView: "builder" }, "builder-session", builder, "builder-session")).toBe(true);
    // Not selected yet, no page, or an unknown Session: nothing to keep.
    expect(assistantPageKeepsStageFor(chat, "task-agent", steward, "builder-session")).toBe(false);
    expect(assistantPageKeepsStageFor(undefined, "steward-executor", steward, "builder-session")).toBe(false);
    expect(assistantPageKeepsStageFor(chat, "task-agent", undefined, "builder-session")).toBe(false);
  });

  it("dismisses step settings when its improver terminal is explicitly opened", () => {
    const events: string[] = [];

    openImproverSession(
      () => events.push("dismiss-changes"),
      () => events.push("dismiss-step-settings"),
      (sessionId) => events.push(`select:${sessionId}`),
      "routine-improver",
    );

    expect(events).toEqual([
      "dismiss-changes",
      "dismiss-step-settings",
      "select:routine-improver",
    ]);
  });

  it("shows assistant pages only while the right sidebar shows Steward so other views reveal the selected terminal", () => {
    const selection = { kind: "steward", initialView: "builder" } as const;
    expect(shellAssistantStageVisible("steward", selection)).toBe(true);
    expect(shellAssistantStageVisible("files", selection)).toBe(false);
    expect(shellAssistantStageVisible("sourceControl", selection)).toBe(false);
    expect(shellAssistantStageVisible(undefined, selection)).toBe(false);
    expect(shellAssistantStageVisible("steward", undefined)).toBe(false);
  });

  it("opens the Steward rail without changing the stage until an assistant is picked", () => {
    expect(rightSidebarToggle({ open: false, view: "files" }, "steward")).toEqual({ update: { open: true, view: "steward" }, clearAssistant: true });
    expect(rightSidebarToggle({ open: true, view: "sourceControl" }, "steward")).toEqual({ update: { open: true, view: "steward" }, clearAssistant: true });
    expect(rightSidebarToggle({ open: true, view: "steward" }, "steward")).toEqual({ update: { open: false }, clearAssistant: false });
    expect(rightSidebarToggle({ open: true, view: "steward" }, "files")).toEqual({ update: { open: true, view: "files" }, clearAssistant: false });
  });

  it("reveals the clicked view over a docked Task detail instead of closing it", () => {
    expect(rightSidebarToggle({ open: true, view: "files" }, "files", true)).toEqual({ update: { open: true, view: "files" }, clearAssistant: false });
    expect(rightSidebarToggle({ open: false, view: "files" }, "steward", true)).toEqual({ update: { open: true, view: "steward" }, clearAssistant: true });
  });
});

describe("Shell Session recovery", () => {
  const failedAgent = {
    id: "failed-agent",
    kind: "Agent",
    lifecycle_state: "resumeFailed",
    resume_failure_reason: "startupTimedOut",
    process: { agent_id: "claude" },
  } as Session;

  it("shows the projected resume failure over the preserved Agent terminal", () => {
    expect(sessionShowsRecoveryStrip(failedAgent)).toBe(true);
    expect(sessionRecoveryMessage(failedAgent))
      .toBe("The provider did not become ready before the bounded timeout.");
  });

  it("does not cover a running Agent terminal with recovery UI", () => {
    expect(sessionShowsRecoveryStrip({
      ...failedAgent,
      lifecycle_state: "running",
      resume_failure_reason: null,
    })).toBe(false);
  });

  it("offers provider-history repair inside Steward and Worker terminal hosts", () => {
    const markup = renderToStaticMarkup(createElement(AssistantTerminalHost, {
      sessionId: failedAgent.id,
      session: {
        ...failedAgent,
        resume_failure_reason: "providerHistoryDamaged",
        retryable: false,
      },
      bindTerminalHost: () => undefined,
      resumeSession: async () => undefined,
      repairProviderHistory: () => undefined,
    }));

    expect(markup).toContain("data-session-recovery-state=\"resumeFailed\"");
    expect(markup).toContain("Repair history");
    expect(markup).toContain("provider conversation history is damaged");
    expect(assistantTerminalKeepsSurfaceMounted({
      ...failedAgent,
      resume_failure_reason: "providerHistoryDamaged",
    })).toBe(false);
  });

  it("offers Retry inside Steward and Worker terminal hosts for retryable failures", () => {
    const markup = renderToStaticMarkup(createElement(AssistantTerminalHost, {
      sessionId: failedAgent.id,
      session: { ...failedAgent, retryable: true },
      bindTerminalHost: () => undefined,
      resumeSession: async () => undefined,
      repairProviderHistory: () => undefined,
    }));

    expect(markup).toContain(">Retry</button>");
    expect(markup).not.toContain("Repair history");
  });

  it("remounts the persistent assistant terminal after recovery starts", () => {
    expect(assistantTerminalKeepsSurfaceMounted({
      ...failedAgent,
      lifecycle_state: "resuming",
      resume_failure_reason: null,
    })).toBe(true);
    expect(assistantTerminalKeepsSurfaceMounted({
      ...failedAgent,
      lifecycle_state: "running",
      resume_failure_reason: null,
    })).toBe(true);
  });
});

describe("Shell sidebar sizing", () => {
  it("re-clamps a previously wide sidebar when the window becomes narrow", () => {
    expect(clampSidebarWidth(480, 840)).toBe(480);
    expect(clampSidebarWidth(480, 472)).toBe(190);
  });

  it("occludes native terminals for the complete Session drag", () => {
    expect(shellTerminalOccluded(false, false)).toBe(false);
    expect(shellTerminalOccluded(false, true)).toBe(true);
    expect(shellTerminalOccluded(true, false)).toBe(true);
    expect(shellTerminalOccluded(false, false, true)).toBe(true);
    expect(shellTerminalOccluded(false, false, false, true)).toBe(true);
  });

  it("makes the native child window interactive for Project relocation confirmation", () => {
    expect(shellNativeOverlayOpen({
      projectDialog: false,
      projectMenu: false,
      editProject: false,
      deleteProject: false,
      renameSession: false,
      commandPalette: false,
      shortcutSettings: false,
      quickAction: false,
      runEditor: false,
      sessionMenu: false,
      taskRelocation: false,
      projectRelocation: true,
      providerHistoryRepair: false,
      taskRail: false,
    })).toBe(true);
  });

  it.each(["providerHistoryRepair", "workflowClose"] as const)("makes the native overlay interactive for %s", (surface) => {
    expect(shellNativeOverlayOpen({
      projectDialog: false,
      projectMenu: false,
      editProject: false,
      deleteProject: false,
      renameSession: false,
      commandPalette: false,
      shortcutSettings: false,
      quickAction: false,
      runEditor: false,
      sessionMenu: false,
      taskRelocation: false,
      projectRelocation: false,
      providerHistoryRepair: false,
      [surface]: true,
      taskRail: false,
    })).toBe(true);
    expect(shellNativeOverlayOpen({
      projectDialog: false,
      projectMenu: false,
      editProject: false,
      deleteProject: false,
      renameSession: false,
      commandPalette: false,
      shortcutSettings: false,
      quickAction: false,
      runEditor: false,
      sessionMenu: false,
      taskRelocation: false,
      projectRelocation: false,
      providerHistoryRepair: false,
      taskRail: false,
    })).toBe(false);
  });
});
