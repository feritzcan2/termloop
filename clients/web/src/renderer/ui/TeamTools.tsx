import { useCallback, useEffect, useState } from "react";
import type { OutsideToolListResult } from "@termloop/contract/current";
import { FAILURES, serviceViews, toolParts, type ServiceView } from "../model/outside-tools.js";
import { formatTimestamp } from "../model/duration.js";
import { cleanLine } from "../model/untrusted.js";
import { routeHref } from "../state/route.js";
import { StatusIcon } from "./icons.js";
import { loadedFrom, PageHead, StatePanel, type Loaded } from "./parts.js";
import type { TeamAccess } from "./TeamAgent.js";

/** What the server's agent account can do outside TermLoop, and what an
    admin lets agents use of it. */
export function TeamToolsView(props: { access: TeamAccess }) {
  const { port, admin, connected } = props.access;
  const [list, setList] = useState<Loaded<OutsideToolListResult>>({ kind: "loading" });
  const [saving, setSaving] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const read = useCallback((refresh: boolean) => {
    if (!port || !admin || !connected) return;
    setList({ kind: "loading" });
    setProblem(null);
    void port.outsideTools(refresh).then((result) => setList(loadedFrom(result)));
  }, [port, admin, connected]);
  useEffect(() => read(false), [read]);
  const allow = async (names: readonly string[], allowed: boolean) => {
    if (list.kind !== "ready" || !port) return;
    setSaving(true);
    const rest = list.value.allowed.filter((name) => !names.includes(name));
    const result = await port.allowOutsideTools(allowed ? [...rest, ...names] : rest, list.value.revision);
    setSaving(false);
    setProblem(result.ok ? null : result.message);
    if (result.ok) setList({ kind: "ready", value: { ...list.value, ...result.value } });
  };
  return <>
    <PageHead crumbs={[{ label: "Agents", href: routeHref({ view: "teamAgents" }) }, { label: "Outside tools" }]}>
      {port && admin ? <button type="button" className="button" disabled={!connected || saving || list.kind === "loading"} onClick={() => read(true)}>Check again</button> : null}
    </PageHead>
    <h2 className="visually-hidden">Outside tools</h2>
    <div className="page-body team-agent">
      {!port ? <StatePanel title="Tools are not available"><p>This dashboard has no server to ask.</p></StatePanel>
        : !admin ? <StatePanel title="Only an admin can look at this"><p>An admin's device shows which outside tools this server's agents have, and which of them agents may use.</p></StatePanel>
          : list.kind === "loading" ? <p className="quiet" aria-busy="true">Asking Claude on this server which tools it has…</p>
            : list.kind === "failed" ? <p className="access-error" role="alert">{list.message}</p>
              : <ToolLists list={list.value} problem={problem} {...(connected && !saving ? { onAllow: (names: readonly string[], allowed: boolean) => void allow(names, allowed) } : {})} />}
    </div>
  </>;
}

/** Without `onAllow` nothing can be ticked now. */
export function ToolLists(props: { list: OutsideToolListResult; problem: string | null; onAllow?: (names: readonly string[], allowed: boolean) => void }) {
  const { list, onAllow } = props;
  const { services, missing } = serviceViews(list);
  const account = cleanLine(list.accountName, 120);
  return <>
    <section className="detail-section" aria-labelledby="outside-tools">
      <h3 id="outside-tools" className="section-title">Outside services</h3>
      <p>Tick what agents may use. They work in these services as {account ? <strong>{account}</strong> : "the server's Claude account"}, and only with the ticked tools that an agent action or a Team agent names. A Team agent uses its tools while it answers a step, to read. Agents that change code use none of this.</p>
      {props.problem ? <p className="access-error" role="alert">{props.problem}</p> : null}
      {list.failure ? <p className="access-error" role="alert">{FAILURES[list.failure] ?? "The tools could not be read."}</p>
        : services.length === 0 ? <p className="quiet">This account has no outside service connected.</p> : null}
      {services.map((service, index) => <Service key={`${service.name}:${index}`} service={service} allowed={list.allowed} onAllow={onAllow} />)}
      {missing.length ? <div className="tool-missing">
        <p className="field-hint">Allowed, but not offered by the account now. An action that needs one fails, and an agent that needs one cannot answer its step.</p>
        <ul className="tool-list">{missing.map((name) => { const { service, tool } = toolParts(name); return <Tool key={name} name={name} label={service ? `${service}: ${tool}` : tool} checked onAllow={onAllow} />; })}</ul>
      </div> : null}
      <p className="field-hint team-note">Read from the account {formatTimestamp(list.checkedAtEpochMs)}. A service is connected or signed in to in the Claude account itself, not here.</p>
    </section>
    <section className="detail-section" aria-labelledby="outside-skills">
      <h3 id="outside-skills" className="section-title">Installed skills</h3>
      <p className="field-hint">Skills on this server for Claude. No workflow agent uses them.</p>
      {list.skills.length ? <ul className="skill-list">{list.skills.map((skill) => <li key={skill.name}>
        <strong>{cleanLine(skill.name, 200)}</strong><span>{cleanLine(skill.description, 300)}</span>
      </li>)}</ul> : <p className="quiet">None found.</p>}
    </section>
  </>;
}

type OnAllow = ((names: readonly string[], allowed: boolean) => void) | undefined;

function Service(props: { service: ServiceView; allowed: readonly string[]; onAllow: OnAllow }) {
  const { service, allowed } = props;
  const count = service.tools.filter((tool) => allowed.includes(tool.name)).length;
  const head = <>
    <strong>{service.name}</strong>
    <span className="status-chip"><StatusIcon tone={service.tone} />{service.label}</span>
    <span className="tool-count">{service.tools.length ? `${count} of ${service.tools.length} allowed` : ""}</span>
  </>;
  if (!service.tools.length) return <div className="tool-service"><p className="tool-service-head">{head}</p></div>;
  return <details className="tool-service" open={count > 0}>
    <summary className="tool-service-head">{head}</summary>
    <ul className="tool-list">{service.tools.map((tool) => <Tool key={tool.name} name={tool.name} label={tool.label} checked={allowed.includes(tool.name)} onAllow={props.onAllow} />)}</ul>
    {service.unusable ? <p className="field-hint">{service.unusable} more cannot be used: TermLoop does not accept {service.unusable === 1 ? "its name" : "their names"}.</p> : null}
  </details>;
}

function Tool(props: { name: string; label: string; checked: boolean; onAllow: OnAllow }) {
  const { name, onAllow } = props;
  return <li><label title={name}><input type="checkbox" checked={props.checked} disabled={!onAllow} onChange={(event) => onAllow?.([name], event.currentTarget.checked)} /><span className="mono">{props.label}</span></label></li>;
}
