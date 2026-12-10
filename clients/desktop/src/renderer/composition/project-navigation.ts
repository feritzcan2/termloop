import type { PresentationState } from "../state/presentation-store.js";

type ProjectSelection = Pick<PresentationState, "selectProject" | "selectedSessionByProject">;

export function selectProjectWithTerminalFocus(
  presentation: ProjectSelection,
  projectId: string,
  focusTerminal: (sessionId: string) => void,
): void {
  presentation.selectProject(projectId);
  const sessionId = presentation.selectedSessionByProject[projectId];
  if (sessionId) focusTerminal(sessionId);
}

type CrossProjectSelection = Pick<PresentationState, "selectedProjectId" | "selectProject" | "selectSession">;

/// Opens a Session from a view that lists more than the selected Project. The
/// Session's own Project is selected first, because selection and layout are
/// kept per Project; `projectChanged` then loads that Project's projections.
/// A Session already in the selected Project behaves as an ordinary select.
export function openSessionInItsProject(
  presentation: CrossProjectSelection,
  session: { id: string; project_id: string },
  focusTerminal: (sessionId: string) => void,
  projectChanged: () => void,
): void {
  const changesProject = presentation.selectedProjectId !== session.project_id;
  if (changesProject) presentation.selectProject(session.project_id);
  presentation.selectSession(session.project_id, session.id);
  focusTerminal(session.id);
  if (changesProject) projectChanged();
}
