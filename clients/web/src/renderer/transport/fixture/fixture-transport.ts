import type { PlaybookActionRunDto, PlaybookDto, PlaybookStepTrialDto } from "@termloop/contract/current";
import type { DecisionOutcome, PositionDecision } from "../../state/decision.js";
import type { TeamsSnapshot } from "../../state/teams-snapshot.js";
import type { TeamsTransport, TeamsTransportListener } from "../teams-transport.js";
import { fixtureAgentSetup, type FixturePrograms } from "./fixture-agent-setup.js";
import { fixtureAgentWork } from "./fixture-agent-work.js";
import { applyFixtureDecision } from "./fixture-decide.js";
import { setDeveloperContact, switchDeveloper } from "./fixture-developers.js";
import { fixtureGitHubApp, type FixtureGitHub } from "./fixture-github.js";
import { fixtureRequestFlows, fixtureRequestsPort } from "./fixture-requests.js";
import { fixtureCapacity, fixtureDocker, type FixtureDocker } from "./fixture-docker.js";
import { fixtureHealthPort, type FixtureHealth } from "./fixture-health.js";
import { fixtureRunsPort } from "./fixture-runs.js";
import { fixturePackageRegistries, type FixtureRegistries } from "./fixture-package-registries.js";
import { fixtureRunEnvironment } from "./fixture-run-environment.js";
import { fixtureProjectSetup } from "./fixture-setup.js";
import { FIXTURE_SLACK, fixtureSlack } from "./fixture-slack.js";
import { fixtureTeam, fixtureTeamAgents } from "./fixture-team.js";
import { fixtureWorkflow, type FixtureWorkflowOptions } from "./fixture-workflow.js";
import type { DevelopersPort } from "../../state/developers.js";
import type { ProjectSettingsPort } from "../../state/project-settings.js";
import type { TeamsProjectSnapshot } from "../../state/teams-snapshot.js";
import { projectChanges } from "../../model/change-model.js";
import { waitsForStep } from "../../model/step-trials.js";
import { demoAdvance, demoSnapshot, emptySnapshot, FIXTURE_ADMIN } from "./fixture-data.js";

/** Which canned situation the fixture plays, chosen with `?fixture=` when
    opening the bundle locally:
    - `demo` (default): realistic data, plus one scripted update.
    - `empty`: a server with no Projects.
    - `error`: the source fails before any snapshot.
    - `stale`: data arrives, then the source drops (stale banner).
    - `loading`: never delivers a snapshot.
    - `admin`: the demo data, signed in as a full-scope device that can
      decide by hand, add Projects, change settings, turn developers on and off, and ask the assistant; all apply in memory.
    - `viewer`: the demo data, signed in as a read-only device.
    - `new`: a server without Projects, for an admin to set up.
    - `newViewer`: the same for a read-only device. */
export type FixtureScenario = "demo" | "empty" | "error" | "stale" | "loading" | "admin" | "viewer" | "new" | "newViewer";

const SCENARIOS: readonly FixtureScenario[] = ["empty", "error", "stale", "loading", "admin", "viewer", "new", "newViewer"];

export function parseFixtureScenario(value: string | null): FixtureScenario {
  return SCENARIOS.find((scenario) => scenario === value) ?? "demo";
}

const VIEWER = { kind: "device", deviceId: "c".repeat(32), deviceName: "Persistent laptop" } as const;

export type FixtureTransportOptions = Readonly<{
  scenario?: FixtureScenario;
  health?: FixtureHealth;
  docker?: FixtureDocker;
  programs?: FixturePrograms;
  github?: FixtureGitHub;
  registries?: FixtureRegistries;
  /** Slack no longer takes the stored keys. */
  slackRefuses?: boolean;
  /** Injected clock and timers so tests run instantly and deterministically. */
  now?: () => number;
  setTimer?: (callback: () => void, delayMs: number) => unknown;
  clearTimer?: (handle: unknown) => void;
  /** Delay before the first snapshot, to make the loading state visible. */
  latencyMs?: number;
  /** How long the fixture's assistant works on a message. */
  answerAfterMs?: number;
  /** Delay before the scripted demo update; null disables it. */
  advanceAfterMs?: number | null;
}>;

/** An in-memory transport that plays fixture data through the same
    `TeamsTransport` seam the daemon transport will implement. */
export function createFixtureTransport(options: FixtureTransportOptions = {}): TeamsTransport {
  const scenario = options.scenario ?? "demo";
  const admin = scenario === "admin" || scenario === "new";
  const viewer = scenario === "viewer" || scenario === "newViewer";
  const now = options.now ?? Date.now;
  const setTimer = options.setTimer ?? ((callback: () => void, delayMs: number) => setTimeout(callback, delayMs));
  const clearTimer = options.clearTimer ?? ((handle: unknown) => clearTimeout(handle as ReturnType<typeof setTimeout>));
  const latencyMs = options.latencyMs ?? 350;
  const advanceAfterMs = options.advanceAfterMs === undefined ? 20_000 : options.advanceAfterMs;

  const listeners = new Set<TeamsTransportListener>();
  let current: TeamsSnapshot | null = null;

  const decide = async (decision: PositionDecision): Promise<DecisionOutcome> => {
    const project = current?.projects.find((value) => value.project.id === decision.projectId);
    if (!current || !project) return { kind: "disconnected", message: "Not connected to the TermLoop server. Nothing was changed." };
    const at = now();
    const result = applyFixtureDecision(project, decision, FIXTURE_ADMIN, at);
    if (result.outcome.kind === "recorded") {
      current = { ...current, projects: current.projects.map((value) => value === project ? result.project : value) };
      for (const listener of listeners) listener({ kind: "projectChanged", observedAtEpochMs: at, project: result.project });
    }
    return result.outcome;
  };

  const putProject = (project: TeamsProjectSnapshot) => {
    if (!current) return;
    const at = now();
    const known = current.projects.some((value) => value.project.id === project.project.id);
    current = { ...current, projects: known ? current.projects.map((value) => value.project.id === project.project.id ? project : value) : [...current.projects, project] };
    for (const listener of listeners) listener({ kind: "projectChanged", observedAtEpochMs: at, project });
  };
  const registries = fixturePackageRegistries(now, options.registries);
  const github = fixtureGitHubApp(admin, options.github);
  const agentSetup = fixtureAgentSetup({ admin: admin, now, programs: options.programs });
  const setup = fixtureProjectSetup(putProject, now, github, agentSetup.agents, (options.github ?? "connected") === "connected");
  const playbookOf = (projectId: string) => current?.projects.find((value) => value.project.id === projectId)?.playbook ?? null;
  /** The Playbook as saved: the next revision, listed at once. */
  const putPlaybook = (edited: PlaybookDto) => {
    if (!current) return;
    const at = now();
    const playbook = { ...edited, revision: edited.revision + 1, updatedAtEpochMs: at };
    const projects = current.projects.map((value) => value.project.id === playbook.projectId ? { ...value, playbook } : value);
    const { agents, revision } = current.teamAgents ?? { agents: [], revision: 1 };
    // The agents list the steps that name them, so both change at once.
    current = { ...current, observedAtEpochMs: at, projects, teamAgents: fixtureTeamAgents(projects, agents, revision) };
    for (const listener of listeners) listener({ kind: "snapshot", snapshot: current });
  };
  const putAgents: FixtureWorkflowOptions["putAgents"] = (changed) => {
    if (!current) return;
    const known = current.teamAgents?.agents ?? [];
    const agents = [...known.map((agent) => ({ ...agent, ...changed.find((value) => value.id === agent.id) })), ...changed.filter((value) => !known.some((agent) => agent.id === value.id)).map((agent) => ({ ...agent, builtIn: false }))];
    current = { ...current, teamAgents: fixtureTeamAgents(current.projects, agents, (current.teamAgents?.revision ?? 0) + 1) };
  };
  const settings: ProjectSettingsPort = {
    setPublishResults: async (projectId, sourceId, publish) => {
      const project = current?.projects.find((value) => value.project.id === projectId);
      if (!project?.pullRequestSources.some((source) => source.id === sourceId)) return { ok: false, message: "The server no longer has this pull-request source." };
      putProject({ ...project, pullRequestSources: project.pullRequestSources.map((source) => source.id === sourceId ? { ...source, publishVerdicts: publish, generation: source.generation + 1 } : source) });
      return { ok: true, value: null };
    },
  };

  const developers: DevelopersPort = {
    setEnabled: async (projectId, login, enabled) => {
      await new Promise((resolve) => setTimer(() => resolve(null), latencyMs));
      const project = current?.projects.find((value) => value.project.id === projectId);
      const next = project && switchDeveloper(project, login, enabled);
      if (!next?.developers) return { ok: false, message: "The server does not know this developer any more." };
      putProject(next);
      return { ok: true, value: next.developers };
    },
    setContact: async (projectId, login, service, name) => {
      await new Promise((resolve) => setTimer(() => resolve(null), latencyMs));
      const project = current?.projects.find((value) => value.project.id === projectId);
      const next = project && setDeveloperContact(project, login, service, name);
      if (!next?.developers) return { ok: false, message: "The server does not know this developer any more." };
      putProject(next);
      return { ok: true, value: next.developers };
    },
  };

  const team = fixtureTeam({
    admin: admin,
    now,
    agentSetup,
    checkAgain: (projectId, taskId, milestoneId) => {
      const project = current?.projects.find((value) => value.project.id === projectId);
      const routineId = project?.playbook?.milestones.find((step) => step.id === milestoneId)?.routineId;
      if (!project?.runtime || !routineId) return;
      const { runtime } = project;
      putProject({ ...project, runtime: {
        ...runtime,
        processingTaskIds: [...new Set([...runtime.processingTaskIds, taskId])],
        evaluations: [...runtime.evaluations.filter((value) => value.taskId !== taskId || value.routineId !== routineId), { routineId, taskId, mode: "freshEvaluator", sessionId: null, sourceSessionId: null, reason: null }],
      } });
    },
    tryStep: (projectId, taskId, milestoneId) => {
      const start = current?.projects.find((value) => value.project.id === projectId);
      const task = start?.tasks.find((value) => value.id === taskId);
      if (!start?.runtime || !task) return;
      const id = `trial-${now()}`;
      const counts = projectChanges(start).some((change) => change.taskId === taskId && waitsForStep(change, milestoneId));
      const put = (trial: PlaybookStepTrialDto) => {
        const project = current?.projects.find((value) => value.project.id === projectId);
        if (project?.runtime) putProject({ ...project, runtime: { ...project.runtime, stepTrials: [trial, ...(project.runtime.stepTrials ?? []).filter((value) => value.id !== id)] } });
      };
      const trial = { id, milestoneId, taskId, taskTitle: task.title, outcome: "inProgress", startedAtEpochMs: now(), hasRun: false, ...(counts ? { first: true } : {}) } as const;
      put(trial);
      setTimer(() => put({ ...trial, outcome: "blocked", finishedAtEpochMs: now(), evidence: "The change has no test for an expired session." }), latencyMs + 3_000);
    },
    tryAction: (projectId, taskId, milestoneId, answer, kind) => {
      const step = playbookOf(projectId)?.milestones.find((value) => value.id === milestoneId);
      const name = (answer === "yes" ? step?.onYesActions : step?.onNoActions)?.find((value) => value.kind === kind)?.name;
      const id = `act-trial-${now()}`;
      const put = (trial: PlaybookActionRunDto) => {
        const project = current?.projects.find((value) => value.project.id === projectId);
        if (project?.runtime) putProject({ ...project, runtime: { ...project.runtime, actionTrials: [trial, ...(project.runtime.actionTrials ?? []).filter((value) => value.id !== id)] } });
      };
      if (!step) return;
      const trial: PlaybookActionRunDto = { id, taskId, milestoneId, milestoneTitle: step.title, kind, answer, headCommit: "a".repeat(40), state: "running", createdAtEpochMs: now(), ...(name ? { name } : {}) };
      put(trial);
      setTimer(() => put({ ...trial, state: "done", finishedAtEpochMs: now(), message: "Did what it was told." }), latencyMs + 3_000);
    },
    setStepTrial: (projectId, milestoneId, action, on) => {
      const project = current?.projects.find((value) => value.project.id === projectId);
      if (!project?.playbook) return;
      const milestones = project.playbook.milestones.map((step) => step.id !== milestoneId ? step : { ...step, trials: (step.trials ?? []).map((row) => row.answer !== action?.answer || row.kind !== action?.kind ? row : { ...action ?? {}, state: on ? "open" as const : "off" as const }) });
      putProject({ ...project, playbook: { ...project.playbook, milestones } });
    },
    actAgain: (projectId, runId) => {
      const project = current?.projects.find((value) => value.project.id === projectId);
      if (!project?.runtime?.actionRuns) return;
      const actionRuns = project.runtime.actionRuns.map((run) => {
        if (run.id !== runId) return run;
        const { reason: _reason, message: _message, finishedAtEpochMs: _finished, ...rest } = run;
        return { ...rest, state: "waiting" as const };
      });
      putProject({ ...project, runtime: { ...project.runtime, actionRuns } });
    },
  });

  const flows = fixtureRequestFlows();
  const work = fixtureAgentWork(admin, (id) => current?.teamAgents?.agents.find((agent) => agent.id === id)?.name ?? "Agent");

  return {
    ...(admin ? { decide, setup, settings, developers, registries } : {}),
    ...(admin || viewer ? { team, github, runEnvironment: fixtureRunEnvironment(admin, undefined, fixtureCapacity(options.docker ?? "ok", now()).runtime, registries.givenAt), runs: fixtureRunsPort(admin, now, work.all, scenario === "new" || scenario === "newViewer"), health: fixtureHealthPort(options.health ?? "steady", now), docker: fixtureDocker(options.docker ?? "ok", now, options.answerAfterMs), work, slack: fixtureSlack(admin, now, options.slackRefuses ? { ...FIXTURE_SLACK, state: "disconnected", reason: "tokenRejected" } : undefined), requests: fixtureRequestsPort(admin, now, flows), workflow: fixtureWorkflow({ flows, admin: admin, actor: FIXTURE_ADMIN, playbookOf, putPlaybook, putAgents, now, ...(options.answerAfterMs === undefined ? {} : { answerAfterMs: options.answerAfterMs }) }) } : {}),
    subscribe(listener: TeamsTransportListener) {
      let active = true;
      listeners.add(listener);
      const timers: unknown[] = [];
      const later = (delayMs: number, run: () => void) => {
        timers.push(setTimer(() => { if (active) run(); }, delayMs));
      };
      later(0, () => listener({ kind: "connecting" }));
      switch (scenario) {
        case "loading":
          break;
        case "error":
          later(latencyMs, () => listener({ kind: "unavailable", message: "The fixture source refused the connection.", retrying: true }));
          break;
        case "empty":
          later(latencyMs, () => listener({ kind: "snapshot", snapshot: emptySnapshot(now()) }));
          break;
        case "stale":
          later(latencyMs, () => listener({ kind: "snapshot", snapshot: demoSnapshot(now()) }));
          later(latencyMs * 2, () => listener({ kind: "unavailable", message: "Lost the connection to the server.", retrying: true }));
          break;
        case "admin":
        case "viewer":
        case "new":
        case "newViewer": {
          const device = admin ? FIXTURE_ADMIN : VIEWER;
          later(latencyMs, () => {
            listener({ kind: "identity", identity: { kind: "reported", identity: { origin: "device", scope: admin ? "full" : "readOnly", device: { deviceId: device.deviceId, deviceName: device.deviceName } } } });
            current = scenario === "admin" || scenario === "viewer" ? demoSnapshot(now()) : emptySnapshot(now());
            listener({ kind: "snapshot", snapshot: current });
          });
          break;
        }
        case "demo": {
          const startedAt = now();
          later(latencyMs, () => listener({ kind: "snapshot", snapshot: demoSnapshot(startedAt) }));
          if (advanceAfterMs !== null) {
            later(latencyMs + advanceAfterMs, () => {
              const at = now();
              listener({ kind: "projectChanged", observedAtEpochMs: at, project: demoAdvance(at, startedAt) });
            });
          }
          break;
        }
      }
      return () => {
        active = false;
        listeners.delete(listener);
        for (const timer of timers) clearTimer(timer);
      };
    },
  };
}
