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
    - The transport is read-only: the dashboard never sends commands. */
export interface TeamsTransport {
  subscribe(listener: TeamsTransportListener): () => void;
}
