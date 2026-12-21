import type { SessionDto } from "@termloop/contract/current";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { findChange } from "../src/renderer/model/board-model.js";
import { changeSessions } from "../src/renderer/model/session-model.js";
import type { TeamsProjectSnapshot } from "../src/renderer/state/teams-snapshot.js";
import { DASHBOARD_METHODS } from "../src/renderer/transport/daemon/daemon-snapshot.js";
import { createTerminalViewers } from "../src/renderer/terminal/terminal-viewer.js";
import { createFixtureTerminalSource } from "../src/renderer/transport/fixture/fixture-terminal.js";
import { fixtureSessionId } from "../src/renderer/transport/fixture/fixture-builders.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { ChangeDetailView } from "../src/renderer/ui/ChangeDetail.js";
import { TerminalsSection, TerminalWatchView } from "../src/renderer/ui/TerminalPanel.js";

const NOW = Date.UTC(2026, 11, 21, 12, 0);
const EVALUATOR = "aaaaaaaa-0000-4000-8000-000000000001";
const FORK_SOURCE = "aaaaaaaa-0000-4000-8000-000000000002";
const REPORTER = "aaaaaaaa-0000-4000-8000-000000000003";
const TERMINAL = "aaaaaaaa-0000-4000-8000-000000000004";
const OTHER_TASK = "aaaaaaaa-0000-4000-8000-000000000005";
const STRAY = "aaaaaaaa-0000-4000-8000-000000000006";

function session(id: string, patch: Partial<SessionDto> = {}): SessionDto {
  return {
    id, project_id: "p1", name: null, kind: "Agent",
    process: { program: "claude", args: [], cwd: "/repo", agent_id: null, template_ref: null, template_version: null },
    lifecycle_state: "running", runtime_epoch: 3, archived_at_epoch_ms: null, resume_failure_reason: null,
    retryable: false, closable: true, forkable: false, ask_to_source_session_id: null, run_configuration_id: null,
    ...patch,
  };
}

function snapshot(): TeamsProjectSnapshot {
  const base = demoSnapshot(NOW).projects[0]!;
  const milestone = base.playbook!.milestones[0]!;
  return {
    ...base,
    runtime: {
      ...base.runtime!,
      evaluations: [
        { routineId: milestone.routineId, taskId: "t1", mode: "taskAgentFork", sessionId: EVALUATOR, sourceSessionId: FORK_SOURCE, reason: null },
        { routineId: milestone.routineId, taskId: "t2", mode: "freshEvaluator", sessionId: OTHER_TASK, sourceSessionId: null, reason: null },
        { routineId: milestone.routineId, taskId: "t1", mode: "waitingForTaskAgent", sessionId: null, sourceSessionId: "not-a-uuid", reason: "noUnambiguousTaskAgent" },
      ],
      steps: base.runtime!.steps.map((step, index) => index === 0
        ? { ...step, routineId: milestone.routineId, agentReports: [{ taskId: "t1", sessionId: REPORTER, status: "reached" as const, evidence: "done", reportedAtEpochMs: NOW }] }
        : step),
    },
    tasks: [{
      ...base.tasks[0]!,
      id: "t1",
      worktree_presence: {
        observation_sequence: 1, observed_at_epoch_ms: NOW, total_count: 2, terminal_count: 1, agent_count: 1, truncated: false,
        attached_sessions: [{ session_id: TERMINAL, kind: "Terminal" }, { session_id: EVALUATOR, kind: "Agent" }],
      },
    }],
    sessions: [
      session(EVALUATOR, { name: "Evaluator <b>x</b>\u202E", process: { program: "claude", args: [], cwd: "/repo", agent_id: null, template_ref: "builtin.agent.playbook-evaluator", template_version: null } }),
      session(FORK_SOURCE, { lifecycle_state: "exited" }),
      session(TERMINAL, { kind: "Terminal", name: "zsh" }),
      session(OTHER_TASK),
      session(STRAY),
    ],
  };
}

describe("sessions of a change", () => {
  it("relates only what the daemon reports, evaluators first, each once", () => {
    const views = changeSessions(snapshot(), "t1");
    expect(views.map((view) => [view.sessionId, view.role])).toEqual([
      [EVALUATOR, "evaluator"],
      [FORK_SOURCE, "taskAgent"],
      [REPORTER, "taskAgent"],
      [TERMINAL, "worktreeTerminal"],
    ]);
    const evaluator = views[0]!;
    expect(evaluator.stepTitle).toBeTruthy();
    expect(evaluator.label).not.toMatch(/\u202E/);
    expect(evaluator).toMatchObject({ watchable: true, epoch: 3, lifecycle: "running" });
  });

  it("offers watching only for a running Session the server lists", () => {
    const views = new Map(changeSessions(snapshot(), "t1").map((view) => [view.sessionId, view]));
    expect(views.get(FORK_SOURCE)).toMatchObject({ watchable: false, lifecycle: "exited" });
    expect(views.get(REPORTER)).toMatchObject({ watchable: false, lifecycle: null, epoch: null, label: "Task Agent" });
  });

  it("is empty when nothing is related", () => {
    expect(changeSessions(snapshot(), "nobody")).toEqual([]);
  });

  it("reads Sessions with session.list, a ReadOnly method, and nothing that writes", () => {
    expect(DASHBOARD_METHODS).toContain("session.list");
    expect(DASHBOARD_METHODS.filter((method) => /launch|input|resize|focus|close|kill|write|send/i.test(method))).toEqual([]);
  });
});

describe("terminal views", () => {
  const demo = demoSnapshot(NOW);
  const refunds = findChange(demo, "proj-payments", "task-refunds")!;

  it("lists the fixture change's evaluator and Task Agent", () => {
    expect(refunds.sessions.map((view) => [view.sessionId, view.role])).toEqual([
      [fixtureSessionId("task-refunds", "evaluator"), "evaluator"],
      [fixtureSessionId("task-refunds", "agent"), "taskAgent"],
    ]);
  });

  it("shows the secrets notice and watch-only wording wherever terminals appear, with Watch buttons only", () => {
    const markup = renderToStaticMarkup(createElement(ChangeDetailView, { change: refunds, now: NOW, terminals: createTerminalViewers(createFixtureTerminalSource()) }));
    expect(markup).toContain("Terminal output may contain secrets");
    expect(markup).toContain("visible to everyone who can sign in to this server");
    expect(markup).toContain("Watch-only.");
    expect(markup).toMatch(/>Watch</);
    expect(markup).not.toMatch(/<textarea|<input|contenteditable/i);
    const viewer = renderToStaticMarkup(createElement(TerminalWatchView, { source: createTerminalViewers(createFixtureTerminalSource()), sessionId: "s", epoch: 1, title: "<b>t</b>", onClose: () => undefined }));
    expect(viewer).toContain("Terminal output may contain secrets");
    expect(viewer).toContain(">Watch-only<");
    expect(viewer).toContain("&lt;b&gt;t&lt;/b&gt;");
    expect(viewer).not.toMatch(/<textarea|<input|contenteditable/i);
  });

  it("explains when there is nothing to watch, and offers no viewer without a source", () => {
    const empty = renderToStaticMarkup(createElement(TerminalsSection, { sessions: [], source: null }));
    expect(empty).toContain("does not keep them after the check finishes");
    const noSource = renderToStaticMarkup(createElement(TerminalsSection, { sessions: refunds.sessions, source: null }));
    expect(noSource).not.toMatch(/>Watch</);
    expect(noSource).toContain("Terminal output may contain secrets");
  });
});
