import type { PlaybookMilestoneDto } from "@termloop/contract/current";
import type { ChangePath } from "./change-path.js";
import type { FlowChange, FlowChanges, FlowRelease } from "./flow-changes.js";
import { flowPath, type FlowPath, type FlowStop } from "./flow-path.js";
import { answererName, checkWords, countWords, jumpWords, noWords, releaseWords, saidOf, sideActions, yesGoesOn, type NoWords, type SideAction } from "./flow-words.js";
import { stepName } from "./workflow-exits.js";
import type { NamedAgents } from "./workflow-facts.js";
import type { FlowItem, FlowSide } from "./workflow-flow.js";
import type { ChangeMark, ProposedFlow } from "./workflow-proposal.js";

/** Changes are named where there are no more than these; otherwise counted. */
const NAMED = 2;

/** Everything the flow says about one step. The words are made once, so the
    layout counts the same lines that are shown. */
export type StepView = Readonly<{
  step: PlaybookMilestoneDto;
  mark: ChangeMark | null;
  selected: boolean;
  /** For a screen reader: who answers, and where yes and no lead. */
  said: string;
  answerer: string;
  title: string;
  /** The branch a merge leads to. */
  branch: string | null;
  no: NoWords | null;
  freshNo: boolean;
  yesActions: readonly SideAction[];
  noActions: readonly SideAction[];
  jump: string | null;
  /** The later pull request a merge passes, which is compared. */
  check: ReturnType<typeof checkWords> | null;
  /** Whether a yes goes on along the line. */
  onward: boolean;
  /** The changes at it, and the few that are named. */
  here: number;
  needs: number;
  rows: readonly FlowChange[];
  releases: readonly FlowRelease[];
}>;

/** The steps as they are drawn, the ones a proposal removes among them. */
export function flowViews(from: Readonly<{
  /** The steps there will be: where answers lead is said about these. */
  steps: readonly PlaybookMilestoneDto[];
  proposed: ProposedFlow | null; agents: NamedAgents; path: ChangePath; changes: FlowChanges | null; selected: string | null;
}>): FlowPath & Readonly<{ drawn: readonly PlaybookMilestoneDto[]; views: readonly StepView[] }> {
  const { steps, proposed, agents, path, changes } = from;
  const drawn = proposed?.drawn ?? steps;
  const flow = flowPath(drawn, path, new Set([...proposed?.marks ?? []].flatMap(([id, mark]) => mark === "removed" ? [id] : [])));
  const views = drawn.map((step, at): StepView => {
    const index = steps.findIndex((value) => value.id === step.id);
    const stop = flow.stops[at]!;
    // What it does beside the way is marked there.
    const mark = proposed?.onlyActs.has(step.id) ? null : proposed?.marks.get(step.id) ?? null;
    const here = changes?.at.get(step.id) ?? [];
    const there = index >= 0;
    const merge = stop.kind === "merge";
    const check = stop.via !== null && stop.branch !== null && there ? checkWords(stop.branch) : null;
    return {
      step, mark, selected: step.id === from.selected,
      said: there ? saidOf(steps, index, agents) : "Removed by the proposal.",
      answerer: answererName(step, agents), title: stepName(step), branch: stop.branch,
      no: there ? noWords(steps, index, agents, stop) : null,
      freshNo: proposed?.newExits.has(`${step.id}:no`) ?? false,
      yesActions: sideActions(step, "yes", agents, proposed?.actions ?? null), noActions: sideActions(step, "no", agents, proposed?.actions ?? null),
      jump: there ? jumpWords(steps, index) : null, check, onward: !there || yesGoesOn(steps, index),
      here: here.length, needs: here.filter((change) => change.tone === "needs").length,
      rows: (!merge || check) && here.length <= NAMED ? here : [],
      releases: merge && there && !check && stop.branch !== null && stop.from !== stop.lane ? changes?.releases.get(stop.branch) ?? [] : [],
    };
  });
  return { ...flow, drawn, views };
}

/** The words of a step, as the layout counts them. */
export function flowItem(view: StepView, stop: FlowStop): FlowItem {
  const side = ({ title, detail, mark }: SideAction): FlowSide => ({ title, detail, marked: mark !== null });
  const counts = countWords(view.here, view.needs, stop.kind === "card" ? "here" : "waiting");
  return {
    ...stop, title: view.title, counts: view.here ? [counts.here, ...counts.needs ? [counts.needs] : []] : [], rows: view.rows.length,
    no: view.no, yesActions: view.yesActions.map(side), noActions: view.noActions.map(side), jump: view.jump,
    releases: view.releases.map(releaseWords), check: view.check?.title ?? null, marked: view.mark !== null,
  };
}
