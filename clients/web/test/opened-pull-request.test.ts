import type { AgentWorkDto, PlaybookActionRunDto, PlaybookMilestoneDto } from "@termloop/contract/current";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { findChange } from "../src/renderer/model/board-model.js";
import { sideActions } from "../src/renderer/model/flow-actions.js";
import { saidOf } from "../src/renderer/model/flow-words.js";
import { workView } from "../src/renderer/model/work-model.js";
import { stepFacts } from "../src/renderer/model/workflow-facts.js";
import { attentionLabel } from "../src/renderer/model/workflow-proposal.js";
import { fixtureWork } from "../src/renderer/transport/fixture/fixture-agent-work.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { ChangeDetailView } from "../src/renderer/ui/ChangeDetail.js";

const NOW = Date.UTC(2026, 11, 23, 12, 0);
const TASK = "task-webhook";
const FIX = "task-ledger";
const PULL = { number: 31, url: "https://github.com/acme/widgets/pull/31", baseBranch: "development", state: "open" as const, shared: false };

function run(change: Partial<PlaybookActionRunDto>): PlaybookActionRunDto {
  return {
    id: "run-1", taskId: TASK, milestoneId: "pr-review", milestoneTitle: "PR review", kind: "pullRequest", answer: "no", waits: true, holds: true,
    name: "Opens a fix pull request", headCommit: "a".repeat(40), state: "done", createdAtEpochMs: NOW - 60_000, ...change,
  };
}

function page(runs: PlaybookActionRunDto[], task = TASK, perChange = false) {
  const base = demoSnapshot(NOW);
  const change = findChange({
    ...base,
    projects: base.projects.map((value) => value.project.id !== "proj-payments" ? value : {
      ...value,
      playbook: { ...value.playbook!, ...(perChange ? { changePath: "pullRequestPerChange" as const } : {}) },
      runtime: { ...value.runtime!, actionRuns: runs },
    }),
  }, "proj-payments", task)!;
  return { change, html: renderToStaticMarkup(createElement(ChangeDetailView, { change, now: NOW })) };
}

describe("a pull request a step opened", () => {
  it("is named on the change it is for, with what the change does meanwhile", () => {
    const open = page([run({ pullRequest: PULL })]);
    expect(open.html).toContain(`<a href="${PULL.url}" target="_blank" rel="noopener noreferrer nofollow">Fix: #31</a>`);
    expect(open.html).toContain("This change waits until it is merged.");
    expect(open.html).not.toContain("They belong together");
    expect(open.change.attention).toBeNull();
    const { holds: _held, ...ended } = run({ pullRequest: { ...PULL, state: "merged", shared: true } });
    expect(page([ended]).html).toContain("The step is asked again with it. It was opened for another change that failed on the same branch.");
    const { holds: _none, ...written } = run({ answer: "yes", waits: false, pullRequest: PULL });
    const goesOn = page([written]).html;
    expect(goesOn).toContain("Pull request: #31");
    expect(goesOn).toContain("This change does not wait for it.");
    expect(page([run({ pullRequest: { ...PULL, url: "javascript:alert(1)" } })]).html).not.toContain("javascript:");
  });

  it("says on both changes that they belong together when each needs its own next pull request", () => {
    const pullRequest = { ...PULL, taskId: FIX };
    expect(page([run({ pullRequest })], TASK, true).html).toContain("Do not take one there without the other.");
    const fix = page([run({ pullRequest })], FIX, true).html;
    expect(fix).toMatch(/Fixes <a href="[^"]*task-webhook"/);
    expect(fix).toContain("They belong together");
    expect(page([run({ pullRequest })], FIX).html).not.toContain("They belong together");
  });

  it("says why there is none, and asks a person only when one is needed", () => {
    const { holds: _held, ...ended } = run({ reason: "notCausedByChange", message: "The server was down." });
    const elsewhere = page([ended]).html;
    expect(elsewhere).toContain("this change did not cause the problem, so nothing was opened. A person decides.");
    expect(elsewhere).toContain("The server was down.");
    expect(page([run({ state: "waiting", reason: "runEnvironmentOff" })]).html).toContain("This Project has no run environment turned on.");
    expect(page([run({ state: "waiting", reason: "runEnvironmentOff" })]).change.attention?.kind).toBe("blocked");
    expect(page([run({ state: "waiting", reason: "behindAnother" })]).change.attention).toBeNull();
    expect(page([run({ pullRequest: { ...PULL, state: "closedUnmerged" } })]).change.attention?.label).toContain("A person decides");
    expect(page([run({ state: "running", waitReason: "evaluationCapacity" })]).html).toContain("It starts when one is free.");
  });

  it("is told in the workflow, and in a proposal with everything an admin has to know", () => {
    const base = demoSnapshot(NOW).projects.find((value) => value.project.id === "proj-payments")!.playbook!.milestones[0]!;
    const action = { kind: "pullRequest" as const, name: "Writes the documentation", teamAgentId: "writer", instructions: "Describe it.", waits: false };
    const step: PlaybookMilestoneDto = { ...base, onYesActions: [action], onNoActions: [{ ...action, name: "Opens a fix pull request", waits: true }] };
    const agents = [{ id: "writer", name: "Writer", provider: "codex" as const }];
    expect(sideActions(step, "no", agents, null)).toMatchObject([{ form: "agent", sign: "codex", title: "Opens a fix pull request", lines: ["Writer", "Opens a PR, the change waits"], back: "opens a new pull request" }]);
    expect(saidOf([step], 0, agents)).toContain('After a yes, Writer does "Writes the documentation" and TermLoop opens a pull request with it; the change does not wait for it.');
    expect(stepFacts([step], 0, agents)).toContainEqual({ label: "Opens a pull request on no", text: "Writer: Opens a fix pull request" });
    const told = attentionLabel({ kind: "opensPullRequest", milestoneTitle: "It works", answer: "no", teamAgentName: "Writer", actionName: "Opens a fix pull request", waits: true, needs: ["runEnvironment", "githubConnection"] });
    expect(told).toBe('Opens pull requests by itself when "It works" is answered no: Writer does "Opens a fix pull request", and the change waits until that pull request is merged. Everyone who can see the repository can see them. TermLoop never merges them. It cannot work yet: this Project needs a run environment that is turned on and a GitHub App or access token that may write.');
  });

  it("is work the workflow asked for", () => {
    const project = demoSnapshot(NOW).projects.find((value) => value.project.id === "proj-payments")!;
    const work: AgentWorkDto = { ...fixtureWork("proj-payments", NOW)[0]!, source: "workflow", state: "nothingToSubmit", workflow: { milestoneTitle: "It works", answer: "no", pullRequestNumber: 7 }, finding: "unsure", detail: "Two causes fit." };
    expect(workView(work, project)).toMatchObject({ askedBy: 'the workflow, after "It works" was answered no for #7', detail: "It could not tell what caused the problem. Two causes fit." });
  });
});
