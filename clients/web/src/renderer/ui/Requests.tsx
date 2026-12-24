import { useCallback, useEffect, useRef, useState } from "react";
import { agentHasIt, requestGroups, requestStanding, requestTitle, type RequestStanding } from "../model/request-model.js";
import { PARTS, requestPart, type RequestPart } from "../model/request-flow.js";
import { approversOf, botMention, channelLabel, personName } from "../model/slack-model.js";
import { cleanLine } from "../model/untrusted.js";
import { REQUESTS_LISTED, type RequestSummary, type RequestsPort } from "../state/requests.js";
import { routeHref } from "../state/route.js";
import type { SlackPort, SlackStatus } from "../state/slack.js";
import type { TeamsProjectSnapshot } from "../state/teams-snapshot.js";
import { StatusIcon } from "./icons.js";
import { Elapsed, loadedFrom, NextActorCell, PageHead, StatePanel, type Crumb, type Loaded } from "./parts.js";

/** What this connection may do with requests: anyone reads, only a connection
    the server reported as full scope decides. */
export type RequestsAccess = Readonly<{ port: RequestsPort | null; slack: SlackPort | null; admin: boolean; connected: boolean }>;

/** Answers arrive from Slack, so what is shown is read again by itself. */
const POLL_MS = 15_000;
const BUSY_POLL_MS = 4_000;

/** Reads with `read`, and again by itself: sooner while `busy` says that what
    was read soon changes. What is shown stays when only a later read fails.
    `show` puts a newer value in its place. */
export function usePolled<T>(read: (() => Promise<Readonly<{ ok: true; value: T }> | Readonly<{ ok: false; message: string }>>) | null, busy: (value: T) => boolean, changed: unknown) {
  const [state, setState] = useState<Loaded<T>>({ kind: "loading" });
  // An answer that was asked for before a newer one is dropped.
  const asked = useRef(0);
  const show = useCallback((value: T) => { asked.current += 1; setState({ kind: "ready", value }); }, []);
  const again = useCallback(async () => {
    if (!read) return;
    const mine = asked.current += 1;
    const result = loadedFrom(await read());
    if (mine === asked.current) setState((known) => result.kind === "failed" && known.kind === "ready" ? known : result);
  }, [read]);
  useEffect(() => { void again(); return () => { asked.current += 1; }; }, [again, changed]);
  const every = state.kind === "ready" && busy(state.value) ? BUSY_POLL_MS : POLL_MS;
  useEffect(() => {
    if (!read) return;
    const timer = setInterval(() => void again(), every);
    return () => clearInterval(timer);
  }, [read, again, every]);
  return { state, show, again };
}

/** The Slack connection, which says who may approve. Null while unknown. */
export function useSlackStatus(access: RequestsAccess): SlackStatus | null {
  const [status, setStatus] = useState<SlackStatus | null>(null);
  const port = access.connected ? access.slack : null;
  useEffect(() => {
    if (!port) return;
    let current = true;
    void port.status().then((result) => { if (current && result.ok) setStatus(result.value); });
    return () => { current = false; };
  }, [port]);
  return status;
}

export function requestsCrumbs(project: TeamsProjectSnapshot["project"], request?: string): readonly Crumb[] {
  const requests = { label: "Requests", href: routeHref({ view: "requests", projectId: project.id }) };
  return [
    { label: "Overview", href: routeHref({ view: "overview" }) },
    { label: cleanLine(project.name, 120) || "Unnamed Project", href: routeHref({ view: "board", projectId: project.id, attentionOnly: false }) },
    ...(request === undefined ? [{ label: requests.label }] : [requests, { label: request }]),
  ];
}

const anyWithAgent = (requests: readonly RequestSummary[]) => requests.some((request) => agentHasIt(request));

/** What people asked for in Slack, for one Project. */
export function RequestsView(props: { project: TeamsProjectSnapshot; access: RequestsAccess; changed: unknown; /** Only the open ones that wait for this. */ only?: RequestPart | undefined; now: number }) {
  const { access, only, now } = props;
  const { project } = props.project;
  const port = access.connected ? access.port : null;
  const read = useCallback(() => port!.list(project.id), [port, project.id]);
  const { state } = usePolled(port ? read : null, anyWithAgent, props.changed);
  const slack = useSlackStatus(access);
  return <>
    <PageHead crumbs={requestsCrumbs(project)} />
    <h2 className="visually-hidden">Requests</h2>
    {!access.port ? <div className="page-body"><StatePanel title="Not available here"><p>This source lists no requests.</p></StatePanel></div>
      : state.kind === "loading" ? <p className="quiet runs-note" role="status">Reading the requests…</p>
        : state.kind === "failed" ? <p className="access-error runs-error" role="alert">{state.message}</p>
          : state.value.length ? <>
            {only ? <p className="requests-only">{PARTS[only].label}. <a href={routeHref({ view: "requests", projectId: project.id })}>Show all requests</a></p> : null}
            <RequestRows requests={only ? state.value.filter((request) => requestPart(request) === only) : state.value} full={state.value.length >= REQUESTS_LISTED} slack={slack} now={now} />
          </>
            : <div className="page-body"><NoRequests projectId={project.id} slack={slack} admin={access.admin} /></div>}
  </>;
}

function RequestRows(props: { requests: readonly RequestSummary[]; /** There may be more than the server listed. */ full: boolean; slack: SlackStatus | null; now: number }) {
  const { requests, slack, now } = props;
  const groups = requestGroups(requests.map((request) => ({ request, standing: requestStanding(request, approversOf(slack, request.projectId, request.source.channelId)) })));
  return <>
    {groups.map((group) => <section key={group.id}>
      <header className="group-head"><h3>{group.label}</h3><span className="column-count">{group.requests.length}</span></header>
      <ul className="rows">{group.requests.map(({ request, standing }) => <RequestRow key={request.id} request={request} standing={standing} now={now} />)}</ul>
    </section>)}
    {requests.length ? null : <p className="group-empty">None right now.</p>}
    {props.full ? <p className="group-empty">Only the latest {REQUESTS_LISTED} requests are listed.</p> : null}
  </>;
}

function RequestRow(props: { request: RequestSummary; standing: RequestStanding; now: number }) {
  const { request, standing } = props;
  const title = requestTitle(request);
  return <li><div className="row request-row">
    <StatusIcon tone={standing.tone} />
    <p className="row-title"><a className="stretched" href={routeHref({ view: "request", projectId: request.projectId, requestId: request.id })} title={title}>{title}</a></p>
    {standing.actor ? <NextActorCell actor={standing.actor} /> : <span className="next-actor">{standing.label}</span>}
    <span className="row-fact">Asked by {personName(request.requestedBy)}</span>
    <Elapsed since={request.updatedAtEpochMs} now={props.now} />
  </div></li>;
}

function NoRequests(props: { projectId: string; slack: SlackStatus | null; admin: boolean }) {
  const { slack, admin } = props;
  const channel = slack?.links.find((link) => link.projectId === props.projectId);
  const settings = routeHref({ view: "slack" });
  return <StatePanel title="No requests yet">
    {channel ? <p>Mention {botMention(slack)} in {channelLabel(channel.channelName)} with an idea to start one.</p>
      : !slack ? <p>Mention the bot in a linked Slack channel with an idea to start one.</p>
        : !admin ? <p>Requests start in Slack, and no channel is linked to this Project yet.</p>
          : slack.state === "notConnected" ? <p><a href={settings}>Connect Slack</a> to start requests from a channel.</p>
            : <p><a href={settings}>Link a Slack channel</a> to this Project to start requests from it.</p>}
  </StatePanel>;
}
