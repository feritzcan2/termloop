import type { ActionRunView } from "./action-model.js";
import type { TeamsProjectSnapshot } from "../state/teams-snapshot.js";
import { byUrgency } from "./board-model.js";
import { projectChanges, type ChangeView } from "./change-model.js";
import { OFF_WORDS } from "./off-change.js";
import type { ChangeLine, Standing } from "./change-lines.js";
import type { ChangePath } from "./change-path.js";
import { changeLabel } from "./flow-changes.js";
import { firstStep } from "./workflow-lines.js";

/** How the changes of a Project stand at one step. `no` and `needs` wait for
    a person; `unchecked` got no answer, as something its agent needs is
    missing; `fixing` is a no that an agent works on. */
export type StepCounts = Readonly<{ passed: number; no: number; needs: number; unchecked: number; fixing: number; waiting: number; checking: number; /** Merged although it said no. */ merged: number; /** The service all of `unchecked` miss, when it is one. */ noAccessTo?: string }>;
/** `reached`: how many changes the line has started for. */
export type LineCounts = Readonly<{ steps: ReadonlyMap<string, StepCounts>; reached: readonly number[]; /** The same for changes whose developer is off, which nothing else counts. */ off: readonly number[]; /** What came of each side action, by `actionKey`. */ actions: ReadonlyMap<string, readonly AnswerPart[]> }>;

export function actionKey(stepId: string, { kind, answer }: Pick<ActionRunView, "kind" | "answer">): string {
  return `${stepId}:${answer}:${kind}`;
}

/** What came of the side actions of all changes, the latest run of each. */
function actionCounts(changes: readonly ChangeView[]): LineCounts["actions"] {
  const found = new Map<string, Map<string, { count: number; tone: ActionRunView["tone"] }>>();
  for (const change of changes) for (const step of change.steps) {
    const seen = new Set<string>();
    for (const run of step.actions) {
      const key = actionKey(step.milestoneId, run);
      if (seen.has(key)) continue;
      seen.add(key);
      const labels = found.get(key) ?? new Map<string, { count: number; tone: ActionRunView["tone"] }>();
      labels.set(run.label, { count: (labels.get(run.label)?.count ?? 0) + 1, tone: run.tone });
      found.set(key, labels);
    }
  }
  return new Map([...found].map(([key, labels]) => [key, [...labels].map(([label, { count, tone }]) => ({ ...actionPart(tone), text: `${count} ${label.toLowerCase()}` }))]));
}

/** How the state of a side action reads. */
export function actionPart(tone: ActionRunView["tone"]): Pick<AnswerPart, "tone"> {
  return tone === "blocked" ? { tone: "no" } : tone === "notRecorded" ? { tone: "ask" } : tone === "evaluating" ? { tone: "run" } : {};
}

const NONE: StepCounts = { passed: 0, no: 0, needs: 0, unchecked: 0, fixing: 0, waiting: 0, checking: 0, merged: 0 };

type Counted = Exclude<keyof StepCounts, "noAccessTo">;

function standsAs({ stopped, verdict, attention, fixing }: Standing): Counted {
  if (stopped) return "no";
  if (verdict === "blocked") return attention && !fixing ? "no" : "fixing";
  if (attention?.kind === "cannotEvaluate") return "unchecked";
  return attention ? "needs" : verdict === "evaluating" ? "checking" : "waiting";
}

export function lineCounts(all: readonly ChangeView[]): LineCounts {
  const changes = all.filter((change) => !change.off);
  const steps = new Map<string, StepCounts>();
  const reached: number[] = [];
  const off: number[] = [];
  const reach = (counts: number[], change: ChangeView) => change.lines.forEach((line, at) => { counts[at] = (counts[at] ?? 0) + Number(line.state !== "notStarted"); });
  for (const change of all) reach(change.off ? off : reached, change);
  const missing = new Map<string, Set<string | null>>();
  const count = (id: string, key: Counted) => { const known = steps.get(id) ?? NONE; steps.set(id, { ...known, [key]: known[key] + 1 }); };
  for (const change of changes) {
    change.steps.forEach((step, at) => {
      if (step.isCurrent) return;
      if (step.state === "passed") count(step.milestoneId, "passed");
      // Its line ended there without a yes and nobody stands there: it merged.
      else if (step.state === "blocked" && change.lines.some((line) => line.index === at)) count(step.milestoneId, "merged");
    });
    for (const value of change.standings) {
      const as = standsAs(value);
      count(value.milestoneId, as);
      if (as === "unchecked") missing.set(value.milestoneId, (missing.get(value.milestoneId) ?? new Set()).add(value.noAccessTo));
    }
  }
  for (const [id, [service, ...others]] of missing) if (service && !others.length) steps.set(id, { ...steps.get(id)!, noAccessTo: service });
  return { steps, reached, off, actions: actionCounts(changes) };
}

/** `ask`: a person has to do something. `run`: it runs now. */
export type AnswerPart = Readonly<{ text: string; tone?: "no" | "ask" | "run" }>;

/** What a card says below its question; nothing where nobody got yet. */
export type CardAnswer = Readonly<{ parts: readonly AnswerPart[]; reason: string; /** The way behind it was taken. */ yes: boolean }>;

const EMPTY: CardAnswer = { parts: [], reason: "", yes: false };

export function countedAnswer(counts: StepCounts = NONE): CardAnswer {
  const words: readonly (readonly [Counted, string, AnswerPart["tone"]?])[] = [
    ["passed", "passed"], ["no", "no", "no"], ["needs", counts.needs === 1 ? "needs you" : "need you", "ask"], ["unchecked", `couldn't check${counts.noAccessTo ? `: no access to ${counts.noAccessTo}` : ""}`, "ask"], ["fixing", "being fixed"], ["checking", "checking", "run"], ["waiting", "waiting"], ["merged", "merged anyway"],
  ];
  return { ...EMPTY, parts: words.flatMap(([key, word, tone]) => counts[key] ? [{ text: `${counts[key]} ${word}`, ...tone ? { tone } : {} }] : []) };
}

/** What the flow says that the word before it does not. */
function told(standing: string | undefined): string | null {
  return !standing || ["Waiting", "Checking", "Reviewing", "Not checked yet"].includes(standing) ? null : standing.replace(/^Needs you, (answered no|stopped here)$/, "Needs you");
}

/** What one change got at a step. `standing` is what the flow says about it
    where it stands. */
export function changeAnswer(change: ChangeView, stepId: string, standing: string | undefined): CardAnswer {
  const index = change.steps.findIndex((step) => step.milestoneId === stepId);
  const step = change.steps[index];
  if (!step) return EMPTY;
  const stands = change.standings.find((value) => value.milestoneId === stepId);
  const reason = step.decisionReason || step.evidence;
  const now = told(standing);
  const says = (...parts: AnswerPart[]): CardAnswer => ({ parts, reason, yes: false });
  if (stands && change.off) return says({ text: stands.verdict === "evaluating" ? "Checking now" : stands.stopped || stands.verdict === "blocked" ? "No" : "Stands here" });
  if (stands) switch (standsAs(stands)) {
    case "no": return says({ text: `No, ${inside(now ?? "Needs you")}`, tone: "no" });
    case "fixing": return says({ text: "No" }, { text: inside(now ?? "Being fixed"), ...stands.fixing ? { tone: "run" as const } : {} });
    case "needs": return says({ text: stands.attention?.kind === "humanGate" ? "Waits for approval" : now ?? "Needs you", tone: "ask" });
    case "unchecked": return says({ text: `Couldn't check${stands.noAccessTo ? `: no access to ${stands.noAccessTo}` : ""}`, tone: "ask" });
    case "checking": return says({ text: now ?? "Checking now", tone: "run" });
    default: return says({ text: now ?? "Waiting" });
  }
  if (step.state === "blocked") return says({ text: "No" });
  if (step.state === "passed") return { ...says({ text: "Yes" }), yes: true };
  if (step.state === "notRecorded") return { ...EMPTY, parts: [{ text: "No answer kept" }] };
  const line = change.lines.find((value) => index >= value.line.first && index < value.line.end);
  return line?.state === "done" ? { ...EMPTY, parts: [{ text: "Not asked" }] } : EMPTY;
}

const inside = (text: string) => text.charAt(0).toLowerCase() + text.slice(1);

/** What the heading of a line has to say about one change: only what none of
    its cards does. `standing` as above, about the step that starts it. */
export function lineNote(change: ChangeView, at: ChangeLine, standing: string | undefined): AnswerPart | null {
  const { line, state, index } = at;
  const asks = at.needs ? { tone: "ask" as const } : {};
  if (state === "notStarted" || line.start !== null && index === line.first) return { text: (change.off ? null : told(standing)) ?? (at.needs ? at.word : "Has not happened yet"), ...asks };
  if (state === "notFollowed") return { text: at.word };
  if (state === "done") return firstStep(line) < line.end && change.steps[line.end - 1]?.state === "passed" ? null : { text: at.word };
  // It stands at a step that is not in the workflow any more.
  return index === -1 ? { text: at.word, ...asks } : null;
}

/** One sentence about how a change got where it is; null when nothing about
    it is out of the ordinary. */
export function changeNote(change: ChangeView): string | null {
  if (change.closed) return "This change is closed.";
  if (change.off) return `${OFF_WORDS}. Nothing new starts for this change.`;
  if (change.closedUnmerged) return "Its pull request was closed without merging.";
  if (!change.independent) return null;
  const at = change.lines.findIndex((line) => line.tone === "blocked" || line.state === "stopped");
  const from = change.lines[at];
  const next = from && change.lines.slice(at + 1).find((line) => line.state !== "notStarted");
  const step = from?.index === null || from?.index === undefined ? undefined : change.steps[from.index];
  if (from && next && step) return `${from.line.start === null ? "Merged" : `Went on to ${next.line.branch}`} although "${step.title}" said no.`;
  return null;
}

/** Nothing moves on some line until a person does something. */
export function needsYou(change: ChangeView): boolean {
  return change.closedUnmerged && change.attention !== null || change.lines.some((line) => line.needs);
}

export type FollowRow = Readonly<{ change: ChangeView; label: string }>;

/** Needs a person, then at work, then waiting, then what is finished, then
    what is off. */
export function changesToFollow(project: TeamsProjectSnapshot, path: Pick<ChangePath, "kind">, search: string): readonly FollowRow[] {
  const words = search.toLowerCase().split(/\s+/).filter(Boolean);
  const rank = (change: ChangeView) => change.off ? 5 : needsYou(change) ? 0 : change.lines.some((line) => line.tone === "evaluating") ? 1 : change.standings.length ? 2 : change.position.kind === "done" ? 4 : 3;
  return projectChanges(project)
    .map((change) => ({ change, label: changeLabel(change, path) }))
    .filter(({ change: { title, pullRequest: pr }, label }) => {
      const text = [title, label, pr?.title, pr?.headBranch, pr?.authorLogin, pr ? `#${pr.number}` : ""].join(" ").toLowerCase();
      return words.every((word) => text.includes(word));
    })
    .sort((left, right) => rank(left.change) - rank(right.change) || byUrgency(left.change, right.change));
}
