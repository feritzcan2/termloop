import { useCallback, useEffect, useState } from "react";
import type { ConfigurationVersionListResult } from "@termloop/contract/current";
import { actorLabel } from "../model/change-model.js";
import { cleanLine } from "../model/untrusted.js";
import { capitalized } from "../model/workflow-facts.js";
import type { WorkflowPort } from "../state/workflow.js";
import { Elapsed, loadedFrom, type Loaded } from "./parts.js";

/** Earlier workflows, for an admin. Restoring brings back the steps only:
    Jobs and agents stay as they are now. */
export function WorkflowHistory(props: { projectId: string; port: WorkflowPort; connected: boolean; now: number; changed: unknown }) {
  const { projectId, port, connected } = props;
  const [listed, setListed] = useState<Loaded<ConfigurationVersionListResult>>({ kind: "loading" });
  const [asking, setAsking] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const load = useCallback(() => connected ? port.versions(projectId).then(loadedFrom) : null, [port, connected, projectId]);
  useEffect(() => {
    let current = true;
    void load()?.then((result) => { if (current) setListed(result); });
    return () => { current = false; };
  }, [load, props.changed]);
  if (listed.kind === "loading") return null;
  const versions = listed.kind === "ready" ? listed.value.versions : [];
  if (listed.kind === "ready" && !versions.length) return null;
  const restore = (versionId: string, activeVersionId: string | null) => {
    setBusy(true);
    setError(null);
    void port.restore(projectId, versionId, activeVersionId).then(async (result) => {
      setBusy(false);
      setAsking(null);
      if (!result.ok) setError(result.message);
      const next = await load();
      if (next) setListed(next);
    });
  };
  return <section className="workflow-history" aria-labelledby="workflow-history">
    <header className="group-head"><h3 id="workflow-history">History</h3></header>
    {listed.kind === "failed" ? <p className="access-error" role="alert">{listed.message}</p> : null}
    {error ? <p className="access-error" role="alert">{error}</p> : null}
    <ul className="rows">
      {versions.map((version) => {
        const active = listed.kind === "ready" && version.id === listed.value.activeVersionId;
        return <li key={version.id} className="version">
          <div>
            <p className="version-title">{cleanLine(version.summary, 200) || "Earlier workflow"}</p>
            <p className="field-hint">{version.appliedBy ? `${capitalized(actorLabel(version.appliedBy))}, ` : ""}<Elapsed since={version.createdAtEpochMs} now={props.now} />{version.alsoChanged?.length ? `. Also changed: ${version.alsoChanged.map((what) => cleanLine(what, 500)).join(", ")}` : ""}</p>
            {asking === version.id ? <p className="version-ask">
              Brings back these steps. Jobs and agents stay as they are now.
              <span className="step-tools">
                <button type="button" className="button quiet small" disabled={busy} onClick={() => setAsking(null)}>Keep the current one</button>
                <button type="button" className="button small" disabled={busy || !connected} onClick={() => { if (listed.kind === "ready") restore(version.id, listed.value.activeVersionId); }}>{busy ? "Restoring…" : "Restore these steps"}</button>
              </span>
            </p> : null}
          </div>
          {active ? <span className="field-hint">Current</span>
            : asking === version.id ? null : <button type="button" className="button quiet small" disabled={busy || !connected} aria-label={`Restore ${cleanLine(version.summary, 200)}`} onClick={() => setAsking(version.id)}>Restore</button>}
        </li>;
      })}
    </ul>
  </section>;
}
