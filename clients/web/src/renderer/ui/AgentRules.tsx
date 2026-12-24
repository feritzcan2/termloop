import { useId, useState } from "react";
import type { ProjectRunEnvironmentDto } from "@termloop/contract/current";
import { cleanLine } from "../model/untrusted.js";
import { AGENT_RULE_LIMITS, agentRules, agentRulesDraft, agentRulesOf, sameAgentRules, type AgentRulesDraft, type RunEnvironmentPort } from "../state/run-environment.js";

/** Where other parts of the settings page point to. */
export const AGENT_RULES_SECTION_ID = "agent-rules";

/** What agents may change in a Project's pull requests, and how often. */
export function AgentRulesSection(props: { configuration: ProjectRunEnvironmentDto; /** Null for someone who may only look. */ port: RunEnvironmentPort | null; /** Connected, and nothing is being prepared that saving would undo. */ ready: boolean; onSaved: () => Promise<void> }) {
  const { protectedPaths, fixerAttemptsMax } = props.configuration;
  if (protectedPaths === undefined && fixerAttemptsMax === undefined) return null;
  return <section id={AGENT_RULES_SECTION_ID} className="detail-section" tabIndex={-1}>
    <h3 className="section-title">Agents' changes</h3>
    {props.port ? <AgentRulesForm {...props} port={props.port} /> : <>
      {fixerAttemptsMax === undefined ? null : <p>Fix attempts for each blocked step of a change: {fixerAttemptsMax}</p>}
      {protectedPaths?.length ? <>
        <p className="field-hint">Paths no agent may change</p>
        <pre className="team-instructions">{protectedPaths.map((path) => cleanLine(path, 200)).join("\n")}</pre>
      </> : null}
    </>}
  </section>;
}

function AgentRulesForm(props: { configuration: ProjectRunEnvironmentDto; port: RunEnvironmentPort; ready: boolean; onSaved: () => Promise<void> }) {
  const { projectId } = props.configuration;
  const [base, setBase] = useState(() => agentRules(props.configuration));
  const [draft, setDraft] = useState(() => agentRulesDraft(base));
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [done, setDone] = useState(false);
  const id = useId();
  const edit = (change: Partial<AgentRulesDraft>) => {
    setDraft((value) => ({ ...value, ...change }));
    setError(null);
    setDone(false);
  };
  const next = agentRulesOf(draft);
  const submit = () => {
    if (busy) return;
    if (!next.ok) { setError(next.message); return; }
    setBusy(true);
    void props.port.saveRules(projectId, base, next.value).then((result) => {
      setBusy(false);
      if (!result.ok) { setError(result.message); return; }
      const saved = agentRules(result.value);
      setBase(saved);
      setDraft(agentRulesDraft(saved));
      setDone(true);
      void props.onSaved();
    });
  };
  return <form className="access-form team-form" onSubmit={(event) => { event.preventDefault(); submit(); }}>
    {draft.fixerAttemptsMax !== null ? <>
      <label htmlFor={`${id}-attempts`}>Fix attempts</label>
      <input id={`${id}-attempts`} inputMode="numeric" autoComplete="off" value={draft.fixerAttemptsMax} disabled={busy} aria-describedby={`${id}-attempts-hint`} onChange={(event) => edit({ fixerAttemptsMax: event.target.value })} />
      <p id={`${id}-attempts-hint`} className="field-hint">For each blocked step, at most {AGENT_RULE_LIMITS.fixerAttemptsMax}; then it waits for a person. 0 turns fixing off.</p>
    </> : null}
    {draft.protectedPaths !== null ? <>
      <label htmlFor={`${id}-protected`}>Paths no agent may change</label>
      <textarea id={`${id}-protected`} className="setup-select team-instructions-input" rows={8} spellCheck={false} value={draft.protectedPaths} disabled={busy} aria-describedby={`${id}-protected-hint`} onChange={(event) => edit({ protectedPaths: event.target.value })} />
      <p id={`${id}-protected-hint`} className="field-hint">One pattern per line, matched without regard to case; ** stands for any folders. A fix that touches one is refused as a whole. Files that run in your CI or steer agents belong here.</p>
    </> : null}
    {error ? <p className="access-error" role="alert">{error}</p> : null}
    <div className="access-actions">
      <button type="submit" className="button primary" disabled={busy || !props.ready || next.ok && sameAgentRules(next.value, base)} aria-busy={busy || undefined}>{busy ? "Saving…" : "Save"}</button>
    </div>
    {done ? <p className="decide-done" role="status">Saved.</p> : null}
  </form>;
}
