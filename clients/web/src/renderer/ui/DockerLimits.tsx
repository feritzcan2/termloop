import { useEffect, useId, useRef, useState } from "react";
import type { ContainerEngineLimitsDto } from "@termloop/contract/current";
import { limitDraft, limitMax, LIMITS, readLimits, type LimitDraft } from "../model/docker-limits.js";
import type { DockerPort } from "../state/docker.js";

/** What every job may use, and changing it. One setting for all Projects. */
export function DockerLimits(props: { limits: ContainerEngineLimitsDto; port: DockerPort; connected: boolean; editing: boolean; onEditing: (editing: boolean) => void; onChanged: () => Promise<void> }) {
  const { limits, editing, onEditing } = props;
  const change = useRef<HTMLButtonElement>(null);
  const edited = useRef(false);
  // Back to where it began, not to the top of the page.
  useEffect(() => { if (edited.current && !editing) change.current?.focus(); edited.current = editing; }, [editing]);
  return <section aria-labelledby="docker-limits">
    <header className="group-head">
      <h3 id="docker-limits">Limits for every Project's jobs</h3>
      {editing ? null : <button ref={change} type="button" className="button setup-small" disabled={!props.connected} aria-label="Change the limits" onClick={() => onEditing(true)}>Change</button>}
    </header>
    {editing ? <LimitsForm {...props} onClose={() => onEditing(false)} />
      : <dl className="docker-limits">{LIMITS.map(({ key, label, words }) => <div key={key}><dt>{label}</dt><dd>{words(limits.current[key])}</dd></div>)}</dl>}
  </section>;
}

function LimitsForm(props: { limits: ContainerEngineLimitsDto; port: DockerPort; connected: boolean; onClose: () => void; onChanged: () => Promise<void> }) {
  const { port, connected } = props;
  // What is being changed does not move under the hand.
  const [limits] = useState(props.limits);
  const [draft, setDraft] = useState<LimitDraft>(() => limitDraft(limits.current));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<Readonly<{ key: string | null; message: string }> | null>(null);
  const form = useRef<HTMLFormElement>(null);
  const id = useId();
  useEffect(() => { form.current?.scrollIntoView?.({ block: "nearest" }); form.current?.querySelector("input")?.focus(); }, []);
  const save = async () => {
    if (busy || !connected) return;
    const read = readLimits(draft, limits);
    if (!read.ok) {
      setError(read);
      form.current?.querySelector<HTMLElement>(`[name=${read.key}]`)?.focus();
      return;
    }
    setBusy(true);
    setError(null);
    const result = await port.setLimits(read.value);
    if (result.ok) await props.onChanged();
    setBusy(false);
    if (result.ok) props.onClose();
    else setError({ key: null, message: result.message });
  };
  return <form ref={form} className="access-form docker-limits-form" noValidate onSubmit={(event) => { event.preventDefault(); void save(); }}
    onKeyDown={(event) => { if (event.key === "Escape" && !busy) { event.preventDefault(); props.onClose(); } }}>
    {LIMITS.map((limit) => {
      const { key, label, words, unit } = limit;
      const wrong = error?.key === key;
      const field = `${id}-${key}`;
      return <div key={key}>
        <label htmlFor={field}>{label}{unit ? <span className="quiet"> ({unit})</span> : null}</label>
        <input id={field} name={key} inputMode="decimal" autoComplete="off" value={draft[key]} disabled={busy} aria-invalid={wrong || undefined} aria-describedby={`${field}-max${wrong ? ` ${id}-error` : ""}`} onChange={(event) => setDraft({ ...draft, [key]: event.target.value })} />
        <span id={`${field}-max`} className="field-hint">up to {words(limitMax(limit, limits))}</span>
      </div>;
    })}
    {error ? <p id={`${id}-error`} className="access-error" role="alert">{error.message}</p> : null}
    <div className="access-actions">
      <button type="submit" className="button primary" disabled={busy || !connected} aria-busy={busy || undefined}>{busy ? "Saving…" : "Save"}</button>
      <button type="button" className="button" disabled={busy} onClick={props.onClose}>Cancel</button>
    </div>
  </form>;
}
