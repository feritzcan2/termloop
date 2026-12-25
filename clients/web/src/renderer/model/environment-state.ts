import type { PackageRegistryKind, ProjectEnvironmentAttemptDto, ProjectEnvironmentAutomationDto, ProjectEnvironmentLevel, ProjectEnvironmentWait, ProjectRunEnvironmentSetUpDto, ProjectRunEnvironmentSetUpFailure, ProjectRunEnvironmentSetUpStep } from "@termloop/contract/current";
import type { RunEnvironmentStatus } from "../state/run-environment.js";
import { cleanLine } from "./untrusted.js";

const STEPS: Record<ProjectRunEnvironmentSetUpStep, string> = { image: "installing the tools", cache: "installing packages", trial: "building it once", agent: "an agent works it out" };

const WAITS: Record<ProjectEnvironmentWait, string> = {
  docker: "Docker does not answer",
  dockerUnsupported: "the server needs Docker for it",
  trackedBranch: "the Project follows no branch",
  repository: "the server cannot read the repository",
  disk: "Docker's disk is full",
  download: "a download did not work",
  server: "other work comes first",
  registryPassword: "its packages need a password",
};

/** Each follows a name and a colon. */
const FAILURES: Record<ProjectRunEnvironmentSetUpFailure, string> = {
  containerRuntimeUnavailable: "Docker did not answer",
  downloadFailed: "a download did not work",
  imageFailed: "the tools could not be installed",
  repositoryUnreadable: "the repository could not be read",
  cacheFailed: "the packages could not be downloaded",
  installFailed: "the packages could not be installed",
  toolFailed: "an installed tool did not answer",
  buildFailed: "the Project did not build",
  containerFailed: "its container could not be started",
  diskLimit: "it needed too much disk space",
  noSpace: "Docker's disk was full",
  timedOut: "it took too long",
  configurationChanged: "somebody changed the settings meanwhile",
  notRecognised: "the server does not know what it needs",
  agentUnavailable: "it was not available",
  agentGaveUp: "it found no way",
  interrupted: "the server stopped several times",
  registryPasswordNeeded: "its packages need a password",
  registryPasswordRejected: "the password for its packages was not accepted",
};

const TRIED: Record<ProjectEnvironmentLevel, string> = { recipe: "The usual way", agent: "Setup agent", general: "Basic tools only", nothingToBuild: "Basic tools only" };

function problemOf({ failure, detail }: ProjectEnvironmentAttemptDto): string {
  const named = detail && cleanLine(detail, 400);
  if (named && failure === "notRecognised") return `the server does not know ${named}`;
  if (named && failure === "registryPasswordNeeded") return `${named} needs a password`;
  if (named && failure === "registryPasswordRejected") return `${named} did not accept the password`;
  return FAILURES[failure] ?? "it did not work";
}

export type EnvironmentAttemptView = Readonly<{ words: string; /** What it printed; the server sends it to admins only. */ output: string | null }>;

/** A private package registry that needs a password, or a new one. */
export type EnvironmentRegistry = Readonly<{ host: string; kind?: PackageRegistryKind | undefined; reason: "missing" | "rejected" }>;

export type EnvironmentState = Readonly<{
  /** The one line about it. */
  line: string;
  /** Said on the Project's pages too, not only in its settings. */
  open: boolean;
  /** The server works on it now, or will by itself. */
  working: boolean;
  /** Behind "Why?"; null where the line says it all. */
  why: string | null;
  /** What did not work, the newest last. */
  attempts: readonly EnvironmentAttemptView[];
  /** The button that begins anew, or null. */
  again: "Try again" | "Prepare again" | "Let TermLoop prepare it" | null;
  /** That button takes it back from the person who set it up or turned it off. */
  takeOver: boolean;
  /** The page about Docker is where it is mended. */
  docker: boolean;
  /** What an admin has to give a password for, whatever else is on. */
  registry: EnvironmentRegistry | null;
}>;

/** An agent that was never there is not something that was tried. */
function attemptViews(attempts: readonly ProjectEnvironmentAttemptDto[]): readonly EnvironmentAttemptView[] {
  return attempts.filter(({ failure }) => failure !== "agentUnavailable").map((attempt) => ({ words: `${TRIED[attempt.source] ?? "Another way"}: ${problemOf(attempt)}`, output: attempt.output || null }));
}

const runs = (setUp: ProjectRunEnvironmentSetUpDto | undefined): setUp is ProjectRunEnvironmentSetUpDto => setUp?.state === "running";

function preparing(setUp: ProjectRunEnvironmentSetUpDto | undefined, attempts: ProjectEnvironmentAutomationDto["attempts"]): string {
  const last = attempts.at(-1);
  if (setUp?.source === "agent") return last ? `Setup agent is fixing this: ${problemOf(last)}` : "Setup agent is preparing this Project";
  return `Preparing: ${(setUp && STEPS[setUp.step]) ?? "getting ready"}`;
}

/** Null on a server that does not prepare environments. */
export function environmentState({ automation, setUp }: Pick<RunEnvironmentStatus, "automation" | "setUp">): EnvironmentState | null {
  if (!automation) return null;
  const { state, level, waitingFor, canRetry, canTakeOver } = automation;
  const said = cleanLine(automation.explanation, 1_200);
  const plain = { open: false, working: false, why: null, attempts: [], again: null, takeOver: false, docker: false, registry: null } as const;
  const works = { ...plain, open: true, working: true } as const;
  const again = canRetry ? "Try again" : null;
  const back = canTakeOver ? { again: "Let TermLoop prepare it", takeOver: true } as const : null;
  // Another try, while agents already have a place to write.
  if (state === "settingUp" || state === "general" && runs(setUp)) return { ...works, line: preparing(runs(setUp) ? setUp : undefined, automation.attempts) };
  const attempts = attemptViews(automation.attempts);
  // Also while agents build and test: only its packages are not renewed.
  const { registry } = automation;
  if (registry && state !== "queued") {
    const host = cleanLine(registry.host, 260);
    const rejected = registry.reason === "rejected";
    // The server goes on by itself once it has the password.
    return { ...plain, open: true, line: rejected ? `The password for ${host} is wrong or expired.` : `Packages come from ${host}.`, why: said, attempts, registry: { host: registry.host, kind: registry.kind, reason: rejected ? "rejected" : "missing" } };
  }
  switch (state) {
    case "queued": return { ...works, line: "Preparing: waiting for its turn" };
    case "waiting": return { ...plain, open: true, line: `Not prepared yet: ${(waitingFor && WAITS[waitingFor]) ?? "the server cannot begin"}`, again, docker: waitingFor === "docker" || waitingFor === "dockerUnsupported" || waitingFor === "disk" };
    case "general": return { ...plain, open: true, line: "Agents can write code here, but not test it.", why: said, attempts, again };
    case "failed": return { ...plain, open: true, line: "Agents cannot write or test code here.", why: said, attempts, again };
    // A try of the same kind failed after the one that is on: it is from before.
    case "ready": return { ...plain, line: said, attempts: automation.attempts.some(({ source }) => source === level) ? attempts : [], again: canRetry ? "Prepare again" : null };
    // Without the way back an admin took it already, and the reason says how far the server is.
    case "manual": return back ? { ...plain, ...back, line: "Set up by hand. The server leaves it as it is." } : { ...plain, line: said, attempts, again };
    case "off": return { ...plain, ...back, line: "Turned off. Agents only read code here." };
    default: return { ...plain, line: said };
  }
}
