import { useEffect, useId, useRef, useState } from "react";
import { cleanLine } from "../model/untrusted.js";
import type { GitHubAppPort } from "../state/github-app.js";
import { onlyPublicNotice, visibleRepositoryAccess, type GitHubTokenListing, type GitHubVisibleRepository } from "../state/github-token.js";
import { routeHref } from "../state/route.js";

/** Rows shown before the rest is asked for. */
const FIRST_ROWS = 10;

/** What GitHub shows to the token just sent: a choice of owners to store it
    for, or the repositories it was stored for. */
export function TokenListing(props: { listing: GitHubTokenListing; port: GitHubAppPort; connected: boolean; onStored: (listing: GitHubTokenListing) => void; onClose: () => void }) {
  const { listing, port } = props;
  const id = useId();
  const section = useRef<HTMLElement>(null);
  const choice = listing.choice?.id;
  // It replaces what the admin was doing further down the page.
  useEffect(() => section.current?.focus(), [listing]);
  return <section ref={section} className="detail-section" tabIndex={-1} aria-labelledby={id}>
    <h3 id={id} className="section-title">{choice === undefined ? "Token stored" : "Choose the owners"}</h3>
    {choice === undefined
      ? <>
        <p>GitHub shows the token of {cleanLine(listing.accountLogin, 100)} these repositories.</p>
        {listing.tokens?.filter((token) => token.onlyPublicRepositories).map((token) => <p key={token.owner} className="access-notice" role="status">{onlyPublicNotice(cleanLine(token.owner, 100))}</p>)}
        <Hints listing={listing} />
        {listing.owners.map((entry) => <OwnerRepositories key={entry.owner} owner={entry.owner} repositories={entry.repositories} links />)}
        <div className="access-actions"><button type="button" className="button" onClick={props.onClose}>Close</button></div>
      </>
      : <OwnerChoice key={choice} choice={choice} listing={listing} port={port} connected={props.connected} onStored={props.onStored} onClose={props.onClose} />}
  </section>;
}

function Hints(props: { listing: GitHubTokenListing }) {
  const { listing } = props;
  const visibleOnly = listing.owners.some((entry) => entry.repositories.some((repository) => !repository.private && repository.write !== "works"));
  return <>
    {visibleOnly ? <p className="field-hint">Anyone can see a public repository, so a public one here does not mean that the token was given access to it.</p> : null}
    {listing.more ? <p className="access-notice" role="status">There are more repositories than are listed here.</p> : null}
  </>;
}

function OwnerChoice(props: { choice: string; listing: GitHubTokenListing; port: GitHubAppPort; connected: boolean; onStored: (listing: GitHubTokenListing) => void; onClose: () => void }) {
  const { choice, listing, port } = props;
  const [chosen, setChosen] = useState<readonly string[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // The server uses a choice up at its first answer.
  const used = useRef(false);
  useEffect(() => () => { if (!used.current) void port.cancelTokenChoice(choice); }, [port, choice]);
  const store = async () => {
    if (busy || used.current || !chosen.length) return;
    used.current = true;
    setBusy(true);
    const result = await port.chooseTokenOwners(choice, chosen);
    setBusy(false);
    if (result.ok) props.onStored(result.value);
    else setError(result.message);
  };
  const minutes = Math.max(1, Math.floor((listing.choice?.expiresInSeconds ?? 0) / 60));
  return <form className="github-choice" onSubmit={(event) => { event.preventDefault(); void store(); }}>
    <p>The token of {cleanLine(listing.accountLogin, 100)} sees repositories of several owners. Tick those whose repositories this server may use it for. Nothing is stored before that, and the server forgets the token after {minutes} minutes.</p>
    <Hints listing={listing} />
    <fieldset className="setup-fieldset">
      <legend className="visually-hidden">Owners to store the token for</legend>
      {listing.owners.map((entry) => <div key={entry.owner} className="github-owner">
        <label className="setup-option">
          <input type="checkbox" checked={chosen.includes(entry.owner)} disabled={busy || used.current} onChange={(event) => setChosen(event.target.checked ? [...chosen, entry.owner] : chosen.filter((owner) => owner !== entry.owner))} />
          <strong>{cleanLine(entry.owner, 100)}</strong>
        </label>
        <OwnerRepositories repositories={entry.repositories} />
      </div>)}
    </fieldset>
    {error ? <p className="access-error" role="alert">{error} Paste the token again below to start over.</p> : null}
    <div className="access-actions">
      {error ? null : <button type="submit" className="button primary" disabled={!props.connected || busy || !chosen.length} aria-busy={busy || undefined}>{busy ? "Storing…" : "Store for the ticked owners"}</button>}
      <button type="button" className="button" disabled={busy} onClick={props.onClose}>{error ? "Close" : "Cancel"}</button>
    </div>
  </form>;
}

/** An owner's repositories. `links` leads from each to where it is, or can
    be, a Project. */
function OwnerRepositories(props: { owner?: string; repositories: readonly GitHubVisibleRepository[]; links?: boolean }) {
  const [all, setAll] = useState(false);
  const rows = all ? props.repositories : props.repositories.slice(0, FIRST_ROWS);
  return <>
    {props.owner === undefined ? null : <p className="github-owner"><strong>{cleanLine(props.owner, 100)}</strong></p>}
    <ul className="github-projects">
      {rows.map((entry) => <li key={entry.repository}>
        <div>
          <p>{cleanLine(entry.repository, 201)}</p>
          <p className="field-hint">{visibleRepositoryAccess(entry)}</p>
        </div>
        {!props.links ? null : entry.projectId !== undefined
          ? <a className="quiet" href={routeHref({ view: "board", projectId: entry.projectId, attentionOnly: false })}>Already a Project</a>
          : <a href={routeHref({ view: "addProject", repository: entry.repository })} aria-label={`Add project ${cleanLine(entry.repository, 201)}`}>Add project</a>}
      </li>)}
    </ul>
    {rows.length < props.repositories.length ? <button type="button" className="link-button" onClick={() => setAll(true)}>Show all {props.repositories.length}</button> : null}
  </>;
}
