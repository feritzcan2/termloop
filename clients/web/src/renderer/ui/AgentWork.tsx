import { useId, useState } from "react";
import type { AgentWorkDto, AgentWorkState } from "@termloop/contract/current";
import { cleanLine } from "../model/untrusted.js";
import { trackedBranches } from "../model/work-model.js";
import { WORK_LIMITS, workDraftProblem, type AgentWorkPort, type WorkDraft } from "../state/agent-work.js";
import { runsRoute } from "../state/project-choice.js";
import { routeHref } from "../state/route.js";
import type { TeamsProjectSnapshot, TeamsSnapshot } from "../state/teams-snapshot.js";
import { PageHead, StatePanel } from "./parts.js";

/** What this connection may do with work requests. */
export type AgentWorkAccess = Readonly<{ port: AgentWorkPort | null; admin: boolean; connected: boolean }>;

/** The form an admin gives an agent work with. */
export function NewWorkView(props: { snapshot: TeamsSnapshot; access: AgentWorkAccess; /** The chosen Project, asked first. */ projectId?: string | null }) {
  const { port, admin, connected } = props.access;
  const runsHref = routeHref(runsRoute(props.projectId ?? null));
  return <>
    <PageHead crumbs={[{ label: "Runs", href: runsHref }, { label: "Give an agent work" }]} />
    <div className="page-body new-work">
      {!port ? <StatePanel title="Not available here"><p>This source takes no work requests.</p></StatePanel>
        : admin ? <NewWork snapshot={props.snapshot} port={port} connected={connected} projectId={props.projectId ?? undefined} />
          : <StatePanel title="Only an admin can ask agents for work"><p>This device can only view.</p><p><a href={runsHref}>Back to the runs</a></p></StatePanel>}
    </div>
  </>;
}

/** Cancels work that has not ended, if it still is what the person saw. */
export function CancelWork(props: { title: string; projectId: string; id: string; state: AgentWorkState; port: AgentWorkPort; connected: boolean; onChanged: () => void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const cancel = () => {
    if (busy) return;
    setBusy(true);
    setError(null);
    void props.port.cancel(props.projectId, props.id, props.state).then((result) => {
      setBusy(false);
      if (result.ok) props.onChanged();
      else setError(result.message);
    });
  };
  return <>
    {error ? <p className="field-hint over" role="alert">{error}</p> : null}
    <button type="button" className="button" disabled={busy || !props.connected} aria-busy={busy || undefined} aria-label={`Cancel ${props.title}`} onClick={cancel}>{busy ? "Cancelling…" : "Cancel"}</button>
  </>;
}

/** Works without a secure context too, which `crypto.randomUUID` does not. */
function newRequestId(): string {
  return [...crypto.getRandomValues(new Uint8Array(16))].map((byte) => byte.toString(16).padStart(2, "0")).join("");
}

const NO_PROJECTS_NOTE = "No Project tracks a branch yet. Connect a pull request source to one first.";

export function NewWork(props: { snapshot: TeamsSnapshot; port: AgentWorkPort; connected: boolean; projectId?: string | undefined }) {
  const { snapshot } = props;
  const id = useId();
  const projects = snapshot.projects.filter((project) => trackedBranches(project).length > 0);
  const agents = (snapshot.teamAgents?.agents ?? []).filter((agent) => agent.permission === "write");
  const [chosen, setChosen] = useState({ projectId: props.projectId ?? "", baseBranch: "", teamAgentId: "" });
  const [title, setTitle] = useState("");
  const [instructions, setInstructions] = useState("");
  // Kept until an attempt is accepted or the form edited, so that sending an
  // unanswered one again cannot ask twice.
  const [requestId, setRequestId] = useState(() => newRequestId());
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [started, setStarted] = useState<AgentWorkDto | null>(null);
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
    setStarted(null);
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
      setStarted(result.value);
    });
  };
  return <section className="detail-section">
    <h2 className="section-title">Give an agent work</h2>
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
      {started ? <p className="decide-done" role="status">Asked. <a href={routeHref({ view: "run", run: { projectId: started.projectId, kind: "work", id: started.id } })}>See its run</a></p> : null}
    </form>
  </section>;
}
