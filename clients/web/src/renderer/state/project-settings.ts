import type { SetupResult } from "./project-setup.js";
import type { StepAgentChoices, StepAgentsResult } from "./step-agents.js";

/** Changing a Project's settings from the dashboard (admin only). The
    daemon refuses it for a read-only device. */
export interface ProjectSettingsPort {
  /** Turns writing a pull-request source's results to its pull requests on
      or off; everything else about the source stays as it is. */
  setPublishResults(projectId: string, sourceId: string, publish: boolean): Promise<SetupResult<null>>;
  /** Names the agents of the active Playbook's steps, unless the server no
      longer has Playbook revision `playbookRevision`; everything else in the
      Playbook stays as it is. */
  setStepAgents(projectId: string, playbookRevision: number, choices: StepAgentChoices): Promise<StepAgentsResult>;
}

/** What "Publish results on the pull request" writes, wherever it is offered. */
export const PUBLISH_RESULTS_HINT = "Writes a status check for each step and one comment on the pull request, as the server's GitHub account. Never a review or an approval.";
