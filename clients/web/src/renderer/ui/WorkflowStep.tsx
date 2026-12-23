import type { PlaybookMilestoneDto } from "@termloop/contract/current";
import { READS_ONLY_HERE } from "../model/change-model.js";
import type { FlowRelease } from "../model/flow-changes.js";
import { stepStory } from "../model/flow-words.js";
import type { ChangePath } from "../model/change-path.js";
import { agentDecides, agentName, stepFacts, type Fact, type NamedAgents } from "../model/workflow-facts.js";
import { stepLabel } from "../model/workflow-exits.js";
import { routeHref } from "../state/route.js";

/** Facts the story above them tells already. */
const TOLD: ReadonlySet<string> = new Set(["Needs", "Answered by", "If yes", "Does on no", "If no", "If not fixed"]);

/** One step below the flow: what it does in prose, then what its agents are
    told in full. Changing it is asked for. */
export function StepPanel(props: Readonly<{
  id: string;
  steps: readonly PlaybookMilestoneDto[];
  index: number;
  agents: NamedAgents;
  /** How often a fixer may try; null while that is not known. */
  attempts: number | null;
  path: ChangePath;
  projectId: string;
  /** The release pull requests that lead to the branch it waits for. */
  releases: readonly FlowRelease[];
  /** Its agent may run commands, but only reads in this Project. */
  readingOnly: boolean;
  /** How often a change may come to one step. */
  entries: number;
  /** Absent for someone who may only look. */
  onAsk: (() => void) | null;
}>) {
  const { steps, index, agents } = props;
  const step = steps[index]!;
  const facts = stepFacts(steps, index, agents).filter((fact) => !TOLD.has(fact.label));
  const quoted = (fact: Fact) => fact.quoted === true || fact.label === "Told to";
  return <section id={props.id} className="step-panel" aria-label="Selected step">
    <header>
      <h3 tabIndex={-1}>{stepLabel(steps, index)}</h3>
      {props.onAsk ? <button type="button" className="button" onClick={props.onAsk}>Ask to change this</button> : null}
    </header>
    <p className="step-story">{stepStory(steps, index, agents, props.attempts, props.path)}</p>
    {props.readingOnly ? <p className="step-note">{READS_ONLY_HERE}</p> : null}
    {props.releases.map((release) => <ReleaseCarries key={release.number} release={release} projectId={props.projectId} />)}
    {facts.filter(quoted).map((fact) => <section key={fact.label} className="step-told">
      <h4>{heading(step, fact, agents)}</h4>
      <p>{fact.text}</p>
    </section>)}
    <FactList facts={[...facts.filter((fact) => !quoted(fact)), { label: "At most", text: `A change comes to one step ${props.entries} ${props.entries === 1 ? "time" : "times"}, then it stops and waits for you` }]} />
  </section>;
}

/** Every change a release pull request carries; the flow only counts them. */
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
