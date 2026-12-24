import { useCallback, useId } from "react";
import { approverLines, builders, heldReasons, PARTS, requestCounts, type ProposedBuild, type RequestStep, type StepCount } from "../model/request-flow.js";
import { agentHasIt } from "../model/request-model.js";
import { channelLabel } from "../model/slack-model.js";
import { cleanLine } from "../model/untrusted.js";
import type { ChangeMark } from "../model/workflow-proposal.js";
import type { RequestFlow, RequestsResult, RequestSummary } from "../state/requests.js";
import { routeHref } from "../state/route.js";
import { Face, Mark } from "./FlowMark.js";
import { MarkWord } from "./FlowParts.js";
import { StatusIcon } from "./icons.js";
import { usePolled, type RequestsAccess } from "./Requests.js";
import { SetUpEnvironment } from "./SetUpEnvironment.js";

type RequestFlowRead = Readonly<{ flow: RequestFlow; requests: readonly RequestSummary[] }>;

/** What people ask for in Slack and how it goes on, or null where the server
    does not say. */
export function useRequestFlow(access: RequestsAccess | undefined, projectId: string, changed: unknown): RequestFlowRead | null {
  const port = access?.connected ? access.port : null;
  const read = useCallback(async (): Promise<RequestsResult<RequestFlowRead>> => {
    const [flow, list] = await Promise.all([port!.flow(projectId), port!.list(projectId)]);
    return !flow.ok ? flow : !list.ok ? list : { ok: true, value: { flow: flow.value, requests: list.value } };
  }, [port, projectId]);
  const { state } = usePolled(port ? read : null, ({ requests }: RequestFlowRead) => requests.some(agentHasIt), changed);
  return state.kind === "ready" ? state.value : null;
}

/** A Project without a channel and without open requests shows nothing of
    them. */
export function hasRequests({ flow, requests }: RequestFlowRead): boolean {
  return flow.channels.length > 0 || requestCounts(requests).open > 0;
}

/** Over each part of the page, once there are two. */
export function LinesHeading(props: { children: string; count: number }) {
  return <h3 className="lines-section">{props.children} <span>{props.count} open</span></h3>;
}

/** The way of a request, drawn like a line of the workflow. Its steps are
    fixed, so nothing here opens details. */
export function RequestLine(props: RequestFlowRead & Readonly<{ proposed: ProposedBuild | null }>) {
  const { flow, requests, proposed } = props;
  const id = useId();
  const { steps, open } = requestCounts(requests);
  const agent = cleanLine(flow.agentName, 100) || "Unnamed agent";
  const builder = proposed ? proposed.build.teamAgentName : builders(flow, requests);
  const branch = cleanLine((proposed?.build ?? flow.build)?.baseBranch, 255);
  const card = (step: RequestStep) => ({ step, projectId: flow.projectId, counts: steps[step] });
  return <>
    <LinesHeading count={open}>Requests</LinesHeading>
    <section className="line" aria-labelledby={id}>
      <div className="line-event">
        <h3 id={id}><Mark mark="slack" /><span>{flow.channels.map((channel) => channelLabel(channel.channelName)).join(", ") || "Slack"}</span></h3>
        <p>{flow.channels.length ? "Starts when the bot is mentioned" : "No channel is linked any more"}</p>
      </div>
      <div className="line-scroll">
        <Step {...card("define")} title="Define" who={<p className="line-who"><Face kind="named" name={agent} /><span>{agent}</span></p>}>
          <Step {...card("approve")} title="Approve" who={approverLines(flow).map((line, index) => <p key={index} className="line-who"><Face kind="person" name="" /><span>{line.channels ? `${line.channels}: ` : ""}{line.who}</span></p>)}>
            {builder ? <Step {...card("build")} title="Build" word="yes" notes={heldReasons(requests)} mark={proposed?.mark} after={proposed?.mark === "removed" ? null : <p className="line-on">Its pull request goes on below</p>} who={<>
              <p className="line-who"><Face kind="named" name={builder} /><span>{builder}{branch ? `, from ${branch}` : ""}</span></p>
              {!proposed && !flow.build ? <p>Turned off for new requests</p> : null}
            </>} /> : null}
          </Step>
        </Step>
      </div>
    </section>
  </>;
}

/** One step, and nested in it what follows, as the tree of a line is. */
function Step(props: Readonly<{ projectId: string; step: RequestStep; title: string; counts: readonly StepCount[]; /** Under the numbers. */ notes?: ReturnType<typeof heldReasons>; /** On the arrow that leads here. */ word?: string; mark?: ChangeMark | undefined; after?: React.ReactNode; who: React.ReactNode; /** The step after it. */ children?: React.ReactNode }>) {
  const { counts, mark } = props;
  const id = useId();
  const link = ({ part, count }: StepCount, text: React.ReactNode, tone?: string) => <a className={tone ? `says-${tone}` : undefined} href={routeHref({ view: "requests", projectId: props.projectId, only: part })} aria-label={`${count} ${PARTS[part].word}: ${PARTS[part].label}`}>{text}</a>;
  const failed = counts.find(({ part }) => PARTS[part].tone === "error");
  const others = counts.filter((value) => value !== failed);
  return <ul className="line-ways" role="list"><li className="line-way">
    {props.word ? <span className="line-word">{props.word}</span> : null}
    <ul className="line-leads" role="list"><li className="line-lead">
      <span className="line-tip" aria-hidden="true" />
      <div className="line-main">
        <article className={`line-card plain${mark ? ` is-${mark}` : ""}${failed ? " asks" : ""}`} aria-labelledby={id}>
          {mark ? <MarkWord mark={mark} /> : null}
          <h4 id={id}>{props.title}</h4>
          {props.who}
          {counts.length ? <div className="line-answer">
            {others.length ? <ul className="line-counts">{others.map((value) => <li key={value.part}>{link(value, <><strong>{value.count}</strong> {PARTS[value.part].word}</>, PARTS[value.part].tone)}</li>)}</ul> : null}
            {props.notes?.map((note) => <p key={note.text}>{note.text}<SetUpEnvironment projectId={props.projectId} missing={note.environmentMissing} /></p>)}
            {failed ? <p className="line-error"><StatusIcon tone="error" /><span>{link(failed, `${failed.count} failed`)}</span></p> : null}
          </div> : null}
        </article>
        {props.after}
      </div>
      {props.children}
    </li></ul>
  </li></ul>;
}
