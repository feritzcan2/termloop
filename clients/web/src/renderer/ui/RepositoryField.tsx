import { useEffect, useId, useRef, useState, type KeyboardEvent, type RefObject } from "react";
import { cleanLine } from "../model/untrusted.js";
import { matchingRepositories, type GitHubRepositoryList } from "../state/github-app.js";
import { onlyPublicNotice } from "../state/github-token.js";
import { GITHUB_REASONS } from "./GitHubApp.js";

/** What is known of the repositories to choose from. An older list stays
    while a newer one is on its way. */
export type RepositoryChoices = Readonly<{ list: GitHubRepositoryList | null; loading: boolean; error: string | null }>;

/** What is not a Project yet. */
function choosableNames(owners: GitHubRepositoryList["owners"]): readonly string[] {
  return owners.flatMap((entry) => entry.repositories).filter((entry) => entry.projectId === undefined).map((entry) => entry.repository);
}

/** A text field that also offers the repositories the server sees. Anything
    typed is taken as it is, whether it is in the list or not. */
export function RepositoryField(props: { field: RefObject<HTMLInputElement | null>; id: string; value: string; list: GitHubRepositoryList | null; disabled: boolean; invalid: boolean; describedBy: string; onValue: (value: string) => void }) {
  const { field, value, disabled } = props;
  const [open, setOpen] = useState(false);
  const [active, setActive] = useState<string | null>(null);
  // Opened without typing, the list is whole, whatever the field holds.
  const [filtering, setFiltering] = useState(false);
  const listId = useId();
  const popup = useRef<HTMLDivElement>(null);
  const offers = Boolean(props.list?.owners.some((entry) => entry.repositories.length));
  const owners = props.list ? matchingRepositories(props.list, filtering ? value : "") : [];
  const rows = owners.flatMap((entry) => entry.repositories);
  const choosable = choosableNames(owners);
  const shown = open && !disabled && rows.length > 0;
  const current = shown && active !== null && choosable.includes(active) ? active : null;
  const places = new Map(rows.map((entry, index) => [entry.repository, index]));
  const optionId = (repository: string) => `${listId}-${places.get(repository)}`;

  useEffect(() => {
    if (current) popup.current?.querySelector("[aria-selected=true]")?.scrollIntoView?.({ block: "nearest" });
  }, [current]);

  const close = () => { setOpen(false); setActive(null); };
  const show = (first: string | null) => { setFiltering(false); setOpen(true); setActive(first); };
  const choose = (repository: string) => {
    props.onValue(repository);
    close();
  };
  const move = (by: 1 | -1) => {
    if (!shown) {
      // The whole list, from the repository the field already names.
      const all = choosableNames(props.list?.owners ?? []);
      show(all.find((name) => name.toLowerCase() === value.trim().toLowerCase()) ?? all.at(by === 1 ? 0 : -1) ?? null);
      return;
    }
    if (!choosable.length) return;
    const index = current === null ? (by === 1 ? -1 : 0) : choosable.indexOf(current);
    setActive(choosable[(index + by + choosable.length) % choosable.length]!);
  };
  const onKeyDown = (event: KeyboardEvent) => {
    if (!offers || event.nativeEvent.isComposing) return;
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      move(event.key === "ArrowDown" ? 1 : -1);
    } else if (event.key === "Enter") {
      // Without a chosen row, Enter sends what was typed.
      if (current) { event.preventDefault(); choose(current); }
      else close();
    } else if (event.key === "Escape" && shown) {
      event.preventDefault();
      close();
    }
  };

  return <div className="repository-field">
    <input
      ref={field}
      id={props.id}
      value={value}
      placeholder="owner/name"
      autoComplete="off"
      autoCapitalize="none"
      spellCheck={false}
      maxLength={256}
      disabled={disabled}
      {...(offers ? { role: "combobox", "aria-autocomplete": "list", "aria-expanded": shown, "aria-controls": listId, "aria-activedescendant": current ? optionId(current) : undefined } as const : {})}
      aria-invalid={props.invalid ? true : undefined}
      aria-describedby={props.describedBy}
      onChange={(event) => { props.onValue(event.target.value); setFiltering(true); setOpen(true); setActive(null); }}
      onClick={() => { if (offers && !shown) show(null); }}
      onKeyDown={onKeyDown}
      onBlur={close}
    />
    {offers ? <button type="button" className="repository-toggle" tabIndex={-1} disabled={disabled} aria-label="Show the repositories" aria-expanded={shown} aria-controls={listId} onMouseDown={(event) => event.preventDefault()} onClick={() => { if (shown) close(); else show(null); field.current?.focus(); }} /> : null}
    {offers ? <div ref={popup} id={listId} className="repository-options" role="listbox" aria-label="Repositories" hidden={!shown} onMouseDown={(event) => event.preventDefault()}>
      {shown ? owners.map((entry, index) => <div key={entry.owner} role="group" aria-labelledby={`${listId}-owner-${index}`}>
        <p id={`${listId}-owner-${index}`} className="repository-owner" role="presentation">{cleanLine(entry.owner, 100)}</p>
        {entry.repositories.map((row) => <div key={row.repository} id={optionId(row.repository)} role="option" className="repository-option" aria-selected={row.repository === current} aria-disabled={row.projectId !== undefined || undefined} onClick={() => { if (row.projectId === undefined) choose(row.repository); }}>
          <span>{cleanLine(row.repository, 201)}</span>
          <span className="quiet">{row.private ? "Private" : "Public"}{row.projectId === undefined ? "" : " · Already a Project"}</span>
        </div>)}
      </div>) : null}
    </div> : null}
    {filtering && open && offers && value.trim() && !rows.length ? <p className="field-hint" role="status">Not in the list. It can still be added as typed.</p> : null}
  </div>;
}

/** Quiet words under the field on where its list comes from, and what is
    missing in it. */
export function RepositoryChoicesState(props: { choices: RepositoryChoices; onRetry: () => void }) {
  const { list, loading, error } = props.choices;
  const retry = <button type="button" className="link-button" disabled={loading} onClick={props.onRetry}>Try again</button>;
  if (loading && !list) return <p className="field-hint" role="status">Reading which repositories this server can see…</p>;
  if (error) return <p className="field-hint" role="status">The repositories to choose from could not be read, so type the name. {error} {retry}</p>;
  if (!list) return null;
  if (!list.connected) return <p className="field-hint">To choose from a list, connect the GitHub App or an access token on the GitHub page. Until then, type the name.</p>;
  const empty = !list.failures.length && !list.owners.some((entry) => entry.repositories.length);
  return <>
    {empty ? <p className="field-hint" role="status">GitHub shows this server's App and access tokens no repository, so type the name.</p> : null}
    {list.owners.filter((entry) => entry.onlyPublicRepositories).map((entry) => <p key={entry.owner} className="access-notice" role="status">{onlyPublicNotice(cleanLine(entry.owner, 100))}</p>)}
    {list.failures.length ? <div className="field-hint" role="status">
      <p>Some repositories may be missing here; their names can be typed. {retry}</p>
      <ul className="repository-failures">{list.failures.map((failure, index) => <li key={index}>{sourceName(failure)}: {failure.source === "token" && failure.reason === "credentialsInvalid" ? "GitHub does not accept the token, or the server cannot read it." : GITHUB_REASONS[failure.reason] ?? "It could not be read."}</li>)}</ul>
    </div> : null}
    {list.more ? <p className="field-hint">There are more repositories than are listed here; their names can be typed.</p> : null}
  </>;
}

function sourceName(failure: GitHubRepositoryList["failures"][number]): string {
  const owner = failure.owner === undefined ? null : cleanLine(failure.owner, 100);
  if (failure.source === "app") return owner ? `GitHub App on ${owner}` : "GitHub App";
  return owner ? `Access token for ${owner}` : "Access tokens";
}
