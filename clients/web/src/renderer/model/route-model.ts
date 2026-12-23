import type { PlaybookExitTakenDto, PlaybookMilestoneDto, PlaybookStoppedTaskDto, PlaybookTaskRouteDto, PlaybookWatchReasonKind } from "@termloop/contract/current";
import type { TeamsProjectSnapshot } from "../state/teams-snapshot.js";
import { cleanLine, cleanText } from "./untrusted.js";

/** The steps a change walked, for a workflow whose answers lead somewhere
    other than the next step. */
export type ChangeRouteView = Readonly<{
  /** Steps in the order the change came to them, with how often an answer
      led it there. */
  walked: readonly Readonly<{ milestoneId: string; title: string; arrivals: number }>[];
  /** The last answer that moved it, in words, or null when none did yet. */
  lastExit: string | null;
}>;

/** Why a change stopped before Done. Titles and evidence are cleaned display
    text. */
export type StopView = Readonly<{ stepTitle: string; reason: string; evidence: string; atEpochMs: number }>;

function title(value: string | undefined): string {
  return cleanLine(value, 120) || "Untitled step";
}

export function taskRoute(taskId: string, snapshot: TeamsProjectSnapshot): PlaybookTaskRouteDto | null {
  return snapshot.runtime?.taskRoutes?.find((route) => route.taskId === taskId) ?? null;
}

export function stoppedTask(taskId: string, snapshot: TeamsProjectSnapshot): PlaybookStoppedTaskDto | null {
  return snapshot.runtime?.stoppedTasks?.find((stopped) => stopped.taskId === taskId) ?? null;
}

const WATCH_REASON_WORDS: Record<PlaybookWatchReasonKind, (detail: string) => string> = {
  ciFailed: (check) => check ? `CI check ${check} failed` : "CI failed",
  mergeConflict: () => "the pull request got a merge conflict",
  changesRequested: (reviewer) => `${reviewer || "a reviewer"} requested changes`,
  reviewComment: (path) => path ? `a new review comment on ${path}` : "a new review comment",
};

/** What ended a watched step's yes, in words; empty when an answer moved it. */
function watchReasonWords(exit: PlaybookExitTakenDto): string {
  return (exit.watchReasons ?? []).map((reason) => WATCH_REASON_WORDS[reason.kind](cleanLine(reason.detail, 120))).join(" and ");
}

function lastExitLabel(exit: PlaybookExitTakenDto): string {
  const to = exit.to === "done" ? "Done"
    : exit.to === "step" ? title(exit.toMilestoneTitle)
    : "Stopped";
  const seen = watchReasonWords(exit);
  if (seen) return `${exit.to === "stopped" ? "Stopped" : `Back to ${title(exit.toMilestoneTitle)}`}: ${seen}`;
  return `${title(exit.milestoneTitle)} was answered ${exit.answer} → ${to}`;
}

/** The path up to where the change stands. An answer taken back returns it to
    an earlier step of its path, and the server keeps the rest. */
export function walkedSteps(route: PlaybookTaskRouteDto, currentId: string | undefined): readonly string[] {
  const at = currentId === undefined ? -1 : route.path.indexOf(currentId);
  return at < 0 ? route.path : route.path.slice(0, at + 1);
}

export function changeRoute(route: PlaybookTaskRouteDto | null, walked: readonly string[], milestones: readonly PlaybookMilestoneDto[]): ChangeRouteView | null {
  if (!route) return null;
  return {
    walked: walked.map((milestoneId) => ({
      milestoneId,
      title: title(milestones.find((milestone) => milestone.id === milestoneId)?.title),
      arrivals: route.stepEntries.find((entry) => entry.milestoneId === milestoneId)?.count ?? 0,
    })),
    lastExit: route.lastExit ? lastExitLabel(route.lastExit) : null,
  };
}

/** `line`: only its line ends; the others go on. */
export function stopView(stopped: PlaybookStoppedTaskDto, line = false): StopView {
  const stepTitle = title(stopped.milestoneTitle);
  return {
    stepTitle,
    reason: stopped.reason === "stepEntryLimitReached"
      ? `It would go to ${title(stopped.limitedMilestoneTitle)} again, but was already there as often as the workflow allows.`
      : `${stepTitle} was answered no, and ${line ? "its line" : "the workflow"} ends there.`,
    evidence: cleanText(stopped.evidence),
    atEpochMs: stopped.stoppedAtEpochMs,
  };
}
