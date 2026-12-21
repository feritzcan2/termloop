import { TermLoopControlError, type AccessDeviceScope, type ProjectionTopic } from "@termloop/contract/current";
import { AccessFailure, type ControlConnection } from "../../access/access-connection.js";
import type { TeamsTransport, TeamsTransportEvent, TeamsTransportListener } from "../teams-transport.js";
import { isDashboardMethod, loadDaemonSnapshot, type DashboardReads } from "./daemon-snapshot.js";

/** The topics whose `projection.invalidated` events can change what the
    dashboard shows. */
export const DASHBOARD_TOPICS: readonly ProjectionTopic[] = ["project", "task", "taskSource", "playbook", "gitHost"];

export type DaemonTransportOptions = Readonly<{
  /** Opens one authenticated `/control` connection (pairing already done). */
  connect: () => Promise<ControlConnection>;
  /** Each successful sign-in, with the scope the server reported. */
  onAuthenticated?: (scope: AccessDeviceScope) => void;
  /** A failure a person must resolve (revoked device, changed server
      identity, version mismatch). The transport stops retrying. */
  onAccessProblem?: (failure: AccessFailure) => void;
  now?: () => number;
  setTimer?: (callback: () => void, delayMs: number) => unknown;
  clearTimer?: (handle: unknown) => void;
  /** In [0, 1); jitters the reconnect delay. */
  random?: () => number;
  initialBackoffMs?: number;
  maxBackoffMs?: number;
  /** Coalesces bursts of change notifications into one reload. */
  refreshDebounceMs?: number;
  /** A full reload this often even while notifications flow, to converge
      after anything a notification could not express. */
  safetyRefreshMs?: number;
  /** The reload interval when the server refuses the change subscription. */
  pollIntervalMs?: number;
}>;

/** Restricts a connection to the dashboard's read methods at run time too. */
function dashboardReads(connection: ControlConnection): DashboardReads {
  return {
    call: (method, params) => isDashboardMethod(method)
      ? connection.call(method, params)
      : Promise.reject(new Error(`the dashboard does not send ${String(method)}`)),
  };
}

function subscriptionRefused(error: unknown): boolean {
  return error instanceof TermLoopControlError && (error.code === "capabilityDenied" || error.code === "methodNotFound");
}

type ResolvedOptions = Required<Omit<DaemonTransportOptions, "onAuthenticated" | "onAccessProblem">> & Readonly<{
  onAuthenticated: DaemonTransportOptions["onAuthenticated"] | undefined;
  onAccessProblem: DaemonTransportOptions["onAccessProblem"] | undefined;
}>;

class DaemonSession {
  #active = true;
  #connection: ControlConnection | null = null;
  #attempt = 0;
  #retryTimer: unknown = null;
  #refreshTimer: unknown = null;
  #loading = false;
  #again = false;
  #subscribedKey: string | null = null;
  #subscriptionRefused = false;

  constructor(
    private readonly options: ResolvedOptions,
    private readonly listener: TeamsTransportListener,
  ) {
    this.#later(0, () => {
      this.#emit({ kind: "connecting" });
      this.#connect();
    });
  }

  stop(): void {
    this.#active = false;
    this.#clearTimers();
    const connection = this.#connection;
    this.#connection = null;
    connection?.close();
  }

  #emit(event: TeamsTransportEvent): void {
    if (this.#active) this.listener(event);
  }

  #later(delayMs: number, run: () => void): unknown {
    return this.options.setTimer(() => { if (this.#active) run(); }, delayMs);
  }

  #clearTimers(): void {
    for (const timer of [this.#retryTimer, this.#refreshTimer]) if (timer !== null) this.options.clearTimer(timer);
    this.#retryTimer = null;
    this.#refreshTimer = null;
  }

  #connect(): void {
    this.#retryTimer = null;
    this.options.connect().then((connection) => {
      if (!this.#active) { connection.close(); return; }
      this.#connection = connection;
      this.#subscribedKey = null;
      this.#subscriptionRefused = false;
      this.options.onAuthenticated?.(connection.scope);
      connection.onClose(() => {
        if (this.#connection === connection) this.#lost("Lost the connection to the TermLoop server.");
      });
      connection.onInvalidation((payload) => {
        if (this.#connection === connection && payload.topics.some((topic) => DASHBOARD_TOPICS.includes(topic))) this.#scheduleRefresh(this.options.refreshDebounceMs);
      });
      this.#subscribe(connection, []).then(() => this.#refresh(), (error: unknown) => {
        if (this.#connection === connection) this.#lost(this.#describe(error));
      });
    }, (error: unknown) => {
      if (!this.#active) return;
      if (error instanceof AccessFailure && !error.retryable) {
        this.#emit({ kind: "unavailable", message: error.message, retrying: false });
        this.#active = false;
        this.#clearTimers();
        this.options.onAccessProblem?.(error);
        return;
      }
      this.#lost(error instanceof AccessFailure ? error.message : "Can't reach the TermLoop server.");
    });
  }

  /** Subscribes for change notifications on this connection; a server that
      refuses leaves the session on interval polling. Scoped Task events only
      reach a subscription that names their Project, so the subscription is
      renewed whenever the set of Projects changes. */
  async #subscribe(connection: ControlConnection, projectIds: readonly string[]): Promise<void> {
    if (this.#subscriptionRefused) return;
    const key = projectIds.join("\n");
    try {
      await connection.call("control.subscribe", {
        topics: [...DASHBOARD_TOPICS],
        ...(projectIds.length ? { projectIds: [...projectIds] } : {}),
      });
      this.#subscribedKey = key;
    } catch (error) {
      if (!subscriptionRefused(error)) throw error;
      this.#subscriptionRefused = true;
    }
  }

  #scheduleRefresh(delayMs: number): void {
    if (this.#refreshTimer !== null) this.options.clearTimer(this.#refreshTimer);
    this.#refreshTimer = this.#later(delayMs, () => {
      this.#refreshTimer = null;
      this.#refresh();
    });
  }

  #refresh(): void {
    const connection = this.#connection;
    if (!connection) return;
    if (this.#loading) { this.#again = true; return; }
    this.#loading = true;
    if (this.#refreshTimer !== null) { this.options.clearTimer(this.#refreshTimer); this.#refreshTimer = null; }
    loadDaemonSnapshot(dashboardReads(connection), this.options.now).then(async (snapshot) => {
      if (this.#connection !== connection) return;
      this.#attempt = 0;
      this.#emit({ kind: "snapshot", snapshot });
      const projectIds = snapshot.projects.map((value) => value.project.id).sort();
      if (!this.#subscriptionRefused && projectIds.join("\n") !== this.#subscribedKey) {
        await this.#subscribe(connection, projectIds);
        // Reload once under the renewed subscription so nothing that changed
        // between the load and the renewal is missed.
        this.#again = true;
      }
    }).catch((error: unknown) => {
      if (this.#connection === connection) this.#lost(this.#describe(error));
    }).finally(() => {
      this.#loading = false;
      if (!this.#active || this.#connection !== connection) return;
      if (this.#again) {
        this.#again = false;
        this.#scheduleRefresh(this.options.refreshDebounceMs);
      } else {
        this.#scheduleRefresh(this.#subscriptionRefused ? this.options.pollIntervalMs : this.options.safetyRefreshMs);
      }
    });
  }

  #describe(error: unknown): string {
    if (error instanceof TermLoopControlError && (error.code === "serviceBusy" || error.code === undefined)) {
      return "The TermLoop server stopped answering.";
    }
    return "Couldn't read the dashboard from the TermLoop server.";
  }

  #lost(message: string): void {
    const connection = this.#connection;
    this.#connection = null;
    this.#loading = false;
    this.#again = false;
    this.#clearTimers();
    connection?.close();
    this.#emit({ kind: "unavailable", message, retrying: true });
    const { initialBackoffMs, maxBackoffMs, random } = this.options;
    const ceiling = Math.min(maxBackoffMs, initialBackoffMs * 2 ** Math.min(this.#attempt, 16));
    this.#attempt += 1;
    const delay = Math.round(ceiling / 2 + random() * (ceiling / 2));
    this.#retryTimer = this.#later(delay, () => this.#connect());
  }
}

/** The daemon-fed transport: signs in over the access plane, assembles the
    snapshot from read methods, keeps it fresh from the control channel's
    `projection.invalidated` notifications (debounced full reloads, plus a
    slow safety reload; interval polling if the subscription is refused),
    and reconnects with jittered exponential backoff. It never sends a
    command that changes anything. Each subscriber gets its own connection. */
export function createDaemonTransport(options: DaemonTransportOptions): TeamsTransport {
  const resolved: ResolvedOptions = {
    connect: options.connect,
    onAuthenticated: options.onAuthenticated,
    onAccessProblem: options.onAccessProblem,
    now: options.now ?? Date.now,
    setTimer: options.setTimer ?? ((callback: () => void, delayMs: number) => setTimeout(callback, delayMs)),
    clearTimer: options.clearTimer ?? ((handle: unknown) => clearTimeout(handle as ReturnType<typeof setTimeout>)),
    random: options.random ?? Math.random,
    initialBackoffMs: options.initialBackoffMs ?? 1_000,
    maxBackoffMs: options.maxBackoffMs ?? 30_000,
    refreshDebounceMs: options.refreshDebounceMs ?? 250,
    safetyRefreshMs: options.safetyRefreshMs ?? 60_000,
    pollIntervalMs: options.pollIntervalMs ?? 15_000,
  };
  return {
    subscribe(listener) {
      const session = new DaemonSession(resolved, listener);
      return () => session.stop();
    },
  };
}
