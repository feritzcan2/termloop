import { useEffect, useId, useRef, useState, type ReactNode, type RefObject } from "react";
import type { PackageRegistryKind, PackageRegistryStatusDto } from "@termloop/contract/current";
import type { EnvironmentRegistry } from "../model/environment-state.js";
import { asksUserName, refusalWords, tokenAdvice } from "../model/package-registry.js";
import { REGISTRY_PASSWORD_LIMIT, REGISTRY_USER_NAME_LIMIT, type PackageRegistryPort } from "../state/package-registries.js";

/** Sends the password of one registry. Its field is uncontrolled and emptied
    the moment it is read, so the password stays in no state, address or
    storage of this page. */
export function RegistryPasswordForm(props: { host: string; kind: PackageRegistryKind | undefined; /** The server has one, which this replaces. */ stored: boolean; /** The registry refused the one there is. */ rejected: boolean; port: PackageRegistryPort; connected: boolean; onStored: (status: PackageRegistryStatusDto) => void; onCancel?: () => void }) {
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
    <div className="access-actions"><button type="submit" className="button primary" disabled={!props.connected} aria-busy={busy || undefined}>{busy ? "Checking…" : "Save"}</button>{props.onCancel ? <button type="button" className="button" disabled={busy} onClick={props.onCancel}>Cancel</button> : null}</div>
  </form>;
}

/** How long "stored" is said while the server has not said what comes next. */
const STORED_MS = 30_000;

export type PasswordOffer = Readonly<{
  /** Said instead of what was asked for. */
  told: string | null;
  /** What a viewer reads, who cannot give one. */
  others: string | null;
  /** Opens the form, and closes it again; null for a viewer. */
  button: Readonly<{ label: string; open: boolean; controls: string; toggle: () => void }> | null;
  form: ReactNode;
}>;

const NO_OFFER: PasswordOffer = { told: null, others: null, button: null, form: null };

/** What a Project offers where a registry needs a password. `place` has the
    focus once the form is gone. */
export function useRegistryPassword(registry: EnvironmentRegistry | null, access: Readonly<{ registries?: PackageRegistryPort | null | undefined; admin: boolean; connected: boolean }>, place: RefObject<HTMLElement | null>, onChanged: () => Promise<void>, /** The button is gone while the form is open. */ cancels = false): PasswordOffer {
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
  if (!registry || !need) return NO_OFFER;
  if (stored === need) return { ...NO_OFFER, told: "Password stored. The server goes on by itself." };
  const rejected = registry.reason === "rejected";
  if (!access.admin) return { ...NO_OFFER, others: rejected ? "An admin has to replace it." : "An admin has to add a password." };
  const { registries: port } = access;
  if (!port) return NO_OFFER;
  const open = opened === need;
  const close = () => { setOpened(null); place.current?.focus(); };
  return {
    told: null, others: null,
    button: { label: rejected ? "Replace password" : "Add password", open, controls: id, toggle: () => setOpened(open ? null : need) },
    form: <div id={id} hidden={!open}>{open ? <RegistryPasswordForm key={need} host={registry.host} kind={registry.kind} stored={rejected} rejected={rejected} port={port} connected={access.connected} {...(cancels ? { onCancel: close } : {})} onStored={() => {
      close();
      setStored(need);
      void onChanged();
    }} /> : null}</div>,
  };
}
