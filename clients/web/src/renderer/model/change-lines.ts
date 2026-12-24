import type { PlaybookTaskLineState } from "@termloop/contract/current";
import type { TeamsProjectSnapshot } from "../state/teams-snapshot.js";
import type { StatusTone } from "../ui/icons.js";
import type { Attention, ChangePosition, CurrentVerdict } from "./change-model.js";
import type { TechnicalError } from "./technical-error.js";
import { taskRoute } from "./route-model.js";
import { firstStep, projectLines, type WorkflowLine } from "./workflow-lines.js";

/** Where a change is on one line. `index` is the step it stands at or
    stopped on; -1 for one the workflow no longer has. */
export type LinePlace = Readonly<{ line: WorkflowLine; state: PlaybookTaskLineState; index: number | null; startedAtEpochMs: number | null }>;

/** One step a change stands at. With independent lines there can be several. */
export type Standing = Readonly<{
  milestoneId: string;
  index: number;
  stopped: boolean;
  verdict: CurrentVerdict;
  attention: Attention | null;
  /** Why there is no answer, and nothing goes on until a person acts. */
  error: TechnicalError | null;
  /** Docker has no memory free for it now. */
  waitsForMemory: boolean;
  /** It answered no, and its fixer works on that or is about to. */
  fixing: boolean;
  sinceEpochMs: number;
}>;

/** A change's state on one line, in the words every page uses. */
export type ChangeLine = LinePlace & Readonly<{ tone: StatusTone; word: string; /** For a list. */ short: string; needs: boolean }>;

/** What the server reports for each line, or null when it reports none: the
    workflow is one chain, or the server does not know lines. */
export function reportedPlaces(taskId: string, project: TeamsProjectSnapshot): readonly LinePlace[] | null {
  const reported = project.playbook?.independentLines ? project.runtime?.taskLines?.find((task) => task.taskId === taskId)?.lines : undefined;
  if (!reported) return null;
  const milestones = project.playbook!.milestones;
  return projectLines(project).map((line): LinePlace => {
    const found = reported.find((value) => value.startMilestoneId === line.start);
    const state = found?.state ?? "notStarted";
    const stands = state === "at" || state === "stopped";
    return { line, state, index: stands ? milestones.findIndex((milestone) => milestone.id === found!.milestoneId) : null, startedAtEpochMs: found?.startedAtEpochMs ?? null };
  });
}

/** The same for a workflow that is one chain, from the one step the change
    stands at: what lies before is done and what lies after has not begun. */
export function chainPlaces(taskId: string, project: TeamsProjectSnapshot, position: ChangePosition): readonly LinePlace[] {
  const milestones = project.playbook?.milestones ?? [];
  const path = taskRoute(taskId, project)?.path;
  const at = position.kind === "step" || position.kind === "stopped" ? position.index : position.kind === "done" ? milestones.length : 0;
  const place = (line: WorkflowLine): Pick<LinePlace, "state" | "index"> => {
    if (at < 0) return line.start === null ? { state: "stopped", index: -1 } : { state: "notStarted", index: null };
    // An answer may have led past a whole line.
    if (at >= line.end) return { state: !path || milestones.slice(line.first, line.end).some((step) => path.includes(step.id)) ? "done" : "notStarted", index: null };
    if (at < line.first) return { state: "notStarted", index: null };
    if (position.kind === "stopped") return { state: "stopped", index: at };
    // It waits for the branch, so the line has not started.
    return { state: line.start !== null && at === line.first ? "notStarted" : "at", index: at };
  };
  return projectLines(project).map((line) => ({ line, ...place(line), startedAtEpochMs: null }));
}

/** Of a branch reached before lines, or its developer, were turned on. */
export const NOT_FOLLOWED = "Reached before this was turned on, not checked";
export const MERGED_WITHOUT_YES = "Merged without a yes";

const NEEDS: Partial<Record<Attention["kind"], string>> = { blocked: "Stopped at a no", humanGate: "Waits for approval", closedUnmerged: "Closed without merging", cannotEvaluate: "Technical error" };

export function changeLine(place: LinePlace, standing: Standing | undefined): ChangeLine {
  const { line } = place;
  const told = (tone: StatusTone, word: string, short = word, needs = false): ChangeLine => ({ ...place, tone, word, short, needs });
  if (place.state === "stopped") return told("stopped", standing?.verdict === "stopped" || !standing ? "Stopped, needs you" : "Stopped at a no", "Stopped", true);
  if (place.state === "done") return firstStep(line) === line.end ? told("passed", "Reached") : told("passed", "Finished");
  if (place.state === "notFollowed") return told("notRecorded", NOT_FOLLOWED, "Not checked");
  if (standing?.verdict === "blocked" && (standing.fixing || !standing.attention)) return told("blocked", "Answered no, being fixed", "Being fixed");
  if (standing?.attention) return told(standing.verdict === "blocked" ? "blocked" : standing.attention.kind === "cannotEvaluate" ? "error" : "waiting", NEEDS[standing.attention.kind] ?? "Needs you", NEEDS[standing.attention.kind] ?? "Needs you", true);
  if (place.state === "notStarted") return told("notReached", "Has not happened yet", "Not yet");
  if (standing?.verdict === "evaluating") return told("evaluating", "Running now", "Running");
  return told("waiting", "Waiting");
}

/** Merged before its steps said yes: people decided, and nobody waits. */
export function mergedLine(place: LinePlace, answeredNo: boolean): ChangeLine {
  return { ...place, tone: answeredNo || place.state === "stopped" ? "blocked" : "notRecorded", word: MERGED_WITHOUT_YES, short: MERGED_WITHOUT_YES, needs: false };
}

/** The one a list shows where there is room for one: what needs a person,
    then what an agent works on, then what came last. */
export function leading(standings: readonly Standing[]): Standing | undefined {
  const rank = (standing: Standing) => standing.stopped ? 0 : standing.attention ? 1 : standing.verdict === "evaluating" ? 2 : 3;
  return [...standings].sort((left, right) => rank(left) - rank(right) || right.index - left.index)[0];
}
