import { useEffect, useId, useState } from "react";
import type { PlaybookDto, ProjectRunEnvironmentDto } from "@termloop/contract/current";
import { cleanLine } from "../model/untrusted.js";
import { agentDecides } from "../model/workflow-facts.js";
import { githubWaits } from "../state/agents-readiness.js";
import { AGENT_RULE_LIMITS, agentRules, agentRulesDraft, agentRulesOf, sameAgentRules, type AgentRulesDraft, type RunEnvironmentPort } from "../state/run-environment.js";
import { routeHref } from "../state/route.js";
import type { GitHubAppAccess } from "./GitHubApp.js";

type RulesProps = Readonly<{
  configuration: ProjectRunEnvironmentDto;
  /** Null for someone who may only look. */
  port: RunEnvironmentPort | null;
  /** Connected, and nothing is being prepared that saving would undo. */
  ready: boolean;
  playbook: PlaybookDto | null;
  github: GitHubAppAccess | undefined;
  onSaved: () => Promise<void>;
}>;

/** What agents may change in a Project's pull requests, and how often. */
export function AgentRulesSection(props: RulesProps) {
  const { configuration, port, ready } = props;
  const { projectId } = configuration;
  const [base, setBase] = useState(() => agentRules(configuration));
  const [draft, setDraft] = useState(() => agentRulesDraft(base));
  const [open, setOpen] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [done, setDone] = useState(false);
  const waits = useGitHubWaits(props);
  const id = useId();
  const { fixerAttemptsMax: attempts, protectedPaths } = draft;
  if (attempts === null && protectedPaths === null) return null;
  const next = agentRulesOf(draft);
  const changed = !next.ok || !sameAgentRules(next.value, base);
  const edit = (change: Partial<AgentRulesDraft>) => {
    setDraft((value) => ({ ...value, ...change }));
    setError(null);
    setDone(false);
  };
  const submit = () => {
    if (busy || !port) return;
    if (!next.ok) { setError(next.message); return; }
    setBusy(true);
    void port.saveRules(projectId, base, next.value).then((result) => {
      setBusy(false);
      if (!result.ok) { setError(result.message); return; }
      const saved = agentRules(result.value);
      setBase(saved);
      setDraft(agentRulesDraft(saved));
      setOpen(false);
      setDone(true);
      void props.onSaved();
    });
  };
  const paths = base.protectedPaths ?? [];
  const choices = [...new Set([...Array(AGENT_RULE_LIMITS.fixerAttemptsMax + 1).keys(), Number(attempts)])];
  return <section className="setting-group">
    <h3>Agents' changes</h3>
    <form onSubmit={(event) => { event.preventDefault(); submit(); }}>
      {attempts === null ? null : <div className="setting">
        <div className="setting-words">
          <p id={`${id}-attempts`} className="setting-title">Fix attempts</p>
          <p id={`${id}-attempts-hint`}>{attempts === "0" ? "Agents fix nothing; a blocked step waits for a person." : "How often agents try to fix a blocked step before it waits for a person."}</p>
          {waits.map((reason) => <p key={reason} className="setting-problem">{reason} <a href={routeHref({ view: "github" })}>GitHub</a></p>)}
        </div>
        {port ? <select className="setup-select" aria-labelledby={`${id}-attempts`} aria-describedby={`${id}-attempts-hint`} value={attempts} disabled={busy} onChange={(event) => edit({ fixerAttemptsMax: event.target.value })}>
          {choices.map((count) => <option key={count} value={count}>{count === 0 ? "Off" : count}</option>)}
        </select> : <span className="quiet">{attempts === "0" ? "Off" : attempts}</span>}
      </div>}
      {protectedPaths === null ? null : <div className="setting">
        <div className="setting-words">
          <p className="setting-title">Protected paths</p>
          <p>{paths.length ? `${paths.length} ${paths.length === 1 ? "pattern" : "patterns"} no agent may change.` : "Agents may change every file."}</p>
        </div>
        {port || paths.length ? <button type="button" className="button" aria-label={`${port ? "Change" : "Show"} the protected paths`} aria-expanded={open} aria-controls={`${id}-paths`} onClick={() => setOpen(!open)}>{port ? "Change" : "Show"}</button> : null}
        <div id={`${id}-paths`} className="setting-more" hidden={!open}>{!open ? null : port ? <>
          <textarea className="setup-select team-instructions-input" aria-label="Protected paths, one pattern per line" rows={Math.min(Math.max(paths.length + 1, 4), 12)} spellCheck={false} autoFocus value={protectedPaths} disabled={busy} aria-describedby={`${id}-paths-hint`} onChange={(event) => edit({ protectedPaths: event.target.value })} />
          <p id={`${id}-paths-hint`} className="field-hint">One pattern per line; ** stands for any folders. A fix that touches one is refused.</p>
        </> : <pre className="team-instructions">{paths.map((path) => cleanLine(path, 200)).join("\n")}</pre>}</div>
      </div>}
      {error ? <p className="access-error" role="alert">{error}</p> : null}
      {port && changed ? <div className="access-actions">
        <button type="submit" className="button primary" disabled={busy || !ready} aria-busy={busy || undefined}>{busy ? "Saving…" : "Save"}</button>
        <button type="button" className="button" disabled={busy} onClick={() => { edit(agentRulesDraft(base)); setOpen(false); }}>Cancel</button>
        {ready ? null : <p className="field-hint">You can save once the Project is prepared.</p>}
      </div> : null}
      {done ? <p className="decide-done" role="status">Saved.</p> : null}
    </form>
  </section>;
}

/** Why the server could not push a fix here. Asked only when a step has an
    agent that fixes; a failed read says nothing. */
function useGitHubWaits({ configuration, playbook, github }: RulesProps): readonly string[] {
  const [waits, setWaits] = useState<readonly string[]>([]);
  const { projectId } = configuration;
  const fixes = playbook?.milestones.some((step) => agentDecides(step) && step.fixerTeamAgentId) ?? false;
  const port = github?.connected && fixes && configuration.fixerAttemptsMax !== 0 ? github.port : null;
  useEffect(() => {
    if (!port) { setWaits([]); return; }
    let current = true;
    void port.status().then((result) => { if (current) setWaits(result.ok ? githubWaits(projectId, result.value) : []); });
    return () => { current = false; };
  }, [port, projectId]);
  return waits;
}
