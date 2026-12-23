import { useState } from "react";
import { roleOfScope, type AccessRole } from "../access/access-protocol.js";
import { cleanLine } from "../model/untrusted.js";
import type { IdentityState } from "../state/decision.js";
import type { UnavailablePart } from "../state/teams-snapshot.js";
import { Glyph } from "./icons.js";

/** This browser's sign-in, for a daemon-fed dashboard. Who it is comes from
    the server (`ProjectionState.identity`), never from anything typed here. */
export type AccountInfo = Readonly<{
  /** From the scope the server reported at sign-in; null until then. */
  role: AccessRole | null;
  onSignOut?: () => void;
}>;

const ROLE_LABELS: Record<AccessRole, string> = { viewer: "Viewer", admin: "Admin" };

/** What the account block says about who is signed in. The device name is
    the one the server's owner gave the pairing code: untrusted, one line. */
export function accountDisplay(identity: IdentityState, signInRole: AccessRole | null): Readonly<{ name: string; role: AccessRole | null; note: string | null }> {
  switch (identity.kind) {
    case "pending":
      return { name: "Signing in…", role: signInRole, note: null };
    case "unreported":
      return { name: "This browser", role: signInRole, note: "This server does not report the name it lists this device under." };
    case "reported": {
      const role = roleOfScope(identity.identity.scope);
      if (identity.identity.origin === "local") return { name: "This server's own connection", role, note: null };
      const name = cleanLine(identity.identity.device?.deviceName ?? "", 80) || "an unnamed device";
      return { name, role, note: null };
    }
  }
}

export function AccountPanel(props: { account: AccountInfo; identity: IdentityState }) {
  const { account } = props;
  const [confirming, setConfirming] = useState(false);
  const shown = accountDisplay(props.identity, account.role);
  return <div className="account">
    <div className="account-who">
      <Glyph name="person" />
      <span className="account-name" title={shown.name}><span className="account-label">Signed in as </span>{shown.name}</span>
      {shown.role ? <span className={`role-chip role-${shown.role}`} title={shown.role === "viewer" ? "Can view, cannot change anything" : "This device has full access on the server"}><span className="visually-hidden">, </span>{ROLE_LABELS[shown.role]}</span> : null}
    </div>
    {shown.note ? <p className="account-note">{shown.note}</p> : null}
    {!account.onSignOut ? null : confirming
      ? <div className="sign-out-confirm" role="group" aria-labelledby="sign-out-explainer">
        <p id="sign-out-explainer">Removes this browser's key and device id. The server keeps this device until its owner revokes it there.</p>
        <div className="sign-out-actions">
          <button type="button" className="button danger" onClick={account.onSignOut}>Sign out</button>
          <button type="button" className="button" onClick={() => setConfirming(false)} autoFocus>Cancel</button>
        </div>
      </div>
      : <button type="button" className="menu-item" onClick={() => setConfirming(true)}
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
  "developer.list": "developers",
  "session.list": "terminals",
  "teamAgent.list": "Team agents",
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
