import type { ReactNode } from "react";
import { routeHref } from "../state/route.js";
import type { SetupAgent, SetupCheck } from "../state/server-readiness.js";

/** One readiness check of the server, with what to run there when it is
    not met. `fix` says something else instead, or nothing when null. */
export function CheckRow(props: { check: SetupCheck; fix?: ReactNode; action?: ReactNode; children?: ReactNode }) {
  const { check, fix } = props;
  const tone = check.ok === true ? "passed" : check.ok === false ? "blocked" : "waiting";
  return <li className={`setup-check setup-check-${tone}`}>
    <span className={`setup-dot status-${tone}`} aria-hidden="true" />
    <div>
      <p><strong>{check.title}</strong>: {check.detail}<span className="visually-hidden">{check.ok === true ? " Ready." : check.ok === false ? " Not ready." : " Unknown."}</span></p>
      {fix !== undefined ? fix : check.next ? <p className="field-hint">On the server: <code className="setup-command">{check.next}</code></p> : null}
      {props.children}
    </div>
    {props.action}
  </li>;
}

export const RuntimesLink = () => <a href={routeHref({ view: "teamRuntimes" })}>Runtimes page</a>;

/** An agent program where it cannot be set up: leads an admin to the page
    where it can. */
export function AgentCheckRow(props: { agent: SetupAgent }) {
  const { check, setup } = props.agent;
  return <CheckRow check={check} fix={check.next && setup?.action
    ? <p className="field-hint">{setup.action === "install" ? "Install it" : "Sign it in"} on the <RuntimesLink />.</p>
    : undefined} />;
}
