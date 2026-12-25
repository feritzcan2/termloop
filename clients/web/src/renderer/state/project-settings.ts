import type { SetupResult } from "./project-setup.js";

/** Changing a Project's settings from the dashboard (admin only). The
    daemon refuses it for a read-only device. */
export interface ProjectSettingsPort {
  /** Turns writing a pull-request source's results to its pull requests on
      or off; everything else about the source stays as it is. */
  setPublishResults(projectId: string, sourceId: string, publish: boolean): Promise<SetupResult<null>>;
}
