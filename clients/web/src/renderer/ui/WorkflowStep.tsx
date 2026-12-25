import { useState } from "react";
import type { PlaybookMilestoneDto } from "@termloop/contract/current";
import { READS_ONLY_HERE } from "../model/change-model.js";
import type { CardAnswer, CountedChange, CountedPart } from "../model/line-changes.js";
import type { FlowRelease } from "../model/flow-changes.js";
import { addRequest, noRequest, stepByline, stepStory, type AddOffer } from "../model/flow-words.js";
import type { ActionGroup } from "../model/action-groups.js";
import type { StepGroup } from "../model/step-groups.js";
import type { StepLearning } from "../model/step-learning.js";
import type { StepTrial, TriableChange } from "../model/step-trials.js";
import type { ChangePath } from "../model/change-path.js";
import { agentDecides, agentName, stepFacts, type Fact, type NamedAgents } from "../model/workflow-facts.js";
import { routeHref } from "../state/route.js";
import { StatusIcon } from "./icons.js";
import type { Loaded } from "./parts.js";
import { WaitRemedyLink } from "./WaitRemedyLink.js";
import { StepActions } from "./StepActions.js";
import { StepChanges } from "./StepChanges.js";
import { TryAgain, type ActAgain } from "./TryAgain.js";
import { StepLearned } from "./StepLearning.js";
import { StepTrials, TryStepForm } from "./TryStep.js";

/** Facts the story above them tells already. */
const TOLD: ReadonlySet<string> = new Set(["Needs", "Answered by", "If yes", "Does on no", "If no", "If not fixed"]);

/** Changes named behind a number, and with each "Show more". */
const NAMED = 20;

/** One step beside the flow: the changes there first, and folded below them
    what it does and what its agents are told in full. Changing it is asked for. */
export function StepPanel(props: Readonly<{
  steps: readonly PlaybookMilestoneDto[];
  index: number;
  agents: NamedAgents;
  /** How often a fixer may try; null while that is not known. */
  attempts: number | null;
  path: ChangePath;
  projectId: string;
  /** The change that is followed, and what it got here. */
  followed: Readonly<{ taskId: string; label: string; answer: CardAnswer }> | null;
  /** Its line starts by itself. */
  independent: boolean;
  /** Its changes, by what came of them. */
  groups: readonly StepGroup[];
  /** What it does after its answers, by how that stands. */
  actions: readonly ActionGroup[];
  /** Has one that failed done again. */
  onActAgain: ActAgain | null;
  /** The release pull requests that lead to the branch it waits for. */
  releases: readonly FlowRelease[];
  /** Its agent may run commands, but only reads in this Project. */
  readingOnly: boolean;
  /** How often a change may come to one step. */
  entries: number;
  /** What came of trying it, the newest first. */
  trials: readonly StepTrial[];
  /** Absent for someone who may only look, and where no agent answers. */
  tryIt: Readonly<{ changes: readonly TriableChange[]; onTry: (taskId: string) => Promise<string | null> }> | null;
  /** What the first run of its agent taught. */
  learning: StepLearning | null;
  /** Has its next run be its trial again. Absent for someone who may only look. */
  onSetTrial: ((on: boolean) => Promise<string | null>) | null;
  /** Writes the start of a request to the assistant. */
  onRequest: ((request: string) => void) | null;
  now: number;
  /** Absent for someone who may only look. */
  onAsk: (() => void) | null;
  /** What could come behind it; choosing only writes the request. */
  add: Readonly<{ offers: readonly AddOffer[]; jobs: Loaded<unknown>; onRequest: (request: string) => void }> | null;
}>) {
  const { steps, index, agents } = props;
  const step = steps[index]!;
  const story = stepStory(steps, index, agents, props.attempts, props.path, props.independent);
  const facts = stepFacts(steps, index, agents, props.independent, props.path.tracked).filter((fact) => !TOLD.has(fact.label));
  const quoted = (fact: Fact) => fact.quoted === true || fact.label === "Told to";
  // What it stands at here is said once, in the list below.
  const listed = props.groups.some((group) => group.key !== "off" && group.changes.some((change) => change.state && change.taskId === props.followed?.taskId));
  // Where nothing stands there is nothing else to read.
  const [explained] = useState(!props.groups.length && !props.actions.length && !props.releases.length);
  const [trying, setTrying] = useState(false);
  return <div className="step-panel">
    <p className="step-byline">{stepByline(step, agents, props.path)}</p>
    {props.readingOnly ? <p className="step-note"><StatusIcon tone="error" /><span>Cannot run tests here<WaitRemedyLink projectId={props.projectId} /></span></p> : null}
    {props.followed && !listed ? <section className="step-followed">
      <h4><a href={routeHref({ view: "change", projectId: props.projectId, taskId: props.followed.taskId })}>{props.followed.label}</a>{props.followed.answer.parts.length ? `: ${props.followed.answer.parts.map((part) => part.text).join(", ")}` : null}</h4>
      {props.followed.answer.reason ? <p className="quiet">{props.followed.answer.reason}</p> : null}
    </section> : null}
    <StepLearned learning={props.learning} onSet={props.onSetTrial} onAsk={props.onRequest} />
    <StepTrials trials={props.trials} now={props.now} />
    <StepActions groups={props.actions} projectId={props.projectId} onActAgain={props.onActAgain} />
    <StepChanges groups={props.groups} projectId={props.projectId} />
    {props.releases.map((release) => <ReleaseCarries key={release.number} release={release} projectId={props.projectId} />)}
    <details className="step-how" open={explained}>
      <summary>How this step works</summary>
      <p className="step-story">{story.who}</p>
      {props.readingOnly ? <p className="step-story">{READS_ONLY_HERE}</p> : null}
      <dl className="step-exits">
        <div className="yes"><dt>Yes</dt><dd>{story.yes}</dd></div>
        <div className="no"><dt>{story.unclear === null ? "No" : "Work is missing"}</dt><dd>{story.no}</dd></div>
        {story.unclear === null ? null : <div><dt>The agent cannot tell</dt><dd>{story.unclear}</dd></div>}
      </dl>
      {facts.filter(quoted).map((fact) => <details key={fact.label} className="step-told">
        <summary>{heading(step, fact, agents)}</summary>
        <p>{fact.text}</p>
      </details>)}
      <FactList facts={[...facts.filter((fact) => !quoted(fact)), { label: "At most", text: `A change comes to one step ${props.entries} ${props.entries === 1 ? "time" : "times"}, then it stops and waits for you` }]} />
    </details>
    {props.onAsk || props.add || props.tryIt ? <div className="step-asks">
      {props.tryIt ? <button type="button" className="button" aria-expanded={trying} onClick={() => setTrying(!trying)}>Try this step</button> : null}
      {props.onAsk ? <button type="button" className="button" onClick={props.onAsk}>Ask to change this</button> : null}
      {props.add ? <AddAfter {...props.add} step={step} /> : null}
    </div> : null}
    {props.tryIt && trying ? <TryStepForm {...props.tryIt} hint="The agent really looks at it. The change does not move, and none of the actions after the answer run." first={props.followed?.taskId ?? null} running={props.trials.some((trial) => trial.running)} /> : null}
  </div>;
}

/** The changes behind one number of a card. Each can be followed through the
    workflow. */
export function CountedChanges(props: { number: CountedPart; changes: readonly CountedChange[]; projectId: string; /** Everything about the step. */ onAll: () => void; /** Has the step asked again about one of them. */ onTry: ((taskId: string) => Promise<string | null>) | null }) {
  const { number, changes, projectId } = props;
  const [shown, setShown] = useState(NAMED);
  return <div className="step-panel">
    <section className="step-changes counted">
      <h4><span className={number.tone ? `says-${number.tone}` : undefined}>{number.count} {number.word}</span><button type="button" className="link-button" onClick={props.onAll}>About this step</button></h4>
      <ul>
        {changes.slice(0, shown).map((change) => <li key={change.taskId}>
          <a className="step-change-title" href={routeHref({ view: "workflow", projectId, taskId: change.taskId })}>{change.name}</a>
          {change.reason ? <p className="step-change-reason">{change.reason}</p> : null}
          <p className="step-change-links"><a href={routeHref({ view: "change", projectId, taskId: change.taskId })}>Open change</a>{change.pull ? <a href={change.pull.url} target="_blank" rel="noopener noreferrer nofollow">#{change.pull.number} on GitHub</a> : null}</p>
          {props.onTry ? <TryAgain act={() => props.onTry!(change.taskId)} /> : null}
        </li>)}
      </ul>
      {changes.length > shown ? <button type="button" className="button quiet small" onClick={() => setShown((count) => count + NAMED)}>Show more, {changes.length - shown} left</button> : null}
    </section>
  </div>;
}

function AddAfter(props: { step: PlaybookMilestoneDto; offers: readonly AddOffer[]; jobs: Loaded<unknown>; onRequest: (request: string) => void }) {
  const { jobs } = props;
  return <details className="step-add">
    <summary className="button">Add after this</summary>
    {jobs.kind === "loading" ? <p className="quiet">Loading…</p> : jobs.kind === "failed" ? <p className="quiet">{jobs.message}</p> : null}
    <ul>
      {props.offers.map((offer) => <li key={offer.id}><button type="button" onClick={() => props.onRequest(offer.request)}><strong>{offer.name}</strong><span>{offer.hint}</span></button></li>)}
      <li><button type="button" onClick={() => props.onRequest(addRequest(props.step))}>Something else</button></li>
      <li><button type="button" onClick={() => props.onRequest(noRequest(props.step))}>Something else, after a no</button></li>
    </ul>
  </details>;
}

/** Every change a release pull request carries; the lines only count them. */
function ReleaseCarries(props: { release: FlowRelease; projectId: string }) {
  const { release } = props;
  return <section className="step-release">
    <h4>What {release.url ? <a href={release.url} target="_blank" rel="noopener noreferrer nofollow">release PR #{release.number}</a> : `release PR #${release.number}`} carries{release.draft ? ", still a draft" : ""}</h4>
    <ul>
      {release.carries.map((change) => <li key={change.taskId}><a href={routeHref({ view: "change", projectId: props.projectId, taskId: change.taskId })}><span className="step-release-id">{change.label}</span> {change.title}</a><span className={change.ready ? "ready" : undefined}>{change.ready ? "Ready" : "Not tested yet"}</span></li>)}
      {release.unlisted ? <li>{release.unlisted} more that this Project no longer lists</li> : null}
      {release.complete ? null : <li>Some changes could not be checked yet, so it may carry more.</li>}
    </ul>
  </section>;
}

function heading(step: PlaybookMilestoneDto, fact: Fact, agents: NamedAgents): string {
  const name = (id: string | null | undefined) => id ? agentName(id, agents) : "the default agent";
  switch (fact.label) {
    case "Question": return `What ${name(step.teamAgentId)} is asked`;
    case "If it cannot be read, asks": return "What an agent is asked if TermLoop cannot read it";
    case "Told to": return `What ${name(agentDecides(step) ? step.fixerTeamAgentId : undefined)} is told`;
    case "Told to on yes": return "What the agent that acts on yes is told";
    case "Told to on no": return "What the agent that acts on no is told";
    case "Told to for it on yes": return "What the agent that opens a pull request on yes is told";
    case "Told to for it on no": return "What the agent that opens a pull request on no is told";
    default: return fact.label;
  }
}

/** Facts with their labels in one column; where `before` is given, what was
    there is struck out. */
export function FactList(props: { facts: readonly (Fact & Readonly<{ before?: string }>)[] }) {
  return <dl className="facts">
    {props.facts.map((fact) => <div key={fact.label}>
      <dt>{fact.label}</dt>
      <dd className={fact.quoted ? "quoted" : undefined}>
        {fact.before === undefined ? null : <del><span className="visually-hidden">Before: </span>{fact.before}</del>}
        {fact.text ? fact.before === undefined ? fact.text : <ins><span className="visually-hidden">Now: </span>{fact.text}</ins> : null}
      </dd>
    </div>)}
  </dl>;
}
