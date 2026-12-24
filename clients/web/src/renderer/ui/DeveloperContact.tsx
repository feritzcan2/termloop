import { useId, useState } from "react";
import type { DeveloperContactDto } from "@termloop/contract/current";
import { serviceName } from "../model/flow-tools.js";

/** Sets or clears who a developer is in one service. Resolves to what went
    wrong, or null. */
export type SetContact = (service: string, name: string | null) => Promise<string | null>;

export function DeveloperContactForm(props: { login: string; contacts: readonly DeveloperContactDto[]; connected: boolean; onSet: SetContact; onClose: () => void }) {
  const { contacts, connected } = props;
  const id = useId();
  const [service, setService] = useState(contacts[0]?.service ?? "Slack");
  const [name, setName] = useState(contacts[0]?.name ?? "");
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const known = contacts.find((contact) => serviceName(contact.service).toLowerCase() === serviceName(service.trim()).toLowerCase());
  const send = (value: string | null) => {
    setBusy(true);
    setProblem(null);
    void props.onSet(known?.service ?? service.trim(), value).then((failed) => {
      setBusy(false);
      if (failed) setProblem(failed);
      else props.onClose();
    });
  };
  return <form
    className="developer-contact" aria-label={`Contact of ${props.login}`}
    onSubmit={(event) => { event.preventDefault(); send(name.trim()); }}
    onKeyDown={(event) => { if (event.key === "Escape") { event.preventDefault(); props.onClose(); } }}
  >
    <label htmlFor={`${id}-service`}>Service</label>
    <input id={`${id}-service`} className="setup-select" value={service} maxLength={80} required onChange={(event) => setService(event.target.value)} />
    <label htmlFor={`${id}-name`}>Name there</label>
    <input id={`${id}-name`} className="setup-select" value={name} maxLength={120} required autoFocus onChange={(event) => setName(event.target.value)} />
    <span className="developer-contact-acts">
      <button type="submit" className="button small" disabled={busy || !connected || !service.trim() || !name.trim()}>Save</button>
      {known ? <button type="button" className="button quiet small" disabled={busy || !connected} onClick={() => send(null)}>Remove</button> : null}
      <button type="button" className="button quiet small" onClick={props.onClose}>Cancel</button>
    </span>
    {problem ? <p className="access-error" role="alert">{problem}</p> : null}
  </form>;
}
