import { useCallback, useRef, useState } from "react";
import type { PackageRegistryStatusDto } from "@termloop/contract/current";
import { refusalWords, registryRows, type RegistryRow } from "../model/package-registry.js";
import { cleanLine } from "../model/untrusted.js";
import type { PackageRegistryPort } from "../state/package-registries.js";
import type { TeamsSnapshot } from "../state/teams-snapshot.js";
import { PageHead, StatePanel } from "./parts.js";
import { RegistryPasswordForm } from "./RegistryPassword.js";
import { usePolled } from "./Requests.js";

export type PackagesAccess = Readonly<{ port: PackageRegistryPort | null; admin: boolean; connected: boolean }>;

const unchecked = ({ registries }: PackageRegistryStatusDto) => registries.some(({ state }) => state === "unchecked");

/** The passwords the server has for private package registries, and those it
    needs. For admins. */
export function PackagesView(props: { access: PackagesAccess; snapshot: TeamsSnapshot }) {
  const { port, admin, connected } = props.access;
  const read = useCallback(() => port!.list(), [port]);
  const { state, show } = usePolled(port && admin && connected ? read : null, unchecked, props.snapshot.observedAtEpochMs);
  const section = useRef<HTMLElement>(null);
  const changed = (status: PackageRegistryStatusDto) => { show(status); section.current?.focus(); };
  const names = new Map(props.snapshot.projects.map(({ project }) => [project.id, cleanLine(project.name, 120)]));
  const rows = state.kind === "ready" ? registryRows(state.value) : [];
  return <>
    <PageHead crumbs={[{ label: "Packages" }]} />
    <h2 className="visually-hidden">Packages</h2>
    {!port || !admin ? <div className="page-body">{!admin ? <StatePanel title="Only an admin can see this"><p>This device can only view. Ask the server's owner for an admin pairing code.</p></StatePanel>
      : <StatePanel title="Not available here"><p>This source has no server to ask.</p></StatePanel>}</div>
      : <div className="settings-page">
        <section className="detail-section" tabIndex={-1} ref={section} aria-labelledby="registry-passwords">
          <h3 className="section-title" id="registry-passwords">Passwords</h3>
          {state.kind === "loading" ? <p className="quiet" aria-busy="true">Loading…</p>
            : state.kind === "failed" ? <p className="access-error" role="alert">{state.message}</p> : <>
              {state.value.storedUnreadable ? <p className="access-error" role="alert">The server cannot read the stored passwords. Add them again.</p> : null}
              {rows.length ? <ul className="github-tokens">{rows.map((row) => <Registry key={`${row.stored} ${row.host}`} row={row} projects={row.projectIds.flatMap((id) => names.get(id) ?? [])} port={port} connected={connected} onChanged={changed} onStatus={show} />)}</ul>
                : state.value.storedUnreadable ? null : <p className="quiet">No Project needs a password for its packages.</p>}
            </>}
        </section>
      </div>}
  </>;
}

/** One registry, with what can be done about its password. */
function Registry(props: { row: RegistryRow; projects: readonly string[]; port: PackageRegistryPort; connected: boolean; /** Something was done, so this row may be gone. */ onChanged: (status: PackageRegistryStatusDto) => void; onStatus: (status: PackageRegistryStatusDto) => void }) {
  const { row, port, connected } = props;
  const [open, setOpen] = useState<"password" | "remove" | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const host = cleanLine(row.host, 260);
  const remove = async () => {
    setBusy(true);
    const result = await port.remove(row.host);
    setBusy(false);
    if (result.ok && result.value.accepted) { props.onChanged(result.value.status); return; }
    setError(result.ok ? refusalWords(result.value.refusal, row.host) : result.message);
    if (result.ok) props.onStatus(result.value.status);
  };
  return <li>
    <div className="github-token-head">
      <p><strong>{host}</strong></p>
      <span className="status-chip"><span className={`github-dot status-${row.tone}`} aria-hidden="true" />{row.label}</span>
    </div>
    <p className="field-hint">{props.projects.join(", ") || "No Project uses it now."}</p>
    {open === "remove" ? <p className="field-hint">Projects that need it can then get no new packages from there.</p> : null}
    {error ? <p className="access-error" role="alert">{error}</p> : null}
    {/* "Keep it" is the same button as "Remove", so the focus stays there. */}
    <div className="access-actions">
      {open === "remove" ? <>
        <button type="button" className="button danger setup-small" disabled={!connected || busy} aria-busy={busy || undefined} onClick={() => void remove()}>{busy ? "Removing…" : "Yes, remove it"}</button>
        <button type="button" className="button setup-small" disabled={busy} onClick={() => { setOpen(null); setError(null); }}>Keep it</button>
      </> : <>
        <button type="button" className="button setup-small" aria-expanded={open === "password"} aria-label={row.stored ? `Replace the password for ${host}` : `Add a password for ${host}`} onClick={() => setOpen(open === "password" ? null : "password")}>{row.stored ? "Replace" : "Add password"}</button>
        {row.stored ? <button type="button" className="button setup-small" aria-label={`Remove the password for ${host}`} onClick={() => setOpen("remove")}>Remove</button> : null}
      </>}
    </div>
    {open === "password" ? <RegistryPasswordForm host={row.host} kind={row.kind} stored={row.stored} rejected={row.rejected} port={port} connected={connected} onStored={(status) => { setOpen(null); props.onChanged(status); }} /> : null}
  </li>;
}
