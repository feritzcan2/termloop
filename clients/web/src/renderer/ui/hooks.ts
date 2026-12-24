import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore, type RefObject } from "react";
import type { AgentWorkPort } from "../state/agent-work.js";
import type { DockerPort } from "../state/docker.js";
import type { HealthPort } from "../state/health.js";
import type { RunsPort } from "../state/runs.js";
import type { DecisionOutcome, PositionDecision } from "../state/decision.js";
import type { GitHubAppPort } from "../state/github-app.js";
import type { ProjectionState } from "../state/projection-store.js";
import type { PackageRegistryPort } from "../state/package-registries.js";
import type { ProjectSettingsPort } from "../state/project-settings.js";
import type { DevelopersPort } from "../state/developers.js";
import type { ProjectSetupPort } from "../state/project-setup.js";
import type { RequestsPort } from "../state/requests.js";
import type { RunEnvironmentPort } from "../state/run-environment.js";
import type { SlackPort } from "../state/slack.js";
import type { TeamPort } from "../state/team.js";
import type { WorkflowPort } from "../state/workflow.js";
import { chosenProject, homeRoute, keepProject, readProject, rememberedProject, routeProject } from "../state/project-choice.js";
import { parseRoute, routeHref, type Route } from "../state/route.js";
import type { TeamsSnapshot } from "../state/teams-snapshot.js";

/** What the views need from the projection: the store shape, not the store
    class, so tests can hand in a fixed state. */
export type ProjectionSource = Readonly<{
  getState(): ProjectionState;
  subscribe(listener: () => void): () => void;
  /** Sends a hand-given Playbook decision; absent when the source cannot. */
  decide?: ((decision: PositionDecision) => Promise<DecisionOutcome>) | undefined;
  /** Adds Projects ("Add project"); absent when the source cannot. */
  setup?: ProjectSetupPort | undefined;
  /** Changes Project settings; absent when the source cannot. */
  settings?: ProjectSettingsPort | undefined;
  /** Turns developers on and off; absent when the source cannot. */
  developers?: DevelopersPort | undefined;
  /** Reads and changes run environments; absent when the source cannot. */
  runEnvironment?: RunEnvironmentPort | undefined;
  registries?: PackageRegistryPort | undefined;
  /** Lists every agent's runs; absent when the source cannot. */
  runs?: RunsPort | undefined;
  /** Reads what the server uses; absent when the source cannot. */
  health?: HealthPort | undefined;
  /** Reads whether the container engine is big enough, and asks the agent that explains it; absent when the source cannot. */
  docker?: DockerPort | undefined;
  /** Asks agents for work; absent when the source cannot. */
  work?: AgentWorkPort | undefined;
  /** Reads and edits for the agent, member and runtime pages; absent when the source cannot. */
  team?: TeamPort | undefined;
  /** Reads and changes the server's GitHub App; absent when the source cannot. */
  github?: GitHubAppPort | undefined;
  /** Reads Checks and saves workflows; absent when the source cannot. */
  workflow?: WorkflowPort | undefined;
  /** Reads and changes the Slack connection; absent when the source cannot. */
  slack?: SlackPort | undefined;
  /** Reads and decides requests from Slack; absent when the source cannot. */
  requests?: RequestsPort | undefined;
}>;

export function useProjection(source: ProjectionSource): ProjectionState {
  return useSyncExternalStore(source.subscribe, source.getState, source.getState);
}

function subscribeHash(listener: () => void): () => void {
  window.addEventListener("hashchange", listener);
  return () => window.removeEventListener("hashchange", listener);
}

function currentHash(): string {
  return window.location.hash;
}

export function useRoute(): Route {
  const hash = useSyncExternalStore(subscribeHash, currentHash, () => "");
  return parseRoute(hash);
}

/** The chosen Project, or null for all. The one last looked at opens when the
    dashboard was opened without a Project in its address. */
export function useProjectChoice(route: Route, snapshot: TeamsSnapshot | null): string | null {
  const [remembered, setRemembered] = useState(readProject);
  const opening = useRef(true);
  const known = useMemo(() => snapshot?.projects.map(({ project }) => project.id) ?? null, [snapshot]);
  useLayoutEffect(() => {
    if (!known) return;
    const start = opening.current && route.view === "overview" ? rememberedProject(remembered, known) : null;
    opening.current = false;
    if (start !== null) {
      // Not a step of its own: going back leaves the dashboard.
      window.history.replaceState(null, "", routeHref(homeRoute(start)));
      window.dispatchEvent(new HashChangeEvent("hashchange"));
      return;
    }
    const named = routeProject(route);
    const next = route.view === "overview" ? null : named !== null && known.includes(named) ? named : remembered;
    if (next === remembered) return;
    setRemembered(next);
    keepProject(next);
  }, [known, route, remembered]);
  return chosenProject(route, remembered, known);
}

/** Closes what is open once a press or the focus goes elsewhere. */
export function useCloseOutside(root: RefObject<HTMLElement | null>, open: boolean, close: () => void): void {
  const latest = useRef(close);
  latest.current = close;
  useEffect(() => {
    if (!open) return;
    const away = (event: Event) => { if (event.target instanceof Node && !root.current?.contains(event.target)) latest.current(); };
    document.addEventListener("pointerdown", away);
    document.addEventListener("focusin", away);
    return () => {
      document.removeEventListener("pointerdown", away);
      document.removeEventListener("focusin", away);
    };
  }, [root, open]);
}

/** Whether a media query matches now. */
export function useMediaQuery(query: string): boolean {
  const subscribe = useCallback((listener: () => void) => {
    const list = window.matchMedia?.(query);
    list?.addEventListener("change", listener);
    return () => list?.removeEventListener("change", listener);
  }, [query]);
  return useSyncExternalStore(subscribe, () => window.matchMedia?.(query).matches ?? false, () => false);
}

/** The dashboard clock, ticking often enough for minute-resolution ages. */
export function useNow(intervalMs = 15_000): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), intervalMs);
    return () => clearInterval(timer);
  }, [intervalMs]);
  return now;
}
