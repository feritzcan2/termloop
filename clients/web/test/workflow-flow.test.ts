import { describe, expect, it } from "vitest";
import type { PlaybookMilestoneDto } from "@termloop/contract/current";
import { countFailure, evidenceSentence, findLabel, mismatchSentence } from "../src/renderer/model/change-history.js";
import { fixtureHistory } from "../src/renderer/transport/fixture/fixture-workflow.js";
import { changePathOf, pathSentence, ticketKey, type ChangePath } from "../src/renderer/model/change-path.js";
import { flowChanges, ordinal, type FlowChange } from "../src/renderer/model/flow-changes.js";
import { flowPath } from "../src/renderer/model/flow-path.js";
import { decidingPullRequest, personHasTo, type LaterPullRequest } from "../src/renderer/model/later-pull-request.js";
import { sideActions } from "../src/renderer/model/flow-actions.js";
import { jobsAfter, saidOf, stepStory } from "../src/renderer/model/flow-words.js";
import { flowLayout, linePath, tipPath, type FlowBox, type FlowLabel, type FlowLayout, type FlowLine, type FlowPoint, type LaidItem, type LaidTool, type LayInput, type LayItem, type LayStep } from "../src/renderer/model/flow-layout.js";
import { milestone, projectSnapshot, type MilestoneSpec } from "../src/renderer/transport/fixture/fixture-builders.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { answeringTools, foldedTools, type FlowTool } from "../src/renderer/model/flow-tools.js";
import { flowScene, layInput, toneOf } from "../src/renderer/model/flow-view.js";
import type { TeamsProjectSnapshot } from "../src/renderer/state/teams-snapshot.js";
import { proposedFlow } from "../src/renderer/model/workflow-proposal.js";
import { fixtureActProposal, FIXTURE_JOBS, fixtureProposal } from "../src/renderer/transport/fixture/fixture-workflow.js";

const NOW = Date.UTC(2026, 11, 22, 12, 0);
const steps = (...specs: (Omit<MilestoneSpec, "title"> & { title?: string })[]): PlaybookMilestoneDto[] => specs.map((spec) => milestone({ title: spec.id, ...spec }));
const to = (id: string, baseBranch: string) => ({ id, check: { kind: "changeReachedBranch" as const, baseBranch } });
const way = (more: Partial<ChangePath> = {}): ChangePath => ({ kind: "releasePullRequest", tracked: ["dev", "master"], releases: [], unmatched: [], ...more });
const shape = (list: readonly PlaybookMilestoneDto[], path = way(), removed: readonly string[] = []) => {
  const { lanes, stops } = flowPath(list, path, new Set(removed));
  return { lanes: lanes.map((lane) => lane.kind === "branch" ? lane.name : lane.kind), stops: stops.map((stop) => [stop.kind, stop.from, stop.via, stop.lane]) };
};

describe("the way of a change", () => {
  it("has a lane for the pull request and for each branch a step waits for", () => {
    expect(shape(steps({ id: "review" }, to("a", "dev"), { id: "works" }, to("b", "master")))).toEqual({
      lanes: ["pull", "dev", "master"], stops: [["card", 0, null, 0], ["merge", 0, null, 1], ["card", 1, null, 1], ["merge", 1, null, 2]],
    });
    expect(shape(steps({ id: "review" }))).toEqual({ lanes: ["pull"], stops: [["card", 0, null, 0]] });
    // A branch waited for twice has one lane.
    expect(shape(steps(to("a", "dev"), to("b", "dev"))).lanes).toEqual(["pull", "dev"]);
  });

  it("puts a second pull request between two branches, for a branch the Project follows after its first", () => {
    const each = way({ kind: "pullRequestPerChange" });
    expect(shape(steps(to("a", "dev"), { id: "works" }, to("b", "master")), each)).toEqual({
      lanes: ["pull", "dev", "second", "master"], stops: [["merge", 0, null, 1], ["card", 1, null, 1], ["merge", 1, 2, 3]],
    });
    // Compared even where no step waits for the first branch, and never on
    // the way back to it, to a branch nobody follows, or by another check.
    expect(shape(steps(to("b", "master")), each).stops).toEqual([["merge", 0, 1, 2]]);
    expect(shape(steps(to("b", "master"), to("a", "dev")), each).stops.at(-1)).toEqual(["merge", 2, null, 3]);
    expect(shape(steps(to("a", "dev"), to("c", "other")), each).lanes).toEqual(["pull", "dev", "other"]);
    expect(shape(steps(to("a", "dev"), { id: "b", check: { kind: "pullRequestMerged", baseBranch: "master" } }), each).lanes).toEqual(["pull", "dev", "master"]);
  });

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

const at = (box: FlowBox, name: string) => ({ name, box });
const labelOf = (label: FlowLabel | null, name: string) => label ? [at(label.box, `${name} label`)] : [];
const toolsOf = (tools: readonly LaidTool[], name: string) => tools.flatMap((tool, index) => [at(tool.circle, `${name} tool ${index}`), at(tool.name, `${name} tool name ${index}`)]);
const itemOf = (item: LaidItem, name: string) => [at(item.box, name), ...labelOf(item.label, name), ...toolsOf(item.tools, name)];
/** Every node, text, tool and button of a drawing. */
function boxesOf(flow: FlowLayout) {
  return [
    at(flow.start.box, "start"), ...labelOf(flow.start.label, "start"), at(flow.done.box, "done"), ...labelOf(flow.done.label, "done"),
    ...flow.steps.flatMap((step, index) => [
      at(step.box, `step ${index}`), ...labelOf(step.label, `step ${index}`), ...toolsOf(step.tools, `step ${index}`),
      ...step.waiting ? [at(step.waiting, `waiting ${index}`)] : [], ...step.noWord ? [at(step.noWord, `no word ${index}`)] : [],
      ...step.end ? [at(step.end.box, `end ${index}`), ...step.end.label ? [at(step.end.label, `end label ${index}`)] : []] : [],
      ...step.above.flatMap((item, place) => itemOf(item, `above ${index}.${place}`)), ...step.below.flatMap((item, place) => itemOf(item, `below ${index}.${place}`)),
    ]),
    ...flow.words.map((word) => at(word.box, `word of ${word.step}`)),
  ];
}
const meet = (a: FlowBox, b: FlowBox) => a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height;
/** What a line covers: each straight run whole, a curve point by point. */
function along(line: FlowLine): FlowBox[] {
  if (line.curved) {
    const [a, b, c, d] = line.points as [FlowPoint, FlowPoint, FlowPoint, FlowPoint];
    return Array.from({ length: 41 }, (_, index) => {
      const [t, u] = [index / 40, 1 - index / 40];
      const mix = (of: "x" | "y") => u ** 3 * a[of] + 3 * u * u * t * b[of] + 3 * u * t * t * c[of] + t ** 3 * d[of];
      return { x: mix("x"), y: mix("y"), width: 0, height: 0 };
    });
  }
  return line.points.slice(1).map((to, index) => {
    const from = line.points[index]!;
    return { x: Math.min(from.x, to.x), y: Math.min(from.y, to.y), width: Math.abs(to.x - from.x), height: Math.abs(to.y - from.y) };
  });
}

function problems(flow: FlowLayout): string[] {
  const boxes = boxesOf(flow);
  const wrong: string[] = [];
  boxes.forEach(({ box, name }, index) => {
    if (![box.x, box.y, box.width, box.height].every(Number.isFinite)) wrong.push(`${name} is nowhere`);
    if (box.x < 0 || box.y < 0 || box.x + box.width > flow.width || box.y + box.height > flow.height) wrong.push(`${name} is outside`);
    for (const other of boxes.slice(index + 1)) if (meet(box, other.box)) wrong.push(`${name} meets ${other.name}`);
  });
  for (const line of flow.lines) for (const run of along(line)) {
    if (!line.curved && run.width && run.height) wrong.push(`a ${line.kind} line of ${line.step} is slanted`);
    // A line ends on the edge of a node, never inside one.
    for (const { box, name } of boxes) if (run.x + run.width > box.x + .5 && run.x < box.x + box.width - .5 && run.y + run.height > box.y + .5 && run.y < box.y + box.height - .5) wrong.push(`a ${line.kind} line of ${line.step} runs through ${name}`);
    if (run.x < 0 || run.y < 0 || run.x + run.width > flow.width || run.y + run.height > flow.height) wrong.push(`a ${line.kind} line of ${line.step} is outside`);
  }
  flow.zones.forEach((zone, index) => { const next = flow.zones[index + 1]; if (next && zone.x + zone.width > next.x) wrong.push(`zone ${index} meets the next`); });
  return [...new Set(wrong)];
}

/** Everything that happens on a branch stands in its zone. */
function outOfZone(flow: FlowLayout, zones: readonly number[]): string[] {
  return flow.steps.flatMap((step, index) => {
    const zone = flow.zones[zones.filter((from) => from <= index).length - 1]!;
    const inside = [step.box, ...step.label ? [step.label.box] : [], ...step.tools.flatMap((tool) => [tool.circle, tool.name]), ...step.above.flatMap((item) => [item.box, ...item.label ? [item.label.box] : []])];
    return inside.every((box) => box.x >= zone.x && box.x + box.width <= zone.x + zone.width && box.y >= zone.y && box.y + box.height <= zone.y + zone.height) ? [] : [`step ${index} leaves its zone`];
  });
}

const plain = (more: Partial<LayStep> = {}): LayStep => ({ shape: "wide", title: "PR review", lines: ["PR Reviewer"], marked: false, tools: ["Code and CI"], waiting: null, yes: null, no: { word: "no", end: { stub: "again", label: "" } }, above: [], below: [], ...more });
const input = (list: readonly LayStep[], zones: readonly number[] = [-1]): LayInput => ({
  start: { title: "PR opened", lines: ["to development"], to: { to: 0, word: "" } }, steps: list.map((step, index) => ({ ...step, yes: step.yes ?? { to: index + 1, word: "" } })), done: { title: "Done", lines: [] }, zones,
});
const sceneOf = (project: TeamsProjectSnapshot, more: Partial<Parameters<typeof flowScene>[0]> = {}) => {
  const path = changePathOf(project);
  return flowScene({ steps: project.playbook!.milestones, proposed: null, agents: demoSnapshot(NOW).teamAgents!.agents, path, changes: flowChanges(project, path, NOW), selected: null, environment: true, ...more });
};

describe("the drawing", () => {
  const usual = [plain(), plain({ shape: "small", no: null, tools: [], waiting: "21 waiting" }), plain({ tools: ["Code and CI", "New Relic"] }), plain({ shape: "small", no: null, tools: [] })];

  it("stands on one line, left to right, in the sizes that were chosen", () => {
    const flow = flowLayout(input(usual, [-1, 1, 3]), 1_400);
    expect(problems(flow)).toEqual([]);
    const middles = [flow.start.box, ...flow.steps.map((step) => step.box), flow.done.box].map((box) => box.y + box.height / 2);
    expect(new Set(middles).size).toBe(1);
    expect(flow.steps[1]!.box).toMatchObject({ width: 88, height: 88 });
    expect(flow.steps[0]!.box.width).toBeGreaterThanOrEqual(188);
    expect(flow.zones).toHaveLength(3);
    // The + stands behind the red exit, a little below the green one.
    const [first] = flow.steps;
    expect(first!.noPort!.y).toBeGreaterThan(first!.yesPort!.y);
    expect(first!.end!.box.x).toBe(first!.noPort!.x + 28);
  });

  it("uses the room there is, and is wider than it where it is too little", () => {
    const wide = (room: number | null) => flowLayout(input(usual), room).width;
    expect(wide(3_000)).toBeGreaterThan(wide(1_200));
    expect(wide(1_400)).toBeLessThanOrEqual(1_400);
    expect(wide(200)).toBeGreaterThan(200);
  });

  it("sends a no back below everything, and a fixer back to its own step", () => {
    const fixer: LayItem = { form: "agent", title: "Fix the problem", lines: ["Code Fixer"], tools: ["Code"], returns: true, back: null, marked: false };
    const flow = flowLayout(input([plain(), plain({ no: { word: "no", end: { to: 0, word: "back to PR review" } } }), plain({ below: [fixer], no: { word: "no", end: { stub: "stop", label: "Stops for you" } } })]), 1_200);
    expect(problems(flow)).toEqual([]);
    const back = flow.lines.find((line) => line.kind === "no" && line.step === 1 && line.item === null)!;
    expect(back.points.at(-1)).toEqual({ x: flow.steps[0]!.box.x, y: flow.steps[0]!.noPort!.y });
    expect(Math.max(...back.points.map((point) => point.y))).toBeGreaterThan(flow.zones[0]!.y + flow.zones[0]!.height);
    expect(flow.lines.find((line) => line.kind === "return")!.points.at(-1)!.x).toBe(flow.steps[2]!.box.x);
    expect(flow.words.map((word) => word.text)).toEqual(["back to PR review"]);
    expect(flow.steps[2]!.end).toMatchObject({ kind: "stop" });
  });

  it("takes an action that begins a new change back to the start, dashed below everything", () => {
    const action: LayItem = { form: "agent", title: "Fix the deploy", lines: ["Code Fixer"], tools: [], returns: false, back: "opens a new pull request", marked: true };
    const flow = flowLayout(input([plain(), plain({ below: [action] })]), 1_200);
    expect(problems(flow)).toEqual([]);
    const back = flow.lines.find((line) => line.kind === "back")!;
    expect(back.points.at(-1)!.x).toBe(flow.start.box.x + 44);
    expect(flow.words.map((word) => word.text)).toEqual(["opens a new pull request"]);
  });

  it("rounds the corners of a line and ends it where its tip begins", () => {
    const line = { points: [{ x: 0, y: 0 }, { x: 40, y: 0 }, { x: 40, y: 60 }], curved: false, tip: true };
    expect(linePath(line)).toBe("M0 0L26 0Q40 0 40 14L40 51");
    expect(tipPath(line)).toBe("M34 50L40 60L46 50z");
  });

  it("keeps the fixtures apart at every width, with every proposal", () => {
    const { projects, teamAgents } = demoSnapshot(NOW);
    for (const project of projects) for (const proposal of [null, ...project.playbook ? [fixtureProposal(project.playbook), fixtureActProposal(project.playbook)] : []]) {
      const proposed = proposal && proposedFlow(proposal, { projectId: project.project.id, playbook: project.playbook, agents: teamAgents!.agents, jobs: [] });
      if (!proposed && !project.playbook) continue;
      const scene = sceneOf(project, { proposed, ...proposed ? { steps: proposed.playbook.milestones } : {} });
      for (const room of [null, 640, 1_000, 1_500, 2_200]) {
        const flow = flowLayout(layInput(scene, 12), room);
        expect([project.project.id, room, problems(flow), outOfZone(flow, scene.zones.map((zone) => zone.from))]).toEqual([project.project.id, room, [], []]);
      }
    }
  });

  it("keeps everything apart, whatever the workflow", () => {
    let seed = 7;
    const pick = (most: number) => { seed = (seed * 1_103_515_245 + 12_345) % 2_147_483_648; return Math.floor(seed / 65_536) % most; };
    const words = "Works on every supported browser with the settings that our largest customers have asked about in release/2026-12-an-uncommonly-long-name".split(" ");
    const text = () => { const from = pick(words.length); return words.slice(from, from + 1 + pick(words.length)).join(" "); };
    const some = <T>(most: number, make: () => T) => Array.from({ length: pick(most + 1) }, make);
    const act = (returns = false): LayItem => pick(3) || returns
      ? { form: "agent", title: text(), lines: some(2, text), tools: some(3, text), returns, back: returns || pick(3) ? null : "opens a new pull request", marked: pick(4) === 0 }
      : { form: "own", title: text(), lines: some(1, text), tools: [], returns: false, back: pick(3) ? null : "opens a new pull request", marked: pick(4) === 0 };
    const failed: unknown[] = [];
    for (let round = 0; round < 2_000 && failed.length < 5; round += 1) {
      const count = pick(12);
      const exit = () => { const to = pick(count + 1); return { to, word: pick(4) ? `to ${text()}` : "" }; };
      const zones = [-1, ...Array.from({ length: count }, (_, index) => index).filter(() => pick(4) === 0)];
      const list = Array.from({ length: count }, (_, index): LayStep => {
        const removed = pick(12) === 0;
        const no = !removed && pick(5) > 0;
        const small = pick(3) === 0;
        const ended = pick(4);
        return {
          shape: small ? "small" : "wide", title: text(), lines: some(3, text), marked: pick(3) === 0, tools: small ? [] : some(3, text), waiting: pick(3) ? null : `${pick(300)} waiting`,
          yes: removed ? null : pick(5) ? { to: index + 1, word: "" } : exit(),
          no: !no ? null : { word: pick(5) ? "no" : "differs", end: ended === 0 ? { stub: "stop", label: "Stops for you" } : ended === 1 ? { to: pick(count), word: `back to ${text()}` } : { stub: "again", label: "" } },
          above: some(2, act), below: !no ? [] : [...pick(4) ? [] : [act(true)], ...some(2, act)],
        };
      });
      const flow = flowLayout({ start: { title: "PR opened", lines: [text()], to: { to: pick(6) ? 0 : pick(count + 1), word: "" } }, steps: list, done: { title: "Done", lines: pick(2) ? ["12 changes"] : [] }, zones }, [null, 700, 1_100, 1_400, 3_000][pick(5)]!);
      const wrong = [...problems(flow), ...outOfZone(flow, zones)];
      if (wrong.length) failed.push([round, wrong.slice(0, 6)]);
    }
    expect(failed).toEqual([]);
    // About 3 s alone; a busy machine needs longer than the default 5 s.
  }, 30_000);
});

describe("the words on it", () => {
  const agents = [{ id: "fixer", name: "Fixer", provider: "codex" as const }];

  const one = (list: readonly PlaybookMilestoneDto[], more: Partial<Parameters<typeof flowScene>[0]> = {}) => flowScene({ steps: list, proposed: null, agents, path: way(), changes: null, selected: null, environment: true, ...more }).views;
  const told = (...args: Parameters<typeof stepStory>) => { const { who, yes, no, unclear } = stepStory(...args); return `${who} Yes: ${yes} No: ${no}${unclear ? ` Unclear: ${unclear}` : ""}`; };

  it("draws a no as what really happens, and tells all of it beside the flow", () => {
    const list = steps({ id: "One", fixerTeamAgentId: "fixer", onNo: { kind: "goTo", milestoneId: "Two" } }, { id: "Two", onNo: { kind: "stop" }, onYes: { kind: "goTo", milestoneId: "One" } });
    const [first, second] = one(list);
    expect(first!.no).toMatchObject({ word: "no", to: { kind: "step", at: 1 }, label: "If it is still no: it goes to Two", fixer: { title: "Fix the problem", sign: "codex", lines: ["Fixer", "then it is asked again"] } });
    expect(second).toMatchObject({ yes: { kind: "step", at: 0 }, no: { to: { kind: "stop" }, label: "If no: it stops and waits for you", fixer: null } });
    expect(one(steps({ id: "a" }))[0]!.no).toMatchObject({ to: { kind: "again" }, label: "If no: it waits and is asked again" });
    // A merge that is only waited for has no other way.
    expect(one(steps(to("a", "dev")))[0]!.no).toBeNull();
    expect(told(list, 0, agents, 3, way())).toContain("If it is still no after 3 tries, it goes to Two.");
    expect(told(steps({ id: "a" }, { id: "b", title: "Works?" }), 0, [], null, way())).toContain("Yes: It goes on to Works? No: ");
    expect(told(list, 0, agents, 0, way())).toContain("fixing is turned off");
    expect(told(list, 1, agents, null, way())).toContain("Yes: It goes to One. No: It stops and waits for you.");
  });

  it("tells the comparison as a part of the way, and no more than the server does", () => {
    const each = way({ kind: "pullRequestPerChange" });
    const list = steps(to("a", "dev"), { ...to("b", "master"), title: "Merged to master" });
    expect(one(list, { path: each })[1]).toMatchObject({ title: "Merged", lines: ["in a second PR", "must match the first", "if it differs: waits for you"], no: null, shape: "fact", sign: "github" });
    expect(told(list, 1, agents, null, each)).toContain("TermLoop decides that when the code is identical or all of it was cherry-picked; otherwise an agent compares the two. This check is built in.");
    expect(told(list, 1, agents, null, each)).toContain("No: It waits for you. Unclear: It waits for you.");
    const exits = steps({ id: "Review" }, { ...to("b", "master"), onNo: { kind: "goTo", milestoneId: "Review" } });
    expect(one(exits, { path: each })[1]!.no).toMatchObject({ word: "differs", label: "If it differs from the first: it goes to Review" });
    // Only missing work is a no; an unclear one never takes the exit.
    expect(told(exits, 1, agents, null, each)).toContain("No: It goes to Review. Unclear: It waits for you.");
  });

  it("draws what an agent does as an agent, its services only from its tools, and an unknown kind by its name", () => {
    const act = (name: string, tools: string[]) => ({ kind: "agent" as const, name, instructions: "x", tools });
    const [step] = steps({ id: "a", onYesActions: [{ kind: "comment", text: "x" }, act("Tell Dana in Slack", ["mcp__claude_ai_Wiki__send", "mcp__claude_ai_Wiki__find"])], onNoActions: [act("File <b>it</b>\u202e", ["mcp__claude_ai_Slack__a", "mcp__New_Relic__a", "mcp__jira__a"])] });
    const [comment, tell] = sideActions(step!, "yes", [], null);
    expect(comment).toMatchObject({ form: "own", sign: "github", title: "Comment", tools: [] });
    // Named after a service it does not hold.
    expect(tell).toMatchObject({ form: "agent", sign: "claude", title: "Tell Dana in Slack", lines: ["Acts, no answer"], tools: [{ mark: "service", name: "Wiki", detail: "Wiki: send, find" }] });
    expect(sideActions(step!, "no", [], null)[0]).toMatchObject({ title: "File <b>it</b>", tools: [{ mark: "slack" }, { mark: "newRelic" }, { mark: "atlassian" }] });
    for (const words of [saidOf([step!], 0, []), told([step!], 0, [], null, way())]) {
      expect(words.indexOf('does "Tell Dana')).toBeLessThan(words.search(/If no:|No:/));
      expect(words.indexOf('does "File')).toBeGreaterThan(words.search(/If no:|No:/));
      expect(words).toContain('does "Tell Dana');
    }
    const later = { ...step!, onYesActions: [{ kind: "somethingNew", name: "Fix the deploy" }] } as unknown as PlaybookMilestoneDto;
    expect(sideActions(later, "yes", [], null)).toMatchObject([{ form: "own", sign: "action", title: "Fix the deploy", tools: [] }]);
  });

  it("hangs at an agent only what it can use here", () => {
    const names = (tools: readonly FlowTool[]) => tools.map((tool) => tool.name);
    const agent = (permission: "read" | "run", ...outsideTools: string[]) => ({ permission, outsideTools });
    expect(names(answeringTools(agent("read"), true))).toEqual(["Code and CI"]);
    expect(names(answeringTools(agent("run"), true))).toEqual(["Code and CI", "Commands"]);
    expect(names(answeringTools(agent("run"), false))).toEqual(["Code and CI"]);
    const many = foldedTools(answeringTools(agent("run", "mcp__Logs__a", "mcp__Logs__b", "mcp__Wiki__a"), true));
    expect(names(many)).toEqual(["Code and CI", "Logs", "+2"]);
    expect(many[2]).toMatchObject({ mark: null, detail: "Wiki: a; Runs commands in the Project's run environment" });
  });

  it("colours a step by what its changes need", () => {
    const change = (tone: FlowChange["tone"], no: boolean): FlowChange => ({ taskId: "t", label: "#1", title: "x", text: "", tone, no, pull: null, reason: "" });
    expect(toneOf([])).toBe("good");
    expect(toneOf([change("busy", false)])).toBe("good");
    expect(toneOf([change("needs", true)])).toBe("no");
    expect(toneOf([change("needs", true), change("needs", false)])).toBe("needs");
  });

  it("offers nothing about an open pull request once it is merged", () => {
    const list = steps({ id: "review" }, to("a", "dev"), { id: "works" });
    const { lanes, stops } = flowPath(list, way(), new Set());
    const names = (index: number) => jobsAfter(FIXTURE_JOBS, list, index, lanes, stops).map((offer) => offer.name);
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
