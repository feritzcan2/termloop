import { useEffect, useId, useRef, useState } from "react";
import type { DeveloperDto, DeveloperListResult } from "@termloop/contract/current";
import { contactWords } from "../model/developer-message.js";
import { loginKey, openWords } from "../model/developer-model.js";
import { formatAgo, formatTimestamp } from "../model/duration.js";
import { cleanLine } from "../model/untrusted.js";
import type { DevelopersPort } from "../state/developers.js";
import { routeHref } from "../state/route.js";
import { newDevelopers } from "../state/seen-developers.js";
import type { TeamsProjectSnapshot } from "../state/teams-snapshot.js";
import { DeveloperContactForm, type SetContact } from "./DeveloperContact.js";
import { PageHead, StatePanel } from "./parts.js";

/** Present only for a session the server reported as full scope. */
export type DeveloperControls = Readonly<{ port: DevelopersPort; connected: boolean }>;

/** Fewer than this are found by looking. */
const SEARCHED = 10;

export function developersHref(projectId: string): string {
  return routeHref({ view: "developers", projectId });
}

/** Said where a Project would otherwise look broken. */
export function EveryoneOff(props: { projectId: string }) {
  return <p className="everyone-off">Every developer is off, so agents do not work on their pull requests. <a href={developersHref(props.projectId)}>Developers</a></p>;
}

/** Whose pull requests agents work on in one Project. Everyone sees it; `edit`
    lets an admin choose. */
export function DevelopersView(props: { project: TeamsProjectSnapshot; /** The server refused the list. */ unread: boolean; edit: DeveloperControls | null; now: number }) {
  const { project, developers: list } = props.project;
  return <>
    <PageHead crumbs={[{ label: "Developers" }]} />
    <h2 className="visually-hidden">Developers</h2>
    {props.unread ? <div className="page-body"><StatePanel title="The developers could not be read" /></div>
      : !list || !list.onlyEnabled && !list.developers.length ? <div className="page-body"><StatePanel title="Works for everyone's pull requests" /></div>
        : <div className="developers">
          {!list.onlyEnabled ? <p className="developers-how">Agents work on everyone's pull requests.</p> : <p className="developers-how">Developers are added when they open a pull request and start off; turning one on starts their open pull requests. Turning one off lets running work finish.</p>}
          {list.developers.length ? <DeveloperList key={project.id} list={list} edit={props.edit} now={props.now} />
            : <StatePanel title="Nobody has opened a pull request yet" />}
        </div>}
  </>;
}

/** What was asked for one developer. A list read before the server took it may
    still arrive, so one that disagrees is passed over once. */
type Sent = Readonly<{ enabled: boolean; stage: "sending" | "saved" | "passedOver" }>;

function DeveloperList(props: { list: DeveloperListResult; edit: DeveloperControls | null; now: number }) {
  const { edit } = props;
  const { projectId, developers, onlyEnabled } = props.list;
  const [search, setSearch] = useState("");
  /** Those the badge in the menu counted when the page was opened. */
  const [added] = useState(() => edit ? newDevelopers(props.list) : new Set<string>());
  /** Where nothing hovers, contacts are changed only while this is on. */
  const [contacts, setContacts] = useState(false);
  const [sent, setSent] = useState<ReadonlyMap<string, Sent>>(new Map());
  const [errors, setErrors] = useState<ReadonlyMap<string, string>>(new Map());
  // Everyone keeps the place they had when the page was opened.
  const byKey = new Map(developers.map((developer) => [loginKey(developer.login), developer]));
  const [order, setOrder] = useState<ReadonlySet<string>>(() => new Set(byKey.keys()));
  if ([...byKey.keys()].some((key) => !order.has(key))) setOrder(new Set([...order, ...byKey.keys()]));

  const latest = useRef(byKey);
  latest.current = byKey;
  const listedAs = (key: string) => latest.current.get(key)?.enabled;
  useEffect(() => setSent((known) => known.size ? new Map([...known].flatMap(([key, value]): [string, Sent][] =>
    value.stage === "sending" ? [[key, value]]
      : value.stage === "passedOver" || listedAs(key) === value.enabled ? [] : [[key, { ...value, stage: "passedOver" }]])) : known), [developers]);

  const change = (login: string, enabled: boolean) => {
    const key = loginKey(login);
    if (!edit?.connected || sent.get(key)?.stage === "sending") return;
    const put = (value: Sent | null) => setSent((known) => { const next = new Map(known); if (value) next.set(key, value); else next.delete(key); return next; });
    const tell = (message: string | null) => setErrors((known) => { const next = new Map(known); if (message) next.set(key, message); else next.delete(key); return next; });
    put({ enabled, stage: "sending" });
    tell(null);
    void edit.port.setEnabled(projectId, login, enabled).then((result) => {
      put(result.ok && listedAs(key) !== enabled ? { enabled, stage: "saved" } : null);
      if (!result.ok) tell(result.message);
    });
  };

  const words = search.trim().toLowerCase();
  const shown = [...order].flatMap((key) => key.includes(words) ? byKey.get(key) ?? [] : []);
  return <>
    {developers.length >= SEARCHED ? <input
      type="search" className="setup-select developers-search" aria-label="Find a developer" placeholder="Find a developer" value={search}
      onChange={(event) => setSearch(event.target.value)}
      onKeyDown={(event) => { if (event.key === "Escape" && search) { event.preventDefault(); setSearch(""); } }}
    /> : null}
    {edit ? <button type="button" className="link-button developers-contacts" onClick={() => setContacts(!contacts)}>{contacts ? "Done" : "Edit contacts"}</button> : null}
    {shown.length ? <ul className={`rows developer-rows${contacts ? " contacts" : ""}`} aria-label="Developers">
      {shown.map((developer) => {
        const key = loginKey(developer.login);
        const wanted = sent.get(key);
        return <DeveloperRow
          key={key} developer={{ ...developer, enabled: wanted?.enabled ?? developer.enabled }} busy={wanted?.stage === "sending"} error={errors.get(key) ?? null}
          isNew={added.has(key)} connected={edit?.connected ?? false} onSwitch={edit && onlyEnabled ? (enabled) => change(developer.login, enabled) : null} chosen={onlyEnabled} now={props.now}
          onContact={edit && !developer.bot ? (service, name) => edit.port.setContact(projectId, developer.login, service, name).then((result) => result.ok ? null : result.message) : null}
        />;
      })}
    </ul> : <p className="group-empty" role="status">No developer matches</p>}
  </>;
}

function DeveloperRow(props: { developer: DeveloperDto; busy: boolean; error: string | null; isNew: boolean; connected: boolean; /** Null for someone who may only look. */ onSwitch: ((enabled: boolean) => void) | null; /** False while agents work for everybody: then nobody is on or off. */ chosen: boolean; /** Null for someone who may only look. */ onContact: SetContact | null; now: number }) {
  const { developer, onSwitch } = props;
  const { enabled, lastPullRequestAtEpochMs: last } = developer;
  const id = useId();
  const [editing, setEditing] = useState(false);
  const contacts = developer.contacts ?? [];
  const contact = contactWords(contacts);
  const word = enabled ? "On" : "Off";
  return <li>
    <div className="row developer-row">
      <span className="developer-who"><span className="developer-login"><span id={id}>{cleanLine(developer.login, 256)}</span>{developer.bot ? <span className="quiet"> bot</span> : null}{props.isNew ? <span className="developer-new"> New</span> : null}</span>
        {contact || props.onContact ? <span className="developer-known">{contact ? <span className="quiet">{contact}</span> : null}{props.onContact ? <button type="button" className="link-button developer-set" aria-expanded={editing} aria-label={`${contact ? "Change" : "Add"} the contact of ${cleanLine(developer.login, 256)}`} onClick={() => setEditing(!editing)}>{contact ? "Change" : "Add contact"}</button> : null}</span> : null}
      </span>
      <span className="row-fact" id={`${id}-open`}>{openWords(developer, onSwitch !== null && !enabled)}</span>
      <span className="row-fact developer-last">{last === undefined ? null : <>Last opened <time dateTime={new Date(last).toISOString()} title={formatTimestamp(last)}>{formatAgo(last, props.now)}</time></>}</span>
      {onSwitch ? <button
        type="button" role="switch" className="switch" aria-checked={enabled} aria-labelledby={id} aria-describedby={`${id}-open${props.error ? ` ${id}-error` : ""}`}
        aria-busy={props.busy || undefined} disabled={!props.connected} onClick={() => onSwitch(!enabled)}
      ><span className="switch-track" aria-hidden="true" /><span aria-hidden="true">{word}</span></button> : !props.chosen ? <span /> : <span className={enabled ? undefined : "quiet"}>{word}</span>}
    </div>
    {editing && props.onContact ? <DeveloperContactForm login={cleanLine(developer.login, 256)} contacts={contacts} connected={props.connected} onSet={props.onContact} onClose={() => setEditing(false)} /> : null}
    {props.error ? <p id={`${id}-error`} className="access-error developer-error" role="alert">{props.error}</p> : null}
  </li>;
}
