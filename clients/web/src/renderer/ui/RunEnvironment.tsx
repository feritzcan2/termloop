import { useEffect, useId, useState } from "react";
import type { ContainerAllowListDto, ContainerRuntimeDto, ProjectRunEnvironmentDto } from "@termloop/contract/current";
import { cleanLine } from "../model/untrusted.js";
import {
  ALLOW_LIST_NOTE, CACHE_EXAMPLES, DISK_BUDGET_NOTE, OPEN_NETWORK_NOTE, PROXY_EXAMPLES, RUN_ENVIRONMENT_LIMITS, allowListProblem, runEnvironmentDraft, runEnvironmentOf, sameRunEnvironment,
  type RunEnvironmentDraft, type RunEnvironmentPort, type RunEnvironmentStatus,
} from "../state/run-environment.js";
import { loadedFrom, type Loaded } from "./parts.js";
import { RunCachePanel } from "./RunCache.js";

type Network = ProjectRunEnvironmentDto["network"];

/** Where other parts of the settings page point to. */
export const RUN_ENVIRONMENT_SECTION_ID = "run-environment";

/** What this connection may do with run environments. */
export type RunEnvironmentAccess = Readonly<{ port: RunEnvironmentPort | null; admin: boolean; connected: boolean }>;

/** A Project's run environment, read when the page opens. */
export function RunEnvironmentSection(props: { projectId: string; access: RunEnvironmentAccess; onSaved?: (() => void) | undefined }) {
  const { projectId } = props;
  const { port, connected } = props.access;
  const [status, setStatus] = useState<Loaded<RunEnvironmentStatus>>({ kind: "loading" });
  useEffect(() => {
    if (!port || !connected) return;
    let current = true;
    void port.read(projectId).then((result) => { if (current) setStatus(loadedFrom(result)); });
    return () => { current = false; };
  }, [port, connected, projectId]);
  if (!port) return null;
  return <section id={RUN_ENVIRONMENT_SECTION_ID} className="detail-section" tabIndex={-1}>
    <h3 className="section-title">Run environment</h3>
    <p className="field-hint">Where agents with the "Run commands" permission build and test a change: a container of its own for each run, without any credential, removed afterwards.</p>
    {status.kind === "loading" ? <p className="quiet" aria-busy="true">Reading the run environment…</p>
      : status.kind === "failed" ? <p className="access-error" role="alert">{status.message}</p>
        : <RunEnvironmentSettings key={projectId} status={status.value} access={props.access} onSaved={props.onSaved} />}
  </section>;
}

export function RunEnvironmentSettings(props: { status: RunEnvironmentStatus; access: RunEnvironmentAccess; onSaved?: (() => void) | undefined }) {
  const { status, access } = props;
  const [saved, setSaved] = useState(status.configuration);
  return <>
    <p className={status.runtime.state === "available" ? "field-hint" : "access-notice"} role="status">{runtimeSentence(status.runtime)}</p>
    {access.admin && access.port
      ? <RunEnvironmentForm saved={status.configuration} allowList={status.runtime.allowList} branches={status.cache?.branches ?? []} onSaved={(value) => { setSaved(value); props.onSaved?.(); }} port={access.port} connected={access.connected} />
      : <RunEnvironmentFacts value={status.configuration} allowList={status.runtime.allowList} />}
    {status.cache && saved.enabled && saved.warmUpCommands?.length
      ? <RunCachePanel projectId={saved.projectId} cache={status.cache} port={access.port} admin={access.admin} connected={access.connected} /> : null}
  </>;
}

function runtimeSentence(runtime: ContainerRuntimeDto): string {
  const program = cleanLine(runtime.program, 64);
  switch (runtime.state) {
    case "available": return `This server can run containers (${program}).`;
    case "programMissing": return `This server cannot run commands: ${program} is not installed where the TermLoop server can find it. Steps that need it wait.`;
    case "engineNotAnswering": return `This server cannot run commands now: ${program} is installed, but its engine does not answer. It may be stopped, or the server's account may not use it. Steps that need it wait.`;
    default: return "This server did not say whether it can run containers.";
  }
}

function networkSentence(network: Network, hosts: readonly string[] | undefined): string {
  if (network === "open") return OPEN_NETWORK_NOTE;
  return network === "allowList" ? `Only ${(hosts ?? []).map((host) => cleanLine(host, 253)).join(", ")}. ${ALLOW_LIST_NOTE}` : "None";
}

/** The settings for a device that cannot change them. */
function RunEnvironmentFacts(props: { value: ProjectRunEnvironmentDto; allowList: ContainerAllowListDto | undefined }) {
  const { value } = props;
  if (!value.enabled) return <p className="quiet">Off. Steps whose agent runs commands wait until an admin sets it up.</p>;
  const problem = value.network === "allowList" || (value.warmUpNetwork === "allowList" && value.warmUpCommands?.length) ? allowListProblem(props.allowList) : null;
  return <>
    {problem ? <p className="access-notice" role="status">{problem}</p> : null}
    <ul className="team-list">
      <li><span>Image</span><code className="setup-command">{cleanLine(value.image, 255)}</code></li>
      <li><span>Network</span><span>{networkSentence(value.network, value.allowedHosts)}</span></li>
      <li><span>Memory and CPUs</span><span>{value.memoryMb} MB, {value.cpus}</span></li>
      {value.workspaceStorage ? <li><span>Files</span><span>{value.workspaceStorage === "disk" ? `On disk, up to ${value.diskMb} MB per run. ${DISK_BUDGET_NOTE}` : "In that memory"}</span></li> : null}
      <li><span>Time</span><span>{value.commandTimeoutSeconds} seconds per command, {value.totalSeconds} per run</span></li>
    </ul>
    {value.setupCommands.length ? <>
      <p className="field-hint">Setup commands</p>
      <pre className="team-instructions">{value.setupCommands.map((command) => cleanLine(command, 1_000)).join("\n")}</pre>
    </> : null}
    {value.warmUpCommands?.length ? <>
      <p className="field-hint">Warm-up commands, which fill the dependency cache at /cache .{value.cacheCopy ? " Each run gets its own writable copy at ~/cache." : ""} Network of the warm-up: {networkSentence(value.warmUpNetwork ?? "none", value.warmUpAllowedHosts)}</p>
      <pre className="team-instructions">{value.warmUpCommands.map((command) => cleanLine(command, 1_000)).join("\n")}</pre>
    </> : null}
    {value.fixerAttemptsMax !== undefined ? <p className="field-hint">Fix attempts for each blocked step of a change: {value.fixerAttemptsMax}</p> : null}
    {value.protectedPaths?.length ? <>
      <p className="field-hint">Paths no agent may change</p>
      <pre className="team-instructions">{value.protectedPaths.map((path) => cleanLine(path, 200)).join("\n")}</pre>
    </> : null}
  </>;
}

/** A network and, for an allow-list, its hosts. `hosts` is null on a server
    that knows no allow-list. */
function NetworkChoice(props: {
  legend: string; id: string; value: Network; hosts: string | null; allowList: ContainerAllowListDto | undefined; disabled: boolean;
  onChange: (value: Network) => void; onHosts: (value: string) => void;
}) {
  const { id, hosts } = props;
  const problem = allowListProblem(props.allowList);
  const choices: readonly (readonly [Network, string, string])[] = [
    ["none", "None", "Commands reach no network. The image or the setup must hold what they need."],
    ...(hosts === null ? [] : [["allowList", "Allowed hosts only", ALLOW_LIST_NOTE]] as const),
    ["open", "Open", OPEN_NETWORK_NOTE],
  ];
  return <>
    <fieldset className="setup-fieldset team-permissions">
      <legend>{props.legend}</legend>
      <ul className="setup-options">
        {choices.map(([value, label, hint]) => <li key={value}>
          <label className="setup-option setup-template">
            <input type="radio" name={id} checked={props.value === value} disabled={props.disabled} onChange={() => props.onChange(value)} />
            <span><strong>{label}</strong><span className="field-hint">{hint}</span></span>
          </label>
        </li>)}
      </ul>
    </fieldset>
    {props.value === "allowList" && hosts !== null ? <>
      {problem ? <p className="access-notice" role="status">{problem}</p> : null}
      <label htmlFor={`${id}-hosts`}>{props.legend}: allowed hosts</label>
      <textarea id={`${id}-hosts`} className="setup-select team-instructions-input" rows={4} spellCheck={false} value={hosts} placeholder="registry.npmjs.org" disabled={props.disabled} aria-describedby={`${id}-hosts-hint`} onChange={(event) => props.onHosts(event.target.value)} />
      <p id={`${id}-hosts-hint`} className="field-hint">One per line, at most {RUN_ENVIRONMENT_LIMITS.allowedHosts}. *.example.com allows everything below example.com, but not example.com itself. Only ports 80 and 443.</p>
      <details>
        <summary>Tools that need the proxy in their own settings</summary>
        <p className="field-hint">Most tools read HTTP_PROXY and HTTPS_PROXY, which every command gets; npm, pnpm, curl and .NET do. These do not:</p>
        <ul className="team-list">{PROXY_EXAMPLES.map((example) => <li key={example.tool}><span>{example.tool}</span><code className="setup-command">{example.setting}</code></li>)}</ul>
      </details>
    </> : null}
  </>;
}

function RunEnvironmentForm(props: { saved: ProjectRunEnvironmentDto; allowList: ContainerAllowListDto | undefined; branches: readonly string[]; onSaved: (value: ProjectRunEnvironmentDto) => void; port: RunEnvironmentPort; connected: boolean }) {
  const [base, setBase] = useState(props.saved);
  const [draft, setDraft] = useState(() => runEnvironmentDraft(props.saved));
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [done, setDone] = useState(false);
  const id = useId();
  const edit = (change: Partial<RunEnvironmentDraft>) => {
    setDraft((value) => ({ ...value, ...change }));
    setError(null);
    setDone(false);
  };
  const warmsCache = Boolean(draft.warmUpCommands?.trim());
  const next = runEnvironmentOf(base.projectId, draft);
  const unchanged = next.ok && sameRunEnvironment(next.value, base);
  const submit = () => {
    if (busy) return;
    if (!next.ok) { setError(next.message); return; }
    setBusy(true);
    void props.port.save(base, next.value).then((result) => {
      setBusy(false);
      if (!result.ok) { setError(result.message); return; }
      setBase(result.value);
      props.onSaved(result.value);
      setDraft(runEnvironmentDraft(result.value));
      setDone(true);
    });
  };
  const number = (key: "memoryMb" | "cpus" | "commandTimeoutSeconds" | "totalSeconds", label: string) => <>
    <label htmlFor={`${id}-${key}`}>{label}</label>
    <input id={`${id}-${key}`} inputMode="numeric" autoComplete="off" value={draft[key]} disabled={busy} onChange={(event) => edit({ [key]: event.target.value })} />
  </>;
  return <form className="access-form team-form" onSubmit={(event) => { event.preventDefault(); submit(); }}>
    <label className="setup-option setup-template">
      <input type="checkbox" checked={draft.enabled} disabled={busy} onChange={(event) => edit({ enabled: event.target.checked })} />
      <span><strong>Let agents run commands for this Project</strong><span className="field-hint">While this is off, steps whose agent runs commands wait.</span></span>
    </label>
    <label htmlFor={`${id}-image`}>Container image</label>
    <input id={`${id}-image`} value={draft.image} maxLength={255} autoComplete="off" spellCheck={false} placeholder="node:22-bookworm" disabled={busy} aria-describedby={`${id}-image-hint`} onChange={(event) => edit({ image: event.target.value })} />
    <p id={`${id}-image-hint`} className="field-hint">With the tools the Project's build and tests need, and a shell. TermLoop never downloads it: pull it on the server first, and again to update it.</p>
    <NetworkChoice legend="Network" id={`${id}-network`} value={draft.network} hosts={draft.allowedHosts} allowList={props.allowList} disabled={busy} onChange={(network) => edit({ network })} onHosts={(allowedHosts) => edit({ allowedHosts })} />
    <div className="setup-selects team-selects">
      {number("memoryMb", "Memory (MB)")}
      {number("cpus", "CPUs")}
      {number("commandTimeoutSeconds", "Seconds per command")}
      {number("totalSeconds", "Seconds per run")}
    </div>
    <p className="field-hint">The time per run includes the setup commands, which may use half of it.</p>
    {draft.workspaceStorage === null || draft.diskMb === null
      ? <p className="field-hint">The copy of the code and everything commands write is kept in this memory.</p>
      : <>
        <fieldset className="setup-fieldset team-permissions">
          <legend>Where a run keeps its files</legend>
          <ul className="setup-options">
            {([["memory", "In memory", "The copy of the code and everything commands write share the memory above. Fast, for small Projects."], ["disk", "On disk", "In storage the container engine makes for the run and removes with it. The temporary folder stays in memory. Give the run at least 1,024 MB of memory: large writes pass through it."]] as const).map(([value, label, hint]) => <li key={value}>
              <label className="setup-option setup-template">
                <input type="radio" name={`${id}-storage`} checked={draft.workspaceStorage === value} disabled={busy} onChange={() => edit({ workspaceStorage: value })} />
                <span><strong>{label}</strong><span className="field-hint">{hint}</span></span>
              </label>
            </li>)}
          </ul>
        </fieldset>
        {draft.workspaceStorage === "disk" || warmsCache ? <>
          <label htmlFor={`${id}-disk`}>Disk per run{warmsCache ? " and for the cache" : ""} (MB)</label>
          <input id={`${id}-disk`} inputMode="numeric" autoComplete="off" value={draft.diskMb} disabled={busy} aria-describedby={`${id}-disk-hint`} onChange={(event) => edit({ diskMb: event.target.value })} />
          <p id={`${id}-disk-hint`} className="field-hint">{DISK_BUDGET_NOTE}</p>
        </> : null}
      </>}
    <label htmlFor={`${id}-setup`}>Setup commands</label>
    <textarea id={`${id}-setup`} className="setup-select team-instructions-input" rows={4} spellCheck={false} value={draft.setupCommands} disabled={busy} aria-describedby={`${id}-setup-hint`} onChange={(event) => edit({ setupCommands: event.target.value })} />
    <p id={`${id}-setup-hint`} className="field-hint">One per line, at most {RUN_ENVIRONMENT_LIMITS.setupCommands}. They run in the container before the agent starts. The agent sees how they went; a failed one does not stop the run.</p>
    {draft.warmUpCommands !== null ? <>
      <label htmlFor={`${id}-warm-up`}>Warm-up commands</label>
      <textarea id={`${id}-warm-up`} className="setup-select team-instructions-input" rows={3} spellCheck={false} value={draft.warmUpCommands} disabled={busy} aria-describedby={`${id}-warm-up-hint`} onChange={(event) => edit({ warmUpCommands: event.target.value })} />
      <p id={`${id}-warm-up-hint`} className="field-hint">Optional, one per line. They fill a dependency cache at /cache that every run can read and none can change. They run when you warm the cache, on a tracked branch and never on a pull request's code. Removing them removes the cache.</p>
      <details>
        <summary>How package managers use it</summary>
        <ul className="team-list">{CACHE_EXAMPLES.map((example) => <li key={example.tool}>
          <span>{example.tool}{example.note ? ` (${example.note})` : ""}</span>
          <span>Warm-up: <code className="setup-command">{example.warmUp}</code><br />Setup or agent: <code className="setup-command">{example.run}</code></span>
        </li>)}</ul>
      </details>
    </> : null}
    {warmsCache ? <>
      {draft.warmUpNetwork !== null ? <NetworkChoice legend="Network of the warm-up" id={`${id}-warm-up-network`} value={draft.warmUpNetwork} hosts={draft.warmUpAllowedHosts} allowList={props.allowList} disabled={busy} onChange={(warmUpNetwork) => edit({ warmUpNetwork })} onHosts={(warmUpAllowedHosts) => edit({ warmUpAllowedHosts })} /> : null}
      {draft.warmUpBranch !== null ? <>
        <label htmlFor={`${id}-branch`}>Branch the warm-up runs at</label>
        <select id={`${id}-branch`} className="setup-select" value={draft.warmUpBranch} disabled={busy} onChange={(event) => edit({ warmUpBranch: event.target.value })}>
          <option value="">First tracked branch{props.branches[0] ? ` (${cleanLine(props.branches[0], 255)})` : ""}</option>
          {[...new Set([...props.branches, draft.warmUpBranch])].filter(Boolean).map((branch) => <option key={branch} value={branch}>{cleanLine(branch, 255)}</option>)}
        </select>
      </> : null}
      {draft.cacheCopy !== null ? <label className="setup-option setup-template">
        <input type="checkbox" checked={draft.cacheCopy && draft.workspaceStorage === "disk"} disabled={busy || draft.workspaceStorage !== "disk"} onChange={(event) => edit({ cacheCopy: event.target.checked })} />
        <span><strong>Give each run its own writable copy</strong><span className="field-hint">For tools that must write their cache. TermLoop copies /cache to ~/cache in the container before the setup commands. It counts towards the run's disk, and needs files on disk.</span></span>
      </label> : null}
    </> : null}
    {draft.fixerAttemptsMax !== null ? <>
      <label htmlFor={`${id}-attempts`}>Fix attempts</label>
      <input id={`${id}-attempts`} inputMode="numeric" autoComplete="off" value={draft.fixerAttemptsMax} disabled={busy} aria-describedby={`${id}-attempts-hint`} onChange={(event) => edit({ fixerAttemptsMax: event.target.value })} />
      <p id={`${id}-attempts-hint`} className="field-hint">How often an agent with the "Write code" permission may try to fix one blocked step of a change, at most {RUN_ENVIRONMENT_LIMITS.fixerAttemptsMax[1]}. After that the step waits for a person. 0 turns fixing off.</p>
    </> : null}
    {draft.protectedPaths !== null ? <>
      <label htmlFor={`${id}-protected`}>Paths no agent may change</label>
      <textarea id={`${id}-protected`} className="setup-select team-instructions-input" rows={8} spellCheck={false} value={draft.protectedPaths} disabled={busy} aria-describedby={`${id}-protected-hint`} onChange={(event) => edit({ protectedPaths: event.target.value })} />
      <p id={`${id}-protected-hint`} className="field-hint">One pattern per line, matched without regard to case; ** stands for any folders. A fix that touches one of them is refused as a whole. Files that run in your CI or steer agents belong here.</p>
    </> : null}
    {error ? <p className="access-error" role="alert">{error}</p> : null}
    <div className="access-actions">
      <button type="submit" className="button primary" disabled={busy || !props.connected || unchanged} aria-busy={busy || undefined}>{busy ? "Saving…" : "Save run environment"}</button>
    </div>
    {done ? <p className="decide-done" role="status">Saved. The next run uses it.</p> : null}
  </form>;
}
