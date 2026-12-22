import { useCallback, useEffect, useState } from "react";
import type { TeamAgentDto } from "@termloop/contract/current";
import { roleOfScope } from "../access/access-protocol.js";
import { engineLabel } from "../model/team-model.js";
import { cleanLine } from "../model/untrusted.js";
import type { IdentityState } from "../state/decision.js";
import type { TeamsSnapshot } from "../state/teams-snapshot.js";
import type { TeamRuntimes } from "../state/team.js";
import { routeHref, type TeamRoute } from "../state/route.js";
import { accountDisplay } from "./AccountPanel.js";
import { Glyph } from "./icons.js";
import { loadedFrom, PageHead, StatePanel, type Loaded } from "./parts.js";
import { CheckRow } from "./readiness.js";
import { NewTeamAgentView, PermissionBadge, TeamAgentView, type TeamAccess } from "./TeamAgent.js";

export function TeamView(props: { route: TeamRoute; snapshot: TeamsSnapshot; identity: IdentityState; access: TeamAccess; now: number }) {
  const { route, snapshot, access } = props;
  if (route.view === "teamMembers") return <MembersView identity={props.identity} />;
  if (route.view === "teamRuntimes") return <RuntimesView access={access} />;
  const list = snapshot.teamAgents;
  if (!list) {
    return <TeamPage crumb="Agents"><StatePanel title="Agents are not available">
      <p>This server did not list its agents to this browser. It may run an older version.</p>
    </StatePanel></TeamPage>;
  }
  if (route.view === "teamAgents") return <AgentsView agents={list.agents} admin={access.admin && access.port !== null} />;
  if (route.view === "newTeamAgent") return <NewTeamAgentView agents={list.agents} revision={list.revision} access={access} />;
  const agent = list.agents.find((value) => value.id === route.agentId);
  if (!agent) {
    return <TeamPage crumb="Agents"><StatePanel title="Agent not found">
      <p>This server has no agent with that link. It may have been deleted.</p>
      <p><a href={routeHref({ view: "teamAgents" })}>Back to the agents</a></p>
    </StatePanel></TeamPage>;
  }
  return <TeamAgentView key={agent.id} agent={agent} revision={list.revision} snapshot={snapshot} access={access} now={props.now} />;
}

function TeamPage(props: { crumb: string; children: React.ReactNode }) {
  return <>
    <PageHead crumbs={[{ label: "Team" }, { label: props.crumb }]} />
    <div className="page-body">{props.children}</div>
  </>;
}

function attachedTo(agent: TeamAgentDto): string {
  const active = agent.attachments.filter((attachment) => attachment.active);
  return active.map((attachment) => `${cleanLine(attachment.projectName, 80)}: ${cleanLine(attachment.milestoneTitle, 80)}`).join(", ");
}

function AgentsView(props: { agents: readonly TeamAgentDto[]; admin: boolean }) {
  return <>
    <PageHead crumbs={[{ label: "Team" }, { label: "Agents" }]}>
      {props.admin ? <a className="button" href={routeHref({ view: "newTeamAgent" })}><Glyph name="add" />New agent</a> : null}
    </PageHead>
    <div className="page-body">
      <div className="view-title team-title">
        <h2>Agents</h2>
        <p className="pipeline-name">Each agent decides the Playbook steps that name it, on pull requests that have no agent of their own.</p>
      </div>
      <ul className="team-agents">
        {props.agents.map((agent) => {
          const attached = attachedTo(agent);
          return <li key={agent.id} className="team-agent-row">
            <span className="team-agent-mark" aria-hidden="true"><Glyph name="agent" /></span>
            <div className="team-agent-main">
              <p className="team-agent-name">
                <a className="stretched" href={routeHref({ view: "teamAgent", agentId: agent.id })}>{cleanLine(agent.name, 80)}</a>
                {agent.builtIn ? <span className="chip">Built in</span> : null}
              </p>
              <p className="quiet team-agent-description">{cleanLine(agent.description, 240)}</p>
              <p className="field-hint">{attached ? `${agent.permission === "write" ? "Fixes" : "Decides"} ${attached}` : "Not attached to a step yet"}</p>
            </div>
            <span className="team-agent-engine">{engineLabel(agent)}</span>
            <PermissionBadge permission={agent.permission} />
          </li>;
        })}
      </ul>
    </div>
  </>;
}

/** Who has access. The server answers `access.*` only to its own machine,
    never to a paired browser, so this page names this device and says where
    the rest is. */
export function MembersView(props: { identity: IdentityState }) {
  const { identity } = props;
  const shown = accountDisplay(identity, null);
  const role = identity.kind === "reported" ? roleOfScope(identity.identity.scope) : null;
  return <TeamPage crumb="Members">
    <div className="view-title team-title">
      <h2>Members</h2>
      <p className="pipeline-name">The people and devices paired with this server.</p>
    </div>
    {role ? <ul className="team-agents">
      <li className="team-agent-row">
        <span className="team-agent-mark" aria-hidden="true"><Glyph name="person" /></span>
        <div className="team-agent-main">
          <p className="team-agent-name">{shown.name}</p>
          <p className="quiet team-agent-description">This device</p>
        </div>
        <span className={`role-chip role-${role}`}>{role === "admin" ? "Admin" : "Viewer"}</span>
      </li>
    </ul> : null}
    <StatePanel title="The full list stays on the server">
      <p>For safety, the server shows its paired devices only on the machine it runs on, not in a browser.</p>
      <p>On the server, run <code className="setup-command">termloopctl access list</code> to see every device and its role.</p>
    </StatePanel>
  </TeamPage>;
}

function RuntimesView(props: { access: TeamAccess }) {
  const { port, connected } = props.access;
  const [runtimes, setRuntimes] = useState<Loaded<TeamRuntimes>>({ kind: "loading" });
  const check = useCallback(() => {
    if (!port || !connected) return;
    setRuntimes({ kind: "loading" });
    void port.runtimes().then((result) => setRuntimes(loadedFrom(result)));
  }, [port, connected]);
  useEffect(check, [check]);
  return <TeamPage crumb="Runtimes">
    <div className="view-title team-title team-title-tools">
      <div>
        <h2>Runtimes</h2>
        <p className="pipeline-name">The agent programs on this server that agents run with.</p>
      </div>
      {port ? <button type="button" className="button setup-small" disabled={!connected || runtimes.kind === "loading"} onClick={check}>Check again</button> : null}
    </div>
    {port ? <RuntimesList runtimes={runtimes} /> : <StatePanel title="Runtimes are not available"><p>This dashboard has no server to ask.</p></StatePanel>}
  </TeamPage>;
}

export function RuntimesList(props: { runtimes: Loaded<TeamRuntimes> }) {
  const { runtimes } = props;
  if (runtimes.kind === "loading") return <p className="quiet" aria-busy="true">Checking the agent programs on this server…</p>;
  if (runtimes.kind === "failed") return <p className="access-error" role="alert">{runtimes.message}</p>;
  const { agents, signInKnown } = runtimes.value;
  return <>
    <ul className="setup-checks">
      {agents.map((agent) => <CheckRow key={agent.agentId} check={agent.check} />)}
      {agents.length === 0 ? <CheckRow check={{ ok: false, title: "Agent programs", detail: "This server offers none.", next: "termloopctl agent install --agent claude, then termloopctl agent login --agent claude" }} /> : null}
    </ul>
    {signInKnown ? null : <p className="field-hint team-note">Only an admin device can see whether a program is signed in.</p>}
  </>;
}
