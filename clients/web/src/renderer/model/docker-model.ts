import type { ContainerCapacityDto, ContainerCapacityReasonDto, ContainerCapacityState, ContainerEngineGetResult, ContainerProposalDto, ContainerRunDto, ContainerRunLimitsDto, ContainerSizingDto, ContainerSizingReasonDto } from "@termloop/contract/current";
import type { HealthSpan } from "../state/health.js";
import { routeHref } from "../state/route.js";
import type { TeamsSnapshot } from "../state/teams-snapshot.js";
import type { StatusTone } from "../ui/icons.js";
import { formatAgo, formatDuration, formatElapsed } from "./duration.js";
import { formatMemory, runHref, timeChart, type ChartedValue, type HealthChart } from "./health-model.js";
import { outcomeOf } from "./run-model.js";
import { cleanLine } from "./untrusted.js";
import { capitalized } from "./workflow-facts.js";

/** What the menu says instead of "Docker"; null while nothing is wrong. */
export function dockerWarning(state: ContainerCapacityState): string | null {
  return state === "tooSmall" ? "Docker is too small" : state === "tight" ? "Docker is nearly full" : null;
}

const WORDS = ["no", "one", "two", "three", "four", "five", "six", "seven", "eight"];
const countWord = (count: number) => WORDS[count] ?? String(count);
const runs = (count: number) => `${count} ${count === 1 ? "run" : "runs"}`;
const listed = (parts: readonly string[]) => parts.length < 2 ? parts[0] ?? "" : `${parts.slice(0, -1).join(", ")} and ${parts.at(-1)}`;
/** "two runs fit at once" */
const fitting = (count: number) => count === 1 ? "one run fits at a time" : `${countWord(count)} runs fit at once`;

function projectName(projectId: string, snapshot: TeamsSnapshot): string {
  return cleanLine(snapshot.projects.find(({ project }) => project.id === projectId)?.project.name, 100) || "A removed Project";
}

/** "Payments API, Mobile app and 3 others" */
function projectNames(ids: readonly string[], snapshot: TeamsSnapshot): string {
  const names = ids.slice(0, ids.length > 3 ? 2 : 3).map((id) => projectName(id, snapshot));
  return listed(ids.length > 3 ? [...names, `${ids.length - 2} others`] : names);
}

const environmentHref = (projectId: string) => routeHref({ view: "projectSettings", projectId, section: "runEnvironment" });

export type DockerReason = Readonly<{ text: string; /** Where an admin ends it, when it is not the engine's memory. */ fix: Readonly<{ label: string; href: string }> | null }>;

function reasonView(reason: ContainerCapacityReasonDto, sizing: ContainerSizingDto | undefined, snapshot: TeamsSnapshot, now: number): DockerReason {
  const { code, projectIds, count = 0, neededMb, limitMb, waitedMs, waitingNow } = reason;
  const of = projectIds.length ? ` of ${projectNames(projectIds, snapshot)}` : "";
  const last = reason.lastAtEpochMs === undefined ? "" : `, last ${formatAgo(reason.lastAtEpochMs, now)}`;
  const said = (text: string, fix: DockerReason["fix"] = null): DockerReason => ({ text, fix });
  switch (code) {
    case "killedForMemory": return said(`Docker ran out of memory in ${runs(count)}${of}${last}.`);
    case "waitedForMemory": return said(`${count ? `${runs(count)}${of} waited for memory${waitedMs ? `, ${formatDuration(0, waitedMs)} in all` : ""}${last}.` : ""}${waitingNow ? ` ${runs(waitingNow)} ${waitingNow === 1 ? "waits" : "wait"} for memory now.` : ""}`.trim());
    case "runDoesNotFit": {
      const engine = sizing?.engineMemoryMb;
      const has = engine === undefined ? "" : neededMb !== undefined && neededMb <= engine ? `. Docker has ${formatMemory(engine)}, and needs some of it itself` : `, and Docker has ${formatMemory(engine)}`;
      return said(`One run${of} needs${neededMb === undefined ? " more than Docker has" : ` about ${formatMemory(neededMb)}`}${has}.`);
    }
    case "limitTooLow": return said(
      `Runs${of} reach their limit${limitMb === undefined ? "" : ` of ${formatMemory(limitMb)}`}${neededMb === undefined ? "" : ` and need about ${formatMemory(neededMb)}`}.`,
      projectIds[0] === undefined ? null : { label: "Change the limit", href: environmentHref(projectIds[0]) },
    );
    case "diskLow": return said(`Docker has ${reason.freeDiskMb === undefined ? "little disk space" : `${formatMemory(reason.freeDiskMb)} of disk space`} left. Remove images nobody uses, or raise its disk limit.`);
    default: return said(`${cleanLine(code, 60)}${of}${last}.`);
  }
}

/** What to set the engine to, or that it cannot have more. */
function sizeAdvice(sizing: ContainerSizingDto): string | null {
  const { recommendedMb: size, runsThatFit: fit, largerComputerNeeded: larger, computerMemoryMb: computer } = sizing;
  if (size !== undefined) {
    const then = fit === undefined ? "" : larger ? fit ? `: ${fitting(fit)}` : ", and one run does not fit even then" : "";
    return `Set its memory ${sizing.engineMemoryMb === undefined ? "" : `from ${formatMemory(sizing.engineMemoryMb)} `}to ${formatMemory(size)}.${larger ? ` That is the most this computer${computer === undefined ? "" : ` with ${formatMemory(computer)}`} can spare${then}.` : fit ? ` Then ${fitting(fit)}.` : ""}`;
  }
  if (!larger) return null;
  return `This computer${computer === undefined ? "" : ` with ${formatMemory(computer)}`} cannot give it more${fit ? `: ${fitting(fit)}. More need a larger computer` : fit === 0 ? ", and one run does not fit. It needs a larger computer" : ""}.`;
}

/** A sentence, and how to do it with each program. */
export type DockerStep = Readonly<{ text: string; tools?: readonly Readonly<{ tool: string; command?: string; words?: string }>[] }>;

const FIRST: DockerStep = { text: "Wait until nothing runs. Docker may restart, and what runs in it would stop." };

/** Only what the makers document; anything else is said in general words. */
function sizeSteps({ engineKind, recommendedMb: size }: ContainerSizingDto): readonly DockerStep[] {
  if (size === undefined) return [];
  if (engineKind === "dockerDesktop") return [FIRST, { text: "On the server's computer, open Docker Desktop, then Settings, then Resources." }, { text: `Set the memory limit to ${formatMemory(size)} and apply it.` }];
  if (engineKind === "virtualMachine") return [FIRST, { text: `On the server's computer, give the virtual machine Docker runs in ${formatMemory(size)} of memory.`, tools: [
    { tool: "Colima", command: `colima stop && colima start --memory ${Math.floor(size / 1_024)}` },
    { tool: "OrbStack", words: "Settings, Memory limit" },
  ] }];
  return [FIRST, { text: `On the server's computer, raise the memory the container engine may use to ${formatMemory(size)}.` }];
}

export type DockerFinding = Readonly<{
  /** The gravest thing, or that all is well. */
  headline: DockerReason;
  others: readonly DockerReason[];
  advice: string | null;
  steps: readonly DockerStep[];
}>;

export function dockerFinding({ state, reasons, sizing }: ContainerCapacityDto, snapshot: TeamsSnapshot, now: number): DockerFinding {
  const [first, ...others] = reasons.map((reason) => reasonView(reason, sizing, snapshot, now));
  const engine = sizing?.engineMemoryMb;
  const well = !sizing ? "No Project uses Docker yet."
    : engine === undefined || state === "unknown" ? "Docker did not say how much memory it has."
      : `Docker has ${formatMemory(engine)}. ${sizing.recommendedMb === undefined && sizing.runsThatFit ? `${capitalized(fitting(sizing.runsThatFit))}.` : `One run needs about ${formatMemory(sizing.perRunMb)}.`}`;
  return { headline: first ?? { text: well, fix: null }, others, advice: sizing ? sizeAdvice(sizing) : null, steps: sizing ? sizeSteps(sizing) : [] };
}

/** The advice on a Project's setup, in one sentence or two. */
export function setUpSizing(sizing: ContainerSizingDto): string {
  const { engineMemoryMb: engine, recommendedMb: size, runsThatFit: fit, largerComputerNeeded: larger } = sizing;
  const needs = `This Project needs about ${formatMemory(sizing.perRunMb)} per run`;
  const rest = size !== undefined ? larger ? `. Give it ${formatMemory(size)}, the most this computer can spare${fit ? `: ${fitting(fit)}` : ""}.` : `; ${fit && fit > 1 ? `for ${countWord(fit)} at once ` : ""}give it ${formatMemory(size)}.`
    : fit === undefined ? "." : fit === 0 ? ", which does not fit, and this computer cannot give Docker more."
      : larger ? `, so ${fitting(fit)}. This computer cannot give Docker more.` : `, so ${fitting(fit)}.`;
  return `${engine === undefined ? "" : `Docker has ${formatMemory(engine)}. `}${needs}${rest}`;
}

export type MemoryUse = Readonly<{ value: string; words: string; chart: HealthChart | null; /** What the engine has, for the key of the chart. */ limit: string | null }>;

/** The memory containers used over time, against what the engine has. */
export function memoryUse(engine: ContainerEngineGetResult, span: HealthSpan): MemoryUse {
  const { points, nowEpochMs: now } = engine;
  const known = points.flatMap(({ atEpochMs: at, memoryUsedMb: value }, index): ChartedValue[] => {
    // Nothing ran since a zero, so the line starts from there again.
    const rest = index > 0 && value > 0 && points[index - 1]!.memoryUsedMb === 0 && at - points[index - 1]!.atEpochMs > 60_000;
    return [...rest ? [{ at: at - 60_000, value: 0 }] : [], { at, value }];
  });
  const limit = engine.capacity.sizing?.engineMemoryMb ?? points.reduce<number | undefined>((found, point) => point.engineMemoryMb ?? found, undefined);
  const last = points.at(-1);
  const highest = points.reduce<typeof last>((best, point) => !best || point.memoryUsedMb > best.memoryUsedMb ? point : best, undefined);
  const of = limit === undefined ? "" : ` of ${formatMemory(limit)}`;
  return {
    value: last?.memoryUsedMb ? `${formatMemory(last.memoryUsedMb)}${of}` : "Nothing runs now",
    words: highest?.memoryUsedMb ? `Highest ${formatMemory(highest.memoryUsedMb)}${of}, ${formatAgo(highest.atEpochMs, now)}` : span === "day" ? "Nothing ran in the last 24 hours" : "Nothing ran in the last 7 days",
    chart: highest?.memoryUsedMb ? timeChart({ known, unit: "memory", span, now, first: points[0]?.atEpochMs, restarts: [], limit }) : null,
    limit: limit === undefined ? null : formatMemory(limit),
  };
}

const COUNTED: Partial<Record<ContainerSizingReasonDto["code"], readonly [string, string]>> = { packages: ["package", "packages"], crates: ["crate", "crates"], modules: ["module", "modules"] };

/** Where the number for one run comes from. */
export function sizingBasis({ basis, reasons }: ContainerSizingDto): string {
  if (basis === "measured") {
    const peak = reasons.find(({ code }) => code === "measuredPeak");
    return peak?.mb === undefined ? "Measured" : `Measured: up to ${formatMemory(peak.mb)}${peak.count ? ` in ${runs(peak.count)}` : ""}`;
  }
  if (basis === "runLimit") return "Not measured yet: its whole limit";
  const languages = reasons.flatMap(({ code, name }) => code === "language" && name ? [cleanLine(name, 64)] : []);
  const counts = reasons.flatMap(({ code, count }) => COUNTED[code] && count ? [`${count} ${COUNTED[code][count === 1 ? 0 : 1]}`] : []);
  const source = reasons.find(({ code, mb }) => code === "sourceSize" && mb)?.mb;
  const from = [...languages, ...counts, ...source === undefined ? [] : [`${formatMemory(source)} of source`]];
  return `Estimated${from.length ? ` from ${listed(from)}` : " from the repository"}`;
}

export type DockerProjectRow = Readonly<{ projectId: string; name: string; href: string; needs: string; basis: string; limit: string; /** Its limit is below what a run needs. */ low: boolean }>;

/** Those that need the most first. */
export function dockerProjects({ projects, capacity }: ContainerEngineGetResult, snapshot: TeamsSnapshot): readonly DockerProjectRow[] {
  const low = new Set(capacity.reasons.flatMap(({ code, projectIds }) => code === "limitTooLow" ? projectIds : []));
  return [...projects].sort((left, right) => right.sizing.perRunMb - left.sizing.perRunMb).map(({ projectId, limitMb, sizing }) => ({
    projectId, name: projectName(projectId, snapshot), href: environmentHref(projectId), needs: `${formatMemory(sizing.perRunMb)} per run`, basis: sizingBasis(sizing), limit: `Limit ${formatMemory(limitMb)}`, low: low.has(projectId),
  }));
}

export type DockerRunRow = Readonly<{
  key: string; title: string; href: string | null; /** "Payments API, waited 14m for memory, took 4m" */ about: string; tone: StatusTone; result: string; at: number; ago: string;
  /** Empty while it is not known. */ memory: string; /** It was stopped for its memory. */ killed: boolean;
}>;

const WARM_UPS: Readonly<Record<string, string>> = { succeeded: "Done", commandFailed: "A command failed", runDiskLimit: "Too much disk", configurationChanged: "Not used" };
const SET_UPS: Readonly<Record<string, string>> = { succeeded: "Done", failed: "Did not finish", cancelled: "Cancelled", interrupted: "Interrupted", running: "Running" };

function resultOf({ kind, outcome, finishedAtEpochMs }: ContainerRunDto): Readonly<{ label: string; tone: StatusTone }> {
  if (finishedAtEpochMs === undefined) return { label: "Running", tone: "evaluating" };
  if (outcome === undefined) return { label: "Not known", tone: "notRecorded" };
  if (kind === "run") return outcomeOf(outcome);
  return { label: (kind === "setUp" ? SET_UPS : WARM_UPS)[outcome] ?? "Did not finish", tone: outcome === "succeeded" ? "passed" : outcome === "cancelled" || outcome === "interrupted" || outcome === "configurationChanged" ? "notRecorded" : "blocked" };
}

const KINDS: Readonly<Record<string, string>> = { cacheWarmUp: "Filling the dependency cache", setUp: "Setting up the run environment" };

/** Whole minutes from the first on. */
const shortly = (ms: number) => (ms < 60_000 ? formatDuration : formatElapsed)(0, ms);

export function dockerRuns({ runs: rows, nowEpochMs: now }: ContainerEngineGetResult, snapshot: TeamsSnapshot): readonly DockerRunRow[] {
  return rows.map((run) => {
    const { memoryPeakMb: peak, memoryLimitMb: limit, waitedMs } = run;
    const { label, tone } = resultOf(run);
    return {
      key: `${run.kind}:${run.id}`, title: KINDS[run.kind] ?? (cleanLine(run.title, 200) || "A run"), href: run.kind === "run" ? runHref(run.projectId, run.run) : null,
      about: [
        projectName(run.projectId, snapshot),
        ...waitedMs !== undefined && waitedMs >= 1_000 ? [`waited ${shortly(waitedMs)}${run.waitReason === "engineMemory" ? " for memory" : ""}`] : [],
        ...run.finishedAtEpochMs === undefined ? [] : [`took ${shortly(run.finishedAtEpochMs - run.startedAtEpochMs)}`],
      ].join(", "),
      tone, result: label, at: run.startedAtEpochMs, ago: formatAgo(run.startedAtEpochMs, now),
      memory: peak === undefined ? "" : `${formatMemory(peak)}${limit === undefined ? "" : ` of ${formatMemory(limit)}`}`, killed: run.killedForMemory === true,
    };
  });
}

/** What an empty conversation offers. */
export function dockerQuestions(state: ContainerCapacityState): readonly string[] {
  const wrong = state === "tight" || state === "tooSmall";
  return [wrong ? "How do I give Docker more memory?" : "Is Docker big enough for our Projects?", wrong ? "Why do runs wait?" : "Which Project needs the most memory?", "Which run used the most memory, and what did it run?"];
}

export type ProposedNumber = Readonly<{ label: string; before: string | null; after: string }>;

const seconds = (value: number) => formatDuration(0, value * 1_000);
const NUMBERS: readonly Readonly<{ key: keyof ContainerRunLimitsDto; label: string; words: (value: number) => string }>[] = [
  { key: "memoryMb", label: "Memory per run", words: formatMemory },
  { key: "cpus", label: "CPUs", words: String },
  { key: "commandTimeoutSeconds", label: "Time per command", words: seconds },
  { key: "totalSeconds", label: "Time per run", words: seconds },
  { key: "diskMb", label: "Disk per run", words: formatMemory },
];

export type DockerProposalView = Readonly<{ title: string; project: string; numbers: readonly ProposedNumber[]; /** What pressing the button does. */ act: string; does: string }>;

export function dockerProposal(proposal: ContainerProposalDto, snapshot: TeamsSnapshot): DockerProposalView {
  const { limits = {}, before = {}, kind } = proposal;
  return {
    title: cleanLine(proposal.title, 160), project: projectName(proposal.projectId, snapshot),
    numbers: NUMBERS.flatMap(({ key, label, words }) => limits[key] === undefined ? [] : [{ label, before: before[key] === undefined ? null : words(before[key]), after: words(limits[key]) }]),
    act: kind === "setUp" ? "Go to the setup" : "Apply",
    does: kind === "setUp" ? "Opens the Project's settings, where you start it." : kind === "warmCache" ? "Fills the dependency cache again. Nothing starts until you apply it." : "Nothing changes until you apply it.",
  };
}
