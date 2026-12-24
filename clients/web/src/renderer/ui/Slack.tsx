import { useCallback, useId, useRef, useState } from "react";
import { formatTimestamp } from "../model/duration.js";
import { botMention, slackProblem, slackStanding, slackUrl } from "../model/slack-model.js";
import { cleanLine } from "../model/untrusted.js";
import { SLACK_LIMITS, slackKeysProblem, type SlackPort, type SlackStatus } from "../state/slack.js";
import type { TeamsProjectSnapshot } from "../state/teams-snapshot.js";
import { Glyph } from "./icons.js";
import { PageHead, StatePanel } from "./parts.js";
import { usePolled } from "./Requests.js";
import { SlackChannels } from "./SlackChannels.js";

export type SlackAccess = Readonly<{ port: SlackPort | null; admin: boolean; connected: boolean }>;

/** The server's Slack connection and the channels linked to its Projects.
    Everyone reads it; an admin changes it. */
export function SlackView(props: { access: SlackAccess; projects: readonly TeamsProjectSnapshot[] | null }) {
  const { port, admin, connected } = props.access;
  const read = useCallback(() => port!.status(), [port]);
  const { state, show, again } = usePolled(port && connected ? read : null, (status: SlackStatus) => status.state === "connecting", null);
  return <>
    <PageHead crumbs={[{ label: "Integrations" }, { label: "Slack" }]}>
      {port ? <button type="button" className="button" disabled={!connected || state.kind === "loading"} onClick={() => void again()}><Glyph name="again" />Check again</button> : null}
    </PageHead>
    <div className="settings-page">
      <h2 className="visually-hidden">Slack</h2>
      {!port ? <StatePanel title="The Slack connection is not available"><p>This dashboard has no server to ask.</p></StatePanel>
        : state.kind === "loading" ? <p className="quiet settings-loading" aria-busy="true">Asking the server about Slack…</p>
          : state.kind === "failed" ? <p className="access-error" role="alert">{state.message}</p>
            : <SlackState status={state.value} projects={props.projects} port={port} admin={admin} connected={connected} onStatus={show} />}
    </div>
  </>;
}

function SlackState(props: { status: SlackStatus; projects: readonly TeamsProjectSnapshot[] | null; port: SlackPort; admin: boolean; connected: boolean; onStatus: (status: SlackStatus) => void }) {
  const { status, port, admin, connected, onStatus } = props;
  const without = status.state === "notConnected";
  const problem = slackProblem(status);
  return <>
    {without ? <section className="detail-section">
      <h3 className="section-title">Connect Slack</h3>
      {problem ? <p className="access-notice" role="status">{problem.text}</p> : null}
      {admin ? <ConnectSlack status={status} port={port} connected={connected} onStatus={onStatus} />
        : <p className="quiet">Slack is not connected. Only an admin can connect it.</p>}
    </section> : <Connection status={status} port={port} admin={admin} connected={connected} onStatus={onStatus} />}
    {without && !status.links.length ? null : <SlackChannels {...props} />}
  </>;
}

function ConnectSlack(props: { status: SlackStatus; port: SlackPort; connected: boolean; onStatus: (status: SlackStatus) => void }) {
  return <SlackKeys port={props.port} connected={props.connected} onStatus={props.onStatus} guide={{ create: slackUrl(props.status.createAppUrl) }} />;
}

/** Sends both keys to the server. The fields are uncontrolled and emptied the
    moment they are read, so a key stays in no state, address or storage of
    this page. With a guide each field stands at the step that makes its key. */
function SlackKeys(props: { port: SlackPort; connected: boolean; onStatus: (status: SlackStatus) => void; guide?: Readonly<{ create: string | null }> }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const bot = useRef<HTMLInputElement>(null);
  const app = useRef<HTMLInputElement>(null);
  const id = useId();
  const submit = async () => {
    if (busy || !bot.current || !app.current) return;
    const problem = slackKeysProblem(bot.current.value, app.current.value);
    setError(problem);
    if (problem) return;
    const sent = props.port.connect(bot.current.value, app.current.value);
    bot.current.value = "";
    app.current.value = "";
    setBusy(true);
    const result = await sent;
    setBusy(false);
    if (result.ok) props.onStatus(result.value);
    else setError(result.message);
  };
  const field = { type: "password", maxLength: SLACK_LIMITS.key + 1, autoComplete: "off", autoCapitalize: "none", spellCheck: false, disabled: busy, "aria-describedby": `${id}-hint${error ? ` ${id}-error` : ""}` } as const;
  const botField = <>
    <label htmlFor={`${id}-bot`}>Bot token</label>
    <input ref={bot} id={`${id}-bot`} placeholder="xoxb-" {...field} />
  </>;
  const appField = <>
    <label htmlFor={`${id}-app`}>App-level token</label>
    <input ref={app} id={`${id}-app`} placeholder="xapp-" {...field} />
  </>;
  const send = <>
    <p id={`${id}-hint`} className="field-hint">Both are stored only on this server and never shown again.</p>
    {error ? <p id={`${id}-error`} className="access-error" role="alert">{error}</p> : null}
    <div className="access-actions">
      <button type="submit" className="button primary" disabled={!props.connected || busy} aria-busy={busy || undefined}>{busy ? "Checking with Slack…" : "Connect Slack"}</button>
    </div>
  </>;
  const { guide } = props;
  return <form className={`access-form team-form ${guide ? "slack-guide" : "slack-keys"}`} onSubmit={(event) => { event.preventDefault(); void submit(); }}>
    {guide ? <ol className="slack-steps">
      <li>
        <h4>Create the app</h4>
        <p>{guide.create ? <a href={guide.create} target="_blank" rel="noopener noreferrer nofollow">Open Slack's page for a new app</a> : "Open Slack's page for a new app"}, choose your workspace and press <b>Next</b>, then <b>Create</b>. Its settings are filled in; leave them as they are.</p>
      </li>
      <li>
        <h4>Install it and copy the first key</h4>
        <p>In the menu on the left of the app's page open <b>OAuth &amp; Permissions</b>. Press <b>Install to</b> your workspace, then <b>Allow</b>. Back on that page, copy the <b>Bot User OAuth Token</b>.</p>
        <p className="field-hint">If Slack asks you to request approval, an admin of your workspace has to approve the app first.</p>
        {botField}
      </li>
      <li>
        <h4>Create the second key</h4>
        <p>In the same menu open <b>Basic Information</b> and go down to <b>App-Level Tokens</b>. Press <b>Generate Token and Scopes</b>, give it any name, add the scope <code className="setup-command">connections:write</code> and press <b>Generate</b>. Copy the token.</p>
        {appField}
      </li>
      <li>
        <h4>Connect</h4>
        {send}
      </li>
    </ol> : <>
      {botField}
      <p className="field-hint">In Slack: "OAuth &amp; Permissions", Bot User OAuth Token.</p>
      {appField}
      <p className="field-hint">In Slack: "Basic Information", App-Level Tokens.</p>
      {send}
    </>}
  </form>;
}

function Connection(props: { status: SlackStatus; port: SlackPort; admin: boolean; connected: boolean; onStatus: (status: SlackStatus) => void }) {
  const { status, port, admin, connected, onStatus } = props;
  const [open, setOpen] = useState<"replace" | "disconnect" | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const standing = slackStanding(status);
  const problem = slackProblem(status);
  const replacing = open === "replace" || (open === null && problem?.needsKeys === true);
  const replaced = (next: SlackStatus) => { setOpen(null); setError(null); onStatus(next); };
  const disconnect = async () => {
    setBusy(true);
    const result = await port.disconnect();
    setBusy(false);
    setError(result.ok ? null : result.message);
    if (result.ok) onStatus(result.value);
  };
  return <section className="detail-section">
    <h3 className="section-title">Connection</h3>
    <div className="github-token-head">
      <p><strong>{cleanLine(status.workspaceName, 100) || "Slack"}</strong>{status.botName ? <span className="quiet"> as {botMention(status)}</span> : null}</p>
      <span className="status-chip"><span className={`github-dot status-${standing.tone}`} aria-hidden="true" />{standing.label}</span>
    </div>
    {status.connectedAtEpochMs === undefined ? null : <p className="field-hint">Connected since {formatTimestamp(status.connectedAtEpochMs)}</p>}
    {problem ? <p className="access-notice" role="status">{problem.text}</p> : null}
    {admin && status.state === "connected" && !status.links.length ? <p className="access-notice">Next: add a channel to a Project below. Then write {botMention(status)} and your idea in that channel.</p> : null}
    {error ? <p className="access-error" role="alert">{error}</p> : null}
    {!admin ? <p className="field-hint">Only an admin can change the Slack connection.</p> : <>
      {replacing ? <SlackKeys port={port} connected={connected} onStatus={replaced} /> : null}
      {open === "disconnect" ? <p className="field-hint">The server deletes both keys and stops reading Slack. The channels stay linked. The app itself stays in Slack.</p> : null}
      <div className="access-actions">
        {open === "disconnect" ? <>
          <button type="button" className="button danger setup-small" disabled={!connected || busy} aria-busy={busy || undefined} onClick={() => void disconnect()}>{busy ? "Disconnecting…" : "Yes, disconnect"}</button>
          <button type="button" className="button setup-small" disabled={busy} onClick={() => setOpen(null)}>Keep it</button>
        </> : <>
          {problem?.needsKeys ? null : <button type="button" className="button setup-small" disabled={!connected} aria-expanded={replacing} onClick={() => setOpen(replacing ? null : "replace")}>{replacing ? "Back" : "Replace the keys"}</button>}
          <button type="button" className="button setup-small" disabled={!connected} onClick={() => setOpen("disconnect")}>Disconnect</button>
        </>}
      </div>
    </>}
  </section>;
}
