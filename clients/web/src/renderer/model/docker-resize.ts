import type { ContainerEngineChangeDto, ContainerEngineChangeFailure, ContainerEngineChangeStep, ContainerEngineOtherContainersDto, ContainerEngineResizeDto, ContainerSizingDto } from "@termloop/contract/current";
import type { StatusTone } from "../ui/icons.js";
import { actorLabel } from "./change-model.js";
import { formatAgo, formatDuration, formatUntil } from "./duration.js";
import { formatMemory } from "./health-model.js";
import { cleanLine } from "./untrusted.js";

/** What the button sets Docker to: the advice, as far as this computer
    allows. Null when the server cannot, or it would not be more. */
export function resizeTarget(resize: ContainerEngineResizeDto | undefined, sizing: ContainerSizingDto | undefined): number | null {
  if (!resize?.possible || resize.change || sizing?.recommendedMb === undefined) return null;
  const target = Math.min(sizing.recommendedMb, resize.maximumMb ?? sizing.recommendedMb);
  return resize.currentMb !== undefined && target > resize.currentMb ? target : null;
}

/** Why there is no button, where an admin could end that. */
export function resizeProblem(resize: ContainerEngineResizeDto | undefined): string | null {
  switch (resize?.problem) {
    case "dockerTooOld": return "The server can do this itself with Docker Desktop 4.37 or newer.";
    case "settingsUnreadable": return "The server cannot do this itself: Docker's settings are not as it expects.";
    case "engineNotAnswering": return "The server cannot do this itself while Docker does not answer.";
    default: return null;
  }
}

export type ResizeStep = Readonly<{ label: string; standing: "done" | "now" | "ended" | "next" }>;

const ORDER: readonly ContainerEngineChangeStep[] = ["waitingForRuns", "stopping", "starting", "checking"];

/** The steps of a change under way. */
export function resizeSteps({ step, runsLeft, waitsUntilEpochMs, fromMb }: ContainerEngineChangeDto, now: number): readonly ResizeStep[] {
  const back = step === "takingBack";
  const at = step ? ORDER.indexOf(step) : -1;
  const standing = (first: number, last = first): ResizeStep["standing"] => at > last ? "done" : at >= first ? "now" : "next";
  const wait = !runsLeft || step !== "waitingForRuns" ? "Let running work finish" : `Let ${runsLeft} ${runsLeft === 1 ? "run" : "runs"} finish${waitsUntilEpochMs === undefined ? "" : `, given up ${formatUntil(waitsUntilEpochMs, now)}`}`;
  if (back) return [{ label: wait, standing: "done" }, { label: "Restart Docker", standing: "ended" }, { label: `Put ${formatMemory(fromMb)} back and start Docker again`, standing: "now" }];
  return [{ label: wait, standing: standing(0) }, { label: "Restart Docker", standing: standing(1, 2) }, { label: "Check what it has", standing: standing(3) }];
}

const FAILURES: Record<ContainerEngineChangeFailure, string> = {
  runsDidNotEnd: "runs were still at work after 30 minutes",
  otherContainers: "other containers ran by then than those agreed to",
  settingsUnreadable: "its settings were not as expected",
  dockerDidNotStop: "it did not stop in time",
  dockerDidNotStart: "it did not start in time",
  wrongMemory: "it came back with another memory",
  serverRestarted: "the server stopped meanwhile",
};

export type ResizeEnd = Readonly<{ text: string; /** It did not do what was asked, and nobody called it off. */ failed: boolean }>;

/** How a change ended, in one sentence or two. */
export function resizeEnd({ state, failure, fromMb, toMb, finishedAtEpochMs }: ContainerEngineChangeDto, now: number): ResizeEnd {
  const why = failure ? FAILURES[failure] ?? cleanLine(failure, 60) : "";
  const ago = finishedAtEpochMs === undefined ? "" : `, ${formatAgo(finishedAtEpochMs, now)}`;
  switch (state) {
    case "succeeded": return { text: `The server set Docker from ${formatMemory(fromMb)} to ${formatMemory(toMb)}${ago}.`, failed: false };
    case "cancelled": return why ? { text: `The server did not set Docker to ${formatMemory(toMb)}${ago}: ${why}. Docker was not touched.`, failed: true }
      : { text: `Setting Docker to ${formatMemory(toMb)} was called off${ago}.`, failed: false };
    case "takenBack": return { text: `Setting Docker to ${formatMemory(toMb)} did not work${ago}${why ? `: ${why}` : ""}. It has ${formatMemory(fromMb)} again.`, failed: true };
    default: return { text: `Setting Docker to ${formatMemory(toMb)} did not work${ago}${why ? `: ${why}` : ""}. Docker is not running. Start it on the server's computer.`, failed: true };
  }
}

const DAY = 24 * 60 * 60_000;

/** The last change while it is news: until another works, or for a day. */
export function lastResize(resize: ContainerEngineResizeDto | undefined, now: number): ResizeEnd | null {
  const last = resize?.change ? undefined : resize?.history[0];
  if (!last || (last.state !== "failed" && now - (last.finishedAtEpochMs ?? last.startedAtEpochMs) > DAY)) return null;
  return resizeEnd(last, now);
}

export type ResizeRow = Readonly<{ key: string; title: string; about: string; tone: StatusTone; result: string; at: number; ago: string }>;

const RESULTS: Record<Exclude<ContainerEngineChangeDto["state"], "working">, readonly [string, StatusTone]> = {
  succeeded: ["Done", "passed"], cancelled: ["Called off", "notRecorded"], takenBack: ["Did not work", "blocked"], failed: ["Did not work", "blocked"],
};

/** The changes that are over, the newest first. */
export function resizeRows(resize: ContainerEngineResizeDto | undefined, now: number): readonly ResizeRow[] {
  return (resize?.history ?? []).map((change) => {
    const [result, tone] = change.state === "working" ? ["", "notRecorded"] as const : change.state === "cancelled" && change.failure ? ["Not started", "blocked"] as const : RESULTS[change.state];
    const took = change.finishedAtEpochMs === undefined ? "" : `, took ${formatDuration(change.startedAtEpochMs, change.finishedAtEpochMs)}`;
    return {
      key: change.id, title: `${formatMemory(change.fromMb)} to ${formatMemory(change.toMb)}`, about: `By ${actorLabel(change.requestedBy)}${took}${change.failure ? `: ${FAILURES[change.failure] ?? cleanLine(change.failure, 60)}` : ""}`,
      tone, result, at: change.startedAtEpochMs, ago: formatAgo(change.startedAtEpochMs, now),
    };
  });
}

/** Every container that would stop too, as the admin has to agree to it. */
export function otherContainersLine({ count, names }: ContainerEngineOtherContainersDto): string {
  const more = count - names.length;
  return `Also stops: ${names.map((name) => cleanLine(name, 256)).join(", ")}${more > 0 ? ` and ${more} more` : ""}.`;
}
