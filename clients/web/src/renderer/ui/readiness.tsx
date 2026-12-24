import type { ReactNode } from "react";
import type { SetupCheck } from "../state/server-readiness.js";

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
