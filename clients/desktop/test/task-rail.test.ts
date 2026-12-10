// @vitest-environment jsdom

import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { AgentStatus, BranchCommitSummary, GitHostProjection, RunConfiguration, RunRuntime, Session, Task, WorkflowExecution } from "../src/renderer/model.js";
import { TaskMetaLine, TaskRail, askToHelpersForSources, taskAttachedSessionIds, taskAgentToOpen, taskRelocationDropEnabled, taskSessions, withoutPlaybookEvaluators, type TaskRailProps } from "../src/renderer/ui/TaskRail.js";
import { readTaskCollapsed, writeTaskCollapsed } from "../src/renderer/task-collapse-memory.js";
import type { TaskProvisionWorktreeParams } from "@termloop/contract/current";
import { fullAgentCapability, launchOnlyGeminiCapability, resumableOpenCodeCapability } from "./agent-capability-fixture.js";
import { workflowConfiguration } from "./workflow-fixture.js";
import { restoreTerminalFocusAfterOverlay } from "../src/renderer/composition/native-overlay-window.js";

beforeEach(() => window.localStorage.clear());

function launchableTask(): Task {
  return {
    id: "task-1",
    project_id: "project-1",
    title: "Compact launchers",
    brief: null,
    jira_url: null,
    archived_at_epoch_ms: null,
    status: "open",
    branch: { repository_root: "/repository", name: "feature/launchers" },
    worktree: { path: "/repository/.worktrees/launchers" },
    worktree_generation: 1,
    worktree_health: {
      observation_sequence: 1,
      observed_at_epoch_ms: 1,
      path_state: "present",
      registration_state: "matching",
      head_state: "matching",
      launch_ready: true,
      checked_out_branch: "feature/launchers",
      change_count: 0,
      tracked_state: "clean",
      staged_state: "clean",
      untracked_state: "absent",
      ignored_state: "absent",
      submodule_state: "absent",
      worktree_lock_state: "absent",
      index_lock_state: "absent",
      upstream_state: "inSync",
      summary: "healthy",
    },
    rank: 0,
    created_at_epoch_ms: 1,
    updated_at_epoch_ms: 1,
  };
}

/// `exactOptionalPropertyTypes` forbids setting the optional worktree fields to
/// undefined, so an unprovisioned Task omits them entirely.
function worktreeLessTask(): Task {
  const { worktree_generation: _generation, worktree_health: _health, ...rest } = launchableTask();
  return { ...rest, worktree: null };
}

function mergedProjection(task: Task): GitHostProjection {
  return {
    usage: "displayOnly",
    task_id: task.id,
    branch_name: task.branch?.name ?? null,
    repository_provider: "github",
    repository_host: "github.com",
    repository_owner: "termloop",
    repository_project: null,
    repository_name: "termloop-next",
    quality: "matches",
    freshness: "fresh",
    reason: null,
    matches: [{
      provider: "github",
      host: "github.com",
      repository_owner: "termloop",
      repository_project: null,
      repository_name: "termloop-next",
      number: 42,
      title: "Ship compact launchers",
      url: "https://github.com/termloop/termloop-next/pull/42",
      state: "merged",
      merge_commit_oid: "a".repeat(40),
      base_branch: "main",
      head_branch: "feature/launchers",
      head_repository_owner: "termloop",
      head_repository_project: null,
      head_repository_name: "termloop-next",
      check_rollup: "passing",
      check_rollup_source: "githubStatusCheckRollup",
      review_signal: "approved",
      review_signal_source: "githubReviewDecision",
      merge_conflict: "unknown",
      merge_conflict_source: "githubMergeable",
      activity_at_epoch_ms: 1,
      activity_at_source: "githubUpdatedAt",
    }],
    truncated: false,
    candidate_truncated: false,
    freshness_generation: 1,
    last_success_observed_at_epoch_ms: 1,
    last_attempt_observed_at_epoch_ms: 1,
  };
}

function agentSession(id: string): Session {
  return {
    id,
    project_id: "project-1",
    name: id,
    kind: "Agent",
    process: {
      program: "codex",
      args: [],
      cwd: "/repository/.worktrees/launchers",
      agent_id: "codex",
      template_ref: "builtin.agent.interactive",
      template_version: 1,
    },
    lifecycle_state: "running",
    runtime_epoch: 1,
    archived_at_epoch_ms: null,
    ask_to_source_session_id: null,
    run_configuration_id: null,
    retryable: false,
    closable: false,
    forkable: false,
    resume_failure_reason: null,
  };
}

function runConfiguration(): RunConfiguration {
  return {
    id: "run-dev",
    projectId: "project-1",
    name: "Web dev server",
    kind: "devServer",
    command: "pnpm dev",
    workingDirectory: ".",
    env: [],
    setupCommand: "pnpm install",
    setupPolicy: "oncePerWorktree",
    urlAutoDetect: true,
    fallbackUrls: ["http://localhost:5173"],
    autoOpenFirstUrl: true,
    generation: 1,
    updatedAtEpochMs: 1,
  };
}

function runSession(lifecycleState: Session["lifecycle_state"] = "running"): Session {
  return {
    ...agentSession("run-session"),
    name: "Web dev server",
    kind: "Terminal",
    lifecycle_state: lifecycleState,
    run_configuration_id: "run-dev",
    process: {
      program: "/bin/zsh",
      args: ["-lc", "pnpm dev"],
      cwd: "/repository/.worktrees/launchers",
      agent_id: null,
      template_ref: null,
      template_version: null,
    },
  };
}

function runRuntime(exitCode: number | null = null): RunRuntime {
  return {
    sessionId: "run-session",
    taskId: "task-1",
    configurationId: "run-dev",
    urls: ["http://localhost:5173"],
    exitCode,
  };
}

function agentStatus(sessionId: string, status: AgentStatus["status"]): AgentStatus {
  return { sessionId, status, source: "appServer", observedAtEpochMs: 1 };
}

function workflowExecution(coordinatorSessionId: string, participantSessionId: string): WorkflowExecution {
  return {
    id: "workflow-execution-1",
    projectId: "project-1",
    taskId: "task-1",
    workflowId: "workflow-1",
    workflowGeneration: 1,
    workflowName: "Discuss, build, review",
    goal: "Keep workflow-owned agents together.",
    coordinatorSessionId,
    currentStepIndex: 1,
    reviewCycle: 1,
    maxReviewCycles: 2,
    phase: "awaitingCoordinator",
    status: "running",
    steps: [
      { id: "discuss", kind: "discuss", title: "Challenge the approach", instructions: "Discuss.", agentId: "claude", reuseStepId: null, profileRef: null, model: "default", permission: "bypassPermissions", reasoning: "default" },
      { id: "implement", kind: "implement", title: "Implement", instructions: "Build.", agentId: null, reuseStepId: null, profileRef: null, model: null, permission: null, reasoning: null },
      { id: "review", kind: "review", title: "Independent review", instructions: "Review.", agentId: "claude", reuseStepId: "discuss", profileRef: null, model: null, permission: null, reasoning: null },
    ],
    participants: [
      { stepId: "discuss", sessionId: participantSessionId },
      { stepId: "review", sessionId: participantSessionId },
    ],
    activeReviewStepIds: [],
    pendingReviewStepIds: [],
    completionOutcome: null,
    stepResults: [{
      stepId: "discuss",
      reviewCycle: 1,
      outcome: "completed",
      summary: "Use one readable workflow card with its participants nested inside.",
      completedAtEpochMs: 2,
    }],
    startedAtEpochMs: 1,
    updatedAtEpochMs: 2,
  };
}

type RailOptions = { task?: Task; tasks?: readonly Task[]; gitHostProjection?: GitHostProjection; branchCommitSummary?: BranchCommitSummary; runConfigurations?: readonly RunConfiguration[]; runRuntimes?: readonly RunRuntime[]; workflowExecutions?: readonly WorkflowExecution[]; sessions?: readonly Session[]; agentGroups?: readonly import("../src/layout/model.js").AgentGroupLayout[]; statuses?: readonly AgentStatus[]; reviewReadySessionIds?: ReadonlySet<string>; selectedSessionId?: string; deleting?: boolean; archivedTaskCount?: number; nowEpochMs?: number; openTaskChanges?: TaskRailProps["openTaskChanges"]; openTaskDetail?(taskId: string): void; detailTaskId?: string; closeTaskAndWorktree?: TaskRailProps["closeTaskAndWorktree"] };

function railProps(options: RailOptions = {}): TaskRailProps {
  const unused = async (): Promise<never> => { throw new Error("unused test callback"); };
  const task = options.task ?? launchableTask();
  return {
    projectId: "project-1",
    projectFolder: "/repository",
    tasks: options.tasks ?? [task],
    gitHostProjections: options.gitHostProjection ? [options.gitHostProjection] : [],
    branchCommitSummaries: options.branchCommitSummary ? [options.branchCommitSummary] : [],
    runConfigurations: options.runConfigurations ?? [],
    workflowConfigurations: [],
    workflowExecutions: options.workflowExecutions ?? [],
    agentProfiles: [],
    runRuntimes: options.runRuntimes ?? [],
    runStateRevision: 0,
    runImprovement: { start: unused },
    setupRunImprovement: () => {},
    sessionsById: new Map((options.sessions ?? []).map((session) => [session.id, session])),
    agentGroups: options.agentGroups,
    statusesById: new Map((options.statuses ?? []).map((status) => [status.sessionId, status])),
    reviewReadySessionIds: options.reviewReadySessionIds ?? new Set(),
    selectedSessionId: options.selectedSessionId,
    visibleSessionIds: new Set(),
    menuSessionId: undefined,
    deletingTaskIds: options.deleting ? new Set([task.id]) : new Set(),
    selectSession: () => {},
    openSessionMenu: () => {},
    dismissSession: () => {},
    resumeSession: () => {},
    disabled: false,
    createTask: unused,
    updateTask: unused,
    updateTaskDeveloperNotes: unused,
    bindTaskBranch: unused,
    listProjectLocalBranches: unused,
    provisionTaskWorktree: unused,
    dismissTaskWorktreeProvisioning: unused,
    inspectTaskWorktreeCleanup: unused,
    openTaskChanges: options.openTaskChanges ?? (() => {}),
    openTaskDetail: options.openTaskDetail ?? (() => {}),
    detailTaskId: options.detailTaskId,
    agentCapabilities: [
      fullAgentCapability("claude", { version: null }),
      fullAgentCapability("codex", { version: null }),
      launchOnlyGeminiCapability(),
      resumableOpenCodeCapability(),
    ],
    launchTaskTerminal: unused,
    launchTaskAgent: unused,
    launchTaskWorkflow: unused,
    openWorkflowEditor: () => {},
    saveRunConfiguration: unused,
    deleteRunConfiguration: unused,
    cancelWorkflowExecution: unused,
    launchTaskRun: unused,
    inspectTaskWorktreeRepair: unused,
    repairTaskWorktree: unused,
    dismissTaskWorktreeRepair: unused,
    setTaskClosed: async () => {},
    archivedTaskCount: options.archivedTaskCount ?? 0,
    closeTaskAndWorktree: options.closeTaskAndWorktree ?? unused,
    openExternal: async () => {},
    overlayVisibilityChanged: () => {},
    overlayContainer: undefined,
    nowEpochMs: options.nowEpochMs ?? 100,
  };
}

function renderRail(options: RailOptions = {}): string {
  return renderToStaticMarkup(createElement(TaskRail, railProps(options)));
}

describe("Task agent to open", () => {
  const agent = (id: string, overrides: Partial<Session> = {}): Session => ({
    id,
    project_id: "project-1",
    name: id,
    kind: "Agent",
    lifecycle_state: "exited",
    runtime_epoch: 1,
    archived_at_epoch_ms: null,
    resume_failure_reason: null,
    retryable: false,
    closable: false,
    forkable: false,
    ask_to_source_session_id: null,
    run_configuration_id: null,
    process: { program: "codex", args: [], cwd: "/repository/.worktrees/done", agent_id: "codex", template_ref: null, template_version: null },
    ...overrides,
  } as Session);

  it("opens a live agent before any stopped one", () => {
    const live = agent("live", { lifecycle_state: "running" });
    expect(taskAgentToOpen([live, agent("stopped")])?.id).toBe("live");
  });

  it("reopens a closed Task's last own stopped agent, never an archived one or a helper", () => {
    const own = agent("own");
    const helper = agent("helper", { ask_to_source_session_id: "own" });
    const archived = agent("archived", { archived_at_epoch_ms: 1 });
    expect(taskAgentToOpen([own, helper, archived])?.id).toBe("own");
    expect(taskAgentToOpen([helper, archived])).toBeUndefined();
  });
});

describe("Task rail native overlay", () => {
  it("keeps a tall Task menu inside the viewport", async () => {
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    const originalBoundingRect = HTMLElement.prototype.getBoundingClientRect;
    HTMLElement.prototype.getBoundingClientRect = function getBoundingClientRect() {
      if (this.classList.contains("task-context-menu")) {
        return { x: 0, y: 0, left: 0, top: 0, right: 222, bottom: 360, width: 222, height: 360, toJSON: () => ({}) };
      }
      if (this.getAttribute("aria-label") === "More actions for Compact launchers") {
        return { x: 980, y: 708, left: 980, top: 708, right: 1010, bottom: 740, width: 30, height: 32, toJSON: () => ({}) };
      }
      return originalBoundingRect.call(this);
    };
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

    await act(async () => root.render(createElement(TaskRail, railProps())));
    await act(async () => container.querySelector<HTMLButtonElement>("[aria-label='More actions for Compact launchers']")?.click());

    const menu = container.querySelector<HTMLElement>(".task-context-menu")!;
    expect(menu.style.left).toBe("794px");
    expect(menu.style.top).toBe("400px");

    HTMLElement.prototype.getBoundingClientRect = originalBoundingRect;
    await act(async () => root.unmount());
    container.remove();
    delete (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT;
  });

  it("keeps the Task menu and its dialogs above Ghostty in the overlay window", async () => {
    const container = document.createElement("div");
    const overlayContainer = document.createElement("div");
    document.body.append(container);
    document.body.append(overlayContainer);
    const root = createRoot(container);
    const overlayVisibilityChanged = vi.fn();
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    await act(async () => root.render(createElement(TaskRail, {
      ...railProps(),
      overlayVisibilityChanged,
      overlayContainer,
    })));

    await act(async () => container.querySelector<HTMLButtonElement>("[aria-label='More actions for Compact launchers']")?.click());
    expect(container.querySelector(".task-context-menu")).toBeNull();
    expect(overlayContainer.querySelector(".task-context-menu")).not.toBeNull();
    expect(overlayVisibilityChanged).toHaveBeenLastCalledWith(true);

    const menuItems = [...overlayContainer.querySelectorAll<HTMLButtonElement>("button[role='menuitem']")];
    expect(menuItems.some((button) => button.textContent?.includes("Archive Task"))).toBe(false);
    const edit = menuItems.find((button) => button.textContent?.includes("Edit Task"));
    await act(async () => edit?.click());
    expect(container.querySelector("[aria-labelledby='task-dialog-title']")).toBeNull();
    expect(overlayContainer.querySelector("[aria-labelledby='task-dialog-title']")).not.toBeNull();
    expect(overlayVisibilityChanged).toHaveBeenLastCalledWith(true);

    await act(async () => overlayContainer.querySelector<HTMLButtonElement>(".dialog-backdrop")?.click());
    expect(overlayVisibilityChanged).toHaveBeenLastCalledWith(false);
    await act(async () => root.unmount());
    container.remove();
    overlayContainer.remove();
    delete (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT;
  });
});

describe("Task rail agent attention", () => {
  it("orders live Agents like All Active Agents while keeping non-Agent slots stable", () => {
    const olderIdle = agentSession("older-idle");
    const terminal = { ...agentSession("terminal"), kind: "Terminal" as const };
    const working = agentSession("working");
    const review = agentSession("review");
    const recentIdle = agentSession("recent-idle");
    const interrupted = agentSession("interrupted");
    const waiting = agentSession("waiting");
    const sessions = [olderIdle, terminal, working, review, recentIdle, interrupted, waiting];
    const statuses = [
      { ...agentStatus(olderIdle.id, "idle"), observedAtEpochMs: 10 },
      agentStatus(working.id, "working"),
      agentStatus(review.id, "idle"),
      { ...agentStatus(recentIdle.id, "idle"), observedAtEpochMs: 20 },
      agentStatus(interrupted.id, "interrupted"),
      agentStatus(waiting.id, "awaitingInput"),
    ];
    const markup = renderRail({ sessions, statuses, reviewReadySessionIds: new Set([review.id]) });

    expect([...markup.matchAll(/data-session-id="([^"]+)"/gu)].map((match) => match[1]))
      .toEqual([waiting.id, terminal.id, review.id, interrupted.id, working.id, recentIdle.id, olderIdle.id]);
  });

  it("orders older Task Agent groups last without an age divider row", () => {
    const nowEpochMs = 1_000_000;
    const olderIdle = agentSession("older-idle");
    const recentWorking = agentSession("recent-working");
    const markup = renderRail({
      sessions: [olderIdle, recentWorking],
      statuses: [
        { ...agentStatus(olderIdle.id, "idle"), observedAtEpochMs: nowEpochMs - 600_001 },
        { ...agentStatus(recentWorking.id, "working"), observedAtEpochMs: nowEpochMs - 600_000 },
      ],
      nowEpochMs,
    });

    expect(markup.indexOf('data-session-id="recent-working"'))
      .toBeLessThan(markup.indexOf('data-session-id="older-idle"'));
    /// The "10m+ ago" separator belongs to All Active Agents. Inside a Task the
    /// agents already read from the row's own dots, so the rail never rents
    /// that vocabulary back.
    expect(markup).not.toContain("active-agent-age-divider");
    expect(markup).not.toContain("10m+ ago");
  });

  it("uses durable plan activity to order same-state Task Agents after restart", () => {
    const older = agentSession("older-working");
    const recent = agentSession("recent-working");
    const plannedStatus = (session: Session, updatedAtEpochMs: number): AgentStatus => ({
      ...agentStatus(session.id, "working"),
      observedAtEpochMs: 0,
      plan: {
        source: "codexAppServer",
        explanation: null,
        steps: [],
        updatedAtEpochMs,
      },
    });
    const markup = renderRail({
      sessions: [older, recent],
      statuses: [plannedStatus(older, 100), plannedStatus(recent, 200)],
    });

    expect(markup.indexOf('data-session-id="recent-working"'))
      .toBeLessThan(markup.indexOf('data-session-id="older-working"'));
  });

  it("renders peer Agent groups inside their Task without changing Task attachment", () => {
    const first = agentSession("group-first");
    const second = agentSession("group-second");
    const markup = renderRail({
      sessions: [first, second],
      statuses: [agentStatus(first.id, "working"), agentStatus(second.id, "idle")],
      agentGroups: [{ sessionIds: [first.id, second.id], name: "Task crew" }],
    });

    expect(markup).toContain('aria-label="Task crew, Agent group with 2 agents"');
    expect(markup).toContain('data-agent-group="manual"');
    expect(markup).toContain('>Task crew</button>');
    expect(markup).toContain('data-session-drop-target="group-first"');
    expect(markup).toContain('data-session-drop-target="group-second"');
    expect(markup.indexOf('data-session-id="group-first"')).toBeLessThan(markup.indexOf('data-session-id="group-second"'));
  });

  it("exposes the whole open Task group as one Session relocation drop target", () => {
    expect(renderRail()).toContain('data-session-drop-target="task-1"');
    expect(renderRail({ task: { ...launchableTask(), status: "closed" } }))
      .not.toContain("data-session-drop-target");
  });

  it("never offers a Session's own Task as a relocation drop target", () => {
    const task = launchableTask();
    const attached = agentSession("attached-agent");
    const loose = agentSession("loose-agent");
    loose.process = { ...loose.process, cwd: "/repository" };
    const sessionsById = new Map([[attached.id, attached], [loose.id, loose]]);
    expect(taskRelocationDropEnabled(task, sessionsById, false, attached)).toBe(false);
    expect(taskRelocationDropEnabled(task, sessionsById, false, loose)).toBe(true);
    expect(taskRelocationDropEnabled(task, sessionsById, false, undefined)).toBe(false);
    expect(taskRelocationDropEnabled({ ...task, status: "closed" }, sessionsById, false, loose)).toBe(false);
    expect(taskRelocationDropEnabled(task, sessionsById, true, loose)).toBe(false);
  });

  it("makes an ordinary Task Agent draggable toward Active Agents", () => {
    const session = agentSession("move-out-agent");
    const markup = renderRail({ sessions: [session] });
    expect(markup).toContain('aria-label="Move move-out-agent"');
    expect(markup).toContain('class="session-row task-session with-drag-handle"');
    expect(markup).toContain("session-drag-handle");
    expect(markup).toContain('data-session-id="move-out-agent"');
    expect(markup.match(/aria-roledescription="draggable"/gu)).toHaveLength(2);
  });

  it("keeps agent detail out of a collapsed Task and on its expanded Session row", () => {
    const working = agentSession("working-agent");
    const collapsedTask = { ...launchableTask(), status: "closed" as const };
    const collapsed = renderRail({
      task: collapsedTask,
      sessions: [working],
      statuses: [agentStatus(working.id, "working")],
    });
    const expanded = renderRail({
      sessions: [working],
      statuses: [agentStatus(working.id, "working")],
    });

    expect(collapsed).not.toContain("row-rail");
    expect(collapsed).not.toContain("task-agent-summary");
    expect(expanded).toContain('class="row-rail working"');
    expect(expanded).toContain("task-children");
  });

  it("keeps structured todo progress in the Agent row and details in its tooltip", () => {
    const working = agentSession("planning-agent");
    const status: AgentStatus = {
      ...agentStatus(working.id, "working"),
      plan: {
        source: "codexAppServer",
        explanation: "Keep the rollout exact.",
        steps: [
          { text: "Inspect the flow", status: "completed" },
          { text: "Render the current plan", status: "inProgress" },
          { text: "Run focused tests", status: "pending" },
        ],
        updatedAtEpochMs: 2,
      },
    };
    const markup = renderRail({ sessions: [working], statuses: [status] });

    expect(markup).toContain('class="agent-todo-count"');
    expect(markup).toContain('class="agent-todo-progress">1/3</span>');
    expect(markup).toContain('class="agent-todo-dismiss-glyph" aria-hidden="true">×</span>');
    expect(markup).toContain('class="agent-todo-tooltip" role="tooltip"');
    expect(markup).toContain("Inspect the flow");
    expect(markup).toContain("Render the current plan");
    expect(markup).toContain("Run focused tests");
    expect(markup).not.toContain("Keep the rollout exact.");
    expect(markup).not.toContain("<details");

    const done: AgentStatus = {
      ...status,
      plan: { ...status.plan!, steps: status.plan!.steps.map((step) => ({ ...step, status: "completed" as const })) },
    };
    expect(renderRail({ sessions: [working], statuses: [done] })).toContain('class="agent-todo-count done"');
    expect(renderRail({ sessions: [working], statuses: [done] })).toContain('class="agent-todo-progress">3/3</span>');
    expect(renderRail({ sessions: [working], statuses: [done], selectedSessionId: working.id })).toContain('class="agent-todo-count done"');
  });

  it("drops the plan the moment its Session is no longer live", () => {
    const stopped: Session = { ...agentSession("stopped-agent"), lifecycle_state: "resumeFailed", closable: true };
    const status: AgentStatus = {
      ...agentStatus(stopped.id, "working"),
      plan: {
        source: "codexAppServer",
        explanation: null,
        steps: [{ text: "Never shown", status: "pending" }],
        updatedAtEpochMs: 2,
      },
    };
    expect(renderRail({ sessions: [stopped], statuses: [status] })).not.toContain("agent-todo-count");
  });
});

describe("Task rail row anatomy", () => {
  it("moves an active workflow above ordinary Sessions and nests its exact Agent Sessions inside it", () => {
    const coordinator = { ...agentSession("workflow-coordinator"), name: "Discuss, build, review" };
    const claude = agentSession("workflow-claude");
    const participant = {
      ...claude,
      process: { ...claude.process, agent_id: "claude" },
      ask_to_source_session_id: coordinator.id,
    };
    const ordinary = agentSession("ordinary-agent");
    const markup = renderRail({
      sessions: [coordinator, participant, ordinary],
      statuses: [
        agentStatus(coordinator.id, "working"),
        agentStatus(participant.id, "idle"),
        agentStatus(ordinary.id, "working"),
      ],
      workflowExecutions: [workflowExecution(coordinator.id, participant.id)],
    });

    expect(markup).toContain('data-workflow-session-id="workflow-coordinator"');
    expect(markup).toContain('data-workflow-session-id="workflow-claude"');
    expect(markup).not.toContain("Open Coordinator");
    expect(markup).toContain('aria-label="Open Challenge the approach · Claude · Idle · Decision"');
    expect(markup.match(/data-workflow-session-id="workflow-coordinator"/gu)).toHaveLength(1);
    expect(markup).not.toContain("workflow-participant-session");
    expect(markup).not.toContain('data-session-id="workflow-coordinator"');
    expect(markup).not.toContain('data-session-id="workflow-claude"');
    expect(markup).toContain('data-session-id="ordinary-agent"');
    expect(markup.indexOf('aria-label="Discuss, build, review workflow progress"'))
      .toBeLessThan(markup.indexOf('data-session-id="ordinary-agent"'));
  });

  it("surfaces live workflow activity above Task metadata even after automation finishes", () => {
    const coordinator = agentSession("workflow-lead");
    const run = { ...workflowExecution(coordinator.id, "reviewer"), status: "completed" as const, phase: "completed" as const, completionOutcome: "reviewLimitReached" as const };
    const markup = renderRail({ sessions: [coordinator], statuses: [agentStatus(coordinator.id, "working")], workflowExecutions: [run] });
    expect(markup).toContain("Codex · Working");
    expect(markup).toContain("<small>Lead agent</small>");
    expect(markup).not.toContain("Workflow · Discuss, build, review");
    expect(markup).toContain("Automation finished; agent is still active.");
    expect(markup).toContain('class="workflow-execution-state">Review limit reached');
    expect(markup.indexOf('class="task-workflow-activity"')).toBeLessThan(markup.indexOf('class="task-meta"'));
    expect(markup).not.toContain('class="workflow-execution-state">Completed');
  });

  it("names the lead agent's current step instead of repeating the workflow name", () => {
    const lead = agentSession("workflow-lead");
    const markup = renderRail({ sessions: [lead], statuses: [agentStatus(lead.id, "working")], workflowExecutions: [workflowExecution(lead.id, "reviewer")] });
    expect(markup).toContain("<small>Implement · step 2 of 3</small>");
  });

  it.each([
    [true, "feature/NUC-7", false],
    [false, "feature/NUC-7", true],
    [true, "feature/launchers", true],
  ])("drops the meta-line branch only when the headline already shows the same key (headline %s, %s)", (headline, branch, shown) => {
    const task = { ...launchableTask(), jira_url: "https://example.atlassian.net/browse/NUC-7", branch: { repository_root: "/repository", name: branch } };
    const markup = renderToStaticMarkup(createElement(TaskMetaLine, {
      task, stage: { id: "ready", tone: "idle", flag: undefined, summary: "Ready", note: undefined } as never,
      divergence: undefined, changeCount: undefined, branchChanges: undefined, integration: undefined,
      openChanges: vi.fn(), openIntegration: undefined, openIssue: vi.fn(), issueInHeadline: headline, compactBranch: true,
    }));
    expect(markup.includes("task-meta-branch")).toBe(shown);
  });

  it("reports the pointed and clicked Task so the Playbook can highlight it", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const task = launchableTask();
    const props = { ...railProps({ task }), taskHovered: vi.fn(), taskClicked: vi.fn() };
    const container = document.createElement("div"); document.body.append(container);
    const root = createRoot(container);
    try {
      await act(async () => root.render(createElement(TaskRail, props)));
      const card = container.querySelector<HTMLElement>('.task-group')!;
      await act(async () => card.dispatchEvent(new MouseEvent("mouseover", { bubbles: true, relatedTarget: document.body })));
      expect(props.taskHovered).toHaveBeenLastCalledWith(task.id);
      await act(async () => card.dispatchEvent(new MouseEvent("mouseout", { bubbles: true, relatedTarget: document.body })));
      expect(props.taskHovered).toHaveBeenLastCalledWith(undefined);
      await act(async () => card.click());
      expect(props.taskClicked).toHaveBeenCalledExactlyOnceWith(task.id);
    } finally { await act(async () => root.unmount()); container.remove(); }
  });

  it("marks the Task pointed at on the Playbook as pointed at", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const task = launchableTask();
    const container = document.createElement("div"); document.body.append(container);
    const root = createRoot(container);
    try {
      await act(async () => root.render(createElement(TaskRail, { ...railProps({ task }), hoveredElsewhereTaskId: task.id })));
      expect(container.querySelector(".task-group")?.classList.contains("hovered-elsewhere")).toBe(true);
      await act(async () => root.render(createElement(TaskRail, { ...railProps({ task }), hoveredElsewhereTaskId: undefined })));
      expect(container.querySelector(".task-group")?.classList.contains("hovered-elsewhere")).toBe(false);
    } finally { await act(async () => root.unmount()); container.remove(); }
  });

  it("reveals a Task asked for by the Playbook: grows it, scrolls to it, and opens its agent, or its detail when it has none", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    writeTaskCollapsed("project-1", "task-1", true);
    const scrollIntoView = vi.fn();
    const original = HTMLElement.prototype.scrollIntoView;
    HTMLElement.prototype.scrollIntoView = scrollIntoView;
    const openTaskDetail = vi.fn();
    const selectSession = vi.fn();
    const taskClicked = vi.fn();
    const container = document.createElement("div"); document.body.append(container);
    const root = createRoot(container);
    const render = (revealRequest: { taskId: string; nonce: number } | undefined, sessions: ReturnType<typeof agentSession>[] = []) => root.render(createElement(TaskRail, {
      ...railProps({ openTaskDetail, sessions, statuses: sessions.map((session) => agentStatus(session.id, "working")) }),
      selectSession,
      taskClicked,
      revealRequest,
    }));
    try {
      await act(async () => render(undefined));
      await act(async () => render({ taskId: "task-1", nonce: 1 }));
      await act(async () => new Promise((resolve) => requestAnimationFrame(() => resolve(undefined))));
      expect(container.querySelector(".task-children")).not.toBeNull();
      expect(scrollIntoView).toHaveBeenCalledTimes(1);
      expect(taskClicked).toHaveBeenCalledExactlyOnceWith("task-1");
      expect(selectSession).not.toHaveBeenCalled();
      /// No agent left to open, so the click still lands somewhere.
      expect(openTaskDetail).toHaveBeenCalledExactlyOnceWith("task-1");

      const agent = agentSession("live-agent");
      await act(async () => render({ taskId: "task-1", nonce: 2 }, [agent]));
      expect(selectSession).toHaveBeenCalledExactlyOnceWith(agent.id);
      /// Re-rendering the same request does not repeat it.
      await act(async () => render({ taskId: "task-1", nonce: 2 }, [agent]));
      expect(selectSession).toHaveBeenCalledTimes(1);
      expect(openTaskDetail).toHaveBeenCalledTimes(1);
    } finally {
      HTMLElement.prototype.scrollIntoView = original;
      await act(async () => root.unmount()); container.remove();
    }
  });

  it("reveals and marks a Task when only the Playbook's request changes, with every other prop unchanged", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const original = HTMLElement.prototype.scrollIntoView;
    HTMLElement.prototype.scrollIntoView = vi.fn();
    const selectSession = vi.fn();
    const agent = agentSession("live-agent");
    /// One props object: the card's own facts keep their identity, as they do
    /// in the app while no agent status or Session changes.
    const base = { ...railProps({ sessions: [agent], statuses: [agentStatus(agent.id, "idle")] }), selectSession };
    const container = document.createElement("div"); document.body.append(container);
    const root = createRoot(container);
    const render = (extra: Partial<TaskRailProps>) => root.render(createElement(TaskRail, { ...base, ...extra }));
    try {
      await act(async () => render({}));
      await act(async () => render({ hoveredElsewhereTaskId: "task-1" }));
      expect(container.querySelector(".task-group")?.classList.contains("hovered-elsewhere")).toBe(true);
      await act(async () => render({ revealRequest: { taskId: "task-1", nonce: 1 } }));
      expect(selectSession).toHaveBeenCalledExactlyOnceWith(agent.id);
    } finally {
      HTMLElement.prototype.scrollIntoView = original;
      await act(async () => root.unmount()); container.remove();
    }
  });

  it("reveals a Task whose agent stopped by opening that agent's terminal", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const original = HTMLElement.prototype.scrollIntoView;
    HTMLElement.prototype.scrollIntoView = vi.fn();
    const selectSession = vi.fn();
    const openTaskDetail = vi.fn();
    const archived = { ...agentSession("archived-agent"), lifecycle_state: "exited" as const, archived_at_epoch_ms: 1 };
    const stopped = { ...agentSession("stopped-agent"), lifecycle_state: "exited" as const };
    const container = document.createElement("div"); document.body.append(container);
    const root = createRoot(container);
    try {
      await act(async () => root.render(createElement(TaskRail, {
        ...railProps({ openTaskDetail, sessions: [stopped, archived] }),
        selectSession,
        revealRequest: { taskId: "task-1", nonce: 1 },
      })));
      expect(selectSession).toHaveBeenCalledExactlyOnceWith(stopped.id);
      expect(openTaskDetail).not.toHaveBeenCalled();
    } finally {
      HTMLElement.prototype.scrollIntoView = original;
      await act(async () => root.unmount()); container.remove();
    }
  });

  it("clears an active filter that hides the revealed Task", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const original = HTMLElement.prototype.scrollIntoView;
    HTMLElement.prototype.scrollIntoView = vi.fn();
    const tasks: Task[] = ["Alpha", "Beta", "Gamma", "Delta"].map((title, index) => ({ ...launchableTask(), id: `task-${index}`, title }));
    const selectSession = vi.fn();
    const container = document.createElement("div"); document.body.append(container);
    const root = createRoot(container);
    const render = (revealRequest: { taskId: string; nonce: number } | undefined) => root.render(createElement(TaskRail, {
      ...railProps({ tasks }),
      selectSession,
      revealRequest,
    }));
    try {
      await act(async () => render(undefined));
      await act(async () => typeInto(container.querySelector<HTMLInputElement>('[aria-label="Filter active Tasks"]')!, "alpha"));
      expect(container.querySelectorAll(".task-board .task-group")).toHaveLength(1);
      await act(async () => render({ taskId: "task-2", nonce: 1 }));
      expect(container.querySelector<HTMLInputElement>('[aria-label="Filter active Tasks"]')!.value).toBe("");
      expect(container.querySelectorAll(".task-board .task-group")).toHaveLength(4);
    } finally {
      HTMLElement.prototype.scrollIntoView = original;
      await act(async () => root.unmount()); container.remove();
    }
  });

  it("reports a handled reveal so a remounted card never replays it", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const original = HTMLElement.prototype.scrollIntoView;
    HTMLElement.prototype.scrollIntoView = vi.fn();
    const selectSession = vi.fn();
    const agent = agentSession("live-agent");
    let request: { taskId: string; nonce: number } | undefined = { taskId: "task-1", nonce: 1 };
    const revealHandled = vi.fn((nonce: number) => { if (request?.nonce === nonce) request = undefined; });
    const container = document.createElement("div"); document.body.append(container);
    let root = createRoot(container);
    const render = () => root.render(createElement(TaskRail, {
      ...railProps({ sessions: [agent], statuses: [agentStatus(agent.id, "working")] }),
      selectSession,
      revealRequest: request,
      revealHandled,
    }));
    try {
      await act(async () => render());
      await act(async () => new Promise((resolve) => requestAnimationFrame(() => resolve(undefined))));
      expect(selectSession).toHaveBeenCalledExactlyOnceWith(agent.id);
      expect(HTMLElement.prototype.scrollIntoView).toHaveBeenCalledTimes(1);
      expect(revealHandled).toHaveBeenCalledExactlyOnceWith(1);
      await act(async () => render());
      /// The card mounts again (the rail came back, or the Task moved section)
      /// while the user works elsewhere; the old click must not steal focus.
      await act(async () => root.unmount());
      root = createRoot(container);
      await act(async () => render());
      expect(selectSession).toHaveBeenCalledTimes(1);
    } finally {
      HTMLElement.prototype.scrollIntoView = original;
      await act(async () => root.unmount()); container.remove();
    }
  });

  it("keeps activity visible on a folded Task, opens the exact agent, and clears it when work stops", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const session = agentSession("workflow-lead");
    const props = { ...railProps({ sessions: [session], statuses: [agentStatus(session.id, "working")], workflowExecutions: [workflowExecution(session.id, "reviewer")] }), selectSession: vi.fn() };
    const container = document.createElement("div"); document.body.append(container);
    const root = createRoot(container);
    try {
      await act(async () => root.render(createElement(TaskRail, props)));
      await act(async () => container.querySelector<HTMLButtonElement>('.task-toggle')!.click());
      expect(container.querySelector('.task-toggle')?.getAttribute("aria-expanded")).toBe("false");
      expect(container.querySelector('.workflow-sidebar-progress')).toBeNull();
      const activity = container.querySelector<HTMLButtonElement>('.task-workflow-active-agent')!;
      expect(activity.textContent).toContain("Codex · Working");
      await act(async () => activity.click());
      expect(props.selectSession).toHaveBeenCalledExactlyOnceWith(session.id);
      expect(container.querySelector('.task-toggle')?.getAttribute("aria-expanded")).toBe("false");
      await act(async () => root.render(createElement(TaskRail, { ...props, statusesById: new Map([[session.id, agentStatus(session.id, "idle")]]) })));
      expect(container.querySelector('.task-workflow-activity')).toBeNull();
    } finally { await act(async () => root.unmount()); container.remove(); }
  });

  it("counts exact workflow members once and excludes unrelated agents in the same checkout", () => {
    const lead = agentSession("lead");
    const reviewer = { ...agentSession("reviewer"), process: { ...agentSession("reviewer").process, agent_id: "claude" } };
    const outsider = agentSession("outside");
    const run = workflowExecution(lead.id, reviewer.id);
    const markup = renderRail({ sessions: [lead, reviewer, outsider], statuses: [lead, reviewer, outsider].map((session) => agentStatus(session.id, "working")), workflowExecutions: [{ ...run, participants: [...run.participants, ...run.participants] }] });
    expect(markup).toContain("2 workflow agents active");
    expect(markup.match(/class="task-workflow-active-agent"/gu)).toHaveLength(2);
    expect(markup).toContain("Claude · Working");
  });

  it.each(["exited", "archived", "otherProject", "idle", "missing", "otherTask"])("does not advertise %s workflow activity from stale or unrelated projections", (scenario) => {
    let session = agentSession("lead");
    if (scenario === "exited") session = { ...session, lifecycle_state: "exited" };
    if (scenario === "archived") session = { ...session, archived_at_epoch_ms: 3 };
    if (scenario === "otherProject") session = { ...session, project_id: "other" };
    const run = workflowExecution(session.id, "reviewer");
    const markup = renderRail({ sessions: scenario === "missing" ? [] : [session], statuses: [agentStatus(session.id, scenario === "idle" ? "idle" : "working")], workflowExecutions: [{ ...run, taskId: scenario === "otherTask" ? "other-task" : run.taskId }] });
    expect(markup).not.toContain('class="task-workflow-activity"');
  });

  it("names compaction explicitly instead of claiming the agent is implementing", () => {
    const session = agentSession("lead");
    const markup = renderRail({ sessions: [session], statuses: [agentStatus(session.id, "compacting")], workflowExecutions: [workflowExecution(session.id, "reviewer")] });
    expect(markup).toContain("Codex · Compacting");
    expect(markup).not.toContain("Codex · Working");
  });

  it("offers an idle run as a launcher chip in the Task's Start row, not a card", () => {
    const markup = renderRail({ runConfigurations: [runConfiguration()] });
    expect(markup).toContain('class="run-chip"');
    expect(markup).toContain("Web dev server");
    expect(markup).toContain("Run Web dev server in Compact launchers");
    // The command belongs to the chip's tooltip, and the run never draws a
    // second status block beside the Session that represents it.
    expect(markup).toContain("Dev server · pnpm dev");
    expect(markup).not.toContain("run-profile-card");
    expect(markup).not.toContain(">Setup + run</button>");
  });

  it("leaves the Start row to real launchers: no bare add icon in any Task", () => {
    expect(renderRail()).not.toContain("run-chip");
    // Every chip in the row is a run button, so nothing here only opens a form.
    expect(renderRail({ runConfigurations: [runConfiguration()] })).not.toContain("Add a run configuration");
    // The Start row itself stays: terminals and agents are still launchable.
    expect(renderRail()).toContain('class="task-launch"');
  });

  it("represents a live run by its Session row plus URLs and restart, never a second chip", () => {
    const markup = renderRail({
      runConfigurations: [runConfiguration()],
      runRuntimes: [runRuntime()],
      sessions: [runSession()],
    });

    expect(markup).not.toContain("run-chip-start");
    expect(markup).toContain('class="run-line"');
    expect(markup).toContain("localhost:5173");
    expect(markup).toContain("Open http://localhost:5173 in the browser");
    expect(markup).toContain("Restart this run");
    // Stopping the process is reachable from the run's own controls, not only
    // from the Session row's close.
    expect(markup).toContain("Stop this run");
    expect(markup).toContain('class="run-controls"');
    // A run Session reads as a service, not as an Agent terminal: its own badge
    // instead of a presence dot, a named category, and the command it runs in
    // place of the shell and the folder.
    expect(markup).toContain("session-item terminal run");
    expect(markup).toContain('class="run-badge"');
    expect(markup).toContain('class="row-run-kind"');
    expect(markup).toContain('class="row-run-command"');
    expect(markup).toContain(">pnpm dev</code>");
    expect(markup).not.toContain(">zsh</span>");
    expect(markup).not.toContain('class="live-dot"');
  });

  it("states a failing exit code under the run Session that produced it", () => {
    const markup = renderRail({
      runConfigurations: [runConfiguration()],
      runRuntimes: [runRuntime(143)],
      sessions: [runSession("exited")],
    });

    expect(markup).toContain("exit 143");
    // Nothing to open or restart once the process is gone.
    expect(markup).not.toContain("localhost:5173");
    expect(markup).not.toContain("Restart this run");
    // The launcher comes back, because starting it again is now the only action.
    expect(markup).toContain("Run Web dev server in Compact launchers");
  });

  it("does not resurrect a run line after its Session was explicitly closed", () => {
    const markup = renderRail({
      runConfigurations: [runConfiguration()],
      runRuntimes: [runRuntime(143)],
    });

    expect(markup).not.toContain('class="run-line"');
    expect(markup).not.toContain("exit 143");
    expect(markup).not.toContain("localhost:5173");
    expect(markup).toContain('class="run-chip"');
  });

  it("renders the issue key as a real action and keeps the full worktree path reachable", () => {
    const markup = renderRail({
      task: {
        ...launchableTask(),
        jira_url: "https://example.atlassian.net/browse/UKIE-697",
        worktree: {
          path: "/Users/example/Projects/termloop-ukie-697-automation-expired-list-for-season-ticket-worktree",
        },
      },
    });
    expect(markup).toContain('class="task-signal issue"');
    expect(markup).toContain("Open Jira UKIE-697 in browser");
    /// The card leads with the key; the meta line keeps only the link.
    expect(markup).toContain('<span class="task-card-key linked" data-issue-link="" title="Open UKIE-697 in browser">UKIE-697</span>');
    expect(markup).toContain(">Jira ↗</button>");
    expect(markup).not.toContain(">UKIE-697</button>");
    /// The folder no longer spends meta-line width; the full path rides the
    /// branch token's tooltip instead.
    expect(markup).not.toContain("task-leaf");
    expect(markup).toContain("Worktree /Users/example/Projects/termloop-ukie-697-automation-expired-list-for-season-ticket-worktree");

    /// A title that already carries the issue key gives the key to the
    /// identity line and keeps only the rest as the title.
    const titled = renderRail({
      task: {
        ...launchableTask(),
        title: "UKIE-697: Expired list automation",
        jira_url: "https://example.atlassian.net/browse/UKIE-697",
      },
    });
    expect(titled).toContain('<span class="task-card-key linked" data-issue-link="" title="Open UKIE-697 in browser">UKIE-697</span>');
    expect(titled).toContain('<strong class="task-title">Expired list automation</strong>');
  });

  it("opens the Jira issue from the card key instead of the Task", async () => {
    const openExternal = vi.fn(async () => {});
    const openTaskDetail = vi.fn();
    const task = { ...launchableTask(), jira_url: "https://example.atlassian.net/browse/UKIE-697" };
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    await act(async () => root.render(createElement(TaskRail, { ...railProps({ tasks: [task], openTaskDetail }), openExternal })));
    await act(async () => container.querySelector<HTMLElement>(".task-card-key")!.click());
    expect(openExternal).toHaveBeenCalledExactlyOnceWith("https://example.atlassian.net/browse/UKIE-697");
    expect(openTaskDetail).not.toHaveBeenCalled();
    await act(async () => root.unmount());
    container.remove();
  });

  it("splits a scope tag off the title, flattens Jira markup, and shows the branch leaf", () => {
    const markup = renderRail({
      task: {
        ...launchableTask(),
        title: "[Users service] Replace regex filter",
        brief: "{{UserRepository.SearchUsers}} filters on *Name* using h2. regex",
      },
    });
    expect(markup).toContain('<span class="task-card-scope" title="Users service">Users service</span>');
    expect(markup).toContain('<strong class="task-title">Replace regex filter</strong>');
    expect(markup).toContain('<small class="task-focus-brief">UserRepository.SearchUsers filters on Name using h2. regex</small>');
    expect(markup).toContain(">launchers</small>");
    expect(markup).toContain('title="Task branch feature/launchers');
  });

  it("names a merged Task Done and tints the card edge", () => {
    const task = launchableTask();
    const markup = renderRail({
      task,
      branchCommitSummary: {
        task_id: task.id,
        count: 2,
        base_ref: "refs/heads/main",
        not_in_base: { count: 0, base_ref: "refs/heads/main", freshness: "fresh", reason: null },
        freshness: "fresh",
        reason: null,
      },
    });
    expect(markup).toContain('data-status-tone="done"');
    expect(markup).toContain('data-tone="done"');
    expect(markup).toContain(">Done</span>");
  });

  it("hides an empty developer-notes checklist behind the card's hover action", async () => {
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    await act(async () => root.render(createElement(TaskRail, railProps({ tasks: [launchableTask()] }))));
    expect(container.querySelector(".task-developer-notes")).toBeNull();
    await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Add a developer note to Compact launchers"]')!.click());
    expect(container.querySelector('[aria-label="New developer note for Compact launchers"]')).not.toBeNull();
    await act(async () => root.unmount());
    container.remove();
  });

  it("filters a crowded active board by key, title, or branch", async () => {
    const tasks: Task[] = ["Alpha", "Beta", "Gamma", "Delta"].map((title, index) => ({
      ...launchableTask(),
      id: `task-${index}`,
      title,
      jira_url: `https://example.atlassian.net/browse/NUC-${index + 10}`,
    }));
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    await act(async () => root.render(createElement(TaskRail, railProps({ tasks }))));
    const search = container.querySelector<HTMLInputElement>('[aria-label="Filter active Tasks"]')!;
    expect(search).not.toBeNull();
    await act(async () => typeInto(search, "nuc-12"));
    expect(container.querySelectorAll(".task-board .task-group")).toHaveLength(1);
    expect(container.querySelector(".task-board .task-title")?.textContent).toBe("Gamma");
    expect(container.querySelector(".task-board-count")?.textContent).toBe("4");
    await act(async () => typeInto(search, "nothing-here"));
    expect(container.textContent).toContain("No active Tasks match.");
    await act(async () => root.unmount());
    container.remove();
  });

  it("labels the launcher group instead of leaving three bare glyphs", () => {
    const markup = renderRail();
    expect(markup).toContain('class="task-launch" role="group" aria-label="Start a new Session in Compact launchers"');
    expect(markup).toContain('class="task-launch-label" aria-hidden="true">Start<');
    expect(markup).toContain('class="task-launch-icon" title="New Terminal"');
    expect(markup).toContain('class="task-launch-icon agent-claude" title="New Claude Session"');
    expect(markup).toContain('class="task-launch-icon agent-codex" title="New Codex Session"');
    expect(markup).toContain('class="task-launch-icon agent-gemini" title="New Gemini CLI Session (launch only)"');
    expect(markup).toContain('class="task-launch-icon agent-opencode" title="New OpenCode Session"');
  });

  it("keeps a background deletion visible and disables Task actions", () => {
    const markup = renderRail({ deleting: true });
    expect(markup).toContain("Deleting");
    expect(markup).toContain('class="task-row deleting"');
    // No hover actions on a Task that is on its way out.
    expect(markup).not.toContain("task-close");
    expect(markup).not.toContain("task-favorite");
    expect(markup).toContain('class="task-pulse"');
    expect(markup).toContain('class="task-item open" disabled=""');
    expect(markup).toContain('class="task-meta-flag busy"');
    expect(markup).not.toContain("task-launch");
    /// The meta line survives only to carry "Deleting"; every action, agent
    /// dot, and fact about to disappear is withheld.
    expect(markup).toContain('class="task-meta"');
    expect(markup).not.toContain("task-meta-branch");
    expect(markup).not.toContain("task-next-step");
    expect(markup).not.toContain("task-signal");
    expect(markup).not.toContain("task-agents");
  });

  it("states an off-nominal stage once and leaves a healthy Task unlabelled", async () => {
    expect(renderRail()).not.toContain('class="task-meta-flag');

    const noWorktree: Task = worktreeLessTask();
    const noWorktreeMarkup = renderRail({ task: noWorktree });
    expect(noWorktreeMarkup).not.toContain('class="task-meta-flag');
    expect(noWorktreeMarkup).toContain('class="task-next-step optional"');
    expect(noWorktreeMarkup).toContain("Create worktree");

  });

  it("explains a failed worktree in words and offers the retry as a recovery step", () => {
    const task = {
      ...worktreeLessTask(),
      worktree_provisioning: { status: "failed", operation_id: "op-1", failure: { kind: "pathConflict" } },
    } as unknown as Task;
    const markup = renderRail({ task });
    expect(markup).toContain('class="task-meta-flag blocked"');
    expect(markup).toContain(">Failed</em>");
    expect(markup).toContain("The destination is already in use — or its parent folder does not exist yet.");
    expect(markup).not.toContain("pathConflict");
    expect(markup).toContain('class="task-next-step recovery"');
    expect(markup).toContain("Retry worktree");
  });

  it("warns when the checkout sits on another branch than the Task branch", () => {
    const task: Task = {
      ...launchableTask(),
      worktree_health: { ...launchableTask().worktree_health!, checked_out_branch: "main" },
    };
    const markup = renderRail({ task });
    expect(markup).toContain('class="task-signal attention"');
    expect(markup).toContain(">on main</small>");
    expect(markup).toContain("not the Task branch feature/launchers");
    /// The divergence signal replaces the branch token rather than joining it:
    /// the checked-out branch is the operative fact, and the Task branch it
    /// displaced stays in the signal's tooltip.
    expect(markup).not.toContain('class="task-meta-branch"');
  });

  it("renders no-remote PR state quietly and omits the attached Session count", () => {
    const task: Task = {
      ...launchableTask(),
      worktree_presence: {
        observation_sequence: 1,
        observed_at_epoch_ms: 1,
        attached_sessions: [{ session_id: "session-1", kind: "Agent" }],
        total_count: 1,
        terminal_count: 0,
        agent_count: 1,
        truncated: false,
      },
    };
    const projection: GitHostProjection = {
      usage: "displayOnly",
      task_id: task.id,
      branch_name: task.branch?.name ?? null,
      repository_provider: null,
      repository_host: null,
      repository_owner: null,
      repository_project: null,
      repository_name: null,
      quality: "unavailable",
      freshness: "unavailable",
      reason: "noRemote",
      matches: [],
      truncated: false,
      candidate_truncated: false,
      freshness_generation: 1,
      last_success_observed_at_epoch_ms: null,
      last_attempt_observed_at_epoch_ms: 1,
    };

    const markup = renderRail({ task, gitHostProjection: projection });
    expect(markup).toContain('class="task-signal quiet"');
    expect(markup).toContain("Merge unknown</small>");
    expect(markup).not.toContain("1 attached");
    expect(markup).not.toContain('data-testid="task-worktree-presence"');
  });

  it("renders every PR returned for Task and worktree branches", () => {
    const task = launchableTask();
    const first = mergedProjection(task).matches[0]!;
    const projection: GitHostProjection = {
      ...mergedProjection(task),
      matches: [
        { ...first, provider: "azureDevOps", host: "dev.azure.com", repository_owner: "valuespaces", repository_project: "Nucleus", repository_name: "Nucleus", number: 13707, title: "Current worktree branch", url: "https://dev.azure.com/valuespaces/Nucleus/_git/Nucleus/pullrequest/13707", head_branch: "UKIE-804", base_branch: "development", head_repository_owner: "valuespaces", head_repository_project: "Nucleus", head_repository_name: "Nucleus", state: "open" },
        { ...first, provider: "azureDevOps", host: "dev.azure.com", repository_owner: "valuespaces", repository_project: "Nucleus", repository_name: "Nucleus", number: 13706, title: "Historical worktree branch", url: "https://dev.azure.com/valuespaces/Nucleus/_git/Nucleus/pullrequest/13706", head_branch: "UKIE-803", base_branch: "master", head_repository_owner: "valuespaces", head_repository_project: "Nucleus", head_repository_name: "Nucleus", state: "merged" },
      ],
    };

    const markup = renderRail({ task, gitHostProjection: projection });
    expect(markup).toContain(">#13707</span>");
    expect(markup).toContain("→ development</span>");
    expect(markup).toContain(">#13706</span>");
    expect(markup).toContain("→ master</span>");
    expect(markup).toContain(">open</span>");
    expect(markup).toContain(">merged</span>");
    expect(markup).toContain(">2 PRs</small>");
    expect(markup).not.toContain(">In base</");
    /// The rail's compact PR row prints number, target, and state on one line.
    /// The head branch and PR title repeat the Task's own branch and title, so
    /// they survive only in the tooltip.
    expect(markup).not.toContain('class="task-pr-head"');
    expect(markup).not.toContain('class="task-pr-title"');
    expect(markup).toContain("UKIE-804 → development · open · Current worktree branch");
    expect(markup).toContain("UKIE-803 → master · merged · Historical worktree branch");
    expect(markup).toContain("Open pull request 13707 in browser");
    expect(markup).toContain("Open pull request 13706 in browser");
  });

  it("separates total branch history from provider merge status", () => {
    const task = launchableTask();
    const branchCommitSummary: BranchCommitSummary = {
      task_id: task.id,
      count: 6,
      base_ref: "refs/remotes/origin/main",
      not_in_base: {
        count: 0,
        base_ref: "refs/remotes/origin/main",
        freshness: "fresh",
        reason: null,
      },
      freshness: "fresh",
      reason: null,
    };

    const markup = renderRail({ task, gitHostProjection: mergedProjection(task), branchCommitSummary });
    expect(markup).toContain('class="task-signal done"');
    expect(markup).toContain(">Merged</button>");
    expect(markup).toContain("Task history: 6 commits.");
    expect(markup).toContain(">6 commits</button>");
    expect(markup).not.toContain(">6 commits total<");
    expect(markup).not.toContain("6 unmerged");
  });

  it("separates total branch history from the current local-base count", () => {
    const task = launchableTask();
    const branchCommitSummary: BranchCommitSummary = {
      task_id: task.id,
      count: 6,
      base_ref: "refs/heads/main",
      not_in_base: {
        count: 4,
        base_ref: "refs/remotes/origin/main",
        freshness: "fresh",
        reason: null,
      },
      freshness: "fresh",
      reason: null,
    };

    const markup = renderRail({ task, branchCommitSummary });
    expect(markup).toContain('class="task-signal attention"');
    expect(markup).toContain(">6 commits</button>");
    expect(markup).toContain(">4 unmerged</button>");
    expect(markup).toContain("Task history: 6 commits.");
  });

  it("does not hide commits added after a provider merge", () => {
    const task = launchableTask();
    const branchCommitSummary: BranchCommitSummary = {
      task_id: task.id,
      count: 6,
      base_ref: "refs/heads/main",
      not_in_base: {
        count: 2,
        base_ref: "refs/heads/main",
        freshness: "fresh",
        reason: null,
      },
      freshness: "fresh",
      reason: null,
    };

    const markup = renderRail({ task, gitHostProjection: mergedProjection(task), branchCommitSummary });
    expect(markup).toContain('class="task-signal attention"');
    expect(markup).toContain(">2 unmerged</button>");
    expect(markup).toContain("provider reports the pull request as merged");
    expect(markup).not.toContain(">Merged</button>");
  });

  it("does not claim everything is merged while local changes remain", () => {
    const task: Task = {
      ...launchableTask(),
      worktree_health: {
        ...launchableTask().worktree_health!,
        change_count: 2,
        tracked_state: "changed",
      },
    };
    const markup = renderRail({ task, gitHostProjection: mergedProjection(task) });
    expect(markup).toContain('class="task-signal attention"');
    expect(markup).toContain(">Merged</button>");
    expect(markup).toContain(">2 changes</button>");
    expect(markup).toContain("local changes remain");
  });

  it("keeps pushed Task branch work visible after the worktree becomes clean", () => {
    const branchCommitSummary: BranchCommitSummary = {
      task_id: "task-1",
      count: 3,
      base_ref: "refs/heads/main",
      not_in_base: {
        count: 3,
        base_ref: "refs/heads/main",
        freshness: "fresh",
        reason: null,
      },
      freshness: "fresh",
      reason: null,
    };

    const markup = renderRail({ branchCommitSummary });

    expect(markup).toContain('aria-label="Review all branch changes in Compact launchers"');
    expect(markup).toContain(">3 commits</button>");
  });

  it("falls back to pushed PR changes when the recorded Task branch is gone", () => {
    const task = launchableTask();
    const branchCommitSummary: BranchCommitSummary = {
      task_id: task.id,
      count: null,
      base_ref: null,
      not_in_base: {
        count: null,
        base_ref: null,
        freshness: "unavailable",
        reason: "branchMissing",
      },
      freshness: "unavailable",
      reason: "branchMissing",
    };

    const markup = renderRail({ task, gitHostProjection: mergedProjection(task), branchCommitSummary });

    expect(markup).toContain('aria-label="Review pushed pull request changes in Compact launchers"');
    expect(markup).toContain(">1 pushed PR</button>");
    expect(markup).not.toContain(">629 commits</button>");
  });

  it("keeps a stopped agent with its exact recorded worktree instead of loose Active Agents", () => {
    const session: Session = {
      id: "session-failed-resume",
      project_id: "project-1",
      name: "Codex recovery",
      kind: "Agent",
      process: {
        program: "codex",
        args: [],
        cwd: "/repository/.worktrees/launchers",
        agent_id: "codex",
        template_ref: "builtin.agent.interactive",
        template_version: 1,
      },
      lifecycle_state: "resumeFailed",
      runtime_epoch: 1,
      archived_at_epoch_ms: null,
      ask_to_source_session_id: null,
      run_configuration_id: null,
      retryable: false,
      closable: true,
      forkable: false,
      resume_failure_reason: "cwdUnavailable",
    };

    const sessions = new Map([[session.id, session]]);
    expect(taskAttachedSessionIds([launchableTask()], sessions)).toEqual(new Set([session.id]));
    expect(renderRail({ sessions: [session] })).toContain("Codex recovery");
  });

  it("offers Retry beside close for a retryable Agent attached to a Task", () => {
    const session: Session = {
      id: "session-retry",
      project_id: "project-1",
      name: "Codex recovery",
      kind: "Agent",
      process: {
        program: "codex",
        args: [],
        cwd: "/repository/.worktrees/launchers",
        agent_id: "codex",
        template_ref: "builtin.agent.interactive",
        template_version: 1,
      },
      lifecycle_state: "resumeFailed",
      runtime_epoch: 1,
      archived_at_epoch_ms: null,
      ask_to_source_session_id: null,
      run_configuration_id: null,
      retryable: true,
      closable: true,
      forkable: false,
      resume_failure_reason: "cwdUnavailable",
    };

    const markup = renderRail({ sessions: [session] });
    const retry = markup.indexOf('aria-label="Retry Codex recovery"');
    const close = markup.indexOf('aria-label="Remove Codex recovery"');
    expect(retry).toBeGreaterThan(-1);
    expect(close).toBeGreaterThan(retry);
  });

  it("nests an attached Ask-To helper beneath its caller", () => {
    const session = (id: string, name: string, sourceId: string | null): Session => ({
      id,
      project_id: "project-1",
      name,
      kind: "Agent",
      lifecycle_state: "running",
      runtime_epoch: 1,
      archived_at_epoch_ms: null,
      resume_failure_reason: null,
      retryable: false,
      closable: false,
      forkable: false,
      ask_to_source_session_id: sourceId,
      run_configuration_id: null,
      process: {
        program: "codex",
        args: [],
        cwd: "/repository/.worktrees/launchers",
        agent_id: id.startsWith("helper") ? "claude" : "codex",
        template_ref: id.startsWith("helper") ? "builtin.agent.ask-to-helper" : null,
        template_version: id.startsWith("helper") ? 1 : null,
      },
    });
    const source = session("source-agent", "Source agent", null);
    const helper = session("helper-agent", "Helper agent", source.id);
    const task: Task = {
      ...launchableTask(),
      worktree_presence: {
        observation_sequence: 1,
        observed_at_epoch_ms: 1,
        attached_sessions: [
          { session_id: helper.id, kind: "Agent" },
          { session_id: source.id, kind: "Agent" },
        ],
        total_count: 2,
        terminal_count: 0,
        agent_count: 2,
        truncated: false,
      },
    };

    const markup = renderRail({ task, sessions: [helper, source] });
    expect(markup.indexOf('data-session-id="source-agent"')).toBeLessThan(markup.indexOf('data-session-id="helper-agent"'));
    expect(markup.match(/data-session-id="helper-agent"/gu)).toHaveLength(1);
    expect(markup).toContain('class="ask-to-helper compact"');
    /// The relationship stays in the row's accessible name; the sighted reader
    /// gets it from the elbow nesting alone, without a repeated label line.
    expect(markup).toContain("from Source agent");
    expect(markup).not.toContain('class="ask-to-helper-source"');
    /// A relocatable helper's drag handle claims a grid column; the class that
    /// widens the row template to three columns must ride along or the row
    /// content wraps into a broken stack.
    expect(markup).toContain('aria-label="Move Helper agent"');
    expect(markup).toContain('class="session-row ask-to-helper-row task-session with-drag-handle"');
  });

  it("keeps a helper nested by exact source after only the source cwd moves", () => {
    const source: Session = {
      id: "moved-source",
      project_id: "project-1",
      name: "Moved source",
      kind: "Agent",
      lifecycle_state: "running",
      runtime_epoch: 2,
      archived_at_epoch_ms: null,
      resume_failure_reason: null,
      retryable: false,
      closable: false,
      forkable: false,
      ask_to_source_session_id: null,
      run_configuration_id: null,
      process: {
        program: "codex",
        args: [],
        cwd: "/repository/.worktrees/launchers",
        agent_id: "codex",
        template_ref: "builtin.agent.interactive",
        template_version: 1,
      },
    };
    const helper: Session = {
      ...source,
      id: "old-cwd-helper",
      name: "Old cwd helper",
      ask_to_source_session_id: source.id,
      process: {
        ...source.process,
        cwd: "/repository",
        agent_id: "claude",
        template_ref: "builtin.agent.ask-to-helper",
      },
    };
    const sessions = new Map([[source.id, source], [helper.id, helper]]);
    const attached = taskAttachedSessionIds([launchableTask()], sessions);

    expect(attached).toEqual(new Set([source.id]));
    expect(askToHelpersForSources(attached, sessions)).toEqual(new Set([helper.id]));
    const markup = renderRail({ sessions: [helper, source] });
    expect(markup.match(/data-session-id="old-cwd-helper"/gu)).toHaveLength(1);
    expect(markup).toContain("from Moved source");
  });

  it("keeps a fork of a fork in its source Task after both forks leave the worktree", () => {
    const source = agentSession("source");
    const fork = { ...agentSession("fork"), fork_source_session_id: source.id,
      process: { ...source.process, cwd: "/repository" } };
    const nested = { ...agentSession("nested"), fork_source_session_id: fork.id,
      process: { ...source.process, cwd: "/repository" } };
    const sessions = new Map([nested, fork, source].map((session) => [session.id, session]));
    const attached = taskAttachedSessionIds([launchableTask()], sessions);

    expect(attached).toEqual(new Set([source.id]));
    expect(askToHelpersForSources(attached, sessions)).toEqual(new Set([fork.id, nested.id]));
    const markup = renderRail({ sessions: [nested, fork, source] });
    expect(markup.indexOf('data-session-id="source"')).toBeLessThan(markup.indexOf('data-session-id="fork"'));
    expect(markup.indexOf('data-session-id="fork"')).toBeLessThan(markup.indexOf('data-session-id="nested"'));
    expect(markup).toContain("forked from fork");
    expect(markup.match(/data-session-id="nested"/gu)).toHaveLength(1);
  });

  it("shows a fork that started in another Task's worktree only in that Task", () => {
    const source = agentSession("source");
    const otherTask: Task = {
      ...launchableTask(),
      id: "task-2",
      title: "Follow-up",
      branch: { repository_root: "/repository", name: "feature/follow-up" },
      worktree: { path: "/repository/.worktrees/follow-up" },
    };
    const fork = { ...agentSession("fork"), fork_source_session_id: source.id,
      process: { ...source.process, cwd: "/repository/.worktrees/follow-up" } };
    const nested = { ...agentSession("nested"), fork_source_session_id: fork.id,
      process: { ...source.process, cwd: "/repository/.worktrees/follow-up" } };
    const sessions = new Map([source, fork, nested].map((session) => [session.id, session]));
    const tasks = [launchableTask(), otherTask];
    const attachedAnywhere = taskAttachedSessionIds(tasks, sessions);

    expect(askToHelpersForSources(new Set([source.id]), sessions, new Set([fork.id, nested.id]))).toEqual(new Set());
    expect(taskSessions(launchableTask(), sessions, attachedAnywhere).map((session) => session.id)).toEqual([source.id]);
    expect(taskSessions(otherTask, sessions, attachedAnywhere).map((session) => session.id).sort()).toEqual([fork.id, nested.id]);
    const markup = renderRail({ tasks, sessions: [source, fork, nested] });
    expect(markup.match(/data-session-id="fork"/gu)).toHaveLength(1);
    expect(markup.match(/data-session-id="nested"/gu)).toHaveLength(1);
  });

  it("keeps a helper independently movable while its own cwd is the Task worktree", () => {
    const source = agentSession("project-source");
    source.process = { ...source.process, cwd: "/repository" };
    const helper = agentSession("worktree-helper");
    helper.ask_to_source_session_id = source.id;
    helper.process = { ...helper.process, template_ref: "builtin.agent.ask-to-helper" };
    const sessions = new Map([[source.id, source], [helper.id, helper]]);

    const attached = taskAttachedSessionIds([launchableTask()], sessions);
    expect(attached).toEqual(new Set([helper.id]));
    expect(askToHelpersForSources(new Set([source.id]), sessions)).toEqual(new Set([helper.id]));
    const markup = renderRail({ sessions: [source, helper] });
    expect(markup).toContain('aria-label="Move worktree-helper"');
  });
});

describe("Task rail first-run UX", () => {
  it("keeps a closed or archived Task on the board while its worktree is still on disk", async () => {
    const closedWithWorktree = { ...launchableTask(), id: "task-left-behind", title: "Closed, worktree kept", status: "closed" as const };
    const archivedWithWorktree = { ...launchableTask(), id: "task-archived-left-behind", title: "Archived, worktree kept", status: "closed" as const, archived_at_epoch_ms: 5 };
    const closedClean = { ...launchableTask(), id: "task-clean", title: "Closed and removed", status: "closed" as const, worktree: null };
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    await act(async () => root.render(createElement(TaskRail, railProps({ tasks: [launchableTask(), closedWithWorktree, archivedWithWorktree, closedClean] }))));

    expect(container.querySelector('.task-board [data-task-id="task-left-behind"]')).not.toBeNull();
    expect(container.querySelector('.task-board [data-task-id="task-archived-left-behind"]')).not.toBeNull();
    expect(container.querySelector('[data-task-id="task-clean"]')).toBeNull();
    expect(container.querySelector('[data-task-id="task-left-behind"]')?.closest(".task-group")?.querySelector(".task-meta-worktree")).not.toBeNull();

    await act(async () => root.unmount());
    container.remove();
    delete (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT;
  });

  it("boards every active Task as a card and leaves closed Tasks off the rail", async () => {
    const active = { ...launchableTask(), brief: "Keep the selected Task context visible in the sidebar." };
    const second = { ...launchableTask(), id: "task-2", title: "Second Task" };
    const closed = { ...launchableTask(), id: "task-closed", title: "Finished Task", status: "closed" as const, worktree: null, updated_at_epoch_ms: 200 };
    const olderClosed = { ...launchableTask(), id: "task-older-closed", title: "Older finished Task", status: "closed" as const, worktree: null, updated_at_epoch_ms: 100 };
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    await act(async () => root.render(createElement(TaskRail, railProps({ tasks: [active, second, closed, olderClosed] }))));

    // No status tabs, no Task tab strip: both active Tasks are on the board at once.
    expect(container.querySelector('[role="tab"]')).toBeNull();
    expect(container.querySelector(".task-board-count")?.textContent).toBe("2");
    expect(container.querySelectorAll('.task-board .task-group.focused')).toHaveLength(2);
    expect(container.querySelector('.task-board [data-task-id="task-1"]')).not.toBeNull();
    expect(container.querySelector('.task-board [data-task-id="task-2"]')).not.toBeNull();
    expect(container.querySelector(".task-focus-brief")?.textContent).toContain("selected Task context");
    // The Status/Checkout fact box is gone; the meta line and launchers carry that.
    expect(container.querySelector(".task-focus-facts")).toBeNull();
    expect(container.textContent).not.toContain("Ready to run agents");

    // Closed Tasks have no section on the rail at all.
    expect(container.querySelector('[data-task-id="task-closed"]')).toBeNull();
    expect(container.querySelector('[data-task-id="task-older-closed"]')).toBeNull();
    expect(container.textContent).not.toContain("Closed");

    await act(async () => root.unmount());
    container.remove();
    delete (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT;
  });

  it("favorites from the hover action, moves favorites up, and remembers them", async () => {
    const first = launchableTask();
    const second = { ...launchableTask(), id: "task-favorite", title: "Favorite candidate" };
    const container = document.createElement("div");
    document.body.append(container);
    let root = createRoot(container);
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const props = { ...railProps({ tasks: [first, second] }), projectId: "favorite-project" };
    await act(async () => root.render(createElement(TaskRail, props)));

    const boardOrder = () => [...container.querySelectorAll<HTMLElement>(".task-board [data-task-id]")].map((row) => row.dataset.taskId);
    expect(boardOrder()).toEqual(["task-1", "task-favorite"]);
    await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Favorite Favorite candidate"]')!.click());
    expect(boardOrder()).toEqual(["task-favorite", "task-1"]);
    expect(container.querySelector('[aria-label="Unfavorite Favorite candidate"]')?.getAttribute("aria-pressed")).toBe("true");

    await act(async () => root.unmount());
    root = createRoot(container);
    await act(async () => root.render(createElement(TaskRail, props)));
    expect(boardOrder()).toEqual(["task-favorite", "task-1"]);

    await act(async () => root.unmount());
    window.localStorage.removeItem("termloop.taskFavorite.v1");
    container.remove();
    delete (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT;
  });

  it("refreshes a Task from its row action and shows progress until the refresh settles", async () => {
    const task = launchableTask();
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    let settle: () => void = () => undefined;
    const refreshTask = vi.fn((_taskId: string) => new Promise<void>((resolve) => { settle = resolve; }));
    await act(async () => root.render(createElement(TaskRail, { ...railProps({ tasks: [task] }), refreshTask })));

    const button = () => container.querySelector<HTMLButtonElement>(`[aria-label="Refresh ${task.title}"]`)!;
    await act(async () => button().click());
    expect(refreshTask).toHaveBeenCalledWith(task.id);
    expect(button().disabled).toBe(true);
    expect(button().getAttribute("aria-busy")).toBe("true");
    await act(async () => settle());
    expect(button().disabled).toBe(false);

    await act(async () => root.unmount());
    container.remove();
    delete (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT;
  });

  it("parks a Task into a folded title line at the end of the board and remembers it", async () => {
    const first = { ...launchableTask(), id: "task-park", title: "Park candidate" };
    const second = launchableTask();
    const container = document.createElement("div");
    document.body.append(container);
    let root = createRoot(container);
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const props = { ...railProps({ tasks: [first, second] }), projectId: "park-project" };
    await act(async () => root.render(createElement(TaskRail, props)));

    const boardOrder = () => [...container.querySelectorAll<HTMLElement>(".task-board [data-task-id]")].map((row) => row.dataset.taskId);
    const parkedCard = () => container.querySelector<HTMLElement>('[data-task-id="task-park"]')!.closest<HTMLElement>(".task-group")!;
    expect(boardOrder()).toEqual(["task-park", "task-1"]);
    await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Park Park candidate"]')!.click());
    expect(boardOrder()).toEqual(["task-1", "task-park"]);
    expect(parkedCard().classList.contains("parked")).toBe(true);
    expect(parkedCard().dataset.disclosed).toBeUndefined();
    expect(parkedCard().querySelector(".task-meta, .task-children, .task-developer-notes")).toBeNull();

    await act(async () => root.unmount());
    root = createRoot(container);
    await act(async () => root.render(createElement(TaskRail, props)));
    expect(boardOrder()).toEqual(["task-1", "task-park"]);
    await act(async () => container.querySelector<HTMLButtonElement>('.task-toggle[aria-label="Unpark Park candidate"]')!.click());
    expect(boardOrder()).toEqual(["task-park", "task-1"]);
    expect(parkedCard().classList.contains("parked")).toBe(false);

    // A click anywhere on a parked card restores it, so the Park control is
    // never the only way back.
    await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Park Park candidate"]')!.click());
    expect(parkedCard().classList.contains("parked")).toBe(true);
    await act(async () => container.querySelector<HTMLButtonElement>('[data-task-id="task-park"]')!.click());
    expect(parkedCard().classList.contains("parked")).toBe(false);
    expect(boardOrder()).toEqual(["task-park", "task-1"]);

    await act(async () => root.unmount());
    window.localStorage.removeItem("termloop.taskParked.v1");
    container.remove();
    delete (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT;
  });

  it.each([
    ["contextmenu", "Enter"], ["actions", "Enter"],
    ["contextmenu", "blur"], ["contextmenu", "Escape"],
  ])("keeps inline rename focused from %s and handles %s", async (origin, finish) => {
    const task = launchableTask();
    const updateTask = vi.fn(async () => undefined);
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    const frames: FrameRequestCallback[] = [];
    vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => { frames.push(callback); return frames.length; });
    const flushFrames = async () => {
      while (frames.length) await act(async () => { frames.splice(0).forEach((callback) => callback(0)); });
    };
    const focusTerminal = vi.fn();
    let overlayWasOpen = false;
    const overlayVisibilityChanged = (open: boolean) => {
      if (overlayWasOpen && !open) restoreTerminalFocusAfterOverlay(focusTerminal);
      overlayWasOpen = open;
    };
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    await act(async () => root.render(createElement(TaskRail, { ...railProps({ task }), updateTask, overlayVisibilityChanged })));

    await act(async () => {
      if (origin === "contextmenu") container.querySelector<HTMLButtonElement>('.task-item[data-task-id="task-1"]')!
        .dispatchEvent(new MouseEvent("contextmenu", { bubbles: true }));
      else container.querySelector<HTMLButtonElement>('[aria-label="More actions for Compact launchers"]')!.click();
    });
    await flushFrames();
    const rename = [...document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')]
      .find((item) => item.textContent?.includes("Rename"))!;
    await act(async () => rename.click());
    await flushFrames();
    const input = container.querySelector<HTMLInputElement>('[aria-label="Rename Compact launchers"]')!;
    expect(input).not.toBeNull();
    expect(document.activeElement).toBe(input);
    expect(focusTerminal).not.toHaveBeenCalled();
    expect(input.value).toBe("Compact launchers");
    expect(input.selectionStart).toBe(0);
    expect(input.selectionEnd).toBe(input.value.length);
    await act(async () => typeInto(input, "Renamed from card"));
    await act(async () => {
      if (finish === "blur") input.blur();
      else input.dispatchEvent(new KeyboardEvent("keydown", { key: finish, bubbles: true }));
      await Promise.resolve();
    });
    if (finish === "Escape") expect(updateTask).not.toHaveBeenCalled();
    else expect(updateTask).toHaveBeenCalledExactlyOnceWith("task-1", "Renamed from card", task.brief);
    expect(container.querySelector(".task-rename")).toBeNull();

    await act(async () => root.unmount());
    container.remove();
    vi.unstubAllGlobals();
    delete (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT;
  });

  it("teaches the Task model only on a truly empty Project", () => {
    const empty = renderToStaticMarkup(createElement(TaskRail, { ...railProps(), tasks: [] }));
    expect(empty).toContain('class="task-empty"');
    expect(empty).toContain("Create your first Task");
    expect(empty).toContain("its own Git checkout");
    expect(empty).not.toContain("No active Tasks. Create one to start.");

    const withArchived = renderToStaticMarkup(createElement(TaskRail, { ...railProps({ archivedTaskCount: 2 }), tasks: [] }));
    expect(withArchived).not.toContain('class="task-empty"');
    expect(withArchived).toContain("No active Tasks. Create one to start.");
  });

  it("renders one mono meta line under the title, branch before facts", () => {
    const task: Task = {
      ...launchableTask(),
      worktree_health: { ...launchableTask().worktree_health!, change_count: 3, tracked_state: "changed" },
    };
    const markup = renderRail({ task });
    expect(markup).toContain('class="task-meta"');
    expect(markup).not.toContain("task-state-line");
    expect(markup.indexOf("task-meta-branch")).toBeLessThan(markup.indexOf(">3 changes</button>"));
    /// A deleting Task states its stage flag and nothing else on the line.
    const deleting = renderRail({ deleting: true });
    expect(deleting).toContain('class="task-meta-flag busy"');
    expect(deleting).not.toContain("task-meta-branch");
  });

  it("opens the Task on the stage from the row, and never a modal", async () => {
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    const opened: string[] = [];
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    await act(async () => root.render(createElement(TaskRail, railProps({
      openTaskDetail: (taskId) => opened.push(taskId),
    }))));

    const row = () => container.querySelector<HTMLButtonElement>('[data-task-id="task-1"]')!;
    await act(async () => row().click());

    expect(opened).toEqual(["task-1"]);
    expect(container.querySelector('[role="dialog"]')).toBeNull();
    // The row keeps its Sessions on screen: opening the page is not collapsing.
    expect(container.querySelector(".task-children")).not.toBeNull();

    await act(async () => root.unmount());
    container.remove();
    delete (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT;
  });

  it("keeps the chevron as the way to fold a Task's Sessions away", async () => {
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    await act(async () => root.render(createElement(TaskRail, railProps())));

    const chevron = () => container.querySelector<HTMLButtonElement>(".task-toggle")!;
    expect(container.querySelector(".task-children")).not.toBeNull();
    expect(chevron().getAttribute("aria-expanded")).toBe("true");

    await act(async () => chevron().click());
    expect(container.querySelector(".task-children")).toBeNull();
    expect(chevron().getAttribute("aria-expanded")).toBe("false");

    await act(async () => chevron().click());
    expect(container.querySelector(".task-children")).not.toBeNull();

    await act(async () => root.unmount());
    container.remove();
    delete (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT;
  });

  it("grows a folded Task back when its card is clicked", async () => {
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    await act(async () => root.render(createElement(TaskRail, railProps())));

    const chevron = () => container.querySelector<HTMLButtonElement>(".task-toggle")!;
    await act(async () => chevron().click());
    expect(chevron().getAttribute("aria-expanded")).toBe("false");

    await act(async () => container.querySelector<HTMLButtonElement>(".task-item")!.click());
    expect(chevron().getAttribute("aria-expanded")).toBe("true");
    expect(container.querySelector(".task-children")).not.toBeNull();

    await act(async () => root.unmount());
    container.remove();
    window.localStorage.removeItem("termloop.taskCollapse.v1");
    delete (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT;
  });

  it("restores a Task's collapsed state after the rail remounts", async () => {
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

    await act(async () => root.render(createElement(TaskRail, railProps())));
    await act(async () => container.querySelector<HTMLButtonElement>(".task-toggle")!.click());
    expect(container.querySelector<HTMLButtonElement>(".task-toggle")?.getAttribute("aria-expanded")).toBe("false");

    await act(async () => root.unmount());
    const nextRoot = createRoot(container);
    await act(async () => nextRoot.render(createElement(TaskRail, railProps())));
    expect(container.querySelector<HTMLButtonElement>(".task-toggle")?.getAttribute("aria-expanded")).toBe("false");

    await act(async () => nextRoot.unmount());
    container.remove();
    delete (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT;
  });

  it("marks the row whose Task currently owns the stage", () => {
    const markup = renderToStaticMarkup(createElement(TaskRail, railProps({ detailTaskId: "task-1" })));
    expect(markup).toContain("showing-detail");
    expect(renderToStaticMarkup(createElement(TaskRail, railProps()))).not.toContain("showing-detail");
  });

  it("offers branch linking in plain words", async () => {
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    const task: Task = { ...worktreeLessTask(), branch: null };
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    await act(async () => root.render(createElement(TaskRail, { ...railProps({ task }), tasks: [task] })));

    await act(async () => container.querySelector<HTMLButtonElement>("[aria-label='More actions for Compact launchers']")?.click());
    const menu = container.querySelector(".task-context-menu")!;
    expect(menu.textContent).toContain("Use existing branch");
    expect(menu.textContent).not.toContain("Bind branch");

    await act(async () => root.unmount());
    container.remove();
    delete (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT;
  });
});

function typeInto(element: HTMLInputElement | HTMLTextAreaElement, value: string): void {
  const prototype = element instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
  Object.getOwnPropertyDescriptor(prototype, "value")!.set!.call(element, value);
  element.dispatchEvent(new Event("input", { bubbles: true }));
}

describe("Task rail create flow", () => {
  it("remembers the selected base branch across restarts and worktree-create dialogs", async () => {
    const task: Task = { ...worktreeLessTask(), branch: null };
    const listProjectLocalBranches = vi.fn(async () => ({
      repository_root: "/repository",
      branches: [
        { name: "main", exact_ref: "refs/heads/main" },
        { name: "develop", exact_ref: "refs/heads/develop" },
      ],
      base_branches: [
        { name: "origin/main", exact_ref: "refs/remotes/origin/main" },
        { name: "origin/develop", exact_ref: "refs/remotes/origin/develop" },
      ],
      base_branches_truncated: false,
      truncated: false,
    }));
    const props = {
      ...railProps({ task }),
      listProjectLocalBranches,
    };
    const container = document.createElement("div");
    document.body.append(container);
    let root = createRoot(container);
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    await act(async () => root.render(createElement(TaskRail, props)));

    await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Create Task"]')!.click());
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
    const createBase = container.querySelector<HTMLSelectElement>("#create-base-ref")!;
    expect(createBase.value).toBe("refs/remotes/origin/develop");
    await act(async () => {
      createBase.value = "refs/remotes/origin/main";
      createBase.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(createBase.value).toBe("refs/remotes/origin/main");

    /// Remounting represents a renderer/application restart: the next dialog
    /// must recover the Project-scoped choice from client-local storage.
    await act(async () => root.unmount());
    root = createRoot(container);
    await act(async () => root.render(createElement(TaskRail, props)));
    await act(async () => container.querySelector<HTMLButtonElement>(".task-next-step.optional")!.click());
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
    const branchMode = container.querySelector<HTMLSelectElement>("#worktree-branch-mode")!;
    await act(async () => {
      branchMode.value = "create";
      branchMode.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(container.querySelector<HTMLSelectElement>("#worktree-base-ref")?.value)
      .toBe("refs/remotes/origin/main");

    await act(async () => root.unmount());
    container.remove();
    delete (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT;
  });

  it("opens the Create Task dialog when the tab bar asks for it and keeps no title row", async () => {
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    const createRequestHandled = vi.fn();
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    await act(async () => root.render(createElement(TaskRail, { ...railProps(), createRequested: true, createRequestHandled })));

    expect(container.querySelector('[role="dialog"]')?.textContent).toContain("Create a Task");
    expect(createRequestHandled).toHaveBeenCalledTimes(1);
    /// The Tasks tab above names the view; the rail itself starts with the
    /// board header that carries the count and the create action.
    expect(container.querySelector(".task-section .rail-header")).toBeNull();
    expect(container.querySelector(".task-section > :first-child")?.className).toBe("task-board-head");

    await act(async () => root.unmount());
    container.remove();
    delete (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT;
  });

  it("resolves a Task-only Project default into visible choices before creation", async () => {
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    const loadProjectTaskAutomation = vi.fn(async () => ({
      configuration: {
        projectId: "project-1",
        createWorktree: false,
        workflowId: null,
        worktreePrefix: "termloop",
        baseRef: null,
        agentId: null,
        model: null,
        permission: null,
        reasoning: null,
        kickoffMessage: null,
      },
      stateRevision: 4,
    }));
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    await act(async () => root.render(createElement(TaskRail, {
      ...railProps(),
      tasks: [],
      loadProjectTaskAutomation,
    })));

    await act(async () => container.querySelector<HTMLButtonElement>(".task-empty-create")?.click());
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });

    expect(loadProjectTaskAutomation).toHaveBeenCalledWith("project-1");
    expect(container.querySelector<HTMLButtonElement>('[role="switch"]')?.getAttribute("aria-checked")).toBe("false");
    expect(container.querySelector(".plan-card")).toBeNull();
    expect([...container.querySelectorAll<HTMLButtonElement>(".start-chip")].every((option) => option.disabled)).toBe(true);
    expect(container.querySelector(".dialog-actions .primary-button")?.textContent).toBe("Create Task");

    await act(async () => root.unmount());
    container.remove();
    delete (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT;
  });

  it.each(["  Implement the screen and test it.  ", ""])("inherits the workflow and launches once after worktree readiness with brief %j", async (brief) => {
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    const createTask = vi.fn(async () => ({ taskId: "task-new" }));
    const launchTaskWorkflow = vi.fn(async () => undefined);
    const launchTaskAgent = vi.fn(async () => undefined);
    const readyTask: Task = { ...launchableTask(), id: "task-new", title: "Build screen", brief };
    const { worktree_health: _health, ...awaitingHealthTask } = readyTask;
    const propsWith = (tasks: readonly Task[]): TaskRailProps => ({
      ...railProps(), tasks, createTask, launchTaskWorkflow, launchTaskAgent,
      workflowConfigurations: [workflowConfiguration()],
      provisionTaskWorktree: vi.fn(async () => undefined),
      loadProjectTaskAutomation: async () => ({ configuration: {
        projectId: "project-1", createWorktree: true, worktreePrefix: "feature",
        baseRef: "refs/remotes/origin/main", workflowId: "workflow-1", agentId: null,
        model: null, permission: null, reasoning: null, kickoffMessage: null,
      }, stateRevision: 4 }),
      listProjectLocalBranches: async () => ({
        repository_root: "/repository", branches: [{ name: "main", exact_ref: "refs/heads/main" }],
        base_branches: [{ name: "origin/main", exact_ref: "refs/remotes/origin/main" }],
        base_branches_truncated: false, truncated: false,
      }),
    });
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    try {
      await act(async () => root.render(createElement(TaskRail, propsWith([]))));
      await act(async () => container.querySelector<HTMLButtonElement>(".task-empty-create")!.click());
      expect(container.querySelector<HTMLSelectElement>("#create-workflow")!.value).toBe("workflow-1");
      expect([...container.querySelectorAll(".start-chip")].every((chip) => chip.getAttribute("aria-pressed") === "false")).toBe(true);
      await act(async () => {
        typeInto(container.querySelector<HTMLInputElement>("#task-title")!, "Build screen");
        typeInto(container.querySelector<HTMLTextAreaElement>("#task-brief")!, brief);
      });
      const submit = container.querySelector<HTMLButtonElement>(".dialog-actions .primary-button")!;
      expect(submit.textContent).toBe("Create & Start");
      await act(async () => submit.click());
      expect(createTask).toHaveBeenCalledWith("Build screen", brief.trim() || null);
      expect(launchTaskWorkflow).not.toHaveBeenCalled();
      await act(async () => root.render(createElement(TaskRail, propsWith([awaitingHealthTask]))));
      expect(launchTaskWorkflow).not.toHaveBeenCalled();
      await act(async () => root.render(createElement(TaskRail, propsWith([readyTask]))));
      expect(launchTaskWorkflow).toHaveBeenCalledExactlyOnceWith("task-new", "workflow-1", brief.trim() || "Build screen");
      await act(async () => root.render(createElement(TaskRail, propsWith([{ ...readyTask }]))));
      expect(launchTaskWorkflow).toHaveBeenCalledTimes(1);
      expect(launchTaskAgent).not.toHaveBeenCalled();
    } finally {
      await act(async () => root.unmount());
      container.remove();
      delete (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT;
    }
  });

  it("creates, provisions, and launches the selected starts once the worktree is ready", async () => {
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    const createTask = vi.fn(async () => ({ taskId: "task-new" }));
    const provisionTaskWorktree = vi.fn(async (_params: TaskProvisionWorktreeParams) => undefined);
    const loadProjectTaskAutomation = vi.fn(async () => ({
      configuration: {
        projectId: "project-1",
        createWorktree: true,
        worktreePrefix: "feature",
        workflowId: null,
        baseRef: "refs/remotes/origin/main",
        agentId: "claude",
        model: "opus[1m]",
        permission: "bypassPermissions" as const,
        reasoning: "high" as const,
        kickoffMessage: "Implement and verify this Task.",
      },
      stateRevision: 4,
    }));
    const launchTaskAgent = vi.fn(async () => undefined);
    const launchTaskTerminal = vi.fn(async () => undefined);
    const listProjectLocalBranches = vi.fn(async () => ({
      repository_root: "/repository",
      branches: [{ name: "main", exact_ref: "refs/heads/main" }],
      base_branches: [{ name: "origin/main", exact_ref: "refs/remotes/origin/main" }],
      base_branches_truncated: false,
      truncated: false,
    }));
    const readyTask: Task = {
      ...launchableTask(),
      id: "task-new",
      title: "Fix login redirect",
      branch: { repository_root: "/repository", name: "feature/fix-login-redirect" },
      worktree: { path: "/feature-fix-login-redirect_worktree" },
      worktree_health: { ...launchableTask().worktree_health!, checked_out_branch: "feature/fix-login-redirect" },
    };
    const { worktree_health: _health, ...awaitingHealthTask } = readyTask;
    const propsWith = (tasks: readonly Task[]): TaskRailProps => ({
      ...railProps(),
      tasks,
      createTask,
      provisionTaskWorktree,
      loadProjectTaskAutomation,
      launchTaskAgent,
      launchTaskTerminal,
      listProjectLocalBranches,
    });
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    await act(async () => root.render(createElement(TaskRail, propsWith([]))));

    await act(async () => container.querySelector<HTMLButtonElement>(".task-empty-create")?.click());
    const dialog = container.querySelector('[role="dialog"]')!;
    expect(dialog.textContent).toContain("Create a Task");
    /// Before any title exists the proposal is already complete: an automatic
    /// branch name and a folder derived from it, never empty fields.
    expect(container.querySelector<HTMLInputElement>("#create-branch-name")?.value).toMatch(/^feature\/\w+/);
    expect(container.querySelector<HTMLInputElement>("#create-destination-path")?.value).toContain("_worktree");

    await act(async () => typeInto(container.querySelector<HTMLInputElement>("#task-title")!, "Fix login redirect"));
    expect(container.querySelector<HTMLInputElement>("#create-branch-name")?.value)
      .toBe("feature/fix-login-redirect");
    expect(container.querySelector<HTMLSelectElement>("#create-base-ref")?.value)
      .toBe("refs/remotes/origin/main");

    const claudeOption = [...container.querySelectorAll<HTMLButtonElement>(".start-chip")]
      .find((option) => option.textContent?.includes("Claude"))!;
    expect(claudeOption.getAttribute("aria-pressed")).toBe("true");
    expect(container.querySelector<HTMLSelectElement>("#create-agent-claude-model")?.value).toBe("opus[1m]");
    expect(container.querySelector<HTMLSelectElement>("#create-agent-claude-permission")?.value).toBe("bypassPermissions");
    expect(container.querySelector<HTMLSelectElement>("#create-agent-claude-reasoning")?.value).toBe("high");

    await act(async () => {
      const model = container.querySelector<HTMLSelectElement>("#create-agent-claude-model")!;
      model.value = "sonnet";
      model.dispatchEvent(new Event("change", { bubbles: true }));
      const permission = container.querySelector<HTMLSelectElement>("#create-agent-claude-permission")!;
      permission.value = "plan";
      permission.dispatchEvent(new Event("change", { bubbles: true }));
      const reasoning = container.querySelector<HTMLSelectElement>("#create-agent-claude-reasoning")!;
      reasoning.value = "medium";
      reasoning.dispatchEvent(new Event("change", { bubbles: true }));
    });

    const submit = [...container.querySelectorAll<HTMLButtonElement>(".primary-button")]
      .find((button) => button.textContent === "Create & Start")!;
    await act(async () => submit.click());

    expect(createTask).toHaveBeenCalledWith("Fix login redirect", null);
    expect(loadProjectTaskAutomation).toHaveBeenCalledWith("project-1");
    expect(provisionTaskWorktree).toHaveBeenCalledTimes(1);
    expect(provisionTaskWorktree.mock.calls[0]![0]).toMatchObject({
      taskId: "task-new",
      repositoryPath: "/repository",
      branchName: "feature/fix-login-redirect",
      branchMode: "create",
      baseRef: "refs/remotes/origin/main",
      destinationPath: "/feature-fix-login-redirect_worktree",
    });
    expect(container.querySelector('[role="dialog"]')).toBeNull();
    expect(launchTaskAgent).not.toHaveBeenCalled();

    /// Provisioning completion and the first health observation are separate
    /// projections. Keep the user's launch intent across that brief gap.
    await act(async () => root.render(createElement(TaskRail, propsWith([awaitingHealthTask]))));
    expect(launchTaskAgent).not.toHaveBeenCalled();
    expect(container.querySelector(".task-meta-flag.busy")?.textContent).toContain("Checking");

    await act(async () => root.render(createElement(TaskRail, propsWith([readyTask]))));
    expect(launchTaskAgent).toHaveBeenCalledTimes(1);
    expect(launchTaskAgent).toHaveBeenCalledWith(
      "task-new",
      "claude",
      "sonnet",
      "plan",
      "medium",
      "Implement and verify this Task.",
    );
    expect(launchTaskTerminal).not.toHaveBeenCalled();

    /// A later projection of the same ready Task must not launch again.
    await act(async () => root.render(createElement(TaskRail, propsWith([{ ...readyTask }]))));
    expect(launchTaskAgent).toHaveBeenCalledTimes(1);

    await act(async () => root.unmount());
    container.remove();
    delete (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT;
  });
});

describe("Task rail agent cue", () => {
  it("states a waiting agent once on an expanded card", async () => {
    const session = agentSession("busy-agent");
    /// Expanded, the waiting agent's own row sits directly below — a cue would
    /// state the same fact twice, and the retired attention pill never returns.
    const expanded = renderRail({ sessions: [session], statuses: [agentStatus(session.id, "awaitingInput")] });
    expect(expanded).not.toContain("task-next-step");
    expect(expanded).toContain('data-tone="attention"');
    expect(expanded).not.toContain("task-attention ");
  });

  it("shows an active card's agents as glyph pill rows instead of a separate strip", async () => {
    const working = agentSession("pill-working");
    const selectSession = vi.fn();
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    await act(async () => root.render(createElement(TaskRail, {
      ...railProps({ sessions: [working], statuses: [agentStatus(working.id, "working")] }),
      selectSession,
    })));

    expect(container.querySelector(".task-agent-strip")).toBeNull();
    expect(container.querySelector(".task-group.focused .task-agents")).toBeNull();
    const row = container.querySelector<HTMLButtonElement>('.task-children .session-item[data-session-id="pill-working"]')!;
    expect(row.classList.contains("state-working")).toBe(true);
    expect(row.querySelector(".row-agent-glyph.agent-codex")).not.toBeNull();
    await act(async () => row.click());
    expect(selectSession).toHaveBeenCalledWith("pill-working");

    await act(async () => root.unmount());
    container.remove();
    delete (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT;
  });
});

describe("Task rail live activity", () => {
  const taskAt = (id: string, title: string, worktreePath: string): Task => ({
    ...launchableTask(),
    id,
    title,
    branch: { repository_root: "/repository", name: `feature/${id}` },
    worktree: { path: worktreePath },
  });
  const agentAt = (id: string, cwd: string): Session => {
    const base = agentSession(id);
    return { ...base, process: { ...base.process, cwd } };
  };

  it("floats Tasks with live agents to the top, loudest first, quiet Tasks keeping their order", () => {
    const quiet = taskAt("task-quiet", "Quiet chore", "/repository/.worktrees/quiet");
    const busy = taskAt("task-busy", "Busy refactor", "/repository/.worktrees/busy");
    const waiting = taskAt("task-waiting", "Blocked migration", "/repository/.worktrees/blocked");
    const busyAgent = agentAt("busy-agent", "/repository/.worktrees/busy");
    const waitingAgent = agentAt("waiting-agent", "/repository/.worktrees/blocked");
    const markup = renderRail({
      tasks: [quiet, busy, waiting],
      sessions: [busyAgent, waitingAgent],
      statuses: [agentStatus(busyAgent.id, "working"), agentStatus(waitingAgent.id, "awaitingInput")],
    });
    const order = [...markup.matchAll(/class="task-item open" data-task-id="([^"]+)"/gu)].map((match) => match[1]);
    expect(order).toEqual(["task-waiting", "task-busy", "task-quiet"]);
    // Every active Task is on the board; the loudest carries the attention tone.
    const attentionDot = markup.indexOf('class="task-dot attention"');
    expect(attentionDot).toBeGreaterThan(markup.indexOf('data-task-id="task-waiting"'));
    expect(attentionDot).toBeLessThan(markup.indexOf('data-task-id="task-busy"'));
    expect(markup).toContain('data-task-id="task-busy"');
  });

  it("discloses a Task with a live agent over a stored collapse, honoring the preference once quiet", () => {
    writeTaskCollapsed("project-1", "task-1", true);
    const agent = agentSession("live-agent");
    const live = renderRail({ sessions: [agent], statuses: [agentStatus(agent.id, "working")] });
    expect(live).toContain('aria-label="Collapse Compact launchers"');
    expect(live).toContain("task-children");
    /// The disclosed row frames itself; the folded one stays a flat row.
    expect(live).toContain('data-disclosed="true"');
    const quietMarkup = renderRail();
    expect(quietMarkup).toContain('aria-label="Expand Compact launchers"');
    expect(quietMarkup).not.toContain("task-children");
    expect(quietMarkup).not.toContain("data-disclosed");
  });

  it("lets a chevron collapse win while live, re-arming auto-open once the Task goes quiet", async () => {
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const agent = agentSession("live-agent");
    const liveProps = () => railProps({ sessions: [agent], statuses: [agentStatus(agent.id, "working")] });
    const toggle = () => container.querySelector<HTMLButtonElement>(".task-toggle")!;

    await act(async () => root.render(createElement(TaskRail, liveProps())));
    expect(toggle().getAttribute("aria-expanded")).toBe("true");
    await act(async () => toggle().click());
    expect(toggle().getAttribute("aria-expanded")).toBe("false");
    /// Quiet again: the click persisted as the stored preference.
    await act(async () => root.render(createElement(TaskRail, railProps())));
    expect(toggle().getAttribute("aria-expanded")).toBe("false");
    /// The next live agent re-opens the row despite that stored collapse.
    await act(async () => root.render(createElement(TaskRail, liveProps())));
    expect(toggle().getAttribute("aria-expanded")).toBe("true");

    await act(async () => root.unmount());
    container.remove();
    delete (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT;
  });

  it("opens the loudest live Session on a card click, and the detail only when nothing runs", async () => {
    writeTaskCollapsed("project-1", "task-1", true);
    const openTaskDetail = vi.fn();
    const selectSession = vi.fn();
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    await act(async () => root.render(createElement(TaskRail, { ...railProps({ openTaskDetail }), selectSession })));

    /// No Session: the click discloses the row and puts the detail on the
    /// stage, and a repeat click re-raises the same intent instead of folding.
    expect(container.querySelector(".task-children")).toBeNull();
    const row = () => container.querySelector<HTMLButtonElement>(".task-item")!;
    await act(async () => row().click());
    expect(openTaskDetail).toHaveBeenCalledWith("task-1");
    expect(container.querySelector(".task-children")).not.toBeNull();
    expect(readTaskCollapsed("project-1", "task-1", true)).toBe(false);
    await act(async () => row().click());
    expect(openTaskDetail).toHaveBeenCalledTimes(2);
    expect(selectSession).not.toHaveBeenCalled();
    expect(container.querySelector(".task-open-hint")?.textContent).toBe("Open details");

    /// A live agent takes the click over: the card is the way into its
    /// terminal, from the row and from the card surface around it alike.
    const agent = agentSession("live-agent");
    await act(async () => root.render(createElement(TaskRail, {
      ...railProps({ openTaskDetail, sessions: [agent], statuses: [agentStatus(agent.id, "working")] }),
      selectSession,
    })));
    expect(container.querySelector(".task-open-hint")?.textContent).toBe("Open Codex");
    await act(async () => row().click());
    expect(selectSession).toHaveBeenCalledWith(agent.id);
    await act(async () => container.querySelector<HTMLElement>(".task-group.focused")!.click());
    expect(selectSession).toHaveBeenCalledTimes(2);
    /// Clicks that land on a real control keep their own meaning.
    await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Open details for Compact launchers"]')!.click());
    expect(openTaskDetail).toHaveBeenCalledTimes(3);
    expect(selectSession).toHaveBeenCalledTimes(2);
    /// A double click reaches the detail page even while a live agent owns the
    /// single click.
    await act(async () => row().dispatchEvent(new MouseEvent("dblclick", { bubbles: true })));
    expect(openTaskDetail).toHaveBeenCalledTimes(4);

    await act(async () => root.unmount());
    container.remove();
    window.localStorage.removeItem("termloop.taskCollapse.v1");
    delete (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT;
  });
});

describe("withoutPlaybookEvaluators", () => {
  it("drops Playbook evaluator Sessions so Task cards never list them", () => {
    const lead = { id: "lead", process: { template_ref: "builtin.agent.task-kickoff" } } as Session;
    const fork = { id: "fork", process: { template_ref: "builtin.agent.task-kickoff" } } as Session;
    const sessionsById = new Map([[lead.id, lead], [fork.id, fork]]);
    expect([...withoutPlaybookEvaluators(sessionsById, [{ sessionId: "fork" }, { sessionId: null }]).keys()]).toEqual(["lead"]);
    expect(withoutPlaybookEvaluators(sessionsById, [{ sessionId: null }])).toBe(sessionsById);
  });

  it("drops an evaluator Session the runtime evaluation list does not name yet or anymore", () => {
    const lead = { id: "lead", process: { template_ref: "builtin.agent.task-kickoff" } } as Session;
    const evaluator = { id: "evaluator", process: { template_ref: "builtin.agent.playbook-evaluator" } } as Session;
    const sessionsById = new Map([[lead.id, lead], [evaluator.id, evaluator]]);
    expect([...withoutPlaybookEvaluators(sessionsById, []).keys()]).toEqual(["lead"]);
  });
});
