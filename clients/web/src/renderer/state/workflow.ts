import type { PlaybookCheckListResult, PlaybookCheckSaveParams, PlaybookDto, PlaybookExitProblemDto } from "@termloop/contract/current";
import type { StepAgentsResult } from "./step-agents.js";

export type WorkflowSaveResult = StepAgentsResult & Readonly<{
  /** The step the server says cannot be walked, when that is why. */
  refusal?: PlaybookExitProblemDto;
}>;

export type ChecksResult<T> =
  | Readonly<{ ok: true; value: T }>
  /** `conflict`: someone else changed the Checks first. */
  | Readonly<{ ok: false; message: string; conflict?: boolean }>;

export type CheckDraft = Omit<PlaybookCheckSaveParams, "projectId" | "expectedRevision">;

/** The Workflow page. Anyone signed in reads the Checks; the rest is for an
    admin, and the daemon refuses it for a read-only device. */
export interface WorkflowPort {
  checks(projectId: string): Promise<ChecksResult<PlaybookCheckListResult>>;
  /** Saves the steps and the entry limit of `draft`, unless the server no
      longer has the Playbook revision the draft was made from. */
  save(draft: PlaybookDto): Promise<WorkflowSaveResult>;
  /** Both answer with the Project's Checks after the change. */
  saveCheck(projectId: string, expectedRevision: number, draft: CheckDraft): Promise<ChecksResult<PlaybookCheckListResult>>;
  deleteCheck(projectId: string, expectedRevision: number, id: string): Promise<ChecksResult<PlaybookCheckListResult>>;
}
