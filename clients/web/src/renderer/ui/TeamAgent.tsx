import { useEffect, useState } from "react";
import type { PlaybookEvaluationRecordDto, TeamAgentDto } from "@termloop/contract/current";
import { READING_TOOLS_ONLY } from "../model/outside-tools.js";
import { askAboutAgents, fixerRuns, latestVerdicts, recordedRuns, type AgentRunView } from "../model/team-model.js";
import { cleanLine } from "../model/untrusted.js";
import { agentFacts } from "../model/workflow-facts.js";
import { routeHref } from "../state/route.js";
import { TEAM_AGENT_PERMISSIONS, type TeamPort } from "../state/team.js";
import type { TeamsSnapshot } from "../state/teams-snapshot.js";
import { StatusIcon } from "./icons.js";
import { Elapsed, loadedFrom, PageHead, type Crumb, type Loaded } from "./parts.js";
import { FactList } from "./WorkflowStep.js";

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

/** One agent: its settings, the steps it works at and what it did. */
export function TeamAgentView(props: { agent: TeamAgentDto; snapshot: TeamsSnapshot; access: TeamAccess; now: number }) {
  const { agent, access, snapshot } = props;
  const name = cleanLine(agent.name, 80);
  const askHref = access.admin ? askAboutAgents(snapshot, agent) : null;
  return <>
    <PageHead crumbs={[{ label: "Team" }, AGENTS_CRUMB, { label: name }]}>
      {askHref ? <a className="button" href={askHref}>Ask to change this</a> : null}
    </PageHead>
    <h2 className="visually-hidden">{name}</h2>
    <div className="page-body team-agent">
      <section className="detail-section">
        <h3 className="section-title">Settings</h3>
        <FactList facts={agentFacts(agent)} />
        <p className="field-hint team-note">{TEAM_AGENT_PERMISSIONS.find((level) => level.id === agent.permission)?.description}</p>
        {agent.outsideTools?.length ? <p className="field-hint team-note">{READING_TOOLS_ONLY}</p> : null}
      </section>
      <Attachments agent={agent} />
      <Runs agent={agent} snapshot={snapshot} access={access} now={props.now} />
    </div>
  </>;
}

function Attachments(props: { agent: TeamAgentDto }) {
  const { agent } = props;
  return <section className="detail-section">
    <h3 className="section-title">Steps</h3>
    {agent.attachments.length ? <ul className="team-list">
      {agent.attachments.map((attachment) => <li key={`${attachment.projectId}:${attachment.pipelineName}:${attachment.milestoneId}:${attachment.role ?? ""}`}>
        <a href={routeHref({ view: "workflow", projectId: attachment.projectId })}>{cleanLine(attachment.projectName, 120)}</a>
        <span>{attachment.role === "fixes" ? "Works after a no at " : attachment.role === "acts" ? "Acts outside TermLoop after " : "Answers "}{cleanLine(attachment.milestoneTitle, 120)}</span>
        {attachment.active ? null : <span className="quiet">In {cleanLine(attachment.pipelineName, 80)}, not in use</span>}
      </li>)}
    </ul> : <p className="quiet">No step uses this agent yet.</p>}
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
        <p className="field-hint">{run.projectName} · {run.stepTitle}{run.commands ? ` · ${run.commands}` : null}</p>
        {run.evidence ? <p className="team-run-evidence">{run.evidence}</p> : null}
      </div>
      <Elapsed since={run.atEpochMs} now={props.now} />
    </li>)}
  </ul>;
}
