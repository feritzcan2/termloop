import type { ChangeView, StepView } from "../model/change-model.js";
import { formatAgo, formatTimestamp, formatUntil } from "../model/duration.js";
import { shortCommit } from "../model/untrusted.js";
import { routeHref } from "../state/route.js";
import { AttentionNote, Elapsed, GateBadge, PullRequestRef, StepStateBadge, VerdictBadge } from "./parts.js";

const EVALUATOR_LABELS: Record<NonNullable<StepView["evaluator"]>, string> = {
  deterministic: "deterministic check",
  routine: "routine",
  agent: "evaluator agent",
  user: "a person",
};

export function ChangeDetailView(props: { change: ChangeView; now: number }) {
  const { change, now } = props;
  const pr = change.pullRequest;
  return <article className="detail" aria-labelledby="change-title">
    <nav className="crumbs" aria-label="Breadcrumb">
      <a href={routeHref({ view: "overview" })}>Overview</a>
      <span aria-hidden="true">/</span>
      <a href={routeHref({ view: "board", projectId: change.projectId, attentionOnly: false })}>{change.projectName}</a>
    </nav>
    <header className="detail-head">
      <h2 id="change-title">{change.title}</h2>
      <div className="detail-facts">
        {change.closed ? <span className="verdict verdict-notReached">Closed</span> : <VerdictBadge verdict={change.verdict} />}
        <span>at <strong>{change.positionTitle}</strong></span>
        <Elapsed since={change.sinceEpochMs} now={now} prefix="for " />
      </div>
      {pr ? <dl className="detail-pr">
        <div><dt>Pull request</dt><dd><PullRequestRef pullRequest={pr} />{pr.draft ? <span className="draft-tag">Draft</span> : null}</dd></div>
        {pr.title !== change.title ? <div><dt>PR title</dt><dd>{pr.title}</dd></div> : null}
        <div><dt>Author</dt><dd>{pr.authorLogin ? `@${pr.authorLogin}` : "unknown"}</dd></div>
        <div><dt>Branch</dt><dd className="mono">{pr.headBranch} → {pr.baseBranch}</dd></div>
        <div><dt>Head commit</dt><dd className="mono">{change.headCommit ?? "not reported"}</dd></div>
      </dl> : <p className="quiet">No pull request is linked to this change.</p>}
      {change.attention ? <AttentionNote attention={change.attention} /> : null}
    </header>

    <section aria-labelledby="path-heading">
      <h3 id="path-heading" className="section-title">Path through the Playbook</h3>
      {change.steps.length === 0
        ? <p className="quiet">This Project has no Playbook milestones.</p>
        : <ol className="path">{change.steps.map((step, index) => <StepItem key={step.milestoneId} step={step} index={index} now={now} />)}</ol>}
    </section>

    <section aria-labelledby="landings-heading">
      <h3 id="landings-heading" className="section-title">Branches reached</h3>
      {change.landings === null
        ? <p className="quiet">This server does not report which branches a change has reached yet.</p>
        : change.landings.length === 0
          ? <p className="quiet">Not on any tracked branch yet.</p>
          : <table className="landings">
            <thead><tr><th scope="col">Branch</th><th scope="col">Commit</th><th scope="col">Carried by</th><th scope="col">Reached</th></tr></thead>
            <tbody>{change.landings.map((landing) => <tr key={landing.branch}>
              <th scope="row" className="mono">{landing.branch}</th>
              <td className="mono">{shortCommit(landing.commitOid) ?? "unknown"}</td>
              <td>{landing.pullRequestNumber !== null ? `#${landing.pullRequestNumber}` : "direct push"}</td>
              <td><time dateTime={new Date(landing.landedAtEpochMs).toISOString()} title={formatTimestamp(landing.landedAtEpochMs)}>{formatAgo(landing.landedAtEpochMs, now)}</time></td>
            </tr>)}</tbody>
          </table>}
    </section>
  </article>;
}

function StepItem(props: { step: StepView; index: number; now: number }) {
  const { step, now } = props;
  return <li className={`path-step state-${step.state}${step.isCurrent ? " current" : ""}`} aria-current={step.isCurrent ? "step" : undefined}>
    <span className="path-marker" aria-hidden="true">{props.index + 1}</span>
    <div className="path-body">
      <header className="path-head">
        <h4>{step.title}</h4>
        <StepStateBadge state={step.state} />
        <GateBadge gate={step.gate} />
        {step.isCurrent ? <span className="current-tag">Current step</span> : null}
      </header>
      <dl className="path-facts">
        {step.checkLabel ? <div><dt>Check</dt><dd>{step.checkLabel}</dd></div> : null}
        {step.gate === "human" ? <div><dt>Approver</dt><dd>{step.approver ?? "any person"}</dd></div> : null}
        {step.evaluator ? <div><dt>Decided by</dt><dd>{EVALUATOR_LABELS[step.evaluator]}</dd></div> : null}
        {step.decidedAtEpochMs !== null ? <div><dt>When</dt><dd><time dateTime={new Date(step.decidedAtEpochMs).toISOString()}>{formatTimestamp(step.decidedAtEpochMs)}</time> ({formatAgo(step.decidedAtEpochMs, now)})</dd></div> : null}
        {step.reviewedCommit ? <div><dt>Reviewed commit</dt><dd className="mono">{step.reviewedCommit}{step.reviewedOlderCommit ? <span className="stale-note inline">older than the pull request head</span> : null}</dd></div> : null}
        {step.waitingOn ? <div><dt>Waiting on</dt><dd>{step.waitingOn}</dd></div> : null}
        {step.state === "waiting" && step.nextAttemptAtEpochMs !== null ? <div><dt>Next check</dt><dd>{formatUntil(step.nextAttemptAtEpochMs, now)}</dd></div> : null}
        {step.fallback ? <div><dt>Check fallback</dt><dd>{step.fallback}</dd></div> : null}
        {step.rewindCount > 0 ? <div><dt>Sent back</dt><dd>{step.rewindCount} {step.rewindCount === 1 ? "time" : "times"}</dd></div> : null}
      </dl>
      {step.evidence
        ? <div className="evidence"><span className="visually-hidden">Evidence: </span>{step.evidence}</div>
        : step.state === "notReached" ? null : <p className="quiet">No evidence recorded.</p>}
    </div>
  </li>;
}
