import type { PlaybookMilestoneDto } from "@termloop/contract/current";
import type { ChangePath } from "./change-path.js";
import type { FlowChange, FlowChanges, FlowRelease } from "./flow-changes.js";
import { sideActions, type SideAction } from "./flow-actions.js";
import { flowPath, type FlowLane, type FlowPath, type FlowStop } from "./flow-path.js";
import type { LayExit, LayInput, LayItem } from "./flow-layout.js";
import { answeringTools, fixingTools, foldedTools, providerMark, type FlowMark, type FlowTool } from "./flow-tools.js";
import { fixerOf, saidOf } from "./flow-words.js";
import { cleanLine } from "./untrusted.js";
import { noTarget, stepName, targetLabel, yesTarget, type ExitTarget } from "./workflow-exits.js";
import { agentDecides, agentName, type NamedAgents } from "./workflow-facts.js";
import type { ChangeMark, ProposedFlow } from "./workflow-proposal.js";

/** `needs`: a person has to do something. `no`: an answer was no. */
export type FlowTone = "good" | "needs" | "no";

/** The agent that works on the pull request after a no. */
export type FixerView = Readonly<{ sign: FlowMark; title: string; lines: readonly string[]; tools: readonly FlowTool[] }>;

/** Where an answer leads: a place among the drawn steps, the end, or no
    place at all. `again`: the step is asked once more. */
export type FlowExit = Readonly<{ kind: "step"; at: number }> | Readonly<{ kind: "done" | "stop" | "again" | "missing" }>;

export type NoView = Readonly<{ word: string; to: FlowExit; /** Says where it leads, on hover. */ label: string; fixer: FixerView | null; fresh: boolean }>;

/** Everything the flow says about one step, made once, so the layout has
    room for the same words that are shown. */
export type StepView = Readonly<{
  step: PlaybookMilestoneDto;
  mark: ChangeMark | null;
  selected: boolean;
  /** `agent` and `gate` hold their words; a `fact` is a square with its words
      below: something TermLoop reads itself. */
  shape: "agent" | "gate" | "fact";
  sign: FlowMark;
  title: string;
  lines: readonly string[];
  /** For a screen reader: who answers, and where yes and no lead. */
  said: string;
  tools: readonly FlowTool[];
  /** Null for a step the proposal removes: nothing leads out of it. */
  yes: FlowExit | null;
  freshYes: boolean;
  no: NoView | null;
  yesActions: readonly SideAction[];
  noActions: readonly SideAction[];
  tone: FlowTone;
  /** The number at its corner: the changes here, or, where a merge is waited
      for, those of them that need a person. */
  badge: number;
  here: number;
  needs: number;
  /** On the line before a merge. */
  waiting: string | null;
}>;

/** A branch the flow stands on for some steps, one after the other. */
export type FlowZone = Readonly<{ key: string; name: string; tone: FlowLane["tone"]; /** Its first step; -1 for the start. */ from: number }>;

export type FlowScene = FlowPath & Readonly<{ /** The steps there will be. */ steps: readonly PlaybookMilestoneDto[]; views: readonly StepView[]; zones: readonly FlowZone[] }>;

/** The steps as they are drawn, the ones a proposal removes among them. */
export function flowScene(from: Readonly<{
  /** The steps there will be: where answers lead is said about these. */
  steps: readonly PlaybookMilestoneDto[];
  proposed: ProposedFlow | null; agents: NamedAgents; path: ChangePath; changes: FlowChanges | null; selected: string | null;
  /** Whether the Project has somewhere to run commands. */
  environment: boolean;
}>): FlowScene {
  const { steps, proposed, agents, path, changes, environment } = from;
  const drawn = proposed?.drawn ?? steps;
  const flow = flowPath(drawn, path, new Set([...proposed?.marks ?? []].flatMap(([id, mark]) => mark === "removed" ? [id] : [])));
  const place = (target: ExitTarget): FlowExit => {
    switch (target.kind) {
      case "step": return { kind: "step", at: drawn.findIndex((step) => step.id === steps[target.index]!.id) };
      case "stopped": return { kind: "stop" };
      case "stay": return { kind: "again" };
      default: return { kind: target.kind };
    }
  };
  const views = drawn.map((step, at): StepView => {
    const index = steps.findIndex((value) => value.id === step.id);
    const there = index >= 0;
    const stop = flow.stops[at]!;
    const merge = stop.kind === "merge";
    const here = changes?.at.get(step.id) ?? [];
    const needs = here.filter((change) => change.tone === "needs").length;
    const releases = merge && there && stop.via === null && stop.from !== stop.lane ? changes?.releases.get(stop.branch!) ?? [] : [];
    const agent = agents.find((value) => value.id === step.teamAgentId);
    const shape = !agentDecides(step) ? "fact" : step.gate === "human" ? "gate" : "agent";
    // Nothing leads out of a step that would go.
    const [yesActions, noActions] = there ? [sideActions(step, "yes", agents, proposed?.actions ?? null), sideActions(step, "no", agents, proposed?.actions ?? null)] : [[], []];
    return {
      // What it does beside the way is marked there.
      step, mark: proposed?.onlyActs.has(step.id) ? null : proposed?.marks.get(step.id) ?? null, selected: step.id === from.selected,
      shape, sign: shape === "gate" ? "person" : shape === "agent" ? step.teamAgentId ? providerMark(agent?.provider) : "agent" : merge || step.deterministicCheck?.kind !== "pullRequestChecksPassing" ? "github" : "checks",
      ...wordsOf(step, stop, shape, agents, path, releases, there ? place(noTarget(steps, index)) : null),
      said: there ? saidOf(steps, index, agents) : "Removed by the proposal.",
      tools: shape === "agent" ? foldedTools(answeringTools(agent, environment)) : [],
      yes: there ? place(yesTarget(steps, index)) : null, freshYes: proposed?.newExits.has(`${step.id}:yes`) ?? false,
      no: there ? noOf(steps, index, agents, stop, noActions.length > 0, place(noTarget(steps, index)), environment, proposed?.newExits.has(`${step.id}:no`) ?? false) : null,
      yesActions, noActions,
      tone: toneOf(here), badge: merge ? needs : here.length, here: here.length, needs,
      waiting: merge && here.length ? `${here.length} waiting` : null,
    };
  });
  const zones: FlowZone[] = [];
  const enter = (lane: FlowLane, at: number) => { if (zones.at(-1)?.name !== zoneName(lane)) zones.push({ key: `${zones.length}:${lane.key}`, name: zoneName(lane), tone: lane.tone, from: at }); };
  enter(flow.lanes[0]!, -1);
  flow.stops.forEach((stop, at) => enter(flow.lanes[stop.lane]!, at));
  return { ...flow, steps, views, zones };
}

function zoneName(lane: FlowLane): string {
  return lane.kind === "pull" ? "Pull request" : lane.name;
}

/** What needs a person comes before a no: the no may still be worked on. */
export function toneOf(here: readonly FlowChange[]): FlowTone {
  if (here.some((change) => change.tone === "needs" && !change.no)) return "needs";
  return here.some((change) => change.no) ? "no" : "good";
}

/** "Merged to master" as its words and its branch. */
const TO_BRANCH = /^(.*\S)\s+(to|into|in|on)\s+(\S+)$/i;

function wordsOf(step: PlaybookMilestoneDto, stop: FlowStop, shape: StepView["shape"], agents: NamedAgents, path: ChangePath, releases: readonly FlowRelease[], no: FlowExit | null): Pick<StepView, "title" | "lines"> {
  const name = stepName(step);
  if (shape === "gate") return { title: name, lines: [`Approval: ${cleanLine(step.approver, 80) || "a person"}`] };
  if (shape === "agent") return { title: name, lines: [step.teamAgentId ? agentName(step.teamAgentId, agents) : "Default agent"] };
  if (stop.kind !== "merge") return { title: name, lines: ["read by TermLoop"] };
  const branch = stop.branch!;
  const split = TO_BRANCH.exec(name);
  const [title, where] = split?.[3]?.toLowerCase() === branch.toLowerCase() ? [split[1]!, `${split[2]!.toLowerCase()} ${branch}`] : [name, name.toLowerCase().includes(branch.toLowerCase()) ? null : `to ${branch}`];
  // Its zone names the branch already.
  if (stop.via !== null) return { title, lines: [path.tracked.indexOf(branch) > 1 ? "in a later PR" : "in a second PR", "must match the first", ...no?.kind === "again" ? ["if it differs: waits for you"] : []] };
  if (releases.length) return { title, lines: releases.length > 1 ? [`in ${releases.length} release PRs`] : [`in release PR #${releases[0]!.number}`, `${carried(releases[0]!)}`] };
  if (path.kind === "releasePullRequest" && path.tracked.indexOf(branch) > 0) return { title, lines: ["in a release PR"] };
  return { title, lines: where ? [where] : [] };
}

/** What a release pull request brings, in few words. */
function carried(release: FlowRelease): string {
  const count = release.carries.length + release.unlisted;
  return `${release.draft ? "draft, " : ""}${release.complete ? "" : "at least "}${count} ${count === 1 ? "change" : "changes"}, ${release.carries.filter((change) => change.ready).length} ready`;
}

/** The way of a no; null where a merge is only waited for. */
function noOf(steps: readonly PlaybookMilestoneDto[], index: number, agents: NamedAgents, stop: FlowStop, acts: boolean, to: FlowExit, environment: boolean, fresh: boolean): NoView | null {
  const step = steps[index]!;
  if (stop.kind === "merge" && to.kind === "again" && !acts) return null;
  const name = stop.kind === "card" ? fixerOf(step, agents) : null;
  const fixer: FixerView | null = name === null ? null : {
    sign: providerMark(agents.find((agent) => agent.id === step.fixerTeamAgentId)?.provider), title: cleanLine(step.fixerJob?.name, 80) || "Fix the problem",
    lines: [name, "then it is asked again"], tools: fixingTools(environment),
  };
  const where = to.kind === "again" ? stop.via === null ? "it waits and is asked again" : "it waits for you" : to.kind === "stop" ? "it stops and waits for you" : `it goes to ${targetLabel(steps, noTarget(steps, index))}`;
  // A later pull request is no question: here the two are compared.
  return { word: stop.via === null ? "no" : "differs", to, label: `${stop.via === null ? fixer ? "If it is still no" : "If no" : "If it differs from the first"}: ${where}`, fixer, fresh };
}

const item = (from: SideAction | FixerView): LayItem => ({
  form: "form" in from ? from.form : "agent", title: from.title, lines: from.lines, tools: from.tools.map((tool) => tool.name),
  returns: !("form" in from), back: "form" in from ? from.back : null, marked: "form" in from && from.mark !== null,
});

/** What follows a no, in the order it happens. */
export function belowOf(view: StepView): readonly (SideAction | FixerView)[] {
  return [...view.no?.fixer ? [view.no.fixer] : [], ...view.noActions];
}

/** The scene as the layout takes it. `done` is how many changes got there. */
export function layInput({ views, zones, lanes }: FlowScene, done: number | null): LayInput {
  const last = views.length;
  const alive = (at: number) => views[at]?.mark !== "removed";
  const first = views.findIndex((_, at) => alive(at));
  /** Only steps a proposal removes lie between the two. */
  const skips = (from: number, to: number) => to > from && views.slice(from + 1, to).every((_, at) => !alive(from + 1 + at));
  const exit = (at: number, to: FlowExit): LayExit | null => {
    if (to.kind !== "step" && to.kind !== "done") return null;
    const place = to.kind === "step" ? to.at : last;
    return { to: place, word: skips(at, place) ? "" : `${place <= at ? "back to" : "to"} ${place === last ? "Done" : views[place]!.title}` };
  };
  return {
    start: { title: lanes[0]!.name, lines: [lanes[0]!.detail], to: { to: first < 0 ? last : first, word: "" } },
    steps: views.map((view, at) => ({
      shape: view.shape === "fact" ? "small" : "wide", title: view.title, lines: view.lines, marked: view.mark !== null, tools: view.tools.map((tool) => tool.name),
      waiting: view.waiting, yes: view.yes && exit(at, view.yes),
      no: view.no && { word: view.no.word, end: exit(at, view.no.to) ?? { stub: view.no.to.kind === "again" ? "again" : "stop", label: view.no.to.kind === "missing" ? "Step was removed" : "Stops for you" } },
      above: view.yesActions.map(item), below: belowOf(view).map(item),
    })),
    done: { title: "Done", lines: done ? [`${done} ${done === 1 ? "change" : "changes"}`] : [] },
    zones: zones.map((zone) => zone.from),
  };
}
