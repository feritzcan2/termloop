import { useEffect, useId, useState } from "react";
import { botMention, channelLabel, choosablePeople, personName } from "../model/slack-model.js";
import { cleanLine } from "../model/untrusted.js";
import { SLACK_LIMITS, type SlackChannels as Channels, type SlackLink, type SlackPeople, type SlackPort, type SlackResult, type SlackStatus } from "../state/slack.js";
import type { TeamsProjectSnapshot } from "../state/teams-snapshot.js";
import { loadedFrom, type Loaded } from "./parts.js";

/** Fewer than this are found by looking. */
const SEARCHED = 10;

type Channel = Channels["channels"][number];
type Controls = Readonly<{ status: SlackStatus; port: SlackPort; connected: boolean; onStatus: (status: SlackStatus) => void }>;

/** Which channels start requests for which Project, and who approves there. */
export function SlackChannels(props: Controls & Readonly<{ projects: readonly TeamsProjectSnapshot[] | null; admin: boolean }>) {
  const { status, admin } = props;
  const known = (props.projects ?? []).map(({ project }) => ({ id: project.id, name: cleanLine(project.name, 120) || "Unnamed Project" }));
  // A Project may be gone, or not read yet; its channels are still linked.
  const others = [...new Set(status.links.map((link) => link.projectId))].filter((id) => !known.some((project) => project.id === id)).map((id) => ({ id, name: props.projects ? "Unknown Project" : "Loading…" }));
  const nameOf = (id: string) => known.find((project) => project.id === id)?.name ?? "another Project";
  // Slack is asked for channels and people, so both need the connection.
  const usable = admin && status.state === "connected";
  const projects = [...known, ...others].filter((project) => usable || status.links.some((link) => link.projectId === project.id));
  return <section className="detail-section">
    <h3 className="section-title">Channels</h3>
    <p>Mentioning {botMention(status)} in a linked channel starts a request for its Project. Everyone in that channel can read what the agent writes about the code.</p>
    {projects.length ? <ul className="slack-projects">
      {projects.map((project) => <ProjectChannels key={project.id} {...props} project={project} nameOf={nameOf} usable={usable} canAdd={usable && known.includes(project)} />)}
    </ul> : <p className="quiet">{!props.projects ? "Loading…" : known.length ? "No channel is linked yet." : "No Project yet"}</p>}
  </section>;
}

function ProjectChannels(props: Controls & Readonly<{ project: Readonly<{ id: string; name: string }>; admin: boolean; usable: boolean; canAdd: boolean; nameOf: (id: string) => string }>) {
  const { project, status } = props;
  const [adding, setAdding] = useState(false);
  const links = status.links.filter((link) => link.projectId === project.id);
  return <li>
    <div className="slack-project-head">
      <h4>{project.name}{links.length || adding ? null : <span className="quiet">No channel</span>}</h4>
      {props.canAdd && !adding && links.length < SLACK_LIMITS.channelsOfProject
        ? <button type="button" className="button setup-small" disabled={!props.connected} aria-label={`Add a channel to ${project.name}`} onClick={() => setAdding(true)}>Add a channel</button> : null}
    </div>
    {links.length ? <ul className="slack-links">{links.map((link) => <LinkedChannel key={link.channelId} {...props} link={link} />)}</ul> : null}
    {adding && props.canAdd ? <AddChannel {...props} onClose={() => setAdding(false)} /> : null}
  </li>;
}

function LinkedChannel(props: Controls & Readonly<{ link: SlackLink; admin: boolean; usable: boolean }>) {
  const { link, port, connected } = props;
  const [open, setOpen] = useState<"approvers" | "remove" | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const channel = channelLabel(link.channelName);
  const removed = !link.botInChannel && props.status.state === "connected";
  const change = async (action: () => Promise<SlackResult<SlackStatus>>) => {
    setBusy(true);
    const result = await action();
    setBusy(false);
    setError(result.ok ? null : result.message);
    if (result.ok) props.onStatus(result.value);
  };
  const joinAgain = () => change(() => port.putLink(link.projectId, link.channelId, link.approvers.map((person) => person.id)));
  return <li>
    <div className="slack-link">
      <div>
        <p>{channel}{link.isPrivate ? <span className="quiet"> private</span> : null}</p>
        <p className="field-hint">{link.approvers.length ? `${link.approvers.map(personName).join(", ")} and admins approve` : "Only admins approve"}</p>
        {removed ? <p className="slack-warning">The bot is not in this channel, so nothing starts here.{link.isPrivate ? " Invite it again in Slack." : ""}</p> : null}
      </div>
      {props.admin && open === null ? <div className="slack-link-tools">
        {props.usable && removed && !link.isPrivate ? <button type="button" className="button setup-small" disabled={!connected || busy} aria-busy={busy || undefined} aria-label={`Join ${channel} again`} onClick={() => void joinAgain()}>{busy ? "Joining…" : "Join again"}</button> : null}
        {props.usable ? <button type="button" className="button setup-small" disabled={!connected || busy} aria-label={`Change who approves in ${channel}`} onClick={() => setOpen("approvers")}>Approvers</button> : null}
        <button type="button" className="button setup-small" disabled={!connected || busy} aria-label={`Remove ${channel}`} onClick={() => setOpen("remove")}>Remove</button>
      </div> : null}
    </div>
    {error ? <p className="access-error" role="alert">{error}</p> : null}
    {open === "remove" ? <>
      <p className="field-hint">After this, mentions in {channel} start nothing and replies there are not read.</p>
      <div className="access-actions">
        <button type="button" className="button danger setup-small" disabled={!connected || busy} aria-busy={busy || undefined} onClick={() => void change(() => port.removeLink(link.channelId))}>{busy ? "Removing…" : "Yes, remove it"}</button>
        <button type="button" className="button setup-small" disabled={busy} onClick={() => setOpen(null)}>Keep it</button>
      </div>
    </> : null}
    {open === "approvers" && props.usable ? <Approvers {...props} projectId={link.projectId} channelId={link.channelId} current={link.approvers} linked onClose={() => setOpen(null)} onSaved={() => setOpen(null)} /> : null}
  </li>;
}

/** Asks Slack, through the server, whenever `key` changes. */
function useAsked<T>(ask: () => Promise<SlackResult<T>>, key: string): Loaded<T> {
  const [answer, setAnswer] = useState<Readonly<{ key: string; loaded: Loaded<T> }> | null>(null);
  useEffect(() => {
    let current = true;
    void ask().then((result) => { if (current) setAnswer({ key, loaded: loadedFrom(result) }); });
    return () => { current = false; };
  }, [key]);
  return answer?.key === key ? answer.loaded : { kind: "loading" };
}

const focus = (element: HTMLElement | null) => element?.focus();

/** First the channel, then who approves there. */
function AddChannel(props: Controls & Readonly<{ project: Readonly<{ id: string; name: string }>; nameOf: (id: string) => string; onClose: () => void }>) {
  const [chosen, setChosen] = useState<Channel | null>(null);
  if (!chosen) return <PickChannel {...props} onChoose={setChosen} />;
  const channel = channelLabel(chosen.name);
  return <div className="slack-form">
    <p ref={focus} tabIndex={-1}><strong>{channel}</strong>{chosen.isPrivate ? <span className="quiet"> private</span> : null}</p>
    {chosen.botInChannel ? null : <p className="field-hint">The bot joins {channel} when you save.</p>}
    <Approvers {...props} projectId={props.project.id} channelId={chosen.id} current={[]} linked={false} onClose={() => setChosen(null)} onSaved={props.onClose} />
  </div>;
}

function PickChannel(props: Controls & Readonly<{ project: Readonly<{ id: string }>; nameOf: (id: string) => string; onChoose: (channel: Channel) => void; onClose: () => void }>) {
  const { project, port } = props;
  const [typed, setTyped] = useState("");
  const [query, setQuery] = useState("");
  const id = useId();
  useEffect(() => {
    const timer = setTimeout(() => setQuery(typed.trim()), 300);
    return () => clearTimeout(timer);
  }, [typed]);
  const answer = useAsked<Channels>(() => port.channels(query), query);
  // The earlier list stays while Slack is asked again.
  const [listed, setListed] = useState<Channels | null>(null);
  if (answer.kind === "ready" && answer.value !== listed) setListed(answer.value);
  const taken = (projectId: string | undefined) => projectId === undefined ? null : projectId === project.id ? "already here" : `linked to ${props.nameOf(projectId)}`;
  return <div className="slack-form access-form">
    <label htmlFor={`${id}-find`}>Channel</label>
    <input id={`${id}-find`} ref={focus} type="search" maxLength={80} placeholder="Find a channel" value={typed} autoComplete="off" aria-describedby={`${id}-hint`} onChange={(event) => setTyped(event.target.value)} />
    {answer.kind === "failed" ? <p className="access-error" role="alert">{answer.message}</p>
      : !listed ? <p className="quiet" aria-busy="true">Asking Slack…</p>
        : listed.channels.length ? <ul className="slack-people slack-channels" aria-label="Channels" aria-busy={answer.kind === "loading" || undefined}>{listed.channels.map((channel) => {
          const facts = [channel.isPrivate ? "private" : null, taken(channel.projectId)].filter(Boolean).join(", ");
          return <li key={channel.id}><button type="button" disabled={channel.projectId !== undefined} onClick={() => props.onChoose(channel)}>{channelLabel(channel.name)}{facts ? <span className="quiet"> {facts}</span> : null}</button></li>;
        })}</ul> : <p className="quiet">{query ? "No channel matches." : "Slack lists no channel."}</p>}
    {listed?.truncated && answer.kind !== "failed" ? <p className="field-hint">There are more channels than are listed here. Type a name to find yours.</p> : null}
    <p id={`${id}-hint`} className="field-hint">A private channel appears here after someone invites the bot to it in Slack.</p>
    <div className="access-actions"><button type="button" className="button setup-small" onClick={props.onClose}>Back</button></div>
  </div>;
}

/** Who may approve in one channel. Saving links the channel, which works even
    while Slack does not say who is in it. */
function Approvers(props: Controls & Readonly<{ projectId: string; channelId: string; current: SlackLink["approvers"]; linked: boolean; onClose: () => void; onSaved: () => void }>) {
  const { port, channelId, current } = props;
  const people = useAsked<SlackPeople>(() => port.people(channelId), channelId);
  const [chosen, setChosen] = useState<ReadonlySet<string>>(() => new Set(current.map((person) => person.id)));
  const [search, setSearch] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const listed = people.kind === "loading" ? [] : choosablePeople(people.kind === "ready" ? people.value.people : [], current);
  const words = search.trim().toLowerCase();
  const shown = listed.filter((person) => personName(person).toLowerCase().includes(words));
  const full = chosen.size >= SLACK_LIMITS.approvers;
  const save = async () => {
    setBusy(true);
    setError(null);
    const result = await port.putLink(props.projectId, channelId, [...chosen]);
    setBusy(false);
    if (!result.ok) { setError(result.message); return; }
    props.onStatus(result.value);
    props.onSaved();
  };
  const toggle = (id: string, on: boolean) => setChosen((known) => { const next = new Set(known); if (on) next.add(id); else next.delete(id); return next; });
  return <div className="slack-approvers">
    <fieldset className="setup-fieldset" disabled={busy}>
      <legend>Who may approve</legend>
      <p className="field-hint">{full ? `At most ${SLACK_LIMITS.approvers} people.` : "Admins of this server always may."}</p>
      {people.kind === "loading" ? <p className="quiet" aria-busy="true">Asking Slack who is in the channel…</p> : null}
      {people.kind === "failed" ? <p className="access-error" role="alert">{people.message}</p> : null}
      {people.kind === "failed" && !props.linked ? <p className="field-hint">You can link the channel now and choose approvers later.</p> : null}
      {listed.length >= SEARCHED ? <input type="search" className="setup-select" aria-label="Find a person" placeholder="Find a person" value={search} onChange={(event) => setSearch(event.target.value)} /> : null}
      {shown.length ? <ul className="slack-people">{shown.map((person) => <li key={person.id}><label className="setup-option">
        <input type="checkbox" checked={chosen.has(person.id)} disabled={full && !chosen.has(person.id)} onChange={(event) => toggle(person.id, event.target.checked)} />
        <span>{personName(person)}</span>
      </label></li>)}</ul> : people.kind === "ready" ? <p className="quiet">{listed.length ? "Nobody matches" : "Nobody else is in this channel."}</p> : null}
      {people.kind === "ready" && people.value.truncated ? <p className="field-hint">Slack has more people in this channel than are listed here.</p> : null}
    </fieldset>
    {error ? <p className="access-error" role="alert">{error}</p> : null}
    <div className="access-actions">
      <button type="button" className="button primary setup-small" disabled={!props.connected || busy || people.kind === "loading"} aria-busy={busy || undefined} onClick={() => void save()}>{busy ? "Saving…" : "Save"}</button>
      <button type="button" className="button setup-small" disabled={busy} onClick={props.onClose}>Back</button>
    </div>
  </div>;
}
