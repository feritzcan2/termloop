import { useId, useRef, useState, type FormEvent, type ReactNode } from "react";
import type { BrowserProblem } from "../access/device-key.js";
import { useAppearance } from "./appearance.js";
import { Glyph } from "./icons.js";

/** The frame for every screen shown before the dashboard: the brand and one
    centred card, in the dashboard's own visual language. */
function AccessFrame(props: { title: string; tone?: "error"; children: ReactNode }) {
  // The dashboard applies the theme itself; these screens replace it.
  useAppearance();
  return <div className="access-shell">
    <main className="access-card" aria-labelledby="access-title">
      <div className="brand access-brand" aria-hidden="true">
        <span className="brand-mark">T</span>
        <span className="brand-name">TermLoop Teams</span>
      </div>
      <h1 id="access-title" className={props.tone === "error" ? "access-title error" : "access-title"}>{props.title}</h1>
      {props.children}
    </main>
  </div>;
}

export function CheckingScreen() {
  return <AccessFrame title="Opening TermLoop Teams…">
    <span className="spinner" aria-hidden="true" />
  </AccessFrame>;
}

const PROBLEMS: Record<BrowserProblem, { title: string; body: string }> = {
  insecureContext: {
    title: "This page needs a secure connection",
    body: "It was opened over plain HTTP, where browsers withhold the cryptography it signs in with. Open it through the server's https:// address.",
  },
  noWebCrypto: {
    title: "This browser can't sign in",
    body: "It has no WebCrypto, which TermLoop Teams needs to keep this browser's key. Use a current Chrome, Edge, Firefox or Safari.",
  },
  noEd25519: {
    title: "This browser can't sign in",
    body: "Its WebCrypto has no Ed25519 keys, which TermLoop Teams signs in with. Update the browser (Chrome or Edge 137+, Firefox 129+, Safari 17+), or use another one.",
  },
  noIndexedDb: {
    title: "This browser can't keep a sign-in",
    body: "It does not allow IndexedDB here (a private window or a storage setting may block it), so it could not remember this browser's key.",
  },
};

export function BrowserProblemScreen(props: { problem: BrowserProblem }) {
  const problem = PROBLEMS[props.problem];
  return <AccessFrame title={problem.title} tone="error">
    <p className="access-text">{problem.body}</p>
  </AccessFrame>;
}

export function StorageProblemScreen(props: { onRetry: () => void }) {
  return <AccessFrame title="Couldn't read this browser's sign-in" tone="error">
    <p className="access-text">The browser refused access to its stored data (IndexedDB). Close other TermLoop Teams tabs and try again.</p>
    <div className="access-actions"><button type="button" className="button primary" onClick={props.onRetry}>Try again</button></div>
  </AccessFrame>;
}

/** The pairing form: the person's name and the one-time code. Submitting
    never navigates (the CSP forbids form targets); the code is held only in
    this component's state and dropped once used. */
export function PairingScreen(props: {
  notice: string | null;
  initialName?: string;
  onPair: (input: { deviceName: string; pairingCode: string }) => Promise<string | null>;
}) {
  const nameId = useId();
  const codeId = useId();
  const hintId = useId();
  const nameHintId = useId();
  const errorId = useId();
  const [name, setName] = useState(props.initialName ?? "");
  const [code, setCode] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const codeRef = useRef<HTMLInputElement>(null);

  const submit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (busy) return;
    setBusy(true);
    setError(null);
    void props.onPair({ deviceName: name, pairingCode: code }).then((failure) => {
      setBusy(false);
      if (failure) {
        setError(failure);
        setCode("");
        codeRef.current?.focus();
      }
    });
  };

  return <AccessFrame title="Pair this browser">
    {props.notice ? <p className="access-notice" role="status">{props.notice}</p> : null}
    <p className="access-text">Ask the server's owner for a pairing code. It looks like <span className="mono">ABCD-EF23</span> and works once, for two minutes.</p>
    <form className="access-form" onSubmit={submit} noValidate aria-describedby={error ? errorId : undefined}>
      <label htmlFor={nameId}>Your name</label>
      <input id={nameId} name="name" type="text" autoComplete="name" maxLength={80} required value={name}
        aria-describedby={nameHintId} onChange={(event) => setName(event.target.value)} disabled={busy} />
      <p id={nameHintId} className="field-hint">Shown on this browser while you're signed in. The server lists the device under the name its owner gave the code.</p>
      <label htmlFor={codeId}>Pairing code</label>
      <input id={codeId} ref={codeRef} name="pairing-code" type="text" className="mono code-input" autoComplete="one-time-code"
        autoCapitalize="characters" autoCorrect="off" spellCheck={false} inputMode="text" maxLength={12} required value={code}
        aria-describedby={hintId} aria-invalid={error ? true : undefined} onChange={(event) => setCode(event.target.value)} disabled={busy} />
      <p id={hintId} className="field-hint">Letters and digits; the dash is optional.</p>
      {error ? <p id={errorId} className="access-error" role="alert">{error}</p> : null}
      <div className="access-actions">
        <button type="submit" className="button primary" disabled={busy} aria-busy={busy || undefined}>
          <Glyph name="key" />{busy ? "Pairing…" : "Pair this browser"}
        </button>
      </div>
    </form>
    <p className="field-hint">This browser keeps a private key it cannot export, in its own storage. Nothing is sent to any other site.</p>
  </AccessFrame>;
}

/** The server answering at this address is not the one this browser paired
    with. Refuse, explain, and offer only an explicit way out. */
export function FingerprintChangedScreen(props: { pairedFingerprint: string; onForget: () => void }) {
  const [confirming, setConfirming] = useState(false);
  return <AccessFrame title="This server's identity changed" tone="error">
    <p className="access-text">This browser paired with a TermLoop server whose identity is <span className="mono wrap">{shortFingerprint(props.pairedFingerprint)}</span>. The server at this address now presents a different identity, so this browser did not sign in to it.</p>
    <p className="access-text">That happens when the server was reinstalled or its access settings were reset, and also when this address now leads to some other machine. Check with the server's owner before going on.</p>
    <div className="access-actions">
      {confirming
        ? <>
          <button type="button" className="button danger" onClick={props.onForget}>Forget the old server and pair again</button>
          <button type="button" className="button" onClick={() => setConfirming(false)} autoFocus>Cancel</button>
        </>
        : <button type="button" className="button" onClick={() => setConfirming(true)}>I checked with the owner…</button>}
    </div>
  </AccessFrame>;
}

export function shortFingerprint(fingerprint: string): string {
  const hex = fingerprint.replace(/^sha256:/, "");
  return `sha256:${hex.slice(0, 8)}…${hex.slice(-8)}`;
}
