import type { AgentRunActivityEntryDto, AgentRunGetResult, AgentRunNowDto } from "@termloop/contract/current";
import type { StatusTone } from "../ui/icons.js";
import { cleanLine, cleanText } from "./untrusted.js";

/** A long text and the part of it that stands there at first. */
export type FoldedText = Readonly<{ all: string; /** The same as `all` when it is short. */ part: string }>;

/** One thing an agent said or did. */
export type ActivityEntryView = Readonly<{
  key: string;
  kind: "said" | "command" | "submission" | "tool";
  /** Whose tool it used, or the tool of the agent program itself. */
  name: string;
  /** What it said, the command, or what a tool of a server is called. */
  text: FoldedText;
  /** Words of this page stand where the text is not there. */
  hidden: boolean;
  /** Of a tool: what it was given. */
  output: FoldedText | null;
  /** Its output, or what a tool was given, is kept back. */
  outputHidden: boolean;
  /** How it ended; null for what was only said. */
  result: Readonly<{ label: string; tone: StatusTone }> | null;
  /** Why the server refused it. */
  reason: string;
  sinceEpochMs: number;
  finishedAtEpochMs: number | null;
  goesOn: boolean;
}>;

export type ActivityView = Readonly<{
  entries: readonly ActivityEntryView[];
  leftOut: number;
  /** What it does now, where no entry says it; null once it is over. */
  now: Readonly<{ words: string; sinceEpochMs: number | null }> | null;
}>;

const LINES = { start: 4, end: 6 };
const CHARACTERS = 480;

/** A command is known by its beginning, an output by its end. Whole lines,
    unless one alone is too long. */
function folded(all: string, keep: "start" | "end"): FoldedText {
  const lines = all.split("\n");
  let some = keep === "start" ? lines.slice(0, LINES.start) : lines.slice(-LINES.end);
  while (some.length > 1 && some.join("\n").length > CHARACTERS) some = keep === "start" ? some.slice(0, -1) : some.slice(1);
  const part = some.join("\n");
  if (part.length <= CHARACTERS) return { all, part };
  return { all, part: keep === "start" ? `${part.slice(0, CHARACTERS)}…` : `…${part.slice(-CHARACTERS)}` };
}

const ANSWERS: Record<NonNullable<AgentRunActivityEntryDto["answer"]>, Readonly<{ label: string; tone: StatusTone }>> = {
  accepted: { label: "Submitted, and it works on the server", tone: "passed" },
  refused: { label: "Submitted, but it did not work on the server", tone: "blocked" },
  noted: { label: "Submitted that it needs a password", tone: "waiting" },
};
const UNFINISHED = { label: "Not finished", tone: "notRecorded" } as const;

function toolResult({ failed = 0, count = 1, finishedAtEpochMs }: AgentRunActivityEntryDto, goesOn: boolean): ActivityEntryView["result"] {
  if (failed > 0) return { label: count > 1 ? `${failed} failed` : "failed", tone: "blocked" };
  if (goesOn) return { label: "", tone: "evaluating" };
  return finishedAtEpochMs === undefined ? UNFINISHED : { label: "", tone: "passed" };
}

function resultOf(entry: AgentRunActivityEntryDto, goesOn: boolean): ActivityEntryView["result"] {
  if (entry.kind === "tool") return toolResult(entry, goesOn);
  if (entry.kind !== "command" && entry.kind !== "submission") return null;
  if (goesOn) return { label: entry.kind === "submission" ? "Submitted, and the server is trying it" : "", tone: "evaluating" };
  if (entry.kind === "submission") return (entry.answer && ANSWERS[entry.answer]) ?? { label: "Submitted", tone: "notRecorded" };
  if (entry.timedOut) return { label: "Timed out", tone: "blocked" };
  if (entry.exitCode === undefined) return UNFINISHED;
  return { label: `exit ${entry.exitCode}`, tone: entry.exitCode === 0 ? "passed" : "blocked" };
}

const NAMES = { said: "A message", command: "A command", submission: "What it submitted", tool: "A tool" } as const;

/** What a tool was given, one field after the other. */
function inputsOf({ inputs = [], inputsCut }: AgentRunActivityEntryDto): string {
  const lines = inputs.map((input) => `${cleanLine(input.name, 100)}: ${cleanText(input.text, 1_000).trimEnd()}`);
  return [...lines, ...(inputsCut ? ["…"] : [])].join("\n");
}

/** Its server and what it is called there; a tool of the agent program has no server. */
function toolName(server: string | undefined, tool: string | undefined): readonly [string, string] {
  const [whose, called] = [cleanLine(server, 100), cleanLine(tool, 100)];
  return whose ? [whose, called] : [called, ""];
}

function entryView(entry: AgentRunActivityEntryDto, index: number, running: boolean): ActivityEntryView {
  const kind = entry.kind === "command" || entry.kind === "submission" || entry.kind === "tool" ? entry.kind : "said";
  const goesOn = running && kind !== "said" && entry.finishedAtEpochMs === undefined;
  const [name, called] = kind === "tool" ? toolName(entry.server, entry.text) : ["", ""];
  const times = kind === "tool" && entry.count ? `×${entry.count}` : "";
  const text = kind === "tool" ? [called, times].filter(Boolean).join(" ") : cleanText(entry.text, 4_096).trim();
  const output = kind === "tool" ? inputsOf(entry) : cleanText(entry.output, 4_096).trimEnd();
  const known = text !== "" || name !== "";
  return {
    key: `${entry.atEpochMs}:${entry.kind}:${index}`,
    kind,
    name,
    text: folded(known ? text : `${NAMES[kind]}${entry.withheld ? ", hidden because it may hold a secret" : ""}`, "start"),
    hidden: !known,
    output: output ? folded(output, kind === "tool" ? "start" : "end") : null,
    outputHidden: entry.withheld === true && known && !output,
    result: resultOf(entry, goesOn),
    reason: cleanText(entry.reason, 1_000),
    sinceEpochMs: entry.atEpochMs,
    finishedAtEpochMs: entry.finishedAtEpochMs ?? null,
    goesOn,
  };
}

/** What an agent does at this moment, in one line. */
export function nowWords(now: AgentRunNowDto | undefined): string {
  if (!now) return "Thinking";
  if (now.kind === "submission") return "The server is trying what it submitted";
  if (now.kind === "tool") return `Using ${toolName(now.server, now.tool).filter(Boolean).join(" ") || "a tool"}`;
  const command = cleanLine(now.command, 200);
  return command ? `Running ${command}` : "Running a command";
}

/** The course of a run; null when nothing tells. A viewer is sent what it does
    now, but no course. */
export function activityView({ run, activity, commands }: AgentRunGetResult): ActivityView | null {
  const running = run.finishedAtEpochMs === undefined && run.outcome === "running";
  // An older server tells neither, which does not mean that it thinks.
  if (!activity && !(running && (run.now || commands))) return null;
  const leftOut = activity?.leftOut ?? 0;
  // Counted from the first one there ever was: a row stays itself when older ones go.
  const entries = (activity?.entries ?? []).map((entry, index) => entryView(entry, leftOut + index, running));
  // Nothing would stand under its title.
  if (!running && !leftOut && !entries.length) return null;
  const told = entries.some((entry) => entry.goesOn);
  return { entries, leftOut, now: running && !told ? { words: nowWords(run.now), sinceEpochMs: run.now?.sinceEpochMs ?? null } : null };
}
