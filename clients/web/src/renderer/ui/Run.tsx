import { useEffect, useState, type ReactNode } from "react";
import type { AgentRunGetResult } from "@termloop/contract/current";
import { formatTimestamp } from "../model/duration.js";
import { runDetailView, type RunDetailView, type RunReference } from "../model/run-model.js";
import type { AgentWorkPort } from "../state/agent-work.js";
import { runsRoute } from "../state/project-choice.js";
import { routeHref } from "../state/route.js";
import type { RunKey } from "../state/runs.js";
import type { TeamsSnapshot } from "../state/teams-snapshot.js";
import { CancelWork } from "./AgentWork.js";
import { Mark } from "./FlowMark.js";
import { StatusIcon } from "./icons.js";
import { loadedFrom, PageHead, StatePanel, type Crumb, type Loaded } from "./parts.js";
import { RunActivity } from "./RunActivity.js";
import type { RunsAccess } from "./Runs.js";
import { WaitRemedyLink } from "./WaitRemedyLink.js";

const runsCrumb = (projectId: string): Crumb => ({ label: "Runs", href: routeHref(runsRoute(projectId)) });

/** One run, read again whenever the server reports a change. `work` is null
    for a device that may only look. */
export function RunPage(props: { run: RunKey; snapshot: TeamsSnapshot; access: RunsAccess; work: AgentWorkPort | null; /** Only an admin is sent what it said and did. */ admin: boolean; now: number }) {
  const { snapshot, access } = props;
  const { port, connected } = access;
  const { projectId, kind, id } = props.run;
  const [detail, setDetail] = useState<Loaded<AgentRunGetResult>>({ kind: "loading" });
  const [again, setAgain] = useState(0);
  useEffect(() => {
    if (!port || !connected) return;
    let current = true;
    // What is shown stays when the server does not answer for once.
    void port.get({ projectId, kind, id }).then((answer) => { if (current) setDetail((known) => !answer.ok && known.kind === "ready" ? known : loadedFrom(answer)); });
    return () => { current = false; };
  }, [port, connected, projectId, kind, id, snapshot.observedAtEpochMs, again]);
  if (detail.kind !== "ready") {
    return <>
      <PageHead crumbs={[runsCrumb(projectId), { label: "Run" }]} />
      <div className="page-body">{!port ? <StatePanel title="Not available here"><p>This source lists no runs.</p></StatePanel>
        : detail.kind === "loading" ? <StatePanel busy title="Reading the run…" />
          : <StatePanel title="This run cannot be shown"><p>{detail.message}</p><p><a href={routeHref(runsRoute(projectId))}>Back to the runs</a></p></StatePanel>}</div>
    </>;
  }
  const run = runDetailView(detail.value, snapshot, props.now);
  return <RunDetail run={run} admin={props.admin} actions={props.work && run.cancellable
    ? <CancelWork title={run.title} projectId={run.key.projectId} id={run.key.id} state={run.cancellable} port={props.work} connected={connected} onChanged={() => setAgain((value) => value + 1)} /> : null} />;
}

export function RunDetail(props: { run: RunDetailView; admin?: boolean; actions?: ReactNode }) {
  const { run } = props;
  const { projectId } = run.key;
  const change = (taskId: string, label: string) => <a href={routeHref({ view: "change", projectId, taskId })}>{label}</a>;
  return <article className="detail run-detail" aria-labelledby="run-title">
    <PageHead crumbs={[runsCrumb(projectId), { label: run.title }]}>{props.actions}</PageHead>
    <div className="detail-layout">
      <header className="detail-head">
        <h2 id="run-title">{run.title}</h2>
        <p className="run-headline"><Mark mark={run.mark} /><strong>{run.agentName}</strong><span className="status-chip"><StatusIcon tone={run.tone} />{run.label}</span></p>
        {run.cause ? <p className="quiet">{run.cause}</p> : null}
      </header>
      <div className="detail-main">
        {run.said || run.why || run.criteria.length ? <section className="detail-section" aria-labelledby="run-answer">
          <h3 id="run-answer" className="section-title">{run.kind === "check" ? "The answer" : "What came of it"}</h3>
          {run.said ? <p className="run-text">{run.said}</p> : null}
          {run.why ? <p className={`run-text${run.said ? " quiet" : ""}`}>{run.why}<WaitRemedyLink projectId={projectId} remedy={run.remedy} /></p> : null}
          {run.criteria.length ? <ul className="run-criteria" aria-label="What it checked">
            {run.criteria.map((value, index) => <li key={index}>
              <StatusIcon tone={value.tone} />
              <div><p><strong>{value.criterion}</strong> <span className="quiet">{value.label}</span></p><p className="run-text quiet">{value.evidence}</p></div>
            </li>)}
          </ul> : null}
        </section> : null}
        {run.asked ? <section className="detail-section" aria-labelledby="run-asked">
          <h3 id="run-asked" className="section-title">{run.askedLabel}</h3>
          <pre className="team-instructions">{run.asked}</pre>
        </section> : null}
        {run.activity ? <RunActivity activity={run.activity} over={run.over} end={run} /> : null}
        {!run.said && !run.why && !run.criteria.length && !run.asked && !run.activity ? <section className="detail-section"><p className="quiet">{run.over && run.kind === "setup" && !props.admin ? "Only admins see what it did." : run.over ? "Nothing more was kept of this run." : "It has said nothing yet."}</p></section> : null}
      </div>
      <aside className="properties" aria-labelledby="run-properties">
        <h3 id="run-properties" className="properties-title">Properties</h3>
        <dl>
          <Fact label="Agent">{run.agentId ? <a href={routeHref({ view: "teamAgent", agentId: run.agentId })}>{run.agentName}</a> : run.agentName}</Fact>
          <Fact label="Runs on">{[run.provider, run.model].filter(Boolean).join(" · ")}</Fact>
          <Fact label="Project">{run.projectName}</Fact>
          <Fact label="Change">{run.taskId ? change(run.taskId, run.title) : ""}</Fact>
          <Fact label="Asked by">{run.askedByTaskId ? change(run.askedByTaskId, "See the change") : ""}</Fact>
          <Fact label="Request">{run.requestId ? <a href={run.href}>{run.at || "See it"}</a> : ""}</Fact>
          <Fact label="Pull request">{run.pullRequest ? <Reference value={{ label: run.pullRequest, url: run.pullRequestUrl }} /> : ""}</Fact>
          <Fact label="Step">{run.stepTitle}</Fact>
          <Fact label="Action">{run.actionName}</Fact>
          <Fact label="Started">{run.startedAtEpochMs === null ? "" : formatTimestamp(run.startedAtEpochMs)}</Fact>
          <Fact label={run.over ? "Took" : "Running for"}>{run.duration}</Fact>
          <Fact label="Commands">{run.commands}</Fact>
          <Fact label="Commit">{run.commit ? <Reference value={run.commit} mono /> : ""}</Fact>
          <Fact label="Pushed">{run.pushedCommit ? <Reference value={run.pushedCommit} mono /> : ""}</Fact>
          <Fact label="Branch">{run.branch ? <span className="mono wrap">{run.branch}</span> : ""}</Fact>
          <Fact label="Goes to">{run.baseBranch ? <span className="mono wrap">{run.baseBranch}</span> : ""}</Fact>
        </dl>
      </aside>
    </div>
  </article>;
}

/** Nothing at all when it was not recorded. */
function Fact(props: { label: string; children: ReactNode }) {
  return props.children ? <div><dt>{props.label}</dt><dd>{props.children}</dd></div> : null;
}

function Reference(props: { value: RunReference; mono?: boolean }) {
  const { label, url } = props.value;
  const className = props.mono ? "mono" : undefined;
  return url ? <a className={className} href={url} target="_blank" rel="noopener noreferrer nofollow">{label}</a> : <span className={className}>{label}</span>;
}
