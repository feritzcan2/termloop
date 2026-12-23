import type { AgentWorkDto } from "@termloop/contract/current";
import type { AgentWorkPort, WorkResult } from "../../state/agent-work.js";
import { FIXTURE_ADMIN } from "./fixture-data.js";

/** Two requests of the payments Project: one at work, one that became a pull request. */
export function fixtureWork(projectId: string, now: number): AgentWorkDto[] {
  if (projectId !== "proj-payments") return [];
  const common = { projectId, requestedBy: FIXTURE_ADMIN, baseBranch: "development", teamAgentId: "agent-code-fixer", teamAgentName: "Code Fixer" } as const;
  return [
    {
      ...common, id: "work-refund-reason", source: "dashboard", title: "Show the refund reason on receipts",
      instructions: "Receipts of refunded payments should name the reason the merchant chose.\nLeave the PDF layout alone.",
      createdAtEpochMs: now - 12 * 60_000, startedAtEpochMs: now - 11 * 60_000, state: "working",
      commands: { ran: 4, failed: 1, lastExitCode: 0 },
    },
    {
      ...common, id: "work-retry-header", source: "cli", title: "Send Retry-After when the limiter refuses",
      instructions: "Answer 429 with a Retry-After header in whole seconds.",
      createdAtEpochMs: now - 26 * 3_600_000, startedAtEpochMs: now - 26 * 3_600_000 + 40_000, finishedAtEpochMs: now - 25.7 * 3_600_000, state: "pushedAndOpened",
      branch: "termloop/4b1d9e02-send-retry-after-when-the-limiter", pushedCommit: "9d5ed678fe57bcca610140957afab571d3b2c1a0", pullRequestNumber: 1190,
      summary: "Added the header to the rate limiter's refusal and a test for it.",
      commands: { ran: 9, failed: 2, lastExitCode: 0 },
    },
  ];
}

/** Work requests in memory. Nothing runs them, so a new one stays queued. */
export function fixtureAgentWork(admin: boolean, agentName: (id: string) => string): AgentWorkPort & Readonly<{ all: () => readonly AgentWorkDto[] }> {
  const lists = new Map<string, AgentWorkDto[]>();
  const listOf = (projectId: string) => {
    const list = lists.get(projectId) ?? fixtureWork(projectId, Date.now());
    lists.set(projectId, list);
    return list;
  };
  const settle = <T>(value: WorkResult<T>) => new Promise<WorkResult<T>>((resolve) => setTimeout(() => resolve(value), 200));
  const refused = { ok: false, message: "This device can only view, so it cannot ask agents for work." } as const;
  return {
    all: () => {
      listOf("proj-payments");
      return [...lists.values()].flat();
    },
    start: (requestId, { projectId, ...draft }) => {
      if (!admin) return settle(refused);
      const known = listOf(projectId).find((work) => work.id === requestId);
      const work: AgentWorkDto = known ?? {
        ...draft, id: requestId, projectId, source: "dashboard", requestedBy: FIXTURE_ADMIN, teamAgentName: agentName(draft.teamAgentId),
        createdAtEpochMs: Date.now(), state: "queued", waitReason: "evaluationCapacity",
      };
      if (!known) lists.set(projectId, [work, ...listOf(projectId)]);
      return settle({ ok: true, value: work });
    },
    cancel: (projectId, id) => {
      const work = listOf(projectId).find((value) => value.id === id);
      if (!admin || !work) return settle(refused);
      const { waitReason: _wait, ...rest } = work;
      const cancelled: AgentWorkDto = { ...rest, state: "cancelled", finishedAtEpochMs: Date.now() };
      lists.set(projectId, listOf(projectId).map((value) => value === work ? cancelled : value));
      return settle({ ok: true, value: cancelled });
    },
  };
}
