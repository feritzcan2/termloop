import { useCallback, useEffect, useId, useRef, useState, type ReactNode, type RefObject } from "react";
import type { ProjectDto, TeamAgentDto } from "@termloop/contract/current";
import { cleanLine } from "../model/untrusted.js";
import {
  repositoryInputProblem,
  SETUP_TEMPLATES,
  suggestedBranches,
  TRACKED_BRANCHES_MAX,
  type ProjectSetupPort,
  type SetupFinished,
  type SetupTemplate,
} from "../state/project-setup.js";
import type { GitHubToken } from "../state/github-token.js";
import type { SetupAgent, SetupReadiness } from "../state/server-readiness.js";
import { engineLabel, providerLabel } from "../model/team-model.js";
import { routeHref } from "../state/route.js";
import type { GitHubAppAccess } from "./GitHubApp.js";
import { ConnectGitHub, TokenForm, TokenStored } from "./GitHubToken.js";
import { developersHref } from "./Developers.js";
import { FindAfterSetup } from "./PathFacts.js";
import { RepositoryChoicesState, RepositoryField, type RepositoryChoices } from "./RepositoryField.js";
import { loadedFrom, PageHead, StatePanel, type Loaded } from "./parts.js";
import { PublishResultsOption } from "./ProjectSettings.js";
import { CheckRow } from "./readiness.js";
import type { WorkflowAccess } from "./Workflow.js";

const CRUMBS = [{ label: "Overview", href: routeHref({ view: "overview" }) }, { label: "Add project" }] as const;

/** Whether the server is ready enough to add a Project: GitHub is not known
    to be signed out and at least one agent can run. */
export function readinessBlocks(readiness: SetupReadiness): boolean {
  return readiness.github.ok === false || !readiness.agents.some((agent) => agent.usable);
}

/** "Add project": clone a github.com repository on the server, then choose
    the branches to follow, a Playbook template and the default agent. Shown
    only to a session the server reported as full scope; the daemon refuses
    every step for any other. */
export function AddProjectView(props: { setup: ProjectSetupPort; github?: GitHubAppAccess; workflow?: WorkflowAccess; connected: boolean; initialProject?: ProjectDto; initialRepository?: string; teamAgents?: readonly TeamAgentDto[] | undefined }) {
  const { setup } = props;
  const [readiness, setReadiness] = useState<Loaded<SetupReadiness>>({ kind: "loading" });
  const [project, setProject] = useState<ProjectDto | null>(props.initialProject ?? null);
  const [finished, setFinished] = useState<SetupFinished | null>(null);
  const [repository, setRepository] = useState(props.initialRepository ?? "");
  const [repositoryError, setRepositoryError] = useState<string | null>(null);
  const [cloning, setCloning] = useState(false);
  const [refused, setRefused] = useState(false);
  const [storing, setStoring] = useState(false);
  const [stored, setStored] = useState<GitHubToken | null>(null);
  const [choices, setChoices] = useState<RepositoryChoices>({ list: null, loading: false, error: null });
  const field = useRef<HTMLInputElement>(null);
  const signedOut = readiness.kind === "ready" && readiness.value.github.ok === false;
  const agentReady = readiness.kind === "ready" && readiness.value.agents.some((agent) => agent.usable);

  const check = useCallback(() => {
    setReadiness({ kind: "loading" });
    void setup.readiness().then((result) => setReadiness(loadedFrom(result)));
  }, [setup]);
  useEffect(check, [check]);

  const port = props.github?.admin ? props.github.port : null;
  const choosing = project === null;
  const latestList = useRef(0);
  const listRepositories = useCallback(() => {
    if (!port || !props.connected || !choosing) return;
    const asked = ++latestList.current;
    setChoices((known) => ({ ...known, loading: true, error: null }));
    void port.repositories().then((result) => {
      if (asked !== latestList.current) return;
      setChoices((known) => result.ok ? { list: result.value, loading: false, error: null } : { ...known, loading: false, error: result.message });
    });
  }, [port, props.connected, choosing]);
  useEffect(listRepositories, [listRepositories]);

  /** The typed repository, or null once the field says what is wrong. */
  const typedRepository = () => {
    const problem = repositoryInputProblem(repository);
    setRepositoryError(problem);
    if (!problem) return repository.trim();
    field.current?.focus();
    return null;
  };
  const clone = async (name: string) => {
    setCloning(true);
    setRepositoryError(null);
    const result = await setup.cloneRepository(name);
    setCloning(false);
    setRefused(!result.ok);
    if (result.ok) setProject(result.value);
    else setRepositoryError(result.message);
  };
  const sendToken = (token: string) => {
    const name = port ? typedRepository() : null;
    if (!port || !name) return null;
    setStoring(true);
    const sent = port.setToken(name, token);
    void sent.then(() => setStoring(false));
    return sent;
  };
  const tokenStored = (token: GitHubToken) => {
    setStored(token);
    setRefused(false);
    setRepositoryError(null);
    check();
    listRepositories();
    // What GitHub kept from being cloned can go on; without an agent that
    // runs, the button stays off and the setup check says why.
    if (agentReady) void clone(repository.trim());
  };

  return <>
    <PageHead crumbs={CRUMBS} />
    <div className="settings-page">
      <h2 className="visually-hidden">Add project</h2>
      <ReadinessPanel readiness={readiness} onRecheck={check} />
      {finished && project
        ? <SetupDone project={project} finished={finished} workflow={props.workflow} onAgain={() => { setProject(null); setFinished(null); setRepository(""); setStored(null); }} />
        : project
          ? <ConfigureStep setup={setup} project={project} agents={readiness.kind === "ready" ? readiness.value.agents : null} teamAgents={props.teamAgents ?? []} connected={props.connected} onFinished={setFinished} />
          : <>
            <RepositoryStep field={field} choices={choices} onRetry={listRepositories} value={repository} error={repositoryError} busy={cloning} locked={storing} blocked={!props.connected || (readiness.kind === "ready" && readinessBlocks(readiness.value))} onValue={setRepository} onSubmit={() => { const name = typedRepository(); if (name) void clone(name); }} />
            {stored ? <TokenStored token={stored} next={cloning || refused ? null : "Press Clone and add to go on."} /> : null}
            {port && (signedOut || refused) ? <ConnectSection signedOut={signedOut}>
              <TokenForm connected={props.connected && !cloning} send={sendToken} onSent={tokenStored} />
            </ConnectSection> : null}
          </>}
    </div>
  </>;
}

/** The ways to let the server read a repository it cannot reach yet. */
function ConnectSection(props: { signedOut: boolean; children: ReactNode }) {
  const headingId = useId();
  return <section className="detail-section" aria-labelledby={headingId}>
    <h3 id={headingId} className="section-title">Connect GitHub</h3>
    <p className="quiet">{props.signedOut ? "This server has no access to GitHub yet." : "If the repository is private, give this server access to it."}</p>
    <ConnectGitHub
      app={<p className="access-actions"><a className="button primary" href={routeHref({ view: "github" })}>Set up the GitHub App</a></p>}
      token={<>
        <p className="field-hint">The token is checked against the repository above and used for all repositories of its owner. Then the server clones it.</p>
        {props.children}
      </>} />
  </section>;
}

function ReadinessPanel(props: { readiness: Loaded<SetupReadiness>; onRecheck: () => void }) {
  const { readiness } = props;
  const headingId = useId();
  return <section className="detail-section" aria-labelledby={headingId} aria-busy={readiness.kind === "loading" || undefined}>
    <header className="setup-section-head">
      <h3 id={headingId} className="section-title">Server setup</h3>
      <button type="button" className="button setup-small" disabled={readiness.kind === "loading"} onClick={props.onRecheck}>Check again</button>
    </header>
    {readiness.kind === "loading" ? <p className="quiet">Checking GitHub and the agents on this server…</p> : null}
    {readiness.kind === "failed" ? <p className="access-error" role="alert">{readiness.message}</p> : null}
    {readiness.kind === "ready" ? <>
      <ul className="setup-checks">
        <CheckRow check={readiness.value.github} />
        {readiness.value.agents.map((agent) => <CheckRow key={agent.agentId} check={agent.check} />)}
        {readiness.value.agents.length === 0 ? <CheckRow check={{ ok: false, title: "Agents", detail: "This server offers none.", next: "termloopctl agent install --agent claude, then termloopctl agent login --agent claude" }} /> : null}
      </ul>
      {readinessBlocks(readiness.value)
        ? <p className="access-notice" role="status">A Project needs GitHub signed in and at least one agent ready to run. Fix the above, then press Check again.</p>
        : null}
    </> : null}
  </section>;
}

function RepositoryStep(props: { field: RefObject<HTMLInputElement | null>; choices: RepositoryChoices; onRetry: () => void; value: string; error: string | null; busy: boolean; locked: boolean; blocked: boolean; onValue: (value: string) => void; onSubmit: () => void }) {
  const { error, busy, locked } = props;
  const inputId = useId();
  const hintId = useId();
  const errorId = useId();
  return <section className="detail-section" aria-labelledby={`${inputId}-heading`}>
    <h3 id={`${inputId}-heading`} className="section-title">1. Repository</h3>
    <form className="access-form setup-form" onSubmit={(event) => { event.preventDefault(); if (!busy && !locked && !props.blocked) props.onSubmit(); }}>
      <label htmlFor={inputId}>GitHub repository</label>
      <RepositoryField field={props.field} id={inputId} value={props.value} list={props.choices.list} disabled={busy || locked} invalid={error !== null} describedBy={`${hintId}${error ? ` ${errorId}` : ""}`} onValue={props.onValue} />
      <p id={hintId} className="field-hint">The server clones it. A large repository can take a few minutes.</p>
      <RepositoryChoicesState choices={props.choices} onRetry={props.onRetry} />
      {error ? <p id={errorId} className="access-error" role="alert">{error}</p> : null}
      <div className="access-actions">
        <button type="submit" className="button primary" disabled={busy || locked || props.blocked} aria-busy={busy || undefined}>
          {busy ? "Cloning on the server…" : "Clone and add"}
        </button>
      </div>
    </form>
  </section>;
}

/** Moves `name` one place up (-1) or down (+1) in `list`. */
export function moveBranch(list: readonly string[], name: string, by: -1 | 1): readonly string[] {
  const index = list.indexOf(name);
  const target = index + by;
  if (index < 0 || target < 0 || target >= list.length) return list;
  const next = [...list];
  next[index] = next[target]!;
  next[target] = name;
  return next;
}

function ConfigureStep(props: { setup: ProjectSetupPort; project: ProjectDto; agents: readonly SetupAgent[] | null; teamAgents: readonly TeamAgentDto[]; connected: boolean; onFinished: (finished: SetupFinished) => void }) {
  const { setup, project } = props;
  const [branches, setBranches] = useState<Loaded<readonly string[]>>({ kind: "loading" });
  const [tracked, setTracked] = useState<readonly string[]>([]);
  const [template, setTemplate] = useState<SetupTemplate>("reviewAndMerges");
  const usable = (props.agents ?? []).filter((agent) => agent.usable);
  const [agentId, setAgentId] = useState<string>("");
  const [model, setModel] = useState<string>("");
  const [publishResults, setPublishResults] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const ids = { branches: useId(), template: useId(), agent: useId(), model: useId() };

  const loadBranches = useCallback(() => {
    setBranches({ kind: "loading" });
    void setup.remoteBranches(project.id).then((result) => {
      if (!result.ok) { setBranches({ kind: "failed", message: result.message }); return; }
      setBranches({ kind: "ready", value: result.value });
      setTracked((current) => current.length ? current : suggestedBranches(result.value));
    });
  }, [setup, project.id]);
  useEffect(loadBranches, [loadBranches]);

  const agent = usable.find((entry) => entry.agentId === agentId) ?? usable[0];
  const toggle = (name: string, on: boolean) => setTracked((current) => on
    ? (current.includes(name) || current.length >= TRACKED_BRANCHES_MAX ? current : [...current, name])
    : current.filter((value) => value !== name));
  const ready = tracked.length > 0 && agent !== undefined && props.connected && !busy;

  const finish = () => {
    if (!ready || !agent) return;
    setBusy(true);
    setError(null);
    void setup.finish({ projectId: project.id, trackedBranches: tracked, template, agentId: agent.agentId, model: model || null, publishResults }).then((result) => {
      setBusy(false);
      if (result.ok) props.onFinished(result.value);
      else setError(`${result.message} The Project was added; press Finish setup to try the rest again.`);
    });
  };

  return <>
    <p className="decide-done" role="status">Added <strong>{cleanLine(project.name, 120)}</strong>.</p>
    <section className="detail-section" aria-labelledby={ids.branches}>
      <h3 id={ids.branches} className="section-title">2. Branches to follow</h3>
      <p className="quiet">Pull requests into the first branch are followed. Each branch is a step, in this order.</p>
      {branches.kind === "loading" ? <p className="quiet">Reading the repository's branches…</p> : null}
      {branches.kind === "failed" ? <>
        <p className="access-error" role="alert">{branches.message}</p>
        <button type="button" className="button setup-small" onClick={loadBranches}>Try again</button>
      </> : null}
      {branches.kind === "ready" ? <div className="setup-branches">
        <fieldset className="setup-fieldset">
          <legend className="visually-hidden">Branches</legend>
          {branches.value.length === 0 ? <p className="quiet">The repository has no branches yet.</p> : null}
          <ul className="setup-options">
            {branches.value.map((name) => <li key={name}>
              <label className="setup-option">
                <input type="checkbox" checked={tracked.includes(name)} disabled={busy || (!tracked.includes(name) && tracked.length >= TRACKED_BRANCHES_MAX)} onChange={(event) => toggle(name, event.target.checked)} />
                <span className="mono">{cleanLine(name, 120)}</span>
              </label>
            </li>)}
          </ul>
        </fieldset>
        {tracked.length ? <ol className="setup-order" aria-label="Order of the tracked branches">
          {tracked.map((name, index) => <li key={name}>
            <span className="setup-order-name mono">{cleanLine(name, 120)}</span>
            <span className="setup-order-tools">
              <button type="button" className="button setup-small" disabled={busy || index === 0} onClick={() => setTracked((current) => moveBranch(current, name, -1))} aria-label={`Move ${name} earlier`}>↑</button>
              <button type="button" className="button setup-small" disabled={busy || index === tracked.length - 1} onClick={() => setTracked((current) => moveBranch(current, name, 1))} aria-label={`Move ${name} later`}>↓</button>
            </span>
          </li>)}
        </ol> : <p className="field-hint">Tick at least one branch.</p>}
      </div> : null}
    </section>

    <section className="detail-section" aria-labelledby={ids.template}>
      <h3 id={ids.template} className="section-title">3. Playbook</h3>
      <fieldset className="setup-fieldset">
        <legend className="visually-hidden">Playbook template</legend>
        <ul className="setup-options">
          {SETUP_TEMPLATES.map((entry) => <li key={entry.id}>
            <label className="setup-option setup-template">
              <input type="radio" name={ids.template} value={entry.id} checked={template === entry.id} disabled={busy} onChange={() => setTemplate(entry.id)} />
              <span><strong>{entry.title}</strong><span className="field-hint">{entry.description}</span></span>
            </label>
          </li>)}
        </ul>
      </fieldset>
      {tracked.length ? <p className="field-hint">Steps: {templateSteps(template, tracked).join(" → ")}</p> : null}
    </section>

    <section className="detail-section" aria-labelledby={`${ids.agent}-heading`}>
      <h3 id={`${ids.agent}-heading`} className="section-title">4. Agents</h3>
      <TemplateAgents template={template} teamAgents={props.teamAgents} runtimes={props.agents} />
      {props.agents === null ? <p className="quiet">Waiting for the server setup check…</p> : usable.length === 0
        ? <p className="access-error" role="alert">No agent on this server can run yet. Finish the server setup above.</p>
        : <div className="setup-selects">
          <label htmlFor={ids.agent} className="decide-label">Default agent</label>
          <select id={ids.agent} className="setup-select" value={agent?.agentId ?? ""} disabled={busy} onChange={(event) => { setAgentId(event.target.value); setModel(""); }}>
            {usable.map((entry) => <option key={entry.agentId} value={entry.agentId}>{entry.label}</option>)}
          </select>
          <label htmlFor={ids.model} className="decide-label">Model (optional)</label>
          <select id={ids.model} className="setup-select" value={model} disabled={busy} onChange={(event) => setModel(event.target.value)}>
            <option value="">Default ({agent?.models[0] ?? "agent default"})</option>
            {(agent?.models ?? []).map((name) => <option key={name} value={name}>{name}</option>)}
          </select>
          <p className="field-hint setup-selects-hint">Decides the steps that name no agent of the team.</p>
        </div>}
    </section>

    <section className="detail-section" aria-labelledby={`${ids.template}-results`}>
      <h3 id={`${ids.template}-results`} className="section-title">5. Results</h3>
      <PublishResultsOption checked={publishResults} disabled={busy} onChange={setPublishResults} />
      <p className="field-hint">You can change this later in the Project's settings.</p>
    </section>

    {error ? <p className="access-error" role="alert">{error}</p> : null}
    <div className="access-actions setup-actions">
      <button type="button" className="button primary" disabled={!ready} aria-busy={busy || undefined} onClick={finish}>
        {busy ? "Setting up…" : "Finish setup"}
      </button>
    </div>
  </>;
}

/** The built-in agents the server attaches to each template's steps. */
const TEMPLATE_AGENT_IDS: Record<SetupTemplate, readonly string[]> = {
  reviewAndMerges: ["pr-reviewer"],
  reviewMergesAndEnvironmentChecks: ["pr-reviewer", "environment-verifier"],
};

/** Which of the team's agents the chosen template uses, and which of them
    cannot run yet because its program is not ready on the server. */
export function TemplateAgents(props: { template: SetupTemplate; teamAgents: readonly TeamAgentDto[]; runtimes: readonly SetupAgent[] | null }) {
  const attached = props.teamAgents.filter((agent) => TEMPLATE_AGENT_IDS[props.template].includes(agent.id));
  if (!attached.length) return null;
  return <ul className="setup-checks">
    {attached.map((agent) => {
      const ready = props.runtimes === null ? null : props.runtimes.some((runtime) => runtime.agentId === agent.provider && runtime.usable);
      return <li key={agent.id}>
        <p><a href={routeHref({ view: "teamAgent", agentId: agent.id })}>{cleanLine(agent.name, 80)}</a> <span className="quiet">{engineLabel(agent)}</span></p>
        {ready === false ? <p className="access-notice" role="status">{providerLabel(agent.provider)} is not ready on this server, so the steps of {cleanLine(agent.name, 80)} will wait. Sign it in, or choose another engine for this agent.</p> : null}
        {agent.permission === "run" ? <p className="field-hint">It only reads until this Project has a run environment.</p> : null}
      </li>;
    })}
  </ul>;
}

/** The step titles a template makes, for the preview line. The server
    builds the real Playbook. */
export function templateSteps(template: SetupTemplate, tracked: readonly string[]): readonly string[] {
  return ["PR review", ...tracked.flatMap((name) => template === "reviewMergesAndEnvironmentChecks"
    ? [`Merged to ${name}`, `Verified on ${name}`]
    : [`Merged to ${name}`])];
}

function SetupDone(props: { project: ProjectDto; finished: SetupFinished; workflow: WorkflowAccess | undefined; onAgain: () => void }) {
  const href = routeHref({ view: "board", projectId: props.project.id, attentionOnly: false });
  const port = props.workflow?.admin ? props.workflow.port : null;
  return <StatePanel title={`${cleanLine(props.project.name, 120)} is set up`}>
    <p>Pipeline: {cleanLine(props.finished.pipelineName, 120)}. {props.finished.sourceCreated ? "Its pull requests" : "Pull requests into its tracked branches"} appear on the board within a few minutes.</p>
    {props.finished.developersStartOff ? <p>Everyone who opens a pull request there starts off. <a href={developersHref(props.project.id)}>Turn developers on</a> to have agents work on theirs.</p> : null}
    {port ? <FindAfterSetup projectId={props.project.id} port={port} connected={props.workflow!.connected} branches={props.finished.branches} /> : null}
    <p><a href={href}>Open the board</a> · <button type="button" className="link-button" onClick={props.onAgain}>Add another project</button></p>
  </StatePanel>;
}
