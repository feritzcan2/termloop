import { useCallback, useState, type ReactNode } from "react";
import { agentHasIt, failureNeedsRuntimes, messageAuthor, personLabel, requestFailure, requestStanding, requestTitle } from "../model/request-model.js";
import { builderName, requestPart } from "../model/request-flow.js";
import { approversOf, channelLabel, personName, slackUrl } from "../model/slack-model.js";
import { formatTimestamp } from "../model/duration.js";
import { cleanLine, cleanText, httpsUrl } from "../model/untrusted.js";
import { workFailureLabel, workWaitLabel } from "../model/work-model.js";
import type { Request, RequestChangeResult, RequestDefinition, RequestMessage } from "../state/requests.js";
import { runsRoute } from "../state/project-choice.js";
import { routeHref } from "../state/route.js";
import type { TeamsProjectSnapshot } from "../state/teams-snapshot.js";
import { Glyph, StatusIcon } from "./icons.js";
import { Elapsed, PageHead, StatePanel } from "./parts.js";
import { CancelRequest, DecideDefinition } from "./RequestActions.js";
import { requestsCrumbs, usePolled, useSlackStatus, type RequestsAccess } from "./Requests.js";
import { SetUpEnvironment } from "./SetUpEnvironment.js";
import { waitRemedy } from "../model/wait-remedy.js";

/** One request: the definition an agent wrote of it and the conversation
    that led there. */
export function RequestPage(props: { project: TeamsProjectSnapshot; requestId: string; access: RequestsAccess; changed: unknown; now: number }) {
  const { access, requestId, now } = props;
  const { project } = props.project;
  const port = access.connected ? access.port : null;
  const read = useCallback(() => port!.get(requestId), [port, requestId]);
  const { state, show } = usePolled(port ? read : null, (request: Request) => agentHasIt(request), props.changed);
  const slack = useSlackStatus(access);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  if (state.kind !== "ready") {
    return <>
      <PageHead crumbs={requestsCrumbs(project, "Request")} />
      <div className="page-body">{!access.port ? <StatePanel title="Not available here"><p>This source lists no requests.</p></StatePanel>
        : state.kind === "loading" ? <StatePanel busy title="Reading the request…" />
          : <StatePanel title="This request cannot be shown"><p>{state.message}</p><p><a href={routeHref({ view: "requests", projectId: project.id })}>Back to the requests</a></p></StatePanel>}</div>
    </>;
  }
  const request = state.value;
  /** Runs one action at a time; answers whether the server did it. */
  const run = async (action: () => Promise<RequestChangeResult>): Promise<boolean> => {
    if (busy) return false;
    setBusy(true);
    setError(null);
    const result = await action();
    setBusy(false);
    const standing = result.ok ? result.value : result.standing;
    if (standing) show(standing);
    if (!result.ok) setError(result.message);
    return result.ok;
  };
  const admin = access.admin ? access.port : null;
  const disabled = busy || !access.connected;
  const over = request.state === "approved" || request.state === "cancelled";
  return <RequestDetail
    request={request} approvers={approversOf(slack, request.projectId, request.source.channelId)} project={project} error={error} now={now}
    cancel={admin && !over ? <CancelRequest disabled={disabled} onCancel={() => run(() => admin.cancel(request.id))} /> : null}
    retry={admin ? <button type="button" className="button" disabled={disabled} aria-busy={busy || undefined} onClick={() => void run(() => admin.retry(request.id))}><Glyph name="again" />Try again</button> : null}
    decide={admin && request.definition ? <DecideDefinition
      definition={request.definition} build={request.build} channel={channelLabel(request.source.channelName)} disabled={disabled}
      onDecide={(definitionId, decision, text) => run(() => admin.decide(request.id, definitionId, decision, text))}
    /> : null}
  />;
}

function RequestDetail(props: { request: Request; approvers: Parameters<typeof requestStanding>[1]; project: TeamsProjectSnapshot["project"]; error: string | null; cancel: ReactNode; retry: ReactNode; decide: ReactNode; now: number }) {
  const { request, now } = props;
  const { definition } = request;
  const title = requestTitle(request);
  const standing = requestStanding(request, props.approvers);
  const thread = slackUrl(request.source.permalink);
  const failed = request.state === "failed";
  const build = request.state === "approved" ? request.build : undefined;
  const pullUrl = httpsUrl(build?.pullRequestUrl);
  const run = build?.workId ? routeHref({ view: "run", run: { projectId: request.projectId, kind: "work", id: build.workId } }) : null;
  return <article className="detail request-detail" aria-labelledby="request-title">
    <PageHead crumbs={requestsCrumbs(props.project, title)}>{props.cancel}</PageHead>
    <div className="detail-layout">
      <header className="detail-head">
        <h2 id="request-title">{title}</h2>
        <p className={`request-standing${standing.group === "person" ? " asks" : ""}`} role="status">
          <StatusIcon tone={standing.tone} />
          <span>{standing.label}{request.state === "waitingForPerson" && thread ? <a href={thread} target="_blank" rel="noopener noreferrer nofollow">Answer in Slack</a> : null}{build?.pullRequestNumber === undefined ? null : pullUrl ? <a href={pullUrl} target="_blank" rel="noopener noreferrer nofollow">#{build.pullRequestNumber}</a> : ` #${build.pullRequestNumber}`}</span>
        </p>
        {failed ? <div className="request-failure">
          <p>{requestFailure(request)}{failureNeedsRuntimes(request) ? <> <a href={routeHref({ view: "teamRuntimes" })}>See Runtimes</a></> : null}</p>
          {request.detail ? <p className="quiet">{cleanText(request.detail, 2_000)}</p> : null}
          {props.retry}
        </div> : null}
        {build?.waitReason && ["building", "buildHeld"].includes(requestPart(request) ?? "") ? <p className="quiet">{workWaitLabel(build.waitReason)}<SetUpEnvironment projectId={request.projectId} remedy={waitRemedy(build.waitReason)} /></p> : null}
        {build?.state === "failed" || build?.state === "cancelled" ? <div className="request-failure">
          {build.failure ? <p>{workFailureLabel(build.failure)}</p> : null}
          {props.retry}
        </div> : null}
        {props.error ? <p className="access-error" role="alert">{props.error}</p> : null}
      </header>
      <div className="detail-main">
        {definition ? <Definition definition={definition} requestTitle={title}>{request.state === "waitingForApproval" && definition.state === "open" ? props.decide : null}</Definition> : null}
        <section className="detail-section" aria-labelledby="request-conversation">
          <h3 id="request-conversation" className="section-title">Conversation</h3>
          {request.messages.map((message) => <Message key={message.id} message={message} definition={definition} now={now} />)}
          {request.state === "working" ? <div className="turn"><span className="spinner" aria-hidden="true" /><span>The agent reads the code and the conversation</span></div> : null}
        </section>
      </div>
      <aside className="properties" aria-labelledby="request-properties">
        <h3 id="request-properties" className="properties-title">Properties</h3>
        <dl>
          <div><dt>Asked by</dt><dd>{personLabel(request.requestedBy)}</dd></div>
          <div><dt>Channel</dt><dd>{channelLabel(request.source.channelName)}</dd></div>
          {thread ? <div><dt>Thread</dt><dd><a href={thread} target="_blank" rel="noopener noreferrer nofollow">Open in Slack</a></dd></div> : null}
          <div><dt>Agent</dt><dd><a href={routeHref({ view: "teamAgent", agentId: request.teamAgentId })}>{cleanLine(request.teamAgentName, 100) || "Unnamed agent"}</a></dd></div>
          {request.build ? <div><dt>Builder</dt><dd>{builderName(request.build)}</dd></div> : null}
          {run ? <div><dt>Build run</dt><dd><a href={run}>See the run</a></dd></div> : null}
          <div><dt>Agent runs</dt><dd><a href={routeHref(runsRoute(request.projectId))}>See the Project's runs</a></dd></div>
          <div><dt>Asked</dt><dd>{formatTimestamp(request.createdAtEpochMs)}</dd></div>
          <div><dt>Last activity</dt><dd>{formatTimestamp(request.updatedAtEpochMs)}</dd></div>
        </dl>
      </aside>
    </div>
  </article>;
}

function Definition(props: { definition: RequestDefinition; requestTitle: string; children: ReactNode }) {
  const { definition } = props;
  const title = cleanLine(definition.title, 200);
  const at = definition.decidedAtEpochMs === undefined ? "" : `, ${formatTimestamp(definition.decidedAtEpochMs)}`;
  const items = (values: readonly string[]) => values.map((value, index) => <li key={index}>{cleanText(value, 2_000)}</li>);
  return <section className="detail-section definition" aria-labelledby="request-definition">
    <h3 id="request-definition" className="section-title">Definition</h3>
    {title && title !== props.requestTitle ? <p><strong>{title}</strong></p> : null}
    {definition.state === "approved" ? <p className="quiet">Approved{definition.decidedBy ? ` by ${personLabel(definition.decidedBy)}` : ""}{at}</p>
      : definition.state === "replaced" ? <p className="quiet">The agent is asked for another one.</p> : null}
    <h4>Goal</h4>
    <p className="run-text">{cleanText(definition.goal, 9_000)}</p>
    <h4>Acceptance criteria</h4>
    <ol>{items(definition.acceptanceCriteria)}</ol>
    {definition.outOfScope.length ? <><h4>Out of scope</h4><ul>{items(definition.outOfScope)}</ul></> : null}
    {definition.notes ? <><h4>Notes</h4><p className="run-text">{cleanText(definition.notes, 9_000)}</p></> : null}
    {props.children}
  </section>;
}

function Message(props: { message: RequestMessage; definition: RequestDefinition | undefined; now: number }) {
  const { message } = props;
  const byAgent = message.author.kind !== "person";
  return <article className={`message from-${byAgent ? "assistant" : "admin"}`}>
    <p className="message-head"><strong>{messageAuthor(message)}</strong><Elapsed since={message.sentAtEpochMs} now={props.now} /></p>
    {message.startedOver ? <p className="message-about">The earlier session could not be continued, so the agent read the whole thread again.</p> : null}
    <p className="message-text">{cleanText(message.text, 9_000)}</p>
    {message.questions?.length ? <ol className="message-questions" aria-label="Questions">{message.questions.map((question, index) => <li key={index}>{cleanText(question, 2_000)}</li>)}</ol> : null}
    {message.definitionId ? <p className="message-about">{message.definitionId === props.definition?.id ? "Wrote the definition above" : "Wrote an earlier definition, replaced since"}</p> : null}
    {message.delivery === "waiting" ? <p className="message-about">Not posted in Slack yet</p>
      : message.delivery === "failed" ? <p className="message-undelivered">Could not be posted in Slack</p> : null}
  </article>;
}
