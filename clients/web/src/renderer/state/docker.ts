import type { ContainerAssistantDto, ContainerAssistantRefusal, ContainerCapacityDto, ContainerEngineGetResult } from "@termloop/contract/current";
import type { HealthSpan } from "./health.js";
import { warmRefusal } from "./run-environment.js";

export type DockerResult<T> = Readonly<{ ok: true; value: T }> | Readonly<{ ok: false; message: string }>;

/** What asking the Docker setup agent for something led to. The server also
    says how things stand when it refused. */
export type DockerAnswer = DockerResult<ContainerAssistantDto> & Readonly<{ standing?: ContainerAssistantDto; /** The Project whose setup goes on in its settings. */ setUpProjectId?: string }>;

/** Whether the container engine is big enough, and the agent that explains
    it. All of it is for an admin; the daemon refuses it for anyone else.
    Only `apply` changes anything. */
export interface DockerPort {
  capacity(): Promise<DockerResult<ContainerCapacityDto>>;
  get(span: HealthSpan): Promise<DockerResult<ContainerEngineGetResult>>;
  assistant(): Promise<DockerResult<ContainerAssistantDto>>;
  send(text: string): Promise<DockerAnswer>;
  cancel(turnId: string): Promise<DockerAnswer>;
  apply(proposalId: string): Promise<DockerAnswer>;
  discard(proposalId: string): Promise<DockerAnswer>;
  clear(): Promise<DockerAnswer>;
}

/** `detail` is cleaned. */
export function dockerRefusal(refusal: ContainerAssistantRefusal | undefined, detail: string): string {
  switch (refusal) {
    case "busy": return "The assistant is still working on an earlier message.";
    case "agentUnavailable": return "No agent program on the server can answer. See Runtimes.";
    case "notRunning": return "It had already ended.";
    case "notOpen": return "This proposal is no longer open.";
    case "movedOn": return "The Project's run environment changed since this was proposed. Nothing was applied.";
    case "invalid": return warmRefusal(detail) ?? `It cannot be done${detail ? `: ${detail}` : "."}`;
    default: return "The server refused it.";
  }
}
