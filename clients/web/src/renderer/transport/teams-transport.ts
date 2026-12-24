import type { AgentWorkPort } from "../state/agent-work.js";
import type { DockerPort } from "../state/docker.js";
import type { HealthPort } from "../state/health.js";
import type { RunsPort } from "../state/runs.js";
import type { DecisionOutcome, IdentityState, PositionDecision } from "../state/decision.js";
import type { DevelopersPort } from "../state/developers.js";
import type { GitHubAppPort } from "../state/github-app.js";
import type { PackageRegistryPort } from "../state/package-registries.js";
import type { ProjectSettingsPort } from "../state/project-settings.js";
import type { ProjectSetupPort } from "../state/project-setup.js";
import type { RequestsPort } from "../state/requests.js";
import type { RunEnvironmentPort } from "../state/run-environment.js";
import type { SlackPort } from "../state/slack.js";
import type { TeamPort } from "../state/team.js";
import type { WorkflowPort } from "../state/workflow.js";
import type { TeamsProjectSnapshot, TeamsSnapshot } from "../state/teams-snapshot.js";

/** What a transport tells the dashboard. A transport always starts with
    `connecting`, then sends one `snapshot`, then any number of incremental
    events. A later `snapshot` replaces everything (for example after a
    reconnect). */
export type TeamsTransportEvent =
  | Readonly<{ kind: "connecting" }>
  | Readonly<{ kind: "snapshot"; snapshot: TeamsSnapshot }>
  /** Replaces one Project's whole snapshot, or adds it when unknown. */
  | Readonly<{ kind: "projectChanged"; observedAtEpochMs: number; project: TeamsProjectSnapshot }>
  | Readonly<{ kind: "projectRemoved"; observedAtEpochMs: number; projectId: string }>
  /** Who this connection is, as the server reports it after sign-in. */
  | Readonly<{ kind: "identity"; identity: IdentityState }>
  /** The transport lost its source. The last snapshot stays on screen marked
      stale; `retrying` says whether the transport will try again by itself. */
  | Readonly<{ kind: "unavailable"; message: string; retrying: boolean }>;

export type TeamsTransportListener = (event: TeamsTransportEvent) => void;

/** The single seam between the dashboard and its data. The fixture transport
    implements it today; a daemon transport (authenticated access-plane
    connection) implements it later without touching state or views.

    Contract:
    - `subscribe` starts delivery to the listener and returns an unsubscribe
      function. Events are delivered asynchronously, never during `subscribe`.
    - A transport may be subscribed to more than once; each subscriber gets its
      own `connecting` → `snapshot` sequence.
    - After unsubscribe, no further events reach that listener.
    - Reading never changes anything. The one exception is `decide`, which
      a transport offers only when it can send a hand-given Playbook
      decision, and which sends only for a connection the server reported
      as full scope. `setup` ("Add project") is the other: it too sends
      only for a full-scope connection, and the daemon refuses it for any
      other. `team` reads for the agent, member and runtime pages; its three agent writes,
      `settings` and `developers` send on the same terms. So do the writes of
      `github`, whose status anyone reads, and the save of
      `runEnvironment`, the two writes of `work` and the three of
      `workflow`, `slack` and `requests`, which anyone reads. `docker` is
      read and written on a full-scope connection only. */
export interface TeamsTransport {
  subscribe(listener: TeamsTransportListener): () => void;
  decide?(decision: PositionDecision): Promise<DecisionOutcome>;
  setup?: ProjectSetupPort;
  settings?: ProjectSettingsPort;
  developers?: DevelopersPort;
  runEnvironment?: RunEnvironmentPort;
  registries?: PackageRegistryPort;
  runs?: RunsPort;
  health?: HealthPort;
  docker?: DockerPort;
  work?: AgentWorkPort;
  team?: TeamPort;
  github?: GitHubAppPort;
  workflow?: WorkflowPort;
  slack?: SlackPort;
  requests?: RequestsPort;
}
