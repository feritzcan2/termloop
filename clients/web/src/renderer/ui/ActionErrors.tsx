import { useState } from "react";
import type { ActionError } from "../model/action-errors.js";
import { routeHref } from "../state/route.js";
import { StatusIcon } from "./icons.js";
import { SetUpEnvironment } from "./SetUpEnvironment.js";
import { RunAgain, type ActAgain } from "./TryAgain.js";

const FIRST = 5;

/** What a step was to do after an answer and could not, with all that is
    known about why: the card only counts it. */
export function ActionErrors(props: { errors: readonly ActionError[]; projectId: string; onActAgain: ActAgain | null }) {
  const { errors, projectId } = props;
  const [all, setAll] = useState(false);
  if (!errors.length) return null;
  return <section className="step-group action-errors">
    <h4>{errors.length === 1 ? "Technical error" : "Technical errors"} <span className="step-group-count">{errors.length}</span></h4>
    <ul>{(all ? errors : errors.slice(0, FIRST)).map(({ taskId, change, pull, run }) => <li key={`${taskId}:${run.key}`}>
      <StatusIcon tone="error" />
      <div>
        <p className="action-error-what">{run.on}</p>
        {run.reason ? <p>{run.reason}<SetUpEnvironment projectId={projectId} remedy={run.remedy} /></p> : null}
        {run.message ? <p className="step-change-full">{run.message}</p> : null}
        {run.note ? <p>{run.note}</p> : null}
        <p className="step-change-links"><a href={routeHref({ view: "change", projectId, taskId })}>{change}</a>{pull ? <a href={pull.url} target="_blank" rel="noopener noreferrer nofollow">#{pull.number} on GitHub</a> : null}</p>
        <RunAgain run={run} onActAgain={props.onActAgain} />
      </div>
    </li>)}</ul>
    {!all && errors.length > FIRST ? <button type="button" className="button quiet small" onClick={() => setAll(true)}>Show all {errors.length}</button> : null}
  </section>;
}
