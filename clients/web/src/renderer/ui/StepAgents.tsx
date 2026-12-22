import { useEffect, useId, useState } from "react";
import type { PlaybookDto, PlaybookMilestoneDto, TeamAgentDto } from "@termloop/contract/current";
import { checkLabel } from "../model/change-model.js";
import { permissionLabel } from "../model/team-model.js";
import { cleanLine } from "../model/untrusted.js";
import type { GitHubAppStatus } from "../state/github-app.js";
import type { ProjectSettingsPort } from "../state/project-settings.js";
import { routeHref } from "../state/route.js";
import type { RunEnvironmentStatus } from "../state/run-environment.js";
import {
  agentDecides, environmentWaits, githubWaits, sameChoices, stepAgentChoices, stepAgentsProblem,
  type StepAgentChoices, type StepAgents, type StepAgentsReadiness,
} from "../state/step-agents.js";
import type { GitHubAppAccess } from "./GitHubApp.js";
import { RUN_ENVIRONMENT_SECTION_ID, type RunEnvironmentAccess } from "./RunEnvironment.js";

export const DEFAULT_AGENT = "Project default agent";
const NO_FIXER = "No fixer";

/** The active Playbook's steps with the agents they name. Everyone sees
    them; `edit` lets an admin choose others. */
export function StepAgentsSection(props: {
  projectId: string;
  playbook: PlaybookDto | null;
  /** Absent when the server's agents could not be read. */
  agents: readonly TeamAgentDto[] | undefined;
  edit: Readonly<{ port: ProjectSettingsPort; connected: boolean }> | null;
  runEnvironment: RunEnvironmentAccess | undefined;
  github: GitHubAppAccess | undefined;
  /** Moves when the run environment was saved on this page. */
  environmentSaves: number;
}) {
  const { projectId, playbook, agents, edit } = props;
  const saved = playbook ? stepAgentChoices(playbook) : {};
  return <section className="detail-section">
    <h3 className="section-title">Steps and agents</h3>
    {!playbook?.milestones.length ? <p className="quiet">This Project has no Playbook steps yet.</p> : <>
      <p className="field-hint">The deciding agent checks a change at its step and says whether it passes.</p>
      <p className="field-hint">The fixer runs when the deciding agent blocks a change: it pushes a commit as the server's GitHub App, and that fix is judged again.</p>
      <p className="field-hint">A fixer needs the server's <a href={routeHref({ view: "github" })}>GitHub App</a> with write access to contents, and a <RunEnvironmentLink /> that is turned on.</p>
      {edit && agents
        ? <StepAgentsForm projectId={projectId} playbook={playbook} agents={agents} port={edit.port} connected={edit.connected} runEnvironment={props.runEnvironment} github={props.github} environmentSaves={props.environmentSaves} />
        : <>
          <ol className="step-agents">
            {playbook.milestones.map((milestone, index) => <StepRow key={milestone.id} milestone={milestone} index={index}>
              {saved[milestone.id] ? <StepFacts chosen={saved[milestone.id]!} agents={agents ?? []} /> : null}
            </StepRow>)}
          </ol>
          <Warnings projectId={projectId} playbook={playbook} choices={saved} agents={agents ?? []} runEnvironment={props.runEnvironment} github={props.github} environmentSaves={props.environmentSaves} />
          <p className="field-hint">{edit ? "The server's agents could not be read, so the steps cannot be changed here now." : "Only an admin can change which agents a step uses."}</p>
        </>}
    </>}
  </section>;
}

/** The page's address is its route, so this moves there without a link. */
function RunEnvironmentLink() {
  return <a href={`#${RUN_ENVIRONMENT_SECTION_ID}`} onClick={(event) => {
    event.preventDefault();
    const section = document.getElementById(RUN_ENVIRONMENT_SECTION_ID);
    section?.scrollIntoView();
    section?.focus({ preventScroll: true });
  }}>run environment</a>;
}

function stepTitle(milestone: PlaybookMilestoneDto): string {
  return cleanLine(milestone.title, 120) || "Untitled step";
}

function decidedHow(milestone: PlaybookMilestoneDto): string {
  if (!agentDecides(milestone)) return `Decided by a check: ${checkLabel(milestone)}`;
  return milestone.gate === "human"
    ? `Decided by an agent, which looks for the approval of ${cleanLine(milestone.approver, 80) || "a person"}`
    : "Decided by an agent";
}

function StepRow(props: { milestone: PlaybookMilestoneDto; index: number; children: React.ReactNode }) {
  return <li>
    <p><span className="path-index">{props.index + 1}.</span> <strong>{stepTitle(props.milestone)}</strong></p>
    <p className="field-hint">{decidedHow(props.milestone)}</p>
    {props.children}
  </li>;
}

function agentLabel(agent: TeamAgentDto): string {
  return `${cleanLine(agent.name, 80) || "Unnamed agent"} (${permissionLabel(agent.permission)})`;
}

function StepFacts(props: { chosen: StepAgents; agents: readonly TeamAgentDto[] }) {
  const named = (id: string | null, none: string) => {
    if (id === null) return none;
    const agent = props.agents.find((value) => value.id === id);
    return agent ? <a href={routeHref({ view: "teamAgent", agentId: agent.id })}>{agentLabel(agent)}</a> : cleanLine(id, 80);
  };
  return <dl className="path-facts">
    <div><dt>Deciding agent</dt><dd>{named(props.chosen.decides, DEFAULT_AGENT)}</dd></div>
    <div><dt>Fixer</dt><dd>{named(props.chosen.fixes, NO_FIXER)}</dd></div>
  </dl>;
}

/** One of a step's agents, chosen from the ones its role takes. */
export function AgentSelect(props: { id: string; label: string; step: string; none: string; value: string | null; offered: readonly TeamAgentDto[]; agents: readonly TeamAgentDto[]; disabled: boolean; onChange: (id: string | null) => void }) {
  const { value, offered } = props;
  // What the step names now stays visible even when it could not be chosen.
  const misfit = value !== null && !offered.some((agent) => agent.id === value) ? props.agents.find((agent) => agent.id === value) ?? value : null;
  return <>
    <label htmlFor={props.id}>{props.label}<span className="visually-hidden"> of {props.step}</span></label>
    <select id={props.id} className="setup-select" value={value ?? ""} disabled={props.disabled} onChange={(event) => props.onChange(event.target.value || null)}>
      <option value="">{props.none}</option>
      {misfit === null ? null : <option value={value!}>{typeof misfit === "string" ? `${cleanLine(misfit, 80)} (not on this server)` : agentLabel(misfit)}</option>}
      {offered.map((agent) => <option key={agent.id} value={agent.id}>{agentLabel(agent)}</option>)}
    </select>
  </>;
}

type WarningProps = Readonly<{
  projectId: string;
  playbook: PlaybookDto;
  agents: readonly TeamAgentDto[];
  runEnvironment: RunEnvironmentAccess | undefined;
  github: GitHubAppAccess | undefined;
  environmentSaves: number;
}>;

/** The choices as they were on `base` and as they are now. */
function StepAgentsForm(props: WarningProps & Readonly<{ port: ProjectSettingsPort; connected: boolean }>) {
  const { playbook, agents } = props;
  const [base, setBase] = useState(playbook);
  const [choices, setChoices] = useState(() => stepAgentChoices(playbook));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [done, setDone] = useState(false);
  const id = useId();
  const restart = (from: PlaybookDto) => { setBase(from); setChoices(stepAgentChoices(from)); };
  const unchanged = sameChoices(choices, stepAgentChoices(base));
  // Right after a save the listed Playbook is still the one from before it.
  const newer = playbook.revision > base.revision;
  if (newer && unchanged && !busy) restart(playbook);

  const edit = (milestoneId: string, change: Partial<StepAgents>) => {
    setChoices((value) => ({ ...value, [milestoneId]: { ...value[milestoneId]!, ...change } }));
    setError(null);
    setDone(false);
  };
  const submit = () => {
    if (busy || unchanged) return;
    const problem = stepAgentsProblem(base, choices, agents);
    if (problem) { setError(problem); return; }
    setBusy(true);
    setError(null);
    void props.port.setStepAgents(props.projectId, base.revision, choices).then((result) => {
      setBusy(false);
      if (result.ok) { restart(result.playbook); setDone(true); return; }
      setError(result.message);
      // The reload that follows a conflict then shows the current steps.
      if (result.conflict) restart(base);
    });
  };
  const judges = agents.filter((agent) => agent.permission !== "write");
  const fixers = agents.filter((agent) => agent.permission === "write");
  return <form className="step-agents-form" onSubmit={(event) => { event.preventDefault(); submit(); }}>
    {newer && !unchanged && !busy ? <p className="access-notice" role="status">
      The Playbook changed on the server while you were choosing. <button type="button" className="link-button" onClick={() => { restart(playbook); setError(null); }}>Load the current steps</button>
    </p> : null}
    {fixers.length ? null : <p className="field-hint">No agent on this server may write code, so there is no fixer to choose. <a href={routeHref({ view: "newTeamAgent" })}>Add one</a></p>}
    <ol className="step-agents">
      {base.milestones.map((milestone, index) => {
        const chosen = choices[milestone.id];
        const step = stepTitle(milestone);
        return <StepRow key={milestone.id} milestone={milestone} index={index}>
          {chosen ? <div className="setup-selects team-selects">
            <AgentSelect id={`${id}-${index}-decides`} label="Deciding agent" step={step} none={DEFAULT_AGENT} value={chosen.decides} offered={judges} agents={agents} disabled={busy} onChange={(decides) => edit(milestone.id, { decides })} />
            <AgentSelect id={`${id}-${index}-fixes`} label="Fixer" step={step} none={NO_FIXER} value={chosen.fixes} offered={fixers} agents={agents} disabled={busy} onChange={(fixes) => edit(milestone.id, { fixes })} />
          </div> : null}
        </StepRow>;
      })}
    </ol>
    <Warnings projectId={props.projectId} playbook={base} choices={choices} agents={agents} runEnvironment={props.runEnvironment} github={props.github} environmentSaves={props.environmentSaves} />
    {error ? <p className="access-error" role="alert">{error}</p> : null}
    <div className="access-actions">
      <button type="submit" className="button primary" disabled={busy || !props.connected || unchanged} aria-busy={busy || undefined}>{busy ? "Saving…" : "Save steps"}</button>
    </div>
    {done ? <p className="decide-done" role="status">Saved. The next check uses these agents.</p> : null}
  </form>;
}

/** Reads what the chosen agents need, and only when one needs it. A failed
    read warns about nothing: the sections it belongs to say so themselves. */
function Warnings(props: WarningProps & Readonly<{ choices: StepAgentChoices }>) {
  const { projectId, playbook, choices, agents, runEnvironment, github, environmentSaves } = props;
  const [environmentStatus, setEnvironmentStatus] = useState<RunEnvironmentStatus | null>(null);
  const [githubStatus, setGithubStatus] = useState<GitHubAppStatus | null>(null);
  const steps = playbook.milestones.filter((milestone) => choices[milestone.id]);
  const fixed = steps.filter((milestone) => choices[milestone.id]!.fixes !== null);
  const running = steps.filter((milestone) => agents.find((agent) => agent.id === choices[milestone.id]!.decides)?.permission === "run");
  const environmentPort = runEnvironment?.connected && (fixed.length || running.length) ? runEnvironment.port : null;
  const githubPort = github?.connected && fixed.length ? github.port : null;
  useEffect(() => {
    if (!environmentPort) return;
    let current = true;
    void environmentPort.read(projectId).then((result) => { if (current) setEnvironmentStatus(result.ok ? result.value : null); });
    return () => { current = false; };
  }, [environmentPort, projectId, environmentSaves]);
  useEffect(() => {
    if (!githubPort) return;
    let current = true;
    void githubPort.status().then((result) => { if (current) setGithubStatus(result.ok ? result.value : null); });
    return () => { current = false; };
  }, [githubPort]);
  return <StepAgentWarnings projectId={projectId} fixed={fixed.map(stepTitle)} running={running.map(stepTitle)} readiness={{ environment: environmentStatus, github: githubStatus }} />;
}

/** What would keep the chosen agents waiting. Nothing here blocks a save. */
export function StepAgentWarnings(props: { projectId: string; fixed: readonly string[]; running: readonly string[]; readiness: StepAgentsReadiness }) {
  const { environment, github } = props.readiness;
  const environmentReasons = environmentWaits(environment);
  const githubReasons = githubWaits(props.projectId, github);
  const off = environment?.configuration.enabled && environment.configuration.fixerAttemptsMax === 0
    ? ["Fix attempts is 0 in the run environment, which turns fixing off."] : [];
  const fixer = [...environmentReasons, ...off];
  return <>
    {props.running.length && environmentReasons.length ? <div className="access-notice step-agents-warning" role="status">
      <p>The deciding agent runs commands, so these steps would wait: {props.running.join(", ")}.</p>
      <ul>{environmentReasons.map((reason) => <li key={reason}>{reason} <RunEnvironmentLink /></li>)}</ul>
    </div> : null}
    {props.fixed.length && (fixer.length || githubReasons.length) ? <div className="access-notice step-agents-warning" role="status">
      <p>The fixer cannot run yet at: {props.fixed.join(", ")}.</p>
      <ul>
        {fixer.map((reason) => <li key={reason}>{reason} <RunEnvironmentLink /></li>)}
        {githubReasons.map((reason) => <li key={reason}>{reason} <a href={routeHref({ view: "github" })}>GitHub</a></li>)}
      </ul>
    </div> : null}
  </>;
}
