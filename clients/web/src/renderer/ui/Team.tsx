import { useCallback, useEffect, useRef, useState } from "react";
import type { TeamAgentDto } from "@termloop/contract/current";
import { roleOfScope } from "../access/access-protocol.js";
import { askAboutAgents, engineLabel, permissionLabel } from "../model/team-model.js";
import { cleanLine } from "../model/untrusted.js";
import type { IdentityState } from "../state/decision.js";
import type { TeamsSnapshot } from "../state/teams-snapshot.js";
import type { TeamRuntimes } from "../state/team.js";
import { routeHref, type TeamRoute } from "../state/route.js";
import { accountDisplay } from "./AccountPanel.js";
import { ProgramRow, type AgentSetupControls } from "./AgentSetup.js";
import { Face, ProgramMark } from "./FlowMark.js";
import { Glyph } from "./icons.js";
import { loadedFrom, PageHead, StatePanel, type Crumb, type Loaded } from "./parts.js";
import type { RunsAccess } from "./Runs.js";
import { CheckRow } from "./readiness.js";
import { AGENTS_CRUMB, TeamAgentView, type TeamAccess } from "./TeamAgent.js";
import { TeamToolsView } from "./TeamTools.js";

export function TeamView(props: { route: TeamRoute; snapshot: TeamsSnapshot; identity: IdentityState; access: TeamAccess; runs: RunsAccess; /** The chosen Project, whose assistant adds an agent. */ projectId: string | null; now: number }) {
  const { route, snapshot, access } = props;
  if (route.view === "teamMembers") return <MembersView identity={props.identity} />;
  if (route.view === "teamTools") return <TeamToolsView access={access} />;
  if (route.view === "teamRuntimes") return <RuntimesView access={access} />;
  const list = snapshot.teamAgents;
  if (!list) {
    return <TeamPage crumbs={[{ label: "Agents" }]}><StatePanel title="Agents are not available">
      <p>This server did not list its agents to this browser. It may run an older version.</p>
    </StatePanel></TeamPage>;
  }
  if (route.view === "teamAgents") return <AgentsView agents={list.agents} askHref={access.admin ? askAboutAgents(snapshot, null, props.projectId) : null} />;
  const agent = list.agents.find((value) => value.id === route.agentId);
  if (!agent) {
    return <TeamPage crumbs={[{ label: "Agents" }]}><StatePanel title="Agent not found">
      <p>This server has no agent with that link. It may have been deleted.</p>
      <p><a href={routeHref({ view: "teamAgents" })}>Back to the agents</a></p>
    </StatePanel></TeamPage>;
  }
  return <TeamAgentView key={agent.id} agent={agent} snapshot={snapshot} access={access} runs={props.runs} now={props.now} />;
}

function TeamPage(props: { crumbs: readonly Crumb[]; tools?: React.ReactNode; children: React.ReactNode }) {
  return <>
    <PageHead crumbs={props.crumbs}>{props.tools}</PageHead>
    <div className="page-body">{props.children}</div>
  </>;
}

function attachedTo(agent: TeamAgentDto): string {
  const active = agent.attachments.filter((attachment) => attachment.active);
  const acts = active.length > 0 && active.every((attachment) => attachment.role === "acts");
  const at = active.map((attachment) => `${cleanLine(attachment.projectName, 80)}: ${cleanLine(attachment.milestoneTitle, 80)}`).join(", ");
  return at ? `${agent.permission === "write" ? "Works after" : acts ? "Acts after" : "Answers"} ${at}` : "In no step yet";
}

/** `askHref` leads to the assistant, which adds an agent when asked. */
function AgentsView(props: { agents: readonly TeamAgentDto[]; askHref: string | null }) {
  return <>
    <PageHead crumbs={[{ label: "Agents" }]}>
      <a className="button quiet" href={routeHref({ view: "teamTools" })}>Outside tools</a>
      <a className="button quiet" href={routeHref({ view: "teamRuntimes" })}>Runtimes</a>
      {props.askHref ? <a className="button" href={props.askHref}><Glyph name="add" />New agent</a> : null}
    </PageHead>
    <h2 className="visually-hidden">Agents</h2>
    <ul className="rows">
      {props.agents.map((agent) => {
        const attached = attachedTo(agent);
        return <li key={agent.id}><div className="row agent-row">
          <Face kind="named" name={agent.name} />
          <p className="agent-row-name"><a className="stretched" href={routeHref({ view: "teamAgent", agentId: agent.id })}>{cleanLine(agent.name, 80)}</a></p>
          <p className="row-fact" title={cleanLine(agent.description, 240)}>{cleanLine(agent.description, 240)}</p>
          <p className="row-fact" title={attached}>{attached}</p>
          <p className="row-fact"><ProgramMark provider={agent.provider} />{engineLabel(agent)}</p>
          <p className={`agent-permission${agent.permission === "write" ? " writes" : ""}`}>{permissionLabel(agent.permission)}</p>
        </div></li>;
      })}
    </ul>
  </>;
}

/** Who has access. The server answers `access.*` only to its own machine,
    never to a paired browser, so this page names this device and says where
    the rest is. */
export function MembersView(props: { identity: IdentityState }) {
  const { identity } = props;
  const shown = accountDisplay(identity, null);
  const role = identity.kind === "reported" ? roleOfScope(identity.identity.scope) : null;
  return <TeamPage crumbs={[{ label: "Members" }]}>
    <h2 className="visually-hidden">Members</h2>
    {role ? <ul className="rows team-rows">
      <li><div className="row member-row">
        <Glyph name="person" />
        <p className="agent-row-name">{shown.name}</p>
        <p className="row-fact">This device</p>
        <p className="row-fact">{role === "admin" ? "Admin" : "Viewer"}</p>
      </div></li>
    </ul> : null}
    <StatePanel title="The full list stays on the server">
      <p>For safety, the server shows its paired devices only on the machine it runs on, not in a browser.</p>
      <p>On the server, run <code className="setup-command">termloopctl access list</code> to see every device and its role.</p>
    </StatePanel>
  </TeamPage>;
}

function RuntimesView(props: { access: TeamAccess }) {
  const { port, connected, admin } = props.access;
  const [runtimes, setRuntimes] = useState<Loaded<TeamRuntimes>>({ kind: "loading" });
  const [checking, setChecking] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const latest = useRef(0);
  const check = useCallback(() => {
    if (!port || !connected) return;
    const asked = ++latest.current;
    setChecking(true);
    void port.runtimes().then((result) => {
      if (asked !== latest.current) return;
      setChecking(false);
      setProblem(result.ok ? null : result.message);
      // A list that is already shown stays, with the setup under way in it.
      setRuntimes((shown) => result.ok || shown.kind !== "ready" ? loadedFrom(result) : shown);
    });
  }, [port, connected]);
  useEffect(check, [check]);
  return <TeamPage crumbs={[AGENTS_CRUMB, { label: "Runtimes" }]} tools={port ? <button type="button" className="button" disabled={!connected || checking} onClick={check}>{checking ? "Checking…" : "Check again"}</button> : null}>
    <h2 className="visually-hidden">Runtimes</h2>
    {runtimes.kind === "ready" && problem ? <p className="access-error" role="alert">{problem}</p> : null}
    {port ? <RuntimesList runtimes={runtimes} controls={admin ? { port: port.agentSetup, connected, checking, onEnded: check } : null} /> : <StatePanel title="Runtimes are not available"><p>This dashboard has no server to ask.</p></StatePanel>}
  </TeamPage>;
}

/** `controls` is null for a viewer, who sees the state and what to run. */
export function RuntimesList(props: { runtimes: Loaded<TeamRuntimes>; controls: AgentSetupControls | null }) {
  const { runtimes, controls } = props;
  if (runtimes.kind === "loading") return <p className="quiet" aria-busy="true">Checking the agent programs on this server…</p>;
  if (runtimes.kind === "failed") return <p className="access-error" role="alert">{runtimes.message}</p>;
  const { agents, signInKnown } = runtimes.value;
  return <>
    <ul className="setup-checks">
      {agents.map((agent) => controls && agent.setup
        ? <ProgramRow key={`${agent.agentId}:${agent.setup.program.accountId}`} agent={agent} setup={agent.setup} controls={controls} />
        : <CheckRow key={agent.agentId} check={agent.check} />)}
      {agents.length === 0 ? <CheckRow check={{ ok: false, title: "Agent programs", detail: "This server offers none.", next: "termloopctl agent install --agent claude, then termloopctl agent login --agent claude" }} /> : null}
    </ul>
    {signInKnown ? null : <p className="field-hint team-note">Only an admin device can see whether a program is signed in.</p>}
  </>;
}
