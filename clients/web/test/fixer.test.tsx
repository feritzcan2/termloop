import type { PlaybookFixerRunDto, TeamAgentDto } from "@termloop/contract/current";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { findChange, projectBoard } from "../src/renderer/model/board-model.js";
import { fixerRuns } from "../src/renderer/model/team-model.js";
import type { TeamsSnapshot } from "../src/renderer/state/teams-snapshot.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { ChangeCard, ChangeRow } from "../src/renderer/ui/Board.js";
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

  it("says that an agent only reads here, and that an answer was given that way, without asking a person", () => {
    const base = demoSnapshot(NOW);
    const change = (step: boolean, answer: boolean) => findChange({ ...base, projects: base.projects.map((value) => value.project.id !== "proj-payments" ? value : {
      ...value,
      runtime: { ...value.runtime!, steps: value.runtime!.steps.map((entry) => entry.milestoneId !== "pr-review" ? entry : {
        ...entry, ...(step ? { readingOnly: true } : {}), progress: entry.progress.map((progress) => ({ ...progress, ...(answer ? { readingOnly: true } : {}) })),
      }) },
    }) }, "proj-payments", "task-ledger")!;
    const html = (value: ReturnType<typeof change>) => renderToStaticMarkup(createElement(ChangeDetailView, { change: value, now: NOW }));
    expect(html(change(true, false))).toContain("This agent runs no tests or other commands here, because the Project has no run environment turned on");
    expect(html(change(false, true))).toContain("The agent ran no tests or other commands for this answer, because the Project had no run environment turned on");
    expect(html(change(false, false))).not.toContain("run environment");
    expect(change(true, true).attention).toBeNull();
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

describe("a pushed fix where the change is read", () => {
  const PUSHED = "b".repeat(40);
  const COMMIT_URL = `https://github.com/acme/payments-api/commit/${PUSHED}`;
  const pushed = (change: Partial<PlaybookFixerRunDto> = {}) => run({
    outcome: "pushed", finishedAtEpochMs: NOW - 5 * 60_000, pushedCommit: PUSHED, summary: "Check the bound", commands: { ran: 2, failed: 0, lastExitCode: 0 }, ...change,
  });

  it("is told above the evidence of a step the change has passed, whether or not the step still names the fixer", () => {
    for (const named of [true, false]) {
      const value = snapshot([pushed({ taskId: "task-payout" })], undefined, named);
      const change = findChange(value, "proj-payments", "task-payout")!;
      expect(change.steps[0]).toMatchObject({ milestoneId: "pr-review", state: "passed", isCurrent: false });
      const html = renderToStaticMarkup(createElement(ChangeDetailView, { change, now: NOW }));
      expect(html.indexOf("<strong>Fixed by Mender</strong>")).toBeGreaterThan(-1);
      expect(html.indexOf("Fixed by Mender")).toBeLessThan(html.indexOf("Endpoint, schema and tests reviewed"));
      for (const text of ["Check the bound", `href="${COMMIT_URL}"`, ">bbbbbbb</a>", "Ran 2 commands, last exit 0", "5m ago"]) expect(html).toContain(text);
      // Told once: no list repeats a single run.
      expect(html).not.toContain("Fixer runs");
    }
  });

  it("stays visible when a later attempt pushed nothing", () => {
    const html = page(snapshot([run({ id: "run-2", attempt: 2, startedAtEpochMs: NOW, outcome: "nothingPushed", reason: "No change was made" }), pushed()]));
    for (const text of ["Fixed by Mender", "Fixer runs", "Pushed nothing", "No change was made"]) expect(html).toContain(text);
  });

  it("is not lost when its step has left the Playbook", () => {
    const html = page(snapshot([pushed({ milestoneId: "old-review", milestoneTitle: "Old review" })]));
    for (const text of ["no longer in this Playbook", "Old review", "Fixed by Mender", COMMIT_URL]) expect(html).toContain(text);
  });

  it("links only to the pull request's own repository", () => {
    const value = snapshot([pushed({ summary: "See https://evil.example/x" })]);
    const withRepository = (change: (candidate: TeamsSnapshot["projects"][number]["pullRequestCandidates"][number]) => object | null): TeamsSnapshot => ({
      ...value,
      projects: value.projects.map((project) => ({ ...project, pullRequestCandidates: project.pullRequestCandidates.flatMap((candidate) => {
        const changed = change(candidate);
        return changed ? [{ ...candidate, ...changed }] : [];
      }) })),
    });
    expect(page(value)).not.toContain('href="https://evil');
    for (const other of [withRepository(() => null), withRepository(() => ({ repositoryName: "../x" }))]) {
      const html = page(other);
      expect(html).not.toContain("/commit/");
      expect(html).toContain("bbbbbbb");
    }
  });
});

describe("a fix in the list of changes", () => {
  const shown = (runs: PlaybookFixerRunDto[]) => {
    const change = projectBoard(snapshot(runs).projects.find((value) => value.project.id === "proj-payments")!).columns.flatMap((column) => column.changes).find((value) => value.taskId === TASK)!;
    return [ChangeRow, ChangeCard].map((view) => renderToStaticMarkup(createElement(view, { change, now: NOW })));
  };
  const pushed = run({ outcome: "pushed", finishedAtEpochMs: NOW, pushedCommit: "b".repeat(40) });

  it("is one chip, and a fixer at work now comes first", () => {
    const failed = run({ id: "run-2", attempt: 2, startedAtEpochMs: NOW, outcome: "nothingPushed" });
    const working = run({ id: "run-3", attempt: 3, startedAtEpochMs: NOW + 1 });
    for (const [runs, label] of [
      [[pushed], "Fixed by Mender"],
      [[failed, pushed], "Fixed by Mender"],
      [[working, failed, pushed], "Mender working"],
      [[pushed, working], "Mender working"],
    ] as const) {
      for (const html of shown([...runs])) {
        expect(html).toContain(`>${label}</span>`);
        expect(html.match(/fix-chip/g)).toHaveLength(1);
      }
    }
  });

  it("is absent without a fix, and shows the agent's name as text", () => {
    for (const runs of [[], [run({ outcome: "nothingPushed" })]]) for (const html of shown(runs)) expect(html).not.toContain("fix-chip");
    for (const html of shown([{ ...pushed, teamAgentName: "<b>x</b>\u202e" }])) {
      expect(html).toContain("Fixed by &lt;b&gt;x&lt;/b&gt;");
      expect(html).not.toMatch(/<b>|\u202e/);
    }
  });

  it("is in the fixture dashboard", () => {
    const board = projectBoard(demoSnapshot(NOW).projects.find((value) => value.project.id === "proj-payments")!);
    expect(board.columns.flatMap((column) => column.changes).filter((change) => change.fix).map((change) => [change.taskId, change.fix!.label])).toEqual([["task-payout", "Fixed by Code Fixer"]]);
  });
});
