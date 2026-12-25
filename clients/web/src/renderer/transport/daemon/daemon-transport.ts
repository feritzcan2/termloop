import { TermLoopControlError, type AccessDeviceScope, type ProjectionTopic } from "@termloop/contract/current";
import { AccessFailure, type ControlConnection } from "../../access/access-connection.js";
import { cleanLine } from "../../model/untrusted.js";
import {
  normalizeReason,
  passedMilestoneCount,
  reasonProblem,
  type ConnectionIdentity,
  type DecisionOutcome,
  type PositionDecision,
} from "../../state/decision.js";
import type { TeamsTransport, TeamsTransportEvent, TeamsTransportListener } from "../teams-transport.js";
import { isDashboardMethod, loadDaemonSnapshot, type DashboardReads } from "./daemon-snapshot.js";
import { dashboardWrites, WriteRefused, writeAllowed } from "./dashboard-writes.js";
import { daemonDevelopers } from "./developers.js";
import { daemonAgentWork } from "./agent-work.js";
import { daemonDocker } from "./docker.js";
import { daemonHealth } from "./health.js";
import { daemonRuns } from "./runs.js";
import { daemonGitHubApp } from "./github-app.js";
import { daemonProjectSettings } from "./project-settings.js";
import { daemonPackageRegistries } from "./package-registries.js";
import { daemonRunEnvironment } from "./run-environment.js";
import { daemonProjectSetup } from "./project-setup.js";
import { daemonRequests } from "./requests.js";
import { daemonSlack } from "./slack.js";
import { daemonTeam } from "./team.js";
import { daemonWorkflow } from "./workflow.js";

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

/** What the server answers, or null from an older daemon without the method
    and from one that refuses it. */
async function answerOrNull<T>(answer: Promise<T>): Promise<T | null> {
  try {
    return await answer;
  } catch (error) {
    if (error instanceof TermLoopControlError && error.code !== undefined && error.code !== "serviceBusy") return null;
    throw error;
  }
}

/** Asks the server who this connection is; null leaves it unreported. */
function readIdentity(connection: ControlConnection): Promise<ConnectionIdentity | null> {
  return answerOrNull(dashboardReads(connection).call("system.connectionIdentity", {}));
}

export const NOT_IN_TEAMS_MODE = "This server is not in Teams mode: its administrator has to start it with TERMLOOP_PRODUCT=teams.";

/** A daemon too old to say what it is counts as a Teams server. */
async function isDesktopServer(connection: ControlConnection): Promise<boolean> {
  return (await answerOrNull(dashboardReads(connection).call("system.version", {})))?.serverMode === "desktop";
}

const NOT_SENT = "Nothing was changed.";

/** What a failed decision means for the person who sent it. */
function decisionFailure(error: unknown): DecisionOutcome {
  if (error instanceof WriteRefused) return { kind: "refused", message: `This device can only view. ${NOT_SENT}` };
  if (error instanceof TermLoopControlError) {
    const detail = cleanLine(error.message, 300);
    if (error.code === "conflict") return { kind: "conflict", message: `The change moved since you looked. ${NOT_SENT} Review it again.` };
    if (error.code === "capabilityDenied") return { kind: "refused", message: `The server does not allow this device to decide. ${NOT_SENT}` };
    if (error.code === undefined || error.code === "serviceBusy") {
      return { kind: "disconnected", message: "The server did not answer. The decision may or may not have been recorded; check the change once it refreshes." };
    }
    return { kind: "refused", message: `The server refused the decision${detail ? `: ${detail}` : ""}. ${NOT_SENT}` };
  }
  return { kind: "disconnected", message: "The decision could not be sent. It may or may not have been recorded; check the change once it refreshes." };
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
  #identity: ConnectionIdentity | null = null;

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
      this.#identity = null;
      this.options.onAuthenticated?.(connection.scope);
      connection.onClose(() => {
        if (this.#connection === connection) this.#lost("Lost the connection to the TermLoop server.");
      });
      connection.onInvalidation((payload) => {
        if (this.#connection === connection && payload.topics.some((topic) => DASHBOARD_TOPICS.includes(topic))) this.#scheduleRefresh(this.options.refreshDebounceMs);
      });
      isDesktopServer(connection).then(async (desktop) => {
        if (this.#connection !== connection) return;
        // Nothing of it is shown. It may be started as a Teams server any time.
        if (desktop) { this.#lost(NOT_IN_TEAMS_MODE); return; }
        const identity = await readIdentity(connection);
        if (this.#connection !== connection) return;
        this.#identity = identity;
        this.#emit({ kind: "identity", identity: identity ? { kind: "reported", identity } : { kind: "unreported" } });
        await this.#subscribe(connection, []);
      }).then(() => this.#refresh(), (error: unknown) => {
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

  /** Sends one hand-given decision on the live connection. It re-reads the
      Task's position first and sends nothing when the pipeline or the Task
      moved since the person looked; the server checks both again. */
  async decide(decision: PositionDecision): Promise<DecisionOutcome> {
    const connection = this.#connection;
    if (!connection) return { kind: "disconnected", message: `Not connected to the TermLoop server. ${NOT_SENT}` };
    if (!writeAllowed("playbook.taskPositionSet", connection.scope, this.#identity)) return decisionFailure(new WriteRefused("playbook.taskPositionSet"));
    const problem = reasonProblem(decision.reason);
    if (problem) return { kind: "refused", message: `${problem} ${NOT_SENT}` };
    try {
      const reads = dashboardReads(connection);
      const [{ playbook }, runtime] = await Promise.all([
        reads.call("playbook.get", { projectId: decision.projectId }),
        reads.call("playbook.runtime", { projectId: decision.projectId }),
      ]);
      const milestoneIds = playbook?.milestones.map((milestone) => milestone.id) ?? [];
      if (
        !playbook
        || playbook.revision !== decision.expectedPlaybookRevision
        || passedMilestoneCount(decision.taskId, milestoneIds, runtime) !== decision.fromPassedMilestoneCount
        || decision.toPassedMilestoneCount < 0
        || decision.toPassedMilestoneCount > milestoneIds.length
      ) {
        this.#scheduleRefresh(0);
        return { kind: "conflict", message: `The change moved since you looked. ${NOT_SENT} Review it again.` };
      }
      await dashboardWrites(connection, this.#identity).call("playbook.taskPositionSet", {
        projectId: decision.projectId,
        taskId: decision.taskId,
        passedMilestoneCount: decision.toPassedMilestoneCount,
        expectedPlaybookRevision: decision.expectedPlaybookRevision,
        expectedRevision: runtime.stateRevision,
        reason: normalizeReason(decision.reason),
      });
      if (this.#connection === connection) this.#scheduleRefresh(0);
      return { kind: "recorded" };
    } catch (error) {
      if (this.#connection === connection) this.#scheduleRefresh(0);
      return decisionFailure(error);
    }
  }

  /** The live connection and what the server said it is, for "Add project". */
  live(): Readonly<{ connection: ControlConnection; identity: ConnectionIdentity | null }> | null {
    return this.#connection ? { connection: this.#connection, identity: this.#identity } : null;
  }

  /** Reloads soon, after a write made elsewhere on this connection. */
  refreshSoon(): void {
    if (this.#connection) this.#scheduleRefresh(0);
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
    and reconnects with jittered exponential backoff. The only commands it
    can send that change anything are a hand-given Playbook decision
    (`decide`), on a connection the server reported as full scope, and
    "Add project" (`setup`), Team agent edits (`team`), turning
    developers on and off (`developers`), the server's GitHub
    App (`github`), the workflow (`workflow`), Docker (`docker`), Slack (`slack`) and
    requests (`requests`) on the same terms. Each subscriber gets its own
    connection; all of these use the newest one. */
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
  const sessions = new Set<DaemonSession>();
  const newest = () => [...sessions].at(-1);
  return {
    setup: daemonProjectSetup(() => newest()?.live() ?? null, () => newest()?.refreshSoon()),
    settings: daemonProjectSettings(() => newest()?.live() ?? null, () => newest()?.refreshSoon()),
    developers: daemonDevelopers(() => newest()?.live() ?? null, () => newest()?.refreshSoon()),
    registries: daemonPackageRegistries(() => newest()?.live() ?? null),
    runEnvironment: daemonRunEnvironment(() => newest()?.live() ?? null),
    runs: daemonRuns(() => newest()?.live() ?? null),
    health: daemonHealth(() => newest()?.live() ?? null),
    docker: daemonDocker(() => newest()?.live() ?? null, () => newest()?.refreshSoon()),
    work: daemonAgentWork(() => newest()?.live() ?? null),
    team: daemonTeam(() => newest()?.live() ?? null),
    github: daemonGitHubApp(() => newest()?.live() ?? null),
    workflow: daemonWorkflow(() => newest()?.live() ?? null, () => newest()?.refreshSoon()),
    slack: daemonSlack(() => newest()?.live() ?? null),
    requests: daemonRequests(() => newest()?.live() ?? null),
    subscribe(listener) {
      const session = new DaemonSession(resolved, listener);
      sessions.add(session);
      return () => {
        sessions.delete(session);
        session.stop();
      };
    },
    decide(decision) {
      const session = [...sessions].at(-1);
      return session
        ? session.decide(decision)
        : Promise.resolve({ kind: "disconnected", message: `Not connected to the TermLoop server. ${NOT_SENT}` });
    },
  };
}
