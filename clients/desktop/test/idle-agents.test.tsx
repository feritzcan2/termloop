// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { AgentStatus, Session, Task, WorkflowExecution } from "../src/renderer/model.js";
import { closeIdleAgents, findIdleAgents, selectIdleAgents } from "../src/renderer/composition/idle-agents.js";
import { IdleAgentSettings, type IdleAgentActions } from "../src/renderer/ui/IdleAgentSettings.js";

const HOUR = 3_600_000;
const NOW = 1_000 * HOUR;

function agent(id: string, overrides: Partial<Session> = {}, template = "builtin.agent.interactive"): Session {
  return { id, project_id: "p1", name: id, kind: "Agent", lifecycle_state: "running", runtime_epoch: 1,
    archived_at_epoch_ms: null, resume_failure_reason: null, retryable: false, closable: false, forkable: false,
    ask_to_source_session_id: null, run_configuration_id: null,
    process: { program: "codex", args: [], cwd: "/repo", agent_id: "codex", template_ref: template, template_version: 1 },
    ...overrides } as Session;
}
function status(sessionId: string, hoursAgo: number | null, overrides: Partial<AgentStatus> = {}): AgentStatus {
  return { sessionId, status: "idle", source: "hook", observedAtEpochMs: NOW,
    lastActivityAtEpochMs: hoursAgo === null ? null : NOW - hoursAgo * HOUR, ...overrides } as AgentStatus;
}
const select = (sessions: Session[], statuses: AgentStatus[], executions: WorkflowExecution[] = [], tasks: Task[] = []) =>
  selectIdleAgents(sessions, statuses, tasks, executions, 5 * HOUR, NOW).map((session) => session.id);

describe("idle Agent selection", () => {
  it("takes Agents of every project unused for at least the given time", () => {
    expect(select(
      [agent("exact"), agent("other", { project_id: "p2" }), agent("recent"),
        agent("stopped", { lifecycle_state: "exited", closable: true })],
      [status("exact", 5), status("other", 9), status("recent", 4.9), status("stopped", 8, { status: "exited" })],
    )).toEqual(["exact", "other", "stopped"]);
  });

  it("keeps Agents that may still act or whose last use is unknown", () => {
    const states: AgentStatus[] = [
      status("working", 9, { status: "working" }), status("compacting", 9, { status: "compacting" }),
      status("unobserved", 9, { status: "unknown" }), status("never", null),
      status("waiting", 9, { pendingWakes: { backgroundTasks: 1, scheduledWakes: 0 } }),
    ];
    expect(select([...states.map((value) => agent(value.sessionId)), agent("no-status")], states)).toEqual([]);
  });

  it("keeps terminals, archived Agents and Agents the daemon runs", () => {
    const sessions = [
      agent("terminal", { kind: "Terminal" }), agent("archived", { archived_at_epoch_ms: 1 }),
      agent("steward", {}, "builtin.steward.executor"), agent("worker", {}, "builtin.worker.executor"),
      agent("evaluator", {}, "builtin.agent.playbook-evaluator"),
    ];
    expect(select(sessions, sessions.map((session) => status(session.id, 9)))).toEqual([]);
  });

  it("keeps the source of a helper still in use, and members of an unfinished workflow", () => {
    const helper = agent("helper", { ask_to_source_session_id: "source" });
    expect(select([agent("source"), helper], [status("source", 9), status("helper", 9, { status: "working" })])).toEqual([]);
    expect(select([agent("source"), helper], [status("source", 9), status("helper", 9)])).toEqual(["source", "helper"]);
    const run = { status: "paused", taskId: null, coordinatorSessionId: "lead", participants: [{ stepId: "s", sessionId: "member" }] } as unknown as WorkflowExecution;
    const pair = [agent("lead"), agent("member")];
    const old = [status("lead", 9), status("member", 9)];
    expect(select(pair, old, [run])).toEqual([]);
    expect(select(pair, old, [{ ...run, status: "completed" }])).toEqual(["lead", "member"]);
    expect(select(pair, old, [{ ...run, status: "completed", taskId: "t1" }])).toEqual([]);
  });

  it("keeps every Agent inside a Task, and the helpers it asked", () => {
    const at = (cwd: string) => ({ process: { ...agent("x").process, cwd } });
    const task = { id: "t1", worktree: { path: "/wt/one" },
      worktree_presence: { attached_sessions: [{ session_id: "present" }] } } as unknown as Task;
    const sessions = [
      agent("present"), agent("root", { ...at("/wt/one"), lifecycle_state: "exited", closable: true }),
      agent("below", at("/wt/one/src")), agent("helper", { ask_to_source_session_id: "root" }),
      agent("sibling", at("/wt/one-more")), agent("project"),
    ];
    expect(select(sessions, sessions.map((session) => status(session.id, 9)), [], [task])).toEqual(["sibling", "project"]);
  });
});

describe("closing idle Agents", () => {
  beforeEach(() => { vi.useFakeTimers(); vi.setSystemTime(NOW); });
  afterEach(() => vi.useRealTimers());
  function fixture() {
    const statuses = [status("a", 9), status("b", 9), status("c", 9)];
    const api = {
      projectList: vi.fn(async () => [{ id: "p1", name: "Shop" }] as never),
      sessionList: vi.fn(async () => [agent("a"), agent("b"), agent("c")]),
      agentStatusList: vi.fn(async () => statuses),
      taskList: vi.fn(async (): Promise<Task[]> => []),
      workflowConfigurationList: vi.fn(async () => ({ configurations: [], executions: [], stateRevision: 1 })),
    };
    return { api, statuses };
  }

  it("names each Agent with its project", async () => {
    expect((await findIdleAgents(fixture().api, 5))[0]).toEqual({ id: "a", name: "a", projectName: "Shop", lastActivityAtEpochMs: NOW - 9 * HOUR });
  });

  it("closes only confirmed Agents, skips one used meanwhile and reports failures", async () => {
    const { api, statuses } = fixture();
    const dismiss = vi.fn(async (session: Session) => {
      if (session.id === "a") { statuses[1] = status("b", 0); throw new Error("refused"); }
    });
    expect(await closeIdleAgents(api, 5, ["a", "b"], dismiss)).toEqual({ closed: 0, skipped: 1, failures: ["a: refused"] });
    expect(dismiss.mock.calls.map(([session]) => session.id)).toEqual(["a"]);
  });

  it("skips a confirmed Agent whose Task is found in the fresh reading", async () => {
    const { api } = fixture();
    api.taskList.mockResolvedValue([{ id: "t1", worktree: { path: "/repo" } } as unknown as Task]);
    const dismiss = vi.fn(async () => {});
    expect(await closeIdleAgents(api, 5, ["a"], dismiss)).toEqual({ closed: 0, skipped: 1, failures: [] });
    expect(dismiss).not.toHaveBeenCalled();
    expect(api.taskList).toHaveBeenCalledWith("p1", undefined, "all");
  });

  it("stops when the current state cannot be read", async () => {
    const { api } = fixture();
    api.agentStatusList.mockRejectedValue(new Error("offline"));
    const dismiss = vi.fn(async () => {});
    const result = await closeIdleAgents(api, 5, ["a", "b"], dismiss);
    expect(dismiss).not.toHaveBeenCalled();
    expect(result.failures).toEqual(["Stopped before closing the rest: offline"]);
  });
});

describe("idle Agent settings", () => {
  let host: HTMLDivElement;
  let root: Root;
  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    host = document.createElement("div"); document.body.append(host); root = createRoot(host);
  });
  afterEach(async () => {
    await act(async () => root.unmount()); host.remove();
    delete (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT;
  });
  const type = (value: string) => act(async () => {
    const input = host.querySelector("input")!;
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  const submit = () => host.querySelector<HTMLButtonElement>('button[type="submit"]')!;

  it("closes nothing until the listed Agents are confirmed", async () => {
    const actions: IdleAgentActions = {
      find: vi.fn(async () => [{ id: "a", name: "Fix login", projectName: "Shop", lastActivityAtEpochMs: Date.now() - 50 * HOUR }]),
      close: vi.fn(async () => ({ closed: 1, skipped: 0, failures: [] })),
    };
    await act(async () => root.render(<IdleAgentSettings actions={actions} profileId="local" />));
    await type("0");
    expect(submit().disabled).toBe(true);
    await type("6");
    await act(async () => submit().click());
    expect(actions.find).toHaveBeenCalledWith("local", 6);
    expect(actions.close).not.toHaveBeenCalled();
    expect(host.querySelector("h5")?.textContent).toBe("Shop1");
    expect(host.querySelector("li")?.textContent).toBe("Fix login2d");
    await act(async () => host.querySelector<HTMLButtonElement>(".danger-button")!.click());
    expect(actions.close).toHaveBeenCalledWith("local", 6, ["a"]);
    expect(host.querySelector('[role="status"]')?.textContent).toBe("Closed 1 Agent.");
  });

  it("keeps Agents removed from the list open", async () => {
    const found = ["a", "b"].map((id, index) => ({ id, name: `Agent ${id}`, projectName: "Shop", lastActivityAtEpochMs: index + 1 }));
    const actions: IdleAgentActions = {
      find: vi.fn(async () => found), close: vi.fn(async () => ({ closed: 1, skipped: 0, failures: [] })),
    };
    await act(async () => root.render(<IdleAgentSettings actions={actions} profileId="local" />));
    const remove = (name: string) => act(async () => host.querySelector<HTMLButtonElement>(`[aria-label="Keep ${name} open"]`)!.click());
    await act(async () => submit().click());
    await remove("Agent a");
    expect(document.activeElement?.getAttribute("aria-label")).toBe("Keep Agent b open");
    expect(host.querySelector(".danger-button")?.textContent).toBe("Close 1 Agent");
    await act(async () => host.querySelector<HTMLButtonElement>(".danger-button")!.click());
    expect(actions.close).toHaveBeenCalledWith("local", 24, ["b"]);

    await act(async () => submit().click());
    await remove("Agent a");
    await remove("Agent b");
    expect(host.querySelector(".danger-button")).toBeNull();
    expect(actions.close).toHaveBeenCalledTimes(1);
  });
});
