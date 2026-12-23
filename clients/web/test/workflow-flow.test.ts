import { describe, expect, it } from "vitest";
import type { PlaybookMilestoneDto } from "@termloop/contract/current";
import { countFailure, evidenceSentence, findLabel, mismatchSentence } from "../src/renderer/model/change-history.js";
import { fixtureHistory } from "../src/renderer/transport/fixture/fixture-workflow.js";
import { changePathOf, pathSentence, ticketKey, type ChangePath } from "../src/renderer/model/change-path.js";
import { flowChanges, ordinal } from "../src/renderer/model/flow-changes.js";
import { flowPath } from "../src/renderer/model/flow-path.js";
import { decidingPullRequest, personHasTo, type LaterPullRequest } from "../src/renderer/model/later-pull-request.js";
import { checkWords, jobsAfter, noWords, stepStory } from "../src/renderer/model/flow-words.js";
import { flowLayout, linePath, type FlowBox, type FlowItem, type FlowLayout } from "../src/renderer/model/workflow-flow.js";
import { milestone, projectSnapshot, type MilestoneSpec } from "../src/renderer/transport/fixture/fixture-builders.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { FIXTURE_JOBS } from "../src/renderer/transport/fixture/fixture-workflow.js";

const NOW = Date.UTC(2026, 11, 22, 12, 0);
/** The page beside both panels on a 1440 px screen. */
const LAPTOP = 1093;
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

const apart = (a: FlowBox, b: FlowBox) => a.x + a.width <= b.x || b.x + b.width <= a.x || a.y + a.height <= b.y || b.y + b.height <= a.y;
const checksOf = (flow: FlowLayout) => flow.places.flatMap((place) => place.kind === "merge" && place.check ? [place.check.box, ...place.check.rows ? [place.check.rows] : []] : []);
const boxesOf = (flow: FlowLayout) => [
  ...flow.places.flatMap((place) => place.kind === "merge" ? [place.beside, { x: place.node.x - 8, y: place.node.y - 8, width: 16, height: 16 }] : [place.box, ...place.no ? [place.no.box] : [], ...place.rows ? [place.rows] : []]),
  ...checksOf(flow),
  ...flow.gaps.map((gap) => ({ x: gap.x - 12, y: gap.y - 12, width: 24, height: 24 })),
  { x: flow.done.x - 18, y: flow.done.y - 18, width: 36, height: 72 },
];

function expectClean(flow: FlowLayout) {
  const boxes = boxesOf(flow);
  const wrong: unknown[] = [];
  boxes.forEach((box, index) => {
    if (box.x < 0 || box.y < 0 || box.x + box.width > flow.width || box.y + box.height > flow.height) wrong.push(["outside", box]);
    for (const other of boxes.slice(index + 1)) if (!apart(box, other)) wrong.push([box, other]);
  });
  // No line crosses a text or a box: points on it, a little short of its ends.
  const solid = checksOf(flow).concat(flow.places.flatMap((place) => place.kind === "merge" ? [place.beside] : [place.box, ...place.no ? [place.no.box] : [], ...place.rows ? [place.rows] : []]));
  for (const { from, to: end } of flow.lines) {
    const lean = (end.x - from.x) * .62;
    for (let t = .02; t < .99; t += .02) {
      const u = 1 - t;
      const x = u ** 3 * from.x + 3 * u * u * t * (from.x + lean) + 3 * u * t * t * (end.x - lean) + t ** 3 * end.x;
      const y = (u ** 3 + 3 * u * u * t) * from.y + (3 * u * t * t + t ** 3) * end.y;
      for (const box of solid) if (!apart(box, { x, y, width: 0, height: 0 })) wrong.push(["crossed", box, x, y]);
    }
  }
  expect(wrong).toEqual([]);
}

const item = (stop: Pick<FlowItem, "id" | "kind" | "lane" | "from" | "via">, content: Partial<FlowItem> = {}): FlowItem => ({ ...stop, title: "Is the code good?", notes: [], no: stop.kind === "card" ? { lines: ["Waits 10 min"], back: true } : null, rows: [], more: false, chips: false, releases: [], check: stop.via === null ? null : { title: "Same change as on development?", notes: ["Identical code: TermLoop decides", "Otherwise: an agent compares", "Work missing or unclear: waits for you"] }, marked: false, ...content });
const laid = (list: readonly PlaybookMilestoneDto[], room: number | null, path = way(), content: (index: number) => Partial<FlowItem> = () => ({})) => {
  const { lanes, stops } = flowPath(list, path, new Set());
  return flowLayout(stops.map((stop, index) => item(stop, content(index))), lanes, room);
};

describe("the drawing", () => {
  const usual = steps({ id: "review" }, to("a", "dev"), { id: "works" }, to("b", "master"), { id: "live" });

  it("fits five steps beside both panels, whatever the way", () => {
    expect(laid(usual, LAPTOP).width).toBeLessThanOrEqual(LAPTOP);
    expect(laid(steps(...["a", "b", "c", "d", "e"].map((id) => ({ id }))), LAPTOP).width).toBeLessThanOrEqual(LAPTOP);
    const twice = steps({ id: "review" }, to("a", "dev"), { id: "works" }, to("b", "master"), { id: "live" });
    expect(laid(twice, LAPTOP, way({ kind: "pullRequestPerChange" })).width).toBeLessThanOrEqual(LAPTOP);
  });

  it("uses the room there is, and scrolls at a readable size when it is too little", () => {
    const wide = (room: number | null) => laid(usual, room).places.flatMap((place) => place.kind === "card" ? [place.box.width] : [])[0]!;
    expect(wide(2_000)).toBeGreaterThan(wide(LAPTOP));
    expect(wide(400)).toBe(wide(null));
    expect(laid(usual, 400).width).toBeGreaterThan(400);
  });

  it("bends down where a change is merged, and dots the way to a second pull request", () => {
    const flow = laid(steps(to("a", "dev"), to("b", "master")), LAPTOP, way({ kind: "pullRequestPerChange" }));
    expect(flow.lines.filter((line) => line.from.y !== line.to.y).map((line) => line.dotted)).toEqual([false, true, false]);
    expect(linePath({ from: { x: 0, y: 5 }, to: { x: 9, y: 5 } })).toBe("M0 5H9");
  });

  it("keeps everything apart, whatever the workflow", () => {
    let seed = 7;
    const pick = (most: number) => { seed = (seed * 1_103_515_245 + 12_345) % 2_147_483_648; return Math.floor(seed / 65_536) % most; };
    const words = "Works on every supported browser with the settings that our largest customers have asked about".split(" ");
    const text = () => words.slice(0, 1 + pick(words.length)).join(" ");
    for (let round = 0; round < 300; round += 1) {
      const list = steps(...Array.from({ length: pick(11) }, (_, index) => pick(3) ? { id: `s${index}` } : to(`s${index}`, ["dev", "staging", "master"][pick(3)]!)));
      const path = way({ kind: (["singleBranch", "releasePullRequest", "pullRequestPerChange"] as const)[pick(3)]!, tracked: ["dev", "staging", "master"] });
      const { stops } = flowPath(list, path, new Set());
      expectClean(laid(list, [null, 700, LAPTOP, 1_400, 3_000][pick(5)]!, path, (index) => ({
        title: text(), notes: Array.from({ length: pick(3) }, text), rows: Array.from({ length: pick(4) }, () => ({ label: "#1204", text: text() })), more: pick(3) === 0, marked: pick(3) === 0,
        ...(stops[index]!.kind === "merge" ? { chips: pick(2) === 0, releases: pick(3) ? [] : [pick(6)] } : pick(4) ? { no: { lines: Array.from({ length: 1 + pick(3) }, text), back: pick(2) === 0 } } : { no: null }),
      })));
    }
  });
});

describe("the words on it", () => {
  const agents = [{ id: "fixer", name: "Fixer" }];

  it("says a no in a box, and a jump in words", () => {
    const list = steps({ id: "One", fixerTeamAgentId: "fixer", onNo: { kind: "goTo", milestoneId: "Two" } }, { id: "Two", onNo: { kind: "stop" }, onYes: { kind: "goTo", milestoneId: "One" } });
    expect(noWords(list, 0, agents)).toEqual({ lines: ["Fixer fixes the problem", "Not fixed: goes to Two"], back: true, stops: false });
    expect(noWords(list, 1, agents)).toEqual({ lines: ["Stops and waits for you"], back: false, stops: true });
    expect(stepStory(list, 0, agents, 3, way())).toContain("If it is still no after 3 tries, it goes to Two.");
    expect(stepStory(steps({ id: "a" }, { id: "b", title: "Works?" }), 0, [], null, way())).toContain("Yes: it goes on to Works? No: ");
    expect(stepStory(list, 0, agents, 0, way())).toContain("fixing is turned off");
    expect(stepStory(list, 1, agents, null, way())).toContain("Yes: it goes to One. No: it stops and waits for you.");
  });

  it("tells the comparison as a part of the way, and no more than the server does", () => {
    const each = way({ kind: "pullRequestPerChange" });
    const list = steps(to("a", "dev"), to("b", "master"));
    expect(checkWords(list, 1, each)).toEqual({ title: "Same change as on dev?", notes: ["Identical code: TermLoop decides", "Otherwise: an agent compares", "Work missing or unclear: waits for you"] });
    expect(stepStory(list, 1, agents, null, each)).toContain("If work is missing: it waits for you. If the agent cannot tell: it waits for you.");
    const exits = steps({ id: "Review" }, { ...to("b", "master"), onNo: { kind: "goTo", milestoneId: "Review" } });
    // Only missing work is a no; an unclear one never takes the exit.
    expect(checkWords(exits, 1, each).notes.slice(2)).toEqual(["Work missing: goes to Review", "Unclear: waits for you"]);
    expect(stepStory(exits, 1, agents, null, each)).toContain("If work is missing: it goes to Review. If the agent cannot tell: it waits for you.");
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
    const later = new Map(flowChanges(billing, path, NOW)!.at.get("in-master")!.map((change) => [change.label, [change.text, change.proven === true]]));
    expect(Object.fromEntries(later)).toEqual({
      "PAY-77": ["Needs you, compare #317", false], "PAY-79": ["Needs you, #318 misses work", false], "PAY-72": ["Needs you, #314 was taken back", false], "PAY-74": ["#316 is not merged yet", true],
    });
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
