import { useEffect, useMemo, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import type { ContainerCapacityDto, PlaybookStepActionKind } from "@termloop/contract/current";
import { attentionMarks, NO_MARKS, type AttentionNotes } from "../model/attention.js";
import { findChange, overview, projectBoard } from "../model/board-model.js";
import type { ProjectionState } from "../state/projection-store.js";
import { homeRoute, runsRoute } from "../state/project-choice.js";
import { isTeamRoute, routeHref, type Route, type TeamRoute } from "../state/route.js";
import type { TeamsSnapshot } from "../state/teams-snapshot.js";
import type { TerminalViewerPort } from "../terminal-watch.js";
import { AttentionWatch } from "./attention-watch.js";
import { DevelopersView, type DeveloperControls } from "./Developers.js";
import { NewWorkView, type AgentWorkAccess } from "./AgentWork.js";
import { BoardView } from "./Board.js";
import { ChangeDetailView, type DecisionControls } from "./ChangeDetail.js";
import { UnavailableNotice, type AccountInfo } from "./AccountPanel.js";
import { changePathOf } from "../model/change-path.js";
import { flowChanges } from "../model/flow-changes.js";
import { useNow, useProjection, useProjectChoice, useRoute, type ProjectionSource } from "./hooks.js";
import { dockerDown } from "../model/docker-down.js";
import { dockerWarning } from "../model/docker-model.js";
import { DockerView, type DockerAccess } from "./Docker.js";
import { HealthView, type HealthAccess } from "./Health.js";
import { OverviewView } from "./Overview.js";
import { PackagesView } from "./Packages.js";
import { AddProjectView } from "./AddProject.js";
import { PageHead, StatePanel, type Crumb } from "./parts.js";
import type { PendingGitHubReturn } from "../state/github-app.js";
import { GitHubAppView, type GitHubAppAccess } from "./GitHubApp.js";
import type { ProjectSetupPort } from "../state/project-setup.js";
import { ProjectSettingsView, type SettingsControls } from "./ProjectSettings.js";
import { EnvironmentLine, type RunEnvironmentAccess } from "./EnvironmentState.js";
import { RequestPage } from "./Request.js";
import { RequestsView, type RequestsAccess } from "./Requests.js";
import { RunPage } from "./Run.js";
import { MaySeeDocker } from "./WaitRemedyLink.js";
import { RunsView, type RunsAccess } from "./Runs.js";
import { ServerTroubles } from "./ServerTroubles.js";
import { SetUpView } from "./SetUp.js";
import { Shell } from "./Shell.js";
import { SlackView } from "./Slack.js";
import { TeamView } from "./Team.js";
import type { CheckAgain } from "./TryAgain.js";
import type { SetTrial } from "./StepLearning.js";
import type { RunActionTrial, RunStepTrial } from "./RunTrial.js";
import type { TeamAccess } from "./TeamAgent.js";
import { WorkflowView, type WorkflowAccess } from "./Workflow.js";

/** The dashboard. `account` is present for a daemon-fed build (this
    browser's sign-in); the fixture build has none unless its scenario
    reports an identity. `terminals` watches a change's terminals; without
    it the change lists them but offers no viewer. `githubReturn` is what
    GitHub sent this browser back with, if it did. */
export function App(props: { source: ProjectionSource; account?: AccountInfo; terminals?: TerminalViewerPort | null; githubReturn?: PendingGitHubReturn }) {
  const state = useProjection(props.source);
  const route = useRoute();
  const projectId = useProjectChoice(route, state.snapshot);
  const { source, notes } = useAttention(props.source, state, projectId);
  const now = useNow();
  const mainRef = useRef<HTMLElement>(null);
  const routeKey = routeHref(route);
  // Another filter or another change to follow is the same place: its control keeps the focus.
  const placeKey = route.view === "runs" ? route.view : route.view === "workflow" ? workflowPlace(route) : routeKey;
  const firstRoute = useRef(true);

  // Move focus to the content on navigation so keyboard and screen-reader
  // users land on the new view, not at the top of the page.
  useEffect(() => {
    if (firstRoute.current) { firstRoute.current = false; return; }
    mainRef.current?.focus({ preventScroll: false });
  }, [placeKey]);

  // Escape walks back up: a followed change → all, request → requests, change, requests, workflow or settings → board → overview,
  // agent, tools or runtimes → agents, run → runs, a server page → the chosen Project's board.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented) return;
      if (route.view === "teamAgent" || route.view === "teamTools" || route.view === "teamRuntimes") window.location.hash = routeHref({ view: "teamAgents" });
      else if (route.view === "run" || route.view === "newWork") window.location.hash = routeHref(runsRoute(projectId));
      else if (route.view === "addProject" || route.view === "github" || route.view === "slack" || route.view === "packages" || route.view === "health" || route.view === "docker" || route.view === "runs" || isTeamRoute(route)) window.location.hash = routeHref(homeRoute(projectId));
      else if (route.view === "workflow" && route.taskId) window.location.hash = workflowPlace(route);
      else if (route.view === "request") window.location.hash = routeHref({ view: "requests", projectId: route.projectId });
      else if (route.view === "requests" || route.view === "change" || route.view === "projectSettings" || route.view === "developers" || route.view === "workflow") window.location.hash = routeHref(homeRoute(route.projectId));
      else if (route.view === "board") window.location.hash = routeHref({ view: "overview" });
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [route, projectId]);

  const team = teamAccessFor(source, state);
  const [capacity, onCapacity] = useDockerCapacity({ ...team, port: source.docker ?? null }, state.snapshot?.observedAtEpochMs);
  const setup = setupFor(source, state);
  const marks = useMemo(() => team.admin && state.snapshot ? attentionMarks(state.snapshot, notes, capacity?.runtime) : NO_MARKS, [team.admin, state.snapshot, notes, capacity]);
  const docker: DockerAccess = { ...team, port: source.docker ?? null, onCapacity };
  const environment: RunEnvironmentAccess = { ...team, port: source.runEnvironment ?? null, registries: source.registries ?? null };
  return <>
    <a className="skip-link" href="#content" onClick={(event) => { event.preventDefault(); mainRef.current?.focus(); }}>Skip to content</a>
    <Shell state={state} route={route} projectId={projectId} account={props.account} docker={capacity ? dockerWarning(capacity) : undefined} packages={team.admin && source.registries !== undefined} marks={marks} notes={notes} now={now} canAddProject={setup !== null}><div className="page">
      {state.phase === "unavailable" && state.snapshot ? <div className="stale-banner" role="status">
        Showing the last known state. {state.message}{state.retrying ? " Reconnecting…" : ""}
      </div> : null}
      {setup && state.snapshot?.projects.length ? <ServerTroubles snapshot={state.snapshot} setup={setup} connected={team.connected} route={route} runtime={capacity?.runtime} /> : null}
      {(route.view === "board" || route.view === "workflow") && environment.port && state.snapshot?.projects.some(({ project }) => project.id === route.projectId)
        ? <EnvironmentLine key={route.projectId} projectId={route.projectId} access={environment} changed={state.snapshot.observedAtEpochMs} dockerTold={setup !== null && dockerDown(capacity?.runtime) !== null} /> : null}
      <UnavailableNotice parts={state.snapshot?.unavailable} />
      <main id="content" ref={mainRef} tabIndex={-1}>
        <MaySeeDocker value={team.admin}><Content state={state} route={route} projectId={projectId} now={now} decide={decisionControlsFor(source, state)} setup={setup} settings={settingsControlsFor(source, state)} developers={developerControlsFor(source, state)} runEnvironment={environment} work={{ ...team, port: source.work ?? null }} runs={{ port: source.runs ?? null, connected: team.connected }} health={{ port: source.health ?? null, connected: team.connected }} docker={docker} team={team} github={{ ...team, port: source.github ?? null }} githubReturn={props.githubReturn ?? null} workflow={{ ...team, port: source.workflow ?? null }} requests={{ ...team, port: source.requests ?? null, slack: source.slack ?? null }} terminals={props.terminals ?? null} /></MaySeeDocker>
      </main>
    </div></Shell>
  </>;
}

/** What the menu knows about what goes on and what is missing, and the source
    whose answers it follows. */
function useAttention(given: ProjectionSource, state: ProjectionState, projectId: string | null): Readonly<{ source: ProjectionSource; notes: AttentionNotes }> {
  const watch = useMemo(() => new AttentionWatch(given), [given]);
  const notes = useSyncExternalStore(watch.subscribe, watch.getNotes, watch.getNotes);
  const { admin, connected } = teamAccessFor(given, state);
  const { snapshot } = state;
  useEffect(() => {
    if (!connected || !snapshot) return;
    watch.look(snapshot.projects.map(({ project }) => project.id), projectId, admin);
    return () => watch.rest();
  }, [watch, admin, connected, snapshot, projectId]);
  return { source: watch.source, notes };
}

/** Whether Docker runs and is big enough, read again whenever the server
    reports a change and every so often, and set by the page about it, which reads more often. Null for a
    viewer and while it is not known. */
function useDockerCapacity({ port, admin, connected }: Omit<DockerAccess, "onCapacity">, changed: unknown): readonly [ContainerCapacityDto | null, (value: ContainerCapacityDto) => void] {
  const [known, setKnown] = useState<ContainerCapacityDto | null>(null);
  const every = known && dockerDown(known.runtime) ? 15_000 : 60_000;
  // Moves with every reading that is due besides the server's changes.
  const [due, setDue] = useState(0);
  useEffect(() => {
    if (!port || !connected || !admin || changed === undefined) return;
    let current = true;
    void port.capacity().then((result) => { if (current && result.ok) setKnown(result.value); });
    return () => { current = false; };
  }, [port, admin, connected, changed, due]);
  const reads = admin && port !== null;
  useEffect(() => {
    if (!reads) return;
    const timer = setInterval(() => setDue((count) => count + 1), every);
    return () => clearInterval(timer);
  }, [reads, every]);
  return [admin ? known : null, setKnown];
}

/** A page that only holds a state panel (loading, error, not found). */
function PanelPage(props: { crumbs: readonly Crumb[]; children: ReactNode }) {
  return <>
    <PageHead crumbs={props.crumbs} />
    <div className="page-body">{props.children}</div>
  </>;
}

const projectIds = (snapshot: TeamsSnapshot | null) => snapshot?.projects.map(({ project }) => project.id) ?? [];

/** The Workflow page, whichever change it follows. */
function workflowPlace({ taskId: _taskId, ...route }: Extract<Route, { view: "workflow" }>): string {
  return routeHref(route);
}

/** Whether this view may offer hand-given decisions: only when the source
    can send them and the server reported this connection as full scope.
    The transport checks again before sending anything. */
export function decisionControlsFor(source: ProjectionSource, state: ProjectionState): DecisionControls | null {
  if (!source.decide || state.identity.kind !== "reported" || state.identity.identity.scope !== "full") return null;
  return { decide: source.decide, connected: state.phase === "live" };
}

/** "Add project" is offered on the same terms as decisions: the source can
    send it and the server reported this connection as full scope. */
export function setupFor(source: ProjectionSource, state: ProjectionState): ProjectSetupPort | null {
  if (!source.setup || state.identity.kind !== "reported" || state.identity.identity.scope !== "full") return null;
  return source.setup;
}

/** Project settings are changed on the same terms as decisions. */
export function settingsControlsFor(source: ProjectionSource, state: ProjectionState): SettingsControls | null {
  if (!source.settings || state.identity.kind !== "reported" || state.identity.identity.scope !== "full") return null;
  return { port: source.settings, connected: state.phase === "live" };
}

/** Developers are turned on and off on the same terms as decisions. */
export function developerControlsFor(source: ProjectionSource, state: ProjectionState): DeveloperControls | null {
  if (!source.developers || state.identity.kind !== "reported" || state.identity.identity.scope !== "full") return null;
  return { port: source.developers, connected: state.phase === "live" };
}

/** What the agent and server pages may do: anyone reads, only a connection the server
    reported as full scope edits. */
export function teamAccessFor(source: ProjectionSource, state: ProjectionState): TeamAccess {
  return {
    port: source.team ?? null,
    admin: state.identity.kind === "reported" && state.identity.identity.scope === "full",
    connected: state.phase === "live",
  };
}

function Content(props: { state: ProjectionState; route: Route; projectId: string | null; now: number; decide: DecisionControls | null; setup: ProjectSetupPort | null; settings: SettingsControls | null; developers: DeveloperControls | null; runEnvironment: RunEnvironmentAccess; work: AgentWorkAccess; runs: RunsAccess; health: HealthAccess; docker: DockerAccess; team: TeamAccess; github: GitHubAppAccess; githubReturn: PendingGitHubReturn | null; workflow: WorkflowAccess; requests: RequestsAccess; terminals: TerminalViewerPort | null }) {
  const { state, route, now } = props;
  if (route.view === "addProject") {
    if (!props.setup) {
      return <PanelPage crumbs={[{ label: "Add project" }]}><StatePanel title="Only an admin can add Projects">
        <p>This device can only view. Ask the server's owner for an admin pairing code.</p>
        <p><a href={routeHref({ view: "overview" })}>Back to the overview</a></p>
      </StatePanel></PanelPage>;
    }
    return <AddProjectView key={route.repository ?? ""} initialRepository={route.repository ?? ""} setup={props.setup} github={props.github} team={props.team.port} connected={state.phase === "live"} projects={projectIds(state.snapshot)} />;
  }
  if (route.view === "github") return <GitHubAppView access={props.github} returned={props.githubReturn} />;
  if (route.view === "slack") return <SlackView access={{ port: props.requests.slack, admin: props.requests.admin, connected: props.requests.connected }} projects={state.snapshot?.projects ?? null} />;
  if (!state.snapshot) {
    if (state.phase === "unavailable") {
      return <PanelPage crumbs={[]}><StatePanel tone="error" title="Can't reach the TermLoop server">
        <p>{state.message}</p>
        <p className="quiet">{state.retrying ? "Trying again automatically." : "Reload the page to try again."}</p>
      </StatePanel></PanelPage>;
    }
    return <PanelPage crumbs={[]}><StatePanel busy title="Loading changes…" /></PanelPage>;
  }
  if (route.view === "packages") return <PackagesView access={{ port: props.runEnvironment.registries ?? null, admin: props.runEnvironment.admin, connected: props.runEnvironment.connected }} snapshot={state.snapshot} />;
  if (route.view === "health") return <HealthView access={props.health} snapshot={state.snapshot} />;
  if (route.view === "docker") return <DockerView access={props.docker} snapshot={state.snapshot} now={now} />;
  if (isTeamRoute(route)) return <TeamView route={route} snapshot={state.snapshot} identity={state.identity} access={props.team} runs={props.runs} projectId={props.projectId} now={now} />;
  if (route.view === "runs") return <RunsView snapshot={state.snapshot} access={props.runs} filter={route.filter} canAsk={props.work.admin && props.work.port !== null} now={now} />;
  if (route.view === "run") return <RunPage key={routeHref(route)} run={route.run} snapshot={state.snapshot} access={props.runs} work={props.work.admin ? props.work.port : null} admin={props.work.admin} now={now} />;
  if (route.view === "newWork") return <NewWorkView snapshot={state.snapshot} access={props.work} projectId={props.projectId} />;
  if (route.view === "overview") return <HomePage {...props} snapshot={state.snapshot} />;
  return <RoutedView snapshot={state.snapshot} route={route} now={now} decide={props.decide} settings={props.settings} developers={props.developers} runEnvironment={props.runEnvironment} github={props.github} workflow={props.workflow} requests={props.requests} setup={props.setup} terminals={props.terminals} team={props.team} />;
}

/** The setup of a new server, until its first Project is there, and the
    overview from then on. */
function HomePage(props: Parameters<typeof Content>[0] & { snapshot: TeamsSnapshot }) {
  const { snapshot, setup, githubReturn } = props;
  // The Project is listed before everything about it is set up.
  const [adding, setAdding] = useState(false);
  const model = useMemo(() => overview(snapshot), [snapshot]);
  const settingUp = setup !== null && (snapshot.projects.length === 0 || adding);
  useEffect(() => { if (!settingUp && githubReturn?.waiting) window.location.hash = routeHref({ view: "github" }); }, [settingUp, githubReturn]);
  const { identity } = props.state;
  return settingUp
    ? <SetUpView setup={setup} github={props.github.port} team={props.team.port} docker={props.docker} connected={props.team.connected} returned={githubReturn} projects={projectIds(snapshot)} onAdding={setAdding} />
    : <OverviewView overview={model} now={props.now} viewer={identity.kind === "reported" && identity.identity.scope !== "full"} onCheckAgain={checkAgainFor(props.team)} />;
}

function checkAgainFor({ port, admin, connected }: TeamAccess): CheckAgain | null {
  return port && admin && connected ? async (at) => { const result = await port.checkAgain(at.projectId, at.taskId, at.milestoneId); return result.ok ? null : result.message; } : null;
}

function RoutedView(props: { snapshot: TeamsSnapshot; route: Exclude<Route, { view: "overview" } | { view: "addProject" } | { view: "github" } | { view: "slack" } | { view: "packages" } | { view: "health" } | { view: "docker" } | { view: "runs" } | { view: "run" } | { view: "newWork" } | TeamRoute>; now: number; decide: DecisionControls | null; settings: SettingsControls | null; developers: DeveloperControls | null; runEnvironment: RunEnvironmentAccess; github: GitHubAppAccess; workflow: WorkflowAccess; requests: RequestsAccess; setup: ProjectSetupPort | null; terminals: TerminalViewerPort | null; team: TeamAccess }) {
  const { snapshot, route, now } = props;
  const { port, admin, connected } = props.team;
  const checkAgain = checkAgainFor(props.team);
  const project = snapshot.projects.find((value) => value.project.id === route.projectId);
  if (!project) {
    return <PanelPage crumbs={[{ label: "Project not found" }]}><StatePanel title="Project not found">
      <p>This server has no Project with that link. It may have been removed.</p>
      <p><a href={routeHref({ view: "overview" })}>Back to the overview</a></p>
    </StatePanel></PanelPage>;
  }
  if (route.view === "board") return <BoardView board={projectBoard(project)} attentionOnly={route.attentionOnly} layout={route.layout ?? "board"} step={route.step} now={now} onCheckAgain={checkAgain} />;
  if (route.view === "projectSettings") return <ProjectSettingsView key={project.project.id} changed={snapshot.observedAtEpochMs} project={project} edit={props.settings} setup={props.setup} runEnvironment={props.runEnvironment} github={props.github} openAt={route.section} now={now} />;
  if (route.view === "developers") return <DevelopersView project={project} unread={snapshot.unavailable?.some((part) => part.method === "developer.list" && part.projectIds.includes(route.projectId)) ?? false} edit={props.developers} now={now} />;
  const requests = { project, access: props.requests, changed: snapshot.observedAtEpochMs, now };
  if (route.view === "requests") return <RequestsView key={route.projectId} {...requests} only={route.only} />;
  if (route.view === "request") return <RequestPage key={route.requestId} {...requests} requestId={route.requestId} />;
  const actAgain = port && admin && connected ? async (id: string) => { const result = await port.actAgain(route.projectId, id); return result.ok ? null : result.message; } : null;
  const runStepTrial: RunStepTrial | null = port && admin && connected ? async (at) => { const result = await port.tryStep(at.projectId, at.taskId, at.milestoneId); return result.ok ? null : result.message; } : null;
  const runActionTrial: RunActionTrial | null = port && admin && connected ? async (at) => { if (at.kind === "fixer") return null; const result = await port.tryAction(at.projectId, at.taskId, at.milestoneId, at.answer, at.kind); return result.ok ? null : result.message; } : null;
  const setTrial: SetTrial | null = port && admin && connected ? async (at) => { const { act } = at; if (act?.kind === "fixer") return null; const result = await port.setStepTrial(at.projectId, at.milestoneId, act && { answer: act.answer, kind: act.kind as PlaybookStepActionKind }, at.on); return result.ok ? null : result.message; } : null;
  if (route.view === "workflow") return <WorkflowView key={workflowPlace(route)} project={project} agents={snapshot.teamAgents?.agents ?? []} access={props.workflow} requests={props.requests} ask={route.ask} taskId={route.taskId} runEnvironment={props.runEnvironment} onCheckAgain={checkAgain} onActAgain={actAgain} onRunStepTrial={runStepTrial} onRunActionTrial={runActionTrial} onSetTrial={setTrial} now={now} />;
  const change = findChange(snapshot, route.projectId, route.taskId);
  if (!change) {
    const boardHref = routeHref(homeRoute(route.projectId));
    return <PanelPage crumbs={[{ label: "Changes", href: boardHref }, { label: "Change not found" }]}><StatePanel title="Change not found">
      <p>This Project has no change with that link. It may have been deleted.</p>
      <p><a href={boardHref}>Back to the changes</a></p>
    </StatePanel></PanelPage>;
  }
  const unmatched = change.off ? undefined : flowChanges(project, changePathOf(project), now)?.unmatched.filter((pull) => pull.ownTaskId === change.taskId || pull.changes.some((value) => value.taskId === change.taskId));
  return <ChangeDetailView change={change} now={now} {...(unmatched ? { unmatched } : {})} admin={admin} decide={props.decide} terminals={props.terminals} onActAgain={change.off ? null : actAgain} onCheckAgain={change.off ? null : checkAgain} />;
}
