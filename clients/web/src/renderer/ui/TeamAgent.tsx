import type { TeamAgentDto } from "@termloop/contract/current";
import { READING_TOOLS_ONLY } from "../model/outside-tools.js";
import { askAboutAgents } from "../model/team-model.js";
import { cleanLine } from "../model/untrusted.js";
import { agentFacts } from "../model/workflow-facts.js";
import { routeHref } from "../state/route.js";
import { TEAM_AGENT_PERMISSIONS, type TeamPort } from "../state/team.js";
import type { TeamsSnapshot } from "../state/teams-snapshot.js";
import { PageHead, type Crumb } from "./parts.js";
import { RecentRuns, type RunsAccess } from "./Runs.js";
import { FactList } from "./WorkflowStep.js";

/** What the agent pages may do on this connection. */
export type TeamAccess = Readonly<{
  /** Absent when the source serves no agent reads beyond the snapshot. */
  port: TeamPort | null;
  /** The server reported this connection as full scope. */
  admin: boolean;
  connected: boolean;
}>;

export const AGENTS_CRUMB: Crumb = { label: "Agents", href: routeHref({ view: "teamAgents" }) };

/** One agent: its settings, the steps it works at and what it did. */
export function TeamAgentView(props: { agent: TeamAgentDto; snapshot: TeamsSnapshot; access: TeamAccess; runs: RunsAccess; now: number }) {
  const { agent, access, snapshot } = props;
  const name = cleanLine(agent.name, 80);
  const askHref = access.admin ? askAboutAgents(snapshot, agent) : null;
  return <>
    <PageHead crumbs={[AGENTS_CRUMB, { label: name }]}>
      {askHref ? <a className="button" href={askHref}>Ask to change this</a> : null}
    </PageHead>
    <h2 className="visually-hidden">{name}</h2>
    <div className="page-body team-agent">
      <section className="detail-section">
        <h3 className="section-title">Settings</h3>
        <FactList facts={agentFacts(agent)} />
        <p className="field-hint team-note">{TEAM_AGENT_PERMISSIONS.find((level) => level.id === agent.permission)?.description}</p>
        {agent.outsideTools?.length || agent.outsideServices?.length ? <p className="field-hint team-note">{READING_TOOLS_ONLY}</p> : null}
      </section>
      <Attachments agent={agent} />
      <section className="detail-section">
        <h3 className="section-title">Recent runs</h3>
        <RecentRuns snapshot={snapshot} access={props.runs} filter={{ agentId: agent.id }} now={props.now} empty="This agent has not run yet." />
      </section>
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
