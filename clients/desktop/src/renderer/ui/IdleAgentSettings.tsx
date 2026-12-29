import { useState } from "react";

import { controlErrorMessage } from "../control-error.js";
import { agentActivityAge } from "../session-presentation.js";
import { Icon } from "./Icon.js";

export type IdleAgent = { id: string; name: string; projectName: string; lastActivityAtEpochMs: number };
export type IdleAgentCloseResult = { closed: number; skipped: number; failures: string[] };

export type IdleAgentActions = {
  find(profileId: string, hours: number): Promise<IdleAgent[]>;
  close(profileId: string, hours: number, sessionIds: string[]): Promise<IdleAgentCloseResult>;
};

const DEFAULT_HOURS = "24";
const MAX_HOURS = 8_760;

export function IdleAgentSettings({ actions, profileId }: { actions: IdleAgentActions; profileId: string }) {
  const [hoursText, setHoursText] = useState(DEFAULT_HOURS);
  const [found, setFound] = useState<{ hours: number; atEpochMs: number; agents: IdleAgent[] }>();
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
    if (agents.length) setFound({ hours, atEpochMs: Date.now(), agents });
    else setNotice(`No Agents have been unused for ${hourCount(hours)} or more.`);
  });
  /// Keeps an Agent open by taking it off the list that is about to be closed.
  const keep = (id: string, button: HTMLButtonElement) => {
    if (!found) return;
    const agents = found.agents.filter((agent) => agent.id !== id);
    if (!agents.length) {
      setFound(undefined);
      setNotice("Every Agent stays open.");
      return;
    }
    // Focus would be lost with the row, so it moves to a neighbour first.
    const buttons = [...(button.closest(".idle-agent-list")?.querySelectorAll<HTMLButtonElement>("button") ?? [])];
    const index = buttons.indexOf(button);
    (buttons[index + 1] ?? buttons[index - 1])?.focus();
    setFound({ ...found, agents });
  };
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
        {found ? <div className="idle-agent-confirm" role="group" aria-label="Confirm closing unused Agents">
          <div className="idle-agent-confirm-heading">
            <strong>Unused for {hourCount(found.hours)} or more</strong>
            <small>Remove an Agent from the list to keep it open.</small>
          </div>
          <div className="idle-agent-list">
            {agentsByProject(found.agents).map(([projectName, agents]) => <section key={projectName} aria-label={projectName}>
              <h5>{projectName}<span>{agents.length}</span></h5>
              <ul>{agents.map((agent) => <li key={agent.id}>
                <button type="button" aria-label={`Keep ${agent.name} open`} title="Keep open" disabled={busy !== undefined}
                  onClick={(event) => keep(agent.id, event.currentTarget)}><Icon name="close" /></button>
                <span title={agent.name}>{agent.name}</span>
                <time title="Time since last use">{agentActivityAge(agent.lastActivityAtEpochMs, found.atEpochMs)}</time>
              </li>)}</ul>
            </section>)}
          </div>
          <div className="idle-agent-confirm-actions">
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

/// Longest unused first within each project; projects by name.
function agentsByProject(agents: readonly IdleAgent[]): [string, IdleAgent[]][] {
  const groups = new Map<string, IdleAgent[]>();
  for (const agent of [...agents].sort((a, b) => a.lastActivityAtEpochMs - b.lastActivityAtEpochMs)) {
    groups.set(agent.projectName, [...(groups.get(agent.projectName) ?? []), agent]);
  }
  return [...groups].sort(([a], [b]) => a.localeCompare(b));
}

function agentCount(count: number): string { return `${count} Agent${count === 1 ? "" : "s"}`; }
function hourCount(hours: number): string { return `${hours} hour${hours === 1 ? "" : "s"}`; }
