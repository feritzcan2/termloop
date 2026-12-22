import { useCallback, useEffect, useId, useState } from "react";
import type { ProjectDto } from "@termloop/contract/current";
import { cleanLine } from "../model/untrusted.js";
import {
  repositoryInputProblem,
  SETUP_TEMPLATES,
  suggestedBranches,
  TRACKED_BRANCHES_MAX,
  type ProjectSetupPort,
  type SetupAgent,
  type SetupCheck,
  type SetupFinished,
  type SetupReadiness,
  type SetupTemplate,
} from "../state/project-setup.js";
import { routeHref } from "../state/route.js";
import { PageHead, StatePanel } from "./parts.js";

const CRUMBS = [{ label: "Overview", href: routeHref({ view: "overview" }) }, { label: "Add project" }] as const;

/** Whether the server is ready enough to add a Project: GitHub is not known
    to be signed out and at least one agent can evaluate. */
export function readinessBlocks(readiness: SetupReadiness): boolean {
  return readiness.github.ok === false || !readiness.agents.some((agent) => agent.usable);
}

type Loaded<T> = Readonly<{ kind: "loading" }> | Readonly<{ kind: "ready"; value: T }> | Readonly<{ kind: "failed"; message: string }>;

/** "Add project": clone a github.com repository on the server, then choose
    the branches to follow, a Playbook template and the evaluator. Shown
    only to a session the server reported as full scope; the daemon refuses
    every step for any other. */
export function AddProjectView(props: { setup: ProjectSetupPort; connected: boolean; initialProject?: ProjectDto }) {
  const { setup } = props;
  const [readiness, setReadiness] = useState<Loaded<SetupReadiness>>({ kind: "loading" });
  const [project, setProject] = useState<ProjectDto | null>(props.initialProject ?? null);
  const [finished, setFinished] = useState<SetupFinished | null>(null);

  const check = useCallback(() => {
    setReadiness({ kind: "loading" });
    void setup.readiness().then((result) => setReadiness(result.ok ? { kind: "ready", value: result.value } : { kind: "failed", message: result.message }));
  }, [setup]);
  useEffect(check, [check]);

  return <>
    <PageHead crumbs={CRUMBS} />
    <div className="page-body setup">
      <div className="view-title setup-title">
        <h2>Add project</h2>
        <p className="pipeline-name">Clone a GitHub repository on this server and follow its pull requests.</p>
      </div>
      <ReadinessPanel readiness={readiness} onRecheck={check} />
      {finished && project
        ? <SetupDone project={project} finished={finished} onAgain={() => { setProject(null); setFinished(null); }} />
        : project
          ? <ConfigureStep setup={setup} project={project} agents={readiness.kind === "ready" ? readiness.value.agents : null} connected={props.connected} onFinished={setFinished} />
          : <RepositoryStep setup={setup} connected={props.connected} blocked={readiness.kind === "ready" && readinessBlocks(readiness.value)} onCloned={setProject} />}
    </div>
  </>;
}

function CheckRow(props: { check: SetupCheck }) {
  const { check } = props;
  const tone = check.ok === true ? "passed" : check.ok === false ? "blocked" : "waiting";
  return <li className={`setup-check setup-check-${tone}`}>
    <span className={`setup-dot status-${tone}`} aria-hidden="true" />
    <div>
      <p><strong>{check.title}</strong>: {check.detail}<span className="visually-hidden">{check.ok === true ? " Ready." : check.ok === false ? " Not ready." : " Unknown."}</span></p>
      {check.next ? <p className="field-hint">On the server: <code className="setup-command">{check.next}</code></p> : null}
    </div>
  </li>;
}

function ReadinessPanel(props: { readiness: Loaded<SetupReadiness>; onRecheck: () => void }) {
  const { readiness } = props;
  const headingId = useId();
  return <section className="detail-section setup-section" aria-labelledby={headingId} aria-busy={readiness.kind === "loading" || undefined}>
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
        {readiness.value.agents.length === 0 ? <CheckRow check={{ ok: false, title: "Evaluator agents", detail: "This server offers none.", next: "termloopctl agent install --agent claude, then termloopctl agent login --agent claude" }} /> : null}
      </ul>
      {readinessBlocks(readiness.value)
        ? <p className="access-notice" role="status">Finish the server setup above, then press Check again. Adding a Project needs GitHub signed in and at least one agent ready to evaluate.</p>
        : null}
    </> : null}
  </section>;
}

function RepositoryStep(props: { setup: ProjectSetupPort; connected: boolean; blocked: boolean; onCloned: (project: ProjectDto) => void }) {
  const [value, setValue] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const inputId = useId();
  const hintId = useId();
  const errorId = useId();
  const submit = () => {
    if (busy) return;
    const problem = repositoryInputProblem(value);
    if (problem) { setError(problem); return; }
    setBusy(true);
    setError(null);
    void props.setup.cloneRepository(value.trim()).then((result) => {
      setBusy(false);
      if (result.ok) props.onCloned(result.value);
      else setError(result.message);
    });
  };
  return <section className="detail-section setup-section" aria-labelledby={`${inputId}-heading`}>
    <h3 id={`${inputId}-heading`} className="section-title">1. Repository</h3>
    <form className="access-form setup-form" onSubmit={(event) => { event.preventDefault(); submit(); }}>
      <label htmlFor={inputId}>GitHub repository</label>
      <input
        id={inputId}
        value={value}
        placeholder="owner/name"
        autoComplete="off"
        spellCheck={false}
        maxLength={256}
        disabled={busy}
        aria-invalid={error ? true : undefined}
        aria-describedby={`${hintId}${error ? ` ${errorId}` : ""}`}
        onChange={(event) => setValue(event.target.value)}
      />
      <p id={hintId} className="field-hint">owner/name or https://github.com/owner/name. The server clones it into a folder it manages and adds it as a Project. A large repository can take a few minutes.</p>
      {error ? <p id={errorId} className="access-error" role="alert">{error}</p> : null}
      <div className="access-actions">
        <button type="submit" className="button primary" disabled={busy || props.blocked || !props.connected} aria-busy={busy || undefined}>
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

function ConfigureStep(props: { setup: ProjectSetupPort; project: ProjectDto; agents: readonly SetupAgent[] | null; connected: boolean; onFinished: (finished: SetupFinished) => void }) {
  const { setup, project } = props;
  const [branches, setBranches] = useState<Loaded<readonly string[]>>({ kind: "loading" });
  const [tracked, setTracked] = useState<readonly string[]>([]);
  const [template, setTemplate] = useState<SetupTemplate>("reviewAndMerges");
  const usable = (props.agents ?? []).filter((agent) => agent.usable);
  const [agentId, setAgentId] = useState<string>("");
  const [model, setModel] = useState<string>("");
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
    void setup.finish({ projectId: project.id, trackedBranches: tracked, template, agentId: agent.agentId, model: model || null }).then((result) => {
      setBusy(false);
      if (result.ok) props.onFinished(result.value);
      else setError(`${result.message} The Project was added; press Finish setup to try the rest again.`);
    });
  };

  return <>
    <p className="decide-done" role="status">Added <strong>{cleanLine(project.name, 120)}</strong>.</p>
    <section className="detail-section setup-section" aria-labelledby={ids.branches}>
      <h3 id={ids.branches} className="section-title">2. Branches to follow</h3>
      <p className="quiet">Pull requests into the first branch become changes on the board. Each branch is a step that passes once the change reaches it, in this order.</p>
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

    <section className="detail-section setup-section" aria-labelledby={ids.template}>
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

    <section className="detail-section setup-section" aria-labelledby={`${ids.agent}-heading`}>
      <h3 id={`${ids.agent}-heading`} className="section-title">4. Evaluator</h3>
      {props.agents === null ? <p className="quiet">Waiting for the server setup check…</p> : usable.length === 0
        ? <p className="access-error" role="alert">No agent on this server can evaluate yet. Finish the server setup above.</p>
        : <div className="setup-selects">
          <label htmlFor={ids.agent} className="decide-label">Agent</label>
          <select id={ids.agent} className="setup-select" value={agent?.agentId ?? ""} disabled={busy} onChange={(event) => { setAgentId(event.target.value); setModel(""); }}>
            {usable.map((entry) => <option key={entry.agentId} value={entry.agentId}>{entry.label}</option>)}
          </select>
          <label htmlFor={ids.model} className="decide-label">Model (optional)</label>
          <select id={ids.model} className="setup-select" value={model} disabled={busy} onChange={(event) => setModel(event.target.value)}>
            <option value="">Default ({agent?.models[0] ?? "agent default"})</option>
            {(agent?.models ?? []).map((name) => <option key={name} value={name}>{name}</option>)}
          </select>
        </div>}
    </section>

    {error ? <p className="access-error" role="alert">{error}</p> : null}
    <div className="access-actions setup-actions">
      <button type="button" className="button primary" disabled={!ready} aria-busy={busy || undefined} onClick={finish}>
        {busy ? "Setting up…" : "Finish setup"}
      </button>
    </div>
  </>;
}

/** The step titles a template makes, for the preview line. The server
    builds the real Playbook. */
export function templateSteps(template: SetupTemplate, tracked: readonly string[]): readonly string[] {
  return ["PR review", ...tracked.flatMap((name) => template === "reviewMergesAndEnvironmentChecks"
    ? [`Merged to ${name}`, `Verified on ${name}`]
    : [`Merged to ${name}`])];
}

function SetupDone(props: { project: ProjectDto; finished: SetupFinished; onAgain: () => void }) {
  const href = routeHref({ view: "board", projectId: props.project.id, attentionOnly: false });
  return <StatePanel title={`${cleanLine(props.project.name, 120)} is set up`}>
    <p>Pipeline: {cleanLine(props.finished.pipelineName, 120)}. {props.finished.sourceCreated ? "Its pull requests" : "Pull requests into its tracked branches"} appear on the board within a few minutes.</p>
    <p><a href={href}>Open the board</a> · <button type="button" className="link-button" onClick={props.onAgain}>Add another project</button></p>
  </StatePanel>;
}
