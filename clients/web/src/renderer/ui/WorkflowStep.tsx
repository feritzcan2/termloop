import { useState } from "react";
import type { PlaybookMilestoneDto } from "@termloop/contract/current";
import { READS_ONLY_HERE } from "../model/change-model.js";
import { namedChange, type CardAnswer, type CountedChange, type CountedPart } from "../model/line-changes.js";
import type { FlowChange, FlowRelease } from "../model/flow-changes.js";
import { addRequest, noRequest, stepStory, type AddOffer } from "../model/flow-words.js";
import type { ChangePath } from "../model/change-path.js";
import { agentDecides, agentName, stepFacts, type Fact, type NamedAgents } from "../model/workflow-facts.js";
import { routeHref } from "../state/route.js";
import type { Loaded } from "./parts.js";
import { SetUpEnvironment } from "./SetUpEnvironment.js";
import { TryAgain } from "./TryAgain.js";

/** Facts the story above them tells already. */
const TOLD: ReadonlySet<string> = new Set(["Needs", "Answered by", "If yes", "Does on no", "If no", "If not fixed"]);

/** Changes named in the details; the list of the board has all of them. */
const NAMED = 20;

/** One step beside the flow: what it does, the changes that stand there, and
    what its agents are told in full. Changing it is asked for. */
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
  /** The changes that stand here now. */
  here: readonly FlowChange[];
  /** The release pull requests that lead to the branch it waits for. */
  releases: readonly FlowRelease[];
  /** Its agent may run commands, but only reads in this Project. */
  readingOnly: boolean;
  /** How often a change may come to one step. */
  entries: number;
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
  const listed = props.here.slice(0, NAMED).some((change) => change.taskId === props.followed?.taskId);
  return <div className="step-panel">
    <p className="step-story">{story.who}</p>
    {props.readingOnly ? <p className="step-note">{READS_ONLY_HERE}<SetUpEnvironment projectId={props.projectId} /></p> : null}
    <dl className="step-exits">
      <div className="yes"><dt>Yes</dt><dd>{story.yes}</dd></div>
      <div className="no"><dt>{story.unclear === null ? "No" : "Work is missing"}</dt><dd>{story.no}</dd></div>
      {story.unclear === null ? null : <div><dt>The agent cannot tell</dt><dd>{story.unclear}</dd></div>}
    </dl>
    {props.followed && !listed ? <section className="step-followed">
      <h4><a href={routeHref({ view: "change", projectId: props.projectId, taskId: props.followed.taskId })}>{props.followed.label}</a>{props.followed.answer.parts.length ? `: ${props.followed.answer.parts.map((part) => part.text).join(", ")}` : null}</h4>
      {props.followed.answer.reason ? <p className="quiet">{props.followed.answer.reason}</p> : null}
    </section> : null}
    <ChangesHere here={props.here} stepId={step.id} projectId={props.projectId} />
    {props.releases.map((release) => <ReleaseCarries key={release.number} release={release} projectId={props.projectId} />)}
    {props.onAsk || props.add ? <div className="step-asks">
      {props.onAsk ? <button type="button" className="button" onClick={props.onAsk}>Ask to change this</button> : null}
      {props.add ? <AddAfter {...props.add} step={step} /> : null}
    </div> : null}
    {facts.filter(quoted).map((fact) => <details key={fact.label} className="step-told">
      <summary>{heading(step, fact, agents)}</summary>
      <p>{fact.text}</p>
    </details>)}
    <FactList facts={[...facts.filter((fact) => !quoted(fact)), { label: "At most", text: `A change comes to one step ${props.entries} ${props.entries === 1 ? "time" : "times"}, then it stops and waits for you` }]} />
  </div>;
}

/** Each with where it stands and what was said about it. What a person can do
    about one is on its own page. */
function ChangesHere(props: { here: readonly FlowChange[]; stepId: string; projectId: string }) {
  const { here, projectId } = props;
  if (!here.length) return null;
  const needs = here.filter((change) => change.tone === "needs").length;
  const href = (attentionOnly: boolean) => routeHref({ view: "board", projectId, attentionOnly, layout: "list", step: props.stepId });
  return <section className="step-changes">
    <h4><a href={href(false)}>{here.length} here</a>{needs ? <a className="needs" href={href(true)}>{needs} {needs === 1 ? "needs" : "need"} you</a> : null}</h4>
    <ul>
      {here.slice(0, NAMED).map((change) => <li key={change.taskId}>
        <a className="step-change-title" href={routeHref({ view: "change", projectId, taskId: change.taskId })}>{namedChange(change.label, change.title)}</a>
        <p className={`step-change-state ${change.no ? "no" : change.tone}`}>{change.text}</p>
        {change.reason ? <p className="step-change-reason">{change.reason}</p> : null}
        {change.pull ? <a className="step-change-pull" href={change.pull.url} target="_blank" rel="noopener noreferrer nofollow">#{change.pull.number} on GitHub</a> : null}
      </li>)}
    </ul>
    {here.length > NAMED ? <p><a href={href(false)}>All {here.length}</a></p> : null}
  </section>;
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
