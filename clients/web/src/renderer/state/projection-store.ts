import type { TeamsTransport, TeamsTransportEvent } from "../transport/teams-transport.js";
import type { TeamsSnapshot } from "./teams-snapshot.js";

export type ConnectionPhase = "connecting" | "live" | "unavailable";

export type ProjectionState = Readonly<{
  phase: ConnectionPhase;
  /** The latest snapshot; kept while unavailable so the screen goes stale
      instead of blank. */
  snapshot: TeamsSnapshot | null;
  message: string | null;
  retrying: boolean;
}>;

export const INITIAL_PROJECTION: ProjectionState = { phase: "connecting", snapshot: null, message: null, retrying: false };

/** Pure reducer from transport events to dashboard state. */
export function reduceProjection(state: ProjectionState, event: TeamsTransportEvent): ProjectionState {
  switch (event.kind) {
    case "connecting":
      return { ...state, phase: "connecting", message: null, retrying: false };
    case "snapshot":
      return { phase: "live", snapshot: event.snapshot, message: null, retrying: false };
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
    default:
      return state;
  }
}

/** Holds the dashboard's projection of one transport. Read-only: it never
    sends anything back. Shaped for React's useSyncExternalStore. */
export class ProjectionStore {
  #state: ProjectionState = INITIAL_PROJECTION;
  readonly #listeners = new Set<() => void>();
  #stop: (() => void) | null = null;

  constructor(private readonly transport: TeamsTransport) {}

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
