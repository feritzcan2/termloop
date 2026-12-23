import type { ConfigurationVersionListResult, PlaybookJobDto, WorkflowAssistantDto, WorkflowAssistantRefusal } from "@termloop/contract/current";
import type { WorkflowSubject } from "./route.js";

export type WorkflowResult<T> = Readonly<{ ok: true; value: T }> | Readonly<{ ok: false; message: string }>;

/** What asking the assistant for something led to. The server also says how
    things stand when it refused. */
export type AssistantResult = WorkflowResult<WorkflowAssistantDto> & Readonly<{ standing?: WorkflowAssistantDto }>;

/** The Workflow page. Anyone signed in reads the conversation, and the Jobs
    a proposal is compared with; the rest is for an admin, and the daemon
    refuses it for a read-only device. Nothing here edits a workflow: an
    admin asks the assistant, and applies or discards what it proposes. */
export interface WorkflowPort {
  jobs(projectId: string): Promise<WorkflowResult<readonly PlaybookJobDto[]>>;
  assistant(projectId: string): Promise<WorkflowResult<WorkflowAssistantDto>>;
  send(projectId: string, text: string, subject: WorkflowSubject | null): Promise<AssistantResult>;
  /** Counts how changes really travelled, then has the assistant explain it
      and propose a path. Only ever after a click: it uses the server's agent
      account. */
  findChangePath(projectId: string): Promise<AssistantResult>;
  cancel(projectId: string, turnId: string): Promise<AssistantResult>;
  apply(projectId: string, proposalId: string): Promise<AssistantResult>;
  discard(projectId: string, proposalId: string): Promise<AssistantResult>;
  clear(projectId: string): Promise<AssistantResult>;
  versions(projectId: string): Promise<WorkflowResult<ConfigurationVersionListResult>>;
  restore(projectId: string, versionId: string, activeVersionId: string | null): Promise<WorkflowResult<null>>;
}

/** The server's own limit on one message. */
export const MESSAGE_MAX_BYTES = 4_096;

export function refusalMessage(refusal: WorkflowAssistantRefusal | undefined, detail: string): string {
  switch (refusal) {
    case "busy": return "The assistant is still working on an earlier message.";
    case "agentUnavailable": return "No agent program on the server can answer. See Runtimes.";
    case "notRunning": return "It had already ended.";
    case "notOpen": return "This proposal is no longer open.";
    case "movedOn": return "The workflow changed since this was proposed. Nothing was applied.";
    case "invalid": return `It can no longer be applied${detail ? `: ${detail}` : "."}`;
    default: return "The server refused it.";
  }
}
