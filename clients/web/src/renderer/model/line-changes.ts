import type { TeamsProjectSnapshot } from "../state/teams-snapshot.js";
import { byUrgency } from "./board-model.js";
import { projectChanges, type ChangeView } from "./change-model.js";
import type { ChangePath } from "./change-path.js";
import { changeLabel } from "./flow-changes.js";

/** How the changes of a Project stand at one step. */
export type StepCounts = Readonly<{ passed: number; no: number; waiting: number; checking: number }>;
/** `reached`: how many changes the line has started for. */
export type LineCounts = Readonly<{ steps: ReadonlyMap<string, StepCounts>; reached: readonly number[]; needs: readonly number[] }>;

const NONE: StepCounts = { passed: 0, no: 0, waiting: 0, checking: 0 };

export function lineCounts(changes: readonly ChangeView[]): LineCounts {
  const steps = new Map<string, StepCounts>();
  const reached: number[] = [];
  const needs: number[] = [];
  const count = (id: string, key: keyof StepCounts) => { const known = steps.get(id) ?? NONE; steps.set(id, { ...known, [key]: known[key] + 1 }); };
  for (const change of changes) {
    for (const step of change.steps) if (step.state === "passed" && !step.isCurrent) count(step.milestoneId, "passed");
    for (const { milestoneId, verdict } of change.standings) count(milestoneId, verdict === "blocked" || verdict === "stopped" ? "no" : verdict === "evaluating" ? "checking" : "waiting");
    change.lines.forEach((line, at) => {
      reached[at] = (reached[at] ?? 0) + Number(line.state !== "notStarted");
      needs[at] = (needs[at] ?? 0) + Number(line.needs);
    });
  }
  return { steps, reached, needs };
}

/** What the lower half of a card says. */
export type CardAnswer = Readonly<{ tone: "yes" | "no" | "wait" | "run" | "none"; word: string; text: string; /** What happens there now, beside the answer. */ now?: string; /** How many got no, for all changes. */ no?: string }>;

export function countedAnswer(counts: StepCounts | undefined): CardAnswer {
  const { passed, no, waiting, checking } = counts ?? NONE;
  const now = [waiting ? `${waiting} waiting` : "", checking ? `${checking} checking` : ""].filter(Boolean);
  // Many changes are at once in every state, so the card has the colour of none.
  return { tone: "none", word: `${passed} passed`, text: now.join(", ") || (no ? "" : "Nobody is waiting"), ...no ? { no: `${no} no` } : {} };
}

/** What one change got at a step. `standing` is what the flow says about it
    where it stands. */
export function changeAnswer(change: ChangeView, stepId: string, standing: string | undefined): CardAnswer {
  const index = change.steps.findIndex((step) => step.milestoneId === stepId);
  const step = change.steps[index];
  if (!step) return { tone: "none", word: "Not started", text: "" };
  const stands = change.standings.find((value) => value.milestoneId === stepId);
  const reason = step.decisionReason || step.evidence;
  const now = standing && !["Waiting", "Checking", "Reviewing", "Not checked yet"].includes(standing) ? { now: standing } : {};
  if (stands?.stopped || step.state === "blocked") return { tone: "no", word: "No", text: reason, ...now };
  if (stands?.verdict === "evaluating") return { tone: "run", word: "Checking now", text: reason, ...now };
  if (stands) return { tone: "wait", word: stands.attention?.kind === "humanGate" ? "Waits for approval" : stands.attention ? "Needs you" : "Waiting", text: reason, ...now };
  if (step.state === "passed") return { tone: "yes", word: "Yes", text: reason };
  if (step.state === "notRecorded") return { tone: "none", word: "No answer kept", text: "" };
  const line = change.lines.find((value) => index >= value.line.first && index < value.line.end);
  return { tone: "none", word: line?.state === "notFollowed" ? "Not checked" : line?.state === "done" || line?.state === "stopped" ? "Not asked" : "Not started", text: "" };
}

/** One sentence about how a change got where it is; null when nothing about
    it is out of the ordinary. */
export function changeNote(change: ChangeView): string | null {
  if (change.closed) return "This change is closed.";
  if (change.closedUnmerged) return "Its pull request was closed without merging.";
  if (!change.independent) return null;
  const at = change.lines.findIndex((line) => line.tone === "blocked" || line.state === "stopped");
  const from = change.lines[at];
  const next = from && change.lines.slice(at + 1).find((line) => line.state !== "notStarted");
  const step = from?.index === null || from?.index === undefined ? undefined : change.steps[from.index];
  if (from && next && step) return `${from.line.start === null ? "Merged" : `Went on to ${next.line.branch}`} although "${step.title}" said no. ${next.state === "notFollowed" ? "" : `The ${next.line.branch} line started anyway.`}`.trim();
  return null;
}

/** Nothing moves on some line until a person does something. */
export function needsYou(change: ChangeView): boolean {
  return change.closedUnmerged && change.attention !== null || change.lines.some((line) => line.needs);
}

export type FollowRow = Readonly<{ change: ChangeView; label: string }>;

/** Needs a person, then at work, then waiting, then what is finished. */
export function changesToFollow(project: TeamsProjectSnapshot, path: Pick<ChangePath, "kind">, search: string): readonly FollowRow[] {
  const words = search.toLowerCase().split(/\s+/).filter(Boolean);
  const rank = (change: ChangeView) => needsYou(change) ? 0 : change.lines.some((line) => line.tone === "evaluating") ? 1 : change.standings.length ? 2 : change.position.kind === "done" ? 4 : 3;
  return projectChanges(project)
    .map((change) => ({ change, label: changeLabel(change, path) }))
    .filter(({ change: { title, pullRequest: pr }, label }) => {
      const text = [title, label, pr?.title, pr?.headBranch, pr?.authorLogin, pr ? `#${pr.number}` : ""].join(" ").toLowerCase();
      return words.every((word) => text.includes(word));
    })
    .sort((left, right) => rank(left.change) - rank(right.change) || byUrgency(left.change, right.change));
}
