import { useId, useRef, useState, type ReactNode } from "react";
import { formatTimestamp } from "../model/duration.js";
import { cleanLine } from "../model/untrusted.js";
import type { GitHubAppPort, GitHubAppResult } from "../state/github-app.js";
import {
  GITHUB_TOKEN_LIMIT,
  GITHUB_TOKEN_PAGES,
  howToAddPermissions,
  missingPermissions,
  onlyPublicNotice,
  permissionName,
  PERMISSIONS_TO_TICK,
  tokenProblem,
  type GitHubToken,
  type GitHubTokenCheck,
  type GitHubTokenListing,
} from "../state/github-token.js";
import { routeHref } from "../state/route.js";

const STATES: Record<GitHubToken["state"], Readonly<{ label: string; tone: "passed" | "blocked" }>> = {
  accepted: { label: "Accepted", tone: "passed" },
  rejected: { label: "Rejected by GitHub", tone: "blocked" },
  expired: { label: "Expired", tone: "blocked" },
};

function TokenPage(props: { kind: GitHubToken["kind"]; children: string }) {
  return <a href={GITHUB_TOKEN_PAGES[props.kind]} target="_blank" rel="noopener noreferrer">{props.children}</a>;
}

/** Sends a token to the server with `send`, or nothing when that is null.
    The field is uncontrolled and emptied the moment it is read, so the token
    stays in no state, address or storage of this page. */
export function TokenForm<T>(props: { connected: boolean; send: (token: string) => Promise<GitHubAppResult<T>> | null; onSent: (value: T) => void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const field = useRef<HTMLInputElement>(null);
  const id = useId();
  const submit = async () => {
    const input = field.current;
    if (busy || !input) return;
    const problem = tokenProblem(input.value);
    setError(problem);
    if (problem) return;
    const sent = props.send(input.value);
    if (!sent) return;
    input.value = "";
    setBusy(true);
    const result = await sent;
    setBusy(false);
    if (result.ok) props.onSent(result.value);
    else setError(result.message);
  };
  return <form className="access-form team-form" onSubmit={(event) => { event.preventDefault(); void submit(); }}>
    <label htmlFor={`${id}-token`}>Access token</label>
    <input ref={field} id={`${id}-token`} type="password" maxLength={GITHUB_TOKEN_LIMIT + 1} autoComplete="off" autoCapitalize="none" spellCheck={false} disabled={busy} aria-invalid={error ? true : undefined} aria-describedby={`${id}-token-hint${error ? ` ${id}-error` : ""}`} />
    <p id={`${id}-token-hint`} className="field-hint">Stored only on this server and never shown again.</p>
    {error ? <p id={`${id}-error`} className="access-error" role="alert">{error}</p> : null}
    <div className="access-actions">
      <button type="submit" className="button primary" disabled={!props.connected || busy} aria-busy={busy || undefined}>{busy ? "Checking with GitHub…" : "Check and store"}</button>
    </div>
  </form>;
}

/** What to create on GitHub, and what using it means. */
export function TokenGuide() {
  return <>
    <p>Create a <TokenPage kind="fineGrained">fine-grained token on GitHub</TokenPage>. Choose the repository's owner as resource owner, select its repositories, and tick under "Repository permissions":</p>
    <ul className="github-ticks">
      {PERMISSIONS_TO_TICK.map((entry) => <li key={entry.name}>{entry.name}: {entry.access}{entry.note ? <span className="quiet"> ({entry.note})</span> : null}</li>)}
    </ul>
    <p className="field-hint">Read-only access to all of these is enough to follow and review pull requests. The server then cannot write anything to GitHub, so "Publish results on the pull request" must stay off.</p>
    <p className="field-hint">If GitHub does not offer one of these, use a <TokenPage kind="classic">classic token</TokenPage> with the repo scope, and workflow only for workflow files. It reaches every repository its account can.</p>
    <p className="access-notice">On GitHub, everything the server does with the token appears under the token's account, also what agents push and the pull requests they open. The commits name the agent as author. GitHub does not let that account approve its own pull requests.</p>
  </>;
}

/** The two ways to connect GitHub, with what each choice shows. */
export function ConnectGitHub(props: { app: ReactNode; token: ReactNode }) {
  const [choice, setChoice] = useState<"app" | "token">("app");
  const name = useId();
  return <>
    <fieldset className="setup-fieldset github-choice">
      <legend className="visually-hidden">How to connect GitHub</legend>
      <ul className="setup-options">
        <li><label className="setup-option setup-template">
          <input type="radio" name={name} checked={choice === "app"} onChange={() => setChoice("app")} />
          <span><strong>GitHub App (recommended)</strong><span className="field-hint">The server acts under its own name, only where you install it.</span></span>
        </label></li>
        <li><label className="setup-option setup-template">
          <input type="radio" name={name} checked={choice === "token"} onChange={() => setChoice("token")} />
          <span><strong>Access token</strong><span className="field-hint">The server acts as the account the token belongs to. Your own works too.</span></span>
        </label></li>
      </ul>
    </fieldset>
    {choice === "app" ? props.app : <>
      <TokenGuide />
      {props.token}
    </>}
  </>;
}

/** What is known of a token on one repository: what is missing first, then
    what GitHub does not tell before it is used. */
function RepositoryPermissions(props: { token: GitHubToken; repository: string; isPublic: boolean; permissions: readonly GitHubTokenCheck[] }) {
  const of = (state: GitHubTokenCheck["state"]) => props.permissions.filter((check) => check.state === state);
  const [missing, unknown, works] = [of("missing"), of("unknown"), of("works")];
  // Everyone may read a public repository, with any token.
  const free = props.isPublic ? works.filter((check) => check.access === "read") : [];
  const proven = works.filter((check) => !free.includes(check));
  const names = (checks: readonly GitHubTokenCheck[]) => checks.map(permissionName).join(", ");
  return <div className="github-permissions">
    <p>{cleanLine(props.repository, 201)}</p>
    {missing.length ? <>
      <ul>{missingPermissions(props.permissions).map((entry) => <li key={entry.name}><strong>Missing: {entry.name}</strong>. Without it, {entry.without}.</li>)}</ul>
      <p className="field-hint">{howToAddPermissions(props.token, missing)}</p>
    </> : null}
    {proven.length ? <p className="field-hint">Works: {names(proven)}.</p> : null}
    {free.length ? <p className="field-hint">This repository is public, so being able to read it does not show that the token was given access: {names(free)}.</p> : null}
    {unknown.length ? <p className="field-hint">Unknown until first used, because GitHub does not say: {names(unknown)}.</p> : null}
  </div>;
}

export function TokenFacts(props: { token: GitHubToken }) {
  const { token } = props;
  const onlyPublic = token.state === "accepted" && token.onlyPublicRepositories === true;
  const { label, tone } = onlyPublic ? { label: "Sees only public repositories", tone: "waiting" } : STATES[token.state] ?? { label: "Unknown", tone: "blocked" };
  return <>
    <div className="github-token-head">
      <p><strong>{cleanLine(token.owner, 100)}</strong> <span className="quiet">as {cleanLine(token.accountLogin, 100)}</span></p>
      <span className="status-chip"><span className={`github-dot status-${tone}`} aria-hidden="true" />{label}</span>
    </div>
    <p className="field-hint">{token.kind === "classic" ? "Classic" : "Fine-grained"} token, added {formatTimestamp(token.addedAtEpochMs)}. {token.expiresAtEpochMs === undefined ? "GitHub reported no expiry." : `Expires ${formatTimestamp(token.expiresAtEpochMs)}.`}</p>
    {token.state === "accepted" ? null : <p className="access-error">GitHub work on {cleanLine(token.owner, 100)}'s repositories stops until the token is replaced. The server does not switch to another login.</p>}
    {onlyPublic ? <p className="access-notice">{onlyPublicNotice(cleanLine(token.owner, 100))}</p> : null}
    {token.repositories.map((entry) => <RepositoryPermissions key={entry.repository} token={token} repository={entry.repository} isPublic={entry.public === true || token.onlyPublicRepositories === true} permissions={entry.permissions} />)}
    {token.repositories.length === 0 && token.state === "accepted" ? <p className="field-hint">Not checked against a repository yet, so its permissions are unknown.</p> : null}
  </>;
}

/** One stored token, with what an admin can do about it. */
function StoredToken(props: { token: GitHubToken; port: GitHubAppPort; admin: boolean; connected: boolean; onChanged: () => void; onListing: (listing: GitHubTokenListing) => void }) {
  const { token, port, connected } = props;
  const [open, setOpen] = useState<"replace" | "remove" | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const run = async (action: () => Promise<{ ok: true } | { ok: false; message: string }>) => {
    setBusy(true);
    const result = await action();
    setBusy(false);
    setError(result.ok ? null : result.message);
    if (result.ok) props.onChanged();
  };
  const owner = cleanLine(token.owner, 100);
  return <li>
    <TokenFacts token={token} />
    {error ? <p className="access-error" role="alert">{error}</p> : null}
    {props.admin ? <>
      {open === "remove" ? <p className="field-hint">The server forgets the token. Repositories of {owner} without the App then use the server's own login, which pushes nothing. The token still exists on GitHub; delete it there.</p> : null}
      <div className="access-actions">
        {open === "remove" ? <>
          <button type="button" className="button danger setup-small" disabled={!connected || busy} aria-busy={busy || undefined} onClick={() => void run(() => port.removeToken(token.owner))}>{busy ? "Removing…" : "Yes, remove it"}</button>
          <button type="button" className="button setup-small" disabled={busy} onClick={() => setOpen(null)}>Keep it</button>
        </> : <>
          <button type="button" className="button setup-small" disabled={!connected || busy} aria-busy={busy || undefined} aria-label={`Check the token for ${owner} again`} onClick={() => void run(() => port.checkToken(token.owner))}>{busy ? "Checking…" : "Check again"}</button>
          <button type="button" className="button setup-small" disabled={!connected || busy} aria-expanded={open === "replace"} aria-label={`Replace the token for ${owner}`} onClick={() => setOpen(open === "replace" ? null : "replace")}>Replace</button>
          <button type="button" className="button setup-small" disabled={!connected || busy} aria-label={`Remove the token for ${owner}`} onClick={() => setOpen("remove")}>Remove</button>
        </>}
      </div>
      {open === "replace" ? <TokenForm connected={connected} send={(secret) => port.discoverToken(secret, token.owner)} onSent={(listing) => { setOpen(null); setError(null); props.onListing(listing); }} /> : null}
    </> : null}
  </li>;
}

export function StoredTokens(props: { tokens: readonly GitHubToken[]; port: GitHubAppPort; admin: boolean; connected: boolean; onChanged: () => void; onListing: (listing: GitHubTokenListing) => void }) {
  return <ul className="github-tokens">
    {props.tokens.map((token) => <StoredToken key={token.owner} {...props} token={token} />)}
  </ul>;
}

/** What Add project shows once its form stored a token. */
export function TokenStored(props: { token: GitHubToken; next: string | null }) {
  return <section className="detail-section" role="status">
    <h3 className="section-title">Access token stored</h3>
    {props.next ? <p>{props.next}</p> : null}
    <TokenFacts token={props.token} />
    <p className="field-hint">You can check it again, replace or remove it on the <a href={routeHref({ view: "github" })}>GitHub page</a>.</p>
  </section>;
}
