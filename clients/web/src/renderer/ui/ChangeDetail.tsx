import { Fragment } from "react";
import type { ChangeRouteView, StopView } from "../model/route-model.js";
import { READS_ONLY_HERE, type ChangeView, type LandingView, type ManualMoveView, type StepView } from "../model/change-model.js";
import type { FlowUnmatched } from "../model/flow-changes.js";
import { MATCH_WORDS, personHasTo, sameChangeWords, type LaterPullRequest } from "../model/later-pull-request.js";
import { sentWords } from "../model/developer-message.js";
import { BELONG_TOGETHER, type ActionRunView } from "../model/action-model.js";
import type { FixerRunView, StepFixerView } from "../model/fixer-model.js";
import { formatAgo, formatTimestamp, formatUntil } from "../model/duration.js";
import { routeHref } from "../state/route.js";
import { Glyph, StatusIcon } from "./icons.js";
import type { TerminalViewerPort } from "../terminal-watch.js";
import { Unmatched } from "./FlowParts.js";
import { LineStates } from "./LineStates.js";
import { developersHref } from "./Developers.js";
import { needsYou } from "../model/line-changes.js";
import { KindBadge } from "./StepKind.js";
import { DecisionPanel, type DecisionControls } from "./DecisionPanel.js";
import { SetUpEnvironment } from "./SetUpEnvironment.js";
import { TerminalsSection } from "./TerminalPanel.js";
import { TryAgain, type ActAgain, type CheckAgain } from "./TryAgain.js";
import { AttentionNote, Elapsed, PageHead, PullRequestRef, StepStateBadge, VerdictBadge } from "./parts.js";

export type { DecisionControls } from "./DecisionPanel.js";

const EVALUATOR_LABELS: Record<NonNullable<StepView["evaluator"]>, string> = {
  deterministic: "TermLoop's own check",
  routine: "routine",
  agent: "an agent",
  user: "a person",
};

/** One change. `decide` is present only for a session the server reported
    as full scope; everyone sees who decided what. `terminals` lets anyone
    signed in watch (never type into) the change's terminals. */
export function ChangeDetailView(props: { change: ChangeView; now: number; /** The pull requests that may be this change. */ unmatched?: readonly FlowUnmatched[]; /** May turn its developer on. */ admin?: boolean; decide?: DecisionControls | null; terminals?: TerminalViewerPort | null; /** Null for someone who may not. */ onActAgain?: ActAgain | null; onCheckAgain?: CheckAgain | null }) {
  const { change, now } = props;
  const pr = change.pullRequest;
  const boardHref = routeHref({ view: "board", projectId: change.projectId, attentionOnly: false });
  return <article className="detail calm" aria-labelledby="change-title">
    <PageHead crumbs={[
      { label: "Changes", href: boardHref },
      { label: pr ? pr.ref : "Change" },
    ]} />
    <div className="detail-layout">
      <header className="detail-head">
        <h2 id="change-title">{change.title}</h2>
        {pr && pr.title !== change.title ? <p className="detail-sub"><span className="visually-hidden">PR title: </span>{pr.title}</p> : null}
        {change.attention && !change.stop ? <AttentionNote attention={change.attention.kind === "cannotEvaluate" ? { ...change.attention, label: `Technical error at ${change.positionTitle}` } : change.attention} /> : null}
        {change.stop && !change.closed ? <StoppedNote stop={change.stop} told={change.steps.some((step) => step.evidence.includes(change.stop!.evidence))} independent={change.independent} now={now} canMove={Boolean(props.decide && change.decisionBasis && change.steps[change.decisionBasis.passedMilestoneCount]?.milestoneId === change.standings.find((standing) => standing.stopped)?.milestoneId)} /> : null}
        {change.off ? <OffNote change={change} admin={props.admin ?? false} /> : null}
        {change.closedUnmerged && !change.closed && !change.off ? <p className="quiet">Nothing lands until a person decides what happens to it.</p> : null}
        {change.opened.map((pull) => <p key={pull.label}><strong>{pull.url ? <a href={pull.url} target="_blank" rel="noopener noreferrer nofollow">{pull.label}</a> : pull.label}</strong> <span className="quiet">{pull.standing}</span>{pull.taskId ? <> <a href={routeHref({ view: "change", projectId: change.projectId, taskId: pull.taskId })}>See it here</a></> : null}</p>)}
        {change.openedFor.map((origin) => <p key={`${origin.taskId}:${origin.step}`}>{origin.fix ? "Fixes" : "Follows from"} <a href={routeHref({ view: "change", projectId: change.projectId, taskId: origin.taskId })}>{origin.title}</a> <span className="quiet">at {origin.step}</span></p>)}
        {change.perChange && (change.opened.length || change.openedFor.length) ? <p className="quiet">{BELONG_TOGETHER}</p> : null}
        {change.verdictOnOlderCommit ? <p className="stale-note">The current verdict was given for an older commit than the pull request head.</p> : null}
      </header>
      <div className="detail-main">
        {change.later.length || props.unmatched?.length ? <section className="detail-section" aria-labelledby="later-heading">
          <h3 id="later-heading" className="section-title">{change.later.length > 1 ? "Later pull requests" : "Second pull request"}</h3>
          {props.unmatched?.map((pull) => <Unmatched key={pull.number} pull={pull} projectId={change.projectId} />)}
          {change.later.map((pull) => <LaterPull key={pull.number} pull={pull} off={change.off} done={change.landings.some((landing) => landing.branch === pull.branch)} replaced={change.later.some((other) => other.number > pull.number && other.branch === pull.branch)} now={now} />)}
        </section> : null}

        <section className="detail-section" aria-labelledby="path-heading">
          <h3 id="path-heading" className="section-title">Path</h3>
          {change.lastManualMove ? <ManualMoveNote move={change.lastManualMove} now={now} /> : null}
          {change.route ? <RouteNote route={change.route} /> : null}
          {change.steps.length === 0
            ? <p className="quiet">This Project has no Playbook steps.</p>
            : change.lines.length < 2 ? <Steps change={change} first={0} end={change.steps.length} now={now} onActAgain={props.onActAgain ?? null} onCheckAgain={props.onCheckAgain ?? null} />
              : change.lines.map(({ line, state, word }) => <section key={line.key} className="path-line" aria-labelledby={`line-${line.key}`}>
                <h4 id={`line-${line.key}`}>{line.name}{line.detail ? <> <span>{line.detail}</span></> : null}</h4>
                {state === "notFollowed" ? <p className="quiet">{word}</p> : null}
                <Steps change={change} first={line.first} end={line.end} now={now} onActAgain={props.onActAgain ?? null} onCheckAgain={props.onCheckAgain ?? null} />
              </section>)}
          {change.removedStepFixes.length ? <div className="removed-step-fixes">
            <p className="field-hint">Fixed at a step that is no longer in this Playbook</p>
            {change.removedStepFixes.map((run) => <PushedFix key={run.key} run={run} now={now} showStep />)}
          </div> : null}
        </section>

        {props.decide ? <DecisionPanel key={`decide:${change.taskId}`} change={change} controls={props.decide} /> : null}

        <TerminalsSection key={`terminals:${change.taskId}`} sessions={change.sessions} source={props.terminals} />

        <section className="detail-section" aria-labelledby="landings-heading">
          <h3 id="landings-heading" className="section-title">Where this change is</h3>
          {change.landings.length === 0
            ? <p className="quiet">{change.closedUnmerged
              ? "Not on any tracked branch. Its pull request was closed without merging, so nothing landed."
              : "Not on any tracked branch yet."}</p>
            : <ol className="path trail" aria-label="Branches the change reached, in order of arrival">
              {change.landings.map((landing, index) => <LandingStop
                key={`${index}:${landing.branch}`}
                landing={landing}
                index={index}
                furthest={index === change.landings.length - 1}
                now={now}
              />)}
            </ol>}
          {change.closedUnmerged && change.landings.length > 0
            ? <p className="trail-note quiet">Its pull request was closed without merging, so it travels no further on its own.</p>
            : null}
        </section>
      </div>

      <aside className="properties" aria-labelledby="properties-heading">
        <h3 id="properties-heading" className="properties-title">Properties</h3>
        <dl>
          <div><dt>Status</dt><dd>{change.closed ? <span className="status-chip status-notReached"><StatusIcon tone="notReached" />{change.closedUnmerged ? "Closed, pull request not merged" : "Closed"}</span> : <VerdictBadge verdict={change.verdict} asks={needsYou(change)} />}</dd></div>
          {change.lines.length > 1 ? <div><dt>Lines</dt><dd><LineStates lines={change.lines} words /></dd></div> : <div><dt>Step</dt><dd>{change.positionTitle}</dd></div>}
          {change.standings.length > 1 ? null : <div><dt>At this step</dt><dd><Elapsed since={change.sinceEpochMs} now={now} prefix="for " /></dd></div>}
          <div><dt>Agent runs</dt><dd><a href={routeHref({ view: "runs", filter: { taskId: change.taskId } })}>See its runs</a></dd></div>
          {pr ? <>
            <div><dt>Pull request</dt><dd><PullRequestRef pullRequest={pr} />{pr.draft ? <span className="draft-tag">Draft</span> : null}</dd></div>
            <div><dt>Author</dt><dd>{pr.authorLogin ? `@${pr.authorLogin}` : "unknown"}</dd></div>
            <div><dt>Branch</dt><dd className="mono wrap">{pr.headBranch} → {pr.baseBranch}</dd></div>
          </> : <div><dt>Pull request</dt><dd className="quiet">No pull request is linked to this change.</dd></div>}
          <div><dt>Furthest branch</dt><dd className={change.furthestBranch ? "mono wrap" : "quiet"}>{change.furthestBranch ?? "none yet"}</dd></div>
          {change.headCommit ? <div><dt>{change.headCommitReported ? "Head commit" : "Last reviewed commit"}</dt><dd className="mono">{change.headCommit}</dd></div> : null}
          <div><dt>Project</dt><dd><a href={boardHref}>{change.projectName}</a></dd></div>
        </dl>
      </aside>
    </div>
  </article>;
}

const LATER_STATES = { open: "Open", merged: "Merged", closedUnmerged: "Closed without merging" } as const;

/** A pull request that brings the change to a later branch, and whether it is
    the same change. The evidence is an agent's own and renders as text. */
function LaterPull(props: { pull: LaterPullRequest; /** Nobody has to do anything about it. */ off: boolean; /** The change is on its branch. */ done: boolean; replaced: boolean; now: number }) {
  const { pull, now } = props;
  const { comparison } = pull;
  const todo = props.off || props.done || props.replaced ? null : personHasTo(pull);
  return <div className="later-pull" role="group" aria-label={`Pull request ${pull.number} to ${pull.branch}`}>
    <p className="later-pull-title"><strong>{pull.url ? <a href={pull.url} target="_blank" rel="noopener noreferrer nofollow">#{pull.number}</a> : `#${pull.number}`}</strong> <span>to {pull.branch}</span> <span className="later-pull-state">{pull.revertedBy === null ? LATER_STATES[pull.state] : `Taken back by #${pull.revertedBy}`}</span></p>
    {todo ? <p className="later-pull-todo"><span className="status-dot" /><span><strong>Needs you.</strong> {todo}</span></p> : null}
    <dl className="path-facts">
      <div><dt>Matched</dt><dd>{MATCH_WORDS[pull.matchedBy]}</dd></div>
      <div><dt>Same change</dt><dd>{sameChangeWords(pull)}</dd></div>
      {comparison ? <div><dt>Compared</dt><dd><span className="mono">{comparison.first ?? "?"}</span> with <span className="mono">{comparison.second ?? "?"}</span>, {formatAgo(comparison.atEpochMs, now)}</dd></div> : null}
    </dl>
    {comparison ? <div className="evidence"><span className="visually-hidden">What the agent found: </span>{comparison.evidence}</div> : null}
  </div>;
}

const CARRIER_LABELS: Record<LandingView["carrier"], string> = {
  own: "its own pull request",
  later: "its own later pull request",
  promotion: "a promotion pull request",
  direct: "no pull request",
};

function LandingStop(props: { landing: LandingView; index: number; furthest: boolean; now: number }) {
  const { landing, now } = props;
  return <li className={`path-step${props.furthest ? " furthest" : ""}`}>
    <span className="path-marker" aria-hidden="true"><Glyph name="branch" /></span>
    <div className="path-body">
      <header className="path-head">
        <h4><span className="path-index">{props.index + 1}.</span> {landing.branch}</h4>
        {props.furthest ? <span className="current-tag">Furthest</span> : null}
      </header>
      <dl className="path-facts">
        <div><dt>Commit</dt><dd className="mono">{landing.commit ?? "not reported"}</dd></div>
        <div><dt>Carried by</dt><dd>{landing.pullRequestNumber === null
          ? `Reached ${landing.branch} by a direct merge`
          : <>#{landing.pullRequestNumber} <span className="carrier">({CARRIER_LABELS[landing.carrier]})</span></>}</dd></div>
        <div><dt>Arrived</dt><dd><time dateTime={new Date(landing.landedAtEpochMs).toISOString()}>{formatTimestamp(landing.landedAtEpochMs)}</time> ({formatAgo(landing.landedAtEpochMs, now)})</dd></div>
      </dl>
    </div>
  </li>;
}

const VERDICT_WORDS: Partial<Record<StepView["state"], string>> = { passed: "Passed", blocked: "Blocked", waiting: "Answered" };

/** Why nothing happens about it, and for an admin where to change that. */
function OffNote(props: { change: ChangeView; admin: boolean }) {
  const { change } = props;
  if (!change.pullRequest?.authorLogin) return <p className="quiet">Nothing new starts for this change, because GitHub names no author.</p>;
  return <p className="quiet">Nothing new starts for this change until {props.admin ? <>its developer is turned on under <a href={developersHref(change.projectId)}>Developers</a></> : "an admin turns its developer on"}.</p>;
}

/** The walk ended before Done. The reason and evidence are the server's
    record; evidence is untrusted and renders as text. */
function StoppedNote(props: { stop: StopView; /** Its step gives the same reason below. */ told: boolean; /** Its other lines go on. */ independent: boolean; now: number; canMove: boolean }) {
  const { stop, now } = props;
  return <div className="stopped-note" role="note" aria-label="Stopped: needs a person">
    <p className="asks"><StatusIcon tone="stopped" /><strong>Stopped: needs a person</strong> <span className="quiet">{formatAgo(stop.atEpochMs, now)}</span></p>
    <p>{stop.reason}</p>
    {stop.evidence && !props.told ? <div className="evidence"><span className="visually-hidden">Evidence: </span>{stop.evidence}</div> : null}
    {props.canMove ? <p className="quiet">Pass the step, send the change back or have it checked again below.</p> : props.independent ? null : <p className="quiet">Nothing happens until an admin moves it.</p>}
  </div>;
}

/** The steps this change walked, when that is not simply their order. */
function RouteNote(props: { route: ChangeRouteView }) {
  const { walked, lastExit } = props.route;
  return <div className="route-note" role="note" aria-label="This change's own path">
    {walked.length ? <p><strong>Its path:</strong> {walked.map((step) => step.arrivals > 1 ? `${step.title} (arrived ${step.arrivals} times)` : step.title).join(" → ")}</p> : null}
    {lastExit ? <p className="quiet">Last: {lastExit}</p> : null}
  </div>;
}

const DIRECTION_WORDS: Record<ManualMoveView["direction"], string> = {
  forward: "moved it forward",
  backward: "sent it back",
  same: "had it checked again",
};

/** The last hand-given move, as the server keeps it. Names and reason are
    untrusted text and render as text. */
function ManualMoveNote(props: { move: ManualMoveView; now: number }) {
  const { move, now } = props;
  const where = move.direction === "same" ? `at ${move.from}` : `from ${move.from} to ${move.to}`;
  return <div className="manual-move" role="note" aria-label="Last moved by hand">
    <p><strong>Last moved by hand:</strong> {move.by} {DIRECTION_WORDS[move.direction]} {where}, <time dateTime={new Date(move.atEpochMs).toISOString()}>{formatTimestamp(move.atEpochMs)}</time> ({formatAgo(move.atEpochMs, now)}).</p>
    {move.reason ? <p className="attribution-reason">{move.reason}</p> : <p className="quiet">No reason was recorded.</p>}
    {move.earlierPipeline ? <p className="stale-note">Made on an earlier version of this Playbook; the step names may have changed since.</p> : null}
  </div>;
}

/** The steps from `first` up to but not including `end`. */
function Steps(props: { change: ChangeView; first: number; end: number; now: number; onActAgain: ActAgain | null; onCheckAgain: CheckAgain | null }) {
  const { change, first } = props;
  return <ol className="path" start={first + 1}>{change.steps.slice(first, props.end).map((step, at) => {
    const standing = change.standings.find((value) => value.index === first + at);
    return <StepItem key={step.milestoneId} projectId={change.projectId} step={step} index={first + at} stopped={standing?.stopped ?? false} off={change.off} asks={Boolean(standing?.attention && !standing.fixing)} working={standing?.verdict === "evaluating" && step.gate !== "deterministic"} now={props.now} onActAgain={props.onActAgain} onTry={step.error && props.onCheckAgain ? () => props.onCheckAgain!({ projectId: change.projectId, taskId: change.taskId, milestoneId: step.milestoneId }) : null} nested={change.lines.length > 1} />;
  })}</ol>;
}

function StepItem(props: { projectId: string; step: StepView; index: number; stopped: boolean; /** Its developer is. */ off: boolean; asks: boolean; working: boolean; now: number; onActAgain: ActAgain | null; /** Has it asked now. */ onTry: (() => Promise<string | null>) | null; /** Under a line's own heading. */ nested: boolean }) {
  const { step, now } = props;
  const Heading = props.nested ? "h5" : "h4";
  // It stands here, but nobody waits for an answer.
  const rests = props.off && step.isCurrent && step.state === "waiting" && !props.working;
  return <li className={`path-step state-${step.state}${step.isCurrent ? " current" : ""}`} aria-current={step.isCurrent ? "step" : undefined}>
    <span className={`path-marker${props.asks ? " asks" : ""}`} aria-hidden="true"><StatusIcon tone={props.working ? "evaluating" : rests ? "off" : step.error ? "error" : step.state} /></span>
    <div className="path-body">
      <header className="path-head">
        <Heading><span className="path-index">{props.index + 1}.</span> {step.title}</Heading>
        {props.working || rests || step.error ? null : <StepStateBadge state={step.state} />}
        <KindBadge kind={step.kind} working={props.working} />
        {step.isCurrent ? <span className={`current-tag${props.off ? " off" : ""}`}>{props.stopped ? "Stopped here" : "Current step"}</span> : step.walked ? <span className="walked-tag">On its path</span> : null}
      </header>
      {step.error ? <div className="step-error">
        <p><strong>Technical error:</strong> {step.error.message}<SetUpEnvironment projectId={props.projectId} remedy={step.error.remedy ?? null} /></p>
        {props.onTry ? <TryAgain act={props.onTry} /> : null}
      </div> : null}
      <dl className="path-facts">
        {step.checkLabel ? <div><dt>Check</dt><dd>{step.checkLabel}</dd></div> : null}
        {step.gate === "human" ? <div><dt>Approver</dt><dd>{step.approver ?? "any person"}</dd></div> : null}
        {step.decidedBy
          ? <div><dt>Decided by</dt><dd>{step.decidedBy} (by hand)</dd></div>
          : step.evaluator ? <div><dt>Decided by</dt><dd>{EVALUATOR_LABELS[step.evaluator]}</dd></div> : null}
        {step.decidedAtEpochMs !== null ? <div><dt>When</dt><dd><time dateTime={new Date(step.decidedAtEpochMs).toISOString()}>{formatTimestamp(step.decidedAtEpochMs)}</time> ({formatAgo(step.decidedAtEpochMs, now)})</dd></div> : null}
        {step.reviewedCommit ? <div><dt>Reviewed commit</dt><dd className="mono">{step.reviewedCommit}{step.reviewedOlderCommit ? <span className="stale-note inline">older than the pull request head</span> : null}</dd></div> : null}
        {step.waitingOn ? <div><dt>Waiting on</dt><dd>{step.waitingOn}</dd></div> : null}
        {step.state === "waiting" && step.nextAttemptAtEpochMs !== null ? <div><dt>Next check</dt><dd>{formatUntil(step.nextAttemptAtEpochMs, now)}</dd></div> : null}
        {step.fallback ? <div><dt>Check fallback</dt><dd>{step.fallback}</dd></div> : null}
        {step.rewindCount > 0 ? <div><dt>Sent back</dt><dd>{step.rewindCount} {step.rewindCount === 1 ? "time" : "times"}</dd></div> : null}
      </dl>
      {step.decidedBy && step.state !== "notReached"
        ? <p className="attribution"><strong>{VERDICT_WORDS[step.state] ?? "Answered"} by {step.decidedBy}</strong>{step.decisionReason ? <>: <span className="attribution-reason">{step.decisionReason}</span></> : null}</p>
        : null}
      {step.dockerWait ? <p className="field-hint" role="status">{step.dockerWait}<SetUpEnvironment projectId={props.projectId} remedy="docker" /></p> : null}
      {step.readingOnly ? <p className="field-hint">{step.readingOnly}<SetUpEnvironment projectId={props.projectId} remedy={step.readingOnly === READS_ONLY_HERE ? "runEnvironment" : null} /></p> : null}
      {step.fixer?.fix ? <PushedFix run={step.fixer.fix} now={now} /> : null}
      {step.evidence ? <div className="evidence"><span className="visually-hidden">Evidence: </span>{step.evidence}</div> : null}
      {step.fixer ? <StepFixer projectId={props.projectId} fixer={step.fixer} now={now} /> : null}
      {step.actions.length ? <StepActionRuns projectId={props.projectId} runs={step.actions} now={now} onActAgain={props.onActAgain} /> : null}
    </div>
  </li>;
}

/** A commit an agent pushed to fix the pull request. Its name and summary are
    untrusted and render as text; the link is built from the pull request's
    own repository. */
function PushedFix(props: { run: FixerRunView; now: number; showStep?: boolean }) {
  const { run, now } = props;
  return <div className="step-fix" role="note" aria-label={`Fixed by ${run.agentName}`}>
    <p className="step-fix-title"><StatusIcon tone={run.tone} /><strong>Fixed by {run.agentName}</strong></p>
    {run.detail ? <p>{run.detail}</p> : null}
    <dl className="path-facts">
      {props.showStep ? <div><dt>Step</dt><dd>{run.stepTitle}</dd></div> : null}
      {run.pushedCommit ? <div><dt>Commit</dt><dd className="mono">{run.pushedCommitUrl
        ? <a href={run.pushedCommitUrl} target="_blank" rel="noopener noreferrer nofollow">{run.pushedCommit}</a>
        : run.pushedCommit}</dd></div> : null}
      {run.commands ? <div><dt>Commands</dt><dd>{run.commands}</dd></div> : null}
      <div><dt>When</dt><dd><time dateTime={new Date(run.atEpochMs).toISOString()}>{formatTimestamp(run.atEpochMs)}</time> ({formatAgo(run.atEpochMs, now)})</dd></div>
    </dl>
  </div>;
}

/** What the step posted, or could not post, about its answers. */
function StepActionRuns(props: { projectId: string; runs: readonly ActionRunView[]; now: number; onActAgain: ActAgain | null }) {
  return <ul className="team-runs" aria-label="What this step did">
    {props.runs.map((run) => <li key={run.key}>
      <span className="status-chip"><StatusIcon tone={run.tone} />{run.label}</span>
      <div className="team-run-main">
        <p>{run.sentTo ? sentWords(run.sentTo) : run.on}{run.headCommit ? <span className="quiet"> at <span className="mono">{run.headCommit}</span></span> : null}{run.commentUrl ? <>, <a href={run.commentUrl} target="_blank" rel="noopener noreferrer nofollow">open the comment</a></> : null}{run.pullRequest ? <>, <strong>{run.pullRequest.label}</strong></> : null}{run.pullRequests.length ? <>, opened {run.pullRequests.map(({ number, url }, index) => <Fragment key={number}>{index ? ", " : ""}{url ? <a href={url} target="_blank" rel="noopener noreferrer nofollow">#{number}</a> : `#${number}`}</Fragment>)}</> : null}</p>
        {run.message ? <p className="team-run-evidence">{run.message}</p> : null}
        {run.note ? <p className="team-run-evidence quiet">{run.note}</p> : null}
        {run.reason ? <p className="team-run-evidence">{run.reason}<SetUpEnvironment projectId={props.projectId} remedy={run.remedy} /></p> : null}
        {run.repeatId && props.onActAgain ? <TryAgain act={() => props.onActAgain!(run.repeatId!)} warning={run.mayRepeat ? "TermLoop does not repeat it by itself. If it did happen, trying again does it twice." : undefined} /> : null}
      </div>
      <Elapsed since={run.atEpochMs} now={props.now} />
    </li>)}
  </ul>;
}

/** The step's fixer and what each of its runs did. Agent text and paths are
    untrusted and render as text. */
function StepFixer(props: { projectId: string; fixer: StepFixerView; now: number }) {
  const { fixer, now } = props;
  // A single pushed run is already told in full by `PushedFix`.
  const listed = fixer.fix && fixer.runs.length === 1 ? [] : fixer.runs;
  if (fixer.fix && !listed.length && !fixer.waiting) return null;
  return <div className="step-fixer">
    <p className="field-hint">{fixer.agentName ? <><strong>{fixer.agentName}</strong> may change the pull request when this step is blocked.</> : listed.length ? "Fixes tried at this step" : "An agent may change the pull request when this step is blocked."}</p>
    {fixer.waiting ? <p className="stale-note" role="status">The fixer has not started. {fixer.waiting}<SetUpEnvironment projectId={props.projectId} remedy={fixer.remedy} /></p> : null}
    {listed.length ? <ul className="team-runs" aria-label="Fixer runs">
      {listed.map((run) => <li key={run.key}>
        <span className="status-chip"><StatusIcon tone={run.tone} />{run.label}</span>
        <div className="team-run-main">
          <p>{run.agentName} <span className="quiet">attempt {run.attempt}{run.headCommit ? <> on <span className="mono">{run.headCommit}</span></> : null}</span>{run.pushedCommit ? <>: <span className="mono">{run.pushedCommit}</span></> : null}</p>
          {run.commands ? <p className="field-hint">{run.commands}</p> : null}
          {run.detail ? <p className="team-run-evidence">{run.detail}</p> : null}
        </div>
        <Elapsed since={run.atEpochMs} now={now} />
      </li>)}
    </ul> : null}
  </div>;
}
