import type { PackageRegistryKind, ProjectEnvironmentAttemptDto, ProjectEnvironmentAutomationDto, ProjectEnvironmentLevel, ProjectEnvironmentWait, ProjectRunCacheDto, ProjectRunEnvironmentSetUpDto, ProjectRunEnvironmentSetUpFailure, ProjectRunEnvironmentSetUpStep, ProjectRunEnvironmentToolDto, ProjectRunEnvironmentToolName } from "@termloop/contract/current";
import type { RunEnvironmentStatus } from "../state/run-environment.js";
import { dockerDown, downTitle } from "./docker-down.js";
import { cleanLine } from "./untrusted.js";
import { formatAgo } from "./duration.js";
import { formatMemory } from "./health-model.js";
import { capitalized } from "./workflow-facts.js";

const TOOLS: Record<ProjectRunEnvironmentToolName, string> = { node: "Node.js", npm: "npm", pnpm: "pnpm", yarn: "Yarn", rust: "Rust", python: "Python", pip: "pip", uv: "uv", go: "Go", dotnet: ".NET", java: "Java", maven: "Maven", gradle: "Gradle" };
/** More are too long for a line. */
const TOOLS_NAMED = 3;

/** Who does what at each step, so that nobody wonders whether to do it. */
function doingAt({ step, tools }: ProjectRunEnvironmentSetUpDto): string {
  switch (step) {
    case "image": return `TermLoop is installing ${toolNames(tools)}`;
    case "cache": return "TermLoop is downloading the packages";
    case "trial": return "TermLoop is building the Project once to check it";
    case "agent": return "The setup agent is working out how to build it";
    default: return PREPARES;
  }
}
const PREPARES = "TermLoop is preparing this Project";

/** The same in the few words the menu has room for. */
function briefly({ step, tools }: ProjectRunEnvironmentSetUpDto): string {
  switch (step) {
    case "image": return `Installing ${tools[0] ? toolName(tools[0]) : "tools"}`;
    case "cache": return "Downloading packages";
    case "trial": return "Checking the build";
    case "agent": return "Setup agent";
    default: return "Preparing";
  }
}

const toolName = ({ name, version }: ProjectRunEnvironmentToolDto) => cleanLine(`${TOOLS[name] ?? name} ${version}`, 40);

function toolNames(tools: readonly ProjectRunEnvironmentToolDto[]): string {
  const names = tools.slice(0, TOOLS_NAMED).map(toolName);
  if (tools.length > TOOLS_NAMED) names.splice(-1, 1, "more");
  return names.length ? new Intl.ListFormat("en").format(names) : "the tools this Project needs";
}

/** The way every setup takes; an agent comes before it when it has to. */
const WAY: readonly ProjectRunEnvironmentSetUpStep[] = ["image", "cache", "trial"];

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

/** Where the words above do not stand alone. */
const ALONE: Partial<Record<ProjectRunEnvironmentSetUpFailure, string>> = {
  containerFailed: "The container could not be started",
  diskLimit: "Preparing needed too much disk space",
  timedOut: "Preparing took too long",
  agentGaveUp: "The setup agent found no way",
};

/** What only an admin can end, in the words of a mark. The page about Docker
    has its own, and the rest ends by itself. */
const ADMIN_WAITS: Partial<Record<ProjectEnvironmentWait, string>> = {
  dockerUnsupported: "Needs Docker",
  trackedBranch: "Follows no branch",
  repository: "The repository cannot be read",
  registryPassword: "Needs a password",
};

const TRIED: Record<ProjectEnvironmentLevel, string> = { recipe: "The usual way", agent: "Setup agent", general: "Basic tools only", nothingToBuild: "Basic tools only" };

function problemOf({ failure, detail }: ProjectEnvironmentAttemptDto): string {
  const named = detail && cleanLine(detail, 400);
  if (named && failure === "notRecognised") return `the server does not know ${named}`;
  if (named && failure === "registryPasswordNeeded") return `${named} needs a password`;
  if (named && failure === "registryPasswordRejected") return `${named} did not accept the password`;
  return FAILURES[failure] ?? "it did not work";
}

export type EnvironmentAttemptView = Readonly<{ words: string; /** What it printed; the server sends it to admins only. */ output: string | null; /** The run of the agent that tried. */ agentRunId: string | null }>;

/** A private package registry that needs a password, or a new one. */
export type EnvironmentRegistry = Readonly<{ host: string; kind?: PackageRegistryKind | undefined; reason: "missing" | "rejected" }>;

export type EnvironmentState = Readonly<{
  /** What it is, in two or three words, and one sentence that adds to it. */
  title: string;
  sentence: string;
  tone: "passed" | "waiting" | "evaluating" | "off";
  /** What goes on now, for the menu; null while nothing does. */
  brief: string | null;
  /** What a reader wonders about once it takes long. */
  note: string | null;
  /** When what goes on now began. */
  since: number | null;
  /** What an admin has to do something about, or null. */
  needs: string | null;
  /** The one line about it. */
  line: string;
  /** Said on the Project's pages too, not only in its settings. */
  open: boolean;
  /** The server works on it now, or will by itself. */
  working: boolean;
  /** Behind "Why?"; null where the line says it all. */
  why: string | null;
  /** What else did not work, the newest last. */
  attempts: readonly EnvironmentAttemptView[];
  /** The button that begins anew, or null. */
  again: "Try again" | "Prepare again" | "Let TermLoop prepare it" | null;
  /** The setup agent's run, while it works or where no attempt leads to it. */
  agentRunId: string | null;
  /** That button takes it back from the person who set it up or turned it off. */
  takeOver: boolean;
  /** The page about Docker is where it is mended. */
  docker: boolean;
  /** What an admin has to give a password for, whatever else is on. */
  registry: EnvironmentRegistry | null;
}>;

/** An agent that was never there is not something that was tried. */
const real = ({ failure }: ProjectEnvironmentAttemptDto) => failure !== "agentUnavailable";

/** `told` is what the sentence says already: only what it printed is left. */
function attemptViews(attempts: readonly ProjectEnvironmentAttemptDto[], told?: ProjectEnvironmentAttemptDto | null): readonly EnvironmentAttemptView[] {
  return attempts.filter(real).flatMap((attempt) => {
    const who = TRIED[attempt.source] ?? "Another way";
    const output = attempt.output || null;
    const agentRunId = attempt.agentRunId ?? null;
    if (attempt !== told) return [{ words: `${who}: ${problemOf(attempt)}`, output, agentRunId }];
    return output || agentRunId ? [{ words: who, output, agentRunId }] : [];
  });
}

const runs = (setUp: ProjectRunEnvironmentSetUpDto | undefined): setUp is ProjectRunEnvironmentSetUpDto => setUp?.state === "running";

function preparing(setUp: ProjectRunEnvironmentSetUpDto | undefined): Pick<EnvironmentState, "line" | "sentence" | "brief"> {
  const doing = setUp ? doingAt(setUp) : PREPARES;
  const at = setUp ? WAY.indexOf(setUp.step) + 1 : 0;
  return { brief: setUp ? briefly(setUp) : "Preparing", line: `${doing}.`, sentence: at ? `${doing}, step ${at} of ${WAY.length}.` : `${doing}.` };
}

const PLAIN = { open: false, working: false, why: null, attempts: [], again: null, takeOver: false, agentRunId: null, docker: false, registry: null, since: null, needs: null, brief: null, note: null, tone: "waiting" } as const;
const WORKS = { ...PLAIN, title: "Preparing…", open: true, working: true, tone: "evaluating", note: "It happens in Docker on the server. There is nothing for you to do." } as const;

type Status = Pick<RunEnvironmentStatus, "automation" | "setUp"> & Partial<Pick<RunEnvironmentStatus, "runtime" | "cache">>;

/** Null on a server that does not prepare environments. */
export function environmentState(status: Status): EnvironmentState | null {
  const state = status.automation ? withCache(stateOf(status, status.automation), status.cache) : null;
  // It works in its own step only: what comes after is the server's.
  const agentRunId = !state?.working || status.setUp?.step === "agent" ? status.setUp?.agentRunId : undefined;
  return state && agentRunId && !state.attempts.some((attempt) => attempt.agentRunId === agentRunId) ? { ...state, agentRunId } : state;
}

/** What the server does for later runs, while agents work as before. */
function withCache(state: EnvironmentState, cache: ProjectRunCacheDto | undefined): EnvironmentState {
  if (!cache || state.tone !== "passed") return state;
  const { buildingSinceEpochMs: building, warmingSinceEpochMs: warming } = cache;
  if (building !== undefined) return { ...state, brief: "Building for later runs", since: building, sentence: `${state.sentence} TermLoop is building the branch, so that later runs have less to build.` };
  if (warming !== undefined) return { ...state, brief: "Downloading packages", since: warming, sentence: `${state.sentence} TermLoop is downloading packages for later runs.` };
  return state;
}

/** What is kept for the Project's runs, how much and since when; null for nothing. */
export function keptWords(cache: ProjectRunCacheDto | undefined, now: number): string | null {
  const facts = (at: number, sizeMb: number | undefined) => `(${sizeMb ? `${formatMemory(sizeMb)}, ` : ""}${formatAgo(at, now)})`;
  const kept = [
    ...cache?.current ? [`packages ${facts(cache.current.warmedAtEpochMs, cache.current.sizeMb)}`] : [],
    ...cache?.keptBuild ? [`a build of ${cleanLine(cache.keptBuild.branch, 80)} ${facts(cache.keptBuild.builtAtEpochMs, cache.keptBuild.sizeMb)}`] : [],
  ];
  return kept.length ? `Kept for later runs: ${kept.join(" and ")}.` : null;
}

function stateOf({ setUp, runtime }: Status, automation: ProjectEnvironmentAutomationDto): EnvironmentState {
  const { state, waitingFor, canRetry, canTakeOver, registry } = automation;
  const said = cleanLine(automation.explanation, 1_200);
  const again = canRetry ? "Try again" : null;
  // Another try, while agents already have a place to write.
  if (state === "settingUp" || state === "general" && runs(setUp)) {
    const now = runs(setUp) ? setUp : undefined;
    return { ...WORKS, ...preparing(now), since: now?.startedAtEpochMs ?? null, attempts: attemptViews(automation.attempts) };
  }
  if (state === "queued") return { ...WORKS, line: "TermLoop prepares this Project when it is its turn.", sentence: "TermLoop prepares this Project when it is its turn.", brief: "Waiting to be prepared" };
  // Also while agents build and test: only its packages are not renewed.
  if (registry) return passwordState(automation, registry);
  switch (state) {
    case "waiting": {
      const wait = (waitingFor && WAITS[waitingFor]) ?? "the server cannot begin";
      return { ...PLAIN, title: "Not prepared yet", sentence: `${capitalized(wait)}.`, needs: (waitingFor && ADMIN_WAITS[waitingFor]) ?? null, open: true, line: `Not prepared yet: ${wait}`, again, docker: waitingFor === "docker" || waitingFor === "dockerUnsupported" || waitingFor === "disk" };
    }
    case "general": case "failed": {
      const last = automation.attempts.filter(real).at(-1) ?? null;
      const problem = last && `${ALONE[last.failure] ?? capitalized(problemOf(last))}.`;
      const writes = state === "general";
      const title = writes ? "Agents cannot test here" : "Agents cannot work here";
      return {
        ...PLAIN, title, sentence: !problem ? said : writes ? `${problem} Agents can still change code.` : problem, needs: title, open: true,
        line: writes ? "Agents can write code here, but not test it." : "Agents cannot write or test code here.", why: problem ?? said, attempts: attemptViews(automation.attempts, last), again,
      };
    }
    case "ready": case "manual": {
      const down = dockerDown(runtime?.state);
      // Its environment is there, but nothing runs in it now.
      if (down) return { ...PLAIN, title: downTitle(down), sentence: "Agents cannot build or test here until it is.", line: said, docker: true };
      if (state === "ready" && runs(setUp)) return renewedState(setUp);
      return state === "ready" ? readyState(automation, said) : manualState(automation, said);
    }
    case "nothingToBuild": return { ...PLAIN, title: "Ready", tone: "passed", sentence: said, line: said };
    case "off": return { ...PLAIN, ...(canTakeOver ? TAKE_OVER : {}), title: "Turned off", tone: "off", sentence: "Agents only read code here.", line: "Turned off. Agents only read code here." };
    default: return { ...PLAIN, title: "Not known", tone: "off", sentence: said, line: said };
  }
}

const TAKE_OVER = { again: "Let TermLoop prepare it", takeOver: true } as const;

function readyState({ attempts, level, canRetry }: ProjectEnvironmentAutomationDto, said: string): EnvironmentState {
  // A try of the same kind failed after the one that is on: it is from before.
  const before = attempts.some(({ source }) => source === level);
  return { ...PLAIN, title: "Ready", tone: "passed", sentence: said, line: said, attempts: before ? attemptViews(attempts, attempts.filter(real).at(-1)) : [], again: canRetry ? "Prepare again" : null };
}

/** Prepared anew, such as with a Docker, while agents use what was there. */
function renewedState(setUp: ProjectRunEnvironmentSetUpDto): EnvironmentState {
  const now = preparing(setUp);
  return { ...WORKS, ...now, title: "Ready, preparing anew", open: false, sentence: `${now.sentence} Agents build and test here meanwhile.`, since: setUp.startedAtEpochMs };
}

function manualState({ attempts, canRetry, canTakeOver }: ProjectEnvironmentAutomationDto, said: string): EnvironmentState {
  const by = { ...PLAIN, title: "Set up by hand", tone: "passed" } as const;
  if (canTakeOver) return { ...by, ...TAKE_OVER, sentence: "The server leaves it as it is.", line: "Set up by hand. The server leaves it as it is." };
  // Without the way back an admin took it already, and the reason says how far the server is.
  return { ...by, sentence: said, line: said, attempts: attemptViews(attempts, attempts.filter(real).at(-1)), again: canRetry ? "Try again" : null };
}

function passwordState({ state, attempts }: ProjectEnvironmentAutomationDto, registry: NonNullable<ProjectEnvironmentAutomationDto["registry"]>): EnvironmentState {
  const host = cleanLine(registry.host, 260);
  const rejected = registry.reason === "rejected";
  const title = rejected ? "Needs a new password" : "Needs a password";
  const sentence = state === "ready" || state === "manual" ? `Agents work with the packages they have, because ${host} ${rejected ? "no longer accepts the password" : "needs a password"}.`
    : rejected ? `Agents cannot test here, because ${host} does not accept the password.` : `Agents cannot test here until the server can read packages from ${host}.`;
  // The server goes on by itself once it has the password.
  return {
    ...PLAIN, title, sentence, needs: title, open: true, why: sentence,
    line: rejected ? `The password for ${host} is wrong or expired.` : `Packages come from ${host}.`,
    attempts: attemptViews(attempts, attempts.find(({ failure }) => failure === "registryPasswordNeeded" || failure === "registryPasswordRejected")),
    registry: { host: registry.host, kind: registry.kind, reason: rejected ? "rejected" : "missing" },
  };
}
