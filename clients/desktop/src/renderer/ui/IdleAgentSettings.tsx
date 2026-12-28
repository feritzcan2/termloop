import { useState } from "react";

import { controlErrorMessage } from "../control-error.js";

export type IdleAgent = { id: string; name: string; projectName: string };
export type IdleAgentCloseResult = { closed: number; skipped: number; failures: string[] };

export type IdleAgentActions = {
  find(profileId: string, hours: number): Promise<IdleAgent[]>;
  close(profileId: string, hours: number, sessionIds: string[]): Promise<IdleAgentCloseResult>;
};

const DEFAULT_HOURS = "24";
const MAX_HOURS = 8_760;

export function IdleAgentSettings({ actions, profileId }: { actions: IdleAgentActions; profileId: string }) {
  const [hoursText, setHoursText] = useState(DEFAULT_HOURS);
  const [found, setFound] = useState<{ hours: number; agents: IdleAgent[] }>();
  const [busy, setBusy] = useState<"finding" | "closing">();
  const [notice, setNotice] = useState<string>();
  const [error, setError] = useState<string>();
  const hours = Number(hoursText);
  const valid = Number.isInteger(hours) && hours >= 1 && hours <= MAX_HOURS;

  const run = async (kind: "finding" | "closing", work: () => Promise<void>) => {
    if (busy) return;
    setBusy(kind);
    setNotice(undefined);
    setError(undefined);
    try { await work(); }
    catch (failure) { setError(controlErrorMessage(failure)); }
    finally { setBusy(undefined); }
  };
  const find = () => run("finding", async () => {
    setFound(undefined);
    const agents = await actions.find(profileId, hours);
    if (agents.length) setFound({ hours, agents });
    else setNotice(`No Agents have been unused for ${hourCount(hours)} or more.`);
  });
  const close = () => run("closing", async () => {
    if (!found) return;
    const result = await actions.close(profileId, found.hours, found.agents.map((agent) => agent.id));
    setFound(undefined);
    setNotice(`Closed ${agentCount(result.closed)}.${result.skipped ? ` Left ${agentCount(result.skipped)} open because they changed in the meantime.` : ""}`);
    if (result.failures.length) setError(`Some Agents could not be closed. ${result.failures.join("; ")}`);
  });

  return (
    <>
      <header>
        <h4>Unused Agents</h4>
        <p>Close Agents you have not used for a while, in every project on this computer.</p>
      </header>
      <div className="settings-card">
        <form className="settings-row" onSubmit={(event) => { event.preventDefault(); if (valid) void find(); }}>
          <div>
            <strong>Close unused Agents</strong>
            <small>Agents in a Task always stay open. So do the Steward, Routines, and Agents that are working, waiting on background work, or part of an unfinished workflow.</small>
          </div>
          <div className="idle-agent-controls">
            <label className="conn-field port"><span>Hours unused</span>
              <input type="number" min={1} max={MAX_HOURS} step={1} required value={hoursText} disabled={busy !== undefined}
                onChange={(event) => { setHoursText(event.target.value); setFound(undefined); setNotice(undefined); }} />
            </label>
            <button type="submit" className="secondary-button" disabled={!valid || busy !== undefined}>
              {busy === "finding" ? "Checking…" : "Close unused…"}
            </button>
          </div>
        </form>
        {found ? <div className="settings-row idle-agent-confirm" role="group" aria-label="Confirm closing unused Agents">
          <div>
            <strong>Close {agentCount(found.agents.length)} unused for {hourCount(found.hours)} or more?</strong>
            <ul>{found.agents.map((agent) => <li key={agent.id}>{agent.name} <small>{agent.projectName}</small></li>)}</ul>
          </div>
          <div className="idle-agent-controls">
            <button type="button" className="secondary-button" disabled={busy !== undefined} onClick={() => setFound(undefined)}>Cancel</button>
            <button type="button" className="danger-button" disabled={busy !== undefined} onClick={() => void close()}>
              {busy === "closing" ? "Closing…" : `Close ${agentCount(found.agents.length)}`}
            </button>
          </div>
        </div> : null}
      </div>
      {notice ? <p className="settings-footnote" role="status">{notice}</p> : null}
      {error ? <p className="settings-error" role="alert">{error}</p> : null}
      <p className="settings-footnote">Closed Agents move to Deleted, where you can restore them for 30 days.</p>
    </>
  );
}

function agentCount(count: number): string { return `${count} Agent${count === 1 ? "" : "s"}`; }
function hourCount(hours: number): string { return `${hours} hour${hours === 1 ? "" : "s"}`; }
