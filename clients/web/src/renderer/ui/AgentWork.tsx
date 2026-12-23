import { useCallback, useEffect, useId, useState } from "react";
import type { AgentWorkDto } from "@termloop/contract/current";
import { cleanLine } from "../model/untrusted.js";
import { trackedBranches, workView, type WorkView } from "../model/work-model.js";
import { WORK_LIMITS, workDraftProblem, type AgentWorkPort, type WorkDraft } from "../state/agent-work.js";
import { routeHref } from "../state/route.js";
import type { TeamsProjectSnapshot, TeamsSnapshot } from "../state/teams-snapshot.js";
import { StatusIcon } from "./icons.js";
import { Elapsed, PageHead, StatePanel } from "./parts.js";

/** What this connection may do with work requests. */
export type AgentWorkAccess = Readonly<{ port: AgentWorkPort | null; admin: boolean; connected: boolean }>;

/** What the server said about each Project's requests. */
type Lists = Readonly<Record<string, readonly AgentWorkDto[]>>;

/** The work people asked agents for, in every Project, and the form an admin
    asks for more with. */
export function AgentWorkView(props: { snapshot: TeamsSnapshot; access: AgentWorkAccess; now: number }) {
  const { snapshot, access } = props;
  const { port, connected } = access;
  const [lists, setLists] = useState<Lists | null>(null);
  const [error, setError] = useState<string | null>(null);
  const projectIds = snapshot.projects.map((project) => project.project.id).join("\n");
  const load = useCallback(async () => {
    if (!port || !connected) return null;
    const ids = projectIds.split("\n").filter(Boolean);
    return Promise.all(ids.map(async (id) => [id, await port.list(id)] as const));
  }, [port, connected, projectIds]);
  // Each change the server reports brings a new snapshot, and so a new look.
  useEffect(() => {
    let current = true;
    void load().then((results) => {
      if (!current || !results) return;
      setLists((known) => Object.fromEntries(results.map(([id, result]) => [id, result.ok ? result.value : known?.[id] ?? []])));
      setError(results.map(([, result]) => result.ok ? null : result.message).find((message) => message !== null) ?? null);
    });
    return () => { current = false; };
  }, [load, snapshot.observedAtEpochMs]);
  const put = (work: AgentWorkDto) => setLists((known) => {
    const list = known?.[work.projectId] ?? [];
    return { ...known, [work.projectId]: list.some((value) => value.id === work.id) ? list.map((value) => value.id === work.id ? work : value) : [work, ...list] };
  });
  return <>
    <PageHead crumbs={[{ label: "Agent work" }]} />
    <h2 className="visually-hidden">Agent work</h2>
    {!port ? <div className="page-body"><StatePanel title="Not available here"><p>This source takes no work requests.</p></StatePanel></div> : <div className="work-layout">
      <section className="work-list" aria-labelledby="work-requests">
        <header className="group-head"><h3 id="work-requests">Requests</h3></header>
        {error ? <p className="access-error" role="alert">{error}</p> : null}
        {lists === null
          ? error ? null : <p className="quiet" role="status">Loading…</p>
          : <WorkList work={workViews(lists, snapshot)} now={props.now} port={access.admin ? port : null} connected={connected} onChanged={put} />}
      </section>
      <div className="work-form">
        {access.admin ? <NewWork snapshot={snapshot} port={port} connected={connected} onStarted={put} /> : <p className="field-hint">Only an admin can ask agents for work.</p>}
      </div>
    </div>}
  </>;
}

/** Every Project's requests, the newest first. */
function workViews(lists: Lists, snapshot: TeamsSnapshot): WorkView[] {
  return snapshot.projects
    .flatMap((project) => (lists[project.project.id] ?? []).map((work) => workView(work, project)))
    .sort((left, right) => right.createdAtEpochMs - left.createdAtEpochMs);
}

/** `port` is null for a device that may only look. */
export function WorkList(props: { work: readonly WorkView[]; now: number; port: AgentWorkPort | null; connected: boolean; onChanged: (work: AgentWorkDto) => void }) {
  if (!props.work.length) return <p className="quiet">Nobody has asked an agent for work yet.</p>;
  return <ul className="rows">
    {props.work.map((work) => <li key={`${work.projectId}:${work.id}`} className="work-row">
      <span className="status-chip" title={work.label}><StatusIcon tone={work.tone} /></span>
      <div className="work-main">
        <p>{work.taskId ? <a className="work-title" href={routeHref({ view: "change", projectId: work.projectId, taskId: work.taskId })}>{work.title}</a> : <strong className="work-title">{work.title}</strong>}</p>
        <p className="field-hint">{work.label} · {work.agentName}, from {work.baseBranch} · asked by {work.askedBy}</p>
        {work.detail ? <p className="team-run-evidence">{work.detail}</p> : null}
        {work.branch || work.pullRequest ? <p className="field-hint">
          {work.pullRequest ? <>Pull request {work.pullRequest.url
            ? <a href={work.pullRequest.url} target="_blank" rel="noopener noreferrer nofollow">{work.pullRequest.label}</a>
            : work.pullRequest.label}{work.branch ? " · " : ""}</> : null}
          {work.branch ? <span className="mono">{work.branch}{work.pushedCommit ? ` (${work.pushedCommit})` : ""}</span> : null}
        </p> : null}
        {work.commands ? <p className="field-hint">{work.commands}</p> : null}
        <details><summary>What was asked</summary><pre className="team-instructions">{work.instructions}</pre></details>
        {props.port && work.cancellable ? <CancelWork work={work} port={props.port} connected={props.connected} onChanged={props.onChanged} /> : null}
      </div>
      <span className="work-side"><span>{work.projectName}</span><Elapsed since={work.createdAtEpochMs} now={props.now} /></span>
    </li>)}
  </ul>;
}

function CancelWork(props: { work: WorkView; port: AgentWorkPort; connected: boolean; onChanged: (work: AgentWorkDto) => void }) {
  const { work } = props;
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const cancel = () => {
    if (busy || !work.cancellable) return;
    setBusy(true);
    setError(null);
    void props.port.cancel(work.projectId, work.id, work.cancellable).then((result) => {
      setBusy(false);
      if (result.ok) props.onChanged(result.value);
      else setError(result.message);
    });
  };
  return <>
    <button type="button" className="button small" disabled={busy || !props.connected} aria-busy={busy || undefined} aria-label={`Cancel ${work.title}`} onClick={cancel}>{busy ? "Cancelling…" : "Cancel"}</button>
    {error ? <p className="access-error" role="alert">{error}</p> : null}
  </>;
}

/** Works without a secure context too, which `crypto.randomUUID` does not. */
function newRequestId(): string {
  return [...crypto.getRandomValues(new Uint8Array(16))].map((byte) => byte.toString(16).padStart(2, "0")).join("");
}

const NO_PROJECTS_NOTE = "No Project tracks a branch yet. Connect a pull request source to one first.";

export function NewWork(props: { snapshot: TeamsSnapshot; port: AgentWorkPort; connected: boolean; onStarted: (work: AgentWorkDto) => void }) {
  const { snapshot } = props;
  const id = useId();
  const projects = snapshot.projects.filter((project) => trackedBranches(project).length > 0);
  const agents = (snapshot.teamAgents?.agents ?? []).filter((agent) => agent.permission === "write");
  const [chosen, setChosen] = useState({ projectId: "", baseBranch: "", teamAgentId: "" });
  const [title, setTitle] = useState("");
  const [instructions, setInstructions] = useState("");
  // Kept until an attempt is accepted or the form edited, so that sending an
  // unanswered one again cannot ask twice.
  const [requestId, setRequestId] = useState(() => newRequestId());
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [started, setStarted] = useState(false);
  // A choice the server no longer offers falls back to the first one.
  const project: TeamsProjectSnapshot | undefined = projects.find((value) => value.project.id === chosen.projectId) ?? projects[0];
  const branches = project ? trackedBranches(project) : [];
  const baseBranch = branches.find((branch) => branch === chosen.baseBranch) ?? branches[0] ?? "";
  const agent = agents.find((value) => value.id === chosen.teamAgentId) ?? agents[0];
  if (!project) return <p className="access-notice" role="status">{NO_PROJECTS_NOTE}</p>;
  if (!agent) return <p className="access-notice" role="status">No agent may write code yet. Give one the "Write code" permission first. <a href={routeHref({ view: "teamAgents" })}>See the agents</a></p>;
  const edited = () => {
    setRequestId(newRequestId());
    setError(null);
    setStarted(false);
  };
  const choose = (change: Partial<typeof chosen>) => { setChosen((value) => ({ ...value, ...change })); edited(); };
  const submit = () => {
    if (busy) return;
    const draft: WorkDraft = { projectId: project.project.id, baseBranch, title, instructions, teamAgentId: agent.id };
    const problem = workDraftProblem(draft);
    if (problem) { setError(problem); return; }
    setBusy(true);
    setError(null);
    void props.port.start(requestId, draft).then((result) => {
      setBusy(false);
      if (!result.ok) { setError(result.message); return; }
      setTitle("");
      setInstructions("");
      edited();
      setStarted(true);
      props.onStarted(result.value);
    });
  };
  return <section className="detail-section">
    <h3 className="section-title">New work</h3>
    <p className="terminal-notice" role="note">Everyone on this server sees the request, and the pull request quotes it. <strong>Write no secrets in it.</strong></p>
    <form className="access-form team-form" onSubmit={(event) => { event.preventDefault(); submit(); }}>
      <div className="setup-selects team-selects">
        <label htmlFor={`${id}-project`}>Project</label>
        <select id={`${id}-project`} className="setup-select" value={project.project.id} disabled={busy} onChange={(event) => choose({ projectId: event.target.value })}>
          {projects.map((value) => <option key={value.project.id} value={value.project.id}>{cleanLine(value.project.name, 120) || "Unnamed Project"}</option>)}
        </select>
        <label htmlFor={`${id}-branch`}>Base branch</label>
        <select id={`${id}-branch`} className="setup-select" value={baseBranch} disabled={busy} onChange={(event) => choose({ baseBranch: event.target.value })}>
          {branches.map((branch) => <option key={branch} value={branch}>{cleanLine(branch, 255)}</option>)}
        </select>
        <label htmlFor={`${id}-agent`}>Agent</label>
        <select id={`${id}-agent`} className="setup-select" value={agent.id} disabled={busy} onChange={(event) => choose({ teamAgentId: event.target.value })}>
          {agents.map((value) => <option key={value.id} value={value.id}>{cleanLine(value.name, 80) || "Unnamed agent"}</option>)}
        </select>
      </div>
      <label htmlFor={`${id}-title`}>Title</label>
      <input id={`${id}-title`} value={title} maxLength={WORK_LIMITS.titleCharacters} autoComplete="off" disabled={busy} onChange={(event) => { setTitle(event.target.value); edited(); }} />
      <label htmlFor={`${id}-instructions`}>What should be done</label>
      <textarea id={`${id}-instructions`} className="setup-select team-instructions-input" rows={8} value={instructions} disabled={busy} aria-describedby={`${id}-instructions-hint`} onChange={(event) => { setInstructions(event.target.value); edited(); }} />
      <p id={`${id}-instructions-hint`} className="field-hint">The server opens a pull request against {cleanLine(baseBranch, 255)}.</p>
      {error ? <p className="access-error" role="alert">{error}</p> : null}
      <div className="access-actions">
        <button type="submit" className="button primary" disabled={busy || !props.connected} aria-busy={busy || undefined}>{busy ? "Asking…" : "Start work"}</button>
      </div>
      {started ? <p className="decide-done" role="status">Asked. It is in the list.</p> : null}
    </form>
  </section>;
}
