import type { DeveloperListResult } from "@termloop/contract/current";
import type { SetupResult } from "./project-setup.js";

/** Choosing whose pull requests agents work on (admin only). The daemon
    refuses it for a read-only device; everyone reads the list with the
    Project. */
export interface DevelopersPort {
  /** Answers with the whole list as it is then. */
  setEnabled(projectId: string, login: string, enabled: boolean): Promise<SetupResult<DeveloperListResult>>;
  /** Who a developer is in one service; without a name that is forgotten.
      Answers like `setEnabled`. */
  setContact(projectId: string, login: string, service: string, name: string | null): Promise<SetupResult<DeveloperListResult>>;
}
