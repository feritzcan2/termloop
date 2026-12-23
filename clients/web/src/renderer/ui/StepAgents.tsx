import { useEffect, useState } from "react";
import type { PlaybookDto, TeamAgentDto } from "@termloop/contract/current";
import { agentDecides } from "../model/workflow-facts.js";
import { stepName } from "../model/workflow-exits.js";
import { environmentWaits, githubWaits, type AgentsReadiness } from "../state/agents-readiness.js";
import type { GitHubAppStatus } from "../state/github-app.js";
import { routeHref } from "../state/route.js";
import type { RunEnvironmentStatus } from "../state/run-environment.js";
import type { GitHubAppAccess } from "./GitHubApp.js";
import { RUN_ENVIRONMENT_SECTION_ID, type RunEnvironmentAccess } from "./RunEnvironment.js";

type StepAgentsProps = Readonly<{
  projectId: string;
  playbook: PlaybookDto | null;
  agents: readonly TeamAgentDto[] | undefined;
  runEnvironment: RunEnvironmentAccess | undefined;
  github: GitHubAppAccess | undefined;
  /** Moves when the run environment was saved on this page. */
  environmentSaves: number;
}>;

/** Whether these settings let the workflow's agents work. The steps
    themselves are on the Workflow page. */
export function StepAgentsSection(props: StepAgentsProps) {
  const count = props.playbook?.milestones.length ?? 0;
  return <section className="detail-section">
    <h3 className="section-title">Workflow</h3>
    <p>{count ? `${count} ${count === 1 ? "step" : "steps"}. ` : "No steps yet. "}<a href={routeHref({ view: "workflow", projectId: props.projectId })}>Open the workflow</a></p>
    {count ? <Readiness {...props} playbook={props.playbook!} /> : null}
  </section>;
}

/** Reads what the steps' agents need, and only when one needs it. A failed
    read warns about nothing: the sections it belongs to say so themselves. */
function Readiness(props: StepAgentsProps & Readonly<{ playbook: PlaybookDto }>) {
  const { projectId, playbook, agents, runEnvironment, github, environmentSaves } = props;
  const [environmentStatus, setEnvironmentStatus] = useState<RunEnvironmentStatus | null>(null);
  const [githubStatus, setGithubStatus] = useState<GitHubAppStatus | null>(null);
  const steps = playbook.milestones.filter(agentDecides);
  const fixed = steps.filter((step) => step.fixerTeamAgentId);
  const running = steps.filter((step) => agents?.find((agent) => agent.id === step.teamAgentId)?.permission === "run");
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
  return <StepAgentWarnings projectId={projectId} fixed={fixed.map(stepName)} running={running.map(stepName)} readiness={{ environment: environmentStatus, github: githubStatus }} />;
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

/** What keeps the steps' agents waiting, or from running anything. */
export function StepAgentWarnings(props: { projectId: string; fixed: readonly string[]; running: readonly string[]; readiness: AgentsReadiness }) {
  const { environment, github } = props.readiness;
  const environmentReasons = environmentWaits(environment);
  const githubReasons = githubWaits(props.projectId, github);
  const off = environment?.configuration.enabled && environment.configuration.fixerAttemptsMax === 0
    ? ["Fix attempts is 0 in the run environment, which turns fixing off."] : [];
  const fixer = [...environmentReasons, ...off];
  const readsOnly = environment !== null && !environment.configuration.enabled;
  return <>
    {props.running.length && readsOnly ? <p className="field-hint">The answering agent only reads at {props.running.join(", ")}, because this Project has no <RunEnvironmentLink /> turned on. It runs no tests there.</p> : null}
    {props.running.length && !readsOnly && environmentReasons.length ? <div className="access-notice step-agents-warning" role="status">
      <p>The answering agent runs commands, so these steps would wait: {props.running.join(", ")}.</p>
      <ul>{environmentReasons.map((reason) => <li key={reason}>{reason} <RunEnvironmentLink /></li>)}</ul>
    </div> : null}
    {props.fixed.length && (fixer.length || githubReasons.length) ? <div className="access-notice step-agents-warning" role="status">
      <p>The agent that writes cannot run yet at: {props.fixed.join(", ")}.</p>
      <ul>
        {fixer.map((reason) => <li key={reason}>{reason} <RunEnvironmentLink /></li>)}
        {githubReasons.map((reason) => <li key={reason}>{reason} <a href={routeHref({ view: "github" })}>GitHub</a></li>)}
      </ul>
    </div> : null}
  </>;
}
