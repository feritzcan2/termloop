import type { PlaybookMilestoneDto, PlaybookStepLearningDto, PlaybookStepWayDto, PlaybookStepWayDraftDto } from "@termloop/contract/current";
import type { ActRef } from "./action-details.js";
import { formatDuration } from "./duration.js";
import { cleanLine, cleanText } from "./untrusted.js";

/** How one of a step's agents does it, cleaned. */
export type StepWay = Readonly<{
  /** One below the other. */
  commands: string;
  lists: readonly Readonly<{ label: string; items: readonly string[] }>[];
  /** The start of the commit what is left out was seen to fail at. */
  seenAt: string;
}>;

/** The trial of one of a step's agents, and what was learned from it. */
export type StepLearning = Readonly<{
  /** open: its next run is the trial. running: it runs, or the helper works
      on it. */
  state: "open" | "off" | "running" | "failed" | "done";
  /** What is missing, in one sentence. Empty while it runs again. */
  missing: string;
  /** What only a person can change. */
  proposal: string;
  way: StepWay | null;
  /** "Usually 4m, 1.9 GB of memory". */
  usual: string;
}>;

const STATES: Record<PlaybookStepLearningDto["state"], StepLearning["state"]> = { open: "open", off: "off", running: "running", helping: "running", done: "done", failed: "failed" };
const TEXT_MAX = 600;

const same = (row: Readonly<Pick<PlaybookStepLearningDto, "answer" | "kind">>, act: ActRef | null) => act ? row.answer === act.answer && row.kind === act.kind : row.kind === undefined;

/** Of the agent that answers the step, or of the one behind a card of an
    answer. Null where no agent has a trial. */
export function stepLearning(step: Pick<PlaybookMilestoneDto, "trials">, act: ActRef | null): StepLearning | null {
  const row = step.trials?.find((value) => same(value, act));
  if (!row) return null;
  const usual = [
    ...row.usualSeconds === undefined ? [] : [formatDuration(0, row.usualSeconds * 1_000)],
    ...row.usualMemoryMb === undefined ? [] : [memory(row.usualMemoryMb)],
  ].join(", ");
  // A state this page does not know is over.
  const state = STATES[row.state] ?? "done";
  return {
    state,
    missing: state === "failed" || state === "off" ? cleanText(row.missing, TEXT_MAX) : "",
    proposal: cleanText(row.proposal, TEXT_MAX),
    way: row.way ? stepWay(row.way) : null,
    usual: usual && `Usually ${usual}`,
  };
}

function memory(megabytes: number): string {
  return megabytes < 1_000 ? `${megabytes} MB of memory` : `${(megabytes / 1_024).toFixed(1)} GB of memory`;
}

function stepWay(way: PlaybookStepWayDto): StepWay {
  const leftOut = (reason: PlaybookStepWayDto["leftOut"][number]["reason"]) => way.leftOut.filter((row) => row.reason === reason)
    .map((row) => `${cleanLine(row.tests, 240)} (${row.count}): ${cleanLine(row.why, 240)}`);
  const lists = [{ label: "Needs", items: way.needs }, { label: "Cannot be tested here", items: leftOut("cannotRunHere") }, { label: "Fails without the change too", items: leftOut("failsAlready") }, { label: "Good to know", items: way.hints }];
  return {
    commands: way.commands.map(({ command }) => cleanText(command, 1_000)).join("\n"),
    lists: lists.map(({ label, items }) => ({ label, items: items.map((item) => cleanLine(item, 600)).filter(Boolean) })).filter(({ items }) => items.length > 0),
    seenAt: way.leftOut.length > 0 ? cleanLine(way.seenAtCommit).slice(0, 7) : "",
  };
}

/** The same as one text, to compare it with another. */
function wayText(dto: PlaybookStepWayDto): string {
  const way = stepWay(dto);
  return [way.commands, ...way.lists.map(({ label, items }) => `${label}: ${items.join("; ")}`)].filter(Boolean).join("\n");
}

/** The ways of a step's agents, each with whose it is. */
export function wayTexts(step: Pick<PlaybookMilestoneDto, "trials">): readonly Readonly<{ label: string; text: string }>[] {
  return (step.trials ?? []).flatMap((row) => row.way ? [{ label: row.answer ? `How it is done after a ${row.answer}${row.kind === "pullRequest" ? ", for the pull request" : ""}` : "How it is done", text: wayText(row.way) }] : []);
}

/** A step's trials once a proposal replaced how some of them are done. */
export function withWays(trials: readonly PlaybookStepLearningDto[] | undefined, ways: readonly PlaybookStepWayDraftDto[] | undefined): PlaybookStepLearningDto[] | undefined {
  if (!ways?.length) return trials && [...trials];
  const isOf = (row: PlaybookStepLearningDto, draft: PlaybookStepWayDraftDto) => row.answer === draft.answer && row.kind === draft.kind;
  const rows = [...trials ?? [], ...ways.filter((draft) => !trials?.some((row) => isOf(row, draft))).map(({ way: _way, ...of }): PlaybookStepLearningDto => ({ ...of, state: "open" }))];
  return rows.map((row) => {
    const draft = ways.find((value) => isOf(row, value));
    if (!draft) return row;
    const { way: _before, ...rest } = row;
    return draft.way ? { ...rest, way: draft.way } : rest;
  });
}
