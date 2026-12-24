import { COUNTING, evidenceSentence, findLabel, mismatchSentence, type PathFacts } from "../model/change-history.js";
import { pathSentence, pathWords, type ChangePath } from "../model/change-path.js";
import type { FlowChanges } from "../model/flow-changes.js";
import { routeHref } from "../state/route.js";
import { MarkWord, Unmatched } from "./FlowParts.js";

type PathProps = Readonly<{
  facts: PathFacts;
  /** The path that is shown. */
  path: ChangePath;
  /** The one the Project has now. */
  now: ChangePath["kind"];
  branches: readonly string[];
  /** Has the history counted; null for someone who may not, or not now. */
  onFind: (() => void) | null;
}>;

/** What about the path needs a person, or happens now. The rest is in the
    details of the start. */
function pathStands({ facts, path, now, branches }: PathProps) {
  const open = path.kind === null && path.tracked.length > 1;
  const mismatch = now !== null && facts.mismatch ? mismatchSentence(facts.mismatch) : null;
  const label = now === null || mismatch ? findLabel(path, branches) : null;
  return { open, mismatch, label, shown: open || mismatch !== null || facts.counting || now !== path.kind || (facts.failure !== null && label !== null) };
}

function FindButton(props: { label: string | null } & Pick<PathProps, "facts" | "onFind">) {
  return props.label && props.onFind && !props.facts.counting ? <button type="button" className="button small" onClick={props.onFind}>{props.label}</button> : null;
}

/** Above the flow: only what a person has to look at, one line each. */
export function FlowNotices(props: PathProps & Readonly<{ changes: FlowChanges | null; projectId: string }>) {
  const { facts, path, now, changes, projectId } = props;
  const { open, mismatch, label, shown } = pathStands(props);
  if (!shown && !changes?.astray && !changes?.unmatched.length) return null;
  return <div className="flow-notices">
    {shown ? <div className="path-notice">
      {now !== path.kind ? <p><MarkWord mark="changed" /> <del><span className="visually-hidden">Before: </span>{pathWords(now)}.</del> {pathSentence(path, props.branches)}</p>
        : open ? <p><span className="status-dot" aria-hidden="true" />{pathSentence(path, props.branches)}</p> : null}
      {mismatch ? <p><span className="status-dot" aria-hidden="true" />{mismatch}</p> : null}
      {facts.counting ? <p role="status"><span className="spinner" aria-hidden="true" />{COUNTING}</p> : null}
      {facts.failure && label ? <p>{facts.failure}</p> : null}
      {now === path.kind ? <FindButton label={label} facts={facts} onFind={props.onFind} /> : null}
    </div> : null}
    {changes?.astray ? <p><span className="status-dot" aria-hidden="true" /><a href={routeHref({ view: "board", projectId, attentionOnly: true, layout: "list" })}>{changes.astray} stopped at a step that was removed</a></p> : null}
    {changes?.unmatched.map((pull) => <Unmatched key={pull.number} pull={pull} projectId={projectId} />)}
  </div>;
}

/** How changes travel, and what the repository's own history says about it. */
export function PathStory(props: PathProps) {
  const { facts, path } = props;
  const { label, shown } = pathStands(props);
  const evidence = facts.history ? evidenceSentence(facts.history, path) : null;
  return <div className="path-story">
    <p>{pathSentence(path, props.branches)}</p>
    {evidence ? <p className="quiet">{evidence}</p> : null}
    {shown ? null : <FindButton label={label} facts={facts} onFind={props.onFind} />}
  </div>;
}
