import { useCallback, useEffect, useId, useRef, useState } from "react";
import { cleanLine } from "../model/untrusted.js";
import {
  creationAction,
  creationProblem,
  GITHUB_APP_DEFAULT_NAME,
  GITHUB_APP_LIMITS,
  githubUrl,
  rememberGitHubPlace,
  type GitHubAppCreation,
  type GitHubAppDraft,
  type GitHubAppPort,
  type GitHubAppProject,
  type GitHubAppStatus,
  type PendingGitHubReturn,
} from "../state/github-app.js";
import type { GitHubTokenListing } from "../state/github-token.js";
import { ConnectGitHub, StoredTokens, TokenForm, TokenGuide } from "./GitHubToken.js";
import { TokenListing } from "./GitHubTokenListing.js";
import { Glyph } from "./icons.js";
import { loadedFrom, PageHead, StatePanel, type Loaded } from "./parts.js";

export type GitHubAppAccess = Readonly<{ port: GitHubAppPort | null; admin: boolean; connected: boolean }>;

export const GITHUB_REASONS: Record<NonNullable<GitHubAppProject["reason"]>, string> = {
  repositoryUnknown: "The Project's folder has no github.com remote the server could read.",
  credentialsInvalid: "GitHub no longer accepts the App's key. The App may have been deleted on GitHub.",
  refused: "GitHub refused to answer.",
  rateLimited: "GitHub asked the server to wait. Check again later.",
  timeout: "GitHub took too long to answer.",
  unreachable: "The server could not reach GitHub.",
  unexpectedAnswer: "GitHub gave an answer the server does not understand.",
};

const INSTALLATIONS: Record<GitHubAppProject["installation"], Readonly<{ label: string; tone: "passed" | "waiting" | "blocked" }>> = {
  installed: { label: "Installed", tone: "passed" },
  notInstalled: { label: "Not installed", tone: "waiting" },
  suspended: { label: "Suspended", tone: "blocked" },
  unknown: { label: "Unknown", tone: "waiting" },
};

/** The server's GitHub connection: which identities it acts as, and where
    each works. Everyone reads it; an admin changes the App and the stored
    access tokens. */
export function GitHubAppView(props: { access: GitHubAppAccess; returned: PendingGitHubReturn | null }) {
  const { access, returned } = props;
  const { port, admin, connected } = access;
  const [status, setStatus] = useState<Loaded<GitHubAppStatus>>({ kind: "loading" });
  const [finishing, setFinishing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [listing, setListing] = useState<GitHubTokenListing | null>(null);

  const check = useCallback(async () => {
    if (!port || !connected) return;
    setStatus({ kind: "loading" });
    setStatus(loadedFrom(await port.status()));
  }, [port, connected]);

  useEffect(() => {
    if (!port || !connected) return;
    // GitHub's answer is used once: it leaves the holder before it is sent.
    const answer = admin ? returned?.take() ?? null : null;
    if (!answer) { void check(); return; }
    setFinishing(true);
    void port.complete(answer).then((result) => {
      setFinishing(false);
      setError(result.ok ? null : result.message);
      return check();
    });
  }, [port, connected, admin, returned, check]);

  const remove = async () => {
    if (!port) return;
    const result = await port.remove();
    setError(result.ok ? null : result.message);
    await check();
  };

  const open = useRef(true);
  useEffect(() => { open.current = true; return () => { open.current = false; }; }, []);
  const listed = (value: GitHubTokenListing) => {
    // Nobody is left to choose: the server need not keep the token.
    if (!open.current && value.choice) void port?.cancelTokenChoice(value.choice.id);
    setListing(value);
    if (value.tokens) void check();
  };

  return <>
    <PageHead crumbs={[{ label: "GitHub" }]}>
      {port ? <button type="button" className="button" disabled={!connected || finishing || status.kind === "loading"} onClick={() => void check()}><Glyph name="again" />Check again</button> : null}
    </PageHead>
    <div className="settings-page">
      <h2 className="visually-hidden">GitHub</h2>
      {error ? <p className="access-error" role="alert">{error}</p> : null}
      {connected && !admin && returned?.waiting ? <p className="access-notice" role="status">GitHub sent this browser back to finish a new App, but this device can only view. Start again from an admin device.</p> : null}
      {port && admin && listing ? <TokenListing listing={listing} port={port} connected={connected} onStored={listed} onClose={() => setListing(null)} /> : null}
      {!port ? <StatePanel title="The GitHub connection is not available"><p>This dashboard has no server to ask.</p></StatePanel>
        : finishing ? <p className="quiet" aria-busy="true">Finishing the GitHub App…</p>
        : <GitHubAppState status={status} admin={admin} connected={connected} port={port} onRemove={remove} onChanged={() => void check()} onListing={listed} />}
    </div>
  </>;
}

/** The page's content for one known state. */
export function GitHubAppState(props: { status: Loaded<GitHubAppStatus>; admin: boolean; connected: boolean; port: GitHubAppPort; onRemove: () => Promise<void>; onChanged: () => void; onListing: (listing: GitHubTokenListing) => void }) {
  const { status, admin, connected, port } = props;
  if (status.kind === "loading") return <p className="quiet" aria-busy="true">Asking the server about GitHub…</p>;
  if (status.kind === "failed") return <p className="access-error" role="alert">{status.message}</p>;
  const { state, app, projects } = status.value;
  const viewerHint = admin ? null : <p className="field-hint">Only an admin can change the GitHub connection.</p>;
  if (state === "unusable") {
    return <section className="detail-section">
      <h3 className="section-title">The stored GitHub App cannot be used</h3>
      <p>The server has a GitHub App but could not read its key, so its GitHub work is paused. It does not switch to another login by itself.</p>
      {admin ? <RemoveApp connected={connected} onRemove={props.onRemove} /> : viewerHint}
    </section>;
  }
  const tokens = status.value.tokens ?? [];
  const canAdd = admin && !status.value.tokensUnreadable;
  // Without an App, "Connect GitHub" below offers it beside the App.
  const addToken = canAdd && state === "connected";
  const form = <TokenForm connected={connected} send={(secret) => port.discoverToken(secret)} onSent={props.onListing} />;
  const stored = <>
    {status.value.tokensUnreadable ? <TokensUnreadable port={port} admin={admin} connected={connected} onChanged={props.onChanged} /> : null}
    {tokens.length || addToken ? <section className="detail-section">
      <h3 className="section-title">Access tokens</h3>
      {tokens.length ? <StoredTokens tokens={tokens} port={port} admin={admin} connected={connected} onChanged={props.onChanged} onListing={props.onListing} /> : null}
      {addToken ? <details className="github-token-add">
        <summary>Add an access token</summary>
        <p>For repositories where the App cannot be installed.</p>
        <TokenGuide />
        {form}
      </details> : null}
    </section> : null}
  </>;
  if (state === "notConfigured" || !app) {
    return <>
      {stored}
      {projects.length ? <section className="detail-section">
        <h3 className="section-title">Projects</h3>
        <ul className="github-projects">{projects.map((project) => <ProjectRow key={project.projectId} project={project} app={false} />)}</ul>
      </section> : null}
      <section className="detail-section">
        <h3 className="section-title">Personal login</h3>
        <p>{tokens.length ? "For repositories of other owners, this" : "This"} server uses the GitHub login of the person who set it up, if they signed in there. Results on pull requests then appear under that name. With that login it reads and reports, and pushes nothing.</p>
        {viewerHint}
      </section>
      {canAdd ? <section className="detail-section">
        <h3 className="section-title">Connect GitHub</h3>
        <ConnectGitHub app={<CreateApp port={port} connected={connected} />} token={form} />
      </section> : null}
    </>;
  }
  const page = githubUrl(app.htmlUrl);
  const install = githubUrl(app.installUrl);
  const name = cleanLine(app.name, 100);
  return <>
    <section className="detail-section">
      <h3 className="section-title">GitHub App</h3>
      <p>{page ? <a href={page} target="_blank" rel="noopener noreferrer nofollow">{name}</a> : name}</p>
      <p className="quiet">Owned by {cleanLine(app.ownerLogin, 100)}. Its key is stored only on this server.</p>
      {install ? <p className="access-actions"><a className="button primary" href={install} target="_blank" rel="noopener noreferrer nofollow">Install on your repositories</a></p> : null}
    </section>
    <section className="detail-section">
      <h3 className="section-title">Projects</h3>
      <p className="field-hint">Where the App is not installed, the server uses the access token stored for the owner, or else its personal login.</p>
      {projects.length === 0 ? <p className="quiet">No Project follows pull requests yet.</p> : <ul className="github-projects">
        {projects.map((project) => <ProjectRow key={project.projectId} project={project} app />)}
      </ul>}
      <p className="field-hint">A new installation can take half a minute to show.</p>
    </section>
    {stored}
    {projects.some((project) => project.contentsPermission === "readOnly") ? <section className="detail-section">
      <h3 className="section-title">Letting agents push fixes</h3>
      <p className="field-hint">On some Projects above the App may only read code, so agents with the "Write code" permission do not start there.</p>
      <ol className="github-steps">
        <li>On GitHub, open the App's settings{page ? <> from <a href={page} target="_blank" rel="noopener noreferrer nofollow">its page</a></> : null}, then "Permissions &amp; events".</li>
        <li>Under "Repository permissions", set Contents to "Read and write" and save.</li>
        <li>The account that installed the App gets a request for the new permission. Open its installation on GitHub, review the request and accept it.</li>
        <li>Check again here: the Project above then says "Read and write".</li>
      </ol>
    </section> : null}
    {admin ? <section className="detail-section">
      <h3 className="section-title">Remove from this server</h3>
      <RemoveApp connected={connected} onRemove={props.onRemove} />
    </section> : viewerHint}
  </>;
}

/** `app`: whether the server has an App at all. */
function ProjectRow(props: { project: GitHubAppProject; app: boolean }) {
  const { project } = props;
  const byToken = project.actsAs === "token";
  const { label, tone } = byToken ? { label: "Access token", tone: "passed" as const }
    : !props.app && project.actsAs === "personal" ? { label: "Personal login", tone: "waiting" as const }
    : INSTALLATIONS[project.installation];
  return <li>
    <div>
      <p>{cleanLine(project.projectName, 120) || "Unnamed Project"} {project.repository ? <span className="quiet">{cleanLine(project.repository, 201)}</span> : null}</p>
      {byToken && props.app ? <p className="field-hint">The App is not installed here, so the server uses the owner's access token.</p> : null}
      {project.reason ? <p className="field-hint">{GITHUB_REASONS[project.reason]}</p> : null}
      {project.contentsPermission ? <p className="field-hint">{project.contentsPermission === "write" ? "Contents: Read and write. Agents that write code can push here." : "Contents: Read-only. Agents that write code cannot push here yet."}</p> : null}
    </div>
    <span className="status-chip"><span className={`github-dot status-${tone}`} aria-hidden="true" />{label}</span>
  </li>;
}

function TokensUnreadable(props: { port: GitHubAppPort; admin: boolean; connected: boolean; onChanged: () => void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const remove = async () => {
    setBusy(true);
    // They go together, whichever owner is named: nobody knows whose they are.
    const result = await props.port.removeToken("all");
    setBusy(false);
    setError(result.ok ? null : result.message);
    if (result.ok) props.onChanged();
  };
  return <section className="detail-section">
    <h3 className="section-title">The stored access tokens cannot be read</h3>
    <p>GitHub work where the App is not installed is paused until they are removed. Then add them again.</p>
    {error ? <p className="access-error" role="alert">{error}</p> : null}
    {props.admin ? <div className="access-actions"><button type="button" className="button danger" disabled={!props.connected || busy} aria-busy={busy || undefined} onClick={() => void remove()}>Remove stored tokens</button></div> : null}
  </section>;
}

export function CreateApp(props: { port: GitHubAppPort; connected: boolean }) {
  const [draft, setDraft] = useState<GitHubAppDraft>({ organization: "", name: GITHUB_APP_DEFAULT_NAME });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [creation, setCreation] = useState<GitHubAppCreation | null>(null);
  const id = useId();
  const stop = useCallback((message: string) => {
    setCreation(null);
    setBusy(false);
    setError(message);
  }, []);
  const submit = async () => {
    const problem = creationProblem(draft);
    setError(problem);
    if (problem || busy) return;
    setBusy(true);
    const result = await props.port.begin(`${window.location.origin}/`, draft);
    if (!result.ok) stop(result.message);
    else if (!creationAction(result.value)) stop("The server named a page that is not on GitHub. Nothing was sent.");
    else { rememberGitHubPlace(() => window.sessionStorage, window.location.hash); setCreation(result.value); }
  };
  return <>
    <p>With its own GitHub App, the server acts under the App's name, only on the repositories you install it on.</p>
    <p className="field-hint">It asks for write access to code, so that agents you give the "Write code" permission can push fixes to a pull request's own branch. Nothing else uses it.</p>
    <form className="access-form team-form" onSubmit={(event) => { event.preventDefault(); void submit(); }}>
      <label htmlFor={`${id}-organization`}>GitHub organization (optional)</label>
      <input id={`${id}-organization`} value={draft.organization} maxLength={GITHUB_APP_LIMITS.organization} autoComplete="off" autoCapitalize="none" spellCheck={false} disabled={busy} aria-describedby={`${id}-organization-hint`} onChange={(event) => setDraft({ ...draft, organization: event.target.value })} />
      <p id={`${id}-organization-hint`} className="field-hint">The organization that owns your repositories. Empty: your own GitHub account, and installable only there.</p>
      <label htmlFor={`${id}-name`}>Name</label>
      <input id={`${id}-name`} value={draft.name} maxLength={GITHUB_APP_LIMITS.name} autoComplete="off" disabled={busy} aria-describedby={`${id}-name-hint`} onChange={(event) => setDraft({ ...draft, name: event.target.value })} />
      <p id={`${id}-name-hint`} className="field-hint">Must be unique on GitHub.</p>
      {error ? <p className="access-error" role="alert">{error}</p> : null}
      <div className="access-actions">
        <button type="submit" className="button primary" disabled={!props.connected || busy} aria-busy={busy || undefined}>{busy ? "Opening GitHub…" : "Create GitHub App"}</button>
      </div>
    </form>
    {creation ? <ManifestForm creation={creation} onBlocked={stop} /> : null}
  </>;
}

/** Sends the browser to GitHub with the manifest, as a real form. */
export function ManifestForm(props: { creation: GitHubAppCreation; onBlocked: (message: string) => void }) {
  const { creation, onBlocked } = props;
  const form = useRef<HTMLFormElement>(null);
  useEffect(() => {
    const blocked = (event: SecurityPolicyViolationEvent) => {
      if (event.effectiveDirective === "form-action") onBlocked("This server's security policy does not let the page open GitHub. Nothing was sent.");
    };
    // Back from GitHub without an App: the kept page must offer the form again.
    const restored = (event: PageTransitionEvent) => { if (event.persisted) onBlocked("The GitHub App was not finished. Start again."); };
    document.addEventListener("securitypolicyviolation", blocked);
    window.addEventListener("pageshow", restored);
    form.current?.submit();
    return () => {
      document.removeEventListener("securitypolicyviolation", blocked);
      window.removeEventListener("pageshow", restored);
    };
  }, [creation, onBlocked]);
  const action = creationAction(creation);
  if (!action) return null;
  return <form ref={form} method="post" action={action} hidden>
    <input type="hidden" name="manifest" value={creation.manifest} />
  </form>;
}

function RemoveApp(props: { connected: boolean; onRemove: () => Promise<void> }) {
  const [asking, setAsking] = useState(false);
  const [busy, setBusy] = useState(false);
  const remove = async () => {
    setBusy(true);
    await props.onRemove();
    setBusy(false);
    setAsking(false);
  };
  return <>
    <p className="field-hint">The server forgets the App and its key and goes back to stored access tokens or the personal login. The App itself stays on GitHub; delete it there in its settings.</p>
    <div className="access-actions">
      {asking ? <>
        <button type="button" className="button danger" disabled={!props.connected || busy} aria-busy={busy || undefined} onClick={() => void remove()}>{busy ? "Removing…" : "Yes, remove it"}</button>
        <button type="button" className="button" disabled={busy} onClick={() => setAsking(false)}>Keep it</button>
      </> : <button type="button" className="button danger" disabled={!props.connected} onClick={() => setAsking(true)}>Remove GitHub App</button>}
    </div>
  </>;
}
