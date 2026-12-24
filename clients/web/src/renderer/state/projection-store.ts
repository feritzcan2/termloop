import type { TeamsTransport, TeamsTransportEvent } from "../transport/teams-transport.js";
import type { DecisionOutcome, IdentityState, PositionDecision } from "./decision.js";
import type { GitHubAppPort } from "./github-app.js";
import type { PackageRegistryPort } from "./package-registries.js";
import type { ProjectSettingsPort } from "./project-settings.js";
import type { DevelopersPort } from "./developers.js";
import type { ProjectSetupPort } from "./project-setup.js";
import type { AgentWorkPort } from "./agent-work.js";
import type { DockerPort } from "./docker.js";
import type { HealthPort } from "./health.js";
import type { RunsPort } from "./runs.js";
import type { RequestsPort } from "./requests.js";
import type { RunEnvironmentPort } from "./run-environment.js";
import type { SlackPort } from "./slack.js";
import type { TeamPort } from "./team.js";
import type { WorkflowPort } from "./workflow.js";
import type { TeamsSnapshot } from "./teams-snapshot.js";

export type ConnectionPhase = "connecting" | "live" | "unavailable";

export type ProjectionState = Readonly<{
  phase: ConnectionPhase;
  /** The latest snapshot; kept while unavailable so the screen goes stale
      instead of blank. */
  snapshot: TeamsSnapshot | null;
  message: string | null;
  retrying: boolean;
  /** Who this connection is, as the server last reported it. Kept across a
      reconnect until the next report, so the name does not flicker. */
  identity: IdentityState;
}>;

export const INITIAL_PROJECTION: ProjectionState = { phase: "connecting", snapshot: null, message: null, retrying: false, identity: { kind: "pending" } };

/** Pure reducer from transport events to dashboard state. */
export function reduceProjection(state: ProjectionState, event: TeamsTransportEvent): ProjectionState {
  switch (event.kind) {
    case "connecting":
      return { ...state, phase: "connecting", message: null, retrying: false };
    case "snapshot":
      return { ...state, phase: "live", snapshot: event.snapshot, message: null, retrying: false };
    case "projectChanged": {
      if (!state.snapshot) return state;
      const projects = state.snapshot.projects.some((value) => value.project.id === event.project.project.id)
        ? state.snapshot.projects.map((value) => value.project.id === event.project.project.id ? event.project : value)
        : [...state.snapshot.projects, event.project];
      return { ...state, snapshot: { ...state.snapshot, observedAtEpochMs: event.observedAtEpochMs, projects } };
    }
    case "projectRemoved": {
      if (!state.snapshot) return state;
      return {
        ...state,
        snapshot: {
          ...state.snapshot,
          observedAtEpochMs: event.observedAtEpochMs,
          projects: state.snapshot.projects.filter((value) => value.project.id !== event.projectId),
        },
      };
    }
    case "unavailable":
      return { ...state, phase: "unavailable", message: event.message, retrying: event.retrying };
    case "identity":
      return { ...state, identity: event.identity };
    default:
      return state;
  }
}

/** Holds the dashboard's projection of one transport, shaped for React's
    useSyncExternalStore. It sends nothing itself; `decide` only hands a
    person's decision to the transport, which owns every guard. */
export class ProjectionStore {
  #state: ProjectionState = INITIAL_PROJECTION;
  readonly #listeners = new Set<() => void>();
  #stop: (() => void) | null = null;

  /** Present only when the transport can send decisions at all. */
  readonly decide: ((decision: PositionDecision) => Promise<DecisionOutcome>) | undefined;

  /** Present only when the transport can add Projects at all. */
  readonly setup: ProjectSetupPort | undefined;

  /** Present only when the transport can change Project settings at all. */
  readonly settings: ProjectSettingsPort | undefined;

  /** Present only when the transport can turn developers on and off at all. */
  readonly developers: DevelopersPort | undefined;

  /** Present only when the transport serves run environments. */
  readonly runEnvironment: RunEnvironmentPort | undefined;
  readonly registries: PackageRegistryPort | undefined;

  /** Present only when the transport lists runs. */
  readonly runs: RunsPort | undefined;

  /** Present only when the transport measures its server. */
  readonly health: HealthPort | undefined;
  readonly docker: DockerPort | undefined;

  /** Present only when the transport serves work requests. */
  readonly work: AgentWorkPort | undefined;

  /** Present only when the transport serves the agent, member and runtime pages. */
  readonly team: TeamPort | undefined;

  /** Present only when the transport serves the GitHub page. */
  readonly github: GitHubAppPort | undefined;

  /** Present only when the transport serves the Workflow page. */
  readonly workflow: WorkflowPort | undefined;

  /** Present only when the transport serves the Slack page. */
  readonly slack: SlackPort | undefined;

  /** Present only when the transport serves requests from Slack. */
  readonly requests: RequestsPort | undefined;

  constructor(private readonly transport: TeamsTransport) {
    const decide = transport.decide?.bind(transport);
    this.decide = decide ? (decision) => decide(decision) : undefined;
    this.setup = transport.setup;
    this.settings = transport.settings;
    this.developers = transport.developers;
    this.runEnvironment = transport.runEnvironment;
    this.registries = transport.registries;
    this.runs = transport.runs;
    this.health = transport.health;
    this.docker = transport.docker;
    this.work = transport.work;
    this.team = transport.team;
    this.github = transport.github;
    this.workflow = transport.workflow;
    this.slack = transport.slack;
    this.requests = transport.requests;
  }

  start(): void {
    if (this.#stop) return;
    this.#stop = this.transport.subscribe((event) => {
      const next = reduceProjection(this.#state, event);
      if (next === this.#state) return;
      this.#state = next;
      for (const listener of this.#listeners) listener();
    });
  }

  stop(): void {
    this.#stop?.();
    this.#stop = null;
  }

  readonly getState = (): ProjectionState => this.#state;

  readonly subscribe = (listener: () => void): (() => void) => {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  };
}
