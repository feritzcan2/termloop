import { useEffect, useRef, useState } from "react";
import type { ProjectionState } from "../state/projection-store.js";
import { AccountPanel, accountDisplay, type AccountInfo } from "./AccountPanel.js";
import { APPEARANCES, useAppearance } from "./appearance.js";
import { Glyph } from "./icons.js";

function connectionLabel(state: ProjectionState): string {
  return state.phase === "live" ? "Live" : state.phase === "connecting" ? "Connecting" : state.snapshot ? "Stale" : "Offline";
}

/** The foot of the rail: who is signed in and whether the server answers;
    pressed, it opens the account, the connection and the theme. */
export function AccountMenu(props: { state: ProjectionState; account: AccountInfo | undefined }) {
  const { state, account } = props;
  const [open, setOpen] = useState(false);
  const [appearance, setAppearance] = useAppearance();
  const rootRef = useRef<HTMLDivElement>(null);
  const buttonRef = useRef<HTMLButtonElement>(null);
  const signedIn = account || state.identity.kind === "reported" ? accountDisplay(state.identity, account?.role ?? null) : null;
  const connection = connectionLabel(state);

  useEffect(() => {
    if (!open) return;
    const away = (event: Event) => { if (event.target instanceof Node && !rootRef.current?.contains(event.target)) setOpen(false); };
    document.addEventListener("pointerdown", away);
    document.addEventListener("focusin", away);
    return () => {
      document.removeEventListener("pointerdown", away);
      document.removeEventListener("focusin", away);
    };
  }, [open]);

  return <div
    ref={rootRef} className={`rail-foot connection-${state.phase}`}
    onKeyDown={(event) => {
      if (event.key !== "Escape" || !open) return;
      // The dashboard's own Escape would walk up a page.
      event.preventDefault();
      setOpen(false);
      buttonRef.current?.focus();
    }}
  >
    <button ref={buttonRef} type="button" className="rail-item" aria-expanded={open} aria-label={`Account and appearance${signedIn ? `, ${signedIn.name}` : ""}`} title={signedIn?.name} onClick={() => setOpen(!open)}>
      <span className="avatar" aria-hidden="true">{signedIn && state.identity.kind === "reported" ? [...signedIn.name][0]?.toLocaleUpperCase() : <Glyph name="person" />}<span className="connection-dot" /></span>
      <span aria-hidden="true">{connection}</span>
    </button>
    <span className="visually-hidden" role="status" aria-live="polite">Connection: {connection}</span>
    {open ? <div className="account-menu" role="group" aria-label="Account and appearance">
      {signedIn ? <AccountPanel account={account ?? { role: null }} identity={state.identity} /> : null}
      <div className="menu-line">
        <span>Theme</span>
        <span className="segmented" role="group" aria-label="Theme">
          {APPEARANCES.map(({ id, label }) => <button key={id} type="button" aria-pressed={appearance === id} onClick={() => setAppearance(id)}>{label}</button>)}
        </span>
      </div>
    </div> : null}
  </div>;
}
