import { useState } from "react";
import { COUNTING, evidenceSentence, findLabel, mismatchSentence, type PathFacts } from "../model/change-history.js";
import type { ChangePath } from "../model/change-path.js";
import { routeHref } from "../state/route.js";
import type { WorkflowPort } from "../state/workflow.js";

/** What the repository's own history says about the path, and the button
    that has it counted while no path is chosen or the chosen one no longer
    fits. `path` is the one shown, `chosen` whether the Project has one. */
export function PathFactLines(props: { facts: PathFacts; path: ChangePath; chosen: boolean; branches: readonly string[]; onFind: (() => void) | null }) {
  const { facts, path, chosen } = props;
  const evidence = facts.history ? evidenceSentence(facts.history, path) : null;
  const mismatch = chosen && facts.mismatch ? mismatchSentence(facts.mismatch) : null;
  const label = !chosen || mismatch ? findLabel(path, props.branches) : null;
  const find = label && props.onFind && !facts.counting ? <button type="button" className="button small" onClick={props.onFind}>{label}</button> : null;
  if (!evidence && !mismatch && !find && !facts.counting && !(facts.failure && label)) return null;
  return <div className="path-facts">
    {evidence ? <p>{evidence}</p> : null}
    {mismatch ? <p className="path-mismatch"><span className="status-dot attention" aria-hidden="true" />{mismatch}</p> : null}
    {facts.counting ? <p role="status"><span className="spinner" aria-hidden="true" />{COUNTING}</p> : null}
    {facts.failure && label ? <p>{facts.failure}</p> : null}
    {find}
  </div>;
}

/** The same start right after a Project was added. It asks for the count and
    goes to the Workflow page, where the answer appears. */
export function FindAfterSetup(props: { projectId: string; port: WorkflowPort; connected: boolean; branches: readonly string[] }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const label = findLabel({ kind: null, tracked: props.branches, releases: [], unmatched: [] }, props.branches);
  if (!label) return null;
  const start = () => {
    setBusy(true);
    setError(null);
    void props.port.findChangePath(props.projectId).then((result) => {
      setBusy(false);
      if (result.ok) window.location.hash = routeHref({ view: "workflow", projectId: props.projectId });
      else setError(result.message);
    });
  };
  return <>
    <p>TermLoop can look at the last 90 days and propose the right path. You decide.</p>
    <p><button type="button" className="button primary" disabled={busy || !props.connected} onClick={start}>{label}</button></p>
    {error ? <p className="access-error" role="alert">{error}</p> : null}
  </>;
}
