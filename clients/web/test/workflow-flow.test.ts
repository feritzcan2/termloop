import { describe, expect, it } from "vitest";
import type { PlaybookMilestoneDto } from "@termloop/contract/current";
import { countFailure, evidenceSentence, findLabel, mismatchSentence } from "../src/renderer/model/change-history.js";
import { fixtureHistory } from "../src/renderer/transport/fixture/fixture-workflow.js";
import { changePathOf, pathSentence, ticketKey, type ChangePath } from "../src/renderer/model/change-path.js";
import { flowChanges, ordinal } from "../src/renderer/model/flow-changes.js";
import { decidingPullRequest, personHasTo, type LaterPullRequest } from "../src/renderer/model/later-pull-request.js";
import { sideActions } from "../src/renderer/model/flow-actions.js";
import { jobsAfter, saidOf, stepStory } from "../src/renderer/model/flow-words.js";
import { lineRows } from "../src/renderer/model/line-view.js";
import { milestone, projectSnapshot, type MilestoneSpec } from "../src/renderer/transport/fixture/fixture-builders.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import type { ReachPlace } from "../src/renderer/model/agent-reach.js";
import { answeringTools, foldedTools, type FlowTool } from "../src/renderer/model/flow-tools.js";
import { FIXTURE_JOBS } from "../src/renderer/transport/fixture/fixture-workflow.js";

const NOW = Date.UTC(2026, 11, 22, 12, 0);
const steps = (...specs: (Omit<MilestoneSpec, "title"> & { title?: string })[]): PlaybookMilestoneDto[] => specs.map((spec) => milestone({ title: spec.id, ...spec }));
const to = (id: string, baseBranch: string) => ({ id, check: { kind: "changeReachedBranch" as const, baseBranch } });
const way = (more: Partial<ChangePath> = {}): ChangePath => ({ kind: "releasePullRequest", tracked: ["dev", "master"], releases: [], unmatched: [], ...more });

describe("the way of a change", () => {
  it("gives the counted numbers for the path, each with its time and date", () => {
    const now = Date.UTC(2026, 11, 23, 12);
    const at = (kind: ChangePath["kind"], tracked = ["development", "master"]) => ({ kind, tracked });
    const second = fixtureHistory("second", now);
    expect(evidenceSentence(second, at("pullRequestPerChange"))).toBe("In the last 90 days 73 of 81 changes reached master in a second pull request. Counted on 22 Dec 2026.");
    expect(evidenceSentence(second, at("releasePullRequest"))).toContain("0 of 81 changes reached master in a release pull request");
    expect(evidenceSentence(second, at(null))).toBeNull();
    expect(evidenceSentence(fixtureHistory("single", now), at("singleBranch", ["main"]))).toBe("Since 13 Nov 2026, 187 pull requests merged into main. Not everything could be read. Counted on 22 Dec 2026.");
    expect(evidenceSentence({ ...second, hops: [{ ...second.hops[0]!, changes: 0 }] }, at("pullRequestPerChange"))).toContain("no change reached master");
    // A branch it no longer follows is no evidence for the path.
    expect(evidenceSentence(second, at("pullRequestPerChange", ["development", "main"]))).toBeNull();
    expect(mismatchSentence({ seems: "releasePullRequest", branch: "master", count: 3, sinceEpochMs: now })).toBe("This Project now seems to bring changes to master together, in release pull requests: 3 pull requests since 23 Dec 2026.");
    expect(countFailure("rateLimited")).toBe("Nothing was counted. GitHub answers no more questions for now. Send again in an hour.");
    expect(countFailure(undefined)).toContain("could not be read");
  });

  it("is what the Playbook says, and not chosen until it does", () => {
    const project = (trackedBranches: string[]) => projectSnapshot({ id: "p", name: "P", folder: "/p", pipelineName: "x", milestones: [{ id: "a", title: "A" }], changes: [], trackedBranches }, NOW);
    const open = changePathOf(project(["dev", "main"]));
    expect(open.kind).toBeNull();
    expect(pathSentence(open, ["dev", "main"])).toBe("How changes reach main is not chosen yet.");
    expect(findLabel(open, ["dev"])).toBe("Find out how changes reach main");
    // Chosen is chosen, also when no pull request carries the change.
    expect(pathSentence({ ...open, kind: "directMerge" }, ["dev", "main"])).toBe("Changes reach main by a direct merge, without a pull request.");
    const one = changePathOf(project(["main"]));
    expect([pathSentence(one, ["main"]), findLabel(one, ["main"])]).toEqual(["This Project follows one branch, main.", "Find out how changes reach main"]);
    expect(findLabel(way({ tracked: [] }), [])).toBeNull();
    expect(pathSentence(way({ tracked: ["dev"] }), ["dev"])).toContain("this Project follows only dev");
    expect(pathSentence(way(), ["dev", "staging", "master"])).toBe("Changes reach staging and master together, in a release pull request.");
  });

  it("lets the pull request the server would choose decide, and says what a person has to do", () => {
    const pull = (number: number, more: Partial<LaterPullRequest> = {}): LaterPullRequest => ({ number, url: null, branch: "master", state: "open", matchedBy: "ticket", proven: false, revertedBy: null, comparison: null, ...more });
    const compared = (result: "missing" | "unclear" | "same") => ({ comparison: { result, evidence: "x", first: null, second: null, atEpochMs: 1 } });
    const chosen = (...pulls: LaterPullRequest[]) => decidingPullRequest(pulls, "master")?.number ?? null;
    expect(chosen(pull(1, { proven: true }), pull(2), pull(3, compared("missing")))).toBe(1);
    expect(chosen(pull(2), pull(3, { state: "merged", ...compared("missing") }))).toBe(2);
    expect(chosen(pull(2, compared("missing")), pull(3, compared("unclear")))).toBe(3);
    expect(chosen(pull(2, { state: "merged", revertedBy: 9 }), pull(1, compared("unclear")))).toBe(1);
    expect(chosen(pull(2, { state: "merged", revertedBy: 9 }), pull(4, { state: "closedUnmerged" }))).toBe(2);
    expect(chosen(pull(4, { state: "closedUnmerged" }), pull(5, { branch: "other" }))).toBeNull();
    expect(personHasTo(pull(2, { state: "merged", revertedBy: 9 }))).toBe("#9 took #2 back, so the change is no longer on master. Open a new pull request to master.");
    expect(personHasTo(pull(2, compared("missing")))).toContain("Add the missing work to #2");
    expect(personHasTo(pull(2, compared("unclear")))).toContain("Compare the two pull requests yourself.");
    expect([personHasTo(pull(2)), personHasTo(pull(2, { proven: true })), personHasTo(pull(2, { proven: true, ...compared("same") }))]).toEqual([null, null, null]);
  });

  it("finds a ticket in a branch name or a title, whatever its case", () => {
    expect([ticketKey("feat/pay_79-price"), ticketKey("fix-typo", "PAY-80: Fix"), ticketKey("a-1", "release/2026-12")]).toEqual(["PAY-79", "PAY-80", null]);
  });
});

describe("the words on it", () => {
  const agents = [{ id: "fixer", name: "Fixer", provider: "codex" as const }];

  const one = (list: readonly PlaybookMilestoneDto[], path = way()) => lineRows({ playbook: { projectId: "p", revision: 1, activePipelineName: "x", milestones: [...list], savedPipelines: [], updatedAtEpochMs: 1 }, proposed: null, agents, path, place: { enabled: true, ownDocker: false } });
  const exits = (list: readonly PlaybookMilestoneDto[], path = way()) => one(list, path).flatMap((row) => [...row.event ? [row.event] : [], ...row.cards]).map((view) => view.exits.map((exit) => [exit.answer, exit.fixer && `${exit.fixer.name}: ${exit.fixer.job},`, exit.text, exit.to?.title].filter(Boolean).join(" ")));
  const told = (...args: Parameters<typeof stepStory>) => { const { who, yes, no, unclear } = stepStory(...args); return `${who} Yes: ${yes} No: ${no}${unclear ? ` Unclear: ${unclear}` : ""}`; };

  it("says in a line what a no really does, and tells all of it beside the lines", () => {
    const list = steps({ id: "One", fixerTeamAgentId: "fixer", onNo: { kind: "goTo", milestoneId: "Two" } }, { id: "Two", onNo: { kind: "stop" }, onYes: { kind: "goTo", milestoneId: "One" } });
    expect(exits(list)).toEqual([["no Fixer: Fix it, else on to Two"], ["yes goes to One", "no stops"]]);
    // Asking again later is no other way; the details tell it.
    expect(exits(steps({ id: "a" }))).toEqual([[]]);
    expect(told(steps({ id: "a" }), 0, [], null, way())).toMatch(/asked again after 10 minutes|10 minutes/);
    // A merge that is only waited for has no other way.
    expect(exits(steps(to("a", "dev")))).toEqual([[]]);
    expect(told(list, 0, agents, 3, way())).toContain("If it is still no after 3 tries, it goes to Two.");
    expect(told(steps({ id: "a" }, { id: "b", title: "Works?" }), 0, [], null, way())).toContain("Yes: It goes on to Works? No: ");
    expect(told(list, 0, agents, 0, way())).toContain("fixing is turned off");
    expect(told(list, 1, agents, null, way())).toContain("Yes: It goes to One. No: It stops and waits for you.");
  });

  it("says on the fixer's card how often it may try, where that is known", () => {
    const text = (attempts: number | null, step: Parameters<typeof steps>[0]) => lineRows({ playbook: { projectId: "p", revision: 1, activePipelineName: "x", milestones: steps(step), savedPipelines: [], updatedAtEpochMs: 1 }, proposed: null, agents, path: way(), place: { enabled: true, ownDocker: false }, attempts })[0]!.cards[0]!.exits[0]!.text;
    const asks = { id: "a", fixerTeamAgentId: "fixer" };
    expect([text(2, asks), text(1, asks), text(null, asks)]).toEqual(["then it is asked again, at most 2 tries", "then it is asked again, at most 1 try", "then it is asked again"]);
    expect(text(2, { ...asks, onNo: { kind: "stop" } })).toBe("else it stops after 2 tries");
  });

  it("tells the comparison as a part of the way, and no more than the server does", () => {
    const each = way({ kind: "pullRequestPerChange" });
    const list = steps(to("a", "dev"), { ...to("b", "master"), title: "Merged to master" });
    expect(one(list, each)[1]!.line).toMatchObject({ name: "On master", detail: "in a second PR" });
    expect(exits(list, each)[1]).toEqual(["no if it differs from the first pull request, waits for you"]);
    expect(told(list, 1, agents, null, each)).toContain("TermLoop decides that when the code is identical or all of it was cherry-picked; otherwise an agent compares the two. This check is built in.");
    expect(told(list, 1, agents, null, each)).toContain("No: It waits for you. Unclear: It waits for you.");
    const back = steps({ id: "Review" }, { ...to("b", "master"), onNo: { kind: "goTo", milestoneId: "Review" } });
    expect(exits(back, each)[1]).toEqual(["no if it differs from the first pull request, Review"]);
    // Only missing work is a no; an unclear one never takes the exit.
    expect(told(back, 1, agents, null, each)).toContain("No: It goes to Review. Unclear: It waits for you.");
  });

  it("tells what an agent does by its name, its services only from its tools, and an unknown kind by its name", () => {
    const act = (name: string, tools: string[]) => ({ kind: "agent" as const, name, instructions: "x", tools });
    const [step] = steps({ id: "a", onYesActions: [{ kind: "comment", text: "x" }, act("Tell Dana in Slack", ["mcp__claude_ai_Wiki__send", "mcp__claude_ai_Wiki__find"])], onNoActions: [act("File <b>it</b>\u202e", ["mcp__claude_ai_Slack__a", "mcp__New_Relic__a", "mcp__jira__a"])] });
    const [comment, tell] = sideActions(step!, "yes", null, []);
    expect(comment).toMatchObject({ title: "Comment on the pull request", effect: "", tools: [] });
    // Named after a service it does not hold.
    expect(tell).toMatchObject({ title: "Tell Dana in Slack", tools: [{ mark: "service", name: "Wiki", detail: "Wiki: send, find" }] });
    expect(sideActions(step!, "no", null, [])[0]).toMatchObject({ title: "File <b>it</b>", tools: [{ mark: "slack" }, { mark: "newRelic" }, { mark: "atlassian" }] });
    for (const words of [saidOf([step!], 0, []), told([step!], 0, [], null, way())]) {
      expect(words.indexOf('does "Tell Dana')).toBeLessThan(words.search(/If no:|No:/));
      expect(words.indexOf('does "File')).toBeGreaterThan(words.search(/If no:|No:/));
      expect(words).toContain('does "Tell Dana');
    }
    const later = { ...step!, onYesActions: [{ kind: "somethingNew", name: "Fix the deploy" }] } as unknown as PlaybookMilestoneDto;
    expect(sideActions(later, "yes", null, [])).toMatchObject([{ title: "Fix the deploy", tools: [] }]);
  });

  it("shows at an agent only what sets it apart", () => {
    const names = (tools: readonly FlowTool[]) => tools.map((tool) => tool.name);
    const agent = (...outsideTools: string[]) => ({ outsideTools });
    // Every agent reads the code and the CI results, so nobody is told.
    expect(names(answeringTools(agent()))).toEqual([]);
    const many = foldedTools(answeringTools(agent("mcp__Logs__a", "mcp__Logs__b", "mcp__Wiki__a", "mcp__Mail__a", "mcp__News__a")));
    expect(names(many)).toEqual(["Logs", "Wiki", "+2"]);
    expect(many[2]).toMatchObject({ mark: null, detail: "Mail: a; News: a" });
  });

  it("tells on every card how far its agent gets with the code", () => {
    const reach = (place: ReachPlace) => {
      const [row] = lineRows({
        playbook: { projectId: "p", revision: 1, activePipelineName: "x", milestones: steps({ id: "a", teamAgentId: "reader" }, { id: "b", teamAgentId: "tester", fixerTeamAgentId: "fixer", onYesActions: [{ kind: "comment", text: "x" }, { kind: "agent", name: "Tell", instructions: "x" }, { kind: "agent", name: "Approve", instructions: "x", repository: true }, { kind: "pullRequest", name: "Fix", instructions: "x" }] }, { id: "c", gate: "human" }), savedPipelines: [], updatedAtEpochMs: 1 },
        proposed: null, agents: [{ id: "reader", name: "Reader", permission: "read" }, { id: "tester", name: "Tester", permission: "run" }, { id: "fixer", name: "Fixer", permission: "write" }], path: way(), place,
      });
      return row!.cards.flatMap((card) => [card.reach, ...card.actions.map((action) => action.reach), ...card.exits.flatMap((exit) => exit.fixer ? [exit.fixer.reach] : [])]);
    };
    const words = (place: ReachPlace) => reach(place).map((value) => value?.text ?? null);
    const rest = [null, "Does not see the code", "Reads code, uses GitHub", "Changes code in Docker", "Changes code in Docker", null];
    expect(words({ enabled: true, ownDocker: true })).toEqual(["Only reads code", "Runs code in Docker", ...rest]);
    // Without a prepared place it still answers, by reading.
    expect(words({ enabled: false, ownDocker: false })).toEqual(["Only reads code", "Only reads code", ...rest]);
    expect(words(null)).toEqual(["Only reads code", "May run code in Docker", ...rest]);
    expect(reach({ enabled: true, ownDocker: true })[1]!.detail).toContain("start containers of its own");
    expect(reach({ enabled: true, ownDocker: false })[1]!.detail).not.toContain("containers of its own");
  });

  it("offers nothing about an open pull request once it is merged", () => {
    const list = steps({ id: "review" }, to("a", "dev"), { id: "works" });
    const names = (index: number) => jobsAfter(FIXTURE_JOBS, list, index).map((offer) => offer.name);
    expect(names(0)).toContain("CI is green");
    expect(names(0)).toContain("Write missing tests");
    expect(names(2)).not.toContain("CI is green");
    expect(names(2)).not.toContain("Write missing tests");
  });

  it("counts the changes, and says nothing it was not told", () => {
    const billing = demoSnapshot(NOW).projects.find((value) => value.project.id === "proj-billing")!;
    const path = changePathOf(billing);
    const at = (project: typeof billing) => flowChanges(project, changePathOf(project), NOW)!.at.get("code-review")!.map((change) => change.text);
    expect(flowChanges(billing, path, NOW)).toMatchObject({ moving: 10, needs: 3, done: 0, astray: 0 });
    const later = new Map(flowChanges(billing, path, NOW)!.at.get("in-master")!.map((change) => [change.label, change.text]));
    expect(Object.fromEntries(later)).toEqual({
      "PAY-77": "Needs you, compare #317", "PAY-79": "Needs you, #318 misses work", "PAY-72": "Needs you, #314 was taken back", "PAY-74": "#316 is not merged yet",
    });
    // Its own pull request may be the one to that branch.
    const direct = flowChanges({
      ...billing,
      tasks: billing.tasks.map((task) => ({ ...task, change_pull_requests: [] })),
      pullRequestCandidates: billing.pullRequestCandidates.map((candidate) => ({ ...candidate, baseBranch: "master" })),
    }, path, NOW)!.at.get("in-master")!.find((change) => change.label === "PAY-74")!;
    expect(direct.text).toBe("#305 is not merged yet");
    // One that matches several changes, until those are through.
    expect(flowChanges(billing, path, NOW)!.unmatched).toMatchObject([{ number: 340, ownTaskId: "task-both", changes: [{ label: "PAY-86" }, { label: "PAY-85" }] }]);
    const settled = { ...billing, tasks: billing.tasks.filter((task) => task.id !== "task-discount" && task.id !== "task-retry") };
    expect(flowChanges(settled, path, NOW)!.unmatched).toEqual([]);
    expect(at(billing)).toContain("Fixing, 2nd try");
    expect(at({ ...billing, runtime: { ...billing.runtime!, fixerRuns: [] } })).toContain("Needs you, answered no");
    expect(flowChanges({ ...billing, runtime: null }, path, NOW)).toBeNull();
    expect([1, 2, 3, 4, 11, 12, 21, 22, 111].map(ordinal)).toEqual(["1st", "2nd", "3rd", "4th", "11th", "12th", "21st", "22nd", "111th"]);
  });
});
