import { useState } from "react";
import type { ActionGroup, StepAction } from "../model/action-groups.js";
import { sentWords } from "../model/developer-message.js";
import { routeHref } from "../state/route.js";
import { StatusIcon } from "./icons.js";
import { SetUpEnvironment } from "./SetUpEnvironment.js";
import { RunAgain, type ActAgain } from "./TryAgain.js";

const FIRST = 5;

/** What a step does after its answers, by how it stands, with all that is
    known about each: the cards only count it. */
export function StepActions(props: { groups: readonly ActionGroup[]; projectId: string; onActAgain: ActAgain | null }) {
  return props.groups.map((group) => {
    const heading = <>{group.label} <span className="step-group-count">{group.actions.length}</span></>;
    const list = <Actions {...props} actions={group.actions} />;
    return group.open ? <section key={group.label} className="step-group step-actions"><h4>{heading}</h4>{list}</section>
      : <details key={group.label} className="step-group step-actions folded"><summary>{heading}</summary>{list}</details>;
  });
}

function Actions(props: { actions: readonly StepAction[]; projectId: string; onActAgain: ActAgain | null }) {
  const { actions, projectId } = props;
  const [all, setAll] = useState(false);
  return <>
    <ul>{(all ? actions : actions.slice(0, FIRST)).map(({ taskId, change, pull, run, runHref }) => <li key={`${taskId}:${run.key}`}>
      <StatusIcon tone={run.tone} />
      <div>
        <p className="step-action-what">{run.sentTo ? sentWords(run.sentTo) : run.on}</p>
        {run.reason ? <p>{run.reason}<SetUpEnvironment projectId={projectId} remedy={run.remedy} /></p> : null}
        {run.message ? <p className="step-change-full">{run.message}</p> : null}
        {run.note ? <p>{run.note}</p> : null}
        <p className="step-change-links">
          <a href={routeHref({ view: "change", projectId, taskId })}>{change}</a>
          {runHref ? <a href={runHref}>{run.tone === "evaluating" ? "Watch the agent" : "See the run"}</a> : null}
          {pull ? <a href={pull.url} target="_blank" rel="noopener noreferrer nofollow">#{pull.number} on GitHub</a> : null}
        </p>
        <RunAgain run={run} onActAgain={props.onActAgain} />
      </div>
    </li>)}</ul>
    {!all && actions.length > FIRST ? <button type="button" className="button quiet small" onClick={() => setAll(true)}>Show all {actions.length}</button> : null}
  </>;
}
