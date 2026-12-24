import { useEffect, useId, useRef, useState, type ReactNode, type RefObject } from "react";
import type { PackageRegistryKind, PackageRegistryStatusDto } from "@termloop/contract/current";
import type { EnvironmentRegistry } from "../model/environment-state.js";
import { asksUserName, refusalWords, tokenAdvice } from "../model/package-registry.js";
import { REGISTRY_PASSWORD_LIMIT, REGISTRY_USER_NAME_LIMIT, type PackageRegistryPort } from "../state/package-registries.js";

/** Sends the password of one registry. Its field is uncontrolled and emptied
    the moment it is read, so the password stays in no state, address or
    storage of this page. */
export function RegistryPasswordForm(props: { host: string; kind: PackageRegistryKind | undefined; /** The server has one, which this replaces. */ stored: boolean; /** The registry refused the one there is. */ rejected: boolean; port: PackageRegistryPort; connected: boolean; onStored: (status: PackageRegistryStatusDto) => void }) {
  const { host, port } = props;
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [refused, setRefused] = useState(props.rejected);
  const replaces = useRef(props.stored);
  const field = useRef<HTMLInputElement>(null);
  const user = useRef<HTMLInputElement>(null);
  const id = useId();
  useEffect(() => field.current?.focus(), []);
  const submit = async () => {
    const input = field.current;
    if (busy || !props.connected || !input) return;
    const password = input.value.trim();
    input.value = "";
    if (!password || password.length > REGISTRY_PASSWORD_LIMIT) { setError(password ? "This is too long for a token or password." : "Enter the token or password."); return; }
    const userName = user.current?.value.trim();
    setBusy(true);
    setError(null);
    const result = await port[replaces.current ? "replace" : "give"]({ host, ...(userName ? { userName } : {}), password });
    setBusy(false);
    if (result.ok && result.value.accepted) { props.onStored(result.value.status); return; }
    if (result.ok) {
      // Another admin may have added or removed one since.
      replaces.current = result.value.status.registries.some((registry) => registry.host === host);
      if (result.value.refusal === "rejected") setRefused(true);
    }
    setError(result.ok ? refusalWords(result.value.refusal, host) : result.message);
    field.current?.focus();
  };
  const advice = tokenAdvice(host);
  return <form className="access-form team-form" onSubmit={(event) => { event.preventDefault(); void submit(); }}>
    <label htmlFor={`${id}-password`}>Token or password</label>
    <input ref={field} id={`${id}-password`} type="password" autoComplete="off" autoCapitalize="none" spellCheck={false} readOnly={busy} aria-invalid={error ? true : undefined} aria-describedby={`${id}-advice${error ? ` ${id}-error` : ""}`} />
    <p id={`${id}-advice`} className="field-hint">{advice.before}{advice.link ? <a href={advice.link.href} target="_blank" rel="noopener noreferrer">{advice.link.label}</a> : null}{advice.after}</p>
    {asksUserName(host, props.kind, refused) ? <>
      <label htmlFor={`${id}-user`}>User name (if needed)</label>
      <input ref={user} id={`${id}-user`} type="text" maxLength={REGISTRY_USER_NAME_LIMIT} autoComplete="off" autoCapitalize="none" spellCheck={false} readOnly={busy} />
    </> : null}
    {error ? <p id={`${id}-error`} className="access-error" role="alert">{error}</p> : null}
    <div className="access-actions"><button type="submit" className="button primary" disabled={!props.connected} aria-busy={busy || undefined}>{busy ? "Checking…" : "Save"}</button></div>
  </form>;
}

/** How long "stored" is said while the server has not said what comes next. */
const STORED_MS = 30_000;

/** What a Project's state line offers when a registry needs a password: the
    end of the line and, below it, the form. `place` has the focus once the
    form is gone. */
export function useRegistryPassword(registry: EnvironmentRegistry | null, access: Readonly<{ registries?: PackageRegistryPort | null | undefined; admin: boolean; connected: boolean }>, place: RefObject<HTMLElement | null>, onChanged: () => Promise<void>): Readonly<{ /** Said instead of the line. */ told: string | null; act: ReactNode; form: ReactNode }> {
  const need = registry && `${registry.reason} ${registry.host}`;
  // Both are about one need, and over with it.
  const [opened, setOpened] = useState<string | null>(null);
  const [stored, setStored] = useState<string | null>(null);
  const id = useId();
  useEffect(() => {
    if (!stored) return;
    const timer = setTimeout(() => setStored(null), STORED_MS);
    return () => clearTimeout(timer);
  }, [stored]);
  if (!registry || !need) return { told: null, act: null, form: null };
  if (stored === need) return { told: "Password stored. The server goes on by itself.", act: null, form: null };
  const rejected = registry.reason === "rejected";
  if (!access.admin) return { told: null, act: rejected ? " An admin has to replace it." : " An admin has to add a password.", form: null };
  const { registries: port } = access;
  if (!port) return { told: null, act: null, form: null };
  const open = opened === need;
  return {
    told: null,
    act: <> <button type="button" className="link-button" aria-expanded={open} aria-controls={id} onClick={() => setOpened(open ? null : need)}>{rejected ? "Replace password" : "Add password"}</button></>,
    form: <div id={id} hidden={!open}>{open ? <RegistryPasswordForm key={need} host={registry.host} kind={registry.kind} stored={rejected} rejected={rejected} port={port} connected={access.connected} onStored={() => {
      setOpened(null);
      setStored(need);
      place.current?.focus();
      void onChanged();
    }} /> : null}</div>,
  };
}
