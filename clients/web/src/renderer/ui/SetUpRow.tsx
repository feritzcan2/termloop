import { useState, type ReactNode } from "react";
import { agentReady, type SetupAgent } from "../state/server-readiness.js";
import { ProgramRow, type AgentSetupControls } from "./AgentSetup.js";
import { StatusIcon } from "./icons.js";

/** One thing the server needs: a check and a word once it is there, and what
    to do about it while it is not. `open` is the one to do now. */
export function SetUpRow(props: { title: string; state?: ReactNode; ready?: boolean; open?: boolean; /** Not there, but the others go on without it. */ waits?: boolean; action?: ReactNode; children?: ReactNode }) {
  const { ready, open, waits } = props;
  return <li className={`set-up-row${ready ? " ready" : open || waits ? " open" : ""}`} tabIndex={-1} data-open={open || undefined}>
    <StatusIcon tone={ready ? "passed" : open || waits ? "waiting" : "notReached"} />
    <strong className="set-up-title">{props.title}</strong>
    {props.state ? <p className="set-up-state">{props.state}</p> : null}
    {props.action}
    {props.children ? <div className="set-up-body">{props.children}</div> : null}
  </li>;
}

/** What to run on the server when nothing here helps. */
export function LastResort(props: { children: ReactNode }) {
  return <details><summary>On the server instead</summary><p className="setup-command">{props.children}</p></details>;
}

const NO_AGENT = "termloopctl agent install --agent claude, then termloopctl agent login --agent claude";

/** One usable agent program is enough, so one is shown at a time. `controls`
    is null where it cannot be set up. */
export function AgentRow(props: { agents: readonly SetupAgent[] | null; controls: AgentSetupControls | null }) {
  const { agents, controls } = props;
  const [chosen, setChosen] = useState<string | null>(null);
  if (!agents) return <SetUpRow title="Claude Code" state="Checking…" />;
  const ready = agents.find(agentReady);
  if (ready) return <SetUpRow ready title={ready.label} state={ready.check.ok ? "Signed in" : "Installed"} />;
  const agent = agents.find((entry) => entry.setup?.operation) ?? agents.find((entry) => entry.agentId === chosen) ?? agents.find((entry) => entry.setup?.action === "signIn") ?? agents[0];
  if (!agent) return <SetUpRow open title="Agent program" state="This server offers none."><LastResort>{NO_AGENT}</LastResort></SetUpRow>;
  const other = agents.find((entry) => entry !== agent);
  const swap = other ? <button type="button" className="link-button" onClick={() => setChosen(other.agentId)}>Use {other.label} instead</button> : null;
  const command = agent.check.next ? <LastResort>{agent.check.next}</LastResort> : null;
  if (!controls || !agent.setup) return <SetUpRow open title={agent.label} state={agent.check.detail}>{swap}{command}</SetUpRow>;
  const { action, program } = agent.setup;
  return <ProgramRow key={`${agent.agentId}:${program.accountId}`} agent={agent} setup={agent.setup} controls={controls} row={({ button, progress, working, failed }) =>
    <SetUpRow open title={agent.label} state={working ? null : agent.check.detail} action={button}>
      {progress}
      {working ? null : swap}
      {failed || (!action && !working) ? command : null}
    </SetUpRow>} />;
}
