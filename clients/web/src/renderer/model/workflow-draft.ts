import type {
  PlaybookCheckDto, PlaybookDeterministicCheckDto, PlaybookDeterministicCheckKind, PlaybookDto, PlaybookExitProblemDto,
  PlaybookMilestoneDto, PlaybookStepAnswer, TeamAgentDto,
} from "@termloop/contract/current";
import { stepAgentChoices, stepAgentProblems } from "../state/step-agents.js";
import { deterministicCheckLabel } from "./change-model.js";
import { commentProblem, stepComment } from "./workflow-actions.js";
import { exitProblemLabel, exitProblems } from "./workflow-exits.js";

/** Edits of a workflow before it is saved. The draft is the server's own
    Playbook with only the edited fields replaced, so everything this screen
    does not show goes back as it came. */

export const STEPS_MAX = 24;
export const STEP_ENTRIES_DEFAULT = 3;
export const STEP_ENTRIES_MAX = 10;
export const STEP_NAME_MAX_BYTES = 120;
export const QUESTION_MAX_BYTES = 9_216;
const BASE_BRANCH_MAX_BYTES = 255;

const encoder = new TextEncoder();
const bytes = (value: string) => encoder.encode(value).length;

/** One step with some fields replaced; `undefined` takes the field away. */
export type StepChange = { readonly [Field in keyof PlaybookMilestoneDto]?: PlaybookMilestoneDto[Field] | undefined };

export function changeStep(draft: PlaybookDto, id: string, change: StepChange): PlaybookDto {
  return { ...draft, milestones: draft.milestones.map((step) => step.id === id ? withFields(step, change) : step) };
}

function withFields(step: PlaybookMilestoneDto, change: StepChange): PlaybookMilestoneDto {
  return Object.fromEntries(Object.entries({ ...step, ...change }).filter(([, value]) => value !== undefined)) as unknown as PlaybookMilestoneDto;
}

/** Puts a new step at place `at`, or last. The server gives it its routine,
    so there is none to name yet. */
export function addStep(draft: PlaybookDto, id: string, at = draft.milestones.length): PlaybookDto {
  const step: PlaybookMilestoneDto = {
    id, title: "New step", gate: "automatic", routineId: "", retryDelaySeconds: 600, completeWhen: "",
    whileWaiting: { mode: "off", instructions: "" }, approver: null, deterministicCheck: null, agentReport: "off",
  };
  return { ...draft, milestones: [...draft.milestones.slice(0, at), step, ...draft.milestones.slice(at)] };
}

/** Exits that led to the step keep naming it, which `workflowProblems` then
    reports on the steps they belong to. */
export function removeStep(draft: PlaybookDto, id: string): PlaybookDto {
  return { ...draft, milestones: draft.milestones.filter((step) => step.id !== id) };
}

export function moveStep(draft: PlaybookDto, id: string, by: -1 | 1): PlaybookDto {
  const from = draft.milestones.findIndex((step) => step.id === id);
  const other = draft.milestones[from + by];
  if (from < 0 || !other) return draft;
  const milestones = [...draft.milestones];
  milestones[from + by] = milestones[from]!;
  milestones[from] = other;
  return { ...draft, milestones };
}

/** Where an answer leads, as the editor's list names it: a default, an end,
    or `step:<id>`. */
export type ExitChoice = "next" | "done" | "stay" | "stop" | `step:${string}`;

export function exitChoice(step: PlaybookMilestoneDto, answer: PlaybookStepAnswer): ExitChoice {
  const exit = answer === "yes" ? step.onYes : step.onNo;
  if (exit?.kind === "goTo") return `step:${exit.milestoneId ?? ""}`;
  return exit?.kind ?? (answer === "yes" ? "next" : "stay");
}

/** A default is stored by leaving the exit out. */
export function chooseExit(draft: PlaybookDto, id: string, answer: PlaybookStepAnswer, choice: ExitChoice): PlaybookDto {
  const goTo = choice.startsWith("step:") ? { kind: "goTo" as const, milestoneId: choice.slice("step:".length) } : null;
  return changeStep(draft, id, answer === "yes"
    ? { onYes: goTo ?? (choice === "done" ? { kind: "done" } : undefined) }
    : { onNo: goTo ?? (choice === "stop" ? { kind: "stop" } : undefined) });
}

/** The server's default stays unnamed until another number was chosen. */
export function chooseStepEntries(draft: PlaybookDto, base: PlaybookDto, entries: number): PlaybookDto {
  if (entries !== STEP_ENTRIES_DEFAULT || base.maxStepEntries !== undefined) return { ...draft, maxStepEntries: entries };
  const { maxStepEntries: _default, ...rest } = draft;
  return rest;
}

/** What a step asks: which Check it was copied from, or whose it is. */
export type StepCheck =
  /** The Check is there; `edited` when it no longer says what the step does. */
  | Readonly<{ kind: "check"; check: PlaybookCheckDto; edited: boolean }>
  /** The step names a Check this Project no longer has. */
  | Readonly<{ kind: "removed" }>
  /** The step's own question, or its own read of a fact. */
  | Readonly<{ kind: "own" }>;

function sameFact(left: PlaybookDeterministicCheckDto | null, right: PlaybookDeterministicCheckDto | null): boolean {
  return left?.kind === right?.kind && (left?.baseBranch ?? null) === (right?.baseBranch ?? null);
}

/** `checks` is null while they are not known: nothing is then said about
    the Check a step names. */
export function stepCheck(step: PlaybookMilestoneDto, checks: readonly PlaybookCheckDto[] | null): StepCheck {
  if (!step.checkId || !checks) return { kind: "own" };
  const check = checks.find((value) => value.id === step.checkId);
  if (!check) return { kind: "removed" };
  const same = sameFact(step.deterministicCheck, check.deterministicCheck ?? null) && (check.kind === "deterministic" || check.question === step.completeWhen);
  return { kind: "check", check, edited: !same };
}

/** Copies the Check into the step. A fact TermLoop reads itself needs no
    agent, so the step then names none; its question is what an agent is
    asked when the fact cannot be read. */
export function applyCheck(draft: PlaybookDto, id: string, check: PlaybookCheckDto): PlaybookDto {
  const step = draft.milestones.find((value) => value.id === id);
  const fact = check.deterministicCheck ?? null;
  return changeStep(draft, id, {
    ...(step?.title === "New step" ? { title: check.name } : {}),
    checkId: check.id,
    deterministicCheck: fact,
    completeWhen: check.question ?? (fact ? `${deterministicCheckLabel(fact)}.` : ""),
    ...(fact ? { teamAgentId: undefined, fixerTeamAgentId: undefined } : {}),
  });
}

/** The step keeps its words but is its own from now on. */
export function askOwnQuestion(draft: PlaybookDto, id: string): PlaybookDto {
  return changeStep(draft, id, { checkId: undefined, deterministicCheck: null });
}

export function writeQuestion(draft: PlaybookDto, id: string, question: string): PlaybookDto {
  const step = draft.milestones.find((value) => value.id === id);
  // The words next to a fact are not what the Check is about.
  return changeStep(draft, id, { completeWhen: question, ...(step?.deterministicCheck ? {} : { checkId: undefined }) });
}

/** The facts that can be asked about one branch, or about any. */
export function branchApplies(kind: PlaybookDeterministicCheckKind): boolean {
  return kind !== "branchCommitted";
}

export function writeBaseBranch(draft: PlaybookDto, id: string, branch: string): PlaybookDto {
  const step = draft.milestones.find((value) => value.id === id);
  if (!step?.deterministicCheck) return draft;
  const deterministicCheck = { ...step.deterministicCheck, baseBranch: branch.trim() || null };
  // The words follow while they are still the ones this screen wrote.
  const generated = step.completeWhen === `${deterministicCheckLabel(step.deterministicCheck)}.`;
  return changeStep(draft, id, { deterministicCheck, checkId: undefined, ...(generated ? { completeWhen: `${deterministicCheckLabel(deterministicCheck)}.` } : {}) });
}

export type WorkflowProblem = Readonly<{ stepId: string | null; text: string }>;

export function factProblem(fact: PlaybookDeterministicCheckDto): string | null {
  if (fact.kind === "changeReachedBranch" && !fact.baseBranch) return "Name the branch the change must reach.";
  if (fact.baseBranch && (/[\s\p{Cc}]/u.test(fact.baseBranch) || bytes(fact.baseBranch) > BASE_BRANCH_MAX_BYTES)) return "The branch is not a branch name.";
  return null;
}

export function questionProblem(question: string): string | null {
  if (!question.trim()) return "Write the question.";
  return bytes(question) > QUESTION_MAX_BYTES ? `The question is longer than ${QUESTION_MAX_BYTES} bytes.` : null;
}

/** What keeps the draft from being saved, step by step in order. */
export function workflowProblems(draft: PlaybookDto, agents: readonly TeamAgentDto[]): WorkflowProblem[] {
  const steps = draft.milestones;
  const exits = exitProblems(steps);
  const agentProblems = stepAgentProblems(draft, stepAgentChoices(draft), agents);
  const found = steps.flatMap((step, index) => {
    const texts: (string | null)[] = [
      !step.title.trim() ? "Give the step a name." : bytes(step.title) > STEP_NAME_MAX_BYTES ? `The name is longer than ${STEP_NAME_MAX_BYTES} bytes.` : null,
      questionProblem(step.completeWhen),
      step.deterministicCheck ? factProblem(step.deterministicCheck) : null,
      ...exits.filter((problem) => problem.milestoneId === step.id).map(exitProblemLabel),
      step.rewind && !steps.slice(0, index).some((earlier) => earlier.id === step.rewind!.toMilestoneId)
        ? "Its send-back rule names a step that no longer comes before it." : null,
      agentProblems[step.id] ?? null,
      ...(["yes", "no"] as const).map((answer) => {
        const problem = commentProblem(stepComment(step, answer));
        return problem && `On ${answer}: ${problem}`;
      }),
    ];
    return texts.flatMap((text) => text ? [{ stepId: step.id, text }] : []);
  });
  return steps.length > STEPS_MAX ? [{ stepId: null, text: `A workflow has at most ${STEPS_MAX} steps.` }, ...found] : found;
}

/** The server's refusal, on the step it names. */
export function refusalProblem(refusal: PlaybookExitProblemDto): WorkflowProblem {
  return { stepId: refusal.milestoneId, text: exitProblemLabel(refusal) };
}
