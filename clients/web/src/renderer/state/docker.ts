import type { ContainerAssistantDto, ContainerAssistantRefusal, ContainerCapacityDto, ContainerEngineGetResult, ContainerEngineLimitsDto, ContainerEngineOtherContainersDto, ContainerEngineResizeDto, ContainerEngineResizeRefusal, ProjectRunCacheWarmRefusal, SharedRunLimitsDto } from "@termloop/contract/current";
import type { HealthSpan } from "./health.js";

export type DockerResult<T> = Readonly<{ ok: true; value: T }> | Readonly<{ ok: false; message: string }>;

/** Containers of others that stop with Docker. The admin has to agree to
    exactly these, and asks again with their names. */
type Asks = Readonly<{ otherContainers?: ContainerEngineOtherContainersDto }>;

/** What asking the Docker setup agent for something led to. The server also
    says how things stand when it refused. */
export type DockerAnswer = DockerResult<ContainerAssistantDto> & Readonly<{ standing?: ContainerAssistantDto; /** The Project whose setup goes on in its settings. */ setUpProjectId?: string }> & Asks;

/** What asking the server to set Docker's memory led to. The change itself
    goes on afterwards and is read with `get`. */
export type ResizeAnswer = DockerResult<ContainerEngineResizeDto> & Asks;

/** Whether the container engine is big enough, and the agent that explains
    it. All of it is for an admin; the daemon refuses it for anyone else.
    Only `apply`, `resize` and `setLimits` change anything. */
export interface DockerPort {
  capacity(): Promise<DockerResult<ContainerCapacityDto>>;
  get(span: HealthSpan): Promise<DockerResult<ContainerEngineGetResult>>;
  /** Lets the server set Docker's memory, which restarts Docker. */
  resize(memoryMb: number, confirmed?: readonly string[]): Promise<ResizeAnswer>;
  /** Works until Docker is being stopped. */
  resizeCancel(changeId: string): Promise<ResizeAnswer>;
  /** What every job may use from now on. */
  setLimits(limits: SharedRunLimitsDto): Promise<DockerResult<ContainerEngineLimitsDto>>;
  assistant(): Promise<DockerResult<ContainerAssistantDto>>;
  send(text: string): Promise<DockerAnswer>;
  cancel(turnId: string): Promise<DockerAnswer>;
  apply(proposalId: string, confirmed?: readonly string[]): Promise<DockerAnswer>;
  discard(proposalId: string): Promise<DockerAnswer>;
  clear(): Promise<DockerAnswer>;
}

const OTHERS = "Other containers run in Docker. They would stop too.";

const RESIZE_REFUSALS: Record<ContainerEngineResizeRefusal, string> = {
  notPossible: "The server can no longer do this itself.",
  alreadyWorking: "Docker's memory is being changed already.",
  outOfRange: "Docker cannot be set to that any more. Look at the numbers again.",
  otherContainers: OTHERS,
  notRunning: "That change is over already.",
  tooLate: "Docker is being stopped already, so it can no longer be called off.",
};

/** Null for a reason this client does not know. */
export function resizeRefusal(refusal: string | undefined): string | null {
  return refusal !== undefined && Object.hasOwn(RESIZE_REFUSALS, refusal) ? RESIZE_REFUSALS[refusal as ContainerEngineResizeRefusal] : null;
}

/** Why a Project's packages are not fetched again. */
const WARM_REFUSALS: Readonly<Record<ProjectRunCacheWarmRefusal, string>> = {
  runEnvironmentMissing: "The Project is not prepared yet.",
  noWarmUpCommands: "The Project has no packages that are fetched ahead.",
  branchNotTracked: "The Project does not follow the branch they would be fetched for.",
  alreadyWarming: "They are being fetched already.",
  evaluationCapacity: "Every place for a run is taken on the server. Try again when one has ended.",
  engineMemory: "Docker has no memory free for it now. Try again when a command has ended.",
  engineRestarting: "Docker is being given more memory now. Try again after that.",
  containerRuntimeUnavailable: "This server cannot run containers now.",
};

function warmRefusal(reason: string | undefined): string | null {
  return reason !== undefined && Object.hasOwn(WARM_REFUSALS, reason) ? WARM_REFUSALS[reason as ProjectRunCacheWarmRefusal] : null;
}

/** `detail` is cleaned. */
export function dockerRefusal(refusal: ContainerAssistantRefusal | undefined, detail: string): string {
  switch (refusal) {
    case "busy": return "The assistant is still working on an earlier message.";
    case "agentUnavailable": return "No agent program on the server can answer. See Runtimes.";
    case "notRunning": return "It had already ended.";
    case "notOpen": return "This proposal is no longer open.";
    case "movedOn": return "What this rests on changed since it was proposed. Nothing was applied.";
    case "otherContainers": return OTHERS;
    case "invalid": return warmRefusal(detail) ?? resizeRefusal(detail) ?? `It cannot be done${detail ? `: ${detail}` : "."}`;
    default: return "The server refused it.";
  }
}
