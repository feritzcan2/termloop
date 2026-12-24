import type { ActionRunView } from "./action-model.js";
import type { ChangeView } from "./change-model.js";
import { OFF_WORDS } from "./off-change.js";
import type { ChangeLine, Standing } from "./change-lines.js";
import type { ChangePath } from "./change-path.js";
import { changeLabel } from "./flow-changes.js";
import { capitalized } from "./workflow-facts.js";
import { firstStep } from "./workflow-lines.js";

/** How the changes of a Project stand at one step. `no` and `needs` wait for
    a person; `unchecked` got no answer, for a technical
    error; `fixing` is a no that an agent works on. */
export type StepCounts = Readonly<{ passed: number; no: number; needs: number; unchecked: number; fixing: number; waiting: number; checking: number; /** Merged although it said no. */ merged: number; /** Why `unchecked` got none, when it is the same for all. */ cause?: string }>;
/** `reached`: how many changes the line has started for. */
export type LineCounts = Readonly<{ steps: ReadonlyMap<string, StepCounts>; reached: readonly number[]; /** The same for changes whose developer is off, which nothing else counts. */ off: readonly number[]; /** What came of each side action, by `actionKey`. */ actions: ReadonlyMap<string, readonly AnswerPart[]> }>;

export function actionKey(stepId: string, { kind, answer }: Pick<ActionRunView, "kind" | "answer">): string {
  return `${stepId}:${answer}:${kind}`;
}

/** What came of the side actions of all changes, the latest run of each. */
function actionCounts(changes: readonly ChangeView[]): LineCounts["actions"] {
  const found = new Map<string, Map<string, { count: number; tone: ActionRunView["tone"]; sent: boolean }>>();
  for (const change of changes) for (const step of change.steps) {
    const seen = new Set<string>();
    for (const run of step.actions) {
      const key = actionKey(step.milestoneId, run);
      if (seen.has(key)) continue;
      seen.add(key);
      const labels = found.get(key) ?? new Map<string, { count: number; tone: ActionRunView["tone"]; sent: boolean }>();
      labels.set(run.label, { count: (labels.get(run.label)?.count ?? 0) + 1, tone: run.tone, sent: run.sentTo !== null });
      found.set(key, labels);
    }
  }
  return new Map([...found].map(([key, labels]) => [key, [...labels].map(([label, { count, tone, sent }]) => ({ ...actionPart(tone), ...sent ? { sent } : {}, text: `${count} ${label.toLowerCase()}${tone === "error" && count > 1 ? "s" : ""}` }))]));
}

/** How the state of a side action reads. */
export function actionPart(tone: ActionRunView["tone"]): Pick<AnswerPart, "tone"> {
  return tone === "blocked" ? { tone: "no" } : tone === "error" ? { tone: "error" } : tone === "notRecorded" ? { tone: "ask" } : tone === "evaluating" ? { tone: "run" } : {};
}

const NONE: StepCounts = { passed: 0, no: 0, needs: 0, unchecked: 0, fixing: 0, waiting: 0, checking: 0, merged: 0 };

export type Counted = Exclude<keyof StepCounts, "cause">;

function standsAs({ stopped, verdict, attention, fixing }: Standing): Counted {
  if (stopped) return "no";
  if (verdict === "blocked") return attention && !fixing ? "no" : "fixing";
  if (attention?.kind === "cannotEvaluate") return "unchecked";
  return attention ? "needs" : verdict === "evaluating" ? "checking" : "waiting";
}

type CountedAt = Readonly<{ stepId: string; as: Counted; cause: string | null }>;

/** What one change counts as at each step it got to. */
function countedAt(change: ChangeView): readonly CountedAt[] {
  return [
    ...change.steps.flatMap((step, at): CountedAt[] => {
      if (step.isCurrent) return [];
      if (step.state === "passed") return [{ stepId: step.milestoneId, as: "passed", cause: null }];
      // Its line ended there without a yes and nobody stands there: it merged.
      return step.state === "blocked" && change.lines.some((line) => line.index === at) ? [{ stepId: step.milestoneId, as: "merged", cause: null }] : [];
    }),
    ...change.standings.map((value) => ({ stepId: value.milestoneId, as: standsAs(value), cause: value.error?.cause ?? null })),
  ];
}

export function lineCounts(all: readonly ChangeView[]): LineCounts {
  const changes = all.filter((change) => !change.off);
  const steps = new Map<string, StepCounts>();
  const reached: number[] = [];
  const off: number[] = [];
  const reach = (counts: number[], change: ChangeView) => change.lines.forEach((line, at) => { counts[at] = (counts[at] ?? 0) + Number(line.state !== "notStarted"); });
  for (const change of all) reach(change.off ? off : reached, change);
  const missing = new Map<string, Set<string | null>>();
  for (const change of changes) {
    for (const { stepId, as, cause } of countedAt(change)) {
      const known = steps.get(stepId) ?? NONE;
      steps.set(stepId, { ...known, [as]: known[as] + 1 });
      if (as === "unchecked") missing.set(stepId, (missing.get(stepId) ?? new Set()).add(cause));
    }
  }
  for (const [id, [cause, ...others]] of missing) if (cause && !others.length) steps.set(id, { ...steps.get(id)!, cause });
  return { steps, reached, off, actions: actionCounts(changes) };
}

/** `ask`: a person has to do something. `run`: it runs now.
    `error`: it could not be done, and a person fixes that. */
export type AnswerPart = Readonly<{ text: string; tone?: "yes" | "no" | "ask" | "run" | "error"; /** Messages, which can be listed. */ sent?: true }>;

/** What a card says below its question; nothing where nobody got yet. */
export type CardAnswer = Readonly<{ parts: readonly AnswerPart[]; reason: string; /** The way behind it was taken. */ yes: boolean; /** Its way for a no was taken. */ no: boolean }>;

const EMPTY: CardAnswer = { parts: [], reason: "", yes: false, no: false };

/** One number on a card, and which changes it stands for. */
export type CountedPart = Readonly<{ key: Counted; count: number; word: string; tone?: AnswerPart["tone"] }>;

/** The numbers of a step, those that are over first. */
export function countedParts(counts: StepCounts = NONE): readonly CountedPart[] {
  const words: readonly (readonly [Counted, string, AnswerPart["tone"]?])[] = [
    ["passed", "passed", "yes"], ["no", "no", "no"], ["needs", counts.needs === 1 ? "needs you" : "need you", "ask"], ["unchecked", counts.unchecked === 1 ? "technical error" : "technical errors", "error"], ["fixing", "being fixed", "run"], ["checking", "checking", "run"], ["waiting", "not yet"], ["merged", "merged anyway"],
  ];
  return words.flatMap(([key, word, tone]) => counts[key] ? [{ key, count: counts[key], word, ...tone ? { tone } : {} }] : []);
}

/** A change behind a number, with what was said about it there. */
export type CountedChange = Readonly<{ taskId: string; name: string; reason: string; pull: Readonly<{ number: number; url: string }> | null }>;

export function changesCounted(changes: readonly ChangeView[], stepId: string, key: Counted, path: Pick<ChangePath, "kind">): readonly CountedChange[] {
  return changes.filter((change) => !change.off && countedAt(change).some((at) => at.stepId === stepId && at.as === key)).map((change) => {
    const step = change.steps.find((value) => value.milestoneId === stepId);
    const pr = change.pullRequest;
    return { taskId: change.taskId, name: namedChange(changeLabel(change, path), change.title), reason: step?.error ? capitalized(step.error.message) : step?.decisionReason || step?.evidence || "", pull: pr?.url ? { number: pr.number, url: pr.url } : null };
  });
}

/** A label is not said again where the title begins with it. */
export function namedChange(label: string, title: string): string {
  const start = title.replace(/^[[(\s]+/, "");
  const said = start.toLowerCase().startsWith(label.toLowerCase()) && !/^[\p{L}\p{N}]/u.test(start.slice(label.length));
  return said ? title : `${label} ${title}`;
}

/** What the flow says that the word before it does not. */
function told(standing: string | undefined): string | null {
  return !standing || ["Not yet", "Checking", "Reviewing", "Not checked yet"].includes(standing) ? null : standing.replace(/^Needs you, (answered no|stopped here)$/, "Needs you");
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
  const says = (...parts: AnswerPart[]): CardAnswer => ({ parts, reason, yes: false, no: false });
  const saysNo = (...parts: AnswerPart[]): CardAnswer => ({ ...says(...parts), no: true });
  if (stands && change.off) return says({ text: stands.verdict === "evaluating" ? "Checking now" : stands.stopped || stands.verdict === "blocked" ? "No" : "Stands here" });
  if (stands) switch (standsAs(stands)) {
    case "no": return saysNo({ text: `No, ${inside(now ?? "Needs you")}`, tone: "no" });
    case "fixing": return saysNo({ text: "No" }, { text: inside(now ?? "Being fixed"), ...stands.fixing ? { tone: "run" as const } : {} });
    case "needs": return says({ text: stands.attention?.kind === "humanGate" ? "Waits for approval" : now ?? "Needs you", tone: "ask" });
    case "unchecked": return { ...says({ text: `Technical error${stands.error ? `: ${stands.error.cause}` : ""}`, tone: "error" }), reason: stands.error && stands.error.message !== stands.error.cause ? capitalized(stands.error.message) : step.evidence };
    case "checking": return says({ text: now ?? "Checking now", tone: "run" });
    default: return says({ text: now ?? "Not yet" });
  }
  if (step.state === "blocked") return saysNo({ text: "No" });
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
