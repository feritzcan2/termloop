import { useState } from "react";
import type { AccessRole } from "../access/access-protocol.js";
import { cleanLine } from "../model/untrusted.js";
import type { UnavailablePart } from "../state/teams-snapshot.js";
import { Glyph } from "./icons.js";

/** Who is signed in on this browser, for a daemon-fed dashboard. */
export type AccountInfo = Readonly<{
  /** The display name typed when pairing (kept in this browser only). */
  name: string;
  /** From the scope the server reported at sign-in; null until then. */
  role: AccessRole | null;
  onSignOut: () => void;
}>;

const ROLE_LABELS: Record<AccessRole, string> = { viewer: "Viewer", admin: "Admin" };

export function AccountPanel(props: { account: AccountInfo }) {
  const { account } = props;
  const [confirming, setConfirming] = useState(false);
  const name = cleanLine(account.name, 80) || "This browser";
  return <div className="account">
    <div className="account-who">
      <Glyph name="person" />
      <span className="account-name" title={name}><span className="visually-hidden">Signed in as </span>{name}</span>
      {account.role ? <span className={`role-chip role-${account.role}`} title={account.role === "viewer" ? "Can view, cannot change anything" : "This device has full access on the server"}>{ROLE_LABELS[account.role]}</span> : null}
    </div>
    {confirming
      ? <div className="sign-out-confirm" role="group" aria-labelledby="sign-out-explainer">
        <p id="sign-out-explainer">Removes this browser's key and device id. The server keeps this device until its owner revokes it there.</p>
        <div className="sign-out-actions">
          <button type="button" className="button danger" onClick={account.onSignOut}>Sign out</button>
          <button type="button" className="button" onClick={() => setConfirming(false)} autoFocus>Cancel</button>
        </div>
      </div>
      : <button type="button" className="appearance-toggle" onClick={() => setConfirming(true)}
        title="Removes this browser's key. It does not revoke the device on the server.">
        <Glyph name="signOut" />Sign out on this browser
      </button>}
  </div>;
}

const PART_LABELS: Record<string, string> = {
  "playbook.get": "Playbooks",
  "playbook.runtime": "Playbook progress",
  "task.list": "changes",
  "taskSource.list": "pull request sources",
  "taskSource.candidateList": "pull request details",
};

/** Says which parts the server would not let this browser read, so an empty
    column reads as "not available" rather than "nothing there". */
export function UnavailableNotice(props: { parts: readonly UnavailablePart[] | undefined }) {
  const labels = [...new Set((props.parts ?? []).map((part) => PART_LABELS[part.method] ?? part.method))];
  if (!labels.length) return null;
  return <div className="limited-banner" role="status">
    This browser's access can't read {labels.join(", ")}, so {labels.length === 1 ? "it shows" : "they show"} as empty. Everything else is current.
  </div>;
}
