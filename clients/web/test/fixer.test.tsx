import type { PlaybookFixerRunDto, TeamAgentDto } from "@termloop/contract/current";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { findChange } from "../src/renderer/model/board-model.js";
import { fixerRuns } from "../src/renderer/model/team-model.js";
import type { TeamsSnapshot } from "../src/renderer/state/teams-snapshot.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { ChangeDetailView } from "../src/renderer/ui/ChangeDetail.js";

const NOW = Date.UTC(2026, 11, 22, 12, 0);
const TASK = "task-webhook";
const HEAD = "a".repeat(40);
const FIXER = { id: "agent-fixer", name: "Mender", permission: "write", attachments: [] } as unknown as TeamAgentDto;

function run(change: Partial<PlaybookFixerRunDto>): PlaybookFixerRunDto {
  return {
    id: "run-1", taskId: TASK, milestoneId: "pr-review", milestoneTitle: "PR review", teamAgentId: FIXER.id, teamAgentName: "Mender",
    headCommit: HEAD, attempt: 1, startedAtEpochMs: NOW - 60_000, outcome: "inProgress", ...change,
  };
}

function snapshot(runs: PlaybookFixerRunDto[], wait?: "githubAppContentsRead", named = true): TeamsSnapshot {
  const base = demoSnapshot(NOW);
  return {
    ...base,
    teamAgents: { ...base.teamAgents!, agents: [...base.teamAgents!.agents, FIXER] },
    projects: base.projects.map((value) => value.project.id !== "proj-payments" ? value : {
      ...value,
      playbook: { ...value.playbook!, milestones: value.playbook!.milestones.map((milestone) => named && milestone.id === "pr-review" ? { ...milestone, fixerTeamAgentId: FIXER.id } : milestone) },
      runtime: { ...value.runtime!, fixerRuns: runs, ...(wait ? { fixerWaits: [{ taskId: TASK, milestoneId: "pr-review", headCommit: HEAD, reason: wait }] } : {}) },
    }),
  };
}

const page = (value: TeamsSnapshot) => renderToStaticMarkup(createElement(ChangeDetailView, { change: findChange(value, "proj-payments", TASK)!, now: NOW }));

describe("a step's fixer on the change page", () => {
  it("shows who fixes the step and each run with its outcome", () => {
    const html = page(snapshot([
      run({ id: "run-2", attempt: 2, outcome: "nothingPushed", finishedAtEpochMs: NOW, reason: ".github/ci.yml is protected" }),
      run({ outcome: "pushed", finishedAtEpochMs: NOW, pushedCommit: "b".repeat(40), summary: "Check the bound" }),
    ]));
    for (const text of ["<strong>Mender</strong>", "Pushed nothing", ".github/ci.yml is protected", "attempt 2", "Pushed a commit", "bbbbbbb", "Check the bound"]) expect(html).toContain(text);
  });

  it("shows what the server recorded about each run's commands", () => {
    const pushed = { outcome: "pushed", finishedAtEpochMs: NOW, pushedCommit: "b".repeat(40), summary: "Check the bound" } as const;
    for (const [commands, text] of [
      [{ ran: 3, failed: 0, lastExitCode: 0 }, "Ran 3 commands, last exit 0"],
      [{ ran: 1, failed: 1 }, "Ran 1 command, 1 failed, last timed out"],
      [{ ran: 0, failed: 0 }, "Ran no commands"],
    ] as const) {
      const value = snapshot([run({ ...pushed, commands })]);
      expect(page(value)).toContain(text);
      expect(fixerRuns(value, FIXER.id)[0]?.commands).toBe(text);
    }
    expect(page(snapshot([run(pushed)]))).not.toMatch(/Ran (no|\d)/);
  });

  it("says what to change while the fixer cannot start", () => {
    expect(page(snapshot([], "githubAppContentsRead"))).toContain("Raise Contents to &quot;Read and write&quot;");
  });

  it("shows nothing for a step without one, and treats agent text as untrusted", () => {
    expect(page(snapshot([], undefined, false))).not.toContain("step-fixer");
    const html = page(snapshot([run({ outcome: "nothingPushed", finishedAtEpochMs: NOW, reason: "<img src=x>\u202e", teamAgentName: "<b>x</b>" })], undefined, false));
    expect(html).not.toMatch(/<img|<b>|\u202e/);
  });

  it("lists the runs on the agent's own page", () => {
    const [shown, ...rest] = fixerRuns(snapshot([run({ outcome: "pushed", finishedAtEpochMs: NOW, pushedCommit: "b".repeat(40), summary: "Check the bound" })]), FIXER.id);
    expect(rest).toEqual([]);
    expect(shown).toMatchObject({ taskId: TASK, label: "Pushed a commit", evidence: "bbbbbbb: Check the bound" });
  });
});
