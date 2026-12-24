import type {
  ProjectRunEnvironmentDownloadDto, ProjectRunEnvironmentMissingDto, ProjectRunEnvironmentSetUpDto, ProjectRunEnvironmentSetUpFailure, ProjectRunEnvironmentSetUpNote,
  ProjectRunEnvironmentSetUpRefusal, ProjectRunEnvironmentSetUpStep, ProjectRunEnvironmentToolDto, ProjectRunEnvironmentToolName,
} from "@termloop/contract/current";
import { cleanLine } from "./untrusted.js";
import { DOCKER_REFUSALS } from "./wait-remedy.js";

const TOOLS: Record<ProjectRunEnvironmentToolName, string> = {
  node: "Node", npm: "npm", pnpm: "pnpm", yarn: "Yarn", rust: "Rust", python: "Python", pip: "pip", uv: "uv", go: "Go", dotnet: ".NET", java: "Java", maven: "Maven", gradle: "Gradle",
};

export function toolLabel(tool: Readonly<{ name: string; version?: string }>): string {
  return `${TOOLS[tool.name as ProjectRunEnvironmentToolName] ?? cleanLine(tool.name, 64)} ${cleanLine(tool.version, 64)}`.trim();
}

/** "Node 22, pnpm 10 and Rust 1.90" */
export function toolsLabel(tools: readonly ProjectRunEnvironmentToolDto[]): string {
  const labels = [...new Set(tools.map(toolLabel))];
  return labels.length < 2 ? labels[0] ?? "no tools" : `${labels.slice(0, -1).join(", ")} and ${labels.at(-1)}`;
}

/** The hosts whose names say little. */
const ORIGINS: Readonly<Record<string, string>> = { "docker.io": "Docker Hub", "registry-1.docker.io": "Docker Hub", "mcr.microsoft.com": "Microsoft (mcr.microsoft.com)" };

function downloadName({ kind, what }: ProjectRunEnvironmentDownloadDto): string {
  const name = cleanLine(what, 255);
  if (kind === "dependencies") return `What the Project depends on (${toolLabel({ name })})`;
  if (kind !== "image") return name;
  return /(^|\/)squid(:|@|$)/.test(name) ? `The gatekeeper that lets only named hosts through (${name})` : `The base system to build on (${name})`;
}

export function downloadLabel(download: ProjectRunEnvironmentDownloadDto): string {
  const { from, sizeMb } = download;
  return `${downloadName(download)}, from ${ORIGINS[from] ?? cleanLine(from, 253)}${sizeMb === undefined ? "" : `, ${sizeLabel(sizeMb)}`}`;
}

function sizeLabel(sizeMb: number): string {
  return sizeMb < 1_000 ? `about ${sizeMb} MB` : `about ${(sizeMb / 1_000).toFixed(1)} GB`;
}

/** All of them in one sentence. What the Project depends on has no known
    size. */
export function downloadsLabel(downloads: readonly ProjectRunEnvironmentDownloadDto[]): string {
  const known = downloads.reduce((sum, { sizeMb }) => sum + (sizeMb ?? 0), 0);
  const what = known ? `${sizeLabel(known)} of tools` : "tools";
  const depends = downloads.some(({ kind }) => kind === "dependencies");
  return downloads.every(({ kind }) => kind === "dependencies") ? "Setting it up downloads what the Project depends on."
    : `Setting it up downloads ${what} from their official sources${depends ? ", and what the Project depends on" : ""}.`;
}

/** Null where the page says it in another place. */
const NOTES: Record<ProjectRunEnvironmentSetUpNote, string | null> = {
  replacesEnvironment: null,
  versionNotStated: null,
  memoryTight: "This server has less memory than these tools usually need, so builds may be slow or fail.",
  cpusTight: "This server has fewer processors than these tools usually need, so builds may be slow.",
  diskUnknown: "The server could not tell how much disk space is free.",
  noLockfile: "A part of the repository has no lockfile, so what it depends on is not fetched ahead.",
  folderSkipped: "Some folders of the repository were not looked at.",
  imageReady: "The tools are on the server already.",
};

export function noteLabels(notes: readonly ProjectRunEnvironmentSetUpNote[]): readonly string[] {
  return notes.flatMap((note) => NOTES[note] ?? []);
}

/** What the server cannot set up. */
export function missingLabel({ reason, tool, version, foundIn }: ProjectRunEnvironmentMissingDto): string {
  const what = tool ? toolLabel({ name: tool, ...(version ? { version } : {}) }) : "a tool";
  const where = foundIn ? ` (${cleanLine(foundIn, 300)})` : "";
  switch (reason) {
    case "nothingRecognised": return "The server found nothing in the repository that says which tools it needs.";
    case "versionUnsupported": return `The repository asks for ${what}${where}, a version the server cannot set up.`;
    case "versionUnreadable": return `The server cannot tell which version of ${tool ? toolLabel({ name: tool }) : "a tool"} the repository asks for${where}.`;
    case "noTrackedBranch": return "This Project follows no branch yet, so there is nothing to look at.";
    case "repositoryUnreadable": return "The server could not read the repository.";
    case "containerRuntimeUnavailable": return "The server cannot run containers now.";
    case "containerEngineUnsupported": return "The server's container engine cannot limit downloads to named hosts, which a setup needs. It needs Docker 28 or newer.";
    default: return `The repository asks for ${what}${where}, which the server cannot set up.`;
  }
}

/** The steps of a setup, in the order the server takes them. */
const STEPS: readonly (readonly [ProjectRunEnvironmentSetUpStep, string])[] = [
  ["image", "Download the tools and put them together"],
  ["cache", "Fetch what the Project depends on"],
  ["trial", "Try the tools, and build the Project once"],
];

export type SetUpStep = Readonly<{ label: string; standing: "done" | "now" | "ended" | "next" }>;

const STANDINGS: Record<SetUpStep["standing"], string> = { done: "done", now: "working", ended: "stopped here", next: "" };
export const standingWord = (step: SetUpStep): string => STANDINGS[step.standing];

export const setUpRuns = (setUp: ProjectRunEnvironmentSetUpDto | undefined): boolean => setUp?.state === "running";

export function setUpSteps(setUp: ProjectRunEnvironmentSetUpDto): readonly SetUpStep[] {
  const at = STEPS.findIndex(([step]) => step === setUp.step);
  return STEPS.map(([, label], index) => ({ label, standing: index < at ? "done" : index > at ? "next" : setUpRuns(setUp) ? "now" : "ended" }));
}

const FAILURES: Record<ProjectRunEnvironmentSetUpFailure, string> = {
  containerRuntimeUnavailable: "The server cannot run containers now.",
  downloadFailed: "Something could not be downloaded.",
  imageFailed: "The tools could not be downloaded or put together.",
  repositoryUnreadable: "The server could not read the repository.",
  cacheFailed: "What the Project depends on could not be fetched.",
  toolFailed: "One of the tools did not work when it was tried.",
  containerFailed: "The place to try it in could not be started.",
  diskLimit: "It needed more disk space than it may use.",
  timedOut: "It took too long and was stopped.",
  configurationChanged: "Somebody changed the run environment meanwhile, and it was left as they made it.",
  installFailed: "What the Project depends on could not be installed.",
  buildFailed: "The Project itself did not build there.",
  noSpace: "Docker's disk is full.",
  notRecognised: "The server does not know a tool the repository asks for.",
  agentUnavailable: "No agent that could work it out is available.",
  agentGaveUp: "The setup agent found no way to build it.",
  interrupted: "The server stopped several times during the setup.",
};

/** How a setup that did not succeed ended. */
export function setUpEnd({ state, failure }: ProjectRunEnvironmentSetUpDto): string {
  if (state === "cancelled") return "The setup was cancelled.";
  if (state === "interrupted") return "The server restarted during the setup, so it did not finish.";
  return `The setup did not finish. ${(failure && FAILURES[failure]) ?? ""}`.trim();
}

const REFUSALS: Record<ProjectRunEnvironmentSetUpRefusal, string> = {
  proposalChanged: "Something changed since the server looked. Read what it proposes now, then press again.",
  alreadyRunning: "A setup of this Project is under way already.",
  serverBusy: "The server is busy with another setup or with runs. Try again in a while.",
  ...DOCKER_REFUSALS,
  notEnoughDisk: "The server has too little free disk space for this, so nothing was started.",
  notPossible: "The server can no longer set this Project up by itself.",
  notRunning: "The setup is over already.",
};

export function refusalLabel(refusal: ProjectRunEnvironmentSetUpRefusal | undefined): string {
  return (refusal && REFUSALS[refusal]) ?? "The server did not do it.";
}
