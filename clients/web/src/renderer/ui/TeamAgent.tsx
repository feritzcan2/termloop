import { useEffect, useId, useState } from "react";
import type { PlaybookEvaluationRecordDto, TeamAgentDto } from "@termloop/contract/current";
import { engineLabel, fixerRuns, latestVerdicts, permissionLabel, providerLabel, recordedRuns, type AgentRunView } from "../model/team-model.js";
import { cleanLine, cleanText } from "../model/untrusted.js";
import { routeHref } from "../state/route.js";
import type { SetupAgent } from "../state/server-readiness.js";
import type { TeamsSnapshot } from "../state/teams-snapshot.js";
import { draftOf, draftProblem, sameDraft, TEAM_AGENT_LIMITS, TEAM_AGENT_PERMISSIONS, type TeamAgentDraft, type TeamPort } from "../state/team.js";
import { Glyph, StatusIcon } from "./icons.js";
import { Elapsed, loadedFrom, PageHead, StatePanel, type Crumb, type Loaded } from "./parts.js";

/** What the Team pages may do on this connection. */
export type TeamAccess = Readonly<{
  /** Absent when the source serves no Team reads beyond the snapshot. */
  port: TeamPort | null;
  /** The server reported this connection as full scope. */
  admin: boolean;
  connected: boolean;
}>;

const AGENTS_CRUMB: Crumb = { label: "Agents", href: routeHref({ view: "teamAgents" }) };

const RUNS_SHOWN = 30;

/** The permission an agent has, always shown next to its name. */
export function PermissionBadge(props: { permission: string }) {
  return <span className="permission-badge" title="What this agent may do on the server"><Glyph name="key" />{permissionLabel(props.permission)}</span>;
}

/** One agent: its settings, the steps it decides and what it decided. */
export function TeamAgentView(props: { agent: TeamAgentDto; revision: number; snapshot: TeamsSnapshot; access: TeamAccess; now: number }) {
  const { agent, access } = props;
  const editor = access.admin ? access.port : null;
  const name = cleanLine(agent.name, 80);
  return <>
    <PageHead crumbs={[{ label: "Team" }, AGENTS_CRUMB, { label: name }]} />
    <div className="page-body team-agent">
      <div className="view-title team-title">
        <h2>{name}</h2>
        <p className="pipeline-name">{cleanLine(agent.description, 240)}</p>
        <p className="team-agent-facts"><PermissionBadge permission={agent.permission} /><span className="chip">{engineLabel(agent)}</span>{agent.builtIn ? <span className="chip">Built in</span> : null}</p>
      </div>
      <section className="detail-section">
        <h3 className="section-title">Settings</h3>
        {editor
          ? <AgentEditor agent={agent} revision={props.revision} port={editor} connected={access.connected} />
          : <AgentSettings agent={agent} />}
      </section>
      <Attachments agent={agent} />
      <Runs agent={agent} snapshot={props.snapshot} access={access} now={props.now} />
      {editor && !agent.builtIn ? <DeleteAgent agent={agent} revision={props.revision} port={editor} connected={access.connected} /> : null}
    </div>
  </>;
}

/** An agent's settings for a device that cannot change them. */
function AgentSettings(props: { agent: TeamAgentDto }) {
  return <>
    <p className="field-hint">Instructions</p>
    <pre className="team-instructions">{cleanText(props.agent.instructions, TEAM_AGENT_LIMITS.instructionsBytes)}</pre>
    <p className="field-hint team-note">Only an admin can change an agent.</p>
  </>;
}

function Attachments(props: { agent: TeamAgentDto }) {
  const { agent } = props;
  return <section className="detail-section">
    <h3 className="section-title">Where it is attached</h3>
    {agent.attachments.length ? <ul className="team-list">
      {agent.attachments.map((attachment) => <li key={`${attachment.projectId}:${attachment.pipelineName}:${attachment.milestoneId}`}>
        <a href={routeHref({ view: "board", projectId: attachment.projectId, attentionOnly: false })}>{cleanLine(attachment.projectName, 120)}</a>
        <span>{attachment.role === "fixes" ? "Fixes " : null}{cleanLine(attachment.milestoneTitle, 120)}</span>
        {attachment.active ? null : <span className="chip">Saved pipeline {cleanLine(attachment.pipelineName, 80)}, not in use</span>}
      </li>)}
    </ul> : <p className="quiet">No Playbook step names this agent yet.</p>}
    <p className="field-hint team-note">A step names it with <code className="setup-command">"{agent.permission === "write" ? "fixerTeamAgentId" : "teamAgentId"}": "{agent.id}"</code> in the Project's Playbook (termloopctl playbook apply).</p>
  </section>;
}

function Runs(props: { agent: TeamAgentDto; snapshot: TeamsSnapshot; access: TeamAccess; now: number }) {
  const { agent, snapshot, access } = props;
  const port = access.admin ? access.port : null;
  const { connected } = access;
  // A fixer decides nothing, so its runs are part of what everyone reads.
  const fixes = agent.permission === "write";
  const [records, setRecords] = useState<Loaded<readonly PlaybookEvaluationRecordDto[]>>({ kind: "loading" });
  // Each new snapshot means something may have run; the shown runs stay
  // until the next answer arrives.
  useEffect(() => {
    if (!port || !connected || fixes) return;
    let current = true;
    void port.runs(snapshot.projects.map((value) => value.project.id)).then((result) => { if (current) setRecords(loadedFrom(result)); });
    return () => { current = false; };
  }, [port, connected, fixes, snapshot]);
  return <section className="detail-section">
    <h3 className="section-title">{port || fixes ? "Recent runs" : "Latest verdicts"}</h3>
    {fixes ? <RunList runs={fixerRuns(snapshot, agent.id)} now={props.now} empty="This agent has not run yet." /> : !port ? <>
      <RunList runs={latestVerdicts(snapshot, agent)} now={props.now} empty="No verdict at its steps yet." />
      <p className="field-hint team-note">The latest verdict of each change at this agent's steps. Only an admin can see every run.</p>
    </> : records.kind === "loading" ? <p className="quiet" aria-busy="true">Reading the runs…</p>
      : records.kind === "failed" ? <p className="access-error" role="alert">{records.message}</p>
        : <RunList runs={recordedRuns(snapshot, agent.id, records.value)} now={props.now} empty="This agent has not run yet." />}
  </section>;
}

export function RunList(props: { runs: readonly AgentRunView[]; now: number; empty: string }) {
  if (!props.runs.length) return <p className="quiet">{props.empty}</p>;
  return <ul className="team-runs">
    {props.runs.slice(0, RUNS_SHOWN).map((run) => <li key={run.key}>
      <span className="status-chip"><StatusIcon tone={run.tone} />{run.label}</span>
      <div className="team-run-main">
        <p>{run.changeExists
          ? <a href={routeHref({ view: "change", projectId: run.projectId, taskId: run.taskId })} title="Open the change and its terminals">{run.changeTitle}</a>
          : run.changeTitle}{run.pullRequest ? <span className="quiet"> {run.pullRequest}</span> : null}</p>
        <p className="field-hint">{run.projectName} · {run.stepTitle}</p>
        {run.evidence ? <p className="team-run-evidence">{run.evidence}</p> : null}
      </div>
      <Elapsed since={run.atEpochMs} now={props.now} />
    </li>)}
  </ul>;
}

/** The settings form, started from the agent as it was when it opened. */
function AgentEditor(props: { agent: TeamAgentDto; revision: number; port: TeamPort; connected: boolean }) {
  const { agent, port } = props;
  const [base, setBase] = useState(() => ({ draft: draftOf(agent), revision: props.revision }));
  const [saved, setSaved] = useState(false);
  // Right after a save the listed agent is still the one from before it.
  const changedElsewhere = props.revision > base.revision && !sameDraft(draftOf(agent), base.draft);
  // The list's revision also moves when another agent changes; that does
  // not touch this one, so its save may still go through.
  const revision = changedElsewhere ? base.revision : Math.max(props.revision, base.revision);
  const restart = () => { setBase({ draft: draftOf(agent), revision: props.revision }); setSaved(false); };
  return <>
    {changedElsewhere ? <p className="access-notice" role="status">
      This agent changed on the server while this form was open. <button type="button" className="link-button" onClick={restart}>Load the current settings</button>
    </p> : null}
    <AgentForm
      key={JSON.stringify(base)}
      initial={base.draft}
      port={port}
      connected={props.connected}
      submitLabel="Save changes"
      onEdited={() => setSaved(false)}
      submit={async (draft) => {
        const result = await port.save(agent.id, draft, revision);
        if (!result.ok) return result.message;
        setBase({ draft: draftOf(result.value.agent), revision: result.value.revision });
        setSaved(true);
        return null;
      }}
    />
    {saved ? <p className="decide-done" role="status">Saved. The next check uses these settings.</p> : null}
  </>;
}

const EMPTY_DRAFT: TeamAgentDraft = { name: "", description: "", instructions: "", provider: "claude", model: null, reasoning: null, permission: "read" };

export function NewTeamAgentView(props: { agents: readonly TeamAgentDto[]; revision: number; access: TeamAccess }) {
  const { access } = props;
  const port = access.admin ? access.port : null;
  const [created, setCreated] = useState<string | null>(null);
  // Its page needs the refreshed list, which follows the save.
  const listed = created !== null && props.agents.some((agent) => agent.id === created);
  useEffect(() => {
    if (listed) window.location.hash = routeHref({ view: "teamAgent", agentId: created });
  }, [listed, created]);
  return <>
    <PageHead crumbs={[{ label: "Team" }, AGENTS_CRUMB, { label: "New agent" }]} />
    <div className="page-body team-agent">
      {created ? <StatePanel busy title="Agent created. Opening it…" /> : port ? <>
        <div className="view-title team-title"><h2>New agent</h2></div>
        <AgentForm
          initial={EMPTY_DRAFT}
          port={port}
          connected={access.connected}
          submitLabel="Create agent"
          submit={async (draft) => {
            const result = await port.save(null, draft, props.revision);
            if (!result.ok) return result.message;
            setCreated(result.value.agent.id);
            return null;
          }}
        />
      </> : <StatePanel title="Only an admin can add agents">
        <p>This device can view the agents but not change them.</p>
        <p><a href={routeHref({ view: "teamAgents" })}>Back to the agents</a></p>
      </StatePanel>}
    </div>
  </>;
}

/** The levels `model` offers on this program; its own list when it has one. */
function reasoningLevels(runtime: SetupAgent | undefined, model: string | null): readonly string[] {
  const levels = runtime?.modelReasoning.find((entry) => entry.model === (model ?? "default"))?.reasoning ?? runtime?.reasoning ?? [];
  return levels.filter((level) => level !== "default");
}

function AgentForm(props: {
  initial: TeamAgentDraft;
  port: TeamPort;
  connected: boolean;
  submitLabel: string;
  /** Null when it was saved, else what to tell the person. */
  submit: (draft: TeamAgentDraft) => Promise<string | null>;
  onEdited?: () => void;
}) {
  const { port } = props;
  const [draft, setDraft] = useState(props.initial);
  const [runtimes, setRuntimes] = useState<readonly SetupAgent[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const id = useId();
  useEffect(() => {
    if (!props.connected) return;
    let current = true;
    void port.runtimes().then((result) => { if (current && result.ok) setRuntimes(result.value.agents); });
    return () => { current = false; };
  }, [port, props.connected]);

  const edit = (change: Partial<TeamAgentDraft>) => {
    setDraft((value) => ({ ...value, ...change }));
    setError(null);
    props.onEdited?.();
  };
  const runtime = runtimes.find((entry) => entry.agentId === draft.provider);
  const models = (runtime?.models ?? []).filter((model) => model !== "default");
  const levels = reasoningLevels(runtime, draft.model);
  const submit = () => {
    if (busy) return;
    const problem = draftProblem(draft);
    if (problem) { setError(problem); return; }
    setBusy(true);
    void props.submit(draft).then((message) => { setBusy(false); setError(message); });
  };
  return <form className="access-form team-form" onSubmit={(event) => { event.preventDefault(); submit(); }}>
    <label htmlFor={`${id}-name`}>Name</label>
    <input id={`${id}-name`} value={draft.name} maxLength={TEAM_AGENT_LIMITS.name} autoComplete="off" disabled={busy} onChange={(event) => edit({ name: event.target.value })} />
    <label htmlFor={`${id}-description`}>Description</label>
    <input id={`${id}-description`} value={draft.description} maxLength={TEAM_AGENT_LIMITS.description} autoComplete="off" disabled={busy} onChange={(event) => edit({ description: event.target.value })} />
    <label htmlFor={`${id}-instructions`}>Instructions</label>
    <textarea id={`${id}-instructions`} className="setup-select team-instructions-input" rows={12} value={draft.instructions} disabled={busy} aria-describedby={`${id}-instructions-hint`} onChange={(event) => edit({ instructions: event.target.value })} />
    <p id={`${id}-instructions-hint`} className="field-hint">Plain text the agent is given with every step it works on. The step's own completion rule still says when it passes.</p>
    <div className="setup-selects team-selects">
      <label htmlFor={`${id}-engine`}>Engine</label>
      <select id={`${id}-engine`} className="setup-select" value={draft.provider} disabled={busy} onChange={(event) => edit({ provider: event.target.value === "codex" ? "codex" : "claude", model: null, reasoning: null })}>
        {(["claude", "codex"] as const).map((provider) => <option key={provider} value={provider}>{providerLabel(provider)}</option>)}
      </select>
      <label htmlFor={`${id}-model`}>Model</label>
      <select id={`${id}-model`} className="setup-select" value={draft.model ?? ""} disabled={busy} onChange={(event) => edit({ model: event.target.value || null, reasoning: null })}>
        <option value="">Default</option>
        {[...new Set([...(draft.model ? [draft.model] : []), ...models])].map((model) => <option key={model} value={model}>{model}</option>)}
      </select>
      <label htmlFor={`${id}-reasoning`}>Reasoning</label>
      <select id={`${id}-reasoning`} className="setup-select" value={draft.reasoning ?? ""} disabled={busy} onChange={(event) => edit({ reasoning: (event.target.value || null) as TeamAgentDraft["reasoning"] })}>
        <option value="">Default</option>
        {[...new Set([...(draft.reasoning ? [draft.reasoning] : []), ...levels])].map((level) => <option key={level} value={level}>{level}</option>)}
      </select>
    </div>
    {runtime && !runtime.usable ? <p className="access-notice" role="status">{runtime.label} is not ready on this server, so this agent cannot work yet. <a href={routeHref({ view: "teamRuntimes" })}>See Runtimes</a></p> : null}
    <fieldset className="setup-fieldset team-permissions">
      <legend>Permission</legend>
      <ul className="setup-options">
        {TEAM_AGENT_PERMISSIONS.map((level) => <li key={level.id}>
          <label className="setup-option setup-template">
            <input type="radio" name={`${id}-permission`} checked={draft.permission === level.id} disabled={busy || !level.available} onChange={() => { if (level.id === "read" || level.id === "run" || level.id === "write") edit({ permission: level.id }); }} />
            <span><strong>{level.label}</strong><span className="field-hint">{level.available ? level.description : `${level.description} Not available yet.`}</span></span>
          </label>
        </li>)}
      </ul>
    </fieldset>
    {error ? <p className="access-error" role="alert">{error}</p> : null}
    <div className="access-actions">
      <button type="submit" className="button primary" disabled={busy || !props.connected || sameDraft(draft, props.initial)} aria-busy={busy || undefined}>{busy ? "Saving…" : props.submitLabel}</button>
    </div>
  </form>;
}

function DeleteAgent(props: { agent: TeamAgentDto; revision: number; port: TeamPort; connected: boolean }) {
  const { agent } = props;
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const inUse = agent.attachments.length > 0;
  const remove = () => {
    setBusy(true);
    setError(null);
    void props.port.remove(agent.id, props.revision).then((result) => {
      setBusy(false);
      if (result.ok) window.location.hash = routeHref({ view: "teamAgents" });
      else setError(result.message);
    });
  };
  return <section className="detail-section">
    <h3 className="section-title">Delete</h3>
    {inUse ? <p className="quiet">The steps above still name this agent. Choose another agent for them in the Playbook, then it can be deleted.</p> : null}
    {error ? <p className="access-error" role="alert">{error}</p> : null}
    <div className="access-actions">
      {confirming ? <>
        <button type="button" className="button danger" disabled={busy || !props.connected} onClick={remove}>{busy ? "Deleting…" : `Delete ${cleanLine(agent.name, 80)}`}</button>
        <button type="button" className="button" disabled={busy} onClick={() => setConfirming(false)}>Cancel</button>
      </> : <button type="button" className="button danger" disabled={inUse || !props.connected} onClick={() => setConfirming(true)}>Delete agent</button>}
    </div>
  </section>;
}
