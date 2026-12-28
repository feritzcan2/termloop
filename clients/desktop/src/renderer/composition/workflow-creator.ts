import type { SessionDto, WorkflowTemplateDraft } from "@termloop/contract/current";
import type { QuickActionAgentSelection } from "../quick-action-memory.js";
import type { SourceDesktopApi } from "../transport/desktop-api.js";
import { previousImproverSession, resumeImproverOrLaunchFresh } from "./improver-resume.js";

export type WorkflowCreatorTarget = {
  workflowId: string | null;
  taskId: string | null;
  draft: WorkflowTemplateDraft | null;
};

/** Returns to a creator that is still listed. A closed one is never restored:
    opening the creator again starts a new conversation. */
export async function openWorkflowCreator(
  api: SourceDesktopApi,
  sessions: readonly SessionDto[],
  projectId: string,
  target: WorkflowCreatorTarget,
  selection: QuickActionAgentSelection,
  retire: (sessionId: string) => Promise<void>,
  options?: { fresh?: boolean },
): Promise<SessionDto> {
  const sessionTarget = { targetKind: "workflowDraft" as const, targetId: target.workflowId };
  const launchFresh = async () => {
    const params = { projectId, ...target, ...selection, templateRef: "builtin.builder.workflow" as const };
    const preview = await api.workflowCreatorPreview(params);
    return api.workflowCreatorLaunch({ ...params, launchTicket: preview.launch_ticket });
  };
  if (!previousImproverSession(sessions, projectId, sessionTarget)) return launchFresh();
  return resumeImproverOrLaunchFresh(api, sessions, projectId, sessionTarget, undefined, launchFresh,
    options?.fresh ? { requested: true, retire: (previous) => retire(previous.id) } : undefined);
}
