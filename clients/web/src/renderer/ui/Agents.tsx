import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import type { AgentRunListResult, TeamAgentDto } from "@termloop/contract/current";
import { formatAgo, formatTimestamp } from "../model/duration.js";
import { permissionLabel, providerLabel } from "../model/team-model.js";
import { cleanLine } from "../model/untrusted.js";
import { routeHref } from "../state/route.js";
import { Face, ProgramMark } from "./FlowMark.js";
import { Glyph } from "./icons.js";
import { PageHead } from "./parts.js";
import { RuntimesMark } from "./Shell.js";
import type { RunsAccess } from "./Runs.js";

/** What the kept runs tell of an agent. */
export type AgentActivity = Readonly<{ state: "working" | "queued" | "idle"; lastAtEpochMs: number | null; runs: number | null }>;

export function activityOf(page: AgentRunListResult): AgentActivity {
  const newest = [...page.current, ...page.entries].reduce((last, run) => Math.max(last, run.finishedAtEpochMs ?? run.atEpochMs), 0);
  return {
    state: page.current.some((run) => run.result === "running") ? "working" : page.current.length ? "queued" : "idle",
    lastAtEpochMs: newest || null,
    runs: page.total ?? null,
  };
}

/** Read again whenever the server reports a change, one round at a time. */
function useActivity(access: RunsAccess, ids: string, changed: unknown): ReadonlyMap<string, AgentActivity> {
  const { port, connected } = access;
  const [known, setKnown] = useState<ReadonlyMap<string, AgentActivity>>(new Map());
  const reading = useRef(false);
  const again = useRef(false);
  const [round, setRound] = useState(0);
  const alive = useRef(true);
  useEffect(() => { alive.current = true; return () => { alive.current = false; }; }, []);
  useEffect(() => {
    if (!port || !connected || !ids) return;
    if (reading.current) { again.current = true; return; }
    reading.current = true;
    void Promise.all(ids.split("\n").map(async (id) => [id, await port.list({ agentId: id }, { limit: 1 })] as const)).then((answers) => {
      reading.current = false;
      if (!alive.current) return;
      setKnown((before) => new Map([...before, ...answers.flatMap(([id, answer]) => answer.ok ? [[id, activityOf(answer.value)] as const] : [])]));
      if (again.current) { again.current = false; setRound((value) => value + 1); }
    });
  }, [port, connected, ids, changed, round]);
  return known;
}

type SortKey = "name" | "last" | "runs";

export function sortedAgents(agents: readonly TeamAgentDto[], activity: ReadonlyMap<string, AgentActivity>, by: SortKey): readonly TeamAgentDto[] {
  const value = (agent: TeamAgentDto) => (by === "last" ? activity.get(agent.id)?.lastAtEpochMs : activity.get(agent.id)?.runs) ?? -1;
  return [...agents].sort((a, b) => (by === "name" ? 0 : value(b) - value(a)) || a.name.localeCompare(b.name, "en"));
}

function usedIn(agent: TeamAgentDto): Readonly<{ short: string; full: string }> {
  const active = agent.attachments.filter((attachment) => attachment.active);
  const projects = [...new Set(active.map((attachment) => cleanLine(attachment.projectName, 80)))];
  return {
    short: projects.length > 1 ? `${projects.length} projects` : projects[0] ?? "",
    full: active.map((attachment) => `${cleanLine(attachment.projectName, 80)}: ${cleanLine(attachment.milestoneTitle, 80)}`).join(", "),
  };
}

const STATES = { working: "Working", queued: "Queued", idle: "Idle" } as const;

/** `askHref` leads to the assistant, which adds an agent when asked. */
export function AgentsView(props: { agents: readonly TeamAgentDto[]; runs: RunsAccess; changed: unknown; now: number; askHref: string | null }) {
  const { agents, now } = props;
  const [search, setSearch] = useState("");
  const [by, setBy] = useState<SortKey>("last");
  const activity = useActivity(props.runs, agents.map((agent) => agent.id).join("\n"), props.changed);
  const words = search.trim().toLowerCase();
  const shown = useMemo(() => sortedAgents(agents, activity, by).filter((agent) => `${agent.name} ${agent.description}`.toLowerCase().includes(words)), [agents, activity, by, words]);
  const sortable = (key: SortKey, label: string, className?: string): ReactNode => <th scope="col" className={className} aria-sort={by === key ? key === "name" ? "ascending" : "descending" : undefined}>
    <button type="button" className="agent-sort" onClick={() => setBy(key)}>{label}{by === key ? <span aria-hidden="true">{key === "name" ? "↑" : "↓"}</span> : null}</button>
  </th>;
  return <>
    <PageHead crumbs={[{ label: "Agents" }]}>
      <input type="search" className="setup-select agents-find" aria-label="Find an agent" placeholder="Find an agent" value={search} onChange={(event) => setSearch(event.target.value)} />
      <a className="button quiet" href={routeHref({ view: "teamTools" })}>Outside tools</a>
      <a className="button quiet" href={routeHref({ view: "teamRuntimes" })}>Runtimes<RuntimesMark /></a>
      {props.askHref ? <a className="button" href={props.askHref}><Glyph name="add" />New agent</a> : null}
    </PageHead>
    <h2 className="visually-hidden">Agents</h2>
    {shown.length ? <table className="agent-table">
      <thead><tr>
        {sortable("name", "Agent")}
        <th scope="col">Status</th>
        <th scope="col" className="agent-extra">Used in</th>
        <th scope="col" className="agent-more">Access</th>
        <th scope="col" className="agent-more">Runtime</th>
        <th scope="col" className="agent-extra">Model</th>
        {sortable("last", "Last active", "agent-more")}
        {sortable("runs", "Runs")}
      </tr></thead>
      <tbody>{shown.map((agent) => {
        const known = activity.get(agent.id);
        const used = usedIn(agent);
        const last = known?.lastAtEpochMs ?? null;
        const description = cleanLine(agent.description, 240);
        return <tr key={agent.id}>
          <td><div className="agent-who"><Face kind="named" name={agent.name} /><a className="stretched" href={routeHref({ view: "teamAgent", agentId: agent.id })}>{cleanLine(agent.name, 80)}</a><span title={description}>{description}</span></div></td>
          <td>{known ? <span className={`agent-state ${known.state}`}>{STATES[known.state]}</span> : "—"}</td>
          <td className="agent-extra" title={used.full || undefined}>{used.short || "—"}</td>
          <td className={`agent-more${agent.permission === "write" ? " writes" : ""}`}>{permissionLabel(agent.permission)}</td>
          <td className="agent-more"><span className="agent-runtime"><ProgramMark provider={agent.provider} />{providerLabel(agent.provider)}</span></td>
          <td className="agent-extra">{agent.model ? cleanLine(agent.model, 80) : "Default"}</td>
          <td className="agent-more">{last ? <time dateTime={new Date(last).toISOString()} title={formatTimestamp(last)}>{formatAgo(last, now)}</time> : known ? "Never" : "—"}</td>
          <td>{known?.runs ?? "—"}</td>
        </tr>;
      })}</tbody>
    </table> : <p className="group-empty" role="status">{words ? "No agent matches" : "No agents yet"}</p>}
  </>;
}
