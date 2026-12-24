import { useState } from "react";
import type { GroupedChange, StepGroup } from "../model/step-groups.js";
import { routeHref } from "../state/route.js";
import { StatusIcon, type StatusTone } from "./icons.js";

/** Changes a group names at first, and with each "Show more". */
const FIRST = 5;
const MORE = 20;

const TONES: Record<StepGroup["key"], StatusTone> = {
  no: "blocked", needs: "waiting", unchecked: "error", fixing: "evaluating", checking: "evaluating", waiting: "pending", passed: "passed", merged: "notRecorded", off: "off",
};

/** Groups whose changes say why they are there without being opened. */
const SAYS_WHY: ReadonlySet<StepGroup["key"]> = new Set(["no", "needs", "unchecked"]);

/** The changes of a step by what came of them, one line each. Those whose
    developer is off are folded away: nothing happens with them. */
export function StepChanges(props: { groups: readonly StepGroup[]; projectId: string }) {
  return props.groups.map((group) => group.key === "off"
    ? <details key={group.key} className="step-group off">
      <summary>{group.word} <span className="step-group-count">{group.changes.length}</span></summary>
      <Changes group={group} projectId={props.projectId} />
    </details>
    : <section key={group.key} className="step-group">
      <h4>{group.word} <span className="step-group-count">{group.changes.length}</span></h4>
      <Changes group={group} projectId={props.projectId} />
    </section>);
}

function Changes({ group, projectId }: { group: StepGroup; projectId: string }) {
  const [shown, setShown] = useState(FIRST);
  const left = group.changes.length - shown;
  return <>
    <ul>{group.changes.slice(0, shown).map((change) => <li key={change.taskId}><Change group={group.key} change={change} projectId={projectId} /></li>)}</ul>
    {left > 0 ? <button type="button" className="button quiet small" onClick={() => setShown((count) => count + MORE)}>Show more, {left} left</button> : null}
  </>;
}

function Change({ group, change, projectId }: { group: StepGroup["key"]; change: GroupedChange; projectId: string }) {
  const { pull, reason, state } = change;
  const number = pull ? `#${pull.number}` : "";
  // The number stands at the end of the line, so the name does not begin with it.
  const name = number && change.name.startsWith(`${number} `) ? change.name.slice(number.length + 1) : change.name;
  const brief = SAYS_WHY.has(group) ? reason || state : state;
  return <details className="step-change">
    <summary>
      <StatusIcon tone={TONES[group]} />
      <span className="step-change-name" title={name}>{name}</span>
      {number ? <span className="step-change-number">{number}</span> : null}
      {brief ? <span className="step-change-brief">{brief}</span> : null}
    </summary>
    <div className="step-change-more">
      {state ? <p>{state}</p> : null}
      {reason ? <p className="step-change-full">{reason}</p> : null}
      <p className="step-change-links"><a href={routeHref({ view: "change", projectId, taskId: change.taskId })}>Open change</a>{pull ? <a href={pull.url} target="_blank" rel="noopener noreferrer nofollow">{number} on GitHub</a> : null}</p>
    </div>
  </details>;
}
